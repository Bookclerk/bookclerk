//! SeaORM entity for `edition_evidence_checks`: what a book's own files
//! said against what the acquire expected (`store::evidence_checks`).

use sea_orm::entity::prelude::*;

/// Row shape for one checked source of one edition.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_evidence_checks")]
pub struct Model {
    /// The edition (`editions.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// `delivery` or `upload`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub source_kind: String,
    /// Which delivery or upload batch was checked.
    #[sea_orm(primary_key, auto_increment = false)]
    pub source_id: String,
    /// `consistent`, `inconclusive` or `mismatch`.
    pub verdict: String,
    /// The mismatch reasons, comma-separated; empty unless a mismatch.
    pub reasons: String,
    /// RFC 3339 time of the check.
    pub checked_at: String,
    /// RFC 3339 time an Administrator marked the mismatch reviewed.
    pub reviewed_at: Option<String>,
    /// Who marked it (`users.id`); `None` for the operator or no mark.
    pub reviewed_by_user_id: Option<i64>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
