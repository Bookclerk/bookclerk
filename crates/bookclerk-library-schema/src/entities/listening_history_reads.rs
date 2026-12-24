//! SeaORM entity for `listening_history_reads`: how far each integration's
//! listening history was read.

use sea_orm::entity::prelude::*;

/// Row shape for one integration.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "listening_history_reads")]
pub struct Model {
    /// The integration's provider id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub provider: String,
    /// The plugin's own mark after the last page stored; empty before the
    /// first.
    pub cursor: String,
    /// Digest of which of the provider's users were linked to which
    /// patrons when the pass began.
    pub people: String,
    /// RFC 3339 time the pass over the whole history began.
    pub since: String,
    /// RFC 3339 time of the last page stored.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
