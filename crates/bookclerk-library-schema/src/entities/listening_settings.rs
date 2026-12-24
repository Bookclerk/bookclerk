//! SeaORM entity for `listening_settings`: what one patron set for their
//! listening stats.

use sea_orm::entity::prelude::*;

/// Row shape for one patron's settings.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "listening_settings")]
pub struct Model {
    /// The patron (`users.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: i64,
    /// IANA name of the time zone their days are counted in, as their
    /// browser last reported it; `None` until one has.
    pub time_zone: Option<String>,
    /// What their goal for the year counts (`books` or `hours`); `None`
    /// with no goal.
    pub goal_kind: Option<String>,
    /// How many books or hours the goal asks for in a calendar year;
    /// `None` exactly when [`Self::goal_kind`] is.
    pub goal_target: Option<i64>,
    /// RFC 3339 time they answered the note that patrons see each other's
    /// listening; `None` while it still shows.
    pub notice_seen_at: Option<String>,
    /// RFC 3339 time of the last change.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
