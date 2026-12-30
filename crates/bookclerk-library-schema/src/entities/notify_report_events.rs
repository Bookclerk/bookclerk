//! SeaORM entity for `notify_report_events`: delivery reports already
//! applied, so a repeated one changes nothing.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "notify_report_events")]
pub struct Model {
    /// Notifier instance that reported.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_instance_id: String,
    /// Lowercase hex SHA-256 of the service's event id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub event_hash: String,
    /// The write that recorded it.
    pub batch_id: String,
    /// RFC 3339 time it was applied.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
