//! SeaORM entity for `recovery_policy`: the library's delayed
//! self-recovery waits, one row (`id = 1`) when an Owner changed them.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "recovery_policy")]
pub struct Model {
    /// Always 1.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: i64,
    /// Days a Member's delayed recovery waits; 0 turns it off.
    pub member_delay_days: i64,
    /// Days an Administrator's or Owner's delayed recovery waits; 0 turns
    /// it off.
    pub administrator_delay_days: i64,
    /// RFC 3339 time of the last change.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
