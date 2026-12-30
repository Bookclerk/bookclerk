//! SeaORM entity for the `show_episodes` table: an episode a followed show
//! lists, whether or not the library holds it.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "show_episodes")]
pub struct Model {
    /// The `followed_shows` id of its show.
    #[sea_orm(primary_key, auto_increment = false)]
    pub show_id: String,
    /// The episode's id at the store.
    #[sea_orm(primary_key, auto_increment = false)]
    pub product_id: String,
    /// Its title.
    pub title: String,
    /// `full`, `trailer` or `bonus`.
    pub kind: String,
    /// Its season, from 1; 0 when the show does not say.
    pub season: i64,
    /// Its number, from 1; 0 when the show does not say.
    pub number: i64,
    /// RFC 3339 time it was published, in UTC; '' when unknown.
    pub published_at: String,
    /// Its length in milliseconds; 0 when unknown.
    pub duration_ms: i64,
    /// Its own web page, when it has one.
    pub url: Option<String>,
    /// The store's record of it as JSON (the ABI's `ScanBook`).
    pub record: String,
    /// SHA-256 of what the store said of it, in hex.
    pub fingerprint: String,
    /// RFC 3339 time the library first saw it.
    pub first_seen_at: String,
    /// RFC 3339 time the row last changed.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
