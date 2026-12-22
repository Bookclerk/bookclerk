//! Bounded ingress into a plugin vat.
//!
//! Every call a [`PluginSession`](crate::PluginSession) sends its vat first
//! takes an [`Admission`] here, on the caller's side, before anything is
//! queued. The admission travels with the call through the vat's channel and
//! into the task that runs it, and releases its slots only when the call
//! ends. So the work queued for, or running on, one vat never exceeds the
//! slots below, and a caller that waits for a slot waits in its own future:
//! there is no hidden queue upstream of admission.
//!
//! Calls fall into classes that never share slots, so one class filling up
//! cannot hold up another:
//!
//! - [`Ingress::Loop`]: calls the vat runs one after another on its loop
//!   (entrypoint methods, storage, opens, `begin`).
//! - [`Ingress::Control`]: calls that end or advance work already started
//!   (`commit`, `rollback`, statements on an open transaction, handle close
//!   and other unit-handle maintenance). Their slots are reserved, so a
//!   saturated session can always finish what it began.
//! - [`Ingress::DbCall`]: autocommit statements on the library or a plugin
//!   binding, which run beside the loop. Each binding (the library counts
//!   as one) may take at most [`DB_BINDING_SHARE_NUM`]/[`DB_BINDING_SHARE_DEN`]
//!   of the lanes, the waiting room, the request bytes and the streams, so
//!   no binding can take every slot. A call's request bytes are charged when
//!   it enters the waiting room, so waiting work counts against the byte
//!   budget too, and a streamed call waits for its stream before it takes a
//!   lane, so it never holds a lane another call could run on. An open
//!   stream's wide frames are charged by their size as they arrive
//!   ([`StreamSlots::widen`]).
//! - [`Ingress::Handle`] and [`Ingress::ViewOpen`]: batches on an open read
//!   view or staged unit, and view opens, on lanes, waiting rooms and (for
//!   batches) request bytes of their own (an open can wait in the guest for
//!   another view to close; that view's next batch must still get through).
//!
//! - [`Ingress::Subscription`]: `subscribe` and the long waits of
//!   `awaitNotifications` on lanes of their own, so a wait that holds its
//!   lane for up to `maxNotificationWaitMs` never keeps a query, a handle
//!   batch or a close from the guest. Ending a subscription is a control
//!   call.
//!
//! Stopping the vat does not go through these slots: it is a
//! [`VatStop`] signal the vat watches beside its queue.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

use crate::PluginError;

/// Loop calls that may be queued on, or running in, one vat at once.
pub(crate) const VAT_LOOP_SLOTS: usize = 256;

/// Control calls (commit, rollback, transaction statements, handle
/// maintenance) that may be queued on, or running in, one vat at once.
///
/// Reserved apart from every other class so a saturated vat can still end
/// the transactions and handles it already holds.
pub(crate) const VAT_CONTROL_SLOTS: usize = 64;

/// Autocommit database calls one vat sends its guest at once.
///
/// The guest bounds its own work too (a PostgreSQL guest runs as many
/// library batches as its pool lanes allow, SQLite one writer and its read
/// connections), so this only caps what is in flight over the session.
pub(crate) const DB_CALL_LANES: usize = 32;

/// Autocommit database calls that may wait for a lane before new ones are
/// refused as `unavailable`.
pub(crate) const DB_CALL_QUEUE: usize = 1024;

/// Bytes of request payload (SQL text and parameters, estimated) that the
/// autocommit calls waiting for, or holding, lanes on one vat may carry at
/// once.
///
/// One request is at most the guest's `maxRequestBytes` (the scalar ceiling
/// for first-party guests), so this fits many of the largest requests.
pub(crate) const DB_REQUEST_BYTES: usize = 64 * 1024 * 1024;

/// Database streams one vat has open at once, from the call that opens one
/// until its reader is dropped.
///
/// While its frames fit one window
/// ([`bookclerk_plugin_abi::DB_STREAM_WINDOW_BYTES`]), an open stream holds
/// at most a few windows in host memory (the pull in flight, the frames the
/// reader has not taken and the frame it is decoding), so for ordinary rows
/// the vat's streams hold about [`DB_STREAM_LANES`] × 1.5 MiB. A frame wider
/// than that, one row with a large value, is charged to
/// [`DB_WIDE_FRAME_BYTES`] on top. A stream holds no call lane once it is
/// open, so streams never keep other calls from running.
pub(crate) const DB_STREAM_LANES: usize = 16;

/// Bytes of host memory reckoned for each byte of a wide frame while it is
/// read: the receive buffer (twice the frame while it grows), the decoded
/// message, and the row's values as the decoder and its reader hold them.
pub(crate) const DB_WIDE_FRAME_COPIES: usize = 8;

/// Bytes of host memory reckoned for each byte of a wide frame once it is
/// in, until its reader is done with it: the row's values, or the encoded
/// frame a relay passes on, in a buffer up to twice its size. The receive
/// buffers give a wide frame's memory back as soon as it is decoded.
pub(crate) const DB_HELD_FRAME_COPIES: usize = 3;

/// Most bytes one frame is charged: what the widest frame costs under the
/// smallest streamed budget an adapter may advertise
/// ([`bookclerk_plugin_abi::HOST_MIN_STREAMED_RESULT_BYTES`], 16 MiB and
/// its framing). A wider one (a row past 18 MiB, under a larger budget) is
/// charged this much rather than refused.
pub(crate) const DB_WIDE_FRAME_MAX_CHARGE: usize = 146 * 1024 * 1024;

/// Bytes the wide frames of one binding's open streams may be charged at
/// once: one of the widest being read while two streams hold theirs, so a
/// plugin can read a stream of large rows inside its loop over another.
pub(crate) const DB_BINDING_WIDE_FRAME_BYTES: usize = 256 * 1024 * 1024;

/// Bytes the wide frames of all of a vat's open streams may be charged at
/// once: one binding's share and one more of the widest frames, so a binding
/// holding its whole share never keeps another from reading.
pub(crate) const DB_WIDE_FRAME_BYTES: usize =
    DB_BINDING_WIDE_FRAME_BYTES + DB_WIDE_FRAME_MAX_CHARGE;

/// Longest a stream waits for its wide frame's charge.
///
/// The streams that hold the budget may be waiting for this one: a plugin
/// that reads it inside loops over them. Past this wait the read fails with
/// `unavailable`, which names the cause, instead of standing still until
/// the deadline.
pub(crate) const DB_WIDE_FRAME_WAIT: Duration = Duration::from_secs(30);

/// Numerator of the share of [`DB_CALL_LANES`], [`DB_CALL_QUEUE`],
/// [`DB_REQUEST_BYTES`] and [`DB_STREAM_LANES`] one binding may hold.
pub(crate) const DB_BINDING_SHARE_NUM: usize = 3;

/// Denominator of the share one binding may hold (see
/// [`DB_BINDING_SHARE_NUM`]).
pub(crate) const DB_BINDING_SHARE_DEN: usize = 4;

/// Batches on open unit handles one vat sends its guest at once.
///
/// They never share the lanes of ordinary calls: on SQLite a write waits for
/// an open view's writer permit, so writes filling the shared lanes would
/// otherwise keep the view's next read, and so its close, from ever running.
pub(crate) const DB_HANDLE_LANES: usize = 8;

/// `openReadView` calls one vat sends its guest at once, on lanes apart from
/// [`DB_HANDLE_LANES`]: an open waits in the guest for another view to
/// close, so opens sharing the batch lanes could keep that view's next read,
/// and so its close, from running.
pub(crate) const DB_VIEW_OPEN_LANES: usize = 4;

/// Handle batches that may wait for a lane before new ones are refused as
/// `unavailable`.
pub(crate) const DB_HANDLE_QUEUE: usize = 256;

/// `commitTransaction` / `rollbackTransaction` calls one vat sends its
/// guest at once, on lanes of their own: ending a transaction frees its
/// connection and the writer, so batches filling the handle lanes or their
/// waiting room must never keep it out.
pub(crate) const DB_HANDLE_END_LANES: usize = 4;

/// Transaction endings that may wait for a lane before new ones are refused
/// as `unavailable`: twice the first-party adapter's handle budget, so
/// every open transaction can queue its ending.
pub(crate) const DB_HANDLE_END_QUEUE: usize = 64;

/// View opens that may wait for a lane before new ones are refused as
/// `unavailable`; apart from [`DB_HANDLE_QUEUE`], so waiting opens never
/// keep a batch from a free handle lane.
pub(crate) const DB_VIEW_OPEN_QUEUE: usize = 64;

/// Bytes of request payload that handle batches waiting for, or holding,
/// handle lanes on one vat may carry at once; apart from
/// [`DB_REQUEST_BYTES`], so autocommit calls never keep a view's next batch
/// (and so its close) from the guest.
pub(crate) const DB_HANDLE_REQUEST_BYTES: usize = 16 * 1024 * 1024;

/// Subscription calls (`subscribe`, `awaitNotifications`) one vat sends
/// its guest at once. A host keeps one wait open per subscription and opens
/// a subscription rarely, so a few lanes are plenty.
pub(crate) const DB_SUBSCRIPTION_LANES: usize = 4;

/// Subscription calls that may wait for a lane before new ones are refused
/// as `unavailable`.
pub(crate) const DB_SUBSCRIPTION_QUEUE: usize = 4;

/// A binding's share of `total` (at least one).
const fn binding_share(total: usize) -> usize {
    let share = total * DB_BINDING_SHARE_NUM / DB_BINDING_SHARE_DEN;
    if share == 0 {
        1
    } else {
        share
    }
}

/// What a call asks the vat for, which decides the slots it takes.
pub(crate) enum Ingress<'a> {
    /// A call the vat runs on its loop.
    Loop,
    /// A call that ends or advances work already started (reserved slots).
    Control,
    /// An autocommit statement batch beside the loop.
    DbCall {
        /// The plugin binding it runs on, or `None` for the library.
        binding: Option<&'a str>,
        /// Estimated request payload in bytes ([`request_bytes`]).
        request_bytes: usize,
        /// Whether the reply is collected from stream frames.
        streamed: bool,
        /// The request's deadline in Unix milliseconds (`0` = none); the
        /// wait for a slot counts against it.
        deadline_unix_ms: u64,
        /// The caller's cancel flag; raised, the wait ends.
        cancel: &'a AtomicBool,
    },
    /// A batch on an open read view or staged unit.
    Handle {
        /// Estimated request payload in bytes ([`request_bytes`]).
        request_bytes: usize,
        /// The batch's deadline in Unix milliseconds (`0` = none).
        deadline_unix_ms: u64,
    },
    /// An `openReadView`.
    ViewOpen,
    /// A `commitTransaction` or `rollbackTransaction`, on lanes no batch
    /// can take.
    HandleEnd,
    /// A `subscribe` or an `awaitNotifications`.
    Subscription,
}

/// The slots one admitted call holds until it ends.
///
/// Moves with the call through the vat's channel and into the task that runs
/// it; dropping it frees the slots.
#[must_use = "dropping an admission frees its slots"]
pub(crate) struct Admission {
    /// Held semaphore permits, in acquisition order.
    _permits: Vec<OwnedSemaphorePermit>,
    /// A streamed call's stream slots (its binding's and the vat's), which
    /// [`Self::take_stream_slots`] hands to the open stream so they outlive
    /// the call that opened it.
    stream: Vec<OwnedSemaphorePermit>,
    /// Where a streamed call's wide frames are charged (none for any other
    /// call).
    wide: Option<WideFrameBudget>,
}

/// The byte budgets a stream's wide frames are charged to.
#[derive(Clone)]
struct WideFrameBudget {
    /// The binding's share ([`DB_BINDING_WIDE_FRAME_BYTES`]).
    binding: Arc<Semaphore>,
    /// The whole vat's budget ([`DB_WIDE_FRAME_BYTES`]).
    vat: Arc<Semaphore>,
}

/// The slots of one open database stream: held for as long as its reader
/// exists, so [`DB_STREAM_LANES`] bounds how many streams one vat has open,
/// and [`DB_WIDE_FRAME_BYTES`] what their wide frames hold.
#[must_use = "dropping the slots frees them"]
pub(crate) struct StreamSlots {
    /// The stream permits.
    _permits: Vec<OwnedSemaphorePermit>,
    /// Where wide frames are charged.
    wide: Option<WideFrameBudget>,
    /// Length of the last wide frame, the one `held` is for.
    frame: usize,
    /// The charge held for the last wide frame.
    held: WideFrameCharge,
}

/// Bytes charged for a stream's wide frames.
#[derive(Default)]
pub(crate) struct WideFrameCharge {
    /// Bytes each permit stands for.
    bytes: usize,
    /// The permits of the binding's share and the vat's budget.
    permits: Vec<OwnedSemaphorePermit>,
}

/// A wait for a [`WideFrameCharge`].
pub(crate) type WideFrameWait =
    Pin<Box<dyn Future<Output = Result<WideFrameCharge, PluginError>> + Send>>;

/// What a frame of `len` bytes is charged at `copies` bytes for each.
fn frame_charge(len: usize, copies: usize) -> usize {
    len.saturating_mul(copies).min(DB_WIDE_FRAME_MAX_CHARGE)
}

impl StreamSlots {
    /// Starts charging a frame of `frame_len` bytes, before the rest of it
    /// is read.
    ///
    /// A frame within one window is covered by the stream's slot. The charge
    /// for the frame before is lowered to what its row takes, and given up
    /// when the wait is first polled: only then has the reader come back for
    /// more, so it is done with that row. A stream that waits so holds
    /// nothing, and two streams that both read a wide frame never wait for
    /// each other.
    ///
    /// # Returns
    ///
    /// The wait to finish before reading on, whose result goes to
    /// [`Self::hold`], or `None` when nothing more need be charged. It fails
    /// with `unavailable` once the vat has stopped or after
    /// [`DB_WIDE_FRAME_WAIT`].
    pub(crate) fn widen(&mut self, frame_len: u64) -> Option<WideFrameWait> {
        if frame_len <= u64::from(bookclerk_plugin_abi::DB_STREAM_WINDOW_BYTES) {
            return None;
        }
        // The frame before has ended, or this one's header could not follow.
        self.settle();
        self.frame = usize::try_from(frame_len).unwrap_or(usize::MAX);
        let bytes = frame_charge(self.frame, DB_WIDE_FRAME_COPIES);
        if bytes <= self.held.bytes {
            return None;
        }
        let budget = self.wide.clone()?;
        let previous = std::mem::take(&mut self.held);
        Some(Box::pin(async move {
            drop(previous);
            // The binding's share first, so a binding at its share holds
            // nothing of the vat's budget while it waits.
            let charge = async {
                let binding = acquire(&budget.binding, bytes).await?;
                let vat = acquire(&budget.vat, bytes).await?;
                Ok(WideFrameCharge {
                    bytes,
                    permits: vec![binding, vat],
                })
            };
            tokio::time::timeout(DB_WIDE_FRAME_WAIT, charge)
                .await
                .unwrap_or_else(|_| {
                    Err(PluginError::unavailable(
                        "other open streams hold too many large rows; finish or close them first",
                    ))
                })
        }))
    }

    /// Keeps a finished charge until the frame is in ([`Self::settle`]) or
    /// the stream ends.
    pub(crate) fn hold(&mut self, charge: WideFrameCharge) {
        self.held = charge;
    }

    /// Lowers the charge to what the last wide frame still takes once no
    /// wide frame is being read.
    ///
    /// The frame's last bytes are decoded right after this, in the same
    /// poll, so that short peak is not covered.
    pub(crate) fn settle(&mut self) {
        let keep = frame_charge(self.frame, DB_HELD_FRAME_COPIES);
        let Some(excess) = self.held.bytes.checked_sub(keep).filter(|n| *n > 0) else {
            return;
        };
        for permit in &mut self.held.permits {
            drop(permit.split(excess));
        }
        self.held.bytes = keep;
    }
}

impl Admission {
    /// Takes the stream slots out of a streamed call's admission (none for
    /// any other call); the rest stay with the call until it ends.
    pub(crate) fn take_stream_slots(&mut self) -> StreamSlots {
        StreamSlots {
            _permits: std::mem::take(&mut self.stream),
            wide: self.wide.take(),
            frame: 0,
            held: WideFrameCharge::default(),
        }
    }
}

#[cfg(test)]
impl VatAdmission {
    /// Whether every slot of every class is free and nobody waits: what a
    /// vat looks like once all its calls have ended, so a test can tell a
    /// leaked lane, byte or place.
    pub(crate) fn is_idle(&self) -> bool {
        let full = |sem: &Semaphore, total: usize| sem.available_permits() == total;
        let empty = |lanes: &Lanes| lanes.waiting.load(Ordering::SeqCst) == 0;
        let shares_idle = match self.bindings.lock() {
            Ok(shares) => shares.values().all(|share| {
                full(&share.lanes.lanes, binding_share(DB_CALL_LANES))
                    && empty(&share.lanes)
                    && full(&share.bytes, binding_share(DB_REQUEST_BYTES))
                    && full(&share.streams, binding_share(DB_STREAM_LANES))
                    && full(&share.wide_frames, DB_BINDING_WIDE_FRAME_BYTES)
            }),
            Err(_) => false,
        };
        shares_idle
            && full(&self.loop_slots, VAT_LOOP_SLOTS)
            && full(&self.control_slots, VAT_CONTROL_SLOTS)
            && full(&self.db.lanes, DB_CALL_LANES)
            && empty(&self.db)
            && full(&self.request_bytes, DB_REQUEST_BYTES)
            && full(&self.streams, DB_STREAM_LANES)
            && full(&self.wide_frames, DB_WIDE_FRAME_BYTES)
            && full(&self.handles.lanes, DB_HANDLE_LANES)
            && empty(&self.handles)
            && full(&self.handle_bytes, DB_HANDLE_REQUEST_BYTES)
            && full(&self.view_opens.lanes, DB_VIEW_OPEN_LANES)
            && empty(&self.view_opens)
            && full(&self.handle_ends.lanes, DB_HANDLE_END_LANES)
            && empty(&self.handle_ends)
            && full(&self.subscriptions.lanes, DB_SUBSCRIPTION_LANES)
            && empty(&self.subscriptions)
    }
}

#[cfg(test)]
impl Admission {
    /// An admission that holds no slots, for tests that start a call
    /// directly.
    pub(crate) fn free() -> Self {
        Self {
            _permits: Vec::new(),
            stream: Vec::new(),
            wide: None,
        }
    }
}

/// Lanes and a bounded waiting room in front of them.
struct Lanes {
    /// One permit per call holding a lane.
    lanes: Arc<Semaphore>,
    /// Callers waiting for a lane.
    waiting: Arc<AtomicUsize>,
    /// Most callers that may wait.
    queue: usize,
}

impl Lanes {
    /// `count` lanes with room for `queue` waiting callers.
    fn new(count: usize, queue: usize) -> Self {
        Self {
            lanes: Arc::new(Semaphore::new(count)),
            waiting: Arc::new(AtomicUsize::new(0)),
            queue,
        }
    }

    /// Counts one more waiting caller, or `None` when the room is full.
    fn enter(&self) -> Option<Waiting> {
        // Counted first, so two callers racing for the last place cannot
        // both take it; the one past the bound backs out.
        let entered = Waiting(Arc::clone(&self.waiting));
        let before = self.waiting.fetch_add(1, Ordering::SeqCst);
        (before < self.queue).then_some(entered)
    }
}

/// One caller counted in a waiting room until it drops.
struct Waiting(Arc<AtomicUsize>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One binding's share of the autocommit slots.
struct BindingShare {
    /// The binding's lanes and waiting room.
    lanes: Lanes,
    /// The binding's share of request bytes.
    bytes: Arc<Semaphore>,
    /// The binding's share of streamed calls.
    streams: Arc<Semaphore>,
    /// The binding's share of wide-frame bytes.
    wide_frames: Arc<Semaphore>,
}

impl BindingShare {
    /// A fresh share at the configured fractions.
    fn new() -> Self {
        Self {
            lanes: Lanes::new(binding_share(DB_CALL_LANES), binding_share(DB_CALL_QUEUE)),
            bytes: Arc::new(Semaphore::new(binding_share(DB_REQUEST_BYTES))),
            streams: Arc::new(Semaphore::new(binding_share(DB_STREAM_LANES))),
            wide_frames: Arc::new(Semaphore::new(DB_BINDING_WIDE_FRAME_BYTES)),
        }
    }

    /// Refuses every waiting and future admission on this share.
    fn close(&self) {
        self.lanes.lanes.close();
        self.bytes.close();
        self.streams.close();
        self.wide_frames.close();
    }
}

/// The admission slots of one vat, shared by its session and its thread.
pub(crate) struct VatAdmission {
    /// Loop calls queued or running.
    loop_slots: Arc<Semaphore>,
    /// Reserved control calls queued or running.
    control_slots: Arc<Semaphore>,
    /// Autocommit lanes and their waiting room.
    db: Lanes,
    /// Per-binding shares, keyed by binding name (`None` = the library).
    bindings: Mutex<HashMap<Option<String>, Arc<BindingShare>>>,
    /// Request bytes held by autocommit calls.
    request_bytes: Arc<Semaphore>,
    /// Streamed calls collecting replies.
    streams: Arc<Semaphore>,
    /// Bytes charged for the wide frames of open streams.
    wide_frames: Arc<Semaphore>,
    /// Handle-batch lanes and their waiting room.
    handles: Lanes,
    /// Request bytes held by handle batches.
    handle_bytes: Arc<Semaphore>,
    /// View-open lanes and their waiting room.
    view_opens: Lanes,
    /// Transaction-ending lanes and their waiting room.
    handle_ends: Lanes,
    /// Subscription lanes and their waiting room.
    subscriptions: Lanes,
    /// Every semaphore above has been closed and the shares are closed on
    /// creation.
    closed: AtomicBool,
}

impl Default for VatAdmission {
    fn default() -> Self {
        Self::new()
    }
}

impl VatAdmission {
    /// Admission at the configured limits.
    pub(crate) fn new() -> Self {
        Self {
            loop_slots: Arc::new(Semaphore::new(VAT_LOOP_SLOTS)),
            control_slots: Arc::new(Semaphore::new(VAT_CONTROL_SLOTS)),
            db: Lanes::new(DB_CALL_LANES, DB_CALL_QUEUE),
            bindings: Mutex::new(HashMap::new()),
            request_bytes: Arc::new(Semaphore::new(DB_REQUEST_BYTES)),
            streams: Arc::new(Semaphore::new(DB_STREAM_LANES)),
            wide_frames: Arc::new(Semaphore::new(DB_WIDE_FRAME_BYTES)),
            handles: Lanes::new(DB_HANDLE_LANES, DB_HANDLE_QUEUE),
            handle_bytes: Arc::new(Semaphore::new(DB_HANDLE_REQUEST_BYTES)),
            view_opens: Lanes::new(DB_VIEW_OPEN_LANES, DB_VIEW_OPEN_QUEUE),
            handle_ends: Lanes::new(DB_HANDLE_END_LANES, DB_HANDLE_END_QUEUE),
            subscriptions: Lanes::new(DB_SUBSCRIPTION_LANES, DB_SUBSCRIPTION_QUEUE),
            closed: AtomicBool::new(false),
        }
    }

    /// Most items that can sit in the vat's loop channel: every loop and
    /// control slot.
    pub(crate) const fn loop_channel_capacity() -> usize {
        VAT_LOOP_SLOTS + VAT_CONTROL_SLOTS
    }

    /// Most items that can sit in the vat's database channel: every
    /// autocommit, handle, view-open and transaction-ending lane.
    pub(crate) const fn db_channel_capacity() -> usize {
        DB_CALL_LANES
            + DB_HANDLE_LANES
            + DB_VIEW_OPEN_LANES
            + DB_HANDLE_END_LANES
            + DB_SUBSCRIPTION_LANES
    }

    /// Refuses every waiting and future admission: the vat is gone.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.loop_slots.close();
        self.control_slots.close();
        self.db.lanes.close();
        self.request_bytes.close();
        self.streams.close();
        self.wide_frames.close();
        self.handles.lanes.close();
        self.handle_bytes.close();
        self.view_opens.lanes.close();
        self.handle_ends.lanes.close();
        self.subscriptions.lanes.close();
        if let Ok(shares) = self.bindings.lock() {
            for share in shares.values() {
                share.close();
            }
        }
    }

    /// The share of `binding`, created on first use.
    fn share(&self, binding: Option<&str>) -> Arc<BindingShare> {
        let mut shares = match self.bindings.lock() {
            Ok(shares) => shares,
            Err(poisoned) => poisoned.into_inner(),
        };
        let share = shares
            .entry(binding.map(str::to_string))
            .or_insert_with(|| Arc::new(BindingShare::new()));
        let share = Arc::clone(share);
        drop(shares);
        if self.closed.load(Ordering::SeqCst) {
            share.close();
        }
        share
    }

    /// Waits for the slots `ingress` needs.
    ///
    /// The wait ends early when `fence` rises, and for database calls when
    /// their cancel flag rises or their deadline passes. A full waiting room
    /// answers at once. A call admitted after its deadline passed is refused
    /// too, so expired work never reaches the vat.
    ///
    /// # Arguments
    ///
    /// * `ingress` - What the call needs.
    /// * `fence` - The session's authority fence.
    ///
    /// # Returns
    ///
    /// The held slots, to move with the call.
    ///
    /// # Errors
    ///
    /// `unavailable` when the waiting room is full, the request bytes do not
    /// fit, or the vat has stopped,
    /// the fenced error when `fence` rises, `cancelled` when the caller
    /// cancels, and `deadline_exceeded` when the deadline passes first.
    pub(crate) async fn admit(
        &self,
        ingress: Ingress<'_>,
        fence: &AtomicBool,
    ) -> Result<Admission, PluginError> {
        if fence.load(Ordering::SeqCst) {
            return Err(crate::authority::fenced_error());
        }
        match ingress {
            Ingress::Loop => one_slot(&self.loop_slots, fence).await,
            Ingress::Control => one_slot(&self.control_slots, fence).await,
            Ingress::DbCall {
                binding,
                request_bytes,
                streamed,
                deadline_unix_ms,
                cancel,
            } => {
                let share = self.share(binding);
                let (Some(_waiting), Some(_shared)) = (share.lanes.enter(), self.db.enter()) else {
                    return Err(PluginError::unavailable(
                        "too many database calls are waiting; try again shortly",
                    ));
                };
                // Bytes are charged on entry, so calls that wait count
                // against the budget as well as calls that run.
                let mut permits = Vec::with_capacity(6);
                permits.push(try_bytes(
                    &share.bytes,
                    request_bytes,
                    binding_share(DB_REQUEST_BYTES),
                )?);
                permits.push(try_bytes(
                    &self.request_bytes,
                    request_bytes,
                    DB_REQUEST_BYTES,
                )?);
                let wide = streamed.then(|| WideFrameBudget {
                    binding: Arc::clone(&share.wide_frames),
                    vat: Arc::clone(&self.wide_frames),
                });
                let acquire = async move {
                    // A streamed call waits for its stream before it takes a
                    // lane, so it never holds a lane while streams are full.
                    if streamed {
                        permits.push(acquire(&share.streams, 1).await?);
                        permits.push(acquire(&self.streams, 1).await?);
                    }
                    permits.push(acquire(&share.lanes.lanes, 1).await?);
                    permits.push(acquire(&self.db.lanes, 1).await?);
                    Ok(permits)
                };
                let mut admission =
                    bounded_wait(acquire, fence, Some(cancel), deadline_unix_ms).await?;
                if streamed {
                    // The two stream permits follow the two byte permits.
                    admission.stream = admission._permits.drain(2..4).collect();
                }
                admission.wide = wide;
                Ok(admission)
            }
            Ingress::Handle {
                request_bytes,
                deadline_unix_ms,
            } => {
                let Some(_waiting) = self.handles.enter() else {
                    return Err(PluginError::unavailable(format!(
                        "too many unit-handle calls are waiting ({DB_HANDLE_QUEUE}); try again shortly"
                    )));
                };
                let bytes = try_bytes(&self.handle_bytes, request_bytes, DB_HANDLE_REQUEST_BYTES)?;
                let acquire =
                    async move { Ok(vec![bytes, acquire(&self.handles.lanes, 1).await?]) };
                bounded_wait(acquire, fence, None, deadline_unix_ms).await
            }
            Ingress::ViewOpen => {
                let Some(_waiting) = self.view_opens.enter() else {
                    return Err(PluginError::unavailable(format!(
                        "too many read-view opens are waiting ({DB_VIEW_OPEN_QUEUE}); try again shortly"
                    )));
                };
                let acquire = async { Ok(vec![acquire(&self.view_opens.lanes, 1).await?]) };
                bounded_wait(acquire, fence, None, 0).await
            }
            Ingress::HandleEnd => {
                let Some(_waiting) = self.handle_ends.enter() else {
                    return Err(PluginError::unavailable(format!(
                        "too many transaction endings are waiting ({DB_HANDLE_END_QUEUE}); the \
                         adapter rolls an unended transaction back when its lifetime passes"
                    )));
                };
                let acquire = async { Ok(vec![acquire(&self.handle_ends.lanes, 1).await?]) };
                bounded_wait(acquire, fence, None, 0).await
            }
            Ingress::Subscription => {
                let Some(_waiting) = self.subscriptions.enter() else {
                    return Err(PluginError::unavailable(format!(
                        "too many subscription calls are waiting ({DB_SUBSCRIPTION_QUEUE}); try again shortly"
                    )));
                };
                let acquire = async { Ok(vec![acquire(&self.subscriptions.lanes, 1).await?]) };
                bounded_wait(acquire, fence, None, 0).await
            }
        }
    }
}

/// Takes `bytes` permits (at least one) of `sem`, whose whole budget is
/// `budget`, now.
///
/// # Errors
///
/// `payload_too_large` when `bytes` exceeds the whole budget (it could never
/// fit; a real request is far smaller, bounded by the guest's
/// `maxRequestBytes`), `unavailable` when the bytes do not fit now (the call
/// is refused rather than left waiting uncharged) or once `sem` is closed.
fn try_bytes(
    sem: &Arc<Semaphore>,
    bytes: usize,
    budget: usize,
) -> Result<OwnedSemaphorePermit, PluginError> {
    if bytes > budget {
        return Err(PluginError::from_abi(
            Some("payload_too_large"),
            format!("a database request of about {bytes} bytes exceeds the plugin's {budget}-byte request budget"),
        ));
    }
    let n = u32::try_from(bytes.max(1)).unwrap_or(u32::MAX);
    Arc::clone(sem)
        .try_acquire_many_owned(n)
        .map_err(|err| match err {
            tokio::sync::TryAcquireError::Closed => vat_closed(),
            tokio::sync::TryAcquireError::NoPermits => PluginError::unavailable(
                "database calls waiting on this plugin already carry too many request bytes; try again shortly",
            ),
        })
}

/// Takes `n` permits of `sem`, or `unavailable` once it is closed.
async fn acquire(sem: &Arc<Semaphore>, n: usize) -> Result<OwnedSemaphorePermit, PluginError> {
    let n = u32::try_from(n).unwrap_or(u32::MAX);
    Arc::clone(sem)
        .acquire_many_owned(n)
        .await
        .map_err(|_| vat_closed())
}

/// The error a stopped vat answers.
fn vat_closed() -> PluginError {
    PluginError::unavailable("plugin vat thread closed")
}

/// Takes one slot of `sem`, ending early when `fence` rises.
async fn one_slot(sem: &Arc<Semaphore>, fence: &AtomicBool) -> Result<Admission, PluginError> {
    let acquire = async { Ok(vec![acquire(sem, 1).await?]) };
    bounded_wait(acquire, fence, None, 0).await
}

/// Runs `acquire` until it holds every permit, the fence or cancel flag
/// rises, or the deadline passes, then checks the deadline once more.
async fn bounded_wait<F>(
    acquire: F,
    fence: &AtomicBool,
    cancel: Option<&AtomicBool>,
    deadline_unix_ms: u64,
) -> Result<Admission, PluginError>
where
    F: std::future::Future<Output = Result<Vec<OwnedSemaphorePermit>, PluginError>>,
{
    let permits = tokio::select! {
        biased;
        () = wait_flag(fence) => Err(crate::authority::fenced_error()),
        () = async {
            match cancel {
                Some(flag) => wait_flag(flag).await,
                None => std::future::pending().await,
            }
        } => Err(cancelled()),
        () = deadline_passes(deadline_unix_ms) => Err(deadline_exceeded()),
        permits = acquire => permits,
    }?;
    // A deadline that ran out in the same turn the slots came free still
    // drops the call.
    if deadline_left(deadline_unix_ms).is_some_and(|left| left.is_zero()) {
        return Err(deadline_exceeded());
    }
    Ok(Admission {
        _permits: permits,
        stream: Vec::new(),
        wide: None,
    })
}

/// The error a cancelled call answers.
pub(crate) fn cancelled() -> PluginError {
    PluginError::from_abi(Some("cancelled"), "rpc cancelled")
}

/// The error a call whose deadline passed before it ran answers.
pub(crate) fn deadline_exceeded() -> PluginError {
    PluginError::from_abi(
        Some("deadline_exceeded"),
        "the request's deadline passed before it reached the database",
    )
}

/// Resolves once `flag` is raised.
async fn wait_flag(flag: &AtomicBool) {
    while !flag.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Time left until `deadline_unix_ms` (zero once it has passed), or `None`
/// for `0` (no deadline).
pub(crate) fn deadline_left(deadline_unix_ms: u64) -> Option<Duration> {
    if deadline_unix_ms == 0 {
        return None;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    Some(Duration::from_millis(deadline_unix_ms.saturating_sub(now)))
}

/// Resolves once `deadline_unix_ms` has passed, at once when it already
/// has, and never for `0` (no deadline).
pub(crate) async fn deadline_passes(deadline_unix_ms: u64) {
    match deadline_left(deadline_unix_ms) {
        None => std::future::pending().await,
        Some(left) if left.is_zero() => {}
        Some(left) => tokio::time::sleep(left).await,
    }
}

/// Estimated payload of a database request in bytes: its SQL text and
/// parameter values, plus a small allowance per statement and value.
///
/// An estimate for admission only; the guest still enforces the negotiated
/// `maxRequestBytes` on the encoded request.
pub(crate) fn request_bytes(request: &bookclerk_plugin_abi::AdapterExecuteRequest) -> usize {
    /// Allowance for a statement's or value's framing.
    const FRAMING: usize = 16;
    request
        .request
        .statements
        .iter()
        .map(|statement| {
            let values: usize = statement
                .parameters
                .iter()
                .map(|value| {
                    FRAMING.saturating_add(match value {
                        bookclerk_plugin_abi::DbValue::Text(text) => text.len(),
                        bookclerk_plugin_abi::DbValue::Bytes(bytes) => bytes.len(),
                        bookclerk_plugin_abi::DbValue::Null(_)
                        | bookclerk_plugin_abi::DbValue::Boolean(_)
                        | bookclerk_plugin_abi::DbValue::Int64(_)
                        | bookclerk_plugin_abi::DbValue::Float64(_) => 8,
                    })
                })
                .fold(0usize, usize::saturating_add);
            FRAMING
                .saturating_add(statement.sql.len())
                .saturating_add(values)
        })
        .fold(0usize, usize::saturating_add)
}

/// The signal that asks a vat to stop, apart from its work queue so a full
/// queue never delays it.
#[derive(Default)]
pub(crate) struct VatStop {
    /// Set once a stop was asked for.
    requested: AtomicBool,
    /// Wakes the vat's waiters.
    notify: Notify,
}

impl VatStop {
    /// Asks the vat to stop; repeated asks are one.
    pub(crate) fn request(&self) {
        self.requested.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    /// Whether a stop was asked for.
    pub(crate) fn is_requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }

    /// Resolves once a stop was asked for (at once when it already was).
    pub(crate) async fn requested(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_requested() {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
#[path = "vat_admission_tests.rs"]
mod tests;
