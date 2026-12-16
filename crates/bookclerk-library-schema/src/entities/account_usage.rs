//! SeaORM entity for `account_usage`: the units a metadata provider spent
//! on one account in one UTC day, against its `[metadata]` daily budget.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "account_usage")]
pub struct Model {
    /// Provenance-qualified PluginKey that owns the account.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// Store account id, unique within one plugin key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub account_id: String,
    /// The UTC date the units were spent on (`YYYY-MM-DD`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub day: String,
    /// Units charged that day.
    pub units: i64,
    /// RFC 3339 time of the last charge.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
