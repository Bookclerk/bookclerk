//! SeaORM entity for the `listing_price_history` table (composite primary
//! key): the prices a listing had, one row per stretch without a change.

use sea_orm::entity::prelude::*;

/// One stretch of time a listing's price stayed the same for one audience
/// (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "listing_price_history")]
pub struct Model {
    /// The `store_listings` row priced.
    #[sea_orm(primary_key, auto_increment = false)]
    pub listing_id: String,
    /// `non_member` (no account at the store) or `member`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub audience: String,
    /// RFC 3339 time the store first quoted this price.
    #[sea_orm(primary_key, auto_increment = false)]
    pub first_seen_at: String,
    /// RFC 3339 time it last did, written at most once an hour.
    pub last_seen_at: String,
    /// Price in minor units of [`Self::currency`]; `0` is free.
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code.
    pub currency: Option<String>,
    /// What a sale lowered the price from, in the same minor units.
    pub regular_price_cents: Option<i64>,
    /// Price in the store's credits.
    pub credit_price: Option<i64>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
