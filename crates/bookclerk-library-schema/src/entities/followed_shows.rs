//! SeaORM entity for the `followed_shows` table: a show somebody in the
//! library follows at a store.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "followed_shows")]
pub struct Model {
    /// Id of the row (uuid).
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// PluginKey of the store that lists the show.
    pub plugin_key: String,
    /// The show's id at the store.
    pub product_id: String,
    /// The store's alias (`podcasts`).
    pub source: String,
    /// The show's name as the store last gave it.
    pub title: String,
    /// Name of the site the show is on; the only part of its address that
    /// is not sealed. Empty for a show found by product id.
    pub site: String,
    /// The show's own web page, when it names one.
    pub website: Option<String>,
    /// What the store said of its last whole reading; empty until every
    /// page was read once.
    pub token: String,
    /// RFC 3339 time the show is read again, while somebody follows it.
    pub next_check_at: String,
    /// RFC 3339 time it was last read.
    pub checked_at: Option<String>,
    /// Readings that failed since one succeeded.
    pub failures: i64,
    /// Why the last reading failed: `not_found`, `sign_in`, `personal`,
    /// `unavailable`, or '' when it did not.
    pub problem: String,
    /// 1 when the show says it publishes nothing more.
    pub ended: i64,
    /// RFC 3339 time it was first followed.
    pub created_at: String,
    /// RFC 3339 time the row last changed.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
