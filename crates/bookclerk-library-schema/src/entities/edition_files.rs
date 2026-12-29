//! SeaORM entity for `edition_files`: every file key an acquire or a host
//! upload wrote, per output destination, and the edition it belongs to
//! (library data model ADR, `docs/adr/library-data-model.md`,
//! section 3). Written by the acquire pipeline
//! (`crate::LibraryStore::record_edition_file`) and by
//! `control_plane::uploads`, which refuses an upload a key another edition
//! holds and deletes an aborted upload's copy only while the key is still
//! its own.

use sea_orm::entity::prelude::*;

/// Row shape for one recorded file key.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_files")]
pub struct Model {
    /// Output destination id (`local`, `s3`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub destination: String,
    /// Storage key on that destination.
    #[sea_orm(primary_key, auto_increment = false)]
    pub storage_key: String,
    /// `edition`: files belong to editions.
    pub owner_kind: String,
    /// The edition id.
    pub owner_id: String,
    /// What the file is (`crate::FileRole`).
    pub role: String,
    /// 1 for a lossless audio encoding; 0 otherwise or unknown (an integer,
    /// as every flag column is, so each database adapter decodes it alike).
    pub lossless: i64,
    /// Average audio bitrate in kilobits per second, once probed.
    pub bitrate_kbps: Option<i64>,
    /// Media type of the file (`audio/mp4`, `audio/mpeg`, `audio/flac`),
    /// once probed.
    pub content_type: Option<String>,
    /// Plain id of the storefront the copy was downloaded from (`audible`,
    /// `libro`), when the writer knew it.
    pub source_store: Option<String>,
    /// RFC 3339 time the probe result was stored; `None` until the file has
    /// been probed.
    pub probed_at: Option<String>,
    /// Lowercase hex SHA-256 of the content, when known (host uploads).
    pub sha256: Option<String>,
    /// Format of the library copy (`output.copies`) this audio file belongs
    /// to (`m4b`, `mp3`, `mp3_chapters`, `original`); `None` for a file of
    /// no one copy (a sidecar, the PDF) or an upload.
    pub copy_format: Option<String>,
    /// Quality of that copy (`original`, `64k-mono`, `v2`); `None` exactly
    /// when [`Self::copy_format`] is.
    pub copy_quality: Option<String>,
    /// The language a copy made once per language wrote this file in
    /// (normalized, `en`; `und` for a stream that names none), when the
    /// delivery had an audio stream per language; `None` for every other
    /// file, and always when [`Self::copy_format`] is.
    pub copy_language: Option<String>,
    /// The host upload id that claimed the key last, or an acquire's
    /// writer (`crate::store::AcquireWriter`) for an acquire on this node.
    pub writer: String,
    /// RFC 3339 time of the latest claim.
    pub written_at: String,
    /// `0` while an acquire that recorded an audio key ahead of its write
    /// has not yet probed (or cleared) the bytes it wrote; `1` otherwise.
    /// The probe backfill walk leaves a row at `0` alone for a day after
    /// [`Self::written_at`] (#1376), then takes its write as over and
    /// completes the row (#1620).
    pub write_complete: i64,
    /// Milliseconds of the store's timeline the copy whose primary audio
    /// this is leaves out at its start (Audible's brand intro when trimming is on); `0` when none was cut,
    /// `None` when unknown.
    pub lead_in_cut_ms: Option<i64>,
    /// Milliseconds it leaves out at its end; `None` exactly when
    /// [`Self::lead_in_cut_ms`] is.
    pub tail_cut_ms: Option<i64>,
    /// Where the audio file plays among the files its writer wrote here,
    /// from 1 (`bookclerk_library::PlayingPosition`); `None` for a file that is no
    /// audio or whose writer did not know.
    pub play_order: Option<i64>,
    /// The branch (`nodes.node_id`) that sent this library the copy whose
    /// primary audio this is, or the copy it was made from; `None` for a
    /// copy this node downloaded itself, and for every file that is not a
    /// copy's primary audio.
    pub supplied_by_node: Option<String>,
    /// The user (`users.id`) who owned that branch when it sent the copy;
    /// `None` when it had no owner or [`Self::supplied_by_node`] is.
    pub supplied_by_user: Option<i64>,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
