//! SeaORM entity for the `store_personal_baseline` table.

use sea_orm::entity::prelude::*;

/// What Bookclerk and a store last agreed on for one title of one account.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "store_personal_baseline")]
pub struct Model {
    /// The account's provenance-qualified plugin key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The store's account id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub account_id: String,
    /// The store's product id of the title.
    #[sea_orm(primary_key, auto_increment = false)]
    pub product_id: String,
    /// The agreed values, as JSON (one optional value per field).
    pub state: String,
    /// RFC 3339 time the baseline was recorded.
    pub synced_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
