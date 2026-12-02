//! SeaORM entity for the `discover_tastes` table.

use sea_orm::entity::prelude::*;

/// The pointer to one subject's active Discover taste generation
/// (`DeriveEntityModel`): which immutable write in
/// `discover_taste_generations` a reader takes. Moved only by a conditional
/// activation fenced on the generation it replaces.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_tastes")]
pub struct Model {
    /// Discover subject (`operator`, `user:<id>`, `portal:<id>`); one taste each.
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// Id of the active generation (`discover_taste_generations.generation`),
    /// a random write id that is never reused.
    pub generation: String,
    /// How many activations the subject's taste has had since its pointer
    /// row was created, from 1; grows by one with each.
    pub revision: i64,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
