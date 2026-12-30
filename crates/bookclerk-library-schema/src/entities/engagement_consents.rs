//! SeaORM entity for `engagement_consents`: one patron's own permission for recording
//! what recommendations led to.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "engagement_consents")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// Whether their visits and what followed are recorded.
    pub visits: i64,
    /// Whether visits count toward their suggestions.
    pub taste: i64,
    /// Whether messages to them carry the open image.
    pub opens: i64,
    /// RFC 3339 time of the last change.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
