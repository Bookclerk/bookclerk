//! SeaORM entity for the `person_notified_works` table (composite primary
//! key).

use sea_orm::entity::prelude::*;

/// A work a follow's new-title notice named for a person, here or in
/// another of their libraries: a follow check here skips a notice for it,
/// so the person hears of a title once (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_notified_works")]
pub struct Model {
    /// The local user the notice went to (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The local work the notice named (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// RFC 3339 timestamp when the notice was first recorded here.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
