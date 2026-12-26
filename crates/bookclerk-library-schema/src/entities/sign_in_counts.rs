//! SeaORM entity for `sign_in_counts`: sign-in attempts that missed, per
//! account and step (`store::sign_in_throttle`).

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "sign_in_counts")]
pub struct Model {
    /// `user:<id>`, or a numbered slot shared by names (`name:<n>`,
    /// `integration:<n>`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub account: String,
    /// The step of signing in the attempts were for.
    #[sea_orm(primary_key, auto_increment = false)]
    pub step: String,
    /// Keyed hash of a client the account knows; empty for the count all
    /// other clients share.
    #[sea_orm(primary_key, auto_increment = false)]
    pub client: String,
    /// Random id of this run of the count, new whenever `failures` starts
    /// over.
    pub run: String,
    /// Attempts counted since the last lockout ended.
    pub failures: i64,
    /// Lockouts that ended since the account's last success.
    pub lockouts: i64,
    /// Unix milliseconds of the last counted attempt.
    pub last_attempt_ms: i64,
    /// Unix milliseconds at which the lockout ends, when there is one.
    pub locked_until_ms: Option<i64>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
