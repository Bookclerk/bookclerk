//! Per-item trust: which jobs a node may claim, and the scan-all planner.
//!
//! A node that shares the library database and `master.key` (kind `shared`)
//! already holds every secret, so it may claim any job. A Branch node keeps
//! its own database and receives a job's secrets from the owner, so what it
//! may claim follows the role of the user who owns it:
//!
//! - an active Owner or Administrator's Host, once confirmed for them
//!   (`nodes.owner_confirmed`: a second factor, or the operator), may claim
//!   every job, though
//!   a Host's claim filter can narrow that to its owner's own work
//!   ([`node_trust_in_scope`], `ClaimScope::Own`, a branch's default);
//! - any other active user's Host may claim a job only when every secret
//!   the job needs belongs to that user. For a scan or acquire that means a
//!   named store account, every `accounts` row of which (within the pinned
//!   plugin) is linked to the user through `account_links`. A scan is not
//!   given to it while the user has a reading limit;
//! - everything else is ineligible: a scan-all or acquire with no account,
//!   a job pinned to or requiring a plugin instance (instances carry no
//!   owner yet, so their settings belong to the operator), listen-sync,
//!   integration scans and plugin copies, a Host without an owner, a
//!   disabled or unknown owner, and a revoked or missing node credential.
//!
//! The predicate runs inside the routed claim before the compare-and-swap
//! ([`super::claim_routed_job`]) and again at handoff, just before a job's
//! secrets would be unsealed for the node ([`handoff_routed_job`]), so a
//! demotion that lands between claim and handoff still denies. Handoff also
//! requires the claim to still own the job's running lease, so a late
//! handoff after a reclaim, completion or expiry hands nothing over. Every input
//! is read from the database on each call; nothing is cached.
//!
//! The scan planner ([`plan_scan`]) applies the matching rule on the
//! admission side: only operator authority, an Owner or an Administrator
//! may scan every account, and that scan is split into one job per
//! scan-enabled account so each can be routed to any node trusted with
//! it. Any other user's scan covers only the accounts they own.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use sea_orm::sea_query::Query;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use bookclerk_node_proto::ClaimScope;
use bookclerk_storefront::AccountMatch;

use super::enrollment::load_node_credential;
use super::instances::{default_instance_for_key, load_plugin_instance, PluginInstanceId};
use super::job_routing::{JobClaimRequest, RoutedJobClaim};
use super::semaphore::release_permits;
use crate::config_documents::patron_is_limited;
use crate::entities::{account_links, accounts, nodes, portal_identities, users};
use crate::error::{LibraryError, Result};
use crate::models::{JobKind, JobPayload, JobRecord, JobState, UserRole, UserStatus};
use crate::store::keyset::read_keyset;
use crate::store::LibraryStore;
use crate::AcquireTitle;

/// How the claiming node reaches the job queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Claimant {
    /// A worker in this process, which holds the library database itself.
    /// A node id without a `nodes` row is trusted as such a worker.
    #[default]
    Local,
    /// A node that authenticated over the node API. It must have a `nodes`
    /// row and, unless it is a shared node, a live node credential.
    Remote,
}

/// What a node is trusted with, resolved from the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeTrust {
    /// Every job: a shared node, or a Host owned by an active Owner or
    /// Administrator that was confirmed for them (`nodes.owner_confirmed`).
    All,
    /// Only jobs whose secrets all belong to this user.
    OwnedBy(i64),
    /// Any job a node trusted with [`NodeTrust::All`] may run, but only
    /// when it names an account and every store account that name reaches
    /// belongs to this user: an Owner's or Administrator's branch claiming
    /// only its owner's work ([`node_trust_in_scope`]). Unlike
    /// [`NodeTrust::OwnedBy`] the job's shape (an instance pin,
    /// requirements, its kind) does not refuse it. Only claims produce it;
    /// [`node_trust`] never does.
    AllOfOwner(i64),
    /// No job at all.
    Nothing,
}

/// Who asked for a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanRequester {
    /// Operator authority: the operator token or session, the daemon's own
    /// scheduler, or a daemon with authentication turned off.
    Operator,
    /// A signed-in user; their role is read from the database.
    User(i64),
}

/// Whose word node `node_id`'s rows about titles are: what it scanned, the
/// catalog it shares and its lookup answers. A node trusted with every
/// patron's work speaks for this library. A branch trusted only with its
/// owner's work reports that patron's word, which never changes a title the
/// library vouches for and never opens a book a reading limit hides.
///
/// # Errors
///
/// Returns an error when a read fails.
pub(crate) async fn node_reporter(
    store: &LibraryStore,
    node_id: &str,
) -> Result<bookclerk_library::Reporter> {
    Ok(match node_trust(store, node_id, Claimant::Remote).await? {
        NodeTrust::All => bookclerk_library::Reporter::Library,
        NodeTrust::OwnedBy(_) | NodeTrust::AllOfOwner(_) | NodeTrust::Nothing => {
            bookclerk_library::Reporter::Outside
        }
    })
}

/// A store account, keyed as in `accounts`: `(plugin_key, account_id)`.
pub type AccountKey = (String, String);

/// Resolves what `node_id` is trusted with right now.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn node_trust(
    store: &LibraryStore,
    node_id: &str,
    claimant: Claimant,
) -> Result<NodeTrust> {
    let row = if node_id.trim().is_empty() {
        None
    } else {
        nodes::Entity::find_by_id(node_id.to_string())
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
    };
    let Some(row) = row else {
        return Ok(match claimant {
            Claimant::Local => NodeTrust::All,
            Claimant::Remote => NodeTrust::Nothing,
        });
    };
    // Only the exact stored kind `shared` shares the database; anything
    // else (including text this build does not know) is treated as a branch.
    if row.kind == "shared" {
        return Ok(NodeTrust::All);
    }
    let credential_live = load_node_credential(store, &row.node_id)
        .await?
        .is_some_and(|credential| credential.revoked_at.is_none());
    if !credential_live {
        return Ok(NodeTrust::Nothing);
    }
    let Some(owner) = row.owner_user_id else {
        return Ok(NodeTrust::Nothing);
    };
    Ok(match active_role(store, owner).await? {
        // A branch that joined while its owner was a Member stays one of a
        // Member's until someone confirms it.
        Some(role) if role.is_privileged() && row.owner_confirmed == 1 => NodeTrust::All,
        Some(_) => NodeTrust::OwnedBy(owner),
        None => NodeTrust::Nothing,
    })
}

/// The role of `user_id` when the user exists and is active.
///
/// The stored text is parsed strictly: an unknown role or status reads as
/// no user, never as a default.
async fn active_role(store: &LibraryStore, user_id: i64) -> Result<Option<UserRole>> {
    let Some(user) = users::Entity::find_by_id(user_id)
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    if UserStatus::parse(&user.status) != Some(UserStatus::Active) {
        return Ok(None);
    }
    Ok(UserRole::parse(&user.role))
}

/// True when a node with `trust` may receive `job`.
///
/// A node trusted only with one user's work receives a scan or acquire
/// that names an account (`owned_job_account`) only when every store
/// account the name reaches is linked to that user. It receives no scan
/// while that user has a reading limit ([`patron_is_limited`]).
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn job_trusted(store: &LibraryStore, trust: &NodeTrust, job: &JobRecord) -> Result<bool> {
    match trust {
        NodeTrust::All => Ok(true),
        NodeTrust::Nothing => Ok(false),
        NodeTrust::OwnedBy(user_id) => match owned_job_account(job) {
            Some(account) => {
                // What a patron with a reading limit owns decides which
                // hidden books they see, so the library or a node trusted
                // with everything reads their stores, never their own branch.
                if job.kind == JobKind::Scan && patron_is_limited(store, *user_id).await? {
                    return Ok(false);
                }
                account_owned(store, *user_id, account, job.payload.account_match).await
            }
            None => Ok(false),
        },
        NodeTrust::AllOfOwner(user_id) => {
            let Some(account) = job_named_account(job) else {
                return Ok(false);
            };
            // Within the pinned instance's plugin, as the job will run; a
            // pin this database does not know is no one's.
            match job_pin_plugin(store, job).await? {
                Some(plugin_key) => {
                    account_owned_in(
                        store,
                        *user_id,
                        account,
                        plugin_key.as_deref(),
                        job.payload.account_match,
                    )
                    .await
                }
                None => Ok(false),
            }
        }
    }
}

/// The non-empty account `job` names, whatever its shape: what a
/// [`NodeTrust::AllOfOwner`] node must own to receive it.
pub(super) fn job_named_account(job: &JobRecord) -> Option<&str> {
    job.payload
        .account
        .as_deref()
        .filter(|a| !a.trim().is_empty())
}

/// The account a [`NodeTrust::OwnedBy`] node must own to receive `job`.
///
/// `None` when the job's shape alone refuses it: a kind other than scan or
/// acquire, an instance pin, requirements, or no named account.
pub(super) fn owned_job_account(job: &JobRecord) -> Option<&str> {
    if !matches!(job.kind, JobKind::Scan | JobKind::Acquire)
        || job.payload.plugin_instance_id.is_some()
        || !job.payload.requires.is_empty()
    {
        return None;
    }
    job.payload.account.as_deref()
}

/// True when `account` names at least one store account and every account
/// it names (by id or label) is linked to `user_id`.
///
/// # Errors
///
/// Returns an error when a read fails.
pub(super) async fn account_owned(
    store: &LibraryStore,
    user_id: i64,
    account: &str,
    how: AccountMatch,
) -> Result<bool> {
    account_owned_in(store, user_id, account, None, how).await
}

/// [`account_owned`] within one plugin when `plugin_key` names one: the
/// accounts of that name on other plugins are not touched.
///
/// # Errors
///
/// Returns an error when a read fails.
async fn account_owned_in(
    store: &LibraryStore,
    user_id: i64,
    account: &str,
    plugin_key: Option<&str>,
    how: AccountMatch,
) -> Result<bool> {
    let touched = accounts_named_as(store, account, plugin_key, how).await?;
    if touched.is_empty() {
        return Ok(false);
    }
    let owned = accounts_owned_by(store, user_id).await?;
    Ok(touched.iter().all(|key| owned.contains(key)))
}

/// The plugin `job` is pinned to: `Some(None)` for a job with no instance
/// pin, `Some(Some(key))` for a pin this database knows, and `None` for a
/// pin it does not (unparsable, or no such instance).
///
/// # Errors
///
/// Returns an error when a read fails.
async fn job_pin_plugin(store: &LibraryStore, job: &JobRecord) -> Result<Option<Option<String>>> {
    let Some(raw) = job.payload.plugin_instance_id.as_deref() else {
        return Ok(Some(None));
    };
    let Ok(id) = PluginInstanceId::parse(raw) else {
        return Ok(None);
    };
    Ok(load_plugin_instance(store, &id)
        .await?
        .map(|instance| Some(instance.plugin_key)))
}

/// True when a `claimant` may run `job` at all, whatever it is trusted
/// with: a forced, PDF-only, paced, convert or fill acquire runs only on a node
/// that holds the library database, since the host acquire path does none
/// of them (a convert or a fill reads the edition's recorded files; a
/// paced acquire checks and records the account's pace in the library
/// database before each download, `crate::pacing`). An
/// interlibrary request ([`JobKind::BranchRequest`]) is never run through
/// the routed claim: only its branch claims it, over `requests.claim`
/// (`super::claim_branch_requests`). An ingest batch and a notification
/// send run only on a node that holds the library database, as do a
/// chapter alignment, which records claims in it, a store sync, which reads
/// and writes a patron's reading state there, and an edition match, which
/// reads the held editions and fills them.
#[must_use]
pub fn claimant_may_run(claimant: Claimant, job: &JobRecord) -> bool {
    if job.kind == JobKind::BranchRequest {
        return false;
    }
    // An ingest batch writes the library model and reads staged bytes on
    // the node that received them.
    if job.kind == JobKind::IngestBatch {
        return claimant == Claimant::Local;
    }
    // A notification send reads the rendered message and the destination's
    // address from the library database and writes the delivery log.
    if job.kind == JobKind::NotifySend {
        return claimant == Claimant::Local;
    }
    // A chapter alignment reads the edition's files and records its
    // chapter claims in the library database.
    if job.kind == JobKind::ChapterAlign {
        return claimant == Claimant::Local;
    }
    // A probe walk reads the library's file rows and writes their probes.
    if job.kind == JobKind::FileProbe {
        return claimant == Claimant::Local;
    }
    // A fingerprint walk reads the same rows and writes their prints.
    if job.kind == JobKind::FileFingerprint {
        return claimant == Claimant::Local;
    }
    // A transcript walk reads the same rows and audio and records what it
    // wrote.
    if job.kind == JobKind::Transcribe {
        return claimant == Claimant::Local;
    }
    // A store sync merges the patron's reading state in the library
    // database with the store's.
    if job.kind == JobKind::PersonalSync {
        return claimant == Claimant::Local;
    }
    // A reading of followed shows writes their episodes in the library
    // database and unseals their addresses. An edition match reads the
    // library's held editions and writes what the providers answered.
    if matches!(job.kind, JobKind::ShowRefresh | JobKind::EditionMatch) {
        return claimant == Claimant::Local;
    }
    claimant == Claimant::Local
        || !(job.kind == JobKind::Acquire
            && (job.payload.force
                || job.payload.pdf_only
                || job.payload.paced
                || job.payload.convert.is_some()
                || job.payload.copies_only))
}

/// False for an acquire of one title no store account holds: a title only a
/// branch shares, whose missing copy is made from the library's own stored
/// one. A remote node's plan lists account holdings only
/// ([`super::job_titles`]), so it would find nothing and finish the job; it
/// stays for a node that holds the library database. False too when an episode
/// of a followed show is among its titles, which only such a node can fetch
/// ([`super::uploads::is_followed_episode`]): the remote plan leaves it out,
/// so the job would finish without it.
///
/// # Errors
///
/// Returns an error when a read fails.
pub(super) async fn remote_has_titles(store: &LibraryStore, job: &JobRecord) -> Result<bool> {
    if job.kind != JobKind::Acquire {
        return Ok(true);
    }
    let Some(title) = job.payload.title.as_deref().filter(|t| !t.is_empty()) else {
        return Ok(!waits_for_followed_episode(store, job).await?);
    };
    let account = job_named_account(job);
    let titles = store.acquire_titles_named(account, title).await?;
    // One that names an account is planned from that account's holdings, and
    // finishes at once when it no longer has any.
    if titles.is_empty() {
        return Ok(account.is_some());
    }
    Ok(!titles.iter().any(super::uploads::is_followed_episode))
}

/// Whether the acquire `job` of everything pending covers an episode of a
/// followed show that is not downloaded yet.
///
/// # Errors
///
/// Returns an error when a read fails.
async fn waits_for_followed_episode(store: &LibraryStore, job: &JobRecord) -> Result<bool> {
    let stores = store.stores_with_shows().await?;
    if stores.is_empty() {
        return Ok(false);
    }
    let Some(accounts) = job_item_accounts(store, job).await? else {
        return Ok(false);
    };
    for (plugin_key, source) in stores {
        let account = (plugin_key, super::open_titles::library_account_id(&source));
        if accounts.contains(&account)
            && store
                .has_show_episode_to_fetch(&account.0, &account.1)
                .await?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The store accounts a scan or acquire touches: its items.
///
/// - A scan that names an account touches every `accounts` row with that
///   id (within the pinned instance's plugin). A scan of every account is
///   `None`: what it touches is not known until it runs.
/// - An acquire touches the named account's rows, plus every account
///   holding a title its filters match (the title id as
///   [`LibraryStore::acquire_titles_named`] matches it, the account and the
///   pinned plugin), whatever the edition's acquire status. That is a
///   superset of the titles it will fetch, so a node must be trusted with
///   at least everything it fetches.
/// - Anything else, and a job pinned to an unknown instance, is `None`.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn job_item_accounts(
    store: &LibraryStore,
    job: &JobRecord,
) -> Result<Option<BTreeSet<AccountKey>>> {
    let Some(plugin_key) = job_pin_plugin(store, job).await? else {
        return Ok(None);
    };
    let account = job.payload.account.as_deref().filter(|a| !a.is_empty());
    let mut items = BTreeSet::new();
    if let Some(account) = account {
        items.extend(
            accounts_named_as(
                store,
                account,
                plugin_key.as_deref(),
                job.payload.account_match,
            )
            .await?,
        );
    }
    match job.kind {
        JobKind::Scan => Ok(account.map(|_| items)),
        JobKind::Acquire => {
            let title = job.payload.title.as_deref().filter(|t| !t.is_empty());
            match title {
                // The accounts holding a title the filter names, read from
                // the holdings the job visits.
                Some(title) => {
                    for held in store.acquire_titles_named(account, title).await? {
                        if plugin_key
                            .as_deref()
                            .is_none_or(|key| key == held.plugin_key)
                        {
                            items.insert((held.plugin_key, held.account_id));
                        }
                    }
                }
                None => items.extend(
                    store
                        .accounts_holding_titles(account, plugin_key.as_deref())
                        .await?,
                ),
            }
            Ok(Some(items))
        }
        _ => Ok(None),
    }
}

/// What `node_id` is trusted with for a claim of `scope`.
///
/// [`ClaimScope::Own`] narrows a Host trusted with every job
/// ([`NodeTrust::All`], an Owner's or Administrator's) to the work of the
/// user who owns it ([`NodeTrust::AllOfOwner`], which still admits that
/// user's pinned jobs and jobs with requirements), as a branch takes only
/// its owner's work unless its
/// operator turned on "Download for other members". A scope never widens
/// trust, and a shared node, which shares the database, keeps every job.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn node_trust_in_scope(
    store: &LibraryStore,
    node_id: &str,
    claimant: Claimant,
    scope: ClaimScope,
) -> Result<NodeTrust> {
    let trust = node_trust(store, node_id, claimant).await?;
    if trust != NodeTrust::All || scope == ClaimScope::AllMembers {
        return Ok(trust);
    }
    let Some(row) = nodes::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        // A worker in this process (no `nodes` row) holds the database.
        return Ok(trust);
    };
    if row.kind == "shared" {
        return Ok(trust);
    }
    Ok(row
        .owner_user_id
        .map_or(NodeTrust::Nothing, NodeTrust::AllOfOwner))
}

/// True when `node_id` may claim `job` right now, whoever's work it is.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn node_may_claim_job(
    store: &LibraryStore,
    node_id: &str,
    claimant: Claimant,
    job: &JobRecord,
) -> Result<bool> {
    node_may_claim_job_in_scope(store, node_id, claimant, ClaimScope::AllMembers, job).await
}

/// True when `node_id` may claim `job` right now under a claim of `scope`
/// ([`node_trust_in_scope`]).
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn node_may_claim_job_in_scope(
    store: &LibraryStore,
    node_id: &str,
    claimant: Claimant,
    scope: ClaimScope,
    job: &JobRecord,
) -> Result<bool> {
    if !claimant_may_run(claimant, job) {
        return Ok(false);
    }
    let trust = node_trust_in_scope(store, node_id, claimant, scope).await?;
    job_trusted(store, &trust, job).await
}

/// True when every store account `job` touches belongs to the user who
/// owns `node_id`: the job is the branch owner's own work
/// ([`bookclerk_node_proto::WorkJob::for_node_owner`]).
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn job_for_node_owner(
    store: &LibraryStore,
    node_id: &str,
    job: &JobRecord,
) -> Result<bool> {
    let owner = nodes::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .and_then(|row| row.owner_user_id);
    let Some(owner) = owner else {
        return Ok(false);
    };
    job_trusted(store, &NodeTrust::AllOfOwner(owner), job).await
}

/// Whom library work a remote node asks for runs as (a `scan.request` over
/// the node API): the user who owns the node, while the node is trusted
/// with anything. `None` for a node that is trusted with nothing (revoked,
/// ownerless, a disabled owner) or unknown, which may ask for nothing.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn remote_node_requester(
    store: &LibraryStore,
    node_id: &str,
) -> Result<Option<ScanRequester>> {
    if node_trust(store, node_id, Claimant::Remote).await? == NodeTrust::Nothing {
        return Ok(None);
    }
    Ok(nodes::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .and_then(|row| row.owner_user_id)
        .map(ScanRequester::User))
}

/// True when a remote node may read `job`'s state.
///
/// A node trusted with everything reads every job. A node trusted only
/// with its owner's work reads any scan or acquire that names an account
/// and touches only its owner's accounts ([`job_item_accounts`], within a
/// pinned job's plugin), including a pinned one it could not
/// claim itself, since its owner may queue those through it
/// ([`plan_scan`]). A node trusted with nothing reads none.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn remote_node_may_view_job(
    store: &LibraryStore,
    node_id: &str,
    job: &JobRecord,
) -> Result<bool> {
    match node_trust(store, node_id, Claimant::Remote).await? {
        NodeTrust::All => Ok(true),
        NodeTrust::Nothing => Ok(false),
        NodeTrust::OwnedBy(user_id) | NodeTrust::AllOfOwner(user_id) => {
            let Some(account) = job.payload.account.as_deref().filter(|a| !a.is_empty()) else {
                return Ok(false);
            };
            if !matches!(job.kind, JobKind::Scan | JobKind::Acquire) {
                return Ok(false);
            }
            // Within the job's pinned plugin, as the planner checked it; a
            // pin this database does not know falls back to every store's
            // accounts of that name, which is stricter.
            let Some(items) = job_item_accounts(store, job).await? else {
                return account_owned(store, user_id, account, job.payload.account_match).await;
            };
            if items.is_empty() {
                return Ok(false);
            }
            let owned = accounts_owned_by(store, user_id).await?;
            Ok(items.iter().all(|key| owned.contains(key)))
        }
    }
}

/// Re-checks a claimed job just before its secrets are handed to the
/// claiming node.
///
/// The claim is returned unchanged only when both hold:
///
/// - the claim still owns the job: the row is `running` under the claim's
///   fence (same lease owner and generation), that owner is
///   `request.owner`, and the lease has not expired. A claim that was
///   reclaimed, finished, released, or left to expire is not handed over;
/// - the node is still trusted with the job under the claim's scope
///   ([`node_may_claim_job_in_scope`]).
///
/// Ownership is checked again after the trust reads, so a lease lost while
/// they ran is refused too.
///
/// Otherwise `None` is returned, so nothing is unsealed. When the claim was
/// taken by `request.owner`, the job goes back to `pending` without spending
/// an attempt if the claim's fence still owns the row (a row another fence
/// owns is left alone), and the claim's permits are released (a permit taken
/// over since holds a new token and is left alone too). A claim with another
/// lease owner is refused without touching the row or its permits.
///
/// # Errors
///
/// Returns an error when a read or write fails. A failure while releasing
/// leaves the lease to expire, after which the job is redelivered.
pub async fn handoff_routed_job(
    store: &LibraryStore,
    request: &JobClaimRequest<'_>,
    claim: RoutedJobClaim,
) -> Result<Option<RoutedJobClaim>> {
    let current = store.get_job(&claim.job.id).await?;
    let trusted = match &current {
        Some(job) if claim_owns_job(&claim.job, job, request.owner, Utc::now()) => {
            node_may_claim_job_in_scope(
                store,
                request.node_id,
                request.claimant,
                request.scope(),
                job,
            )
            .await?
        }
        _ => false,
    };
    if trusted {
        // The trust reads take time; a claim that lost its lease meanwhile
        // must not be handed over on the earlier snapshot. Secrets are
        // unsealed after this returns, so the fence on every later write
        // still covers a loss after this point.
        let still = store.get_job(&claim.job.id).await?;
        if still
            .as_ref()
            .is_some_and(|job| claim_owns_job(&claim.job, job, request.owner, Utc::now()))
        {
            return Ok(Some(claim));
        }
    }
    // A claim taken under another worker's lease owner is not this
    // request's to release.
    let Some(fence) = claim.job.fence().filter(|f| f.owner == request.owner) else {
        return Ok(None);
    };
    store.release_job_claim(&fence, false).await?;
    release_permits(store, &claim.permits).await?;
    Ok(None)
}

/// True when `claimed` (the record its claim returned) still owns `current`
/// (the row read now) for `owner` at `now`.
///
/// Compares the full fence, not only the generation: a claim record without
/// a lease owner owns nothing.
fn claim_owns_job(
    claimed: &JobRecord,
    current: &JobRecord,
    owner: &str,
    now: DateTime<Utc>,
) -> bool {
    let Some(fence) = claimed.fence() else {
        return false;
    };
    current.state == JobState::Running
        && fence.owner == owner
        && current.fence().as_ref() == Some(&fence)
        && current
            .lease_expires_at
            .is_some_and(|expires| expires > now)
}

/// `accounts` rows a job naming `needle` would touch, limited to
/// `plugin_key` when given.
///
/// Matches the way the scan executor resolves an account needle
/// (`SourceRegistry::account_needle_matches`): the account id or the label,
/// ignoring ASCII case. A narrower match here would let a Host approve a
/// job that the executor then runs against another user's account. The
/// rows are read in keyset pages within the database plugin's result
/// limit and matched here: SQL `lower` folds more than ASCII on Postgres,
/// so matching in the database could widen the match on one backend.
pub(super) async fn accounts_named(
    store: &LibraryStore,
    needle: &str,
    plugin_key: Option<&str>,
) -> Result<BTreeSet<AccountKey>> {
    accounts_named_as(store, needle, plugin_key, AccountMatch::IdOrLabel).await
}

/// [`accounts_named`] matched the way a job says (`how`, its
/// `account_match`): an [`AccountMatch::ExactId`] job touches only the
/// accounts whose id is `needle` exactly, so trust, the secret handoff and
/// result checks read the same set the executor scans.
///
/// # Errors
///
/// Returns an error when a read fails.
pub(super) async fn accounts_named_as(
    store: &LibraryStore,
    needle: &str,
    plugin_key: Option<&str>,
    how: AccountMatch,
) -> Result<BTreeSet<AccountKey>> {
    let mut query = accounts::Entity::find();
    if let Some(key) = plugin_key {
        query = query.filter(accounts::Column::PluginKey.eq(key));
    }
    Ok(read_keyset(store, query, &[accounts::Column::Id])
        .await?
        .into_iter()
        .filter(|row| how.matches(needle, &row.account_id, row.label.as_deref()))
        .map(|row| (row.plugin_key, row.account_id))
        .collect())
}

/// The account a request names, trimmed: `None` when none was named.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] when one was named but is blank, so
/// an unset variable never widens one account into every account.
fn named_account(account: Option<&str>) -> Result<Option<&str>> {
    match account.map(str::trim) {
        Some("") => Err(LibraryError::Invalid("the account named is blank".into())),
        other => Ok(other),
    }
}

/// The account id `needle` (an id or a label) names, limited to
/// `plugin_key` when given: `needle` itself when it is an id exactly,
/// names no account, or its id would match more accounts than it does;
/// else the one id its label names.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] when a label names several account
/// ids, and the read error when a read fails.
async fn resolve_named_account(
    store: &LibraryStore,
    needle: &str,
    plugin_key: Option<&str>,
) -> Result<String> {
    let named = accounts_named(store, needle, plugin_key).await?;
    let ids: BTreeSet<&str> = named.iter().map(|(_, id)| id.as_str()).collect();
    if ids.contains(needle) {
        return Ok(needle.to_string());
    }
    let mut ids = ids.into_iter();
    let id = match (ids.next(), ids.next()) {
        (None, _) => return Ok(needle.to_string()),
        (Some(id), None) => id.to_string(),
        (Some(first), Some(second)) => {
            return Err(LibraryError::Invalid(format!(
                "account name `{needle}` matches several accounts ({first}, {second}, ...); use the account id"
            )))
        }
    };
    // The job matches its account by id or label again when it runs, so
    // the id must touch exactly what the label did (what ownership was
    // checked against): an id that is also another account's id or label
    // would widen the job, so the label is kept then.
    if accounts_named(store, &id, plugin_key).await? == named {
        Ok(id)
    } else {
        Ok(needle.to_string())
    }
}

/// Store accounts linked to `user_id` through any of the user's identities.
///
/// Read in keyset pages no larger than the database plugin's
/// `maxResultRows`.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn accounts_owned_by(store: &LibraryStore, user_id: i64) -> Result<BTreeSet<AccountKey>> {
    let page = result_page(store);
    let mut out = BTreeSet::new();
    let mut after: Option<i64> = None;
    loop {
        let mut query = account_links::Entity::find()
            .filter(
                account_links::Column::IdentityId.in_subquery(
                    Query::select()
                        .column(portal_identities::Column::Id)
                        .from(portal_identities::Entity)
                        .and_where(portal_identities::Column::UserId.eq(user_id))
                        .to_owned(),
                ),
            )
            .order_by_asc(account_links::Column::Id);
        if let Some(after) = after {
            query = query.filter(account_links::Column::Id.gt(after));
        }
        let links = query
            .limit(page)
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        let full = u64::try_from(links.len()).unwrap_or(u64::MAX) >= page;
        after = links.last().map(|link| link.id);
        out.extend(
            links
                .into_iter()
                .map(|link| (link.plugin_key, link.account_id)),
        );
        if !full {
            return Ok(out);
        }
    }
}

/// Rows one read of `store` may return: its database plugin's advertised
/// `maxResultRows`, at most [`MAX_RESULT_PAGE`] (and that when it sets
/// none).
pub(crate) fn result_page(store: &LibraryStore) -> u64 {
    match store.db_capabilities().max_result_rows {
        0 => MAX_RESULT_PAGE,
        rows => u64::from(rows).clamp(1, MAX_RESULT_PAGE),
    }
}

/// Upper bound of [`result_page`].
const MAX_RESULT_PAGE: u64 = 256;

/// Plans the scan jobs one request admits.
///
/// `account` names one store account; `plugin_instance_id` pins the scan to
/// one instance (and so to its plugin's accounts).
///
/// - Operator authority, an Owner or an Administrator: a named account is
///   one job as asked. A scan of every account becomes one job per distinct
///   scan-enabled account id (within the pinned plugin), so the planner can
///   route each to any node trusted with that account. When the id also
///   names a scan-disabled account on another plugin, its job is pinned to
///   the default instance of each plugin where it is scan-enabled, so the
///   disabled account is never touched. With no scan-enabled
///   account the request stays one unsplit job, which only fully trusted
///   nodes may claim and which reports that nothing was scanned.
/// - Any other active user: a named account must be theirs, and a scan of
///   every account covers only the scan-enabled accounts they own. An
///   account id that another user also holds on a different plugin is left
///   out, since its job would touch both. The plan is empty when the user
///   owns nothing to scan.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when the user is unknown or disabled,
/// or names an account that is not theirs (an unknown account reads the
/// same), [`LibraryError::Invalid`] for a malformed instance id, and the
/// read error when a read fails.
pub async fn plan_scan(
    store: &LibraryStore,
    requester: ScanRequester,
    account: Option<&str>,
    plugin_instance_id: Option<&str>,
) -> Result<Vec<JobPayload>> {
    let account = named_account(account)?;
    let pinned = plugin_instance_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let owner = match requester {
        ScanRequester::Operator => None,
        ScanRequester::User(user_id) => match active_role(store, user_id).await? {
            Some(UserRole::Owner) => None,
            // An Owner can turn library-wide scans off for one
            // Administrator, who then scans only their own accounts.
            Some(UserRole::Administrator) => {
                (!super::admin_may(store, user_id, super::AdminControl::LibraryScan).await?)
                    .then_some(user_id)
            }
            Some(UserRole::Member) => Some(user_id),
            None => {
                return Err(LibraryError::Forbidden(
                    "this user may not scan the library".into(),
                ))
            }
        },
    };
    let payload = |account: Option<&str>| JobPayload {
        account: account.map(str::to_string),
        plugin_instance_id: pinned.clone(),
        ..Default::default()
    };
    let plugin_key = match pinned.as_deref() {
        Some(raw) => {
            let id = PluginInstanceId::parse(raw)
                .map_err(|err| LibraryError::Invalid(format!("plugin instance id: {err}")))?;
            load_plugin_instance(store, &id)
                .await?
                .map(|instance| instance.plugin_key)
        }
        None => None,
    };
    let Some(user_id) = owner else {
        if let Some(account) = account {
            // By id, so it dedups against a scan that named the id.
            let id = resolve_named_account(store, account, plugin_key.as_deref()).await?;
            return Ok(vec![payload(Some(&id))]);
        }
        if pinned.is_some() && plugin_key.is_none() {
            // An unknown pinned instance fails at run time, as before.
            return Ok(vec![payload(None)]);
        }
        let mut out = Vec::new();
        for target in scan_all_targets(store, plugin_key.as_deref(), |_| true).await? {
            if let Some(job) = target_payload(store, &target, &payload).await? {
                out.push(job);
            }
        }
        if out.is_empty() {
            return Ok(vec![payload(None)]);
        }
        return Ok(out);
    };
    if pinned.is_some() && plugin_key.is_none() {
        return Err(not_your_account());
    }
    let owned = accounts_owned_by(store, user_id).await?;
    let wholly_owned = |touched: &BTreeSet<AccountKey>| {
        !touched.is_empty() && touched.iter().all(|key| owned.contains(key))
    };
    if let Some(account) = account {
        let touched = accounts_named(store, account, plugin_key.as_deref()).await?;
        if !wholly_owned(&touched) {
            return Err(not_your_account());
        }
        let id = resolve_named_account(store, account, plugin_key.as_deref()).await?;
        return Ok(vec![payload(Some(&id))]);
    }
    let mut out = Vec::new();
    for target in scan_all_targets(store, plugin_key.as_deref(), wholly_owned).await? {
        if let Some(job) = target_payload(store, &target, &payload).await? {
            out.push(job);
        }
    }
    Ok(out)
}

/// Plans the scan of a store account someone just connected.
///
/// The job names the account exactly. It is pinned to the storefront's
/// default instance only when another storefront has an account with the
/// same id (one email used at two stores), so it never scans that one;
/// otherwise it is the job a scheduled scan plans for the account, and the
/// two fold into one.
///
/// # Arguments
///
/// * `store` - The library.
/// * `plugin_key` - The storefront's PluginKey.
/// * `account_id` - The store account that was connected.
///
/// # Returns
///
/// The job, or `None` when there is nothing to scan: the account is gone,
/// its scans are off (it was disconnected meanwhile), or a pin is needed
/// and the storefront has no default instance.
///
/// # Errors
///
/// Returns the read error when a read fails.
pub async fn plan_connected_scan(
    store: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
) -> Result<Option<JobPayload>> {
    let same_id = accounts::Entity::find()
        .filter(accounts::Column::AccountId.eq(account_id))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    if !same_id
        .iter()
        .any(|row| row.plugin_key == plugin_key && row.scan_enabled != 0)
    {
        return Ok(None);
    }
    let target = ScanTarget {
        account_id: account_id.to_string(),
        plugin_key: (same_id.len() > 1).then(|| plugin_key.to_string()),
    };
    target_payload(store, &target, &|account| JobPayload {
        account: account.map(str::to_string),
        ..Default::default()
    })
    .await
}

/// Plans the jobs that give each destination the stored books it lacks (an
/// administrator's fill): acquire jobs carrying
/// [`JobPayload::copies_only`].
///
/// They are planned as [`plan_acquire`] plans an acquire, except that with
/// operator authority a title named without an account stays one job: it is
/// filled from whichever stored edition its id names, a branch's too, and
/// only nodes that hold the library run a fill, so no Host needs an account
/// named.
///
/// # Errors
///
/// As [`plan_acquire`].
pub async fn plan_fill(
    store: &LibraryStore,
    requester: ScanRequester,
    account: Option<&str>,
    titles: &[String],
) -> Result<Vec<JobPayload>> {
    let mut plan = plan_acquire(store, requester, account, titles, None).await?;
    if account.is_none() && requester_scope(store, requester).await?.is_none() {
        for payload in &mut plan {
            payload.account = None;
        }
        // One title's jobs, one per account, are next to each other.
        plan.dedup_by(|a, b| a.title == b.title);
    }
    for payload in &mut plan {
        payload.copies_only = true;
    }
    Ok(plan)
}

/// Plans the acquire jobs one request admits.
///
/// `titles` are title ids (uuid, ASIN, ISBN, product id); each becomes its
/// own job, so each title can go to any node trusted with it. `account`
/// narrows to one store account and `plugin_instance_id` pins every job.
///
/// - Operator authority, an Owner or an Administrator: a title named
///   without an account becomes one job per account id it is in (or one
///   unsplit job when it is in none), so a Host trusted with that account
///   can take it; a named account gives one job per title. Everything
///   pending stays one job (it touches many accounts, and only nodes
///   trusted with every one of them claim it; splitting it per account
///   would repeat the storage listing for every account).
/// - Any other active user: a named account must be theirs, and so must
///   every library row a named title matches. A title named without an
///   account becomes one job per account id it is in, since a node trusted
///   only with its owner's work takes only jobs that name an account. With
///   neither, the request becomes one job per account they wholly own, so
///   each can go to a node trusted with it; the plan is empty when they own
///   none.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] when the user is unknown or disabled,
/// or names an account or title that is not theirs (unknown ones read the
/// same), [`LibraryError::Invalid`] for a malformed instance id, and the
/// read error when a read fails.
pub async fn plan_acquire(
    store: &LibraryStore,
    requester: ScanRequester,
    account: Option<&str>,
    titles: &[String],
    plugin_instance_id: Option<&str>,
) -> Result<Vec<JobPayload>> {
    let account = named_account(account)?;
    let pinned = plugin_instance_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let asked_for_titles = !titles.is_empty();
    let mut seen = BTreeSet::new();
    let titles: Vec<&str> = titles
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty() && seen.insert(t.to_ascii_lowercase()))
        .collect();
    // Only an omitted list means every title: a list of blanks (an unset
    // shell variable) must not widen one title into the whole library.
    if asked_for_titles && titles.is_empty() {
        return Err(LibraryError::Invalid(
            "every title id given is blank".into(),
        ));
    }
    let owner = requester_scope(store, requester).await?;
    let payload = |account: Option<&str>, title: Option<&str>| JobPayload {
        account: account.map(str::to_string),
        title: title.map(str::to_string),
        plugin_instance_id: pinned.clone(),
        ..Default::default()
    };
    let per_title = |account: Option<&str>| -> Vec<JobPayload> {
        if titles.is_empty() {
            vec![payload(account, None)]
        } else {
            titles.iter().map(|t| payload(account, Some(t))).collect()
        }
    };
    let Some(user_id) = owner else {
        // Within the pinned plugin, as the job runs; an unknown pin fails at
        // run time.
        let key = match pinned.as_deref().map(PluginInstanceId::parse) {
            Some(Ok(id)) => load_plugin_instance(store, &id)
                .await?
                .map(|instance| instance.plugin_key),
            _ => None,
        };
        if let Some(needle) = account {
            let id = resolve_named_account(store, needle, key.as_deref()).await?;
            return Ok(per_title(Some(&id)));
        }
        // A Host only takes work that names an account, so a title is
        // planned once per account id it is in; one it is in nowhere keeps
        // its unsplit job, which finds nothing to acquire when it runs.
        let mut out = Vec::new();
        for title in &titles {
            let ids: BTreeSet<String> = store
                .acquire_titles_named(None, title)
                .await?
                .into_iter()
                .filter(|held| key.as_deref().is_none_or(|key| key == held.plugin_key))
                .map(|held| held.account_id)
                .collect();
            // Acquire matches an account by id or label when it runs, so
            // two of these ids could reach one account (ids differing only
            // in case, or an id that is another account's label) and
            // acquire its title twice. Such a title keeps one unsplit job.
            let mut reached: BTreeSet<AccountKey> = BTreeSet::new();
            let mut overlap = false;
            for id in &ids {
                for account in accounts_named(store, id, key.as_deref()).await? {
                    overlap |= !reached.insert(account);
                }
            }
            if ids.is_empty() || overlap {
                out.push(payload(None, Some(title)));
                continue;
            }
            out.extend(ids.iter().map(|id| payload(Some(id), Some(title))));
        }
        if out.is_empty() {
            out.push(payload(None, None));
        }
        return Ok(out);
    };
    let plugin_key = match pinned.as_deref() {
        Some(raw) => {
            let id = PluginInstanceId::parse(raw)
                .map_err(|err| LibraryError::Invalid(format!("plugin instance id: {err}")))?;
            match load_plugin_instance(store, &id).await? {
                Some(instance) => Some(instance.plugin_key),
                None => return Err(not_your_account()),
            }
        }
        None => None,
    };
    let owned = accounts_owned_by(store, user_id).await?;
    let wholly_owned = |touched: &BTreeSet<AccountKey>| {
        !touched.is_empty() && touched.iter().all(|key| owned.contains(key))
    };
    if let Some(account) = account {
        if !wholly_owned(&accounts_named(store, account, plugin_key.as_deref()).await?) {
            return Err(not_your_account());
        }
    }
    // The library rows and the jobs name the account by id, so a label is
    // resolved here, as the CLI does before it plans.
    let resolved = match account {
        Some(needle) => Some(resolve_named_account(store, needle, plugin_key.as_deref()).await?),
        None => None,
    };
    let account = resolved.as_deref();
    if !titles.is_empty() {
        let not_yours = || {
            LibraryError::Forbidden(
                "that title is not in a store account linked to this user".into(),
            )
        };
        let mut out = Vec::new();
        for title in &titles {
            let touched: BTreeSet<AccountKey> = store
                .acquire_titles_named(account, title)
                .await?
                .into_iter()
                .filter(|held| {
                    plugin_key
                        .as_deref()
                        .is_none_or(|key| key == held.plugin_key)
                })
                .map(|held| (held.plugin_key, held.account_id))
                .collect();
            if !wholly_owned(&touched) {
                return Err(not_yours());
            }
            if account.is_some() {
                out.push(payload(account, Some(title)));
                continue;
            }
            // A Host only takes work that names an account, so the title is
            // planned once per account id it is in.
            let ids: BTreeSet<&str> = touched.iter().map(|(_, id)| id.as_str()).collect();
            for id in ids {
                if wholly_owned(&accounts_named(store, id, plugin_key.as_deref()).await?) {
                    out.push(payload(Some(id), Some(title)));
                    continue;
                }
                if plugin_key.is_some() {
                    return Err(not_yours());
                }
                // The id is shared with an account on another store that is
                // not theirs: pin one job per store of theirs that has it.
                for key in touched
                    .iter()
                    .filter(|(_, other)| other == id)
                    .map(|(key, _)| key.as_str())
                {
                    if !wholly_owned(&accounts_named(store, id, Some(key)).await?) {
                        return Err(not_yours());
                    }
                    let Some(instance) = default_instance_for_key(store, key).await? else {
                        return Err(not_yours());
                    };
                    out.push(JobPayload {
                        plugin_instance_id: Some(instance.id.to_string()),
                        ..payload(Some(id), Some(title))
                    });
                }
            }
        }
        return Ok(out);
    }
    if account.is_some() {
        return Ok(per_title(account));
    }
    let ids: BTreeSet<String> = owned
        .iter()
        .filter(|(key, _)| plugin_key.as_deref().is_none_or(|pin| pin == key))
        .map(|(_, id)| id.clone())
        .collect();
    let mut out = Vec::new();
    for id in ids {
        if wholly_owned(&accounts_named(store, &id, plugin_key.as_deref()).await?) {
            out.push(payload(Some(&id), None));
        }
    }
    Ok(out)
}

/// The library titles an acquire by edition queues: for each edition, one
/// title (`books.uuid`) that sells it in an account `requester` may
/// acquire for, and in `account` when one is named.
///
/// An edition's titles share its files, so acquiring one of them acquires
/// the edition. Each title is still planned by [`plan_acquire`], which
/// checks the requester again.
///
/// # Arguments
///
/// * `store` - The library.
/// * `requester` - Who asks; a member is limited to their own accounts.
/// * `account` - When named (an id or label), only titles in that account.
/// * `plugin_instance_id` - When the acquire is pinned to a plugin
///   instance, only titles on that instance's plugin, so the title picked
///   is one the pinned plan keeps.
/// * `editions` - Edition ids (`editions.id`); blanks and repeats are
///   skipped.
/// * `use_for` - What the titles are for: a download needs a holding the
///   store still lets its account download; work on a stored copy (a
///   convert) takes any holding, preferring one that can download.
///
/// # Returns
///
/// One title per edition, named by its account holding (`holdings.id`,
/// which an acquire job's title accepts), in the order the editions were
/// given. For a download, an edition the store no longer lets any allowed
/// account download is left out when another edition is picked.
///
/// # Errors
///
/// - [`LibraryError::Invalid`] when every edition id given is blank, the
///   pinned instance id does not parse, or an edition has no title in the
///   library (or none in `account` or on the pinned plugin), or, for a
///   download, when the store ended every allowed account's access to
///   every edition given.
/// - [`LibraryError::Forbidden`] when an edition's titles are all in
///   accounts the requester may not acquire for.
/// - [`LibraryError::Orm`] when a read fails.
pub async fn acquire_titles_of_editions(
    store: &LibraryStore,
    requester: ScanRequester,
    account: Option<&str>,
    plugin_instance_id: Option<&str>,
    editions: &[String],
    use_for: TitleUse,
) -> Result<Vec<String>> {
    let account = named_account(account)?;
    // An unknown pin is refused by the plan (or at run time), as for titles;
    // it narrows nothing here.
    let pinned_key = match plugin_instance_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(raw) => {
            let id = PluginInstanceId::parse(raw)
                .map_err(|err| LibraryError::Invalid(format!("plugin instance id: {err}")))?;
            load_plugin_instance(store, &id)
                .await?
                .map(|instance| instance.plugin_key)
        }
        None => None,
    };
    let mut seen = BTreeSet::new();
    let editions: Vec<&str> = editions
        .iter()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty() && seen.insert(*e))
        .collect();
    if editions.is_empty() {
        return Err(LibraryError::Invalid(
            "every edition id given is blank".into(),
        ));
    }
    let owned = match requester_scope(store, requester).await? {
        Some(user_id) => Some(accounts_owned_by(store, user_id).await?),
        None => None,
    };
    // The accounts the filter names, matched by id or label as a job's
    // account filter is; an unknown name matches by id only.
    let named = match account {
        Some(needle) => Some((needle, accounts_named(store, needle, None).await?)),
        None => None,
    };
    let mut out = Vec::with_capacity(editions.len());
    // Editions skipped for a download because the store ended every allowed
    // account's access; refused only when nothing else is left.
    let mut ended = Vec::new();
    for edition in editions {
        let titles = store.held_titles_of_edition(edition).await?;
        if titles.is_empty() {
            return Err(LibraryError::Invalid(format!(
                "edition {edition} has no title in the library"
            )));
        }
        let on_pin = |title: &AcquireTitle| {
            pinned_key
                .as_deref()
                .is_none_or(|key| key == title.plugin_key)
        };
        let in_account = |title: &AcquireTitle| match &named {
            None => true,
            Some((needle, keys)) if keys.is_empty() => title.account_id == *needle,
            Some((_, keys)) => keys.contains(&(title.plugin_key.clone(), title.account_id.clone())),
        };
        let titles: Vec<AcquireTitle> = titles
            .into_iter()
            .filter(|title| on_pin(title) && in_account(title))
            .collect();
        if titles.is_empty() {
            return Err(LibraryError::Invalid(format!(
                "edition {edition} has no title in that account or on the pinned plugin"
            )));
        }
        let allowed: Vec<&AcquireTitle> = titles
            .iter()
            .filter(|title| {
                owned.as_ref().is_none_or(|owned| {
                    owned.contains(&(title.plugin_key.clone(), title.account_id.clone()))
                })
            })
            .collect();
        if allowed.is_empty() {
            return Err(LibraryError::Forbidden(
                "that edition is not in a store account linked to this user".into(),
            ));
        }
        // A holding whose store ended the account's access (a membership
        // title that left the catalog) stays in the library but cannot be
        // downloaded; another account's holding of the edition still can.
        // Work on a stored copy needs no store access.
        let fallback = match use_for {
            TitleUse::StoredCopy => allowed.first(),
            TitleUse::Download => None,
        };
        match allowed
            .iter()
            .find(|title| title.downloadable())
            .or(fallback)
        {
            Some(title) => out.push(title.holding_id.clone()),
            None => ended.push(edition),
        }
    }
    if out.is_empty() && !ended.is_empty() {
        return Err(LibraryError::Invalid(format!(
            "no longer included: the store keeps edition {} listed but does not \
             let any of its accounts download it",
            ended.join(", ")
        )));
    }
    Ok(out)
}

/// What [`acquire_titles_of_editions`] picks titles for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleUse {
    /// Downloading from the store: only a holding the store still lets its
    /// account download.
    Download,
    /// Work on a copy the library already stored (a convert): any holding,
    /// preferring one that can download.
    StoredCopy,
}

/// `None` when `requester` may act on every account (operator authority,
/// an Owner, or an Administrator whose "Library-wide scan and acquire"
/// switch is on), otherwise the user whose accounts bound the request.
///
/// # Errors
///
/// Returns [`LibraryError::Forbidden`] for an unknown or disabled user, or
/// the read error of the Administrator's switch.
async fn requester_scope(store: &LibraryStore, requester: ScanRequester) -> Result<Option<i64>> {
    match requester {
        ScanRequester::Operator => Ok(None),
        ScanRequester::User(user_id) => match active_role(store, user_id).await? {
            Some(UserRole::Owner) => Ok(None),
            Some(UserRole::Administrator) => {
                let library_wide =
                    super::admin_may(store, user_id, super::AdminControl::LibraryScan).await?;
                Ok((!library_wide).then_some(user_id))
            }
            Some(UserRole::Member) => Ok(Some(user_id)),
            None => Err(LibraryError::Forbidden(
                "this user may not queue library work".into(),
            )),
        },
    }
}

/// One job a scan of every account plans.
struct ScanTarget {
    /// The account id the job names, matched exactly
    /// ([`bookclerk_storefront::AccountMatch::ExactId`]).
    account_id: String,
    /// The plugin the job must stay on, when the id also names an account
    /// with scanning turned off on another plugin.
    plugin_key: Option<String>,
}

/// Builds the payload for `target`, pinning it to its plugin's default
/// instance when it must stay on one plugin and the request pins none.
///
/// Returns `None` when that plugin has no instance to pin to.
///
/// # Errors
///
/// Returns the read error when the instance lookup fails.
async fn target_payload(
    store: &LibraryStore,
    target: &ScanTarget,
    payload: &impl Fn(Option<&str>) -> JobPayload,
) -> Result<Option<JobPayload>> {
    let mut job = payload(Some(&target.account_id));
    job.account_match = bookclerk_storefront::AccountMatch::ExactId;
    if let (Some(key), None) = (&target.plugin_key, &job.plugin_instance_id) {
        let Some(instance) = default_instance_for_key(store, key).await? else {
            return Ok(None);
        };
        job.plugin_instance_id = Some(instance.id.to_string());
    }
    Ok(Some(job))
}

/// The error for an account the requester does not own.
fn not_your_account() -> LibraryError {
    LibraryError::Forbidden("that store account is not linked to this user".into())
}

/// The jobs a scan of every account plans, within `plugin_key` if given:
/// one per scan-enabled account id, naming it exactly
/// ([`bookclerk_storefront::AccountMatch::ExactId`]).
///
/// An exact id reaches the accounts with that id on every plugin the job
/// runs on, whatever their scan flags, and never another account through a
/// label or a different case. So each id is one unpinned job when every
/// account with it is scan-enabled, and otherwise one job per plugin where
/// it is, pinned to that plugin. The jobs partition the accounts: none is
/// scanned twice, however labels and ids overlap (a chain of labels that
/// each name another account's id once scanned its middle account twice).
/// Targets `allowed` refuses are left out. Targets come out in id order.
///
/// # Errors
///
/// Returns the read error when the account read fails.
async fn scan_all_targets(
    store: &LibraryStore,
    plugin_key: Option<&str>,
    allowed: impl Fn(&BTreeSet<AccountKey>) -> bool,
) -> Result<Vec<ScanTarget>> {
    let mut query = accounts::Entity::find();
    if let Some(key) = plugin_key {
        query = query.filter(accounts::Column::PluginKey.eq(key));
    }
    let rows = query.all(store.db()).await.map_err(LibraryError::Orm)?;
    // Each id's accounts, by plugin, with their scan flags.
    let mut by_id: BTreeMap<&str, Vec<&accounts::Model>> = BTreeMap::new();
    for row in &rows {
        by_id.entry(row.account_id.as_str()).or_default().push(row);
    }
    let mut out = Vec::new();
    for (id, accounts) in by_id {
        let keys = |rows: &[&accounts::Model]| -> BTreeSet<AccountKey> {
            rows.iter()
                .map(|row| (row.plugin_key.clone(), row.account_id.clone()))
                .collect()
        };
        if accounts.iter().all(|row| row.scan_enabled != 0) {
            if allowed(&keys(&accounts)) {
                out.push(ScanTarget {
                    account_id: id.to_string(),
                    plugin_key: None,
                });
            }
            continue;
        }
        for row in accounts.iter().filter(|row| row.scan_enabled != 0) {
            if allowed(&keys(&[*row])) {
                out.push(ScanTarget {
                    account_id: id.to_string(),
                    plugin_key: Some(row.plugin_key.clone()),
                });
            }
        }
    }
    Ok(out)
}
