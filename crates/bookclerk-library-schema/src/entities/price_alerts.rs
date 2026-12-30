//! SeaORM entity for the `price_alerts` table (composite primary key): the
//! last lower price each patron was told of.

use sea_orm::entity::prelude::*;

/// What one patron was last told about one recording's price
/// (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "price_alerts")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The work on sale (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// The recording it was watched in (`editions.id`); empty for any.
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// ISO 4217 code of the price.
    #[sea_orm(primary_key, auto_increment = false)]
    pub currency: String,
    /// PluginKey of the store that asked the price.
    pub plugin_key: String,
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
