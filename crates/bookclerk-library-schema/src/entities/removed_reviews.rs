//! SeaORM entity for the `removed_reviews` table: when a patron last took a
//! review back.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "removed_reviews")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The work the review was of (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// RFC 3339 time the patron removed it.
    pub removed_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
