//! SeaORM entity for `listening_slots`: how long one person listened in one
//! quarter hour of one session (`crate::store::listening_slots` in the
//! library writes and reads it).

use sea_orm::entity::prelude::*;

/// Row shape for one quarter hour of one session.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "listening_slots")]
pub struct Model {
    /// The listener (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// The play session (`playback_sessions.id`), or `<source>:<id>` for a
    /// session another program kept.
    #[sea_orm(primary_key, auto_increment = false)]
    pub session_id: String,
    /// The quarter hour: Unix time in seconds, divided by 900.
    #[sea_orm(primary_key, auto_increment = false)]
    pub slot: i64,
    /// The edition (`editions.id`) that played.
    pub edition_id: String,
    /// Milliseconds listened inside the quarter hour.
    pub listened_ms: i64,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
