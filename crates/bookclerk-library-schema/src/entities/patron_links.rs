//! SeaORM entity for `patron_links`: on a branch, the patrons who linked
//! their own account on a library this branch joined (written by
//! `control_plane::record_patron_link`).

use sea_orm::entity::prelude::*;

/// One patron's link to their account on one library.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "patron_links")]
pub struct Model {
    /// The library id, as the branch's link and the token answer named it.
    #[sea_orm(primary_key, auto_increment = false)]
    pub library_id: String,
    /// The local patron the link is for.
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The patron's user id on the library.
    pub remote_user_id: i64,
    /// The patron's display name on the library, when it has one.
    pub display_name: Option<String>,
    /// `active` while the token is held, `signed_out` once the library
    /// ended it, the branch left the library, or the patron unlinked.
    pub state: String,
    /// RFC 3339 time of the link.
    pub created_at: String,
    /// RFC 3339 time of the last change.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
