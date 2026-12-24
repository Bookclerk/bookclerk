//! SeaORM entity for the `plugin_patron_changes` table: what a
//! plugin changed for a patron, for the patron to see.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_patron_changes")]
pub struct Model {
    /// The patron (`users.id`) the change was made for.
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// Provenance-qualified PluginKey of the plugin.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The kind of change (`crate::PluginChangeKind`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub action: String,
    /// The work, series or person changed.
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_id: String,
    /// Its name when the change was made.
    pub title: String,
    /// How often the plugin made this change to it.
    pub changes: i64,
    /// RFC 3339 time of the latest one.
    pub changed_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
