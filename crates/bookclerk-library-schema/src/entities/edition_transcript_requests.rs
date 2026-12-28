//! SeaORM entity for `edition_transcript_requests`: the editions someone
//! asked a full transcript of (`docs/adr/transcripts.md`). Written by
//! `crate::LibraryStore::request_full_transcript`.

use sea_orm::entity::prelude::*;

/// One edition to transcribe in full.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_transcript_requests")]
pub struct Model {
    /// The edition.
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// When it was asked for (RFC 3339).
    pub requested_at: String,
}

/// No relations are navigated through the ORM.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
