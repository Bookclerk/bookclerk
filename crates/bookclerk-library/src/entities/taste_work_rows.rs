//! SeaORM entity for `taste_work_rows`: what Discover reads of each work
//! for a taste, kept current work by work.
//!
//! One row per work a refresh has looked at, written by
//! [`crate::LibraryStore::refresh_library_works`]. A held work's row
//! carries its `TasteTitle` as JSON (the first piece of it; a title wider
//! than one piece continues in `taste_work_row_parts`); an unheld work
//! keeps an empty row as the refresh fence.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "taste_work_rows")]
pub struct Model {
    /// The work (`works.id`); a podcast episode has a row of its own.
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// 1 while the library holds the work, 0 for the fence of an unheld
    /// one.
    pub held: i64,
    /// Lowercase hex SHA-256 of the whole JSON title; empty for an unheld
    /// work.
    pub digest: String,
    /// How many pieces the JSON title is cut into, this row's `body`
    /// being the first; 0 for an unheld work.
    pub parts: i64,
    /// RFC 3339 time, to the microsecond, at which the refresh that wrote
    /// the row started reading; a write only replaces a row stamped no
    /// later.
    pub refreshed_at: String,
    /// The first piece of the JSON title; empty for an unheld work.
    pub body: String,
    /// What the `*held` counter read after the last write that added,
    /// removed or changed this row's held title; 0 for a row that never
    /// held one. A reader that kept the titles as of one counter value
    /// reads the rows with a `rev` above it.
    pub rev: i64,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
