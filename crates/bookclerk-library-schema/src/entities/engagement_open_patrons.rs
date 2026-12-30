//! SeaORM entity for `engagement_open_patrons`: which patrons a campaign run sent an open image.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "engagement_open_patrons")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The campaign.
    #[sea_orm(primary_key, auto_increment = false)]
    pub campaign: String,
    /// The run of the campaign.
    #[sea_orm(primary_key, auto_increment = false)]
    pub run: String,
    /// The write that made the row and counted the patron.
    pub batch_id: String,
    /// Date (`YYYY-MM-DD`) of the first such message.
    pub sent_on: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
