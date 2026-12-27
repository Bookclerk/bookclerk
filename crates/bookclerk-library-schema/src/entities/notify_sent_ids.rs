//! SeaORM entity for `notify_sent_ids`: every id a service or its notifier
//! gave a sent message, for each attempt that got one.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "notify_sent_ids")]
pub struct Model {
    /// Notifier instance that sent the message.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_instance_id: String,
    /// The service's id for one attempt's message, or the notifier's own.
    #[sea_orm(primary_key, auto_increment = false)]
    pub sent_id: String,
    /// The `notify_deliveries` or `account_mail` row the attempt was for.
    #[sea_orm(primary_key, auto_increment = false)]
    pub owner_id: String,
    /// Which attempt it was, from 1.
    #[sea_orm(primary_key, auto_increment = false)]
    pub attempt: i64,
    /// JSON list of the recipient keys that attempt handed the message over
    /// for; `None` when it was for everyone.
    pub recipients: Option<String>,
    /// RFC 3339 time it was recorded.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
