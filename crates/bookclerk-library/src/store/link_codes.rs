//! Link codes: what a person reads in the web app and types where a plugin
//! serves them, such as a chat (`docs/adr/plugin-link-codes.md`).
//!
//! A patron's code links the account it is typed from to them; the library's
//! code, which an Administrator makes, connects something the plugin serves
//! for everyone. The plugin learns a code's SHA-256 on a queue of its own and
//! uses the code up through `env.PATRONS.redeemCode`. The library keeps only
//! that hash, for ten minutes.

use std::collections::BTreeMap;

use base64::Engine as _;
use bookclerk_plugin_abi::activity::{CheckedRedeem, LinkCodeRef};
use bookclerk_plugin_abi::{LinkCodeKind, LinkCodeMade, LINK_CODE_CHARS, LINK_CODE_LIFETIME_MS};
use chrono::Utc;
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::patron_links::keep_out_of_logs;
use super::{now_str, LibraryStore};
use crate::entities::plugin_link_codes;
use crate::error::{LibraryError, Result};
use crate::models::{
    LinkCodeText, PublishDomainEventSpec, UserStatus, LINK_CODE_SOURCE, QUEUE_CONTENT_TYPE_JSON,
};
use crate::sql_plan::{link_code_lock, TxnConcurrency};
use crate::store_support::batch;

/// The digits of Crockford's base 32, which leaves out `I`, `L`, `O` and `U`.
const SYMBOLS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// How long after one code the same person can make the next, in
/// milliseconds: every code is a message to the plugin.
pub const LINK_CODE_SPACING_MS: i64 = 15_000;

/// A plugin that takes link codes now, on some node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkCodePlugin {
    /// Provenance-qualified PluginKey of the plugin.
    pub plugin_key: String,
    /// The queue its codes are announced on.
    pub queue: String,
    /// What the web app says about a patron's code; `None` when the plugin
    /// takes none.
    pub patron: Option<LinkCodeText>,
    /// What it says about the library's code; `None` when it takes none.
    pub library: Option<LinkCodeText>,
}

/// A code just made.
pub struct NewLinkCode {
    /// The code as it is shown: `XXXX-XXXX`. Whoever types it first uses it,
    /// so it goes to the person who asked and nowhere else.
    pub shown: Zeroizing<String>,
    /// When it stops working, Unix milliseconds.
    pub expires_at_ms: i64,
}

impl std::fmt::Debug for NewLinkCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewLinkCode")
            .field("shown", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// What using up a code did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedeemedLinkCode {
    /// The outside account is linked to this patron.
    Patron(i64),
    /// It was the library's code.
    Library,
}

/// The body of `POST /api/me/connected-services/code` and
/// `POST /api/plugins/link-codes`: the plugin the code is for, read from a
/// JSON object only.
#[derive(Debug)]
pub struct LinkCodeRequest(LinkCodeRequestFields);

/// The fields of [`LinkCodeRequest`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkCodeRequestFields {
    /// The plugin's key, as listed.
    plugin_key: String,
}

impl<'de> Deserialize<'de> for LinkCodeRequest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        crate::store_support::json::from_object(d, "a JSON object").map(Self)
    }
}

impl LinkCodeRequest {
    /// The plugin's key, as sent. It names a plugin only when
    /// [`LibraryStore::link_code_plugins`] lists it.
    #[must_use]
    pub fn plugin_key(&self) -> &str {
        &self.0.plugin_key
    }
}

/// Reads the body of `POST /api/me/connected-services/code` from bytes
/// (sans-IO), for the fuzz target and tests; the routes read the same
/// [`LinkCodeRequest`] with the JSON extractor.
///
/// # Returns
///
/// The plugin key sent; `None` for a body of another shape.
#[must_use]
pub fn parse_link_code_request(body: &[u8]) -> Option<String> {
    let body = serde_json::from_slice::<LinkCodeRequest>(body).ok()?;
    Some(body.plugin_key().to_owned())
}

/// A new code in its canonical form: capitals and digits, no hyphen.
fn generate() -> Zeroizing<String> {
    let mut raw = Zeroizing::new([0u8; LINK_CODE_CHARS as usize]);
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        raw.as_mut_slice(),
    );
    // 32 symbols divide 256, so every symbol is as likely as the next.
    Zeroizing::new(
        raw.iter()
            .map(|b| char::from(SYMBOLS[usize::from(b % 32)]))
            .collect(),
    )
}

/// `code` with a hyphen in the middle, as people read it.
fn shown(code: &str) -> Zeroizing<String> {
    let (first, second) = code.split_at(code.len() / 2);
    Zeroizing::new(format!("{first}-{second}"))
}

/// The stored form of a code's hash; `None` for text that is no SHA-256.
fn stored_hash(code: &LinkCodeRef) -> Option<String> {
    match code {
        LinkCodeRef::Code(code) => Some(hex::encode(Sha256::digest(code.as_bytes()))),
        LinkCodeRef::Hash(hash) => {
            let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(hash)
                .ok()?;
            (raw.len() == 32).then(|| hex::encode(raw))
        }
    }
}

/// Runs a batch over the codes of `plugin_key` by itself. Each one decides by
/// a row it changes later, and two that read the same row would both go on.
fn one_at_a_time(plugin_key: &str) -> TxnConcurrency {
    TxnConcurrency {
        locks: vec![link_code_lock(plugin_key)],
        ..TxnConcurrency::default()
    }
}

impl LibraryStore {
    /// The plugins that take link codes now: those with a live node that
    /// consumes the queue their codes are announced on, and with the scope
    /// to use them up. In the order of their keys.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn link_code_plugins(&self) -> Result<Vec<LinkCodePlugin>> {
        let rows: Vec<_> = self
            .list_live_event_subscribers()
            .await?
            .into_iter()
            .filter_map(|row| {
                row.subscriptions.into_iter().find_map(|sub| {
                    let codes = sub.link_codes.clone()?;
                    Some((sub.queue_name().to_owned(), codes))
                })
            })
            .collect();
        let mut found = BTreeMap::new();
        for (queue, codes) in rows {
            found
                .entry(codes.plugin_key.clone())
                .or_insert_with(|| LinkCodePlugin {
                    plugin_key: codes.plugin_key,
                    queue,
                    patron: codes.patron,
                    library: codes.library,
                });
        }
        Ok(found.into_values().collect())
    }

    /// Makes a link code and tells the plugin its hash. The one before, for
    /// the same person and plugin, stops working.
    ///
    /// # Arguments
    ///
    /// * `plugin` - The plugin the code is for.
    /// * `user_id` - The patron the code links an account to; `None` for the
    ///   library's code.
    ///
    /// # Returns
    ///
    /// The code; `None` when the last one was made less than
    /// [`LINK_CODE_SPACING_MS`] ago.
    ///
    /// # Errors
    ///
    /// Returns the database error. The code does not work then.
    pub async fn new_link_code(
        &self,
        plugin: &LinkCodePlugin,
        user_id: Option<i64>,
    ) -> Result<Option<NewLinkCode>> {
        let code = generate();
        let shown = shown(&code);
        let now = Utc::now().timestamp_millis();
        let expires_at_ms = now.saturating_add(i64::from(LINK_CODE_LIFETIME_MS));
        let digest = Sha256::digest(code.as_bytes());
        let stored = hex::encode(digest);
        let owned = if user_id.is_some() {
            "user_id = ?"
        } else {
            "user_id IS NULL"
        };
        let owner = || {
            std::iter::once(batch::text(&plugin.plugin_key)).chain(user_id.map(batch::int))
        };
        let statements = vec![
            batch::exec(
                &format!(
                    "DELETE FROM plugin_link_codes WHERE expires_at_ms <= ? \
                     OR (made_at_ms <= ? AND plugin_key = ? AND {owned})"
                ),
                [
                    batch::int(now),
                    batch::int(now.saturating_sub(LINK_CODE_SPACING_MS)),
                ]
                .into_iter()
                .chain(owner())
                .collect(),
            ),
            batch::exec(
                &format!(
                    "INSERT INTO plugin_link_codes \
                     (code_hash, plugin_key, user_id, made_at_ms, expires_at_ms) \
                     SELECT ?, ?, ?, ?, ? WHERE NOT EXISTS \
                     (SELECT 1 FROM plugin_link_codes WHERE plugin_key = ? AND {owned})"
                ),
                [
                    batch::text(&stored),
                    batch::text(&plugin.plugin_key),
                    batch::int_opt(user_id),
                    batch::int(now),
                    batch::int(expires_at_ms),
                ]
                .into_iter()
                .chain(owner())
                .collect(),
            ),
        ];
        let operation_id = format!("link-code-new-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch_with(
                batch::request(&operation_id, statements),
                one_at_a_time(&plugin.plugin_key),
                8,
            )
            .await?;
        if batch::rows_affected(&reply, 1) != 1 {
            return Ok(None);
        }
        // As shown, and as people type it.
        for form in [&code, &shown] {
            keep_out_of_logs(form, expires_at_ms, now);
            keep_out_of_logs(&Zeroizing::new(form.to_lowercase()), expires_at_ms, now);
        }
        let made = LinkCodeMade {
            kind: if user_id.is_some() {
                LinkCodeKind::Patron
            } else {
                LinkCodeKind::Library
            },
            code_hash: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest),
            expires_at_unix_ms: u64::try_from(expires_at_ms).unwrap_or_default(),
        };
        if let Err(err) = self.announce_link_code(plugin, &made).await {
            // Nobody can use a code the plugin never heard of, and it must
            // not hold up the next one.
            let removed = plugin_link_codes::Entity::delete_by_id(stored)
                .exec(self.db())
                .await;
            if let Err(err) = removed {
                tracing::warn!(error = %err, "an unannounced link code was not removed");
            }
            return Err(err);
        }
        Ok(Some(NewLinkCode {
            shown,
            expires_at_ms,
        }))
    }

    /// Puts `made` on the plugin's queue, for that plugin alone: another one
    /// may consume a queue of the same name.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn announce_link_code(&self, plugin: &LinkCodePlugin, made: &LinkCodeMade) -> Result<()> {
        let payload = serde_json::to_string(made).map_err(|err| LibraryError::Other(err.into()))?;
        self.publish_domain_event(PublishDomainEventSpec {
            id: String::new(),
            event_type: String::new(),
            schema_version: 1,
            account_id: String::new(),
            source: format!("{LINK_CODE_SOURCE}{}", plugin.plugin_key),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: uuid::Uuid::new_v4().to_string(),
            payload,
            ordering_key: String::new(),
            queue_name: plugin.queue.clone(),
            content_type: QUEUE_CONTENT_TYPE_JSON.to_owned(),
            delay_seconds: 0,
        })
        .await
        .map(drop)
    }

    /// Uses up a link code: a patron's links the outside account it was
    /// typed from to them, and an account linked to someone else moves.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The plugin that calls; only its own codes work.
    /// * `redeem` - The checked call.
    ///
    /// # Returns
    ///
    /// What it did; `None` for a code that was used, was replaced, has
    /// expired, is for another plugin or of the other kind, or never was,
    /// and for one of a patron who is gone or disabled.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn redeem_link_code(
        &self,
        plugin_key: &str,
        redeem: &CheckedRedeem,
    ) -> Result<Option<RedeemedLinkCode>> {
        use plugin_link_codes::Column as C;
        let Some(hash) = stored_hash(&redeem.code) else {
            return Ok(None);
        };
        let now = Utc::now().timestamp_millis();
        let Some(account) = &redeem.account else {
            let used = plugin_link_codes::Entity::delete_many()
                .filter(C::CodeHash.eq(hash))
                .filter(C::PluginKey.eq(plugin_key))
                .filter(C::UserId.is_null())
                .filter(C::ExpiresAtMs.gt(now))
                .exec(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .rows_affected;
            return Ok((used == 1).then_some(RedeemedLinkCode::Library));
        };
        let owner = plugin_link_codes::Entity::find_by_id(hash.clone())
            .filter(C::PluginKey.eq(plugin_key))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
            .and_then(|row| row.user_id);
        let Some(user_id) = owner else {
            return Ok(None);
        };
        let live = "SELECT 1 FROM plugin_link_codes c JOIN users u ON u.id = c.user_id \
                    WHERE c.code_hash = ? AND c.plugin_key = ? AND c.expires_at_ms > ? \
                    AND u.status = ?";
        let live_values = || {
            [
                batch::text(&hash),
                batch::text(plugin_key),
                batch::int(now),
                batch::text(UserStatus::Active.as_str()),
            ]
        };
        // One batch under the plugin's lock: of two accounts the code is
        // typed from at once, one is linked, and the code is gone for the
        // other.
        let statements = vec![
            batch::exec(
                &format!(
                    "DELETE FROM plugin_patron_links WHERE plugin_key = ? AND external_id = ? \
                     AND EXISTS ({live})"
                ),
                [batch::text(plugin_key), batch::text(&account.external_id)]
                    .into_iter()
                    .chain(live_values())
                    .collect(),
            ),
            batch::exec(
                "INSERT INTO plugin_patron_links \
                 (plugin_key, external_id, user_id, label, created_at) \
                 SELECT c.plugin_key, ?, u.id, ?, ? \
                 FROM plugin_link_codes c JOIN users u ON u.id = c.user_id \
                 WHERE c.code_hash = ? AND c.plugin_key = ? AND c.expires_at_ms > ? \
                 AND u.status = ?",
                [
                    batch::text(&account.external_id),
                    batch::text(account.label.trim()),
                    batch::text(&now_str()),
                ]
                .into_iter()
                .chain(live_values())
                .collect(),
            ),
            batch::exec(
                "DELETE FROM plugin_link_codes WHERE code_hash = ? AND plugin_key = ?",
                vec![batch::text(&hash), batch::text(plugin_key)],
            ),
        ];
        let operation_id = format!("link-code-redeem-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch_with(
                batch::request(&operation_id, statements),
                one_at_a_time(plugin_key),
                8,
            )
            .await?;
        Ok((batch::rows_affected(&reply, 1) == 1).then_some(RedeemedLinkCode::Patron(user_id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::activity::normalize_link_code;

    #[test]
    fn a_shown_code_reads_back_as_the_one_that_was_hashed() {
        for _ in 0..200 {
            let code = generate();
            let typed = shown(&code).to_lowercase();
            assert_eq!(normalize_link_code(&typed).as_deref(), Some(code.as_str()));
        }
    }

    #[test]
    fn both_ways_to_name_a_code_find_the_same_row() {
        let digest = Sha256::digest(b"ABCD2345");
        let hash = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
        assert_eq!(
            stored_hash(&LinkCodeRef::Hash(hash)),
            stored_hash(&LinkCodeRef::Code("ABCD2345".into()))
        );
        // 43 characters whose last bits belong to no byte.
        assert_eq!(stored_hash(&LinkCodeRef::Hash("_".repeat(43))), None);
    }
}
