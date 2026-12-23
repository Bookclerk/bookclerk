//! SeaORM entity for the `person_lookups` table.

use sea_orm::entity::prelude::*;

/// When one author or narrator was last looked up with one metadata
/// provider's `person`, and when they are due there again
/// (`DeriveEntityModel`). What the provider answered is in
/// `person_profiles`.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_lookups")]
pub struct Model {
    /// The person (`contributors.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub contributor_id: String,
    /// PluginKey of the provider.
    #[sea_orm(primary_key, auto_increment = false)]
    pub provider: String,
    /// `queued` (never answered), `found`, `none` or `failed`.
    pub state: String,
    /// Failed attempts since the last answer.
    pub attempts: i64,
    /// RFC 3339 time from which the person is due with the provider again.
    pub retry_at: String,
    /// When an opened page asked for the lookup; `None` when no page waits
    /// for one.
    pub wanted_at: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
