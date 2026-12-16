//! SeaORM entity for the `work_passages` table.

use sea_orm::entity::prelude::*;

/// What the metadata providers' `passages` answered for one work
/// (`DeriveEntityModel`): the plot summary embedded into the work's
/// narrative vector, kept with its title, address, revision and licence.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "work_passages")]
pub struct Model {
    /// The work (`works.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub work_id: String,
    /// `found`, `none` or `failed`.
    pub state: String,
    /// Failed attempts since the last answer.
    pub attempts: i64,
    /// RFC 3339 time from which the work is due for another lookup.
    pub retry_at: String,
    /// PluginKey of the provider whose passage was embedded, when found.
    pub provider: Option<String>,
    /// Language tag of the embedded passage, when found.
    pub language: Option<String>,
    /// The source's revision id of the page the passage was read from.
    pub revision: Option<String>,
    /// `https://` address of that page, for the credit line.
    pub source_url: Option<String>,
    /// SPDX identifier of the passage's licence.
    pub licence: Option<String>,
    /// Title of the source page.
    pub title: Option<String>,
    /// The passage itself, shown only with its title, link and licence.
    pub text: Option<String>,
    /// The embedder model that made the narrative vector, when found.
    pub model: Option<String>,
    /// That model's revision.
    pub model_revision: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
