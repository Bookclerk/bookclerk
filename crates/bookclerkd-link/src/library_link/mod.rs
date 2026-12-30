//! This daemon as a branch node of libraries (H-4 design, steps 7-8).
//!
//! Every active `library_links` row in this install's database gets one
//! [`HostClient`]: it connects to the owner's node socket under the
//! transport policy and the link's SPKI pin, authenticates with the node
//! keys sealed at enrollment, heartbeats, acks the wakes a subscriber
//! received (one none receives stays unacked on the owner), and resumes
//! held fences across reconnects. A database swap on config reload stops
//! every client and starts one per active link of the new store, so no
//! client keeps dialing with the previous store's links and keys. A link
//! joined while the daemon runs gets a client at once for a join through
//! this daemon ([`start_link_now`], the SPA's Join wizard and invite tab),
//! and within `LINK_POLL` for one the CLI recorded. A link
//! that stops being active while its client runs (Leave library or
//! `bookclerk libraries leave`, which also delete its keys) stops the client
//! within [`consent::CONSENT_POLL`]; [`leave_link`] tells the owner first
//! (`node.leaving`) and stops the client at once. A link re-enrolled as
//! another node (`bookclerk libraries join` again) stops the client of the
//! previous node the same way, and once it and its consent supervisor have
//! exited a client is started for the new node.
//!
//! Each link also runs a [`consent::LinkSupervisor`]: it reads what the
//! owner deployed here, records each plugin's request in
//! `remote_plugin_consents`, materializes and configures only what this
//! host's operator approved (`bookclerk libraries approve`), and tells the
//! client which plugin keys it may claim jobs for. The client sends that
//! set with every claim, so the owner never hands it a job for a plugin
//! this host has not consented to; a revoke cancels and gives back held
//! jobs of that plugin.
//!
//! A claimed job runs through a [`JobTransport`] ([`TransportRunner`]) with
//! the owner's handed secrets and token write-back on [`JobExecCtx::host`]
//! and the guest's `CONFIG`, `SECRETS` and store credentials on
//! [`JobExecCtx::host_bindings`] ([`remote_bindings::host_job_bindings`]).
//! The transport is [`host_jobs::HostJobTransport`]: it spawns the owner's
//! plugin jailed under the consented grant and returns a scan's rows in
//! fenced results batches, or streams an acquire's files to the owner
//! (step 9). Scans and acquires run on a host ([`HOST_RUNNABLE_KINDS`]).
//! The in-process transport refuses host jobs outright, since it would run
//! them against this install's own library.
//!
//! Every running link holds a share of this machine ([`capacity`]): the
//! branch's own work first, then equal shares within each link's cap. The
//! client claims no more than its share, and its heartbeat reports the
//! owner only that part of the machine's CPU and memory.
//!
//! Each link's [`window::WindowReader`] reads the library's books, marked
//! where they are this install's person's, into Library → "Books in other
//! libraries". The link's "Keep copies on this computer" setting decides
//! only whether the branch takes the library's copies of its person's
//! books; it takes the library's work either way.
//!
//! A close with 4403 (this node revoked) marks the link `revoked`, cancels
//! held work, and stops that client; the link is not dialed again.

pub mod api;
pub use bookclerkd_core::capacity;
pub mod catalog_lookup;
pub mod catalog_sync;
pub mod connections;
pub mod consent;
pub mod host_jobs;
pub mod join;
pub mod keeper;
#[doc(hidden)]
pub mod library_copies;
pub mod linked_feed;
pub mod offered_chapters;
pub mod person_sync;
pub use bookclerkd_core::remote_bindings;
pub mod requests;
pub mod window;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use bookclerk_control_plane::{
    acquire_lease, current_process_incarnation, leave_library_link, list_library_links,
    load_library_link, load_library_link_keys, load_or_create_node_identity,
    mark_library_link_revoked, release_lease, remote_job_fence, renew_lease, LibraryLease,
    LibraryLink, NodeSampler,
};
use bookclerk_library::{JobKind, JobPayload, LibraryStore};
use bookclerk_node_client::{
    ClientExit, ClientTiming, HostClient, HostClientConfig, HostClientHandle, HostJobCtx,
    HostJobError, HostJobRunner,
};
use bookclerk_node_proto::Body;
use bookclerkd_core::job_alerts::JobFailure;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::api::AppState;
use crate::job_handler::{JobCommand, JobExecCtx, JobTransport};

use self::remote_bindings::{host_job_bindings, RemoteCatalog};

/// The most jobs one host client holds at once; its share of the machine
/// ([`capacity`]) is usually smaller.
pub const HOST_MAX_JOBS: usize = capacity::MAX_MACHINE_SLOTS;

/// Job kinds a host claims: a scan returns its rows in fenced results
/// batches, an acquire streams its files to the owner.
pub const HOST_RUNNABLE_KINDS: &[&str] = &["scan", "acquire"];

/// Error kind for a handed job this daemon cannot decode.
pub const INVALID_HANDED_JOB: &str = "invalid_job";

/// Runs jobs a library handed this host through a [`JobTransport`],
/// the same path the daemon's own workers take.
pub struct TransportRunner<T> {
    /// The job transport.
    transport: T,
    /// The link's catalog of consented, fetched instances.
    catalog: Arc<RemoteCatalog>,
}

impl<T> TransportRunner<T> {
    /// A runner over `transport` for the instances in `catalog`.
    pub fn new(transport: T, catalog: Arc<RemoteCatalog>) -> Self {
        Self { transport, catalog }
    }
}

impl<T: JobTransport + 'static> HostJobRunner for TransportRunner<T> {
    async fn run(&self, ctx: HostJobCtx) -> Result<String, HostJobError> {
        let invalid = |detail: &str| HostJobError::new(INVALID_HANDED_JOB, detail);
        let kind = JobKind::parse(&ctx.job.job.kind).ok_or_else(|| invalid("unknown job kind"))?;
        let payload: JobPayload = serde_json::from_value(ctx.job.job.payload.clone())
            .map_err(|_| invalid("malformed job payload"))?;
        let command =
            JobCommand::from_parts(kind, payload).map_err(|err| invalid(&err.to_string()))?;
        // Fail closed: no consented, fetched instance, no run.
        let bindings = Arc::new(host_job_bindings(&self.catalog, &ctx)?);
        let exec = JobExecCtx {
            fence: remote_job_fence(&ctx.job.node_id, &ctx.job.job.id, ctx.job.fence),
            cancel: ctx.cancel_flag(),
            attempt_count: ctx.job.job.attempt,
            dedup_key: String::new(),
            // The client's count of the lease, from before the claim was
            // sent: a guest honouring it stops before the fence can lapse.
            lease_expires_at: Some(chrono::DateTime::<chrono::Utc>::from(
                ctx.job.lease_deadline,
            )),
            checkpoint: command.payload.checkpoint.clone(),
            invocation_sequence: command.payload.invocation_sequence.unwrap_or(1).max(1),
            host: None,
            host_bindings: Some(bindings),
        };
        let cancel = exec.cancel.clone();
        let exec = JobExecCtx {
            host: Some(Arc::new(ctx)),
            ..exec
        };
        self.transport.execute(command, exec).await.map_err(|err| {
            let kind = job_error_kind(cancel.load(std::sync::atomic::Ordering::SeqCst), &err);
            let mut failed = HostJobError::new(kind, err.to_string());
            if kind == bookclerk_node_proto::ACCOUNT_PERMISSION_NEEDED {
                failed.account_permission = err
                    .downcast_ref::<host_jobs::PermissionNeeded>()
                    .map(|needed| needed.0.clone());
            }
            failed
        })
    }
}

/// The error kind a handed job reports for `err`: `cancelled` when the job
/// was cancelled, [`bookclerk_node_proto::REFRESH_KEPT_ELSEWHERE`] when its
/// guest refused a sign-in a branch keeps,
/// [`bookclerk_node_proto::ACCOUNT_PERMISSION_NEEDED`] when it needed an
/// outside service the account's owner has not allowed,
/// [`bookclerk_node_proto::STORE_SIGN_IN_REFUSED`] when the store turned down
/// the account's saved sign-in, otherwise `handler`.
fn job_error_kind(cancelled: bool, err: &anyhow::Error) -> &'static str {
    if cancelled {
        "cancelled"
    } else if err
        .downcast_ref::<host_jobs::KeptElsewhereRefused>()
        .is_some()
    {
        bookclerk_node_proto::REFRESH_KEPT_ELSEWHERE
    } else if err.downcast_ref::<host_jobs::PermissionNeeded>().is_some() {
        bookclerk_node_proto::ACCOUNT_PERMISSION_NEEDED
    } else {
        match JobFailure::of(err) {
            JobFailure::SignInRefused => bookclerk_node_proto::STORE_SIGN_IN_REFUSED,
            JobFailure::Other => "handler",
        }
    }
}

/// Why [`stop_when_inactive`] stopped a link's client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum LinkStop {
    /// The store's shutdown fired (a database swap or daemon exit).
    Shutdown,
    /// The link's row is gone or no longer active.
    Inactive,
    /// The link is active but enrolled as another node, so the client runs
    /// with an identity and keys the link no longer names.
    Replaced,
    /// Another install sharing this library's database took the link's
    /// dial lease ([`dial_lease_name`]), so it dials the parent now.
    LeaseLost,
}

/// What one [`start_clients`] round left to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkStarts {
    /// Every active link was handled.
    Complete,
    /// The links or a link's keys could not be read: try again with a
    /// growing delay.
    Retry,
    /// A sibling install sharing the database holds a link's dial lease:
    /// look again every [`consent::CONSENT_POLL`], since a released lease
    /// signals nothing here.
    SiblingDials,
}

/// Longest gap between two reads of `library_links` while every link has a
/// client. A join written by this daemon starts its client at once (and
/// commits to the table signal the supervisor); this bounds how late a join
/// the CLI recorded in another process is noticed.
const LINK_POLL: Duration = Duration::from_secs(30);

/// How long a link's dial lease lasts unrenewed. The watcher renews it
/// every [`consent::CONSENT_POLL`], so a dialing install that dies hands
/// the link to a sibling within this long.
#[doc(hidden)]
pub const DIAL_LEASE_TTL: Duration = Duration::from_secs(30);

/// The lease an install holds while it dials the parent library
/// `library_id`.
///
/// Shared branches of a library that is itself a branch share its
/// `library_links` rows and node keys, so only the holder dials: two
/// clients as the same node would replace each other's connection, and
/// each `catalog.begin` would bump the fence and lose the other's batches.
#[doc(hidden)]
pub fn dial_lease_name(library_id: &str) -> String {
    format!("library-link.dial:{library_id}")
}

/// The dial lease a running client holds, shared between its watcher
/// (which renews it) and its task (which releases it once the client and
/// its helpers have exited).
#[doc(hidden)]
pub type HeldDialLease = Arc<Mutex<Option<LibraryLease>>>;

/// Gives up the dial lease in `held`, so a sibling install may dial at
/// once. A failed release only delays the sibling until the lease expires.
async fn release_dial_lease(library: &LibraryStore, held: &HeldDialLease) {
    let lease = held
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take();
    if let Some(lease) = lease {
        if let Err(err) = release_lease(library, &lease).await {
            tracing::debug!(lease = %lease.name, error = %err, "library link dial lease not released; it expires");
        }
    }
}

/// Stops a link's client (through `stop`) once its row is gone, no longer
/// active, or enrolled as another node than `node_id` (the one the client
/// runs as), when `shutdown` (the store's) turns true, or when the dial
/// lease in `lease` (renewed on every poll; empty in tests) is lost.
///
/// # Returns
///
/// Why the client was stopped. On [`LinkStop::Replaced`],
/// [`LinkStop::Inactive`] and [`LinkStop::LeaseLost`] the caller lets the
/// supervisor start the library's next enrollment (the new node, a later
/// join, or the link again once the lease is free).
#[doc(hidden)]
pub async fn stop_when_inactive(
    library: LibraryStore,
    library_id: String,
    node_id: String,
    stop: Arc<watch::Sender<bool>>,
    mut shutdown: watch::Receiver<bool>,
    lease: HeldDialLease,
) -> LinkStop {
    let mut poll = tokio::time::interval(consent::CONSENT_POLL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    let _ = stop.send(true);
                    return LinkStop::Shutdown;
                }
            }
            _ = poll.tick() => match load_library_link(&library, &library_id).await {
                Ok(Some(link)) if link.is_active() && link.remote_node_id == node_id => {
                    if !renew_dial_lease(&library, &lease).await {
                        tracing::info!(%library_id, "this install lost the library link's dial lease (a sibling sharing the library may hold it); stopping this client");
                        let _ = stop.send(true);
                        return LinkStop::LeaseLost;
                    }
                }
                Ok(Some(link)) if link.is_active() => {
                    tracing::info!(
                        %library_id,
                        previous_node_id = %node_id,
                        node_id = %link.remote_node_id,
                        "the library link was re-enrolled as another node; restarting its client"
                    );
                    let _ = stop.send(true);
                    return LinkStop::Replaced;
                }
                Ok(_) => {
                    tracing::info!(%library_id, "the library link is no longer active; stopping its client");
                    let _ = stop.send(true);
                    return LinkStop::Inactive;
                }
                // A failed read is not a departure; the next poll retries.
                Err(err) => tracing::warn!(%library_id, error = %err, "could not re-read the library link"),
            },
        }
    }
}

/// Renews the dial lease in `held`: `false` once another install holds
/// it, or once a failed renewal finds the lease already expired (a sibling
/// may have taken it). A failed write before then is not a loss: the next
/// poll retries. An empty `held` always keeps.
async fn renew_dial_lease(library: &LibraryStore, held: &HeldDialLease) -> bool {
    let lease = held
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    let Some(lease) = lease else {
        return true;
    };
    match renew_lease(library, &lease, DIAL_LEASE_TTL).await {
        Ok(Some(renewed)) => {
            *held.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(renewed);
            true
        }
        Ok(None) => {
            held.lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take();
            false
        }
        Err(err) => {
            tracing::warn!(lease = %lease.name, error = %err, "could not renew the library link dial lease");
            if lease.is_held_at(chrono::Utc::now().timestamp_millis()) {
                return true;
            }
            held.lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take();
            false
        }
    }
}

/// One running link client in this process.
struct RunningLink {
    /// Distinguishes this run from a later one for the same link.
    serial: u64,
    /// The node the client runs as, so a join can wait for its own
    /// enrollment's client rather than the one it replaced.
    node_id: String,
    /// Stops the client (and, through it, its consent supervisor).
    stop: Arc<watch::Sender<bool>>,
    /// The client: Leave library's `node.leaving` and the operator's
    /// requests to the owner ([`link_handle`]) go through it.
    handle: HostClientHandle,
}

/// Running link clients, by parent library id.
static RUNNING: LazyLock<Mutex<HashMap<String, RunningLink>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Serial for the next started client.
static NEXT_RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The running table, recovering from a poisoned lock (each critical
/// section is one map operation).
fn running() -> std::sync::MutexGuard<'static, HashMap<String, RunningLink>> {
    RUNNING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// True while a client for `library_id` runs in this process (tests).
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn is_link_running(library_id: &str) -> bool {
    running().contains_key(library_id)
}

/// The running client of the link to library `library_id` as
/// `node_id` (the node the link names now), so operator requests
/// (`POST /api/config/libraries/{id}/scan`) reach the owner over that
/// enrollment's socket, never one a re-join replaced.
#[doc(hidden)]
pub fn link_handle(library_id: &str, node_id: &str) -> Option<HostClientHandle> {
    running()
        .get(library_id)
        .filter(|run| run.node_id == node_id)
        .map(|run| run.handle.clone())
}

/// True while a client for `library_id` runs in this process as
/// `node_id` (a client of an enrollment a re-join replaced does not count).
fn is_node_running(library_id: &str, node_id: &str) -> bool {
    running()
        .get(library_id)
        .is_some_and(|run| run.node_id == node_id)
}

/// Links whose client the transport policy refused: the supervisor's poll
/// does not retry them, so the failure is logged once. A join through this
/// daemon clears the entry, and any new enrollment (a new node id, the
/// CLI's included) is tried afresh.
static FAILED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// The failed set, recovering from a poisoned lock.
fn failed() -> std::sync::MutexGuard<'static, HashSet<String>> {
    FAILED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A link's entry in the failed set: a new enrollment (a new node id) is
/// tried again.
fn failure_key(link: &LibraryLink) -> String {
    format!("{}\0{}", link.parent_library_id, link.remote_node_id)
}

/// Bumped by [`start_link_now`] so every running supervisor starts the
/// links it has no client for at once, instead of at its next poll.
static JOINED: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

/// How long [`start_link_now`] waits for the supervisor to start a client:
/// longer than [`consent::CONSENT_POLL`], within which a replaced
/// enrollment's client is stopped.
pub(super) const START_NOW_TIMEOUT: Duration = Duration::from_secs(12);

/// Starts a client for `library_id` now (a join through this daemon), with
/// no restart: the supervisor started by [`spawn_library_links`] is woken
/// to start the link, and this waits up to `START_NOW_TIMEOUT` for a
/// client running as the link's current node. A client of an enrollment
/// the join replaced is stopped first (within [`consent::CONSENT_POLL`]),
/// so a join over a still-active link can take that long.
///
/// # Returns
///
/// Whether a client for the link's current enrollment runs.
pub async fn start_link_now(state: &Arc<AppState>, library_id: &str) -> bool {
    let library = state.library_snapshot().await;
    let Ok(Some(link)) = load_library_link(&library, library_id).await else {
        return false;
    };
    if !link.is_active() {
        return false;
    }
    failed().remove(&failure_key(&link));
    JOINED.send_modify(|joined| *joined = joined.wrapping_add(1));
    let deadline = tokio::time::Instant::now() + START_NOW_TIMEOUT;
    while !is_node_running(library_id, &link.remote_node_id) {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    true
}

/// How long Leave library waits for the owner to answer `node.leaving`.
pub const LEAVE_NOTICE_TIMEOUT: Duration = Duration::from_secs(10);

/// Leave library: tells the owner (`node.leaving`, through the running
/// client of the node the link names or, when none runs here as that node,
/// a short connection with the link's keys), then marks that node's link
/// `left`, deletes its node keys, and stops the client. A link a join
/// enrolled as another node meanwhile is not left (an error).
///
/// # Arguments
///
/// * `node_id` - when set, the node the caller means to leave: a link now
///   enrolled as another node is kept and the answer is `None`.
///
/// # Returns
///
/// The link as it now stands and whether the owner accepted the notice;
/// `None` when there is no such link, or it names another node than
/// `node_id`.
///
/// # Errors
///
/// Returns the read or write error of the local leave.
pub async fn leave_link(
    state: &Arc<AppState>,
    library_id: &str,
    node_id: Option<&str>,
) -> bookclerk_library::Result<Option<(LibraryLink, bool)>> {
    let library = state.library_snapshot().await;
    let Some(link) = load_library_link(&library, library_id).await? else {
        return Ok(None);
    };
    if node_id.is_some_and(|node_id| node_id != link.remote_node_id) {
        return Ok(None);
    }
    // Only a client running as the node the link names may say it leaves;
    // one of an enrollment a re-join replaced would revoke the wrong node.
    let handle = link_handle(library_id, &link.remote_node_id);
    let notified = if !link.is_active() {
        false
    } else if let Some(handle) = handle {
        matches!(
            tokio::time::timeout(LEAVE_NOTICE_TIMEOUT, handle.request(Body::NodeLeaving {})).await,
            Ok(Some(frame)) if matches!(frame.body, Body::Accepted {})
        )
    } else {
        match load_library_link_keys(&library, &link).await {
            Ok(keys) => {
                let files_dir = state.config.read().await.paths().files_dir.clone();
                bookclerk_node_client::announce_leaving(
                    link.clone(),
                    keys,
                    env!("CARGO_PKG_VERSION"),
                    Box::new(NodeSampler::new(&files_dir)),
                    LEAVE_NOTICE_TIMEOUT,
                )
                .await
            }
            Err(_) => false,
        }
    };
    // Only the node the owner was told about is left.
    let left = leave_library_link(&library, library_id, Some(&link.remote_node_id)).await?;
    if left.is_some() {
        // The person's state stops travelling over the link; what only it
        // brought here goes with it.
        library
            .forget_person_link(&format!("library:{library_id}"))
            .await?;
    }
    // A client already running for a newer join of this library is kept.
    let run = {
        let mut running = running();
        let ours = running
            .get(library_id)
            .is_some_and(|run| run.node_id == link.remote_node_id);
        if ours {
            running.remove(library_id)
        } else {
            None
        }
    };
    if let Some(run) = run {
        let _ = run.stop.send(true);
    }
    Ok(left.map(|left| (left, notified)))
}

/// How long a stopped host client may take to exit after a database swap
/// before its task is aborted.
const CLIENT_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Waits up to [`CLIENT_STOP_TIMEOUT`] for a stopped `task` to exit, then
/// aborts it.
#[doc(hidden)]
pub async fn join_or_abort(task: JoinHandle<()>) {
    // The guard aborts a task that did not stop in time, and also one
    // whose wait is itself dropped (an aborted caller).
    let mut guard = AbortOnDrop(Some(task));
    if let Some(task) = guard.0.as_mut() {
        let _ = tokio::time::timeout(CLIENT_STOP_TIMEOUT, task).await;
    }
}

/// A task aborted when its guard drops (a no-op once it finished), so a
/// task spawned for a link's client goes with that client's task when
/// [`join_or_abort`] aborts it.
#[doc(hidden)]
pub struct AbortOnDrop<T>(pub Option<JoinHandle<T>>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// Starts the library-link supervisor: one host client per active link of
/// the live library, restarted on the new store whenever
/// [`AppState::library_swaps`] changes.
pub fn spawn_library_links(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("library_link", supervise_library_links(state));
}

/// First delay before the active links are read again after a failed read.
const LINK_RETRY_MIN: Duration = Duration::from_secs(5);

/// Longest delay between attempts to read the active links again.
const LINK_RETRY_MAX: Duration = Duration::from_secs(300);

/// Reads this install's `integrations.public_origin` for a link's
/// heartbeat, so its library labels it a remote branch (or a local one
/// when unset). The heartbeat samples on a blocking thread, where the
/// config lock may be waited on.
fn public_origin_source(state: &Arc<AppState>) -> capacity::PublicOriginSource {
    let state = Arc::clone(state);
    Box::new(move || {
        let cfg = state.config.blocking_read();
        crate::origin::configured_public_origin(cfg.integrations.effective_public_origin())
    })
}

/// Runs the clients of the live library's active links until the library
/// is swapped, then stops them (waiting for each to exit, so the same
/// node never dials twice) and starts the new store's set.
///
/// Links joined while it runs are started at once for a join through this
/// daemon ([`start_link_now`]), on the next commit to `library_links` in
/// this process, and within [`LINK_POLL`] for one the CLI recorded. When the links or a link's keys could not be read,
/// the read is retried with a growing delay ([`LINK_RETRY_MIN`] to
/// [`LINK_RETRY_MAX`]) and only the links not yet running are started, so a
/// transient database error at startup does not leave an enrolled node
/// undialed. A link whose client stopped because it was re-enrolled as
/// another node is started again, as the new node, once that client has
/// exited.
async fn supervise_library_links(state: Arc<AppState>) {
    let mut swaps = state.library_swaps.subscribe();
    let mut joins = JOINED.subscribe();
    let mut link_commits = bookclerk_library::commit_signal::subscribe(
        bookclerk_library::commit_signal::CommitTopic::Links,
    );
    loop {
        // Mark the current swap seen before reading the library, so a swap
        // published after this read always wakes the wait below.
        swaps.borrow_and_update();
        let library = state.library_snapshot().await;
        let (stop, shutdown) = watch::channel(false);
        // Libraries whose client exited for anything but a swap (re-enrolled,
        // left, inactive or revoked), so a later enrollment can start.
        let (relink, mut relinks) = mpsc::unbounded_channel();
        let mut running = BTreeSet::new();
        let mut clients = Vec::new();
        let mut retry = LINK_RETRY_MIN;
        // Once per store: state of libraries left or revoked while this
        // daemon was not running (or whose purge failed last time).
        if let Ok(links) = list_library_links(&library).await {
            purge_departed_link_state(&state, &library, &links).await;
        }
        let swapped = loop {
            joins.borrow_and_update();
            let complete = start_clients(
                &state,
                &library,
                &shutdown,
                &relink,
                &mut running,
                &mut clients,
            )
            .await;
            let wait = match complete {
                LinkStarts::Complete => LINK_POLL,
                LinkStarts::SiblingDials => consent::CONSENT_POLL,
                LinkStarts::Retry => retry,
            };
            tokio::select! {
                changed = swaps.changed() => break changed.is_ok(),
                () = link_commits.changed() => link_commits.mark_seen(),
                Some(library_id) = relinks.recv() => {
                    running.remove(&library_id);
                    bookclerk_config::task::spawn(purge_after_grace(
                        Arc::clone(&state),
                        library.clone(),
                        library_id,
                        shutdown.clone(),
                    ));
                }
                Ok(()) = joins.changed() => {}
                () = tokio::time::sleep(wait) => {
                    if complete == LinkStarts::Retry {
                        retry = (retry * 2).min(LINK_RETRY_MAX);
                    }
                }
            }
        };
        let _ = stop.send(true);
        for client in clients {
            join_or_abort(client).await;
        }
        if !swapped {
            return;
        }
        tracing::info!("database swapped; restarting library links on the new store");
    }
}

/// How long after a link's client stops its plugin state is purged: the
/// client aborts its jobs without waiting, so their guests get this long to
/// finish tearing down before their directories go.
const PURGE_GRACE: Duration = Duration::from_secs(30);

/// After [`PURGE_GRACE`], deletes the plugin state of the library with
/// `library_id` if its link is still not active (left or revoked, and not
/// joined again meanwhile).
///
/// The purge is cancelled when `store_stopped` turns true (the database
/// was swapped or the daemon is stopping): the state directory is keyed by
/// library id only, so a swapped-in store may hold an active link to the
/// same library, and only that store may decide. Its own startup purge
/// covers the link if it is departed there too.
#[doc(hidden)]
pub async fn purge_after_grace(
    state: Arc<AppState>,
    library: LibraryStore,
    library_id: String,
    mut store_stopped: watch::Receiver<bool>,
) {
    tokio::select! {
        () = tokio::time::sleep(PURGE_GRACE) => {}
        _ = store_stopped.wait_for(|stopped| *stopped) => return,
    }
    if purge_cancelled(&store_stopped) {
        return;
    }
    match load_library_link(&library, &library_id).await {
        Ok(Some(link)) if !purge_cancelled(&store_stopped) => {
            purge_departed_link_state(&state, &library, &[link]).await;
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(%library_id, error = %err, "could not read the link to purge its plugin state; it is retried at the next start");
        }
    }
}

/// Whether a deferred purge must not run because the store it read was
/// swapped out or the daemon is stopping (`store_stopped` is true, or its
/// sender is gone).
#[doc(hidden)]
pub fn purge_cancelled(store_stopped: &watch::Receiver<bool>) -> bool {
    *store_stopped.borrow() || store_stopped.has_changed().is_err()
}

/// Deletes the plugin state (and window books, in `library`, the store
/// `links` came from) kept for each library in `links` this install
/// left or was revoked from, so a library's plugin caches and logins do
/// not outlive the membership.
///
/// Runs once per store when the supervisor starts (no client is running
/// yet) and [`PURGE_GRACE`] after a link's client stops. Only links the
/// live store records as not active are purged: a subtree this store does
/// not know (another database's links) is left alone. A purge that fails
/// is logged and tried again at the next start.
#[doc(hidden)]
pub async fn purge_departed_link_state(
    state: &Arc<AppState>,
    library: &LibraryStore,
    links: &[LibraryLink],
) {
    let departed: Vec<_> = links
        .iter()
        .filter(|link| !link.is_active())
        .map(|link| {
            (
                link.parent_library_id.clone(),
                bookclerk_plugin_host::LinkStateDir::for_library(&link.parent_library_id),
            )
        })
        .collect();
    if departed.is_empty() {
        return;
    }
    // The person's book list from a library this install left or that
    // revoked it goes too, from the store whose links these are.
    for (library_id, _) in &departed {
        if let Err(err) = bookclerk_control_plane::clear_window_books(library, library_id).await {
            tracing::warn!(%library_id, error = %err, "could not clear a departed library's window books; retrying at the next start");
        }
        // So does the person's state exchange with it, whether this
        // install left or the library revoked it.
        if let Err(err) = library
            .forget_person_link(&person_sync::library_link(library_id))
            .await
        {
            tracing::warn!(%library_id, error = %err, "could not forget a departed library's person link; retrying at the next start");
        }
        // And every patron's own link to it.
        crate::clerk_link::patrons::retire_patron_links_of(library, library_id).await;
    }
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let purged = bookclerk_config::task::spawn_blocking(move || {
        for (library_id, dir) in departed {
            if let Err(err) = bookclerk_plugin_host::purge_link_plugin_state(&files_dir, &dir) {
                tracing::warn!(%library_id, error = %err, "could not delete a departed library's plugin state; retrying at the next start");
            }
        }
    })
    .await;
    if let Err(err) = purged {
        tracing::warn!(error = %err, "plugin state purge task failed");
    }
}

/// Starts one host client per active link in `library` that is not yet in
/// `running`, each stopping when `shutdown` turns true, and adds it to
/// `running` and `clients`. A client stopped because its link was
/// re-enrolled as another node sends its library id on `relink` once it
/// and its consent supervisor have exited; one stopped because its link
/// is no longer active, or revoked, sends it too, so a later join of the
/// same library is started. A link the transport policy refused is skipped
/// until it is enrolled again.
///
/// # Returns
///
/// Whether every active link was handled (started, or refused for a reason
/// a retry would not change), must be tried again, or waits for a sibling
/// install's dial lease.
async fn start_clients(
    state: &Arc<AppState>,
    library: &LibraryStore,
    shutdown: &watch::Receiver<bool>,
    relink: &mpsc::UnboundedSender<String>,
    running: &mut BTreeSet<String>,
    clients: &mut Vec<JoinHandle<()>>,
) -> LinkStarts {
    let links = match list_library_links(library).await {
        Ok(links) => links,
        Err(err) => {
            tracing::warn!(error = %err, "could not read library links; retrying");
            return LinkStarts::Retry;
        }
    };
    let mut complete = true;
    let mut sibling_dials = false;
    let pending: Vec<_> = {
        let failed = failed();
        links
            .into_iter()
            .filter(|link| {
                link.is_active()
                    && !running.contains(&link.parent_library_id)
                    && !failed.contains(&failure_key(link))
            })
            .collect()
    };
    if pending.is_empty() {
        return LinkStarts::Complete;
    }
    let (files_dir, config) = {
        let cfg = state.config.read().await;
        (cfg.paths().files_dir.clone(), cfg.clone())
    };
    // The dial lease's holder: this install, not the node the link enrolled
    // (shared branches share that), so a restart takes its own lease back.
    let holder = match load_or_create_node_identity(&files_dir) {
        Ok(identity) => identity.node_id,
        Err(err) => {
            tracing::warn!(error = %err, "node identity unavailable; library links not dialed yet");
            return LinkStarts::Retry;
        }
    };
    // A failed discovery approves no platform plugin automatically.
    let platform_installs: std::collections::BTreeMap<
        String,
        bookclerk_plugin_host::LocalPlatformInstall,
    > = bookclerk_config::task::spawn_blocking(move || consent::platform_installs(&config))
        .await
        .unwrap_or_default();
    for link in pending {
        let lease = match acquire_lease(
            library,
            &dial_lease_name(&link.parent_library_id),
            &holder,
            DIAL_LEASE_TTL,
        )
        .await
        {
            Ok(Some(lease)) => lease,
            // A sibling install sharing this database dials it; this one
            // tries again each poll and takes over once that lease expires.
            Ok(None) => {
                sibling_dials = true;
                continue;
            }
            Err(err) => {
                tracing::warn!(library_id = %link.parent_library_id, error = %err, "library link dial lease unavailable; not connecting yet");
                complete = false;
                continue;
            }
        };
        let lease: HeldDialLease = Arc::new(Mutex::new(Some(lease)));
        let keys = match load_library_link_keys(library, &link).await {
            Ok(keys) => keys,
            Err(err) => {
                // Fail closed: without its keys the link is not dialed.
                tracing::error!(
                    library_id = %link.parent_library_id,
                    error = %err,
                    "library link keys unavailable; not connecting yet"
                );
                release_dial_lease(library, &lease).await;
                complete = false;
                continue;
            }
        };
        let library_id = link.parent_library_id.clone();
        let node_id = link.remote_node_id.clone();
        let failure = failure_key(&link);
        let serial = NEXT_RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The link's share of the machine: its claims stop there, and its
        // heartbeat reports the library only that part.
        let share = state.capacity.register(&library_id, serial, link.max_jobs);
        let share_entry =
            capacity::ShareEntry::new(Arc::clone(&state.capacity), &library_id, serial);
        let config = HostClientConfig {
            link,
            keys,
            software_version: env!("CARGO_PKG_VERSION").into(),
            incarnation: current_process_incarnation().into(),
            max_jobs: HOST_MAX_JOBS,
            claim_kinds: HOST_RUNNABLE_KINDS
                .iter()
                .map(|kind| (*kind).to_string())
                .collect(),
            // The supervisor re-reads deployments on each connection first.
            claims_after_refresh: true,
            timing: ClientTiming::default(),
            share: Some(share.clone()),
        };
        let catalog = Arc::new(RemoteCatalog::default());
        let runner = TransportRunner::new(
            host_jobs::HostJobTransport::new(host_jobs::GuestHost::new(
                Arc::clone(state),
                files_dir.clone(),
                &library_id,
            )),
            Arc::clone(&catalog),
        );
        let (client, handle) = match HostClient::new(
            config,
            runner,
            Box::new(capacity::ShareSampler::new(
                NodeSampler::new(&files_dir),
                share,
                Arc::clone(&state.capacity),
                public_origin_source(state),
            )),
        ) {
            Ok(started) => started,
            Err(err) => {
                tracing::error!(%library_id, error = %err, "library link refused by the transport policy");
                failed().insert(failure);
                release_dial_lease(library, &lease).await;
                continue;
            }
        };
        running.insert(library_id.clone());
        // The link's consent supervisor stops with its client: on a swap,
        // when the client is revoked, or when its task is aborted (the
        // guard aborts it with the task).
        let (link_stop, link_shutdown) = watch::channel(false);
        let supervisor = AbortOnDrop(Some(bookclerk_config::task::spawn(
            consent::LinkSupervisor {
                library: library.clone(),
                files_dir: files_dir.clone(),
                handle: handle.clone(),
                catalog,
                platform_installs: platform_installs.clone(),
            }
            .run(link_shutdown.clone()),
        )));
        // The link's catalog sync (a branch sharing its books with this
        // library) stops with its client the same way.
        let catalog_sync = AbortOnDrop(Some(bookclerk_config::task::spawn(
            catalog_sync::CatalogSync::new(
                library.clone(),
                library_id.clone(),
                handle.clone(),
                catalog_sync::DaemonShelf {
                    state: Arc::clone(state),
                },
            )
            .run(link_shutdown.clone()),
        )));
        // The link's catalog answers (the library asking what this branch
        // can supply) stop with its client the same way.
        let catalog_answers = AbortOnDrop(Some(bookclerk_config::task::spawn(
            catalog_lookup::CatalogAnswerer {
                library: library.clone(),
                library_id: library_id.clone(),
                handle: handle.clone(),
            }
            .run(link_shutdown.clone()),
        )));
        // The link's person sync (this install's person's listening,
        // bookmarks, ratings, follows and exclusions, both ways) stops with
        // its client the same way.
        let person_sync = AbortOnDrop(Some(bookclerk_config::task::spawn(
            person_sync::PersonSync {
                library: library.clone(),
                library_id: library_id.clone(),
                handle: handle.clone(),
            }
            .run(link_shutdown.clone()),
        )));
        // The link's Discover picks (this install's person's feed and the
        // library's, traded both ways) stop with its client the same way.
        let linked_feed = AbortOnDrop(Some(bookclerk_config::task::spawn(
            linked_feed::LinkedFeedSync {
                library: library.clone(),
                library_id: library_id.clone(),
                handle: handle.clone(),
                ranker: linked_feed::DaemonRanker {
                    state: Arc::clone(state),
                },
            }
            .run(link_shutdown.clone()),
        )));
        // The link's interlibrary requests (the library asking this branch
        // for a book it listed) stop with its client the same way.
        let request_taker = AbortOnDrop(Some(bookclerk_config::task::spawn(
            requests::RequestTaker {
                library: library.clone(),
                library_id: library_id.clone(),
                handle: handle.clone(),
                acquirer: requests::DaemonAcquirer {
                    state: Arc::clone(state),
                },
            }
            .run(link_shutdown.clone()),
        )));
        // The link's window reader (the library's books, marked where they
        // are this install's person's) stops with its client the same way.
        let window_reader = AbortOnDrop(Some(bookclerk_config::task::spawn(
            window::WindowReader {
                library: library.clone(),
                library_id: library_id.clone(),
                handle: handle.clone(),
            }
            .run(link_shutdown.clone()),
        )));
        // The link's sign-in pusher (this branch keeping its person's
        // single-keeper accounts fresh there) stops with its client too.
        let sign_ins = AbortOnDrop(Some(bookclerk_config::task::spawn(
            keeper::SignInPusher {
                state: Arc::clone(state),
                library: library.clone(),
                library_id: library_id.clone(),
                handle: handle.clone(),
                schedule: keeper::RefreshSchedule::default(),
            }
            .run(link_shutdown),
        )));
        // The client stops on a swap (forwarded from `shutdown`), once its
        // link is no longer active, once it is enrolled as another node, or
        // at once on Leave library ([`leave_link`]).
        let (client_stop, client_shutdown) = watch::channel(false);
        let client_stop = Arc::new(client_stop);
        running_insert(
            &library_id,
            RunningLink {
                serial,
                node_id: node_id.clone(),
                stop: Arc::clone(&client_stop),
                handle,
            },
        );
        // Drops the entry however the task ends, an abort after a swap
        // included.
        let listed = RunningEntry {
            library_id: library_id.clone(),
            serial,
        };
        let watcher = AbortOnDrop(Some(bookclerk_config::task::spawn(stop_when_inactive(
            library.clone(),
            library_id.clone(),
            node_id.clone(),
            client_stop,
            shutdown.clone(),
            Arc::clone(&lease),
        ))));
        let library = library.clone();
        let relink = relink.clone();
        clients.push(bookclerk_config::task::spawn(async move {
            let exit = client.run(client_shutdown).await;
            drop(listed);
            drop(share_entry);
            let _ = link_stop.send(true);
            // All exit before a client for a new enrollment can start, so
            // one library never has two consent supervisors (or two catalog
            // syncs, answerers, person syncs, feed trades, request takers, window readers
            // or sign-in pushers). They wind down side by side, so the client's exit
            // waits for the slowest of them only.
            let (
                mut supervisor,
                mut catalog_sync,
                mut catalog_answers,
                mut person_sync,
                mut linked_feed,
                mut request_taker,
                mut window_reader,
                mut sign_ins,
            ) = (
                supervisor,
                catalog_sync,
                catalog_answers,
                person_sync,
                linked_feed,
                request_taker,
                window_reader,
                sign_ins,
            );
            tokio::join!(
                async {
                    if let Some(supervisor) = supervisor.0.take() {
                        join_or_abort(supervisor).await;
                    }
                },
                async {
                    if let Some(catalog_sync) = catalog_sync.0.take() {
                        join_or_abort(catalog_sync).await;
                    }
                },
                async {
                    if let Some(catalog_answers) = catalog_answers.0.take() {
                        join_or_abort(catalog_answers).await;
                    }
                },
                async {
                    if let Some(person_sync) = person_sync.0.take() {
                        join_or_abort(person_sync).await;
                    }
                },
                async {
                    if let Some(linked_feed) = linked_feed.0.take() {
                        join_or_abort(linked_feed).await;
                    }
                },
                async {
                    if let Some(request_taker) = request_taker.0.take() {
                        join_or_abort(request_taker).await;
                    }
                },
                async {
                    if let Some(window_reader) = window_reader.0.take() {
                        join_or_abort(window_reader).await;
                    }
                },
                async {
                    if let Some(sign_ins) = sign_ins.0.take() {
                        join_or_abort(sign_ins).await;
                    }
                },
            );
            let mut watcher = watcher;
            if exit != ClientExit::Revoked {
                if let Some(stopped) = watcher.0.as_mut() {
                    // A stop for a swap ends with the store; any other lets
                    // the supervisor start the library's next enrollment.
                    let stopped = stopped.await;
                    release_dial_lease(&library, &lease).await;
                    if matches!(
                        stopped,
                        Ok(LinkStop::Replaced | LinkStop::Inactive | LinkStop::LeaseLost)
                    ) {
                        let _ = relink.send(library_id);
                    }
                }
                return;
            }
            drop(watcher);
            release_dial_lease(&library, &lease).await;
            // The link belongs to the store it was read from. Only the
            // enrollment this client ran as, and only while active, is
            // revoked: a re-enrollment recorded meanwhile keeps its new
            // link, and a Leave library racing the close stays `left`.
            for attempt in 0..5u32 {
                match mark_library_link_revoked(&library, &library_id, &node_id).await {
                    Ok(true) => {
                        crate::live::poke(bookclerk_control_plane::LiveTopic::Libraries);
                        break;
                    }
                    Ok(false) => {
                        tracing::info!(%library_id, %node_id, "revoked enrollment was already left or replaced; keeping the link as it is");
                        break;
                    }
                    Err(err) => {
                        tracing::warn!(%library_id, error = %err, "could not mark the library link revoked");
                        tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                    }
                }
            }
            // The supervisor re-reads the link before it dials: a revoked or
            // left one is started only once joined again, and one still
            // active after failed writes is retried (and refused again).
            let _ = relink.send(library_id);
        }));
    }
    if !complete {
        LinkStarts::Retry
    } else if sibling_dials {
        LinkStarts::SiblingDials
    } else {
        LinkStarts::Complete
    }
}

/// Records `run` as the running client of `library_id`. A client still
/// listed for the link (one stopped on a swap or a re-enrollment that has
/// not exited yet) is replaced: Leave library then reaches the new one.
fn running_insert(library_id: &str, run: RunningLink) {
    running().insert(library_id.to_owned(), run);
}

/// A client's entry in the running table, dropped with the client's task
/// (when it returns, or is aborted).
struct RunningEntry {
    /// The link the entry is for.
    library_id: String,
    /// The run that owns the entry.
    serial: u64,
}

impl Drop for RunningEntry {
    /// Drops the entry of `library_id` if it is still this run's (a later
    /// client for the link keeps its own).
    fn drop(&mut self) {
        let mut table = running();
        if table
            .get(&self.library_id)
            .is_some_and(|run| run.serial == self.serial)
        {
            table.remove(&self.library_id);
        }
    }
}
