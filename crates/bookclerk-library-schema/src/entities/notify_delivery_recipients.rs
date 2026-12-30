//! SeaORM entity for `notify_delivery_recipients`: what became of each
//! recipient of a delivery to several.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "notify_delivery_recipients")]
pub struct Model {
    /// The delivery.
    #[sea_orm(primary_key, auto_increment = false)]
    pub delivery_id: String,
    /// The notifier's own key for the recipient; never an address.
    #[sea_orm(primary_key, auto_increment = false)]
    pub recipient: String,
    /// Masked name shown to administrators.
    pub label: String,
    /// `accepted`, `delivered`, `ambiguous`, `deferred` or `rejected`.
    pub state: String,
    /// Sends to this recipient that ended with no answer.
    pub ambiguous_attempts: i64,
    /// Machine code of the service's answer.
    pub code: Option<String>,
    /// What the service reported later: `delayed`, `delivered`, `bounced`
    /// or `complaint`.
    pub report: Option<String>,
    /// Machine code of the report.
    pub report_code: Option<String>,
    /// RFC 3339 time the reported event happened.
    pub reported_at: Option<String>,
    /// RFC 3339 time of the last write.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
