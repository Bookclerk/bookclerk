//! SeaORM entity for the `discover_store_calls` table.

use sea_orm::entity::prelude::*;

/// One cached storefront answer shared by every Discover subject (`DeriveEntityModel`).
///
/// Two people whose seeds ask a store the same question inside the cache
/// window reuse one call. The answer is stored parsed: its listings are
/// `store_listings` rows, referenced in order from
/// `discover_store_call_hits`.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_store_calls")]
pub struct Model {
    /// Surrogate primary key assigned by the database.
    #[sea_orm(primary_key)]
    pub id: i64,
    /// SHA-256 hex of the store, call kind and query; unique per question.
    #[sea_orm(unique)]
    pub call_key: String,
    /// Storefront plugin id that answered.
    pub source: String,
    /// How long the answer is kept: `daily`, or `edition_lookup` for a
    /// lookup of one ISBN.
    pub kind: String,
    /// RFC 3339 timestamp of the call whose answer readers see. The Unix
    /// epoch (expired) while the first answer is being written.
    pub fetched_at: String,
    /// Random token of the write whose hits are the cached answer; empty
    /// while there is none yet.
    pub writer: String,
    /// Random token of a replacement still being written; empty when none
    /// is. A later replacement takes the row over by writing its own token
    /// here; the hits of an older one still in progress are then refused,
    /// so two answers are never mixed.
    pub staged: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
