//! SeaORM entity for `engagement_exposure_works`: the works one exposure showed.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "engagement_exposure_works")]
pub struct Model {
    /// The exposure.
    #[sea_orm(primary_key, auto_increment = false)]
    pub exposure_id: String,
    /// The work.
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
