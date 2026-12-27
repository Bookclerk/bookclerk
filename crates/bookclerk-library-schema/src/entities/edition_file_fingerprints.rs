//! SeaORM entity for `edition_file_fingerprints`: the acoustic fingerprint
//! of one audio stream of a stored file (`docs/adr/audio-fingerprints.md`).
//! Written by `crate::LibraryStore::store_file_fingerprint` after the
//! print's segments (`super::edition_file_fingerprint_segments`); it
//! describes the file only while [`Model::written_at`] matches the file
//! row's.

use sea_orm::entity::prelude::*;

/// Row shape for one stream's fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_file_fingerprints")]
pub struct Model {
    /// Output destination id of the file (`local`, `s3`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub destination: String,
    /// Storage key of the file on that destination.
    #[sea_orm(primary_key, auto_increment = false)]
    pub storage_key: String,
    /// Position of the stream among the file's audio streams, from 0;
    /// below 32.
    #[sea_orm(primary_key, auto_increment = false)]
    pub stream_index: i64,
    /// The `edition_files.written_at` of the bytes the audio was read
    /// from (RFC 3339).
    pub written_at: String,
    /// How the print was made (`chromaprint-1`); prints of different
    /// algorithms cannot be compared.
    pub algorithm: String,
    /// `ok` for a print; `unreadable` for audio that could not be decoded.
    pub status: String,
    /// Number of 32-bit hashes in the print; 0 when unreadable.
    pub hashes: i64,
    /// Number of segment rows that hold the hashes.
    pub segments: i64,
    /// Length of the audio the print covers, in milliseconds.
    pub duration_ms: i64,
    /// Lowercase hex SHA-256 that names the print; empty when unreadable.
    pub digest: String,
    /// When the print was computed (RFC 3339).
    pub computed_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
