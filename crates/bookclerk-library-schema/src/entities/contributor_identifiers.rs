//! SeaORM entity for the `contributor_identifiers` table (composite primary key): a store's
//! own id for one of the `contributors` rows.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "contributor_identifiers")]
pub struct Model {
    /// The store's plugin key the id belongs to (`audible`, `chirp`), or
    /// a catalog scheme such as `openlibrary`.
    #[sea_orm(primary_key, auto_increment = false)]
    pub scheme: String,
    /// Lower-cased marketplace the id was reported in; empty when the
    /// store's ids are not scoped by marketplace.
    #[sea_orm(primary_key, auto_increment = false)]
    pub marketplace: String,
    /// The id as the store reports it, trimmed.
    #[sea_orm(primary_key, auto_increment = false)]
    pub value: String,
    /// The contributor it names.
    pub contributor_id: String,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
