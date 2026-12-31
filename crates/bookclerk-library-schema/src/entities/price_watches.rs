//! SeaORM entity for the `price_watches` table (composite primary key):
//! when each store was last asked what a watched book costs.

use sea_orm::entity::prelude::*;

/// When one store was last asked about one watched book (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "price_watches")]
pub struct Model {
    /// The store's PluginKey.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The wished or recommended recording asked about.
    #[sea_orm(primary_key, auto_increment = false)]
    pub card_key: String,
    /// RFC 3339 time the store was last asked, whether it answered or not.
    pub asked_at: String,
    /// `0` when the store last said that it does not sell the book, else `1`.
    pub sold: i64,
    /// The product the store last named for the book; `None` until it did.
    pub product_id: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
