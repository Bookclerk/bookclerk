//! Copies a branch offers its library, streamed to the upload endpoint
//! (`docs/adr/copy-sources.md`).
//!
//! A branch never writes to the library's storage. It offers the copy of
//! one title it holds, each file with what it is ([`OfferedFile`]): a title
//! of its acquire job ([`grant_copy_offer`], `copy.offer`) or a title of its
//! own library the library wants (`catalog.offer`,
//! [`super::grant_catalog_offer`]). Each file streams to the owner's upload
//! endpoint, where the receiving node keeps it aside, and the commit runs
//! the receiving node's own acquire on the files, which names, writes and
//! records them as a store download; [`commit_copy_offer`] then marks the
//! offer committed. This module stores only the offer's bookkeeping
//! (`node_upload_sessions`).
//!
//! An offer is bound to a fence: its job's lease, or for a catalog offer
//! the branch's catalog fence. It is granted only under the live fence of
//! a node still trusted with the title, and every file and the commit are
//! accepted only while that holds ([`upload_fence_live`]). A job's offer
//! never completes the job: the branch reports that with `complete`, and
//! the owner completes an acquire only once it finds no title of the job
//! left unacquired ([`job_titles`]); what the branch claims about its own
//! progress is never enough.
//!
//! An aborted offer ([`abort_upload`], [`abort_job_uploads`]) answers the
//! session as it stood, so the receiving node deletes what it kept aside
//! ([`uploads_to_sweep`], [`mark_discarded`]).
//!
//! The bearer token is 32 random bytes; only its hash
//! ([`crate::hash_token`]) is stored, and the plaintext travels to the
//! branch sealed to its box key, never as frame text. It is accepted for
//! [`UPLOAD_TOKEN_TTL_SECS`] past the latest extension: the grant, each
//! accepted file ([`record_upload_file`]) and each renewal of the job's
//! lease ([`extend_job_uploads`]). Nothing extends it once the fence is
//! lost, and a lost fence refuses every file and the commit regardless.

use std::collections::BTreeSet;

use base64::Engine as _;
use bookclerk_node_proto::OfferedFile;
use chrono::{DateTime, Duration, Utc};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::batch::{self, exec, request, text};
use super::job_routing::job_plugin_keys;
use super::remote_work::{fenced_job, remote_job_fence};
use super::trust::{
    accounts_named_as, accounts_owned_by, node_may_claim_job, node_trust, Claimant, NodeTrust,
};
use crate::entities::node_upload_sessions;
use crate::error::{LibraryError, Result};
use crate::models::JobKind;
use crate::models::{is_downloadable, AcquireStatus, JobRecord};
use crate::store::{AcquireTitle, LibraryStore};

/// How long a granted offer's token is accepted past its latest extension
/// (the grant, an accepted file, or a renewal of the job's lease).
pub const UPLOAD_TOKEN_TTL_SECS: i64 = 60 * 60;

/// Session state: files may still arrive.
const STATE_OPEN: &str = "open";
/// Session state: the receiving node's acquire took the copy.
pub(super) const STATE_COMMITTED: &str = "committed";
/// Session state: abandoned (superseded, failed, or its fence lost), and
/// nothing of it is left on the receiving node.
const STATE_ABORTED: &str = "aborted";
/// Session state: abandoned with files the receiving node kept aside still
/// to delete. Only the receiving node can reach its own staging folder, so
/// it deletes them ([`uploads_to_sweep`]) and then marks the offer aborted
/// ([`mark_discarded`]), wherever the abort ran (#292).
const STATE_DISCARDING: &str = "discarding";

/// How many offers one sweep ([`uploads_to_sweep`]) answers.
pub const UPLOAD_SWEEP_BATCH: usize = 64;

/// How many open or discarding offers one sweep reads, oldest first, to
/// find those to answer: well under the smallest guest result-row cap.
/// Offers still live are skipped, so a node receiving more open offers
/// than this at once sweeps the rest once older ones commit or end.
const UPLOAD_SWEEP_SCAN: u64 = 256;

/// What an offer is, as stored in `manifest_json`.
///
/// Unknown fields are ignored, so a row written before uploads were
/// replaced by offers still reads: it offers no file, so no commit takes
/// it, and the sweep ends it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    /// Every offered file, in upload order: what each is, its size and its
    /// digest.
    #[serde(default)]
    offer: Vec<OfferedFile>,
    /// For a branch's catalog offer: the title's manifest digest at grant,
    /// recorded as delivered when the offer commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_digest: Option<String>,
    /// For a branch's catalog offer: the edition the holding's listing
    /// sold at grant; the commit records the title as delivered only
    /// while the listing still sells it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_edition: Option<String>,
}

/// Outcome of a grant ([`grant_copy_offer`],
/// [`super::grant_catalog_offer`]).
pub enum UploadGrant {
    /// The offer's upload is open.
    Granted {
        /// Upload id.
        upload_id: String,
        /// The bearer token (zeroized on drop; seal it before it leaves
        /// the process).
        token: Zeroizing<String>,
        /// When the token stops being accepted unless extended.
        expires_at: DateTime<Utc>,
        /// Earlier open offers of the same title under the same job (or
        /// catalog), aborted by this grant, as they stood; the receiving
        /// node deletes what each had received.
        superseded: Vec<UploadSession>,
    },
    /// The fence no longer owns the job (or the catalog), or the node is no
    /// longer trusted with it.
    Lost,
    /// Not allowed (the reason is stable).
    Refused(&'static str),
}

impl std::fmt::Debug for UploadGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Granted {
                upload_id,
                expires_at,
                superseded,
                ..
            } => f
                .debug_struct("Granted")
                .field("upload_id", upload_id)
                .field("token", &"<redacted>")
                .field("expires_at", expires_at)
                .field("superseded", &superseded.len())
                .finish(),
            Self::Lost => f.write_str("Lost"),
            Self::Refused(reason) => f.debug_tuple("Refused").field(reason).finish(),
        }
    }
}

/// One offer's upload, as the upload endpoint sees it.
#[derive(Debug, Clone)]
pub struct UploadSession {
    /// Upload id.
    pub upload_id: String,
    /// Branch node it was granted to.
    pub node_id: String,
    /// Acquire job, or [`bookclerk_node_proto::CATALOG_ITEM`] for a
    /// catalog offer.
    pub job_id: String,
    /// Fence generation it is bound to: the job's lease generation, or the
    /// branch's catalog fence.
    pub generation: i64,
    /// Shared node that receives the files.
    pub receiving_node_id: String,
    /// The title's holding (`holdings.id`): an account holding for a job's
    /// offer, the branch's node holding for a catalog offer.
    pub holding_id: String,
    /// Every offered file, in upload order; empty only on a row written
    /// before offers, which no commit takes.
    pub files: Vec<OfferedFile>,
    /// Indexes of the files the receiving node kept aside.
    pub received: BTreeSet<usize>,
    /// `open`, `committed`, `discarding` or `aborted`.
    pub state: String,
    /// For a catalog offer ([`Self::is_catalog`]): the title's manifest
    /// digest at grant.
    pub catalog_digest: Option<String>,
    /// For a catalog offer: the edition the holding's listing sold at
    /// grant.
    pub catalog_edition: Option<String>,
}

impl UploadSession {
    /// True for a branch's catalog offer, bound to the node's catalog
    /// fence instead of a job's.
    #[must_use]
    pub fn is_catalog(&self) -> bool {
        self.job_id == bookclerk_node_proto::CATALOG_ITEM
    }

    /// True once every offered file was received (and at least one was
    /// offered).
    #[must_use]
    pub fn complete(&self) -> bool {
        !self.files.is_empty() && (0..self.files.len()).all(|index| self.received.contains(&index))
    }
}

/// Outcome of a commit ([`commit_copy_offer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadCommit {
    /// The offer is committed (now or by an earlier identical commit).
    Committed,
    /// The fence was lost before the commit.
    Lost,
    /// Not allowed (the reason is stable).
    Refused(&'static str),
}

/// RFC 3339 text with nanoseconds (unique enough to mark one commit).
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

/// A fresh bearer token: 32 random bytes, base64url.
fn mint_token() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        bytes.as_mut_slice(),
    );
    Zeroizing::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

/// The store accounts (`(plugin_key, account_id)`) the job's account
/// selector names, resolved as the claim path and the executor resolve it
/// ([`accounts_named`]: the account id or its label, ignoring ASCII case);
/// `None` when the job names no account.
///
/// # Errors
///
/// Returns an error when the read fails.
async fn job_accounts(
    store: &LibraryStore,
    job: &JobRecord,
) -> Result<Option<BTreeSet<(String, String)>>> {
    match job.payload.account.as_deref().filter(|a| !a.is_empty()) {
        Some(account) => Ok(Some(
            accounts_named_as(store, account, None, job.payload.account_match).await?,
        )),
        None => Ok(None),
    }
}

/// The titles the acquire `job` run by `node_id` covers, read from the
/// account holdings as a local acquire reads them: of the job's plugins
/// ([`job_plugin_keys`]), of the accounts its account selector names
/// (`job_accounts`, so a job naming its account by label or in another
/// case covers that account's titles) and its title when it names one
/// ([`LibraryStore::acquire_titles_named`], matched as the executor
/// matches it), and, for a Host trusted only with its owner's accounts,
/// one of that user's. `None` when the node is trusted with nothing.
///
/// Without a title the holdings are read in keyset pages
/// ([`LibraryStore::acquire_titles_page`]), so no read loads the whole
/// library at once.
///
/// Episodes of a followed show are left out: a remote node cannot fetch
/// them ([`is_followed_episode`]).
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn job_titles(
    store: &LibraryStore,
    node_id: &str,
    job: &JobRecord,
) -> Result<Option<Vec<AcquireTitle>>> {
    let owned = match node_trust(store, node_id, Claimant::Remote).await? {
        NodeTrust::All => None,
        NodeTrust::OwnedBy(user_id) | NodeTrust::AllOfOwner(user_id) => {
            Some(accounts_owned_by(store, user_id).await?)
        }
        NodeTrust::Nothing => return Ok(None),
    };
    let keys = job_plugin_keys(store, job).await?.unwrap_or_default();
    let accounts = job_accounts(store, job).await?;
    if accounts.as_ref().is_some_and(BTreeSet::is_empty) {
        return Ok(Some(Vec::new()));
    }
    let selector = job.payload.account.as_deref().filter(|a| !a.is_empty());
    let wanted = |title: &AcquireTitle| {
        if is_followed_episode(title) {
            return false;
        }
        let account = (title.plugin_key.clone(), title.account_id.clone());
        keys.contains(&title.plugin_key)
            && accounts
                .as_ref()
                .is_none_or(|accounts| accounts.contains(&account))
            && owned.as_ref().is_none_or(|owned| owned.contains(&account))
    };
    let mut titles = Vec::new();
    match job.payload.title.as_deref().filter(|t| !t.is_empty()) {
        Some(named) => {
            titles = store.acquire_titles_named(selector, named).await?;
            titles.retain(|title| wanted(title));
        }
        None => {
            let mut after = None;
            loop {
                let page = store
                    .acquire_titles_page(selector, after.as_deref(), 64)
                    .await?;
                titles.extend(page.titles.into_iter().filter(|title| wanted(title)));
                match page.next {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
        }
    }
    Ok(Some(titles))
}

/// True for an episode of a show the library follows. The store finds its
/// audio by the show's address, which is sealed in the library's database and
/// never handed to another node, so only a node with that database fetches
/// it.
pub(super) fn is_followed_episode(title: &AcquireTitle) -> bool {
    title.content_kind == "episode"
        && title.account_id == super::open_titles::library_account_id(&title.source)
}

/// True when the acquire `job` still has a title whose audio is not
/// acquired on its edition (an episode counts only with
/// `download_episodes`) and whose store still lets its holder download it.
pub(super) async fn job_titles_remaining(
    store: &LibraryStore,
    node_id: &str,
    job: &JobRecord,
    download_episodes: bool,
) -> Result<bool> {
    let Some(titles) = job_titles(store, node_id, job).await? else {
        return Ok(true);
    };
    Ok(titles.iter().any(|title| {
        is_downloadable(title.content_kind)
            && (download_episodes || title.content_kind != "episode")
            && title.status != AcquireStatus::Acquired
            && title.downloadable()
    }))
}

/// The acquire job `job_id` while `node_id` holds it under `generation`
/// and is still trusted with it; otherwise the answer to give instead.
///
/// # Errors
///
/// Returns an error when a read fails.
async fn grantable_job(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
) -> Result<std::result::Result<JobRecord, UploadGrant>> {
    let fence = remote_job_fence(node_id, job_id, generation);
    let Some(job) = fenced_job(store, &fence).await? else {
        return Ok(Err(UploadGrant::Lost));
    };
    if !node_may_claim_job(store, node_id, Claimant::Remote, &job).await? {
        return Ok(Err(UploadGrant::Lost));
    }
    if job.kind != JobKind::Acquire {
        return Ok(Err(UploadGrant::Refused("not_an_acquire")));
    }
    Ok(Ok(job))
}

/// The title of `holding_id` when it is one of `job`'s titles (its plugin,
/// account selector and title selector, as the plan resolves them) and
/// `node_id` is trusted with its account; otherwise the answer to give
/// instead.
///
/// # Errors
///
/// Returns an error when a read fails.
async fn grantable_title(
    store: &LibraryStore,
    node_id: &str,
    job: &JobRecord,
    holding_id: &str,
) -> Result<std::result::Result<AcquireTitle, UploadGrant>> {
    let Some(title) = store.acquire_title_of_holding(holding_id).await? else {
        return Ok(Err(UploadGrant::Refused("unknown_title")));
    };
    let account = (title.plugin_key.clone(), title.account_id.clone());
    let keys = job_plugin_keys(store, job).await?.unwrap_or_default();
    // The selector is resolved as `job_titles` resolves it, so every
    // title the plan offered can be granted.
    let account_ok = job_accounts(store, job)
        .await?
        .is_none_or(|accounts| accounts.contains(&account));
    // The job's title selector, matched as the executor matches it.
    let title_ok = match job.payload.title.as_deref().filter(|t| !t.is_empty()) {
        None => true,
        Some(selector) => store
            .acquire_titles_named(None, selector)
            .await?
            .iter()
            .any(|named| named.holding_id == title.holding_id),
    };
    if !keys.contains(&title.plugin_key) || !account_ok || !title_ok {
        return Ok(Err(UploadGrant::Refused("title_not_in_job")));
    }
    match node_trust(store, node_id, Claimant::Remote).await? {
        NodeTrust::All => {}
        NodeTrust::OwnedBy(user_id) | NodeTrust::AllOfOwner(user_id) => {
            if !accounts_owned_by(store, user_id).await?.contains(&account) {
                return Ok(Err(UploadGrant::Refused("not_your_account")));
            }
        }
        NodeTrust::Nothing => return Ok(Err(UploadGrant::Lost)),
    }
    Ok(Ok(title))
}

/// Checks that `holding_id` is a title node `node_id` may offer in its
/// acquire job `job_id` under fence `generation`, as [`grant_copy_offer`]
/// checks it, before anything about the title's state is answered.
///
/// # Returns
///
/// `None` when it may, else the refusal (or [`UploadGrant::Lost`]) to
/// answer.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn copy_offer_scope(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
    holding_id: &str,
) -> Result<Option<UploadGrant>> {
    let job = match grantable_job(store, node_id, job_id, generation).await? {
        Ok(job) => job,
        Err(refusal) => return Ok(Some(refusal)),
    };
    Ok(grantable_title(store, node_id, &job, holding_id)
        .await?
        .err())
}

/// Opens the upload of a copy a Host offers for one title of its acquire
/// job (`copy.offer`, `docs/adr/copy-sources.md`).
///
/// The job, its fence and the title are checked ([`copy_offer_scope`]).
/// The offer names no storage key here: the receiving node keeps the
/// streamed files aside and, at the commit, takes them through the
/// library's own acquire, which names, writes and records them as a store
/// download. An offer of a title whose edition the library already holds
/// is refused (`edition_acquired`), which the Host counts as shared.
///
/// The newest grant of a title wins: an earlier open offer of the title in
/// the job is superseded and answered in `superseded`, so the receiving
/// node drops what it received.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn grant_copy_offer(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
    receiving_node_id: &str,
    holding_id: &str,
    files: &[OfferedFile],
) -> Result<UploadGrant> {
    if let Some(reason) = bookclerk_node_proto::copy_offer_problem(holding_id, files) {
        return Ok(UploadGrant::Refused(reason));
    }
    let job = match grantable_job(store, node_id, job_id, generation).await? {
        Ok(job) => job,
        Err(refusal) => return Ok(refusal),
    };
    let title = match grantable_title(store, node_id, &job, holding_id).await? {
        Ok(title) => title,
        Err(refusal) => return Ok(refusal),
    };
    if title.status == AcquireStatus::Acquired {
        return Ok(UploadGrant::Refused("edition_acquired"));
    }
    open_offer(
        store,
        &OfferToOpen {
            node_id,
            job_id,
            generation,
            receiving_node_id,
            holding_id,
            files,
            catalog_digest: None,
            catalog_edition: None,
        },
    )
    .await
}

/// An offer [`open_offer`] opens, checked by its caller.
pub(super) struct OfferToOpen<'a> {
    /// Branch node it is granted to.
    pub node_id: &'a str,
    /// Acquire job, or [`bookclerk_node_proto::CATALOG_ITEM`].
    pub job_id: &'a str,
    /// Fence generation it is bound to.
    pub generation: i64,
    /// Shared node that receives the files.
    pub receiving_node_id: &'a str,
    /// The title's holding.
    pub holding_id: &'a str,
    /// The offered files, well formed.
    pub files: &'a [OfferedFile],
    /// For a catalog offer: the title's manifest digest at grant.
    pub catalog_digest: Option<&'a str>,
    /// For a catalog offer: the edition the holding's listing sells at
    /// grant.
    pub catalog_edition: Option<&'a str>,
}

/// Inserts an open offer (its token hashed), aborts the earlier open
/// offers of the same title under the same job (or the same branch's
/// catalog), and answers the grant; a newer grant that raced it wins
/// (`superseded`). The caller checked the fence, the title and the files.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub(super) async fn open_offer(
    store: &LibraryStore,
    offer: &OfferToOpen<'_>,
) -> Result<UploadGrant> {
    let manifest = serde_json::to_string(&Manifest {
        offer: offer.files.to_vec(),
        catalog_digest: offer.catalog_digest.map(str::to_string),
        catalog_edition: offer.catalog_edition.map(str::to_string),
    })
    .map_err(|err| LibraryError::Other(anyhow::anyhow!("offer manifest encode: {err}")))?;
    let upload_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let token = mint_token();
    let now = Utc::now();
    let expires_at = now + Duration::seconds(UPLOAD_TOKEN_TTL_SECS);
    node_upload_sessions::Entity::insert(node_upload_sessions::ActiveModel {
        upload_id: Set(upload_id.clone()),
        token_hash: Set(crate::hash_token(&token)),
        node_id: Set(offer.node_id.to_string()),
        job_id: Set(offer.job_id.to_string()),
        lease_generation: Set(offer.generation),
        receiving_node_id: Set(offer.receiving_node_id.to_string()),
        holding_id: Set(offer.holding_id.to_string()),
        primary_key: Set(String::new()),
        manifest_json: Set(manifest),
        received_json: Set("[]".into()),
        state: Set(STATE_OPEN.into()),
        created_at: Set(stamp(now)),
        expires_at: Set(stamp(expires_at)),
        committed_at: Set(None),
    })
    .exec(store.db())
    .await
    .map_err(LibraryError::Orm)?;
    // This grant supersedes the title's earlier ones under the same fence
    // kind, and gives way to a later one.
    let created = stamp(now);
    let ours = (created.as_str(), upload_id.as_str());
    let catalog = offer.job_id == bookclerk_node_proto::CATALOG_ITEM;
    let superseded = match abort_matching(store, offer.job_id, |row| {
        row.holding_id == offer.holding_id
            && (!catalog || row.node_id == offer.node_id)
            && (row.created_at.as_str(), row.upload_id.as_str()) < ours
    })
    .await
    {
        Ok(superseded) => superseded,
        Err(err) => {
            undo_grant(store, &upload_id).await;
            return Err(err);
        }
    };
    match newer_grant_open(store, offer.node_id, offer.job_id, offer.holding_id, ours).await {
        Ok(false) => {}
        Ok(true) => {
            undo_grant(store, &upload_id).await;
            return Ok(UploadGrant::Refused("superseded"));
        }
        Err(err) => {
            undo_grant(store, &upload_id).await;
            return Err(err);
        }
    }
    tracing::info!(
        node_id = offer.node_id,
        job_id = offer.job_id,
        fence = offer.generation,
        upload_id = %upload_id,
        holding_id = offer.holding_id,
        files = offer.files.len(),
        "granted a host's copy offer"
    );
    Ok(UploadGrant::Granted {
        upload_id,
        token,
        expires_at,
        superseded,
    })
}

/// Aborts a grant refused or failed after its session row was inserted.
/// Best effort, logged: no one holds its token yet.
async fn undo_grant(store: &LibraryStore, upload_id: &str) {
    if let Err(err) = abort_upload(store, upload_id).await {
        tracing::warn!(upload_id, error = %err, "could not abort a refused offer");
    }
}

/// Marks the offered copy `upload_id` committed once the receiving node's
/// acquire took it into the library, while its fence is still live.
///
/// The acquire already recorded the title, so a fence lost meanwhile does
/// not undo it: the library holds the copy as its own. The offer is then
/// only left open for the sweep, which deletes what was kept aside.
///
/// A job's offer also records the branch's store download in its
/// account's pace ledger (`account_downloads`), in the same batch, and
/// records it even when the session was aborted meanwhile, since the
/// acquire already made the download. A catalog offer records the title's
/// manifest as delivered on the branch's node holding instead
/// (`branch_catalog`).
///
/// The batch locks the job's row before it commits the session and checks
/// the fence under that lock, so it serializes with a reclaim of the job: a
/// reclaim that commits first leaves the session open
/// ([`UploadCommit::Lost`]), and one that comes later finds the copy
/// already committed. A lease that merely runs out while the batch waits
/// for the lock is still this fence's, since only a reclaim passes the job
/// on and it needs the same lock (#1603).
///
/// # Returns
///
/// [`UploadCommit::Committed`] (never completing the job),
/// [`UploadCommit::Lost`] when the fence is gone, or
/// [`UploadCommit::Refused`] when the upload is not an open offer.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn commit_copy_offer(store: &LibraryStore, upload_id: &str) -> Result<UploadCommit> {
    let Some(session) = load_upload(store, upload_id).await? else {
        return Ok(UploadCommit::Refused("unknown_upload"));
    };
    if session.files.is_empty() {
        return Ok(UploadCommit::Refused("not_an_offer"));
    }
    if session.is_catalog() {
        return super::branch_catalog::commit_catalog_offer(store, &session).await;
    }
    // The library's acquire took the copy before this runs, so the
    // branch's store download counts toward its account's pace whatever
    // becomes of the session (committed, or aborted meanwhile by a newer
    // grant). The id is the offer's, so a repeated commit records nothing.
    let now = stamp(Utc::now());
    let mut statements = Vec::new();
    statements.extend(offer_download(store, &session).await?);
    let live = session.state == STATE_OPEN && upload_fence_live(store, &session).await?;
    if live {
        /// The fence still owns the running job.
        const OWNED: &str = "id = ? AND state = 'running' AND lease_owner = ? \
                              AND lease_generation = ? AND lease_expires_at > ?";
        let fence = remote_job_fence(&session.node_id, &session.job_id, session.generation);
        let checked_at = Utc::now().to_rfc3339();
        let owned = || {
            [
                text(&fence.job_id),
                text(&fence.owner),
                batch::int(fence.generation),
                text(&checked_at),
            ]
        };
        // A no-op write that takes the job row's lock, as a reclaim does.
        statements.push(exec(
            &format!("UPDATE jobs SET updated_at = updated_at WHERE {OWNED}"),
            owned().to_vec(),
        ));
        let mut binds = vec![text(&now), text(upload_id)];
        binds.extend(owned());
        statements.push(exec(
            &format!(
                "UPDATE node_upload_sessions SET state = 'committed', committed_at = ? \
                  WHERE upload_id = ? AND state = 'open' \
                    AND EXISTS (SELECT 1 FROM jobs WHERE {OWNED})"
            ),
            binds,
        ));
    }
    let updated = statements.len().checked_sub(1);
    if !statements.is_empty() {
        let reply = batch::execute_host_batch(
            store,
            request(&format!("node-offer-commit:{upload_id}:{now}"), statements),
        )
        .await?;
        if live && updated.is_some_and(|index| batch::rows_affected(&reply, index) == 1) {
            return Ok(UploadCommit::Committed);
        }
    }
    // Not committed by this call: answer as the session stands now.
    let state = load_upload(store, upload_id)
        .await?
        .map(|again| again.state);
    Ok(match state.as_deref() {
        Some(STATE_COMMITTED) => UploadCommit::Committed,
        Some(STATE_OPEN) => UploadCommit::Lost,
        _ => UploadCommit::Refused("upload_aborted"),
    })
}

/// The pace-ledger row for offer `session`'s store download, keyed by the
/// offer so recording it again is a no-op; `None` when its title is gone.
///
/// # Errors
///
/// Returns an error when the title cannot be read.
async fn offer_download(
    store: &LibraryStore,
    session: &UploadSession,
) -> Result<Option<bookclerk_plugin_abi::TypedDbStatement>> {
    let Some(title) = store.acquire_title_of_holding(&session.holding_id).await? else {
        return Ok(None);
    };
    Ok(Some(exec(
        "INSERT OR IGNORE INTO account_downloads \
           (id, plugin_key, account_id, started_at_ms, job_id, paced) \
         SELECT ?, ?, ?, ?, ?, 0 \
          WHERE EXISTS (SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ?)",
        vec![
            text(&format!("upload:{}", session.upload_id)),
            text(&title.plugin_key),
            text(&title.account_id),
            batch::int(Utc::now().timestamp_millis()),
            text(&session.job_id),
            text(&title.plugin_key),
            text(&title.account_id),
        ],
    )))
}

/// Records offer `upload_id`'s store download in its account's pace ledger
/// without committing the offer: for a take whose acquire wrote the copy
/// and then failed, which the library holds all the same.
///
/// # Errors
///
/// Returns an error when a read or the write fails.
pub async fn record_offer_download(store: &LibraryStore, upload_id: &str) -> Result<()> {
    let Some(session) = load_upload(store, upload_id).await? else {
        return Ok(());
    };
    if let Some(statement) = offer_download(store, &session).await? {
        let now = stamp(Utc::now());
        batch::execute_host_batch(
            store,
            request(
                &format!("node-offer-download:{upload_id}:{now}"),
                vec![statement],
            ),
        )
        .await?;
    }
    Ok(())
}

/// True when an open offer of `holding_id` in `job_id` was granted after
/// the one created at `ours` (`(created_at, upload_id)`, compared as
/// [`open_offer`] orders grants): that newer grant supersedes it.
///
/// A job's uploads are compared whichever node holds them, since a job's
/// lease may move between nodes and its newest holder's grant wins. Every
/// branch shares the catalog item ([`bookclerk_node_proto::CATALOG_ITEM`]),
/// so for it only `node_id`'s own uploads are compared.
///
/// # Errors
///
/// Returns an error when the read fails.
async fn newer_grant_open(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    holding_id: &str,
    ours: (&str, &str),
) -> Result<bool> {
    let mut query = node_upload_sessions::Entity::find()
        .filter(node_upload_sessions::Column::JobId.eq(job_id))
        .filter(node_upload_sessions::Column::HoldingId.eq(holding_id))
        .filter(node_upload_sessions::Column::State.eq(STATE_OPEN));
    if job_id == bookclerk_node_proto::CATALOG_ITEM {
        query = query.filter(node_upload_sessions::Column::NodeId.eq(node_id));
    }
    Ok(query
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .iter()
        .any(|row| (row.created_at.as_str(), row.upload_id.as_str()) > ours))
}

/// Maps a stored row onto the session.
fn session_from_model(row: node_upload_sessions::Model) -> Result<UploadSession> {
    let manifest: Manifest = serde_json::from_str(&row.manifest_json)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("offer manifest decode: {err}")))?;
    let received: BTreeSet<usize> = serde_json::from_str(&row.received_json)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("offer receipts decode: {err}")))?;
    Ok(UploadSession {
        upload_id: row.upload_id,
        node_id: row.node_id,
        job_id: row.job_id,
        generation: row.lease_generation,
        receiving_node_id: row.receiving_node_id,
        holding_id: row.holding_id,
        files: manifest.offer,
        received,
        state: row.state,
        catalog_digest: manifest.catalog_digest,
        catalog_edition: manifest.catalog_edition,
    })
}

/// Loads one upload by id.
///
/// # Errors
///
/// Returns an error when the read fails or the row is malformed.
pub async fn load_upload(store: &LibraryStore, upload_id: &str) -> Result<Option<UploadSession>> {
    node_upload_sessions::Entity::find_by_id(upload_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .map(session_from_model)
        .transpose()
}

/// The upload `token` opens: `upload_id`'s row when the token's hash
/// matches, the token has not expired, and the upload is still open, or
/// (with `allow_settled`) settled: committed, aborted or being discarded,
/// so a commit can still read how its offer ended.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn authorize_upload(
    store: &LibraryStore,
    upload_id: &str,
    token: &str,
    allow_settled: bool,
) -> Result<Option<UploadSession>> {
    if token.is_empty() || token.len() > 128 {
        return Ok(None);
    }
    let Some(row) = node_upload_sessions::Entity::find_by_id(upload_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    if row.token_hash != crate::hash_token(token) {
        return Ok(None);
    }
    let unexpired = DateTime::parse_from_rfc3339(&row.expires_at)
        .is_ok_and(|expires| expires.with_timezone(&Utc) > Utc::now());
    let usable = row.state == STATE_OPEN || allow_settled;
    if !unexpired || !usable {
        return Ok(None);
    }
    session_from_model(row).map(Some)
}

/// True while the upload's fence is the job's live lease for its node and
/// the node is still trusted with the job.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn upload_fence_live(store: &LibraryStore, session: &UploadSession) -> Result<bool> {
    if session.is_catalog() {
        return super::branch_catalog::catalog_fence_live(
            store,
            &session.node_id,
            session.generation,
        )
        .await;
    }
    let fence = remote_job_fence(&session.node_id, &session.job_id, session.generation);
    let Some(job) = fenced_job(store, &fence).await? else {
        return Ok(false);
    };
    node_may_claim_job(store, &session.node_id, Claimant::Remote, &job).await
}

/// Records that the receiving node kept file `index` aside and extends the
/// offer's token. Answers false when the offer is no longer open (it was
/// aborted meanwhile: the caller deletes the file it just kept).
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn record_upload_file(
    store: &LibraryStore,
    upload_id: &str,
    index: usize,
) -> Result<bool> {
    for _ in 0..8 {
        let Some(row) = node_upload_sessions::Entity::find_by_id(upload_id.to_string())
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(false);
        };
        if row.state != STATE_OPEN {
            return Ok(false);
        }
        let mut received: BTreeSet<usize> = serde_json::from_str(&row.received_json)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("upload receipts decode: {err}")))?;
        if !received.insert(index) {
            return Ok(true);
        }
        let next = serde_json::to_string(&received)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("upload receipts encode: {err}")))?;
        // An accepted file passed the fence check, so the token is extended.
        let updated = node_upload_sessions::Entity::update_many()
            .col_expr(
                node_upload_sessions::Column::ReceivedJson,
                sea_orm::sea_query::Expr::value(next),
            )
            .col_expr(
                node_upload_sessions::Column::ExpiresAt,
                sea_orm::sea_query::Expr::value(stamp(
                    Utc::now() + Duration::seconds(UPLOAD_TOKEN_TTL_SECS),
                )),
            )
            .filter(node_upload_sessions::Column::UploadId.eq(upload_id))
            .filter(node_upload_sessions::Column::State.eq(STATE_OPEN))
            .filter(node_upload_sessions::Column::ReceivedJson.eq(row.received_json))
            .exec(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        if updated.rows_affected == 1 {
            return Ok(true);
        }
    }
    Err(LibraryError::Unavailable(
        "upload receipts kept changing".into(),
    ))
}

/// Aborts an open offer (its fence was lost, it was superseded, or its
/// take was refused). Answers the session as it stood when this call
/// aborted it, its receipts final (no file is recorded on an aborted
/// offer), so the receiving node can delete every file it kept aside;
/// `None` when it was not open.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn abort_upload(store: &LibraryStore, upload_id: &str) -> Result<Option<UploadSession>> {
    for _ in 0..8 {
        let Some(row) = node_upload_sessions::Entity::find_by_id(upload_id.to_string())
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        if row.state != STATE_OPEN {
            return Ok(None);
        }
        // An upload that received files waits for its receiving node to
        // delete them; one that received none is done.
        let next = if row.received_json == "[]" {
            STATE_ABORTED
        } else {
            STATE_DISCARDING
        };
        // Compare-and-swap on the receipts, so the answer lists every file
        // recorded before the abort.
        let updated = node_upload_sessions::Entity::update_many()
            .col_expr(
                node_upload_sessions::Column::State,
                sea_orm::sea_query::Expr::value(next),
            )
            .filter(node_upload_sessions::Column::UploadId.eq(upload_id))
            .filter(node_upload_sessions::Column::State.eq(STATE_OPEN))
            .filter(node_upload_sessions::Column::ReceivedJson.eq(row.received_json.clone()))
            .exec(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        if updated.rows_affected == 1 {
            let mut session = session_from_model(row)?;
            session.state = next.into();
            return Ok(Some(session));
        }
    }
    Err(LibraryError::Unavailable(
        "upload receipts kept changing".into(),
    ))
}

/// Marks an aborted upload's files on its receiving node deleted: a
/// `discarding` upload becomes `aborted`. Called by the receiving node once
/// it has deleted (or found it cannot ever reach) what the upload had
/// received; a no-op for any other state.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn mark_discarded(store: &LibraryStore, upload_id: &str) -> Result<()> {
    node_upload_sessions::Entity::update_many()
        .col_expr(
            node_upload_sessions::Column::State,
            sea_orm::sea_query::Expr::value(STATE_ABORTED),
        )
        .filter(node_upload_sessions::Column::UploadId.eq(upload_id))
        .filter(node_upload_sessions::Column::State.eq(STATE_DISCARDING))
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(())
}

/// The uploads `receiving_node_id` should sweep (#292), at most
/// [`UPLOAD_SWEEP_BATCH`]: each open upload it receives whose fence is no
/// longer live ([`upload_fence_live`]: the Host vanished mid-title and its
/// lease ran out or moved, so no further file, commit, renewal or finish
/// will arrive), and each upload aborted elsewhere whose files it still
/// holds (`discarding`). The caller aborts the first ([`abort_upload`]) and
/// deletes the files of both, then marks them done ([`mark_discarded`]).
/// An open job upload whose fence is still live is left alone, however
/// long it has been idle: its job may still send the rest. A catalog
/// offer's fence has no lease to run out (it lasts until the branch's next
/// catalog session), so an open catalog offer whose token expired is swept
/// too: the branch stopped renewing it and can send nothing more, so its
/// staged files would otherwise wait for the next session. The caller
/// leaves alone one whose take is still running.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn uploads_to_sweep(
    store: &LibraryStore,
    receiving_node_id: &str,
) -> Result<Vec<UploadSession>> {
    // Read in pages the database plugin's result limits allow.
    let rows = crate::store::keyset::read_keyset_limit(
        store,
        node_upload_sessions::Entity::find()
            .filter(node_upload_sessions::Column::ReceivingNodeId.eq(receiving_node_id))
            .filter(node_upload_sessions::Column::State.is_in([STATE_OPEN, STATE_DISCARDING])),
        &[
            node_upload_sessions::Column::CreatedAt,
            node_upload_sessions::Column::UploadId,
        ],
        crate::store::keyset::KeyOrder::Ascending,
        UPLOAD_SWEEP_SCAN,
    )
    .await?;
    let mut out = Vec::new();
    for row in rows {
        let token_expired = DateTime::parse_from_rfc3339(&row.expires_at)
            .map_or(true, |expires| expires.with_timezone(&Utc) <= Utc::now());
        let session = session_from_model(row)?;
        let abandoned_offer = session.is_catalog() && token_expired;
        if session.state == STATE_OPEN
            && !abandoned_offer
            && upload_fence_live(store, &session).await?
        {
            continue;
        }
        out.push(session);
        if out.len() >= UPLOAD_SWEEP_BATCH {
            break;
        }
    }
    Ok(out)
}

/// Aborts every open upload of `job_id` that `keep` selects; answers the
/// aborted sessions ([`abort_upload`]).
async fn abort_matching(
    store: &LibraryStore,
    job_id: &str,
    keep: impl Fn(&node_upload_sessions::Model) -> bool,
) -> Result<Vec<UploadSession>> {
    let rows = node_upload_sessions::Entity::find()
        .filter(node_upload_sessions::Column::JobId.eq(job_id))
        .filter(node_upload_sessions::Column::State.eq(STATE_OPEN))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let mut aborted = Vec::new();
    for row in rows.into_iter().filter(|row| keep(row)) {
        if let Some(session) = abort_upload(store, &row.upload_id).await? {
            aborted.push(session);
        }
    }
    Ok(aborted)
}

/// Aborts every open upload `node_id` was granted under the job's lease
/// generation `generation` (the job finished or its fence was lost, so
/// none of them can commit); answers the aborted sessions.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn abort_job_uploads(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
) -> Result<Vec<UploadSession>> {
    abort_matching(store, job_id, |row| {
        row.node_id == node_id && row.lease_generation == generation
    })
    .await
}

/// Extends the token of every open upload `node_id` holds under the job's
/// lease generation `generation`, after that lease was renewed; answers
/// how many were extended.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn extend_job_uploads(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
) -> Result<u64> {
    let expires_at = stamp(Utc::now() + Duration::seconds(UPLOAD_TOKEN_TTL_SECS));
    let updated = node_upload_sessions::Entity::update_many()
        .col_expr(
            node_upload_sessions::Column::ExpiresAt,
            sea_orm::sea_query::Expr::value(expires_at),
        )
        .filter(node_upload_sessions::Column::NodeId.eq(node_id))
        .filter(node_upload_sessions::Column::JobId.eq(job_id))
        .filter(node_upload_sessions::Column::LeaseGeneration.eq(generation))
        .filter(node_upload_sessions::Column::State.eq(STATE_OPEN))
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(updated.rows_affected)
}
