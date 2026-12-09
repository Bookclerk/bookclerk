//! SeaORM entity for the `store_feed_lists` table (composite primary key).

use sea_orm::entity::prelude::*;

/// When a storefront instance last answered `listFeeds` in one marketplace
/// (`DeriveEntityModel`), whether or not the answer named any feeds.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "store_feed_lists")]
pub struct Model {
    /// The storefront instance: its plugin instance id, or its PluginKey
    /// when it has none.
    #[sea_orm(primary_key, auto_increment = false)]
    pub store_key: String,
    /// Marketplace the storefront was asked about (`us`, `uk`, …).
    #[sea_orm(primary_key, auto_increment = false)]
    pub marketplace: String,
    /// RFC 3339 time of that `listFeeds` answer.
    pub listed_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
