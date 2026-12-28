//! Failed sign-ins counted per account, whichever client they come from.
//!
//! The per-client counts in [`OperatorAuthState`](crate::auth::OperatorAuthState)
//! stop one address from trying many passwords. They cannot stop guesses at
//! one account that are spread over many addresses, so each account also has
//! a count of its own for each step of signing in ([`SignInStep`]).
//!
//! An account's lockout doubles each time it is reached again, up to
//! [`MAX_LOCKOUT`], and the count is kept until a success or
//! [`SIGN_IN_QUIET_PERIOD`] without a miss. Six-digit codes need that: at a fixed
//! lockout of a minute, someone who knows the password would find a valid
//! code within weeks.
//!
//! A count anyone can add to is also a way to lock somebody out. A client
//! that has completed a sign-in to the account before therefore keeps a
//! count of its own, which strangers' misses do not touch.
//!
//! Counts, known clients and used authenticator codes are kept in the library
//! database ([`bookclerk_library::SignInCount`]), so all hosts of one library
//! share them and a restart keeps them. When the database cannot count an
//! attempt, the attempt is refused ([`AccountRefusal::Unavailable`]). When it
//! fails to take an attempt back that was never checked, the host keeps
//! trying in the background, so a fault does not leave the account locked.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bookclerk_library::master_key::{require_master_key, MasterKey};
use bookclerk_library::token_hash::sign_in_throttle_tag;
use bookclerk_library::{
    LibraryStore, SignInAccountKey, SignInClientKey, SignInCount, SignInCountKey, SignInWithdrawal,
    SIGN_IN_QUIET_PERIOD,
};
use chrono::{DateTime, Utc};
use tokio::sync::{Mutex, MutexGuard, Semaphore};
use tracing::{debug, warn};

/// Longest an account stays locked, however often the lockout is reached
/// (a longer configured first lockout is kept as it is).
pub const MAX_LOCKOUT: Duration = Duration::from_secs(60 * 60);

/// Counts shared by all login names that belong to nobody, and as many again
/// by all integration accounts, so made-up names cannot fill the database.
const NAME_SLOTS: u64 = 4096;

/// Locks that make attempts on this host take turns, spread over accounts.
const TURNS: usize = 64;

/// Times an attempt is counted again because another host changed the count
/// meanwhile. Attempts on one host take turns, so only other hosts can.
const MAX_COUNT_TRIES: usize = 16;

/// Attempts one host tries to take back in the background at once. Only a
/// database that fails between two statements leaves one, so this many mean
/// that it is not coming back soon.
const MAX_PENDING_WITHDRAWALS: usize = 256;

/// Wait before the first background try to take an attempt back; it doubles
/// up to [`LONGEST_WITHDRAWAL_WAIT`].
const FIRST_WITHDRAWAL_WAIT: Duration = Duration::from_secs(1);

/// Longest wait between two background tries to take an attempt back.
const LONGEST_WITHDRAWAL_WAIT: Duration = Duration::from_secs(60);

/// Names one run of a client's count, from its first miss until it is
/// cleared or starts over. An attempt withdrawn late then leaves a newer run
/// alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CountRun(u64);

impl CountRun {
    /// A run no count had before in this process.
    pub(crate) fn next() -> Self {
        /// Runs handed out so far.
        static RUNS: AtomicU64 = AtomicU64::new(0);
        Self(RUNS.fetch_add(1, Ordering::Relaxed))
    }
}

/// The account a sign-in attempt names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInAccount<'a> {
    /// A first-party user, by `users.id`.
    User(i64),
    /// A login name or email nobody has, as typed. It is counted like a
    /// real account, so a lockout does not tell which names exist.
    Unknown(&'a str),
    /// An account of another system, checked by the integration for it. Only
    /// that system knows whether the account exists.
    Integration {
        /// The integration's id.
        provider: &'a str,
        /// The name typed for the account.
        username: &'a str,
    },
}

/// The step of signing in whose misses count together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SignInStep {
    /// The password of a password sign-in by login name (or by the username
    /// of an integration, or a name nobody has).
    Password,
    /// The password of a password sign-in by email address. It is counted
    /// apart from [`Self::Password`], as two names nobody has are, so a
    /// lockout does not tell which address belongs to which login name.
    PasswordByEmail,
    /// The authenticator code that follows a right password.
    SecondFactor,
    /// The code or recovery code that finishes a password reset. It is
    /// apart from [`Self::SecondFactor`] so that someone who knows the old
    /// password cannot keep the account's owner from resetting it.
    ResetSecondFactor,
}

impl SignInStep {
    /// The step's name in the security audit log.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Password | Self::PasswordByEmail => "password",
            Self::SecondFactor => "second_factor",
            Self::ResetSecondFactor => "reset_second_factor",
        }
    }

    /// The step's name in the database, one for each count.
    const fn stored(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::PasswordByEmail => "password_by_email",
            Self::SecondFactor => "second_factor",
            Self::ResetSecondFactor => "reset_second_factor",
        }
    }
}

/// Why an attempt was not let through. It must not be checked then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountRefusal {
    /// The account is locked for this much longer (at least a second).
    Locked(Duration),
    /// The library database could not count the attempt.
    Unavailable,
}

/// Lockout limits, from `[daemon.auth]`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// Misses before each lockout (at least 1).
    pub(crate) max_failures: u32,
    /// Length of the first lockout.
    pub(crate) first_lockout: Duration,
}

impl Limits {
    /// How long the lockout is that follows `lockouts` earlier ones: each is
    /// twice the last.
    fn lockout_after(self, lockouts: u32) -> Duration {
        let factor = 1_u32.checked_shl(lockouts).unwrap_or(u32::MAX);
        self.first_lockout
            .saturating_mul(factor)
            .min(MAX_LOCKOUT.max(self.first_lockout))
    }
}

/// An admitted attempt. It is already counted as a miss: settle it as
/// succeeded or withdrawn, or leave it counted.
#[derive(Debug)]
#[must_use = "an attempt stays counted as a miss until it is settled"]
pub struct AccountAttempt {
    /// The count it went to.
    key: SignInCountKey,
    /// The step it is for.
    step: SignInStep,
    /// The run of the count it was added to.
    run: String,
    /// The lockout it started, when it reached the cap.
    lockout: Option<Duration>,
}

impl AccountAttempt {
    /// The lockout this attempt starts unless it succeeds or is withdrawn;
    /// `None` below the cap.
    #[must_use]
    pub const fn lockout(&self) -> Option<Duration> {
        self.lockout
    }
}

/// Counts sign-in attempts per account in the library database.
#[derive(Debug)]
pub(crate) struct AccountThrottle {
    /// Attempts at one account on this host take turns, so a burst does not
    /// spend its tries on overtaking itself. The database alone keeps the
    /// counts right.
    turns: Vec<Mutex<()>>,
    /// Spreads accounts over [`Self::turns`].
    spread: RandomState,
    /// Attempts that may still wait to be taken back in the background.
    withdrawals: Arc<Semaphore>,
}

impl Default for AccountThrottle {
    fn default() -> Self {
        Self {
            turns: std::iter::repeat_with(Mutex::default).take(TURNS).collect(),
            spread: RandomState::new(),
            withdrawals: Arc::new(Semaphore::new(MAX_PENDING_WITHDRAWALS)),
        }
    }
}

impl AccountThrottle {
    /// Counts an attempt before anything is verified, so attempts made at
    /// once cannot all pass the cap.
    ///
    /// # Arguments
    ///
    /// * `library` - The library that keeps the counts.
    /// * `limits` - The configured lockout.
    /// * `account` - The account the attempt names.
    /// * `step` - The step it is for.
    /// * `client` - The client's throttle key.
    /// * `now` - The current time.
    ///
    /// # Errors
    ///
    /// Returns the time left while the account is locked, or that the
    /// library could not count the attempt; it must not be checked then.
    pub(crate) async fn begin(
        &self,
        library: &LibraryStore,
        limits: Limits,
        account: SignInAccount<'_>,
        step: SignInStep,
        client: &str,
        now: DateTime<Utc>,
    ) -> Result<AccountAttempt, AccountRefusal> {
        let unavailable = |err: bookclerk_library::LibraryError| {
            warn!(error = %err, "a sign-in attempt could not be counted");
            AccountRefusal::Unavailable
        };
        let dek = require_master_key(None).map_err(|err| {
            warn!(error = %err, "a sign-in attempt could not be counted");
            AccountRefusal::Unavailable
        })?;
        let account = account_key(&dek, account);
        let _turn = self.turn(&account).await;
        let client = client_key(&dek, client);
        let known = library
            .knows_sign_in_client(&account, &client, now)
            .await
            .map_err(unavailable)?;
        let key = SignInCountKey {
            account,
            step: step.stored(),
            known_client: known.then_some(client),
        };
        let admitted = |key, next: SignInCount, lockout| AccountAttempt {
            key,
            step,
            run: next.run,
            lockout,
        };
        // A write whose answer was lost, with the lockout it starts. It may
        // be stored; the next read tells.
        let mut lost: Option<(SignInCount, Option<Duration>)> = None;
        for _ in 0..MAX_COUNT_TRIES {
            let read = match library.sign_in_count(&key).await {
                Ok(read) => read,
                Err(err) => {
                    if let Some((next, _)) = lost {
                        let which = SignInWithdrawal::IfLast(next.revision);
                        self.withdraw_later(library, key, which, new_id());
                    }
                    return Err(unavailable(err));
                }
            };
            let stored = read.as_ref().map(|read| &read.revision);
            if let Some((next, lockout)) = lost.take_if(|(next, _)| Some(&next.revision) == stored)
            {
                return Ok(admitted(key, next, lockout));
            }
            let (next, lockout) =
                count_attempt(read.as_ref(), limits, now).map_err(AccountRefusal::Locked)?;
            match library
                .store_sign_in_count(&key, read.as_ref(), &next)
                .await
            {
                Ok(true) => return Ok(admitted(key, next, lockout)),
                Ok(false) => {}
                Err(err) if lost.is_some() => {
                    let which = SignInWithdrawal::IfLast(next.revision);
                    self.withdraw_later(library, key, which, new_id());
                    return Err(unavailable(err));
                }
                Err(err) => {
                    warn!(error = %err, "counting a sign-in attempt got no answer; checking");
                    lost = Some((next, lockout));
                }
            }
        }
        warn!("a sign-in attempt could not be counted: other hosts kept changing the count");
        Err(AccountRefusal::Unavailable)
    }

    /// Clears the count `attempt` went to: what it presented was right. A
    /// right password clears both password counts. When that fails, the
    /// attempt alone is taken back in the background.
    pub(crate) async fn succeed(&self, library: &LibraryStore, attempt: &AccountAttempt) {
        let mut keys = vec![attempt.key.clone()];
        let other = match attempt.step {
            SignInStep::Password => Some(SignInStep::PasswordByEmail),
            SignInStep::PasswordByEmail => Some(SignInStep::Password),
            SignInStep::SecondFactor | SignInStep::ResetSecondFactor => None,
        };
        keys.extend(other.map(|step| SignInCountKey {
            step: step.stored(),
            ..attempt.key.clone()
        }));
        if let Err(err) = library.clear_sign_in_counts(&keys).await {
            warn!(error = %err, "a sign-in count could not be cleared");
            let which = SignInWithdrawal::OfRun(attempt.run.clone());
            self.withdraw_later(library, attempt.key.clone(), which, new_id());
        }
    }

    /// Takes `attempt` out of its count: a fault kept it from being checked.
    /// Does nothing once that count was cleared. When that fails, it is
    /// tried again in the background.
    ///
    /// A lockout running now ends too, whichever attempt started it. Nothing
    /// is counted during a lockout, so every attempt in the count was needed
    /// to reach it.
    pub(crate) async fn withdraw(&self, library: &LibraryStore, attempt: &AccountAttempt) {
        let which = SignInWithdrawal::OfRun(attempt.run.clone());
        let withdrawal = new_id();
        let withdrawn = library
            .withdraw_sign_in_attempt(&attempt.key, &which, &withdrawal)
            .await;
        if let Err(err) = withdrawn {
            warn!(error = %err, "a sign-in attempt could not be taken back; trying again later");
            self.withdraw_later(library, attempt.key.clone(), which, withdrawal);
        }
    }

    /// Keeps trying to take an attempt back until the library answers, or
    /// until the longest lockout it could have started is over. A restart
    /// gives up on it.
    ///
    /// # Arguments
    ///
    /// * `library` - The library that keeps the count.
    /// * `key` - The count the attempt went to.
    /// * `which` - The attempt.
    /// * `withdrawal` - The id of this withdrawal, the same for every try.
    fn withdraw_later(
        &self,
        library: &LibraryStore,
        key: SignInCountKey,
        which: SignInWithdrawal,
        withdrawal: String,
    ) {
        let Ok(permit) = Arc::clone(&self.withdrawals).try_acquire_owned() else {
            warn!("too many sign-in attempts wait to be taken back; one stays counted");
            return;
        };
        let library = library.clone();
        bookclerk_config::task::spawn(async move {
            let _permit = permit;
            let mut wait = FIRST_WITHDRAWAL_WAIT;
            let mut waited = Duration::ZERO;
            while waited < MAX_LOCKOUT {
                tokio::time::sleep(wait).await;
                waited += wait;
                wait = (wait * 2).min(LONGEST_WITHDRAWAL_WAIT);
                let withdrawn = library
                    .withdraw_sign_in_attempt(&key, &which, &withdrawal)
                    .await;
                match withdrawn {
                    Ok(()) => return,
                    Err(err) => {
                        debug!(error = %err, "a sign-in attempt could still not be taken back");
                    }
                }
            }
            warn!("a sign-in attempt that was never checked stays counted");
        });
    }

    /// Remembers that `client` completed a sign-in to `account`. A failure
    /// is logged; the client then shares the strangers' count.
    pub(crate) async fn remember_client(
        &self,
        library: &LibraryStore,
        account: SignInAccount<'_>,
        client: &str,
        now: DateTime<Utc>,
    ) {
        let remembered = async {
            let dek = require_master_key(None)?;
            library
                .remember_sign_in_client(
                    &account_key(&dek, account),
                    &client_key(&dek, client),
                    now,
                )
                .await
        };
        if let Err(err) = remembered.await {
            warn!(error = %err, "a signed-in client could not be remembered");
        }
    }

    /// Waits for this host's turn to count an attempt at `account`.
    async fn turn(&self, account: &SignInAccountKey) -> MutexGuard<'_, ()> {
        let turns = self.turns.len() as u64;
        let index = usize::try_from(self.spread.hash_one(account) % turns).unwrap_or(0);
        self.turns[index].lock().await
    }
}

/// A random id for a run, a write or a withdrawal.
fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// What a count becomes when an attempt is added to it at `now`.
///
/// The hosts of a library may be configured with different caps, so a
/// lockout starts once the misses since the last one reach the cap of the
/// host that counts, not at a multiple of it that another host may skip.
///
/// Their clocks may differ too. A lockout that seems to last longer than it
/// was made for still holds, or asking a host whose clock is behind would
/// end it. Only one that is off by more than [`SIGN_IN_QUIET_PERIOD`] was
/// written by a clock that is plainly wrong; the account is not kept locked
/// until then.
///
/// # Arguments
///
/// * `count` - The count as read; `None` when nothing is counted.
/// * `limits` - The configured lockout.
/// * `now` - The current time.
///
/// # Returns
///
/// The next count and the lockout it starts, if any.
///
/// # Errors
///
/// Returns the time left (at least a second) while the count is locked.
fn count_attempt(
    count: Option<&SignInCount>,
    limits: Limits,
    now: DateTime<Utc>,
) -> Result<(SignInCount, Option<Duration>), Duration> {
    let live = count.filter(|count| now - count.last_attempt < SIGN_IN_QUIET_PERIOD);
    let (run, before, lockouts) = match (live, count.and_then(|count| count.locked_until)) {
        (_, Some(until)) if until > now && !is_implausible(count, until, now) => {
            let left = (until - now).to_std().unwrap_or_default();
            return Err(left.max(Duration::from_secs(1)));
        }
        (Some(count), Some(_)) => (new_id(), 0, count.lockouts.saturating_add(1)),
        (Some(count), None) => (count.run.clone(), count.failures, count.lockouts),
        (None, _) => (new_id(), 0, 0),
    };
    let failures = before.saturating_add(1);
    let lockout = (failures >= limits.max_failures.max(1)).then(|| limits.lockout_after(lockouts));
    let locked_until = lockout.map(|lockout| {
        chrono::Duration::from_std(lockout)
            .ok()
            .and_then(|lockout| now.checked_add_signed(lockout))
            .unwrap_or(DateTime::<Utc>::MAX_UTC)
    });
    let next = SignInCount {
        run,
        revision: new_id(),
        failures,
        lockouts,
        last_attempt: now,
        locked_until,
    };
    Ok((next, lockout))
}

/// Whether the clock that wrote `count`'s lockout was more than
/// [`SIGN_IN_QUIET_PERIOD`] ahead of `now`.
fn is_implausible(count: Option<&SignInCount>, until: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    count.is_some_and(|count| until - now > (until - count.last_attempt) + SIGN_IN_QUIET_PERIOD)
}

/// The account `account` counts for in the database.
///
/// Names share slots by a keyed hash, so nobody outside can tell which names
/// share one. An integration's system may fold names more than the library
/// does, so its names are lowercased fully; see [`fold_unknown`] for the
/// others.
fn account_key(dek: &MasterKey, account: SignInAccount<'_>) -> SignInAccountKey {
    let slot = |parts: &[&str]| {
        let [a, b, c, d, e, f, g, h, ..] = sign_in_throttle_tag(dek, parts);
        u64::from_be_bytes([a, b, c, d, e, f, g, h]) % NAME_SLOTS
    };
    match account {
        SignInAccount::User(id) => SignInAccountKey::user(id),
        SignInAccount::Unknown(name) => {
            SignInAccountKey::name_slot(slot(&["name", &fold_unknown(name)]))
        }
        SignInAccount::Integration { provider, username } => {
            let username = username.trim().to_lowercase();
            SignInAccountKey::integration_slot(slot(&["integration", provider, &username]))
        }
    }
}

/// The client `client` as the database names it.
fn client_key(dek: &MasterKey, client: &str) -> SignInClientKey {
    SignInClientKey::from_tag(sign_in_throttle_tag(dek, &["client", client]))
}

/// Makes an authenticator code that was used up usable again
/// ([`LibraryStore::release_sign_in_code_step`]), when what it was for could
/// not be completed. A failure is logged; the next code works in any case.
pub async fn release_code_step(library: &LibraryStore, user_id: i64, step: u64) {
    if let Err(err) = library.release_sign_in_code_step(user_id, step).await {
        warn!(user_id, error = %err, "an authenticator code could not be released");
    }
}

/// `name`, which nobody has, folded exactly as the library folds login names
/// and email addresses (trimmed, ASCII letters lowercased). Folding more
/// would let one name lock another only when nobody has the other.
fn fold_unknown(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use bookclerk_db_testkit_store::{Profile, TestDatabase};

    use super::*;
    use crate::test_support::{ensure_process_dek, process_dek_lock};

    /// The shipped defaults.
    const LIMITS: Limits = Limits {
        max_failures: 5,
        first_lockout: Duration::from_secs(60),
    };
    const USER: SignInAccount<'static> = SignInAccount::User(7);

    /// A time to count from.
    fn start() -> DateTime<Utc> {
        DateTime::from_timestamp(1_798_000_000, 0).expect("in range")
    }

    /// An empty library, and hosts that count attempts in it.
    struct Fixture {
        library: LibraryStore,
        /// The host the plain helpers count on.
        host: AccountThrottle,
        /// Another host of the same library.
        other: AccountThrottle,
        /// Keeps the master key as it is while the test runs.
        _dek: tokio::sync::MutexGuard<'static, ()>,
    }

    impl Fixture {
        async fn new() -> Self {
            let dek = process_dek_lock().await;
            ensure_process_dek();
            let library = LibraryStore::from_connection(
                bookclerk_plugin_database_sqlite::open_memory()
                    .await
                    .expect("sqlite memory"),
            );
            Self {
                library,
                host: AccountThrottle::default(),
                other: AccountThrottle::default(),
                _dek: dek,
            }
        }

        async fn begin(
            &self,
            step: SignInStep,
            client: &str,
            now: DateTime<Utc>,
        ) -> Result<AccountAttempt, AccountRefusal> {
            self.host
                .begin(&self.library, LIMITS, USER, step, client, now)
                .await
        }

        /// Misses `count` times in a row, on both hosts in turn, and
        /// answers the last one's lockout.
        async fn miss(
            &self,
            step: SignInStep,
            client: &str,
            count: u32,
            now: DateTime<Utc>,
        ) -> Option<Duration> {
            let mut last = None;
            for i in 0..count {
                let host = if i % 2 == 0 { &self.host } else { &self.other };
                last = host
                    .begin(&self.library, LIMITS, USER, step, client, now)
                    .await
                    .expect("admitted")
                    .lockout();
            }
            last
        }

        async fn locked(&self, step: SignInStep, client: &str, now: DateTime<Utc>) -> bool {
            matches!(
                self.begin(step, client, now).await,
                Err(AccountRefusal::Locked(_))
            )
        }
    }

    #[tokio::test]
    async fn lockouts_double_up_to_the_longest() {
        let on = Fixture::new().await;
        let step = SignInStep::SecondFactor;
        let mut now = start();
        for minutes in [1, 2, 4, 8, 16, 32, 60, 60, 60] {
            let lockout = Duration::from_secs(minutes * 60);
            assert_eq!(on.miss(step, "a", 5, now).await, Some(lockout));
            let left = on.begin(step, "b", now).await.expect_err("locked for all");
            assert_eq!(left, AccountRefusal::Locked(lockout));
            now += lockout;
        }
        // A huge count neither overflows nor shortens the lockout.
        assert_eq!(LIMITS.lockout_after(u32::MAX), MAX_LOCKOUT);
        // A longer configured lockout is not cut.
        let long = Limits {
            max_failures: 1,
            first_lockout: MAX_LOCKOUT * 2,
        };
        assert_eq!(long.lockout_after(0), MAX_LOCKOUT * 2);
        // Nor does one no clock can reach fail.
        let endless = Limits {
            max_failures: 1,
            first_lockout: Duration::MAX,
        };
        let (count, _) = count_attempt(None, endless, now).expect("counted");
        assert!(count_attempt(Some(&count), endless, now).is_err());
    }

    /// Pausing just under the cap must not start the count over.
    #[tokio::test]
    async fn misses_add_up_until_the_quiet_period_is_over() {
        let on = Fixture::new().await;
        let step = SignInStep::Password;
        assert_eq!(on.miss(step, "a", 4, start()).await, None);
        let later = start() + SIGN_IN_QUIET_PERIOD - chrono::Duration::seconds(1);
        assert!(on.miss(step, "a", 1, later).await.is_some());
        let quiet = later + SIGN_IN_QUIET_PERIOD;
        assert_eq!(on.miss(step, "a", 4, quiet).await, None);
    }

    /// Asking a host whose clock is behind must not end a lockout; one
    /// written by a clock that is days ahead must not last that long.
    #[test]
    fn a_lockout_holds_when_clocks_differ() {
        let one = Limits {
            max_failures: 1,
            ..LIMITS
        };
        let (count, lockout) = count_attempt(None, one, start()).expect("counted");
        assert_eq!(lockout, Some(LIMITS.first_lockout));
        let left = |secs| {
            let now = start() + chrono::Duration::seconds(secs);
            count_attempt(Some(&count), one, now).err()
        };
        assert_eq!(left(0), Some(Duration::from_secs(60)));
        assert_eq!(left(59), Some(Duration::from_secs(1)));
        assert_eq!(left(60), None);
        assert_eq!(left(-90), Some(Duration::from_secs(150)));
        assert_eq!(left(-14 * 3600), Some(Duration::from_secs(14 * 3600 + 60)));
        assert_eq!(left(-25 * 3600), None);
    }

    /// Hosts with different caps lock at the lower one at the latest when it
    /// is that host's turn, whatever order the guesses take.
    #[test]
    fn hosts_with_different_caps_cannot_be_played_off() {
        let cap = |max_failures| Limits {
            max_failures,
            ..LIMITS
        };
        let mut count = None;
        // Multiples of three go to the host with five, and the other way
        // round.
        let mut locked_at = None;
        for guess in 1..=15_u32 {
            let limits = if guess.is_multiple_of(3) {
                cap(5)
            } else {
                cap(3)
            };
            let (next, lockout) =
                count_attempt(count.as_ref(), limits, start()).expect("not locked yet");
            if lockout.is_some() {
                locked_at = Some(guess);
                break;
            }
            count = Some(next);
        }
        assert_eq!(locked_at, Some(4));
    }

    /// Attempts that begin at once on several hosts are all counted.
    #[tokio::test]
    async fn attempts_at_once_are_held_to_the_cap() {
        let on = Fixture::new().await;
        let step = SignInStep::Password;
        let mut attempts = Vec::new();
        for i in 0..20 {
            let host = if i % 2 == 0 { &on.host } else { &on.other };
            attempts.push(host.begin(&on.library, LIMITS, USER, step, "a", start()));
        }
        let admitted = futures::future::join_all(attempts).await;
        assert_eq!(admitted.iter().filter(|begun| begun.is_ok()).count(), 5);
        assert!(!admitted
            .iter()
            .any(|begun| matches!(begun, Err(AccountRefusal::Unavailable))));
    }

    /// The library tells `K` (Kelvin sign) from `k`, so the count must too.
    #[test]
    fn unknown_names_are_folded_as_the_library_folds_them() {
        // Compared before they are spread over the slots, which two names may
        // share by chance.
        assert_eq!(fold_unknown(" FRANK "), "frank");
        assert_ne!(fold_unknown("fran\u{212A}"), "frank");
        let dek = MasterKey::from_test_bytes(std::array::from_fn(|i| i.to_le_bytes()[0]));
        let account = |name| account_key(&dek, SignInAccount::Unknown(name));
        assert_eq!(account(" FRANK "), account("frank"));
    }

    #[tokio::test]
    async fn a_right_password_clears_both_password_counts() {
        let on = Fixture::new().await;
        let now = start();
        on.miss(SignInStep::PasswordByEmail, "a", 4, now).await;
        let right = on
            .begin(SignInStep::Password, "a", now)
            .await
            .expect("admitted");
        on.host.succeed(&on.library, &right).await;
        let after = on.miss(SignInStep::PasswordByEmail, "a", 4, now).await;
        assert_eq!(after, None);
    }

    #[tokio::test]
    async fn success_clears_and_a_fault_takes_back_one_attempt() {
        let on = Fixture::new().await;
        let now = start();
        let step = SignInStep::Password;
        on.miss(step, "a", 4, now).await;
        let fifth = on.begin(step, "a", now).await.expect("fifth");
        assert!(fifth.lockout().is_some());
        on.host.withdraw(&on.library, &fifth).await;
        let again = on.begin(step, "a", now).await.expect("again");
        assert!(again.lockout().is_some(), "four misses still count");
        on.host.succeed(&on.library, &again).await;
        assert_eq!(on.miss(step, "a", 4, now).await, None);
    }

    /// An attempt that began before a success and faults after it must not
    /// take back a miss counted since.
    #[tokio::test]
    async fn a_late_withdrawal_leaves_a_newer_count_alone() {
        let on = Fixture::new().await;
        let now = start();
        let step = SignInStep::Password;
        let old = on.begin(step, "a", now).await.expect("old");
        let right = on.begin(step, "a", now).await.expect("right");
        on.host.succeed(&on.library, &right).await;
        assert!(on.miss(step, "a", 5, now).await.is_some());
        on.host.withdraw(&on.library, &old).await;
        assert!(on.locked(step, "a", now).await);
    }

    /// Four misses do not lock, whichever of five attempts turned out to be
    /// a fault.
    #[tokio::test]
    async fn withdrawing_any_counted_attempt_ends_the_lockout_it_led_to() {
        let on = Fixture::new().await;
        let now = start();
        let step = SignInStep::Password;
        on.miss(step, "a", 3, now).await;
        let fourth = on.begin(step, "a", now).await.expect("fourth");
        assert!(on.miss(step, "a", 1, now).await.is_some());
        assert!(on.locked(step, "a", now).await);
        on.host.withdraw(&on.library, &fourth).await;
        let next = on.begin(step, "a", now).await.expect("next");
        assert!(next.lockout().is_some(), "the four misses still count");
    }

    #[tokio::test]
    async fn a_known_client_is_not_locked_by_strangers() {
        let on = Fixture::new().await;
        let now = start();
        let step = SignInStep::Password;
        on.other
            .remember_client(&on.library, USER, "home", now)
            .await;
        on.miss(step, "stranger", 5, now).await;
        let home = on.begin(step, "home", now).await.expect("home");
        on.host.succeed(&on.library, &home).await;
        // Its success does not reset the strangers' count.
        assert!(on.locked(step, "other", now).await);
        // It has a cap of its own.
        on.miss(step, "home", 5, now).await;
        assert!(on.locked(step, "home", now).await);
    }

    #[tokio::test]
    async fn steps_count_apart() {
        let on = Fixture::new().await;
        let now = start();
        let steps = [
            SignInStep::Password,
            SignInStep::PasswordByEmail,
            SignInStep::SecondFactor,
            SignInStep::ResetSecondFactor,
        ];
        for step in steps {
            assert!(!on.locked(step, "a", now).await, "{step:?}");
            assert!(on.miss(step, "a", 4, now).await.is_some(), "{step:?}");
        }
    }

    /// An integration's names, another integration's and the library's own
    /// count apart, each in a limited number of slots.
    #[test]
    fn names_share_a_limited_number_of_slots() {
        let dek = MasterKey::from_test_bytes(std::array::from_fn(|i| i.to_le_bytes()[0]));
        let door = |username| {
            let provider = "door";
            account_key(&dek, SignInAccount::Integration { provider, username })
        };
        assert_eq!(door(" Dana"), door("dana"));
        let own = |name: &str| account_key(&dek, SignInAccount::Unknown(name));
        assert_ne!(door("dana"), own("dana"));
        let slots: std::collections::HashSet<_> =
            (0..20_000).map(|i| own(&format!("name-{i}"))).collect();
        assert!(slots.len() <= usize::try_from(NAME_SLOTS).expect("small"));
    }

    /// The database holds no client address.
    #[test]
    fn a_client_is_stored_as_a_keyed_hash() {
        let dek = MasterKey::from_test_bytes(std::array::from_fn(|i| i.to_le_bytes()[0]));
        let stored = format!("{:?}", client_key(&dek, "203.0.113.7"));
        assert!(!stored.contains("203.0.113.7"), "{stored}");
        assert_ne!(
            client_key(&dek, "203.0.113.7"),
            client_key(&dek, "203.0.113.8")
        );
    }

    /// Without the library no attempt can be counted, so none is let
    /// through.
    #[tokio::test]
    async fn an_attempt_that_cannot_be_counted_is_refused() {
        use sea_orm::ConnectionTrait as _;

        let on = Fixture::new().await;
        on.library
            .db()
            .execute_unprepared("DROP TABLE sign_in_counts")
            .await
            .expect("dropped");
        let refused = on.begin(SignInStep::Password, "a", start()).await;
        assert!(matches!(refused, Err(AccountRefusal::Unavailable)));
    }

    /// A library whose next writes can be made to fail, and what counts
    /// attempts in it.
    async fn faulty() -> (TestDatabase, AccountThrottle) {
        ensure_process_dek();
        let db = TestDatabase::open(Profile::FirstParty)
            .await
            .expect("library");
        (db, AccountThrottle::default())
    }

    /// The misses stored for the password of [`USER`], and whether they lock
    /// it.
    async fn stored(db: &TestDatabase) -> (u32, bool) {
        let key = SignInCountKey {
            account: SignInAccountKey::user(7),
            step: SignInStep::Password.stored(),
            known_client: None,
        };
        let count = db.store().sign_in_count(&key).await.expect("read");
        count.map_or((0, false), |count| {
            (count.failures, count.locked_until.is_some())
        })
    }

    /// Waits until the background withdrawals left `expected`.
    async fn settles_at(db: &TestDatabase, expected: (u32, bool)) {
        for _ in 0..200 {
            if stored(db).await == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(stored(db).await, expected);
    }

    /// An attempt whose count was stored although the answer was lost is
    /// counted once and let through.
    #[tokio::test]
    async fn a_lost_answer_does_not_count_an_attempt_twice() {
        let _dek = process_dek_lock().await;
        let (db, host) = faulty().await;
        let step = SignInStep::Password;
        let begin = || host.begin(db.store(), LIMITS, USER, step, "a", start());
        for misses in 1..=3 {
            let _ = begin().await.expect("counted");
            assert_eq!(stored(&db).await, (misses, false));
        }
        db.lose_next_replies(1);
        let fourth = begin().await.expect("counted");
        assert_eq!(fourth.lockout(), None);
        assert_eq!(stored(&db).await, (4, false));
        // Nothing was stored this time, so it is counted again.
        db.lock_next_requests(1);
        assert!(begin().await.expect("counted").lockout().is_some());
        assert_eq!(stored(&db).await, (5, true));
    }

    /// An attempt refused because the library failed is not left counted,
    /// nor is the account left locked by it.
    #[tokio::test]
    async fn an_unchecked_attempt_is_taken_back_when_the_library_recovers() {
        let _dek = process_dek_lock().await;
        let (db, host) = faulty().await;
        let step = SignInStep::Password;
        let begin = || host.begin(db.store(), LIMITS, USER, step, "a", start());
        for _ in 0..4 {
            let _ = begin().await.expect("counted");
        }
        // The first write is refused; the second is stored, unanswered.
        db.lock_next_requests(1);
        db.lose_next_replies(1);
        assert!(matches!(begin().await, Err(AccountRefusal::Unavailable)));
        assert_eq!(stored(&db).await, (5, true));
        settles_at(&db, (4, false)).await;

        let fifth = begin().await.expect("counted");
        db.lock_next_requests(1);
        host.withdraw(db.store(), &fifth).await;
        assert_eq!(stored(&db).await, (5, true));
        settles_at(&db, (4, false)).await;

        // A withdrawal that was stored, unanswered, takes one attempt back.
        let fifth = begin().await.expect("counted");
        db.lose_next_replies(1);
        host.withdraw(db.store(), &fifth).await;
        tokio::time::sleep(FIRST_WITHDRAWAL_WAIT * 2).await;
        assert_eq!(stored(&db).await, (4, false));
    }
}
