//! SeaORM entity for the `discover_taste_settings` table.

use sea_orm::entity::prelude::*;

/// A patron's settings for how their taste is built (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_taste_settings")]
pub struct Model {
    /// Discover subject the settings belong to (`operator`, `user:<id>`, `portal:<id>`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// Whether the library's shelves may stand in while the patron has few
    /// books of their own: `on` or `off`.
    pub library_prior: String,
    /// RFC 3339 timestamp when a choice that changes how the taste is built
    /// (an exclusion or [`Self::library_prior`]) last changed.
    pub changed_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
