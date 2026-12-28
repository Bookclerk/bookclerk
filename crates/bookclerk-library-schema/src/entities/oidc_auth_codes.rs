//! SeaORM entity for the `oidc_auth_codes` — short-lived authorization codes (PKCE).

use sea_orm::entity::prelude::*;

/// Row shape for this table (`DeriveEntityModel`).
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "oidc_auth_codes")]
pub struct Model {
    /// Surrogate primary key assigned by the database.
    #[sea_orm(primary_key)]
    pub id: i64,
    /// SHA-256 hex digest of the authorization code.
    #[sea_orm(unique)]
    pub code_hash: String,
    /// Registered OIDC client_id.
    pub client_id: String,
    /// Linked first-party [`users::Model`](super::users::Model) row id, when claimed.
    pub user_id: i64,
    /// Redirect URI bound to this authorization code.
    pub redirect_uri: String,
    /// PKCE code_challenge value from the authorize request.
    pub code_challenge: String,
    /// PKCE method (`S256` or `plain`).
    pub code_challenge_method: String,
    /// OAuth scope string granted to the client.
    pub scope: String,
    /// The `portal_sessions` row it was approved in, so ending that session
    /// ends it; NULL when it follows no session.
    pub session_id: Option<i64>,
    /// RFC 3339 expiry for the ticket, session, or code.
    pub expires_at: String,
    /// RFC 3339 time when the auth code was exchanged, if any.
    pub consumed_at: Option<String>,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: String,
}

/// Declared SeaORM relations (none unless FK edges are modeled).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
