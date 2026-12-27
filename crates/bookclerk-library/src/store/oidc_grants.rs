//! Authorization codes and refresh tokens of the OpenID provider
//! (`docs/server/integrations.md`).
//!
//! Only SHA-256 digests are stored. A refresh token belongs to a **grant**:
//! one sign-in of one person to one client, kept as one row. The token is
//! the grant's id and a secret; the row holds a digest of each, and every
//! use replaces the secret. A token that names a live grant with any other
//! secret has been used before, so the client and somebody else both hold
//! the grant's tokens, and the grant ends
//! ([RFC 9700](https://www.rfc-editor.org/rfc/rfc9700.html#section-4.14.2)).
//!
//! A grant and a pending code name the portal session they were approved
//! in, so ending that session ends them, and neither is stored once the
//! session is gone. A session that only expires ends nothing: a client keeps
//! its access for the refresh token's own lifetime.
//!
//! An approval must not outlive what it rests on, also when both change at
//! the same moment. Every write here therefore takes rows in one order, in
//! one transaction:
//!
//! 1. What the approval rests on: the account, its session, the client.
//! 2. The code.
//! 3. The grant.
//!
//! Storing a code writes the rows of the first step, unchanged, before it
//! reads them, and storing a grant does so with its code, which keeps its
//! row after use. Whatever ends an approval writes the row it is about, then
//! deletes the codes, then ends the grants. So one waits for the other:
//! either the new row is there to be ended, or it is not stored.

use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::{now_str, LibraryStore};
use crate::entities::{oidc_auth_codes, oidc_refresh_tokens, portal_sessions};
use crate::error::{LibraryError, Result};
use crate::models::UserStatus;
use crate::store_support::batch;

/// What an authorization code grants, as recorded at consent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcAuthCode {
    /// The client the code was issued to.
    pub client_id: String,
    /// The person who approved it.
    pub user_id: i64,
    /// The redirect URI it was sent to.
    pub redirect_uri: String,
    /// The PKCE code challenge.
    pub code_challenge: String,
    /// The PKCE method (`S256` or `plain`).
    pub code_challenge_method: String,
    /// The OAuth scopes granted, separated by spaces.
    pub scope: String,
    /// The `portal_sessions.id` it was approved in, when it follows one.
    pub session_id: Option<i64>,
}

impl From<oidc_auth_codes::Model> for OidcAuthCode {
    fn from(row: oidc_auth_codes::Model) -> Self {
        Self {
            client_id: row.client_id,
            user_id: row.user_id,
            redirect_uri: row.redirect_uri,
            code_challenge: row.code_challenge,
            code_challenge_method: row.code_challenge_method,
            scope: row.scope,
            session_id: row.session_id,
        }
    }
}

/// A grant to store with its first refresh token.
#[derive(Debug, Clone, Copy)]
pub struct NewOidcRefreshGrant<'a> {
    /// SHA-256 hex of the grant id, the part every token of it shares.
    pub grant_hash: &'a str,
    /// SHA-256 hex of the whole first token.
    pub token_hash: &'a str,
    /// SHA-256 hex of the authorization code it is issued for.
    pub code_hash: &'a str,
    /// The client it is issued to.
    pub client_id: &'a str,
    /// The person it signs in.
    pub user_id: i64,
    /// The `portal_sessions.id` it was approved in, when it follows one.
    pub session_id: Option<i64>,
    /// The OAuth scopes granted, separated by spaces.
    pub scope: &'a str,
    /// When the first token expires.
    pub expires_at: DateTime<Utc>,
}

/// A live refresh grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcRefreshGrant {
    /// The client it was issued to.
    pub client_id: String,
    /// The person it signs in.
    pub user_id: i64,
    /// The OAuth scopes granted, separated by spaces.
    pub scope: String,
    /// SHA-256 hex of the one token that is valid now.
    pub token_hash: String,
}

/// The statements that end what was approved in the portal sessions
/// `sessions` selects (a subquery of `portal_sessions.id` values with
/// `binds` for its placeholders): their refresh grants and pending codes.
/// They run before the sessions are deleted.
fn end_session_grants(sessions: &str, binds: &[DbValue]) -> [TypedDbStatement; 2] {
    let mut revoke = vec![batch::text(&now_str())];
    revoke.extend_from_slice(binds);
    [
        batch::exec(
            &format!("DELETE FROM oidc_auth_codes WHERE session_id IN ({sessions})"),
            binds.to_vec(),
        ),
        batch::exec(
            &format!(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE revoked_at IS NULL AND session_id IN ({sessions})"
            ),
            revoke,
        ),
    ]
}

/// The registration an authorization code is issued to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OidcCodeClient {
    /// One of Bookclerk's own clients, which have no `oidc_clients` row.
    BuiltIn,
    /// The `oidc_clients.id` that was approved. A client deleted and
    /// registered again has another.
    Registered(i64),
}

/// Writes the row `id` of `table` without changing it, by setting `column`
/// to itself: the row is held until the transaction ends, or waited for.
fn hold(table: &str, column: &str, id: i64) -> TypedDbStatement {
    batch::exec(
        &format!("UPDATE {table} SET {column} = {column} WHERE id = ?"),
        vec![batch::int(id)],
    )
}

/// The condition under which something `user_id` approved in `session` may
/// be stored: the account exists and is not disabled, and the session still
/// exists.
fn while_approval_stands(user_id: i64, session: Option<i64>) -> (String, Vec<DbValue>) {
    let mut guard = "EXISTS (SELECT 1 FROM users WHERE id = ? AND status <> ?)".to_owned();
    let mut binds = vec![
        batch::int(user_id),
        batch::text(UserStatus::Disabled.as_str()),
    ];
    if let Some(id) = session {
        guard.push_str(" AND EXISTS (SELECT 1 FROM portal_sessions WHERE id = ?)");
        binds.push(batch::int(id));
    }
    (guard, binds)
}

/// What `portal_sessions.token_hash` holds while a session is set aside.
///
/// It is no SHA-256 digest, so no token a browser could send matches it.
fn parked_key(operator_hash: &str) -> String {
    format!("parked:{operator_hash}")
}

impl LibraryStore {
    /// Persists a hashed OIDC authorization code with PKCE metadata.
    ///
    /// # Arguments
    ///
    /// * `code_hash` - SHA-256 hex digest of the authorization code.
    /// * `code` - What the code grants.
    /// * `client` - The registration it is issued to.
    /// * `expires_at` - Expiry timestamp.
    ///
    /// # Returns
    ///
    /// False when the account was disabled, the session it was approved in
    /// has ended or the client was deleted meanwhile; nothing is stored then.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn insert_oidc_auth_code(
        &self,
        code_hash: &str,
        code: OidcAuthCode,
        client: OidcCodeClient,
        expires_at: DateTime<Utc>,
    ) -> Result<bool> {
        let (mut guard, mut guard_binds) = while_approval_stands(code.user_id, code.session_id);
        let mut binds = vec![
            batch::text(code_hash),
            batch::text(&code.client_id),
            batch::int(code.user_id),
            batch::text(&code.redirect_uri),
            batch::text(&code.code_challenge),
            batch::text(&code.code_challenge_method),
            batch::text(&code.scope),
            batch::int_opt(code.session_id),
            batch::text(&expires_at.to_rfc3339()),
            batch::text(&now_str()),
        ];
        let mut statements = vec![hold("users", "updated_at", code.user_id)];
        if let Some(session) = code.session_id {
            statements.push(hold("portal_sessions", "expires_at", session));
        }
        match client {
            OidcCodeClient::BuiltIn => {}
            OidcCodeClient::Registered(id) => {
                statements.push(hold("oidc_clients", "enabled", id));
                guard.push_str(" AND EXISTS (SELECT 1 FROM oidc_clients WHERE id = ?)");
                guard_binds.push(batch::int(id));
            }
        }
        binds.extend(guard_binds);
        let insert = statements.len();
        statements.push(batch::exec(
            &format!(
                "INSERT INTO oidc_auth_codes (code_hash, client_id, user_id, \
                 redirect_uri, code_challenge, code_challenge_method, scope, \
                 session_id, expires_at, created_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ? WHERE {guard}"
            ),
            binds,
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("oidc-code-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        Ok(batch::rows_affected(&reply, insert) == 1)
    }

    /// Reads an unconsumed, unexpired auth code without consuming it. For a
    /// caller that records what the code grants before it consumes the code,
    /// so a failed write leaves the code usable for a retry.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn peek_oidc_auth_code(&self, code_hash: &str) -> Result<Option<OidcAuthCode>> {
        Ok(self
            .live_auth_code(code_hash, &now_str())
            .await?
            .map(OidcAuthCode::from))
    }

    /// The unconsumed row of `code_hash` that outlives `now` (RFC 3339).
    async fn live_auth_code(
        &self,
        code_hash: &str,
        now: &str,
    ) -> Result<Option<oidc_auth_codes::Model>> {
        oidc_auth_codes::Entity::find()
            .filter(oidc_auth_codes::Column::CodeHash.eq(code_hash))
            .filter(oidc_auth_codes::Column::ConsumedAt.is_null())
            .filter(oidc_auth_codes::Column::ExpiresAt.gt(now))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Atomically consumes an auth code.
    ///
    /// # Returns
    ///
    /// What it grants, or `None` when it is unknown, expired or used.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn consume_oidc_auth_code(&self, code_hash: &str) -> Result<Option<OidcAuthCode>> {
        use sea_orm::sea_query::Expr;

        let now = now_str();
        let Some(row) = self.live_auth_code(code_hash, &now).await? else {
            return Ok(None);
        };
        let result = oidc_auth_codes::Entity::update_many()
            .col_expr(oidc_auth_codes::Column::ConsumedAt, Expr::value(now))
            .filter(oidc_auth_codes::Column::Id.eq(row.id))
            .filter(oidc_auth_codes::Column::ConsumedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok((result.rows_affected == 1).then(|| row.into()))
    }

    /// Stores a refresh grant with its first token.
    ///
    /// # Returns
    ///
    /// False when the approval ended meanwhile, because the account was
    /// disabled or got a new password, the person was signed out, their
    /// session ended or the client was deleted; nothing is stored then.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn insert_oidc_refresh_grant(&self, grant: &NewOidcRefreshGrant<'_>) -> Result<bool> {
        let (guard, guard_binds) = while_approval_stands(grant.user_id, grant.session_id);
        let mut binds = vec![
            batch::text(grant.grant_hash),
            batch::text(grant.token_hash),
            batch::text(grant.client_id),
            batch::int(grant.user_id),
            batch::int_opt(grant.session_id),
            batch::text(grant.scope),
            batch::text(&grant.expires_at.to_rfc3339()),
            batch::text(&now_str()),
            batch::text(grant.code_hash),
        ];
        binds.extend(guard_binds);
        let reply = self
            .execute_host_batch(batch::request(
                &format!("oidc-grant-{}", uuid::Uuid::new_v4()),
                vec![
                    // Holds the code's row, as `hold` does by id.
                    batch::exec(
                        "UPDATE oidc_auth_codes SET consumed_at = consumed_at \
                         WHERE code_hash = ?",
                        vec![batch::text(grant.code_hash)],
                    ),
                    batch::exec(
                        &format!(
                            "INSERT INTO oidc_refresh_tokens (grant_hash, token_hash, \
                             client_id, user_id, session_id, scope, expires_at, created_at) \
                             SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE EXISTS \
                             (SELECT 1 FROM oidc_auth_codes WHERE code_hash = ?) AND {guard}"
                        ),
                        binds,
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 1) == 1)
    }

    /// The live grant of `grant_hash`.
    ///
    /// # Returns
    ///
    /// The grant, or `None` when it is unknown, expired or revoked. The
    /// caller compares [`OidcRefreshGrant::token_hash`] with the token it
    /// was given; a difference is a replayed token.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn get_oidc_refresh_grant(
        &self,
        grant_hash: &str,
    ) -> Result<Option<OidcRefreshGrant>> {
        Ok(oidc_refresh_tokens::Entity::find()
            .filter(oidc_refresh_tokens::Column::GrantHash.eq(grant_hash))
            .filter(oidc_refresh_tokens::Column::RevokedAt.is_null())
            .filter(oidc_refresh_tokens::Column::ExpiresAt.gt(now_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|row| OidcRefreshGrant {
                client_id: row.client_id,
                user_id: row.user_id,
                scope: row.scope,
                token_hash: row.token_hash,
            }))
    }

    /// Replaces a grant's token, in one conditional write.
    ///
    /// # Arguments
    ///
    /// * `grant_hash` - The grant.
    /// * `used` - SHA-256 hex of the token being used.
    /// * `next` - SHA-256 hex of the token that replaces it.
    /// * `expires_at` - When the new token expires.
    ///
    /// # Returns
    ///
    /// False when `used` is no longer the live grant's token: another
    /// request used it first, or the grant ended.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn rotate_oidc_refresh_token(
        &self,
        grant_hash: &str,
        used: &str,
        next: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<bool> {
        use sea_orm::sea_query::Expr;

        let result = oidc_refresh_tokens::Entity::update_many()
            .col_expr(oidc_refresh_tokens::Column::TokenHash, Expr::value(next))
            .col_expr(
                oidc_refresh_tokens::Column::ExpiresAt,
                Expr::value(expires_at.to_rfc3339()),
            )
            .filter(oidc_refresh_tokens::Column::GrantHash.eq(grant_hash))
            .filter(oidc_refresh_tokens::Column::TokenHash.eq(used))
            .filter(oidc_refresh_tokens::Column::RevokedAt.is_null())
            .filter(oidc_refresh_tokens::Column::ExpiresAt.gt(now_str()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected == 1)
    }

    /// Revokes a refresh grant.
    ///
    /// # Returns
    ///
    /// Whether it was live until now.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn revoke_oidc_refresh_grant(&self, grant_hash: &str) -> Result<bool> {
        use sea_orm::sea_query::Expr;

        let result = oidc_refresh_tokens::Entity::update_many()
            .col_expr(
                oidc_refresh_tokens::Column::RevokedAt,
                Expr::value(now_str()),
            )
            .filter(oidc_refresh_tokens::Column::GrantHash.eq(grant_hash))
            .filter(oidc_refresh_tokens::Column::RevokedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(result.rows_affected > 0)
    }

    /// The live browser session of `token_hash`, by row id, for tying a
    /// grant to it.
    ///
    /// # Errors
    ///
    /// Returns an error when the read fails.
    pub async fn portal_session_id(&self, token_hash: &str) -> Result<Option<i64>> {
        Ok(portal_sessions::Entity::find()
            .filter(portal_sessions::Column::TokenHash.eq(token_hash))
            .filter(portal_sessions::Column::ExpiresAt.gt(now_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map(|row| row.id))
    }

    /// Ends a portal session by token hash (logout), with the OpenID grants
    /// approved in it.
    ///
    /// # Returns
    ///
    /// Whether there was such a session.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_portal_session(&self, token_hash: &str) -> Result<bool> {
        let ended = self
            .end_portal_sessions("token_hash = ?", vec![batch::text(token_hash)])
            .await?;
        Ok(ended > 0)
    }

    /// Sets an elevated Owner's own portal session aside while their
    /// operator session acts as somebody else.
    ///
    /// The session keeps its row, so what was approved in it still ends with
    /// it, but no cookie opens it: it is stored under a `parked:` key.
    /// [`Self::resume_portal_session`] gives it a new token.
    ///
    /// # Arguments
    ///
    /// * `token_hash` - Hash of the session's token.
    /// * `operator_hash` - Hash of the operator session's token.
    /// * `user_id` - The Owner who elevated.
    ///
    /// # Returns
    ///
    /// Whether it was that person's session and is set aside now.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn park_portal_session(
        &self,
        token_hash: &str,
        operator_hash: &str,
        user_id: i64,
    ) -> Result<bool> {
        let reply = self
            .execute_host_batch(batch::request(
                &format!("portal-session-park-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE portal_sessions SET token_hash = ? WHERE token_hash = ? \
                     AND identity_id IN (SELECT id FROM portal_identities WHERE user_id = ?)",
                    vec![
                        batch::text(&parked_key(operator_hash)),
                        batch::text(token_hash),
                        batch::int(user_id),
                    ],
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Opens the session [`Self::park_portal_session`] set aside again, under
    /// a new token.
    ///
    /// # Arguments
    ///
    /// * `operator_hash` - Hash of the operator session's token.
    /// * `token_hash` - Hash of the session's new token.
    ///
    /// # Returns
    ///
    /// `false` when none was set aside, or it expired or was ended meanwhile.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn resume_portal_session(
        &self,
        operator_hash: &str,
        token_hash: &str,
    ) -> Result<bool> {
        let reply = self
            .execute_host_batch(batch::request(
                &format!("portal-session-resume-{}", uuid::Uuid::new_v4()),
                vec![batch::exec(
                    "UPDATE portal_sessions SET token_hash = ? \
                     WHERE token_hash = ? AND expires_at > ?",
                    vec![
                        batch::text(token_hash),
                        batch::text(&parked_key(operator_hash)),
                        batch::text(&now_str()),
                    ],
                )],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Ends the session [`Self::park_portal_session`] set aside, with the
    /// OpenID grants approved in it.
    ///
    /// # Arguments
    ///
    /// * `operator_hash` - Hash of the operator session's token.
    ///
    /// # Returns
    ///
    /// Whether one was set aside.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn end_parked_portal_session(&self, operator_hash: &str) -> Result<bool> {
        self.delete_portal_session(&parked_key(operator_hash)).await
    }

    /// Deletes a registered client, with every grant and pending code issued
    /// to it, so a later client of the same id does not inherit them.
    ///
    /// # Returns
    ///
    /// Whether there was such a client.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_oidc_client(&self, client_id: &str) -> Result<bool> {
        let statements = vec![
            batch::exec(
                "DELETE FROM oidc_clients WHERE client_id = ?",
                vec![batch::text(client_id)],
            ),
            batch::exec(
                "DELETE FROM oidc_auth_codes WHERE client_id = ?",
                vec![batch::text(client_id)],
            ),
            batch::exec(
                "DELETE FROM oidc_refresh_tokens WHERE client_id = ?",
                vec![batch::text(client_id)],
            ),
        ];
        let reply = self
            .execute_host_batch(batch::request(
                &format!("oidc-client-delete-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) > 0)
    }

    /// Ends a portal session by id, with the OpenID grants approved in it,
    /// only if it belongs to one of `identities`.
    ///
    /// # Returns
    ///
    /// Whether there was such a session.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_portal_session_by_id(&self, id: i64, identities: &[i64]) -> Result<bool> {
        for identity in identities {
            let ended = self
                .end_portal_sessions(
                    "id = ? AND identity_id = ?",
                    vec![batch::int(id), batch::int(*identity)],
                )
                .await?;
            if ended > 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Deletes the portal sessions `filter` matches and ends what was
    /// approved in them, in one batch; returns how many there were.
    async fn end_portal_sessions(&self, filter: &str, binds: Vec<DbValue>) -> Result<u64> {
        let sessions = format!("SELECT id FROM portal_sessions WHERE {filter}");
        let mut statements = vec![batch::exec(
            &format!("UPDATE portal_sessions SET expires_at = expires_at WHERE {filter}"),
            binds.clone(),
        )];
        statements.extend(end_session_grants(&sessions, &binds));
        statements.push(batch::exec(
            &format!("DELETE FROM portal_sessions WHERE {filter}"),
            binds,
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("portal-sessions-end-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 3))
    }

    /// Signs a person out everywhere: every portal session of their
    /// identities, and every OpenID grant and pending code they approved,
    /// in one batch.
    ///
    /// # Returns
    ///
    /// How many sessions ended.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    pub async fn delete_portal_sessions_for_user(&self, user_id: i64) -> Result<u64> {
        let statements = vec![
            hold("users", "updated_at", user_id),
            batch::exec(
                "DELETE FROM oidc_auth_codes WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
            batch::exec(
                "UPDATE oidc_refresh_tokens SET revoked_at = ? \
                 WHERE user_id = ? AND revoked_at IS NULL",
                vec![batch::text(&now_str()), batch::int(user_id)],
            ),
            batch::exec(
                "DELETE FROM portal_sessions WHERE identity_id IN \
                 (SELECT id FROM portal_identities WHERE user_id = ?)",
                vec![batch::int(user_id)],
            ),
        ];
        let reply = self
            .execute_host_batch(batch::request(
                &format!("user-sessions-end-{}", uuid::Uuid::new_v4()),
                statements,
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 3))
    }
}
