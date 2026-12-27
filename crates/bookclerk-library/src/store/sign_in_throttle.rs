//! What the sign-in throttle remembers: how often each account's sign-in
//! missed (`sign_in_counts`), the clients each account knows
//! (`sign_in_clients`) and the authenticator codes already used
//! (`sign_in_code_steps`). Every host of the library reads and writes the
//! same rows, so guesses spread over hosts add up.
//!
//! These are the reads and writes only; `bookclerkd-core`'s
//! `account_throttle` decides when a lockout starts and how long it lasts.
//!
//! A count is written by compare-and-swap: the `UPDATE` names the revision
//! the caller read, so two hosts that count at once can never write the same
//! number twice. When the answer to a write is lost, the revision also tells
//! whether it was stored. Every write is one atomic host
//! batch through the canonical SQL-v1 contract, which has no
//! `ON CONFLICT … DO UPDATE`, hence `UPDATE` then `INSERT OR IGNORE`.

use bookclerk_plugin_abi::TypedDbStatement;
use chrono::{DateTime, Duration, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::LibraryStore;
use crate::entities::{sign_in_clients, sign_in_counts};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// How long after its last miss an account's count is forgotten.
pub const SIGN_IN_QUIET_PERIOD: Duration = Duration::hours(24);

/// How long a client stays known to an account after its last completed
/// sign-in.
pub const SIGN_IN_CLIENT_TTL: Duration = Duration::days(30);

/// Most clients remembered for one account; the one unused longest goes
/// first.
pub const MAX_SIGN_IN_CLIENTS: i64 = 32;

/// Times a withdrawal is tried again because another host changed the count
/// meanwhile.
const MAX_WITHDRAWAL_TRIES: usize = 16;

/// The account a count or a known client belongs to, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SignInAccountKey(String);

impl SignInAccountKey {
    /// A first-party user, by `users.id`. Ids are never given out twice, so
    /// rows left by a deleted user meet nobody.
    #[must_use]
    pub fn user(user_id: i64) -> Self {
        Self(sign_in_counts::user_account(user_id))
    }

    /// One of a fixed number of slots that login names nobody has share.
    #[must_use]
    pub fn name_slot(slot: u64) -> Self {
        Self(format!("name:{slot}"))
    }

    /// One of a fixed number of slots that integration accounts share.
    #[must_use]
    pub fn integration_slot(slot: u64) -> Self {
        Self(format!("integration:{slot}"))
    }

    /// The key as the `account` columns store it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A client's address as stored: a keyed hash, never the address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SignInClientKey(String);

impl SignInClientKey {
    /// Wraps the client's hash from
    /// [`crate::token_hash::sign_in_throttle_tag`].
    #[must_use]
    pub fn from_tag(tag: [u8; 32]) -> Self {
        Self(hex::encode(tag))
    }
}

/// Which count an attempt goes to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SignInCountKey {
    /// The account the attempt names.
    pub account: SignInAccountKey,
    /// The stored name of the step the attempt is for.
    pub step: &'static str,
    /// The client, when the account knows it; `None` is the count all other
    /// clients share.
    pub known_client: Option<SignInClientKey>,
}

impl SignInCountKey {
    /// The key's `client` column.
    fn client(&self) -> &str {
        self.known_client.as_ref().map_or("", |client| &client.0)
    }

    /// The primary key's binds, in column order.
    fn binds(&self) -> [bookclerk_plugin_abi::DbValue; 3] {
        [
            batch::text(self.account.as_str()),
            batch::text(self.step),
            batch::text(self.client()),
        ]
    }

    /// The statement that deletes this count.
    fn delete(&self) -> TypedDbStatement {
        batch::exec(
            "DELETE FROM sign_in_counts WHERE account = ? AND step = ? AND client = ?",
            self.binds().to_vec(),
        )
    }
}

/// Consecutive misses of one [`SignInCountKey`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInCount {
    /// Random id of this run of the count. Failures that start over get a
    /// new one, so an attempt withdrawn late leaves the newer run alone.
    pub run: String,
    /// Random id of the write that stored this count.
    pub revision: String,
    /// Attempts counted in this run: since the last lockout ended.
    pub failures: u32,
    /// Lockouts that ended before this run. The next one is longer for each.
    pub lockouts: u32,
    /// When the last of them was counted.
    pub last_attempt: DateTime<Utc>,
    /// When the current lockout ends, when there is one.
    pub locked_until: Option<DateTime<Utc>>,
}

/// The attempt [`LibraryStore::withdraw_sign_in_attempt`] takes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInWithdrawal {
    /// One that was counted in this run.
    OfRun(String),
    /// The one a write with this revision counted, if it was stored and is
    /// still the last write. For a write whose answer was lost.
    IfLast(String),
}

/// Unix milliseconds as a time; a value no clock can reach is the epoch.
fn at_ms(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or(DateTime::UNIX_EPOCH)
}

/// An authenticator time step as the database stores it.
fn step_int(step: u64) -> Result<i64> {
    i64::try_from(step)
        .map_err(|_| LibraryError::Invalid("the authenticator time step is out of range".into()))
}

impl LibraryStore {
    /// Runs `statements` as one atomic batch of the sign-in throttle.
    async fn sign_in_batch(
        &self,
        statements: Vec<TypedDbStatement>,
    ) -> Result<bookclerk_plugin_abi::ExecuteReply> {
        let operation_id = format!("sign-in-throttle-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await
    }

    /// Whether `account` knows `client`: it completed a sign-in within
    /// [`SIGN_IN_CLIENT_TTL`] before `now`.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn knows_sign_in_client(
        &self,
        account: &SignInAccountKey,
        client: &SignInClientKey,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let row = sign_in_clients::Entity::find()
            .filter(sign_in_clients::Column::Account.eq(account.as_str()))
            .filter(sign_in_clients::Column::Client.eq(client.0.as_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.is_some_and(|row| now - at_ms(row.last_used_ms) < SIGN_IN_CLIENT_TTL))
    }

    /// Reads the count of `key`, over or not; `None` when nothing is
    /// counted.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`] when the read fails.
    pub async fn sign_in_count(&self, key: &SignInCountKey) -> Result<Option<SignInCount>> {
        let row = sign_in_counts::Entity::find()
            .filter(sign_in_counts::Column::Account.eq(key.account.as_str()))
            .filter(sign_in_counts::Column::Step.eq(key.step))
            .filter(sign_in_counts::Column::Client.eq(key.client()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.map(|row| SignInCount {
            run: row.run,
            revision: row.revision,
            failures: u32::try_from(row.failures).unwrap_or(u32::MAX),
            lockouts: u32::try_from(row.lockouts).unwrap_or(u32::MAX),
            last_attempt: at_ms(row.last_attempt_ms),
            locked_until: row.locked_until_ms.map(at_ms),
        }))
    }

    /// Replaces the count of `key` by `next`, unless it changed since
    /// `read` was read.
    ///
    /// # Arguments
    ///
    /// * `key` - Which count.
    /// * `read` - The count [`Self::sign_in_count`] answered.
    /// * `next` - The count to store.
    ///
    /// # Returns
    ///
    /// Whether it was stored; false when the caller must read again.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails; the count may be stored all
    /// the same when its answer was lost. [`Self::sign_in_count`] then
    /// answers `next`'s revision.
    pub async fn store_sign_in_count(
        &self,
        key: &SignInCountKey,
        read: Option<&SignInCount>,
        next: &SignInCount,
    ) -> Result<bool> {
        let values = [
            batch::text(&next.run),
            batch::text(&next.revision),
            batch::int(i64::from(next.failures)),
            batch::int(i64::from(next.lockouts)),
            batch::int(next.last_attempt.timestamp_millis()),
            batch::int_opt(next.locked_until.map(|until| until.timestamp_millis())),
        ];
        let write = match read {
            Some(read) => batch::exec(
                "UPDATE sign_in_counts SET run = ?, revision = ?, failures = ?, lockouts = ?, \
                 last_attempt_ms = ?, locked_until_ms = ? \
                 WHERE account = ? AND step = ? AND client = ? AND revision = ?",
                values
                    .into_iter()
                    .chain(key.binds())
                    .chain([batch::text(&read.revision)])
                    .collect(),
            ),
            None => batch::exec(
                "INSERT OR IGNORE INTO sign_in_counts \
                 (account, step, client, run, revision, failures, lockouts, \
                  last_attempt_ms, locked_until_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                key.binds().into_iter().chain(values).collect(),
            ),
        };
        let reply = self.sign_in_batch(vec![write]).await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Takes one attempt back out of the count of `key`, and ends the
    /// count's lockout. Does nothing once the count was cleared, started
    /// over, or no longer is the one `which` names.
    ///
    /// # Arguments
    ///
    /// * `key` - Which count.
    /// * `which` - The attempt to take back.
    /// * `withdrawal` - Random id of this withdrawal. Calling again with the
    ///   same one after an error does not take a second attempt back, unless
    ///   the count was written in between.
    ///
    /// # Errors
    ///
    /// Returns an error when the library fails or other hosts keep changing
    /// the count.
    pub async fn withdraw_sign_in_attempt(
        &self,
        key: &SignInCountKey,
        which: &SignInWithdrawal,
        withdrawal: &str,
    ) -> Result<()> {
        for _ in 0..MAX_WITHDRAWAL_TRIES {
            let Some(read) = self.sign_in_count(key).await? else {
                return Ok(());
            };
            let counted = match which {
                SignInWithdrawal::OfRun(run) => read.run == *run,
                SignInWithdrawal::IfLast(revision) => read.revision == *revision,
            };
            if !counted || read.revision == withdrawal || read.failures == 0 {
                return Ok(());
            }
            let done = if read.failures == 1 && read.lockouts == 0 {
                self.delete_sign_in_count(key, &read.revision).await?
            } else {
                // Past lockouts stay counted without a failure since.
                let next = SignInCount {
                    revision: withdrawal.to_string(),
                    failures: read.failures - 1,
                    locked_until: None,
                    ..read.clone()
                };
                self.store_sign_in_count(key, Some(&read), &next).await?
            };
            if done {
                return Ok(());
            }
        }
        Err(LibraryError::Unavailable(
            "other hosts kept changing the sign-in count".into(),
        ))
    }

    /// Deletes the count of `key` while its last write is `revision`, and
    /// answers whether it was.
    async fn delete_sign_in_count(&self, key: &SignInCountKey, revision: &str) -> Result<bool> {
        let mut binds = key.binds().to_vec();
        binds.push(batch::text(revision));
        let delete = batch::exec(
            "DELETE FROM sign_in_counts \
             WHERE account = ? AND step = ? AND client = ? AND revision = ?",
            binds,
        );
        let reply = self.sign_in_batch(vec![delete]).await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Clears the counts of `keys`, whichever run they are in.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn clear_sign_in_counts(&self, keys: &[SignInCountKey]) -> Result<()> {
        self.sign_in_batch(keys.iter().map(SignInCountKey::delete).collect())
            .await?;
        Ok(())
    }

    /// Records that `client` completed a sign-in to `account` at `now`, and
    /// keeps the [`MAX_SIGN_IN_CLIENTS`] used last. A later time already
    /// stored stays.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn remember_sign_in_client(
        &self,
        account: &SignInAccountKey,
        client: &SignInClientKey,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let account = || batch::text(account.as_str());
        let client = || batch::text(&client.0);
        let now = || batch::int(now.timestamp_millis());
        self.sign_in_batch(vec![
            batch::exec(
                "UPDATE sign_in_clients SET last_used_ms = ? \
                 WHERE account = ? AND client = ? AND last_used_ms < ?",
                vec![now(), account(), client(), now()],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO sign_in_clients (account, client, last_used_ms) \
                 VALUES (?, ?, ?)",
                vec![account(), client(), now()],
            ),
            batch::exec(
                "DELETE FROM sign_in_clients WHERE account = ? AND client NOT IN \
                 (SELECT client FROM sign_in_clients WHERE account = ? \
                  ORDER BY last_used_ms DESC, client LIMIT ?)",
                vec![account(), account(), batch::int(MAX_SIGN_IN_CLIENTS)],
            ),
        ])
        .await?;
        Ok(())
    }

    /// Uses up the authenticator code of time step `step` for `user_id`,
    /// with every earlier one.
    ///
    /// # Returns
    ///
    /// Whether the code was new. Of several callers that send one code at
    /// once, on any host, only one is told so.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails; the code may be used up all
    /// the same when its answer was lost.
    pub async fn use_sign_in_code_step(&self, user_id: i64, step: u64) -> Result<bool> {
        let step = step_int(step)?;
        let reply = self
            .sign_in_batch(vec![
                batch::exec(
                    "UPDATE sign_in_code_steps SET last_step = ? \
                     WHERE user_id = ? AND last_step < ?",
                    vec![batch::int(step), batch::int(user_id), batch::int(step)],
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO sign_in_code_steps (user_id, last_step) \
                     VALUES (?, ?)",
                    vec![batch::int(user_id), batch::int(step)],
                ),
            ])
            .await?;
        Ok(batch::rows_affected(&reply, 0) + batch::rows_affected(&reply, 1) == 1)
    }

    /// Makes the code of time step `step` usable again when it is the last
    /// one `user_id` used. Earlier codes stay used up.
    ///
    /// # Errors
    ///
    /// Returns an error when the batch fails.
    pub async fn release_sign_in_code_step(&self, user_id: i64, step: u64) -> Result<()> {
        let step = step_int(step)?;
        self.sign_in_batch(vec![batch::exec(
            "UPDATE sign_in_code_steps SET last_step = ? WHERE user_id = ? AND last_step = ?",
            vec![
                batch::int(step.saturating_sub(1)),
                batch::int(user_id),
                batch::int(step),
            ],
        )])
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UserRole;
    use crate::RecordPruneStep;
    use crate::test_support::{sqlite, Profile};

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_798_000_000 + secs, 0).expect("in range")
    }

    fn key(user: i64, client: Option<u8>) -> SignInCountKey {
        SignInCountKey {
            account: SignInAccountKey::user(user),
            step: "password",
            known_client: client.map(|byte| SignInClientKey::from_tag([byte; 32])),
        }
    }

    fn count(run: &str, failures: u32, locked: Option<i64>) -> SignInCount {
        SignInCount {
            run: run.into(),
            revision: format!("{run}{failures}"),
            failures,
            lockouts: 0,
            last_attempt: at(0),
            locked_until: locked.map(at),
        }
    }

    /// Only a write based on the current count goes through, so two hosts
    /// that read the same count cannot both store the next one.
    #[tokio::test]
    async fn a_count_is_stored_only_over_the_one_that_was_read() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            let (shared, known) = (key(7, None), key(7, Some(1)));
            let first = count("a", 1, None);
            let second = count("a", 2, Some(60));
            let insert = |key| store.store_sign_in_count(key, None, &first);
            assert!(insert(&shared).await.unwrap(), "{profile:?}");
            assert!(!insert(&shared).await.unwrap(), "{profile:?}");
            let swap = || store.store_sign_in_count(&shared, Some(&first), &second);
            assert!(swap().await.unwrap(), "{profile:?}");
            assert!(!swap().await.unwrap(), "{profile:?}");
            // Nor over one that only looks the same.
            let twin = SignInCount {
                revision: "other".into(),
                ..second.clone()
            };
            let stale = store.store_sign_in_count(&shared, Some(&twin), &first);
            assert!(!stale.await.unwrap(), "{profile:?}");
            assert_eq!(store.sign_in_count(&shared).await.unwrap(), Some(second));
            assert_eq!(store.sign_in_count(&known).await.unwrap(), None);
        }
    }

    #[tokio::test]
    async fn a_withdrawal_ends_the_lockout_of_its_own_run_only() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            let key = key(7, None);
            let locked = count("a", 2, Some(60));
            store.store_sign_in_count(&key, None, &locked).await.unwrap();
            let withdraw = |run: &str, id: &'static str| {
                let which = SignInWithdrawal::OfRun(run.into());
                let (store, key) = (&store, &key);
                async move { store.withdraw_sign_in_attempt(key, &which, id).await }
            };
            withdraw("b", "w1").await.unwrap();
            assert_eq!(store.sign_in_count(&key).await.unwrap(), Some(locked));
            let one = SignInCount {
                revision: "w2".into(),
                ..count("a", 1, None)
            };
            // Asking again with the same id changes nothing.
            for _ in 0..2 {
                withdraw("a", "w2").await.unwrap();
                let left = store.sign_in_count(&key).await.unwrap();
                assert_eq!(left.as_ref(), Some(&one), "{profile:?}");
            }
            // A write that is not the last one is left alone.
            let last = |revision: &str| SignInWithdrawal::IfLast(revision.into());
            let lost = |which| {
                let (store, key) = (&store, &key);
                async move { store.withdraw_sign_in_attempt(key, &which, "w3").await }
            };
            lost(last("a2")).await.unwrap();
            assert_eq!(store.sign_in_count(&key).await.unwrap(), Some(one));
            lost(last("w2")).await.unwrap();
            assert_eq!(store.sign_in_count(&key).await.unwrap(), None);
            // Lockouts before this run are not forgotten with it.
            let later = |failures| SignInCount {
                lockouts: 3,
                ..count("c", failures, None)
            };
            store
                .store_sign_in_count(&key, None, &later(1))
                .await
                .unwrap();
            for id in ["w4", "w5"] {
                withdraw("c", id).await.unwrap();
                let left = store.sign_in_count(&key).await.unwrap();
                let none = SignInCount {
                    revision: "w4".into(),
                    ..later(0)
                };
                assert_eq!(left, Some(none), "{profile:?}");
            }
        }
    }

    #[tokio::test]
    async fn an_account_keeps_the_clients_it_saw_last() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            let account = SignInAccountKey::user(7);
            let client = |byte| SignInClientKey::from_tag([byte; 32]);
            for i in 0..40_u8 {
                store
                    .remember_sign_in_client(&account, &client(i), at(i.into()))
                    .await
                    .unwrap();
            }
            // Seen again, the oldest one left stays.
            store
                .remember_sign_in_client(&account, &client(8), at(50))
                .await
                .unwrap();
            store
                .remember_sign_in_client(&account, &client(40), at(51))
                .await
                .unwrap();
            let knows = |byte, when| {
                let (store, account, client) = (&store, &account, client(byte));
                async move { store.knows_sign_in_client(account, &client, when).await }
            };
            assert!(knows(8, at(60)).await.unwrap(), "{profile:?}");
            assert!(!knows(7, at(60)).await.unwrap(), "{profile:?}");
            assert!(!knows(9, at(60)).await.unwrap(), "{profile:?}");
            assert!(!knows(8, at(50) + SIGN_IN_CLIENT_TTL).await.unwrap());
            let other = SignInAccountKey::user(8);
            assert!(!store
                .knows_sign_in_client(&other, &client(8), at(60))
                .await
                .unwrap());

            // A sign-in recorded late does not make the client look unused.
            store
                .remember_sign_in_client(&account, &client(8), at(0))
                .await
                .unwrap();
            let kept = at(49) + SIGN_IN_CLIENT_TTL;
            assert!(knows(8, kept).await.unwrap(), "{profile:?}");
        }
    }

    /// The write that sets a password ends the account's lockouts, and only
    /// that account's.
    #[tokio::test]
    async fn setting_a_password_forgets_the_accounts_counts_and_clients() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            let client = SignInClientKey::from_tag([1; 32]);
            let mut ids = Vec::new();
            for name in ["Dana", "Morgan"] {
                let user = store
                    .create_user(UserRole::Member, Some(name), None)
                    .await
                    .unwrap();
                for key in [key(user.id, None), key(user.id, Some(1))] {
                    let locked = count("a", 5, Some(60));
                    store.store_sign_in_count(&key, None, &locked).await.unwrap();
                }
                store
                    .remember_sign_in_client(&SignInAccountKey::user(user.id), &client, at(0))
                    .await
                    .unwrap();
                ids.push(user.id);
            }
            store
                .set_user_password_hash(ids[0], Some("hash"))
                .await
                .unwrap();
            for (id, kept) in [(ids[0], false), (ids[1], true)] {
                for key in [key(id, None), key(id, Some(1))] {
                    let left = store.sign_in_count(&key).await.unwrap();
                    assert_eq!(left.is_some(), kept, "{profile:?}");
                }
                let account = SignInAccountKey::user(id);
                let knows = store.knows_sign_in_client(&account, &client, at(1));
                assert_eq!(knows.await.unwrap(), kept, "{profile:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_code_step_is_used_once_and_can_be_released() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            let mut ids = Vec::new();
            for name in ["Dana", "Morgan"] {
                let user = store
                    .create_user(UserRole::Member, Some(name), None)
                    .await
                    .unwrap();
                ids.push(user.id);
            }
            let used = |user, step| store.use_sign_in_code_step(user, step);
            assert!(used(ids[0], 100).await.unwrap(), "{profile:?}");
            assert!(!used(ids[0], 100).await.unwrap(), "{profile:?}");
            assert!(!used(ids[0], 99).await.unwrap(), "an older code");
            assert!(used(ids[1], 100).await.unwrap(), "another user");
            store.release_sign_in_code_step(ids[0], 100).await.unwrap();
            assert!(!used(ids[0], 99).await.unwrap(), "{profile:?}");
            assert!(used(ids[0], 100).await.unwrap(), "{profile:?}");
            assert!(used(ids[0], 101).await.unwrap(), "{profile:?}");
            // A newer code was used meanwhile, so the older one stays used.
            store.release_sign_in_code_step(ids[0], 100).await.unwrap();
            assert!(!used(ids[0], 101).await.unwrap(), "{profile:?}");
            assert!(used(ids[0], u64::MAX).await.is_err(), "{profile:?}");
        }
    }

    /// Maintenance removes only what no longer counts.
    #[tokio::test]
    async fn maintenance_removes_quiet_counts_and_unseen_clients() {
        for profile in Profile::ALL {
            let store = sqlite::memory(profile).await.into_store();
            let day = SIGN_IN_QUIET_PERIOD.num_seconds();
            let (quiet, locked) = (key(1, None), key(2, None));
            for (key, until) in [(&quiet, None), (&locked, Some(day + 60))] {
                store
                    .store_sign_in_count(key, None, &count("a", 5, until))
                    .await
                    .unwrap();
            }
            let account = SignInAccountKey::user(1);
            let client = SignInClientKey::from_tag([1; 32]);
            store
                .remember_sign_in_client(&account, &client, at(0))
                .await
                .unwrap();
            let prune = |step, when| store.prune_record_step(step, when);
            let (counts, clients) = (RecordPruneStep::SignInCounts, RecordPruneStep::SignInClients);
            assert_eq!(prune(counts, at(day - 1)).await.unwrap(), 0);
            assert_eq!(prune(counts, at(day)).await.unwrap(), 1, "{profile:?}");
            assert_eq!(store.sign_in_count(&quiet).await.unwrap(), None);
            assert_eq!(prune(counts, at(day + 60)).await.unwrap(), 1);
            let ttl = SIGN_IN_CLIENT_TTL.num_seconds();
            assert_eq!(prune(clients, at(ttl - 1)).await.unwrap(), 0);
            assert_eq!(prune(clients, at(ttl)).await.unwrap(), 1, "{profile:?}");
        }
    }
}
