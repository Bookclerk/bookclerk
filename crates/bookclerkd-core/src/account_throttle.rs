//! Failed sign-ins counted per account, whichever client they come from.
//!
//! The per-client counts in [`OperatorAuthState`](crate::auth::OperatorAuthState)
//! stop one address from trying many passwords. They cannot stop guesses at
//! one account that are spread over many addresses, so each account also has
//! a count of its own for each step of signing in ([`SignInStep`]).
//!
//! An account's lockout doubles each time it is reached again, up to
//! [`MAX_LOCKOUT`], and the count is kept until a success or
//! [`QUIET_PERIOD`] without a miss. Six-digit codes need that: at a fixed
//! lockout of a minute, someone who knows the password would find a valid
//! code within weeks.
//!
//! A count anyone can add to is also a way to lock somebody out. A client
//! that has completed a sign-in to the account before therefore keeps a
//! count of its own, which strangers' misses do not touch.
//!
//! Everything is in memory: a restart forgets the counts and the known
//! clients.

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::BuildHasher as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Longest an account stays locked, however often the lockout is reached
/// (a longer configured first lockout is kept as it is).
pub const MAX_LOCKOUT: Duration = Duration::from_secs(60 * 60);

/// How long after its last miss an account's count is forgotten.
pub const QUIET_PERIOD: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a client stays known to an account after its last completed
/// sign-in.
const KNOWN_CLIENT_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Most clients remembered for one account; the one unused longest goes
/// first.
const MAX_KNOWN_CLIENTS: usize = 32;

/// Counts shared by all login names that belong to nobody, and as many again
/// by all integration accounts, so made-up names cannot fill the memory.
const NAME_SLOTS: u64 = 4096;

/// Names one run of a count, from its first miss until it is cleared or
/// starts over. An attempt withdrawn late then leaves a newer run alone. A
/// right answer clears the count whichever run it is in.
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
    /// The lockout that starts when the count reaches `failures`, if any:
    /// one starts at every multiple of the cap, each twice the last.
    fn lockout_at(self, failures: u32) -> Option<Duration> {
        let max = self.max_failures.max(1);
        if failures == 0 || !failures.is_multiple_of(max) {
            return None;
        }
        let doublings = failures / max - 1;
        let factor = 1_u32.checked_shl(doublings).unwrap_or(u32::MAX);
        Some(
            self.first_lockout
                .saturating_mul(factor)
                .min(MAX_LOCKOUT.max(self.first_lockout)),
        )
    }
}

/// Whose count a bucket holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Holder {
    /// A first-party user, by `users.id`.
    User(i64),
    /// One of the [`NAME_SLOTS`] shared by names nobody has.
    Unknown(u64),
    /// One of the [`NAME_SLOTS`] shared by integration accounts.
    Integration(u64),
}

/// Which count an attempt goes to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BucketKey {
    /// The account the attempt names.
    holder: Holder,
    /// The step the attempt is for.
    step: SignInStep,
    /// The client, when the account knows it; `None` is the count all
    /// other clients share.
    known_client: Option<String>,
}

/// Consecutive misses of one [`BucketKey`].
#[derive(Debug)]
struct Bucket {
    /// Which run of the count this is.
    run: CountRun,
    /// Attempts counted since the last success.
    failures: u32,
    /// When the last of them was counted.
    last_attempt: Instant,
    /// When the current lockout ends, when there is one.
    locked_until: Option<Instant>,
}

/// An admitted attempt. It is already counted as a miss: settle it as
/// succeeded or withdrawn, or leave it counted.
#[derive(Debug)]
#[must_use = "an attempt stays counted as a miss until it is settled"]
pub struct AccountAttempt {
    /// The count it went to.
    key: BucketKey,
    /// The run of the count it was added to.
    run: CountRun,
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

/// The per-account counts and the clients each account knows.
#[derive(Debug, Default)]
pub(crate) struct AccountThrottle {
    /// Keys the hash that spreads names over the shared slots, so nobody
    /// outside can tell which names share one.
    slots: RandomState,
    /// Misses by account, step and known client.
    buckets: HashMap<BucketKey, Bucket>,
    /// Clients that completed a sign-in, by account, with when they last did.
    known_clients: HashMap<Holder, HashMap<String, Instant>>,
    /// The time step of the last authenticator code accepted, by user id.
    code_steps: HashMap<i64, u64>,
}

impl AccountThrottle {
    /// Counts an attempt before anything is verified, so attempts made at
    /// once cannot all pass the cap.
    ///
    /// # Arguments
    ///
    /// * `limits` - The configured lockout.
    /// * `account` - The account the attempt names.
    /// * `step` - The step it is for.
    /// * `client` - The client's throttle key.
    /// * `now` - The current time.
    ///
    /// # Errors
    ///
    /// Returns the time left (at least a second) while the account is
    /// locked; the attempt is not counted then and must not be checked.
    pub(crate) fn begin(
        &mut self,
        limits: Limits,
        account: SignInAccount<'_>,
        step: SignInStep,
        client: &str,
        now: Instant,
    ) -> Result<AccountAttempt, Duration> {
        self.prune(now);
        let holder = self.holder(account);
        let known_client = self.known_client(holder, client, now);
        let key = BucketKey {
            holder,
            step,
            known_client,
        };
        let bucket = self.buckets.entry(key.clone()).or_insert_with(|| Bucket {
            run: CountRun::next(),
            failures: 0,
            last_attempt: now,
            locked_until: None,
        });
        if let Some(until) = bucket.locked_until.filter(|until| now < *until) {
            return Err((until - now).max(Duration::from_secs(1)));
        }
        bucket.failures = bucket.failures.saturating_add(1);
        bucket.last_attempt = now;
        let lockout = limits.lockout_at(bucket.failures);
        bucket.locked_until = lockout.map(|lockout| now + lockout);
        let run = bucket.run;
        Ok(AccountAttempt { key, run, lockout })
    }

    /// Clears the count `attempt` went to: what it presented was right. A
    /// right password clears both password counts.
    pub(crate) fn succeed(&mut self, attempt: &AccountAttempt) {
        self.buckets.remove(&attempt.key);
        let other = match attempt.key.step {
            SignInStep::Password => SignInStep::PasswordByEmail,
            SignInStep::PasswordByEmail => SignInStep::Password,
            SignInStep::SecondFactor | SignInStep::ResetSecondFactor => return,
        };
        self.buckets.remove(&BucketKey {
            step: other,
            ..attempt.key.clone()
        });
    }

    /// Takes `attempt` out of its count: a fault kept it from being checked.
    /// Does nothing once that count was cleared.
    ///
    /// A lockout running now ends too, whichever attempt started it. Nothing
    /// is counted during a lockout, so every attempt in the count was needed
    /// to reach it.
    pub(crate) fn withdraw(&mut self, attempt: &AccountAttempt) {
        let Some(bucket) = self.buckets.get_mut(&attempt.key) else {
            return;
        };
        if bucket.run != attempt.run {
            return;
        }
        bucket.failures = bucket.failures.saturating_sub(1);
        bucket.locked_until = None;
        if bucket.failures == 0 {
            self.buckets.remove(&attempt.key);
        }
    }

    /// Whether an authenticator code of time step `step` is new for
    /// `user_id`; it is then used up, with every earlier one.
    pub(crate) fn use_code_step(&mut self, user_id: i64, step: u64) -> bool {
        match self.code_steps.get(&user_id) {
            Some(last) if step <= *last => false,
            Some(_) | None => {
                self.code_steps.insert(user_id, step);
                true
            }
        }
    }

    /// Makes the code of time step `step`, the last one `user_id` used,
    /// usable again: what it was for failed. Earlier codes stay used up.
    pub(crate) fn release_code_step(&mut self, user_id: i64, step: u64) {
        if let Some(last) = self.code_steps.get_mut(&user_id) {
            if *last == step {
                *last = step.saturating_sub(1);
            }
        }
    }

    /// Remembers that `client` completed a sign-in to `account`.
    pub(crate) fn remember_client(
        &mut self,
        account: SignInAccount<'_>,
        client: &str,
        now: Instant,
    ) {
        let holder = self.holder(account);
        let clients = self.known_clients.entry(holder).or_default();
        clients.insert(client.to_string(), now);
        if clients.len() > MAX_KNOWN_CLIENTS {
            let oldest = clients
                .iter()
                .min_by_key(|(_, last)| **last)
                .map(|(client, _)| client.clone());
            if let Some(oldest) = oldest {
                clients.remove(&oldest);
            }
        }
    }

    /// Forgets every count and known client of `user_id`.
    pub(crate) fn forget_user(&mut self, user_id: i64) {
        self.buckets
            .retain(|key, _| key.holder != Holder::User(user_id));
        self.known_clients.remove(&Holder::User(user_id));
    }

    /// Whose count `account` goes to.
    ///
    /// An integration's system may fold names more than the library does, so
    /// its names are lowercased fully; see [`fold_unknown`] for the others.
    fn holder(&self, account: SignInAccount<'_>) -> Holder {
        let slot =
            |provider: &str, name: String| self.slots.hash_one((provider, name)) % NAME_SLOTS;
        match account {
            SignInAccount::User(id) => Holder::User(id),
            SignInAccount::Unknown(name) => Holder::Unknown(slot("", fold_unknown(name))),
            SignInAccount::Integration { provider, username } => {
                Holder::Integration(slot(provider, username.trim().to_lowercase()))
            }
        }
    }

    /// `client` when `holder` knows it.
    fn known_client(&self, holder: Holder, client: &str, now: Instant) -> Option<String> {
        self.known_clients
            .get(&holder)?
            .get(client)
            .filter(|last| now.saturating_duration_since(**last) < KNOWN_CLIENT_TTL)
            .map(|_| client.to_string())
    }

    /// Drops counts whose lockout is over and quiet period has passed, and
    /// clients unused for too long.
    fn prune(&mut self, now: Instant) {
        self.buckets.retain(|_, bucket| {
            bucket.locked_until.is_some_and(|until| now < until)
                || now.saturating_duration_since(bucket.last_attempt) < QUIET_PERIOD
        });
        self.known_clients.retain(|_, clients| {
            clients.retain(|_, last| now.saturating_duration_since(*last) < KNOWN_CLIENT_TTL);
            !clients.is_empty()
        });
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
    use super::*;

    /// The shipped defaults.
    const LIMITS: Limits = Limits {
        max_failures: 5,
        first_lockout: Duration::from_secs(60),
    };
    const USER: SignInAccount<'static> = SignInAccount::User(7);

    /// Misses `count` times in a row and answers the last one's lockout.
    fn miss(
        throttle: &mut AccountThrottle,
        step: SignInStep,
        client: &str,
        count: u32,
        now: Instant,
    ) -> Option<Duration> {
        let mut last = None;
        for _ in 0..count {
            last = throttle
                .begin(LIMITS, USER, step, client, now)
                .expect("admitted")
                .lockout();
        }
        last
    }

    #[test]
    fn lockouts_double_up_to_the_longest() {
        let mut throttle = AccountThrottle::default();
        let mut now = Instant::now();
        for minutes in [1, 2, 4, 8, 16, 32, 60, 60, 60] {
            let lockout = Duration::from_secs(minutes * 60);
            let started = miss(&mut throttle, SignInStep::SecondFactor, "a", 5, now);
            assert_eq!(started, Some(lockout));
            let left = throttle
                .begin(LIMITS, USER, SignInStep::SecondFactor, "b", now)
                .expect_err("locked for every client");
            assert_eq!(left, lockout);
            now += lockout;
        }
        // A huge count neither overflows nor shortens the lockout.
        assert_eq!(LIMITS.lockout_at(u32::MAX), Some(MAX_LOCKOUT));
        // A longer configured lockout is not cut.
        let long = Limits {
            max_failures: 1,
            first_lockout: MAX_LOCKOUT * 2,
        };
        assert_eq!(long.lockout_at(1), Some(MAX_LOCKOUT * 2));
    }

    /// Pausing just under the cap must not start the count over.
    #[test]
    fn misses_add_up_until_the_quiet_period_is_over() {
        let mut throttle = AccountThrottle::default();
        let start = Instant::now();
        assert_eq!(
            miss(&mut throttle, SignInStep::Password, "a", 4, start),
            None
        );
        let later = start + QUIET_PERIOD - Duration::from_secs(1);
        assert!(miss(&mut throttle, SignInStep::Password, "a", 1, later).is_some());
        let quiet = later + QUIET_PERIOD;
        assert_eq!(
            miss(&mut throttle, SignInStep::Password, "a", 4, quiet),
            None
        );
    }

    /// The library tells `K` (Kelvin sign) from `k`, so the count must too.
    #[test]
    fn unknown_names_are_folded_as_the_library_folds_them() {
        // Compared before they are spread over the slots, which two names may
        // share by chance.
        assert_eq!(fold_unknown(" FRANK "), "frank");
        assert_ne!(fold_unknown("fran\u{212A}"), "frank");
        let throttle = AccountThrottle::default();
        let holder = |name| throttle.holder(SignInAccount::Unknown(name));
        assert_eq!(holder(" FRANK "), holder("frank"));
    }

    #[test]
    fn a_right_password_clears_both_password_counts() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        miss(&mut throttle, SignInStep::PasswordByEmail, "a", 4, now);
        let right = throttle
            .begin(LIMITS, USER, SignInStep::Password, "a", now)
            .expect("admitted");
        throttle.succeed(&right);
        assert_eq!(
            miss(&mut throttle, SignInStep::PasswordByEmail, "a", 4, now),
            None
        );
    }

    #[test]
    fn a_released_code_works_again_but_older_ones_do_not() {
        let mut throttle = AccountThrottle::default();
        assert!(throttle.use_code_step(7, 100));
        assert!(!throttle.use_code_step(7, 100));
        throttle.release_code_step(7, 100);
        assert!(!throttle.use_code_step(7, 99));
        assert!(throttle.use_code_step(7, 100));
        assert!(throttle.use_code_step(7, 101));
        // A newer code was used meanwhile, so the older one stays used up.
        throttle.release_code_step(7, 100);
        assert!(!throttle.use_code_step(7, 101));
    }

    #[test]
    fn success_clears_and_a_fault_takes_back_one_attempt() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        let step = SignInStep::Password;
        miss(&mut throttle, step, "a", 4, now);
        let fifth = throttle.begin(LIMITS, USER, step, "a", now).expect("fifth");
        assert!(fifth.lockout().is_some());
        throttle.withdraw(&fifth);
        let again = throttle.begin(LIMITS, USER, step, "a", now).expect("again");
        assert!(again.lockout().is_some(), "four misses still count");
        throttle.succeed(&again);
        assert_eq!(miss(&mut throttle, step, "a", 4, now), None);
        // Withdrawing after the count was cleared changes nothing.
        throttle.forget_user(7);
        throttle.withdraw(&again);
        assert!(throttle.buckets.is_empty());
    }

    /// An attempt that began before a success and faults after it must not
    /// take back a miss counted since.
    #[test]
    fn a_late_withdrawal_leaves_a_newer_count_alone() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        let step = SignInStep::Password;
        let old = throttle.begin(LIMITS, USER, step, "a", now).expect("old");
        let right = throttle.begin(LIMITS, USER, step, "a", now).expect("right");
        throttle.succeed(&right);
        assert!(miss(&mut throttle, step, "a", 5, now).is_some());
        throttle.withdraw(&old);
        assert!(throttle.begin(LIMITS, USER, step, "a", now).is_err());
    }

    /// Four misses do not lock, whichever of five attempts turned out to be
    /// a fault.
    #[test]
    fn withdrawing_any_counted_attempt_ends_the_lockout_it_led_to() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        let step = SignInStep::Password;
        miss(&mut throttle, step, "a", 3, now);
        let fourth = throttle
            .begin(LIMITS, USER, step, "a", now)
            .expect("fourth");
        assert!(miss(&mut throttle, step, "a", 1, now).is_some());
        assert!(throttle.begin(LIMITS, USER, step, "a", now).is_err());
        throttle.withdraw(&fourth);
        let next = throttle.begin(LIMITS, USER, step, "a", now).expect("next");
        assert!(next.lockout().is_some(), "the four misses still count");
    }

    #[test]
    fn a_known_client_is_not_locked_by_strangers() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        let step = SignInStep::Password;
        throttle.remember_client(USER, "home", now);
        miss(&mut throttle, step, "stranger", 5, now);
        let home = throttle
            .begin(LIMITS, USER, step, "home", now)
            .expect("home");
        throttle.succeed(&home);
        // Its success does not reset the strangers' count.
        assert!(throttle.begin(LIMITS, USER, step, "other", now).is_err());
        // It has a cap of its own.
        miss(&mut throttle, step, "home", 5, now);
        assert!(throttle.begin(LIMITS, USER, step, "home", now).is_err());
        // It is known to that account only, and for a limited time.
        assert_eq!(throttle.known_client(Holder::User(8), "home", now), None);
        assert_eq!(
            throttle.known_client(Holder::User(7), "home", now + KNOWN_CLIENT_TTL),
            None
        );
    }

    #[test]
    fn steps_count_apart_and_forgetting_a_user_clears_them_all() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        let steps = [
            SignInStep::Password,
            SignInStep::SecondFactor,
            SignInStep::ResetSecondFactor,
        ];
        for step in steps {
            assert!(miss(&mut throttle, step, "a", 5, now).is_some(), "{step:?}");
        }
        throttle.forget_user(8);
        assert_eq!(throttle.buckets.len(), 3);
        throttle.forget_user(7);
        assert!(throttle.buckets.is_empty());
    }

    #[test]
    fn a_code_is_accepted_once() {
        let mut throttle = AccountThrottle::default();
        assert!(throttle.use_code_step(7, 100));
        assert!(!throttle.use_code_step(7, 100), "the same code again");
        assert!(!throttle.use_code_step(7, 99), "an older code");
        assert!(throttle.use_code_step(7, 101));
        assert!(throttle.use_code_step(8, 100), "another user");
    }

    /// An integration's names, another integration's and the library's own
    /// count apart.
    #[test]
    fn integration_accounts_count_apart() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        let step = SignInStep::Password;
        let door = |username| SignInAccount::Integration {
            provider: "door",
            username,
        };
        for _ in 0..5 {
            let _ = throttle.begin(LIMITS, door("Dana"), step, "a", now);
        }
        assert!(throttle
            .begin(LIMITS, door(" dana"), step, "b", now)
            .is_err());
        let own = SignInAccount::Unknown("dana");
        assert!(throttle.begin(LIMITS, own, step, "b", now).is_ok());
        assert_ne!(throttle.holder(door("dana")), throttle.holder(own));
    }

    #[test]
    fn memory_is_bounded() {
        let mut throttle = AccountThrottle::default();
        let now = Instant::now();
        for i in 0..20_000 {
            let name = format!("name-{i}");
            let _ = throttle.begin(
                LIMITS,
                SignInAccount::Unknown(&name),
                SignInStep::Password,
                "a",
                now,
            );
        }
        let slots = usize::try_from(NAME_SLOTS).expect("small");
        assert!(throttle.buckets.len() <= slots);
        for i in 0..100_u64 {
            throttle.remember_client(USER, &format!("client-{i}"), now + Duration::from_secs(i));
        }
        assert_eq!(
            throttle.known_clients[&Holder::User(7)].len(),
            MAX_KNOWN_CLIENTS
        );
        assert!(throttle.known_clients[&Holder::User(7)].contains_key("client-99"));
        assert!(!throttle.known_clients[&Holder::User(7)].contains_key("client-0"));
        throttle.prune(now + KNOWN_CLIENT_TTL * 2);
        assert!(throttle.buckets.is_empty() && throttle.known_clients.is_empty());
    }
}
