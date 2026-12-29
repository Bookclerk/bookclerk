//! The start-on-call, stop-when-idle core shared by every on-demand proxy.
//!
//! An [`Activation`] owns at most one running guest of some kind `G` (an
//! integration, a storefront). A call takes a [`Busy`] guard and the running
//! guest from [`Activation::awake`], which starts a guest through its
//! [`GuestStarter`] when none is running. A sweep task stops the guest once
//! no call has been in flight for the idle timeout. The proxies in
//! [`crate::on_demand`] and [`crate::on_demand_source`] wrap one each and
//! forward their trait methods through it.
//!
//! A proxy can also keep one guest awake between calls with
//! [`Activation::hold_awake`], when the guest holds state that would be lost
//! if it stopped (a storage guest's live file-system watch; see decision 13
//! of `docs/adr/event-delivery-model.md`). The hold is a [`Busy`] guard tied
//! to that guest: [`Activation::release_hold`] drops it, and so does the
//! sweep once that guest has exited or been replaced.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use tracing::Instrument as _;

use async_trait::async_trait;
use bookclerk_plugin_abi::{WebhookRequest, WebhookResponse};

/// A running guest the activation forwards to, with the process facts it
/// needs.
#[async_trait]
pub(crate) trait Guest: Send + Sync {
    /// True while the guest process is still running.
    fn guest_running(&self) -> bool;

    /// Native guest pid, when there is one.
    fn guest_pid(&self) -> Option<u32>;

    /// Asks the guest to wind down before its last reference is dropped.
    ///
    /// The default does nothing: dropping the session stops the process.
    ///
    /// # Errors
    ///
    /// Returns the guest's stop failure as text; the guest is dropped anyway.
    async fn stop_guest(&self) -> std::result::Result<(), String> {
        Ok(())
    }

    /// Has the guest's `webhookHandler` answer one verified request.
    ///
    /// The default refuses, for guests without a session (test doubles).
    ///
    /// # Errors
    ///
    /// Returns the guest's failure, or `unsupported` when it answers no
    /// webhooks.
    async fn respond_webhook(&self, _request: WebhookRequest) -> crate::Result<WebhookResponse> {
        Err(crate::PluginError::message(
            "this guest answers no webhook requests",
        ))
    }
}

/// Starts a fresh guest of kind `G` for one deployment instance.
#[async_trait]
pub(crate) trait GuestStarter<G: ?Sized>: Send + Sync {
    /// Spawns a guest and returns it once it is ready for calls.
    ///
    /// # Errors
    ///
    /// Returns the spawn, `open` or health failure as text.
    async fn start_guest(&self) -> std::result::Result<Arc<G>, String>;
}

/// What the deployment reconciler reads from, and does to, any on-demand
/// proxy.
#[async_trait]
pub trait OnDemandStatus: Send + Sync {
    /// True once the deployment stopped the proxy; it does not wake again
    /// unless a rollback revives it.
    fn is_retired(&self) -> bool;

    /// Stops the proxy for good: a running guest stops and later calls
    /// fail, including calls through a registry snapshot a job still holds.
    async fn retire(&self);

    /// True while a guest is running. False while a wake or a sleep holds
    /// the guest slot.
    fn is_awake(&self) -> bool;

    /// Native pid of the running guest, if awake.
    fn guest_pid(&self) -> Option<u32>;

    /// Guests started on demand since the proxy was created.
    fn wakes(&self) -> u64;

    /// Idle time after which the guest is stopped.
    fn idle_timeout(&self) -> Duration;

    /// Has the guest's `webhookHandler` answer one verified request,
    /// starting the guest when it sleeps.
    ///
    /// # Errors
    ///
    /// Returns an error when the proxy is retired, the guest cannot start,
    /// or its handler is missing or fails.
    async fn respond_webhook(&self, request: WebhookRequest) -> crate::Result<WebhookResponse>;
}

/// Why [`Activation::awake`] returned no guest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WakeError {
    /// The deployment stopped the proxy.
    Retired,
    /// The starter failed; carries its detail.
    Start(String),
}

/// Calls in flight and when the last one finished.
struct Activity {
    /// Calls that hold a [`Busy`] guard right now.
    in_flight: usize,
    /// When the guest last started or a call last finished.
    last_used: Instant,
}

/// Marks one call in flight until dropped, then records the finish time.
///
/// The guard owns its share of the activity record, so it can outlive the
/// call that took it: a storage read keeps the guest awake until its byte
/// stream is dropped.
pub(crate) struct Busy {
    /// Activity record this guard counts in.
    activity: Arc<std::sync::Mutex<Activity>>,
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut activity = lock_activity(&self.activity);
        activity.in_flight = activity.in_flight.saturating_sub(1);
        activity.last_used = Instant::now();
    }
}

/// Locks an activity record.
///
/// A poisoned lock still yields the record: it holds a counter and a
/// timestamp that no panic can leave half-written.
fn lock_activity(activity: &std::sync::Mutex<Activity>) -> std::sync::MutexGuard<'_, Activity> {
    activity
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// At most one running guest, started on a call and stopped when idle.
pub(crate) struct Activation<G: ?Sized> {
    /// Deployment instance id, for logs.
    instance: String,
    /// Starts a fresh guest on wake. Shared with the start task, which runs
    /// on after the call that woke the guest gives up.
    starter: Arc<dyn GuestStarter<G>>,
    /// Idle time after which the guest is stopped.
    idle_timeout: Duration,
    /// The running guest, or `None` while asleep. Held across a wake so
    /// concurrent callers share one spawn; the start task owns the lock
    /// until the guest is ready.
    guest: Arc<tokio::sync::Mutex<Option<Arc<G>>>>,
    /// In-flight calls and last use; the sweep reads it.
    activity: Arc<std::sync::Mutex<Activity>>,
    /// Set by [`Activation::retire`]; a retired activation does not wake
    /// until [`Activation::revive`] clears it. Shared with the start task.
    retired: Arc<AtomicBool>,
    /// Guests started on demand, for logs and tests. Shared with the start
    /// task.
    wakes: Arc<AtomicU64>,
    /// The guest [`Self::hold_awake`] keeps up and the guard that does it.
    hold: std::sync::Mutex<Option<Hold<G>>>,
}

/// A [`Busy`] guard kept on behalf of one guest between calls.
struct Hold<G: ?Sized> {
    /// The guest the hold is for; the hold lapses once it is gone.
    guest: Weak<G>,
    /// Counts as a call in flight while held.
    _busy: Busy,
}

/// Locks the hold slot; a poisoned lock still yields it, since it holds
/// only an optional guard.
fn lock_hold<G: ?Sized>(
    hold: &std::sync::Mutex<Option<Hold<G>>>,
) -> std::sync::MutexGuard<'_, Option<Hold<G>>> {
    hold.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl<G: ?Sized + Guest + 'static> Activation<G> {
    /// An activation that starts out with `guest` running and sweeps itself
    /// for idleness until it is dropped.
    ///
    /// # Arguments
    ///
    /// * `guest` - the guest the deployment already started.
    /// * `instance` - deployment instance id, for logs.
    /// * `starter` - spawns a replacement guest on each wake.
    /// * `idle_timeout` - idle time before the guest is stopped.
    pub(crate) fn start(
        guest: Arc<G>,
        instance: &str,
        starter: Box<dyn GuestStarter<G>>,
        idle_timeout: Duration,
    ) -> Arc<Self> {
        Self::with_guest(Some(guest), instance, starter, idle_timeout)
    }

    /// An activation that starts out asleep: nothing runs until the first
    /// call. It sweeps itself for idleness like one from [`Self::start`].
    ///
    /// # Arguments
    ///
    /// * `instance` - deployment instance id, for logs.
    /// * `starter` - spawns the guest on each wake.
    /// * `idle_timeout` - idle time before the guest is stopped.
    pub(crate) fn asleep(
        instance: &str,
        starter: Box<dyn GuestStarter<G>>,
        idle_timeout: Duration,
    ) -> Arc<Self> {
        Self::with_guest(None, instance, starter, idle_timeout)
    }

    /// Builds the activation around `guest`, or around none, and begins the
    /// idle sweep.
    fn with_guest(
        guest: Option<Arc<G>>,
        instance: &str,
        starter: Box<dyn GuestStarter<G>>,
        idle_timeout: Duration,
    ) -> Arc<Self> {
        let activation = Arc::new(Self {
            instance: instance.to_string(),
            starter: Arc::from(starter),
            idle_timeout,
            guest: Arc::new(tokio::sync::Mutex::new(guest)),
            activity: Arc::new(std::sync::Mutex::new(Activity {
                in_flight: 0,
                last_used: Instant::now(),
            })),
            retired: Arc::new(AtomicBool::new(false)),
            wakes: Arc::new(AtomicU64::new(0)),
            hold: std::sync::Mutex::new(None),
        });
        spawn_idle_sweep(Arc::downgrade(&activation), idle_timeout);
        activation
    }

    /// Idle time after which the guest is stopped.
    pub(crate) fn idle_timeout(&self) -> Duration {
        self.idle_timeout
    }

    /// True once [`Self::retire`] ran.
    pub(crate) fn is_retired(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
    }

    /// True while a guest is running and no wake or sleep holds the slot.
    pub(crate) fn is_awake(&self) -> bool {
        self.guest
            .try_lock()
            .is_ok_and(|guest| guest.as_ref().is_some_and(|guest| guest.guest_running()))
    }

    /// Native pid of the running guest, if awake.
    pub(crate) fn guest_pid(&self) -> Option<u32> {
        self.guest
            .try_lock()
            .ok()
            .and_then(|guest| guest.as_ref().and_then(|guest| guest.guest_pid()))
    }

    /// Guests started on demand since the activation was created.
    pub(crate) fn wakes(&self) -> u64 {
        self.wakes.load(Ordering::SeqCst)
    }

    /// The running guest, without waking a sleeping one.
    pub(crate) async fn running(&self) -> Option<Arc<G>> {
        self.guest
            .lock()
            .await
            .as_ref()
            .filter(|guest| guest.guest_running())
            .cloned()
    }

    /// Marks a call in flight, then returns the running guest, starting one
    /// when asleep or when the last guest exited.
    ///
    /// The start runs on a task of its own that holds the guest slot until
    /// the guest is ready. A call that gives up while it waits (its request
    /// timed out) only stops waiting: the start carries on, and the next
    /// call finds the guest running instead of starting it again. Dropping
    /// the start with its caller used to tear a guest down just as it became
    /// ready, so a slow start under load was repeated by every later call.
    /// The start also waits its turn among the node's other cold starts
    /// ([`cold_start_permit`]).
    ///
    /// # Errors
    ///
    /// [`WakeError::Retired`] after [`Self::retire`]; [`WakeError::Start`]
    /// when the starter fails or its task ends without an answer.
    pub(crate) async fn awake(&self) -> std::result::Result<(Arc<G>, Busy), WakeError> {
        // Counted before taking the slot so a sweep that wins the slot
        // first sees the call and leaves the guest running.
        let busy = self.busy();
        if self.is_retired() {
            return Err(WakeError::Retired);
        }
        let mut slot = Arc::clone(&self.guest).lock_owned().await;
        // `retire` may have run while this call waited for the slot; a
        // retired activation must not start a guest.
        if self.is_retired() {
            return Err(WakeError::Retired);
        }
        if let Some(guest) = slot.as_ref() {
            if guest.guest_running() {
                return Ok((Arc::clone(guest), busy));
            }
        }
        let starter = Arc::clone(&self.starter);
        let retired = Arc::clone(&self.retired);
        let wakes = Arc::clone(&self.wakes);
        let instance = self.instance.clone();
        // Keeps the new guest from looking idle while it starts, whether or
        // not this call is still waiting.
        let starting = self.busy();
        let start = bookclerk_config::task::spawn(async move {
            let _starting = starting;
            if let Some(exited) = slot.take() {
                let _ = exited.stop_guest().await;
            }
            let _turn = cold_start_permit().await;
            // A retirement that landed while this start waited its turn
            // wins: start nothing.
            if retired.load(Ordering::SeqCst) {
                return Err(WakeError::Retired);
            }
            let started = Instant::now();
            let guest = starter.start_guest().await.map_err(WakeError::Start)?;
            // A retirement that landed while the guest started wins: stop the
            // new guest rather than hand it work.
            if retired.load(Ordering::SeqCst) {
                let _ = guest.stop_guest().await;
                return Err(WakeError::Retired);
            }
            wakes.fetch_add(1, Ordering::SeqCst);
            tracing::debug!(
                plugin_instance_id = %instance,
                elapsed_ms = started.elapsed().as_millis(),
                "plugin started on demand"
            );
            *slot = Some(Arc::clone(&guest));
            Ok(guest)
        });
        let guest = start
            .await
            .map_err(|err| WakeError::Start(format!("plugin start task ended: {err}")))??;
        Ok((guest, busy))
    }

    /// Wakes the guest to answer one verified webhook request.
    ///
    /// # Errors
    ///
    /// Returns the wake failure or the guest's.
    pub(crate) async fn respond_webhook(
        &self,
        request: WebhookRequest,
    ) -> crate::Result<WebhookResponse> {
        let (guest, _busy) = self.awake().await.map_err(|err| {
            crate::PluginError::message(match err {
                WakeError::Retired => format!("plugin instance `{}` was stopped", self.instance),
                WakeError::Start(detail) => format!(
                    "plugin instance `{}` did not start on demand: {detail}",
                    self.instance
                ),
            })
        })?;
        guest.respond_webhook(request).await
    }

    /// Marks one call in flight until the returned guard drops.
    fn busy(&self) -> Busy {
        lock_activity(&self.activity).in_flight += 1;
        Busy {
            activity: Arc::clone(&self.activity),
        }
    }

    /// Keeps `guest` awake between calls until [`Self::release_hold`], or
    /// until it exits or another guest replaces it.
    ///
    /// Holding the same guest again changes nothing; holding a new one
    /// replaces the old hold.
    pub(crate) fn hold_awake(&self, guest: &Arc<G>) {
        let mut hold = lock_hold(&self.hold);
        if hold
            .as_ref()
            .is_some_and(|held| std::ptr::addr_eq(held.guest.as_ptr(), Arc::as_ptr(guest)))
        {
            return;
        }
        let first = hold.is_none();
        *hold = Some(Hold {
            guest: Arc::downgrade(guest),
            _busy: self.busy(),
        });
        if first {
            tracing::debug!(plugin_instance_id = %self.instance, "plugin held awake");
        }
    }

    /// Drops the hold [`Self::hold_awake`] took, if any; the guest then
    /// sleeps after the idle timeout like any other.
    pub(crate) fn release_hold(&self) {
        if lock_hold(&self.hold).take().is_some() {
            tracing::debug!(plugin_instance_id = %self.instance, "plugin hold released");
        }
    }

    /// Drops a hold whose guest has exited or been dropped.
    fn drop_stale_hold(&self) {
        let mut hold = lock_hold(&self.hold);
        let stale = hold.as_ref().is_some_and(|held| {
            held.guest
                .upgrade()
                .is_none_or(|guest| !guest.guest_running())
        });
        if stale {
            *hold = None;
            tracing::debug!(
                plugin_instance_id = %self.instance,
                "plugin hold released: the guest exited"
            );
        }
    }

    /// Stops the guest when no call is in flight and the last one finished
    /// at least the idle timeout ago.
    ///
    /// A wake or call holding the slot makes this a no-op; the next sweep
    /// tries again.
    ///
    /// # Returns
    ///
    /// True when a running guest was stopped.
    pub(crate) async fn sleep_if_idle(&self) -> bool {
        let Ok(mut slot) = self.guest.try_lock() else {
            return false;
        };
        {
            let activity = lock_activity(&self.activity);
            if activity.in_flight > 0 || activity.last_used.elapsed() < self.idle_timeout {
                return false;
            }
        }
        let Some(guest) = slot.take() else {
            return false;
        };
        // The slot stays locked until the old guest has stopped, so a wake
        // cannot start a second guest beside one that is still shutting down.
        if let Err(err) = guest.stop_guest().await {
            tracing::warn!(
                plugin_instance_id = %self.instance,
                error = %err,
                "idle plugin stop failed"
            );
        }
        drop(guest);
        drop(slot);
        tracing::debug!(plugin_instance_id = %self.instance, "idle plugin stopped");
        true
    }

    /// Stops the guest for good; later calls fail with
    /// [`WakeError::Retired`].
    ///
    /// # Errors
    ///
    /// Returns the running guest's stop failure as text.
    pub(crate) async fn retire(&self) -> std::result::Result<(), String> {
        self.retired.store(true, Ordering::SeqCst);
        self.release_hold();
        // Held until the guest has stopped, like the idle sweep.
        let mut slot = self.guest.lock().await;
        match slot.take() {
            Some(guest) => guest.stop_guest().await,
            None => Ok(()),
        }
    }

    /// Lets a retired activation wake again; the next call starts a fresh
    /// guest.
    ///
    /// A deployment whose replacement failed to start registers the previous
    /// proxy again and revives it through this.
    pub(crate) fn revive(&self) {
        self.retired.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
impl<G: ?Sized> Activation<G> {
    /// Calls holding a [`Busy`] guard right now.
    pub(crate) fn in_flight(&self) -> usize {
        lock_activity(&self.activity).in_flight
    }

    /// The guest slot, so a test can hold it the way a wake or `retire`
    /// does.
    pub(crate) fn slot(&self) -> &tokio::sync::Mutex<Option<Arc<G>>> {
        self.guest.as_ref()
    }

    /// Marks the activation retired without taking the slot, as `retire`
    /// does before it waits for the slot.
    pub(crate) fn mark_retired(&self) {
        self.retired.store(true, Ordering::SeqCst);
    }
}

/// The longest a start waits for its turn among other cold starts before it
/// goes ahead anyway. A start can, in principle, need another sleeping
/// plugin while it holds its turn; this bounds that wait instead of letting
/// the two block each other.
const COLD_START_TURN_WAIT: Duration = Duration::from_secs(10);

/// Cold starts the node runs at once: one per CPU the process may use (its
/// cgroup quota included, so a quarter-CPU container runs one), at most 4.
///
/// Starting five plugins together on a quarter of a CPU made each take about
/// six seconds, where one alone takes about one; one at a time, the first
/// caller's plugin is ready in about a second and the rest follow.
fn cold_start_slots() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .clamp(1, 4)
}

/// Waits for a turn to cold-start a guest, first come first served.
///
/// # Returns
///
/// The turn, held until the guest has started; `None` when no turn came
/// within [`COLD_START_TURN_WAIT`] and the start goes ahead without one.
async fn cold_start_permit() -> Option<tokio::sync::SemaphorePermit<'static>> {
    static SLOTS: std::sync::LazyLock<tokio::sync::Semaphore> =
        std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(cold_start_slots()));
    match tokio::time::timeout(COLD_START_TURN_WAIT, SLOTS.acquire()).await {
        Ok(Ok(permit)) => Some(permit),
        Ok(Err(_)) | Err(_) => None,
    }
}

/// Checks `activation` for idleness a few times per timeout until it is
/// dropped.
///
/// A retired activation is skipped rather than abandoned, so one revived by
/// a rollback goes back to sleep when idle.
fn spawn_idle_sweep<G: ?Sized + Guest + 'static>(
    activation: Weak<Activation<G>>,
    idle_timeout: Duration,
) {
    let period = (idle_timeout / 4).clamp(Duration::from_millis(10), Duration::from_secs(15));
    bookclerk_config::task::spawn_service("plugin.idle_sweep", async move {
        let mut tick = tokio::time::interval(period);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some(activation) = activation.upgrade() else {
                return;
            };
            if activation.is_retired() {
                continue;
            }
            activation.drop_stale_hold();
            activation
                .sleep_if_idle()
                .instrument(bookclerk_config::task::pass_span("plugin.idle_sweep"))
                .await;
        }
    });
}
