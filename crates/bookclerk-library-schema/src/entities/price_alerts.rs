//! SeaORM entity for the `price_alerts` table (composite primary key): the
//! last lower price each patron was told of.

use sea_orm::entity::prelude::*;

/// What one patron was last told about the price of one store's product
/// (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "price_alerts")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// PluginKey of the store that asked the price.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The marketplace it was asked in, as in `store_listings`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub marketplace: String,
    /// The store's product, as in `store_listings`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub product_id: String,
    /// ISO 4217 code of the price.
    #[sea_orm(primary_key, auto_increment = false)]
    pub currency: String,
    /// The price told, in minor units of [`Self::currency`].
    pub price_cents: i64,
    /// The price the patron waited for, in the same units, when that was why
    /// they were told; `None` for a sale.
    pub target_cents: Option<i64>,
    /// RFC 3339 time the notification was stored.
    pub alerted_at: String,
    /// RFC 3339 time the price was next seen over at that store; `None` while it lasts.
    pub ended_at: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
