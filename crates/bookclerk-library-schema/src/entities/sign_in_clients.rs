//! SeaORM entity for `sign_in_clients`: the clients that completed a sign-in
//! to an account (`store::sign_in_throttle`).

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "sign_in_clients")]
pub struct Model {
    /// The account, as `sign_in_counts.account` names it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub account: String,
    /// Keyed hash of the client's address.
    #[sea_orm(primary_key, auto_increment = false)]
    pub client: String,
    /// Unix milliseconds of its last completed sign-in.
    pub last_used_ms: i64,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
