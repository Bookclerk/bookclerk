//! SeaORM entity for the `person_profiles` table.

use sea_orm::entity::prelude::*;

/// What one metadata provider's `person` answered for one author or
/// narrator (`DeriveEntityModel`): a biography, a picture or both, each
/// with the credit it is shown with.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "person_profiles")]
pub struct Model {
    /// The person (`contributors.id`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub contributor_id: String,
    /// PluginKey of the provider that answered.
    #[sea_orm(primary_key, auto_increment = false)]
    pub provider: String,
    /// The biography as plain text; absent when the provider gave none.
    pub biography: Option<String>,
    /// Language tag of the biography.
    pub language: Option<String>,
    /// Who wrote or publishes the biography, for its credit line.
    pub biography_source: Option<String>,
    /// `https://` address of the page the biography was read from.
    pub biography_url: Option<String>,
    /// The source's revision id of that page.
    pub biography_revision: Option<String>,
    /// SPDX identifier of the biography's licence.
    pub biography_licence: Option<String>,
    /// `https://` address of the picture; absent when the provider gave
    /// none.
    pub picture_image: Option<String>,
    /// Who publishes the picture, for its credit line.
    pub picture_source: Option<String>,
    /// `https://` address of the picture's own page.
    pub picture_url: Option<String>,
    /// Who made the picture.
    pub picture_credit: Option<String>,
    /// The picture's licence, as people write it (`CC BY-SA 4.0`).
    pub picture_licence: Option<String>,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
