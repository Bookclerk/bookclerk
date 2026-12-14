//! Coalesces identical reads that are in flight at the same moment.
//!
//! A page that shows fifty covers sends fifty requests with the same
//! session cookie at once, and each one used to read the session, its
//! identity and its user before it could answer: 150 database reads for one
//! answer, queued behind each other on a small node. A [`SingleFlight`] lets
//! the requests that ask the same question while a read is under way wait
//! for that read instead of starting their own.
//!
//! Nothing is kept once a read finishes: the entry is removed as soon as its
//! answer is handed out, so a caller that arrives afterwards reads afresh
//! and a change committed before it arrived is always seen. A caller whose
//! request is dropped while it runs the read leaves the entry unanswered,
//! and the next waiter runs the read itself.

use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::OnceCell;

/// Reads in flight, by the key that names what they read.
pub(crate) struct SingleFlight<K, V> {
    /// One cell per key whose read has started and not yet been handed out.
    calls: Mutex<HashMap<K, Arc<OnceCell<V>>>>,
}

impl<K: Eq + Hash + Clone, V: Clone> SingleFlight<K, V> {
    /// A coalescer with nothing in flight.
    pub(crate) fn new() -> Self {
        Self {
            calls: Mutex::new(HashMap::new()),
        }
    }

    /// Answers `key` with the read already in flight for it, or runs `read`
    /// when there is none.
    ///
    /// # Arguments
    ///
    /// * `key` - What the read looks up; callers with equal keys share one
    ///   read.
    /// * `read` - Produces the read; called only when no read for `key` is
    ///   running.
    ///
    /// # Returns
    ///
    /// The shared read's answer.
    pub(crate) async fn run<F, Fut>(&self, key: K, read: F) -> V
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = V>,
    {
        let cell = Arc::clone(self.lock().entry(key.clone()).or_default());
        let answer = cell.get_or_init(read).await.clone();
        // Removed in the same poll the answer arrived in, so no later caller
        // can join a finished read and get an old answer.
        let mut calls = self.lock();
        if calls
            .get(&key)
            .is_some_and(|current| Arc::ptr_eq(current, &cell))
        {
            calls.remove(&key);
        }
        answer
    }

    /// Locks the table; a poisoned lock still yields it, since a panic can
    /// only leave an extra entry behind, which the next caller answers.
    fn lock(&self) -> MutexGuard<'_, HashMap<K, Arc<OnceCell<V>>>> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads still in flight.
    #[cfg(test)]
    pub(crate) fn in_flight(&self) -> usize {
        self.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Callers that ask the same question at once share one read; a caller
    /// that arrives after it finished reads again.
    #[tokio::test]
    async fn concurrent_callers_share_one_read_and_later_ones_read_again() {
        let flight = Arc::new(SingleFlight::<&'static str, usize>::new());
        let reads = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let mut callers = Vec::new();
        for _ in 0..50 {
            let flight = Arc::clone(&flight);
            let reads = Arc::clone(&reads);
            let gate = Arc::clone(&gate);
            callers.push(bookclerk_config::task::spawn(async move {
                flight
                    .run("session:a", || async move {
                        gate.notified().await;
                        reads.fetch_add(1, Ordering::SeqCst) + 1
                    })
                    .await
            }));
        }
        // Let every caller reach the shared cell before the read answers.
        tokio::time::sleep(Duration::from_millis(20)).await;
        gate.notify_one();
        for caller in callers {
            assert_eq!(caller.await.unwrap(), 1);
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert_eq!(flight.in_flight(), 0);
        let again = flight
            .run("session:a", || async {
                reads.fetch_add(1, Ordering::SeqCst) + 1
            })
            .await;
        assert_eq!(again, 2);
    }

    /// Different keys never share a read.
    #[tokio::test]
    async fn different_keys_read_separately() {
        let flight = SingleFlight::<&'static str, &'static str>::new();
        let (a, b) = tokio::join!(
            flight.run("session:a", || async { "a" }),
            flight.run("session:b", || async { "b" }),
        );
        assert_eq!((a, b), ("a", "b"));
        assert_eq!(flight.in_flight(), 0);
    }

    /// A caller dropped while it runs the read does not strand the others:
    /// the next waiter runs the read and everyone gets its answer.
    #[tokio::test]
    async fn a_dropped_reader_hands_the_read_to_a_waiter() {
        let flight = Arc::new(SingleFlight::<&'static str, &'static str>::new());
        let first = {
            let flight = Arc::clone(&flight);
            bookclerk_config::task::spawn(async move {
                flight
                    .run("session:a", std::future::pending::<&'static str>)
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
        let waiter = {
            let flight = Arc::clone(&flight);
            bookclerk_config::task::spawn(async move {
                flight.run("session:a", || async { "fresh" }).await
            })
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
        first.abort();
        assert_eq!(waiter.await.unwrap(), "fresh");
        assert_eq!(flight.in_flight(), 0);
    }
}
