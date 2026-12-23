//! SeaORM entity for `playback_furthest`: the furthest place one person has
//! heard in one edition, per language. Written by `crate::LibraryStore`'s
//! playback methods (`store::playback`).

use sea_orm::entity::prelude::*;

/// Row shape for one person's furthest place in one language of an edition.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "playback_furthest")]
pub struct Model {
    /// The listener (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The edition (`editions.id`) the place is in.
    #[sea_orm(primary_key, auto_increment = false)]
    pub edition_id: String,
    /// The language of the recording the place was measured on (normalized,
    /// `en`); `''` when the files have one stream or none was chosen.
    #[sea_orm(primary_key, auto_increment = false)]
    pub language: String,
    /// The place, in milliseconds from the recording's start. It only
    /// rises.
    pub furthest_ms: i64,
    /// Milliseconds of the store's timeline the copy the place was measured
    /// on leaves out at its start; `0` when none was cut, `None` when
    /// unknown.
    pub lead_in_cut_ms: Option<i64>,
    /// Milliseconds it leaves out at its end; `None` exactly when
    /// [`Self::lead_in_cut_ms`] is.
    pub tail_cut_ms: Option<i64>,
    /// RFC 3339 time the place last rose.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
