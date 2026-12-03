//! SeaORM entity for `recovery_notices`: a recovery-completed notice the
//! library still owes a patron (`docs/adr/notifications.md` decision 8).

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "recovery_notices")]
pub struct Model {
    /// The user whose recovery completed; one owed notice per user.
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The verified address the recovery was started from; the notice
    /// goes there.
    pub email: String,
    /// RFC 3339 time the recovery completed, written by the same batch
    /// that completed it.
    pub completed_at: String,
    /// RFC 3339 time a sender took the notice on; another takes it over
    /// only once that claim is old. `None` while nobody holds it.
    pub claimed_at: Option<String>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
