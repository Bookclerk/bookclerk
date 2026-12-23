//! SeaORM entity for the `store_wanted_titles` table.

use sea_orm::entity::prelude::*;

/// One entry of a store account's want-to-read list, tied to its patron's
/// wish: what the wishlist sync compares each side against.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "store_wanted_titles")]
pub struct Model {
    /// The account's provenance-qualified plugin key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// The store's account id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub account_id: String,
    /// The store's own reference for the title.
    #[sea_orm(primary_key, auto_increment = false)]
    pub store_ref: String,
    /// The wish the entry stands for (`title_requests.uuid`); `None` for an
    /// entry that made no wish, such as one the library holds. The wish may
    /// be cancelled, or its row gone.
    pub wish_uuid: Option<String>,
    /// 1 while the store's list has the entry; 0 for a wish the store did
    /// not put there (it refused, or keeps the title on another shelf).
    pub listed: i64,
    /// RFC 3339 time the entry was first seen.
    pub seen_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
