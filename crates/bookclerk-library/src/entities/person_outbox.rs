//! SeaORM entity for `person_outbox`: records of a person's own state
//! waiting to go out on one link (`store::person_records`).

use sea_orm::entity::prelude::*;

/// One record queued on one link.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_outbox")]
pub struct Model {
    /// Queue position; the other side's pull cursor counts in it, so a
    /// copy keeps it.
    #[sea_orm(primary_key)]
    pub id: i64,
    /// The link it goes out on (`person_links.link_id`).
    pub link_id: String,
    /// The person (`users.id`).
    pub user_id: i64,
    /// The record's kind (`person_records.kind`).
    pub kind: String,
    /// The record's key (`person_records.record_key`).
    pub record_key: String,
    /// RFC 3339 time it was queued.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
