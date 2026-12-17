//! SeaORM entity for the `edition_timeline_cuts` table: host-side
//! storage of how much of the store's timeline each edition's stored copy
//! leaves out, which store personal-state sync shifts positions by (see
//! `docs/adr/store-personal-state.md`). Guests never read it.

use sea_orm::entity::prelude::*;

/// How much of the store's timeline one edition's stored copy leaves out.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_timeline_cuts")]
pub struct Model {
    /// The edition (`editions.id`) whose copy this describes.
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// Milliseconds of the store's timeline cut from the start of the copy
    /// (Audible's brand intro when trimming is on); `0` when none was.
    pub lead_in_ms: i64,
    /// Milliseconds of the store's timeline cut from the end of the copy
    /// (Audible's brand outro); `0` when none was.
    pub tail_ms: i64,
    /// RFC 3339 time the acquire that made the copy recorded it.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
