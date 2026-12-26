//! SeaORM entity for `account_cdm_consent`: whether a store account's owner
//! lets the plugin get a Widevine device file from an outside service.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "account_cdm_consent")]
pub struct Model {
    /// Provenance-qualified PluginKey that owns the account.
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_key: String,
    /// Store account id, unique within one plugin key.
    #[sea_orm(primary_key, auto_increment = false)]
    pub account_id: String,
    /// The service the question is about, in its wire spelling
    /// (`crate::cdm_consent::CdmService`).
    pub service: String,
    /// Random id of the question, new whenever `service` changes; an answer
    /// names it, so it never covers a service its owner was not shown.
    pub question: String,
    /// The owner's answer: 1 allows the service, 0 refuses it, `None` while
    /// they have not answered.
    pub allowed: Option<i64>,
    /// `portal_identities.id` that answered; the answer counts only while
    /// that identity is linked to the account. `None` while unanswered.
    pub answered_by: Option<i64>,
    /// RFC 3339 time of the last write.
    pub updated_at: String,
}

/// Declared SeaORM relations (none).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
