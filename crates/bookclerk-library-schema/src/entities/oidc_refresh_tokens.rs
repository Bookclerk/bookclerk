//! SeaORM entity for the `oidc_refresh_tokens` — one refresh grant of a user to a client.

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "oidc_refresh_tokens")]
pub struct Model {
    /// Surrogate primary key assigned by the database.
    #[sea_orm(primary_key)]
    pub id: i64,
    /// SHA-256 hex digest of the grant id every token of this grant shares.
    #[sea_orm(unique)]
    pub grant_hash: String,
    /// SHA-256 hex digest of the one token valid now; each use replaces it.
    pub token_hash: String,
    /// Registered OIDC client_id.
    pub client_id: String,
    /// Linked first-party [`users::Model`](super::users::Model) row id, when claimed.
    pub user_id: i64,
    /// The `portal_sessions` row it was approved in, so ending that session
    /// ends it; NULL when it follows no session.
    pub session_id: Option<i64>,
    /// OAuth scope string granted to the client.
    pub scope: String,
    /// RFC 3339 expiry for the ticket, session, or code.
    pub expires_at: String,
    /// RFC 3339 time when the refresh token was revoked, if any.
    pub revoked_at: Option<String>,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
