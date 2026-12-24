//! SeaORM entity for `person_changes`: local writes to a linked person's
//! state not yet turned into records (`store::person_records`).

use sea_orm::entity::prelude::*;

/// One changed row of one person.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_changes")]
pub struct Model {
    /// The person (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The record kind, as `person_records.kind` names it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub kind: String,
    /// The local row: an edition, bookmark or work id, or
    /// `<kind>:<entity id>` for a follow.
    #[sea_orm(primary_key, auto_increment = false)]
    pub local_ref: String,
    /// RFC 3339 time of the latest write, which versions its record.
    pub changed_at: String,
    /// Changes on every write, so a pass deletes only the marker it read.
    pub token: String,
    /// For a row a work split copied or renamed, the other of its two works:
    /// its record is made only when none is held under its key. Empty for
    /// the person's own write.
    pub split_with: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
