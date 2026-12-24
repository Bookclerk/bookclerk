//! How a background worker waits between passes once it found nothing to
//! do: on a commit signal for its tables, on the time its next waiting
//! row comes due, or on a long backstop, never on a short poll.
//!
//! See [`bookclerk_library::commit_signal`] for where the signals come
//! from and what they promise. The backstop covers what no signal reaches
//! on this node: another node's writes on a database without native
//! subscriptions (with them, the commit feed signals those too), work that
//! becomes claimable without a write to the watched tables (an instance
//! that starts running here), and a signal lost to a failed request.

use std::future::Future;
use std::time::Duration;

use bookclerk_library::commit_signal::{self, CommitTopic, CommitWatch};
use chrono::{DateTime, Utc};
use tokio::time::Instant;

/// The longest a worker sleeps without a signal, a due row or a lease
/// running out. A minute bounds how late another node's work, a job whose
/// instance just started here, or a lost signal is noticed.
///
/// It is the same on a database with native subscriptions: those carry
/// writes, and what is left to the backstop there is mostly not a write to
/// the watched tables.
#[doc(hidden)]
pub const WORKER_BACKSTOP: Duration = Duration::from_secs(60);

/// The shortest gap between two passes that a commit signal starts.
///
/// Running work writes its own rows (a lease renewal, progress), and each
/// write signals the topic. Without a gap, every idle worker would make a
/// pass per write; with it, an idle worker makes at most one pass per gap
/// while work runs, which is no more often than the old fixed poll. The
/// first signal after a quiet spell still starts a pass at once.
pub(crate) const SIGNAL_PASS_GAP: Duration = Duration::from_secs(5);

/// The shortest sleep before a due row, so a clock that disagrees with the
/// database's by a little cannot spin the loop.
const DUE_FLOOR: Duration = Duration::from_millis(250);

/// How long after a lease runs out an idle worker looks for its work. The
/// permits a job holds are renewed next to its lease and may run out a
/// moment later; a pass before then would find the job still blocked.
const LEASE_EXPIRY_GRACE: chrono::Duration = chrono::Duration::seconds(1);

/// The earlier of the next waiting row coming due and the next lease
/// running out (plus [`LEASE_EXPIRY_GRACE`]): when an idle worker looks
/// again without a signal.
///
/// # Arguments
///
/// * `due` - When the worker's next waiting row comes due, if one does.
/// * `lease_expiry` - When the earliest held lease runs out, if one is held.
#[must_use]
#[doc(hidden)]
pub fn next_look(
    due: Option<DateTime<Utc>>,
    lease_expiry: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    let reclaim = lease_expiry.map(|at| at + LEASE_EXPIRY_GRACE);
    match (due, reclaim) {
        (Some(due), Some(reclaim)) => Some(due.min(reclaim)),
        (due, reclaim) => due.or(reclaim),
    }
}

/// Why [`IdleWait::wait`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum Woke {
    /// The caller's own wake-up (an in-process notify) fired.
    Nudged,
    /// A commit on the watched topic.
    Signalled,
    /// The next waiting row came due, a lease ran out, or the backstop
    /// elapsed.
    Timer,
}

/// One worker's idle wait on one [`CommitTopic`].
#[derive(Debug)]
#[doc(hidden)]
pub struct IdleWait {
    /// The topic's commit signals.
    watch: CommitWatch,
    /// Longest sleep without a signal or a due row.
    backstop: Duration,
    /// When the last pass started.
    last_pass: Instant,
}

impl IdleWait {
    /// A wait on `topic`, sleeping at most `backstop` without a signal.
    pub fn new(topic: CommitTopic, backstop: Duration) -> Self {
        Self {
            watch: commit_signal::subscribe(topic),
            backstop,
            last_pass: Instant::now(),
        }
    }

    /// Waits for the next pass: until `nudge` completes, the topic is
    /// signalled (no sooner than [`SIGNAL_PASS_GAP`] after the last pass),
    /// `due` arrives, or the backstop elapses, whichever is first.
    ///
    /// # Arguments
    ///
    /// * `due` - When the worker should look again: its next waiting row
    ///   coming due or a held lease running out ([`next_look`]).
    /// * `nudge` - The caller's in-process wake-up, which starts a pass at
    ///   once.
    ///
    /// # Returns
    ///
    /// Why it returned. The pass the caller makes next counts as started.
    pub async fn wait<F>(&mut self, due: Option<DateTime<Utc>>, nudge: F) -> Woke
    where
        F: Future<Output = ()>,
    {
        let deadline = Instant::now() + sleep_for(due, Utc::now(), self.backstop);
        let nudge = std::pin::pin!(nudge);
        let mut nudge = nudge;
        let woke = tokio::select! {
            () = nudge.as_mut() => Woke::Nudged,
            () = self.watch.changed() => {
                // A nudge still starts the pass at once while the gap runs.
                let gap_end = self.last_pass + SIGNAL_PASS_GAP;
                tokio::select! {
                    () = nudge.as_mut() => Woke::Nudged,
                    () = tokio::time::sleep_until(gap_end.min(deadline)) => Woke::Signalled,
                }
            }
            () = tokio::time::sleep_until(deadline) => Woke::Timer,
        };
        // Signals that arrived while waiting out the gap are covered by
        // the pass about to start.
        self.watch.mark_seen();
        self.last_pass = Instant::now();
        woke
    }
}

/// How long to sleep for a row due at `due`, seen at `now`: until it is
/// due (at least [`DUE_FLOOR`]), and never past `backstop`.
pub(crate) fn sleep_for(
    due: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    backstop: Duration,
) -> Duration {
    let Some(due) = due else {
        return backstop;
    };
    let until = (due - now).to_std().unwrap_or(Duration::ZERO);
    until.clamp(DUE_FLOOR, backstop.max(DUE_FLOOR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_look_is_the_due_row_or_the_lease_running_out() {
        let now = Utc::now();
        let at = |secs| now + chrono::Duration::seconds(secs);
        assert_eq!(next_look(None, None), None);
        assert_eq!(next_look(Some(at(30)), None), Some(at(30)));
        assert_eq!(next_look(None, Some(at(10))), Some(at(11)));
        assert_eq!(next_look(Some(at(30)), Some(at(10))), Some(at(11)));
        assert_eq!(next_look(Some(at(5)), Some(at(10))), Some(at(5)));
    }

    #[test]
    fn sleep_for_follows_the_due_row_within_the_backstop() {
        let now = Utc::now();
        let backstop = Duration::from_secs(60);
        assert_eq!(sleep_for(None, now, backstop), backstop);
        assert_eq!(
            sleep_for(Some(now + chrono::Duration::seconds(10)), now, backstop),
            Duration::from_secs(10)
        );
        assert_eq!(
            sleep_for(Some(now + chrono::Duration::hours(2)), now, backstop),
            backstop
        );
        assert_eq!(
            sleep_for(Some(now - chrono::Duration::seconds(5)), now, backstop),
            DUE_FLOOR
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_nudge_wakes_at_once() {
        let mut wait = IdleWait::new(CommitTopic::Jobs, WORKER_BACKSTOP);
        let started = Instant::now();
        assert_eq!(wait.wait(None, async {}).await, Woke::Nudged);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn the_backstop_wakes_without_a_signal() {
        // Links: no other test in this crate signals it.
        let mut wait = IdleWait::new(CommitTopic::Links, WORKER_BACKSTOP);
        let started = Instant::now();
        let woke = wait.wait(None, std::future::pending()).await;
        assert!(matches!(woke, Woke::Timer | Woke::Signalled));
        assert!(started.elapsed() <= WORKER_BACKSTOP);
    }

    #[tokio::test(start_paused = true)]
    async fn a_signal_waits_out_the_gap_after_the_last_pass() {
        let mut wait = IdleWait::new(CommitTopic::Links, WORKER_BACKSTOP);
        let started = Instant::now();
        commit_signal::signal_tables(["library_links"]);
        assert_eq!(
            wait.wait(None, std::future::pending()).await,
            Woke::Signalled
        );
        let elapsed = started.elapsed();
        assert!(elapsed >= SIGNAL_PASS_GAP, "{elapsed:?}");
        assert!(elapsed < WORKER_BACKSTOP, "{elapsed:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_nudge_during_the_signal_gap_wakes_at_once() {
        let mut wait = IdleWait::new(CommitTopic::Links, WORKER_BACKSTOP);
        let started = Instant::now();
        commit_signal::signal_tables(["library_links"]);
        let nudge = tokio::time::sleep(Duration::from_secs(1));
        let woke = wait.wait(None, nudge).await;
        assert_eq!(woke, Woke::Nudged);
        assert!(
            started.elapsed() < SIGNAL_PASS_GAP,
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_due_row_wakes_before_the_backstop() {
        let mut wait = IdleWait::new(CommitTopic::Links, WORKER_BACKSTOP);
        let started = Instant::now();
        let due = Utc::now() + chrono::Duration::seconds(3);
        wait.wait(Some(due), std::future::pending()).await;
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
