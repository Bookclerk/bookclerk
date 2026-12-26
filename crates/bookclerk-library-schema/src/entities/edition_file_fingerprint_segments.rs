//! SeaORM entity for `edition_file_fingerprint_segments`: the hashes of a
//! stored fingerprint (`super::edition_file_fingerprints`), at most 2,048
//! to a row.

use sea_orm::entity::prelude::*;

/// Row shape for one segment of one stream's fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_file_fingerprint_segments")]
pub struct Model {
    /// Output destination id of the file.
    #[sea_orm(primary_key, auto_increment = false)]
    pub destination: String,
    /// Storage key of the file on that destination.
    #[sea_orm(primary_key, auto_increment = false)]
    pub storage_key: String,
    /// Position of the stream among the file's audio streams, from 0.
    #[sea_orm(primary_key, auto_increment = false)]
    pub stream_index: i64,
    /// Position of the segment in the print, from 0.
    #[sea_orm(primary_key, auto_increment = false)]
    pub seq: i64,
    /// The segment's hashes in Chromaprint's compressed encoding
    /// (`bookclerk_fingerprint::segment`).
    pub data: Vec<u8>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
