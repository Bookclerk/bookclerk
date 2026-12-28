//! Durable job admission: the queue's client side that feature modules
//! call to admit work ([`admit`], [`admission_permit`], the `enqueue_*`
//! functions), and the small acquire facts the node API shares with the
//! daemon's acquire runtime ([`TakeRefused`], [`placement_facts`],
//! [`acquire_job_includes_title`]). The executors stay in the daemon.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_control_plane::ScanRequester;
use bookclerk_library::{
    is_downloadable, AcquireStatus, AcquireTitle, EnqueueJobSpec, EnqueueOutcome, JobKind,
    JobPayload, JobTrigger,
};
use tracing::warn;

use crate::api::AppState;
use crate::job_handler::JobExecCtx;

/// Result of admitting work into the durable queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitJob {
    /// A new row was inserted.
    Created(String),
    /// An equivalent pending/running job already exists.
    Duplicate(String),
    /// The pending+running cap was reached.
    QueueFull,
}

impl From<EnqueueOutcome> for AdmitJob {
    fn from(value: EnqueueOutcome) -> Self {
        match value {
            EnqueueOutcome::Created { id } => Self::Created(id),
            EnqueueOutcome::Duplicate { existing_id } => Self::Duplicate(existing_id),
            EnqueueOutcome::QueueFull => Self::QueueFull,
        }
    }
}

/// True when an admission did not leave a job that will see a change made
/// before it: the queue was full, or the duplicate it folded into is no
/// longer pending (running, finished between admission and this read, or
/// gone), so it may have read its inputs before the change.
///
/// # Errors
///
/// Returns the library error.
#[doc(hidden)]
pub async fn starts_too_soon(
    library: &bookclerk_library::LibraryStore,
    admitted: &AdmitJob,
) -> anyhow::Result<bool> {
    match admitted {
        AdmitJob::Created(_) => Ok(false),
        AdmitJob::QueueFull => Ok(true),
        AdmitJob::Duplicate(id) => Ok(!library
            .get_job(id)
            .await?
            .is_some_and(|job| job.state == bookclerk_library::JobState::Pending)),
    }
}

/// Wakes the event dispatcher after a successful acquire or storage match.
#[doc(hidden)]
pub async fn notify_integrations(state: &AppState) {
    state.job_notify.notify_waiters();
}

/// Builds an [`EnqueueJobSpec`] for scan, acquire, or listen-sync admission.
fn enqueue_spec(
    kind: JobKind,
    account: Option<String>,
    title: Option<String>,
    plugin_instance_id: Option<String>,
    trigger: JobTrigger,
    max_pending: i64,
    max_attempts: i64,
) -> EnqueueJobSpec {
    EnqueueJobSpec {
        kind,
        payload: JobPayload {
            account,
            title,
            plugin_instance_id: plugin_instance_id
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty()),
            trigger,
            ..Default::default()
        },
        priority: 0,
        max_attempts,
        max_pending,
        run_after: None,
    }
}

/// Admission refused a job that no node could ever claim.
///
/// The job's required plugin instances share no node where all of them are
/// deployed to run, so the row would wait forever. Callers report it as a
/// conflict the operator fixes by deploying the instances to a common node,
/// not as a server failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobUnroutable(pub String);

impl std::fmt::Display for JobUnroutable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for JobUnroutable {}

/// A job failure another attempt cannot fix, so the job fails without
/// going back to the queue whatever attempts it has left.
///
/// A hand-started acquire that the store asked to slow down returns it:
/// a retry would ask the store again during the cool-down the job just
/// recorded, and only a new request from a person may do that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFailedForGood(pub String);

impl std::fmt::Display for JobFailedForGood {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for JobFailedForGood {}

/// Types a requirement-resolution failure for admission callers.
///
/// [`bookclerk_library::LibraryError::Conflict`] from
/// `resolve_job_requirements` means no common deployment node and becomes
/// [`JobUnroutable`]; every other error passes through unchanged.
#[doc(hidden)]
pub fn requirements_error(err: bookclerk_library::LibraryError) -> anyhow::Error {
    match err {
        bookclerk_library::LibraryError::Conflict(message) => JobUnroutable(message).into(),
        other => other.into(),
    }
}

/// Takes a shared [`AppState::job_runtime`] permit, so admission cannot
/// interleave with a holder of the write permit, waiting at most 15 seconds.
#[doc(hidden)]
pub async fn admission_permit(
    state: &AppState,
) -> anyhow::Result<tokio::sync::RwLockReadGuard<'_, ()>> {
    tokio::time::timeout(Duration::from_secs(15), state.job_runtime.read())
        .await
        .map_err(|_| anyhow::anyhow!("job admission paused (database reload in progress)"))
}

/// Writes a job row and wakes the worker when a new row is created.
///
/// Holds an [`admission_permit`] for the write.
#[doc(hidden)]
pub async fn admit(state: &AppState, spec: EnqueueJobSpec) -> anyhow::Result<AdmitJob> {
    let _permit = admission_permit(state).await?;
    let library = state.library_snapshot().await;
    admit_into(state, &library, spec).await
}

/// [`admit`] into `library`. The caller holds an [`admission_permit`] and
/// took `library` under it, so the store cannot be swapped underneath.
async fn admit_into(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    mut spec: EnqueueJobSpec,
) -> anyhow::Result<AdmitJob> {
    if spec.payload.requires.is_empty() {
        let bound = if spec.kind == JobKind::Acquire {
            // The same keys the sweep uses, whatever is installed here: a
            // node without the `local` plugin must not admit an acquire as
            // claimable everywhere.
            node_bound_output_keys(library).await?
        } else {
            std::collections::BTreeSet::new()
        };
        spec.payload.requires = bookclerk_control_plane::resolve_job_requirements(
            library,
            spec.kind,
            &spec.payload,
            &bound,
        )
        .await
        .map_err(requirements_error)?;
        if matches!(spec.kind, JobKind::Acquire | JobKind::EditionMatch) {
            // Preferred only: a provider that fits nowhere is left out.
            let providers = metadata_provider_keys(state).await;
            spec.payload.requires = bookclerk_control_plane::prefer_metadata_providers(
                library,
                spec.kind,
                std::mem::take(&mut spec.payload.requires),
                &providers,
            )
            .await?;
        }
    }
    let outcome = library.enqueue_job(spec).await?;
    if matches!(outcome, EnqueueOutcome::Created { .. }) {
        state.job_notify.notify_one();
    }
    Ok(outcome.into())
}

/// Plugin keys of the outputs that live on one node's disk, for acquire
/// admission and the library-wide requirements sweep.
///
/// Today that is the first-party `local` destination. An acquire writes to
/// every deployed one, so it is routed to a node running them (see
/// `control_plane::resolve_job_requirements`). The keys come from the
/// library's instance list, not from this node's installed plugins:
/// requirements only ever name deployed instances, and an instance is
/// matched by its plugin key, so a discovered install adds nothing an
/// instance key does not already name. Reading the instance list keeps
/// admission free of plugin discovery (which hashes every installed
/// tree), and gives admission and the sweep the same answer on every node,
/// whatever is installed there. Matching by key cannot check provenance,
/// so a look-alike key on a first-party scheme would also route, which
/// only narrows the nodes that can claim the acquire.
///
/// # Errors
///
/// Returns an error when the instance list cannot be read; admission
/// fails and the sweep skips its pass rather than sweeping with a partial
/// set.
#[doc(hidden)]
pub async fn node_bound_output_keys(
    library: &bookclerk_library::LibraryStore,
) -> anyhow::Result<std::collections::BTreeSet<String>> {
    let instances = bookclerk_control_plane::list_all_plugin_instances(library).await?;
    Ok(instances
        .into_iter()
        .map(|instance| instance.plugin_key)
        .filter(|key| is_node_bound_key(key))
        .collect())
}

/// Plugin keys of the installed metadata providers (plugins that export
/// the `metadata` entrypoint), which an acquire and an edition match prefer
/// to run beside
/// (`bookclerk_control_plane::prefer_metadata_providers`).
///
/// Unlike [`node_bound_output_keys`], this reads this node's installed
/// plugins: the instance list does not say which plugins export the
/// entrypoint, and every node materializes the library's installs. A
/// preference can safely differ between nodes, so a config without plugin
/// directories or a failed discovery prefers none.
#[doc(hidden)]
pub async fn metadata_provider_keys(state: &AppState) -> std::collections::BTreeSet<String> {
    // A bulk acquire admits one job per title: reuse a recent discovery
    // rather than walking and hashing every plugin for each.
    if let Some(keys) = cached_provider_keys(std::time::Instant::now()) {
        return keys;
    }
    let keys = discover_metadata_provider_keys(state).await;
    if let Ok(mut cached) = PROVIDER_KEYS.lock() {
        *cached = Some((std::time::Instant::now(), keys.clone()));
    }
    keys
}

/// How long a discovery of the metadata providers is reused.
const PROVIDER_KEYS_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// The last discovery of the metadata providers and when it ran.
static PROVIDER_KEYS: std::sync::Mutex<
    Option<(std::time::Instant, std::collections::BTreeSet<String>)>,
> = std::sync::Mutex::new(None);

/// The cached metadata provider keys, when a discovery ran within
/// [`PROVIDER_KEYS_TTL`] of `now`.
#[doc(hidden)]
pub fn cached_provider_keys(now: std::time::Instant) -> Option<std::collections::BTreeSet<String>> {
    let cached = PROVIDER_KEYS.lock().ok()?;
    let (at, keys) = cached.as_ref()?;
    (now.saturating_duration_since(*at) < PROVIDER_KEYS_TTL).then(|| keys.clone())
}

/// Discovers the installed metadata providers now (see
/// [`metadata_provider_keys`]).
#[doc(hidden)]
pub async fn discover_metadata_provider_keys(
    state: &AppState,
) -> std::collections::BTreeSet<String> {
    let config = state.config.read().await.clone();
    if config.paths.is_none() {
        return std::collections::BTreeSet::new();
    }
    // Discovery walks and hashes every installed plugin: keep it off the
    // async workers.
    let discovered = bookclerk_config::task::spawn_blocking(move || {
        bookclerk_plugin_host::discover_plugins(&config)
    })
    .await;
    match discovered {
        Ok(Ok(plugins)) => metadata_provider_keys_from(&plugins),
        Ok(Err(err)) => {
            warn!(error = %err, "plugin discovery failed; acquire prefers no metadata provider");
            std::collections::BTreeSet::new()
        }
        Err(err) => {
            warn!(error = %err, "plugin discovery task failed; acquire prefers no metadata provider");
            std::collections::BTreeSet::new()
        }
    }
}

/// The keys of `plugins` that export the `metadata` entrypoint.
#[doc(hidden)]
pub fn metadata_provider_keys_from(
    plugins: &[bookclerk_plugin_host::DiscoveredPlugin],
) -> std::collections::BTreeSet<String> {
    plugins
        .iter()
        .filter(|plugin| {
            plugin
                .manifest
                .entrypoints
                .contains(&bookclerk_plugin_host::Entrypoint::Metadata)
        })
        .map(|plugin| plugin.plugin_key().to_string())
        .collect()
}

/// True when the stored plugin key `key` names a node-bound output (the
/// first-party local destination): what [`node_bound_output_keys`] keeps,
/// handed to claims so they check a job's requirements against the
/// deployments committed now
/// (`bookclerk_control_plane::JobClaimRequest::node_bound`).
#[doc(hidden)]
pub fn is_node_bound_key(key: &str) -> bool {
    bookclerk_plugin_catalog::PluginKey::parse(key)
        .is_ok_and(|key| bookclerk_plugin_host::is_first_party_local_output_key(&key))
}

/// True when the fence asked to stop or the row is flagged cancelled.
#[doc(hidden)]
pub async fn job_cancelled(
    ctx: Option<&JobExecCtx>,
    library: &bookclerk_library::LibraryStore,
) -> bool {
    let Some(ctx) = ctx else {
        return false;
    };
    ctx.is_cancelled()
        || library
            .job_cancel_requested(&ctx.fence.job_id)
            .await
            .unwrap_or(false)
}

/// Returns `(max_pending, max_attempts)` from the live `[jobs]` config.
#[doc(hidden)]
pub async fn queue_limits(state: &AppState) -> (i64, i64) {
    let cfg = state.config.read().await;
    (
        i64::from(cfg.jobs.max_pending),
        i64::from(cfg.jobs.max_attempts),
    )
}

/// The queue limits a notification send job is admitted under: the live
/// `[jobs]` ones ([`queue_limits`]).
#[doc(hidden)]
pub async fn notify_queue_limits(state: &AppState) -> bookclerk_library::NotifyQueueLimits {
    let (max_pending, max_attempts) = queue_limits(state).await;
    bookclerk_library::NotifyQueueLimits {
        max_pending,
        max_attempts,
    }
}

/// Admit a library scan through the scan planner. Does not spawn a
/// per-request task.
///
/// `control_plane::plan_scan` decides what `requester` may scan: operator
/// authority, an Owner or an Administrator scanning every account gets one
/// job per scan-enabled account (so each can go to any node trusted with
/// it); any other user only scans accounts they own. `plugin_instance_id`
/// pins every planned job to one deployed instance.
///
/// # Returns
///
/// One admission outcome per planned job, in plan order. Empty when the
/// requester owns nothing to scan.
///
/// # Errors
///
/// Fails with a wrapped [`bookclerk_library::LibraryError::Forbidden`] when
/// the requester may not scan what was asked, and with the read or write
/// error otherwise. Jobs admitted before a failure stay admitted.
pub async fn enqueue_scan(
    state: Arc<AppState>,
    requester: ScanRequester,
    account: Option<String>,
    plugin_instance_id: Option<String>,
    trigger: JobTrigger,
) -> anyhow::Result<Vec<AdmitJob>> {
    let (max_pending, max_attempts) = queue_limits(&state).await;
    // Plan and admit against one store under one permit: a database reload
    // between them would enqueue account ids read from the old database
    // into the new one.
    let _permit = admission_permit(&state).await?;
    let library = state.library_snapshot().await;
    let plan = bookclerk_control_plane::plan_scan(
        &library,
        requester,
        account.as_deref(),
        plugin_instance_id.as_deref(),
    )
    .await?;
    let mut admitted = Vec::with_capacity(plan.len());
    for payload in plan {
        let spec = scan_spec(payload, trigger, max_pending, max_attempts);
        admitted.push(admit_into(&state, &library, spec).await?);
    }
    Ok(admitted)
}

/// Builds the [`EnqueueJobSpec`] of one planned scan, keeping how the plan
/// names its account (exactly, or by id or label).
fn scan_spec(
    payload: JobPayload,
    trigger: JobTrigger,
    max_pending: i64,
    max_attempts: i64,
) -> EnqueueJobSpec {
    let account_match = payload.account_match;
    let mut spec = enqueue_spec(
        JobKind::Scan,
        payload.account,
        None,
        payload.plugin_instance_id,
        trigger,
        max_pending,
        max_attempts,
    );
    spec.payload.account_match = account_match;
    spec
}

/// Admits the scan of a store account someone just connected, so its books
/// appear without waiting for the scheduled scan. It scans that account
/// only and downloads nothing.
///
/// # Arguments
///
/// * `state` - The daemon state.
/// * `plugin_key` - The storefront's PluginKey.
/// * `account_id` - The store account that was connected.
///
/// # Returns
///
/// The admission outcome, or `None` when there is nothing to scan
/// ([`bookclerk_control_plane::plan_connected_scan`]).
///
/// # Errors
///
/// Returns the read or write error, or the refusal when job admission is
/// paused or no node can run the job.
pub async fn enqueue_connected_scan(
    state: &AppState,
    plugin_key: &str,
    account_id: &str,
) -> anyhow::Result<Option<AdmitJob>> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    let _permit = admission_permit(state).await?;
    let library = state.library_snapshot().await;
    let Some(payload) =
        bookclerk_control_plane::plan_connected_scan(&library, plugin_key, account_id).await?
    else {
        return Ok(None);
    };
    let spec = scan_spec(payload, JobTrigger::Api, max_pending, max_attempts);
    Ok(Some(admit_into(state, &library, spec).await?))
}

/// What one acquire request asks for.
#[derive(Debug, Clone, Default)]
pub struct AcquireAsk {
    /// Title ids (uuid, ASIN, ISBN, product id); each becomes its own job.
    /// Empty acquires every pending title in scope.
    pub titles: Vec<String>,
    /// Limit to one store account.
    pub account: Option<String>,
    /// Pin every fetch to one deployed instance of the book's plugin;
    /// otherwise the plugin's default instance is used.
    pub plugin_instance_id: Option<String>,
    /// Re-download titles already acquired.
    pub force: bool,
    /// Fetch only each title's companion PDF.
    pub pdf_only: bool,
    /// The host started this acquire itself, so each download waits for
    /// its store account's pace (`bookclerk_library::pacing`).
    pub paced: bool,
    /// Instead of downloading, add this copy to each title's stored edition
    /// from the copy the library holds (an administrator's convert).
    pub convert: Option<bookclerk_config::OutputCopy>,
    /// Instead of downloading, only give each destination the stored books
    /// it lacks (an administrator's fill).
    pub copies_only: bool,
}

/// Admit acquire jobs through the acquire planner.
///
/// `control_plane::plan_acquire` decides what `requester` may acquire and
/// splits the request: one job per title id, and for a user who is not an
/// Owner or Administrator one job per account they own. A fill
/// ([`AcquireAsk::copies_only`]) is planned by `control_plane::plan_fill`.
///
/// # Returns
///
/// One admission outcome per planned job, in plan order. Empty when the
/// requester owns nothing to acquire.
///
/// # Errors
///
/// Fails with a wrapped [`bookclerk_library::LibraryError::Forbidden`] when
/// the requester may not acquire what was asked, and with the read or write
/// error otherwise. Jobs admitted before a failure stay admitted.
pub async fn enqueue_acquire(
    state: Arc<AppState>,
    requester: ScanRequester,
    ask: AcquireAsk,
    trigger: JobTrigger,
) -> anyhow::Result<Vec<AdmitJob>> {
    let (max_pending, max_attempts) = queue_limits(&state).await;
    // Plan and admit against one store under one permit, as scans do.
    let _permit = admission_permit(&state).await?;
    let library = state.library_snapshot().await;
    let plan = if ask.copies_only {
        bookclerk_control_plane::plan_fill(&library, requester, ask.account.as_deref(), &ask.titles)
            .await?
    } else {
        bookclerk_control_plane::plan_acquire(
            &library,
            requester,
            ask.account.as_deref(),
            &ask.titles,
            ask.plugin_instance_id.as_deref(),
        )
        .await?
    };
    let mut admitted = Vec::with_capacity(plan.len());
    for payload in plan {
        let mut spec = enqueue_spec(
            JobKind::Acquire,
            payload.account,
            payload.title,
            payload.plugin_instance_id,
            trigger,
            max_pending,
            max_attempts,
        );
        spec.payload.force = ask.force;
        spec.payload.pdf_only = ask.pdf_only;
        spec.payload.paced = ask.paced;
        spec.payload.convert.clone_from(&ask.convert);
        spec.payload.copies_only = payload.copies_only;
        admitted.push(admit_into(&state, &library, spec).await?);
    }
    Ok(admitted)
}

/// Editions whose due copy retries one [`queue_copy_retries`] pass queues
/// at most; the rest wait for the next pass.
const COPY_RETRY_BATCH: u64 = 32;

/// Queues an acquire for each edition with a pending copy whose retry is
/// due (`edition_copies`), so a destination that failed or was
/// unavailable gets the files once its delay passes, without a fetch when
/// another destination already holds them.
///
/// Each acquire names one title of the edition, and every title of it is
/// queued, a branch's shared one too: its copy comes from the library's own
/// stored one, never from a store. The acquire's candidate selection sees
/// the due copy and visits the title though it is acquired, when a
/// destination with the due copy takes that title (see
/// `titles_lacking_copies`). Admission drops a duplicate of a job
/// still queued, so a pass that runs before the last one's jobs did adds
/// nothing.
///
/// # Returns
///
/// How many acquire jobs were admitted.
///
/// # Errors
///
/// Returns the read or admission error.
pub async fn queue_copy_retries(state: Arc<AppState>) -> anyhow::Result<usize> {
    let deployed: Vec<String> = state
        .storage_registry()
        .await
        .destinations()
        .iter()
        .map(|dest| dest.id.as_str().to_owned())
        .collect();
    queue_copy_retries_on(state, &deployed).await
}

/// [`queue_copy_retries`] for the pending copies on `deployed`, the
/// destinations this node has deployed.
///
/// # Errors
///
/// Returns the read or admission error.
#[doc(hidden)]
pub async fn queue_copy_retries_on(
    state: Arc<AppState>,
    deployed: &[String],
) -> anyhow::Result<usize> {
    let library = state.library_snapshot().await;
    let now = chrono::Utc::now();
    let due = library
        .due_copy_editions(now, deployed, COPY_RETRY_BATCH)
        .await?;
    // Every title of the edition is named: the holdings may sit on
    // different accounts, and a destination's filter may take one and not
    // another. A title's acquire whose filters take none of its due copies
    // finds nothing to do, and once one acquire stores a copy the others
    // find it complete.
    let mut titles = Vec::with_capacity(due.len());
    for edition in &due {
        titles.extend(
            library
                .stored_titles_of_edition(edition)
                .await?
                .into_iter()
                .map(|title| title.holding_id),
        );
    }
    if titles.is_empty() {
        return Ok(0);
    }
    let admitted = enqueue_acquire(
        state,
        ScanRequester::Operator,
        AcquireAsk {
            titles,
            ..AcquireAsk::default()
        },
        JobTrigger::Scheduler,
    )
    .await?;
    // The queued acquires carry these retries now; a copy whose acquire
    // never reaches it (its filter no longer takes the title, say) waits
    // another delay instead of being queued again on every pass.
    for edition in &due {
        library.defer_copy_retries(edition, deployed, now).await?;
    }
    Ok(admitted.len())
}

/// Admit a listening-progress sync.
///
/// # Errors
///
/// Returns the admission error when the job cannot be queued.
pub async fn enqueue_listen_sync(
    state: Arc<AppState>,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(&state).await;
    admit(
        &state,
        enqueue_spec(
            JobKind::ListenSync,
            None,
            None,
            None,
            trigger,
            max_pending,
            max_attempts,
        ),
    )
    .await
}

/// Admit a remote integration library scan.
///
/// # Errors
///
/// Returns the admission error when the job cannot be queued.
pub async fn enqueue_integration_scan(
    state: Arc<AppState>,
    integration_id: String,
    force: bool,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(&state).await;
    admit(
        &state,
        EnqueueJobSpec {
            kind: JobKind::IntegrationScan,
            payload: JobPayload {
                trigger,
                integration_id: Some(integration_id),
                force,
                ..Default::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Admit an ABI `JobHandler` stream-copy invocation.
///
/// # Errors
///
/// Returns the admission error when the job cannot be queued.
#[allow(dead_code)] // API/CLI enqueue lands with the #118 broker follow-up.
pub async fn enqueue_plugin_copy(
    state: Arc<AppState>,
    plugin_id: String,
    source_key: String,
    dest_key: String,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let config = state.config.read().await.clone();
    let plugin = bookclerk_plugin_host::discover_plugins(&config)
        .map_err(|err| anyhow::anyhow!(err.to_string()))?
        .into_iter()
        .find(|p| p.manifest.id == plugin_id)
        .ok_or_else(|| anyhow::anyhow!("plugin `{plugin_id}` is not installed"))?;
    let grant = bookclerk_plugin_host::require_grant(&config.paths().files_dir, &plugin)
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;
    if !grant.allows_job("stream_copy") {
        anyhow::bail!("plugin `{plugin_id}` grant does not authorize job trigger `stream_copy`");
    }
    let (max_pending, max_attempts) = queue_limits(&state).await;
    admit(
        &state,
        EnqueueJobSpec {
            kind: JobKind::PluginCopy,
            payload: JobPayload {
                trigger,
                plugin_id: Some(plugin_id),
                source_key: Some(source_key),
                dest_key: Some(dest_key),
                ..Default::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Progress/detail prefix after a fenced [`bookclerk_plugin_host::JobOutcome::Suspended`] commit.
///
/// [`crate::job_worker`] must not call `complete_job` for this outcome: suspend already moved
/// the row to `pending`.
pub const JOB_SUSPENDED_DETAIL_PREFIX: &str = "suspended until ";

/// Why the library could not take a copy a branch offered
/// ([`take_offered_copy`]); the stable reason the branch is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum TakeRefused {
    /// The title's holding is gone.
    UnknownTitle,
    /// No output destination is deployed on this node.
    NoDestination,
    /// The acquire did not take the copy (it failed its probe, a
    /// destination refused a file, or the library failed) and nothing of
    /// it reached a destination: the title fails on the branch, to be
    /// retried by a later job.
    NotTaken,
    /// Other work holds the scratch room the acquire needed: nothing was
    /// written, and the copy can be taken once that work is done.
    NoRoom,
    /// The acquire failed after it wrote the copy and marked the title
    /// acquired: the branch must not upload it, and its next attempt finds
    /// the edition acquired.
    Failed,
    /// The job's fence was lost while the take waited for the work lock:
    /// nothing is written, and the offer is answered `lost`.
    FenceLost,
    /// The title was acquired before this take could start (by an earlier
    /// take of a superseded offer, say): nothing is taken again, and the
    /// branch shares the files the library holds.
    EditionAcquired,
    /// A catalog offer's title is now sold as another edition than the one
    /// the offer was granted for (an Administrator pinned its listing
    /// elsewhere): nothing is taken, and the branch offers the title again
    /// on a later pass.
    EditionChanged,
}

impl TakeRefused {
    /// The stable reason the upload endpoint answers.
    pub fn reason(self) -> &'static str {
        match self {
            Self::UnknownTitle => "unknown_title",
            Self::NoDestination => "no_destination",
            Self::NotTaken => "copy_not_taken",
            Self::NoRoom => "staging_full",
            Self::Failed => "take_failed",
            Self::EditionAcquired => "edition_acquired",
            Self::FenceLost => "fence_lost",
            Self::EditionChanged => "edition_changed",
        }
    }
}

/// Whose offer a [`take_offered_copy`] takes.
#[doc(hidden)]
pub enum TakeFor<'a> {
    /// A copy offered for the acquire job with this id: the take's
    /// temporary space counts toward that job's quota, and the files are
    /// recorded under the run's own writer.
    Job(&'a str),
    /// A branch's catalog title: no job runs it (its temporary space is
    /// reserved under the offer's upload id), and its files are
    /// recorded under this writer, the offer's, so they stay known as the
    /// branch's delivery.
    Catalog(bookclerk_library::AcquireWriter),
}

/// What a destination filter knows about `title` when its acquire starts:
/// the patrons linked to the store account that holds it, its storefront,
/// that account and its media kind. A local acquire and a branch's plan
/// for the library place a title from the same facts.
///
/// # Errors
///
/// Returns the read error for the account's linked patrons.
#[doc(hidden)]
pub async fn placement_facts(
    library: &bookclerk_library::LibraryStore,
    title: &AcquireTitle,
) -> bookclerk_library::Result<bookclerk_config::PlacementFacts> {
    // A branch's node holding names no account: its patron is the branch's
    // owner, the person it was shared for.
    let patrons = if title.account_id.is_empty() {
        library
            .node_holding_owner(&title.holding_id)
            .await?
            .into_iter()
            .collect()
    } else {
        library
            .users_linked_to_account(&title.plugin_key, &title.account_id)
            .await?
    };
    Ok(bookclerk_config::PlacementFacts {
        patrons,
        storefront: title.source.clone(),
        account: title.account_id.clone(),
        media_kind: bookclerk_config::PlacementMediaKind::from_content_kind(title.content_kind),
    })
}

/// True for a content kind an acquire downloads: never a podcast show, and
/// an episode only when `download_episodes` is on.
#[doc(hidden)]
pub fn downloadable_kind(content_kind: &str, download_episodes: bool) -> bool {
    is_downloadable(content_kind) && (download_episodes || content_kind != "episode")
}

/// The pending-work rule of [`acquire_job_includes_title`].
///
/// # Arguments
///
/// * `content_kind` - `book`, `podcast` or `episode`.
/// * `audio` - The audio's acquire state.
/// * `pdf` - The companion PDF's state and destination key.
/// * `download_pdf` - Whether companion PDFs are downloaded.
/// * `download_episodes` - Whether podcast episodes are downloaded.
fn pending_work(
    content_kind: &str,
    audio: AcquireStatus,
    pdf: (AcquireStatus, Option<&str>),
    download_pdf: bool,
    download_episodes: bool,
) -> bool {
    if !downloadable_kind(content_kind, download_episodes) {
        return false;
    }
    if audio != AcquireStatus::Acquired {
        return true;
    }
    // Acquired audio whose companion PDF is missing or incomplete.
    let (pdf_status, pdf_key) = pdf;
    download_pdf && (pdf_status != AcquireStatus::Acquired || pdf_key.is_none_or(str::is_empty))
}

/// Whether [`run_acquire`] should visit this title.
///
/// The edition's state decides: audio another account's title acquired is
/// already in the library, so the title is not visited again. Acquired
/// audio is still included when companion PDF download is enabled and the
/// edition's PDF is not stored, so a later job can resume the sidecar
/// through [`bookclerk_acquire::acquire_book_indexed`]. A title whose store
/// ended the holder's access is never visited: the store would refuse the
/// download, locally or on a remote host.
#[doc(hidden)]
pub fn acquire_job_includes_title(
    title: &AcquireTitle,
    download_pdf: bool,
    download_episodes: bool,
) -> bool {
    title.downloadable()
        && pending_work(
            title.content_kind,
            title.status,
            (title.pdf_status, title.pdf_storage_key.as_deref()),
            download_pdf,
            download_episodes,
        )
}
