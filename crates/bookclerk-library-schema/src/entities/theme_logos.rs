//! SeaORM entity for `theme_logos`: the logo files of `theme_revisions`,
//! one row each so no row is larger than a database plugin may refuse.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "theme_logos")]
pub struct Model {
    /// The theme that shows the logo.
    #[sea_orm(primary_key, auto_increment = false)]
    pub revision: String,
    /// Which logo it is: `light` or `dark`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub slot: String,
    /// The PNG, at most 32 KiB.
    pub png: Vec<u8>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
