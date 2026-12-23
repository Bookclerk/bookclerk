//! SeaORM entity for `edition_copies`: each edition's copies at each output
//! destination and where each stands (storage destinations ADR,
//! `docs/adr/storage-destinations.md`, decision 3).
//!
//! Written by the acquire pipeline once each destination's write ends
//! (`crate::LibraryStore::set_copy_stored`,
//! `crate::LibraryStore::set_copy_pending`) and by a host upload's commit
//! on the owner; read by acquire candidate selection, which visits an
//! acquired edition again while a destination that takes it lacks a stored
//! copy.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "edition_copies")]
pub struct Model {
    /// The edition (`editions.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// The destination's plugin instance id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub destination: String,
    /// The output copy's format (`CopyFormat::as_str`); empty for audio that
    /// is no output copy as far as Bookclerk knows (a branch's upload).
    #[sea_orm(primary_key, auto_increment = false)]
    pub copy_format: String,
    /// The output copy's quality; empty exactly when [`Self::copy_format`]
    /// is.
    #[sea_orm(primary_key, auto_increment = false)]
    pub copy_quality: String,
    /// The recording's language, in lower case, for a copy made once per
    /// language; empty otherwise.
    #[sea_orm(primary_key, auto_increment = false)]
    pub copy_language: String,
    /// Where the copy stands (`CopyState::as_str`): `stored`, `pending`, `missing` or
    /// `failed`.
    pub state: String,
    /// The copy's primary audio key on this destination; set once
    /// stored, and kept from an earlier stored copy while a later write is
    /// retried.
    pub storage_key: Option<String>,
    /// Failed writes since the copy was last stored (0 once stored).
    pub attempts: i64,
    /// RFC 3339 time the next background attempt is due; `None` unless
    /// pending.
    pub next_attempt_at: Option<String>,
    /// The last write failure, for operators; `None` once stored.
    pub last_error: Option<String>,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: String,
    /// A token that every write of the copy replaces with a fresh one,
    /// so a writer that read the copy can fence its write on the version
    /// it read even when two writes fall in the same second.
    pub write_id: String,
    /// Milliseconds of the store's timeline the copy leaves out at its start
    /// (Audible's brand intro when trimming is on); `0` when none was cut,
    /// `None` when unknown.
    pub lead_in_cut_ms: Option<i64>,
    /// Milliseconds it leaves out at its end; `None` exactly when
    /// [`Self::lead_in_cut_ms`] is.
    pub tail_cut_ms: Option<i64>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
