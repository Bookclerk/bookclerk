//! SeaORM entity for the `price_watch_asks` table: how many watched books each
//! store was asked about, and when, for its daily budget.

use sea_orm::entity::prelude::*;

/// One lookup of watched books at one store (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "price_watch_asks")]
pub struct Model {
    /// Random id of the lookup.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// The store's PluginKey.
    pub plugin_key: String,
    /// RFC 3339 time it was asked, whether it answered or not.
    pub asked_at: String,
    /// How many books it was asked about.
    pub books: i64,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
