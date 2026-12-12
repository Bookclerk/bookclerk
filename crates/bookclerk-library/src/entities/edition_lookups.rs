//! SeaORM entity for the `edition_lookups` table.

use sea_orm::entity::prelude::*;

/// One ISBN the metadata providers' `editions` lookup places under its work
/// (`DeriveEntityModel`): waiting, placed, not found or failed.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_lookups")]
pub struct Model {
    /// The ISBN-13 to place.
    #[sea_orm(primary_key, auto_increment = false)]
    pub isbn: String,
    /// The title the feed entry gave, used for the recorded edition.
    pub title: String,
    /// The authors the feed entry gave, comma-separated, when given.
    pub authors: Option<String>,
    /// `queued`, `placed`, `missed` or `failed`.
    pub state: String,
    /// Failed attempts since the last answer.
    pub attempts: i64,
    /// RFC 3339 time from which the row is due for a lookup.
    pub retry_at: String,
    /// The work it was placed under, when placed.
    pub work_id: Option<String>,
    /// ISBN-13s of that work's audio editions, space-separated, when
    /// placed.
    pub audio_isbns: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
