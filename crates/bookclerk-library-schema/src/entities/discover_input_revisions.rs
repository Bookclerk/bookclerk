//! SeaORM entity for the `discover_input_revisions` table.

use sea_orm::entity::prelude::*;

/// One counter of what Discover tastes are built from (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_input_revisions")]
pub struct Model {
    /// What the counter covers: a Discover subject key for that person's
    /// taste choices, or a library-wide key that starts with `*`
    /// (`TasteInputKey` in `bookclerk-library` names them).
    #[sea_orm(primary_key, auto_increment = false)]
    pub fence_key: String,
    /// How many covered writes committed; only ever grows.
    pub revision: i64,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
