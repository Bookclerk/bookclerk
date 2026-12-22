//! SeaORM entity for the `store_wanted_titles` table.

use sea_orm::entity::prelude::*;

/// One entry of a store account's want-to-read list that was already
/// considered for its patron's wishlist.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "store_wanted_titles")]
pub struct Model {
    /// The account's provenance-qualified plugin key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The store's account id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub account_id: String,
    /// The store's own reference for the title.
    #[sea_orm(primary_key, auto_increment = false)]
    pub store_ref: String,
    /// RFC 3339 time the entry was first seen.
    pub seen_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
