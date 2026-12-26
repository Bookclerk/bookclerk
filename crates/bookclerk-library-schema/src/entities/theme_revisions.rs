//! SeaORM entity for `theme_revisions`: frozen themes the library uses or
//! used until lately.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "theme_revisions")]
pub struct Model {
    /// SHA-256 of `document_json`, in lower-case hex.
    #[sea_orm(primary_key, auto_increment = false)]
    pub revision: String,
    /// Plugin key of the package the theme came from.
    pub plugin_key: String,
    /// Version of that package.
    pub plugin_version: String,
    /// The frozen theme (`bookclerk_theme::Theme::to_json`), which names its
    /// logos by checksum.
    pub document_json: String,
    /// RFC 3339 time the theme was last known to be in use.
    pub last_used_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
