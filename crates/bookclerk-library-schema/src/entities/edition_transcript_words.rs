//! SeaORM entity for `edition_transcript_words`: the words of an edition's
//! transcript and how often each is said, for the search index
//! (`docs/adr/transcripts.md`, *Words*). Written by
//! `crate::LibraryStore::store_transcript_words`, segment 0 last.

use sea_orm::entity::prelude::*;

/// One segment of a transcript's words.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_transcript_words")]
pub struct Model {
    /// The edition that was listened to.
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// The transcript the words are of (`edition_file_transcripts.write_id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub write_id: String,
    /// Position of the segment, from 0.
    #[sea_orm(primary_key, auto_increment = false)]
    pub seq: i64,
    /// The words and their counts (`bookclerk_transcript::words`).
    pub data: Vec<u8>,
}

/// No relations are navigated through the ORM.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
