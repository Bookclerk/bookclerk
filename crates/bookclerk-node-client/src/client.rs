//! The host's connection to its owner (H-4 design, section 3).
//!
//! [`HostClient::run`] keeps one authenticated socket to the owner:
//!
//! 1. Dial under the transport policy ([`crate::OwnerEndpoint`]).
//! 2. `hello` (listing every fence this host still holds), `challenge`,
//!    `auth`: the challenge must name the library this host enrolled into,
//!    or nothing is signed; the signature covers the origin this host
//!    dialed. `welcome` carries the connection's owner box key.
//! 3. When the hello listed fences, the owner's `resumed` says which are
//!    still this host's; work under a lost fence is cancelled and its
//!    result discarded.
//! 4. While connected: a `heartbeat` every [`ClientTiming::heartbeat_interval`]
//!    (the host shows up in `node_status` like any node), pings every
//!    [`ClientTiming::ping_interval`], an idle close after
//!    [`ClientTiming::idle_timeout`], and every `wake` is handed to
//!    [`HostClientHandle::subscribe_wakes`] subscribers and then acked. A
//!    wake no subscriber receives is not acked: the owner keeps the
//!    delivery and sends it again (after its lease, or on the next
//!    connection). A heartbeat or claim the owner does not answer in
//!    [`ClientTiming::request_timeout`] is retried with backoff from
//!    [`ClientTiming::backoff_min`] to [`ClientTiming::backoff_max`]; those
//!    loops end only with their connection.
//! 5. With [`HostClientConfig::max_jobs`] above zero, a claim loop pulls
//!    jobs, but only while [`HostClientConfig::claim_kinds`] and the
//!    consented plugin set ([`HostClientHandle::set_consented_plugins`])
//!    are both non-empty; each claim carries both as its filter, so the
//!    owner never hands this host a job of a plugin its operator did not
//!    approve. A job whose plugins are not all consented when it arrives,
//!    or whose consent is revoked while it runs, is cancelled and given
//!    back with `release` (unspent) instead of being reported. That
//!    includes a job that finished but whose report was still waiting
//!    for a connection: the owner runs it again, so its side effects
//!    (uploads, local writes) may happen twice.
//!    With a [`HostClientConfig::share`], the loop holds no more jobs than
//!    that share of the machine: it waits for the share to grow or a held
//!    job to finish instead of claiming, and a share that shrinks cancels
//!    nothing.
//!    Each job runs on its own task through the [`HostJobRunner`],
//!    with its secrets opened by this node's box key; a renewer extends
//!    the lease every third of it; the result is reported with `complete`
//!    or `fail` under the fence. Job tasks outlive a connection: renewals
//!    and the final report wait for the next one, whose hello resumes the
//!    fence. A job whose lease the owner has not confirmed (by `work` or
//!    `renewed`) within its length is cancelled as lost, connected or
//!    not, so it never runs past a lease the owner may have handed on. A
//!    `work` answering a claim that already timed out is given back at
//!    once with `release` (reason [`CLAIM_ABANDONED`]) under its fence.
//! 6. On disconnect the client backs off from
//!    [`ClientTiming::backoff_min`] to [`ClientTiming::backoff_max`] with
//!    jitter, and the backoff resets after a welcomed connection. A close
//!    with [`CLOSE_REVOKED`] ends the client for good
//!    ([`ClientExit::Revoked`]) and cancels every held job. Shutdown
//!    cancels every held job the same way, so no job task outlives the
//!    client.
//!
//! Nothing secret is ever frame text: job secrets arrive sealed to this
//! node's box key and write-backs leave sealed to the owner's per-connection
//! key. Log lines name jobs, fences and close codes only.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::Instrument as _;

use base64::Engine as _;
use bookclerk_control_plane::{
    LibraryLink, LibraryLinkKeys, NodeHeartbeat, NodeSampler, NODE_HEARTBEAT_INTERVAL,
};
use bookclerk_node_proto::{
    claimed_problem, decode_nonce, encode_nonce, open_account_reconcile, open_instance_secrets,
    open_secrets, open_upload_token, questions_problem, seal_account_offer, seal_secret_update,
    sign_artifact_request, sign_auth, validate_box_public_key, window_page_problem, AccountBundle,
    ArtifactRequest, AuthContext, Body, BranchRequest, CarriedAccount, CatalogRef, CatalogTitle,
    ClaimFilter, ClaimScope, Frame, HeldFence, KeeperOutcome, LibraryKey, LookupAnswer, LookupWork,
    OfferedFile, RequestOutcome, SealError, SecretEntry, SecretRef, SecretValue, SigningKey,
    UploadAnswer, UploadCommitRequest, WelcomeContext, WindowCursor, WindowWork,
    ACCOUNT_BUNDLE_VERSION, ARTIFACTS_PATH, CATALOG_ITEM, CLOSE_PROTOCOL, CLOSE_REVOKED,
    HANDSHAKE_TIMEOUT_SECS, IDLE_TIMEOUT_SECS, ITEM_JOB, NONCE_LEN, PING_INTERVAL_SECS,
    SEND_QUEUE_FRAMES, UPLOADS_PATH, UPLOAD_AUTH_SCHEME, UPLOAD_PART_BYTES,
};
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt as _, StreamExt as _};
use rand::RngExt as _;
use tokio::sync::{broadcast, mpsc, oneshot, watch, Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;
use zeroize::Zeroizing;

use crate::endpoint::{
    DialError, OwnerEndpoint, OwnerSocket, Patience, UploadSource, OUTAGE_LIMIT, OUTAGE_WAITS,
};
use crate::jobs::{
    HandedSecrets, HostJob, HostJobCtx, HostJobError, HostJobRunner, HostUpload, OfferCommit,
    OwnerCallError, WriteBackError, UNSUPPORTED,
};

/// Error kind reported when a job's secrets do not open with this node's
/// box key.
pub const SECRETS_UNOPENABLE: &str = "secrets_unopenable";

/// Release reason for a job whose plugins this host's operator has not
/// (or no longer) approved.
pub const AWAITING_HOST_CONSENT: &str = "awaiting_host_consent";

/// Release reason for a job of a kind this host does not run.
pub const KIND_NOT_RUN_HERE: &str = "kind_not_run_here";

/// Largest artifact fetched from the owner (the library blob cap).
pub const MAX_ARTIFACT_BYTES: usize = bookclerk_control_plane::MAX_ARTIFACT_BLOB_BYTES;

/// Reason of the `release` a host sends for a job the owner granted to a
/// claim that had already timed out here: nothing runs it, so the lease is
/// handed back at once, unspent, instead of being left to expire.
pub const CLAIM_ABANDONED: &str = "claim_abandoned";

/// Longest lease this host counts on from one `work` or `renewed`; a
/// longer grant is renewed as if it were this long.
pub const MAX_LEASE: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a finished job's report keeps waiting for an owner connection.
const REPORT_DEADLINE: Duration = Duration::from_secs(600);

/// Longest outcome or error text sent to the owner.
const MAX_REPORT_TEXT_BYTES: usize = 4 * 1024;

/// Wakes buffered for slow subscribers.
const WAKE_BUFFER: usize = 64;

/// Timers of the client. The defaults follow the protocol constants.
#[derive(Debug, Clone, Copy)]
pub struct ClientTiming {
    /// Between heartbeats.
    pub heartbeat_interval: Duration,
    /// Between pings.
    pub ping_interval: Duration,
    /// Without any inbound frame before the client closes.
    pub idle_timeout: Duration,
    /// First reconnect delay.
    pub backoff_min: Duration,
    /// Largest reconnect delay.
    pub backoff_max: Duration,
    /// How long a request waits for room in the send queue and then for
    /// its answer.
    pub request_timeout: Duration,
}

impl Default for ClientTiming {
    fn default() -> Self {
        Self {
            heartbeat_interval: NODE_HEARTBEAT_INTERVAL,
            ping_interval: Duration::from_secs(PING_INTERVAL_SECS),
            idle_timeout: Duration::from_secs(IDLE_TIMEOUT_SECS),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            request_timeout: Duration::from_secs(30),
        }
    }
}

/// Measurements for `heartbeat` frames.
pub trait HeartbeatSource: Send + 'static {
    /// Samples this host now. May block briefly (it runs on a blocking
    /// thread).
    fn sample(&mut self) -> NodeHeartbeat;
}

impl HeartbeatSource for NodeSampler {
    fn sample(&mut self) -> NodeHeartbeat {
        NodeSampler::sample(self)
    }
}

/// What one client connects with.
pub struct HostClientConfig {
    /// The active library link.
    pub link: LibraryLink,
    /// Its node keys.
    pub keys: LibraryLinkKeys,
    /// This host's Bookclerk version.
    pub software_version: String,
    /// This process's incarnation (a plain id).
    pub incarnation: String,
    /// Jobs run at once. Zero claims nothing.
    pub max_jobs: usize,
    /// Job kinds this host runs (`scan`, ...). Empty claims nothing.
    pub claim_kinds: Vec<String>,
    /// When set, a connection claims nothing until
    /// [`HostClientHandle::deployments_refreshed`] names it, so the caller
    /// can re-read what the owner deployed (which may have changed while
    /// this host was away) before work runs against it.
    pub claims_after_refresh: bool,
    /// Timers.
    pub timing: ClientTiming,
    /// This link's share of the machine, in jobs, when the host shares its
    /// capacity between several libraries and its own work. The claim loop
    /// holds at most the smaller of this and [`Self::max_jobs`]; a share
    /// that shrinks below the jobs held cancels none of them, it only
    /// stops claims until enough finish. `None` holds up to
    /// [`Self::max_jobs`].
    pub share: Option<watch::Receiver<usize>>,
}

/// Why [`HostClient::run`] returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientExit {
    /// The shutdown signal fired.
    Shutdown,
    /// The owner closed with [`CLOSE_REVOKED`]: this node's credential is
    /// revoked. The caller should mark the link revoked.
    Revoked,
}

/// One job this host holds a fence for.
struct HeldJob {
    /// Lease generation.
    fence: i64,
    /// Plugin keys the job runs.
    plugin_keys: Vec<String>,
    /// Asks the runner to stop.
    cancel: Arc<AtomicBool>,
    /// Set when the owner says the fence is lost; the result is discarded.
    lost: Arc<AtomicBool>,
    /// Set when the job must be given back unrun (consent revoked); the
    /// result is discarded and `release` is sent instead.
    release: Arc<Mutex<Option<&'static str>>>,
    /// The lease length the claim granted (capped at [`MAX_LEASE`]).
    grant: Duration,
    /// Where a `resumed` answer hands the job's renew loop its renewal.
    resumed: Arc<ResumeSlot>,
}

/// A `resumed` renewal handed to a job's renew loop, which wakes for it.
#[derive(Default)]
struct ResumeSlot {
    /// The `hello` the owner renewed the lease from, and that lease's
    /// length.
    latest: Mutex<Option<(tokio::time::Instant, Duration)>>,
    /// Wakes the renew loop.
    wake: tokio::sync::Notify,
}

/// One live connection's request side.
#[derive(Clone)]
struct Conn {
    /// Distinguishes connections.
    serial: u64,
    /// Frames for the writer task.
    outbox: mpsc::Sender<Message>,
    /// Requests waiting for their answer, by frame id.
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Frame>>>>,
    /// Next request id.
    next_id: Arc<AtomicU64>,
    /// The owner's box key for this connection (public).
    owner_box_key: [u8; 32],
    /// Request timeout.
    timeout: Duration,
}

/// A request that got no answer.
#[derive(Debug)]
struct Unavailable;

/// Removes a request's waiting entry from [`Conn::pending`] when dropped:
/// on every return of [`Conn::request`] and when its future is dropped
/// before it finishes. Removing an entry the reader already took (to
/// deliver the answer) does nothing.
struct PendingEntry<'a> {
    /// The connection's waiting requests.
    pending: &'a Mutex<HashMap<String, oneshot::Sender<Frame>>>,
    /// The request's frame id.
    id: &'a str,
}

impl Drop for PendingEntry<'_> {
    fn drop(&mut self) {
        lock(self.pending).remove(self.id);
    }
}

impl Conn {
    /// Sends `body` and waits for the frame answering it.
    ///
    /// The waiting entry is removed however the request ends, including
    /// when the caller drops the future (an outer timeout), so abandoned
    /// requests never pile up in `pending` on a long-lived connection.
    async fn request(&self, body: Body) -> Result<Frame, Unavailable> {
        let id = format!("q{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (answer, answered) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), answer);
        let _waiting = PendingEntry {
            pending: &self.pending,
            id: &id,
        };
        let message = Message::Text(Frame::new(id.clone(), body).to_text().into());
        let sent = matches!(
            tokio::time::timeout(self.timeout, self.outbox.send(message)).await,
            Ok(Ok(()))
        );
        if !sent {
            return Err(Unavailable);
        }
        match tokio::time::timeout(self.timeout, answered).await {
            Ok(Ok(frame)) => Ok(frame),
            _ => Err(Unavailable),
        }
    }

    /// True once the writer task is gone (the connection is over).
    fn is_closed(&self) -> bool {
        self.outbox.is_closed()
    }
}

/// The next retry delay after `delay`: doubled, up to `max`.
fn next_retry(delay: Duration, max: Duration) -> Duration {
    (delay * 2).min(max)
}

/// Locks a mutex, recovering from poisoning (every critical section is a
/// single map operation).
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The library's answer to a pushed sign-in ([`HostClientHandle::push_sign_in`]).
#[derive(Debug)]
pub struct SignInPushed {
    /// What the library did with the sign-in.
    pub outcome: KeeperOutcome,
    /// With [`KeeperOutcome::Reconcile`] only: the library's own sign-in
    /// of the same account.
    pub library_sign_in: Option<CarriedAccount>,
}

/// What the library kept of an [`HostClientHandle::offer_accounts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferedAccounts {
    /// Accounts now connected there for the person.
    pub added: u64,
    /// Accounts the person had already connected there.
    pub already_here: u64,
    /// Accounts connected to someone else there; left as they are.
    pub taken: u64,
    /// Accounts that could not be kept.
    pub failed: u64,
    /// The library's operator does not let the person connect accounts.
    pub not_allowed: bool,
}

/// State shared by the connection loop, job tasks, and handles.
pub(crate) struct Shared {
    /// Where the owner is.
    endpoint: OwnerEndpoint,
    /// Library id the host enrolled into.
    library_id: String,
    /// The library's identity key, which must sign every welcome.
    library_key: LibraryKey,
    /// This host's node id there.
    node_id: String,
    /// This process's incarnation.
    incarnation: String,
    /// This host's version.
    software_version: String,
    /// Ed25519 signing key (zeroized on drop).
    sign_key: SigningKey,
    /// X25519 box secret.
    box_secret: Zeroizing<[u8; 32]>,
    /// Timers.
    timing: ClientTiming,
    /// Jobs at once.
    max_jobs: usize,
    /// Job kinds this host runs.
    claim_kinds: BTreeSet<String>,
    /// Plugin keys this host's operator consents to now.
    consented: watch::Sender<BTreeSet<String>>,
    /// Whose work this host takes now (the link's "Download for other
    /// members" setting).
    claim_scope: watch::Sender<ClaimScope>,
    /// Fences held, by job id.
    held: Mutex<HashMap<String, HeldJob>>,
    /// The live connection, if any.
    conn: watch::Sender<Option<Conn>>,
    /// Welcomed connections so far.
    connections: watch::Sender<u64>,
    /// Whether claims wait for [`Self::refreshed`] to reach the connection.
    claims_after_refresh: bool,
    /// The newest connection (by its [`Self::connections`] count) whose
    /// deployments the caller re-read.
    refreshed: watch::Sender<u64>,
    /// Wakes for local handlers.
    wakes: broadcast::Sender<serde_json::Value>,
    /// One permit per job slot.
    job_slots: Arc<Semaphore>,
    /// Woken whenever a job gives its slot back, so a claim loop waiting
    /// under its [`HostClientConfig::share`] counts again.
    slot_freed: Arc<Notify>,
    /// This link's share of the machine, in jobs; `None` when the host
    /// does not share it.
    share: Option<watch::Receiver<usize>>,
    /// Serial of the next connection.
    next_serial: AtomicU64,
    /// Set (under the `held` lock) once every job was abandoned; a job
    /// starting after that is abandoned at once.
    abandoned: AtomicBool,
}

/// Makes each handed secret known to the log and diagnostics scrubber
/// before the runner sees it, so this host redacts store tokens it never
/// held at rest. A value that is not UTF-8 cannot appear in text output
/// verbatim and is skipped.
fn register_for_redaction(entries: &[SecretEntry]) {
    for entry in entries {
        register_value_for_redaction(entry.value.expose());
    }
}

/// Opens the upload token an `upload.granted` answer sealed to this
/// node's box key, and registers it with the log and diagnostics scrubber
/// before anything can quote it: the bearer token is a credential like a
/// handed secret.
fn open_granted_upload(
    box_secret: &[u8; bookclerk_node_proto::PUBLIC_KEY_LEN],
    node_id: &str,
    job_id: &str,
    fence: i64,
    upload_id: String,
    sealed_token: &str,
) -> Result<HostUpload, OwnerCallError> {
    let token = open_upload_token(box_secret, node_id, job_id, fence, &upload_id, sealed_token)
        .map_err(|_| {
            tracing::warn!(job_id, fence, %upload_id, "the upload token does not open with this node's box key");
            OwnerCallError::Unavailable
        })?;
    register_value_for_redaction(token.expose());
    Ok(HostUpload::new(upload_id, token))
}

/// Registers one secret value with the scrubber when it is UTF-8 text.
/// A JSON credential (a token bundle) also registers each string inside
/// it, since a log quotes the token field, not the whole document.
pub(crate) fn register_value_for_redaction(value: &[u8]) {
    bookclerk_config::register_secret_bytes(value);
}

/// Cancels every job `0` holds when dropped: [`HostClient::run`] keeps one
/// so its jobs are abandoned however it ends, an abort included.
struct AbandonOnDrop<'a>(&'a Shared);

impl Drop for AbandonOnDrop<'_> {
    fn drop(&mut self) {
        self.0.abandon_all();
    }
}

impl Shared {
    /// Every fence still held (not lost), for a hello.
    fn held_fences(&self) -> Vec<HeldFence> {
        let mut fences: Vec<HeldFence> = lock(&self.held)
            .iter()
            .filter(|(_, held)| !held.lost.load(Ordering::SeqCst))
            .map(|(id, held)| HeldFence {
                kind: ITEM_JOB.into(),
                id: id.clone(),
                fence: held.fence,
            })
            .collect();
        fences.sort_by(|a, b| a.id.cmp(&b.id));
        fences
    }

    /// Marks the job fences the owner reports lost: their work is
    /// cancelled and its result discarded.
    fn mark_lost(&self, lost: &[HeldFence]) {
        let held = lock(&self.held);
        for fence in lost {
            if fence.kind != ITEM_JOB {
                continue;
            }
            if let Some(job) = held.get(&fence.id).filter(|job| job.fence == fence.fence) {
                tracing::warn!(job_id = %fence.id, fence = fence.fence, "owner reports the job's fence lost; cancelling it");
                job.lost.store(true, Ordering::SeqCst);
                job.cancel.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Cancels and marks for release every held job that runs a plugin
    /// outside `consented`.
    fn release_unconsented(&self, consented: &BTreeSet<String>) {
        for (job_id, job) in lock(&self.held).iter() {
            if job.plugin_keys.iter().all(|key| consented.contains(key)) {
                continue;
            }
            let mut release = lock(&job.release);
            if release.is_none() {
                tracing::warn!(%job_id, fence = job.fence, "host consent for the job's plugin was revoked; cancelling and giving it back");
                *release = Some(AWAITING_HOST_CONSENT);
            }
            job.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// True when every plugin in `keys` is consented now (and there is at
    /// least one).
    fn consents_to(&self, keys: &[String]) -> bool {
        let consented = self.consented.borrow();
        !keys.is_empty() && keys.iter().all(|key| consented.contains(key))
    }

    /// The claim filter, when this host would claim anything now.
    fn claim_filter(&self) -> Option<ClaimFilter> {
        let consented = self.consented.borrow();
        if self.claim_kinds.is_empty() || consented.is_empty() {
            return None;
        }
        Some(ClaimFilter {
            kinds: self.claim_kinds.iter().cloned().collect(),
            plugins: consented.iter().cloned().collect(),
            scope: *self.claim_scope.borrow(),
        })
    }

    /// Records the job fences the owner renewed while answering a `hello`
    /// sent at `hello_at`, so their renew loops count the renewal as a
    /// confirmation of the lease: `lease_secs` long when the owner said
    /// (capped at [`MAX_LEASE`]), else each job's original grant.
    fn mark_renewed(
        &self,
        renewed: &[HeldFence],
        hello_at: tokio::time::Instant,
        lease_secs: Option<u64>,
    ) {
        let lease = lease_secs.map(|secs| Duration::from_secs(secs).min(MAX_LEASE));
        let held = lock(&self.held);
        for fence in renewed {
            if fence.kind != ITEM_JOB {
                continue;
            }
            if let Some(job) = held.get(&fence.id).filter(|job| job.fence == fence.fence) {
                *lock(&job.resumed.latest) = Some((hello_at, lease.unwrap_or(job.grant)));
                job.resumed.wake.notify_one();
            }
        }
    }

    /// Cancels every held job as lost (the node was revoked, or the client
    /// is shutting down); their results are discarded.
    fn abandon_all(&self) {
        let held = lock(&self.held);
        self.abandoned.store(true, Ordering::SeqCst);
        for job in held.values() {
            job.lost.store(true, Ordering::SeqCst);
            job.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Forgets a job's fence once it is reported or abandoned.
    fn release(&self, job_id: &str, fence: i64) {
        let mut held = lock(&self.held);
        if held.get(job_id).is_some_and(|job| job.fence == fence) {
            held.remove(job_id);
        }
    }

    /// True while this host holds `fence` for `job_id` and it is not lost.
    fn holds(&self, job_id: &str, fence: i64) -> bool {
        lock(&self.held)
            .get(job_id)
            .is_some_and(|job| job.fence == fence && !job.lost.load(Ordering::SeqCst))
    }

    /// The live connection.
    fn current(&self) -> Option<Conn> {
        self.conn.borrow().clone()
    }

    /// The live connection, waiting for one until `deadline`.
    async fn wait_conn(&self, deadline: Instant) -> Option<Conn> {
        let mut receiver = self.conn.subscribe();
        loop {
            if let Some(conn) = receiver.borrow_and_update().clone() {
                return Some(conn);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            match tokio::time::timeout(left, receiver.changed()).await {
                Ok(Ok(())) => {}
                _ => return None,
            }
        }
    }

    /// `secret.update`: seals `value` to the live connection's owner box
    /// key, bound to this node, the job, its fence and the ref.
    pub(crate) async fn write_back(
        &self,
        job_id: &str,
        fence: i64,
        secret_ref: &SecretRef,
        value: &[u8],
    ) -> Result<(), WriteBackError> {
        // A refreshed token is new to this process too: scrub it from
        // anything the job prints after this, whether or not it is sent.
        register_value_for_redaction(value);
        if !self.holds(job_id, fence) {
            return Err(WriteBackError::Lost);
        }
        let conn = self
            .wait_conn(Instant::now() + self.timing.request_timeout)
            .await
            .ok_or(WriteBackError::Unavailable)?;
        let mut ephemeral = Zeroizing::new([0u8; 32]);
        rand::Rng::fill_bytes(
            &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
            ephemeral.as_mut_slice(),
        );
        let sealed_value = seal_secret_update(
            &conn.owner_box_key,
            &ephemeral,
            &self.node_id,
            job_id,
            fence,
            secret_ref,
            value,
        )
        .map_err(|_| WriteBackError::Unavailable)?;
        drop(ephemeral);
        let answer = conn
            .request(Body::SecretUpdate {
                job_id: job_id.to_string(),
                fence,
                secret_ref: secret_ref.clone(),
                sealed_value,
            })
            .await
            .map_err(|Unavailable| WriteBackError::Unavailable)?;
        match answer.body {
            Body::Accepted {} => {
                tracing::info!(job_id, fence, kind = %secret_ref.kind, account_id = %secret_ref.account_id, "wrote a refreshed store token back to the owner");
                Ok(())
            }
            Body::Lost { .. } => Err(WriteBackError::Lost),
            Body::Error { code, message } if code == "refused" => {
                tracing::warn!(job_id, fence, reason = %message, "owner refused the token write-back");
                if message == "fence_not_live" {
                    Err(WriteBackError::Lost)
                } else {
                    Err(WriteBackError::Refused(message))
                }
            }
            _ => Err(WriteBackError::Unavailable),
        }
    }
}

impl Shared {
    /// Sends one fenced request for `job_id` and answers its body; `lost`
    /// marks the fence lost (cancelling the job), `refused` and anything
    /// unexpected map onto [`OwnerCallError`].
    async fn job_call(&self, job_id: &str, fence: i64, body: Body) -> Result<Body, OwnerCallError> {
        self.job_call_answering(job_id, fence, body, false).await
    }

    /// [`Self::job_call`], answering an owner's `unsupported` (it does not
    /// know the frame) as [`OwnerCallError::Refused`] with reason
    /// [`UNSUPPORTED`] when `unsupported_refused` is set, so the caller
    /// can fall back without retrying; otherwise as unavailable.
    async fn job_call_answering(
        &self,
        job_id: &str,
        fence: i64,
        body: Body,
        unsupported_refused: bool,
    ) -> Result<Body, OwnerCallError> {
        if !self.holds(job_id, fence) {
            return Err(OwnerCallError::Lost);
        }
        let conn = self
            .wait_conn(Instant::now() + self.timing.request_timeout)
            .await
            .ok_or(OwnerCallError::Unavailable)?;
        let answer = conn
            .request(body)
            .await
            .map_err(|Unavailable| OwnerCallError::Unavailable)?;
        match answer.body {
            Body::Lost { .. } => {
                self.mark_job_lost(job_id, fence);
                Err(OwnerCallError::Lost)
            }
            Body::Error { code, message } if code == "refused" => {
                Err(OwnerCallError::Refused(message))
            }
            Body::Error { code, .. } if unsupported_refused && code == UNSUPPORTED => {
                Err(OwnerCallError::Refused(UNSUPPORTED.into()))
            }
            Body::Error { .. } => Err(OwnerCallError::Unavailable),
            other => Ok(other),
        }
    }

    /// Marks one job fence lost.
    fn mark_job_lost(&self, job_id: &str, fence: i64) {
        self.mark_lost(&[HeldFence {
            kind: ITEM_JOB.into(),
            id: job_id.to_string(),
            fence,
        }]);
    }

    /// `scan.results`: one batch of a scan's rows; answers the rows the
    /// owner wrote.
    pub(crate) async fn scan_results(
        &self,
        job_id: &str,
        fence: i64,
        plugin_key: &str,
        batch: u64,
        books: Vec<serde_json::Value>,
    ) -> Result<u64, OwnerCallError> {
        let body = Body::ScanResults {
            job_id: job_id.to_string(),
            fence,
            plugin_key: plugin_key.to_string(),
            batch,
            books,
        };
        match self.job_call(job_id, fence, body).await? {
            Body::ScanAccepted { upserted, .. } => Ok(upserted),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `scan.removed` or `scan.pass_end` for a job's pass: the holdings
    /// the owner removed.
    pub(crate) async fn scan_report(
        &self,
        job_id: &str,
        fence: i64,
        body: Body,
    ) -> Result<u64, OwnerCallError> {
        match self.job_call(job_id, fence, body).await? {
            Body::ScanAccepted { upserted, .. } => Ok(upserted),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `acquire.plan`: the titles still to acquire and the shared node's
    /// destinations, the primary first.
    pub(crate) async fn acquire_plan(
        &self,
        job_id: &str,
        fence: i64,
        after: Option<&str>,
    ) -> Result<crate::jobs::AcquirePlan, OwnerCallError> {
        let body = Body::AcquirePlan {
            job_id: job_id.to_string(),
            fence,
            after: after.map(str::to_string),
        };
        match self.job_call(job_id, fence, body).await? {
            Body::AcquireTargets {
                targets,
                destinations,
                next,
            } => Ok(crate::jobs::AcquirePlan {
                targets,
                destinations,
                next,
            }),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `complete`: asks the owner to complete job `job_id` under `fence`,
    /// recording `detail` (redacted and bounded) as its progress.
    pub(crate) async fn complete_job(
        &self,
        job_id: &str,
        fence: i64,
        detail: &str,
    ) -> Result<(), OwnerCallError> {
        let body = Body::Complete {
            job_id: job_id.to_string(),
            fence,
            detail: Some(bounded(bookclerk_config::redact_str(detail))),
        };
        match self.job_call(job_id, fence, body).await? {
            Body::Accepted {} => Ok(()),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `copy.offer`: offers one title's copy, which the owner takes through
    /// its own acquire, and opens its upload. An owner that predates offers
    /// answers [`OwnerCallError::Refused`] with reason [`UNSUPPORTED`].
    pub(crate) async fn copy_offer(
        &self,
        job_id: &str,
        fence: i64,
        holding_id: &str,
        files: Vec<OfferedFile>,
    ) -> Result<HostUpload, OwnerCallError> {
        let body = Body::CopyOffer {
            job_id: job_id.to_string(),
            fence,
            holding_id: holding_id.to_string(),
            files,
        };
        let Body::UploadGranted {
            upload_id,
            sealed_token,
            ..
        } = self.job_call_answering(job_id, fence, body, true).await?
        else {
            return Err(OwnerCallError::Unavailable);
        };
        open_granted_upload(
            &self.box_secret,
            &self.node_id,
            job_id,
            fence,
            upload_id,
            &sealed_token,
        )
    }

    /// Commits an offered copy's upload once: the owner answers whether
    /// its acquire of the copy is done or still running.
    pub(crate) async fn commit_offer(
        &self,
        job_id: &str,
        fence: i64,
        upload: &HostUpload,
    ) -> Result<OfferCommit, OwnerCallError> {
        if !self.holds(job_id, fence) {
            return Err(OwnerCallError::Lost);
        }
        let authorization = Self::upload_authorization(upload)?;
        let body = serde_json::to_vec(&UploadCommitRequest::default())
            .map_err(|_| OwnerCallError::Unavailable)?;
        let path = format!("{UPLOADS_PATH}{}/commit", upload.upload_id);
        let (status, answer) = self
            .endpoint
            .post_json_authorized(&path, &authorization, &body)
            .await
            .map_err(|_| OwnerCallError::Unavailable)?;
        if status == 202 {
            return Ok(OfferCommit::Taking);
        }
        self.upload_answer(job_id, fence, status, &answer)
            .map(|_| OfferCommit::Taken)
    }

    /// The `Authorization` value of `upload`'s requests.
    fn upload_authorization(upload: &HostUpload) -> Result<Zeroizing<String>, OwnerCallError> {
        let token = std::str::from_utf8(upload.token().expose())
            .map_err(|_| OwnerCallError::Unavailable)?;
        Ok(Zeroizing::new(format!("{UPLOAD_AUTH_SCHEME} {token}")))
    }

    /// Maps an upload endpoint answer.
    fn upload_answer(
        &self,
        job_id: &str,
        fence: i64,
        status: u16,
        body: &[u8],
    ) -> Result<UploadAnswer, OwnerCallError> {
        let answer: UploadAnswer = serde_json::from_slice(body).unwrap_or_default();
        match status {
            200 => Ok(answer),
            409 => {
                self.mark_job_lost(job_id, fence);
                Err(OwnerCallError::Lost)
            }
            401 | 422 => Err(OwnerCallError::Refused(
                answer.reason.unwrap_or_else(|| answer.status.clone()),
            )),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// Streams one declared file of `upload` from `source`, resuming an
    /// interrupted one where the owner stands. An owner that does not answer
    /// is waited for while the job's fence is held here, about five minutes
    /// at most, so one that restarts does not cost the title.
    pub(crate) async fn upload_file<S: UploadSource + ?Sized>(
        &self,
        job_id: &str,
        fence: i64,
        upload: &HostUpload,
        index: usize,
        length: u64,
        source: &S,
    ) -> Result<(), OwnerCallError> {
        if !self.holds(job_id, fence) {
            return Err(OwnerCallError::Lost);
        }
        let authorization = Self::upload_authorization(upload)?;
        let path = format!("{UPLOADS_PATH}{}/files/{index}", upload.upload_id);
        let (status, answer) = self
            .endpoint
            .put_file_waiting(
                &path,
                &authorization,
                length,
                UPLOAD_PART_BYTES,
                source,
                Patience {
                    waits: &OUTAGE_WAITS,
                    limit: OUTAGE_LIMIT,
                    wanted: &|| self.holds(job_id, fence),
                },
            )
            .await
            .map_err(|err| {
                tracing::warn!(job_id, fence, upload_id = %upload.upload_id, index, error = %err, "an upload request failed");
                OwnerCallError::Unavailable
            })?;
        self.upload_answer(job_id, fence, status, &answer)
            .map(|_| ())
    }
}

/// Watches a running client.
#[derive(Clone)]
pub struct HostClientHandle {
    /// The client's state.
    shared: Arc<Shared>,
}

impl HostClientHandle {
    /// Wakes the owner forwarded (`{"type": "deployment.changed", ...}`).
    ///
    /// A wake is acked once it is handed to at least one subscriber; while
    /// there is none it stays unacked and the owner redelivers it later.
    /// A subscriber that falls more than 64 wakes behind sees
    /// [`broadcast::error::RecvError::Lagged`] for wakes already acked, and
    /// must then resync the state they announce from the owner.
    #[must_use]
    pub fn subscribe_wakes(&self) -> broadcast::Receiver<serde_json::Value> {
        self.shared.wakes.subscribe()
    }

    /// Count of welcomed connections so far.
    #[must_use]
    pub fn connections(&self) -> watch::Receiver<u64> {
        self.shared.connections.subscribe()
    }

    /// Records that the deployments were re-read on the connection counted
    /// `connection` (a [`Self::connections`] value read before the
    /// request), which opens its claims under
    /// [`HostClientConfig::claims_after_refresh`]. A read made on an
    /// earlier connection opens nothing on a later one.
    pub fn deployments_refreshed(&self, connection: u64) {
        self.shared.refreshed.send_if_modified(|through| {
            let newer = connection > *through;
            if newer {
                *through = connection;
            }
            newer
        });
    }

    /// True while a welcomed connection is live.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.shared.current().is_some()
    }

    /// Fences this host holds and has not lost.
    #[must_use]
    pub fn held_fences(&self) -> Vec<HeldFence> {
        self.shared.held_fences()
    }

    /// The node id this host has in the library.
    #[must_use]
    pub fn node_id(&self) -> &str {
        &self.shared.node_id
    }

    /// The parent library id.
    #[must_use]
    pub fn library_id(&self) -> &str {
        &self.shared.library_id
    }

    /// Sets the plugin keys this host's operator consents to. Claims carry
    /// them as their filter from the next claim on; a held job that runs a
    /// plugin outside them is cancelled and given back unrun.
    ///
    /// The new set is published before the held jobs are scanned: a job
    /// that is being started concurrently is either already held (and
    /// caught by the scan) or checks consent after it is held and so reads
    /// the new set. Scanning first would leave a gap where a job inserted
    /// after the scan still read the old set and ran.
    pub fn set_consented_plugins(&self, plugins: BTreeSet<String>) {
        self.shared.consented.send_if_modified(|current| {
            let changed = *current != plugins;
            current.clone_from(&plugins);
            changed
        });
        self.shared.release_unconsented(&plugins);
    }

    /// The plugin keys consented to now.
    #[must_use]
    pub fn consented_plugins(&self) -> BTreeSet<String> {
        self.shared.consented.borrow().clone()
    }

    /// Sets whose work later claims take. Jobs already held keep running:
    /// the setting decides what this host asks for, and the library hands
    /// only work the node is trusted with either way.
    pub fn set_claim_scope(&self, scope: ClaimScope) {
        self.shared.claim_scope.send_if_modified(|current| {
            let changed = *current != scope;
            *current = scope;
            changed
        });
    }

    /// Whose work claims take now.
    #[must_use]
    pub fn claim_scope(&self) -> ClaimScope {
        *self.shared.claim_scope.borrow()
    }

    /// Sends `body` on the live connection (waiting up to the request
    /// timeout for one) and answers the owner's frame, or `None` when no
    /// connection answered.
    pub async fn request(&self, body: Body) -> Option<Frame> {
        let timeout = self.shared.timing.request_timeout;
        let conn = self.shared.wait_conn(Instant::now() + timeout).await?;
        conn.request(body).await.ok()
    }

    /// Offers the branch person's store `accounts` to the library ("Add my
    /// connections to *library*"): seals them to the live connection's
    /// owner box key, bound to the library and this node, and answers the
    /// library's report.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError::Refused`] with the library's reason, or
    /// [`OwnerCallError::Unavailable`] when no connection answered or the
    /// bundle could not be sealed.
    pub async fn offer_accounts(
        &self,
        accounts: Vec<CarriedAccount>,
    ) -> Result<OfferedAccounts, OwnerCallError> {
        let conn = self
            .shared
            .wait_conn(Instant::now() + self.shared.timing.request_timeout)
            .await
            .ok_or(OwnerCallError::Unavailable)?;
        let bundle = AccountBundle {
            v: ACCOUNT_BUNDLE_VERSION,
            library_id: self.shared.library_id.clone(),
            node_id: self.shared.node_id.clone(),
            accounts,
        };
        let mut ephemeral = Zeroizing::new([0u8; 32]);
        rand::Rng::fill_bytes(
            &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
            ephemeral.as_mut_slice(),
        );
        let sealed = seal_account_offer(&conn.owner_box_key, &ephemeral, &bundle)
            .map_err(|_| OwnerCallError::Unavailable)?;
        drop(ephemeral);
        let answer = conn
            .request(Body::AccountsAdd { sealed })
            .await
            .map_err(|Unavailable| OwnerCallError::Unavailable)?;
        match answer.body {
            Body::AccountsAdded {
                added,
                already_here,
                taken,
                failed,
                not_allowed,
            } => Ok(OfferedAccounts {
                added,
                already_here,
                taken,
                failed,
                not_allowed,
            }),
            Body::Error { code, message } if code == "refused" => {
                Err(OwnerCallError::Refused(message))
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// Asks the library which of the single-keeper accounts this branch
    /// keeps for it it wants refreshed now (`accounts.refresh_requests`).
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError::Refused`] when the library refuses the
    /// call, or [`OwnerCallError::Unavailable`] when no connection answers
    /// or the answer fails [`bookclerk_node_proto::refresh_wanted_problem`].
    pub async fn refreshes_wanted(
        &self,
    ) -> Result<Vec<bookclerk_node_proto::KeptAccountRef>, OwnerCallError> {
        let conn = self
            .shared
            .wait_conn(Instant::now() + self.shared.timing.request_timeout)
            .await
            .ok_or(OwnerCallError::Unavailable)?;
        let answer = conn
            .request(Body::AccountsRefreshRequests {})
            .await
            .map_err(|Unavailable| OwnerCallError::Unavailable)?;
        match answer.body {
            Body::AccountsRefreshWanted { accounts }
                if bookclerk_node_proto::refresh_wanted_problem(&accounts).is_none() =>
            {
                Ok(accounts)
            }
            Body::Error { code, message } if code == "refused" => {
                Err(OwnerCallError::Refused(message))
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// Pushes the newest sign-in of one single-keeper store account this
    /// branch keeps up to the library (`accounts.update`), sealed like
    /// [`Self::offer_accounts`], at the keeper's `revision`. `keeps_own`
    /// says the branch keeps this sign-in over the library's after a
    /// [`KeeperOutcome::Reconcile`].
    ///
    /// # Returns
    ///
    /// What the library did, and with [`KeeperOutcome::Reconcile`] the
    /// library's own sign-in of the same account, opened with this node's
    /// box key.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError::Refused`] when the library refuses it, or
    /// [`OwnerCallError::Unavailable`] when no connection answers or the
    /// answer is malformed (a `reconcile` without a sign-in of exactly
    /// this account that opens here, or a sign-in with another outcome).
    pub async fn push_sign_in(
        &self,
        account: CarriedAccount,
        revision: i64,
        keeps_own: bool,
    ) -> Result<SignInPushed, OwnerCallError> {
        let (plugin_key, account_id) = (account.plugin_key.clone(), account.account_id.clone());
        let conn = self
            .shared
            .wait_conn(Instant::now() + self.shared.timing.request_timeout)
            .await
            .ok_or(OwnerCallError::Unavailable)?;
        let bundle = AccountBundle {
            v: ACCOUNT_BUNDLE_VERSION,
            library_id: self.shared.library_id.clone(),
            node_id: self.shared.node_id.clone(),
            accounts: vec![account],
        };
        let mut ephemeral = Zeroizing::new([0u8; 32]);
        rand::Rng::fill_bytes(
            &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
            ephemeral.as_mut_slice(),
        );
        let sealed = seal_account_offer(&conn.owner_box_key, &ephemeral, &bundle)
            .map_err(|_| OwnerCallError::Unavailable)?;
        drop(ephemeral);
        let answer = conn
            .request(Body::AccountsUpdate {
                sealed,
                revision,
                keeps_own,
            })
            .await
            .map_err(|Unavailable| OwnerCallError::Unavailable)?;
        match answer.body {
            Body::AccountsUpdated {
                outcome: KeeperOutcome::Reconcile,
                sealed: Some(sealed),
            } => {
                let bundle = open_account_reconcile(
                    &self.shared.box_secret,
                    &self.shared.library_id,
                    &self.shared.node_id,
                    &sealed,
                )
                .map_err(|_| {
                    tracing::warn!("the library's sign-in does not open with this node's box key");
                    OwnerCallError::Unavailable
                })?;
                match <[CarriedAccount; 1]>::try_from(bundle.accounts) {
                    Ok([own]) if own.plugin_key == plugin_key && own.account_id == account_id => {
                        Ok(SignInPushed {
                            outcome: KeeperOutcome::Reconcile,
                            library_sign_in: Some(own),
                        })
                    }
                    _ => Err(OwnerCallError::Unavailable),
                }
            }
            Body::AccountsUpdated {
                outcome: KeeperOutcome::Reconcile,
                sealed: None,
            }
            | Body::AccountsUpdated {
                outcome: KeeperOutcome::Applied | KeeperOutcome::Stale | KeeperOutcome::NotShared,
                sealed: Some(_),
            } => Err(OwnerCallError::Unavailable),
            Body::AccountsUpdated {
                outcome:
                    outcome @ (KeeperOutcome::Applied | KeeperOutcome::Stale | KeeperOutcome::NotShared),
                sealed: None,
            } => Ok(SignInPushed {
                outcome,
                library_sign_in: None,
            }),
            Body::Error { code, message } if code == "refused" => {
                Err(OwnerCallError::Refused(message))
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// Tells the library the person disconnected this store account
    /// everywhere; it removes their links to it there.
    ///
    /// # Errors
    ///
    /// As [`Self::offer_accounts`].
    pub async fn withdraw_account(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<(), OwnerCallError> {
        let answer = self
            .request(Body::AccountsRemove {
                plugin_key: plugin_key.to_string(),
                account_id: account_id.to_string(),
            })
            .await
            .ok_or(OwnerCallError::Unavailable)?;
        match answer.body {
            Body::Accepted {} => Ok(()),
            Body::Error { code, message } if code == "refused" => {
                Err(OwnerCallError::Refused(message))
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// Opens an instance's `SECRETS` sealed to this node's box key
    /// (`instance_config.sealed_secrets`), registering the values with the
    /// log and diagnostics scrubber.
    ///
    /// # Errors
    ///
    /// Returns [`SealError`] when it was not sealed to this node for this
    /// instance and revision.
    pub fn open_instance_secrets(
        &self,
        instance_id: &str,
        revision: i64,
        sealed: &str,
    ) -> Result<SecretValue, SealError> {
        let opened = open_instance_secrets(
            &self.shared.box_secret,
            &self.shared.node_id,
            instance_id,
            revision,
            sealed,
        )?;
        register_value_for_redaction(opened.expose());
        Ok(opened)
    }

    /// Downloads one archive the owner stores (`blob:sha256:<hex>`) from its
    /// artifact endpoint, signing the request with this node's key. The
    /// caller checks the digest.
    ///
    /// # Errors
    ///
    /// Returns [`DialError`] when the request fails or the owner does not
    /// answer 200 with at most [`MAX_ARTIFACT_BYTES`].
    pub async fn fetch_artifact(&self, archive_sha256: &str) -> Result<Vec<u8>, DialError> {
        if archive_sha256.len() != 64 || !archive_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DialError::Http);
        }
        let shared = &self.shared;
        let issued_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let authorization = sign_artifact_request(
            &shared.sign_key,
            &ArtifactRequest {
                library_id: &shared.library_id,
                node_id: &shared.node_id,
                owner_origin: shared.endpoint.origin(),
                archive_sha256,
                issued_at,
            },
        );
        let (status, body) = shared
            .endpoint
            .get_authorized(
                &format!("{ARTIFACTS_PATH}{archive_sha256}"),
                &authorization,
                MAX_ARTIFACT_BYTES,
            )
            .await?;
        if status != 200 {
            tracing::warn!(status, archive_sha256, "owner refused the artifact request");
            return Err(DialError::Http);
        }
        Ok(body)
    }
}

/// An opened catalog session ([`HostClientHandle::catalog_begin`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSession {
    /// The catalog fence every later call names.
    pub fence: i64,
    /// Resume after this cursor (empty: from the start).
    pub cursor: String,
    /// The library's ancestry, its own library id first.
    pub ancestry: Vec<String>,
    /// The library node's destination ids, the primary first.
    pub destinations: Vec<String>,
    /// Titles whose files the library still wants.
    pub wanted: Vec<CatalogRef>,
    /// The library's "Acquire all of this branch's members' books": send
    /// the members' books this branch lists to it as well.
    pub members_books: bool,
}

/// A recorded catalog batch ([`HostClientHandle::catalog_sync`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogBatchAccepted {
    /// Titles recorded.
    pub upserted: u64,
    /// Titles the library already holds (not echoed back).
    pub skipped: u64,
    /// Titles whose files the library wants.
    pub wanted: Vec<CatalogRef>,
}

impl HostClientHandle {
    /// Sends one `catalog.*` request on the live connection; `lost`,
    /// `refused` and `unsupported` map onto [`OwnerCallError`].
    async fn catalog_call(&self, body: Body) -> Result<Body, OwnerCallError> {
        let shared = &self.shared;
        let conn = shared
            .wait_conn(Instant::now() + shared.timing.request_timeout)
            .await
            .ok_or(OwnerCallError::Unavailable)?;
        let answer = conn
            .request(body)
            .await
            .map_err(|Unavailable| OwnerCallError::Unavailable)?;
        match answer.body {
            Body::Lost { .. } => Err(OwnerCallError::Lost),
            Body::Error { code, message } if code == "refused" => {
                Err(OwnerCallError::Refused(message))
            }
            // A library that does not know the frame (one that predates
            // catalog offers) says so, and the caller can tell the person.
            Body::Error { code, .. } if code == UNSUPPORTED => {
                Err(OwnerCallError::Refused(UNSUPPORTED.into()))
            }
            Body::Error { .. } => Err(OwnerCallError::Unavailable),
            other => Ok(other),
        }
    }

    /// `catalog.begin`: opens this branch's catalog sync with the link's
    /// two settings and answers the session (a new fence each time).
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`].
    pub async fn catalog_begin(
        &self,
        share_books: bool,
        include_branches: bool,
    ) -> Result<CatalogSession, OwnerCallError> {
        match self
            .catalog_call(Body::CatalogBegin {
                share_books,
                include_branches,
            })
            .await?
        {
            Body::CatalogSession {
                fence,
                cursor,
                ancestry,
                destinations,
                wanted,
                members_books,
            } => Ok(CatalogSession {
                fence,
                cursor,
                ancestry,
                destinations,
                wanted,
                members_books,
            }),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `catalog.sync`: one batch of shared titles under `fence`, naming
    /// the cursor after it.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Lost` when the fence moved on.
    pub async fn catalog_sync(
        &self,
        fence: i64,
        batch: u64,
        cursor: &str,
        done: bool,
        titles: Vec<CatalogTitle>,
    ) -> Result<CatalogBatchAccepted, OwnerCallError> {
        match self
            .catalog_call(Body::CatalogSync {
                fence,
                batch,
                cursor: cursor.to_string(),
                done,
                titles,
            })
            .await?
        {
            Body::CatalogAccepted {
                upserted,
                skipped,
                wanted,
                ..
            } => Ok(CatalogBatchAccepted {
                upserted,
                skipped,
                wanted,
            }),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `catalog.questions`: the catalog questions the library has for this
    /// branch, at most [`bookclerk_node_proto::MAX_LOOKUP_WORKS`] (empty
    /// when none waits). A list that breaks the frame rules is refused as
    /// [`OwnerCallError::Unavailable`].
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Refused` when the library does not
    /// count this node as a branch.
    pub async fn catalog_questions(&self) -> Result<Vec<LookupWork>, OwnerCallError> {
        match self.catalog_call(Body::CatalogQuestions {}).await? {
            Body::CatalogAsk { works } if questions_problem(&works).is_none() => Ok(works),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `catalog.found`: this branch's answers to questions it was sent, and
    /// the works it cannot supply.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`].
    pub async fn catalog_found(
        &self,
        answers: Vec<LookupAnswer>,
        missing: Vec<String>,
    ) -> Result<(), OwnerCallError> {
        match self
            .catalog_call(Body::CatalogFound { answers, missing })
            .await?
        {
            Body::Accepted {} => Ok(()),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `requests.claim`: claims the interlibrary requests the library has
    /// for this branch, at most [`bookclerk_node_proto::MAX_CLAIMED_REQUESTS`]
    /// (empty when none waits). A list that breaks the frame rules is
    /// refused as [`OwnerCallError::Unavailable`]; its leases then expire
    /// and the requests go back to pending.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Refused` when the library does not
    /// count this node as a branch.
    pub async fn requests_claim(&self) -> Result<Vec<BranchRequest>, OwnerCallError> {
        match self.catalog_call(Body::RequestsClaim {}).await? {
            Body::RequestsClaimed { requests } if claimed_problem(&requests).is_none() => {
                Ok(requests)
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `requests.finish`: reports what this branch did with one claimed
    /// request.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Lost` when the lease is no longer this
    /// branch's.
    pub async fn request_finish(
        &self,
        job: &str,
        generation: i64,
        outcome: RequestOutcome,
    ) -> Result<(), OwnerCallError> {
        match self
            .catalog_call(Body::RequestFinish {
                job: job.to_string(),
                generation,
                outcome,
            })
            .await?
        {
            Body::Accepted {} => Ok(()),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `window.books`: one page of the books the library holds for this
    /// window's person, from cursor `after` (empty for the first page).
    ///
    /// # Returns
    ///
    /// The page's works and the cursor of the next page (`None` on the
    /// last). A page that breaks the frame rules, or whose cursor does not
    /// move past `after`, is refused as [`OwnerCallError::Unavailable`].
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Refused` when the library does not
    /// count this node as a branch.
    pub async fn window_books(
        &self,
        after: &WindowCursor,
    ) -> Result<(Vec<WindowWork>, Option<WindowCursor>), OwnerCallError> {
        match self
            .catalog_call(Body::WindowBooks {
                after: after.clone(),
            })
            .await?
        {
            Body::WindowPage { works, next }
                if window_page_problem(after, &works, next.as_ref()).is_none() =>
            {
                Ok((works, next))
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `person.push`: sends records of this branch Owner's own state to the
    /// library, for the user who owns this node there
    /// (`bookclerk_node_proto::PersonRecord`).
    ///
    /// # Returns
    ///
    /// How many records the library applied and how many it already held
    /// at that version or newer.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Refused` when the library does not
    /// count this node as a branch, `Unavailable` when it refuses the batch
    /// or cannot be reached.
    pub async fn person_push(
        &self,
        records: Vec<bookclerk_node_proto::PersonRecord>,
    ) -> Result<(u32, u32), OwnerCallError> {
        match self.catalog_call(Body::PersonPush { records }).await? {
            Body::PersonApplied { applied, stale } => Ok((applied, stale)),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `person.pull`: the records of the person's state the library has
    /// for this branch, after dropping those up to `after` (the `next` of
    /// the last page this branch stored). A page that breaks
    /// `bookclerk_node_proto::person_records_problem`, or whose cursor goes
    /// back, is refused as [`OwnerCallError::Unavailable`].
    ///
    /// # Returns
    ///
    /// The records, the cursor to confirm once they are stored, and
    /// whether more wait.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Refused` when the library does not
    /// count this node as a branch, `Unavailable` for an answer that moves
    /// the cursor back, or says more wait without moving it.
    pub async fn person_pull(
        &self,
        after: u64,
        now_ms: u64,
    ) -> Result<(Vec<bookclerk_node_proto::PersonRecord>, u64, bool), OwnerCallError> {
        match self.catalog_call(Body::PersonPull { after }).await? {
            Body::PersonRecords {
                records,
                next,
                more,
            } if (next > after || (next == after && !more))
                && bookclerk_node_proto::person_records_problem(&records, now_ms).is_none() =>
            {
                Ok((records, next, more))
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `discover.feed`: sends this branch's own Discover feed for its
    /// Owner (`bookclerk_node_proto::LinkedCard`) and takes the person's
    /// feed on the library in return. An answer that breaks
    /// `bookclerk_node_proto::linked_cards_problem` is refused as
    /// [`OwnerCallError::Unavailable`].
    ///
    /// # Returns
    ///
    /// The library's cards, best first, and whether the library is
    /// ranking its feed again.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Refused` when the library does not
    /// count this node as a branch, `Unavailable` when it refuses the list
    /// or cannot be reached.
    pub async fn discover_feed(
        &self,
        cards: Vec<bookclerk_node_proto::LinkedCard>,
    ) -> Result<(Vec<bookclerk_node_proto::LinkedCard>, bool), OwnerCallError> {
        match self.catalog_call(Body::DiscoverFeed { cards }).await? {
            Body::DiscoverCards { cards, refreshing }
                if bookclerk_node_proto::linked_cards_problem(&cards).is_none() =>
            {
                Ok((cards, refreshing))
            }
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// `copy.grant`: asks the library for the copy it holds of the edition
    /// named by its store listing, for this node's owner, and opens the
    /// sealed token (bound to this node and the copy).
    ///
    /// `languages` are the languages this install keeps, best first: a
    /// library that wrote the copy once per language lists the first of
    /// them it holds.
    ///
    /// # Returns
    ///
    /// `None` when the library answers `not_found`: the person cannot take
    /// that edition, or the library holds no copy of it.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]; `Refused` when the library does not
    /// count this node as a branch, `Unavailable` for an answer that
    /// breaks the frame rules or a token that does not open.
    pub async fn copy_grant(
        &self,
        store: &str,
        marketplace: &str,
        product_id: &str,
        languages: &[String],
    ) -> Result<Option<crate::GrantedCopy>, OwnerCallError> {
        let shared = &self.shared;
        let conn = shared
            .wait_conn(Instant::now() + shared.timing.request_timeout)
            .await
            .ok_or(OwnerCallError::Unavailable)?;
        let answer = conn
            .request(Body::CopyGrant {
                store: store.to_string(),
                marketplace: marketplace.to_string(),
                product_id: product_id.to_string(),
                languages: languages.to_vec(),
            })
            .await
            .map_err(|Unavailable| OwnerCallError::Unavailable)?;
        let (copy_id, sealed_token, expires_in_secs, copy, files) = match answer.body {
            Body::CopyGranted {
                copy_id,
                sealed_token,
                expires_in_secs,
                copy,
                files,
            } => (copy_id, sealed_token, expires_in_secs, copy, files),
            Body::Error { code, .. } if code == "not_found" => return Ok(None),
            Body::Error { code, message } if code == "refused" => {
                return Err(OwnerCallError::Refused(message))
            }
            _ => return Err(OwnerCallError::Unavailable),
        };
        let frame = bookclerk_node_proto::CopyGrantedFrame {
            copy_id: &copy_id,
            sealed_token: &sealed_token,
            expires_in_secs,
            copy: &copy,
            files: &files,
        };
        if let Some(problem) = bookclerk_node_proto::copy_granted_problem(&frame) {
            tracing::warn!(problem, "the library's copy.granted breaks the frame rules");
            return Err(OwnerCallError::Unavailable);
        }
        let token = bookclerk_node_proto::open_copy_token(
            &shared.box_secret,
            &shared.node_id,
            &copy_id,
            &sealed_token,
        )
        .map_err(|_| {
            tracing::warn!(%copy_id, "the copy token does not open with this node's box key");
            OwnerCallError::Unavailable
        })?;
        register_value_for_redaction(token.expose());
        Ok(Some(crate::GrantedCopy::new(
            shared.library_id.clone(),
            copy_id,
            expires_in_secs,
            copy,
            files,
            token,
        )))
    }

    /// Downloads file `index` of `copy` to `dest` from the library that
    /// granted it, resuming what `dest` already holds
    /// ([`crate::fetch_copy_file`]).
    ///
    /// # Errors
    ///
    /// Returns [`crate::CopyFetchError`]: `OtherLibrary` when another
    /// library granted `copy` (its token is not sent), `NoSuchFile` when
    /// the grant lists no file at `index`.
    pub async fn fetch_copy_file(
        &self,
        copy: &crate::GrantedCopy,
        index: usize,
        dest: &std::path::Path,
    ) -> Result<(), crate::CopyFetchError> {
        if !copy.granted_by(&self.shared.library_id) {
            return Err(crate::CopyFetchError::OtherLibrary);
        }
        let file = copy
            .files
            .get(index)
            .ok_or(crate::CopyFetchError::NoSuchFile)?;
        let authorization = copy
            .authorization()
            .map_err(|_| crate::CopyFetchError::Status(401))?;
        crate::fetch_copy_file(
            &self.shared.endpoint,
            &authorization,
            &copy.copy_id,
            index,
            file.size,
            dest,
        )
        .await
    }

    /// `catalog.offer`: offers the copy of one shared title, which the
    /// library takes through its own acquire, and opens the upload of its
    /// `files` and its sealed token (bound to this node, [`CATALOG_ITEM`],
    /// the fence and the upload): stream each with
    /// [`Self::upload_catalog_file`], then [`Self::commit_catalog_offer`].
    /// `digest` is the manifest digest of the title as `files` were read.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]: `Refused` with reason
    /// [`crate::UNSUPPORTED`] from a library that predates catalog offers.
    pub async fn catalog_offer(
        &self,
        fence: i64,
        title: &CatalogRef,
        digest: &str,
        files: Vec<OfferedFile>,
    ) -> Result<HostUpload, OwnerCallError> {
        let Body::UploadGranted {
            upload_id,
            sealed_token,
            ..
        } = self
            .catalog_call(Body::CatalogOffer {
                fence,
                store: title.store.clone(),
                product_id: title.product_id.clone(),
                marketplace: title.marketplace.clone(),
                digest: digest.to_string(),
                files,
            })
            .await?
        else {
            return Err(OwnerCallError::Unavailable);
        };
        let shared = &self.shared;
        let token = open_upload_token(
            &shared.box_secret,
            &shared.node_id,
            CATALOG_ITEM,
            fence,
            &upload_id,
            &sealed_token,
        )
        .map_err(|_| {
            tracing::warn!(fence, %upload_id, "the catalog offer token does not open with this node's box key");
            OwnerCallError::Unavailable
        })?;
        Ok(HostUpload::new(upload_id, token))
    }

    /// Maps a catalog offer's upload answer (409 is a lost catalog fence).
    fn catalog_offer_answer(status: u16, body: &[u8]) -> Result<UploadAnswer, OwnerCallError> {
        let answer: UploadAnswer = serde_json::from_slice(body).unwrap_or_default();
        match status {
            200 => Ok(answer),
            409 => Err(OwnerCallError::Lost),
            401 | 422 => Err(OwnerCallError::Refused(
                answer.reason.unwrap_or_else(|| answer.status.clone()),
            )),
            _ => Err(OwnerCallError::Unavailable),
        }
    }

    /// Streams offered file `index` of a catalog `upload` (`length` bytes
    /// read from `source`) to the library's upload endpoint, resuming an
    /// interrupted file where the library stands, and waiting about five
    /// minutes for a library that does not answer (it may be restarting).
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`].
    pub async fn upload_catalog_file<S: UploadSource + ?Sized>(
        &self,
        upload: &HostUpload,
        index: usize,
        length: u64,
        source: &S,
    ) -> Result<(), OwnerCallError> {
        let authorization = Shared::upload_authorization(upload)?;
        let path = format!("{UPLOADS_PATH}{}/files/{index}", upload.upload_id);
        let (status, answer) = self
            .shared
            .endpoint
            .put_file_waiting(
                &path,
                &authorization,
                length,
                UPLOAD_PART_BYTES,
                source,
                Patience {
                    waits: &OUTAGE_WAITS,
                    limit: OUTAGE_LIMIT,
                    wanted: &|| true,
                },
            )
            .await
            .map_err(|err| {
                tracing::warn!(upload_id = %upload.upload_id, index, error = %err, "a catalog offer request failed");
                OwnerCallError::Unavailable
            })?;
        Self::catalog_offer_answer(status, &answer).map(|_| ())
    }

    /// Commits a catalog offer's `upload` once; the library answers
    /// [`OfferCommit::Taking`] while its acquire of the copy runs, and the
    /// caller commits again to wait.
    ///
    /// # Errors
    ///
    /// Returns [`OwnerCallError`]: `Refused` when the library could not
    /// take the copy, `Lost` when the catalog fence moved on.
    pub async fn commit_catalog_offer(
        &self,
        upload: &HostUpload,
    ) -> Result<OfferCommit, OwnerCallError> {
        let authorization = Shared::upload_authorization(upload)?;
        let body = serde_json::to_vec(&UploadCommitRequest::default())
            .map_err(|_| OwnerCallError::Unavailable)?;
        let path = format!("{UPLOADS_PATH}{}/commit", upload.upload_id);
        let (status, answer) = self
            .shared
            .endpoint
            .post_json_authorized(&path, &authorization, &body)
            .await
            .map_err(|_| OwnerCallError::Unavailable)?;
        if status == 202 {
            return Ok(OfferCommit::Taking);
        }
        Self::catalog_offer_answer(status, &answer).map(|_| OfferCommit::Taken)
    }
}

/// Aborts its tasks when dropped.
struct AbortOnDrop(Vec<JoinHandle<()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// How one connection attempt ended.
enum SessionEnd {
    /// It was welcomed and later ended; the backoff resets.
    Served,
    /// The owner revoked this node.
    Revoked,
    /// It failed before the welcome.
    Failed(String),
}

/// The host side of the node API for one library link.
pub struct HostClient<R: HostJobRunner> {
    /// Shared state.
    shared: Arc<Shared>,
    /// Runs claimed jobs.
    runner: Arc<R>,
    /// Heartbeat measurements.
    sampler: Arc<Mutex<Box<dyn HeartbeatSource>>>,
}

impl<R: HostJobRunner> HostClient<R> {
    /// A client for `config`, running jobs through `runner`.
    ///
    /// # Errors
    ///
    /// Returns [`DialError`] when the link's origin or pin fails the
    /// transport policy, or it holds no library key.
    pub fn new(
        config: HostClientConfig,
        runner: R,
        sampler: Box<dyn HeartbeatSource>,
    ) -> Result<(Self, HostClientHandle), DialError> {
        let endpoint =
            OwnerEndpoint::new(&config.link.owner_origin, config.link.spki_pin.as_deref())?;
        let library_key = config.link.library_key.ok_or_else(|| {
            DialError::Invalid("the link holds no key of its library; join it again".into())
        })?;
        let (conn, _) = watch::channel(None);
        let (connections, _) = watch::channel(0);
        let (refreshed, _) = watch::channel(0);
        let (consented, _) = watch::channel(BTreeSet::new());
        let (claim_scope, _) = watch::channel(config.link.claim_scope());
        let (wakes, _) = broadcast::channel(WAKE_BUFFER);
        let shared = Arc::new(Shared {
            endpoint,
            library_id: config.link.parent_library_id.clone(),
            library_key,
            node_id: config.link.remote_node_id.clone(),
            incarnation: config.incarnation,
            software_version: config.software_version,
            sign_key: SigningKey::from_bytes(config.keys.sign_seed()),
            box_secret: Zeroizing::new(*config.keys.box_secret()),
            timing: config.timing,
            max_jobs: config.max_jobs,
            claim_kinds: config.claim_kinds.into_iter().collect(),
            consented,
            claim_scope,
            held: Mutex::new(HashMap::new()),
            conn,
            connections,
            claims_after_refresh: config.claims_after_refresh,
            refreshed,
            wakes,
            job_slots: Arc::new(Semaphore::new(config.max_jobs)),
            slot_freed: Arc::new(Notify::new()),
            share: config.share,
            next_serial: AtomicU64::new(1),
            abandoned: AtomicBool::new(false),
        });
        let handle = HostClientHandle {
            shared: Arc::clone(&shared),
        };
        Ok((
            Self {
                shared,
                runner: Arc::new(runner),
                sampler: Arc::new(Mutex::new(sampler)),
            },
            handle,
        ))
    }

    /// Connects, serves, and reconnects until `shutdown` turns true (or its
    /// sender is dropped) or the owner revokes this node.
    ///
    /// Every held job is cancelled as lost when this returns, whatever the
    /// reason, and also when the future is dropped or its task aborted
    /// first, so no job task keeps running for a client that is gone.
    pub async fn run(self, shutdown: watch::Receiver<bool>) -> ClientExit {
        let _abandon = AbandonOnDrop(&self.shared);
        self.serve_until_exit(shutdown).await
    }

    /// The reconnect loop behind [`Self::run`].
    async fn serve_until_exit(&self, mut shutdown: watch::Receiver<bool>) -> ClientExit {
        let timing = self.shared.timing;
        let mut backoff = timing.backoff_min;
        loop {
            if *shutdown.borrow() {
                return ClientExit::Shutdown;
            }
            let mut stopping = false;
            let end = tokio::select! {
                end = self.connect_and_serve() => end,
                changed = shutdown.changed() => {
                    stopping = changed.is_err();
                    SessionEnd::Served
                }
            };
            self.shared.conn.send_replace(None);
            if stopping || *shutdown.borrow() {
                return ClientExit::Shutdown;
            }
            match end {
                SessionEnd::Revoked => {
                    tracing::error!(
                        node_id = %self.shared.node_id,
                        library_id = %self.shared.library_id,
                        "the owner revoked this branch node; stopping the library link"
                    );
                    return ClientExit::Revoked;
                }
                SessionEnd::Served => backoff = timing.backoff_min,
                SessionEnd::Failed(reason) => {
                    tracing::warn!(
                        library_id = %self.shared.library_id,
                        origin = %self.shared.endpoint.origin(),
                        %reason,
                        "owner connection failed"
                    );
                }
            }
            let jitter_ms = u64::try_from(backoff.as_millis() / 4).unwrap_or(0);
            let delay =
                backoff + Duration::from_millis(rand::rng().random_range(0..=jitter_ms.max(1)));
            backoff = (backoff * 2).min(timing.backoff_max);
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                changed = shutdown.changed() => {
                    if changed.is_err() {
                        return ClientExit::Shutdown;
                    }
                }
            }
        }
    }

    /// One connection: dial, handshake, serve.
    async fn connect_and_serve(&self) -> SessionEnd {
        let socket = match self.shared.endpoint.connect_socket().await {
            Ok(socket) => socket,
            Err(err) => return SessionEnd::Failed(err.to_string()),
        };
        let (socket, owner_box_key) = match self.handshake(socket).await {
            Ok(welcomed) => welcomed,
            Err(end) => return end,
        };
        self.serve(socket, owner_box_key).await
    }

    /// hello → challenge → auth → welcome, then `resumed` when the hello
    /// listed fences.
    async fn handshake(
        &self,
        mut socket: OwnerSocket,
    ) -> Result<(OwnerSocket, [u8; 32]), SessionEnd> {
        let shared = &self.shared;
        let resume = shared.held_fences();
        let resuming = !resume.is_empty();
        let node_nonce: [u8; NONCE_LEN] =
            rand::RngExt::random(&mut rand::rand_core::UnwrapErr(rand::rngs::SysRng));
        let hello = Frame::new(
            "hello",
            Body::Hello {
                node_id: shared.node_id.clone(),
                incarnation: shared.incarnation.clone(),
                nonce: encode_nonce(&node_nonce),
                software_version: shared.software_version.clone(),
                resume,
            },
        );
        let hello_at = tokio::time::Instant::now();
        send(&mut socket, &hello).await?;
        let challenge = next_handshake_frame(&mut socket).await?;
        let Body::Challenge { nonce, library_id } = challenge.body else {
            return Err(SessionEnd::Failed("expected a challenge".into()));
        };
        if library_id != shared.library_id {
            // Never sign a challenge for another library.
            close(&mut socket, CLOSE_PROTOCOL).await;
            return Err(SessionEnd::Failed(
                "the owner answered for another library".into(),
            ));
        }
        let Some(nonce) = decode_nonce(&nonce) else {
            return Err(SessionEnd::Failed("malformed challenge nonce".into()));
        };
        let sig = sign_auth(
            &shared.sign_key,
            &AuthContext {
                library_id: &shared.library_id,
                node_id: &shared.node_id,
                incarnation: &shared.incarnation,
                nonce: &nonce,
                owner_origin: shared.endpoint.origin(),
            },
        );
        send(&mut socket, &Frame::new("auth", Body::Auth { sig })).await?;
        let welcome = next_handshake_frame(&mut socket).await?;
        let Body::Welcome {
            node_id,
            library_id,
            box_key,
            sig,
        } = welcome.body
        else {
            return Err(SessionEnd::Failed("expected a welcome".into()));
        };
        if node_id != shared.node_id || library_id != shared.library_id {
            close(&mut socket, CLOSE_PROTOCOL).await;
            return Err(SessionEnd::Failed("the welcome names another node".into()));
        }
        let owner_box_key = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(box_key.trim())
            .ok()
            .and_then(|raw| <[u8; 32]>::try_from(raw).ok())
            .filter(|key| validate_box_public_key(key).is_ok());
        let Some(owner_box_key) = owner_box_key else {
            close(&mut socket, CLOSE_PROTOCOL).await;
            return Err(SessionEnd::Failed(
                "the welcome carries no valid owner box key".into(),
            ));
        };
        // Store sign-ins are sealed to this key, so it must come from the
        // library itself: a proxy or tunnel that ends its TLS could put in
        // its own.
        let signed = WelcomeContext {
            library_id: &shared.library_id,
            node_id: &shared.node_id,
            incarnation: &shared.incarnation,
            node_nonce: &node_nonce,
            library_nonce: &nonce,
            owner_origin: shared.endpoint.origin(),
            box_key: &owner_box_key,
        };
        if shared.library_key.verify_welcome(&signed, &sig).is_err() {
            tracing::error!(
                library_id = %shared.library_id,
                library_key = %shared.library_key,
                "the welcome is not signed with the library's key; something between this branch and the library may be answering for it"
            );
            close(&mut socket, CLOSE_PROTOCOL).await;
            return Err(SessionEnd::Failed(
                "the welcome is not signed by this library".into(),
            ));
        }
        if resuming {
            let resumed = next_handshake_frame(&mut socket).await?;
            let Body::Resumed {
                renewed,
                lost,
                unchecked,
                lease_secs,
            } = resumed.body
            else {
                return Err(SessionEnd::Failed("expected resumed".into()));
            };
            // An unchecked fence is neither renewed nor lost: its renew
            // loop keeps renewing it and that answer decides.
            tracing::info!(
                renewed = renewed.len(),
                lost = lost.len(),
                unchecked = unchecked.len(),
                "owner answered the held fences"
            );
            shared.mark_lost(&lost);
            shared.mark_renewed(&renewed, hello_at, lease_secs);
        }
        Ok((socket, owner_box_key))
    }

    /// The welcomed connection: writer, heartbeat and claim tasks, and the
    /// read loop.
    async fn serve(&self, socket: OwnerSocket, owner_box_key: [u8; 32]) -> SessionEnd {
        let shared = &self.shared;
        let (sink, stream) = socket.split();
        let (outbox, queue) = mpsc::channel(SEND_QUEUE_FRAMES);
        let conn = Conn {
            serial: shared.next_serial.fetch_add(1, Ordering::Relaxed),
            outbox,
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: Arc::new(AtomicU64::new(1)),
            owner_box_key,
            timeout: shared.timing.request_timeout,
        };
        let mut tasks = vec![bookclerk_config::task::spawn(writer(sink, queue))];
        tasks.push(bookclerk_config::task::spawn(heartbeat_loop(
            Arc::clone(shared),
            conn.clone(),
            Arc::clone(&self.sampler),
        )));
        if shared.max_jobs > 0 {
            // The count this connection gets once welcomed below; only this
            // task serves a connection, so nothing else bumps it first.
            let number = *shared.connections.borrow() + 1;
            tasks.push(bookclerk_config::task::spawn(claim_loop(
                Arc::clone(shared),
                conn.clone(),
                number,
                Arc::clone(&self.runner),
            )));
        }
        let _tasks = AbortOnDrop(tasks);
        shared.conn.send_replace(Some(conn.clone()));
        shared.connections.send_modify(|count| *count += 1);
        tracing::info!(
            node_id = %shared.node_id,
            library_id = %shared.library_id,
            serial = conn.serial,
            "connected to the library"
        );
        let end = read_loop(shared, stream, &conn).await;
        shared.conn.send_if_modified(|live| {
            let ours = live.as_ref().is_some_and(|live| live.serial == conn.serial);
            if ours {
                *live = None;
            }
            ours
        });
        lock(&conn.pending).clear();
        tracing::info!(node_id = %shared.node_id, serial = conn.serial, "owner connection ended");
        end
    }
}

/// Sends one frame during the handshake.
async fn send(socket: &mut OwnerSocket, frame: &Frame) -> Result<(), SessionEnd> {
    socket
        .send(Message::Text(frame.to_text().into()))
        .await
        .map_err(|err| SessionEnd::Failed(format!("send failed: {err}")))
}

/// Sends a close frame; the owner may already be gone.
async fn close(socket: &mut OwnerSocket, code: u16) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        })))
        .await;
}

/// The next handshake frame, within the handshake timeout. A close with
/// [`CLOSE_REVOKED`] is [`SessionEnd::Revoked`].
async fn next_handshake_frame(socket: &mut OwnerSocket) -> Result<Frame, SessionEnd> {
    let deadline = Instant::now() + Duration::from_secs(HANDSHAKE_TIMEOUT_SECS);
    loop {
        let message = tokio::time::timeout_at(deadline.into(), socket.next())
            .await
            .map_err(|_| SessionEnd::Failed("handshake timed out".into()))?;
        match message {
            Some(Ok(Message::Text(text))) => {
                return Frame::parse(text.as_str())
                    .map_err(|err| SessionEnd::Failed(format!("handshake frame: {err}")));
            }
            Some(Ok(Message::Close(frame))) => {
                let code = frame.map(|frame| u16::from(frame.code));
                return Err(if code == Some(CLOSE_REVOKED) {
                    SessionEnd::Revoked
                } else {
                    SessionEnd::Failed(format!("owner closed the handshake with {code:?}"))
                });
            }
            Some(Ok(Message::Binary(_))) => {
                return Err(SessionEnd::Failed("binary handshake frame".into()))
            }
            Some(Ok(_)) => {}
            Some(Err(err)) => return Err(SessionEnd::Failed(format!("handshake: {err}"))),
            None => return Err(SessionEnd::Failed("owner closed the handshake".into())),
        }
    }
}

/// Drains the send queue into the socket.
async fn writer(mut sink: SplitSink<OwnerSocket, Message>, mut queue: mpsc::Receiver<Message>) {
    while let Some(message) = queue.recv().await {
        let closing = matches!(message, Message::Close(_));
        if sink.send(message).await.is_err() || closing {
            break;
        }
    }
    let _ = sink.close().await;
}

/// Reads frames until the connection ends: answers go to their requests,
/// wakes to subscribers (then acked); pings and the idle timeout run here.
async fn read_loop(
    shared: &Arc<Shared>,
    mut stream: SplitStream<OwnerSocket>,
    conn: &Conn,
) -> SessionEnd {
    let timing = shared.timing;
    let mut ping = tokio::time::interval(timing.ping_interval);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping.reset();
    let mut last_inbound = Instant::now();
    loop {
        tokio::select! {
            _ = ping.tick() => {
                if last_inbound.elapsed() >= timing.idle_timeout {
                    let _ = conn.outbox.try_send(Message::Close(Some(CloseFrame {
                        code: CloseCode::Normal,
                        reason: "idle".into(),
                    })));
                    return SessionEnd::Served;
                }
                // A full queue already keeps the owner busy; skip the ping.
                if let Err(mpsc::error::TrySendError::Closed(_)) =
                    conn.outbox.try_send(Message::Ping(Default::default()))
                {
                    return SessionEnd::Served;
                }
            }
            message = stream.next() => {
                let Some(Ok(message)) = message else { return SessionEnd::Served };
                last_inbound = Instant::now();
                match message {
                    Message::Text(text) => {
                        let Ok(frame) = Frame::parse(text.as_str()) else {
                            let _ = conn.outbox.try_send(Message::Close(Some(CloseFrame {
                                code: CloseCode::from(CLOSE_PROTOCOL),
                                reason: "malformed frame".into(),
                            })));
                            return SessionEnd::Served;
                        };
                        if let Body::Wake { message } = frame.body {
                            let kind = message
                                .get("type")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            tracing::debug!(kind = %kind, "owner wake");
                            // Ack only a wake some handler received: an
                            // unacked delivery stays durable on the owner,
                            // which sends it again after its lease or on
                            // the next connection.
                            if shared.wakes.send(message).is_err() {
                                tracing::debug!(kind = %kind, "no wake subscriber; leaving the wake unacked");
                                continue;
                            }
                            let ack = Message::Text(Frame::new(frame.id, Body::Ack {}).to_text().into());
                            if !matches!(
                                tokio::time::timeout(timing.request_timeout, conn.outbox.send(ack)).await,
                                Ok(Ok(()))
                            ) {
                                return SessionEnd::Served;
                            }
                            continue;
                        }
                        let waiting = lock(&conn.pending).remove(&frame.id);
                        match waiting {
                            // A request that timed out as its answer came
                            // in dropped its receiver: the answer is then
                            // unsolicited (a late `work` is handed back).
                            Some(answer) => {
                                if let Err(frame) = answer.send(frame) {
                                    unsolicited(shared, conn, frame);
                                }
                            }
                            None => unsolicited(shared, conn, frame),
                        }
                    }
                    Message::Close(frame) => {
                        let code = frame.map(|frame| u16::from(frame.code));
                        if code == Some(CLOSE_REVOKED) {
                            return SessionEnd::Revoked;
                        }
                        tracing::info!(?code, "owner closed the connection");
                        return SessionEnd::Served;
                    }
                    Message::Binary(_) => {
                        let _ = conn.outbox.try_send(Message::Close(Some(CloseFrame {
                            code: CloseCode::from(CLOSE_PROTOCOL),
                            reason: "binary frames are refused".into(),
                        })));
                        return SessionEnd::Served;
                    }
                    Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
                }
            }
        }
    }
}

/// Handles an owner frame no request is waiting for. A `work` for a job
/// answers a claim that already timed out (and was retried): nothing here
/// runs it, so it is given back with `release` (reason
/// [`CLAIM_ABANDONED`]) under its fence. The owner frees the lease now
/// instead of when it expires, and the job spends no attempt and keeps its
/// resume, since it never ran. Anything else is dropped.
fn unsolicited(shared: &Arc<Shared>, conn: &Conn, frame: Frame) {
    let Body::Work {
        item, job, fence, ..
    } = frame.body
    else {
        tracing::debug!(id = %frame.id, "unsolicited owner frame");
        return;
    };
    if item != ITEM_JOB || shared.holds(&job.id, fence) {
        tracing::debug!(id = %frame.id, "unsolicited owner work frame");
        return;
    }
    tracing::warn!(job_id = %job.id, fence, "owner granted a job to a claim that timed out; handing it back");
    let conn = conn.clone();
    bookclerk_config::task::spawn(async move {
        let answer = conn
            .request(Body::Release {
                job_id: job.id.clone(),
                fence,
                reason: CLAIM_ABANDONED.into(),
            })
            .await;
        if !matches!(
            answer.map(|frame| frame.body),
            Ok(Body::Accepted {} | Body::Lost { .. })
        ) {
            tracing::warn!(job_id = %job.id, fence, "the owner did not take the abandoned job back; its lease will expire");
        }
    });
}

/// Sends a heartbeat every interval until the connection goes away. A
/// heartbeat the owner does not answer is retried with backoff (never
/// slower than the interval); the loop ends only with its connection.
async fn heartbeat_loop(
    shared: Arc<Shared>,
    conn: Conn,
    sampler: Arc<Mutex<Box<dyn HeartbeatSource>>>,
) {
    let interval = shared.timing.heartbeat_interval;
    let mut retry = shared.timing.backoff_min;
    loop {
        let sampler = Arc::clone(&sampler);
        let Ok(sample) =
            bookclerk_config::task::spawn_blocking(move || lock(&sampler).sample()).await
        else {
            return;
        };
        let beat = Body::Heartbeat {
            started_at: sample.started_at,
            interval_secs: interval.as_secs().max(1),
            cpu_millicores: sample.cpu_millicores,
            memory_bytes: sample.memory_bytes,
            cpu_used_millicores: sample.cpu_used_millicores,
            memory_available_bytes: sample.memory_available_bytes,
            files_dir_free_bytes: sample.files_dir_free_bytes,
            public_origin: sample.public_origin,
            budget_cpu_millicores: sample.budget_share.map(|share| share.cpu_millicores),
            budget_memory_bytes: sample.budget_share.and_then(|share| share.memory_bytes),
        };
        let delay = match conn.request(beat).await {
            Ok(answer) => {
                if !matches!(answer.body, Body::Accepted {}) {
                    tracing::debug!("owner did not record the heartbeat");
                }
                retry = shared.timing.backoff_min;
                interval
            }
            Err(Unavailable) => {
                if conn.is_closed() {
                    return;
                }
                tracing::warn!(
                    serial = conn.serial,
                    "owner did not answer the heartbeat; retrying"
                );
                let delay = retry.min(interval);
                retry = next_retry(retry, shared.timing.backoff_max);
                delay
            }
        };
        tokio::time::sleep(delay).await;
    }
}

/// A claimed job's slot: its permit, and a wake for a claim loop waiting
/// under its share when the slot is given back.
struct JobSlot {
    /// The semaphore permit the slot holds; `None` only while the slot is
    /// being dropped.
    permit: Option<OwnedSemaphorePermit>,
    /// Woken on drop.
    freed: Arc<Notify>,
}

impl Drop for JobSlot {
    /// Gives the permit back, then wakes every claim loop waiting for a job
    /// to finish. The permit goes first so a woken loop already counts the
    /// slot as free; waking first could let a loop re-check, still see the
    /// slot held, and wait for a notification that never comes.
    fn drop(&mut self) {
        drop(self.permit.take());
        self.freed.notify_waiters();
    }
}

impl Shared {
    /// Jobs whose slot is taken now (claimed and running, or being
    /// claimed).
    fn jobs_held(&self) -> usize {
        self.max_jobs
            .saturating_sub(self.job_slots.available_permits())
    }

    /// Whether this link may claim another job while it holds `held`:
    /// below its share of the machine, when it has one.
    fn share_allows(&self, held: usize) -> bool {
        self.share
            .as_ref()
            .is_none_or(|share| held < *share.borrow())
    }
}

/// Waits until this link's share of the machine leaves room for one more
/// job: until the share grows or a held job gives its slot back. Returns
/// at once for a host that does not share its capacity.
///
/// # Returns
///
/// `false` when the share's sender is gone (the daemon is shutting the
/// link down), so the claim loop should end.
async fn wait_for_share(shared: &Shared) -> bool {
    let Some(mut share) = shared.share.clone() else {
        return true;
    };
    loop {
        // Registered before the count is read, so a slot given back in
        // between still wakes this wait.
        let freed = shared.slot_freed.notified();
        tokio::pin!(freed);
        freed.as_mut().enable();
        if shared.jobs_held() < *share.borrow_and_update() {
            return true;
        }
        tokio::select! {
            changed = share.changed() => {
                if changed.is_err() {
                    return false;
                }
            }
            () = &mut freed => {}
        }
    }
}

/// Pulls jobs while job slots are free and the host would claim anything
/// (some kind runs here and some plugin is consented). Under
/// [`HostClientConfig::claims_after_refresh`] it first waits for the
/// caller to re-read the deployments on connection `number`. A claim the
/// owner does not answer is retried with backoff; the loop ends only with
/// its connection.
async fn claim_loop<R: HostJobRunner>(
    shared: Arc<Shared>,
    conn: Conn,
    number: u64,
    runner: Arc<R>,
) {
    if shared.claims_after_refresh {
        // Consent and deployments still describe the last connection until
        // the caller re-reads them on this one.
        let mut refreshed = shared.refreshed.subscribe();
        if refreshed
            .wait_for(|through| *through >= number)
            .await
            .is_err()
        {
            return;
        }
    }
    let mut consented = shared.consented.subscribe();
    let mut retry = shared.timing.backoff_min;
    loop {
        if shared.claim_filter().is_none() {
            // Nothing to claim until the operator consents to something.
            if consented.changed().await.is_err() {
                return;
            }
            continue;
        }
        if !wait_for_share(&shared).await {
            return;
        }
        let Ok(permit) = Arc::clone(&shared.job_slots).acquire_owned().await else {
            return;
        };
        let slot = JobSlot {
            permit: Some(permit),
            freed: Arc::clone(&shared.slot_freed),
        };
        // The wait for a slot can outlast a share that shrank meanwhile.
        if !shared.share_allows(shared.jobs_held().saturating_sub(1)) {
            drop(slot);
            continue;
        }
        // The wait for a slot can outlast a revoke: claim under the consent
        // that holds now.
        let Some(filter) = shared.claim_filter() else {
            drop(slot);
            continue;
        };
        // The owner starts the lease after this; counting from here never
        // overstates it.
        let claimed_at = tokio::time::Instant::now();
        let claimed_wall = std::time::SystemTime::now();
        let answer = conn
            .request(Body::Claim {
                item: ITEM_JOB.into(),
                class: None,
                filter: Some(filter),
            })
            .await;
        if answer.is_ok() {
            retry = shared.timing.backoff_min;
        }
        match answer {
            Ok(Frame {
                body:
                    Body::Work {
                        item,
                        job,
                        fence,
                        lease_secs,
                        sealed_secrets,
                        plugin_keys,
                        source_plugin_key,
                        resumed,
                    },
                ..
            }) if item == ITEM_JOB => {
                tracing::info!(job_id = %job.id, fence, kind = %job.kind, "claimed a job from the owner");
                let host_job = HostJob {
                    node_id: shared.node_id.clone(),
                    job,
                    fence,
                    lease_secs,
                    plugin_keys,
                    source_plugin_key,
                    lease_deadline: claimed_wall + Duration::from_secs(lease_secs).min(MAX_LEASE),
                    resumed,
                };
                // A job run continues the trace of the code on the owner
                // that queued it, as it does on the owner.
                let span = bookclerk_config::root_span!(
                    "job",
                    job_id = %host_job.job.id,
                    job_kind = %host_job.job.kind,
                    fence = host_job.fence,
                );
                if let Some(parent) = host_job
                    .job
                    .trace_parent
                    .as_deref()
                    .and_then(bookclerk_config::trace_context::TraceParent::from_stored)
                {
                    bookclerk_config::trace_context::set_remote_parent(&span, &parent);
                }
                bookclerk_config::task::spawn(
                    run_job(
                        Arc::clone(&shared),
                        Arc::clone(&runner),
                        slot,
                        host_job,
                        sealed_secrets,
                        claimed_at,
                    )
                    .instrument(span),
                );
            }
            Ok(Frame {
                body: Body::NoWork { retry_after_secs },
                ..
            }) => {
                drop(slot);
                // A new consent is worth a claim right away.
                let _ = tokio::time::timeout(
                    Duration::from_secs(retry_after_secs.clamp(1, 300)),
                    consented.changed(),
                )
                .await;
            }
            Ok(other) => {
                drop(slot);
                if let Body::Error { code, .. } = &other.body {
                    tracing::warn!(%code, "owner did not serve the claim");
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            Err(Unavailable) => {
                drop(slot);
                if conn.is_closed() {
                    return;
                }
                tracing::warn!(
                    serial = conn.serial,
                    "owner did not answer the claim; retrying"
                );
                tokio::time::sleep(retry).await;
                retry = next_retry(retry, shared.timing.backoff_max);
            }
        }
    }
}

/// Text cut to [`MAX_REPORT_TEXT_BYTES`] on a character boundary.
fn bounded(mut text: String) -> String {
    if text.len() > MAX_REPORT_TEXT_BYTES {
        let mut end = MAX_REPORT_TEXT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// Runs one claimed job to its report.
async fn run_job<R: HostJobRunner>(
    shared: Arc<Shared>,
    runner: Arc<R>,
    slot: JobSlot,
    host_job: HostJob,
    sealed_secrets: Option<String>,
    claimed_at: tokio::time::Instant,
) {
    let job_id = host_job.job.id.clone();
    let fence = host_job.fence;
    let lease_secs = host_job.lease_secs;
    let cancel = Arc::new(AtomicBool::new(false));
    let lost = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Mutex::new(None));
    let grant = Duration::from_secs(lease_secs).min(MAX_LEASE);
    let resumed = Arc::new(ResumeSlot::default());
    {
        let mut held = lock(&shared.held);
        if shared.abandoned.load(Ordering::SeqCst) {
            // The client stopped between the claim and here: the job is
            // never started, and its lease runs out on the owner.
            tracing::warn!(%job_id, fence, "the client stopped before the job started; dropping it");
            return;
        }
        held.insert(
            job_id.clone(),
            HeldJob {
                fence,
                plugin_keys: host_job.plugin_keys.clone(),
                cancel: Arc::clone(&cancel),
                lost: Arc::clone(&lost),
                release: Arc::clone(&release),
                grant,
                resumed: Arc::clone(&resumed),
            },
        );
    }
    // Checked after the job is held, so a revocation racing the claim is
    // seen either here or by `release_unconsented`.
    if !shared.claim_kinds.contains(&host_job.job.kind) {
        *lock(&release) = Some(KIND_NOT_RUN_HERE);
    } else if !shared.consents_to(&host_job.plugin_keys) {
        *lock(&release) = Some(AWAITING_HOST_CONSENT);
    }
    let refused = *lock(&release);
    if let Some(reason) = refused {
        tracing::warn!(%job_id, fence, reason, "giving back a job this host will not run");
        give_back(&shared, &job_id, fence, reason, &lost).await;
        shared.release(&job_id, fence);
        drop(slot);
        return;
    }
    let opened = match sealed_secrets.as_deref() {
        None => Ok(Vec::new()),
        Some(sealed) => open_secrets(&shared.box_secret, &shared.node_id, &job_id, fence, sealed),
    };
    if let Ok(entries) = &opened {
        register_for_redaction(entries);
    }
    // Renewals keep running through `report`, which can take up to
    // [`REPORT_DEADLINE`]: a slow report must not let the fence lapse and
    // throw away finished work, nor a fail for secrets that do not open.
    let renewer = (!lost.load(Ordering::SeqCst)).then(|| {
        AbortOnDrop(vec![bookclerk_config::task::spawn(renew_loop(
            Arc::clone(&shared),
            job_id.clone(),
            fence,
            (claimed_at, grant),
            Arc::clone(&cancel),
            Arc::clone(&lost),
            resumed,
        ))])
    });
    let result = match opened {
        // Abandoned (shutdown, revocation) since it was held: never start
        // the runner under a fence whose result is discarded.
        _ if lost.load(Ordering::SeqCst) => Err(HostJobError::new(
            "cancelled",
            "the client stopped before the job started",
        )),
        // The grant ran out before the job could start (a late `work`, a
        // starved runtime): the owner may already have handed the fence to
        // another host, so never start it and drop the result.
        _ if tokio::time::Instant::now() >= claimed_at + grant => {
            tracing::warn!(%job_id, fence, "the job's lease ran out before it started; dropping it");
            lost.store(true, Ordering::SeqCst);
            Err(HostJobError::new(
                "cancelled",
                "the job's lease ran out before it started",
            ))
        }
        Err(_) => {
            tracing::warn!(%job_id, fence, "job secrets do not open with this node's box key");
            Err(HostJobError::new(
                SECRETS_UNOPENABLE,
                "the job's secrets do not open with this host's enrolled key",
            ))
        }
        Ok(entries) => {
            let ctx = HostJobCtx::new(
                host_job,
                HandedSecrets::new(entries),
                Arc::clone(&cancel),
                Arc::clone(&lost),
                Arc::clone(&finished),
                Arc::clone(&shared),
            );
            runner.run(ctx).await
        }
    };
    // A run that stopped because it was cancelled (the operator's cancel,
    // a lost fence) never reports success, even when the runner returned
    // what it had so far; only the owner's own completion stands.
    let result = match result {
        Ok(_) if cancel.load(Ordering::SeqCst) && !finished.load(Ordering::SeqCst) => Err(
            HostJobError::new("cancelled", "the job was cancelled before it finished"),
        ),
        other => other,
    };
    let given_back = *lock(&release);
    if lost.load(Ordering::SeqCst) {
        tracing::warn!(%job_id, fence, "discarding the result of a job whose fence was lost");
    } else if let Some(reason) = given_back {
        tracing::warn!(%job_id, fence, reason, "discarding the result of a job given back");
        give_back(&shared, &job_id, fence, reason, &lost).await;
    } else if finished.load(Ordering::SeqCst) && result.is_ok() {
        // The owner completed the job with its last upload's commit.
        tracing::info!(%job_id, fence, "the job completed with its last upload");
    } else {
        let give_back_on = GiveBackOn { release: &release };
        report(&shared, &job_id, fence, result, &lost, give_back_on).await;
    }
    drop(renewer);
    shared.release(&job_id, fence);
    drop(slot);
}

/// Gives a job back unrun with `release` under its fence. The owner
/// decides from its own record whether the claim was a resume.
async fn give_back(
    shared: &Arc<Shared>,
    job_id: &str,
    fence: i64,
    reason: &'static str,
    lost: &AtomicBool,
) {
    let body = Body::Release {
        job_id: job_id.to_string(),
        fence,
        reason: reason.into(),
    };
    send_final(shared, job_id, fence, body, false, lost, None).await;
}

/// Where a report finds a give-back marked while it waits to be sent.
#[derive(Clone, Copy)]
struct GiveBackOn<'a> {
    /// The job's release marker.
    release: &'a Mutex<Option<&'static str>>,
}

/// Extends a job's lease every third of it. A `lost` answer cancels the
/// job; `cancel` from the operator asks the runner to stop.
///
/// The lease the owner last confirmed is the claim's (`grant`, from
/// `claimed_at`), then each `renewed` (counted from when its renew was
/// sent) or `resumed` that lists the fence (counted from its `hello`, for
/// the lease the resume names), whichever is newest. Renewals follow the
/// newest lease's length, and one that is not answered before the lease
/// runs out counts as unanswered. Once it passes without a newer confirmation, whether the host is
/// disconnected or the owner leaves renewals unanswered, the job is marked
/// lost and cancelled: the owner may already have handed it elsewhere.
async fn renew_loop(
    shared: Arc<Shared>,
    job_id: String,
    fence: i64,
    (claimed_at, grant): (tokio::time::Instant, Duration),
    cancel: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
    resumed: Arc<ResumeSlot>,
) {
    /// A third of `lease`, at least 500 ms: how often it is renewed.
    fn renew_every(lease: Duration) -> Duration {
        Duration::from_millis(
            u64::try_from(lease.as_millis() / 3)
                .unwrap_or(u64::MAX)
                .max(500),
        )
    }
    // When the newest confirmation was made, starting with the claim: a
    // `resumed` replaces the lease only when its `hello` came after it,
    // since the owner's resume renewal set the lease from then (shorter,
    // if the owner's lease length changed while the host was away).
    let mut confirmed_at = claimed_at;
    let mut confirmed_until = claimed_at + grant;
    let mut every = renew_every(grant);
    loop {
        // A resume wakes the loop at once: its lease may be shorter than
        // the one it was sleeping on.
        let woken_by_resume = tokio::select! {
            () = tokio::time::sleep_until(
                (tokio::time::Instant::now() + every).min(confirmed_until),
            ) => false,
            () = resumed.wake.notified() => true,
        };
        if lost.load(Ordering::SeqCst) {
            return;
        }
        // Disconnected: the next hello resumes the fence, if the lease
        // still holds by then.
        if let Some(conn) = shared.current().filter(|_| !woken_by_resume) {
            let sent_at = tokio::time::Instant::now();
            // An answer that comes after the lease ran out is too late:
            // the owner may already have handed the job elsewhere.
            let answer = tokio::time::timeout_at(
                confirmed_until,
                conn.request(Body::Renew {
                    item: ITEM_JOB.into(),
                    job_id: job_id.clone(),
                    fence,
                    progress: None,
                }),
            )
            .await;
            match answer.map(|answer| answer.map(|frame| frame.body)) {
                Ok(Ok(Body::Renewed {
                    lease_secs,
                    cancel: cancelled,
                })) => {
                    let lease = Duration::from_secs(lease_secs).min(MAX_LEASE);
                    confirmed_at = sent_at;
                    confirmed_until = sent_at + lease;
                    every = renew_every(lease);
                    if cancelled {
                        tracing::info!(%job_id, fence, "the operator cancelled the job");
                        cancel.store(true, Ordering::SeqCst);
                    }
                }
                Ok(Ok(Body::Lost { .. })) => {
                    tracing::warn!(%job_id, fence, "the job's fence is lost; cancelling it");
                    lost.store(true, Ordering::SeqCst);
                    cancel.store(true, Ordering::SeqCst);
                    return;
                }
                _ => {}
            }
        }
        if let Some((hello_at, lease)) = lock(&resumed.latest).take() {
            if hello_at >= confirmed_at {
                confirmed_at = hello_at;
                confirmed_until = hello_at + lease;
                every = renew_every(lease);
            }
        }
        if tokio::time::Instant::now() >= confirmed_until {
            tracing::warn!(%job_id, fence, "the owner did not confirm the job's lease before it ran out; cancelling it");
            lost.store(true, Ordering::SeqCst);
            cancel.store(true, Ordering::SeqCst);
            return;
        }
    }
}

/// Reports a finished job under its fence, waiting for a connection when
/// there is none, until the owner answers or [`REPORT_DEADLINE`] passes.
///
/// The detail or error text is scrubbed of registered secrets first, so a
/// runner error that quotes a handed token never reaches the owner. A
/// give-back marked on `give_back_on` while the report waits (consent
/// revoked during a reconnect) sends `release` instead.
async fn report(
    shared: &Arc<Shared>,
    job_id: &str,
    fence: i64,
    result: Result<String, HostJobError>,
    lost: &AtomicBool,
    give_back_on: GiveBackOn<'_>,
) {
    let failed = result.is_err();
    let body = match result {
        Ok(detail) => Body::Complete {
            job_id: job_id.to_string(),
            fence,
            detail: Some(bounded(bookclerk_config::redact_str(&detail))),
        },
        Err(err) => Body::Fail {
            job_id: job_id.to_string(),
            fence,
            error_kind: bounded(err.kind),
            message: bounded(bookclerk_config::redact_str(&err.message)),
            account_permission: err.account_permission,
        },
    };
    send_final(
        shared,
        job_id,
        fence,
        body,
        failed,
        lost,
        Some(give_back_on),
    )
    .await;
}

/// Sends a job's final frame (`complete`, `fail` or `release`), waiting for
/// a connection when there is none, until the owner answers or
/// [`REPORT_DEADLINE`] passes. With `give_back_on`, each attempt first
/// checks the release marker and sends `release` once it is set.
async fn send_final(
    shared: &Arc<Shared>,
    job_id: &str,
    fence: i64,
    mut body: Body,
    failed: bool,
    lost: &AtomicBool,
    give_back_on: Option<GiveBackOn<'_>>,
) {
    let deadline = Instant::now() + REPORT_DEADLINE;
    loop {
        if lost.load(Ordering::SeqCst) {
            tracing::warn!(job_id, fence, "the job's fence was lost before its report");
            return;
        }
        let Some(conn) = shared.wait_conn(deadline).await else {
            tracing::warn!(
                job_id,
                fence,
                "no owner connection to report the job; its lease will expire"
            );
            return;
        };
        if let Some(on) = give_back_on {
            let marked = *lock(on.release);
            if let Some(reason) = marked.filter(|_| !matches!(body, Body::Release { .. })) {
                tracing::warn!(
                    job_id,
                    fence,
                    reason,
                    "the job was given back before its report went out"
                );
                body = Body::Release {
                    job_id: job_id.to_string(),
                    fence,
                    reason: reason.into(),
                };
            }
        }
        match conn.request(body.clone()).await.map(|frame| frame.body) {
            Ok(Body::Accepted {}) => {
                tracing::info!(job_id, fence, failed, "reported the job to the owner");
                return;
            }
            Ok(Body::Lost { .. }) => {
                tracing::warn!(job_id, fence, "the owner reports the job's fence lost");
                return;
            }
            Ok(Body::Error { code, message }) if code == "refused" => {
                tracing::warn!(job_id, fence, reason = %message, "the owner refused the job's report");
                return;
            }
            _ => {
                if Instant::now() >= deadline {
                    return;
                }
                tokio::time::sleep(shared.timing.backoff_min).await;
            }
        }
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
