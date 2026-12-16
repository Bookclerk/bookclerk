//! SeaORM entity for `recovery_requests`: a user's pending recovery
//! without a second factor (`docs/adr/notifications.md` decision 8).

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "recovery_requests")]
pub struct Model {
    /// The user recovering; one pending recovery per user.
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// Argon2id PHC hash of the password the recovery sets when it
    /// completes.
    pub password_hash: String,
    /// The verified address the reset link went to; notices go there and
    /// the recovery completes only while the user still has it, verified.
    pub email: String,
    /// The account's role when the recovery started (`owner`,
    /// `administrator` or `member`), which `completes_at` was computed
    /// for; the wait completes the recovery only while the account still
    /// has it.
    pub role: String,
    /// RFC 3339 time the recovery started.
    pub started_at: String,
    /// RFC 3339 time delayed recovery completes it; `None` while only an
    /// administrator's approval can.
    pub completes_at: Option<String>,
    /// RFC 3339 time the last recovery notice was queued; `None` before
    /// the first.
    pub last_notice_at: Option<String>,
    /// RFC 3339 time the other Owners were told of this recovery (or found
    /// to need no alert); `None` until then, so a failed alert is sent
    /// again.
    pub owners_alerted_at: Option<String>,
    /// RFC 3339 time a sweep took the Owner alerts on; another sweep takes
    /// them over only once that claim is old.
    pub alert_claimed_at: Option<String>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
