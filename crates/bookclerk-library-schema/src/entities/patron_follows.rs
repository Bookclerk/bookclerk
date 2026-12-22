//! SeaORM entity for the `patron_follows` table: a series, author or
//! narrator one person follows.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "patron_follows")]
pub struct Model {
    /// The Discover subject who follows (`operator`, `user:<id>`,
    /// `portal:<id>`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// The portal identity a series follow wishes as; `None` for the
    /// operator.
    pub identity_id: Option<i64>,
    /// `series`, `author` or `narrator` (`crate::FollowKind`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub entity_kind: String,
    /// The `series` or `contributors` id followed, as it was when followed;
    /// a merge since is resolved when it is read.
    #[sea_orm(primary_key, auto_increment = false)]
    pub entity_id: String,
    /// 1 when a new title sends the person a notification, else 0.
    pub notify: i64,
    /// For a series: the recording track key every new entry is wished
    /// for in; `None` when the follow wishes for nothing.
    pub wish_track: Option<String>,
    /// For a series follow whose wishes for the entries it started with are
    /// not all made yet: the RFC 3339 time it started wishing in
    /// `wish_track`. `None` once they are.
    pub wish_backlog_since: Option<String>,
    /// RFC 3339 time up to which titles have been seen: one first listed
    /// later is new.
    pub seen_at: String,
    /// RFC 3339 time the follow was made.
    pub created_at: String,
    /// RFC 3339 time it last changed.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
