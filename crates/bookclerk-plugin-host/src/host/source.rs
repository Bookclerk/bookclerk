//! [`ContentSource`] adapter over an external plugin process.
//!
//! # Security
//!
//! External plugins are untrusted. This host adapter:
//! - never passes `library.db` or the Bookclerk files-dir root
//! - gives only a scoped `plugin_data_dir` (`…/plugin-state/<PluginKey fs-id>/data`) and its own
//!   `TMPDIR`; a guest a branch runs for a joined library uses that library's
//!   `plugin-state/link-<32 hex>/` subtree
//! - never reads a file a guest names: `fetch_title` pulls each fetched file's stream into a
//!   host-owned folder ([`FetchDrain`])
//! - seals login credentials via [`SourceScope`] (`provider = plugin id`)
//! - loads those credentials for `scan` and `fetch_title` (plugin never opens the DB)
//! - upserts scan book DTOs via [`SourceScope`] with `source` forced to the plugin alias
//!
//! External guests share the same [`SourceScope`] boundary.
//!
//! On a branch node running a library's job, the store credentials are
//! the ones the owner handed with the job
//! ([`ExternalSource::with_handed_credentials`]): the guest gets only those,
//! the host's own library is never read for credentials, and a scan
//! returns its rows ([`ExternalSource::scan_handed`]) for the owner to
//! validate and write instead of upserting them anywhere.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_config::Config;
use bookclerk_control_plane::SourceScopeKeeper;
use bookclerk_library::{RefreshKeeping, SourceScope};
use bookclerk_plugin_sdk::{ExtensibleConfig, PRODUCT_API_VERSION};
use bookclerk_source::abi::{
    self as source_abi, credentials_from_bytes, expand_candidates_params, scanned_title,
    DEFAULT_EXTERNAL_SORT_KEY, DEFAULT_LIST_DEALS_LIMIT,
};
use bookclerk_source::{
    CatalogHit, CatalogSearchOpts, ContentSource, ExpandSeed, FetchOptions, FetchedPdf,
    LoginOptions, OAuthProgress, PortalAuthMode, PriceLookup, PricedAnswer, PurchaseHintOpts,
    ScanOptions, ScanSummary, SignInHttpRequest, SignInHttpResponse, SourceAccount, SourceBrand,
    SourceFetch, SourcePurchaseHint,
};
use serde_json::Value;
use tracing::Instrument;

use bookclerk_library::CdmService;

use super::fetch_drain::FetchDrain;
use super::named_media::NamedMedia;
use super::scan_pass::{run_pass, PassIo};
use super::sign_in_refresh::{
    read_in_time, ready_sign_in, stored_sign_in, ReadySignIn, SignIns, REFRESH_AHEAD,
    REFRESH_LIMIT, REFRESH_START, SAVE_LIMIT,
};
use super::store_download::StoreDownload;
use crate::discover::DiscoveredPlugin;
use crate::jail::plugin_data_dir;
use crate::no_follow::{walk, EntryKind, Unreadable, WalkError, WalkLimits};
use crate::protocol::{
    CatalogDetailParams, FetchTitleParams, ListDealsParams, LoginCompleteParams, LoginParams,
    LoginResult, OriginHeader, RevokeAccountParams, ScanParams, SearchCatalogParams, SignInRequest,
};
use crate::rpc_session::{PluginSession, SessionServices, HOST_SHARED_ACCOUNT};
use crate::CredentialSharing;
use crate::Result;

/// How often a guest's `fetchTitle` is checked against the acquire's
/// cancel flag and scratch budget ([`FetchStop`]).
const FETCH_STOP_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// What stops a guest's `fetchTitle` before it answers: the acquire's
/// cooperative cancel (a cancelled job, a lost fence, the host's own quota
/// watchdog) and its scratch budget, measured on the guest's own `TMPDIR`,
/// where a storefront may download and unpack the title before it streams
/// the files back. The drain that follows is stopped by the cancel alone
/// ([`FetchStop::race_cancel`]); it charges its own bytes ([`FetchDrain`]).
///
/// The check runs on the plugin's vat thread, racing the call there, so
/// stopping drops the in-flight request: the guest is told the call is
/// over and the session is free for the next call.
#[derive(Debug, Clone)]
struct FetchStop {
    /// The acquire's cancel flag, when it has one.
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// The guest's scratch directory (its `TMPDIR`).
    dir: PathBuf,
    /// Whether the guest's other calls run while this fetch does (it is a
    /// storage destination too), so files in `dir` may be theirs. A stopped
    /// fetch then removes nothing; removing the download's files is left to
    /// the guest.
    shared: bool,
    /// What bounds the bytes the fetch adds to `dir`, when bounded.
    budget: Option<Arc<dyn bookclerk_source::ScratchBudget>>,
}

impl FetchStop {
    /// The stop for one fetch with `opts`, measuring `dir`, which the
    /// guest's other calls may write to meanwhile when `shared`.
    fn new(opts: &FetchOptions, dir: PathBuf, shared: bool) -> Self {
        Self {
            cancel: opts.cancel.clone(),
            dir,
            shared,
            budget: opts.budget.clone(),
        }
    }

    /// What `dir` holds before the guest's call starts: its paths, for the
    /// cleanup of a stopped fetch, and its size, for the budget.
    async fn baseline(&self) -> FetchBaseline {
        FetchBaseline {
            // A scratch that cannot be listed whole is left as it is:
            // anything the listing missed would look like this fetch's and
            // be removed.
            earlier: if self.shared {
                None
            } else {
                dir_paths(&self.dir).await.ok()
            },
            start: match self.budget {
                // Too large to measure now is too large at the first poll,
                // which ends the fetch.
                Some(_) => dir_bytes(&self.dir).await.unwrap_or(0),
                None => 0,
            },
        }
    }

    /// Runs the guest's `fetch` until it answers or must stop.
    ///
    /// Takes [`Self::baseline`] first, so nothing the fetch writes is
    /// mistaken for an earlier file. On a stop, `fetch` is dropped (ending
    /// the guest's call) before the cleanup starts, so an answer that
    /// arrives meanwhile cannot cut the cleanup short and nothing the call
    /// writes while it ends is left behind.
    ///
    /// # Arguments
    ///
    /// * `fetch` - the guest's `fetchTitle` call, not yet started.
    ///
    /// # Returns
    ///
    /// The guest's answer when it comes first.
    ///
    /// # Errors
    ///
    /// The error the call ends with when it is stopped:
    /// [`bookclerk_plugin_sdk::PluginError::cancelled`] or, over budget,
    /// [`bookclerk_plugin_sdk::PluginError::limit_exceeded`]. Before it
    /// returns, it removes what this fetch added to `dir` (each file or
    /// folder, at any depth, that was not there when the call started), so
    /// a stopped download leaves nothing behind; what an earlier fetch left
    /// stays, since its acquire may still be reading it. A file a catalog
    /// lookup has there at that moment goes too, which can fail that lookup.
    /// When `dir` could not be listed whole as the call started, or the
    /// guest's storage calls run meanwhile ([`Self::shared`]), nothing is
    /// removed.
    async fn race<T, E: From<bookclerk_plugin_sdk::PluginError>>(
        self,
        fetch: impl std::future::Future<Output = std::result::Result<T, E>>,
    ) -> std::result::Result<T, E> {
        let FetchBaseline { earlier, start } = self.baseline().await;
        let stopped = {
            let fetch = std::pin::pin!(fetch);
            tokio::select! {
                biased;
                stopped = self.until_stopped(start) => stopped,
                out = fetch => return out,
            }
            // `fetch` is dropped here, ending the guest's call.
        };
        if let Some(earlier) = earlier {
            self.remove_added(&earlier).await;
        }
        Err(stopped.into())
    }

    /// Waits until the fetch must stop.
    ///
    /// The budget counts growth from `start`, the size `dir` had when the
    /// call started, and leaves out files an earlier fetch left there.
    /// Fetches run one at a time, so what `dir` gains is this fetch's own,
    /// but for what a call beside it adds meanwhile, which counts as well: a
    /// catalog lookup, a sign-in refresh or, when the guest is a storage
    /// destination too ([`Self::shared`]), a read or write there.
    ///
    /// # Returns
    ///
    /// The error the call ends with: [`bookclerk_plugin_sdk::PluginError::cancelled`]
    /// or, over budget, [`bookclerk_plugin_sdk::PluginError::limit_exceeded`]
    /// (`unavailable` when the budget cannot be checked). A scratch of more
    /// files than [`SCRATCH_WALK`] is over budget whatever they weigh.
    async fn until_stopped(&self, start: u64) -> bookclerk_plugin_sdk::PluginError {
        loop {
            tokio::time::sleep(FETCH_STOP_POLL).await;
            if self
                .cancel
                .as_ref()
                .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
            {
                return bookclerk_plugin_sdk::PluginError::cancelled("the acquire was cancelled");
            }
            if let Some(budget) = &self.budget {
                let used = match dir_bytes(&self.dir).await {
                    Ok(bytes) => bytes.saturating_sub(start),
                    Err(WalkError::TooLarge) => {
                        let most = u64::try_from(SCRATCH_WALK.entries).unwrap_or(u64::MAX);
                        return bookclerk_plugin_sdk::PluginError::limit_exceeded(
                            bookclerk_plugin_abi::LimitExceeded::new(
                                "files in the plugin's scratch folder",
                                most,
                                most.saturating_add(1),
                            ),
                        );
                    }
                    Err(WalkError::Io(err)) => {
                        return bookclerk_plugin_sdk::PluginError::unavailable(format!(
                            "the plugin's scratch folder cannot be measured: {err}"
                        ));
                    }
                };
                if let Err(why) = budget.cover(used).await {
                    return super::fetch_drain::denied(why);
                }
            }
        }
    }

    /// Runs `work` (the drain of a reply's files) until it finishes or the
    /// acquire is cancelled.
    ///
    /// # Arguments
    ///
    /// * `work` - the drain, not yet started.
    ///
    /// # Returns
    ///
    /// The work's output when it finishes first.
    ///
    /// # Errors
    ///
    /// [`bookclerk_plugin_sdk::PluginError::cancelled`] when the acquire is
    /// cancelled first; `work` is dropped before this returns, so no write
    /// of the drain is left in flight.
    async fn race_cancel<T, E: From<bookclerk_plugin_sdk::PluginError>>(
        &self,
        work: impl std::future::Future<Output = std::result::Result<T, E>>,
    ) -> std::result::Result<T, E> {
        let work = std::pin::pin!(work);
        tokio::select! {
            biased;
            stopped = self.until_cancelled() => Err(stopped.into()),
            out = work => out,
        }
    }

    /// Waits until the acquire is cancelled; never returns without a cancel
    /// flag.
    async fn until_cancelled(&self) -> bookclerk_plugin_sdk::PluginError {
        loop {
            tokio::time::sleep(FETCH_STOP_POLL).await;
            if self.cancelled() {
                return bookclerk_plugin_sdk::PluginError::cancelled("the acquire was cancelled");
            }
        }
    }

    /// Whether the acquire's cancel flag is set.
    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// Removes every path under `dir` that is not in `earlier`, deepest
    /// first, so a new folder is empty by the time it goes and a folder
    /// that was already there keeps its earlier files. Nothing is removed
    /// when `dir` cannot be listed whole.
    ///
    /// The guest keeps running while this happens, so each removal goes
    /// through [`super::scratch_remove::remove_under`], which follows no
    /// link in any component: a folder the guest swaps for a link to a
    /// host folder stops that removal instead of redirecting it.
    async fn remove_added(&self, earlier: &std::collections::BTreeSet<PathBuf>) {
        let Ok(now) = dir_paths(&self.dir).await else {
            return;
        };
        let mut added: Vec<PathBuf> = now.difference(earlier).cloned().collect();
        added.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        let dir = self.dir.clone();
        let removal = bookclerk_config::task::spawn_blocking(move || {
            for relative in added {
                if let Err(err) = super::scratch_remove::remove_under(&dir, &relative) {
                    tracing::debug!(
                        path = %relative.display(),
                        error = %err,
                        "could not remove a stopped fetch's file"
                    );
                }
            }
        });
        if let Err(err) = removal.await {
            tracing::warn!(error = %err, "the stopped fetch's cleanup did not finish");
        }
    }
}

/// What a fetch's scratch held before the guest's call started
/// ([`FetchStop::baseline`]).
#[derive(Debug)]
struct FetchBaseline {
    /// Every path under the scratch, or `None` when it could not be listed
    /// whole (a stopped fetch then removes nothing).
    earlier: Option<std::collections::BTreeSet<PathBuf>>,
    /// The scratch's size in bytes, when the fetch is bounded; 0 otherwise.
    start: u64,
}

/// How much of a guest's scratch the host walks: more than any title
/// unpacks to, and little enough to walk on every [`FETCH_STOP_POLL`].
const SCRATCH_WALK: WalkLimits = WalkLimits {
    entries: 100_000,
    depth: 64,
};

/// How much of a guest's scratch the host lists to remove what a stopped
/// fetch left there: well past [`SCRATCH_WALK`], because a fetch stopped for
/// having written too much is the one whose files most need to go.
const CLEANUP_WALK: WalkLimits = WalkLimits {
    entries: 1_000_000,
    depth: 128,
};

/// Every path under `dir`, relative to it, folders included; symbolic
/// links are listed, not followed.
///
/// # Errors
///
/// Returns the error of any folder that cannot be listed whole, and
/// [`WalkError::TooLarge`] past [`CLEANUP_WALK`].
async fn dir_paths(
    dir: &std::path::Path,
) -> std::result::Result<std::collections::BTreeSet<PathBuf>, WalkError> {
    walk_scratch(dir, |dir| {
        let mut paths = std::collections::BTreeSet::new();
        walk(dir, CLEANUP_WALK, Unreadable::Fails, |path, _| {
            paths.insert(path.to_path_buf());
        })?;
        Ok(paths)
    })
    .await
}

/// Bytes the files under `root` take together; a directory that cannot be
/// read, or a file that vanishes while it is walked, counts as empty.
///
/// # Errors
///
/// [`WalkError::TooLarge`] when `root` holds more than [`SCRATCH_WALK`]
/// lets the host look at.
async fn dir_bytes(root: &std::path::Path) -> std::result::Result<u64, WalkError> {
    walk_scratch(root, |root| {
        let mut total = 0u64;
        let walked = walk(
            root,
            SCRATCH_WALK,
            Unreadable::Skipped,
            |_, stat| match stat.kind {
                EntryKind::Folder => {}
                EntryKind::File | EntryKind::Other => total = total.saturating_add(stat.len),
            },
        );
        match walked {
            Ok(()) | Err(WalkError::Io(_)) => Ok(total),
            Err(WalkError::TooLarge) => Err(WalkError::TooLarge),
        }
    })
    .await
}

/// Runs `work` on `dir` off the async threads.
///
/// # Errors
///
/// The work's own error, and [`WalkError::Io`] when it did not finish.
async fn walk_scratch<T: Send + 'static>(
    dir: &std::path::Path,
    work: impl FnOnce(&std::path::Path) -> std::result::Result<T, WalkError> + Send + 'static,
) -> std::result::Result<T, WalkError> {
    let dir = dir.to_path_buf();
    bookclerk_config::task::spawn_blocking(move || work(&dir))
        .await
        .unwrap_or_else(|err| Err(WalkError::Io(std::io::Error::other(err))))
}

/// Longest a guest may spend signing an account out at the store before the
/// host deletes the account's credentials without it.
///
/// With [`REVOKE_ACCOUNT_QUEUE_GRACE`] it stays inside the daemon's default
/// 8 s API deadline, which also bounds the Accounts revoke route.
const REVOKE_ACCOUNT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

/// Extra time a revoke may wait behind another call on the same plugin
/// session before its own [`REVOKE_ACCOUNT_TIMEOUT`] starts.
const REVOKE_ACCOUNT_QUEUE_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// Longest a guest may spend on one `readPersonalState`, `writePersonalState`
/// or `listWantedTitles` call. The calls run on the account's storefront
/// session, which takes one storefront call at a time, so a guest that
/// never answers would otherwise hold every later call on the session.
const PERSONAL_STATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Longest a guest may spend on one `listEpisodes` call: one feed, which may
/// be some tens of megabytes from a slow site.
const LIST_EPISODES_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

/// External content source backed by a discovered plugin binary.
pub struct ExternalSource {
    /// Cap'n Proto session (never given `library.db`); opened once with the
    /// granted plugin config table as the `CONFIG` binding.
    session: Arc<PluginSession>,
    /// `CONFIG` payload passed to `PluginWorker.open`.
    opened_config: ExtensibleConfig,
    /// `SECRETS` payload passed to `PluginWorker.open`.
    opened_secrets: ExtensibleConfig,
    /// Operator-facing storefront name from `describe()` or the manifest.
    display_name: String,
    /// UI brand colors and icon from `describe()`, or a slate fallback.
    brand: SourceBrand,
    /// `oauth` vs password login, from `describe()`.
    auth_mode: PortalAuthMode,
    /// Leaked `describe()` aliases used as extra storefront ids.
    aliases: &'static [&'static str],
    /// Registry sort order from `describe()` (`200` when the guest omits it).
    sort_key: u32,
    /// Declared `CatalogCapabilities.detailByIsbn` from `describe()`.
    detail_by_isbn: bool,
    /// Declared `CatalogCapabilities.detailByProductId` from `describe()`.
    detail_by_product_id: bool,
    /// Declared `CatalogCapabilities.priceByIsbn` from `describe()`.
    price_by_isbn: bool,
    /// Declared `CatalogCapabilities.priceByAsin` from `describe()`.
    price_by_asin: bool,
    /// Declared `CatalogCapabilities.qualityOffers` from `describe()`.
    quality_offers: bool,
    /// Declared `CatalogCapabilities.seriesListing` from `describe()`.
    series_listing: bool,
    /// Declared `CatalogCapabilities.contributorListing` from `describe()`.
    contributor_listing: bool,
    /// Declared `CatalogCapabilities.relatedListing` from `describe()`.
    related_listing: bool,
    /// Declared `CatalogCapabilities.openTitles` from `describe()`, when
    /// the rest of the declaration allows it ([`open_titles`]).
    open_titles: bool,
    /// Declared `CatalogCapabilities.storeRecords` from `describe()`.
    store_records: bool,
    /// Declared `CatalogCapabilities.episodeListing` / `showAddresses`, when
    /// the rest of the declaration allows it ([`show_support`]).
    show_support: bookclerk_source::ShowSupport,
    /// Declared `CatalogCapabilities.feeds` from `describe()`.
    feeds: bool,
    /// Declared `CatalogCapabilities.personalReads` / `personalWrites`.
    personal_state: bookclerk_source::PersonalStateSupport,
    /// Declared `[acquire]` download pace from the manifest.
    acquire_pace: bookclerk_library::pacing::AcquirePace,
    /// Scoped data directory for this plugin only.
    plugin_data_dir: PathBuf,
    /// `CONFIG` object delivered to the guest (also the spawn config table).
    source_config: Value,
    /// Deployment instance id. Unset for transitional, non-deployed spawns.
    plugin_instance_id: Option<String>,
    /// Store credentials a library handed with a job, by account
    /// id. When set they are the only credentials this source uses.
    handed: Option<Arc<HandedCredentials>>,
    /// For handed credentials, the CDM service each account's owner allowed
    /// ([`Self::with_handed_cdm_services`]).
    handed_cdm_services: std::collections::BTreeMap<String, String>,
    /// Where credentials the guest refreshed go for handed credentials (the
    /// owner, over the job's fence); unset, they are dropped with a warning.
    refresh_sink: Option<Arc<dyn RefreshedCredentialSink>>,
    /// The storefront declares `credentials = "single_keeper"` (or leaves
    /// the key out): one instance keeps each account's login fresh.
    single_keeper: bool,
    /// The plugin is a storage destination too, served by this same
    /// session: a title's download must not hold the session's queue.
    serves_storage: bool,
    /// Held by a running title fetch, so fetches of this source run one at
    /// a time even when they do not hold the session's queue.
    fetching: Arc<tokio::sync::Mutex<()>>,
    /// When each account's sign-in is next due a refresh.
    sign_ins: Arc<SignIns>,
}

/// Whether the store's titles are open: `catalog.openTitles`, honoured only
/// for a store with no sign-in (`portalAuthMode = none`) that answers
/// `catalogDetail` by product id, as the ABI asks. A declaration without
/// those is logged and ignored, so a store with accounts never has titles
/// taken without one.
fn open_titles(
    plugin: &str,
    auth_mode: PortalAuthMode,
    catalog: &bookclerk_plugin_sdk::CatalogCapabilities,
) -> bool {
    if !catalog.open_titles {
        return false;
    }
    let honoured = auth_mode == PortalAuthMode::None && catalog.detail_by_product_id;
    if !honoured {
        tracing::warn!(
            plugin,
            "ignoring catalog.openTitles: it needs portalAuthMode `none` and detailByProductId"
        );
    }
    honoured
}

/// How the store lists shows: `catalog.episodeListing`, honoured only for a
/// store with no sign-in (`portalAuthMode = none`), since the host holds a
/// show's episodes as free titles. `catalog.showAddresses` says a patron
/// names the show by its address.
fn show_support(
    plugin: &str,
    auth_mode: PortalAuthMode,
    catalog: &bookclerk_plugin_sdk::CatalogCapabilities,
) -> bookclerk_source::ShowSupport {
    use bookclerk_source::ShowSupport;
    match (catalog.episode_listing, auth_mode == PortalAuthMode::None) {
        (true, true) if catalog.show_addresses => ShowSupport::ByAddress,
        (true, true) => ShowSupport::ByProductId,
        (true, false) => {
            tracing::warn!(
                plugin,
                "ignoring catalog.episodeListing: it needs portalAuthMode `none`"
            );
            ShowSupport::None
        }
        (false, _) => ShowSupport::None,
    }
}

/// Why a `listEpisodes` call failed, for a caller that may show the words:
/// the show's address, registered with redaction when it was read, is taken
/// out of them.
fn episode_list_error(err: crate::PluginError) -> bookclerk_source::EpisodeListError {
    use bookclerk_plugin_abi::PluginErrorCode;
    use bookclerk_source::EpisodeListError;
    let words = bookclerk_config::redact_str;
    match err {
        crate::PluginError::RateLimited { retry_after, .. } => {
            EpisodeListError::RateLimited(retry_after)
        }
        crate::PluginError::NotFound(message) => EpisodeListError::NotFound(words(&message)),
        crate::PluginError::Abi { code, message, .. }
            if code == PluginErrorCode::NotFound.as_str() =>
        {
            EpisodeListError::NotFound(words(&message))
        }
        crate::PluginError::Abi { code, message, .. }
            if code == PluginErrorCode::Unauthorized.as_str() =>
        {
            EpisodeListError::SignInNeeded(words(&message))
        }
        other => EpisodeListError::Failed(words(&other.to_string())),
    }
}

/// Receives the credentials a guest refreshed while it used credentials an
/// library handed with a job (`ScanPage.refreshedCredentials`,
/// `PlainFetch.refreshedCredentials`), already checked against the ABI
/// bounds. The daemon writes them back to the owner under the job's fence.
///
/// One sink serves a whole job, so the job's later guest calls (the next
/// title of an acquire, a fetch after a scan) are sent the refreshed
/// credentials ([`Self::latest`]) rather than the stale handed ones.
#[async_trait::async_trait]
pub trait RefreshedCredentialSink: Send + Sync {
    /// Hands back `credentials`, the guest's refreshed credentials for
    /// `account_id`. Failures are the sink's to log; the job goes on.
    async fn refreshed(&self, account_id: &str, credentials: Vec<u8>);

    /// The newest credentials handed to [`Self::refreshed`] for
    /// `account_id` during this job, if any; they replace the handed ones.
    fn latest(&self, account_id: &str) -> Option<Vec<u8>>;

    /// The guest refused `account_id`'s expired sign-in, which the owner
    /// said a branch keeps (`refreshKeptElsewhere`): the job fails, and its
    /// runner tells the owner so it asks that branch to refresh. The
    /// default ignores it.
    fn kept_elsewhere_refused(&self, account_id: &str) {
        let _ = account_id;
    }

    /// The guest needed an outside service that hands out Widevine device
    /// files, which `account_id`'s owner has not allowed: the job fails, and
    /// its runner tells the owner's library so it asks them. The default
    /// ignores it.
    fn cdm_service_refused(&self, account_id: &str) {
        let _ = account_id;
    }
}

/// The error a call on handed credentials fails with when the guest refused
/// `account_id`'s expired sign-in as kept elsewhere, after telling `sink`.
fn handed_refusal(
    sink: Option<&dyn RefreshedCredentialSink>,
    account_id: &str,
) -> bookclerk_source::SourceError {
    if let Some(sink) = sink {
        sink.kept_elsewhere_refused(account_id);
    }
    bookclerk_source::SourceError::Auth(format!(
        "the sign-in for account `{account_id}` has expired and is kept by a branch; \
         the library was told so"
    ))
}

/// Where credentials a guest refreshed go
/// ([`keep_refreshed_credentials`]).
enum RefreshTarget<'a> {
    /// The credentials were handed with a host job: the refreshed ones go
    /// to the sink (the owner), or are dropped with a warning without one.
    Handed(Option<&'a dyn RefreshedCredentialSink>),
    /// This install's own account, stored in the scope (none: not stored).
    Local(Option<&'a SourceScope>),
    /// This install's account of a single-keeper storefront: stored as
    /// [`Self::Local`] unless a branch keeps the account for this library,
    /// which pushes its own sign-ins instead.
    SingleKeeper(&'a SourceScope),
}

/// [`RefreshTarget`] holding its parts, for a task that outlives the call
/// that made it.
enum OwnedRefreshTarget {
    /// As [`RefreshTarget::Handed`].
    Handed(Option<Arc<dyn RefreshedCredentialSink>>),
    /// As [`RefreshTarget::Local`].
    Local(Option<SourceScope>),
    /// As [`RefreshTarget::SingleKeeper`].
    SingleKeeper(SourceScope),
}

impl OwnedRefreshTarget {
    /// The target, borrowed.
    fn borrowed(&self) -> RefreshTarget<'_> {
        match self {
            Self::Handed(sink) => RefreshTarget::Handed(sink.as_deref()),
            Self::Local(scope) => RefreshTarget::Local(scope.as_ref()),
            Self::SingleKeeper(scope) => RefreshTarget::SingleKeeper(scope),
        }
    }
}

/// Keeps credentials a guest of `plugin` handed back after refreshing those
/// of `account_id`, which it was sent as `sent`.
///
/// For handed credentials they go to the refresh sink (the owner); for
/// this install's own accounts they replace the stored credentials only
/// while those are still `sent`, so a sign-in that happened meanwhile wins
/// ([`SourceScope::replace_refreshed_credentials`]). An empty blob means
/// nothing changed. The value is registered for redaction before it is
/// sent or stored.
///
/// # Errors
///
/// Returns an error when the blob breaks the ABI bounds, `sent` is not
/// JSON, or storing it fails.
async fn keep_refreshed_credentials(
    plugin: &str,
    target: RefreshTarget<'_>,
    account_id: &str,
    sent: &[u8],
    refreshed: Vec<u8>,
) -> bookclerk_source::Result<bool> {
    if refreshed.is_empty() {
        return Ok(false);
    }
    bookclerk_plugin_abi::validate_refreshed_credentials(&refreshed)
        .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
    // Registered before anything else, whether the refresh is stored,
    // handed back or discarded: the guest's process held it either way.
    bookclerk_config::register_secret_bytes(&refreshed);
    let (scope, keeping) = match target {
        RefreshTarget::Handed(Some(sink)) => {
            sink.refreshed(account_id, refreshed).await;
            return Ok(true);
        }
        RefreshTarget::Handed(None) => {
            tracing::warn!(
                plugin,
                account_id,
                "the guest refreshed handed credentials, but nothing takes them back"
            );
            return Ok(false);
        }
        RefreshTarget::Local(None) => {
            tracing::warn!(
                plugin,
                account_id,
                "the guest refreshed credentials with no library to keep them in"
            );
            return Ok(false);
        }
        RefreshTarget::Local(Some(scope)) => (scope, RefreshKeeping::Shared),
        RefreshTarget::SingleKeeper(scope) => {
            let keeper = scope
                .keeping_branch(account_id)
                .await
                .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
            if let Some(node_id) = keeper {
                tracing::info!(
                    plugin,
                    account_id,
                    %node_id,
                    "a branch keeps this account's sign-in; the guest's refresh is not saved here"
                );
                return Ok(false);
            }
            (scope, RefreshKeeping::SingleKeeper)
        }
    };
    let sent = credentials_from_bytes(sent)?;
    let stored = scope
        .replace_refreshed_credentials(account_id, &sent, &refreshed, keeping)
        .await
        .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
    if !stored {
        tracing::info!(
            plugin,
            account_id,
            "kept the account's newer credentials over the guest's refreshed ones"
        );
    }
    Ok(stored)
}

/// Asks the branch that keeps `account_id` for this library to refresh its
/// sign-in now, after a guest of `plugin` refused the expired sign-in it was
/// told not to refresh (`refresh_kept_elsewhere`), and returns the error the
/// call fails with ([`bookclerk_source::SourceError::SignInKeptElsewhere`]
/// when a branch was asked). A failed request is logged: the keeper still
/// refreshes ahead of expiry on its own.
async fn ask_keeper_to_refresh(
    plugin: &str,
    scope: &SourceScope,
    account_id: &str,
) -> bookclerk_source::SourceError {
    match scope.request_keeper_refresh(account_id).await {
        Ok(true) => {
            tracing::info!(
                plugin,
                account_id,
                "the sign-in a branch keeps has expired; asked that branch to refresh it"
            );
            return bookclerk_source::SourceError::SignInKeptElsewhere(format!(
                "the sign-in for account `{account_id}` has expired and is kept by a branch; \
                 that branch was asked to refresh it"
            ));
        }
        Ok(false) => tracing::warn!(
            plugin,
            account_id,
            "the guest refused a sign-in as kept elsewhere, but no branch keeps it"
        ),
        Err(err) => tracing::warn!(
            plugin,
            account_id,
            error = %err,
            "could not ask the branch that keeps this sign-in to refresh it"
        ),
    }
    bookclerk_source::SourceError::Auth(format!(
        "the sign-in for account `{account_id}` has expired and is kept by a branch, \
         which could not be asked to refresh it"
    ))
}

/// The CDM service a fetch for `account_id` may use, as the guest is told
/// (`FetchOptions.widevineCdmProvider`).
///
/// # Arguments
///
/// * `handed` - For credentials handed with a job, the service each
///   account's owner allowed; `None` for this install's own accounts.
/// * `scope` - The library that holds the account.
/// * `account_id` - The account.
/// * `setting` - This install's `output.widevine_cdm_provider`.
///
/// # Returns
///
/// `off` when this install turned the service off, `None` when the
/// account's owner has not allowed it.
///
/// # Errors
///
/// Returns the read error.
async fn allowed_cdm_service(
    handed: Option<&std::collections::BTreeMap<String, String>>,
    scope: &SourceScope,
    account_id: &str,
    setting: Option<&str>,
) -> bookclerk_source::Result<Option<String>> {
    let Some(service) = CdmService::from_setting(setting) else {
        return Ok(Some("off".into()));
    };
    if let Some(handed) = handed {
        return Ok(handed.get(account_id).cloned());
    }
    let allowed = scope
        .store()
        .cdm_service_allowed(scope.plugin_key(), account_id, &service)
        .await?;
    Ok(allowed.then(|| service.as_wire().to_owned()))
}

/// Puts the question whether the CDM service may be used to `account_id`'s
/// owner, after a guest of `plugin` needed it. A failed write is logged:
/// the next download that needs the service asks again.
async fn ask_cdm_consent(
    plugin: &str,
    scope: &SourceScope,
    account_id: &str,
    setting: Option<&str>,
) {
    let Some(service) = CdmService::from_setting(setting) else {
        return;
    };
    if let Err(err) = scope
        .store()
        .ask_cdm_consent(scope.plugin_key(), account_id, &service)
        .await
    {
        tracing::warn!(
            plugin,
            account_id,
            error = %err,
            "could not ask the account's owner about the Widevine device service"
        );
    }
}

/// The error a fetch fails with when `account_id`'s owner has not allowed
/// the CDM service it needs.
fn cdm_service_error(account_id: &str) -> bookclerk_source::SourceError {
    bookclerk_source::SourceError::api(format!(
        "this title needs a Widevine device file, and the owner of account `{account_id}` has \
         not allowed getting one from an outside service; they can allow it on the Accounts \
         page, and the title can then be downloaded again"
    ))
}

/// What a store's stop part-way through a write means to the sync.
///
/// # Arguments
///
/// * `result` - The validated reply.
///
/// # Returns
///
/// The error for its `stopCode`: a rate limit with its wait, a refused
/// sign-in, or another store failure; `None` when the store tried every
/// change.
fn write_stop(
    result: &bookclerk_plugin_abi::WritePersonalStateResult,
) -> Option<bookclerk_source::SourceError> {
    let code = result.stop_code.as_deref().filter(|c| !c.is_empty())?;
    let reason = result
        .stop_message
        .clone()
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("the store stopped taking changes ({code})"));
    Some(
        if code == bookclerk_plugin_abi::PluginErrorCode::RateLimited.as_str() {
            bookclerk_source::SourceError::RateLimited(
                result
                    .stop_retry_after_ms
                    .filter(|ms| *ms > 0)
                    .map(std::time::Duration::from_millis),
            )
        } else if code == bookclerk_plugin_abi::PluginErrorCode::Unauthorized.as_str() {
            bookclerk_source::SourceError::Auth(reason)
        } else {
            bookclerk_source::SourceError::api(reason)
        },
    )
}

/// Credentials handed with a host job, zeroized on drop and never shown by
/// `Debug`.
struct HandedCredentials(std::collections::BTreeMap<String, HandedCredential>);

/// One account's credentials handed with a host job.
struct HandedCredential {
    /// The credential blob, zeroized on drop.
    value: zeroize::Zeroizing<Vec<u8>>,
    /// The owner said a branch keeps this sign-in for it, so the guest must
    /// not refresh it here (`refreshKeptElsewhere`).
    refresh_kept_elsewhere: bool,
}

impl std::fmt::Debug for HandedCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

/// The guest's `refreshCredentials`, holding its parts for a task that
/// outlives the call that made it.
struct GuestRefresh {
    /// The guest's session.
    session: Arc<PluginSession>,
    /// The plugin's id, for logs.
    plugin: String,
    /// The `sourceConfig` sent with the call.
    source_config: ExtensibleConfig,
    /// Where the renewed credentials go.
    target: OwnedRefreshTarget,
    /// How long a renewed sign-in the library cannot store is offered again
    /// ([`SAVE_LIMIT`]).
    save_for: std::time::Duration,
}

/// Longest pause between two tries to store a renewed sign-in.
const SAVE_PAUSE_MAX: std::time::Duration = std::time::Duration::from_secs(10);

impl GuestRefresh {
    /// True when a branch keeps the sign-in of `account_id`, so this
    /// install must not refresh it.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be read.
    async fn kept_elsewhere(&self, account_id: &str) -> bookclerk_source::Result<bool> {
        match &self.target {
            OwnedRefreshTarget::SingleKeeper(scope) => Ok(scope
                .keeping_branch(account_id)
                .await
                .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?
                .is_some()),
            OwnedRefreshTarget::Local(_) | OwnedRefreshTarget::Handed(_) => Ok(false),
        }
    }

    /// Asks the guest to renew `credentials`, the stored sign-in of
    /// `account_id`, when its access token expires within `within`, and
    /// stores what it hands back. The caller holds the account's
    /// [`super::RefreshLease`].
    ///
    /// # Returns
    ///
    /// What the refresh did; `None` when the guest does not refresh on
    /// request.
    ///
    /// # Errors
    ///
    /// As [`ContentSource::refresh_credentials`].
    async fn refresh(
        &self,
        account_id: &str,
        credentials: Vec<u8>,
        within: std::time::Duration,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CredentialRefresh>> {
        self.session.require_binding("secrets")?;
        let params = bookclerk_plugin_sdk::RefreshCredentialsParams {
            account_id: account_id.to_string(),
            credentials: credentials.clone(),
            source_config: self.source_config.clone(),
            refresh_within_ms: u64::try_from(within.as_millis()).unwrap_or(u64::MAX),
        };
        let mut result = match self.ask(params).await {
            Ok(result) => result,
            Err(crate::PluginError::Abi { code, .. }) if code == "unsupported" => return Ok(None),
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(crate::PluginError::Abi { code, message, .. }) if code == "unauthorized" => {
                return Err(bookclerk_source::SourceError::Auth(message));
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        let refreshed = result
            .refreshed_credentials
            .take()
            .filter(|bytes| !bytes.is_empty());
        self.keep(
            account_id,
            &credentials,
            refreshed,
            result.valid_until_unix_ms,
        )
        .await
        .map(Some)
    }

    /// Calls the guest beside the session's queue, since the account's lease
    /// is held: it must not wait for another account's long download. A call
    /// that cannot start within [`REFRESH_START`] is never made; one that
    /// started runs to its answer, or [`REFRESH_LIMIT`].
    ///
    /// # Errors
    ///
    /// Returns the guest's error, or that the call did not start or answer
    /// in time.
    async fn ask(
        &self,
        params: bookclerk_plugin_sdk::RefreshCredentialsParams,
    ) -> crate::Result<bookclerk_plugin_sdk::RefreshCredentialsResult> {
        let (starting, mut started) = tokio::sync::oneshot::channel::<()>();
        let call = self.session.storefront_beside_queue(move |src| async move {
            if starting.send(()).is_err() {
                return Err(bookclerk_plugin_sdk::PluginError::unavailable(
                    "the refresh is no longer wanted",
                ));
            }
            tokio::time::timeout(REFRESH_LIMIT, src.refresh_credentials(params))
                .await
                .unwrap_or_else(|_| {
                    Err(bookclerk_plugin_sdk::PluginError::deadline_exceeded(
                        format!(
                            "refreshCredentials took longer than {} s",
                            REFRESH_LIMIT.as_secs()
                        ),
                    ))
                })
        });
        tokio::pin!(call);
        if let Ok(answer) = tokio::time::timeout(REFRESH_START, &mut call).await {
            return answer;
        }
        // Closed first, so the call either started before this or never will.
        started.close();
        if started.try_recv().is_err() {
            return Err(crate::PluginError::unavailable(
                "the plugin was too busy to start a sign-in refresh",
            ));
        }
        call.await
    }

    /// Stores `refreshed`, which the guest renewed from the stored sign-in
    /// `sent`. The store has used `sent` up, so a library that cannot write
    /// is asked again, with growing pauses, for `save_for`; the account's
    /// lease keeps others from presenting `sent` meanwhile.
    ///
    /// # Returns
    ///
    /// What the refresh did.
    ///
    /// # Errors
    ///
    /// Returns an error when the blob breaks the ABI bounds or could not be
    /// stored.
    async fn keep(
        &self,
        account_id: &str,
        sent: &[u8],
        refreshed: Option<Vec<u8>>,
        valid_until: Option<u64>,
    ) -> bookclerk_source::Result<bookclerk_source::CredentialRefresh> {
        let mut kept = None;
        if let Some(refreshed) = refreshed {
            // What no library could store is not worth another try.
            bookclerk_plugin_abi::validate_refreshed_credentials(&refreshed)
                .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
            credentials_from_bytes(&refreshed)?;
            let give_up = tokio::time::Instant::now() + self.save_for;
            let mut pause = std::time::Duration::from_secs(1);
            kept = Some(loop {
                // A save that hangs is given up too: the lease must outlast it.
                let stored = tokio::time::timeout_at(
                    give_up,
                    keep_refreshed_credentials(
                        &self.plugin,
                        self.target.borrowed(),
                        account_id,
                        sent,
                        refreshed.clone(),
                    ),
                )
                .await
                .unwrap_or_else(|_| {
                    Err(bookclerk_source::SourceError::api(
                        "the library took too long to store a renewed sign-in",
                    ))
                });
                match stored {
                    Ok(stored) => break stored,
                    Err(err) if tokio::time::Instant::now() + pause > give_up => return Err(err),
                    Err(err) => tracing::warn!(
                        plugin = self.plugin,
                        account_id,
                        error = %err,
                        "could not store a renewed sign-in; trying again"
                    ),
                }
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(SAVE_PAUSE_MAX);
            });
        }
        Ok(match kept {
            // The refresh was not kept (a newer sign-in replaced the one it
            // renewed): its expiry says nothing about the stored sign-in, so
            // the keeper checks again on its next pass.
            Some(false) => bookclerk_source::CredentialRefresh {
                refreshed: false,
                valid_until_unix_ms: Some(0),
            },
            Some(true) | None => bookclerk_source::CredentialRefresh {
                refreshed: kept.is_some(),
                valid_until_unix_ms: valid_until,
            },
        })
    }
}

/// What a storefront's manifest and `describe` answer say about it: the
/// values the host reads without calling the guest.
pub(crate) struct SourceFacts {
    /// Operator-facing name.
    pub(crate) display_name: String,
    /// UI brand, or a neutral one.
    pub(crate) brand: SourceBrand,
    /// How an account connects.
    pub(crate) auth_mode: PortalAuthMode,
    /// Extra storefront ids, the manifest id included.
    pub(crate) aliases: &'static [&'static str],
    /// Registry sort order.
    pub(crate) sort_key: u32,
    /// Whether catalog detail answers ISBN lookups.
    pub(crate) detail_by_isbn: bool,
    /// Whether catalog detail answers the store's own product ids.
    pub(crate) detail_by_product_id: bool,
    /// Whether purchase hints price by exact ISBN.
    pub(crate) price_by_isbn: bool,
    /// Whether purchase hints price by exact ASIN.
    pub(crate) price_by_asin: bool,
    /// Whether the store answers quality offers.
    pub(crate) quality_offers: bool,
    /// Whether the store lists series by its own series ids.
    pub(crate) series_listing: bool,
    /// Whether the store lists contributors by its own ids for them.
    pub(crate) contributor_listing: bool,
    /// Whether the store answers a product's related list.
    pub(crate) related_listing: bool,
    /// Whether the store's titles are free to download with no sign-in.
    pub(crate) open_titles: bool,
    /// Whether the store answers a request for a title's records alone.
    pub(crate) store_records: bool,
    /// Which shows the store lists the episodes of.
    pub(crate) show_support: bookclerk_source::ShowSupport,
    /// Whether the store publishes ranked feeds.
    pub(crate) feeds: bool,
    /// Which parts of an account holder's own state the store reads and
    /// writes.
    pub(crate) personal_state: bookclerk_source::PersonalStateSupport,
    /// The declared `[acquire]` pace.
    pub(crate) acquire_pace: bookclerk_library::pacing::AcquirePace,
}

impl SourceFacts {
    /// Reads the facts of one storefront.
    ///
    /// # Arguments
    ///
    /// * `manifest` - the installed manifest.
    /// * `describe` - what the guest answered, now or before the host last
    ///   stopped.
    pub(crate) fn derive(
        manifest: &bookclerk_plugin_manifest::PluginManifest,
        describe: &bookclerk_plugin_abi::PluginDescribe,
    ) -> Self {
        let display_name = describe
            .display_name
            .clone()
            .or_else(|| manifest.name.clone())
            .unwrap_or_else(|| manifest.id.clone());
        let brand = brand_from_abi(describe.brand.as_ref(), &manifest.id, &display_name);
        let auth_mode = match describe.portal_auth_mode {
            bookclerk_plugin_sdk::PortalAuthMode::Oauth => PortalAuthMode::Oauth,
            bookclerk_plugin_sdk::PortalAuthMode::Password
            | bookclerk_plugin_sdk::PortalAuthMode::Unspecified => PortalAuthMode::Password,
            bookclerk_plugin_sdk::PortalAuthMode::None => PortalAuthMode::None,
        };
        let mut alias_list = describe.aliases.clone();
        if !alias_list
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&manifest.id))
        {
            alias_list.push(manifest.id.clone());
        }
        let aliases = leak_str_slice(&alias_list, &[]);
        let sort_key = if describe.sort_key == 0 {
            DEFAULT_EXTERNAL_SORT_KEY
        } else {
            describe.sort_key
        };
        let detail_by_isbn = describe.catalog.detail_by_isbn;
        let detail_by_product_id = describe.catalog.detail_by_product_id;
        let price_by_isbn = describe.catalog.price_by_isbn;
        let price_by_asin = describe.catalog.price_by_asin;
        let quality_offers = describe.catalog.quality_offers;
        let series_listing = describe.catalog.series_listing;
        let contributor_listing = describe.catalog.contributor_listing;
        let related_listing = describe.catalog.related_listing;
        let open_titles = open_titles(&manifest.id, auth_mode, &describe.catalog);
        let store_records = describe.catalog.store_records;
        let show_support = show_support(&manifest.id, auth_mode, &describe.catalog);
        let feeds = describe.catalog.feeds;
        let personal_state = bookclerk_source::PersonalStateSupport {
            reads: describe.catalog.personal_reads.clone(),
            writes: describe.catalog.personal_writes.clone(),
            matching: describe.catalog.personal_match,
            wanted_titles: describe.catalog.wanted_titles,
            rating_scale: describe.catalog.rating_scale.clone(),
        };
        let acquire_pace = manifest.acquire.as_ref().map_or_else(
            bookclerk_library::pacing::AcquirePace::default,
            |declared| {
                bookclerk_library::pacing::AcquirePace::from_declared(
                    declared.downloads_per_day,
                    declared.min_gap_seconds,
                    declared.cooldown_seconds,
                )
            },
        );
        Self {
            display_name,
            brand,
            auth_mode,
            aliases,
            sort_key,
            detail_by_isbn,
            detail_by_product_id,
            price_by_isbn,
            price_by_asin,
            quality_offers,
            series_listing,
            contributor_listing,
            related_listing,
            open_titles,
            store_records,
            show_support,
            feeds,
            personal_state,
            acquire_pace,
        }
    }
}

impl ExternalSource {
    /// Spawn with bindings already resolved for one plugin instance.
    ///
    /// Does not look up an instance by plugin key. See
    /// [`crate::prepare_open_for_instance`] for how the bindings are built.
    ///
    /// # Errors
    ///
    /// Returns an error when the guest cannot start or `open` fails.
    pub async fn spawn_prepared(
        plugin: &DiscoveredPlugin,
        config: &Config,
        services: SessionServices,
        prepared: crate::instance_bindings::PreparedOpen,
    ) -> Result<Self> {
        if plugin.manifest.api_version != PRODUCT_API_VERSION {
            return Err(crate::PluginError::message(format!(
                "plugin `{}` api_version {} is not supported",
                plugin.manifest.id, plugin.manifest.api_version
            )));
        }
        let opened_config = prepared.bindings.config.clone();
        let opened_secrets = prepared.bindings.secrets.clone();
        let session = Arc::new(
            PluginSession::spawn_with(
                plugin,
                config,
                prepared.spawn_config_table.clone(),
                HOST_SHARED_ACCOUNT,
                &[],
                services,
            )
            .await?,
        );
        let source_config = prepared.granted_config;
        let SourceFacts {
            display_name,
            brand,
            auth_mode,
            aliases,
            sort_key,
            detail_by_isbn,
            detail_by_product_id,
            price_by_isbn,
            price_by_asin,
            quality_offers,
            series_listing,
            contributor_listing,
            related_listing,
            open_titles,
            store_records,
            show_support,
            feeds,
            personal_state,
            acquire_pace,
        } = SourceFacts::derive(&plugin.manifest, session.describe_snapshot());
        let plugin_data_dir = plugin_data_dir(config, plugin)?;
        session.open(prepared.bindings).await?;
        Ok(Self {
            session,
            opened_config,
            opened_secrets,
            display_name,
            brand,
            auth_mode,
            aliases,
            sort_key,
            detail_by_isbn,
            detail_by_product_id,
            price_by_isbn,
            price_by_asin,
            quality_offers,
            series_listing,
            contributor_listing,
            related_listing,
            open_titles,
            store_records,
            show_support,
            feeds,
            personal_state,
            acquire_pace,
            plugin_data_dir,
            source_config,
            plugin_instance_id: None,
            handed: None,
            handed_cdm_services: std::collections::BTreeMap::new(),
            refresh_sink: None,
            single_keeper: plugin.manifest.credential_sharing() == CredentialSharing::SingleKeeper,
            serves_storage: plugin.manifest.has_entrypoint(crate::Entrypoint::Storage),
            fetching: Arc::default(),
            sign_ins: Arc::default(),
        })
    }

    /// Sends credentials the guest refreshes while using handed credentials
    /// to `sink` (see [`Self::with_handed_credentials`]).
    #[must_use]
    pub fn with_refresh_sink(mut self, sink: Arc<dyn RefreshedCredentialSink>) -> Self {
        self.refresh_sink = Some(sink);
        self
    }

    /// Keeps credentials the guest handed back after refreshing those of
    /// `account_id`, which it was sent as `sent`.
    ///
    /// For handed credentials they go to the refresh sink (the owner); for
    /// this install's own accounts they replace the stored credentials only
    /// while those are still `sent`, so a sign-in that happened meanwhile
    /// wins ([`SourceScope::replace_refreshed_credentials`]). An empty blob
    /// means nothing changed.
    ///
    /// # Errors
    ///
    /// Returns an error when the blob breaks the ABI bounds or storing it
    /// fails.
    async fn keep_refreshed(
        &self,
        scope: Option<&SourceScope>,
        account_id: &str,
        sent: &[u8],
        refreshed: Vec<u8>,
    ) -> bookclerk_source::Result<bool> {
        keep_refreshed_credentials(
            self.id(),
            self.refresh_target(scope).borrowed(),
            account_id,
            sent,
            refreshed,
        )
        .await
    }

    /// Where credentials the guest refreshed go for an account of `scope`
    /// (see [`RefreshTarget`]), in a form a task may keep.
    fn refresh_target(&self, scope: Option<&SourceScope>) -> OwnedRefreshTarget {
        if self.handed.is_some() {
            OwnedRefreshTarget::Handed(self.refresh_sink.clone())
        } else {
            match scope {
                Some(scope) if self.single_keeper => {
                    OwnedRefreshTarget::SingleKeeper(scope.clone())
                }
                scope => OwnedRefreshTarget::Local(scope.cloned()),
            }
        }
    }

    /// Credentials the guest refreshed for `account_id` earlier in this job,
    /// which replace the handed ones.
    fn refreshed_since(&self, account_id: &str) -> Option<Vec<u8>> {
        self.refresh_sink.as_ref()?.latest(account_id)
    }

    /// Uses only `credentials` (a library handed them with a job)
    /// for every guest call: no library is read for credentials, and
    /// [`ContentSource::scan`] is refused in favour of
    /// [`Self::scan_handed`].
    #[must_use]
    pub fn with_handed_credentials(
        mut self,
        credentials: Vec<bookclerk_plugin_sdk::AccountCredential>,
    ) -> Self {
        let map = credentials
            .into_iter()
            .map(|credential| {
                (
                    credential.account_id,
                    HandedCredential {
                        value: zeroize::Zeroizing::new(credential.credentials),
                        refresh_kept_elsewhere: credential.refresh_kept_elsewhere,
                    },
                )
            })
            .collect();
        self.handed = Some(Arc::new(HandedCredentials(map)));
        self
    }

    /// Lets a handed account's fetches use the CDM service its owner
    /// allowed: `services` maps an account id to the service's wire
    /// spelling, as the owner's library sent it with the job. An account
    /// that is missing uses none.
    #[must_use]
    pub fn with_handed_cdm_services(
        mut self,
        services: std::collections::BTreeMap<String, String>,
    ) -> Self {
        self.handed_cdm_services = services;
        self
    }

    /// Scans with the handed credentials and answers the guest's rows
    /// unwritten, with how each account's pass ended (the owner validates
    /// and writes them, removes what a pass found gone, and keeps the sync
    /// tokens).
    ///
    /// `opts.accounts` narrows the scan to those account ids; empty means
    /// every handed account. An account with a token in `sync_tokens` (the
    /// owner's, from its last complete pass) runs a delta pass from it; the
    /// others run full passes. A pass whose token the guest refuses
    /// restarts once as a full pass, and its report says so.
    ///
    /// # Errors
    ///
    /// Returns an error when this source has no handed credentials, the
    /// grant lacks the `secrets` binding, or the guest fails.
    pub async fn scan_handed(
        &self,
        opts: ScanOptions,
        sync_tokens: &std::collections::HashMap<String, String>,
    ) -> bookclerk_source::Result<HandedScan> {
        let Some(handed) = self.handed.as_ref() else {
            return Err(bookclerk_source::SourceError::Auth(
                "no credentials were handed with this job".into(),
            ));
        };
        let credentials: Vec<(String, Vec<u8>, bool)> = handed
            .0
            .iter()
            .filter(|(account, _)| opts.accounts.is_empty() || opts.accounts.contains(account))
            .map(|(account, handed)| {
                let value = self
                    .refreshed_since(account)
                    .unwrap_or_else(|| handed.value.to_vec());
                (account.clone(), value, handed.refresh_kept_elsewhere)
            })
            .collect();
        if !credentials.is_empty() {
            self.session.require_binding("secrets")?;
        }
        // The owner keeps each account's sync state: it handed the token of
        // its last complete pass, and records how this pass ends.
        let mut scan = HandedScan::default();
        for (account_id, credential, refresh_kept_elsewhere) in credentials {
            let mut io = CollectPass {
                source: self,
                opts: &opts,
                account_id: account_id.clone(),
                credential,
                refresh_kept_elsewhere,
                rows: Vec::new(),
                removed: Vec::new(),
                end: None,
            };
            let start = bookclerk_library::PassStart {
                sync_token: sync_tokens.get(&account_id).cloned().unwrap_or_default(),
                ..full_pass()
            };
            run_pass(
                &mut io,
                &account_id,
                start,
                &self.session.describe_snapshot().media,
            )
            .await?;
            scan.rows.append(&mut io.rows);
            if let Some(end) = io.end {
                scan.passes.push(HandedPass {
                    account_id,
                    removed: io.removed,
                    sync_token: end.sync_token,
                    complete: end.complete,
                    full: end.full,
                });
            }
        }
        Ok(scan)
    }

    /// Asks the guest for one page of one account's pass.
    async fn scan_page(
        &self,
        opts: &ScanOptions,
        account_id: &str,
        credential: &[u8],
        refresh_kept_elsewhere: bool,
        cursor: &str,
        sync_token: &str,
    ) -> std::result::Result<bookclerk_plugin_sdk::ScanPage, bookclerk_plugin_sdk::PluginError>
    {
        let params = ScanParams {
            plugin_data_dir: self.plugin_data_dir.display().to_string(),
            account_id: account_id.to_string(),
            page_size: opts.page_size,
            import_episodes: opts.import_episodes,
            import_plus_titles: opts.import_plus_titles,
            credential: bookclerk_plugin_sdk::AccountCredential {
                account_id: account_id.to_string(),
                credentials: credential.to_vec(),
                refresh_kept_elsewhere,
            },
            cursor: cursor.to_string(),
            sync_token: sync_token.to_string(),
        };
        let mut page = self
            .session
            .storefront(move |src| async move { src.scan(params).await })
            .await
            .map_err(crate::rpc_session::host_err_to_abi)?;
        for book in &mut page.books {
            self.keep_declared_ids(&mut book.identifiers);
        }
        NamedMedia::of(&self.session).scan_books(&mut page.books);
        Ok(page)
    }

    /// Records the plugin instance id used as this source's registry address.
    pub fn bind_plugin_instance(&mut self, plugin_instance_id: &str) {
        self.plugin_instance_id = Some(plugin_instance_id.to_string());
    }

    /// Session opened for this storefront.
    #[must_use]
    pub(crate) fn session(&self) -> &Arc<PluginSession> {
        &self.session
    }

    /// `CONFIG` JSON passed to `open`.
    #[must_use]
    pub(crate) fn opened_config(&self) -> &ExtensibleConfig {
        &self.opened_config
    }

    /// `SECRETS` JSON passed to `open`.
    #[must_use]
    pub(crate) fn opened_secrets(&self) -> &ExtensibleConfig {
        &self.opened_secrets
    }

    /// Storefront health RPC.
    ///
    /// # Errors
    ///
    /// Returns an error when the guest has no storefront or health reports
    /// not ok, or a `deadline_exceeded` error when the guest does not answer
    /// within 30 seconds.
    pub async fn check_health(&self) -> Result<()> {
        super::bounded_health(super::HEALTH_PROBE_DEADLINE, async {
            let ok = self
                .session
                .storefront(|src| async move { src.health().await })
                .await?;
            if ok.ok {
                Ok(())
            } else {
                Err(crate::PluginError::message(if ok.detail.is_empty() {
                    "health failed".to_string()
                } else {
                    ok.detail
                }))
            }
        })
        .await
    }

    /// Native guest pid, when the session recorded one.
    #[must_use]
    pub fn guest_pid(&self) -> Option<u32> {
        self.session.guest_pid()
    }

    /// Runs one typed content-source method through the plugin session.
    ///
    /// # Errors
    ///
    /// Returns when the factory or the guest method fails.
    async fn cs_call<T, F, Fut>(&self, call: F) -> bookclerk_source::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::ContentSource>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.session
            .storefront(call)
            .await
            .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))
    }

    /// Runs one search or title lookup beside the session's queue
    /// ([`PluginSession::storefront_lookup`]).
    ///
    /// # Errors
    ///
    /// Returns when the factory or the guest method fails.
    async fn cs_lookup<T, F, Fut>(&self, call: F) -> bookclerk_source::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Box<dyn bookclerk_plugin_sdk::ContentSource>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::result::Result<T, bookclerk_plugin_sdk::PluginError>>
            + 'static,
    {
        self.session
            .storefront_lookup(crate::rpc_session::LookupKind::Titles, call)
            .await
            .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))
    }

    /// True when the guest must not refresh `account_id`'s sign-in
    /// (`refreshKeptElsewhere`): a single-keeper storefront's account that a
    /// branch has taken over for this library
    /// ([`SourceScope::keeping_branch`]). Handed credentials are the
    /// owner's to judge: they are flagged when the owner said so with the job.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn refresh_kept_elsewhere(
        &self,
        scope: &SourceScope,
        account_id: &str,
    ) -> bookclerk_source::Result<bool> {
        if let Some(handed) = self.handed.as_ref() {
            return Ok(handed
                .0
                .get(account_id)
                .is_some_and(|handed| handed.refresh_kept_elsewhere));
        }
        if !self.single_keeper {
            return Ok(false);
        }
        Ok(scope
            .keeping_branch(account_id)
            .await
            .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?
            .is_some())
    }

    /// Answers a guest that refused an expired sign-in it may not refresh
    /// (`refresh_kept_elsewhere`): asks the branch that keeps the account to
    /// refresh it ([`SourceScope::request_keeper_refresh`]) and returns the
    /// sign-in error the call fails with.
    async fn ask_keeper_to_refresh(
        &self,
        scope: &SourceScope,
        account_id: &str,
    ) -> bookclerk_source::SourceError {
        if self.handed.is_some() {
            // The keeper is the owner's to ask; this install's library
            // has nothing to mark. The job fails with the refusal.
            return handed_refusal(self.refresh_sink.as_deref(), account_id);
        }
        ask_keeper_to_refresh(self.id(), scope, account_id).await
    }

    /// Credential blob for one account as the guest receives it: the handed
    /// copy when a library handed credentials with the job, otherwise
    /// the sealed row in `scope`.
    ///
    /// # Returns
    ///
    /// `None` when no credentials are stored for `account_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when the sealed row cannot be read or re-encoded, or
    /// when credentials exist but the guest lacks the `secrets` binding.
    async fn account_credential_bytes(
        &self,
        scope: &SourceScope,
        account_id: &str,
    ) -> bookclerk_source::Result<Option<Vec<u8>>> {
        let credentials = match self.handed.as_ref() {
            Some(handed) => self
                .refreshed_since(account_id)
                .or_else(|| handed.0.get(account_id).map(|handed| handed.value.to_vec())),
            None => stored_sign_in(scope, account_id).await?,
        };
        if credentials.is_some() {
            self.session.require_binding("secrets")?;
        }
        Ok(credentials)
    }

    /// The show that `title_id` is an episode of, with its address
    /// unsealed, for a store that lists shows; `None` for any other title.
    ///
    /// Handed credentials mean a job for another library: its shows and
    /// their addresses are not in this one, so none is looked up.
    ///
    /// # Errors
    ///
    /// Returns the library's read or unseal error.
    async fn show_of_episode(
        &self,
        scope: &SourceScope,
        title_id: &str,
    ) -> bookclerk_source::Result<Option<bookclerk_source::EpisodeShow>> {
        if self.show_support == bookclerk_source::ShowSupport::None || self.handed.is_some() {
            return Ok(None);
        }
        let origin = scope.origin_of_episode(title_id).await?;
        Ok(origin.map(|origin| bookclerk_source::EpisodeShow {
            id: origin.show_product_id,
            address: origin
                .address
                .and_then(|address| bookclerk_source::ShowAddress::parse(&address)),
        }))
    }

    /// The sign-in to send with the next call for `account_id`, renewed
    /// first under the account's refresh lease when its access token is due
    /// ([`ready_sign_in`]), so two calls never renew one sign-in at once.
    ///
    /// Credentials handed with a host job, and an account a branch keeps
    /// for this library, are the owner's and the branch's to renew: they are
    /// sent as they are.
    ///
    /// # Returns
    ///
    /// `None` when no credentials are stored for `account_id`.
    ///
    /// # Errors
    ///
    /// As [`Self::account_credential_bytes`].
    async fn call_sign_in(
        &self,
        scope: &SourceScope,
        account_id: &str,
    ) -> bookclerk_source::Result<Option<ReadySignIn>> {
        if self.handed.is_some() || self.refresh_kept_elsewhere(scope, account_id).await? {
            let stored = self.account_credential_bytes(scope, account_id).await?;
            return Ok(stored.map(ReadySignIn::as_stored));
        }
        let guest = self.guest_refresh(scope);
        let account = account_id.to_string();
        let ready = ready_sign_in(
            &self.sign_ins,
            scope,
            account_id,
            move |stored| async move {
                // A branch may have started keeping the account while this
                // waited for the lease; the refresh token is its to use now.
                if read_in_time(guest.kept_elsewhere(&account)).await? {
                    return Ok(Some(bookclerk_source::CredentialRefresh {
                        refreshed: false,
                        valid_until_unix_ms: None,
                    }));
                }
                guest.refresh(&account, stored, REFRESH_AHEAD).await
            },
        )
        .await?;
        if ready.is_some() {
            self.session.require_binding("secrets")?;
        }
        Ok(ready)
    }

    /// The guest's `refreshCredentials` for accounts of `scope`, in a form a
    /// task may keep.
    fn guest_refresh(&self, scope: &SourceScope) -> GuestRefresh {
        GuestRefresh {
            session: Arc::clone(&self.session),
            plugin: self.id().to_string(),
            source_config: ExtensibleConfig::json(&self.source_config),
            target: self.refresh_target(Some(scope)),
            save_for: SAVE_LIMIT,
        }
    }

    /// True when the guest advertised OAuth connect (`loginStart` /
    /// `loginComplete`); the `oauth` binding was verified at spawn.
    fn supports_oauth_rpc(&self) -> bool {
        self.auth_mode == PortalAuthMode::Oauth
    }

    /// Password login RPC; requires the `secrets` binding when a password is sent.
    async fn password_login(
        &self,
        scope: &SourceScope,
        opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        if opts.password.is_some() {
            self.session.require_binding("secrets")?;
        }
        let params = source_abi::login_params(self.plugin_data_dir.display().to_string(), opts);
        let result = self
            .cs_call(move |src| async move { src.login(params).await })
            .await?;
        seal_login_result(scope, self.id(), result).await
    }

    /// Browser sign-in through `loginStart` / `loginComplete`, served on
    /// the library's origin under `opts.sign_in`: the caller forwards each
    /// request under that path to [`ContentSource::sign_in_request`].
    async fn oauth_login(
        &self,
        scope: &SourceScope,
        opts: LoginOptions,
        on_progress: &(dyn Fn(OAuthProgress) + Send + Sync),
    ) -> bookclerk_source::Result<SourceAccount> {
        self.session.require_binding("oauth")?;
        let route = opts.sign_in.clone().ok_or_else(|| {
            bookclerk_source::SourceError::api(
                "this store signs in through the browser; connect it from Accounts in the web app",
            )
        })?;
        bookclerk_plugin_sdk::sign_in::check_sign_in_path(&route.path)
            .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
        let params: LoginParams =
            source_abi::login_params(self.plugin_data_dir.display().to_string(), opts);
        let start = self
            .cs_call(move |src| async move { src.login_start(params).await })
            .await?;
        if !bookclerk_plugin_sdk::sign_in::sign_in_url_ok(&start.url, &route.path) {
            return Err(bookclerk_source::SourceError::api(format!(
                "plugin `{}` answered a sign-in URL outside the path the host serves",
                self.id()
            )));
        }
        on_progress(OAuthProgress::LoginUrl {
            url: start.url.clone(),
            qr: None,
            session_id: Some(start.session_id.clone()),
        });
        let complete = LoginCompleteParams {
            session_id: start.session_id,
        };
        // `loginComplete` waits for the browser's requests, which arrive as
        // `loginRequest` calls on the same session, so it must not hold the
        // session's queue while it waits.
        let result = self
            .session
            .storefront_detached(move |src| async move { src.login_complete(complete).await })
            .await
            .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
        let account = seal_login_result(scope, self.id(), result).await?;
        on_progress(OAuthProgress::Completed {
            account_id: account.account_id.clone(),
        });
        Ok(account)
    }
}

/// Accounts table rows for the storefront `scope` names.
///
/// Host-mediated: the plugin is never asked to open the library, so a
/// sleeping storefront answers this without waking.
///
/// # Errors
///
/// Returns the library read failure.
pub(crate) async fn list_scope_accounts(
    scope: &SourceScope,
) -> bookclerk_source::Result<Vec<SourceAccount>> {
    let all = scope
        .list_accounts()
        .await
        .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
    Ok(all
        .into_iter()
        .map(|a| SourceAccount {
            account_id: a.account_id,
            source: a.source,
            marketplace: a.marketplace,
            label: a.label,
            scan_enabled: a.scan_enabled,
        })
        .collect())
}

#[async_trait]
impl crate::activation::Guest for ExternalSource {
    fn guest_running(&self) -> bool {
        self.session.guest_running()
    }

    fn guest_pid(&self) -> Option<u32> {
        self.session.guest_pid()
    }

    async fn respond_webhook(
        &self,
        request: bookclerk_plugin_abi::WebhookRequest,
    ) -> crate::Result<bookclerk_plugin_abi::WebhookResponse> {
        self.session.respond_webhook(request).await
    }
}

impl ExternalSource {
    /// Sends one `fetchTitle` for `asked` and drains what it answers into
    /// the host's scratch.
    ///
    /// # Arguments
    ///
    /// * `scope` - Where the account's sign-in is read and kept.
    /// * `account_id` - The account that holds the title.
    /// * `title_id` - The store's id of the title.
    /// * `opts` - The acquire's fetch options.
    /// * `asked` - The whole title, or the store's records alone.
    ///
    /// # Returns
    ///
    /// The host fetch over the drained files; for [`Asked::Records`], one
    /// whose `store_records` alone say something.
    ///
    /// # Errors
    ///
    /// Returns the guest's error, or why its reply or a file was refused.
    async fn fetch_from_store(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
        asked: Asked,
    ) -> bookclerk_source::Result<SourceFetch> {
        // One fetch at a time. The turn is taken before the sign-in is read:
        // the fetch ahead may take longer than its access token lasts.
        let one_fetch = Arc::clone(&self.fetching).lock_owned().await;
        let credentials = self
            .call_sign_in(scope, account_id)
            .await?
            .map(|ready| ready.credentials);
        let sent = credentials.clone().unwrap_or_default();
        // Kept until the call is made: log redaction hides the address for
        // as long as it is held.
        let show = self.show_of_episode(scope, title_id).await?;
        let stop = FetchStop::new(
            opts,
            self.session.scratch_dir().to_path_buf(),
            self.serves_storage,
        );
        let drain = FetchDrain::new(opts);
        let media = self.session.describe_snapshot().media.clone();
        let cdm_setting = opts.download.widevine_cdm_provider.as_deref();
        let mut fetch = bookclerk_plugin_abi::FetchOptions::from(&opts.download);
        fetch.records_only = asked == Asked::Records;
        fetch.widevine_cdm_provider = match asked {
            Asked::Title => {
                allowed_cdm_service(
                    self.handed.as_ref().map(|_| &self.handed_cdm_services),
                    scope,
                    account_id,
                    cdm_setting,
                )
                .await?
            }
            // No audio, so nothing to decrypt.
            Asked::Records => None,
        };
        let mut params = FetchTitleParams {
            plugin_data_dir: self.plugin_data_dir.display().to_string(),
            account_id: account_id.to_string(),
            title_id: title_id.to_string(),
            credentials,
            source_config: ExtensibleConfig::json(&self.source_config),
            fetch,
            refresh_kept_elsewhere: self.refresh_kept_elsewhere(scope, account_id).await?,
            resume: Vec::new(),
            show_address: show
                .as_ref()
                .and_then(|show| show.address.as_ref())
                .map(|address| address.expose().to_owned()),
            show_id: show.as_ref().map(|show| show.id.clone()),
        };
        // The store's "slow down" reaches the acquire as `RateLimited`, so
        // the host pauses automatic downloads on the account instead of
        // retrying into the throttle (`bookclerk_library::pacing`).
        // The call and the drain both run on the vat thread, one fetch at a
        // time: the next attempt at this title cannot read the resume folder
        // while an earlier drain still writes it, and a stop drops the
        // guest's request and the body being pulled together. The fetch
        // holds the session's queue, except when the same guest is a storage
        // destination: reads and writes there must not wait for a download.
        // The call, the drain and keeping the refreshed credentials run in
        // a task of their own: an acquire that stops waiting (its quota
        // watchdog drops this future) does not drop the task, so a token
        // the store rotated during the fetch is still kept once the call
        // and the drain end (the acquire's cancel flag ends them soon).
        let session = Arc::clone(&self.session);
        let target = self.refresh_target(Some(scope));
        let plugin = self.id().to_string();
        let store = self.plugin_key().to_string();
        let keep_account = account_id.to_string();
        let beside_queue = self.serves_storage;
        let task = bookclerk_config::task::spawn(async move {
            let _one_fetch = one_fetch;
            let fetch = move |src: Box<dyn bookclerk_plugin_sdk::ContentSource>| async move {
                params.resume = drain.prepare().map_err(|err| {
                    bookclerk_plugin_sdk::PluginError::internal(format!(
                        "fetch folder cannot be prepared: {err}"
                    ))
                })?;
                let resume = params.resume.clone();
                // The guest's call is raced alone, against the cancel and
                // the budget on its own scratch. The drain is raced
                // separately, after the refreshed credentials are out of the
                // reply, so a cancel during the drain cannot lose a token
                // the store rotated during the fetch.
                // The download is timed from here, once the call is this
                // fetch's to make, to the last file's last byte.
                // Records are no download, and are not timed as one.
                let call = stop.clone().race(src.fetch_title(params));
                let (mut plain, download) = match asked {
                    Asked::Title => {
                        let (plain, download) = StoreDownload::begin(&store).ask(call).await?;
                        (plain, Some(download))
                    }
                    Asked::Records => (call.await?, None),
                };
                let refreshed = plain.refreshed_credentials.take();
                let outcome = match stop
                    .race_cancel(async {
                        Ok::<_, bookclerk_plugin_sdk::PluginError>(match download {
                            Some(download) => {
                                drain_reply(&drain, plain, &resume, &media, download).await
                            }
                            None => drain_records(&drain, plain).await,
                        })
                    })
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(cancelled) => Err(DrainError::Source(bookclerk_source::SourceError::api(
                        cancelled.to_string(),
                    ))),
                };
                Ok(Fetched { refreshed, outcome })
            };
            let fetched = if beside_queue {
                session.storefront_detached(fetch).await
            } else {
                session.storefront(fetch).await
            };
            if let Ok(Fetched {
                refreshed: Some(refreshed),
                ..
            }) = &fetched
            {
                // The fetch's own outcome decides the result: credentials
                // that cannot be kept are logged, not the fetch's failure.
                if !sent.is_empty() {
                    let kept = keep_refreshed_credentials(
                        &plugin,
                        target.borrowed(),
                        &keep_account,
                        &sent,
                        refreshed.clone(),
                    )
                    .await;
                    if let Err(err) = kept {
                        tracing::warn!(
                            plugin,
                            account_id = keep_account,
                            error = %err,
                            "could not keep the guest's refreshed credentials"
                        );
                    }
                }
            }
            fetched
        });
        let fetched = match task.await {
            Ok(fetched) => fetched,
            Err(err) => {
                return Err(bookclerk_source::SourceError::api(format!(
                    "fetch task failed: {err}"
                )))
            }
        };
        let fetched = match fetched {
            Ok(fetched) => fetched,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(crate::PluginError::RefreshKeptElsewhere(_)) => {
                return Err(self.ask_keeper_to_refresh(scope, account_id).await);
            }
            Err(err) => {
                let message = err.to_string();
                if crate::rpc_session::host_err_to_abi(err).is_cdm_service_not_allowed() {
                    match (&self.handed, self.refresh_sink.as_deref()) {
                        (None, _) => {
                            ask_cdm_consent(self.id(), scope, account_id, cdm_setting).await;
                        }
                        // The owner is asked by the library the job came from.
                        (Some(_), Some(sink)) => sink.cdm_service_refused(account_id),
                        (Some(_), None) => {}
                    }
                    return Err(cdm_service_error(account_id));
                }
                return Err(bookclerk_source::SourceError::api(message));
            }
        };
        match fetched.outcome {
            Ok(fetch) => Ok(fetch),
            Err(DrainError::Source(err)) => Err(err),
            Err(DrainError::RefreshKeptElsewhere) => {
                Err(self.ask_keeper_to_refresh(scope, account_id).await)
            }
        }
    }
}

#[async_trait]
impl ContentSource for ExternalSource {
    fn id(&self) -> &str {
        self.session.alias()
    }

    fn plugin_key(&self) -> &str {
        self.session.id()
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        self.plugin_instance_id.as_deref()
    }

    fn guest_pid(&self) -> Option<u32> {
        self.session.guest_pid()
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    fn aliases(&self) -> &'static [&'static str] {
        self.aliases
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        self.auth_mode
    }

    fn portal_brand(&self) -> SourceBrand {
        self.brand
    }

    fn sort_key(&self) -> u32 {
        self.sort_key
    }

    fn answers_catalog_detail_by_isbn(&self) -> bool {
        self.detail_by_isbn
    }

    fn answers_catalog_detail_by_product_id(&self) -> bool {
        self.detail_by_product_id
    }

    fn answers_price_by_isbn(&self) -> bool {
        self.price_by_isbn
    }

    fn answers_price_by_asin(&self) -> bool {
        self.price_by_asin
    }

    fn acquire_pace(&self) -> bookclerk_library::pacing::AcquirePace {
        self.acquire_pace
    }

    fn answers_quality_offers(&self) -> bool {
        self.quality_offers
    }

    fn answers_entity_listing(&self, kind: bookclerk_source::EntityKind) -> bool {
        match kind {
            bookclerk_source::EntityKind::Series => self.series_listing,
            bookclerk_source::EntityKind::Contributor => self.contributor_listing,
        }
    }

    fn answers_related_listing(&self) -> bool {
        self.related_listing
    }

    fn offers_open_titles(&self) -> bool {
        self.open_titles
    }

    fn show_support(&self) -> bookclerk_source::ShowSupport {
        self.show_support
    }

    async fn list_episodes(
        &self,
        query: &bookclerk_source::EpisodeQuery,
    ) -> std::result::Result<bookclerk_plugin_abi::EpisodePage, bookclerk_source::EpisodeListError>
    {
        use bookclerk_source::EpisodeListError;
        if self.show_support == bookclerk_source::ShowSupport::None {
            return Err(EpisodeListError::Failed(format!(
                "source `{}` lists no shows",
                self.id()
            )));
        }
        let params = bookclerk_plugin_sdk::ListEpisodesParams {
            show_id: query.show_id.clone(),
            address: query
                .address
                .as_ref()
                .filter(|_| self.show_support == bookclerk_source::ShowSupport::ByAddress)
                .map(|address| address.expose().to_owned()),
            token: query.token.clone(),
            cursor: query.cursor.clone(),
            limit: u32::try_from(bookclerk_plugin_abi::MAX_EPISODE_PAGE).unwrap_or(u32::MAX),
        };
        let asked = params.clone();
        let mut page = self
            .session
            // Beside the queue, like a title lookup, so a slow site does not
            // hold up downloads. The deadline runs on the vat side.
            .storefront_lookup(
                crate::rpc_session::LookupKind::Titles,
                move |src| async move {
                    tokio::time::timeout(LIST_EPISODES_TIMEOUT, src.list_episodes(params))
                        .await
                        .unwrap_or_else(|_| {
                            Err(bookclerk_plugin_sdk::PluginError::deadline_exceeded(
                                format!(
                                    "listEpisodes took longer than {} s",
                                    LIST_EPISODES_TIMEOUT.as_secs()
                                ),
                            ))
                        })
                },
            )
            .await
            .map_err(episode_list_error)?;
        let media = self.session.describe_snapshot().media.clone();
        bookclerk_plugin_abi::validate_episode_page(&page, &asked, &media)
            .map_err(|err| EpisodeListError::Failed(err.to_string()))?;
        self.keep_declared_ids(&mut page.show.identifiers);
        for episode in &mut page.episodes {
            self.keep_declared_ids(&mut episode.record.identifiers);
        }
        Ok(page)
    }

    async fn list_entity(
        &self,
        query: &bookclerk_source::EntityQuery,
    ) -> bookclerk_source::Result<Option<bookclerk_source::EntityPage>> {
        if !self.answers_entity_listing(query.kind) || query.store_id.trim().is_empty() {
            return Ok(None);
        }
        let (page, limit) = (query.page.max(1), query.limit);
        let call = match query.kind {
            bookclerk_source::EntityKind::Series => {
                let params = bookclerk_plugin_sdk::ListSeriesParams {
                    store_series_id: query.store_id.clone(),
                    name: query.name.clone(),
                    region: query.region.clone(),
                    page,
                    limit,
                };
                self.session
                    .storefront(move |src| async move { src.list_series(params).await })
                    .await
            }
            bookclerk_source::EntityKind::Contributor => {
                let params = bookclerk_plugin_sdk::ListContributorParams {
                    store_contributor_id: query.store_id.clone(),
                    name: query.name.clone(),
                    role: query
                        .role
                        .unwrap_or(bookclerk_plugin_sdk::CreditRole::Author),
                    region: query.region.clone(),
                    page,
                    limit,
                };
                self.session
                    .storefront(move |src| async move { src.list_contributor(params).await })
                    .await
            }
        };
        let listing = match call {
            Ok(listing) => listing,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        bookclerk_plugin_abi::validate_entity_listing(&listing, page, limit)
            .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
        let mut media = NamedMedia::of(&self.session);
        Ok(Some(bookclerk_source::EntityPage {
            found: listing.found,
            profile: media.entity_profile(listing.profile),
            hits: listing
                .hits
                .into_iter()
                .filter_map(|hit| self.admitted_hit(&mut media, hit))
                .collect(),
            next_page: listing.next_page.filter(|n| *n != 0),
            total: listing.total,
        }))
    }

    fn answers_feeds(&self) -> bool {
        self.feeds
    }

    async fn list_feeds(
        &self,
    ) -> bookclerk_source::Result<Vec<bookclerk_plugin_abi::FeedDescriptor>> {
        if !self.feeds {
            return Ok(Vec::new());
        }
        let list = match self
            .session
            .storefront(move |src| async move { src.list_feeds().await })
            .await
        {
            Ok(list) => list,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        bookclerk_plugin_abi::validate_feed_list(&list)
            .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
        Ok(list.feeds)
    }

    async fn read_feed(
        &self,
        query: &bookclerk_source::FeedQuery,
    ) -> bookclerk_source::Result<Option<bookclerk_source::FeedHits>> {
        if !self.feeds || !bookclerk_plugin_abi::is_valid_feed_id(&query.feed_id) {
            return Ok(None);
        }
        let params = bookclerk_plugin_sdk::ReadFeedParams {
            feed_id: query.feed_id.clone(),
            region: query.region.clone(),
            cursor: query.cursor.clone(),
            limit: query.limit,
        };
        let page = match self
            .session
            .storefront(move |src| async move { src.read_feed(params).await })
            .await
        {
            Ok(page) => page,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        bookclerk_plugin_abi::validate_feed_page(&page, &query.cursor, query.limit)
            .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
        let mut media = NamedMedia::of(&self.session);
        Ok(Some(bookclerk_source::FeedHits {
            list_date: page.list_date,
            entries: page
                .entries
                .into_iter()
                .filter_map(|entry| {
                    Some(bookclerk_source::FeedHit {
                        rank: entry.rank,
                        previous_rank: entry.previous_rank,
                        weeks_on_list: entry.weeks_on_list,
                        hit: self.admitted_hit(&mut media, entry.hit)?,
                    })
                })
                .collect(),
            next_cursor: page.next_cursor.filter(|cursor| !cursor.is_empty()),
        }))
    }

    fn personal_state_support(&self) -> bookclerk_source::PersonalStateSupport {
        self.personal_state.clone()
    }

    async fn read_personal_state(
        &self,
        scope: &SourceScope,
        account_id: &str,
        query: &bookclerk_source::PersonalStateQuery,
    ) -> bookclerk_source::Result<Option<bookclerk_plugin_abi::ReadPersonalStateResult>> {
        let reads = &self.personal_state.reads;
        if !bookclerk_plugin_abi::any_personal_field(reads) {
            return Ok(None);
        }
        if query.product_ids.len() > bookclerk_plugin_abi::MAX_PERSONAL_STATE_BATCH {
            return Err(bookclerk_source::SourceError::api(format!(
                "personal state is read for at most {} titles at once",
                bookclerk_plugin_abi::MAX_PERSONAL_STATE_BATCH
            )));
        }
        let Some(ReadySignIn { credentials, .. }) = self.call_sign_in(scope, account_id).await?
        else {
            return Ok(None);
        };
        let sent_credentials = credentials.clone();
        let params = bookclerk_plugin_sdk::ReadPersonalStateParams {
            account_id: account_id.to_string(),
            credential: bookclerk_plugin_sdk::AccountCredential {
                account_id: account_id.to_string(),
                credentials,
                refresh_kept_elsewhere: self.refresh_kept_elsewhere(scope, account_id).await?,
            },
            product_ids: query.product_ids.clone(),
            sync_token: query.sync_token.clone(),
            cursor: query.cursor.clone(),
            fields: query.fields.clone(),
            titles: query.titles.clone(),
        };
        let mut result = match self
            .session
            // The deadline runs on the vat side, so a timed-out call also
            // frees the session for the next storefront call.
            .storefront(move |src| async move {
                tokio::time::timeout(PERSONAL_STATE_TIMEOUT, src.read_personal_state(params))
                    .await
                    .unwrap_or_else(|_| {
                        Err(bookclerk_plugin_sdk::PluginError::deadline_exceeded(
                            format!(
                                "readPersonalState took longer than {} s",
                                PERSONAL_STATE_TIMEOUT.as_secs()
                            ),
                        ))
                    })
            })
            .await
        {
            Ok(result) => result,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(crate::PluginError::RefreshKeptElsewhere(_)) => {
                return Err(self.ask_keeper_to_refresh(scope, account_id).await);
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        bookclerk_plugin_abi::validate_read_personal_state(
            &result,
            &query.product_ids,
            &query.cursor,
        )
        .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
        if let Some(refreshed) = result.refreshed_credentials.take() {
            if !sent_credentials.is_empty() && !refreshed.is_empty() {
                self.keep_refreshed(Some(scope), account_id, &sent_credentials, refreshed)
                    .await?;
            }
        }
        Ok(Some(result))
    }

    async fn list_wanted_titles(
        &self,
        scope: &SourceScope,
        account_id: &str,
        cursor: &str,
    ) -> bookclerk_source::Result<Option<bookclerk_plugin_abi::WantedTitles>> {
        if !self.personal_state.wanted_titles {
            return Ok(None);
        }
        let Some(ReadySignIn { credentials, .. }) = self.call_sign_in(scope, account_id).await?
        else {
            return Ok(None);
        };
        let sent_credentials = credentials.clone();
        let params = bookclerk_plugin_sdk::ListWantedTitlesParams {
            account_id: account_id.to_string(),
            credential: bookclerk_plugin_sdk::AccountCredential {
                account_id: account_id.to_string(),
                credentials,
                refresh_kept_elsewhere: self.refresh_kept_elsewhere(scope, account_id).await?,
            },
            cursor: cursor.to_string(),
        };
        let mut result = match self
            .session
            // The deadline runs on the vat side, as for a personal-state
            // read.
            .storefront(move |src| async move {
                tokio::time::timeout(PERSONAL_STATE_TIMEOUT, src.list_wanted_titles(params))
                    .await
                    .unwrap_or_else(|_| {
                        Err(bookclerk_plugin_sdk::PluginError::deadline_exceeded(
                            format!(
                                "listWantedTitles took longer than {} s",
                                PERSONAL_STATE_TIMEOUT.as_secs()
                            ),
                        ))
                    })
            })
            .await
        {
            Ok(result) => result,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(crate::PluginError::RefreshKeptElsewhere(_)) => {
                return Err(self.ask_keeper_to_refresh(scope, account_id).await);
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        bookclerk_plugin_abi::validate_wanted_titles(&result, cursor)
            .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
        for title in &mut result.titles {
            self.keep_declared_ids(&mut title.identifiers);
            self.keep_declared_ids(&mut title.other_identifiers);
        }
        NamedMedia::of(&self.session).wanted_titles(&mut result.titles);
        if let Some(refreshed) = result.refreshed_credentials.take() {
            if !sent_credentials.is_empty() && !refreshed.is_empty() {
                self.keep_refreshed(Some(scope), account_id, &sent_credentials, refreshed)
                    .await?;
            }
        }
        Ok(Some(result))
    }

    async fn write_personal_state(
        &self,
        scope: &SourceScope,
        account_id: &str,
        changes: &[bookclerk_plugin_abi::PersonalStateChange],
    ) -> bookclerk_source::Result<bookclerk_source::PersonalWriteReply> {
        let writes = &self.personal_state.writes;
        // Only declared fields cross; a change left with none is dropped.
        let changes: Vec<_> = changes
            .iter()
            .cloned()
            .map(|mut change| {
                change.fields.position &= writes.position;
                change.fields.finished &= writes.finished;
                change.fields.ratings &= writes.ratings;
                change.fields.review &= writes.review;
                change.fields.reading_status &= writes.reading_status;
                change.fields.reading_dates &= writes.reading_dates;
                change
            })
            .filter(|change| bookclerk_plugin_abi::any_personal_field(&change.fields))
            .collect();
        if changes.is_empty() {
            return Ok(bookclerk_source::PersonalWriteReply::default());
        }
        if changes.len() > bookclerk_plugin_abi::MAX_PERSONAL_STATE_BATCH {
            return Err(bookclerk_source::SourceError::api(format!(
                "personal state is written for at most {} titles at once",
                bookclerk_plugin_abi::MAX_PERSONAL_STATE_BATCH
            )));
        }
        let Some(ReadySignIn { credentials, .. }) = self.call_sign_in(scope, account_id).await?
        else {
            return Err(bookclerk_source::SourceError::Auth(format!(
                "account `{account_id}` has no stored sign-in"
            )));
        };
        let sent_credentials = credentials.clone();
        let sent: Vec<String> = changes.iter().map(|c| c.entry.product_id.clone()).collect();
        let refresh_kept_elsewhere = self.refresh_kept_elsewhere(scope, account_id).await?;
        let params = bookclerk_plugin_sdk::WritePersonalStateParams {
            account_id: account_id.to_string(),
            credential: bookclerk_plugin_sdk::AccountCredential {
                account_id: account_id.to_string(),
                credentials,
                refresh_kept_elsewhere,
            },
            changes,
        };
        let mut result = match self
            .session
            // The deadline runs on the vat side, so a timed-out call also
            // frees the session for the next storefront call.
            .storefront(move |src| async move {
                tokio::time::timeout(PERSONAL_STATE_TIMEOUT, src.write_personal_state(params))
                    .await
                    .unwrap_or_else(|_| {
                        Err(bookclerk_plugin_sdk::PluginError::deadline_exceeded(
                            format!(
                                "writePersonalState took longer than {} s",
                                PERSONAL_STATE_TIMEOUT.as_secs()
                            ),
                        ))
                    })
            })
            .await
        {
            Ok(result) => result,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(crate::PluginError::RefreshKeptElsewhere(_)) => {
                return Err(self.ask_keeper_to_refresh(scope, account_id).await);
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        bookclerk_plugin_abi::validate_write_personal_state(&result, &sent)
            .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
        if let Some(refreshed) = result.refreshed_credentials.take() {
            if !sent_credentials.is_empty() && !refreshed.is_empty() {
                self.keep_refreshed(Some(scope), account_id, &sent_credentials, refreshed)
                    .await?;
            }
        }
        let stop = match write_stop(&result) {
            // The saved changes still count; the rest waits for the branch
            // that keeps the sign-in, as when the whole call is refused.
            Some(bookclerk_source::SourceError::Auth(_)) if refresh_kept_elsewhere => {
                Some(self.ask_keeper_to_refresh(scope, account_id).await)
            }
            stop => stop,
        };
        Ok(bookclerk_source::PersonalWriteReply {
            outcomes: result.outcomes,
            stop,
        })
    }

    async fn quality_offers(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_ids: &[String],
        download: &bookclerk_source::DownloadOptions,
    ) -> bookclerk_source::Result<Vec<Option<bookclerk_library::quality::StreamQuality>>> {
        let mut out = vec![None; title_ids.len()];
        if !self.quality_offers || title_ids.is_empty() {
            return Ok(out);
        }
        let page = usize::try_from(bookclerk_plugin_abi::MAX_LIST_PAGE).unwrap_or(usize::MAX);
        if title_ids.len() > page {
            return Err(bookclerk_source::SourceError::api(format!(
                "quality offers ask about at most {page} titles at once"
            )));
        }
        let credentials = self
            .call_sign_in(scope, account_id)
            .await?
            .map(|ready| ready.credentials);
        let sent_credentials = credentials.clone().unwrap_or_default();
        let params = bookclerk_plugin_sdk::QualityOffersParams {
            account_id: account_id.to_string(),
            credentials,
            source_config: ExtensibleConfig::json(&self.source_config),
            title_ids: title_ids.to_vec(),
            fetch: download.into(),
            refresh_kept_elsewhere: self.refresh_kept_elsewhere(scope, account_id).await?,
        };
        let mut result = match self
            .session
            .storefront(move |src| async move { src.quality_offers(params).await })
            .await
        {
            Ok(result) => result,
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                return Err(bookclerk_source::SourceError::RateLimited(retry_after));
            }
            Err(crate::PluginError::RefreshKeptElsewhere(_)) => {
                return Err(self.ask_keeper_to_refresh(scope, account_id).await);
            }
            Err(err) => return Err(bookclerk_source::SourceError::api(err.to_string())),
        };
        bookclerk_plugin_abi::validate_quality_offers(&result, title_ids.len())
            .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
        if let Some(refreshed) = result.refreshed_credentials.take() {
            if !sent_credentials.is_empty() && !refreshed.is_empty() {
                self.keep_refreshed(Some(scope), account_id, &sent_credentials, refreshed)
                    .await?;
            }
        }
        for (slot, answer) in out.iter_mut().zip(&result.offers) {
            *slot = bookclerk_source::abi::offered_stream(answer);
        }
        Ok(out)
    }

    async fn refresh_credentials(
        &self,
        scope: &SourceScope,
        account_id: &str,
        within: std::time::Duration,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CredentialRefresh>> {
        // Only the install that keeps a sign-in refreshes it on request.
        if read_in_time(self.refresh_kept_elsewhere(scope, account_id)).await? {
            return Err(bookclerk_source::SourceError::Auth(format!(
                "account `{account_id}` is kept by a branch; only that branch refreshes it"
            )));
        }
        let Some(credentials) =
            read_in_time(self.account_credential_bytes(scope, account_id)).await?
        else {
            return Ok(None);
        };
        self.guest_refresh(scope)
            .refresh(account_id, credentials, within)
            .await
    }

    async fn login(
        &self,
        scope: &SourceScope,
        opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        if self.supports_oauth_rpc() {
            return self.oauth_login(scope, opts, &|_| {}).await;
        }
        self.password_login(scope, opts).await
    }

    async fn login_with_oauth_progress(
        &self,
        scope: &SourceScope,
        opts: LoginOptions,
        on_progress: &(dyn Fn(OAuthProgress) + Send + Sync),
    ) -> bookclerk_source::Result<SourceAccount> {
        if self.supports_oauth_rpc() {
            return self.oauth_login(scope, opts, on_progress).await;
        }
        self.password_login(scope, opts).await
    }

    async fn sign_in_request(
        &self,
        session_id: &str,
        request: SignInHttpRequest,
    ) -> bookclerk_source::Result<SignInHttpResponse> {
        if !self.supports_oauth_rpc() {
            return Err(bookclerk_source::SourceError::api(format!(
                "source `{}` serves no browser sign-in",
                self.id()
            )));
        }
        let params = SignInRequest {
            session_id: session_id.to_string(),
            method: request.method,
            target: request.target,
            headers: request
                .headers
                .into_iter()
                .map(|(name, value)| OriginHeader { name, value })
                .collect(),
            body: request.body,
        };
        let answer = self
            .cs_call(move |src| async move { src.login_request(params).await })
            .await?;
        Ok(SignInHttpResponse {
            status: answer.status,
            headers: answer
                .headers
                .into_iter()
                .map(|header| (header.name, header.value))
                .collect(),
            body: answer.body,
            finished: answer.finished,
            form: answer.form,
        })
    }

    async fn list_accounts(
        &self,
        scope: &SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        list_scope_accounts(scope).await
    }

    async fn scan(
        &self,
        scope: &SourceScope,
        opts: ScanOptions,
    ) -> bookclerk_source::Result<ScanSummary> {
        if self.handed.is_some() {
            // A host job's rows go back to the owner; they are never
            // upserted into a library here.
            return Err(bookclerk_source::SourceError::api(
                "a source opened for a host job scans with scan_handed",
            ));
        }
        let (accounts, skipped_disabled) =
            scan_accounts_for(scope, &opts.accounts, opts.account_match).await?;
        if accounts.is_empty() {
            return Err(bookclerk_source::SourceError::no_accounts(format!(
                "no {} accounts with stored credentials to scan",
                self.id()
            )));
        }
        self.session.require_binding("secrets")?;
        let mut summary = ScanSummary {
            skipped_disabled,
            ..ScanSummary::default()
        };
        for account_id in accounts {
            // Read at the account's turn: the scans before it may take
            // longer than an access token lasts.
            let Some(sign_in) = self.call_sign_in(scope, &account_id).await? else {
                tracing::info!(
                    plugin = %self.id(),
                    account_id,
                    "the account was disconnected before its scan started"
                );
                continue;
            };
            let state = scope
                .scan_state(&account_id)
                .await
                .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
            let whole = scope
                .account_needs_full_scan(&account_id)
                .await
                .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
            let state = if whole {
                state.map(bookclerk_library::ScanState::for_full_pass)
            } else {
                state
            };
            let start = bookclerk_library::plan_pass(state.as_ref(), chrono::Utc::now());
            tracing::debug!(
                plugin = %self.id(),
                account_id,
                resumed = start.resumed,
                delta = !start.sync_token.is_empty(),
                "scan pass starting"
            );
            let refresh_kept_elsewhere = self.refresh_kept_elsewhere(scope, &account_id).await?;
            let mut io = LibraryPass {
                source: self,
                opts: &opts,
                sign_in,
                unsaved_over: None,
                refresh_kept_elsewhere,
                ledger: PassLedger {
                    scope,
                    plugin: self.id(),
                    account_id: account_id.clone(),
                    pass_id: start.pass_id.clone(),
                },
            };
            let pass = run_pass(
                &mut io,
                &account_id,
                start,
                &self.session.describe_snapshot().media,
            )
            .await?;
            summary.accounts += 1;
            summary.books_upserted += pass.upserted;
            summary.pages = summary.pages.saturating_add(pass.store_pages);
            summary.removed += pass.removed;
        }
        Ok(summary)
    }

    async fn fetch_title(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> bookclerk_source::Result<SourceFetch> {
        self.fetch_from_store(scope, account_id, title_id, opts, Asked::Title)
            .await
    }

    fn answers_store_records(&self) -> bool {
        self.store_records
    }

    async fn fetch_store_records(
        &self,
        scope: &SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::StoreRecords> {
        if !self.store_records {
            // Never asked: a guest that does not know the option would
            // download the whole title.
            return Err(bookclerk_source::SourceError::api(format!(
                "source `{}` does not hand back store records without the audio",
                self.id()
            )));
        }
        self.fetch_from_store(scope, account_id, title_id, opts, Asked::Records)
            .await
            .map(|fetch| fetch.store_records)
    }

    /// Asks the guest to sign the account out at the store, then deletes the
    /// account's stored credentials whatever the guest answered.
    async fn revoke_credentials(
        &self,
        scope: &SourceScope,
        account_id: &str,
    ) -> bookclerk_source::Result<()> {
        match self.account_credential_bytes(scope, account_id).await {
            Ok(credentials) => {
                let params = RevokeAccountParams {
                    account_id: account_id.to_string(),
                    credentials,
                };
                // The deadline runs on the vat side, so dropping the timed-out
                // request also frees the session for the next storefront call.
                // The outer bound covers waiting behind another call on the
                // same session before this one starts.
                let call = self.cs_call(move |src| async move {
                    tokio::time::timeout(REVOKE_ACCOUNT_TIMEOUT, src.revoke_account(params))
                        .await
                        .unwrap_or_else(|_| {
                            Err(bookclerk_plugin_sdk::PluginError::deadline_exceeded(
                                format!(
                                    "revokeAccount took longer than {} s",
                                    REVOKE_ACCOUNT_TIMEOUT.as_secs()
                                ),
                            ))
                        })
                });
                let outcome =
                    tokio::time::timeout(REVOKE_ACCOUNT_TIMEOUT + REVOKE_ACCOUNT_QUEUE_GRACE, call)
                        .await
                        .unwrap_or_else(|_| {
                            Err(bookclerk_source::SourceError::api(
                                "store sign-out did not start in time".to_string(),
                            ))
                        });
                if let Err(err) = outcome {
                    tracing::warn!(
                        plugin = %self.id(),
                        account = %account_id,
                        error = %err,
                        "store sign-out failed; deleting stored credentials anyway"
                    );
                }
            }
            Err(err) => tracing::warn!(
                plugin = %self.id(),
                account = %account_id,
                error = %err,
                "skipping store sign-out (credentials unavailable or no `secrets` binding); \
                 deleting stored credentials anyway"
            ),
        }
        bookclerk_source::revoke_credentials_default(scope, account_id).await
    }

    async fn search_catalog(
        &self,
        opts: &CatalogSearchOpts,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let params = SearchCatalogParams::from(opts);
        match self
            .session
            .storefront_lookup(
                crate::rpc_session::LookupKind::Titles,
                move |src| async move { src.search_catalog(params).await },
            )
            .await
        {
            Ok(hits) => Ok(self.catalog_hits(hits)),
            // A store with no catalog search has nothing to list.
            Err(crate::PluginError::Abi { code, .. }) if code == "unsupported" => Ok(Vec::new()),
            // Any other failure stays an error: the search page names the
            // store that did not answer rather than showing it as empty.
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                Err(bookclerk_source::SourceError::RateLimited(retry_after))
            }
            Err(err) => {
                tracing::warn!(
                    plugin = %self.id(),
                    error = %err,
                    "external search_catalog failed"
                );
                Err(bookclerk_source::SourceError::api(err.to_string()))
            }
        }
    }

    async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        self.catalog_detail_call(CatalogDetailParams {
            product_id: product_id.to_string(),
            isbn: None,
        })
        .await
    }

    async fn catalog_detail_by_isbn(
        &self,
        isbn: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        if !self.detail_by_isbn {
            return Ok(None);
        }
        // The capability contract: a bare ISBN travels in both fields.
        self.catalog_detail_call(CatalogDetailParams {
            product_id: isbn.to_string(),
            isbn: Some(isbn.to_string()),
        })
        .await
    }

    async fn expand_candidates(
        &self,
        seed: &ExpandSeed,
        limit: usize,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let params = expand_candidates_params(seed, limit);
        match self
            .cs_call(move |src| async move { src.expand_candidates(params).await })
            .await
        {
            Ok(hits) => Ok(self.catalog_hits(hits)),
            Err(err) => {
                tracing::debug!(
                    plugin = %self.id(),
                    error = %err,
                    "external expand_candidates soft-failed"
                );
                Ok(Vec::new())
            }
        }
    }

    async fn related_listing(
        &self,
        seed: &ExpandSeed,
        limit: usize,
    ) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let params = expand_candidates_params(seed, limit);
        // Unlike Discover's soft-failing expansion, a failed call stays an
        // error: the catalog fill must not record an empty list as read.
        let call = self
            .session
            .storefront(move |src| async move { src.expand_candidates(params).await })
            .await;
        match call {
            Ok(hits) => Ok(self.catalog_hits(hits)),
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                Err(bookclerk_source::SourceError::RateLimited(retry_after))
            }
            Err(err) => Err(bookclerk_source::SourceError::api(err.to_string())),
        }
    }

    async fn purchase_hint(
        &self,
        opts: &PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<SourcePurchaseHint>> {
        if !self.lookup_declared(opts.lookup) {
            return Ok(None);
        }
        let params = bookclerk_plugin_sdk::PurchaseHintParams::from(opts);
        match self
            .session
            .storefront_lookup(
                crate::rpc_session::LookupKind::Prices,
                move |src| async move { src.purchase_hint(params).await },
            )
            .await
        {
            Ok(hint) => Ok(hint.map(purchase_hint_from_abi)),
            // The store's own "slow down" reaches the caller; other failures
            // stay soft, as a missing price is not an error on a card.
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                Err(bookclerk_source::SourceError::RateLimited(retry_after))
            }
            Err(err) => {
                tracing::debug!(
                    plugin = %self.id(),
                    error = %err,
                    "external purchase_hint soft-failed"
                );
                Ok(None)
            }
        }
    }

    async fn purchase_hints(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_source::Result<Vec<Option<SourcePurchaseHint>>> {
        Ok(self
            .purchase_hint_answers(opts)
            .await?
            .into_iter()
            .map(|answer| answer.hint)
            .collect())
    }

    async fn purchase_hint_answers(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_source::Result<Vec<PricedAnswer>> {
        let wanted = opts.len();
        // Identifier lookups the guest did not declare are never sent: the
        // guest might answer them with a title match.
        let sent: Vec<usize> = opts
            .iter()
            .enumerate()
            .filter(|(_, query)| self.lookup_declared(query.lookup))
            .map(|(at, _)| at)
            .collect();
        let mut out: Vec<PricedAnswer> = vec![PricedAnswer::default(); wanted];
        if sent.is_empty() {
            return Ok(out);
        }
        // Until the guest answers it, a title it was sent is not looked up
        // yet, which is not the same as not sold here.
        for at in &sent {
            if let Some(slot) = out.get_mut(*at) {
                *slot = PricedAnswer::untried();
            }
        }
        let params = bookclerk_plugin_sdk::PurchaseHintsParams {
            queries: sent
                .iter()
                .filter_map(|at| opts.get(*at))
                .map(bookclerk_plugin_sdk::PurchaseHintParams::from)
                .collect(),
        };
        match self
            .session
            .storefront_lookup(
                crate::rpc_session::LookupKind::Prices,
                move |src| async move { src.purchase_hints_results(params).await },
            )
            .await
        {
            Ok(results) => {
                // A guest that answered short left the rest not looked up.
                let mut media = NamedMedia::of(&self.session);
                for (at, mut result) in sent.into_iter().zip(results) {
                    for priced in &mut result.records {
                        self.keep_declared_ids(&mut priced.record.identifiers);
                        priced.record = media.catalog_hit(std::mem::take(&mut priced.record));
                    }
                    if let Some(slot) = out.get_mut(at) {
                        *slot = PricedAnswer::from(result).decode_html_entities();
                    }
                }
                Ok(out)
            }
            Err(crate::PluginError::RateLimited { retry_after, .. }) => {
                Err(bookclerk_source::SourceError::RateLimited(retry_after))
            }
            Err(err) => {
                tracing::debug!(
                    plugin = %self.id(),
                    error = %err,
                    "external purchase_hints soft-failed"
                );
                // A storefront that prices nothing has answered: asking it
                // again would never say more.
                if matches!(&err, crate::PluginError::Abi { code, .. } if code == "unsupported") {
                    return Ok(vec![PricedAnswer::default(); wanted]);
                }
                Ok(out)
            }
        }
    }

    async fn list_deals(&self, limit: usize) -> bookclerk_source::Result<Vec<CatalogHit>> {
        let params = ListDealsParams {
            limit: Some(u32::try_from(limit).unwrap_or(DEFAULT_LIST_DEALS_LIMIT)),
        };
        match self
            .cs_call(move |src| async move { src.list_deals(params).await })
            .await
        {
            Ok(hits) => Ok(self.catalog_hits(hits)),
            Err(err) => {
                tracing::debug!(
                    plugin = %self.id(),
                    error = %err,
                    "external list_deals soft-failed"
                );
                Ok(Vec::new())
            }
        }
    }
}

impl ExternalSource {
    /// A guest's catalog hit as the host takes it: `None` (logged) for one
    /// whose kinds are outside this storefront's declared media, and without
    /// the source ids whose label the plugin did not declare or the addresses
    /// `media` refuses.
    fn admitted_hit(
        &self,
        media: &mut NamedMedia<'_>,
        mut hit: bookclerk_plugin_sdk::CatalogHit,
    ) -> Option<CatalogHit> {
        if !super::declared_media::declared(
            self.id(),
            &self.session.describe_snapshot().media,
            "catalog hit",
            (hit.work_kind, hit.expression_kind, hit.media_kind),
        ) {
            return None;
        }
        self.keep_declared_ids(&mut hit.identifiers);
        Some(catalog_hit_from_abi(media.catalog_hit(hit)))
    }

    /// Drops the source ids whose label this storefront did not declare.
    fn keep_declared_ids(&self, ids: &mut Vec<bookclerk_plugin_sdk::Identifier>) {
        super::declared_media::keep_declared_ids(self.id(), self.session.source_ids(), ids);
    }

    /// The hits of one reply [`Self::admitted_hit`] takes.
    fn catalog_hits(&self, hits: Vec<bookclerk_plugin_sdk::CatalogHit>) -> Vec<CatalogHit> {
        let mut media = NamedMedia::of(&self.session);
        hits.into_iter()
            .filter_map(|hit| self.admitted_hit(&mut media, hit))
            .collect()
    }

    /// Calls the guest's `catalogDetail`. A failed call is an error, not
    /// `None`, so a caller that caches a store's "not listed" answer (the
    /// title sample) can tell it from a store that did not answer; search
    /// and the detail dialog soft-fail on the error themselves.
    ///
    /// # Errors
    ///
    /// [`bookclerk_source::SourceError::Api`] when the guest call fails or
    /// the guest reports an error.
    async fn catalog_detail_call(
        &self,
        params: CatalogDetailParams,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        match self
            .cs_lookup(move |src| async move { src.catalog_detail(params).await })
            .await
        {
            Ok(hit) => Ok(hit.and_then(|hit| self.catalog_hits(vec![hit]).pop())),
            Err(err) => Err(bookclerk_source::SourceError::api(err.to_string())),
        }
    }
}

impl ExternalSource {
    /// Whether this guest may be asked a purchase-hint query by `lookup`:
    /// an ISBN or ASIN lookup only when the guest declared it.
    ///
    /// # Arguments
    ///
    /// * `lookup` - How the query names the title.
    fn lookup_declared(&self, lookup: PriceLookup) -> bool {
        match lookup {
            PriceLookup::Isbn => self.price_by_isbn,
            PriceLookup::Asin => self.price_by_asin,
            PriceLookup::Unspecified | PriceLookup::Product | PriceLookup::Title => true,
        }
    }
}

/// Maps a guest catalog hit onto a host [`CatalogHit`], decoding HTML entities.
fn catalog_hit_from_abi(hit: bookclerk_plugin_sdk::CatalogHit) -> CatalogHit {
    CatalogHit::from(hit).decode_html_entities()
}

/// Maps a guest purchase hint onto a host hint, decoding HTML entities.
fn purchase_hint_from_abi(hint: bookclerk_plugin_sdk::PurchaseHint) -> SourcePurchaseHint {
    SourcePurchaseHint::from(hint).decode_html_entities()
}

/// A full pass from the beginning, for a scan that keeps no sync state.
fn full_pass() -> bookclerk_library::PassStart {
    bookclerk_library::PassStart {
        cursor: String::new(),
        sync_token: String::new(),
        resumed: false,
        pass_id: String::new(),
    }
}

/// A pass whose pages are written into this install's library and whose
/// progress is kept in `account_scan_state`.
struct LibraryPass<'a> {
    /// The guest.
    source: &'a ExternalSource,
    /// Scan options.
    opts: &'a ScanOptions,
    /// Its sign-in, renewed between pages when it is due.
    sign_in: ReadySignIn,
    /// The stored sign-in that [`Self::sign_in`] replaces, while storing it
    /// has failed.
    unsaved_over: Option<Vec<u8>>,
    /// A branch keeps the account's sign-in: the guest must not refresh it.
    /// Checked again before each page until it is true.
    refresh_kept_elsewhere: bool,
    /// Where the pass's pages, removals and progress are written.
    ledger: PassLedger<'a>,
}

/// The library side of one account's scan pass: the titles and holdings
/// its pages write, and its progress in `account_scan_state`.
struct PassLedger<'a> {
    /// The plugin's library scope.
    scope: &'a SourceScope,
    /// The plugin's id, for logs and for mapping scanned titles.
    plugin: &'a str,
    /// The account the pass scans.
    account_id: String,
    /// The pass's id, stamped on the holdings each page lists.
    pass_id: String,
}

/// Maps a library error into the source error a pass reports.
fn pass_error(e: impl std::fmt::Display) -> bookclerk_source::SourceError {
    bookclerk_source::SourceError::api(e.to_string())
}

impl PassLedger<'_> {
    /// Writes one page's titles and stamps the pass on the account's
    /// holdings of every product the page listed.
    ///
    /// # Returns
    ///
    /// How many titles were stored.
    ///
    /// # Errors
    ///
    /// Returns an error when a write fails.
    async fn write(
        &self,
        books: Vec<bookclerk_plugin_sdk::ScanBook>,
    ) -> bookclerk_source::Result<usize> {
        // Every product the page listed counts as still held, even one the
        // host could not map or resolve, so it is never taken for a title
        // that left the account.
        let listed: Vec<String> = books.iter().map(|b| b.product_id.clone()).collect();
        let titles: Vec<_> = books
            .into_iter()
            .filter_map(|book| scanned_title(self.plugin, book))
            .collect();
        let stored = self
            .scope
            .upsert_scanned_titles(&titles)
            .await
            .map_err(pass_error)?;
        self.scope
            .mark_holdings_seen(
                &self.account_id,
                &self.pass_id,
                &listed,
                bookclerk_library::Reporter::Library,
            )
            .await
            .map_err(pass_error)?;
        Ok(stored)
    }

    /// Removes the account's holdings of `product_ids`.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or write fails.
    async fn remove(&self, product_ids: &[String]) -> bookclerk_source::Result<()> {
        self.scope
            .remove_account_holdings(
                &self.account_id,
                bookclerk_library::HoldingSelection::Products(product_ids),
            )
            .await
            .map(|_| ())
            .map_err(pass_error)
    }

    /// Checkpoints the pass after a page.
    ///
    /// # Errors
    ///
    /// Returns an error when the write fails.
    async fn checkpoint(&self, cursor: &str, sync_token: &str) -> bookclerk_source::Result<()> {
        self.scope
            .save_scan_checkpoint(&self.account_id, cursor, sync_token, &self.pass_id)
            .await
            .map_err(pass_error)
    }

    /// Records the end of the pass; a complete full pass first removes the
    /// holdings it did not stamp.
    ///
    /// # Errors
    ///
    /// Returns an error when a read or write fails.
    async fn finish(
        &self,
        sync_token: &str,
        complete: bool,
        full: bool,
    ) -> bookclerk_source::Result<()> {
        // A complete full pass listed every title the account holds, so the
        // holdings it did not stamp are gone. They are removed before the
        // pass is recorded as finished: a removal that fails leaves the
        // last page's cursor, and the pass that resumes it removes them.
        if complete && full {
            let removed = self
                .scope
                .remove_account_holdings(
                    &self.account_id,
                    bookclerk_library::HoldingSelection::UnseenBy(&self.pass_id),
                )
                .await
                .map_err(pass_error)?;
            if removed > 0 {
                tracing::info!(
                    plugin = %self.plugin,
                    account_id = %self.account_id,
                    removed,
                    "full scan pass removed holdings the account no longer lists"
                );
            }
        }
        self.scope
            .finish_scan_pass(&self.account_id, sync_token, complete)
            .await
            .map_err(pass_error)
    }

    /// Forgets the pass's sync token and resume cursor.
    ///
    /// # Errors
    ///
    /// Returns an error when the write fails.
    async fn reset(&self) -> bookclerk_source::Result<()> {
        self.scope
            .reset_scan_state(&self.account_id)
            .await
            .map_err(pass_error)
    }

    /// Gives the pass a new id: it starts over from its first page, and the
    /// stamps of the pages it abandoned must not count as listed by it.
    fn restart(&mut self) {
        self.pass_id = uuid::Uuid::new_v4().to_string();
    }
}

impl LibraryPass<'_> {
    /// Goes on with `credentials`, which the guest renewed during the pass,
    /// and stores them over `replaces`.
    ///
    /// A library that cannot store them does not end the pass: they still
    /// work, and the stored sign-in may be used up. The pass remembers what
    /// they replace and tries again before its next page.
    async fn keep(&mut self, replaces: Vec<u8>, credentials: Vec<u8>) {
        let kept = self
            .source
            .keep_refreshed(
                Some(self.ledger.scope),
                &self.ledger.account_id,
                &replaces,
                credentials.clone(),
            )
            .await;
        if let Err(err) = kept {
            tracing::warn!(
                plugin = %self.ledger.plugin,
                account_id = %self.ledger.account_id,
                error = %err,
                "could not keep the guest's refreshed credentials; trying again before the next page"
            );
            self.unsaved_over = Some(replaces);
            // Never due: the pass must not go back to the stored sign-in.
            self.sign_in = ReadySignIn::as_stored(credentials);
            return;
        }
        // The pass's next pages use the guest's current credentials, even
        // when a newer sign-in won the store: a pass switches to the stored
        // one only once its own is due a refresh ([`Self::page`]).
        self.sign_in = ReadySignIn::just_renewed(credentials);
    }
}

impl PassIo for LibraryPass<'_> {
    async fn refreshed(&mut self, credentials: Vec<u8>) -> bookclerk_source::Result<()> {
        // The stored sign-in these replace: the one the guest was sent, or
        // an earlier one when the last renewal could not be stored.
        let replaces = self
            .unsaved_over
            .take()
            .unwrap_or_else(|| self.sign_in.credentials.clone());
        self.keep(replaces, credentials).await;
        Ok(())
    }

    async fn page(
        &mut self,
        cursor: &str,
        sync_token: &str,
    ) -> std::result::Result<bookclerk_plugin_sdk::ScanPage, bookclerk_plugin_sdk::PluginError>
    {
        // A branch can start keeping the account while the pass runs: check
        // again before each page, and never turn the flag back off.
        if !self.refresh_kept_elsewhere {
            self.refresh_kept_elsewhere = self
                .source
                .refresh_kept_elsewhere(self.ledger.scope, &self.ledger.account_id)
                .await
                .map_err(|err| bookclerk_plugin_sdk::PluginError::internal(err.to_string()))?;
        }
        if let Some(replaces) = self.unsaved_over.take() {
            let renewed = self.sign_in.credentials.clone();
            self.keep(replaces, renewed).await;
        }
        // A long pass outlives its access token. Renewing the token this
        // pass started with could present a refresh token another call has
        // used up, so the pass goes on with the stored sign-in, renewed
        // under the account's lease. A disconnected account keeps its own.
        if self.sign_in.is_due() {
            let stored = self
                .source
                .call_sign_in(self.ledger.scope, &self.ledger.account_id)
                .await
                .map_err(|err| bookclerk_plugin_sdk::PluginError::internal(err.to_string()))?;
            if let Some(stored) = stored {
                self.sign_in = stored;
            }
        }
        let page = self
            .source
            .scan_page(
                self.opts,
                &self.ledger.account_id,
                &self.sign_in.credentials,
                self.refresh_kept_elsewhere,
                cursor,
                sync_token,
            )
            .await;
        if let Err(err) = &page {
            if err.is_refresh_kept_elsewhere() {
                // The pass ends with this error (`run_pass`); the keeper is
                // asked once here.
                let _ = ask_keeper_to_refresh(
                    self.ledger.plugin,
                    self.ledger.scope,
                    &self.ledger.account_id,
                )
                .await;
            }
        }
        page
    }

    async fn write(
        &mut self,
        books: Vec<bookclerk_plugin_sdk::ScanBook>,
    ) -> bookclerk_source::Result<usize> {
        self.ledger.write(books).await
    }

    async fn remove(&mut self, product_ids: &[String]) -> bookclerk_source::Result<()> {
        self.ledger.remove(product_ids).await
    }

    async fn checkpoint(&mut self, cursor: &str, sync_token: &str) -> bookclerk_source::Result<()> {
        self.ledger.checkpoint(cursor, sync_token).await
    }

    async fn finish(
        &mut self,
        sync_token: &str,
        complete: bool,
        full: bool,
    ) -> bookclerk_source::Result<()> {
        self.ledger.finish(sync_token, complete, full).await
    }

    async fn reset(&mut self) -> bookclerk_source::Result<()> {
        self.ledger.reset().await
    }

    fn restart(&mut self) {
        self.ledger.restart();
    }

    fn cancelled(&self) -> bool {
        self.opts.is_cancelled()
    }
}

/// A handed pass: rows are collected for the owner, nothing is stored here.
struct CollectPass<'a> {
    /// The guest.
    source: &'a ExternalSource,
    /// Scan options.
    opts: &'a ScanOptions,
    /// The account the pass scans.
    account_id: String,
    /// Its credential blob.
    credential: Vec<u8>,
    /// The owner said a branch keeps the account's sign-in: the guest must
    /// not refresh it.
    refresh_kept_elsewhere: bool,
    /// Rows collected so far.
    rows: Vec<bookclerk_plugin_sdk::ScanBook>,
    /// Product ids the pass reported gone so far.
    removed: Vec<String>,
    /// How the pass ended, once its last page came back.
    end: Option<PassEnd>,
}

/// Adds a page's `books` to a collected pass's `rows`.
///
/// The owner writes every collected row before any removal, so a title an
/// earlier page reported gone and this page lists again leaves `removed`:
/// the local pass would write it after removing it.
fn collect_rows(
    rows: &mut Vec<bookclerk_plugin_sdk::ScanBook>,
    removed: &mut Vec<String>,
    books: &mut Vec<bookclerk_plugin_sdk::ScanBook>,
) {
    if !removed.is_empty() {
        let listed: std::collections::HashSet<&str> =
            books.iter().map(|book| book.product_id.as_str()).collect();
        removed.retain(|id| !listed.contains(id.as_str()));
    }
    rows.append(books);
}

/// Adds a page's removals to a collected pass's `removed`.
///
/// A row an earlier page (or the same one, which the local pass writes
/// first) listed leaves `rows`: the local pass would remove it after
/// writing it, so the owner must not write it back.
fn collect_removed(
    rows: &mut Vec<bookclerk_plugin_sdk::ScanBook>,
    removed: &mut Vec<String>,
    product_ids: &[String],
) {
    let gone: std::collections::HashSet<&str> = product_ids.iter().map(String::as_str).collect();
    rows.retain(|book| !gone.contains(book.product_id.as_str()));
    removed.extend_from_slice(product_ids);
}

/// How a collected pass ended.
struct PassEnd {
    /// The plugin's token for the account's next pass.
    sync_token: String,
    /// The pass listed every title the account holds.
    complete: bool,
    /// The pass sent no sync token.
    full: bool,
}

/// What a scan with handed credentials found ([`ExternalSource::scan_handed`]).
#[derive(Debug, Default)]
pub struct HandedScan {
    /// Every account's rows, unwritten.
    pub rows: Vec<bookclerk_plugin_sdk::ScanBook>,
    /// How each account's pass ended, in the order the accounts ran.
    pub passes: Vec<HandedPass>,
}

/// How one account's pass of a handed scan ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandedPass {
    /// The account.
    pub account_id: String,
    /// Product ids the pass reported gone from the account (a delta pass's
    /// removals).
    pub removed: Vec<String>,
    /// The plugin's token for the account's next pass; empty when it keeps
    /// none.
    pub sync_token: String,
    /// The pass listed every title the account holds.
    pub complete: bool,
    /// The pass was full (sent no token, or restarted after its token was
    /// refused), so with `complete` its rows are all the account holds.
    pub full: bool,
}

impl PassIo for CollectPass<'_> {
    async fn refreshed(&mut self, credentials: Vec<u8>) -> bookclerk_source::Result<()> {
        self.source
            .keep_refreshed(
                None,
                &self.account_id,
                &self.credential,
                credentials.clone(),
            )
            .await?;
        self.credential = credentials;
        Ok(())
    }

    async fn page(
        &mut self,
        cursor: &str,
        sync_token: &str,
    ) -> std::result::Result<bookclerk_plugin_sdk::ScanPage, bookclerk_plugin_sdk::PluginError>
    {
        let page = self
            .source
            .scan_page(
                self.opts,
                &self.account_id,
                &self.credential,
                self.refresh_kept_elsewhere,
                cursor,
                sync_token,
            )
            .await;
        if let Err(err) = &page {
            if err.is_refresh_kept_elsewhere() {
                // The pass ends with this error (`run_pass`).
                let _ = handed_refusal(self.source.refresh_sink.as_deref(), &self.account_id);
            }
        }
        page
    }

    async fn write(
        &mut self,
        mut books: Vec<bookclerk_plugin_sdk::ScanBook>,
    ) -> bookclerk_source::Result<usize> {
        let n = books.len();
        collect_rows(&mut self.rows, &mut self.removed, &mut books);
        Ok(n)
    }

    async fn checkpoint(
        &mut self,
        _cursor: &str,
        _sync_token: &str,
    ) -> bookclerk_source::Result<()> {
        Ok(())
    }

    async fn remove(&mut self, product_ids: &[String]) -> bookclerk_source::Result<()> {
        collect_removed(&mut self.rows, &mut self.removed, product_ids);
        Ok(())
    }

    async fn finish(
        &mut self,
        sync_token: &str,
        complete: bool,
        full: bool,
    ) -> bookclerk_source::Result<()> {
        self.end = Some(PassEnd {
            sync_token: sync_token.to_string(),
            complete,
            full,
        });
        Ok(())
    }

    async fn reset(&mut self) -> bookclerk_source::Result<()> {
        // The owner's stored token is replaced when this pass ends.
        Ok(())
    }

    fn restart(&mut self) {
        // A restarted pass starts over: what the abandoned attempt listed
        // or found gone must not reach the owner, since a full pass's end
        // would otherwise keep or remove titles on its word.
        self.rows.clear();
        self.removed.clear();
    }

    fn cancelled(&self) -> bool {
        self.opts.is_cancelled()
    }
}

/// The accounts a scan will cover, in order of account id: those with stored
/// credentials that `account_filter` picks.
///
/// Empty `accounts` filter → all scoped accounts that have credentials.
/// Explicit account needles match `account_id` or label (case-insensitive).
async fn scan_accounts_for(
    scope: &SourceScope,
    account_filter: &[String],
    account_match: bookclerk_source::AccountMatch,
) -> bookclerk_source::Result<(Vec<String>, usize)> {
    let accounts = scope
        .list_accounts()
        .await
        .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
    let explicit = !account_filter.is_empty();
    let mut out = std::collections::BTreeSet::new();
    let mut skipped_disabled = 0;
    for acct in accounts {
        if explicit {
            let matched = account_filter.iter().any(|needle| {
                account_match.matches(needle, &acct.account_id, acct.label.as_deref())
            });
            if !matched {
                continue;
            }
        } else if !acct.scan_enabled {
            skipped_disabled += 1;
            continue;
        }
        match scope.load_credentials_json(&acct.account_id).await {
            Ok(Some(_)) => {
                out.insert(acct.account_id);
            }
            Ok(None) => {}
            Err(e) => {
                return Err(bookclerk_source::SourceError::Auth(e.to_string()));
            }
        }
    }
    Ok((out.into_iter().collect(), skipped_disabled))
}

/// Upserts the account and seals guest credentials via [`SourceScope`] (plugin cannot write the DB).
async fn seal_login_result(
    scope: &SourceScope,
    plugin_id: &str,
    result: LoginResult,
) -> bookclerk_source::Result<SourceAccount> {
    let mut account = SourceAccount::from(result.account);
    // Force source id to the plugin id — plugins cannot claim another storefront.
    account.source = plugin_id.to_string();
    scope
        .upsert_account(
            &account.account_id,
            &account.marketplace,
            account.label.as_deref(),
            account.scan_enabled,
        )
        .await
        .map_err(|e| bookclerk_source::SourceError::api(e.to_string()))?;
    if let Some(creds) = result.credentials {
        let creds = credentials_from_bytes(&creds)?;
        scope
            .save_credentials_json(&account.account_id, &creds)
            .await
            .map_err(|e| bookclerk_source::SourceError::Auth(e.to_string()))?;
    }
    Ok(account)
}

/// Leaks `describe()` strings into `'static` slices for [`SourceBrand`] / aliases.
fn leak_str_slice(owned: &[String], fallback: &[&'static str]) -> &'static [&'static str] {
    if owned.is_empty() {
        return Box::leak(fallback.to_vec().into_boxed_slice());
    }
    let leaked: Vec<&'static str> = owned
        .iter()
        .map(|s| Box::leak(s.clone().into_boxed_str()) as &'static str)
        .collect();
    Box::leak(leaked.into_boxed_slice())
}

/// Builds a [`SourceBrand`] from `describe()`, or a slate fallback using plugin id/name.
fn brand_from_abi(
    brand: Option<&bookclerk_plugin_sdk::Brand>,
    id: &str,
    name: &str,
) -> SourceBrand {
    if let Some(b) = brand {
        SourceBrand {
            id: Box::leak(b.id.clone().into_boxed_str()),
            name: Box::leak(b.name.clone().into_boxed_str()),
            bg: Box::leak(b.bg.clone().into_boxed_str()),
            fg: Box::leak(b.fg.clone().into_boxed_str()),
            accent: Box::leak(b.accent.clone().into_boxed_str()),
            icon_url: Box::leak(b.icon_url.clone().unwrap_or_default().into_boxed_str()),
        }
    } else {
        SourceBrand {
            id: Box::leak(id.to_string().into_boxed_str()),
            name: Box::leak(name.to_string().into_boxed_str()),
            bg: "#334155",
            fg: "#f8fafc",
            accent: "#64748b",
            icon_url: "",
        }
    }
}

/// What one `fetchTitle` brought back from the vat thread: the guest's
/// refreshed credentials, kept whatever happened to the files, and the
/// fetch itself or why its files were refused.
struct Fetched {
    /// The account's credentials as the guest holds them after the fetch,
    /// when it refreshed them.
    refreshed: Option<Vec<u8>>,
    /// The host fetch over the drained files, or the error that stopped it.
    outcome: std::result::Result<SourceFetch, DrainError>,
}

/// What a `fetchTitle` call asks the store for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// The whole title.
    Title,
    /// The store's own records of it, without the audio
    /// (`FetchOptions.recordsOnly`).
    Records,
}

/// Why a drained `fetchTitle` reply did not become a host fetch.
enum DrainError {
    /// The fetch failed with this error.
    Source(bookclerk_source::SourceError),
    /// A file body failed because another node keeps the account's
    /// refresh: that keeper is asked to refresh, as when `fetchTitle`
    /// itself answers so.
    RefreshKeptElsewhere,
}

/// Checks a guest's `fetchTitle` reply, drains its files into `drain`'s
/// folder and maps it onto the host fetch.
///
/// # Arguments
///
/// * `drain` - Where the files go.
/// * `plain` - The guest's reply (untrusted).
/// * `resume` - The resume entries the guest was sent.
/// * `media` - The plugin's media declaration.
/// * `download` - The download's timer; it ends with the last file, before
///   an archive is expanded.
///
/// # Returns
///
/// The host fetch, naming the files the host wrote, or why the reply or a
/// file was refused.
async fn drain_reply(
    drain: &FetchDrain,
    mut plain: bookclerk_plugin_abi::PlainFetch,
    resume: &[bookclerk_plugin_abi::FetchResume],
    media: &bookclerk_plugin_abi::MediaSupport,
    download: StoreDownload,
) -> std::result::Result<SourceFetch, DrainError> {
    if let Err(err) = bookclerk_plugin_abi::validate_plain_fetch(&plain, media) {
        let reason = err.to_string();
        download.fail(&bookclerk_plugin_abi::PluginError::invalid_params(
            reason.clone(),
        ));
        return Err(DrainError::Source(bookclerk_source::SourceError::api(
            reason,
        )));
    }
    // A body that failed with the store's "slow down" reaches the acquire
    // as `RateLimited`, and one whose refresh another node keeps asks that
    // keeper, as when `fetchTitle` itself answers so.
    let drained = drain
        .drain(&mut plain.files, resume)
        .instrument(download.span())
        .await;
    let (paths, failed_pdf) = match drained {
        Ok(drained) => {
            download.finish(drained.received, drained.format);
            Ok((drained.paths, drained.pdf_failure.map(fetched_pdf_of)))
        }
        Err(err) => {
            download.fail(&err);
            Err(err)
        }
    }
    .map_err(drain_error)?;
    // Every file was drained, so each key has a path; the fallback is the
    // name the file would have without a known format.
    let path_of = |key: &str| {
        paths
            .get(key)
            .cloned()
            .unwrap_or_else(|| drain.path_of(key, None))
    };
    let archives: Vec<super::fetch_archive::ArchiveJob> =
        super::fetch_archive::pending_archives(&plain)
            .into_iter()
            .map(|pending| super::fetch_archive::ArchiveJob {
                input: path_of(&pending.key),
                output_dir: drain.unpack_dir(&pending.key),
                key: pending.key,
                parts_before: pending.parts_before,
            })
            .collect();
    let pdf_key = plain
        .files
        .iter()
        .find(|file| file.role == bookclerk_plugin_abi::FetchedFileRole::CompanionPdf)
        .filter(|_| failed_pdf.is_none())
        .map(|file| file.key.clone());
    if plain.pdf_url.is_some() {
        // The host fetches nothing on a guest's word: it holds no network
        // grant to hold the address against.
        tracing::warn!(
            "a plugin sent the retired `pdfUrl`; it is ignored, the PDF must be a `companionPdf` file"
        );
    }
    let mut fetch = SourceFetch::from_drained(plain, |file| path_of(&file.key), failed_pdf)
        .map_err(|err| DrainError::Source(bookclerk_source::SourceError::api(err.to_string())))?;
    if !archives.is_empty() {
        // Archives are expanded only by the confined media worker; with no
        // worker, the fetch fails rather than parse the store's bytes here.
        let had_pdf = pdf_key.is_some();
        let pdf_key = std::sync::Mutex::new(pdf_key);
        let pdf = &pdf_key;
        super::fetch_archive::expand_archives(
            &mut fetch,
            archives,
            |bytes, spent| async move {
                drain
                    .room_before_pdf(bytes, spent, pdf)
                    .await
                    .map_err(|err| err.to_string())
            },
            |input, output_dir, limits| async move {
                bookclerk_media::extract_archive(&input, &output_dir, limits)
                    .await
                    .map_err(|err| err.to_string())
            },
            |path| async move { bookclerk_media::pool().is_without_audio(&path).await },
        )
        .await
        .map_err(|err| DrainError::Source(expansion_failure(err, fetch.companion_pdf.as_ref())))?;
        let kept = pdf_key
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if had_pdf && kept.is_none() {
            fetch.companion_pdf = Some(FetchedPdf::Failed(
                "it was dropped to make room for the audio".into(),
            ));
        }
    }
    Ok(fetch)
}

/// What a file body that failed with `err` fails the fetch with: the
/// store's "slow down" stays one, and a refresh another node keeps asks
/// that keeper.
fn drain_error(err: bookclerk_plugin_abi::PluginError) -> DrainError {
    if err.code == bookclerk_plugin_abi::PluginErrorCode::RateLimited {
        DrainError::Source(bookclerk_source::SourceError::RateLimited(
            err.retry_after(),
        ))
    } else if err.is_refresh_kept_elsewhere() {
        DrainError::RefreshKeptElsewhere
    } else {
        DrainError::Source(bookclerk_source::SourceError::api(err.to_string()))
    }
}

/// Checks a guest's reply to a records-only fetch and drains its files into
/// `drain`'s folder.
///
/// # Returns
///
/// A host fetch with no audio, whose `store_records` name the files the
/// host wrote.
///
/// # Errors
///
/// Why the reply (one with audio, say) or a file was refused.
async fn drain_records(
    drain: &FetchDrain,
    mut plain: bookclerk_plugin_abi::PlainFetch,
) -> std::result::Result<SourceFetch, DrainError> {
    bookclerk_plugin_abi::validate_store_records(&plain)
        .map_err(|err| DrainError::Source(bookclerk_source::SourceError::api(err.to_string())))?;
    let drained = drain
        .drain(&mut plain.files, &[])
        .await
        .map_err(drain_error)?;
    let path_of = |role| {
        let file = plain.files.iter().find(|file| file.role == role)?;
        drained.paths.get(&file.key).cloned()
    };
    Ok(SourceFetch {
        parts: Vec::new(),
        m4b_path: None,
        cover_path: None,
        chapters: Vec::new(),
        chapter_kind: bookclerk_source::ChapterKind::Unknown,
        companion_pdf: None,
        store_records: bookclerk_source::StoreRecords {
            catalog_record: path_of(bookclerk_plugin_abi::FetchedFileRole::CatalogRecord),
            annotations: path_of(bookclerk_plugin_abi::FetchedFileRole::Annotations),
        },
        timeline_cut: None,
    })
}

/// What a fetch whose archive could not be expanded fails with: `reason`,
/// unless the store refused the companion PDF `pdf` for asking too often.
/// The fetch that would carry that to the acquire is gone, so the failure
/// itself says to slow down.
fn expansion_failure(reason: String, pdf: Option<&FetchedPdf>) -> bookclerk_source::SourceError {
    match pdf {
        Some(FetchedPdf::RateLimited(wait)) => {
            tracing::warn!(
                reason,
                "an archive could not be expanded, and the store asked to slow down"
            );
            bookclerk_source::SourceError::RateLimited(*wait)
        }
        Some(FetchedPdf::File(_) | FetchedPdf::Failed(_)) | None => {
            bookclerk_source::SourceError::api(reason)
        }
    }
}

/// What a companion PDF whose drain failed with `err` is to the acquire: a
/// store's "slow down" keeps its wait, everything else its message.
fn fetched_pdf_of(err: bookclerk_plugin_abi::PluginError) -> FetchedPdf {
    if err.code == bookclerk_plugin_abi::PluginErrorCode::RateLimited {
        FetchedPdf::RateLimited(err.retry_after())
    } else {
        FetchedPdf::Failed(err.to_string())
    }
}

#[cfg(test)]
#[path = "source_sign_in_tests.rs"]
mod sign_in_tests;

#[cfg(test)]
#[path = "source_lookup_tests.rs"]
mod lookup_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::configure_master_key;
    use std::sync::OnceLock;
    use tempfile::TempDir;

    /// Shows are listed only by a store with no sign-in, and an error's
    /// words never repeat the show's address.
    #[test]
    fn shows_need_a_store_with_no_sign_in_and_their_errors_hide_the_address() {
        use bookclerk_source::{EpisodeListError, ShowAddress, ShowSupport};
        let support = |episode_listing, show_addresses, auth_mode| {
            let catalog = bookclerk_plugin_sdk::CatalogCapabilities {
                episode_listing,
                show_addresses,
                ..Default::default()
            };
            super::show_support("pods", auth_mode, &catalog)
        };
        assert_eq!(
            support(true, true, PortalAuthMode::None),
            ShowSupport::ByAddress
        );
        assert_eq!(
            support(true, false, PortalAuthMode::None),
            ShowSupport::ByProductId
        );
        assert_eq!(
            support(true, true, PortalAuthMode::Password),
            ShowSupport::None
        );
        assert_eq!(
            support(false, true, PortalAuthMode::None),
            ShowSupport::None
        );

        let address = ShowAddress::parse("https://example.org/feed?key=s3cret").unwrap();
        let err = super::episode_list_error(crate::PluginError::Message(
            "GET https://example.org/feed?key=s3cret failed".into(),
        ));
        assert_eq!(address.site(), "example.org");
        let EpisodeListError::Failed(words) = err else {
            panic!("{err:?}");
        };
        assert!(!words.contains("s3cret"), "{words}");
    }

    /// Only a store with no sign-in that looks a title up by product id may
    /// give its titles away.
    #[test]
    fn open_titles_need_a_store_with_no_sign_in() {
        let declared = |open_titles, detail_by_product_id| {
            let catalog = bookclerk_plugin_sdk::CatalogCapabilities {
                open_titles,
                detail_by_product_id,
                ..Default::default()
            };
            move |mode| super::open_titles("free", mode, &catalog)
        };
        assert!(declared(true, true)(PortalAuthMode::None));
        assert!(!declared(true, true)(PortalAuthMode::Password));
        assert!(!declared(true, false)(PortalAuthMode::None));
        assert!(!declared(false, true)(PortalAuthMode::None));
    }

    fn shared_test_master_key() {
        static SHARED: OnceLock<TempDir> = OnceLock::new();
        let dir = SHARED.get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            configure_master_key(dir.path()).unwrap();
            dir
        });
        configure_master_key(dir.path()).unwrap();
    }

    /// A store's "slow down" at the PDF outlives the fetch an unreadable
    /// archive ends; any other PDF failure does not replace the reason.
    #[test]
    fn an_expansion_failure_keeps_the_pdfs_slow_down() {
        use bookclerk_source::SourceError;
        let wait = Some(std::time::Duration::from_secs(60));
        let failure = |pdf: Option<FetchedPdf>| expansion_failure("bad zip".into(), pdf.as_ref());
        assert!(matches!(
            failure(Some(FetchedPdf::RateLimited(wait))),
            SourceError::RateLimited(got) if got == wait
        ));
        for pdf in [None, Some(FetchedPdf::Failed("gone".into()))] {
            assert!(failure(pdf).to_string().contains("bad zip"));
        }
    }

    /// A scanned audiobook of account `a1`.
    fn scanned(product: &str) -> bookclerk_plugin_sdk::ScanBook {
        bookclerk_plugin_sdk::ScanBook {
            account_id: "a1".into(),
            product_id: product.into(),
            title: format!("Title {product}"),
            marketplace: Some("us".into()),
            work_kind: bookclerk_plugin_sdk::WorkKind::Book,
            expression_kind: bookclerk_plugin_sdk::ExpressionKind::Narration,
            media_kind: bookclerk_plugin_sdk::MediaKind::Audio,
            ..bookclerk_plugin_sdk::ScanBook::default()
        }
    }

    /// A store's stop keeps its kind: a rate limit with its wait, a refused
    /// sign-in, or another failure; a reply without a code did not stop.
    #[test]
    fn a_write_stop_keeps_its_kind() {
        use bookclerk_plugin_abi::PluginErrorCode;
        use bookclerk_source::SourceError;

        let stopped = |code: &str, message: Option<&str>, wait: Option<u64>| {
            write_stop(&bookclerk_plugin_abi::WritePersonalStateResult {
                stop_code: Some(code.into()),
                stop_message: message.map(Into::into),
                stop_retry_after_ms: wait,
                ..Default::default()
            })
        };
        let limited = PluginErrorCode::RateLimited.as_str();
        assert!(matches!(
            stopped(limited, None, Some(7_000)),
            Some(SourceError::RateLimited(Some(wait))) if wait.as_secs() == 7
        ));
        for no_wait in [None, Some(0)] {
            assert!(matches!(
                stopped(limited, None, no_wait),
                Some(SourceError::RateLimited(None))
            ));
        }
        assert!(matches!(
            stopped(PluginErrorCode::Unauthorized.as_str(), Some("signed out"), None),
            Some(SourceError::Auth(reason)) if reason == "signed out"
        ));
        let other = stopped("unavailable", Some(""), None).expect("a stop");
        assert!(
            other
                .to_string()
                .contains("stopped taking changes (unavailable)"),
            "{other}"
        );
        assert!(stopped("", Some("ignored"), None).is_none());
        assert!(write_stop(&Default::default()).is_none());
    }

    /// Count of the store's events of `event_type`.
    async fn events(store: &bookclerk_library::LibraryStore, event_type: &str) -> usize {
        store
            .list_domain_events(500)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.event_type == event_type)
            .count()
    }

    /// The ledger writes pages, removes what a delta reports, and a
    /// complete full pass removes what it did not list; a partial pass
    /// removes nothing.
    /// A reader that fails at once with the guest's error.
    struct GuestFailure(Option<bookclerk_plugin_abi::PluginError>);

    impl tokio::io::AsyncRead for GuestFailure {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(match self.0.take() {
                Some(err) => Err(std::io::Error::other(err)),
                None => Ok(()),
            })
        }
    }

    /// What `drain_reply` makes of a one-part reply whose body fails with
    /// `err`.
    async fn drained_failure(err: bookclerk_plugin_abi::PluginError) -> DrainError {
        let body = bookclerk_plugin_abi::FetchBody::reader(Box::pin(GuestFailure(Some(err))));
        match drained_part("part-0001", body).await {
            Ok(_) => panic!("the failing body fails the fetch"),
            Err(err) => err,
        }
    }

    /// What `drain_reply` makes of a reply with one audio part named `key`
    /// whose bytes are `body`.
    async fn drained_part(
        key: &str,
        body: bookclerk_plugin_abi::FetchBody,
    ) -> std::result::Result<SourceFetch, DrainError> {
        drained_with(key, body, |_| {}).await
    }

    /// As [`drained_part`], with `more` added to the reply.
    async fn drained_with(
        key: &str,
        body: bookclerk_plugin_abi::FetchBody,
        more: impl FnOnce(&mut bookclerk_plugin_abi::PlainFetch),
    ) -> std::result::Result<SourceFetch, DrainError> {
        let cache = tempfile::tempdir().unwrap();
        let drain = FetchDrain::new(&bookclerk_source::FetchOptions {
            download: bookclerk_source::DownloadOptions::default(),
            cache_dir: cache.path().to_path_buf(),
            files_dir: cache.path().to_path_buf(),
            budget: None,
            cancel: None,
            resume_dir: None,
        });
        drain.prepare().unwrap();
        let mut plain = bookclerk_plugin_abi::PlainFetch {
            media_kind: bookclerk_plugin_abi::MediaKind::Audio,
            files: vec![bookclerk_plugin_abi::FetchedStream {
                key: key.into(),
                role: bookclerk_plugin_abi::FetchedFileRole::Part,
                body,
                ..Default::default()
            }],
            ..Default::default()
        };
        more(&mut plain);
        let media = bookclerk_plugin_abi::MediaSupport {
            work_kinds: vec![bookclerk_plugin_abi::WorkKind::Book],
            lists: vec![bookclerk_plugin_abi::MediaKind::Audio],
            fetches: vec![bookclerk_plugin_abi::MediaKind::Audio],
        };
        drain_reply(&drain, plain, &[], &media, StoreDownload::begin("libro")).await
    }

    /// A whole reply becomes a fetch, and one that breaks the reply's rules
    /// (a key that is a path) is refused before any file is drained.
    #[tokio::test]
    async fn a_reply_is_checked_then_drained() {
        let body = || bookclerk_plugin_abi::FetchBody::bytes(b"ID3 audio".to_vec());
        assert!(drained_part("part-0001", body()).await.is_ok());
        assert!(matches!(
            drained_part("../part", body()).await,
            Err(DrainError::Source(_))
        ));
    }

    /// A records-only reply gives the files the host wrote, and one with
    /// audio is refused before any file is drained.
    #[tokio::test]
    async fn a_records_only_reply_is_checked_then_drained() {
        use bookclerk_plugin_abi::{FetchBody, FetchedFileRole, FetchedStream, PlainFetch};

        let cache = tempfile::tempdir().unwrap();
        let drain = FetchDrain::new(&bookclerk_source::FetchOptions {
            download: bookclerk_source::DownloadOptions::default(),
            cache_dir: cache.path().to_path_buf(),
            files_dir: cache.path().to_path_buf(),
            budget: None,
            cancel: None,
            resume_dir: None,
        });
        drain.prepare().unwrap();
        let file = |key: &str, role, bytes: &[u8]| FetchedStream {
            key: key.into(),
            role,
            body: FetchBody::bytes(bytes.to_vec()),
            ..Default::default()
        };
        let reply = |files| PlainFetch {
            files,
            ..Default::default()
        };
        let clips = || file("notes", FetchedFileRole::Annotations, b"{\"records\":[]}");
        let Ok(fetch) = drain_records(&drain, reply(vec![clips()])).await else {
            panic!("a records-only reply");
        };
        assert_eq!(fetch.store_records.catalog_record, None);
        let notes = fetch.store_records.annotations.unwrap();
        assert!(notes.starts_with(cache.path()), "{notes:?}");
        assert_eq!(std::fs::read(notes).unwrap(), b"{\"records\":[]}");

        let Ok(none) = drain_records(&drain, reply(Vec::new())).await else {
            panic!("a title without records");
        };
        assert_eq!(none.store_records, Default::default());

        let audio = file("whole", FetchedFileRole::Whole, b"ID3 audio");
        assert!(matches!(
            drain_records(&drain, reply(vec![clips(), audio])).await,
            Err(DrainError::Source(_))
        ));
        let slow = FetchedStream {
            body: FetchBody::reader(Box::pin(GuestFailure(Some(
                bookclerk_plugin_abi::PluginError::rate_limited("slow down", None),
            )))),
            ..clips()
        };
        assert!(matches!(
            drain_records(&drain, reply(vec![slow])).await,
            Err(DrainError::Source(
                bookclerk_source::SourceError::RateLimited(None)
            ))
        ));
    }

    /// A plugin that names an address does not get the host to fetch it:
    /// the host's network reaches what the plugin's grant may not.
    #[tokio::test]
    async fn an_address_a_plugin_names_is_never_requested() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let body = bookclerk_plugin_abi::FetchBody::bytes(b"ID3 audio".to_vec());
        let Ok(fetch) = drained_with("part-0001", body, |plain| {
            plain.pdf_url = Some(format!("http://{address}/admin"));
        })
        .await
        else {
            panic!("the audio is whole");
        };
        assert_eq!(fetch.companion_pdf, None);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    /// A PDF the plugin could not get leaves the audio and says why; a
    /// store's "slow down" keeps its wait.
    #[tokio::test]
    async fn a_failed_companion_pdf_is_told_apart() {
        use bookclerk_plugin_abi::PluginError;

        let wait = std::time::Duration::from_secs(9);
        let fetched = |err: PluginError| async move {
            let body = bookclerk_plugin_abi::FetchBody::bytes(b"ID3 audio".to_vec());
            let done = drained_with("part-0001", body, |plain| {
                plain.files.push(bookclerk_plugin_abi::FetchedStream {
                    key: "companion-pdf".into(),
                    role: bookclerk_plugin_abi::FetchedFileRole::CompanionPdf,
                    body: bookclerk_plugin_abi::FetchBody::reader(Box::pin(GuestFailure(Some(
                        err,
                    )))),
                    ..Default::default()
                });
            })
            .await;
            match done {
                Ok(fetch) => fetch.companion_pdf,
                Err(_) => panic!("the audio is whole"),
            }
        };
        assert_eq!(
            fetched(PluginError::rate_limited("slow down", Some(wait))).await,
            Some(FetchedPdf::RateLimited(Some(wait)))
        );
        assert!(matches!(
            fetched(PluginError::unavailable("HTTP 403")).await,
            Some(FetchedPdf::Failed(why)) if why.contains("HTTP 403")
        ));
    }

    /// A body that fails with the store's throttle or with a refresh kept
    /// elsewhere is handled as when `fetchTitle` itself answers so.
    #[tokio::test]
    async fn drained_body_failures_keep_their_meaning() {
        let wait = std::time::Duration::from_secs(30);
        let throttled = drained_failure(bookclerk_plugin_abi::PluginError::rate_limited(
            "slow down",
            Some(wait),
        ))
        .await;
        assert!(matches!(
            throttled,
            DrainError::Source(bookclerk_source::SourceError::RateLimited(Some(w))) if w == wait
        ));
        let kept = drained_failure(bookclerk_plugin_abi::PluginError::refresh_kept_elsewhere(
            "expired",
        ))
        .await;
        assert!(matches!(kept, DrainError::RefreshKeptElsewhere));
        let other = drained_failure(bookclerk_plugin_abi::PluginError::unavailable("reset")).await;
        assert!(matches!(
            other,
            DrainError::Source(bookclerk_source::SourceError::Api(_))
        ));
    }

    #[tokio::test]
    async fn the_pass_ledger_keeps_holdings_in_step_with_the_account() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let scope = store.scope("path:file:///plugins/echo", "echo");
        scope.upsert_account("a1", "us", None, true).await.unwrap();
        let ledger = |pass_id: &str| PassLedger {
            scope: &scope,
            plugin: "echo",
            account_id: "a1".into(),
            pass_id: pass_id.into(),
        };

        let first = ledger("p1");
        let stored = first
            .write(vec![scanned("P1"), scanned("P2"), scanned("P3")])
            .await
            .unwrap();
        assert_eq!(stored, 3);
        first.checkpoint("next", "").await.unwrap();
        assert_eq!(scope.scan_state("a1").await.unwrap().unwrap().pass_id, "p1");
        first.finish("t1", true, true).await.unwrap();
        assert_eq!(events(&store, "holding_added").await, 3);
        assert_eq!(events(&store, "holding_removed").await, 0);

        // A delta page reports P3 gone.
        let delta = ledger("p2");
        delta.remove(&["P3".to_string()]).await.unwrap();
        assert_eq!(events(&store, "holding_removed").await, 1);

        // A partial full pass that listed only P1 removes nothing.
        let partial = ledger("p3");
        partial.write(vec![scanned("P1")]).await.unwrap();
        partial.finish("", false, true).await.unwrap();
        assert_eq!(events(&store, "holding_removed").await, 1);

        // A complete full pass that listed only P1 removes P2.
        let full = ledger("p4");
        full.write(vec![scanned("P1")]).await.unwrap();
        full.finish("t2", true, true).await.unwrap();
        assert_eq!(events(&store, "holding_removed").await, 2);
        let state = scope.scan_state("a1").await.unwrap().unwrap();
        assert_eq!(state.sync_token, "t2");

        // A pass that restarts from its first page does not count what the
        // abandoned pages listed: the restart listed nothing, so P1 goes.
        let mut restarted = ledger("p5");
        restarted.write(vec![scanned("P1")]).await.unwrap();
        restarted.restart();
        assert_ne!(restarted.pass_id, "p5");
        restarted.finish("t3", true, true).await.unwrap();
        assert_eq!(events(&store, "holding_removed").await, 3);

        full.reset().await.unwrap();
        let state = scope.scan_state("a1").await.unwrap();
        assert!(state.is_none_or(|s| s.sync_token.is_empty()));
    }

    /// Records what reached it.
    #[derive(Default)]
    struct Recorded(std::sync::Mutex<Vec<(String, Vec<u8>)>>);

    #[async_trait::async_trait]
    impl RefreshedCredentialSink for Recorded {
        async fn refreshed(&self, account_id: &str, credentials: Vec<u8>) {
            self.0
                .lock()
                .unwrap()
                .push((account_id.into(), credentials));
        }

        fn latest(&self, account_id: &str) -> Option<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(account, _)| account == account_id)
                .map(|(_, credentials)| credentials.clone())
        }
    }

    /// Refreshed credentials go to the sink for handed credentials, replace
    /// this install's stored ones only while they are still what was sent,
    /// and are refused when they break the ABI bounds.
    #[tokio::test]
    async fn refreshed_credentials_go_where_the_credentials_came_from() {
        let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
        shared_test_master_key();
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let scope = store.scope("path:file:///plugins/echo", "echo");
        scope.upsert_account("a1", "us", None, true).await.unwrap();
        let v1 = serde_json::json!({"token": "v1"});
        scope.save_credentials_json("a1", &v1).await.unwrap();
        let sent = serde_json::to_vec(&v1).unwrap();
        let keep = |target, refreshed: &[u8]| {
            keep_refreshed_credentials("echo", target, "a1", &sent, refreshed.to_vec())
        };

        // Handed: to the sink, or dropped without one; nothing stored here.
        let sink = Recorded::default();
        keep(RefreshTarget::Handed(Some(&sink)), br#"{"token":"h"}"#)
            .await
            .unwrap();
        keep(RefreshTarget::Handed(None), br#"{"token":"h"}"#)
            .await
            .unwrap();
        assert_eq!(
            sink.0.lock().unwrap().as_slice(),
            &[("a1".to_string(), br#"{"token":"h"}"#.to_vec())]
        );
        assert_eq!(sink.latest("a1"), Some(br#"{"token":"h"}"#.to_vec()));
        assert_eq!(sink.latest("other"), None);
        keep(RefreshTarget::Local(None), br#"{"token":"x"}"#)
            .await
            .unwrap();
        let stored = |scope: &SourceScope| {
            let scope = scope.clone();
            async move { scope.load_credentials_json("a1").await.unwrap().unwrap() }
        };
        assert_eq!(stored(&scope).await, v1);

        // Empty means unchanged; a non-object is refused.
        keep(RefreshTarget::Local(Some(&scope)), b"").await.unwrap();
        assert!(keep(RefreshTarget::Local(Some(&scope)), b"[1]")
            .await
            .is_err());
        assert_eq!(stored(&scope).await, v1);

        // Local: replaces what was sent.
        assert!(
            keep(RefreshTarget::Local(Some(&scope)), br#"{"token":"v2"}"#)
                .await
                .unwrap()
        );
        assert_eq!(stored(&scope).await, serde_json::json!({"token": "v2"}));
        // Sent v1 again, but the account now holds v2: v2 stays, and the
        // refresh reports that it was not kept.
        assert!(
            !keep(RefreshTarget::Local(Some(&scope)), br#"{"token":"v3"}"#)
                .await
                .unwrap()
        );
        assert_eq!(stored(&scope).await, serde_json::json!({"token": "v2"}));

        // A single-keeper account saves its refreshes until a branch keeps
        // it for this library and has pushed a sign-in here; from then on
        // the branch's pushes win.
        let v2 = serde_json::to_vec(&serde_json::json!({"token": "v2"})).unwrap();
        let single = |refreshed: &[u8]| {
            keep_refreshed_credentials(
                "echo",
                RefreshTarget::SingleKeeper(&scope),
                "a1",
                &v2,
                refreshed.to_vec(),
            )
        };
        single(br#"{"token":"v4"}"#).await.unwrap();
        assert_eq!(stored(&scope).await, serde_json::json!({"token": "v4"}));
        bookclerk_control_plane::record_accounts_sent_to(
            &store,
            &bookclerk_control_plane::node_peer("branch"),
            &[bookclerk_node_proto::CarriedAccount {
                plugin_key: "path:file:///plugins/echo".into(),
                account_id: "a1".into(),
                source: "echo".into(),
                marketplace: "us".into(),
                label: None,
                secrets: Vec::new(),
            }],
        )
        .await
        .unwrap();
        // Sent to the branch, which has not pushed yet: still saved here,
        // so a branch that could not keep it never leaves it unrefreshed.
        let v4 = serde_json::to_vec(&serde_json::json!({"token": "v4"})).unwrap();
        keep_refreshed_credentials(
            "echo",
            RefreshTarget::SingleKeeper(&scope),
            "a1",
            &v4,
            br#"{"token":"v5"}"#.to_vec(),
        )
        .await
        .unwrap();
        assert_eq!(stored(&scope).await, serde_json::json!({"token": "v5"}));
        // The branch's first push applied: its refreshes win from now on.
        {
            use bookclerk_library::entities::account_credential_revisions;
            use sea_orm::{ActiveModelTrait as _, Set};
            account_credential_revisions::ActiveModel {
                plugin_key: Set("path:file:///plugins/echo".into()),
                account_id: Set("a1".into()),
                peer: Set(bookclerk_control_plane::node_peer("branch")),
                revision: Set(1),
                observed: Set(0),
                refresh_wanted_at: Set(None),
                updated_at: Set("2026-11-13T00:00:00Z".into()),
            }
            .insert(store.db())
            .await
            .unwrap();
        }
        let v5 = serde_json::to_vec(&serde_json::json!({"token": "v5"})).unwrap();
        keep_refreshed_credentials(
            "echo",
            RefreshTarget::SingleKeeper(&scope),
            "a1",
            &v5,
            br#"{"token":"v6"}"#.to_vec(),
        )
        .await
        .unwrap()
        .then(|| panic!("a branch's account keeps no refresh here"));
        assert_eq!(stored(&scope).await, serde_json::json!({"token": "v5"}));
        // The write itself refuses too, for a refresh whose keeper check
        // ran before that first push landed.
        let sent = serde_json::json!({"token": "v5"});
        assert!(!scope
            .replace_refreshed_credentials(
                "a1",
                &sent,
                br#"{"token":"v7"}"#,
                RefreshKeeping::SingleKeeper
            )
            .await
            .unwrap());
        assert_eq!(stored(&scope).await, serde_json::json!({"token": "v5"}));
        // A storefront that shares sign-ins (one whose manifest stopped
        // declaring a single keeper) saves its refreshes despite the row
        // left from before.
        keep_refreshed_credentials(
            "echo",
            RefreshTarget::Local(Some(&scope)),
            "a1",
            &v5,
            br#"{"token":"v8"}"#.to_vec(),
        )
        .await
        .unwrap();
        assert_eq!(stored(&scope).await, serde_json::json!({"token": "v8"}));

        // A guest that refused the expired sign-in as kept elsewhere fails
        // the call as a sign-in error, and the keeping branch is asked.
        let err = ask_keeper_to_refresh("echo", &scope, "a1").await;
        assert!(
            matches!(err, bookclerk_source::SourceError::SignInKeptElsewhere(_)),
            "{err}"
        );
        let wanted = bookclerk_control_plane::refreshes_wanted_from(&store, "branch")
            .await
            .unwrap();
        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].account_id, "a1");
    }

    /// A fetch is told a CDM service only once the account's owner allowed
    /// that one; needing it before asks them.
    #[tokio::test]
    async fn a_fetch_names_a_cdm_service_only_with_its_owners_permission() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let scope = store.scope("path:file:///plugins/echo", "echo");
        scope.upsert_account("a1", "us", None, true).await.unwrap();
        let owner = store
            .upsert_portal_identity("test", "owner", None)
            .await
            .unwrap();
        store
            .link_account(owner.id, scope.plugin_key(), "a1", "echo")
            .await
            .unwrap();
        let told = |setting: Option<&'static str>| {
            let scope = scope.clone();
            async move {
                allowed_cdm_service(None, &scope, "a1", setting)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(told(None).await, None);
        assert_eq!(told(Some("off")).await.as_deref(), Some("off"));

        // Turned off, nobody is asked.
        ask_cdm_consent("echo", &scope, "a1", Some("off")).await;
        let asked = store.cdm_consent(scope.plugin_key(), "a1").await.unwrap();
        assert!(asked.is_none());
        ask_cdm_consent("echo", &scope, "a1", None).await;
        assert_eq!(told(None).await, None);
        let asked = store.cdm_consent(scope.plugin_key(), "a1").await.unwrap();
        let question = asked.expect("asked").question;
        assert!(store
            .answer_cdm_consent(owner.id, scope.plugin_key(), "a1", &question, true)
            .await
            .unwrap());
        assert_eq!(told(None).await.as_deref(), Some("default"));
        assert_eq!(told(Some("https://cdm.example/")).await, None);
        assert!(cdm_service_error("a1").to_string().contains("Accounts"));

        // Handed accounts follow the library that handed them, not this one.
        let handed = std::collections::BTreeMap::from([("b1".to_string(), "default".to_string())]);
        for (account, setting, want) in [
            ("a1", None, None),
            ("b1", None, Some("default")),
            ("b1", Some("off"), Some("off")),
        ] {
            let got = allowed_cdm_service(Some(&handed), &scope, account, setting)
                .await
                .unwrap();
            assert_eq!(got.as_deref(), want, "setting {setting:?}");
        }
    }

    #[tokio::test]
    async fn scan_accounts_only_from_this_scope() {
        let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
        shared_test_master_key();
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let echo = store.scope("path:file:///plugins/echo", "echo");
        let other = store.scope("path:file:///plugins/other", "other");

        echo.upsert_account("a1", "us", Some("Echo"), true)
            .await
            .unwrap();
        other
            .upsert_account("b1", "us", Some("Other"), true)
            .await
            .unwrap();
        echo.save_credentials_json("a1", &serde_json::json!({"token": "echo-secret"}))
            .await
            .unwrap();
        other
            .save_credentials_json("b1", &serde_json::json!({"token": "other-secret"}))
            .await
            .unwrap();

        let (accounts, _) =
            scan_accounts_for(&echo, &[], bookclerk_source::AccountMatch::IdOrLabel)
                .await
                .unwrap();
        assert_eq!(accounts, ["a1"]);
        let stored = stored_sign_in(&echo, "a1").await.unwrap().unwrap();
        let json = credentials_from_bytes(&stored).unwrap();
        assert_eq!(json["token"], "echo-secret");
        assert!(stored_sign_in(&echo, "b1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn scan_accounts_skip_scan_disabled_unless_explicit() {
        let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
        shared_test_master_key();
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let echo = store.scope("path:file:///plugins/echo", "echo");
        echo.upsert_account("a1", "us", None, false).await.unwrap();
        echo.save_credentials_json("a1", &serde_json::json!({"t": 1}))
            .await
            .unwrap();

        let (accounts, skipped) =
            scan_accounts_for(&echo, &[], bookclerk_source::AccountMatch::IdOrLabel)
                .await
                .unwrap();
        assert!(accounts.is_empty());
        assert_eq!(skipped, 1, "the disabled account is counted");
        let (explicit, skipped) = scan_accounts_for(
            &echo,
            &["a1".into()],
            bookclerk_source::AccountMatch::IdOrLabel,
        )
        .await
        .unwrap();
        assert_eq!(explicit.len(), 1);
        assert_eq!(skipped, 0);
    }

    /// A collected pass ends with what the local pass, which applies each
    /// page's rows and then its removals in page order, would hold: the
    /// owner writes every row before any removal, so a title removed and
    /// then listed again stays, and one listed then removed goes.
    #[test]
    fn collected_rows_and_removals_follow_page_order() {
        let mut rows = Vec::new();
        let mut removed = Vec::new();
        let ids = |list: &[&str]| list.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
        // Page 1 lists p1 and p2 and reports p3 gone.
        collect_rows(
            &mut rows,
            &mut removed,
            &mut vec![scanned("p1"), scanned("p2")],
        );
        collect_removed(&mut rows, &mut removed, &ids(&["p3"]));
        // Page 2 lists p3 again and reports p1 gone.
        collect_rows(&mut rows, &mut removed, &mut vec![scanned("p3")]);
        collect_removed(&mut rows, &mut removed, &ids(&["p1"]));
        let listed: Vec<&str> = rows.iter().map(|b| b.product_id.as_str()).collect();
        assert_eq!(listed, ["p2", "p3"]);
        assert_eq!(removed, ids(&["p1"]));
    }

    /// The scratch's size and listing leave out what a link in it points at,
    /// and a tree past the walk's limits is an error rather than a size.
    #[tokio::test]
    async fn the_scratch_is_measured_without_leaving_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("own.bin"), [0u8; 10]).unwrap();
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("big.bin"), [0u8; 4096]).unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join("out")).unwrap();
            assert!(dir_bytes(dir.path()).await.unwrap() < 4096);
            let paths = dir_paths(dir.path()).await.unwrap();
            assert_eq!(paths.len(), 2, "{paths:?}");
            std::fs::remove_file(dir.path().join("out")).unwrap();
        }
        assert_eq!(dir_bytes(dir.path()).await.unwrap(), 10);
        let missing = dir.path().join("missing");
        assert_eq!(dir_bytes(&missing).await.unwrap(), 0);
        assert!(dir_paths(&missing).await.is_err());

        let deep = (0..=SCRATCH_WALK.depth).fold(dir.path().to_path_buf(), |at, _| at.join("d"));
        std::fs::create_dir_all(deep).unwrap();
        let err = dir_bytes(dir.path()).await.unwrap_err();
        assert!(matches!(err, WalkError::TooLarge), "{err}");
        // What is too much to measure is still listed, so it is removed.
        let paths = dir_paths(dir.path()).await.unwrap();
        assert_eq!(paths.len(), SCRATCH_WALK.depth + 2);
    }

    /// A guest fetch stops once the acquire is cancelled, and once the
    /// guest's own scratch grows past the budget; files already there when
    /// the call started do not count against it and stay, while what the
    /// stopped fetch wrote is removed.
    #[tokio::test(start_paused = true)]
    async fn a_guest_fetch_stops_on_cancel_and_over_its_budget() {
        use bookclerk_plugin_sdk::PluginErrorCode;
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("earlier.bin"), [0u8; 64]).unwrap();
        std::fs::create_dir(dir.path().join("kept")).unwrap();
        std::fs::write(dir.path().join("kept").join("earlier.bin"), [0u8; 8]).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let opts = |max: Option<u64>| FetchOptions {
            download: bookclerk_source::DownloadOptions::default(),
            cache_dir: PathBuf::from("/unused"),
            files_dir: PathBuf::from("/unused"),
            budget: max.map(|max| {
                Arc::new(bookclerk_source::FixedScratch(max))
                    as Arc<dyn bookclerk_source::ScratchBudget>
            }),
            cancel: Some(Arc::clone(&cancel)),
            resume_dir: None,
        };

        /// What the stand-in guest call would answer.
        type Answer = std::result::Result<(), bookclerk_plugin_sdk::PluginError>;

        /// Races `stop` against a guest call that never answers, returning
        /// once the call has started (after the baseline, as in a real
        /// fetch). When the call ends it writes `late` into the scratch, as
        /// a guest may while its call is torn down.
        async fn start(stop: FetchStop, late: Option<PathBuf>) -> tokio::task::JoinHandle<Answer> {
            /// Writes its path when dropped, standing in for a guest that
            /// writes until its call has ended.
            struct WritesOnDrop(Option<PathBuf>);
            impl Drop for WritesOnDrop {
                fn drop(&mut self) {
                    if let Some(path) = &self.0 {
                        std::fs::write(path, [0u8; 4]).unwrap();
                    }
                }
            }
            let (started, on_start) = tokio::sync::oneshot::channel();
            let call = async move {
                let _late = WritesOnDrop(late);
                let _ = started.send(());
                std::future::pending::<Answer>().await
            };
            let task = bookclerk_config::task::spawn(stop.race(call));
            on_start.await.unwrap();
            task
        }

        let stop = start(
            FetchStop::new(&opts(Some(16)), dir.path().to_path_buf(), false),
            None,
        )
        .await;
        tokio::time::sleep(FETCH_STOP_POLL * 3).await;
        assert!(!stop.is_finished(), "earlier files are not this fetch's");
        std::fs::create_dir(dir.path().join("title")).unwrap();
        std::fs::write(dir.path().join("title").join("part.bin"), [0u8; 17]).unwrap();
        let over = stop.await.unwrap().unwrap_err();
        assert_eq!(over.code, PluginErrorCode::LimitExceeded, "{over}");
        assert!(
            !dir.path().join("title").exists(),
            "the stopped fetch's files go"
        );
        assert!(
            dir.path().join("earlier.bin").exists(),
            "an earlier fetch's stay"
        );

        let late = dir.path().join("late.bin");
        let stop = start(
            FetchStop::new(&opts(None), dir.path().to_path_buf(), false),
            Some(late.clone()),
        )
        .await;
        // What the guest writes the moment its call starts is still this
        // fetch's.
        std::fs::write(dir.path().join("immediate.bin"), [0u8; 4]).unwrap();
        tokio::time::sleep(FETCH_STOP_POLL * 3).await;
        assert!(!stop.is_finished(), "an unbounded fetch runs on");
        std::fs::write(dir.path().join("partial.bin"), [0u8; 4]).unwrap();
        std::fs::write(dir.path().join("kept").join("partial.bin"), [0u8; 4]).unwrap();
        cancel.store(true, Ordering::SeqCst);
        let cancelled = stop.await.unwrap().unwrap_err();
        assert_eq!(cancelled.code, PluginErrorCode::Cancelled, "{cancelled}");
        assert!(
            !late.exists(),
            "the guest's call ends before the cleanup, so its last write goes too"
        );
        assert!(!dir.path().join("partial.bin").exists());
        assert!(!dir.path().join("immediate.bin").exists());
        assert!(!dir.path().join("kept").join("partial.bin").exists());
        assert!(dir.path().join("kept").join("earlier.bin").exists());
        assert!(dir.path().join("earlier.bin").exists());

        // A scratch that could not be listed when the call started is left
        // as it is.
        let missing = dir.path().join("missing");
        let stop = start(FetchStop::new(&opts(None), missing.clone(), false), None).await;
        tokio::time::sleep(FETCH_STOP_POLL * 3).await;
        std::fs::create_dir(&missing).unwrap();
        std::fs::write(missing.join("unknown.bin"), [0u8; 4]).unwrap();
        let cancelled = stop.await.unwrap().unwrap_err();
        assert_eq!(cancelled.code, PluginErrorCode::Cancelled, "{cancelled}");
        assert!(missing.join("unknown.bin").exists());

        // So is one the guest's storage calls write to meanwhile.
        cancel.store(false, Ordering::SeqCst);
        let shared = FetchStop::new(&opts(None), dir.path().to_path_buf(), true);
        let stop = start(shared, None).await;
        std::fs::write(dir.path().join("upload.bin"), [0u8; 4]).unwrap();
        cancel.store(true, Ordering::SeqCst);
        let cancelled = stop.await.unwrap().unwrap_err();
        assert_eq!(cancelled.code, PluginErrorCode::Cancelled, "{cancelled}");
        assert!(dir.path().join("upload.bin").exists());
    }

    /// A cancelled acquire stops a drain: the work is dropped before the
    /// stop returns, so nothing it would do afterwards runs; without a
    /// cancel the work runs to its end.
    #[tokio::test(start_paused = true)]
    async fn a_drain_stops_on_cancel_and_drops_its_work() {
        use bookclerk_plugin_sdk::PluginErrorCode;
        use std::sync::atomic::{AtomicBool, Ordering};

        let cancel = Arc::new(AtomicBool::new(false));
        let opts = FetchOptions {
            download: bookclerk_source::DownloadOptions::default(),
            cache_dir: PathBuf::from("/unused"),
            files_dir: PathBuf::from("/unused"),
            budget: None,
            cancel: Some(Arc::clone(&cancel)),
            resume_dir: None,
        };

        /// What the stand-in work would answer.
        type Answer = std::result::Result<u8, bookclerk_plugin_sdk::PluginError>;
        /// Sets its flag when dropped, standing in for the call and drain.
        struct Dropped(Arc<AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let done = FetchStop::new(&opts, PathBuf::from("/unused"), false)
            .race_cancel(async { Answer::Ok(7) })
            .await
            .unwrap();
        assert_eq!(done, 7);

        let dropped = Arc::new(AtomicBool::new(false));
        let guard = Dropped(Arc::clone(&dropped));
        let stop = bookclerk_config::task::spawn(async move {
            FetchStop::new(&opts, PathBuf::from("/unused"), false)
                .race_cancel(async move {
                    let _guard = guard;
                    std::future::pending::<Answer>().await
                })
                .await
        });
        tokio::time::sleep(FETCH_STOP_POLL * 3).await;
        assert!(!stop.is_finished(), "the work runs until cancelled");
        cancel.store(true, Ordering::SeqCst);
        let err = stop.await.unwrap().unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Cancelled, "{err}");
        assert!(
            dropped.load(Ordering::SeqCst),
            "the work is gone before the stop returns"
        );
    }
}
