//! SeaORM entity for the `show_follows` table: one person following one
//! show, and what they want of it.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "show_follows")]
pub struct Model {
    /// The Discover subject who follows (`operator`, `user:<id>`,
    /// `portal:<id>`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub subject_key: String,
    /// The `followed_shows` id followed.
    #[sea_orm(primary_key, auto_increment = false)]
    pub show_id: String,
    /// The portal identity who follows; `None` for the operator.
    pub identity_id: Option<i64>,
    /// 1 when new episodes send the person a notification, else 0.
    pub notify: i64,
    /// `new` when each new episode is downloaded, `none` when not
    /// (`crate::EpisodeDownloads`).
    pub downloads: String,
    /// RFC 3339 time the follow was made.
    pub created_at: String,
    /// RFC 3339 time it last changed.
    pub updated_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
