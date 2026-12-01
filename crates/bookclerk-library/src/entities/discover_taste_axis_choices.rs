//! SeaORM entity for the `discover_taste_axis_choices` table (composite primary key).

use sea_orm::entity::prelude::*;

/// A patron's name or weight for one axis of their taste profile
/// (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_taste_axis_choices")]
pub struct Model {
    /// Discover subject the choice belongs to (`operator`, `user:<id>`, `portal:<id>`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// The axis's stable id in the subject's profile (`ax_` and ten hex digits).
    #[sea_orm(primary_key, auto_increment = false)]
    pub axis_id: String,
    /// The name the patron gave the axis; `None` keeps the name the profile gives it.
    pub name: Option<String>,
    /// How much the axis should count: `less`, `usual` or `more`.
    pub importance: String,
    /// RFC 3339 timestamp of the last change.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
