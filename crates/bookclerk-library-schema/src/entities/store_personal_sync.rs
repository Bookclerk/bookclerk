//! SeaORM entity for the `store_personal_sync` table.

use sea_orm::entity::prelude::*;

/// Store personal-state sync of one store account.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "store_personal_sync")]
pub struct Model {
    /// The account's provenance-qualified plugin key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The store's account id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub account_id: String,
    /// `1` while the sync runs for this account, `0` once a patron or the
    /// operator turned it off.
    pub enabled: i64,
    /// The patron (`users.id`) the baselines were recorded for; a
    /// different linked patron starts the sync over.
    pub user_id: Option<i64>,
    /// The store's opaque sync token from the last read, when it gave one.
    pub sync_token: Option<String>,
    /// RFC 3339 time of the last finished pull.
    pub pulled_at: Option<String>,
    /// RFC 3339 time of the last finished push.
    pub pushed_at: Option<String>,
    /// The last run's error, cleared by a run that succeeds.
    pub last_error: Option<String>,
    /// RFC 3339 time of the last write.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
