//! SeaORM entity for `taste_row_marks`: held works whose taste row a
//! write asked to refresh and no refresh has caught up with yet.
//!
//! The write marks the work in its own batch; a refresh of the work
//! removes the mark in the batch that writes the work's taste row. A mark
//! left behind means the refresh after the write failed, and the
//! heartbeat refreshes the work again.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "taste_row_marks")]
pub struct Model {
    /// The marked work (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// RFC 3339 time (microseconds, UTC) of the latest write that marked
    /// the work.
    pub marked_at: String,
    /// A value new with every write that marks the work. A refresh
    /// removes the mark only while it still carries the token the
    /// refresh read before it read the work, so a write that commits
    /// while the refresh runs keeps its mark whatever the clocks say.
    pub token: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
