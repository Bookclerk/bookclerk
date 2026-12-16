//! SeaORM entity for the `catalog_fill_calls` table (composite primary
//! key): listing calls the `catalog_fill` job made to one store on one day.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "catalog_fill_calls")]
pub struct Model {
    /// The store's plugin key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub scheme: String,
    /// The UTC day (`YYYY-MM-DD`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub day: String,
    /// Listing calls made that day.
    pub calls: i64,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
