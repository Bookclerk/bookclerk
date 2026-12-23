//! Store personal-state sync after a patron's change
//! (`docs/adr/store-personal-state.md`).
//!
//! A scan of a store account syncs every title it holds. Between scans,
//! a patron's change to a work (a rating, a review, a finish, a wish, where
//! they stopped listening) syncs that work's titles on the accounts linked to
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
//!
//! An account whose sign-in a branch keeps cannot be refreshed here: a
//! sync that finds it expired has that branch asked for a new one, and
//! runs again after each of `KEEPER_RETRIES` until it arrived.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use tokio::time::Instant;
use tracing::{debug, warn};

use crate::api::AppState;

/// How long a patron's edit waits before it syncs.
pub const EDIT_DELAY: Duration = Duration::from_secs(60);

/// How long a pause or the end of a listening session waits before it
/// syncs.
pub const CLOSE_DELAY: Duration = Duration::from_secs(5);

/// How long a sync waits before it runs again after a branch was asked to
/// refresh the account's sign-in, one wait per try. The branch looks for
/// such requests every minute while it is connected; one that stays away
/// longer than all of these leaves the change to the next scan.
const KEEPER_RETRIES: [Duration; 3] = [
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(20 * 60),
];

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
    /// The patron edited the work's state (rating, review, finished), or
    /// wished for it or took the wish back.
    Edit,
    /// A listening session reported a position.
    Listening,
    /// A listening session paused or ended.
    Close,
}

impl SyncReason {
    /// How long the sync waits.
    fn delay(self) -> Duration {
        match self {
            Self::Edit | Self::Listening => EDIT_DELAY,
            Self::Close => CLOSE_DELAY,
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
        if run_queued(&library, &sources, &key).await {
            retry_until_refreshed(&key, || run_queued(&library, &sources, &key)).await;
        }
    });
}

/// Runs a queued sync with the library and storefronts as they are now, so
/// a reload since it was queued is honored.
///
/// # Returns
///
/// As [`run_work_sync`].
async fn run_queued(
    library: &tokio::sync::RwLock<bookclerk_library::LibraryStore>,
    sources: &tokio::sync::RwLock<bookclerk_source::SourceRegistry>,
    key: &(i64, String),
) -> bool {
    let library = library.read().await.clone();
    let registry = sources.read().await.clone();
    run_work_sync(&library, &registry, key.0, &key.1, None).await
}

/// Runs a sync of `key` again after each of `KEEPER_RETRIES`, while it
/// still waits for a branch to refresh the account's sign-in.
///
/// Each wait is on the waiting list, so the patron's next change joins it,
/// and one that already waits there takes over the retry.
///
/// # Arguments
///
/// * `key` - The patron and the work.
/// * `run` - Runs the sync; true while it still waits for the branch.
async fn retry_until_refreshed<F, Fut>(key: &(i64, String), mut run: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for wait in KEEPER_RETRIES {
        let Some(moved) = reserve(key, Instant::now() + wait) else {
            return;
        };
        if !wait_until_due(key, &moved).await || !run().await {
            return;
        }
    }
    debug!(
        "the branch that keeps the sign-in has not refreshed it; the next scan syncs the change"
    );
}

/// Longest a play request waits for the store's side before it opens the
/// session at the position Bookclerk holds.
pub const OPEN_SYNC_BUDGET: Duration = Duration::from_secs(3);

/// Syncs `work_id`'s titles for `user_id` before a play session opens, so
/// the session starts where the store says the patron stopped.
///
/// Waits at most [`OPEN_SYNC_BUDGET`]. A slower store keeps syncing in the
/// background, but no longer pulls the store's position: the session has
/// opened at Bookclerk's position by then, and its reports would overwrite
/// a pulled one. The position keeps its old baseline, so the next run
/// merges it again against what the session played. Finished, ratings and
/// the review still sync.
///
/// # Arguments
///
/// * `state` - The daemon state.
/// * `user_id` - The patron.
/// * `work_id` - The work they opened.
pub async fn sync_before_play(state: &AppState, user_id: i64, work_id: &str) {
    let library = state.library.read().await.clone();
    let registry = state.sources.read().await.clone();
    let later = (Arc::clone(&state.library), Arc::clone(&state.sources));
    let work = work_id.to_owned();
    let opened = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&opened);
    let task = bookclerk_config::task::spawn(async move {
        if run_work_sync(&library, &registry, user_id, &work, Some(&flag)).await {
            // The session does not wait for the branch; the sync does.
            bookclerk_config::task::spawn(async move {
                let (library, sources) = later;
                let key = (user_id, work);
                retry_until_refreshed(&key, || run_queued(&library, &sources, &key)).await;
            });
        }
    });
    if tokio::time::timeout(OPEN_SYNC_BUDGET, task).await.is_err() {
        // Set before the session opens: a run that reads Bookclerk's side
        // after this sees the flag; one that read it before has its pull
        // skipped by the change-time guard once the session opens.
        opened.store(true, Ordering::SeqCst);
        debug!("the store's side was slow; the play session opens at Bookclerk's position");
    }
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
///
/// `opened`, for a sync before play, is set once the session opened
/// without it: from then on the store's position is not pulled.
///
/// # Returns
///
/// True when an account's sign-in has expired and the branch that keeps it
/// was asked to refresh it, so the sync is worth running again soon.
async fn run_work_sync(
    library: &bookclerk_library::LibraryStore,
    registry: &bookclerk_source::SourceRegistry,
    user_id: i64,
    work_id: &str,
    opened: Option<&AtomicBool>,
) -> bool {
    let accounts = match library.personal_sync_accounts_for(user_id, work_id).await {
        Ok(accounts) => accounts,
        Err(err) => {
            warn!(error = %err, "personal-state sync could not read the patron's accounts");
            return false;
        }
    };
    let mut awaits_branch = false;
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
        let run = match opened {
            Some(opened) => {
                bookclerk_source::sync_personal_state_before_play(
                    library,
                    source.as_ref(),
                    &scope,
                    &account_id,
                    work_id,
                    opened,
                )
                .await
            }
            None => {
                bookclerk_source::sync_personal_state(
                    library,
                    source.as_ref(),
                    &scope,
                    &account_id,
                    Some(work_id),
                )
                .await
            }
        };
        match run {
            Ok(summary) => debug!(
                plugin_key,
                pulled = summary.pulled,
                pushed = summary.pushed,
                refused = summary.refused,
                failed = summary.failed,
                skipped = summary.skipped.unwrap_or(""),
                "personal-state sync of one work finished"
            ),
            Err(bookclerk_source::SourceError::SignInKeptElsewhere(reason)) => {
                debug!(
                    plugin_key,
                    reason, "personal-state sync waits for a sign-in"
                );
                awaits_branch = true;
            }
            Err(err) => warn!(plugin_key, error = %err, "personal-state sync of one work failed"),
        }
    }
    awaits_branch
}

/// The wait list's timing, on Tokio's paused clock.
#[cfg(test)]
mod tests {
    use super::*;

    /// A change due sooner wakes a sync already waiting for a later time.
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
            Instant::now() - moved_at <= CLOSE_DELAY,
            "the sync ran at the close delay, not the edit delay"
        );
    }

    /// A sync that waits for a branch runs again after each wait until the
    /// sign-in arrived, and gives up after the last one.
    #[tokio::test(start_paused = true)]
    async fn a_sync_waits_for_the_branch_that_keeps_the_sign_in() {
        let started = Instant::now();
        let runs = std::cell::Cell::new(0);
        let key = (-9, "work-kept".to_owned());
        retry_until_refreshed(&key, || {
            runs.set(runs.get() + 1);
            std::future::ready(runs.get() < 2)
        })
        .await;
        assert_eq!(runs.get(), 2, "the second try found the new sign-in");
        assert!(Instant::now() - started >= KEEPER_RETRIES[0] + KEEPER_RETRIES[1]);

        runs.set(0);
        retry_until_refreshed(&key, || {
            runs.set(runs.get() + 1);
            std::future::ready(true)
        })
        .await;
        assert_eq!(runs.get(), KEEPER_RETRIES.len(), "a branch that stays away");

        // A change that already waits runs the sync itself.
        runs.set(0);
        let _waiting = reserve(&key, Instant::now() + EDIT_DELAY).expect("a new wait");
        retry_until_refreshed(&key, || {
            runs.set(runs.get() + 1);
            std::future::ready(true)
        })
        .await;
        assert_eq!(runs.get(), 0);
    }

    /// A change due later joins the waiting sync without delaying it.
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
