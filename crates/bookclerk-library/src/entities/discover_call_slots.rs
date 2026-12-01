//! Durable storefront calls charged to one subject fetch.

use sea_orm::entity::prelude::*;

/// One call reserved before sending an uncached request to the store.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discover_call_slots")]
pub struct Model {
    /// Original subject job that allocated the allowances.
    #[sea_orm(primary_key, auto_increment = false)]
    pub fetch_id: String,
    /// Stable storefront instance identity (plugin key for an uninstanced source).
    #[sea_orm(primary_key, auto_increment = false)]
    pub store_id: String,
    /// Zero-based call number within the allowance for this store.
    #[sea_orm(primary_key, auto_increment = false)]
    pub slot: i64,
    /// Cache key of the request that consumed this slot.
    pub request_key: String,
}

/// Relations used by SeaORM. The schema cascades deletion with the parent job.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
