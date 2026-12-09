//! SeaORM entity for `entity_catalog_ids`: the global catalog id of a local
//! work, edition, series or contributor (`docs/adr/global-catalog.md`).

use sea_orm::entity::prelude::*;

/// One local row's catalog id.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "entity_catalog_ids")]
pub struct Model {
    /// `work`, `edition`, `series` or `contributor`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub target_kind: String,
    /// The local row's id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub target_id: String,
    /// The catalog id: a type letter and 26 Crockford base32 characters.
    pub catalog_id: String,
    /// RFC 3339 time it was recorded.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
