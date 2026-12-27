//! SeaORM entity for `notify_provider_ids`: every id a service gave a sent
//! message, one per attempt that got one, and every message id of the
//! notifier's own that a later attempt replaced.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "notify_provider_ids")]
pub struct Model {
    /// Notifier instance that sent the message.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_instance_id: String,
    /// The service's id for one attempt's message, or the notifier's own id
    /// for an earlier attempt.
    #[sea_orm(primary_key, auto_increment = false)]
    pub provider_id: String,
    /// The `notify_deliveries` or `account_mail` row the attempt was for.
    #[sea_orm(primary_key, auto_increment = false)]
    pub owner_id: String,
    /// RFC 3339 time it was recorded.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
