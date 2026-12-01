//! SeaORM entity for the `discover_taste_exclusions` table (composite primary key).

use sea_orm::entity::prelude::*;

/// A work a patron asked to leave out of their taste (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_taste_exclusions")]
pub struct Model {
    /// Discover subject the exclusion belongs to (`operator`, `user:<id>`, `portal:<id>`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// The work left out (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// RFC 3339 timestamp when it was left out.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
