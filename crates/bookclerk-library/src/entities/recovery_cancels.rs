//! SeaORM entity for `recovery_cancels`: one cancel link of a user's
//! pending recovery, stored as a hash.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "recovery_cancels")]
pub struct Model {
    /// SHA-256 hex digest of the link's token (the token is never stored).
    #[sea_orm(primary_key, auto_increment = false)]
    pub token_hash: String,
    /// The user whose recovery the link cancels.
    pub user_id: i64,
    /// RFC 3339 time the link was made.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
