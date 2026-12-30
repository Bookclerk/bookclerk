//! SeaORM entity for `engagement_exposures`: one place in one campaign run that showed
//! a patron a page.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "engagement_exposures")]
pub struct Model {
    /// Exposure id (hyphenated UUID).
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// The patron (`users.id`).
    pub user_id: i64,
    /// `email` or `discover`.
    pub surface: String,
    /// The campaign.
    pub campaign: String,
    /// The run of the campaign.
    pub run: String,
    /// The place in the message or on the page.
    pub placement: String,
    /// Path of the page it leads to.
    pub landing: String,
    /// RFC 3339 time it was planned.
    pub created_at: String,
    /// RFC 3339 time it was shown; empty until the message goes out.
    pub shown_at: Option<String>,
    /// The write that recorded `shown_at`.
    pub shown_batch: Option<String>,
    /// RFC 3339 time of the first confirmed visit.
    pub visited_at: Option<String>,
    /// The write that recorded the visit.
    pub visit_batch: Option<String>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
