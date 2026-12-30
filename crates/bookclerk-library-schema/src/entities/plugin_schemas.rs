//! SeaORM entity for the `plugin_schemas` table.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_schemas")]
pub struct Model {
    /// Canonical plugin key the schema belongs to.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// Manifest id (display alias) at pin time.
    pub manifest_id: String,
    /// SHA-256 of the normalized settings schema (not of the manifest bytes).
    pub schema_sha256: String,
    /// Semver package version that produced the pinned schema.
    pub package_version: String,
    /// `SettingsSchema` revision stored in `settings_json`.
    pub schema_version: i64,
    /// JSON `SettingsSchema` body.
    pub settings_json: String,
    /// JSON array of the families the pinned version provides, by wire
    /// name (`["output"]` for a storage plugin), derived from its manifest.
    pub families_json: String,
    /// JSON array of the pinned version's `[[account_permissions]]`, so an
    /// account's owner can be asked in the plugin's words on a node that
    /// does not run it.
    pub account_permissions_json: String,
    /// RFC 3339 timestamp of the last pin.
    pub recorded_at: String,
    /// Host that recorded the last pin.
    pub recorded_by_node: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
