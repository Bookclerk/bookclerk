//! Links between a plugin's outside accounts and patrons, made through the
//! `PATRONS` binding (`docs/adr/plugin-activity-bindings.md`).
//!
//! A plugin asks for a one-time address for an account, a Discord user say,
//! and hands it to that person. The patron opens it, signs in and confirms;
//! only then does the plugin learn who they are. The library keeps the
//! SHA-256 of the address's token, so a copy of the database opens nothing.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use bookclerk_plugin_abi::{activity::check_external_id, PluginError};
use crate::token_hash::hash_token;
use chrono::Utc;
use sea_orm::{
    ColumnTrait as _, EntityTrait as _, QueryFilter as _, QueryOrder as _, QuerySelect as _,
};
use serde::Deserialize;
use zeroize::Zeroizing;

use super::patron_activity::refusal;
use super::{now_str, LibraryStore};
use crate::entities::{plugin_patron_link_requests, plugin_patron_links};
use crate::error::{LibraryError, Result};
use crate::models::UserStatus;
use crate::store_support::batch;

/// How long a link address works, in milliseconds: fifteen minutes.
pub const PATRON_LINK_TTL_MS: i64 = 15 * 60 * 1000;

/// Characters in a link address's token: 32 bytes as base64url.
const TOKEN_CHARS: usize = 43;

/// A one-time address just made for an outside account.
#[derive(Debug)]
pub struct NewPatronLink {
    /// The address's token. Whoever holds it can link the account to
    /// themselves, so it is only ever given to the plugin.
    pub token: PatronLinkToken,
    /// When it stops working, Unix milliseconds.
    pub expires_at_ms: i64,
}

/// What a link address asks a patron to confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPatronLink {
    /// Provenance-qualified PluginKey of the plugin that asked.
    pub plugin_key: String,
    /// How the plugin names the outside account.
    pub label: String,
    /// When the address stops working, Unix milliseconds.
    pub expires_at_ms: i64,
}

/// An outside account a patron linked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatronLink {
    /// Provenance-qualified PluginKey of the plugin it is linked for.
    pub plugin_key: String,
    /// The outside account's own id.
    pub external_id: String,
    /// How the plugin named the account.
    pub label: String,
    /// When the patron confirmed (RFC 3339).
    pub created_at: String,
}

/// The tokens this process made that still work, oldest first, each with
/// when it stops working in Unix milliseconds. They are the ones registered
/// for redaction.
static LIVE_TOKENS: Mutex<VecDeque<(i64, Zeroizing<String>)>> = Mutex::new(VecDeque::new());

/// Keeps `token` out of logs and reports, by its value, until it expires: a
/// plugin may log it without the address around it.
///
/// Tokens that have expired by `now_ms` are forgotten, so the registry
/// every log line is checked against holds one lifetime of them at most.
pub(super) fn keep_out_of_logs(token: &Zeroizing<String>, expires_at_ms: i64, now_ms: i64) {
    bookclerk_config::register_secret(token.as_str());
    let mut live = LIVE_TOKENS.lock().unwrap_or_else(PoisonError::into_inner);
    while let Some((_, expired)) = live.pop_front_if(|(until, _)| *until <= now_ms) {
        bookclerk_config::unregister_secret(expired.as_str());
    }
    live.push_back((expires_at_ms, token.clone()));
}

/// The token of a one-time link address: 43 base64url characters, which is
/// 32 random bytes.
///
/// Having one says nothing about whether the address still works; only
/// [`LibraryStore::pending_patron_link`] and
/// [`LibraryStore::confirm_patron_link`] know that.
#[derive(Clone, PartialEq, Eq)]
pub struct PatronLinkToken(Zeroizing<String>);

impl PatronLinkToken {
    /// Reads a token as a browser or a test sends it.
    ///
    /// # Returns
    ///
    /// `None` for anything but 43 base64url characters.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        let shaped = token.len() == TOKEN_CHARS
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        shaped.then(|| Self(Zeroizing::new(token.to_owned())))
    }

    /// A new token of 32 random bytes.
    fn generate() -> Self {
        let mut raw = Zeroizing::new([0u8; 32]);
        rand::Rng::fill_bytes(
            &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
            raw.as_mut_slice(),
        );
        Self(Zeroizing::new(
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_slice()),
        ))
    }

    /// The raw token, for the address handed to the plugin. Never logged.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// What the library keeps of it.
    fn digest(&self) -> String {
        hash_token(&self.0)
    }
}

impl std::fmt::Debug for PatronLinkToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PatronLinkToken(<redacted>)")
    }
}

/// The body of `POST /api/me/connected-services/pending` and `/confirm`: a
/// link address's token, read from a JSON object only.
pub struct PatronLinkBody(PatronLinkFields);

/// The fields of [`PatronLinkBody`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatronLinkFields {
    /// What follows `#` in the address.
    token: String,
}

impl std::fmt::Debug for PatronLinkBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PatronLinkBody(<redacted>)")
    }
}

impl<'de> Deserialize<'de> for PatronLinkBody {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        crate::store_support::json::from_object(d, "a JSON object").map(Self)
    }
}

impl PatronLinkBody {
    /// The token sent; `None` when it is not one, which no address has.
    #[must_use]
    pub fn token(&self) -> Option<PatronLinkToken> {
        PatronLinkToken::parse(&self.0.token)
    }
}

/// The body of `POST /api/me/connected-services/remove`: which link, read
/// from a JSON object only.
#[derive(Debug)]
pub struct PatronLinkRemoval(PatronLinkRemovalFields);

/// The fields of [`PatronLinkRemoval`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PatronLinkRemovalFields {
    /// The plugin's key, as listed.
    plugin_key: String,
    /// The outside account's id, as listed.
    external_id: String,
}

impl<'de> Deserialize<'de> for PatronLinkRemoval {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        crate::store_support::json::from_object(d, "a JSON object").map(Self)
    }
}

impl PatronLinkRemoval {
    /// The plugin key and outside account id sent; `None` when the id is
    /// one no plugin can link, so there is no such link.
    #[must_use]
    pub fn link(&self) -> Option<(&str, &str)> {
        check_external_id(&self.0.external_id).ok()?;
        Some((&self.0.plugin_key, &self.0.external_id))
    }
}

/// Reads the body of `POST /api/me/connected-services/pending` or
/// `/confirm` from bytes (sans-IO), for the fuzz target and tests; the
/// routes read the same [`PatronLinkBody`] with the JSON extractor.
///
/// # Returns
///
/// The token; `None` for a body or token of another shape.
#[must_use]
pub fn parse_patron_link_body(body: &[u8]) -> Option<PatronLinkToken> {
    serde_json::from_slice::<PatronLinkBody>(body).ok()?.token()
}

/// Reads the body of `POST /api/me/connected-services/remove` from bytes
/// (sans-IO), for the fuzz target and tests; the route reads the same
/// [`PatronLinkRemoval`] with the JSON extractor.
///
/// # Returns
///
/// The plugin key and outside account id; `None` for a body of another
/// shape or an id no plugin can link.
#[must_use]
pub fn parse_patron_link_removal(body: &[u8]) -> Option<(String, String)> {
    let body = serde_json::from_slice::<PatronLinkRemoval>(body).ok()?;
    let (plugin_key, external_id) = body.link()?;
    Some((plugin_key.to_owned(), external_id.to_owned()))
}

impl LibraryStore {
    /// Makes a one-time address that links an outside account to the patron
    /// who confirms it. The one before for the same account stops working.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The plugin that asks.
    /// * `external_id` - The outside account's own id, checked.
    /// * `label` - How the patron knows the account, checked.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn new_patron_link(
        &self,
        plugin_key: &str,
        external_id: &str,
        label: &str,
    ) -> Result<NewPatronLink> {
        let token = PatronLinkToken::generate();
        let now = Utc::now().timestamp_millis();
        let expires_at_ms = now.saturating_add(PATRON_LINK_TTL_MS);
        keep_out_of_logs(&token.0, expires_at_ms, now);
        let statements = vec![
            batch::exec(
                "DELETE FROM plugin_patron_link_requests \
                 WHERE expires_at_ms <= ? OR (plugin_key = ? AND external_id = ?)",
                vec![
                    batch::int(now),
                    batch::text(plugin_key),
                    batch::text(external_id),
                ],
            ),
            batch::exec(
                "INSERT INTO plugin_patron_link_requests \
                 (plugin_key, external_id, token_hash, label, expires_at_ms) \
                 VALUES (?, ?, ?, ?, ?)",
                vec![
                    batch::text(plugin_key),
                    batch::text(external_id),
                    batch::text(&token.digest()),
                    batch::text(label.trim()),
                    batch::int(expires_at_ms),
                ],
            ),
        ];
        let operation_id = format!("patron-link-new-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(NewPatronLink {
            token,
            expires_at_ms,
        })
    }

    /// What the link address with `token` asks to confirm; `None` for one
    /// that was used, replaced, has expired or never was.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn pending_patron_link(
        &self,
        token: &PatronLinkToken,
    ) -> Result<Option<PendingPatronLink>> {
        use plugin_patron_link_requests::Column as C;
        Ok(plugin_patron_link_requests::Entity::find()
            .filter(C::TokenHash.eq(token.digest()))
            .filter(C::ExpiresAtMs.gt(Utc::now().timestamp_millis()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .map(|row| PendingPatronLink {
                plugin_key: row.plugin_key,
                label: row.label,
                expires_at_ms: row.expires_at_ms,
            }))
    }

    /// Links the outside account of the address with `token` to `user_id`,
    /// who confirmed it, and uses the address up. An account linked to
    /// someone else moves to them, as the plugin asked for it anew.
    ///
    /// # Returns
    ///
    /// True when it was linked; false for an address that no longer works,
    /// or a patron who is gone or disabled.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn confirm_patron_link(&self, token: &PatronLinkToken, user_id: i64) -> Result<bool> {
        let digest = token.digest();
        let now = Utc::now();
        let live = "EXISTS (SELECT 1 FROM plugin_patron_link_requests r \
                    WHERE r.token_hash = ? AND r.expires_at_ms > ? \
                    AND r.plugin_key = plugin_patron_links.plugin_key \
                    AND r.external_id = plugin_patron_links.external_id) \
                    AND EXISTS (SELECT 1 FROM users u WHERE u.id = ? AND u.status = ?)";
        let active = UserStatus::Active.as_str();
        // One batch: of two people who open the address, one is linked, and
        // the address is gone for the other.
        let statements = vec![
            batch::exec(
                &format!("DELETE FROM plugin_patron_links WHERE {live}"),
                vec![
                    batch::text(&digest),
                    batch::int(now.timestamp_millis()),
                    batch::int(user_id),
                    batch::text(active),
                ],
            ),
            batch::exec(
                "INSERT INTO plugin_patron_links \
                 (plugin_key, external_id, user_id, label, created_at) \
                 SELECT r.plugin_key, r.external_id, u.id, r.label, ? \
                 FROM plugin_patron_link_requests r JOIN users u ON u.id = ? \
                 WHERE r.token_hash = ? AND r.expires_at_ms > ? AND u.status = ?",
                vec![
                    batch::text(&now_str()),
                    batch::int(user_id),
                    batch::text(&digest),
                    batch::int(now.timestamp_millis()),
                    batch::text(active),
                ],
            ),
            batch::exec(
                "DELETE FROM plugin_patron_link_requests WHERE token_hash = ? \
                 AND EXISTS (SELECT 1 FROM users u WHERE u.id = ? AND u.status = ?)",
                vec![
                    batch::text(&digest),
                    batch::int(user_id),
                    batch::text(active),
                ],
            ),
        ];
        let operation_id = format!("patron-link-confirm-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(batch::rows_affected(&reply, 1) == 1)
    }

    /// The patron the plugin's outside account is linked to; `None` when it
    /// is linked to nobody, or to a disabled patron.
    ///
    /// # Errors
    ///
    /// `unavailable` when the library cannot be read.
    pub async fn linked_patron(
        &self,
        plugin_key: &str,
        external_id: &str,
    ) -> std::result::Result<Option<i64>, PluginError> {
        let link = plugin_patron_links::Entity::find_by_id((
            plugin_key.to_owned(),
            external_id.to_owned(),
        ))
        .one(self.db())
        .await
        .map_err(|err| refusal(LibraryError::Orm(err)))?;
        let Some(link) = link else {
            return Ok(None);
        };
        Ok(self
            .get_user(link.user_id)
            .await
            .map_err(refusal)?
            .filter(|user| user.status == UserStatus::Active)
            .map(|user| user.id))
    }

    /// Removes the link of a plugin's outside account.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The plugin the account is linked for.
    /// * `external_id` - The outside account's own id.
    /// * `of_user` - Only when it is linked to this patron; `None` for the
    ///   plugin itself, whose link it is.
    ///
    /// # Returns
    ///
    /// True when there was one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn remove_patron_link(
        &self,
        plugin_key: &str,
        external_id: &str,
        of_user: Option<i64>,
    ) -> Result<bool> {
        use plugin_patron_links::Column as C;
        let mut delete = plugin_patron_links::Entity::delete_many()
            .filter(C::PluginKey.eq(plugin_key))
            .filter(C::ExternalId.eq(external_id));
        if let Some(user_id) = of_user {
            delete = delete.filter(C::UserId.eq(user_id));
        }
        Ok(delete
            .exec(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .rows_affected
            > 0)
    }

    /// The outside accounts `user_id` linked, newest first, at most `limit`
    /// of them.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn patron_links_of(&self, user_id: i64, limit: u64) -> Result<Vec<PatronLink>> {
        use plugin_patron_links::Column as C;
        Ok(plugin_patron_links::Entity::find()
            .filter(C::UserId.eq(user_id))
            .order_by_desc(C::CreatedAt)
            .order_by_asc(C::ExternalId)
            .limit(limit.min(self.result_row_cap()))
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| PatronLink {
                plugin_key: row.plugin_key,
                external_id: row.external_id,
                label: row.label,
                created_at: row.created_at,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_scrubbed_until_it_expires() {
        let token = |fill: &str| Zeroizing::new(fill.repeat(TOKEN_CHARS));
        let (old, new) = (token("k"), token("w"));
        // Times long gone, so no live token of another test is touched.
        keep_out_of_logs(&old, 20, 10);
        assert!(bookclerk_config::contains_registered_secret(&old));
        keep_out_of_logs(&new, 30, 20);
        assert!(!bookclerk_config::contains_registered_secret(&old));
        assert!(bookclerk_config::contains_registered_secret(&new));
    }
}
