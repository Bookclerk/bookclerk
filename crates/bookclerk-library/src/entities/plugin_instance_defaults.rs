//! The instance selected for unpinned jobs of a plugin key.

use sea_orm::entity::prelude::*;

/// One plugin key's default instance.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_instance_defaults")]
pub struct Model {
    /// Canonical plugin key used to look up the default.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// Instance to which unpinned jobs are routed.
    pub plugin_instance_id: String,
}

/// Relations used by SeaORM. The schema references the instance row.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
