//! Taking a free title from an open store: one whose titles cost nothing
//! and need no sign-in (`catalog.openTitles`).
//!
//! The body of `POST /api/store-books/take` is read by
//! [`parse_take_title`] (sans IO, the fuzzed boundary). A title is held
//! through a store account, as every book of the library is, so
//! [`open_store_account`] gives each patron one of their own at the store.
//! It is an account in the library only: it has no sign-in to store, no
//! scan reads it, and it exists so the book counts as the patron's own
//! (their taste, their limits, what they share).

use bookclerk_node_proto::{is_product_id, is_store_id};
use bookclerk_plugin_abi::DbValue;
use chrono::Utc;
use serde::Deserialize;

use super::account_links::lock_account_statements;
use super::batch::{self, int, text};
use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;
use crate::LiveTopic;

/// `POST /api/store-books/take` body: the free title to add.
#[derive(Debug, utoipa::ToSchema)]
// Read by the schema only (no unknown fields); `TakeTitleFields` enforces it.
#[serde(deny_unknown_fields)]
pub struct TakeTitleBody {
    /// The storefront's id, as a card's `candidate_source` gives it.
    #[schema(example = "librivox")]
    store: String,
    /// The store's own id for the product.
    #[schema(example = "47")]
    product_id: String,
}

/// [`TakeTitleBody`]'s fields as JSON carries them; read only from a JSON
/// object ([`TakeTitleBody`]'s `Deserialize`), never from an array.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TakeTitleFields {
    /// See [`TakeTitleBody::store`].
    store: String,
    /// See [`TakeTitleBody::product_id`].
    product_id: String,
}

impl<'de> Deserialize<'de> for TakeTitleBody {
    /// Reads the body from a JSON object only.
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let fields: TakeTitleFields = super::library_links::from_object(
            deserializer,
            "a JSON object with store and product_id",
        )?;
        Ok(Self {
            store: fields.store,
            product_id: fields.product_id,
        })
    }
}

/// A validated [`TakeTitleBody`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeTitleAsk {
    /// The storefront's id: a short lowercase token.
    pub store: String,
    /// The store's id for the product: 1 to 256 bytes with no control
    /// characters and no white space at the ends.
    pub product_id: String,
}

impl TakeTitleBody {
    /// Checks the body: a well-formed store id and product id.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] naming the malformed field.
    pub fn validate(self) -> Result<TakeTitleAsk> {
        if !is_store_id(&self.store) {
            return Err(LibraryError::Invalid("invalid store".into()));
        }
        if !is_product_id(&self.product_id) {
            return Err(LibraryError::Invalid("invalid product_id".into()));
        }
        Ok(TakeTitleAsk {
            store: self.store,
            product_id: self.product_id,
        })
    }
}

/// Parses and validates a `POST /api/store-books/take` body from its raw
/// bytes, sans IO, the way the route reads it: JSON into
/// [`TakeTitleBody`], then [`TakeTitleBody::validate`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's JSON
/// shape (unknown or repeated fields, wrong types, a missing field) or a
/// malformed id.
pub fn parse_take_title(body: &[u8]) -> Result<TakeTitleAsk> {
    serde_json::from_slice::<TakeTitleBody>(body)
        .map_err(|err| LibraryError::Invalid(format!("take title body: {err}")))?
        .validate()
}

/// The id of the account a store's titles are held through for the library
/// itself, with no patron: free titles the operator took, and followed shows.
///
/// # Arguments
///
/// * `source` - The storefront's display alias.
pub(super) fn library_account_id(source: &str) -> String {
    format!("{source}-library")
}

/// The account of an open store that a patron's free titles are held
/// through, made the first time it is needed.
///
/// A patron's account is linked to the identity they signed in with, so it
/// is theirs like any store account they connected; scans leave it out,
/// since the store keeps no library for it. The operator, who has no
/// identity, holds titles through one account that is linked to nobody.
/// An account the operator revoked lost its books then; it is used again
/// for the new one, since there is no sign-in to renew.
/// One atomic batch under a write lock of the identity and store, so two
/// requests at once share the account.
///
/// # Arguments
///
/// * `store` - The library.
/// * `identity_id` - The portal identity taking a title; `None` for the
///   operator.
/// * `plugin_key` - The storefront's PluginKey.
/// * `source` - The storefront's display alias, which the account's id
///   starts with.
/// * `marketplace` - Marketplace recorded on the account (`us`).
///
/// # Returns
///
/// The account id.
///
/// # Errors
///
/// Returns the write error, or [`LibraryError::Conflict`] when the account
/// was withdrawn while it was being made; asking again makes a new one.
pub async fn open_store_account(
    store: &LibraryStore,
    identity_id: Option<i64>,
    plugin_key: &str,
    source: &str,
    marketplace: &str,
) -> Result<String> {
    let Some(identity_id) = identity_id else {
        let account_id = library_account_id(source);
        let account = store
            .upsert_account(plugin_key, &account_id, marketplace, None, false, source)
            .await?;
        if account.connection_status != "active" {
            let mut statements = lock_account_statements(plugin_key, &account_id);
            statements.push(batch::exec(
                "UPDATE accounts SET connection_status = 'active', updated_at = ? \
                 WHERE plugin_key = ? AND account_id = ?",
                vec![
                    text(&Utc::now().to_rfc3339()),
                    text(plugin_key),
                    text(&account_id),
                ],
            ));
            statements.push(super::live::bump(LiveTopic::Accounts));
            let operation_id = format!("open-store-account-{}", uuid::Uuid::new_v4());
            store
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        return Ok(account_id);
    };
    // Never derived from the identity: ids are reused once an identity is
    // gone, and the next one must not find its books.
    let fresh = format!("{source}-{}", uuid::Uuid::new_v4().simple());
    let now = Utc::now().to_rfc3339();
    let holder = || vec![int(identity_id), text(plugin_key)];
    let with_holder = |mut binds: Vec<DbValue>| {
        binds.extend(holder());
        binds
    };
    let mut statements = lock_account_statements(plugin_key, &format!("identity:{identity_id}"));
    statements.extend([
        // One the patron disconnected is not picked up again: its link is
        // gone, so a new account is made.
        batch::exec(
            "INSERT INTO accounts \
             (plugin_key, account_id, marketplace, label, scan_enabled, source, \
              connection_status, created_at, updated_at) \
             SELECT ?, ?, ?, NULL, 0, ?, 'active', ?, ? \
             WHERE NOT EXISTS (SELECT 1 FROM account_links \
             WHERE identity_id = ? AND plugin_key = ?)",
            with_holder(vec![
                text(plugin_key),
                text(&fresh),
                text(marketplace),
                text(source),
                text(&now),
                text(&now),
            ]),
        ),
        batch::exec(
            "INSERT INTO account_links \
             (identity_id, plugin_key, account_id, source, created_at) \
             SELECT ?, ?, ?, ?, ? \
             WHERE EXISTS (SELECT 1 FROM accounts WHERE plugin_key = ? AND account_id = ?)",
            vec![
                int(identity_id),
                text(plugin_key),
                text(&fresh),
                text(source),
                text(&now),
                text(plugin_key),
                text(&fresh),
            ],
        ),
        batch::exec(
            "UPDATE accounts SET connection_status = 'active', updated_at = ? \
             WHERE plugin_key = ? AND connection_status <> 'active' \
             AND account_id IN (SELECT account_id FROM account_links \
             WHERE identity_id = ? AND plugin_key = ?)",
            with_holder(vec![text(&now), text(plugin_key)]),
        ),
    ]);
    let holder_index = statements.len();
    statements.push(batch::query(
        "SELECT account_id FROM account_links WHERE identity_id = ? AND plugin_key = ? \
         ORDER BY created_at, account_id",
        holder(),
        1,
    ));
    // Whose books a store account's are is evidence of their taste.
    statements.extend(crate::store::taste_inputs::taste_input_bump(
        crate::store::taste_inputs::TasteInputKey::Evidence,
    ));
    // Last, so every batch locks the data rows before the counter row.
    statements.push(super::live::bump(LiveTopic::Accounts));
    let operation_id = format!("open-store-account-{}", uuid::Uuid::new_v4());
    let reply = store
        .execute_host_batch(batch::request(&operation_id, statements))
        .await?;
    batch::rows(&reply, holder_index)
        .first()
        .and_then(|row| row.values.first())
        .and_then(|cell| match cell {
            DbValue::Text(id) => Some(id.clone()),
            _ => None,
        })
        .ok_or_else(|| {
            LibraryError::Conflict("the store account was withdrawn; try again".to_string())
        })
}

#[cfg(test)]
#[path = "open_titles_tests.rs"]
mod tests;
