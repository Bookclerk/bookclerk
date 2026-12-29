//! What Discover's event consumer already queued for the whole library, so
//! a burst of changes (a scan adds a holding per book) costs one read per
//! change instead of queueing the same jobs again for each.

use std::sync::{Mutex, PoisonError};

/// The jobs one node last found waiting for a change the whole library
/// reads, and the holdings added while they waited.
///
/// A job that has not started will read every change made before it does.
/// So while every kept job is still pending, another such change needs no
/// job of its own. The database says whether they are: this only remembers
/// which to ask about.
#[derive(Debug, Default)]
pub struct TasteJobs {
    /// Ids of the jobs, empty when none are known to wait.
    waiting: Mutex<Vec<String>>,
    /// Listings held since, whose series and people catalog fill has not
    /// been asked for yet.
    held: Mutex<Vec<String>>,
}

impl TasteJobs {
    /// Remembers `jobs` as the ones that cover the next change; an empty
    /// list makes the next change queue its jobs again.
    pub fn keep(&self, jobs: Vec<String>) {
        *self.waiting.lock().unwrap_or_else(PoisonError::into_inner) = jobs;
    }

    /// The jobs kept last ([`Self::keep`]).
    #[must_use]
    pub fn kept(&self) -> Vec<String> {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Notes that `listing_id` is held now, for the next [`Self::take_held`].
    pub fn hold(&self, listing_id: String) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(listing_id);
    }

    /// Takes the listings noted since the last call.
    #[must_use]
    pub fn take_held(&self) -> Vec<String> {
        std::mem::take(&mut *self.held.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
