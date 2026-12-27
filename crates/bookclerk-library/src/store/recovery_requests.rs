//! Recovery without a second factor (`docs/adr/notifications.md` decision
//! 8): a patron who lost their authenticator, passkeys and recovery codes
//! starts a recovery from a password-reset link. It completes when an
//! administrator approves it or, for delayed self-recovery, once its wait
//! ([`RecoveryPolicy`]) is over, and until then a link in each recovery
//! notice, any successful sign-in, a reset with a second factor or an
//! administrator cancels it.
//!
//! Starting spends the reset link and stores only the new password's
//! hash; nothing about the account changes until the recovery completes.
//! Completing sets that password, removes the account's authenticator,
//! passkeys and recovery codes and signs every device out, in one atomic
//! write with its audit row. The cancel links' tokens are minted by the
//! notice's send job, so only their hashes are stored.

use chrono::{DateTime, Duration, Utc};
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::notifications::fenced;
use super::recovery_codes::HAS_SECOND_FACTOR;
use super::LibraryStore;
use crate::entities::{
    sign_in_counts,
    recovery_cancels, recovery_notices, recovery_policy, recovery_requests, users,
};
use crate::error::{LibraryError, Result};
use crate::models::{JobFence, UserRecord, UserRole, UserStatus};
use crate::notifications::{
    MintedToken, PasswordResetToken, RecoveryCancel, RecoveryCancelToken, RecoveryPolicy,
    RecoveryRequest,
};
use crate::store_support::batch;
use crate::token_hash::hash_token;

/// The `completes_at` a recovery holds while one completion batch has
/// claimed it. No real time is this early, so the marker names only a
/// claim made inside the running batch (the same batch deletes the row
/// before it commits).
const COMPLETE_CLAIM: &str = "1970-01-01T00:00:00+00:00";

/// The `expires_at` a reset link holds while a batch that starts a
/// recovery has claimed it; the same marker the reset's redemption uses,
/// for the same reason.
const RESET_CLAIM: &str = "1970-01-01T00:00:00+00:00";

/// How long a recovery notice waits before the next one.
pub const RECOVERY_NOTICE_INTERVAL: Duration = Duration::hours(24);

/// A pending recovery from its row.
fn request(row: recovery_requests::Model) -> RecoveryRequest {
    let parse = |value: &str| {
        DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|t| t.with_timezone(&Utc))
    };
    RecoveryRequest {
        user_id: row.user_id,
        // An unknown stored role reads as the strictest, so it never
        // matches a Member's shorter wait.
        started_as: UserRole::parse(&row.role).unwrap_or(UserRole::Owner),
        started_at: parse(&row.started_at).unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
        completes_at: row.completes_at.as_deref().and_then(parse),
        email: row.email,
    }
}

/// A day count read from the policy row; a stored value out of range
/// reads as off.
fn days(value: i64) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

/// A recovery-completed notice the library still owes a patron: the
/// batch that completed the recovery recorded it, and it stays until the
/// mail queue took the notice ([`LibraryStore::finish_recovery_notice`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedRecoveryNotice {
    /// The user whose recovery completed.
    pub user_id: i64,
    /// The verified address the recovery was started from.
    pub email: String,
    /// When the recovery completed; names this notice, so a later
    /// recovery's notice is not mistaken for it.
    pub completed_at: DateTime<Utc>,
}

/// An owed notice from its row; `None` for a row whose time does not
/// parse, which no completion writes.
fn owed_notice(row: recovery_notices::Model) -> Option<OwedRecoveryNotice> {
    let completed_at = DateTime::parse_from_rfc3339(&row.completed_at)
        .ok()?
        .with_timezone(&Utc);
    Some(OwedRecoveryNotice {
        user_id: row.user_id,
        email: row.email,
        completed_at,
    })
}

/// What became of completing a recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedRecovery {
    /// How many portal sessions were signed out.
    pub revoked_sessions: u64,
    /// The recovery-completed notice the completion recorded as owed.
    pub notice: OwedRecoveryNotice,
}

/// Who completes a recovery, as the audit row records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryCompletion {
    /// Its wait is over (`recovery_completed`, by the user).
    Delay,
    /// An administrator or the operator approved it (`recovery_approved`).
    Approved {
        /// Who approved it, as the security audit log writes it.
        actor: String,
        /// When the recovery they reviewed started: a recovery the patron
        /// started again since is a different one, and is left pending.
        started_at: DateTime<Utc>,
        /// The role the approval was checked against: an account whose
        /// role changed since is left pending.
        role: UserRole,
    },
}

/// What came of refusing a recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryRefusal {
    /// The recovery was refused.
    Refused,
    /// The user has no pending recovery.
    NoRecovery,
    /// The user's pending recovery is not the one reviewed: it started
    /// again since. It is left pending.
    Changed,
}

/// How long a sweep's claim on a recovery's Owner alerts holds before
/// another sweep may take it over, when the first one never finished.
const ALERT_CLAIM_LEASE: Duration = Duration::minutes(10);

impl LibraryStore {
    /// The library's delayed self-recovery policy; the defaults (3 and 7
    /// days) until an Owner changes it.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn recovery_policy(&self) -> Result<RecoveryPolicy> {
        Ok(recovery_policy::Entity::find_by_id(1)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map_or_else(RecoveryPolicy::default, |row| RecoveryPolicy {
                member_delay_days: days(row.member_delay_days),
                administrator_delay_days: days(row.administrator_delay_days),
            }))
    }

    /// Stores the delayed self-recovery policy, with an audit row
    /// (`recovery_policy_changed`) in the same write. Recoveries already
    /// started keep the wait they started with.
    ///
    /// # Arguments
    ///
    /// * `policy` - The new policy, already validated.
    /// * `actor` - Who changed it, as the security audit log writes it.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a wait above the maximum, or an error
    /// when the batch fails.
    pub async fn set_recovery_policy(&self, policy: RecoveryPolicy, actor: &str) -> Result<()> {
        let policy = policy.validate()?;
        let now = super::now_str();
        let member = i64::from(policy.member_delay_days);
        let administrator = i64::from(policy.administrator_delay_days);
        let detail = serde_json::json!({
            "member_delay_days": member,
            "administrator_delay_days": administrator,
        })
        .to_string();
        self.execute_host_batch(batch::request(
            &format!("recovery-policy-{}", uuid::Uuid::new_v4()),
            vec![
                batch::exec(
                    "UPDATE recovery_policy SET member_delay_days = ?, \
                     administrator_delay_days = ?, updated_at = ? WHERE id = 1",
                    vec![
                        batch::int(member),
                        batch::int(administrator),
                        batch::text(&now),
                    ],
                ),
                batch::exec(
                    "INSERT INTO recovery_policy (id, member_delay_days, \
                     administrator_delay_days, updated_at) SELECT 1, ?, ?, ? \
                     WHERE NOT EXISTS (SELECT 1 FROM recovery_policy WHERE id = 1)",
                    vec![
                        batch::int(member),
                        batch::int(administrator),
                        batch::text(&now),
                    ],
                ),
                batch::exec(
                    "INSERT INTO security_audit_events (at, actor, action, detail_json) \
                     VALUES (?, ?, 'recovery_policy_changed', ?)",
                    vec![batch::text(&now), batch::text(actor), batch::text(&detail)],
                ),
            ],
        ))
        .await?;
        Ok(())
    }

    /// Changes only the waits given, leaving the other as stored, with an
    /// audit row (`recovery_policy_changed`) in the same write, so a change
    /// someone else made to the other wait meanwhile is kept.
    ///
    /// # Arguments
    ///
    /// * `member_delay_days` - The Members' new wait, if it changes.
    /// * `administrator_delay_days` - The Administrators' and Owners' new
    ///   wait, if it changes.
    /// * `actor` - Who changed it, as the security audit log writes it.
    ///
    /// # Returns
    ///
    /// The policy as stored afterwards.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a wait above the maximum, or an error
    /// when the batch or the read fails.
    pub async fn update_recovery_policy(
        &self,
        member_delay_days: Option<u32>,
        administrator_delay_days: Option<u32>,
        actor: &str,
    ) -> Result<RecoveryPolicy> {
        let defaults = RecoveryPolicy::default();
        RecoveryPolicy {
            member_delay_days: member_delay_days.unwrap_or(defaults.member_delay_days),
            administrator_delay_days: administrator_delay_days
                .unwrap_or(defaults.administrator_delay_days),
        }
        .validate()?;
        let changes: Vec<(&str, i64)> = [
            ("member_delay_days", member_delay_days),
            ("administrator_delay_days", administrator_delay_days),
        ]
        .into_iter()
        .filter_map(|(column, days)| days.map(|days| (column, i64::from(days))))
        .collect();
        if changes.is_empty() {
            return self.recovery_policy().await;
        }
        let now = super::now_str();
        let set_sql = changes
            .iter()
            .map(|(column, _)| format!("{column} = ?"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut set_params: Vec<_> = changes.iter().map(|(_, days)| batch::int(*days)).collect();
        set_params.push(batch::text(&now));
        let detail = serde_json::Value::Object(
            changes
                .iter()
                .map(|(column, days)| ((*column).to_string(), serde_json::json!(days)))
                .collect(),
        )
        .to_string();
        self.execute_host_batch(batch::request(
            &format!("recovery-policy-{}", uuid::Uuid::new_v4()),
            vec![
                batch::exec(
                    "INSERT INTO recovery_policy (id, member_delay_days, \
                     administrator_delay_days, updated_at) SELECT 1, ?, ?, ? \
                     WHERE NOT EXISTS (SELECT 1 FROM recovery_policy WHERE id = 1)",
                    vec![
                        batch::int(i64::from(defaults.member_delay_days)),
                        batch::int(i64::from(defaults.administrator_delay_days)),
                        batch::text(&now),
                    ],
                ),
                batch::exec(
                    &format!("UPDATE recovery_policy SET {set_sql}, updated_at = ? WHERE id = 1"),
                    set_params,
                ),
                batch::exec(
                    "INSERT INTO security_audit_events (at, actor, action, detail_json) \
                     VALUES (?, ?, 'recovery_policy_changed', ?)",
                    vec![batch::text(&now), batch::text(actor), batch::text(&detail)],
                ),
            ],
        ))
        .await?;
        self.recovery_policy().await
    }

    /// Starts a recovery from a reset link, for an account that has a
    /// second factor the patron can no longer use: stores the new
    /// password's hash, records `recovery_started` in the security audit
    /// log and spends the link, all in one atomic batch. A recovery the
    /// user already had is replaced, and its cancel links stop working.
    ///
    /// The first statement claims the link as
    /// [`Self::redeem_password_reset`] does: only while it is unexpired,
    /// for `user_id`, still names the account's verified address, the
    /// account is not disabled, still has `role` and still has a second
    /// factor. When the claim matches nothing, nothing changes.
    ///
    /// # Arguments
    ///
    /// * `token` - The link's token.
    /// * `user_id` - The account the link was checked for.
    /// * `role` - The account's role that `completes_at` was computed
    ///   from; a recovery does not start when the role changed since.
    /// * `password_hash` - The new password's Argon2id hash, applied when
    ///   the recovery completes.
    /// * `completes_at` - When delayed recovery completes it; `None` when
    ///   only an administrator's approval can.
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// Whether the recovery started; `false` when the link no longer works
    /// for this account (nothing was changed).
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn start_recovery(
        &self,
        token: &PasswordResetToken,
        user_id: i64,
        role: crate::UserRole,
        password_hash: &str,
        completes_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let token_hash = hash_token(token.expose());
        let claimed = || {
            (
                "EXISTS (SELECT 1 FROM password_resets \
                 WHERE password_resets.token_hash = ? AND password_resets.expires_at = ?)",
                [batch::text(&token_hash), batch::text(RESET_CLAIM)],
            )
        };
        let guarded = |sql: &str, mut leading: Vec<bookclerk_plugin_abi::DbValue>| {
            let (claim_sql, claim_params) = claimed();
            leading.extend(claim_params);
            batch::exec(&format!("{sql} AND {claim_sql}"), leading)
        };
        let now_text = now.to_rfc3339();
        let completes = completes_at.map(|at| at.to_rfc3339());
        let detail = serde_json::json!({ "completes_at": completes }).to_string();
        let statements = vec![
            batch::exec(
                &format!(
                    "UPDATE password_resets SET expires_at = ? \
                     WHERE token_hash = ? AND user_id = ? AND expires_at > ? \
                     AND EXISTS (SELECT 1 FROM users WHERE users.id = password_resets.user_id \
                     AND users.email = password_resets.email \
                     AND users.email_verified_at IS NOT NULL AND users.status <> 'disabled' \
                     AND users.role = ?) \
                     AND {HAS_SECOND_FACTOR}"
                ),
                vec![
                    batch::text(RESET_CLAIM),
                    batch::text(&token_hash),
                    batch::int(user_id),
                    batch::text(&now_text),
                    batch::text(role.as_str()),
                    batch::int(user_id),
                ],
            ),
            guarded(
                "DELETE FROM recovery_cancels WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            guarded(
                "DELETE FROM recovery_requests WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            batch::exec(
                "INSERT INTO recovery_requests (user_id, password_hash, email, role, \
                 started_at, completes_at, last_notice_at) \
                 SELECT ?, ?, email, ?, ?, ?, NULL FROM password_resets \
                 WHERE token_hash = ? AND expires_at = ?",
                vec![
                    batch::int(user_id),
                    batch::text(password_hash),
                    batch::text(role.as_str()),
                    batch::text(&now_text),
                    batch::text_opt(completes.as_deref()),
                    batch::text(&token_hash),
                    batch::text(RESET_CLAIM),
                ],
            ),
            batch::exec(
                &format!(
                    "INSERT INTO security_audit_events (at, actor, action, detail_json) \
                     SELECT ?, ?, 'recovery_started', ? WHERE {}",
                    claimed().0
                ),
                {
                    let mut params = vec![
                        batch::text(&now_text),
                        batch::text(&format!("user:{user_id}")),
                        batch::text(&detail),
                    ];
                    params.extend(claimed().1);
                    params
                },
            ),
            batch::exec(
                "DELETE FROM password_resets WHERE token_hash = ? AND expires_at = ?",
                vec![batch::text(&token_hash), batch::text(RESET_CLAIM)],
            ),
        ];
        let spent_index = statements.len() - 1;
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-start-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        Ok(batch::rows_affected(&reply, spent_index) == 1)
    }

    /// The user's pending recovery; `None` when there is none.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn recovery_request(&self, user_id: i64) -> Result<Option<RecoveryRequest>> {
        Ok(recovery_requests::Entity::find_by_id(user_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(request))
    }

    /// Pending recoveries after `after_user_id`, by user id, for the
    /// administrators' list.
    ///
    /// # Arguments
    ///
    /// * `after_user_id` - The last user id of the previous page; `None`
    ///   for the first.
    /// * `limit` - Most rows to return; the database's result cap may make
    ///   it fewer.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn pending_recoveries(
        &self,
        after_user_id: Option<i64>,
        limit: u64,
    ) -> Result<Vec<RecoveryRequest>> {
        let mut query = recovery_requests::Entity::find();
        if let Some(after) = after_user_id {
            query = query.filter(recovery_requests::Column::UserId.gt(after));
        }
        Ok(query
            .order_by_asc(recovery_requests::Column::UserId)
            .limit(limit.clamp(1, 200).min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(request)
            .collect())
    }

    /// Active Owners with a verified address after `after_user_id`, by user
    /// id: who hears of an Administrator's or Owner's recovery.
    ///
    /// # Arguments
    ///
    /// * `after_user_id` - The last user id of the previous page; `None`
    ///   for the first.
    /// * `limit` - Most rows to return; the database's result cap may make
    ///   it fewer.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn verified_owners_after(
        &self,
        after_user_id: Option<i64>,
        limit: u64,
    ) -> Result<Vec<UserRecord>> {
        let mut query = users::Entity::find()
            .filter(users::Column::Role.eq(UserRole::Owner.as_str()))
            .filter(users::Column::Status.eq(UserStatus::Active.as_str()))
            .filter(users::Column::EmailVerifiedAt.is_not_null());
        if let Some(after) = after_user_id {
            query = query.filter(users::Column::Id.gt(after));
        }
        Ok(query
            .order_by_asc(users::Column::Id)
            .limit(limit.clamp(1, 200).min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(super::map_user)
            .collect())
    }

    /// Recoveries whose wait is over and that can still complete, oldest
    /// first: the account is enabled, still has, verified, the address
    /// the recovery started from, and still has the role it started as.
    /// One that can no longer complete this way stays for an administrator
    /// to approve or refuse, and is left out here so it never
    /// fills the batch ahead of the ones that can.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn due_recoveries(&self, now: DateTime<Utc>, limit: u64) -> Result<Vec<i64>> {
        let still_eligible = {
            // In scope here only: its `min` would shadow `Ord::min` below.
            use sea_orm::sea_query::ExprTrait;
            Query::select()
                .expr(Expr::val(1))
                .from(users::Entity)
                .and_where(
                    Expr::col((users::Entity, users::Column::Id))
                        .equals((recovery_requests::Entity, recovery_requests::Column::UserId)),
                )
                .and_where(
                    Expr::col((users::Entity, users::Column::Email))
                        .equals((recovery_requests::Entity, recovery_requests::Column::Email)),
                )
                .and_where(Expr::col((users::Entity, users::Column::EmailVerifiedAt)).is_not_null())
                .and_where(
                    Expr::col((users::Entity, users::Column::Status))
                        .ne(UserStatus::Disabled.as_str()),
                )
                .and_where(
                    Expr::col((users::Entity, users::Column::Role))
                        .equals((recovery_requests::Entity, recovery_requests::Column::Role)),
                )
                .to_owned()
        };
        Ok(recovery_requests::Entity::find()
            .filter(recovery_requests::Column::CompletesAt.is_not_null())
            .filter(recovery_requests::Column::CompletesAt.lte(now.to_rfc3339()))
            .filter(Expr::exists(still_eligible))
            .order_by_asc(recovery_requests::Column::CompletesAt)
            .order_by_asc(recovery_requests::Column::UserId)
            .limit(limit.clamp(1, 1000).min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| row.user_id)
            .collect())
    }

    /// Recoveries whose patron has had no notice for
    /// [`RECOVERY_NOTICE_INTERVAL`], or none yet.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn recoveries_due_a_notice(
        &self,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<RecoveryRequest>> {
        let cutoff = (now - RECOVERY_NOTICE_INTERVAL).to_rfc3339();
        Ok(recovery_requests::Entity::find()
            .filter(
                sea_orm::Condition::any()
                    .add(recovery_requests::Column::LastNoticeAt.is_null())
                    .add(recovery_requests::Column::LastNoticeAt.lte(cutoff)),
            )
            .order_by_asc(recovery_requests::Column::UserId)
            .limit(limit.clamp(1, 1000).min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(request)
            .collect())
    }

    /// Takes the next notice of a recovery: records `now` as its last
    /// notice, only while it has had none for [`RECOVERY_NOTICE_INTERVAL`]
    /// and still started at `started_at`, so of several daemons sweeping
    /// at once only one queues the notice.
    ///
    /// # Returns
    ///
    /// Whether the caller should queue the notice.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn take_recovery_notice(
        &self,
        user_id: i64,
        started_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let cutoff = (now - RECOVERY_NOTICE_INTERVAL).to_rfc3339();
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-notice-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE recovery_requests SET last_notice_at = ? \
                     WHERE user_id = ? AND started_at = ? \
                     AND (last_notice_at IS NULL OR last_notice_at <= ?)",
                    vec![
                        batch::text(&now.to_rfc3339()),
                        batch::int(user_id),
                        batch::text(&started_at.to_rfc3339()),
                        batch::text(&cutoff),
                    ],
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Gives back a notice taken with [`Self::take_recovery_notice`] that
    /// could not be queued, so the next sweep sends it rather than waiting
    /// a day: moves the last notice back one [`RECOVERY_NOTICE_INTERVAL`]
    /// from `claimed_at`, only while the recovery still started at
    /// `started_at` and the claim is still `claimed_at`.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user recovering.
    /// * `started_at` - When the recovery the notice was taken for started.
    /// * `claimed_at` - The `now` the notice was taken with.
    ///
    /// # Returns
    ///
    /// Whether the claim was given back; `false` when the recovery ended,
    /// restarted or a later sweep took the notice since.
    ///
    /// # Errors
    ///
    /// An error when the write fails.
    pub async fn release_recovery_notice(
        &self,
        user_id: i64,
        started_at: DateTime<Utc>,
        claimed_at: DateTime<Utc>,
    ) -> Result<bool> {
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-notice-release-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE recovery_requests SET last_notice_at = ? \
                     WHERE user_id = ? AND started_at = ? AND last_notice_at = ?",
                    vec![
                        batch::text(&(claimed_at - RECOVERY_NOTICE_INTERVAL).to_rfc3339()),
                        batch::int(user_id),
                        batch::text(&started_at.to_rfc3339()),
                        batch::text(&claimed_at.to_rfc3339()),
                    ],
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Recoveries whose Owner alerts were not sent yet and that no sweep
    /// holds a fresh claim on, by user id.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn recoveries_awaiting_alerts(
        &self,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<RecoveryRequest>> {
        let stale = (now - ALERT_CLAIM_LEASE).to_rfc3339();
        Ok(recovery_requests::Entity::find()
            .filter(recovery_requests::Column::OwnersAlertedAt.is_null())
            .filter(
                sea_orm::Condition::any()
                    .add(recovery_requests::Column::AlertClaimedAt.is_null())
                    .add(recovery_requests::Column::AlertClaimedAt.lte(stale)),
            )
            .order_by_asc(recovery_requests::Column::UserId)
            .limit(limit.clamp(1, 1000).min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(request)
            .collect())
    }

    /// Claims a recovery's Owner alerts for one sweep, only while they were
    /// not sent, no other sweep holds a fresh claim and the recovery still
    /// started at `started_at`.
    ///
    /// # Returns
    ///
    /// Whether the caller should send them.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn claim_owner_alerts(
        &self,
        user_id: i64,
        started_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let stale = (now - ALERT_CLAIM_LEASE).to_rfc3339();
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-alert-claim-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE recovery_requests SET alert_claimed_at = ? \
                     WHERE user_id = ? AND started_at = ? AND owners_alerted_at IS NULL \
                     AND (alert_claimed_at IS NULL OR alert_claimed_at <= ?)",
                    vec![
                        batch::text(&now.to_rfc3339()),
                        batch::int(user_id),
                        batch::text(&started_at.to_rfc3339()),
                        batch::text(&stale),
                    ],
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Ends a claim on a recovery's Owner alerts: records them as sent, or
    /// releases the claim so the next sweep tries again.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user recovering.
    /// * `started_at` - When the recovery started; a newer one is left
    ///   alone.
    /// * `claimed_at` - The `now` the caller's
    ///   [`Self::claim_owner_alerts`] wrote; a claim another sweep took
    ///   over since is left alone.
    /// * `sent` - Whether every alert was queued.
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// Whether the caller still held the claim.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn finish_owner_alerts(
        &self,
        user_id: i64,
        started_at: DateTime<Utc>,
        claimed_at: DateTime<Utc>,
        sent: bool,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let (sql, mut params) = if sent {
            (
                "UPDATE recovery_requests SET owners_alerted_at = ?, alert_claimed_at = NULL \
                 WHERE user_id = ? AND started_at = ? AND alert_claimed_at = ?",
                vec![batch::text(&now.to_rfc3339())],
            )
        } else {
            (
                "UPDATE recovery_requests SET alert_claimed_at = NULL \
                 WHERE user_id = ? AND started_at = ? AND alert_claimed_at = ?",
                Vec::new(),
            )
        };
        params.extend([
            batch::int(user_id),
            batch::text(&started_at.to_rfc3339()),
            batch::text(&claimed_at.to_rfc3339()),
        ]);
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-alert-done-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(sql, params)],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Mints the cancel link a recovery notice carries. Earlier links keep
    /// working until the recovery ends.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user recovering.
    /// * `email` - The address the notice goes to; nothing is minted
    ///   unless the recovery was started from it and the user still has
    ///   it, verified.
    /// * `fence` - The send job's claim; nothing is minted once it lost the
    ///   job.
    ///
    /// # Returns
    ///
    /// The raw token, for the link; `None` when there is no such pending
    /// recovery or the fence no longer holds.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn mint_recovery_cancel(
        &self,
        user_id: i64,
        email: &str,
        fence: Option<&JobFence>,
    ) -> Result<Option<MintedToken>> {
        let raw = super::account_mail::random_link_token();
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-cancel-mint-{}", uuid::Uuid::new_v4()),
                vec![fenced(
                    "INSERT INTO recovery_cancels (token_hash, user_id, created_at) \
                     SELECT ?, ?, ? WHERE EXISTS (SELECT 1 FROM recovery_requests \
                     WHERE user_id = ? AND email = ?) \
                     AND EXISTS (SELECT 1 FROM users WHERE id = ? AND email = ? \
                     AND email_verified_at IS NOT NULL)",
                    vec![
                        batch::text(&hash_token(&raw)),
                        batch::int(user_id),
                        batch::text(&super::now_str()),
                        batch::int(user_id),
                        batch::text(email),
                        batch::int(user_id),
                        batch::text(email),
                    ],
                    fence,
                )],
            ))
            .await?;
        Ok((batch::rows_affected(&reply, 0) == 1).then(|| MintedToken::new(raw)))
    }

    /// Cancels a pending recovery from one of its cancel links, recording
    /// `recovery_cancelled_link` in the same write.
    ///
    /// # Returns
    ///
    /// The user whose recovery was cancelled; `None` for a link that is
    /// unknown or whose recovery already ended.
    ///
    /// # Errors
    ///
    /// An error when a read or the batch fails.
    pub async fn cancel_recovery_by_link(
        &self,
        token: &RecoveryCancelToken,
    ) -> Result<Option<i64>> {
        let token_hash = hash_token(token.expose());
        let Some(row) = recovery_cancels::Entity::find_by_id(token_hash.clone())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let ended = self
            .end_recovery(
                row.user_id,
                &format!("user:{}", row.user_id),
                RecoveryCancel::Link,
                Some(&token_hash),
                None,
                None,
            )
            .await?;
        Ok(ended.then_some(row.user_id))
    }

    /// Cancels the user's pending recovery, if any, recording why in the
    /// same write.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user.
    /// * `actor` - Who cancelled it, as the security audit log writes it.
    /// * `why` - Why, which names the audit action.
    ///
    /// # Returns
    ///
    /// Whether a recovery was cancelled.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn cancel_recovery(
        &self,
        user_id: i64,
        actor: &str,
        why: RecoveryCancel,
    ) -> Result<bool> {
        self.end_recovery(user_id, actor, why, None, None, None)
            .await
    }

    /// Cancels the user's pending recovery because the user signed in to
    /// the web app (`recovery_cancelled_sign_in`, by `user:<id>`), reading
    /// first so a sign-in with nothing pending writes nothing.
    ///
    /// Every path that issues a web-app session calls this before the
    /// session reaches the browser and fails the sign-in when it errors,
    /// so a successful sign-in never leaves a recovery pending. Library
    /// card sign-ins from clerk apps do not call it.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user who signed in.
    ///
    /// # Returns
    ///
    /// Whether a recovery was cancelled.
    ///
    /// # Errors
    ///
    /// An error when the read or the batch fails.
    pub async fn cancel_recovery_on_sign_in(&self, user_id: i64) -> Result<bool> {
        if self.recovery_request(user_id).await?.is_none() {
            return Ok(false);
        }
        self.cancel_recovery(user_id, &format!("user:{user_id}"), RecoveryCancel::SignIn)
            .await
    }

    /// Refuses a user's pending recovery (`recovery_denied`), only while it
    /// is the one the administrator reviewed and the account still has the
    /// role the refusal was authorized against: one the patron started
    /// again since, or one whose account changed role, is left pending.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user recovering.
    /// * `actor` - Who refused it, as the security audit log writes it.
    /// * `started_at` - When the reviewed recovery started.
    /// * `role` - The account's role the caller authorized against.
    ///
    /// # Returns
    ///
    /// [`RecoveryRefusal::Changed`] when a recovery is still pending but
    /// was not the one reviewed or the account changed role.
    ///
    /// # Errors
    ///
    /// An error when the read or the batch fails.
    pub async fn refuse_recovery(
        &self,
        user_id: i64,
        actor: &str,
        started_at: DateTime<Utc>,
        role: crate::UserRole,
    ) -> Result<RecoveryRefusal> {
        let expected = started_at.to_rfc3339();
        if self
            .end_recovery(
                user_id,
                actor,
                RecoveryCancel::Denied,
                None,
                Some(&expected),
                Some(role),
            )
            .await?
        {
            return Ok(RecoveryRefusal::Refused);
        }
        Ok(if self.recovery_request(user_id).await?.is_some() {
            RecoveryRefusal::Changed
        } else {
            RecoveryRefusal::NoRecovery
        })
    }

    /// Deletes a pending recovery and its cancel links with an audit row,
    /// optionally only while the cancel link `token_hash` is one of them,
    /// only while it started at `started_at` (as stored) and only while
    /// the account has `role`. The cancel links go only once the request
    /// is gone, so a guard that kept the request keeps its links too.
    async fn end_recovery(
        &self,
        user_id: i64,
        actor: &str,
        why: RecoveryCancel,
        token_hash: Option<&str>,
        started_at: Option<&str>,
        role: Option<crate::UserRole>,
    ) -> Result<bool> {
        let mut link_sql = String::new();
        let mut link_params = Vec::new();
        if let Some(hash) = token_hash {
            link_sql.push_str(
                " AND EXISTS (SELECT 1 FROM recovery_cancels WHERE token_hash = ? AND user_id = ?)",
            );
            link_params.extend([batch::text(hash), batch::int(user_id)]);
        }
        if let Some(started_at) = started_at {
            link_sql.push_str(
                " AND EXISTS (SELECT 1 FROM recovery_requests \
                 WHERE user_id = ? AND started_at = ?)",
            );
            link_params.extend([batch::int(user_id), batch::text(started_at)]);
        }
        if let Some(role) = role {
            link_sql.push_str(
                " AND EXISTS (SELECT 1 FROM users WHERE users.id = ? AND users.role = ?)",
            );
            link_params.extend([batch::int(user_id), batch::text(role.as_str())]);
        }
        let now = super::now_str();
        let mut audit_params = vec![
            batch::text(&now),
            batch::text(actor),
            batch::text(why.audit_action()),
            batch::text(&format!(r#"{{"user_id":{user_id}}}"#)),
            batch::int(user_id),
        ];
        audit_params.extend(link_params.clone());
        let mut request_params = vec![batch::int(user_id)];
        request_params.extend(link_params.clone());
        let cancel_params = vec![batch::int(user_id), batch::int(user_id)];
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-end-{}", uuid::Uuid::new_v4()),
                vec![
                    batch::exec(
                        &format!(
                            "INSERT INTO security_audit_events (at, actor, action, detail_json) \
                             SELECT ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM recovery_requests \
                             WHERE user_id = ?){link_sql}"
                        ),
                        audit_params,
                    ),
                    batch::exec(
                        &format!("DELETE FROM recovery_requests WHERE user_id = ?{link_sql}"),
                        request_params,
                    ),
                    batch::exec(
                        "DELETE FROM recovery_cancels WHERE user_id = ? \
                         AND NOT EXISTS (SELECT 1 FROM recovery_requests WHERE user_id = ?)",
                        cancel_params,
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 1) == 1)
    }

    /// Completes a pending recovery: sets the password it was started
    /// with, removes the account's authenticator, passkeys and recovery
    /// codes, spends any live reset link, signs every device out (portal
    /// and elevated sessions, OpenID refresh tokens and unused
    /// authorization codes) and records
    /// `recovery_completed` or `recovery_approved`, all in one atomic
    /// batch.
    ///
    /// The first statement claims the recovery, only while it still holds
    /// the password hash read for it, the user still has its address
    /// verified and is not disabled, and either its wait is over and the
    /// account still has the role it started as, or it was
    /// approved: then only while it is the recovery the approver reviewed
    /// (the same `started_at`) and the account still has the role the
    /// approval was checked against. Every later write is guarded by that claim, and the
    /// claimed row is deleted last. When the claim matches nothing, nothing
    /// changes.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user recovering.
    /// * `how` - Whether its wait is over or who approved it.
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// The completed recovery; `None` when there is none to complete.
    ///
    /// # Errors
    ///
    /// An error when a read or the batch fails.
    pub async fn complete_recovery(
        &self,
        user_id: i64,
        how: &RecoveryCompletion,
        now: DateTime<Utc>,
    ) -> Result<Option<CompletedRecovery>> {
        let Some(row) = recovery_requests::Entity::find_by_id(user_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let now_text = now.to_rfc3339();
        let (when_sql, mut claim_params) = match how {
            RecoveryCompletion::Delay => (
                " AND completes_at IS NOT NULL AND completes_at <= ? \
                 AND EXISTS (SELECT 1 FROM users WHERE users.id = recovery_requests.user_id \
                 AND users.role = recovery_requests.role)",
                vec![batch::text(&now_text)],
            ),
            RecoveryCompletion::Approved {
                started_at, role, ..
            } => (
                " AND started_at = ? AND EXISTS (SELECT 1 FROM users \
                 WHERE users.id = recovery_requests.user_id AND users.role = ?)",
                vec![
                    batch::text(&started_at.to_rfc3339()),
                    batch::text(role.as_str()),
                ],
            ),
        };
        let mut params = vec![
            batch::text(COMPLETE_CLAIM),
            batch::int(user_id),
            batch::text(&row.password_hash),
        ];
        params.append(&mut claim_params);
        let claimed = || {
            (
                "EXISTS (SELECT 1 FROM recovery_requests \
                 WHERE recovery_requests.user_id = ? AND recovery_requests.completes_at = ?)",
                [batch::int(user_id), batch::text(COMPLETE_CLAIM)],
            )
        };
        let guarded = |sql: &str, mut leading: Vec<bookclerk_plugin_abi::DbValue>| {
            let (claim_sql, claim_params) = claimed();
            leading.extend(claim_params);
            batch::exec(&format!("{sql} AND {claim_sql}"), leading)
        };
        let (actor, action) = match how {
            RecoveryCompletion::Delay => (format!("user:{user_id}"), "recovery_completed"),
            RecoveryCompletion::Approved { actor, .. } => (actor.clone(), "recovery_approved"),
        };
        let account = sign_in_counts::user_account(user_id);
        let [forget_counts, forget_clients] = sign_in_counts::FORGET_ACCOUNT_SQL;
        let statements = vec![
            batch::exec(
                &format!(
                    "UPDATE recovery_requests SET completes_at = ? \
                     WHERE user_id = ? AND password_hash = ?{when_sql} \
                     AND EXISTS (SELECT 1 FROM users WHERE users.id = recovery_requests.user_id \
                     AND users.email = recovery_requests.email \
                     AND users.email_verified_at IS NOT NULL AND users.status <> 'disabled')"
                ),
                params,
            ),
            guarded(
                "UPDATE users SET password_hash = ?, totp_enabled = 0, \
                 security_version = security_version + 1, updated_at = ? WHERE id = ?",
                vec![
                    batch::text(&row.password_hash),
                    batch::text(&now_text),
                    batch::int(user_id),
                ],
            ),
            guarded(
                "DELETE FROM operator_sessions WHERE elevated_from_user_id = ?",
                vec![batch::int(user_id)],
            ),
            guarded(
                "DELETE FROM portal_sessions WHERE identity_id IN \
                 (SELECT id FROM portal_identities WHERE user_id = ?)",
                vec![batch::int(user_id)],
            ),
            guarded(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE user_id = ? AND revoked_at IS NULL",
                vec![batch::text(&now_text), batch::int(user_id)],
            ),
            // A new password ends the account's sign-in lockouts.
            guarded(forget_counts, vec![batch::text(&account)]),
            guarded(forget_clients, vec![batch::text(&account)]),
            guarded(
                "DELETE FROM oidc_auth_codes WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            guarded(
                "DELETE FROM encrypted_secrets WHERE kind = 'totp' AND account_type = 'user' \
                 AND account_id = ?",
                vec![batch::text(&user_id.to_string())],
            ),
            guarded(
                "DELETE FROM webauthn_credentials WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            guarded(
                "DELETE FROM recovery_codes WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            guarded(
                "DELETE FROM password_resets WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            batch::exec(
                &format!(
                    "INSERT INTO security_audit_events (at, actor, action, detail_json) \
                     SELECT ?, ?, ?, ? WHERE {}",
                    claimed().0
                ),
                {
                    let mut params = vec![
                        batch::text(&now_text),
                        batch::text(&actor),
                        batch::text(action),
                        batch::text(&format!(r#"{{"user_id":{user_id}}}"#)),
                    ];
                    params.extend(claimed().1);
                    params
                },
            ),
            guarded(
                "DELETE FROM recovery_cancels WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            // The completed notice is owed from here on: a notice an
            // earlier recovery still owes is replaced by this one.
            guarded(
                "DELETE FROM recovery_notices WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            batch::exec(
                &format!(
                    "INSERT INTO recovery_notices (user_id, email, completed_at) \
                     SELECT ?, ?, ? WHERE {}",
                    claimed().0
                ),
                {
                    let mut params = vec![
                        batch::int(user_id),
                        batch::text(&row.email),
                        batch::text(&now_text),
                    ];
                    params.extend(claimed().1);
                    params
                },
            ),
            batch::exec(
                "DELETE FROM recovery_requests WHERE user_id = ? AND completes_at = ?",
                vec![batch::int(user_id), batch::text(COMPLETE_CLAIM)],
            ),
        ];
        let spent_index = statements.len() - 1;
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-complete-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, spent_index) != 1 {
            return Ok(None);
        }
        // The batch deleted the sealed authenticator secret, so drop any
        // plaintext the process still caches for it.
        crate::secrets::cache_invalidate_account(&user_id.to_string());
        Ok(Some(CompletedRecovery {
            revoked_sessions: batch::rows_affected(&reply, 3),
            notice: OwedRecoveryNotice {
                user_id,
                email: row.email,
                completed_at: now,
            },
        }))
    }

    /// Recovery-completed notices still owed that no sender holds a fresh
    /// claim on, by user id.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time; a claim older than the lease is taken
    ///   over.
    /// * `limit` - Most notices to return.
    ///
    /// # Errors
    ///
    /// An error when the read fails.
    pub async fn owed_recovery_notices(
        &self,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<OwedRecoveryNotice>> {
        let stale = (now - ALERT_CLAIM_LEASE).to_rfc3339();
        Ok(recovery_notices::Entity::find()
            .filter(
                sea_orm::Condition::any()
                    .add(recovery_notices::Column::ClaimedAt.is_null())
                    .add(recovery_notices::Column::ClaimedAt.lte(stale)),
            )
            .order_by_asc(recovery_notices::Column::UserId)
            .limit(limit.clamp(1, 1000).min(self.result_row_cap()))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .filter_map(owed_notice)
            .collect())
    }

    /// Claims an owed recovery-completed notice for one sender, only while
    /// it is still owed and no other sender holds a fresh claim.
    ///
    /// # Arguments
    ///
    /// * `notice` - The owed notice.
    /// * `now` - The claim's time, which [`Self::finish_recovery_notice`]
    ///   is given back.
    ///
    /// # Returns
    ///
    /// Whether the caller should send it.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn claim_recovery_notice(
        &self,
        notice: &OwedRecoveryNotice,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let stale = (now - ALERT_CLAIM_LEASE).to_rfc3339();
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-notice-claim-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE recovery_notices SET claimed_at = ? \
                     WHERE user_id = ? AND completed_at = ? \
                     AND (claimed_at IS NULL OR claimed_at <= ?)",
                    vec![
                        batch::text(&now.to_rfc3339()),
                        batch::int(notice.user_id),
                        batch::text(&notice.completed_at.to_rfc3339()),
                        batch::text(&stale),
                    ],
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// Ends a claim on an owed recovery-completed notice: deletes it once
    /// the mail queue took it (or it is not owed after all), or releases
    /// the claim so the next sweep tries again.
    ///
    /// # Arguments
    ///
    /// * `notice` - The owed notice.
    /// * `claimed_at` - The `now` the caller's
    ///   [`Self::claim_recovery_notice`] wrote; a claim another sender
    ///   took over since is left alone.
    /// * `sent` - Whether the notice is no longer owed.
    ///
    /// # Returns
    ///
    /// Whether the caller still held the claim.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn finish_recovery_notice(
        &self,
        notice: &OwedRecoveryNotice,
        claimed_at: DateTime<Utc>,
        sent: bool,
    ) -> Result<bool> {
        let sql = if sent {
            "DELETE FROM recovery_notices \
             WHERE user_id = ? AND completed_at = ? AND claimed_at = ?"
        } else {
            "UPDATE recovery_notices SET claimed_at = NULL \
             WHERE user_id = ? AND completed_at = ? AND claimed_at = ?"
        };
        let reply = self
            .execute_host_batch(batch::request(
                &format!("recovery-notice-done-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    sql,
                    vec![
                        batch::int(notice.user_id),
                        batch::text(&notice.completed_at.to_rfc3339()),
                        batch::text(&claimed_at.to_rfc3339()),
                    ],
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }
}
