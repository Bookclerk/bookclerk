//! SeaORM entity for the `person_held_works` table (composite primary key).

use sea_orm::entity::prelude::*;

/// A work a person holds on store accounts linked to them in another of
/// their libraries: taste evidence here, never a holding
/// (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_held_works")]
pub struct Model {
    /// The local user the evidence is about (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The local work held elsewhere (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// RFC 3339 timestamp when the evidence first arrived.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
