//! SeaORM entity for the `plugin_link_codes` table: the codes made in the
//! web app that a plugin can still use up.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_link_codes")]
pub struct Model {
    /// SHA-256 of the code, in hex.
    #[sea_orm(primary_key, auto_increment = false)]
    pub code_hash: String,
    /// Provenance-qualified PluginKey of the plugin the code is for.
    pub plugin_key: String,
    /// The patron it links an account to; `None` for a library's code.
    pub user_id: Option<i64>,
    /// When it was made, Unix milliseconds.
    pub made_at_ms: i64,
    /// When it stops working, Unix milliseconds.
    pub expires_at_ms: i64,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
