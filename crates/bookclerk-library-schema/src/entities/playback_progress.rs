//! SeaORM entity for `playback_progress`: how far one person has listened
//! to one edition. Written by `crate::LibraryStore`'s playback methods
//! (`store::playback`).

use sea_orm::entity::prelude::*;

/// Row shape for one person's position in one edition.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "playback_progress")]
pub struct Model {
    /// The listener (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The edition (`editions.id`) the position is in.
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// Position on the edition's timeline, in milliseconds from its start.
    pub position_ms: i64,
    /// The edition's whole runtime in milliseconds as the last player
    /// reported it; `None` until one has.
    pub duration_ms: Option<i64>,
    /// `1` once the person reached the end of this edition, else `0`.
    pub is_finished: i64,
    /// RFC 3339 time the person first played the edition.
    pub started_at: String,
    /// RFC 3339 time the person last reached the end; `None` until then.
    pub finished_at: Option<String>,
    /// RFC 3339 time of the last write; orders Continue listening.
    pub updated_at: String,
    /// RFC 3339 time the position last changed: the write's time, or the
    /// store's change time for a position the store sync pulled. `None`
    /// until a position is written.
    pub position_changed_at: Option<String>,
    /// The language of the recording the position was measured on
    /// (normalized, `en`); `''` when the files have one stream or none was
    /// chosen.
    pub language: String,
    /// Milliseconds of the store's timeline the copy the position was
    /// measured on leaves out at its start (Audible's brand intro when trimming is on); `0` when none was cut,
    /// `None` when unknown.
    pub lead_in_cut_ms: Option<i64>,
    /// Milliseconds it leaves out at its end; `None` exactly when
    /// [`Self::lead_in_cut_ms`] is.
    pub tail_cut_ms: Option<i64>,
    /// The furthest place the person has heard, in milliseconds on the
    /// edition's timeline: going back, starting over or skipping ahead
    /// does not move it. `0` until they have listened.
    pub furthest_ms: i64,
    /// The language [`Self::furthest_ms`] was measured in, as
    /// [`Self::language`] is for the position.
    pub furthest_language: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
