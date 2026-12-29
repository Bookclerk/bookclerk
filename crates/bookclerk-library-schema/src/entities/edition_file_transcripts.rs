//! SeaORM entity for `edition_file_transcripts`: what the `transcribe`
//! job made of one stored audio file (`docs/adr/transcripts.md`). Written
//! by `crate::LibraryStore::store_copy_transcript`, one row for every
//! audio file of the copy that was listened to, all made readable
//! together by [`Model::complete`].

use sea_orm::entity::prelude::*;

/// One audio file's part in a transcript.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_file_transcripts")]
pub struct Model {
    /// Output destination id of the audio file.
    #[sea_orm(primary_key, auto_increment = false)]
    pub destination: String,
    /// Storage key of the audio file on that destination.
    #[sea_orm(primary_key, auto_increment = false)]
    pub storage_key: String,
    /// The edition the audio belongs to.
    pub edition_id: String,
    /// The audio file row's `written_at` when it was read (RFC 3339).
    pub written_at: String,
    /// How much of the copy was listened to: `sample` or `full`.
    pub mode: String,
    /// `ok`, or `unreadable` for audio the media worker could not decode.
    pub status: String,
    /// Full name of the speech model that wrote the text
    /// (`@<plugin>/<model>`); empty for an unreadable copy.
    pub model: String,
    /// The model's revision when it wrote the text; empty for an
    /// unreadable copy.
    pub revision: String,
    /// Storage key of the transcript file beside the audio; empty when
    /// the file has none.
    pub transcript_key: String,
    /// Where the file starts in the copy's running time, in milliseconds.
    pub offset_ms: i64,
    /// The file's length, in milliseconds; 0 when unknown.
    pub duration_ms: i64,
    /// How much of the file was listened to, in milliseconds.
    pub covered_ms: i64,
    /// Words written for the file.
    pub words: i64,
    /// Names the write that stored the copy's rows.
    pub write_id: String,
    /// How many files the copy had when it was listened to. Fewer complete
    /// rows of the write than this are what is left of it once a file went.
    pub copy_files: i64,
    /// 1 once every row of the write is stored; rows with 0 are an
    /// unfinished write.
    pub complete: i64,
    /// When the text was made (RFC 3339).
    pub computed_at: String,
}

/// No relations are navigated through the ORM.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
