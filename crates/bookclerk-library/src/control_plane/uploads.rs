//! Streamed uploads from a Branch node (H-4 design, section 6; decision 4).
//!
//! An acquire a Host runs returns its files to the owner as streams: the
//! Host asks for an upload of one title ([`grant_upload`]), streams each
//! declared file to the owner's upload endpoint, and commits the title
//! ([`commit_upload`]). The shared node streams every file straight on to
//! its output destinations; nothing is staged on the owner, and this
//! module stores only the upload's bookkeeping (`node_upload_sessions`).
//!
//! The upload is bound to the job's fence: it is granted only under the
//! live lease of a node still trusted with the job, every file and the
//! commit are accepted only while that holds ([`upload_fence_live`]), and
//! the commit is one canonical batch whose every statement is gated on the
//! job still running under that fence and the node's credential still
//! being live, so a fence lost at any point before the commit leaves the
//! library untouched. A title's commit marks the title acquired and
//! publishes its `book_acquired` event. Only the job's closing upload (no
//! title, no files) completes the job, and only once the owner itself finds
//! no title of the job left unacquired ([`job_titles`]); what the Host
//! claims about its own progress is never enough.
//!
//! An aborted upload ([`abort_upload`], [`abort_job_uploads`]) answers the
//! session as it stood, so the receiving node can delete every copy it had
//! already received: files stream straight to the destinations, so there
//! is no staging to drop instead.
//!
//! The bearer token is 32 random bytes; only its hash
//! ([`crate::hash_token`]) is stored, and the plaintext travels to the Host
//! sealed to its box key, never as frame text. It is accepted for
//! [`UPLOAD_TOKEN_TTL_SECS`] past the latest extension: the grant, each
//! accepted file ([`record_upload_file`]) and each renewal of the job's
//! lease ([`extend_job_uploads`]). Nothing extends it once the fence is
//! lost, and a lost fence refuses every file and the commit regardless.

use std::collections::BTreeSet;

use base64::Engine as _;
use bookclerk_node_proto::{OfferedFile, UploadFile, MAX_UPLOAD_FILES};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore as _;
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::batch::{self, exec, request, text};
use super::job_routing::{job_plugin_keys, JobClaimLimits};
use super::remote_work::{fenced_job, held_job_permits, remote_job_fence};
use super::semaphore::release_permits;
use super::trust::{
    accounts_named_as, accounts_owned_by, node_may_claim_job, node_trust, Claimant, NodeTrust,
};
use crate::entities::{edition_acquisitions, node_upload_sessions};
use crate::error::{LibraryError, Result};
use crate::models::{is_downloadable, AcquireStatus, JobRecord};
use crate::models::{JobKind, JobState};
use crate::store::acquire_state_sql::{announced_key_binds, lock_edition_row, ANNOUNCED_KEY};
use crate::store::event_outbox::{
    book_acquired_spec, prepare_publish_domain_event, AcquireEventTitle,
};
use crate::store::{AcquireTitle, EditionFile, FileOwner, FileProbe, FileRole, LibraryStore};

/// How long a granted upload's token is accepted past its latest
/// extension (the grant, an accepted file, or a renewal of the job's
/// lease).
pub const UPLOAD_TOKEN_TTL_SECS: i64 = 60 * 60;

/// Session state: files may still arrive.
const STATE_OPEN: &str = "open";
/// Session state: the title was committed.
pub(super) const STATE_COMMITTED: &str = "committed";
/// Session state: abandoned (superseded, failed, or its fence lost), and
/// nothing of it is left on the receiving node.
const STATE_ABORTED: &str = "aborted";
/// Session state: abandoned with files on the receiving node still to
/// delete. Only the receiving node can reach its own destinations, so it
/// deletes them ([`uploads_to_sweep`]) and then marks the upload aborted
/// ([`mark_discarded`]), wherever the abort ran (#292).
const STATE_DISCARDING: &str = "discarding";

/// How many uploads one sweep ([`uploads_to_sweep`]) answers.
pub const UPLOAD_SWEEP_BATCH: usize = 64;

/// How many open or discarding uploads one sweep reads, oldest first, to
/// find those to answer: well under the smallest guest result-row cap.
/// Uploads still live are skipped, so a node receiving more open uploads
/// than this at once sweeps the rest once older ones commit or end.
const UPLOAD_SWEEP_SCAN: u64 = 256;

/// The declared files of an upload, as stored in `manifest_json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    /// The receiving shared node's destination ids when the upload was
    /// granted, the primary first.
    #[serde(default)]
    destinations: Vec<String>,
    /// Each of `destinations`' configuration revision at grant, in the
    /// same order (#313); empty for an upload granted before they were
    /// pinned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    destination_revisions: Vec<i64>,
    /// Every file, in upload order.
    files: Vec<UploadFile>,
    /// Storage key of the title's companion PDF, when one is uploaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pdf_key: Option<String>,
    /// For a branch's catalog upload: the title's manifest digest at grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_digest: Option<String>,
    /// For a branch's catalog upload: the edition (`editions.id`) the
    /// holding's listing sold at grant, whose keys the upload claimed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_edition: Option<String>,
    /// True when the upload replaces its edition's copy with a better one
    /// ([`upload_upgrades_edition`]): its files are staged beside their
    /// keys and moved into place only at the commit
    /// ([`UploadSession::write_key`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    upgrade: bool,
    /// For a Host's copy offer ([`grant_copy_offer`]): what each file is.
    /// `files` then names no copy: the files are kept aside on the
    /// receiving node and taken through its own acquire at the commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offer: Option<Vec<OfferedFile>>,
}

/// In a [`TitleNames::part_patterns`] pattern: one or more characters of a
/// file name (no `/`), where a part or chapter title goes. Storage keys
/// hold no control character, so the marker never clashes with one.
pub const UPLOAD_NAME_WILDCARD: char = '\u{1}';

/// In a [`TitleNames::part_patterns`] pattern: one or more ASCII digits,
/// where a part or chapter number goes.
pub const UPLOAD_NUMBER_WILDCARD: char = '\u{2}';

/// One output destination of the receiving shared node an upload is
/// granted for, with where the title may be written there.
///
/// The owner computes the scope itself, from its own library row of the
/// granted title and that destination's naming options, exactly as a local
/// acquire would name the title; the Host's keys are never trusted to say
/// where a title belongs. A folder only this title's files use admits any
/// key below it; a folder several titles share (or the destination's
/// root) admits only the title's own planned names ([`TitleNames`]), so a
/// Host trusted with one title cannot claim another title's file there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadDestination {
    /// The destination's id (`local`, `s3`).
    pub id: String,
    /// The folders the title's files may be written under on this
    /// destination: a key must lie below one of them. An empty folder is
    /// the destination's root and admits only top-level keys. Empty means
    /// nothing may be written there.
    pub title_folders: Vec<String>,
    /// The title's planned names, when its folder is shared with other
    /// titles (or is the root): every key must then also be one of them.
    /// `None` when the folder is the title's own.
    pub title_names: Option<TitleNames>,
    /// The destination's instance document revision on the receiving node
    /// at grant. The grant records it, and the receiving node writes no
    /// further file and refuses the commit (`destinations_changed`) once
    /// the destination runs another, so a moved root or bucket never
    /// splits a title across two backends (#313).
    pub config_revision: i64,
}

/// One output destination of the receiving shared node as a grant pins
/// it: its id and the instance document revision its guest runs
/// ([`UploadDestination::config_revision`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantedDestination {
    /// The destination's id (`local`, `s3`).
    pub id: String,
    /// The instance document revision its guest was opened with.
    pub config_revision: i64,
}

impl GrantedDestination {
    /// A destination `id` at `config_revision`.
    #[must_use]
    pub fn new(id: impl Into<String>, config_revision: i64) -> Self {
        Self {
            id: id.into(),
            config_revision,
        }
    }
}

impl UploadDestination {
    /// True when `key` lies in this destination's scope for the title.
    #[must_use]
    pub fn admits(&self, key: &str) -> bool {
        let in_folder = self.title_folders.iter().any(|folder| {
            if folder.is_empty() {
                !key.contains('/')
            } else {
                key.strip_prefix(folder.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .is_some_and(|rest| !rest.is_empty())
            }
        });
        in_folder
            && self
                .title_names
                .as_ref()
                .is_none_or(|names| names.admits(key))
    }

    /// True when `key` may be the title's primary audio key here: in scope
    /// ([`Self::admits`]), named as audio (an audio extension, the
    /// [`FileRole::Audio`] that [`FileRole::for_key`] gives it) and, in a
    /// shared folder, one of the title's planned audio keys
    /// ([`TitleNames::admits_audio`]). The extension may differ from the
    /// planned one, since a better copy may change the format (#314).
    #[must_use]
    pub fn admits_primary(&self, key: &str) -> bool {
        FileRole::for_key(key, None) == FileRole::Audio
            && self.admits(key)
            && self
                .title_names
                .as_ref()
                .is_none_or(|names| names.admits_audio(key))
    }
}

/// The names a title's acquire writes on one destination, as the owner
/// plans them, all without their extension.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TitleNames {
    /// The planned audio key of a single-file acquire (one per folder
    /// variant).
    pub audio_stems: Vec<String>,
    /// Part and chapter keys, with [`UPLOAD_NAME_WILDCARD`] and
    /// [`UPLOAD_NUMBER_WILDCARD`] where the source's part or chapter title
    /// and number go: those are not known before the acquire runs.
    pub part_patterns: Vec<String>,
}

impl TitleNames {
    /// True when `stem` is one of the title's audio keys without its
    /// extension: its single-file stem, or a part or chapter.
    fn names_audio_stem(&self, stem: &str) -> bool {
        let text: Vec<char> = stem.chars().collect();
        self.audio_stems.iter().any(|planned| planned == stem)
            || self.part_patterns.iter().any(|pattern| {
                let pattern: Vec<char> = pattern.chars().collect();
                pattern_matches(&pattern, &text)
            })
    }

    /// True when `key` is one of the title's audio keys with any extension
    /// (a replacement of higher quality may change it) or a sidecar of one:
    /// the audio stem, a `.` and any suffix (`.cue`, `.jpg`, `.pdf`,
    /// `.chapters.flat.json`, `.m4b.bookclerk-meta.json`).
    #[must_use]
    pub fn admits(&self, key: &str) -> bool {
        sidecar_stems(key).any(|stem| self.names_audio_stem(stem))
    }

    /// True when `key` is one of the title's audio keys with any extension.
    #[must_use]
    pub fn admits_audio(&self, key: &str) -> bool {
        file_stem_key(key).is_some_and(|stem| self.names_audio_stem(stem))
    }
}

/// True when `text` matches `pattern`, whose [`UPLOAD_NAME_WILDCARD`]
/// stands for one or more characters other than `/` and whose
/// [`UPLOAD_NUMBER_WILDCARD`] for one or more ASCII digits; every other
/// character matches itself. A pattern holds a wildcard or two, and keys
/// are short, so plain backtracking is enough.
fn pattern_matches(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((&wildcard, rest))
            if wildcard == UPLOAD_NAME_WILDCARD || wildcard == UPLOAD_NUMBER_WILDCARD =>
        {
            let fits = |c: &char| {
                if wildcard == UPLOAD_NAME_WILDCARD {
                    *c != '/'
                } else {
                    c.is_ascii_digit()
                }
            };
            let run = text.iter().take_while(|c| fits(c)).count();
            (1..=run).any(|taken| pattern_matches(rest, &text[taken..]))
        }
        Some((literal, rest)) => text.first() == Some(literal) && pattern_matches(rest, &text[1..]),
    }
}

/// What a Host asks to upload for one title.
#[derive(Debug, Clone, Copy)]
pub struct UploadGrantRequest<'a> {
    /// The title's holding (`holdings.id`): an account holding for a job
    /// upload, the node holding for a branch's catalog upload. Empty for the
    /// job's closing upload, which carries no files and only completes the
    /// job.
    pub holding_id: &'a str,
    /// Storage key of the title's primary audio file on the primary
    /// destination (one of `files`' copies there).
    pub primary_key: &'a str,
    /// Storage key of the companion PDF on the primary destination (one of
    /// `files`' copies there), when uploaded.
    pub pdf_key: Option<&'a str>,
    /// Every file, in upload order.
    pub files: &'a [UploadFile],
    /// The receiving shared node's output destinations, the primary first,
    /// each with the title's key scope there. Each must receive at least
    /// one file and every copy must name one of them and lie in its scope,
    /// so each destination is written only under the title's own keys (a
    /// closing upload passes none).
    pub destinations: &'a [UploadDestination],
}

/// Outcome of [`grant_upload`].
pub enum UploadGrant {
    /// The upload is open.
    Granted {
        /// Upload id.
        upload_id: String,
        /// The bearer token (zeroized on drop; seal it before it leaves
        /// the process).
        token: Zeroizing<String>,
        /// When the token stops being accepted unless extended.
        expires_at: DateTime<Utc>,
        /// Earlier open uploads of the same title by the same job, aborted
        /// by this grant, as they stood; the receiving node deletes what
        /// each had received.
        superseded: Vec<UploadSession>,
    },
    /// The fence no longer owns the job, or the node is no longer trusted
    /// with it.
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

/// One open upload, as the upload endpoint sees it.
#[derive(Debug, Clone)]
pub struct UploadSession {
    /// Upload id.
    pub upload_id: String,
    /// Branch node it was granted to.
    pub node_id: String,
    /// Acquire job.
    pub job_id: String,
    /// Lease generation it is bound to.
    pub generation: i64,
    /// Shared node that receives the files.
    pub receiving_node_id: String,
    /// The title's holding (`holdings.id`; empty for the job's closing
    /// upload).
    pub holding_id: String,
    /// Storage key of the primary audio file.
    pub primary_key: String,
    /// Storage key of the companion PDF, when uploaded.
    pub pdf_key: Option<String>,
    /// The receiving node's destination ids at grant, the primary first;
    /// the files are written only while the node still has exactly these.
    pub destinations: Vec<String>,
    /// Each of [`Self::destinations`]' configuration revision at grant, in
    /// the same order ([`UploadDestination::config_revision`]); empty for
    /// an upload granted before revisions were pinned.
    pub destination_revisions: Vec<i64>,
    /// The declared files.
    pub files: Vec<UploadFile>,
    /// Indexes of the files every destination has.
    pub received: BTreeSet<usize>,
    /// `open`, `committed` or `aborted`.
    pub state: String,
    /// For a branch's catalog upload ([`Self::is_catalog`]): the title's
    /// manifest digest at grant.
    pub catalog_digest: Option<String>,
    /// For a branch's catalog upload: the edition the holding's listing
    /// sold at grant. The upload writes under that edition's keys, so it
    /// is recorded as delivered only while the listing still sells it.
    pub catalog_edition: Option<String>,
    /// True when the upload replaces its edition's copy with a better one
    /// (#300): each file is written under its staged key
    /// ([`Self::write_key`]) and moved onto its granted key only when the
    /// upload commits, so an upload that never commits leaves the copy it
    /// would have replaced as it was.
    pub upgrade: bool,
    /// For a Host's copy offer ([`grant_copy_offer`]): what each file is,
    /// in [`Self::files`] order. The files are kept aside on the receiving
    /// node, not written to destinations, and the commit takes them through
    /// the library's own acquire.
    pub offer: Option<Vec<OfferedFile>>,
}

impl UploadSession {
    /// Where the receiving node writes the copy granted at `key`: `key`
    /// itself, or for a better copy of the edition ([`Self::upgrade`]) a
    /// staged key beside it, unique to this upload, that the commit moves
    /// onto `key` ([`Self::staged_key`]).
    #[must_use]
    pub fn write_key<'a>(&self, key: &'a str) -> std::borrow::Cow<'a, str> {
        if self.upgrade {
            std::borrow::Cow::Owned(self.staged_key(key))
        } else {
            std::borrow::Cow::Borrowed(key)
        }
    }

    /// The staged key of the copy granted at `key`: `key` with a suffix
    /// naming this upload. It ends in no audio, PDF or sidecar extension
    /// of the title, and no other upload writes it.
    #[must_use]
    pub fn staged_key(&self, key: &str) -> String {
        format!("{key}.bookclerk-staged-{}", self.upload_id)
    }

    /// True for a branch's catalog upload, bound to the node's catalog
    /// fence instead of a job's.
    #[must_use]
    pub fn is_catalog(&self) -> bool {
        self.job_id == bookclerk_node_proto::CATALOG_ITEM
    }

    /// True once every declared file was received.
    #[must_use]
    pub fn complete(&self) -> bool {
        (0..self.files.len()).all(|index| self.received.contains(&index))
    }
}

/// Outcome of [`commit_upload`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadCommit {
    /// The title is committed (now or by an earlier identical commit).
    Committed {
        /// The job is finished.
        job_completed: bool,
    },
    /// The fence was lost before the commit; nothing was written.
    Lost,
    /// Not allowed (the reason is stable).
    Refused(&'static str),
}

/// How the job's closing upload completes it.
#[derive(Debug, Clone, Copy)]
pub struct UploadFinish<'a> {
    /// Outcome text recorded as the job's progress.
    pub detail: &'a str,
    /// Whether the receiving node acquires podcast episodes (its
    /// `library.download_episodes`); an episode it would skip does not
    /// keep the job open.
    pub download_episodes: bool,
}

/// RFC 3339 text with nanoseconds (unique enough to mark one commit).
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

/// A fresh bearer token: 32 random bytes, base64url.
fn mint_token() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    rand::rngs::OsRng.fill_bytes(bytes.as_mut_slice());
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

/// True when the acquire `job` still has a title whose audio is not
/// acquired on its edition (an episode counts only with
/// `download_episodes`).
async fn job_titles_remaining(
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
    }))
}

/// Checks the declared files: well formed, every copy on one of the
/// receiving node's destinations and inside the granted title's key scope
/// there ([`UploadDestination::admits`]), unique keys per destination,
/// every destination written, and the primary (and PDF) among the primary
/// destination's copies. A closing upload (no title) declares none.
pub(super) fn manifest_problem(req: &UploadGrantRequest<'_>) -> Option<&'static str> {
    if req.holding_id.is_empty() {
        return (!req.files.is_empty() || req.pdf_key.is_some()).then_some("invalid_manifest");
    }
    if req.files.is_empty() || req.files.len() > MAX_UPLOAD_FILES {
        return Some("invalid_manifest");
    }
    let Some(primary) = req.destinations.first() else {
        return Some("no_destination");
    };
    let known: BTreeSet<&str> = req.destinations.iter().map(|d| d.id.as_str()).collect();
    if known.len() != req.destinations.len() {
        return Some("invalid_manifest");
    }
    let scope = |id: &str| req.destinations.iter().find(|d| d.id == id);
    let mut keys = BTreeSet::new();
    for file in req.files {
        if !file.is_well_formed() {
            return Some("invalid_manifest");
        }
        for copy in &file.copies {
            let Some(destination) = scope(copy.destination.as_str()) else {
                return Some("destinations_changed");
            };
            if !destination.admits(&copy.key) {
                return Some("key_out_of_scope");
            }
            if !keys.insert((copy.destination.as_str(), copy.key.as_str())) {
                return Some("invalid_manifest");
            }
        }
    }
    let written: BTreeSet<&str> = keys.iter().map(|(destination, _)| *destination).collect();
    if written != known {
        return Some("destinations_changed");
    }
    let on_primary = |key: &str| keys.contains(&(primary.id.as_str(), key));
    if !on_primary(req.primary_key) || req.pdf_key.is_some_and(|key| !on_primary(key)) {
        return Some("invalid_manifest");
    }
    // The primary is the title's own audio, not merely a name in scope (a
    // sidecar's); in a shared folder, one of its planned audio keys.
    if !primary.admits_primary(req.primary_key) {
        return Some("key_out_of_scope");
    }
    None
}

/// What the sender states about `file`'s audio ([`UploadFile::probe`] and
/// its media type), as the library stores a probe; `None` when it states
/// nothing usable.
fn stated_probe(file: &UploadFile) -> Option<FileProbe> {
    let (stated, content_type) = (file.probe.as_ref()?, file.content_type.as_ref()?);
    let probe = FileProbe {
        content_type: content_type.clone(),
        bitrate_kbps: stated.bitrate_kbps,
        lossless: stated.lossless,
        source_store: stated.source_store.clone(),
    };
    probe.is_well_formed().then_some(probe)
}

/// True when the upload replaces the library's copy of `edition_id` with a
/// better one (#300): its primary audio key on the primary destination is
/// already a recorded file of that edition, the library knows what that
/// copy is (its probe), and the upload states a probe that is better
/// ([`FileProbe::is_better_than`]: lossless over lossy, then the higher
/// bitrate). The upload may then take over every key of the edition,
/// whoever wrote it; an equal or worse copy, or one the library cannot
/// compare, leaves the edition's files to their writers.
///
/// The replacement is in place, under the copy's own primary key, so the
/// edition's acquisition record still names its audio. It lands only at
/// the commit: the files are staged beside their keys until then
/// ([`UploadSession::write_key`]), and the claim keeps each existing
/// record describing the file still there, so an upload that never commits
/// leaves the copy and what the library knows of it unchanged. The stated
/// probe is
/// trusted as the protocol trusts it ([`bookclerk_node_proto::UploadProbe`]):
/// the sender is a node trusted with the title, and the probe decides only
/// which of two copies of one edition is kept.
///
/// # Errors
///
/// Returns an error when a read fails.
pub(super) async fn upload_upgrades_edition(
    store: &LibraryStore,
    edition_id: &str,
    req: &UploadGrantRequest<'_>,
) -> Result<bool> {
    let Some(primary) = req.destinations.first() else {
        return Ok(false);
    };
    let Some(stated) = req
        .files
        .iter()
        .find(|file| {
            file.copies
                .iter()
                .any(|copy| copy.destination == primary.id && copy.key == req.primary_key)
        })
        .and_then(stated_probe)
    else {
        return Ok(false);
    };
    let held = store.edition_file(&primary.id, req.primary_key).await?;
    if !held.is_some_and(|held| held.owner == FileOwner::Edition(edition_id.to_string())) {
        return Ok(false);
    }
    Ok(store
        .edition_file_probe(&primary.id, req.primary_key)
        .await?
        .is_some_and(|recorded| stated.is_better_than(&recorded)))
}

/// Key probes per read of [`claims_another_titles_key`]: each binds once on
/// both key columns, well under the smallest guest bind cap.
const KEY_PROBES_PER_READ: usize = 32;

/// The title a job upload writes for ([`claims_another_titles_key`]): the
/// edition whose keys it may hold, and the account holding it writes as.
#[derive(Debug, Clone, Copy)]
pub(super) struct OwnTitle<'a> {
    /// The holding's edition.
    pub edition_id: &'a str,
    /// The account holding (`holdings.id`).
    pub holding_id: &'a str,
    /// True when the upload replaces the edition's copy with a better one
    /// ([`upload_upgrades_edition`]): every key of the edition is then its
    /// own to replace, whichever holding or acquire wrote it (#300).
    pub upgrade: bool,
}

/// True when a copy of `files` would land on a file another library title
/// already has: an edition's recorded audio or PDF key
/// (`edition_acquisitions`), or a sidecar of that audio (the same file
/// stem with any further extension, such as its cover, `.cue` or chapter
/// JSON). Every copy is checked, on every destination: these columns do
/// not say which destination they were written on (rows that predate their
/// `edition_files` record are known only here), so a match on any
/// destination is refused, failing closed. The destination-scoped record
/// of every file an edition wrote is checked by `claim_upload_keys`.
///
/// `own` is the title whose keys are the uploader's own: its edition's
/// audio or PDF key counts as its own only while that holding is the one
/// that acquired it (another account's holding of the same edition shares
/// its files but is not this node's to replace), or when the upload is a
/// better copy of the edition ([`OwnTitle::upgrade`]). A catalog upload passes
/// `None`: every recorded key is another title's.
///
/// Only the keys that could match are read, so the read stays small (and
/// under the guest's result-row cap) however many titles are acquired: a
/// key that matches a copy exactly or as its sidecar starts with the
/// copy's name up to its first `.` and that `.` (a `LIKE` prefix; `%` or
/// `_` in it, or SQLite's case folding, only widen it, and storage keys
/// carry no `\`), or equals a copy without one. The exact rules then run
/// on what was read.
///
/// # Errors
///
/// Returns an error when a read fails.
pub(super) async fn claims_another_titles_key(
    store: &LibraryStore,
    own: Option<OwnTitle<'_>>,
    files: &[UploadFile],
) -> Result<bool> {
    let copies: BTreeSet<&str> = files
        .iter()
        .flat_map(|file| &file.copies)
        .map(|copy| copy.key.as_str())
        .collect();
    let mut prefixes = BTreeSet::new();
    let mut whole = BTreeSet::new();
    for key in &copies {
        // Every longer stem of `key` extends its first one with a `.`, so
        // the first stem's prefix covers them all (and `key` itself).
        match sidecar_stems(key).next() {
            Some(stem) => prefixes.insert(format!("{stem}.%")),
            None => whole.insert(*key),
        };
    }
    let probes: Vec<sea_orm::Condition> = prefixes
        .into_iter()
        .map(|prefix| {
            sea_orm::Condition::any()
                .add(edition_acquisitions::Column::StorageKey.like(prefix.as_str()))
                .add(edition_acquisitions::Column::PdfStorageKey.like(prefix.as_str()))
        })
        .chain(whole.into_iter().map(|key| {
            sea_orm::Condition::any()
                .add(edition_acquisitions::Column::StorageKey.eq(key))
                .add(edition_acquisitions::Column::PdfStorageKey.eq(key))
        }))
        .collect();
    let mine = |edition: &str, holding: Option<&str>| {
        own.is_some_and(|own| {
            own.edition_id == edition && (own.upgrade || holding == Some(own.holding_id))
        })
    };
    let mut exact = BTreeSet::new();
    let mut stems = BTreeSet::new();
    for chunk in probes.chunks(KEY_PROBES_PER_READ) {
        let any = chunk
            .iter()
            .cloned()
            .fold(sea_orm::Condition::any(), |all, probe| all.add(probe));
        let others = edition_acquisitions::Entity::find()
            .select_only()
            .column(edition_acquisitions::Column::EditionId)
            .column(edition_acquisitions::Column::StorageKey)
            .column(edition_acquisitions::Column::HoldingId)
            .column(edition_acquisitions::Column::PdfStorageKey)
            .column(edition_acquisitions::Column::PdfHoldingId)
            .filter(any)
            .into_model::<AcquiredKeys>()
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        for row in others {
            let audio = row
                .storage_key
                .filter(|_| !mine(&row.edition_id, Some(&row.holding_id)));
            let pdf = row
                .pdf_storage_key
                .filter(|_| !mine(&row.edition_id, row.pdf_holding_id.as_deref()));
            for key in audio.into_iter().chain(pdf) {
                if let Some(stem) = file_stem_key(&key) {
                    stems.insert(stem.to_string());
                }
                exact.insert(key);
            }
        }
    }
    Ok(copies
        .iter()
        .any(|key| exact.contains(*key) || sidecar_stems(key).any(|stem| stems.contains(stem))))
}

/// An edition's acquired audio and PDF keys and the holdings that wrote
/// them, read by column name (#854).
#[derive(Debug, sea_orm::FromQueryResult)]
struct AcquiredKeys {
    /// `edition_acquisitions.edition_id`.
    edition_id: String,
    /// The audio object's key, when stored.
    storage_key: Option<String>,
    /// The holding whose acquire wrote the audio.
    holding_id: String,
    /// The companion PDF's key, when stored.
    pdf_storage_key: Option<String>,
    /// The holding whose acquire wrote the PDF.
    pdf_holding_id: Option<String>,
}

/// How many times [`claim_upload_keys`] claims one key whose record keeps
/// changing under it before it refuses the grant.
const CLAIM_ATTEMPTS: usize = 4;

/// One key a grant claimed for its upload, and who held it before.
struct ClaimedKey<'a> {
    /// The destination the key is on.
    destination: &'a str,
    /// The storage key.
    key: &'a str,
    /// Its record before the claim; `None` when it was unrecorded.
    prior: Option<EditionFile>,
}

/// The upload a grant claims keys for ([`claim_upload_keys`]).
#[derive(Clone, Copy)]
struct UploadClaim<'a> {
    /// The account holding of a job upload, or the node holding of a
    /// catalog upload.
    holding_id: &'a str,
    /// The edition the claimed keys are recorded under.
    owner: &'a FileOwner,
    /// Whether this is a branch's catalog upload rather than a job's.
    catalog: bool,
    /// Whether the upload replaces the edition's copy with a better one
    /// ([`upload_upgrades_edition`]), so it may take over any key of its
    /// edition, whoever wrote it.
    upgrade: bool,
    /// The upload's primary audio key, which gives each file its role.
    primary: &'a str,
    /// The upload recorded as each claimed key's writer.
    upload_id: &'a str,
}

/// Claims every copy of `files` of the upload's title (`holding_id`) for its
/// `owner` with `upload_id` as its writer
/// ([`LibraryStore::claim_edition_file`]); answers false as soon as one is
/// a key another edition holds on that destination (one its acquire wrote,
/// or another edition's upload claimed), so a folder several titles share
/// never lets one overwrite another's chapter, part or sidecar files.
/// `primary` is the upload's primary audio key, which gives each file its
/// role ([`FileRole::for_key`]). `holding_id` is the account holding of
/// a job upload, or the node holding of a catalog upload (`catalog`); a Host
/// job's upload of a book may take over keys a catalog upload wrote, as an
/// acquire on this node would.
///
/// Every key claimed (or possibly claimed, when a write fails) is pushed
/// onto `claimed` with its prior record, so a grant that is then refused or
/// fails gives them back ([`release_upload_keys`]).
///
/// # Errors
///
/// Returns an error when a read or write fails.
async fn claim_upload_keys<'a>(
    store: &LibraryStore,
    upload: &UploadClaim<'_>,
    files: &'a [UploadFile],
    claimed: &mut Vec<ClaimedKey<'a>>,
) -> Result<bool> {
    let UploadClaim {
        holding_id,
        owner,
        catalog,
        upgrade,
        primary,
        upload_id,
    } = *upload;
    // Collected first: an iterator adapter held across the awaits below
    // would keep the future from being `Send`.
    let mut copies: Vec<(&'a UploadFile, &'a bookclerk_node_proto::FileCopy)> = Vec::new();
    for file in files {
        copies.extend(file.copies.iter().map(|copy| (file, copy)));
    }
    // An upload takes over its edition's keys only from uploads of its
    // own title ([`LibraryStore::claim_edition_file`]).
    'copies: for (file, copy) in copies {
        let role = FileRole::for_key(&copy.key, Some(primary));
        let mut prior = store.edition_file(&copy.destination, &copy.key).await?;
        // A claim fails when another title holds the key, or when the
        // record changed since it was read; only the latter is retried.
        for _ in 0..CLAIM_ATTEMPTS {
            claimed.push(ClaimedKey {
                destination: &copy.destination,
                key: &copy.key,
                prior: prior.clone(),
            });
            if store
                .claim_edition_file(
                    &copy.destination,
                    &copy.key,
                    owner,
                    upload_id,
                    role,
                    Some(file.sha256.as_str()),
                    prior.as_ref(),
                    holding_id,
                    catalog,
                    upgrade,
                )
                .await?
            {
                continue 'copies;
            }
            // A refused claim changed nothing.
            claimed.pop();
            let now = store.edition_file(&copy.destination, &copy.key).await?;
            if now == prior {
                return Ok(false);
            }
            prior = now;
        }
        return Ok(false);
    }
    Ok(true)
}

/// Stores the probes a committed upload stated for its audio files on the
/// rows it wrote ([`LibraryStore::set_uploaded_file_probe`]), so the
/// library knows what copy it holds without reading the files back. A
/// better copy's rows first drop what they said of the copy it replaced
/// ([`LibraryStore::describe_uploaded_file`]).
///
/// Done once the upload is committed, when every file has arrived whole:
/// an open or aborted upload's rows stay unprobed. A file with no probe or
/// no media type, a copy that is not audio, and a key a later write has
/// since claimed are left alone. The manifest was checked at the grant, so
/// a probe the store would still refuse is skipped, not an error: the
/// commit has already happened and does not depend on it.
///
/// # Errors
///
/// Returns an error when a read or write fails.
async fn store_committed_probes(store: &LibraryStore, upload_id: &str) -> Result<()> {
    let Some(session) = load_upload(store, upload_id).await? else {
        return Ok(());
    };
    if session.upgrade {
        // The better copy is in place now: its rows still described the
        // copy it replaced ([`LibraryStore::claim_edition_file`]).
        for file in &session.files {
            for copy in &file.copies {
                store
                    .describe_uploaded_file(&copy.destination, &copy.key, upload_id, &file.sha256)
                    .await?;
            }
        }
    }
    for file in &session.files {
        let Some(probe) = stated_probe(file) else {
            continue;
        };
        for copy in &file.copies {
            match FileRole::for_key(&copy.key, Some(&session.primary_key)) {
                FileRole::Audio | FileRole::Part | FileRole::Chapter => {}
                FileRole::Pdf
                | FileRole::Cover
                | FileRole::Sidecar
                | FileRole::Transcript
                | FileRole::Epub => continue,
            }
            store
                .set_uploaded_file_probe(&copy.destination, &copy.key, upload_id, &probe)
                .await?;
        }
    }
    Ok(())
}

/// Gives back every key in `claimed` that `upload_id` still holds, newest
/// first, to whoever held it before ([`LibraryStore::release_edition_file`]).
///
/// # Errors
///
/// Returns an error when a write fails.
async fn release_upload_keys(
    store: &LibraryStore,
    upload_id: &str,
    claimed: &[ClaimedKey<'_>],
) -> Result<()> {
    for claim in claimed.iter().rev() {
        store
            .release_edition_file(
                claim.destination,
                claim.key,
                upload_id,
                claim.prior.as_ref(),
            )
            .await?;
    }
    Ok(())
}

/// Undoes a grant refused or failed after its session row was inserted:
/// gives back the keys it claimed and aborts the row. Best effort, logged:
/// a key not given back stays recorded for this (now aborted) upload of
/// its own title, which every later claim of that title takes over.
async fn undo_grant(store: &LibraryStore, upload_id: &str, claimed: &[ClaimedKey<'_>]) {
    if let Err(err) = release_upload_keys(store, upload_id, claimed).await {
        tracing::warn!(upload_id, error = %err, "could not give back a refused upload's keys");
    }
    if let Err(err) = abort_upload(store, upload_id).await {
        tracing::warn!(upload_id, error = %err, "could not abort a refused upload");
    }
}

/// How many keys an upload of `session`'s title was granted: every copy of
/// every declared file (unique per destination, [`manifest_problem`]).
pub(super) fn granted_key_count(session: &UploadSession) -> u64 {
    session
        .files
        .iter()
        .map(|file| file.copies.len() as u64)
        .sum()
}

/// True while `session` still holds every key it was granted: each is
/// still recorded for its title with this upload as the latest writer.
/// A closing upload holds none and always answers true.
///
/// # Errors
///
/// Returns an error when the read fails.
pub(super) async fn upload_holds_its_keys(
    store: &LibraryStore,
    session: &UploadSession,
) -> Result<bool> {
    if session.holding_id.is_empty() {
        return Ok(true);
    }
    Ok(store.count_edition_files_by(&session.upload_id).await? == granted_key_count(session))
}

/// True while every key `session` holds is recorded under the edition
/// its title's listing resolves to now ([`LibraryStore::file_owner_of_holding`]).
/// A rescan that moved the listing to another edition, or left the title
/// unresolved, since the grant answers false: the commit is then refused
/// (`edition_changed`) and the Host's next attempt is granted against the
/// title's current edition (#688).
///
/// # Errors
///
/// Returns an error when a read fails.
async fn upload_keys_follow_edition(store: &LibraryStore, session: &UploadSession) -> Result<bool> {
    let Some(owner) = store.file_owner_of_holding(&session.holding_id).await? else {
        return Ok(false);
    };
    Ok(store
        .count_edition_files_by_owner(&session.upload_id, &owner)
        .await?
        == granted_key_count(session))
}

/// True while `key` on `destination` is still `session`'s own: its
/// recorded latest writer is this upload (an upload id is unique, and
/// claims keys for its own title only). A later upload of the title, an
/// acquire run on this node, or another title may have written the key
/// since; the receiving node then leaves the file alone when it cleans up
/// after `session`, so a stale abort never deletes a replacement's file.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn upload_owns_key(
    store: &LibraryStore,
    session: &UploadSession,
    destination: &str,
    key: &str,
) -> Result<bool> {
    Ok(store
        .edition_file(destination, key)
        .await?
        .is_some_and(|file| file.writer == session.upload_id))
}

/// `key` without its file name's last extension (`A/T/T.m4b` → `A/T/T`);
/// `None` when the file name has none.
fn file_stem_key(key: &str) -> Option<&str> {
    let name_at = key.rfind('/').map_or(0, |at| at + 1);
    key[name_at..]
        .rfind('.')
        .filter(|&dot| dot > 0)
        .map(|dot| &key[..name_at + dot])
}

/// Every audio stem `key` would be a sidecar of: `key` cut at each `.` of
/// its file name (`A/T/T.chapters.flat.json` → `A/T/T`, `A/T/T.chapters`,
/// `A/T/T.chapters.flat`).
fn sidecar_stems(key: &str) -> impl Iterator<Item = &str> {
    let name_at = key.rfind('/').map_or(0, |at| at + 1);
    key[name_at..]
        .match_indices('.')
        .filter(|&(dot, _)| dot > 0)
        .map(move |(dot, _)| &key[..name_at + dot])
}

/// Opens an upload of one title of the acquire job `node_id` holds at
/// `generation`, to be received by `receiving_node_id`.
///
/// Granted only when all of these hold: the fence is the job's live lease
/// for this node and the node is still trusted with the job; the job is an
/// acquire; the title exists, is one of the job's plugins and accounts (and
/// the job's title, when it names one), and for a Host trusted only with
/// its owner's accounts is one of that user's; and the manifest is well
/// formed, every key inside the title's own scope on its destination
/// ([`UploadDestination`]) and none another title's: neither another
/// title's recorded audio, PDF or audio sidecar (`claims_another_titles_key`)
/// nor any key recorded for another title on that destination
/// (`claim_upload_keys`, which then claims every key for this upload). An
/// earlier open upload of the same title by the same job is aborted: the
/// newest grant wins, and one overtaken by a newer grant of the title
/// while it was being made is refused (`superseded`) instead. A
/// grant refused or failed once claiming began claims nothing in the end:
/// the session row is inserted first and aborted again, and every key
/// claimed goes back to its prior holder (`undo_grant`).
///
/// # Errors
///
/// Returns an error when a read or the insert fails.
pub async fn grant_upload(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
    receiving_node_id: &str,
    req: &UploadGrantRequest<'_>,
) -> Result<UploadGrant> {
    if let Some(reason) = manifest_problem(req) {
        return Ok(UploadGrant::Refused(reason));
    }
    let job = match grantable_job(store, node_id, job_id, generation).await? {
        Ok(job) => job,
        Err(refusal) => return Ok(refusal),
    };
    if !req.holding_id.is_empty() {
        let title = match grantable_title(store, node_id, &job, req.holding_id).await? {
            Ok(title) => title,
            Err(refusal) => return Ok(refusal),
        };
        // Only the title's own keys: the edition's files another account's
        // holding acquired are not this node's to replace.
        let upgrade = upload_upgrades_edition(store, &title.edition_id, req).await?;
        // Another account's title of the edition was committed since the
        // plan (two hosts, or two plans, raced for one edition): the files
        // are in the library already, so the host counts this title as
        // shared instead of failing it on the edition's keys (#689). A
        // better copy still replaces them.
        if title.status == AcquireStatus::Acquired && !title.acquired_here() && !upgrade {
            return Ok(UploadGrant::Refused("edition_acquired"));
        }
        let own = OwnTitle {
            edition_id: &title.edition_id,
            holding_id: &title.holding_id,
            upgrade,
        };
        if claims_another_titles_key(store, Some(own), req.files).await? {
            return Ok(UploadGrant::Refused("key_of_another_title"));
        }
        return open_upload_session(
            store,
            node_id,
            job_id,
            generation,
            receiving_node_id,
            req,
            OpenAs::Job {
                copy: if upgrade {
                    EditionCopy::Better
                } else {
                    EditionCopy::Shared
                },
            },
        )
        .await;
    }
    open_upload_session(
        store,
        node_id,
        job_id,
        generation,
        receiving_node_id,
        req,
        OpenAs::Job {
            copy: EditionCopy::Shared,
        },
    )
    .await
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
/// The job, its fence and the title are checked as [`grant_upload`] checks
/// them. Unlike an upload, the offer names no storage key here: the
/// receiving node keeps the streamed files aside and, at the commit, takes
/// them through the library's own acquire, which names, writes and records
/// them as a store download. So nothing is claimed at grant, and an offer
/// of a title whose edition the library already holds is refused
/// (`edition_acquired`), which the Host counts as shared, as it does for an
/// upload.
///
/// The newest grant of a title wins, as for uploads: an earlier open offer
/// or upload of the title in the job is superseded and answered in
/// `superseded`, so the receiving node drops what it received.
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
    let upload_files: Vec<UploadFile> = files
        .iter()
        .map(|file| UploadFile {
            copies: Vec::new(),
            size: file.size,
            sha256: file.sha256.clone(),
            content_type: file.content_type.clone(),
            probe: file.probe.clone(),
        })
        .collect();
    let manifest = serde_json::to_string(&Manifest {
        files: upload_files,
        offer: Some(files.to_vec()),
        ..Manifest::default()
    })
    .map_err(|err| LibraryError::Other(anyhow::anyhow!("upload manifest encode: {err}")))?;
    let upload_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let token = mint_token();
    let now = Utc::now();
    let expires_at = now + Duration::seconds(UPLOAD_TOKEN_TTL_SECS);
    node_upload_sessions::Entity::insert(node_upload_sessions::ActiveModel {
        upload_id: Set(upload_id.clone()),
        token_hash: Set(crate::hash_token(&token)),
        node_id: Set(node_id.to_string()),
        job_id: Set(job_id.to_string()),
        lease_generation: Set(generation),
        receiving_node_id: Set(receiving_node_id.to_string()),
        holding_id: Set(holding_id.to_string()),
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
    // As for uploads (`open_upload_session`): this grant supersedes the
    // title's earlier ones in the job, and gives way to a later one.
    let created = stamp(now);
    let ours = (created.as_str(), upload_id.as_str());
    let superseded = match abort_matching(store, job_id, |row| {
        row.holding_id == holding_id && (row.created_at.as_str(), row.upload_id.as_str()) < ours
    })
    .await
    {
        Ok(superseded) => superseded,
        Err(err) => {
            undo_grant(store, &upload_id, &[]).await;
            return Err(err);
        }
    };
    match newer_grant_open(store, node_id, job_id, holding_id, ours).await {
        Ok(false) => {}
        Ok(true) => {
            undo_grant(store, &upload_id, &[]).await;
            return Ok(UploadGrant::Refused("superseded"));
        }
        Err(err) => {
            undo_grant(store, &upload_id, &[]).await;
            return Err(err);
        }
    }
    tracing::info!(
        node_id,
        job_id,
        fence = generation,
        upload_id = %upload_id,
        holding_id,
        files = files.len(),
        "granted a host's copy offer"
    );
    Ok(UploadGrant::Granted {
        upload_id,
        token,
        expires_at,
        superseded,
    })
}

/// Marks the offered copy `upload_id` committed once the receiving node's
/// acquire took it into the library, while the job's fence is still live.
///
/// The acquire already recorded the title, so a fence lost meanwhile does
/// not undo it: the library holds the copy as its own. The upload is then
/// only left open for the sweep, which deletes what was kept aside. The
/// commit also records the branch's store download in its account's pace
/// ledger (`account_downloads`), in the same batch, as an upload's does,
/// and records it even when the session was aborted meanwhile, since the
/// acquire already made the download.
///
/// # Returns
///
/// [`UploadCommit::Committed`] (never completing the job: only the closing
/// upload does), [`UploadCommit::Lost`] when the fence is gone, or
/// [`UploadCommit::Refused`] when the upload is not an open offer.
///
/// # Errors
///
/// Returns an error when a read or write fails.
pub async fn commit_copy_offer(store: &LibraryStore, upload_id: &str) -> Result<UploadCommit> {
    let Some(session) = load_upload(store, upload_id).await? else {
        return Ok(UploadCommit::Refused("unknown_upload"));
    };
    if session.offer.is_none() {
        return Ok(UploadCommit::Refused("not_an_offer"));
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
        statements.push(exec(
            "UPDATE node_upload_sessions SET state = 'committed', committed_at = ? \
              WHERE upload_id = ? AND state = 'open'",
            vec![text(&now), text(upload_id)],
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
            return Ok(UploadCommit::Committed {
                job_completed: false,
            });
        }
    }
    // Not committed by this call: answer as the session stands now.
    let state = load_upload(store, upload_id)
        .await?
        .map(|again| again.state);
    Ok(match state.as_deref() {
        Some(STATE_COMMITTED) => UploadCommit::Committed {
            job_completed: false,
        },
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

/// How a copy an upload delivers compares with the edition's copy in the
/// library ([`upload_upgrades_edition`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditionCopy {
    /// Better: it may replace the edition's files, whoever wrote them.
    Better,
    /// Not known to be better: the edition's files stay with their writers.
    Shared,
}

/// What [`open_upload_session`] opens.
#[derive(Debug, Clone, Copy)]
pub(super) enum OpenAs<'a> {
    /// A job's upload of one title (or its closing upload).
    Job {
        /// How its copy compares with the edition's.
        copy: EditionCopy,
    },
    /// A branch's catalog upload of a title it shares.
    Catalog {
        /// The title's manifest digest at grant.
        digest: &'a str,
    },
}

/// Inserts an open upload (its token hashed) after an earlier open upload
/// of the same title under the same job (or catalog) is aborted, and
/// answers the grant. The caller checked the fence and the title; the
/// manifest is checked here.
///
/// # Errors
///
/// Returns an error when a write fails.
pub(super) async fn open_upload_session(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
    receiving_node_id: &str,
    req: &UploadGrantRequest<'_>,
    open_as: OpenAs<'_>,
) -> Result<UploadGrant> {
    if let Some(reason) = manifest_problem(req) {
        return Ok(UploadGrant::Refused(reason));
    }
    let (catalog_digest, upgrade) = match open_as {
        OpenAs::Job { copy } => (None, copy == EditionCopy::Better),
        OpenAs::Catalog { digest } => (Some(digest), false),
    };
    let catalog = job_id == bookclerk_node_proto::CATALOG_ITEM;
    // A holding's keys are its edition's, an account holding's or a node
    // holding's alike. Resolved before the row goes in, so a catalog upload
    // records the edition whose keys it claims.
    let owner = if req.holding_id.is_empty() {
        None
    } else {
        let Some(owner) = store.file_owner_of_holding(req.holding_id).await? else {
            return Ok(UploadGrant::Refused("unresolved_title"));
        };
        Some(owner)
    };
    let catalog_edition = match (&owner, catalog) {
        (Some(FileOwner::Edition(edition)), true) => Some(edition.clone()),
        (Some(FileOwner::Edition(_)) | None, _) => None,
    };
    let reserved_edition = catalog_edition.clone();
    let manifest = serde_json::to_string(&Manifest {
        destinations: if req.holding_id.is_empty() {
            Vec::new()
        } else {
            req.destinations.iter().map(|d| d.id.clone()).collect()
        },
        destination_revisions: if req.holding_id.is_empty() {
            Vec::new()
        } else {
            req.destinations.iter().map(|d| d.config_revision).collect()
        },
        files: req.files.to_vec(),
        pdf_key: req.pdf_key.map(str::to_string),
        catalog_digest: catalog_digest.map(str::to_string),
        catalog_edition,
        upgrade,
        offer: None,
    })
    .map_err(|err| LibraryError::Other(anyhow::anyhow!("upload manifest encode: {err}")))?;
    let upload_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let token = mint_token();
    let now = Utc::now();
    let expires_at = now + Duration::seconds(UPLOAD_TOKEN_TTL_SECS);
    // The row goes in before any key is claimed, so a claim always names
    // an upload that exists, even when this grant stops half way (no one
    // holds the token before it returns, so the open row is unusable until
    // then). A refused or failed claim gives back what this grant claimed
    // and aborts the row (`undo_grant`).
    let row = node_upload_sessions::ActiveModel {
        upload_id: Set(upload_id.clone()),
        token_hash: Set(crate::hash_token(&token)),
        node_id: Set(node_id.to_string()),
        job_id: Set(job_id.to_string()),
        lease_generation: Set(generation),
        receiving_node_id: Set(receiving_node_id.to_string()),
        holding_id: Set(req.holding_id.to_string()),
        primary_key: Set(req.primary_key.to_string()),
        manifest_json: Set(manifest),
        received_json: Set("[]".into()),
        state: Set(STATE_OPEN.into()),
        created_at: Set(stamp(now)),
        expires_at: Set(stamp(expires_at)),
        committed_at: Set(None),
    };
    node_upload_sessions::Entity::insert(row)
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let mut claimed = Vec::new();
    if let Some(owner) = &owner {
        match claim_upload_keys(
            store,
            &UploadClaim {
                holding_id: req.holding_id,
                owner,
                catalog,
                upgrade,
                primary: req.primary_key,
                upload_id: &upload_id,
            },
            req.files,
            &mut claimed,
        )
        .await
        {
            Ok(true) => {}
            Ok(false) => {
                undo_grant(store, &upload_id, &claimed).await;
                return Ok(UploadGrant::Refused("key_of_another_title"));
            }
            Err(err) => {
                undo_grant(store, &upload_id, &claimed).await;
                return Err(err);
            }
        }
    }
    // A catalog title's edition is delivered once. The caller checked
    // that no other writer holds audio for it, but two branches can pass
    // that check for one edition at the same moment under different keys,
    // where no key claim conflicts. Each grant therefore checks again now
    // that its own claims are committed: of two overlapping grants, the
    // later check always sees the other's claims, so at most one goes on
    // (on an exact tie both are refused, and each branch asks again on
    // its next delivery pass).
    if let Some(edition) = &reserved_edition {
        match super::branch_catalog::edition_has_other_audio(
            store,
            node_id,
            edition,
            req.holding_id,
        )
        .await
        {
            Ok(false) => {}
            Ok(true) => {
                undo_grant(store, &upload_id, &claimed).await;
                return Ok(UploadGrant::Refused("edition_has_files"));
            }
            Err(err) => {
                undo_grant(store, &upload_id, &claimed).await;
                return Err(err);
            }
        }
    }
    // The newest grant of a title wins. This one supersedes only the
    // title's uploads granted before it (by creation stamp, then id), once
    // it holds the title's keys, so their cleanup leaves the files it is
    // about to write; a grant of the title made after this one supersedes
    // this one instead (`newer_grant_open`), so two overlapping grants
    // never abort each other.
    //
    // A job's grants supersede across nodes: when its lease moves from one
    // node to another, the new holder's grant replaces the old holder's
    // still-open upload of the same title. Every branch shares the catalog
    // item, so a catalog grant supersedes only its own node's uploads.
    let created = stamp(now);
    let ours = (created.as_str(), upload_id.as_str());
    let superseded = match abort_matching(store, job_id, |row| {
        (!catalog || row.node_id == node_id)
            && row.holding_id == req.holding_id
            && (row.created_at.as_str(), row.upload_id.as_str()) < ours
    })
    .await
    {
        Ok(superseded) => superseded,
        Err(err) => {
            undo_grant(store, &upload_id, &claimed).await;
            return Err(err);
        }
    };
    match newer_grant_open(store, node_id, job_id, req.holding_id, ours).await {
        Ok(false) => {}
        Ok(true) => {
            undo_grant(store, &upload_id, &claimed).await;
            return Ok(UploadGrant::Refused("superseded"));
        }
        Err(err) => {
            undo_grant(store, &upload_id, &claimed).await;
            return Err(err);
        }
    }
    // An older grant still claiming when this one claimed may have taken
    // a key back since (the same title's claims succeed for either); with
    // it aborted now, this grant claims its keys once more.
    if let (Some(owner), false) = (&owner, superseded.is_empty()) {
        match claim_upload_keys(
            store,
            &UploadClaim {
                holding_id: req.holding_id,
                owner,
                catalog,
                upgrade,
                primary: req.primary_key,
                upload_id: &upload_id,
            },
            req.files,
            &mut claimed,
        )
        .await
        {
            Ok(true) => {}
            Ok(false) => {
                tracing::warn!(upload_id = %upload_id, superseded = superseded.len(), "a key was taken by another title while an upload was granted; the superseded uploads' files stay");
                undo_grant(store, &upload_id, &claimed).await;
                return Ok(UploadGrant::Refused("key_of_another_title"));
            }
            Err(err) => {
                undo_grant(store, &upload_id, &claimed).await;
                return Err(err);
            }
        }
    }
    tracing::info!(
        node_id,
        job_id,
        fence = generation,
        upload_id = %upload_id,
        holding_id = req.holding_id,
        files = req.files.len(),
        "granted a host upload"
    );
    Ok(UploadGrant::Granted {
        upload_id,
        token,
        expires_at,
        superseded,
    })
}

/// True when an open upload of `holding_id` in `job_id` was granted after
/// the one created at `ours` (`(created_at, upload_id)`, compared as
/// [`grant_upload`] orders grants): that newer grant supersedes it.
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
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("upload manifest decode: {err}")))?;
    let received: BTreeSet<usize> = serde_json::from_str(&row.received_json)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("upload receipts decode: {err}")))?;
    Ok(UploadSession {
        upload_id: row.upload_id,
        node_id: row.node_id,
        job_id: row.job_id,
        generation: row.lease_generation,
        receiving_node_id: row.receiving_node_id,
        holding_id: row.holding_id,
        primary_key: row.primary_key,
        pdf_key: manifest.pdf_key,
        destinations: manifest.destinations,
        destination_revisions: manifest.destination_revisions,
        files: manifest.files,
        received,
        state: row.state,
        catalog_digest: manifest.catalog_digest,
        catalog_edition: manifest.catalog_edition,
        upgrade: manifest.upgrade,
        offer: manifest.offer,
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
/// matches, the token has not expired, and the upload was neither aborted
/// nor (unless `allow_committed`) committed.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn authorize_upload(
    store: &LibraryStore,
    upload_id: &str,
    token: &str,
    allow_committed: bool,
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
    let usable = row.state == STATE_OPEN || (allow_committed && row.state == STATE_COMMITTED);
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

/// Records that file `index` reached every destination and extends the
/// upload's token. Answers false when the upload is no longer open (it was
/// aborted meanwhile: the caller deletes the copies it just wrote).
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

/// Aborts an open upload (its fence was lost, its commit was refused for
/// a lost fence, or the destinations changed). Answers the session as it
/// stood when this call aborted it, its receipts final (no file is
/// recorded on an aborted upload), so the receiving node can delete every
/// copy it received; `None` when it was not open.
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
/// An open upload whose fence is still live is left alone, however long
/// it has been idle: its job may still send the rest.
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
        let session = session_from_model(row)?;
        if session.state == STATE_OPEN && upload_fence_live(store, &session).await? {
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

/// The answer to a commit of an upload already committed (a repeat, or a
/// concurrent identical commit that landed first), keeping that result.
///
/// When the job is finished, any semaphore permit `node_id` still holds
/// for it is given back: the commit that completed it may have failed
/// before its own release, and a repeat must not leave the slots held
/// until they expire. Releasing is idempotent (a permit already given back
/// matches no row).
///
/// # Errors
///
/// Returns an error when a read or a release fails.
async fn already_committed(
    store: &LibraryStore,
    node_id: &str,
    job_id: &str,
    limits: JobClaimLimits,
) -> Result<UploadCommit> {
    let Some(job) = store
        .get_job(job_id)
        .await?
        .filter(|job| job.state == JobState::Succeeded)
    else {
        return Ok(UploadCommit::Committed {
            job_completed: false,
        });
    };
    let (permits, _) = held_job_permits(store, node_id, &job, limits).await?;
    release_permits(store, &permits).await?;
    Ok(UploadCommit::Committed {
        job_completed: true,
    })
}

/// The trust half of a commit's gate, as SQL with its binds: the node is
/// still trusted the way [`node_trust`] reads it, checked in the same
/// statement that commits, so an owning user disabled or demoted, or an
/// account unlinked, after the preflight leaves the library untouched
/// (credential revocation is gated separately).
///
/// The node is a shared node, or its owning user is active and either
/// privileged (`owner`, `administrator`) or, for a title (`account`, its
/// `(plugin_key, account_id)`), a `host` or `member` still linked to the
/// title's store account. The closing upload (`account` is `None`) carries
/// no title, so an active user of a known role suffices there.
pub(super) fn commit_trust_gate(
    node_id: &str,
    account: Option<(&str, &str)>,
) -> (String, Vec<bookclerk_plugin_abi::DbValue>) {
    let (account_sql, mut account_binds) = match account {
        Some((plugin_key, account_id)) => (
            "EXISTS (SELECT 1 FROM account_links \
               WHERE account_links.plugin_key = ? AND account_links.account_id = ? \
                 AND account_links.identity_id IN (SELECT portal_identities.id \
                   FROM portal_identities WHERE portal_identities.user_id = users.id))",
            vec![text(plugin_key), text(account_id)],
        ),
        None => ("1 = 1", Vec::new()),
    };
    let sql = format!(
        "EXISTS (SELECT 1 FROM nodes WHERE nodes.node_id = ? AND (nodes.kind = 'shared' \
           OR EXISTS (SELECT 1 FROM users WHERE users.id = nodes.owner_user_id \
             AND users.status = 'active' \
             AND (users.role IN ('owner', 'administrator') \
               OR (users.role IN ('host', 'member') AND {account_sql})))))"
    );
    let mut binds = vec![text(node_id)];
    binds.append(&mut account_binds);
    (sql, binds)
}

/// Commits an upload whose every file was received.
///
/// A title's upload marks the title acquired under its primary key (and
/// its PDF, when uploaded) and publishes `book_acquired`; it never
/// completes the job, so `finish` must be `None`. The job's closing upload
/// (no title) must carry `finish`, and completes the job with its detail
/// as progress and gives its semaphore permits back, but only when no
/// title of the job is left unacquired and the job's cancel was not
/// requested; otherwise it is refused (`titles_remaining`,
/// `job_cancelled`) and nothing is written.
///
/// One canonical batch, every statement gated on the upload still being
/// open, the job still running under this upload's unexpired fence, the node's
/// credential still being live, the node still trusted with the title
/// (`commit_trust_gate`), and the upload still holding every key it was
/// granted (`upload_holds_its_keys`); trust and the keys are also
/// re-checked just before. A key another title or an acquire took since
/// the grant refuses the commit (`key_taken`) and records nothing. A repeat
/// of a commit that already landed answers [`UploadCommit::Committed`]
/// again without writing. A title's commit also records the store
/// download in its account's pace ledger (`account_downloads`), in the same
/// batch.
///
/// # Errors
///
/// Returns an error when a read or the batch fails.
pub async fn commit_upload(
    store: &LibraryStore,
    upload_id: &str,
    finish: Option<UploadFinish<'_>>,
    limits: JobClaimLimits,
) -> Result<UploadCommit> {
    // An offered copy is taken by the receiving node's acquire and
    // committed by [`commit_copy_offer`]; its files name no key to commit.
    if load_upload(store, upload_id)
        .await?
        .is_some_and(|session| session.offer.is_some())
    {
        return Ok(UploadCommit::Refused("not_an_upload"));
    }
    let outcome = commit_upload_checked(store, upload_id, finish, limits).await?;
    if matches!(outcome, UploadCommit::Committed { .. }) {
        store_committed_probes(store, upload_id).await?;
    }
    Ok(outcome)
}

/// Each destination the upload wrote the title's primary audio file to,
/// with that file's key there: the copies of the file whose key on some
/// destination is the session's primary key.
fn primary_copies(session: &UploadSession) -> Vec<(&str, &str)> {
    session
        .files
        .iter()
        .find(|file| {
            file.copies
                .iter()
                .any(|copy| copy.key == session.primary_key)
        })
        .map(|file| {
            file.copies
                .iter()
                .map(|copy| (copy.destination.as_str(), copy.key.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

/// [`commit_upload`] without the probes: every check, and the batch that
/// commits the title.
///
/// # Errors
///
/// As [`commit_upload`].
async fn commit_upload_checked(
    store: &LibraryStore,
    upload_id: &str,
    finish: Option<UploadFinish<'_>>,
    limits: JobClaimLimits,
) -> Result<UploadCommit> {
    let Some(session) = load_upload(store, upload_id).await? else {
        return Ok(UploadCommit::Refused("unknown_upload"));
    };
    if session.state == STATE_COMMITTED {
        if session.is_catalog() {
            return Ok(UploadCommit::Committed {
                job_completed: false,
            });
        }
        return already_committed(store, &session.node_id, &session.job_id, limits).await;
    }
    if session.state != STATE_OPEN {
        return Ok(UploadCommit::Refused("upload_aborted"));
    }
    if !session.complete() {
        return Ok(UploadCommit::Refused("files_missing"));
    }
    if session.is_catalog() {
        return super::branch_catalog::commit_catalog_upload(store, &session).await;
    }
    let fence = remote_job_fence(&session.node_id, &session.job_id, session.generation);
    let Some(job) = fenced_job(store, &fence).await? else {
        return Ok(UploadCommit::Lost);
    };
    if !node_may_claim_job(store, &session.node_id, Claimant::Remote, &job).await? {
        return Ok(UploadCommit::Lost);
    }
    // A key another title (or an acquire) took since the grant is not
    // recorded for this one; the batch re-checks this in its gate. Checked
    // only once the fence is known live, so a lost fence answers `Lost`
    // (and the receiving node discards the upload) whatever its keys.
    if !upload_holds_its_keys(store, &session).await? {
        return Ok(UploadCommit::Refused("key_taken"));
    }
    // The keys were claimed under the edition the title resolved to at the
    // grant; a rescan may have moved it since. The batch re-checks this.
    if !session.holding_id.is_empty() && !upload_keys_follow_edition(store, &session).await? {
        return Ok(UploadCommit::Refused("edition_changed"));
    }
    // The owner decides the job's success itself.
    match (session.holding_id.is_empty(), finish) {
        (false, Some(_)) => return Ok(UploadCommit::Refused("not_a_closing_upload")),
        (true, None) => return Ok(UploadCommit::Refused("closing_upload_must_finish")),
        (true, Some(_)) if job.cancel_requested => {
            // A cancelled job never succeeds; the Host's failure report
            // then ends it cancelled.
            return Ok(UploadCommit::Refused("job_cancelled"));
        }
        (true, Some(finish)) => {
            if job_titles_remaining(store, &session.node_id, &job, finish.download_episodes).await?
            {
                return Ok(UploadCommit::Refused("titles_remaining"));
            }
        }
        (false, None) => {}
    }
    let title = if session.holding_id.is_empty() {
        None
    } else {
        let Some(title) = store.acquire_title_of_holding(&session.holding_id).await? else {
            return Ok(UploadCommit::Refused("unknown_title"));
        };
        Some(title)
    };
    let now = stamp(Utc::now());
    let gate_sql = "EXISTS (SELECT 1 FROM node_upload_sessions \
                     WHERE upload_id = ? AND state = 'committed' AND committed_at = ?)";
    let gate = || vec![text(upload_id), text(&now)];
    let (trust_sql, trust_binds) = commit_trust_gate(
        &session.node_id,
        title
            .as_ref()
            .map(|t| (t.plugin_key.as_str(), t.account_id.as_str())),
    );
    // The lease must not have run out (compared as the reclaim and the
    // job-secret handoff compare it), not only still name this fence.
    let lease_now = Utc::now().to_rfc3339();
    let mut binds = vec![
        text(&now),
        text(upload_id),
        text(&fence.job_id),
        text(&fence.owner),
        batch::int(fence.generation),
        text(&lease_now),
        text(&session.node_id),
    ];
    binds.extend(trust_binds);
    // A title's upload still holds every key it was granted: each is
    // recorded with this upload as its latest writer (the keys are unique,
    // and an upload claims for its own title only, so the count says all
    // of them). Gated in the same
    // statement, so a key taken between the check above and the batch is
    // never recorded as this title's. The closing upload holds none.
    let keys_sql = if session.holding_id.is_empty() {
        "1 = 1"
    } else {
        let granted = i64::try_from(granted_key_count(&session)).unwrap_or(i64::MAX);
        binds.extend([
            text(upload_id),
            batch::int(granted),
            text(upload_id),
            text(&session.holding_id),
            batch::int(granted),
        ]);
        // Every key is still recorded under the edition the title sells
        // now: a rescan that moved the title's listing to another edition
        // (or left it unresolved) since the grant refuses the commit, so a
        // title is never marked acquired over files filed under an edition
        // it no longer has (#688).
        "(SELECT COUNT(*) FROM edition_files WHERE writer = ?) = ? \
           AND (SELECT COUNT(*) FROM edition_files WHERE writer = ? \
                  AND owner_kind = 'edition' AND owner_id IN \
                    (SELECT store_listings.edition_id FROM store_listings \
                      WHERE store_listings.id IN (SELECT holdings.listing_id \
                        FROM holdings WHERE holdings.id = ?))) = ?"
    };
    // A title's commit takes the edition row's lock before anything else,
    // as every acquire state writer does
    // (`acquire_state_sql::lock_edition_row`), so the session commit below
    // checks the job's fence after any wait on that lock and the title
    // writes decide against the last writer's commit.
    let mut statements = Vec::new();
    if let Some(title) = &title {
        let (lock_sql, lock_binds) = lock_edition_row(&title.edition_id);
        statements.push(exec(&lock_sql, lock_binds));
    }
    let commit_index = statements.len();
    statements.push(exec(
        &format!(
            "UPDATE node_upload_sessions SET state = 'committed', committed_at = ? \
              WHERE upload_id = ? AND state = 'open' \
                AND EXISTS (SELECT 1 FROM jobs WHERE id = ? AND state = 'running' \
                             AND lease_owner = ? AND lease_generation = ? \
                             AND lease_expires_at > ?) \
                AND EXISTS (SELECT 1 FROM node_credentials \
                             WHERE node_id = ? AND revoked_at IS NULL) \
                AND {trust_sql} \
                AND {keys_sql}"
        ),
        binds,
    ));
    if let Some(title) = &title {
        // The title's store download counts toward its account's pace, in
        // the same batch as the commit so the two never part. Hosts never
        // run paced acquires (`claimant_may_run`), so the row is a person's.
        // The id is the upload's, and the gate holds only for the statement
        // batch that committed it, so a repeated commit records nothing.
        let mut binds = vec![
            text(&format!("upload:{upload_id}")),
            text(&title.plugin_key),
            text(&title.account_id),
            batch::int(Utc::now().timestamp_millis()),
            text(&fence.job_id),
            text(&title.plugin_key),
            text(&title.account_id),
        ];
        binds.extend(gate());
        statements.push(exec(
            &format!(
                "INSERT OR IGNORE INTO account_downloads \
                   (id, plugin_key, account_id, started_at_ms, job_id, paced) \
                 SELECT ?, ?, ?, ?, ?, 0 \
                  WHERE EXISTS (SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ?) \
                    AND {gate_sql}"
            ),
            binds,
        ));
        {
            let edition = title.edition_id.as_str();
            let holding = title.holding_id.as_str();
            let mut binds = vec![
                text(edition),
                text(&session.primary_key),
                text(holding),
                text(&now),
                text(edition),
                text(holding),
                text(edition),
            ];
            binds.extend(gate());
            statements.push(exec(
                &format!(
                    "INSERT OR IGNORE INTO edition_acquisitions (\
                        edition_id, status, storage_key, error_message, holding_id, updated_at\
                     ) SELECT ?, 'acquired', ?, NULL, ?, ? \
                     WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?) \
                       AND EXISTS (SELECT 1 FROM holdings WHERE id = ? \
                         AND listing_id IN (SELECT id FROM store_listings WHERE edition_id = ?)) \
                       AND {gate_sql}"
                ),
                binds,
            ));
            let mut binds = vec![
                text(&session.primary_key),
                text(holding),
                text(&now),
                text(edition),
                text(holding),
                text(holding),
                text(edition),
            ];
            binds.extend(gate());
            // Another live holding that acquired this edition keeps it, and
            // the uploading holding must still hold the edition, as in
            // `plan_set_acquire_status`.
            statements.push(exec(
                &format!(
                    "UPDATE edition_acquisitions SET status = 'acquired', storage_key = ?, \
                       error_message = NULL, holding_id = ?, updated_at = ? \
                      WHERE edition_id = ? \
                        AND (status != 'acquired' OR holding_id = ? \
                             OR NOT EXISTS (SELECT 1 FROM holdings \
                                            WHERE id = edition_acquisitions.holding_id)) \
                        AND EXISTS (SELECT 1 FROM holdings WHERE id = ? \
                          AND listing_id IN (SELECT id FROM store_listings WHERE edition_id = ?)) \
                        AND {gate_sql}"
                ),
                binds,
            ));
            // The companion PDF, under the same rule for the holding that
            // acquired it (`update_edition_pdf_on`); the row exists by now
            // whenever the holding holds the edition.
            if let Some(pdf_key) = session.pdf_key.as_deref() {
                let mut binds = vec![
                    text(pdf_key),
                    text(holding),
                    text(&now),
                    text(edition),
                    text(holding),
                    text(holding),
                    text(edition),
                ];
                binds.extend(gate());
                statements.push(exec(
                    &format!(
                        "UPDATE edition_acquisitions SET pdf_status = 'acquired', \
                           pdf_storage_key = ?, pdf_holding_id = ?, updated_at = ? \
                          WHERE edition_id = ? \
                            AND (pdf_status != 'acquired' OR pdf_holding_id IS NULL \
                                 OR pdf_holding_id = ? \
                                 OR NOT EXISTS (SELECT 1 FROM holdings \
                                                WHERE id = edition_acquisitions.pdf_holding_id)) \
                            AND EXISTS (SELECT 1 FROM holdings WHERE id = ? \
                              AND listing_id IN (SELECT id FROM store_listings WHERE edition_id = ?)) \
                            AND {gate_sql}"
                    ),
                    binds,
                ));
            }
        }
        // Each destination the primary audio was written to now holds a
        // stored copy of the edition (`edition_copies`), under its own key
        // there, so acquire runs on the library see the copies the branch
        // delivered.
        for (destination, key) in primary_copies(&session) {
            let edition = title.edition_id.as_str();
            let mut binds = vec![
                text(edition),
                text(destination),
                text(key),
                text(&now),
                text(&crate::store::edition_copies::new_write_id()),
                text(edition),
            ];
            binds.extend(gate());
            statements.push(exec(
                &format!(
                    "INSERT OR IGNORE INTO edition_copies (\
                        edition_id, destination, state, storage_key, attempts, \
                        next_attempt_at, last_error, updated_at, write_id\
                     ) SELECT ?, ?, 'stored', ?, 0, NULL, NULL, ?, ? \
                     WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?) AND {gate_sql}"
                ),
                binds,
            ));
            let mut binds = vec![
                text(key),
                text(&now),
                text(&crate::store::edition_copies::new_write_id()),
                text(edition),
                text(destination),
            ];
            binds.extend(gate());
            statements.push(exec(
                &format!(
                    "UPDATE edition_copies SET state = 'stored', storage_key = ?, \
                       attempts = 0, next_attempt_at = NULL, last_error = NULL, updated_at = ?, \
                       write_id = ? \
                      WHERE edition_id = ? AND destination = ? AND {gate_sql}"
                ),
                binds,
            ));
        }
        // `book_acquired` names the uploading holding.
        {
            let event_title = AcquireEventTitle::of_title(title);
            let spec = book_acquired_spec(
                event_title,
                Some(&session.primary_key),
                Some(&title.edition_id),
            );
            let event = prepare_publish_domain_event(spec)?;
            // An upload that only repeats an acquire already announced in
            // the edition's current round finds its key taken and publishes
            // nothing (`acquire_state_sql::ANNOUNCED_KEY`).
            let key = announced_key_binds(&event.dedup_key, &title.edition_id);
            let mut binds = vec![
                text(&event.id),
                text(&event.event_type),
                batch::int(event.schema_version.max(1)),
                text(&now),
                text(&event.account_id),
                text(&event.source),
                text(&event.correlation_id),
                text(&event.causation_id),
            ];
            binds.extend(key.iter().cloned());
            binds.extend([
                text(&event.payload),
                text(&event.ordering_key),
                text(&now),
                text(&event.account_id),
                text(&event.source),
                text(&event.event_type),
            ]);
            binds.extend(key.iter().cloned());
            binds.extend(gate());
            statements.push(exec(
                &format!(
                    "INSERT INTO domain_events (\
                        id, event_type, schema_version, occurred_at, account_id, source, \
                        correlation_id, causation_id, dedup_key, payload, ordering_key, \
                        dispatch_state, created_at, wake_pending\
                     ) SELECT ?, ?, ?, ?, ?, ?, ?, ?, {ANNOUNCED_KEY}, ?, ?, 'pending', ?, 1 \
                     WHERE NOT EXISTS (\
                        SELECT 1 FROM domain_events \
                        WHERE queue_name = 'core.events' AND account_id = ? AND source = ? \
                          AND event_type = ? AND dedup_key = {ANNOUNCED_KEY}\
                     ) AND {gate_sql}"
                ),
                binds,
            ));
        }
    }
    let job_index = finish.map(|finish| {
        let mut binds = vec![
            text(&now),
            text(&now),
            text(finish.detail),
            text(&fence.job_id),
            text(&fence.owner),
            batch::int(fence.generation),
        ];
        binds.extend(gate());
        statements.push(exec(
            &format!(
                "UPDATE jobs SET state = 'succeeded', lease_owner = NULL, \
                   lease_expires_at = NULL, finished_at = ?, updated_at = ?, progress = ? \
                  WHERE id = ? AND state = 'running' AND lease_owner = ? \
                    AND lease_generation = ? AND cancel_requested = 0 AND {gate_sql}"
            ),
            binds,
        ));
        statements.len() - 1
    });
    // Last, so no index above moves: each bump fires only when its rows
    // took this commit's stamp.
    if title.is_some() {
        statements.push(super::bump_if_any(
            super::LiveTopic::Library,
            exec(&format!("SELECT 1 WHERE {gate_sql}"), gate()),
        ));
    }
    if job_index.is_some() {
        statements.push(super::bump_if_stamped(super::LiveTopic::Jobs, &now)?);
    }
    let reply = batch::execute_host_batch(
        store,
        request(&format!("node-upload-commit:{upload_id}:{now}"), statements),
    )
    .await?;
    if batch::rows_affected(&reply, commit_index) != 1 {
        // A concurrent identical commit may have landed in between.
        let again = load_upload(store, upload_id).await?;
        return match again {
            Some(row) if row.state == STATE_COMMITTED => {
                already_committed(store, &row.node_id, &row.job_id, limits).await
            }
            // The fence first, as before the batch: a lost fence is `Lost`.
            Some(row)
                if upload_fence_live(store, &row).await?
                    && !upload_holds_its_keys(store, &row).await? =>
            {
                Ok(UploadCommit::Refused("key_taken"))
            }
            _ => Ok(UploadCommit::Lost),
        };
    }
    let job_completed = job_index.is_some_and(|index| batch::rows_affected(&reply, index) == 1);
    if job_completed {
        let (permits, _) = held_job_permits(store, &session.node_id, &job, limits).await?;
        release_permits(store, &permits).await?;
    }
    tracing::info!(
        node_id = %session.node_id,
        job_id = %session.job_id,
        fence = session.generation,
        upload_id,
        holding_id = %session.holding_id,
        job_completed,
        "committed a host upload"
    );
    Ok(UploadCommit::Committed { job_completed })
}
