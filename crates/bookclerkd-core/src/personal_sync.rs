//! Store personal-state sync after a patron's change
//! (`docs/adr/store-personal-state.md`).
//!
//! A scan of a store account syncs every title it holds. Between scans,
//! a patron's change to a work (a rating, a review, a finish, where they
//! stopped listening) syncs that work's titles on the accounts linked to
//! them: a change waits [`EDIT_DELAY`] so a burst of edits or a listening
//! session's position reports fold into one sync, a pause or close waits
//! [`CLOSE_DELAY`], and opening a book to play pulls at once, so the
//! player starts where the store says the patron stopped.
//!
//! The sync runs on this node only when it runs the account's
//! storefront; otherwise the next scan of the account carries the change
//! (its merge still sees it as changed since the baseline). Pending syncs
//! live in memory and are lost on restart, which the next scan also
//! covers.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use tracing::{debug, warn};

use crate::api::AppState;

/// How long a patron's edit waits before it syncs.
pub const EDIT_DELAY: Duration = Duration::from_secs(60);

/// How long a pause or the end of a listening session waits before it
/// syncs.
pub const CLOSE_DELAY: Duration = Duration::from_secs(5);

/// Most syncs waiting at once; past it a change waits for the next scan.
const MAX_WAITING: usize = 1024;

/// One waiting `(user, work)` sync.
struct Waiting {
    /// When the sync is due.
    due: Instant,
    /// Wakes the waiting task when a later change brings `due` forward.
    moved: Arc<tokio::sync::Notify>,
}

/// The waiting syncs, by `(user, work)`.
static WAITING: LazyLock<Mutex<HashMap<(i64, String), Waiting>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Why a sync is queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncReason {
    /// The patron edited the work's state (rating, review, finished).
    Edit,
    /// A listening session reported a position.
    Listening,
    /// A listening session paused or ended.
    Close,
    /// The patron opened the work to play: pull first.
    Open,
}

impl SyncReason {
    /// How long the sync waits.
    fn delay(self) -> Duration {
        match self {
            Self::Edit | Self::Listening => EDIT_DELAY,
            Self::Close => CLOSE_DELAY,
            Self::Open => Duration::ZERO,
        }
    }
}

/// Queues a sync of `work_id`'s titles for `user_id`. A sync already
/// waiting for the same work is brought forward when this one is due
/// sooner; a later one folds into it. Best effort and never blocks the
/// caller.
///
/// # Arguments
///
/// * `state` - The daemon state (its library and storefronts are read
///   when the sync runs, so a reload in between is honored).
/// * `user_id` - The patron.
/// * `work_id` - The work they changed or opened.
/// * `reason` - What happened, which sets the delay.
pub fn queue_personal_sync(state: &AppState, user_id: i64, work_id: &str, reason: SyncReason) {
    let key = (user_id, work_id.to_owned());
    let Some(moved) = reserve(&key, Instant::now() + reason.delay()) else {
        return;
    };
    let library = Arc::clone(&state.library);
    let sources = Arc::clone(&state.sources);
    bookclerk_config::task::spawn(async move {
        if !wait_until_due(&key, &moved).await {
            return;
        }
        let library = library.read().await.clone();
        let registry = sources.read().await.clone();
        run_work_sync(&library, &registry, key.0, &key.1).await;
    });
}

/// Records a sync of `key` due at `due`.
///
/// A sync already waiting for the same key is brought forward when this
/// one is due sooner (and its task woken); a later one folds into it.
///
/// # Returns
///
/// The wake-up handle for a new task to wait on, or `None` when a task
/// already waits for `key` or the queue is full.
fn reserve(key: &(i64, String), due: Instant) -> Option<Arc<tokio::sync::Notify>> {
    let mut waiting = WAITING.lock().ok()?;
    if let Some(entry) = waiting.get_mut(key) {
        if due < entry.due {
            entry.due = due;
            // Wake the waiting task so it sleeps to the new due time (a
            // stored permit covers a task between its checks).
            entry.moved.notify_one();
        }
        return None;
    }
    if waiting.len() >= MAX_WAITING {
        debug!("personal-state sync queue full; the next scan carries this change");
        return None;
    }
    let moved = Arc::new(tokio::sync::Notify::new());
    waiting.insert(
        key.clone(),
        Waiting {
            due,
            moved: Arc::clone(&moved),
        },
    );
    Some(moved)
}

/// Sleeps until `key`'s due time, following it when it moves forward,
/// then takes the key off the waiting list.
///
/// # Returns
///
/// `false` when the key left the list while waiting, so the sync should
/// not run.
async fn wait_until_due(key: &(i64, String), moved: &tokio::sync::Notify) -> bool {
    loop {
        let due = match WAITING.lock() {
            Ok(waiting) => waiting.get(key).map(|entry| entry.due),
            Err(_) => None,
        };
        let Some(due) = due else { return false };
        let now = Instant::now();
        if due <= now {
            break;
        }
        tokio::select! {
            () = tokio::time::sleep(due - now) => {}
            () = moved.notified() => {}
        }
    }
    if let Ok(mut waiting) = WAITING.lock() {
        waiting.remove(key);
    }
    true
}

/// Syncs `work_id`'s titles on every account linked to `user_id` whose
/// storefront runs on this node.
async fn run_work_sync(
    library: &bookclerk_library::LibraryStore,
    registry: &bookclerk_source::SourceRegistry,
    user_id: i64,
    work_id: &str,
) {
    let accounts = match library.personal_sync_accounts_for(user_id, work_id).await {
        Ok(accounts) => accounts,
        Err(err) => {
            warn!(error = %err, "personal-state sync could not read the patron's accounts");
            return;
        }
    };
    if accounts.is_empty() {
        return;
    }
    for (plugin_key, account_id) in accounts {
        let Some(source) = registry.get(&plugin_key) else {
            debug!(
                plugin_key,
                "storefront not on this node; the next scan syncs the change"
            );
            continue;
        };
        if !source.personal_state_support().any() {
            continue;
        }
        let scope = bookclerk_source::source_scope(library, source.as_ref());
        match bookclerk_source::sync_personal_state(
            library,
            source.as_ref(),
            &scope,
            &account_id,
            Some(work_id),
        )
        .await
        {
            Ok(summary) => debug!(
                plugin_key,
                pulled = summary.pulled,
                pushed = summary.pushed,
                refused = summary.refused,
                failed = summary.failed,
                skipped = summary.skipped.unwrap_or(""),
                "personal-state sync of one work finished"
            ),
            Err(err) => warn!(plugin_key, error = %err, "personal-state sync of one work failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_sooner_change_wakes_the_waiting_sync() {
        let key = (-7, "work-wakes".to_owned());
        let moved = reserve(&key, Instant::now() + EDIT_DELAY).expect("a new wait");
        let waiter = {
            let key = key.clone();
            bookclerk_config::task::spawn(async move { wait_until_due(&key, &moved).await })
        };
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(
            reserve(&key, Instant::now() + CLOSE_DELAY).is_none(),
            "the change folds into the waiting sync"
        );
        let moved_at = Instant::now();
        assert!(waiter.await.expect("the waiter"));
        assert!(
            Instant::now() - moved_at < CLOSE_DELAY + Duration::from_secs(1),
            "the sync ran at the close delay, not the edit delay"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_later_change_folds_into_the_sooner_sync() {
        let key = (-8, "work-folds".to_owned());
        let moved = reserve(&key, Instant::now() + CLOSE_DELAY).expect("a new wait");
        assert!(reserve(&key, Instant::now() + EDIT_DELAY).is_none());
        let started = Instant::now();
        assert!(wait_until_due(&key, &moved).await);
        assert!(
            Instant::now() - started < EDIT_DELAY,
            "the later due time did not push it back"
        );
        assert!(
            reserve(&key, Instant::now()).is_some(),
            "the key left the list"
        );
    }
}
