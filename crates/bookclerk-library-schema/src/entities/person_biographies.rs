//! SeaORM entity for the `person_biographies` table.

use sea_orm::entity::prelude::*;

/// The biography this library wrote for one author or narrator
/// (`DeriveEntityModel`). It is shown instead of what the stores and the
/// metadata providers say.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_biographies")]
pub struct Model {
    /// The person (`contributors.id`), or an id that merged into another
    /// (`entity_merges`) since the text was written.
    #[sea_orm(primary_key, auto_increment = false)]
    pub contributor_id: String,
    /// The biography as plain text.
    pub biography: String,
    /// RFC 3339 time it was last written.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
