//! SeaORM entity for `person_links`: the links a person's own state goes
//! over, each bound to one local user (`store::person_records`).

use sea_orm::entity::prelude::*;

/// One link of one person.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_links")]
pub struct Model {
    /// `library:<library id>` on a branch, `node:<node id>` on a library.
    #[sea_orm(primary_key, auto_increment = false)]
    pub link_id: String,
    /// The local user bound to the link (`users.id`).
    pub user_id: i64,
    /// The other side's `next` cursor this side last stored.
    pub pulled_after: i64,
    /// RFC 3339 time the binding was made.
    pub created_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
