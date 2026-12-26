//! SeaORM entity for the `entity_merges` table (text primary key): a series,
//! contributor or work that turned out to be another one.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "entity_merges")]
pub struct Model {
    /// Merge id (a random UUID), which the batch that merged uses to name
    /// the row in the statements that follow it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// `series`, `contributor` or `work`.
    pub kind: String,
    /// The id that was merged away; its row no longer exists.
    pub loser_id: String,
    /// The id that holds what the loser had now (its entries, credits and
    /// store ids, or a work's expressions).
    pub survivor_id: String,
    /// RFC 3339 timestamp of the merge.
    pub merged_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
