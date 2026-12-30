//! SeaORM entity for `engagement_conversions`: what a patron did with a work after
//! visiting it from a campaign.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "engagement_conversions")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The work.
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// `wishlist`, `acquisition`, `started` or `finished`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub kind: String,
    /// The visited exposure it is counted for.
    pub exposure_id: String,
    /// The write that recorded it.
    pub batch_id: String,
    /// RFC 3339 time it happened.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
