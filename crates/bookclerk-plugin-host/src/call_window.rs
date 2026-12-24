//! How often a plugin session may call a host-served binding.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a call counts against its window.
const WINDOW: Duration = Duration::from_secs(60);

/// Counts the calls of a rolling minute. Clones share the count, so every
/// open of one session spends the same budget.
#[derive(Debug, Clone)]
pub(crate) struct CallWindow {
    /// Most calls in any minute.
    limit: usize,
    /// When each counted call happened, oldest first.
    at: Arc<Mutex<VecDeque<Instant>>>,
}

impl CallWindow {
    /// An empty window of `limit` calls a minute.
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            at: Arc::default(),
        }
    }

    /// Counts a call now.
    ///
    /// # Returns
    ///
    /// False, counting nothing, when the minute is spent.
    pub(crate) fn admit(&self) -> bool {
        self.admit_at(Instant::now())
    }

    /// [`Self::admit`] for a call at `now`.
    fn admit_at(&self, now: Instant) -> bool {
        let Ok(mut at) = self.at.lock() else {
            return false;
        };
        while at.front().is_some_and(|t| now.duration_since(*t) >= WINDOW) {
            at.pop_front();
        }
        if at.len() >= self.limit {
            return false;
        }
        at.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_admits_a_minutes_worth_then_refuses_until_it_slides() {
        let window = CallWindow::new(3);
        let start = Instant::now();
        for _ in 0..3 {
            assert!(window.admit_at(start));
        }
        // A clone spends the same budget.
        assert!(!window.clone().admit_at(start + Duration::from_secs(59)));
        assert!(window.admit_at(start + WINDOW));
    }
}
