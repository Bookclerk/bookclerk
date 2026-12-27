//! Durable job admission and scan / acquire / listen-sync executors.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_acquire::{acquire_book_indexed, AcquireRequest, MatchStorageOptions};
use bookclerk_config::BadBookAction;
use bookclerk_library::pacing::{decide, AcquirePace, PaceVerdict, WaitReason};
use bookclerk_library::{AcquireStatus, AcquireTitle};
use bookclerk_library::{DownloadId, DownloadStarter};
use bookclerk_source::ScanOptions;
use chrono::{DateTime, Utc};
use tracing::{error, info, warn};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::registry::registry_for_job;
#[cfg(test)]
use bookclerk_library::{JobKind, JobPayload};
pub use bookclerkd_core::jobs::*;

#[path = "jobs_fill.rs"]
mod fill;
pub use fill::{run_fill, FillScope};

/// Opens the consented named database bindings for one plugin invocation.
///
/// These are plugin-owned units, not the host job queue. `jobs` stays on the
/// library; guests never receive SQL against it. Reads the stored operator
/// grant by the session's canonical PluginKey (`database:<NAME>` entries)
/// and asks the active database adapter to open (provisioning on first use)
/// one isolated session per binding. Fails closed: a missing PluginKey
/// grant, or a granted binding that cannot be provisioned, fails the job
/// rather than running without isolation or inheriting another plugin's grant.
async fn open_granted_binding_databases(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    owner: &bookclerk_plugin_host::PluginSession,
) -> anyhow::Result<Vec<(String, bookclerk_plugin_host::GuestDatabaseFactory)>> {
    let plugin_key = owner.id();
    let config = state.config.read().await.clone();
    let files_dir = config.paths().files_dir.clone();
    let names = {
        let store = bookclerk_plugin_host::PluginGrantStore::load(&files_dir)
            .map_err(|err| anyhow::anyhow!("plugin grant store could not be loaded: {err}"))?;
        let grant = store.get_by_plugin_key(plugin_key).ok_or_else(|| {
            anyhow::anyhow!(
                "plugin `{plugin_key}` has no PluginKey grant; database bindings will not open"
            )
        })?;
        bookclerk_plugin_host::granted_database_bindings(grant)
    };
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let registry = state.database_registry.read().await;
    let Some(active) = registry.active() else {
        anyhow::bail!(
            "plugin `{plugin_key}` has granted database bindings {names:?} but no active \
             database plugin is loaded"
        );
    };
    active
        .open_binding_databases(&config, library, plugin_key, &names, owner)
        .await
        .map_err(|err| anyhow::anyhow!(err.to_string()))
}

/// Runs one `plugin_scheduled` fire through the instance's
/// `scheduled(controller)` trigger on this node.
///
/// # Errors
///
/// Returns an error (retried with backoff until the attempt cap) when the
/// payload is incomplete, the instance is not loaded here, the cron is no
/// longer declared, the job was cancelled, or the handler fails.
pub async fn run_plugin_scheduled(
    state: &AppState,
    payload: &bookclerk_library::JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let instance = payload
        .plugin_instance_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("plugin_scheduled missing plugin_instance_id"))?;
    let cron_text = payload
        .cron
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("plugin_scheduled missing cron"))?;
    let scheduled_time_ms = payload
        .scheduled_time_ms
        .ok_or_else(|| anyhow::anyhow!("plugin_scheduled missing scheduled_time_ms"))?;
    let cron = bookclerk_plugin_manifest::CronSchedule::parse(cron_text)
        .map_err(|err| anyhow::anyhow!("plugin_scheduled cron `{cron_text}`: {err}"))?;
    let library = state.library.read().await.clone();
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    let integration = {
        let integrations = state.integrations.read().await;
        integrations
            .all()
            .iter()
            .find(|i| i.plugin_instance_id() == Some(instance))
            .cloned()
    }
    .ok_or_else(|| anyhow::anyhow!("plugin instance {instance} is not running on this node"))?;
    if !integration.cron_schedules().contains(&cron) {
        // An upgrade removed the schedule, or consent no longer covers it,
        // after this fire was queued: drop the fire instead of retrying it.
        tracing::info!(
            plugin_instance_id = %instance,
            cron = %cron,
            "cron fire dropped: the instance no longer runs this schedule"
        );
        return Ok(format!("scheduled `{cron}` dropped: no longer declared"));
    }
    let invocation = bookclerk_integrations::ScheduledInvocation {
        cron: cron.clone(),
        scheduled_time_ms,
        job_id: ctx
            .map(|c| c.fence.job_id.clone())
            .unwrap_or_else(|| format!("plugin_scheduled:{instance}:{scheduled_time_ms}")),
        attempt: ctx
            .map(|c| u32::try_from(c.attempt_count.max(1)).unwrap_or(u32::MAX))
            .unwrap_or(1),
        deadline_unix_ms: ctx
            .and_then(|c| c.lease_expires_at)
            .and_then(|t| u64::try_from(t.timestamp_millis()).ok())
            .unwrap_or(u64::MAX / 2),
    };
    let cancel = ctx
        .map(|c| std::sync::Arc::clone(&c.cancel))
        .unwrap_or_else(|| std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    integration
        .run_scheduled_cancelable(invocation, cancel)
        .await
        .map_err(|err| anyhow::anyhow!("scheduled `{cron}`: {err}"))?;
    Ok(format!("scheduled `{cron}` at {scheduled_time_ms} ran"))
}

/// Runs `plugin.worker().handle(stream_copy)` on a loaded destination guest.
pub async fn run_plugin_copy(
    state: &AppState,
    plugin_id: Option<&str>,
    source_key: Option<&str>,
    dest_key: Option<&str>,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let plugin_id = plugin_id.unwrap_or("local");
    let from = source_key.ok_or_else(|| anyhow::anyhow!("plugin_copy missing source_key"))?;
    let to = dest_key.ok_or_else(|| anyhow::anyhow!("plugin_copy missing dest_key"))?;
    let library = state.library.read().await.clone();
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    if let Some(ctx) = ctx {
        let _ = library.set_job_progress(&ctx.fence, "copying").await;
    }
    let handle = state
        .destinations
        .read()
        .await
        .require_plugin_session(plugin_id, bookclerk_plugin_host::OPERATOR_ACCOUNT)
        .map_err(|err| anyhow::anyhow!(err))?;
    // Lent outside the registry lock: waking a sleeping guest spawns it.
    // The hold keeps it awake until the copy finishes.
    let held = handle.lend().await.map_err(|err| anyhow::anyhow!(err))?;
    let session = &held.session;
    let lease = match ctx {
        Some(ctx) => bookclerk_plugin_host::JobInvocationLease {
            job_id: ctx.fence.job_id.clone(),
            attempt: u32::try_from(ctx.attempt_count.max(1)).unwrap_or(1),
            generation: ctx.fence.generation,
            dedup_key: ctx.dedup_key.clone(),
            deadline_unix_ms: ctx
                .lease_expires_at
                .map(|t| u64::try_from(t.timestamp_millis()).unwrap_or(u64::MAX / 2))
                .unwrap_or(u64::MAX / 2),
            checkpoint: ctx.checkpoint.clone(),
            invocation_sequence: ctx.invocation_sequence,
        },
        None => bookclerk_plugin_host::JobInvocationLease {
            job_id: "plugin_copy".into(),
            attempt: 1,
            generation: 1,
            dedup_key: "plugin_copy".into(),
            deadline_unix_ms: u64::MAX / 2,
            checkpoint: None,
            invocation_sequence: 1,
        },
    };
    let cancel = ctx
        .map(|c| std::sync::Arc::clone(&c.cancel))
        .unwrap_or_else(|| std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let databases = open_granted_binding_databases(state, &library, session).await?;
    let outcome = tokio::select! {
        () = async {
            loop {
                if job_cancelled(ctx, &library).await {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        } => {
            anyhow::bail!("cancelled");
        }
        outcome = session.stream_copy_with_databases(
            lease,
            from,
            to,
            cancel,
            ctx.map(|c| (library.clone(), c.fence.clone())),
            databases,
        ) => outcome?,
    };
    match outcome {
        bookclerk_plugin_host::JobOutcome::Completed {
            message,
            bytes_copied,
        } => Ok(format!(
            "copied {from} -> {to} ({bytes_copied} bytes) {message}"
        )),
        bookclerk_plugin_host::JobOutcome::Cancelled { message } => {
            anyhow::bail!("cancelled: {message}")
        }
        bookclerk_plugin_host::JobOutcome::Retryable { message, .. } => {
            anyhow::bail!("plugin_copy retryable: {message}")
        }
        bookclerk_plugin_host::JobOutcome::Rejected { message } => {
            anyhow::bail!("plugin_copy rejected: {message}")
        }
        bookclerk_plugin_host::JobOutcome::Suspended {
            checkpoint,
            wake_at_unix_ms,
        } => {
            let Some(ctx) = ctx else {
                anyhow::bail!("plugin_copy suspended without a job fence");
            };
            let wake = chrono::DateTime::from_timestamp_millis(
                i64::try_from(wake_at_unix_ms).unwrap_or(i64::MAX),
            )
            .ok_or_else(|| anyhow::anyhow!("plugin_copy suspend wake_at out of range"))?;
            let committed = library.suspend_job(&ctx.fence, &checkpoint, wake).await?;
            if !committed {
                anyhow::bail!("plugin_copy suspend lost the fence; checkpoint was not committed");
            }
            Ok(format!("{JOB_SUSPENDED_DETAIL_PREFIX}{wake}"))
        }
    }
}

/// How long a scan runs before the people, series and books it has brought so
/// far are first joined, and the least time between two such passes.
const JOIN_WHILE_SCANNING: Duration = Duration::from_secs(30);

/// Joins the rows `scan` shows to be one while it runs, and waits for it.
///
/// A large account takes many minutes to scan, and a store without ids for
/// its narrators starts one on every book. The pages of a patron looking on
/// would name each of them several times until the scan ends.
///
/// A pass waits at least `every`, and ten times as long as the last one
/// took, so passes over a large library on a small machine take little from
/// the scan itself. A pass that has begun is finished, also when the scan
/// ends meanwhile; one that fails is logged, and the next tries again.
///
/// # Returns
///
/// What `scan` returned.
async fn joining_as_it_goes<T>(
    library: &bookclerk_library::LibraryStore,
    every: Duration,
    scan: impl std::future::Future<Output = T>,
) -> T {
    let ended = tokio_util::sync::CancellationToken::new();
    let scan = async {
        let result = scan.await;
        ended.cancel();
        result
    };
    let join = async {
        let mut wait = every;
        while tokio::time::timeout(wait, ended.cancelled()).await.is_err() {
            let began = tokio::time::Instant::now();
            if let Err(err) = library.reconcile_entities().await {
                warn!(error = %err, "people and books held twice could not be joined during a scan");
            }
            wait = every.max(began.elapsed().saturating_mul(10));
        }
    };
    tokio::join!(scan, join).0
}

/// Run a scan synchronously (worker / tests).
///
/// Cancel is checked between sources. An in-flight source page fetch finishes
/// before the next source starts.
///
/// `plugin_instance_id` pins the scan to one deployed instance; otherwise
/// every plugin is scanned once through its default instance.
/// `account_match` says how `account` picks accounts.
pub async fn run_scan(
    state: &AppState,
    account: Option<&str>,
    account_match: bookclerk_source::AccountMatch,
    plugin_instance_id: Option<&str>,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let started = std::time::Instant::now();
    let _guard = state.work_lock.lock().await;
    let cfg = state.config.read().await.clone();
    let paths = cfg.paths();
    paths.ensure_dirs()?;
    let library = state.library.read().await.clone();
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    let registry = registry_for_job(state).await;
    let options = ScanOptions {
        accounts: account.map(|a| vec![a.to_string()]).unwrap_or_default(),
        account_match,
        page_size: 50,
        import_episodes: cfg.library.import_episodes,
        import_plus_titles: cfg.library.import_plus_titles,
        cancel: ctx.map(|c| c.cancel.clone()),
    };
    let scan = async {
        match plugin_instance_id {
            Some(instance) => {
                let source = registry.require_routed(instance, Some(instance))?;
                registry.scan_one(&library, source, options).await
            }
            None => registry.scan_all(&library, options).await,
        }
    };
    let summary = joining_as_it_goes(&library, JOIN_WHILE_SCANNING, scan).await?;
    info!(
        account = account.unwrap_or("*"),
        accounts = summary.accounts,
        books_upserted = summary.books_upserted,
        pages = summary.pages,
        skipped_disabled = summary.skipped_disabled,
        removed = summary.removed,
        ambiguous = summary.warnings.len(),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "run_scan finished"
    );
    if !summary.warnings.is_empty() {
        warn!(
            warnings = %summary.warnings.join("; "),
            "scan skipped ambiguous plugin keys"
        );
    }
    if cfg.library.enrich_from_audible {
        let providers = state.integrations.read().await.clone();
        if let Err(err) = bookclerk_enrich::enrich_editions_from_audible(
            &library,
            &providers,
            cfg.library.enrich_min_confidence,
        )
        .await
        {
            warn!(error = %err, "Audible enrichment failed");
        }
    }
    // New titles can show that people or books held in several rows are one.
    // Maintenance looks hourly; after a scan nobody should have to wait, and
    // the passes made during it may have missed the last pages.
    if summary.books_upserted > 0 {
        if let Err(err) = library.reconcile_entities().await {
            warn!(error = %err, "people and books held twice could not be joined");
        }
    }
    let mut message = format!(
        "{} account(s), {} book upsert(s), {} page(s), {} skipped (scan disabled)",
        summary.accounts, summary.books_upserted, summary.pages, summary.skipped_disabled
    );
    if summary.removed > 0 {
        message.push_str(&format!(
            ", {} title(s) gone from the store",
            summary.removed
        ));
    }
    if !summary.warnings.is_empty() {
        message.push_str("; skipped ambiguous keys: ");
        message.push_str(&summary.warnings.join("; "));
    }
    Ok(message)
}

/// The flags of one acquire job.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AcquireMode {
    /// Re-download titles already acquired.
    pub force: bool,
    /// Fetch only each title's companion PDF.
    pub pdf_only: bool,
    /// The host started this acquire itself, so each download waits for
    /// its store account's pace (`bookclerk_library::pacing`).
    pub paced: bool,
    /// Only give destinations that lack an acquired edition their copy,
    /// from a copy the library already stores, and never ask a store: the
    /// run visits no title that is not acquired, and a title whose copy
    /// cannot be found on any destination fails rather than downloading
    /// (#689). The library runs this itself while a branch runs the
    /// acquire job, since the branch never gets the library's files.
    pub copies_only: bool,
}

/// The content source of a [`AcquireMode::copies_only`] run: it answers
/// every store call with an error, so the run can only copy what the
/// library already stores, whichever node runs the title's store.
pub struct NoStoreFetch {
    /// The plugin key of the title being copied, for logs.
    plugin_key: String,
}

impl NoStoreFetch {
    /// The error every store call answers.
    fn refused() -> bookclerk_source::SourceError {
        bookclerk_source::SourceError::api(
            "this run only copies stored files to destinations that lack them",
        )
    }
}

#[async_trait::async_trait]
impl bookclerk_source::ContentSource for NoStoreFetch {
    fn id(&self) -> &str {
        &self.plugin_key
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        bookclerk_source::PortalAuthMode::Oauth
    }

    fn portal_brand(&self) -> bookclerk_source::SourceBrand {
        bookclerk_source::SourceBrand {
            id: "stored-copies",
            name: "Stored copies",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#000000",
            icon_url: "",
        }
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
        Err(Self::refused())
    }

    async fn list_accounts(
        &self,
        _scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        Err(Self::refused())
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        Err(Self::refused())
    }
}

/// Where a title goes in a paced run: audio not yet downloaded first (0),
/// then an acquired title's missing companion PDF (1), then a title that
/// failed before (2).
fn paced_rank(status: AcquireStatus) -> u8 {
    match status {
        AcquireStatus::NotAcquired | AcquireStatus::Queued | AcquireStatus::Downloading => 0,
        AcquireStatus::Acquired => 1,
        AcquireStatus::Error => 2,
    }
}

/// The libraries (by files directory) with a stored-copies run going in
/// this process ([`spawn_stored_copies`]).
static STORED_COPIES_RUNNING: std::sync::Mutex<std::collections::BTreeSet<std::path::PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Holds one library's place in [`STORED_COPIES_RUNNING`] and gives it up
/// when the run ends, however it ends.
struct StoredCopiesRun(std::path::PathBuf);

impl StoredCopiesRun {
    /// Takes the place of the library at `files_dir`; `None` while another
    /// run holds it.
    fn start(files_dir: std::path::PathBuf) -> Option<Self> {
        let mut running = STORED_COPIES_RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.insert(files_dir.clone()).then(|| Self(files_dir))
    }
}

impl Drop for StoredCopiesRun {
    fn drop(&mut self) {
        STORED_COPIES_RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// The settings [`copies_only_destinations`] changes, as a run had them.
struct DestinationSettings {
    /// The run's `output.multi_destination`.
    multi_destination: bookclerk_config::MultiDestinationMode,
    /// Each destination's `(download_pdf, overwrite_existing,
    /// download_clips_bookmarks)`, in order.
    options: Vec<(bool, bool, bool)>,
    /// Whether the run may ask the store.
    store: bookclerk_acquire::StoreAccess,
}

impl DestinationSettings {
    /// The settings `destinations` has now.
    fn of(destinations: &bookclerk_acquire::AcquireDestinations) -> Self {
        Self {
            multi_destination: destinations.multi_destination,
            store: destinations.store,
            options: destinations
                .items
                .iter()
                .map(|item| {
                    (
                        item.options.download_pdf,
                        item.options.overwrite_existing,
                        item.options.download_clips_bookmarks,
                    )
                })
                .collect(),
        }
    }

    /// Puts these settings back on `destinations`.
    fn restore(&self, destinations: &mut bookclerk_acquire::AcquireDestinations) {
        destinations.multi_destination = self.multi_destination;
        destinations.store = self.store;
        for (item, (pdf, overwrite, clips)) in destinations.items.iter_mut().zip(&self.options) {
            item.options.download_pdf = *pdf;
            item.options.overwrite_existing = *overwrite;
            item.options.download_clips_bookmarks = *clips;
        }
    }
}

/// Sets the destinations of a [`AcquireMode::copies_only`] run so that
/// nothing in the library's acquire settings sends it to the store.
///
/// The run never asks a store, so it does not try a missing companion PDF
/// or the account's clips and bookmarks, which only the store has (each
/// destination's options say so, since the acquire reads them per
/// destination, and a wanted clips file would make it fetch); a destination
/// that lacks an edition is always filled from a stored copy
/// (`sync_missing`, whatever `output.multi_destination` says); and nothing
/// stored is overwritten.
///
/// # Arguments
///
/// * `destinations` - The run's destinations, changed in place.
/// * `store` - Why the store is not asked: [`StoreAccess::NotThisRun`] or
///   [`StoreAccess::Ended`]. The acquire then fills a destination with the
///   companions a stored copy has instead of planning a fetch for the rest.
///
/// [`StoreAccess::NotThisRun`]: bookclerk_acquire::StoreAccess::NotThisRun
/// [`StoreAccess::Ended`]: bookclerk_acquire::StoreAccess::Ended
fn copies_only_destinations(
    destinations: &mut bookclerk_acquire::AcquireDestinations,
    store: bookclerk_acquire::StoreAccess,
) {
    destinations.multi_destination = bookclerk_config::MultiDestinationMode::SyncMissing;
    destinations.store = store;
    for item in &mut destinations.items {
        item.options.download_pdf = false;
        item.options.overwrite_existing = false;
        item.options.download_clips_bookmarks = false;
    }
}

/// Takes the copy a branch offered of the title `holding_id` (an account
/// holding of its acquire job, or its own node holding for a catalog
/// offer) into this node's destinations through the library's own acquire
/// (`docs/adr/copy-sources.md`): the pipeline asks `copies` for the title,
/// is handed the branch's files, and converts, names, tags, writes and
/// records them as it would a store download, so the library never takes a
/// storage key from a branch. The store is never asked ([`NoStoreFetch`]):
/// a companion PDF the branch did not send is not fetched here
/// (`offered_pdf` false turns it off for this acquire), and a later acquire
/// of the library fetches it.
///
/// Runs against `library`, which the caller read under an
/// [`admission_permit`] it holds through the commit, and under the node's
/// work lock, as [`run_acquire`] does; writes to
/// this node's destinations ([`crate::node_api::uploads::owner_destinations`])
/// that take the title by their filters; one that fails to take its copy
/// gets it from a later run, as after a local acquire. `taking_for` says
/// whose offer it is ([`TakeFor`]).
///
/// The room the staged files hold in the scratch quota moves with them into
/// the acquire. An acquire that is not done `TAKE_DEADLINE` after it
/// started is ended, so one that hangs holds neither the work lock nor that
/// room for good.
///
/// # Errors
///
/// Returns why the copy was not taken.
pub async fn take_offered_copy(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    upload_id: &str,
    holding_id: &str,
    taking_for: TakeFor<'_>,
    copies: Arc<dyn bookclerk_acquire::LibraryCopies>,
    offered_pdf: bool,
) -> Result<bookclerk_acquire::AcquireResult, TakeRefused> {
    take_offered_copy_within(
        state,
        library,
        upload_id,
        holding_id,
        taking_for,
        copies,
        offered_pdf,
        TAKE_DEADLINE,
    )
    .await
}

/// How long the acquire of a branch's offered copy may run before it is
/// ended.
///
/// The files are here already, so the acquire only packages them and writes
/// them to the destinations. The longest books to a slow object store take
/// a few hours; past this it hangs (a destination that accepts a connection
/// and never answers, say).
const TAKE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// [`take_offered_copy`] with the deadline `deadline`.
///
/// # Errors
///
/// As [`take_offered_copy`].
#[allow(clippy::too_many_arguments)] // The take's inputs and the deadline tests shorten.
#[doc(hidden)]
pub async fn take_offered_copy_within(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    upload_id: &str,
    holding_id: &str,
    taking_for: TakeFor<'_>,
    copies: Arc<dyn bookclerk_acquire::LibraryCopies>,
    offered_pdf: bool,
    deadline: std::time::Duration,
) -> Result<bookclerk_acquire::AcquireResult, TakeRefused> {
    let _guard = state.work_lock.lock().await;
    let cfg = state.config.read().await.clone();
    let paths = cfg.paths();
    let fail = |what: &str, err: &dyn std::fmt::Display| {
        warn!(holding_id, error = %err, "{what}; the offered copy was not taken");
        TakeRefused::NotTaken
    };
    paths
        .ensure_dirs()
        .map_err(|err| fail("could not make the files folders", &err))?;
    let Some(title) = library
        .title_of_holding(holding_id)
        .await
        .map_err(|err| fail("could not read the title", &err))?
    else {
        return Err(TakeRefused::UnknownTitle);
    };
    // Takes run one at a time under the work lock, so each one re-reads
    // what the last one left: an offer superseded while it waited writes
    // nothing, and a take whose title an earlier take already acquired
    // does not write the copy again.
    if title.status == bookclerk_library::AcquireStatus::Acquired {
        return Err(TakeRefused::EditionAcquired);
    }
    let Some(session) = bookclerk_control_plane::load_upload(library, upload_id)
        .await
        .map_err(|err| fail("could not read the offer's upload", &err))?
        .filter(|session| session.state == "open")
    else {
        return Err(TakeRefused::NotTaken);
    };
    // The offer's files are the edition its listing sold at grant: once the
    // listing sells another, they are not written as that one's.
    if session
        .catalog_edition
        .as_deref()
        .is_some_and(|edition| edition != title.edition_id)
    {
        return Err(TakeRefused::EditionChanged);
    }
    // The fence checked at the commit may have lapsed while this take
    // waited: nothing is written under a lost fence.
    let live = bookclerk_control_plane::upload_fence_live(library, &session)
        .await
        .map_err(|err| fail("could not check the offer's fence", &err))?;
    if !live {
        return Err(TakeRefused::FenceLost);
    }
    // The destinations the upload endpoint writes to, the primary first.
    let owned = crate::node_api::uploads::owner_destinations(state)
        .await
        .map_err(|err| fail("could not open this node's destinations", &err))?;
    let mut items = Vec::with_capacity(owned.len());
    for destination in owned {
        let id = bookclerk_config::DestinationId::new(destination.id.as_str())
            .map_err(|err| fail("a destination id is invalid", &err))?;
        items.push(bookclerk_acquire::AcquireDestination {
            id,
            backend: destination.backend,
            options: destination.options,
            filter: bookclerk_config::DestinationFilter::default(),
        });
    }
    let Some(primary) = items.first().map(|item| item.id.clone()) else {
        return Err(TakeRefused::NoDestination);
    };
    let mut destinations = bookclerk_acquire::AcquireDestinations {
        items,
        primary,
        multi_destination: cfg.output.multi_destination,
        store: bookclerk_acquire::StoreAccess::Open,
    };
    let ids: Vec<String> = destinations
        .items
        .iter()
        .map(|dest| dest.id.as_str().to_string())
        .collect();
    let filters =
        bookclerk_control_plane::destination_filters(library, ids.iter().map(String::as_str))
            .await
            .map_err(|err| fail("could not read the destination filters", &err))?;
    destinations.set_filters(&filters);
    if !offered_pdf {
        for item in &mut destinations.items {
            item.options.download_pdf = false;
        }
    }
    let options = destinations.primary_destination().options.clone();
    let placement = placement_facts(library, &title)
        .await
        .map_err(|err| fail("could not read the title's placement", &err))?;
    // Checked again after the reads above, just before the acquire writes.
    // A fence lost after this check leaves the copy written, as one lost
    // mid-acquire does: the library keeps it and the commit answers lost.
    let live = bookclerk_control_plane::upload_fence_live(library, &session)
        .await
        .map_err(|err| fail("could not check the offer's fence", &err))?;
    if !live {
        return Err(TakeRefused::FenceLost);
    }
    // Who owns the acquire's scratch reservations.
    let owner = match &taking_for {
        TakeFor::Job(job_id) => (*job_id).to_string(),
        TakeFor::Catalog(_) => upload_id.to_string(),
    };
    let cache_dir = cfg.download_cache_dir();
    let staged = session
        .files
        .iter()
        .fold(0u64, |total, file| total.saturating_add(file.size));
    // From here on the files belong to the acquire, which moves them into
    // its work directory.
    bookclerk_acquire::move_scratch(
        library,
        (
            upload_id,
            &crate::node_api::offers::staging_dir(&paths.files_dir, upload_id),
        ),
        (
            &owner,
            &bookclerk_acquire::acquire_work_dir(&cache_dir, &title.holding_id),
        ),
        staged,
    )
    .await
    .map_err(|err| fail("could not move the offer's scratch room", &err))?;
    let req = AcquireRequest {
        asin: title.product_id.clone(),
        holding_id: Some(title.holding_id.clone()),
        source: title.source.clone(),
        account_id: title.account_id.clone(),
        title: title.title.clone(),
        authors: title.authors.clone(),
        narrators: title.narrators.clone(),
        series: title.series.clone(),
        series_index: title.series_index.clone(),
        options,
        files_dir: paths.files_dir.clone(),
        cache_dir: cache_dir.clone(),
        force: false,
        write_destinations: None,
        placement: Some(placement),
        job_id: Some(owner.clone()),
        temp_quota_bytes: Some(cfg.jobs.temp_quota_bytes),
        cancel: None,
        call_number: None,
        parent_call_number: None,
        metadata: crate::covers::acquire_metadata(state).await,
        library_copies: bookclerk_acquire::LibraryCopySource::new(copies),
        destination_keys: bookclerk_acquire::DestinationKeys::default(),
        record_as: match taking_for {
            TakeFor::Job(_) => None,
            TakeFor::Catalog(writer) => Some(writer),
        },
        filling: None,
        slow_down: bookclerk_acquire::StoreSlowDown::default(),
        // The offer was made for the edition the title sells now.
        edition: Some(title.edition_id.clone()),
    };
    let source = NoStoreFetch {
        plugin_key: title.plugin_key.clone(),
    };
    // Boxed: the acquire future is large (see `pipeline.rs`).
    let acquired = tokio::time::timeout(
        deadline,
        Box::pin(acquire_book_indexed(
            library,
            &destinations,
            req,
            None,
            &source,
        )),
    )
    .await;
    // Nothing of an offered copy is resumed: the branch sends it again.
    bookclerk_acquire::clear_acquire_scratch(library, &cache_dir, &title.holding_id, Some(&owner))
        .await;
    let acquired: anyhow::Result<_> = match acquired {
        Ok(acquired) => acquired.map_err(Into::into),
        Err(_) => {
            let message = format!(
                "the acquire of a branch's copy was ended after {} minutes",
                deadline.as_secs() / 60
            );
            // The acquire's own failure record never ran: the title would
            // stay downloading.
            fail_unfinished_take(library, &title, &message).await;
            Err(anyhow::anyhow!(message))
        }
    };
    match acquired {
        Ok(result) => Ok(result),
        Err(err) => {
            // An acquire that failed after it wrote the copy and marked the
            // title acquired took it: the branch must not upload it again.
            // A title that cannot be read back may have been written: that
            // is never answered as not taken, so the branch does not upload
            // over it. A title whose listing sells another edition now was
            // not written: the acquire was of the one it sold before.
            let written = library
                .title_of_holding(holding_id)
                .await
                .map_or(true, |after| {
                    after.is_some_and(|after| {
                        after.edition_id == title.edition_id
                            && after.status == bookclerk_library::AcquireStatus::Acquired
                    })
                });
            if written {
                warn!(holding_id, error = %err, "the acquire failed after it took the offered copy");
                Err(TakeRefused::Failed)
            } else if no_room_now(&err, cfg.jobs.temp_quota_bytes) {
                warn!(holding_id, error = %err, "other work holds the scratch room an offered copy needs; it can be taken later");
                Err(TakeRefused::NoRoom)
            } else {
                Err(fail("the acquire failed", &err))
            }
        }
    }
}

/// True when `err` ended an acquire for scratch room that other work holds
/// now, of a `quota` that would hold what it asked for by itself.
fn no_room_now(err: &anyhow::Error, quota: u64) -> bool {
    err.downcast_ref::<bookclerk_acquire::AcquireError>()
        .and_then(bookclerk_acquire::AcquireError::scratch_denied)
        .is_some_and(|denied| match denied {
            bookclerk_source::ScratchDenied::Full { needed, .. } => *needed <= quota,
            bookclerk_source::ScratchDenied::Unknown(_) => false,
        })
}

/// Records `title` (as the take read it) as failed with `message` after its
/// take was ended from outside, unless the take had already acquired it or
/// its listing sells another edition now. A failure is logged: the title
/// then stays downloading until the next startup reconciles it.
async fn fail_unfinished_take(
    library: &bookclerk_library::LibraryStore,
    title: &bookclerk_library::AcquireTitle,
    message: &str,
) {
    let holding_id = title.holding_id.as_str();
    let recorded = async {
        let settled = library
            .title_of_holding(holding_id)
            .await?
            .is_none_or(|now| {
                now.edition_id != title.edition_id
                    || now.status == bookclerk_library::AcquireStatus::Acquired
            });
        if settled {
            return Ok(());
        }
        library
            .write_title_acquire_status(
                title,
                bookclerk_library::AcquireStatus::Error,
                None,
                Some(message),
            )
            .await
    };
    if let Err(err) = recorded.await {
        warn!(holding_id, error = %err, "could not record an ended take as failed");
    }
}

/// Starts a [`AcquireMode::copies_only`] run of the whole library in the
/// background, unless one is going already.
///
/// The library starts one when a branch begins an acquire job for it
/// (#689): the branch's plan leaves acquired titles out, because the
/// branch would only download them again, so a destination deployed after
/// an edition was acquired gets its copy here, from a destination that
/// stores it, as a local acquire would sync it. Each copy is recorded in
/// `edition_copies`, so a failed one is retried by a later run. The run
/// holds an [`admission_permit`] throughout, as a durable worker holds the
/// [`AppState::job_runtime`] permit for a job.
pub(crate) fn spawn_stored_copies(state: Arc<AppState>) {
    bookclerk_config::task::spawn(async move {
        let files_dir = state.config.read().await.paths().files_dir.clone();
        let Some(_run) = StoredCopiesRun::start(files_dir) else {
            return;
        };
        // Held for the run, as a durable worker holds it for a job, so a
        // database swap waits for the run instead of leaving it writing to
        // the store it replaced. While a swap is under way the run is
        // skipped; the next branch acquire starts another.
        let Ok(_permit) = admission_permit(&state).await else {
            info!(
                "stored copies not synced: a database reload is in progress; a later run retries"
            );
            return;
        };
        let mode = AcquireMode {
            copies_only: true,
            ..AcquireMode::default()
        };
        match run_acquire(&state, None, None, None, mode, None).await {
            Ok(summary) => info!(%summary, "stored copies synced to destinations that lacked them"),
            Err(err) => {
                warn!(error = %err, "could not sync stored copies to destinations that lack them; a later run retries")
            }
        }
    });
}

/// Acquire pending titles synchronously.
///
/// When `ctx` is set, progress is fenced and cancel is checked between titles.
///
/// `plugin_instance_id` pins every fetch to that deployed instance of the
/// book's plugin; otherwise the plugin's default instance is used. `mode`
/// carries the job's `force`, `pdf_only` and `paced` flags.
///
/// Every download that reaches a store is recorded against its account's
/// pace. A paced run checks the pace before each title: a wait of at most
/// [`PACE_SLEEP_IN_PLACE`] is slept in place; a longer one sets the
/// account's titles aside, and once the other titles are done the job is
/// parked until the earliest account may download again
/// ([`bookclerk_library::LibraryStore::defer_job`]). When a store answers
/// `rateLimited`, its account's cool-down is recorded and a paced run sets
/// the account aside the same way; a run a person started stops there.
pub async fn run_acquire(
    state: &AppState,
    title: Option<&str>,
    account: Option<&str>,
    plugin_instance_id: Option<&str>,
    mode: AcquireMode,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let started = std::time::Instant::now();
    let _guard = state.work_lock.lock().await;
    let cfg = state.config.read().await.clone();
    let paths = cfg.paths();
    paths.ensure_dirs()?;
    let library = state.library.read().await.clone();
    // Filters are read before each title (below), not once per run.
    let deployed = bookclerk_plugin_host::build_acquire_destinations(
        &cfg,
        &*state.storage_registry().await,
        &std::collections::BTreeMap::new(),
    )?;
    // Local listing can build an entire inventory even with a page limit
    // of one. For a named job, probe an exact key instead.
    let (mut destinations, unreachable) = if let Some(id) = title {
        let titles = library.acquire_job_titles(account, id).await?;
        let Some(first) = titles.first() else {
            return Ok("nothing to acquire".into());
        };
        deployed.reachable_for_title(&library, first).await?
    } else {
        deployed.reachable().await?
    };
    for (id, error) in &unreachable {
        tracing::warn!(destination = %id, %error, "run_acquire: destination unreachable, left out of this run");
    }
    let partial = !unreachable.is_empty();
    let destination_ids: Vec<String> = destinations
        .items
        .iter()
        .map(|dest| dest.id.as_str().to_string())
        .collect();
    // The primary destination's options carry its naming overrides and
    // prefix, so match, layout, and acquire agree on keys.
    if mode.copies_only {
        copies_only_destinations(
            &mut destinations,
            bookclerk_acquire::StoreAccess::NotThisRun,
        );
    }
    let options = destinations.primary_destination().options.clone();
    let registry = registry_for_job(state).await;

    // A checkpoint is bound to the listing it was written for: a run whose
    // reachable destinations differ from the run that wrote it scans
    // afresh.
    // A named acquire checks recorded and planned keys of its own holdings.
    // Layout repair needs a full inventory and belongs to unrestricted runs.
    let mut index = bookclerk_acquire::prepare_acquire_index(
        &library,
        &destinations,
        title,
        MatchStorageOptions {
            account: account.map(str::to_string),
            clear_missing: !partial,
            fix_layout: cfg.library.fix_storage_layout && !partial,
            download: options.clone(),
            ..Default::default()
        },
        ctx.map(|c| &c.fence),
        ctx.and_then(|c| c.checkpoint.as_ref()),
    )
    .await?;

    let wanted = |t: &AcquireTitle| {
        !mode.copies_only
            && acquire_mode_includes(t, mode, options.download_pdf, cfg.library.download_episodes)
    };
    // An acquired title is visited again while a destination that takes
    // it lacks a stored copy (`edition_copies`); a forced or PDF-only run
    // already decides by itself which acquired titles it visits.
    let lacking = if mode.force || mode.pdf_only {
        None
    } else {
        let filters = bookclerk_control_plane::destination_filters(
            &library,
            destination_ids.iter().map(String::as_str),
        )
        .await?;
        destinations.set_filters(&filters);
        Some(LackingCopies {
            destinations: &destinations,
            download_episodes: cfg.library.download_episodes,
            now: chrono::Utc::now(),
            revisit: if title.is_none() {
                Revisit::Due
            } else {
                Revisit::Pending
            },
        })
    };
    let mut targets =
        acquire_candidates(&library, account, title, wanted, lacking.as_ref()).await?;
    if title.is_none() && !mode.force {
        targets = without_missing_copies(&library, targets).await?;
    }
    if mode.paced {
        // Audio not yet downloaded goes first, then companion PDFs of
        // acquired titles, then titles that failed before (the sort is
        // stable, so each group keeps its order): a title that keeps failing
        // or has no PDF spends the account's budget only once the audio
        // backlog has had its turn.
        targets.sort_by_key(|t| paced_rank(t.status));
    }
    // A pinned instance serves its own plugin's books only; the rest are
    // skipped, not failed.
    let (targets, foreign): (Vec<_>, Vec<_>) = targets.into_iter().partition(|t| {
        plugin_instance_id.is_none_or(|pin| registry.route(&t.plugin_key, Some(pin)).is_some())
    });
    if !foreign.is_empty() {
        info!(
            plugin_instance_id = plugin_instance_id.unwrap_or(""),
            skipped = foreign.len(),
            "run_acquire: titles owned by other plugins are skipped for a pinned instance"
        );
    }

    if targets.is_empty() {
        info!(
            title = title.unwrap_or("*"),
            account = account.unwrap_or("*"),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "run_acquire finished: nothing to acquire"
        );
        if let Some(scan_id) = index.scan_id() {
            let _ = library.storage_scan_delete(scan_id).await;
        }
        return Ok("nothing to acquire".into());
    }

    let mut ok = 0u32;
    let mut matched = 0u32;
    let mut failed = 0u32;
    let bad_book = cfg.output.bad_book_action;
    let total = targets.len();
    // Deployed metadata providers fill the plain-audio overlay.
    let metadata = crate::covers::acquire_metadata(state).await;
    // A library this install joined, or holds a card for, may already
    // hold a title's copy.
    let library_copies = crate::clerk_link::copies::acquire_copies(&library);
    // Accounts whose downloads must wait, keyed by (plugin key, account),
    // with when each may download again, why, and the declared pace (to
    // look again after parking).
    let mut held: std::collections::BTreeMap<
        (String, String),
        (DateTime<Utc>, WaitReason, AcquirePace),
    > = std::collections::BTreeMap::new();
    // Downloads whose ledger row could not be written yet, by account, with
    // each one's identity and start; written again (same identity, so a
    // write that did commit adds no second row) before that account's next
    // title.
    let mut unrecorded: std::collections::BTreeMap<(String, String), Vec<UnrecordedDownload>> =
        std::collections::BTreeMap::new();
    // One signal per account: a person's run goes through a cool-down that
    // was there before it, but ends once the store asks it to slow down.
    let mut slow_downs: std::collections::BTreeMap<
        (String, String),
        bookclerk_acquire::StoreSlowDown,
    > = std::collections::BTreeMap::new();
    let job_id = ctx.map(|c| c.fence.job_id.clone());
    let mut set_aside = 0u32;
    let starter = if mode.paced {
        DownloadStarter::Host
    } else {
        DownloadStarter::Person
    };
    // The run's own destination settings, which a title whose store ended
    // its access sets aside while it is copied.
    let run_destinations = DestinationSettings::of(&destinations);
    for (idx, book) in targets.into_iter().enumerate() {
        let account_key = (book.plugin_key.clone(), book.account_id.clone());
        if held.contains_key(&account_key) {
            set_aside += 1;
            continue;
        }
        if let Some(ctx) = ctx {
            if ctx.is_cancelled()
                || library
                    .job_cancel_requested(&ctx.fence.job_id)
                    .await
                    .unwrap_or(false)
            {
                anyhow::bail!("cancelled after {idx}/{total} titles");
            }
            let progress = format!("{}/{} acquiring {}", idx + 1, total, book.title);
            if !library
                .set_job_progress(&ctx.fence, &progress)
                .await
                .unwrap_or(false)
            {
                ctx.request_cancel();
                anyhow::bail!("cancelled after {idx}/{total} titles (lease fence lost)");
            }
        }
        // A title whose store ended the account's access, or that a branch
        // shares and no account holds, is visited only to give a stored copy
        // to a destination that lacks one: the store is never asked,
        // whatever `output.multi_destination` says.
        let stored_only = mode.copies_only || !book.downloadable() || book.held_by_branch();
        let content_source: Arc<dyn bookclerk_source::ContentSource> = if stored_only {
            Arc::new(NoStoreFetch {
                plugin_key: book.plugin_key.clone(),
            })
        } else {
            registry
                .require_routed(&book.plugin_key, plugin_instance_id)
                .map_err(|err| anyhow::anyhow!("{err} (title {})", book.asin_or_isbn()))?
        };
        let declared_pace = content_source.acquire_pace();
        // A download this run made on the account but could not record yet
        // is written first; a paced run does not download on the account
        // again while the ledger is short.
        if let Some(starts) = unrecorded.get_mut(&account_key) {
            let mut still = Vec::new();
            for (download_id, started_at) in starts.drain(..) {
                if !record_download(
                    &library,
                    &account_key,
                    &download_id,
                    started_at,
                    job_id.as_deref(),
                    starter,
                )
                .await
                {
                    still.push((download_id, started_at));
                }
            }
            *starts = still;
            if !starts.is_empty() && mode.paced {
                held.insert(
                    account_key,
                    (
                        Utc::now()
                            + chrono::Duration::from_std(PACE_SLEEP_IN_PLACE)
                                .unwrap_or_else(|_| chrono::Duration::seconds(120)),
                        WaitReason::Gap,
                        declared_pace,
                    ),
                );
                set_aside += 1;
                continue;
            }
        }
        if mode.paced {
            match wait_for_pace(
                &library,
                &book.plugin_key,
                &book.account_id,
                &declared_pace,
                ctx,
            )
            .await?
            {
                PaceGate::Go => {}
                PaceGate::Hold { until, reason } => {
                    info!(
                        plugin_key = %book.plugin_key,
                        account = %book.account_id,
                        %until,
                        reason = reason.phrase(),
                        "run_acquire: account must wait; its titles are set aside"
                    );
                    held.insert(account_key, (until, reason, declared_pace));
                    set_aside += 1;
                    continue;
                }
            }
        }
        // Each title is written only to the destinations whose filter takes
        // it (`AcquireRequest::placement`). Filters are read now, so an edit
        // made during a long run applies to the titles that start after it,
        // and the set stays fixed through this title's retries. A stored
        // filter that cannot be read fails the job rather than writing where
        // it said not to.
        let filters = bookclerk_control_plane::destination_filters(
            &library,
            destination_ids.iter().map(String::as_str),
        )
        .await?;
        destinations.set_filters(&filters);
        // A title whose store ended its access only gets a stored copy to a
        // destination that lacks one, whatever `output.multi_destination`
        // says, as in a copies-only run.
        if stored_only {
            let store = if book.downloadable() {
                bookclerk_acquire::StoreAccess::NotThisRun
            } else {
                bookclerk_acquire::StoreAccess::Ended
            };
            copies_only_destinations(&mut destinations, store);
        } else {
            run_destinations.restore(&mut destinations);
        }
        let req = AcquireRequest {
            asin: book.product_id.clone(),
            holding_id: Some(book.holding_id.clone()),
            source: book.source.clone(),
            account_id: book.account_id.clone(),
            title: book.title.clone(),
            authors: book.authors.clone(),
            narrators: book.narrators.clone(),
            series: book.series.clone(),
            series_index: book.series_index.clone(),
            options: options.clone(),
            files_dir: paths.files_dir.clone(),
            cache_dir: cfg.download_cache_dir(),
            force: mode.force,
            write_destinations: None,
            placement: Some(placement_facts(&library, &book).await?),
            job_id: ctx.map(|c| c.fence.job_id.clone()),
            temp_quota_bytes: Some(cfg.jobs.temp_quota_bytes),
            cancel: ctx.map(|c| Arc::clone(&c.cancel)),
            call_number: None,
            parent_call_number: None,
            metadata: metadata.clone(),
            library_copies: library_copies.clone(),
            destination_keys: bookclerk_acquire::DestinationKeys::default(),
            // Another copy of a branch's delivery stays known as that.
            record_as: if book.held_by_branch() {
                library.delivery_writer(&book.edition_id).await?
            } else {
                None
            },
            filling: None,
            slow_down: slow_downs.entry(account_key.clone()).or_default().clone(),
            // The one the title sells when its turn comes: the list was read
            // before the run's first download.
            edition: None,
        };
        let mut attempts = 0u32;
        loop {
            attempts += 1;
            let started_at = Utc::now();
            // A title that was kept can still have paused the account: the
            // store sent its audio and refused its companion PDF. A paced
            // run waits for that as for any cool-down; this one ends.
            if !mode.paced && !stored_only && req.slow_down.is_raised() {
                let until = library
                    .account_pace_state(&book.plugin_key, &book.account_id, started_at)
                    .await?
                    .cooldown_until
                    .unwrap_or(started_at);
                // The run ends here, so this is the ledger's last chance too.
                record_pending(&library, &unrecorded, job_id.as_deref(), starter).await;
                return Err(slowed_down(&book, until, ok, matched, failed).into());
            }
            let result = if mode.pdf_only {
                bookclerk_acquire::acquire_pdf_only(
                    &library,
                    &destinations,
                    &req,
                    content_source.as_ref(),
                )
                .await
            } else {
                acquire_book_indexed(
                    &library,
                    &destinations,
                    req.clone(),
                    Some(&mut index),
                    content_source.as_ref(),
                )
                .await
            };
            // Each attempt that asked the store is one download, at the
            // time it started, so a retry moves the gap on. A row that
            // cannot be written stays pending (`unrecorded`) under its one
            // identity.
            // A copies-only run never reaches a store, though a copy it
            // could not make counts as a failed fetch.
            let downloads = if stored_only {
                0
            } else {
                store_downloads(&result)
            };
            for _ in 0..downloads {
                let download_id = DownloadId::new();
                if !record_download(
                    &library,
                    &account_key,
                    &download_id,
                    started_at,
                    job_id.as_deref(),
                    starter,
                )
                .await
                {
                    unrecorded
                        .entry(account_key.clone())
                        .or_default()
                        .push((download_id, started_at));
                }
            }
            if let Err(bookclerk_acquire::AcquireError::Source(
                bookclerk_source::SourceError::RateLimited(retry_after),
            )) = &result
            {
                let until = bookclerk_library::pacing::cooldown_end(
                    &declared_pace,
                    *retry_after,
                    Utc::now(),
                );
                library
                    .extend_account_cooldown(&book.plugin_key, &book.account_id, until)
                    .await?;
                warn!(
                    asin = %book.asin_or_isbn(),
                    account = %book.account_id,
                    %until,
                    "the store asked to slow down; downloads on this account pause"
                );
                if !mode.paced {
                    // Final: a retry of this unpaced job would ask the
                    // store again through the cool-down; only a new request
                    // from a person may.
                    // The run ends here, so this is the ledger's last chance too.
                    record_pending(&library, &unrecorded, job_id.as_deref(), starter).await;
                    return Err(slowed_down(&book, until, ok, matched, failed).into());
                }
                held.insert(
                    account_key.clone(),
                    (until, WaitReason::Cooldown, declared_pace),
                );
                set_aside += 1;
                break;
            }
            if result.is_ok() && !mode.pdf_only {
                if let Some(facts) = req.placement.as_ref() {
                    record_unreachable_copies(&library, &book, facts, &unreachable).await?;
                }
            }
            match result {
                Ok(result) if result.matched_existing => {
                    info!(asin = %result.asin, key = %result.storage_key, "matched existing");
                    notify_integrations(state).await;
                    matched += 1;
                    break;
                }
                Ok(result) => {
                    info!(
                        asin = %result.asin,
                        key = %result.storage_key,
                        from_library = result.from_library,
                        "acquired"
                    );
                    notify_integrations(state).await;
                    ok += 1;
                    break;
                }
                Err(err) => {
                    // No destination takes the book: a retry would find
                    // the same filters.
                    let placed =
                        !matches!(err, bookclerk_acquire::AcquireError::NoDestinationAccepts);
                    if placed && bad_book == BadBookAction::Retry && attempts < 2 {
                        // The retry asks the store again, so a paced run
                        // waits for the account's pace first, as it did
                        // before the first attempt. A wait longer than a
                        // sleep sets the title aside for the parked job.
                        if mode.paced {
                            let gate =
                                if unrecorded.get(&account_key).is_some_and(|s| !s.is_empty()) {
                                    PaceGate::Hold {
                                        until: Utc::now()
                                            + chrono::Duration::from_std(PACE_SLEEP_IN_PLACE)
                                                .unwrap_or_else(|_| chrono::Duration::seconds(120)),
                                        reason: WaitReason::Gap,
                                    }
                                } else {
                                    wait_for_pace(
                                        &library,
                                        &book.plugin_key,
                                        &book.account_id,
                                        &declared_pace,
                                        ctx,
                                    )
                                    .await?
                                };
                            if let PaceGate::Hold { until, reason } = gate {
                                info!(
                                    asin = %book.asin_or_isbn(),
                                    account = %book.account_id,
                                    %until,
                                    reason = reason.phrase(),
                                    error = %err,
                                    "acquire failed; the retry waits for the account's pace"
                                );
                                held.insert(account_key.clone(), (until, reason, declared_pace));
                                set_aside += 1;
                                break;
                            }
                        }
                        warn!(asin = %book.asin_or_isbn(), error = %err, "acquire failed; retrying");
                        continue;
                    }
                    warn!(asin = %book.asin_or_isbn(), error = %err, "acquire failed");
                    failed += 1;
                    if matches!(bad_book, BadBookAction::Ask | BadBookAction::Abort) {
                        anyhow::bail!("acquire aborted on {}: {err}", book.asin_or_isbn());
                    }
                    break;
                }
            }
        }
    }
    let detail = format!("acquired={ok} matched={matched} failed={failed}");
    // Last chance for ledger rows that could not be written during the run:
    // a download the ledger does not know would let the next run exceed
    // the budget, so the run fails rather than end quietly short.
    let lost = record_pending(&library, &unrecorded, job_id.as_deref(), starter).await;
    if lost > 0 {
        anyhow::bail!("could not record {lost} download(s) against their account's pace; {detail}");
    }
    if let Some((until, reason, _)) = held.values().min_by_key(|(until, _, _)| *until).copied() {
        if let Some(scan_id) = index.scan_id() {
            let _ = library.storage_scan_delete(scan_id).await;
        }
        let progress = format!(
            "{detail}; {set_aside} title(s) waiting for {} until {}",
            reason.phrase(),
            until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        );
        info!(
            acquired = ok,
            matched,
            failed,
            set_aside,
            %until,
            "run_acquire: parked until an account may download again"
        );
        let Some(ctx) = ctx else {
            return Ok(progress);
        };
        if !library.defer_job(&ctx.fence, until, &progress).await? {
            anyhow::bail!("could not park the acquire (lease fence lost)");
        }
        // A pace change or a cleared pause that landed during the run found
        // this job running, so its wake skipped it. Look again now that the
        // job is pending: a change written before this read is seen here,
        // and one written after it wakes the pending job itself.
        for ((plugin_key, account_id), (_, _, declared)) in &held {
            if let Some(sooner) =
                pace_allows_before(&library, plugin_key, account_id, declared, until).await
            {
                info!(account = %account_id, %sooner, "the account's pace changed during the run; waking the parked acquire");
                if let Err(err) = library.wake_paced_acquires(account_id).await {
                    warn!(account = %account_id, error = %err, "could not wake the parked acquire");
                }
            }
        }
        return Ok(format!("{JOB_SUSPENDED_DETAIL_PREFIX}{until} ({progress})"));
    }
    info!(
        title = title.unwrap_or("*"),
        account = account.unwrap_or("*"),
        acquired = ok,
        matched,
        failed,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "run_acquire finished"
    );
    if failed > 0 && bad_book == BadBookAction::Retry {
        anyhow::bail!("{detail}");
    }
    if let Some(scan_id) = index.scan_id() {
        let _ = library.storage_scan_delete(scan_id).await;
    }
    Ok(detail)
}

/// Adds `copy` to the stored edition of each title `title` names (an
/// administrator's convert, queued as an acquire job carrying
/// [`bookclerk_library::JobPayload::convert`]).
///
/// The copy is made from the copy the library already stores
/// ([`bookclerk_acquire::convert_copy`]), so no store is asked and nothing
/// is paced. Only titles that acquired their edition are converted: one
/// per edition. `force` makes the copy again when the edition has it.
///
/// # Errors
///
/// Returns an error when the title names nothing stored, the destinations
/// cannot be built or listed, a read fails, or every title fails.
pub async fn run_convert(
    state: &AppState,
    title: Option<&str>,
    account: Option<&str>,
    copy: &bookclerk_config::OutputCopy,
    force: bool,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let Some(title) = title else {
        return Err(JobFailedForGood("a convert names the title to convert".into()).into());
    };
    let _guard = state.work_lock.lock().await;
    let cfg = state.config.read().await.clone();
    let paths = cfg.paths();
    paths.ensure_dirs()?;
    let library = state.library.read().await.clone();
    let deployed = bookclerk_plugin_host::build_acquire_destinations(
        &cfg,
        &*state.storage_registry().await,
        &std::collections::BTreeMap::new(),
    )?;
    let (mut destinations, unreachable) = deployed.reachable().await?;
    for (id, error) in &unreachable {
        warn!(destination = %id, %error, "run_convert: destination unreachable, left out of this run");
    }
    let destination_ids: Vec<String> = destinations
        .items
        .iter()
        .map(|dest| dest.id.as_str().to_string())
        .collect();
    let filters = bookclerk_control_plane::destination_filters(
        &library,
        destination_ids.iter().map(String::as_str),
    )
    .await?;
    destinations.set_filters(&filters);
    convert_titles(state, &destinations, title, account, copy, force, ctx).await
}

/// The request that makes another copy of the stored title `book`: for its
/// own holding, from this library's stored files only.
///
/// # Errors
///
/// Returns the error of reading what the destination filters look at.
async fn stored_title_request(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    destinations: &bookclerk_acquire::AcquireDestinations,
    book: &AcquireTitle,
    ctx: Option<&JobExecCtx>,
) -> bookclerk_library::Result<AcquireRequest> {
    let cfg = state.config.read().await.clone();
    Ok(AcquireRequest {
        asin: book.product_id.clone(),
        holding_id: Some(book.holding_id.clone()),
        source: book.source.clone(),
        account_id: book.account_id.clone(),
        title: book.title.clone(),
        authors: book.authors.clone(),
        narrators: book.narrators.clone(),
        series: book.series.clone(),
        series_index: book.series_index.clone(),
        options: destinations.primary_destination().options.clone(),
        files_dir: cfg.paths().files_dir.clone(),
        cache_dir: cfg.download_cache_dir(),
        force: false,
        write_destinations: None,
        placement: Some(placement_facts(library, book).await?),
        job_id: ctx.map(|c| c.fence.job_id.clone()),
        temp_quota_bytes: Some(cfg.jobs.temp_quota_bytes),
        cancel: ctx.map(|c| Arc::clone(&c.cancel)),
        call_number: None,
        parent_call_number: None,
        metadata: crate::covers::acquire_metadata(state).await,
        library_copies: bookclerk_acquire::LibraryCopySource::default(),
        destination_keys: bookclerk_acquire::DestinationKeys::default(),
        record_as: None,
        filling: None,
        slow_down: bookclerk_acquire::StoreSlowDown::default(),
        edition: None,
    })
}

/// Adds `copy` to each stored edition `title` names, through
/// `destinations` ([`run_convert`] without building them).
///
/// # Returns
///
/// How many copies were made, matched and failed.
///
/// # Errors
///
/// Returns an error when the title names nothing stored, a read fails, the
/// job's lease fence is lost, or every title fails.
async fn convert_titles(
    state: &AppState,
    destinations: &bookclerk_acquire::AcquireDestinations,
    title: &str,
    account: Option<&str>,
    copy: &bookclerk_config::OutputCopy,
    force: bool,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library.read().await.clone();
    let targets = acquire_candidates(
        &library,
        account,
        Some(title),
        |t| t.status == AcquireStatus::Acquired && t.acquired_here(),
        None,
    )
    .await?;
    if targets.is_empty() {
        return Err(
            JobFailedForGood(format!("nothing to convert: {title} names no stored book")).into(),
        );
    }
    let mut converted = 0u32;
    let mut matched = 0u32;
    let mut errors = Vec::new();
    for book in targets {
        if let Some(ctx) = ctx {
            let progress = format!("converting {} to {copy}", book.title);
            if !library
                .set_job_progress(&ctx.fence, &progress)
                .await
                .unwrap_or(false)
            {
                ctx.request_cancel();
                anyhow::bail!("convert cancelled (lease fence lost)");
            }
        }
        let req = AcquireRequest {
            force,
            ..stored_title_request(state, &library, destinations, &book, ctx).await?
        };
        match bookclerk_acquire::convert_copy(&library, destinations, req, copy).await {
            Ok(result) if result.matched_existing => {
                info!(asin = %book.asin_or_isbn(), %copy, key = %result.storage_key, "the copy exists already");
                matched += 1;
            }
            Ok(result) => {
                info!(asin = %book.asin_or_isbn(), %copy, key = %result.storage_key, "converted");
                converted += 1;
            }
            Err(err) => {
                warn!(asin = %book.asin_or_isbn(), %copy, error = %err, "convert failed");
                errors.push(format!("{}: {err}", book.asin_or_isbn()));
            }
        }
    }
    if converted > 0 {
        notify_integrations(state).await;
    }
    let detail = format!(
        "converted={converted} matched={matched} failed={}",
        errors.len()
    );
    if !errors.is_empty() && converted == 0 && matched == 0 {
        return Err(JobFailedForGood(format!("{detail}: {}", errors.join("; "))).into());
    }
    Ok(detail)
}

/// A store download whose ledger row is not written yet: its identity,
/// kept for every later try, and when it started.
type UnrecordedDownload = (DownloadId, DateTime<Utc>);

/// Writes the downloads a run could not record when they happened, before
/// the run ends.
///
/// # Returns
///
/// How many are still not written; each failure is logged.
async fn record_pending(
    library: &bookclerk_library::LibraryStore,
    pending: &std::collections::BTreeMap<(String, String), Vec<UnrecordedDownload>>,
    job_id: Option<&str>,
    starter: DownloadStarter,
) -> usize {
    let mut lost = 0usize;
    for (key, starts) in pending {
        for (download_id, started_at) in starts {
            if !record_download(library, key, download_id, *started_at, job_id, starter).await {
                lost += 1;
            }
        }
    }
    lost
}

/// Writes one download to the account's ledger, trying three times.
///
/// Every try passes the download's one `download_id`, so a try whose write
/// committed but whose answer was lost adds no second row.
///
/// # Returns
///
/// `true` once the row is written; `false` when every try failed (each
/// failure is logged), so the caller keeps the download to write later.
async fn record_download(
    library: &bookclerk_library::LibraryStore,
    (plugin_key, account_id): &(String, String),
    download_id: &DownloadId,
    started_at: DateTime<Utc>,
    job_id: Option<&str>,
    starter: DownloadStarter,
) -> bool {
    for attempt in 1..=3u32 {
        match library
            .record_account_download(
                download_id,
                plugin_key,
                account_id,
                started_at,
                job_id,
                starter,
            )
            .await
        {
            Ok(()) => return true,
            Err(err) => {
                warn!(account = %account_id, attempt, error = %err, "could not record a download against the account's pace");
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_millis(200 * u64::from(attempt))).await;
                }
            }
        }
    }
    false
}

/// When an account's pace, read now, lets it download before `parked_until`.
///
/// # Returns
///
/// The earlier time (now, when it may download at once), or `None` when
/// the pace still holds it until `parked_until` or later, or the state
/// cannot be read (logged).
async fn pace_allows_before(
    library: &bookclerk_library::LibraryStore,
    plugin_key: &str,
    account_id: &str,
    declared: &AcquirePace,
    parked_until: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let now = Utc::now();
    let state = match library
        .account_pace_state(plugin_key, account_id, now)
        .await
    {
        Ok(state) => state,
        Err(err) => {
            warn!(account = %account_id, error = %err, "could not read the account's pace after parking");
            return None;
        }
    };
    let pace = declared.with_override(&state.override_);
    let ready = match decide(&pace, &state.window, state.cooldown_until, now) {
        PaceVerdict::Go => now,
        PaceVerdict::Wait { until, .. } => until,
    };
    (ready + chrono::Duration::seconds(1) < parked_until).then_some(ready)
}

/// Longest pace wait a run sleeps through in place; a longer one parks the
/// job instead, so a short gap between downloads does not cost a new
/// storage scan.
pub const PACE_SLEEP_IN_PLACE: Duration = Duration::from_secs(120);

/// What [`wait_for_pace`] decided for one title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaceGate {
    /// Download now (any short wait has been slept).
    Go,
    /// The account must wait longer than [`PACE_SLEEP_IN_PLACE`].
    Hold {
        /// When the account may download again.
        until: DateTime<Utc>,
        /// What it waits for.
        reason: WaitReason,
    },
}

/// Checks an account's pace before a paced download, sleeping through a
/// short wait.
///
/// The job holds the account's cluster semaphore while it runs, so no
/// other node downloads on the account between this check and the fetch.
///
/// # Errors
///
/// Returns an error when the pace state cannot be read, or when the job is
/// cancelled during a sleep.
async fn wait_for_pace(
    library: &bookclerk_library::LibraryStore,
    plugin_key: &str,
    account_id: &str,
    declared: &AcquirePace,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<PaceGate> {
    loop {
        let now = Utc::now();
        let state = library
            .account_pace_state(plugin_key, account_id, now)
            .await?;
        let pace = declared.with_override(&state.override_);
        match decide(&pace, &state.window, state.cooldown_until, now) {
            PaceVerdict::Go => return Ok(PaceGate::Go),
            PaceVerdict::Wait { until, reason } => {
                let wait = (until - now).to_std().unwrap_or(Duration::ZERO);
                if wait > PACE_SLEEP_IN_PLACE {
                    return Ok(PaceGate::Hold { until, reason });
                }
                // Sleep in one-second steps so a cancel is seen promptly.
                let deadline = tokio::time::Instant::now() + wait;
                while tokio::time::Instant::now() < deadline {
                    if job_cancelled(ctx, library).await {
                        anyhow::bail!("cancelled while waiting for {}", reason.phrase());
                    }
                    let step = deadline
                        .saturating_duration_since(tokio::time::Instant::now())
                        .min(Duration::from_secs(1));
                    tokio::time::sleep(step).await;
                }
            }
        }
    }
}

/// The final failure of an unpaced run whose store asked it to slow down.
fn slowed_down(
    book: &AcquireTitle,
    until: DateTime<Utc>,
    ok: u32,
    matched: u32,
    failed: u32,
) -> JobFailedForGood {
    JobFailedForGood(format!(
        "{} asked to slow down downloads on account {} until {until}; \
         acquired={ok} matched={matched} failed={failed}",
        book.source, book.account_id
    ))
}

/// How many store downloads an acquire attempt's outcome stands for, each
/// counting against the account's pace.
///
/// A success counts each store download it ran
/// ([`bookclerk_acquire::AcquireResult::store_fetches`]), even one a better
/// copy from a joined library replaced; a copy matched in storage or taken
/// from a joined library instead never reached the store. A title no
/// destination takes, or a run no destination answers for, is refused
/// before any fetch, and a `rateLimited`
/// answer means the store refused it. Any other failure counts once: a
/// source error is the store's own answer, and a storage, media or database
/// failure can come after the store download finished (the pipeline
/// fetches before it converts and stores). Counting a local failure that
/// happened before the fetch only makes the pace stricter, and each attempt
/// that asked the store counts.
fn store_downloads(
    result: &Result<bookclerk_acquire::AcquireResult, bookclerk_acquire::AcquireError>,
) -> u32 {
    use bookclerk_acquire::AcquireError;
    match result {
        Ok(result) => result.store_fetches,
        Err(AcquireError::Source(bookclerk_source::SourceError::RateLimited(_))) => 0,
        Err(AcquireError::NoDestinationAccepts | AcquireError::NoDestinationReachable { .. }) => 0,
        Err(
            AcquireError::Source(_)
            | AcquireError::Storage(_)
            | AcquireError::Media(_)
            | AcquireError::Library(_)
            | AcquireError::Io(_)
            | AcquireError::Other(_),
        ) => 1,
    }
}

/// Run a remote integration library scan synchronously.
///
/// The remote `scan_library` RPC is not interruptible. Cancel is checked
/// before the call; a repeat scan is idempotent (remote upsert / rescan).
pub async fn run_integration_scan(
    state: &AppState,
    integration_id: &str,
    force: bool,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let started = std::time::Instant::now();
    let library = state.library.read().await.clone();
    if job_cancelled(ctx, &library).await {
        anyhow::bail!("cancelled");
    }
    let integrations = state.integrations.read().await.clone();
    let Some(integration) = integrations.get(integration_id) else {
        anyhow::bail!("integration `{integration_id}` not found");
    };
    if !integration.supports_library_scan() {
        anyhow::bail!("integration `{integration_id}` does not support library scan");
    }
    integration.scan_library(force).await?;
    info!(
        integration = integration_id,
        force,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "run_integration_scan finished"
    );
    Ok(format!("scanned integration {integration_id}"))
}

/// Sync listening progress from capable integrations.
///
/// Cancel is checked between providers. An in-flight provider RPC finishes.
pub async fn run_listen_sync(state: &AppState, ctx: Option<&JobExecCtx>) -> anyhow::Result<String> {
    let started = std::time::Instant::now();
    let library = state.library.read().await.clone();
    let integrations = state.integrations.read().await.clone();
    let mut summary = bookclerk_integrations::SyncListeningSummary::default();
    for integration in integrations.listening_sync_providers() {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("cancelled");
        }
        match integration.sync_listening_progress(&library).await {
            Ok(n) => {
                summary.upserted += n;
                summary
                    .by_provider
                    .push(bookclerk_integrations::SyncListeningProviderResult {
                        id: integration.id().to_string(),
                        upserted: n,
                        error: None,
                    });
            }
            Err(err) => {
                warn!(id = %integration.id(), %err, "listening sync provider failed");
                summary
                    .by_provider
                    .push(bookclerk_integrations::SyncListeningProviderResult {
                        id: integration.id().to_string(),
                        upserted: 0,
                        error: Some(err.to_string()),
                    });
            }
        }
    }
    if summary.by_provider.is_empty() {
        info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "listen_sync skipped (no capable integrations)"
        );
        return Ok("no capable integrations".into());
    }
    for p in &summary.by_provider {
        if let Some(err) = &p.error {
            warn!(id = %p.id, %err, "listening sync provider failed");
        }
    }
    let detail = format!(
        "upserted={} providers={}",
        summary.upserted,
        summary.by_provider.len()
    );
    info!(
        upserted = summary.upserted,
        providers = summary.by_provider.len(),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "listen_sync finished"
    );
    if summary.by_provider.iter().any(|p| p.error.is_some()) {
        anyhow::bail!("{detail}");
    }
    Ok(detail)
}

/// Whether an acquire run in `mode` visits `title`: never one whose store
/// ended the holder's access.
///
/// A PDF-only run visits titles whose edition's companion PDF is not
/// acquired (every title when forced). A forced run visits every
/// downloadable title, episodes only when `download_episodes` is on.
/// Otherwise [`acquire_job_includes_title`] decides.
fn acquire_mode_includes(
    title: &AcquireTitle,
    mode: AcquireMode,
    download_pdf: bool,
    download_episodes: bool,
) -> bool {
    // A holding whose store ended the account's access is never downloaded,
    // even when forced; an acquired copy of it may still be given to a
    // destination that lacks one (the run's `lacking` revisit). So is one
    // only a branch holds.
    if !title.downloadable() || title.held_by_branch() {
        false
    } else if mode.pdf_only {
        mode.force || title.pdf_status != AcquireStatus::Acquired
    } else if mode.force {
        downloadable_kind(title.content_kind, download_episodes)
    } else {
        acquire_job_includes_title(title, download_pdf, download_episodes)
    }
}

/// `targets` without the titles not acquired because their files went
/// missing (`output.missing_files = mark_missing`): a run over many titles
/// leaves those for a member or operator to ask for by name, or for a
/// forced run. An acquired title, and one whose edition has no missing
/// copy, is kept.
///
/// # Errors
///
/// Returns the copy read error.
async fn without_missing_copies(
    library: &bookclerk_library::LibraryStore,
    targets: Vec<AcquireTitle>,
) -> bookclerk_library::Result<Vec<AcquireTitle>> {
    let mut editions: Vec<String> = targets
        .iter()
        .filter(|t| t.status != AcquireStatus::Acquired)
        .map(|t| t.edition_id.clone())
        .collect();
    editions.sort();
    editions.dedup();
    let mut missing = std::collections::BTreeSet::new();
    // The store reads as many editions per statement as the database admits.
    for copy in library.copies_of_editions(&editions).await? {
        if copy.state == bookclerk_library::CopyState::Missing {
            missing.insert(copy.edition_id);
        }
    }
    if missing.is_empty() {
        return Ok(targets);
    }
    Ok(targets
        .into_iter()
        .filter(|t| t.status == AcquireStatus::Acquired || !missing.contains(&t.edition_id))
        .collect())
}

/// The titles [`run_acquire`] considers: those held on `account` (every
/// account when `None`) that `title` names (every title when `None`) and
/// that pass `wanted`, in title order.
///
/// One title is a lookup by its ids
/// ([`bookclerk_library::LibraryStore::acquire_job_titles`]); otherwise
/// the holdings are read in keyset pages
/// ([`bookclerk_library::LibraryStore::acquire_titles_page`]) and only the
/// titles `wanted` keeps are held, so no read loads the whole library at
/// once.
///
/// # Errors
///
/// Returns the library read error.
async fn acquire_candidates(
    library: &bookclerk_library::LibraryStore,
    account: Option<&str>,
    title: Option<&str>,
    wanted: impl Fn(&AcquireTitle) -> bool,
    lacking: Option<&LackingCopies<'_>>,
) -> bookclerk_library::Result<Vec<AcquireTitle>> {
    let mut targets = Vec::new();
    if let Some(title) = title {
        let titles = library.acquire_job_titles(account, title).await?;
        targets = select_candidates(library, titles, &wanted, lacking).await?;
    } else {
        let mut after = None;
        loop {
            let page = library
                .acquire_titles_page(account, after.as_deref(), 64)
                .await?;
            targets.extend(select_candidates(library, page.titles, &wanted, lacking).await?);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
    }
    targets.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(targets)
}

/// What candidate selection needs to find acquired titles a destination
/// still lacks.
pub(crate) struct LackingCopies<'a> {
    /// Every destination deployed here, with its filter read for this run.
    pub(crate) destinations: &'a bookclerk_acquire::AcquireDestinations,
    /// Whether episodes are downloaded at all.
    pub(crate) download_episodes: bool,
    /// The time due retries are judged against.
    pub(crate) now: chrono::DateTime<chrono::Utc>,
    /// Which copies that are not stored bring a visit.
    pub(crate) revisit: Revisit,
}

impl LackingCopies<'_> {
    /// Whether a fill passes over `copy` on `dest`: it would make it again,
    /// but the library no longer makes that copy for the destination, so no
    /// run can. An acquire visits such a pending copy, and forgets it.
    fn is_obsolete(
        &self,
        dest: &bookclerk_acquire::AcquireDestination,
        copy: &bookclerk_library::EditionCopy,
    ) -> bool {
        match self.revisit {
            Revisit::Due | Revisit::Pending => false,
            Revisit::Fill(filling) => {
                filling.remakes(copy.state) && !self.destinations.receives(dest, copy.label.copy())
            }
        }
    }
}

/// Which of an edition's copies that are not stored a run writes, beside
/// the ones on a destination with no copy at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Revisit {
    /// A pending copy whose retry delay has passed.
    Due,
    /// Every pending copy, without waiting: the run names its title (a
    /// queued retry, or an operator's acquire of one title).
    Pending,
    /// Every copy a fill makes again.
    Fill(bookclerk_acquire::Filling),
}

impl Revisit {
    /// Whether `copy` brings a visit at `now`.
    fn wants(self, copy: &bookclerk_library::EditionCopy, now: DateTime<Utc>) -> bool {
        match self {
            Self::Due => copy.wants_attempt(now),
            Self::Pending => copy.state == bookclerk_library::CopyState::Pending,
            Self::Fill(filling) => filling.remakes(copy.state),
        }
    }
}

/// The titles of one page an acquire run visits: those `wanted` keeps, and,
/// with `lacking`, acquired titles a
/// destination whose filter takes them has no stored copy of
/// ([`titles_lacking_copies`]). Page order is kept.
///
/// # Errors
///
/// Returns the read error for copies or placement facts.
async fn select_candidates(
    library: &bookclerk_library::LibraryStore,
    titles: Vec<AcquireTitle>,
    wanted: &impl Fn(&AcquireTitle) -> bool,
    lacking: Option<&LackingCopies<'_>>,
) -> bookclerk_library::Result<Vec<AcquireTitle>> {
    let revisit = match lacking {
        Some(lacking) => {
            let acquired: Vec<&AcquireTitle> = titles
                .iter()
                .filter(|t| {
                    !wanted(t)
                        && t.status == AcquireStatus::Acquired
                        && downloadable_kind(t.content_kind, lacking.download_episodes)
                })
                .collect();
            titles_lacking_copies(library, &acquired, lacking).await?
        }
        None => std::collections::BTreeSet::new(),
    };
    Ok(titles
        .into_iter()
        .filter(|t| wanted(t) || revisit.contains(&t.holding_id))
        .collect())
}

/// The holdings among `titles` (acquired titles) that some destination
/// should still be given: one whose filter takes the title and that has no
/// copy of its edition at all (it was deployed, or its filter changed,
/// after the acquire) (#1155), or where one of the output copies is one the
/// run writes again ([`LackingCopies::revisit`]), whatever became of the
/// others there. A fill leaves out what no run would write there: a
/// destination whose copy rules take none of the copies the library makes,
/// and a copy the library no longer makes for it.
///
/// Copies are read once for the whole page; placement facts only for a
/// title some destination lacks.
///
/// # Errors
///
/// Returns the read error for copies or placement facts.
async fn titles_lacking_copies(
    library: &bookclerk_library::LibraryStore,
    titles: &[&AcquireTitle],
    lacking: &LackingCopies<'_>,
) -> bookclerk_library::Result<std::collections::BTreeSet<String>> {
    let mut revisit = std::collections::BTreeSet::new();
    if titles.is_empty() {
        return Ok(revisit);
    }
    let mut editions: Vec<String> = titles.iter().map(|t| t.edition_id.clone()).collect();
    editions.sort();
    editions.dedup();
    let mut copies = library.copies_of_editions(&editions).await?;
    // An edition acquired before copies were recorded has none: its audio
    // file rows say where it is stored.
    let unrecorded: Vec<String> = editions
        .iter()
        .filter(|edition| !copies.iter().any(|copy| &copy.edition_id == *edition))
        .cloned()
        .collect();
    let mut backfilled = 0;
    for edition in &unrecorded {
        backfilled += library.record_copies_from_files(edition).await?;
    }
    if backfilled > 0 {
        copies = library.copies_of_editions(&editions).await?;
    }
    for title in titles {
        let missing: Vec<&bookclerk_acquire::AcquireDestination> = lacking
            .destinations
            .items
            .iter()
            .filter(|dest| {
                let mut here = copies
                    .iter()
                    .filter(|copy| {
                        copy.edition_id == title.edition_id
                            && copy.destination == dest.id.as_str()
                            && !lacking.is_obsolete(dest, copy)
                    })
                    .peekable();
                match here.peek() {
                    Some(_) => here.any(|copy| lacking.revisit.wants(copy, lacking.now)),
                    None => match lacking.revisit {
                        Revisit::Due | Revisit::Pending => true,
                        Revisit::Fill(_) => lacking.destinations.receives(dest, None),
                    },
                }
            })
            .collect();
        if missing.is_empty() {
            continue;
        }
        let facts = placement_facts(library, title).await?;
        if missing.iter().any(|dest| dest.filter.accepts(&facts)) {
            revisit.insert(title.holding_id.clone());
        }
    }
    Ok(revisit)
}

/// Records a pending copy of `title`'s edition on each destination an
/// acquire run left out as unreachable whose filter takes the title and
/// that has no copy row yet, so the background retry writes it once the
/// destination answers again. The row names no output copy: it stands for
/// every copy the destination receives, and the acquire that writes them
/// records each on its own. An existing row is left as it is: a stored copy
/// stays stored, and a pending one keeps its own retry time.
///
/// # Arguments
///
/// * `title` - The title the run just acquired or matched.
/// * `facts` - What the destination filters know about it.
/// * `unreachable` - Each destination left out, with its listing error.
///
/// # Errors
///
/// Returns the read or write error.
async fn record_unreachable_copies(
    library: &bookclerk_library::LibraryStore,
    title: &AcquireTitle,
    facts: &bookclerk_config::PlacementFacts,
    unreachable: &[(bookclerk_config::DestinationId, String)],
) -> bookclerk_library::Result<()> {
    if unreachable.is_empty() || title.edition_id.is_empty() {
        return Ok(());
    }
    let mut filters = std::collections::BTreeMap::new();
    for (id, _) in unreachable {
        let one = bookclerk_control_plane::destination_filters(library, [id.as_str()]).await?;
        filters.extend(one);
    }
    let copies = library
        .copies_of_editions(std::slice::from_ref(&title.edition_id))
        .await?;
    let now = chrono::Utc::now();
    for (id, error) in unreachable {
        let takes = filters
            .get(id.as_str())
            .is_none_or(|filter| filter.accepts(facts));
        let recorded = copies.iter().any(|copy| copy.destination == id.as_str());
        if takes && !recorded {
            library
                .set_copy_pending(
                    &title.edition_id,
                    id.as_str(),
                    &bookclerk_library::CopyLabel::default(),
                    error,
                    now,
                )
                .await?;
        }
    }
    Ok(())
}

/// Log a handler failure and request a diagnostics upload.
pub fn note_job_failure(job_id: &str, err: &anyhow::Error) {
    error!(%job_id, error = %err, "job failed");
    if let Some(diag) = bookclerk_config::diagnostics_global() {
        diag.request_upload("job_failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::{LibraryStore, NewBook};

    /// Each take refusal answers the branch with its own stable reason,
    /// the ones `docs/server/branches.md` and the commit's 422 name.
    #[test]
    fn each_take_refusal_has_its_own_reason() {
        let reasons = [
            TakeRefused::UnknownTitle,
            TakeRefused::NoDestination,
            TakeRefused::NotTaken,
            TakeRefused::NoRoom,
            TakeRefused::Failed,
            TakeRefused::EditionAcquired,
            TakeRefused::FenceLost,
            TakeRefused::EditionChanged,
        ]
        .map(TakeRefused::reason);
        assert_eq!(
            reasons,
            [
                "unknown_title",
                "no_destination",
                "copy_not_taken",
                "staging_full",
                "take_failed",
                "edition_acquired",
                "fence_lost",
                "edition_changed",
            ]
        );
    }

    /// A narrator a store lists without an id is one person on the pages of a
    /// series while the scan that brings its books still runs.
    #[tokio::test]
    async fn people_are_joined_before_a_long_scan_ends() {
        let files = tempfile::tempdir().expect("dir");
        let (_state, library) = crate::test_support::test_state(&files).await;
        library
            .upsert_account("audible", "acct", "us", None, true, "audible")
            .await
            .expect("account");
        let scan = async {
            let mut works = Vec::new();
            for (asin, title, place) in [
                ("B000000001", "The Fellowship of the Ring", "1"),
                ("B000000002", "The Two Towers", "2"),
                ("B000000003", "The Return of the King", "3"),
            ] {
                let mut book = NewBook::minimal(asin, "acct", "us", title);
                book.authors = Some("J. R. R. Tolkien".into());
                book.narrators = Some("Andy Serkis".into());
                book.series = Some("The Lord of the Rings".into());
                book.series_index = Some(place.into());
                let saved = library.upsert_book(&book).await.expect("book");
                let work = library.work_of_holding(&saved.holding_id).await;
                works.push(work.expect("read").expect("work"));
            }
            loop {
                let narrators = library
                    .people_of_works(&works, bookclerk_library::PersonRole::Narrator)
                    .await
                    .expect("narrators");
                if narrators.len() == 1 {
                    return narrators[0].work_ids.len();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let joined = joining_as_it_goes(&library, Duration::from_millis(20), scan);
        let books = tokio::time::timeout(Duration::from_secs(60), joined)
            .await
            .expect("joined while the scan runs");
        assert_eq!(books, 3, "one narrator of all three books");
    }

    /// Only room that other work holds is worth waiting for: a copy that
    /// needs more than the whole quota never fits.
    #[test]
    fn a_take_waits_only_for_room_others_hold() {
        use bookclerk_acquire::AcquireError;
        use bookclerk_source::ScratchDenied;
        let ended = |denied: ScratchDenied| {
            anyhow::Error::from(AcquireError::Other(
                anyhow::Error::new(denied).context("packaging"),
            ))
        };
        let full = |needed| ScratchDenied::Full { limit: 10, needed };
        assert!(no_room_now(&ended(full(100)), 100));
        assert!(!no_room_now(&ended(full(101)), 100));
        assert!(!no_room_now(
            &ended(ScratchDenied::Unknown("offline".into())),
            100
        ));
        assert!(!no_room_now(&anyhow::anyhow!("failed"), 100));
        assert!(!no_room_now(
            &AcquireError::NoDestinationAccepts.into(),
            100
        ));
    }

    /// A paced run sorts pending audio first, missing PDFs of acquired
    /// titles next and earlier failures last, keeping each group's order.
    #[test]
    fn a_paced_run_puts_audio_before_pdf_resumes_and_failures() {
        let mut statuses = [
            ("a", AcquireStatus::Error),
            ("b", AcquireStatus::Acquired),
            ("c", AcquireStatus::NotAcquired),
            ("d", AcquireStatus::Acquired),
            ("e", AcquireStatus::Queued),
            ("f", AcquireStatus::Downloading),
        ];
        statuses.sort_by_key(|(_, status)| paced_rank(*status));
        let order: Vec<&str> = statuses.iter().map(|(id, _)| *id).collect();
        assert_eq!(order, ["c", "e", "f", "b", "d", "a"]);
    }

    /// With no installed plugin exporting `metadata`, an acquire prefers no
    /// provider.
    #[tokio::test]
    async fn no_installed_provider_is_preferred() {
        let files = tempfile::tempdir().unwrap();
        let (state, _library) = crate::test_support::test_state(&files).await;
        assert!(metadata_provider_keys(&state).await.is_empty());
        // A second admission within the window reuses that discovery.
        assert!(cached_provider_keys(std::time::Instant::now()).is_some());
        assert!(metadata_provider_keys(&state).await.is_empty());
        assert!(discover_metadata_provider_keys(&state).await.is_empty());
        assert!(metadata_provider_keys_from(&[]).is_empty());
    }

    async fn test_store() -> LibraryStore {
        LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        )
    }

    /// A paced title goes when the account is clear, sleeps through a short
    /// gap, and is set aside for a long wait.
    #[tokio::test]
    async fn the_pace_gate_goes_sleeps_or_holds() {
        use bookclerk_library::pacing::AcquirePace;
        use std::num::NonZeroU32;

        let store = test_store().await;
        store
            .upsert_account("audible", "a1", "us", None, true, "audible")
            .await
            .unwrap();
        let pace = AcquirePace {
            downloads_per_day: NonZeroU32::new(2),
            min_gap: Duration::from_secs(1),
            cooldown: Duration::from_secs(3600),
        };
        assert_eq!(
            wait_for_pace(&store, "audible", "a1", &pace, None)
                .await
                .unwrap(),
            PaceGate::Go
        );
        store
            .record_account_download(
                &DownloadId::new(),
                "audible",
                "a1",
                Utc::now(),
                None,
                DownloadStarter::Host,
            )
            .await
            .unwrap();
        // One download a moment ago: the one-second gap is slept in place.
        let started = std::time::Instant::now();
        assert_eq!(
            wait_for_pace(&store, "audible", "a1", &pace, None)
                .await
                .unwrap(),
            PaceGate::Go
        );
        assert!(started.elapsed() >= Duration::from_millis(500));
        store
            .record_account_download(
                &DownloadId::new(),
                "audible",
                "a1",
                Utc::now(),
                None,
                DownloadStarter::Person,
            )
            .await
            .unwrap();
        // Two in the last day with a budget of two: wait about a day.
        match wait_for_pace(&store, "audible", "a1", &pace, None)
            .await
            .unwrap()
        {
            PaceGate::Hold { until, reason } => {
                assert_eq!(reason, WaitReason::DailyBudget);
                assert!(until > Utc::now() + chrono::Duration::hours(23));
            }
            PaceGate::Go => panic!("a used-up budget must hold"),
        }
        // A cool-down holds even an unlimited account.
        store
            .set_account_pace_override(
                "audible",
                "a1",
                &bookclerk_library::pacing::PaceOverride::Unlimited,
            )
            .await
            .unwrap();
        assert_eq!(
            wait_for_pace(&store, "audible", "a1", &pace, None)
                .await
                .unwrap(),
            PaceGate::Go
        );
        store
            .extend_account_cooldown("audible", "a1", Utc::now() + chrono::Duration::hours(2))
            .await
            .unwrap();
        assert!(matches!(
            wait_for_pace(&store, "audible", "a1", &pace, None)
                .await
                .unwrap(),
            PaceGate::Hold {
                reason: WaitReason::Cooldown,
                ..
            }
        ));
    }

    /// After parking, a pace that changed during the run is noticed.
    #[tokio::test]
    async fn a_pace_change_during_the_run_is_seen_after_parking() {
        use bookclerk_library::pacing::{AcquirePace, PaceOverride};
        use std::num::NonZeroU32;

        let store = test_store().await;
        store
            .upsert_account("audible", "a1", "us", None, true, "audible")
            .await
            .unwrap();
        let pace = AcquirePace {
            downloads_per_day: NonZeroU32::new(1),
            min_gap: Duration::ZERO,
            cooldown: Duration::from_secs(3600),
        };
        store
            .record_account_download(
                &DownloadId::new(),
                "audible",
                "a1",
                Utc::now(),
                None,
                DownloadStarter::Host,
            )
            .await
            .unwrap();
        let parked_until = Utc::now() + chrono::Duration::hours(23);
        // Still one download against a budget of one: nothing sooner.
        assert!(
            pace_allows_before(&store, "audible", "a1", &pace, parked_until)
                .await
                .is_none()
        );
        // Lifted to no limit while the run was going: it may go now.
        store
            .set_account_pace_override("audible", "a1", &PaceOverride::Unlimited)
            .await
            .unwrap();
        let sooner = pace_allows_before(&store, "audible", "a1", &pace, parked_until)
            .await
            .expect("sooner");
        assert!(sooner <= Utc::now());
    }

    #[test]
    fn fetches_count_even_when_later_steps_fail() {
        use bookclerk_acquire::AcquireError;
        use bookclerk_source::SourceError;

        assert_eq!(
            store_downloads(&Err(AcquireError::Source(SourceError::api("boom")))),
            1
        );
        assert_eq!(
            store_downloads(&Err(AcquireError::Source(SourceError::RateLimited(None)))),
            0
        );
        assert_eq!(store_downloads(&Err(AcquireError::NoDestinationAccepts)), 0);
        assert_eq!(
            store_downloads(&Err(AcquireError::NoDestinationReachable {
                errors: "local: gone".into()
            })),
            0
        );
        let done = |store_fetches, from_library| bookclerk_acquire::AcquireResult {
            asin: "B00TEST".into(),
            storage_key: "key".into(),
            written_keys: Vec::new(),
            matched_existing: false,
            from_library,
            store_fetches,
            copies: Vec::new(),
        };
        // A store download replaced by a better library copy still counts,
        // and so does the second download after that copy failed packaging;
        // a copy taken straight from the library does not.
        assert_eq!(store_downloads(&Ok(done(1, true))), 1);
        assert_eq!(store_downloads(&Ok(done(2, true))), 2);
        assert_eq!(store_downloads(&Ok(done(0, true))), 0);
        // A failure after the fetch (converting, storing) still counts.
        assert_eq!(
            store_downloads(&Err(AcquireError::Other(anyhow::anyhow!("disk full")))),
            1
        );
    }

    async fn book_with(
        store: &LibraryStore,
        acquire: AcquireStatus,
        audio_key: Option<&str>,
        pdf: AcquireStatus,
        pdf_key: Option<&str>,
        content_kind: &str,
    ) -> AcquireTitle {
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let mut new_book = NewBook::minimal("B00TEST", "user-1", "us", "Test");
        new_book.content_kind = content_kind.to_string();
        store.upsert_book(&new_book).await.unwrap();
        store
            .set_acquire_status("B00TEST", "user-1", acquire, audio_key, None)
            .await
            .unwrap();
        store
            .set_pdf_status("B00TEST", "user-1", pdf, pdf_key)
            .await
            .unwrap();
        store
            .acquire_title("audible", "user-1", "us", "B00TEST")
            .await
            .unwrap()
            .expect("title")
    }

    #[tokio::test]
    async fn acquire_job_keeps_acquired_audio_when_pdf_needs_resume() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("audio.m4b"),
            AcquireStatus::Error,
            None,
            "book",
        )
        .await;
        assert!(
            acquire_job_includes_title(&book, true, true),
            "job path must visit acquired audio so companion PDF can resume"
        );
        assert!(
            !acquire_job_includes_title(&book, false, true),
            "without download_pdf the acquired title stays skipped"
        );
    }

    /// Two destinations on local folders under `root`: `local` (primary)
    /// and `second`, both taking every book.
    fn two_destinations(root: &std::path::Path) -> bookclerk_acquire::AcquireDestinations {
        let destination = |id: &str| bookclerk_acquire::AcquireDestination {
            id: bookclerk_config::DestinationId::new(id).unwrap(),
            backend: Box::new(bookclerk_storage::LocalFsBackend::new(root.join(id)).unwrap()),
            options: bookclerk_source::DownloadOptions::default(),
            filter: bookclerk_config::DestinationFilter::default(),
        };
        bookclerk_acquire::AcquireDestinations {
            items: vec![destination("local"), destination("second")],
            primary: bookclerk_config::DestinationId::new("local").unwrap(),
            multi_destination: bookclerk_config::MultiDestinationMode::SyncMissing,
            store: bookclerk_acquire::StoreAccess::Open,
        }
    }

    /// A run over many titles skips a not-acquired title whose copy was
    /// marked missing; an acquired one, or one with no missing copy, stays.
    #[tokio::test]
    async fn a_bulk_run_skips_titles_whose_files_went_missing() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::NotAcquired,
            None,
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        let kept = without_missing_copies(&store, vec![book.clone()])
            .await
            .unwrap();
        assert_eq!(kept.len(), 1, "no missing copy");

        store
            .set_copy_stored(
                &book.edition_id,
                "local",
                &bookclerk_library::CopyLabel::default(),
                "A/Test.m4b",
            )
            .await
            .unwrap();
        store
            .lose_copies(
                "local",
                &["A/Test.m4b".into()],
                bookclerk_config::MissingFileAction::MarkMissing,
                chrono::Utc::now(),
            )
            .await
            .unwrap();
        assert!(without_missing_copies(&store, vec![book.clone()])
            .await
            .unwrap()
            .is_empty());

        let mut acquired = book.clone();
        acquired.status = AcquireStatus::Acquired;
        assert_eq!(
            without_missing_copies(&store, vec![acquired])
                .await
                .unwrap()
                .len(),
            1
        );
    }

    /// Whether candidate selection visits `title` again for a copy some
    /// destination lacks.
    async fn revisited(
        store: &LibraryStore,
        title: &AcquireTitle,
        destinations: &bookclerk_acquire::AcquireDestinations,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        let lacking = LackingCopies {
            destinations,
            download_episodes: true,
            now,
            revisit: Revisit::Due,
        };
        let picked = select_candidates(
            store,
            vec![title.clone()],
            &|t: &AcquireTitle| acquire_job_includes_title(t, false, true),
            Some(&lacking),
        )
        .await
        .unwrap();
        !picked.is_empty()
    }

    /// An acquired title is visited again while a destination that takes it
    /// has no stored copy and is not waiting out a retry (#1155); a stored,
    /// waiting or failed copy, or a filter that refuses the title, leaves it
    /// alone.
    #[tokio::test]
    async fn an_acquired_title_is_visited_again_for_a_destination_without_a_copy() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("A/Test.m4b"),
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        let edition = book.edition_id.clone();
        let tmp = tempfile::tempdir().unwrap();
        let mut destinations = two_destinations(tmp.path());
        let now = chrono::Utc::now();
        assert!(!acquire_job_includes_title(&book, false, true));

        // Stored on the primary only: the second destination never got it.
        store
            .set_copy_stored(
                &edition,
                "local",
                &bookclerk_library::CopyLabel::default(),
                "A/Test.m4b",
            )
            .await
            .unwrap();
        assert!(revisited(&store, &book, &destinations, now).await);

        // A filter that refuses the title means nothing is missing.
        destinations.items[1].filter = bookclerk_config::DestinationFilter {
            rules: vec![bookclerk_config::FilterRule {
                field: bookclerk_config::FilterField::Storefront,
                value: "audible".into(),
                effect: bookclerk_config::FilterEffect::Exclude,
            }],
        };
        assert!(!revisited(&store, &book, &destinations, now).await);
        destinations.items[1].filter = bookclerk_config::DestinationFilter::default();

        // A failed write waits out its delay, then is due.
        store
            .set_copy_pending(
                &edition,
                "second",
                &bookclerk_library::CopyLabel::default(),
                "offline",
                now,
            )
            .await
            .unwrap();
        assert!(!revisited(&store, &book, &destinations, now).await);
        let later = now + chrono::Duration::days(2);
        assert!(revisited(&store, &book, &destinations, later).await);

        // Stored everywhere: nothing to do.
        store
            .set_copy_stored(
                &edition,
                "second",
                &bookclerk_library::CopyLabel::default(),
                "A/Test.m4b",
            )
            .await
            .unwrap();
        assert!(!revisited(&store, &book, &destinations, later).await);

        // An extra copy that failed beside the stored one is due on its own.
        let extra = bookclerk_library::CopyLabel::new(
            bookclerk_config::OutputCopy::parse("mp3:64k").ok(),
            None,
        );
        store
            .set_copy_pending(&edition, "second", &extra, "offline", now)
            .await
            .unwrap();
        assert!(!revisited(&store, &book, &destinations, now).await);
        assert!(revisited(&store, &book, &destinations, later).await);
    }

    /// Every store call of a copies-only run is refused, and it names the
    /// plugin it stands in for.
    #[tokio::test]
    async fn no_store_fetch_refuses_every_store_call() {
        use bookclerk_source::ContentSource as _;
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let source = NoStoreFetch {
            plugin_key: "audible".into(),
        };
        assert_eq!(source.id(), "audible");
        assert!(matches!(
            source.portal_auth_mode(),
            bookclerk_source::PortalAuthMode::Oauth
        ));
        assert_eq!(source.portal_brand().id, "stored-copies");
        let scope = bookclerk_library::SourceScope::new(store, "audible", "audible");
        assert!(source
            .login(&scope, bookclerk_source::LoginOptions::default())
            .await
            .is_err());
        assert!(source.list_accounts(&scope).await.unwrap().is_empty());
        assert!(source
            .scan(&scope, bookclerk_source::ScanOptions::default())
            .await
            .is_err());
        let opts = bookclerk_source::FetchOptions {
            download: bookclerk_source::DownloadOptions::default(),
            cache_dir: tmp.path().join("cache"),
            files_dir: tmp.path().join("files"),
            budget: None,
            cancel: None,
            resume_dir: None,
        };
        let err = source
            .fetch_title(&scope, "acct", "B00X", &opts)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("only copies stored files"),
            "{err}"
        );
    }

    /// One stored-copies run holds a library at a time, and gives it up
    /// when it ends.
    #[test]
    fn one_stored_copies_run_holds_a_library_at_a_time() {
        let dir = std::path::PathBuf::from("/nonexistent/stored-copies-guard");
        let first = StoredCopiesRun::start(dir.clone()).expect("free");
        assert!(
            StoredCopiesRun::start(dir.clone()).is_none(),
            "already held"
        );
        assert!(
            StoredCopiesRun::start(dir.join("other")).is_some(),
            "another library is free"
        );
        drop(first);
        assert!(StoredCopiesRun::start(dir).is_some(), "given up on drop");
    }

    /// A spawned stored-copies run of a library with nothing to copy ends
    /// and gives up its place.
    #[tokio::test]
    async fn a_spawned_stored_copies_run_ends_and_gives_up_its_place() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = bookclerk_config::Config::load(Some(tmp.path().to_path_buf()), None).unwrap();
        let db = bookclerk_plugin_database_sqlite::open(&tmp.path().join("library.db"))
            .await
            .unwrap();
        let state = Arc::new(crate::config_authority::control_plane_test_state(
            bookclerk_library::LibraryStore::from_connection(db),
            cfg,
        ));
        let files_dir = state.config.read().await.paths().files_dir.clone();
        spawn_stored_copies(state.clone());
        // The run starts, then ends: its place is free again.
        let free = || {
            !STORED_COPIES_RUNNING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(&files_dir)
        };
        let mut seen_running = false;
        for _ in 0..400 {
            if !free() {
                seen_running = true;
            } else if seen_running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(free(), "the run ended and gave up its place");
    }

    /// A copies-only run gives a destination that lacks an acquired
    /// edition its copy from the destination that stores it, never asking
    /// the store, and leaves the title acquired (#689). With no stored copy
    /// anywhere it fails rather than download.
    #[tokio::test]
    async fn a_copies_only_acquire_copies_a_stored_edition_without_the_store() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let mut destinations = two_destinations(tmp.path());
        // Settings that would send an ordinary acquire to the store are
        // set aside for a copies-only run.
        destinations.multi_destination = bookclerk_config::MultiDestinationMode::RefetchAll;
        for item in &mut destinations.items {
            item.options.overwrite_existing = true;
            // Clips only the store has would make a fill fetch.
            item.options.download_clips_bookmarks = true;
        }
        let run_settings = DestinationSettings::of(&destinations);
        copies_only_destinations(
            &mut destinations,
            bookclerk_acquire::StoreAccess::NotThisRun,
        );
        // An ordinary title after it gets the run's own settings back.
        let mut restored = two_destinations(tmp.path());
        run_settings.restore(&mut restored);
        assert_eq!(
            restored.multi_destination,
            bookclerk_config::MultiDestinationMode::RefetchAll
        );
        assert_eq!(restored.store, bookclerk_acquire::StoreAccess::Open);
        assert!(restored
            .items
            .iter()
            .all(|item| item.options.download_clips_bookmarks && item.options.overwrite_existing));
        let key = "Author/Test/Test.m4b";
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some(key),
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        let audio = tmp.path().join("local").join(key);
        std::fs::create_dir_all(audio.parent().unwrap()).unwrap();
        std::fs::write(&audio, b"stored audio").unwrap();
        let owner = bookclerk_library::FileOwner::Edition(book.edition_id.clone());
        store
            .record_edition_file("local", key, &owner, bookclerk_library::FileRole::Audio)
            .await
            .unwrap();
        store
            .set_copy_stored(
                &book.edition_id,
                "local",
                &bookclerk_library::CopyLabel::default(),
                key,
            )
            .await
            .unwrap();
        assert!(revisited(&store, &book, &destinations, chrono::Utc::now()).await);

        let request = || AcquireRequest {
            asin: book.product_id.clone(),
            holding_id: Some(book.holding_id.clone()),
            source: book.source.clone(),
            account_id: book.account_id.clone(),
            title: book.title.clone(),
            authors: book.authors.clone(),
            narrators: book.narrators.clone(),
            series: book.series.clone(),
            series_index: book.series_index.clone(),
            options: destinations.primary_destination().options.clone(),
            files_dir: tmp.path().join("files"),
            cache_dir: tmp.path().join("cache"),
            force: false,
            write_destinations: None,
            placement: None,
            job_id: None,
            temp_quota_bytes: None,
            cancel: None,
            call_number: None,
            parent_call_number: None,
            metadata: bookclerk_acquire::AcquireMetadata::default(),
            library_copies: bookclerk_acquire::LibraryCopySource::default(),
            destination_keys: bookclerk_acquire::DestinationKeys::default(),
            record_as: None,
            filling: None,
            slow_down: bookclerk_acquire::StoreSlowDown::default(),
            edition: None,
        };
        let no_store = NoStoreFetch {
            plugin_key: "audible".into(),
        };
        let result = acquire_book_indexed(&store, &destinations, request(), None, &no_store)
            .await
            .expect("copied from the stored copy");
        assert_eq!(result.store_fetches, 0, "the store was never asked");
        let Some(bookclerk_acquire::CopyResult::Stored { key: second_key }) = result
            .copies
            .iter()
            .find(|copy| copy.destination.as_str() == "second")
            .map(|copy| copy.result.clone())
        else {
            panic!("no copy for the second destination: {result:?}");
        };
        let second = tmp.path().join("second").join(&second_key);
        assert_eq!(std::fs::read(&second).unwrap(), b"stored audio");
        let title = store
            .acquire_title("audible", "user-1", "us", "B00TEST")
            .await
            .unwrap()
            .expect("title");
        assert_eq!(title.status, AcquireStatus::Acquired);

        // With the files gone from every destination, nothing is copied
        // and the store is not asked either.
        std::fs::remove_dir_all(tmp.path().join("local")).unwrap();
        std::fs::remove_dir_all(tmp.path().join("second")).unwrap();
        store
            .lose_copies(
                "local",
                &[key.into()],
                bookclerk_config::MissingFileAction::MarkMissing,
                chrono::Utc::now(),
            )
            .await
            .unwrap();
        store
            .lose_copies(
                "second",
                std::slice::from_ref(&second_key),
                bookclerk_config::MissingFileAction::MarkMissing,
                chrono::Utc::now(),
            )
            .await
            .unwrap();
        assert!(
            acquire_book_indexed(&store, &destinations, request(), None, &no_store)
                .await
                .is_err(),
            "no copy to make, and no store to ask"
        );
    }

    /// An edition acquired before copies were recorded gets its copies from
    /// its audio file rows, so it is visited only for a destination without
    /// its files.
    #[tokio::test]
    async fn an_edition_acquired_before_copies_were_recorded_is_backfilled() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("A/Test.m4b"),
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        let owner = bookclerk_library::FileOwner::Edition(book.edition_id.clone());
        let tmp = tempfile::tempdir().unwrap();
        let destinations = two_destinations(tmp.path());
        let now = chrono::Utc::now();
        store
            .record_edition_file(
                "local",
                "A/Test.m4b",
                &owner,
                bookclerk_library::FileRole::Audio,
            )
            .await
            .unwrap();
        assert!(revisited(&store, &book, &destinations, now).await);
        store
            .record_edition_file(
                "second",
                "A/Test.m4b",
                &owner,
                bookclerk_library::FileRole::Audio,
            )
            .await
            .unwrap();
        // The primary's copy was backfilled already; the second's is not,
        // because the edition has copy rows now.
        assert!(revisited(&store, &book, &destinations, now).await);
        let copies = store
            .copies_of_editions(std::slice::from_ref(&book.edition_id))
            .await
            .unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].destination, "local");
    }

    /// A title only a branch holds: its due copy retry is queued under the
    /// branch's holding, and the run makes the missing copy from the one the
    /// library stores, recorded as that branch's delivery too, without
    /// asking a store (#1641).
    #[tokio::test]
    async fn a_branch_held_titles_missing_copy_is_retried() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("A/Test.m4b"),
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        // The account's holding becomes a branch's node holding.
        use sea_orm::ConnectionTrait as _;
        for sql in [
            "INSERT INTO nodes (node_id, library_id, created_at, incarnation, \
               heartbeat_at, software_version, schema_state, compatible) VALUES \
               ('branch-1', 'c1', '2026-01-01T00:00:00Z', 'i', \
                '2026-01-01T00:00:00Z', 'v', 's', 1)"
                .to_string(),
            format!(
                "UPDATE holdings SET holder = 'node:branch-1', holder_kind = 'node', \
                   plugin_key = NULL, account_id = NULL, node_id = 'branch-1', \
                   share_ref = 'audible:B00TEST' WHERE id = '{}'",
                book.holding_id
            ),
        ] {
            store.db().execute_unprepared(&sql).await.unwrap();
        }
        let owner = bookclerk_library::FileOwner::Edition(book.edition_id.clone());
        let delivery = bookclerk_library::AcquireWriter::for_offer("offer-1");
        store
            .record_run_edition_file(
                "local",
                "A/Test.m4b",
                &owner,
                bookclerk_library::FileRole::Audio,
                None,
                None,
                None,
                &delivery,
            )
            .await
            .unwrap();
        store
            .set_copy_stored(
                &book.edition_id,
                "local",
                &bookclerk_library::CopyLabel::default(),
                "A/Test.m4b",
            )
            .await
            .unwrap();
        assert_eq!(
            store.delivery_writer(&book.edition_id).await.unwrap(),
            Some(delivery)
        );
        let titles = store
            .acquire_job_titles(None, &book.holding_id)
            .await
            .unwrap();
        assert_eq!(titles.len(), 1, "a queued retry finds the title");
        assert!(titles[0].held_by_branch());
        assert!(
            !acquire_mode_includes(&titles[0], AcquireMode::default(), true, true),
            "never downloaded"
        );
        assert!(store
            .acquire_job_titles(Some("user-1"), &book.holding_id)
            .await
            .unwrap()
            .is_empty());
        let tmp = tempfile::tempdir().unwrap();
        let destinations = two_destinations(tmp.path());
        assert!(
            revisited(&store, &titles[0], &destinations, chrono::Utc::now()).await,
            "the second destination lacks the copy"
        );
        let retried: Vec<_> = store
            .stored_titles_of_edition(&book.edition_id)
            .await
            .unwrap()
            .into_iter()
            .map(|title| title.holding_id)
            .collect();
        assert_eq!(retried, std::slice::from_ref(&book.holding_id));
        // An acquire of this library's own among the files leaves the next
        // copy its own too.
        store
            .record_edition_file(
                "second",
                "A/Test.m4b",
                &owner,
                bookclerk_library::FileRole::Audio,
            )
            .await
            .unwrap();
        assert_eq!(store.delivery_writer(&book.edition_id).await.unwrap(), None);
    }

    /// A due copy retry queues one acquire naming a title of its edition;
    /// a retry that is not due yet queues nothing.
    #[tokio::test]
    async fn a_due_copy_retry_queues_an_acquire_for_its_edition() {
        let files = tempfile::tempdir().unwrap();
        let (state, store) = crate::test_support::test_state(&files).await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("A/Test.m4b"),
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        let long_ago = chrono::Utc::now() - chrono::Duration::days(2);
        store
            .set_copy_pending(
                &book.edition_id,
                "second",
                &bookclerk_library::CopyLabel::default(),
                "offline",
                chrono::Utc::now(),
            )
            .await
            .unwrap();
        let deployed = ["local".to_owned(), "second".to_owned()];
        assert_eq!(
            queue_copy_retries_on(state.clone(), &deployed)
                .await
                .unwrap(),
            0
        );
        assert!(store.list_jobs(10).await.unwrap().is_empty());

        store
            .set_copy_pending(
                &book.edition_id,
                "second",
                &bookclerk_library::CopyLabel::default(),
                "offline",
                long_ago,
            )
            .await
            .unwrap();
        // A destination this node no longer has is not retried here.
        assert_eq!(
            queue_copy_retries_on(state.clone(), &deployed[..1])
                .await
                .unwrap(),
            0
        );
        // A second holding of the edition, on another account: a filter
        // may take its account and not the first one's, so both titles are
        // queued.
        store
            .upsert_account("audible", "user-2", "us", None, true, "audible")
            .await
            .unwrap();
        store
            .upsert_book(&NewBook::minimal("B00TEST", "user-2", "us", "Test"))
            .await
            .unwrap();
        let sibling = store
            .acquire_title("audible", "user-2", "us", "B00TEST")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sibling.edition_id, book.edition_id);
        assert_eq!(
            queue_copy_retries_on(state.clone(), &deployed)
                .await
                .unwrap(),
            2
        );
        let jobs = store.list_jobs(10).await.unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs.iter().all(|job| job.kind == JobKind::Acquire));
        let mut queued: Vec<_> = jobs
            .iter()
            .filter_map(|job| job.payload.title.clone())
            .collect();
        queued.sort();
        let mut expected = vec![book.holding_id.clone(), sibling.holding_id.clone()];
        expected.sort();
        assert_eq!(queued, expected);
        // The queued acquire carries the retry: the next pass adds nothing.
        assert_eq!(
            queue_copy_retries_on(state.clone(), &deployed)
                .await
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn an_unreachable_destination_gets_a_pending_copy_to_retry() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("A/Test.m4b"),
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        store
            .set_copy_stored(
                &book.edition_id,
                "local",
                &bookclerk_library::CopyLabel::default(),
                "A/Test.m4b",
            )
            .await
            .unwrap();
        let facts = placement_facts(&store, &book).await.unwrap();
        let unreachable = vec![
            (
                bookclerk_config::DestinationId::new("local").unwrap(),
                "offline".to_owned(),
            ),
            (
                bookclerk_config::DestinationId::new("second").unwrap(),
                "offline".to_owned(),
            ),
        ];
        for _ in 0..2 {
            record_unreachable_copies(&store, &book, &facts, &unreachable)
                .await
                .unwrap();
        }
        let states: Vec<(String, bookclerk_library::CopyState, u32)> = store
            .copies_of_editions(std::slice::from_ref(&book.edition_id))
            .await
            .unwrap()
            .into_iter()
            .map(|copy| (copy.destination, copy.state, copy.attempts))
            .collect();
        // The stored copy stays stored; the missing one is pending once.
        assert_eq!(
            states,
            vec![
                ("local".to_owned(), bookclerk_library::CopyState::Stored, 0),
                (
                    "second".to_owned(),
                    bookclerk_library::CopyState::Pending,
                    1
                ),
            ]
        );
    }

    /// Audio another account's title acquired is already in the library:
    /// the edition's state decides, so the sibling title is not visited.
    #[tokio::test]
    async fn acquire_job_skips_a_title_whose_edition_a_sibling_acquired() {
        let store = test_store().await;
        for account in ["user-1", "user-2"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
            store
                .upsert_book(&NewBook::minimal("B00TEST", account, "us", "Test"))
                .await
                .unwrap();
        }
        store
            .set_acquire_status(
                "B00TEST",
                "user-1",
                AcquireStatus::Acquired,
                Some("a.m4b"),
                None,
            )
            .await
            .unwrap();
        let sibling = store
            .acquire_title("audible", "user-2", "us", "B00TEST")
            .await
            .unwrap()
            .unwrap();
        assert!(!acquire_job_includes_title(&sibling, false, true));
        let pending = acquire_candidates(
            &store,
            None,
            None,
            |t| acquire_job_includes_title(t, false, true),
            None,
        )
        .await
        .unwrap();
        assert!(pending.is_empty());
    }

    #[tokio::test]
    async fn acquire_job_keeps_acquired_audio_when_pdf_key_is_missing() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("audio.m4b"),
            AcquireStatus::Acquired,
            Some(""),
            "book",
        )
        .await;
        assert!(acquire_job_includes_title(&book, true, true));
    }

    #[tokio::test]
    async fn acquire_job_skips_fully_acquired_title() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("audio.m4b"),
            AcquireStatus::Acquired,
            Some("audio.pdf"),
            "book",
        )
        .await;
        assert!(!acquire_job_includes_title(&book, true, true));
    }

    #[tokio::test]
    async fn acquire_job_includes_pending_audio() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::NotAcquired,
            None,
            AcquireStatus::NotAcquired,
            None,
            "book",
        )
        .await;
        assert!(acquire_job_includes_title(&book, false, true));
    }

    #[tokio::test]
    async fn acquire_job_skips_podcast_parent() {
        let store = test_store().await;
        let book = book_with(
            &store,
            AcquireStatus::NotAcquired,
            None,
            AcquireStatus::Error,
            None,
            "podcast",
        )
        .await;
        assert!(!acquire_job_includes_title(&book, true, true));
    }

    /// Each mode picks its titles: PDF-only by companion PDF state, forced
    /// by downloadability, otherwise the pending-work rule.
    #[tokio::test]
    async fn acquire_modes_pick_their_titles() {
        let store = test_store().await;
        let done = book_with(
            &store,
            AcquireStatus::Acquired,
            Some("a.m4b"),
            AcquireStatus::Acquired,
            Some("a.pdf"),
            "book",
        )
        .await;
        let pdf_only = AcquireMode {
            force: false,
            pdf_only: true,
            paced: false,
            copies_only: false,
        };
        let forced_pdf = AcquireMode {
            force: true,
            pdf_only: true,
            paced: false,
            copies_only: false,
        };
        let forced = AcquireMode {
            force: true,
            pdf_only: false,
            paced: false,
            copies_only: false,
        };
        let plain = AcquireMode {
            force: false,
            pdf_only: false,
            paced: false,
            copies_only: false,
        };
        assert!(!acquire_mode_includes(&done, pdf_only, true, true));
        assert!(acquire_mode_includes(&done, forced_pdf, true, true));
        assert!(acquire_mode_includes(&done, forced, true, true));
        assert!(!acquire_mode_includes(&done, plain, true, true));
        let mut episode = done.clone();
        episode.content_kind = "episode";
        assert!(!acquire_mode_includes(&episode, forced, true, false));
        assert!(acquire_mode_includes(&episode, forced, true, true));
        let mut pending_pdf = done.clone();
        pending_pdf.pdf_status = AcquireStatus::Error;
        assert!(acquire_mode_includes(&pending_pdf, pdf_only, true, true));
        // A title whose store ended the account's access is never fetched.
        let mut ended = pending_pdf.clone();
        ended.access = bookclerk_library::HoldingAccess::Ended;
        for mode in [pdf_only, forced_pdf, forced, plain] {
            assert!(!acquire_mode_includes(&ended, mode, true, true));
        }
        // Nor planned for a remote host, which uses the shared rule.
        let mut ended_pending = ended.clone();
        ended_pending.status = AcquireStatus::NotAcquired;
        assert!(!acquire_job_includes_title(&ended_pending, true, true));
        ended_pending.access = bookclerk_library::HoldingAccess::Available;
        assert!(acquire_job_includes_title(&ended_pending, true, true));
    }

    /// One title is found by any of its ids on the account; without a
    /// title every account's books are read across page boundaries and
    /// filtered, in title order.
    #[tokio::test]
    async fn acquire_candidates_find_one_title_or_page_the_library() {
        let store = test_store().await;
        for account in ["user-1", "user-2"] {
            store
                .upsert_account("audible", account, "us", None, true, "audible")
                .await
                .unwrap();
        }
        // More books than one 64-row page, titled in reverse id order.
        for i in 0..70 {
            let account = if i % 2 == 0 { "user-1" } else { "user-2" };
            let book =
                NewBook::minimal(format!("B{i:04}"), account, "us", format!("T{:03}", 99 - i));
            store.upsert_book(&book).await.unwrap();
        }
        let titles =
            |books: &[AcquireTitle]| books.iter().map(|b| b.title.clone()).collect::<Vec<_>>();

        let all = acquire_candidates(&store, None, None, |_| true, None)
            .await
            .unwrap();
        assert_eq!(all.len(), 70);
        let mut sorted = titles(&all);
        sorted.sort();
        assert_eq!(titles(&all), sorted, "title order");

        let nines = acquire_candidates(
            &store,
            Some("user-1"),
            None,
            |b| b.title.ends_with('9'),
            None,
        )
        .await
        .unwrap();
        assert!(nines
            .iter()
            .all(|b| b.account_id == "user-1" && b.title.ends_with('9')));
        assert_eq!(nines.len(), 7, "i = 0, 10, ..., 60");

        let one = acquire_candidates(&store, None, Some("b0003"), |_| true, None)
            .await
            .unwrap();
        assert_eq!(titles(&one), vec!["T096".to_string()]);
        let elsewhere = acquire_candidates(&store, Some("user-1"), Some("B0003"), |_| true, None)
            .await
            .unwrap();
        assert!(elsewhere.is_empty(), "B0003 is on user-2");
        let skipped = acquire_candidates(&store, None, Some("B0003"), |_| false, None)
            .await
            .unwrap();
        assert!(skipped.is_empty());
    }

    /// An acquire is routed to the node that runs the `local` output from
    /// the instance list alone (no plugin discovery), and neither the S3
    /// destination nor a look-alike `local` key off a first-party scheme
    /// counts as node-bound.
    #[tokio::test]
    async fn acquire_routes_to_local_outputs_from_the_instance_list() {
        use bookclerk_control_plane::{
            create_plugin_instance, ensure_plugin_deployment, resolve_job_requirements,
            ConfigActor, DesiredState,
        };

        const LOCAL: &str = "platform:bookclerk/bookclerk-plugin-destination-local";
        const S3: &str = "platform:bookclerk/bookclerk-plugin-destination-s3";
        const LOOKALIKE: &str = "path:file:///tmp/out#bookclerk-plugin-destination-local";
        let store = test_store().await;
        let operator = ConfigActor::Operator {
            id: "operator".into(),
        };
        let mut local = None;
        for key in [LOCAL, S3, LOOKALIKE] {
            let instance = create_plugin_instance(&store, &operator, key, "")
                .await
                .unwrap();
            ensure_plugin_deployment(
                &store,
                &ConfigActor::Bootstrap,
                &instance.id,
                "node-a",
                DesiredState::Present,
            )
            .await
            .unwrap();
            if key == LOCAL {
                local = Some(instance.id);
            }
        }

        let bound = node_bound_output_keys(&store).await.unwrap();
        assert_eq!(bound, std::collections::BTreeSet::from([LOCAL.to_string()]));

        let payload = JobPayload {
            title: Some("one book".into()),
            ..Default::default()
        };
        let requires = resolve_job_requirements(&store, JobKind::Acquire, &payload, &bound)
            .await
            .unwrap();
        assert_eq!(requires, vec![local.unwrap().to_string()]);
    }

    #[test]
    fn grant_store_read_error_fails_the_job_instead_of_dropping_bindings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plugin-grants.json"), "{not-json").unwrap();
        let err = bookclerk_plugin_host::PluginGrantStore::load(dir.path())
            .map_err(|err| anyhow::anyhow!("plugin grant store could not be loaded: {err}"))
            .expect_err("corrupt grant file must fail closed");
        assert!(err.to_string().contains("plugin grant store"), "{err}");
    }
}

#[cfg(test)]
#[path = "jobs_convert_tests.rs"]
mod convert_tests;
