//! SeaORM entity for the `plugin_patron_links` table: a plugin's
//! outside account and the patron it is linked to.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_patron_links")]
pub struct Model {
    /// Provenance-qualified PluginKey of the plugin.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The outside account's own id, as the plugin names it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub external_id: String,
    /// The patron (`users.id`) who confirmed the link.
    pub user_id: i64,
    /// How the plugin named the account when it asked.
    pub label: String,
    /// RFC 3339 time the patron confirmed.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
