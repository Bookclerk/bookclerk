//! SeaORM entity for `engagement_totals`: the totals of one campaign run, which name
//! nobody.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "engagement_totals")]
pub struct Model {
    /// The campaign.
    #[sea_orm(primary_key, auto_increment = false)]
    pub campaign: String,
    /// The run of the campaign.
    #[sea_orm(primary_key, auto_increment = false)]
    pub run: String,
    /// `email` or `discover`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub surface: String,
    /// RFC 3339 time the first patron was shown something in it.
    pub first_at: String,
    /// Patrons shown something in it.
    pub patrons: i64,
    /// Pages shown.
    pub exposures: i64,
    /// Confirmed visits.
    pub visits: i64,
    /// Visits followed by a wish.
    pub wishes: i64,
    /// Visits followed by the library getting the book.
    pub acquisitions: i64,
    /// Visits followed by starting the book.
    pub starts: i64,
    /// Visits followed by finishing it.
    pub finishes: i64,
    /// Patrons sent a message with the open image.
    pub open_patrons: i64,
    /// Messages that carried the open image.
    pub open_images: i64,
    /// Open images fetched, once each.
    pub opens: i64,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
