//! SeaORM entity for the `store_feed_works` table (composite primary key).

use sea_orm::entity::prelude::*;

/// One print or ebook entry of a store feed (`DeriveEntityModel`): a work
/// recommendation the edition lookup places under its work.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "store_feed_works")]
pub struct Model {
    /// Key of the cached store call that holds the feed's answer.
    #[sea_orm(primary_key, auto_increment = false)]
    pub call_key: String,
    /// Position of the entry in the feed's answer, from 0.
    #[sea_orm(primary_key, auto_increment = false)]
    pub position: i64,
    /// Rank on the list, from 1.
    pub rank: i64,
    /// The entry's ISBN-13.
    pub isbn: String,
    /// The entry's title as the feed gave it.
    pub title: String,
    /// The entry's authors, comma-separated, when given.
    pub authors: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
