//! SeaORM entity for `notify_destinations`: where one notifier instance
//! sends, either a library channel or one patron's personal address.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "notify_destinations")]
pub struct Model {
    /// Random UUID; the `destinationId` the notifier sees.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// Notifier plugin instance that sends to this destination.
    pub plugin_instance_id: String,
    /// `channel` or `personal`.
    pub kind: String,
    /// Patron who owns a personal destination; `None` for a channel.
    pub user_id: Option<i64>,
    /// Name shown to administrators or the patron; never a secret.
    pub label: String,
    /// Address document of a personal destination, sealed with the library
    /// key for this row, its notifier instance and its owner (base64);
    /// empty for a channel.
    pub address_sealed: String,
    /// Nonce of [`Self::address_sealed`] (base64); empty for a channel.
    pub address_nonce: String,
    /// Permanent send failures since the last delivery.
    pub failure_count: i64,
    /// RFC 3339 time the destination was paused; `None` while active.
    pub paused_at: Option<String>,
    /// Why it was paused (the last failure reason).
    pub paused_reason: Option<String>,
    /// RFC 3339 time it was last resumed: a report about an older message
    /// does not pause it again.
    pub resumed_at: Option<String>,
    /// Where its last delivered message landed (`discord:channel:1234`);
    /// `None` until a notifier says.
    pub last_place: Option<String>,
    /// RFC 3339 creation time.
    pub created_at: String,
    /// RFC 3339 time of the last write.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
