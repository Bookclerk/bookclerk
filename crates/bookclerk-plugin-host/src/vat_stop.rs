//! Orderly stop of every plugin vat before the host process exits.
//!
//! A vat thread tears its guest down when it ends: it asks the processes to
//! stop (SIGTERM to their process groups on Unix), gives them a moment, then
//! kills what is left (see `reap_siblings` in `rpc_session`). Threads do not
//! outlive the process, though: a host that returns from `main` while vats
//! are still running skips that teardown, so the database guest never gets
//! to checkpoint its WAL, and on macOS (no session cgroup) the
//! `bookclerk-workerd` fronts are left running (issue #1655).
//!
//! [`stop_all_vats`] closes that gap. Each vat registers here for the life
//! of its thread. The host calls [`stop_all_vats`] on its way out: plugin
//! vats stop first, the library database vats last, so plugins that write
//! on their way down still reach the database.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Which wave of [`stop_all_vats`] stops a vat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopWave {
    /// Storefront, storage, integration and other plugin vats: stopped first,
    /// and their in-flight calls are cancelled.
    Plugins,
    /// Database adapter vats: stopped once the plugins are gone, letting a
    /// statement already in flight finish.
    Database,
}

/// Asks one vat to end (queues its shutdown work item).
pub(crate) type RequestStop = Arc<dyn Fn() + Send + Sync>;

/// One running vat.
struct Entry {
    /// Identifies the registration that removes this entry.
    token: u64,
    /// Wave that stops this vat.
    wave: StopWave,
    /// The session's cancel flag, raised for [`StopWave::Plugins`] vats so a
    /// long call ends now rather than when it finishes.
    cancel: Arc<AtomicBool>,
    /// Queues the vat's shutdown.
    request_stop: RequestStop,
}

/// A table of running vats.
struct Registry {
    /// Vats whose threads are still running.
    entries: Mutex<Vec<Entry>>,
    /// Source of registration tokens.
    next_token: AtomicU64,
    /// Set once [`stop_all_vats`] begins: a vat that registers afterwards
    /// (a reconciler respawning a guest mid-stop) is asked to stop at once,
    /// and no new launch starts.
    stopping: AtomicBool,
    /// Launches between process creation and registration. The stop waits
    /// for them too: such a vat registers after the waves have looked.
    launching: AtomicUsize,
}

impl Registry {
    /// An empty table.
    const fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            next_token: AtomicU64::new(1),
            stopping: AtomicBool::new(false),
            launching: AtomicUsize::new(0),
        }
    }

    /// Counts a launch until the returned guard drops.
    ///
    /// # Returns
    ///
    /// `None` once the stop has begun: nothing new may start then.
    fn begin_launch(&'static self) -> Option<LaunchGuard> {
        self.launching.fetch_add(1, Ordering::SeqCst);
        // Checked after counting, so a stop that began in between either
        // refuses this launch here or waits for it.
        if self.stopping.load(Ordering::SeqCst) {
            self.launching.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(LaunchGuard { registry: self })
    }

    /// Locks the table, recovering it if a holder panicked.
    fn running(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Vats of `wave` still running.
    fn remaining(&self, wave: StopWave) -> usize {
        self.running()
            .iter()
            .filter(|entry| entry.wave == wave)
            .count()
    }
}

/// The process's vats.
static VATS: Registry = Registry::new();

/// A plugin launch the stop waits for; hold it from before the guest
/// processes start until the vat has registered (or the launch failed).
pub(crate) struct LaunchGuard {
    /// Table that counts the launch.
    registry: &'static Registry,
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        self.registry.launching.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Starts counting a plugin launch, so a stop that begins before its vat
/// registers still waits for that vat.
///
/// # Returns
///
/// `None` once [`stop_all_vats`] has begun: the host is on its way out and
/// starts no new guest.
pub(crate) fn begin_launch() -> Option<LaunchGuard> {
    VATS.begin_launch()
}

/// The database wave's share of the stop: time for its in-flight calls to
/// answer ([`crate::rpc_session::DB_CALL_DRAIN`]), then for the guest to
/// roll back, checkpoint and exit ([`crate::rpc_session::SIBLING_STOP_GRACE`]),
/// with a second to spare.
const DATABASE_SHARE: Duration = Duration::from_secs(
    crate::rpc_session::DB_CALL_DRAIN.as_secs()
        + crate::rpc_session::SIBLING_STOP_GRACE.as_secs()
        + 1,
);

/// How often [`stop_all_vats`] checks whether a wave has finished.
const POLL: Duration = Duration::from_millis(25);

/// A vat's place in the running table; dropping it removes the vat.
///
/// The vat thread holds it until its teardown (process reap and host
/// cleanup) has finished, so [`stop_all_vats`] waits for exactly that.
pub(crate) struct VatRegistration {
    /// Table the entry lives in.
    registry: &'static Registry,
    /// Token of the entry this registration owns.
    token: u64,
}

impl Drop for VatRegistration {
    fn drop(&mut self) {
        self.registry
            .running()
            .retain(|entry| entry.token != self.token);
    }
}

/// Records a running vat until the returned registration is dropped.
///
/// # Arguments
///
/// * `wave` - Which wave of [`stop_all_vats`] stops it.
/// * `cancel` - The session's cancel flag.
/// * `request_stop` - Queues the vat's shutdown.
pub(crate) fn register(
    wave: StopWave,
    cancel: Arc<AtomicBool>,
    request_stop: RequestStop,
) -> VatRegistration {
    register_in(&VATS, wave, cancel, request_stop)
}

/// [`register`] into `registry`.
fn register_in(
    registry: &'static Registry,
    wave: StopWave,
    cancel: Arc<AtomicBool>,
    request_stop: RequestStop,
) -> VatRegistration {
    let token = registry.next_token.fetch_add(1, Ordering::Relaxed);
    registry.running().push(Entry {
        token,
        wave,
        cancel: Arc::clone(&cancel),
        request_stop: Arc::clone(&request_stop),
    });
    // Checked after the push, so a stop that began in between still sees
    // this entry in its wave or stops it here.
    if registry.stopping.load(Ordering::SeqCst) {
        if wave == StopWave::Plugins {
            cancel.store(true, Ordering::SeqCst);
        }
        request_stop();
    }
    VatRegistration { registry, token }
}

/// Stops every running plugin vat and waits for their teardown, plugins
/// first and database adapters last.
///
/// Call it once on the way out of a host process, after the work that uses
/// plugins has stopped. Each vat asks its guest processes to stop, waits
/// briefly for them, then kills what is left, so a database guest can
/// checkpoint and no `bookclerk-workerd` front outlives the host.
///
/// # Arguments
///
/// * `grace` - Longest the whole stop may take. The database wave keeps
///   [`DATABASE_SHARE`] of it (at most half, at least a third), and the
///   plugin wave gets the rest. Vats still running then are left to process
///   exit.
///
/// # Returns
///
/// How many vats were still running when `grace` ran out (`0` when every vat
/// finished its teardown).
pub async fn stop_all_vats(grace: Duration) -> usize {
    stop_vats_in(&VATS, grace).await
}

/// [`stop_all_vats`] over `registry`.
async fn stop_vats_in(registry: &Registry, grace: Duration) -> usize {
    registry.stopping.store(true, Ordering::SeqCst);
    let started = tokio::time::Instant::now();
    // Plugins slow to stop never leave the database wave without time to
    // drain, checkpoint and exit.
    let plugins_by = started + grace.saturating_sub(database_share(grace));
    let all_by = started + grace;
    for wave in [StopWave::Plugins, StopWave::Database] {
        let deadline = match wave {
            StopWave::Plugins => plugins_by,
            StopWave::Database => all_by,
        };
        let targets: Vec<(Arc<AtomicBool>, RequestStop)> = registry
            .running()
            .iter()
            .filter(|entry| entry.wave == wave)
            .map(|entry| (Arc::clone(&entry.cancel), Arc::clone(&entry.request_stop)))
            .collect();
        for (cancel, request_stop) in targets {
            if wave == StopWave::Plugins {
                cancel.store(true, Ordering::SeqCst);
            }
            request_stop();
        }
        while registry.remaining(wave) > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(POLL).await;
        }
    }
    // A launch that was under way when the waves looked registers late and
    // is asked to stop then; wait for it as well.
    while (registry.launching.load(Ordering::SeqCst) > 0 || !registry.running().is_empty())
        && tokio::time::Instant::now() < all_by
    {
        tokio::time::sleep(POLL).await;
    }
    let left = registry.running().len();
    if left > 0 {
        tracing::warn!(
            left,
            "plugin vats still running when the stop grace ran out"
        );
    }
    left
}

/// The database wave's share of a stop allowed `grace`: [`DATABASE_SHARE`],
/// but never more than half of `grace` nor less than a third.
fn database_share(grace: Duration) -> Duration {
    DATABASE_SHARE.min(grace / 2).max(grace / 3)
}

#[cfg(test)]
mod tests {
    use super::{database_share, register_in, stop_vats_in, Registry, StopWave};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Records the order stop requests arrive in and, like a vat thread,
    /// drops the registration a little later.
    #[tokio::test]
    async fn plugins_stop_before_databases_and_only_plugins_are_cancelled() {
        // A table of its own, so the vats of tests running beside this one
        // are not stopped.
        let registry: &'static Registry = Box::leak(Box::new(Registry::new()));
        let order: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
        let mut cancels = Vec::new();
        for (wave, name) in [(StopWave::Database, "db"), (StopWave::Plugins, "plugin")] {
            let cancel = Arc::new(AtomicBool::new(false));
            cancels.push((name, Arc::clone(&cancel)));
            let slot: Arc<Mutex<Option<super::VatRegistration>>> = Arc::new(Mutex::new(None));
            let held = Arc::clone(&slot);
            let order = Arc::clone(&order);
            let registration = register_in(
                registry,
                wave,
                cancel,
                Arc::new(move || {
                    order.lock().unwrap().push(name);
                    let held = Arc::clone(&held);
                    bookclerk_config::task::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        drop(held.lock().unwrap().take());
                    });
                }),
            );
            *slot.lock().unwrap() = Some(registration);
        }
        assert_eq!(stop_vats_in(registry, Duration::from_secs(5)).await, 0);
        assert_eq!(*order.lock().unwrap(), vec!["plugin", "db"]);
        for (name, cancel) in cancels {
            assert_eq!(cancel.load(Ordering::SeqCst), name == "plugin", "{name}");
        }
        assert_eq!(
            registry.remaining(StopWave::Plugins) + registry.remaining(StopWave::Database),
            0
        );
    }

    /// A vat that registers once the stop has begun (a guest respawned by a
    /// reconciler) is asked to stop at once instead of outliving the host.
    #[tokio::test]
    async fn a_vat_registered_during_the_stop_is_stopped_at_once() {
        let registry: &'static Registry = Box::leak(Box::new(Registry::new()));
        let asked = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        assert_eq!(stop_vats_in(registry, Duration::from_millis(50)).await, 0);
        let flag = Arc::clone(&asked);
        let late = register_in(
            registry,
            StopWave::Plugins,
            Arc::clone(&cancel),
            Arc::new(move || flag.store(true, Ordering::SeqCst)),
        );
        assert!(
            asked.load(Ordering::SeqCst),
            "the late vat was not asked to stop"
        );
        assert!(
            cancel.load(Ordering::SeqCst),
            "the late plugin vat was not cancelled"
        );
        drop(late);
    }

    /// A plugin vat that never stops uses up only its share of the grace:
    /// the database vat still gets its stop request and time to finish.
    #[tokio::test]
    async fn a_plugin_that_never_stops_leaves_the_database_its_share() {
        let registry: &'static Registry = Box::leak(Box::new(Registry::new()));
        let stuck = register_in(
            registry,
            StopWave::Plugins,
            Arc::new(AtomicBool::new(false)),
            Arc::new(|| {}),
        );
        let slot: Arc<Mutex<Option<super::VatRegistration>>> = Arc::new(Mutex::new(None));
        let held = Arc::clone(&slot);
        let db = register_in(
            registry,
            StopWave::Database,
            Arc::new(AtomicBool::new(false)),
            Arc::new(move || {
                let held = Arc::clone(&held);
                bookclerk_config::task::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    drop(held.lock().unwrap().take());
                });
            }),
        );
        *slot.lock().unwrap() = Some(db);
        assert_eq!(stop_vats_in(registry, Duration::from_millis(600)).await, 1);
        assert_eq!(registry.remaining(StopWave::Database), 0);
        assert_eq!(registry.remaining(StopWave::Plugins), 1);
        drop(stuck);
    }

    /// The database keeps its full share of the daemon's 20 s, and a short
    /// grace still splits between the waves.
    #[test]
    fn the_database_share_covers_its_drain_and_stop() {
        assert_eq!(
            database_share(Duration::from_secs(20)),
            Duration::from_secs(10)
        );
        assert_eq!(
            database_share(Duration::from_secs(60)),
            Duration::from_secs(20)
        );
        assert_eq!(
            database_share(Duration::from_secs(6)),
            Duration::from_secs(3)
        );
    }

    /// A launch that began before the stop is waited for; one that begins
    /// after it is refused.
    #[tokio::test]
    async fn the_stop_waits_for_a_launch_and_refuses_new_ones() {
        let registry: &'static Registry = Box::leak(Box::new(Registry::new()));
        let launch = registry.begin_launch().expect("launch before the stop");
        let finished = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&finished);
        bookclerk_config::task::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            done.store(true, Ordering::SeqCst);
            drop(launch);
        });
        assert_eq!(stop_vats_in(registry, Duration::from_secs(5)).await, 0);
        assert!(
            finished.load(Ordering::SeqCst),
            "the stop returned before the launch ended"
        );
        assert!(
            registry.begin_launch().is_none(),
            "a launch started after the stop"
        );
    }
}
