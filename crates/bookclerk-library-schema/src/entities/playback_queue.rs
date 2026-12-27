//! SeaORM entity for `playback_queue`: the books one person put up next, in
//! the order they want to hear them. Written by `crate::LibraryStore`'s
//! queue methods (`store::playback_queue`).

use sea_orm::entity::prelude::*;

/// Row shape for one book waiting in one person's queue.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "playback_queue")]
pub struct Model {
    /// Whose queue it is (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The book (`works.id`): a queue names a book once, and playing it
    /// picks the edition then.
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// Its place in the queue, from 0 for the next one.
    pub place: i64,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
