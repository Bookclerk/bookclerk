//! SeaORM entity for `engagement_open_images`: open images sent, so each counts once.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "engagement_open_images")]
pub struct Model {
    /// Lowercase hex SHA-256 of the image's random number.
    #[sea_orm(primary_key, auto_increment = false)]
    pub nonce_hash: String,
    /// The campaign.
    pub campaign: String,
    /// The run of the campaign.
    pub run: String,
    /// The write that counted it as opened; empty until then.
    pub opened_batch: Option<String>,
    /// Date (`YYYY-MM-DD`) it stops counting.
    pub expires_on: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
