//! SeaORM entity for the `discover_taste_parts` table (composite primary key).

use sea_orm::entity::prelude::*;

/// One piece of a stored taste profile too wide for one statement or cell
/// (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_taste_parts")]
pub struct Model {
    /// Discover subject the profile belongs to (`discover_tastes.subject_key`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// The write this piece belongs to; `discover_tastes.profile_version` names the one to read.
    #[sea_orm(primary_key, auto_increment = false)]
    pub version: String,
    /// The piece's place in the profile, from 0.
    #[sea_orm(primary_key, auto_increment = false)]
    pub seq: i64,
    /// The piece of the profile's JSON text, cut on a character boundary.
    pub body: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
