//! Lets background work give way to the people using Bookclerk.
//!
//! A page load is a handful of requests that each take a few milliseconds of
//! CPU. On a small server (a NAS, a one-core VPS) a background job that
//! embeds the library or refreshes Discover competes with them for that one
//! core, and the page waits. Nothing about the job is urgent, so it steps
//! aside:
//!
//! - The web server holds a [`Foreground::enter`] guard while it answers a
//!   request.
//! - A job nobody waits for runs inside [`background`]. Tasks it starts with
//!   [`crate::task::spawn`] stay in the background with it.
//! - Before each unit of work (one database statement, one batch of texts to
//!   embed) such a job calls [`give_way`], which waits until no request is
//!   being answered.
//!
//! The wait is bounded and paid back: work that waited then
//! runs for as long as it waited without waiting again, whether the host
//! became quiet or not. A server that is never quiet, or only for moments,
//! therefore slows its background work to about half speed and no
//! further, so a job can never starve.
//!
//! Computers with more than [`SMALL_HOST_CORES`] cores have room for both and
//! never wait.

use std::future::Future;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

/// Most CPU cores a host may have for its background work to give way.
///
/// The count is what the process may use, so a container's CPU quota counts
/// (rounded up to one core).
pub const SMALL_HOST_CORES: usize = 2;

/// How long no request may be running before the host counts as quiet. A page
/// sends its requests in waves; this keeps a job from starting in the gap
/// between two of them.
const SETTLE: Duration = Duration::from_millis(30);

tokio::task_local! {
    /// Whether the current task does work nobody waits for; unset outside
    /// both [`background`] and [`shared`], which counts as no.
    static BACKGROUND: bool;
}

/// Counts the requests being answered, and paces background work by it.
#[derive(Debug)]
pub struct Foreground {
    /// Requests being answered right now.
    active: AtomicUsize,
    /// Requests ever counted, so a wait sees one that came and went.
    arrived: AtomicU64,
    /// Notified each time `active` falls to zero.
    quiet: Notify,
    /// Until when background work runs without waiting, because it already
    /// waited its turn; `None` when it owes nothing.
    paid_until: Mutex<Option<Instant>>,
    /// False on a computer with room for both kinds of work.
    enabled: bool,
}

/// Marks one request as being answered until it is dropped.
#[derive(Debug)]
#[must_use = "the request counts as answered once the guard is dropped"]
pub struct ForegroundGuard<'a> {
    /// The counter this guard is counted in.
    owner: &'a Foreground,
}

impl Drop for ForegroundGuard<'_> {
    fn drop(&mut self) {
        if self.owner.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.owner.quiet.notify_waiters();
        }
    }
}

impl Foreground {
    /// A counter with no request running.
    ///
    /// # Arguments
    ///
    /// * `enabled` - Whether background work gives way at all.
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            active: AtomicUsize::new(0),
            arrived: AtomicU64::new(0),
            quiet: Notify::new(),
            paid_until: Mutex::new(None),
            enabled,
        }
    }

    /// Counts a request as being answered until the guard is dropped.
    pub fn enter(&self) -> ForegroundGuard<'_> {
        self.active.fetch_add(1, Ordering::AcqRel);
        self.arrived.fetch_add(1, Ordering::AcqRel);
        ForegroundGuard { owner: self }
    }

    /// Waits until no request is being answered, for `longest` at most.
    ///
    /// Returns at once when the host has room for both, is quiet already, or
    /// the last wait ended more recently than it was long.
    ///
    /// # Arguments
    ///
    /// * `longest` - The longest wait. The work may then run for as long as
    ///   it waited without waiting again.
    pub async fn wait_for_quiet(&self, longest: Duration) {
        if !self.enabled || self.active.load(Ordering::Acquire) == 0 {
            return;
        }
        let started = Instant::now();
        if self.paid().is_some_and(|until| started < until) {
            return;
        }
        // Paid back also when the host became quiet: requests that come in
        // bursts would otherwise cost every small unit most of a wait.
        let _ = tokio::time::timeout(longest, self.settled()).await;
        let ended = Instant::now();
        let until = ended + ended.duration_since(started);
        // Another job's longer wait may have paid for more already.
        let mut paid = self.paid();
        *paid = Some(paid.map_or(until, |earlier| earlier.max(until)));
    }

    /// Resolves once no request has been running for [`SETTLE`].
    async fn settled(&self) {
        loop {
            // Registered before the count is read, so a guard dropped in
            // between still wakes this wait.
            let quiet = self.quiet.notified();
            // Read before the count, so a request that is running when the
            // sleep starts is either seen in the count or arrives after this.
            let arrived = self.arrived.load(Ordering::Acquire);
            if self.active.load(Ordering::Acquire) > 0 {
                quiet.await;
                continue;
            }
            tokio::time::sleep(SETTLE).await;
            if self.active.load(Ordering::Acquire) == 0
                && self.arrived.load(Ordering::Acquire) == arrived
            {
                return;
            }
        }
    }

    /// The end of the paid-for time; a poisoned lock still yields it.
    fn paid(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.paid_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// True when this process may use at most [`SMALL_HOST_CORES`] cores.
///
/// Read once: a host's CPU quota does not change while it runs.
#[must_use]
pub fn is_small_host() -> bool {
    static SMALL: LazyLock<bool> = LazyLock::new(|| {
        std::thread::available_parallelism().is_ok_and(|cores| cores.get() <= SMALL_HOST_CORES)
    });
    *SMALL
}

/// This process's counter.
static HOST: LazyLock<Foreground> = LazyLock::new(|| Foreground::new(is_small_host()));

/// Counts a request on this process as being answered until the guard is
/// dropped.
pub fn enter() -> ForegroundGuard<'static> {
    HOST.enter()
}

/// Runs `work` as background work, which gives way to requests.
///
/// # Arguments
///
/// * `work` - Work nobody is waiting for.
///
/// # Returns
///
/// What `work` returns.
pub async fn background<F: Future>(work: F) -> F::Output {
    BACKGROUND.scope(true, work).await
}

/// Runs `work` as work that requests may be waiting for, although a
/// background job started it: it holds a lock they need, or fills a cache
/// they read. It never gives way, or the job would wait for the very requests
/// that wait for it.
///
/// # Arguments
///
/// * `work` - Work whose result is shared with requests.
///
/// # Returns
///
/// What `work` returns.
pub async fn shared<F: Future>(work: F) -> F::Output {
    BACKGROUND.scope(false, work).await
}

/// True inside [`background`] and not inside [`shared`], and in tasks started from there with
/// [`crate::task::spawn`].
#[must_use]
pub fn is_background() -> bool {
    BACKGROUND
        .try_with(|background| *background)
        .unwrap_or(false)
}

/// Runs `poll` as part of background work.
pub(crate) fn in_background<R>(poll: impl FnOnce() -> R) -> R {
    BACKGROUND.sync_scope(true, poll)
}

/// Before one unit of background work, waits until this process answers no
/// request, for `longest` at most (see [`Foreground::wait_for_quiet`]). Work
/// outside [`background`] never waits.
///
/// # Arguments
///
/// * `longest` - The longest wait. About what the unit itself takes: the
///   work runs that long before it waits again.
pub async fn give_way(longest: Duration) {
    if is_background() {
        HOST.wait_for_quiet(longest).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wait's bound in these tests.
    const TURN: Duration = Duration::from_millis(500);

    #[tokio::test(start_paused = true)]
    async fn a_quiet_host_does_not_wait() {
        let host = Foreground::new(true);
        let started = Instant::now();
        host.wait_for_quiet(TURN).await;
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn work_waits_until_the_last_request_is_answered() {
        let host = Foreground::new(true);
        let first = host.enter();
        let second = host.enter();
        let started = Instant::now();
        tokio::join!(host.wait_for_quiet(TURN), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(first);
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(second);
        });
        assert_eq!(started.elapsed(), Duration::from_millis(100) + SETTLE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_host_slows_work_to_half_speed_and_no_further() {
        let host = Foreground::new(true);
        let _busy = host.enter();
        let started = Instant::now();
        let unit = Duration::from_millis(100);
        for _ in 0..20 {
            host.wait_for_quiet(TURN).await;
            tokio::time::sleep(unit).await;
        }
        // Two seconds of work in turns of half a second.
        assert_eq!(started.elapsed(), Duration::from_secs(4));
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_in_the_settling_time_starts_it_again() {
        let host = Foreground::new(true);
        let first = host.enter();
        let started = Instant::now();
        tokio::join!(host.wait_for_quiet(TURN), async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            drop(first);
            tokio::time::sleep(Duration::from_millis(10)).await;
            let short = host.enter();
            tokio::time::sleep(Duration::from_millis(19)).await;
            drop(short);
        });
        assert_eq!(started.elapsed(), Duration::from_millis(10) + SETTLE * 2);
    }

    /// A short wait of one job does not take back what a longer wait of
    /// another has paid for.
    #[tokio::test(start_paused = true)]
    async fn overlapping_waits_keep_the_longer_allowance() {
        let host = Foreground::new(true);
        let busy = host.enter();
        tokio::join!(
            host.wait_for_quiet(TURN),
            async {
                tokio::time::sleep(TURN - Duration::from_millis(10)).await;
                host.wait_for_quiet(TURN).await;
            },
            async {
                tokio::time::sleep(TURN + Duration::from_millis(10)).await;
                drop(busy);
            }
        );
        let _busy = host.enter();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let started = Instant::now();
        host.wait_for_quiet(TURN).await;
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    /// Quiet moments between bursts end each wait early; the work still gets
    /// half of the time.
    #[tokio::test(start_paused = true)]
    async fn bursts_of_requests_slow_work_to_half_speed_and_no_further() {
        let host = Foreground::new(true);
        let unit = Duration::from_millis(1);
        let started = Instant::now();
        let work = async {
            for _ in 0..1_000 {
                host.wait_for_quiet(TURN).await;
                tokio::time::sleep(unit).await;
            }
        };
        let bursts = async {
            loop {
                let request = host.enter();
                tokio::time::sleep(Duration::from_millis(90)).await;
                drop(request);
                tokio::time::sleep(SETTLE + unit).await;
            }
        };
        tokio::select! {
            () = work => {}
            () = bursts => {}
        }
        let took = started.elapsed();
        // One second of work, as much waiting, and the last wait's length.
        assert!(took <= Duration::from_millis(2_000) + TURN, "{took:?}");
        assert!(took > Duration::from_millis(1_000), "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_host_with_room_for_both_never_waits() {
        let host = Foreground::new(false);
        let _busy = host.enter();
        let started = Instant::now();
        host.wait_for_quiet(TURN).await;
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test]
    async fn tasks_of_background_work_stay_in_the_background() {
        assert!(!is_background());
        background(async {
            assert!(is_background());
            let child = crate::task::spawn(async { is_background() });
            assert!(child.await.unwrap());
            let detached = crate::task::spawn_detached(async { is_background() });
            assert!(!detached.await.unwrap(), "a service is its own work");
        })
        .await;
    }

    #[tokio::test]
    async fn shared_work_of_a_background_job_does_not_give_way() {
        assert!(!is_background());
        background(async {
            assert!(is_background());
            shared(async {
                assert!(!is_background());
                let inner = crate::task::spawn(async { is_background() });
                assert!(!inner.await.unwrap());
            })
            .await;
            let inner = crate::task::spawn(async { is_background() });
            assert!(inner.await.unwrap());
        })
        .await;
    }
}
