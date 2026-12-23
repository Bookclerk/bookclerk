//! A branch keeping its person's single-keeper store accounts fresh in the
//! libraries it shares them with ("one refresh keeper" in the library
//! catalog network ADR; [`bookclerk_control_plane::apply_keeper_update`]
//! is the library's side).
//!
//! Each link runs one [`SignInPusher`]. A pass reads the accounts this
//! install shares with that library (`account_shares`, peer
//! `link:<library>`), keeps those whose storefront is not shareable, and
//! for each whose sign-in here differs from the one last pushed there
//! sends it up the link (`accounts.update`) with a revision above the last
//! one sent ([`bookclerk_control_plane::KeptShare::next_revision`]). The library applies it
//! only when it is newer than the last one it applied, so a push that is
//! retried, or overtaken by a newer one, changes nothing there. A push the
//! library does not take from this branch yet (`not_shared`, such as one
//! that overtook its offer) is sent again on the next pass.
//!
//! Before it looks for newer sign-ins, a pass refreshes each kept account
//! ahead of expiry ([`SignInPusher::refresh_ahead`]): it asks the
//! storefront to refresh the sign-in when its access token expires within
//! [`REFRESH_AHEAD`] (`ContentSource.refreshCredentials`), so the library
//! gets the new sign-in before the old one lapses. The library never
//! refreshes a kept account itself: when one of its own calls finds the
//! sign-in expired anyway (this branch was offline), it marks the account,
//! and the pass reads the marks (`accounts.refresh_requests`) and refreshes
//! those at once. No lock or check-in is needed: whichever comes first, the
//! next push carries the refreshed sign-in, and the library applies only
//! sign-ins newer than the last.
//!
//! A sign-in is told apart by a fingerprint of the account's secrets here
//! ([`bookclerk_control_plane::SignIn`]): a sign-in in Accounts, a
//! refresh a storefront handed back, or a sign-in that arrived from the
//! library at join all change it, even two writes in one millisecond or
//! one whose clock went back. A push the library answers `stale` (it
//! already holds that revision, as after a lost answer) uses the revision
//! up but leaves the sign-in unsent, so the next pass sends it above it.
//!
//! The first push of an account can meet a refresh the library saved after
//! it sent the account here: the library then answers `reconcile` with its
//! own sign-in instead of applying the push
//! ([`bookclerk_control_plane::keeper_reconcile`]). When this
//! install's copy is still the one the library sent, it takes the
//! library's sign-in and pushes that back, which the library applies;
//! otherwise its own sign-in is newer, and it pushes it again with
//! `keeps_own`.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bookclerk_control_plane::{
    accounts_to_carry_where, adopt_library_sign_in, kept_shares, load_library_link,
    record_pushed_revision, sign_in_revision, still_as_received, KeptShare,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_client::{HostClientHandle, OwnerCallError, SignInPushed};
use bookclerk_node_proto::KeeperOutcome;
use tokio::sync::watch;

use crate::api::AppState;

/// How often a link's pusher looks for newer sign-ins while connected.
pub const PUSH_POLL: Duration = Duration::from_secs(60);

/// Longest one push may wait for the library's answer.
const PUSH_TIMEOUT: Duration = Duration::from_secs(30);

/// How long before its access token expires a kept sign-in is refreshed.
pub const REFRESH_AHEAD: Duration = Duration::from_secs(30 * 60);

/// How often a kept account whose storefront does not say when its token
/// expires (or that could not be refreshed) is asked again.
const REFRESH_RECHECK: Duration = Duration::from_secs(15 * 60);

/// Longest one refresh may take.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(60);

/// When each kept account (plugin key, account id) is next due a
/// refresh check; an account not listed is due now.
#[derive(Debug, Default)]
pub struct RefreshSchedule {
    /// When each account is next due.
    due: Mutex<HashMap<(String, String), Instant>>,
    /// Refreshes that outlived [`REFRESH_TIMEOUT`] and still run: the
    /// storefront may already be renewing the token at the store, so the
    /// task finishes and stores the result, and no second refresh of that
    /// account starts until it has.
    running: Mutex<HashMap<(String, String), tokio::task::JoinHandle<()>>>,
    /// Until when an account whose last refresh failed is left alone, even
    /// when the library asks: its request stays pending until a push
    /// applies, and must not turn into a retry every pass. Shared with a
    /// refresh left running, which records its own outcome when it ends.
    failed_until: Arc<FailedUntil>,
}

/// Until when each account whose last refresh failed is left alone.
type FailedUntil = Mutex<HashMap<(String, String), Instant>>;

/// Records a refresh's outcome in `failed`: a failure backs the account off
/// until `failed_until`, a success clears any backoff.
fn record_failure(failed: &FailedUntil, key: &(String, String), failed_until: Option<Instant>) {
    if let Ok(mut failed) = failed.lock() {
        match failed_until {
            Some(until) => {
                failed.insert(key.clone(), until);
            }
            None => {
                failed.remove(key);
            }
        }
    }
}

/// Closes a refresh's answer channel after its wait gave up and reads an
/// answer sent before the close.
///
/// After the close the refresh task's send fails, so it records its own
/// outcome; an answer that raced in before the close is returned here, so
/// no outcome is lost between the two.
///
/// # Returns
///
/// The answer sent before the close, or `None` when the task still runs.
fn last_answer<T>(answer: &mut tokio::sync::oneshot::Receiver<T>) -> Option<T> {
    answer.close();
    answer.try_recv().ok()
}

impl RefreshSchedule {
    /// True when the account is due a check at `now`.
    fn due(&self, key: &(String, String), now: Instant) -> bool {
        self.due
            .lock()
            .map_or(true, |due| due.get(key).is_none_or(|at| *at <= now))
    }

    /// Records when the account is next due.
    fn set(&self, key: (String, String), at: Instant) {
        if let Ok(mut due) = self.due.lock() {
            due.insert(key, at);
        }
    }

    /// True while the account's last refresh failed less than
    /// [`REFRESH_RECHECK`] ago.
    fn backing_off(&self, key: &(String, String), now: Instant) -> bool {
        self.failed_until
            .lock()
            .is_ok_and(|failed| failed.get(key).is_some_and(|until| *until > now))
    }

    /// Records the outcome of a refresh: a failure backs off until `until`,
    /// a success clears any backoff.
    fn record_outcome(&self, key: &(String, String), failed_until: Option<Instant>) {
        record_failure(&self.failed_until, key, failed_until);
    }

    /// True while an earlier refresh of the account still runs; forgets
    /// one that has finished.
    fn still_running(&self, key: &(String, String)) -> bool {
        let Ok(mut running) = self.running.lock() else {
            return false;
        };
        match running.get(key) {
            Some(task) if !task.is_finished() => true,
            Some(_) => {
                running.remove(key);
                false
            }
            None => false,
        }
    }

    /// Keeps a refresh that outlived its wait until it finishes.
    fn left_running(&self, key: (String, String), task: tokio::task::JoinHandle<()>) {
        if let Ok(mut running) = self.running.lock() {
            running.insert(key, task);
        }
    }
}

/// How waiting for one refresh ended.
enum RefreshWait {
    /// The storefront answered within the wait (or just as it ended).
    Answered(Result<Option<bookclerk_source::CredentialRefresh>, bookclerk_source::SourceError>),
    /// The wait gave up and the refresh is still running; it records its
    /// own outcome when it ends.
    StillRunning,
}

/// Refreshes a kept account's sign-in under its
/// [`bookclerk_plugin_host::RefreshLease`], held through reading, refreshing
/// and storing it: another link of this branch, or a scan or download here
/// that needs the account, waits and then reads the refreshed sign-in.
///
/// # Returns
///
/// What the refresh did. When another node is still refreshing after the
/// wait, nothing was done and the expiry is `0`, so the keeper looks again on
/// its next pass instead of backing off.
///
/// # Errors
///
/// As [`bookclerk_source::ContentSource::refresh_credentials`], or when the
/// lease cannot be read.
async fn refresh_under_lease(
    source: &dyn bookclerk_source::ContentSource,
    scope: &bookclerk_library::SourceScope,
    account_id: &str,
    within: Duration,
) -> Result<Option<bookclerk_source::CredentialRefresh>, bookclerk_source::SourceError> {
    let Some(lease) =
        bookclerk_plugin_host::RefreshLease::take(scope.store(), scope.plugin_key(), account_id)
            .await
            .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?
    else {
        return Ok(Some(bookclerk_source::CredentialRefresh {
            refreshed: false,
            valid_until_unix_ms: Some(0),
        }));
    };
    let refreshed = source.refresh_credentials(scope, account_id, within).await;
    lease.release().await;
    refreshed
}

/// Works out when to look at a kept account again after a refresh, and
/// what to record in its backoff, logging the result.
///
/// # Arguments
///
/// * `library_id` - the joined library, for the log lines.
/// * `key` - the account as `(plugin_key, account_id)`.
/// * `wanted` - whether the library asked for this refresh.
/// * `now` - when the refresh was started.
/// * `now_unix_ms` - the same moment as UTC Unix milliseconds.
/// * `waited` - how waiting for the refresh ended.
///
/// # Returns
///
/// The next check, and the backoff outcome to record: `Some(Some(until))`
/// after a failure, `Some(None)` after an answer, `None` while the refresh
/// is still running (it records its own outcome).
fn settle(
    library_id: &str,
    key: &(String, String),
    wanted: bool,
    now: Instant,
    now_unix_ms: u64,
    waited: RefreshWait,
) -> (Instant, Option<Option<Instant>>) {
    let (plugin_key, account_id) = (key.0.as_str(), key.1.as_str());
    match waited {
        RefreshWait::Answered(Ok(Some(done))) => {
            if done.refreshed {
                tracing::info!(
                    library_id,
                    plugin_key,
                    account_id,
                    asked = wanted,
                    "refreshed a kept store sign-in ahead of the library"
                );
            }
            (
                next_check(now, now_unix_ms, done.valid_until_unix_ms),
                Some(None),
            )
        }
        RefreshWait::Answered(Ok(None)) => (now + REFRESH_RECHECK, Some(None)),
        RefreshWait::Answered(Err(err)) => {
            tracing::warn!(
                library_id,
                plugin_key,
                account_id,
                error = %err,
                "could not refresh a kept store sign-in; trying again later"
            );
            let until = now + REFRESH_RECHECK;
            (until, Some(Some(until)))
        }
        RefreshWait::StillRunning => {
            tracing::warn!(
                library_id,
                plugin_key,
                account_id,
                "refreshing a kept store sign-in is taking long; its result is stored when it finishes"
            );
            (now + REFRESH_RECHECK, None)
        }
    }
}

/// When a kept account refreshed (or found fresh) at `now` is next due a
/// check: [`REFRESH_AHEAD`] before its token expires at `valid_until`
/// (UTC Unix ms), or [`REFRESH_RECHECK`] from now when the store did not
/// say, but never later than that recheck interval, and never sooner than
/// a minute, so a store that answers an expiry in the past is not asked
/// every pass.
fn next_check(now: Instant, now_unix_ms: u64, valid_until: Option<u64>) -> Instant {
    let ahead = u64::try_from(REFRESH_AHEAD.as_millis()).unwrap_or(u64::MAX);
    let wait = valid_until.map_or(REFRESH_RECHECK, |until| {
        Duration::from_millis(until.saturating_sub(ahead).saturating_sub(now_unix_ms))
    });
    now + wait.clamp(PUSH_POLL, REFRESH_RECHECK)
}

/// Pushes the person's newer single-keeper sign-ins up one link.
pub struct SignInPusher {
    /// Daemon state, for the plugins' credential declarations.
    pub state: Arc<AppState>,
    /// This install's library.
    pub library: LibraryStore,
    /// The library this link joined.
    pub library_id: String,
    /// The link's client.
    pub handle: HostClientHandle,
    /// When each kept account is next due a refresh check.
    pub schedule: RefreshSchedule,
}

/// What one pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PushPass {
    /// Sign-ins the library applied.
    pub applied: usize,
    /// Sign-ins the library already had; recorded so they are not sent
    /// again.
    pub settled: usize,
    /// Sign-ins the library does not take from this branch (it doesn't
    /// count this branch as the account's keeper there, at least not yet);
    /// sent again next pass, and not logged.
    pub not_kept: usize,
    /// Sign-ins that could not be sent this time; tried again next pass.
    pub retry: usize,
    /// First pushes the library answered with its own newer sign-in, which
    /// this install took in place of its unchanged copy.
    pub taken: usize,
}

impl SignInPusher {
    /// Runs passes until `shutdown` turns true: at once, on each new
    /// connection, and every [`PUSH_POLL`].
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut connections = self.handle.connections();
        loop {
            if *shutdown.borrow() {
                return;
            }
            if self.handle.is_connected() {
                match self.push_once().await {
                    Ok(pass) if pass.applied + pass.settled + pass.retry + pass.taken == 0 => {}
                    Ok(pass) => tracing::info!(
                        library_id = %self.library_id,
                        applied = pass.applied,
                        settled = pass.settled,
                        retry = pass.retry,
                        taken = pass.taken,
                        "pushed newer store sign-ins to the library"
                    ),
                    Err(err) => tracing::warn!(
                        library_id = %self.library_id,
                        error = %err,
                        "could not push store sign-ins to the library; retrying later"
                    ),
                }
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                changed = connections.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                () = tokio::time::sleep(PUSH_POLL) => {}
            }
        }
    }

    /// One pass over this link's kept accounts.
    ///
    /// # Errors
    ///
    /// Returns a read error from before any push.
    pub async fn push_once(&self) -> anyhow::Result<PushPass> {
        let mut pass = PushPass::default();
        let shares: Vec<_> = kept_shares(&self.library)
            .await?
            .into_iter()
            .filter(|share| share.library_id == self.library_id)
            .collect();
        if shares.is_empty() {
            return Ok(pass);
        }
        // Only the person this link joined for has accounts kept through it.
        let Some(person) = load_library_link(&self.library, &self.library_id)
            .await?
            .filter(|link| link.is_active())
            .and_then(|link| link.person_user_id)
        else {
            return Ok(pass);
        };
        let shareable =
            crate::node_api::branch::shareable_plugin_keys(&self.state, &self.library).await;
        let wanted = self.refreshes_wanted().await;
        for share in shares {
            if shareable.contains(&share.plugin_key) {
                continue;
            }
            let key = (share.plugin_key.clone(), share.account_id.clone());
            self.refresh_ahead(&key, wanted.contains(&key)).await;
            self.push_share(&share, person, &mut pass).await?;
        }
        Ok(pass)
    }

    /// Pushes one kept account's sign-in when it differs from the one last
    /// pushed, taking the library's newer sign-in or insisting on this
    /// one's when the library answers `reconcile`.
    ///
    /// # Errors
    ///
    /// Returns a read or write error here.
    async fn push_share(
        &self,
        share: &KeptShare,
        person: i64,
        pass: &mut PushPass,
    ) -> anyhow::Result<()> {
        let (plugin_key, account_id) = (share.plugin_key.as_str(), share.account_id.as_str());
        let Some(sign_in) = sign_in_revision(&self.library, plugin_key, account_id).await? else {
            return Ok(());
        };
        let Some(revision) = share.next_revision(&sign_in) else {
            return Ok(());
        };
        let keep = |key: &str, id: &str| key == plugin_key && id == account_id;
        let Some(account) = accounts_to_carry_where(&self.library, person, &keep)
            .await?
            .into_iter()
            .next()
        else {
            // No longer the person's, or no secret left: nothing to keep
            // fresh.
            return Ok(());
        };
        // Whether this install's copy is still the one the library sent,
        // read before the push so a sign-in made here meanwhile counts.
        let as_received =
            still_as_received(&self.library, plugin_key, account_id, &self.library_id).await?;
        match self.push(account.clone(), revision, false).await {
            Ok(SignInPushed {
                outcome: KeeperOutcome::Reconcile,
                library_sign_in: Some(theirs),
            }) => {
                if as_received
                    && adopt_library_sign_in(&self.library, &self.library_id, &theirs).await?
                {
                    pass.taken += 1;
                    // Pushed back, it matches the library's and is applied,
                    // so the library stops keeping the account itself.
                    let Some(taken) =
                        sign_in_revision(&self.library, plugin_key, account_id).await?
                    else {
                        return Ok(());
                    };
                    let Some(next) = share.next_revision(&taken) else {
                        return Ok(());
                    };
                    let answer = self.push(theirs, next, false).await;
                    self.settle(share, answer, next, taken.fingerprint, pass)
                        .await
                } else {
                    let answer = self.push(account, revision, true).await;
                    self.settle(share, answer, revision, sign_in.fingerprint, pass)
                        .await
                }
            }
            answer => {
                self.settle(share, answer, revision, sign_in.fingerprint, pass)
                    .await
            }
        }
    }

    /// One push, bounded by [`PUSH_TIMEOUT`].
    async fn push(
        &self,
        account: bookclerk_node_proto::CarriedAccount,
        revision: i64,
        keeps_own: bool,
    ) -> Result<SignInPushed, OwnerCallError> {
        tokio::time::timeout(
            PUSH_TIMEOUT,
            self.handle.push_sign_in(account, revision, keeps_own),
        )
        .await
        .unwrap_or(Err(OwnerCallError::Unavailable))
    }

    /// Records what the library did with a push of `revision` of the
    /// sign-in whose fingerprint is `fingerprint`, and counts it.
    ///
    /// # Errors
    ///
    /// Returns the write error.
    async fn settle(
        &self,
        share: &KeptShare,
        answer: Result<SignInPushed, OwnerCallError>,
        revision: i64,
        fingerprint: i64,
        pass: &mut PushPass,
    ) -> anyhow::Result<()> {
        let (plugin_key, account_id) = (share.plugin_key.as_str(), share.account_id.as_str());
        match answer.map(|answer| answer.outcome) {
            Ok(KeeperOutcome::Applied) => {
                record_pushed_revision(
                    &self.library,
                    plugin_key,
                    account_id,
                    &self.library_id,
                    revision,
                    fingerprint,
                )
                .await?;
                pass.applied += 1;
            }
            // The library already holds this revision or a newer one: an
            // earlier push it applied whose answer was lost, so this
            // sign-in may not be what it holds. The revision is used up,
            // but the sign-in stays unsent: the next pass sends it again
            // above it.
            Ok(KeeperOutcome::Stale) => {
                record_pushed_revision(
                    &self.library,
                    plugin_key,
                    account_id,
                    &self.library_id,
                    revision,
                    share.observed,
                )
                .await?;
                pass.settled += 1;
            }
            // Not (yet) this branch's to keep there: an offer still on its
            // way, or one retried later, may make it so. Not recorded,
            // so the next pass sends it again.
            Ok(KeeperOutcome::NotShared) => pass.not_kept += 1,
            // A second `reconcile` (the library refreshed again while this
            // push was on its way): not recorded, so the next pass decides
            // again.
            Ok(KeeperOutcome::Reconcile) => pass.retry += 1,
            Err(OwnerCallError::Refused(reason)) => {
                tracing::warn!(
                    library_id = %self.library_id,
                    %plugin_key,
                    %reason,
                    "the library refused a pushed sign-in"
                );
                pass.retry += 1;
            }
            Err(OwnerCallError::Lost | OwnerCallError::Unavailable) => pass.retry += 1,
        }
        Ok(())
    }

    /// The accounts the library asks this branch to refresh now
    /// (`accounts.refresh_requests`); empty when it cannot be asked, as
    /// the accounts are refreshed ahead of expiry anyway.
    pub async fn refreshes_wanted(&self) -> BTreeSet<(String, String)> {
        match tokio::time::timeout(PUSH_TIMEOUT, self.handle.refreshes_wanted()).await {
            Ok(Ok(accounts)) => accounts
                .into_iter()
                .map(|account| (account.plugin_key, account.account_id))
                .collect(),
            Ok(Err(OwnerCallError::Refused(reason))) => {
                tracing::debug!(library_id = %self.library_id, %reason, "the library did not list sign-ins to refresh");
                BTreeSet::new()
            }
            Ok(Err(OwnerCallError::Lost | OwnerCallError::Unavailable)) | Err(_) => BTreeSet::new(),
        }
    }

    /// Refreshes one kept account's sign-in here when it is due: always
    /// when the library asked (`wanted`), otherwise when its access token
    /// expires within [`REFRESH_AHEAD`]. The storefront stores what the
    /// store hands back, and the pass then pushes it. A storefront that
    /// cannot refresh on request is skipped; a failure is logged and the
    /// account is tried again after `REFRESH_RECHECK`.
    pub async fn refresh_ahead(&self, key: &(String, String), wanted: bool) {
        let now = Instant::now();
        if self.schedule.still_running(key)
            || self.schedule.backing_off(key, now)
            || (!wanted && !self.schedule.due(key, now))
        {
            return;
        }
        let (plugin_key, account_id) = (key.0.as_str(), key.1.as_str());
        let source = self
            .state
            .sources
            .read()
            .await
            .routed()
            .into_iter()
            .find(|source| source.plugin_key() == plugin_key);
        let Some(source) = source else {
            self.schedule.set(key.clone(), now + REFRESH_RECHECK);
            return;
        };
        let scope = bookclerk_source::source_scope(&self.library, source.as_ref());
        // The library found the sign-in expired: refresh whatever it says.
        let within = if wanted { Duration::MAX } else { REFRESH_AHEAD };
        // The refresh runs in its own task: a storefront busy with a long
        // download answers late, and by then it may have renewed the token
        // at the store, so the result must still be stored (the host saves
        // it inside `refresh_credentials`) even when this wait gives up.
        let (sender, answer) = tokio::sync::oneshot::channel();
        let account = account_id.to_owned();
        let failed_until = Arc::clone(&self.schedule.failed_until);
        let late_key = key.clone();
        let task = bookclerk_config::task::spawn(async move {
            let refreshed = refresh_under_lease(source.as_ref(), &scope, &account, within).await;
            // Nobody waits any more after a timeout: the result is already
            // stored, and a late failure still backs the account off.
            if let Err(late) = sender.send(refreshed) {
                let until = late.is_err().then(|| Instant::now() + REFRESH_RECHECK);
                record_failure(&failed_until, &late_key, until);
            }
        });
        let mut answer = answer;
        let waited = match tokio::time::timeout(REFRESH_TIMEOUT, &mut answer).await {
            Ok(Ok(refreshed)) => RefreshWait::Answered(refreshed),
            // The task ended without answering: it panicked.
            Ok(Err(_)) => RefreshWait::Answered(Err(bookclerk_source::SourceError::Other(
                anyhow::anyhow!("the refresh task ended without an answer"),
            ))),
            Err(_) => match last_answer(&mut answer) {
                Some(refreshed) => RefreshWait::Answered(refreshed),
                None => {
                    self.schedule.left_running(key.clone(), task);
                    RefreshWait::StillRunning
                }
            },
        };
        let now_unix_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
        let (next, outcome) = settle(&self.library_id, key, wanted, now, now_unix_ms, waited);
        self.schedule.set(key.clone(), next);
        if let Some(failed_until) = outcome {
            self.schedule.record_outcome(key, failed_until);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_sign_in_is_checked_ahead_of_expiry_within_bounds() {
        let now = Instant::now();
        let unix = 1_000_000_000_000_u64;
        let hour = 60 * 60 * 1000;
        // An hour left: checked 30 minutes before it lapses, capped at the
        // recheck interval.
        assert_eq!(
            next_check(now, unix, Some(unix + hour)),
            now + REFRESH_RECHECK
        );
        // 40 minutes left: checked in ten minutes.
        assert_eq!(
            next_check(now, unix, Some(unix + 40 * 60 * 1000)),
            now + Duration::from_secs(10 * 60)
        );
        // Already inside the window, or expired: not before the next pass.
        assert_eq!(next_check(now, unix, Some(unix + 60_000)), now + PUSH_POLL);
        assert_eq!(next_check(now, unix, Some(unix - hour)), now + PUSH_POLL);
        // No expiry said: the recheck interval.
        assert_eq!(next_check(now, unix, None), now + REFRESH_RECHECK);
    }

    #[test]
    fn a_failed_refresh_backs_off_even_when_asked_until_one_succeeds() {
        let schedule = RefreshSchedule::default();
        let key = ("p".to_string(), "a".to_string());
        let now = Instant::now();
        assert!(!schedule.backing_off(&key, now));
        schedule.record_outcome(&key, Some(now + REFRESH_RECHECK));
        assert!(schedule.backing_off(&key, now));
        assert!(!schedule.backing_off(&key, now + REFRESH_RECHECK));
        schedule.record_outcome(&key, None);
        assert!(!schedule.backing_off(&key, now));
    }

    #[tokio::test]
    async fn a_refresh_left_running_blocks_another_until_it_finishes() {
        let schedule = RefreshSchedule::default();
        let key = ("p".to_string(), "a".to_string());
        assert!(!schedule.still_running(&key));
        let (finish, finished) = tokio::sync::oneshot::channel::<()>();
        schedule.left_running(
            key.clone(),
            bookclerk_config::task::spawn(async move {
                let _ = finished.await;
            }),
        );
        assert!(schedule.still_running(&key));
        finish.send(()).unwrap();
        for _ in 0..100 {
            if !schedule.still_running(&key) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!schedule.still_running(&key));
        assert!(schedule.running.lock().unwrap().is_empty());
    }

    #[test]
    fn a_late_refresh_records_its_own_outcome_in_the_shared_backoff() {
        let schedule = RefreshSchedule::default();
        let key = ("p".to_string(), "a".to_string());
        let now = Instant::now();
        // What a refresh task left running holds and writes when it ends.
        let shared = Arc::clone(&schedule.failed_until);
        record_failure(&shared, &key, Some(now + REFRESH_RECHECK));
        assert!(schedule.backing_off(&key, now));
        assert!(!schedule.backing_off(&key, now + REFRESH_RECHECK));
        record_failure(&shared, &key, None);
        assert!(!schedule.backing_off(&key, now));
    }

    #[test]
    fn a_settled_refresh_sets_the_next_check_and_the_backoff() {
        let key = ("audible".to_owned(), "a1".to_owned());
        let now = Instant::now();
        let now_ms = 1_000_000;
        let refreshed = |valid| {
            RefreshWait::Answered(Ok(Some(bookclerk_source::CredentialRefresh {
                refreshed: true,
                valid_until_unix_ms: valid,
            })))
        };
        let (next, outcome) = settle("lib", &key, true, now, now_ms, refreshed(None));
        assert_eq!((next, outcome), (next_check(now, now_ms, None), Some(None)));
        let (next, outcome) = settle("lib", &key, false, now, now_ms, refreshed(Some(0)));
        assert_eq!(
            (next, outcome),
            (next_check(now, now_ms, Some(0)), Some(None))
        );
        let (next, outcome) = settle(
            "lib",
            &key,
            false,
            now,
            now_ms,
            RefreshWait::Answered(Ok(None)),
        );
        assert_eq!((next, outcome), (now + REFRESH_RECHECK, Some(None)));
        let failed = RefreshWait::Answered(Err(bookclerk_source::SourceError::Other(
            anyhow::anyhow!("no"),
        )));
        let (next, outcome) = settle("lib", &key, false, now, now_ms, failed);
        assert_eq!(
            (next, outcome),
            (now + REFRESH_RECHECK, Some(Some(now + REFRESH_RECHECK)))
        );
        let (next, outcome) = settle("lib", &key, false, now, now_ms, RefreshWait::StillRunning);
        assert_eq!((next, outcome), (now + REFRESH_RECHECK, None));
    }

    #[test]
    fn an_answer_racing_the_timeout_is_read_and_a_later_one_is_refused() {
        // Sent before the wait closed the channel: still read.
        let (sender, mut answer) = tokio::sync::oneshot::channel::<u8>();
        sender.send(1).unwrap();
        assert_eq!(last_answer(&mut answer), Some(1));
        // Sent after: the task's send fails, so it records its own outcome.
        let (sender, mut answer) = tokio::sync::oneshot::channel::<u8>();
        assert_eq!(last_answer(&mut answer), None);
        assert_eq!(sender.send(2), Err(2));
    }

    #[test]
    fn an_account_is_due_until_scheduled_and_again_once_its_time_passes() {
        let schedule = RefreshSchedule::default();
        let key = ("p".to_string(), "a".to_string());
        let now = Instant::now();
        assert!(schedule.due(&key, now));
        schedule.set(key.clone(), now + Duration::from_secs(60));
        assert!(!schedule.due(&key, now));
        assert!(schedule.due(&key, now + Duration::from_secs(60)));
    }

    /// A store whose refresh notes whether another node could take the
    /// account's lease meanwhile.
    #[derive(Debug, Default)]
    struct LeaseWatcher {
        /// Set when the refresh ran and the lease was held.
        held: std::sync::atomic::AtomicBool,
    }

    /// What every other call of [`LeaseWatcher`] answers.
    fn only_refreshes<T>() -> bookclerk_source::Result<T> {
        Err(bookclerk_source::SourceError::api("only refreshes"))
    }

    /// Takes the refresh lease of account `a1` as another node would.
    async fn lease_elsewhere(
        store: &LibraryStore,
    ) -> Option<bookclerk_control_plane::LibraryLease> {
        bookclerk_control_plane::acquire_lease(
            store,
            "account.refresh.local:watcher.a1",
            "another-node",
            Duration::from_secs(60),
        )
        .await
        .unwrap()
    }

    #[async_trait::async_trait]
    impl bookclerk_source::ContentSource for LeaseWatcher {
        fn id(&self) -> &str {
            "watcher"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "watcher",
                name: "Watcher",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            only_refreshes()
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            only_refreshes()
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            only_refreshes()
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            only_refreshes()
        }

        async fn refresh_credentials(
            &self,
            scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _within: Duration,
        ) -> bookclerk_source::Result<Option<bookclerk_source::CredentialRefresh>> {
            let held = lease_elsewhere(scope.store()).await.is_none();
            self.held.store(held, std::sync::atomic::Ordering::SeqCst);
            Ok(Some(bookclerk_source::CredentialRefresh {
                refreshed: true,
                valid_until_unix_ms: Some(7),
            }))
        }
    }

    #[tokio::test]
    async fn a_kept_sign_in_is_refreshed_under_its_lease_which_is_then_free() {
        let files = tempfile::tempdir().unwrap();
        let db = bookclerk_plugin_database_sqlite::open(&files.path().join("library.db"))
            .await
            .unwrap();
        bookclerk_library::apply_host_schema(&db).await.unwrap();
        let store = LibraryStore::from_connection(db);
        let scope = store.scope("local:watcher", "watcher");
        let source = LeaseWatcher::default();
        let done = refresh_under_lease(&source, &scope, "a1", REFRESH_AHEAD)
            .await
            .unwrap()
            .unwrap();
        assert!(done.refreshed);
        assert_eq!(done.valid_until_unix_ms, Some(7));
        assert!(source.held.load(std::sync::atomic::Ordering::SeqCst));
        assert!(lease_elsewhere(&store).await.is_some());
    }
}
