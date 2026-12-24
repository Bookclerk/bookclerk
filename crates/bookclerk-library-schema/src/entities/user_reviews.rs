//! SeaORM entity for the `user_reviews` table.

use sea_orm::entity::prelude::*;

/// One patron's own review of one work.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "user_reviews")]
pub struct Model {
    /// The patron (`users.id`) who wrote it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The work (`works.id`) it is about.
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// The review's headline, when it has one.
    pub title: Option<String>,
    /// The review's text.
    pub body: String,
    /// `1` when the store personal-state sync may post it on the patron's
    /// linked store account, `0` when they said no, `None` (not posted
    /// either) while they never chose for this work.
    pub post_to_store: Option<i64>,
    /// RFC 3339 time of the last write.
    pub updated_at: String,
    /// RFC 3339 time the text last changed: the write's time, or the
    /// store's change time for a review the store sync pulled. `None` on a
    /// row written before it was kept.
    pub changed_at: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
