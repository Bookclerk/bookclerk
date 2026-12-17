//! SeaORM entity for `person_records`: the newest version of each record
//! of a person's own state this install holds (`store::person_records`).

use sea_orm::entity::prelude::*;

/// One record of one person.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_records")]
pub struct Model {
    /// The person (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// `progress`, `bookmark`, `title_state`, `follow` or `exclusion`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub kind: String,
    /// What the record is about within its kind (a catalog id or the
    /// strongest identifier).
    #[sea_orm(primary_key, auto_increment = false)]
    pub record_key: String,
    /// The version: a hybrid logical clock written so text order is
    /// version order.
    pub version: String,
    /// The record as JSON.
    pub body: String,
    /// The local row it applied to, once resolved.
    pub target: Option<String>,
    /// The link it came over; empty for a local write.
    pub via_link: String,
    /// 0 waiting for its row, 1 written, 2 known but not carried into a row.
    pub applied: i64,
    /// RFC 3339 time of the last write.
    pub updated_at: String,
    /// RFC 3339 time a pass last found it still waiting (empty before
    /// any): waiting records are tried oldest first, so the ones that
    /// cannot land yet move to the back.
    pub waited_at: String,
    /// The version last written onto a local row; `None` when none was.
    /// Kept apart from `version` while a newer version waits or is not
    /// carried, so leaving the link it came over can undo the write.
    pub applied_version: Option<String>,
    /// The body of the version last written onto a local row.
    pub applied_body: Option<String>,
    /// The local row that version was written onto.
    pub applied_target: Option<String>,
    /// The link that version came over; empty for a local write.
    pub applied_via: Option<String>,
    /// 1 for a record with no state (a removal), swept 180 days after its
    /// last write; 0 otherwise.
    pub tombstone: i64,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
