//! How often a plugin may call a host-served binding.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a call counts against its window.
const WINDOW: Duration = Duration::from_secs(60);

/// The windows every session of a plugin on this computer shares.
static OF_PLUGINS: Mutex<BTreeMap<(String, MeteredBinding), CallWindow>> =
    Mutex::new(BTreeMap::new());

/// A binding whose calls are counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MeteredBinding {
    /// `env.LIBRARY`.
    Library,
    /// `env.DISCOVER`.
    Discover,
    /// `env.ACTIVITY`.
    Activity,
    /// `env.PATRONS`.
    Patrons,
    /// `env.NOTIFY.raise`.
    Notify,
    /// `env.NOTIFY.report`.
    NotifyReport,
}

/// Counts the calls of a rolling minute. Clones share the count, so every
/// open of one session spends the same budget, and [`Self::of_plugin`]
/// extends that to every session of a plugin.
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

    /// The window all sessions of `plugin_key` on this computer spend for
    /// `binding`, so a plugin opened more often may not call more often.
    /// Windows no session holds and no recent call fills are dropped here,
    /// so the table stays as large as the plugins that run.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - Canonical plugin key.
    /// * `binding` - The binding called.
    /// * `limit` - Most calls in any minute.
    pub(crate) fn of_plugin(plugin_key: &str, binding: MeteredBinding, limit: usize) -> Self {
        let mut windows = match OF_PLUGINS.lock() {
            Ok(windows) => windows,
            Err(poisoned) => poisoned.into_inner(),
        };
        let now = Instant::now();
        windows.retain(|_, window| Arc::strong_count(&window.at) > 1 || window.is_filled_at(now));
        windows
            .entry((plugin_key.to_string(), binding))
            .or_insert_with(|| Self::new(limit))
            .clone()
    }

    /// Whether a call still counts at `now`. A window that cannot be read
    /// counts as filled.
    fn is_filled_at(&self, now: Instant) -> bool {
        self.at.lock().map_or(true, |at| {
            at.back()
                .is_some_and(|last| now.duration_since(*last) < WINDOW)
        })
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

    /// A second session, and one opened after the first ended, spends what
    /// is left; another binding or plugin has its own minute.
    #[test]
    fn the_sessions_of_a_plugin_share_one_minute() {
        let key = "call-window-sessions-test";
        let library = |key| CallWindow::of_plugin(key, MeteredBinding::Library, 2);
        let first = library(key);
        assert!(first.admit());
        assert!(library(key).admit());
        assert!(!first.admit());
        drop(first);
        assert!(!library(key).admit());
        assert!(CallWindow::of_plugin(key, MeteredBinding::Discover, 2).admit());
        assert!(library("call-window-other-test").admit());
    }
}
