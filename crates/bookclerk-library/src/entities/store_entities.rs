//! SeaORM entity for the `store_entities` table (composite primary key):
//! what a store says about one of its series or people, and when the
//! `catalog_fill` job last listed it.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "store_entities")]
pub struct Model {
    /// `series` or `contributor`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub kind: String,
    /// The store's plugin key (`audible`, `chirp`), as in the identifier
    /// tables.
    #[sea_orm(primary_key, auto_increment = false)]
    pub scheme: String,
    /// Lower-cased marketplace of the id; empty when the store's ids are
    /// not scoped by marketplace.
    #[sea_orm(primary_key, auto_increment = false)]
    pub marketplace: String,
    /// The store's id for the series or person, as its identifier row has it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub value: String,
    /// The store's name for it, from its last listing.
    pub name: Option<String>,
    /// The store's series blurb or biography.
    pub description: Option<String>,
    /// The store's image (`https://`).
    pub image_url: Option<String>,
    /// The store's page for it (`https://`).
    pub page_url: Option<String>,
    /// How many books the store lists for it, when it said.
    pub book_count: Option<i64>,
    /// 0 when the store's last answer did not know the id, else 1.
    pub found: i64,
    /// RFC 3339 timestamp when a held or wished book first named it.
    pub wanted_at: String,
    /// RFC 3339 timestamp of its last listing; `None` until the first.
    pub filled_at: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
