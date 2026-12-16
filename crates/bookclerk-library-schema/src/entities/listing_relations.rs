//! SeaORM entity for the `listing_relations` table (composite primary key):
//! the titles a store relates to one of its listings ("listeners also
//! enjoyed"), as the `catalog_fill` job last read them.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "listing_relations")]
pub struct Model {
    /// The listing the store relates titles to (`store_listings.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub from_listing_id: String,
    /// What kind of relation the store showed: `related` (its own related
    /// list for the listing).
    #[sea_orm(primary_key, auto_increment = false)]
    pub kind: String,
    /// A related listing of the same store (`store_listings.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub to_listing_id: String,
    /// Position in the store's list, from 0.
    pub rank: i64,
    /// RFC 3339 timestamp of the read that stored the row.
    pub observed_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
