//! SeaORM entity for the `catalog_intake` table (text primary key): store
//! work the `intake_drain` job does in batches.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "catalog_intake")]
pub struct Model {
    /// Intake id (a random UUID).
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// What is waiting: `wish` (a wish's store lookups and prices).
    pub kind: String,
    /// What it is for: the wish's uuid.
    pub subject: String,
    /// JSON the job reads, written by the host when the item was accepted.
    pub payload: String,
    /// RFC 3339 timestamp when the item was accepted.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
