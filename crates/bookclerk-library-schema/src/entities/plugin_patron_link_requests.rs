//! SeaORM entity for the `plugin_patron_link_requests` table: the
//! one-time address a plugin was given to link an outside account.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_patron_link_requests")]
pub struct Model {
    /// Provenance-qualified PluginKey of the plugin.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The outside account's own id, as the plugin names it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub external_id: String,
    /// SHA-256 of the address's token, in hex.
    pub token_hash: String,
    /// How the plugin names the account, shown where the patron confirms.
    pub label: String,
    /// When the address stops working, Unix milliseconds.
    pub expires_at_ms: i64,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
