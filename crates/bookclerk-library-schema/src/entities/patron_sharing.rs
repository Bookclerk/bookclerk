//! SeaORM entity for the `patron_sharing` table: what one patron shows the
//! other patrons of themselves.
use sea_orm::entity::prelude::*;

/// Row shape for one patron's choices. A patron with no row shows
/// everything the library's own switches allow.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "patron_sharing")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// `1` while the patron shows their place in a book to the patrons who
    /// play it too, and sees theirs; `0` hides both.
    pub places: i64,
    /// `1` while the other patrons may read the reviews the patron wrote, and
    /// the patron theirs; `0` hides both.
    pub reviews: i64,
    /// `1` while the patron's listening is part of the stats the others see,
    /// and theirs of what the patron sees; `0` hides both.
    pub stats: i64,
    /// RFC 3339 time the choice was last made.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
