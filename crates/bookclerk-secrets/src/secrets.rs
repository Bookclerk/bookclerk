//! Encrypted secrets store — DB-backed credential storage.
//!
//! This module holds the sealing half: the formats, sealing and unsealing,
//! and the process-wide unseal cache. The `encrypted_secrets` table reads and
//! writes live in `bookclerk_library::secrets`, which re-exports this module.
//!
//! # Overview
//!
//! Secrets are kept in the `encrypted_secrets` table (M10 migration). Each row
//! stores opaque `ciphertext` with column-level metadata describing which KDF
//! and cipher were used, so every secret carries its own self-contained
//! decryption recipe.
//!
//! ## Algorithms
//!
//! There is one format, `sealed-v2`: XChaCha20-Poly1305 with a key derived
//! from the process DEK (`master.key`), no per-row Argon2 and no plaintext
//! writes ever. The row's identity columns are authenticated with the
//! ciphertext ([`SealedFor::SecretRow`]), so a value copied onto another row
//! does not open. Every other format is refused, including the `sealed-v1` and
//! `json-encrypted` of earlier builds, which bound nothing: reading them
//! would leave the copy open to anyone who can write the format column.
//!
//! ## Unseal cache
//!
//! [`unseal_secret`] keeps a process-wide plaintext cache (identity +
//! ciphertext fingerprint). Content-source plugins should just call
//! load/unseal normally — repeated acquire/scan loads stay cheap without
//! per-plugin caches. Upsert/delete invalidate the matching entries.
//!
//! ## Bootstrap secrets (NOT stored here)
//!
//! `BOOKCLERK_AUTH_PASSWORD` and `BOOKCLERK_DATABASE_POSTGRES_URL` are
//! **env-only bootstrap** credentials. They are needed to open the DB or bootstrap the master key and
//! cannot be stored here. `config.toml` also stays on disk.
//!
//! `BOOKCLERK_OPERATOR_TOKEN` is an optional **env override** for the durable
//! operator token row (`kind = operator_token`); see `bookclerk_library::operator_token`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::error::{LibraryError, Result};
use crate::master_key::{require_master_key, seal_with_dek, unseal_with_dek, MasterKey};
use crate::sealed_for::SealedFor;

// ── Secret kinds ────────────────────────────────────────────────────────────

/// Well-known `kind` values for the `encrypted_secrets` table.
///
/// Runtime credentials live here. Bootstrap credentials
/// (`BOOKCLERK_AUTH_PASSWORD`, `BOOKCLERK_DATABASE_POSTGRES_URL`) are
/// env-only and never stored in this
/// table. `BOOKCLERK_OPERATOR_TOKEN` may override the durable
/// [`OPERATOR_TOKEN`](secret_kind::OPERATOR_TOKEN) row without writing it.
pub mod secret_kind {
    /// Store / source OAuth credentials (Audible, Libro.fm, Chirp, GA).
    pub const SOURCE_AUTH: &str = "source_auth";
    /// S3 / object-storage credentials.
    pub const S3: &str = "s3";
    /// Widevine L3 CDM device blob of older installs. Nothing writes it now
    /// (an account's CDM is kept inside its [`SOURCE_AUTH`] credentials);
    /// revoking an account still deletes it.
    pub const WIDEVINE: &str = "widevine";
    /// Daemon HTTP operator API token (Bearer / GUI login).
    pub const OPERATOR_TOKEN: &str = "operator_token";
    /// The RSA key the daemon's own OIDC provider signs tokens with
    /// (PKCS#8; `name` = `default`). Made on first use; its public half is
    /// published at `GET /oidc/jwks`.
    pub const OIDC_SIGNING_KEY: &str = "oidc_signing_key";
    /// OIDC/OAuth relying-party client secret (`name` = provider id).
    pub const OIDC_CLIENT: &str = "oidc_client";
    /// User TOTP shared secret (`name` = `primary` or `pending`).
    pub const TOTP: &str = "totp";
    /// Plugin-instance secret referenced by a `plugin_instance` config document.
    ///
    /// Ciphertext stays in this table. The configuration document stores the
    /// ref name only.
    pub const PLUGIN_INSTANCE: &str = "plugin_instance";
    /// On a branch node: the private node keys of one owner-library link
    /// (`provider` = parent library id, `account_id` = this node's id there).
    pub const LIBRARY_LINK: &str = "library_link";
    /// On a host joining a library: the PKCE verifier and node keys of one
    /// sign-in in progress (`provider` = parent library id, `account_id` =
    /// the pending join's state hash). Deleted when the join completes or
    /// expires.
    pub const LIBRARY_JOIN: &str = "library_join";
    /// The library's own Ed25519 identity seed, which signs what it answers
    /// its branches (`provider` and `account_id` = the library's id). Made
    /// once; branches pin its public half, so it is never replaced.
    pub const LIBRARY_KEY: &str = "library_key";
    /// On a clerk: the library card of one library (`provider` = the
    /// library's id, `account_id` = the same). Deleted when the card
    /// is signed out.
    pub const CLERK_CARD: &str = "clerk_card";
    /// On a branch: one patron's link to their account on a library this
    /// branch joined (`provider` = the library's id, `account_id` = the
    /// local user id, `account_type` = `user`). Deleted when the link is
    /// signed out.
    pub const PATRON_CARD: &str = "patron_card";
    /// On a desktop branch: the portal session of the patron its window is
    /// signed in as (`provider` and `account_id` = this node's id, so
    /// branches sharing one database keep their own). Replaced at every
    /// launch and deleted when the window signs out.
    pub const WINDOW_SESSION: &str = "window_session";
    /// Where a followed show is read from (`provider` = the store's
    /// PluginKey, `account_id` = the `followed_shows` id, `account_type` =
    /// `operator`). A member's feed carries its key in the address, so every
    /// address is sealed.
    pub const SHOW_ADDRESS: &str = "show_address";
}

/// Ownership namespace for `encrypted_secrets.account_type`.
///
/// Rows tagged `integration` are store or portal credentials tied to a user
/// account; they are purged when that account is revoked. Rows tagged
/// `operator` are destination / control-plane secrets (e.g. S3 keys) that
/// outlive any individual store account and must never be touched by
/// `bookclerk_library::secrets::delete_secrets_for_account`.
pub mod secret_account_type {
    /// Store / portal integration accounts (Audible, Libro, Chirp, GA, Widevine).
    pub const INTEGRATION: &str = "integration";
    /// Operator-owned destination / control-plane secrets (S3, …).
    pub const OPERATOR: &str = "operator";
    /// First-party user secrets (TOTP), purged when that user is deleted.
    pub const USER: &str = "user";
    /// Secrets owned by one `bookclerk_control_plane::PluginInstanceId`.
    ///
    /// Not purged with store accounts. `account_id` is the instance id.
    pub const PLUGIN_INSTANCE: &str = "plugin_instance";
}

// ── Format constants ─────────────────────────────────────────────────────────

/// The one format tag: DEK-sealed XChaCha20-Poly1305, bound to its row.
pub const FORMAT_SEALED_V2: &str = "sealed-v2";

// ── Process-wide unseal cache ────────────────────────────────────────────────
//
// Plugins call `get` + `unseal_secret` on every title; unsealing again is
// wasted work when the ciphertext has not changed. Cache plaintext
// here — keyed by secret identity + ciphertext fingerprint — so
// Libro/Chirp/GA/Audible stay cache-unaware. Upsert/delete invalidate.

#[derive(Clone, Eq, PartialEq, Hash)]
/// Identity columns that uniquely name a sealed `encrypted_secrets` row.
#[doc(hidden)]
pub struct SecretCacheKey {
    /// Secret kind (`source_auth`, `oidc_client`, `s3`, …).
    kind: String,
    /// Provider / plugin id, or `None` when the row has no provider.
    provider: Option<String>,
    /// Ownership namespace (`integration` or `operator`).
    account_type: String,
    /// Account id, or `None` when the row is operator-scoped.
    account_id: Option<String>,
    /// Logical secret name within that identity.
    name: String,
}

/// Process-local unseal cache entry; plaintext is never written back to the DB.
struct CachedPlaintext {
    /// Fingerprint of ciphertext (+ nonce) so a stale identity cannot hit.
    fingerprint: u64,
    /// Unsealed bytes; only the process that holds the DEK can populate this.
    plaintext: Vec<u8>,
}

/// Process-wide unseal cache; poisoned lock is treated as a miss (fail open for cache only).
fn plaintext_cache() -> &'static Mutex<HashMap<SecretCacheKey, CachedPlaintext>> {
    static CACHE: OnceLock<Mutex<HashMap<SecretCacheKey, CachedPlaintext>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Builds a cache key from a sealed row's identity columns.
fn cache_key_for(record: &EncryptedSecretRecord) -> SecretCacheKey {
    SecretCacheKey {
        kind: record.kind.clone(),
        provider: record.provider.clone(),
        account_type: record.account_type.clone(),
        account_id: record.account_id.clone(),
        name: record.name.clone(),
    }
}

/// Builds a cache key from identity parts used by upsert/delete invalidation.
#[doc(hidden)]
pub fn cache_key_parts(
    kind: &str,
    provider: Option<&str>,
    account_type: &str,
    account_id: Option<&str>,
    name: &str,
) -> SecretCacheKey {
    SecretCacheKey {
        kind: kind.to_string(),
        provider: provider.map(str::to_string),
        account_type: account_type.to_string(),
        account_id: account_id.map(str::to_string),
        name: name.to_string(),
    }
}

/// Hashes format, ciphertext, nonce, and salt so a rotated blob cannot hit stale plaintext.
fn ciphertext_fingerprint(record: &EncryptedSecretRecord) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    record.format.hash(&mut h);
    record.ciphertext.hash(&mut h);
    record.cipher_nonce.hash(&mut h);
    record.kdf_salt.hash(&mut h);
    h.finish()
}

/// Returns cached plaintext only when the ciphertext fingerprint still matches.
fn cache_get(record: &EncryptedSecretRecord) -> Option<Vec<u8>> {
    let key = cache_key_for(record);
    let fp = ciphertext_fingerprint(record);
    let Ok(guard) = plaintext_cache().lock() else {
        return None;
    };
    guard.get(&key).and_then(|entry| {
        if entry.fingerprint == fp {
            Some(entry.plaintext.clone())
        } else {
            None
        }
    })
}

/// Stores unsealed bytes keyed by identity plus ciphertext fingerprint.
fn cache_put(record: &EncryptedSecretRecord, plaintext: &[u8]) {
    let Ok(mut guard) = plaintext_cache().lock() else {
        return;
    };
    guard.insert(
        cache_key_for(record),
        CachedPlaintext {
            fingerprint: ciphertext_fingerprint(record),
            plaintext: plaintext.to_vec(),
        },
    );
}

/// Drops the cached plaintext for one identity after an upsert.
#[doc(hidden)]
pub fn cache_invalidate_key(key: &SecretCacheKey) {
    if let Ok(mut guard) = plaintext_cache().lock() {
        guard.remove(key);
    }
}

/// Drops the cached plaintext of a deleted row, and lets log redaction
/// forget it.
#[doc(hidden)]
pub fn forget_deleted_key(key: &SecretCacheKey) {
    cache_invalidate_key(key);
    let row = redaction_row(key);
    bookclerk_config::retire_sealed_secrets(|registered| registered == row);
}

/// Drops every cached plaintext belonging to an account id. Log redaction
/// keeps them: the caller may not know whether the rows are gone.
#[doc(hidden)]
pub fn cache_invalidate_account(account_id: &str) {
    if let Ok(mut guard) = plaintext_cache().lock() {
        guard.retain(|k, _| k.account_id.as_deref() != Some(account_id));
    }
}

/// Drops the cached plaintexts of a provider's account whose rows were
/// deleted, and lets log redaction forget them.
///
/// # Arguments
///
/// * `provider` - The rows' provider.
/// * `account_type` - Their ownership namespace, from [`secret_account_type`].
/// * `account_id` - The account.
#[doc(hidden)]
pub fn forget_deleted_account(provider: &str, account_type: &str, account_id: &str) {
    cache_invalidate_account(account_id);
    bookclerk_config::retire_sealed_secrets(|registered| {
        registered
            .split(ROW_SEPARATOR)
            .skip(1)
            .take(3)
            .eq([provider, account_type, account_id])
    });
}

/// Separates the identity columns in a [`redaction_row`].
const ROW_SEPARATOR: char = '\u{1f}';

/// Names one row to the redaction registry: its kind, provider, account
/// type, account id and name.
fn redaction_row(key: &SecretCacheKey) -> String {
    [
        key.kind.as_str(),
        key.provider.as_deref().unwrap_or_default(),
        &key.account_type,
        key.account_id.as_deref().unwrap_or_default(),
        &key.name,
    ]
    .join(&ROW_SEPARATOR.to_string())
}

/// Registers a row's plaintext for log redaction. Every seal and every
/// unseal passes here, so no caller can hold a stored credential that logs
/// would show.
fn register_plaintext(key: &SecretCacheKey, plaintext: &[u8]) {
    use bookclerk_config::SealedContent;
    let content = match key.kind.as_str() {
        secret_kind::SOURCE_AUTH
        | secret_kind::WIDEVINE
        | secret_kind::LIBRARY_LINK
        | secret_kind::LIBRARY_JOIN
        | secret_kind::CLERK_CARD
        | secret_kind::PATRON_CARD
        | secret_kind::WINDOW_SESSION => SealedContent::Credential,
        // Settings, keys and codes, and any kind not named here.
        _ => SealedContent::Setting,
    };
    bookclerk_config::register_sealed_secret(&redaction_row(key), content, plaintext);
}

/// Drop every cached plaintext unseal.
///
/// Call when the process DEK identity changes. Password wrap of the same DEK
/// (`BCK1` → `BCK2`) does not require this — ciphertext and plaintext stay valid.
pub fn clear_unseal_cache() {
    if let Ok(mut guard) = plaintext_cache().lock() {
        guard.clear();
    }
}

#[cfg(test)]
fn clear_plaintext_cache_for_tests() {
    clear_unseal_cache();
}

// ── Record ───────────────────────────────────────────────────────────────────

/// A row from the `encrypted_secrets` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedSecretRecord {
    /// Surrogate primary key assigned by the database.
    pub id: Option<i64>,
    /// Secret kind discriminator (`source_auth`, `s3`, …).
    pub kind: String,
    /// Source / service name (`"audible"`, `"libro"`, `"s3"`, …) or `None`.
    pub provider: Option<String>,
    /// Ownership namespace — see [`secret_account_type`] constants.
    pub account_type: String,
    /// Per-provider account identifier (file stem, email, …) or `None`.
    pub account_id: Option<String>,
    /// Human-readable label / file-stem equivalent (e.g. `"alice.audible"`).
    pub name: String,
    /// Payload format; only [`FORMAT_SEALED_V2`] can be unsealed.
    pub format: String,
    /// Encrypted payload bytes for this secret.
    pub ciphertext: Vec<u8>,
    /// KDF algorithm id; unused, since no format derives a key per row.
    pub kdf_algorithm: Option<String>,
    /// KDF salt; unused, as [`Self::kdf_algorithm`].
    pub kdf_salt: Option<Vec<u8>>,
    /// KDF memory cost in KiB; unused, as [`Self::kdf_algorithm`].
    pub kdf_m_cost: Option<u32>,
    /// KDF iterations; unused, as [`Self::kdf_algorithm`].
    pub kdf_t_cost: Option<u32>,
    /// KDF parallel lanes; unused, as [`Self::kdf_algorithm`].
    pub kdf_p_cost: Option<u32>,
    /// Cipher algorithm identifier (e.g. `"xchacha20poly1305"`) or `None`.
    pub cipher_algorithm: Option<String>,
    /// AEAD nonce bytes used with `ciphertext`.
    pub cipher_nonce: Option<Vec<u8>>,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: String,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: String,
}

impl EncryptedSecretRecord {
    /// The place this row's value belongs, from its identity columns.
    #[must_use]
    pub fn sealed_for(&self) -> SealedFor<'_> {
        SealedFor::SecretRow {
            kind: &self.kind,
            provider: self.provider.as_deref(),
            account_type: &self.account_type,
            account_id: self.account_id.as_deref(),
            name: &self.name,
        }
    }
}

// ── Encryption constants ─────────────────────────────────────────────────────

/// Argon2id memory cost in KiB (64 MiB — OWASP minimum).
pub const KDF_M_COST: u32 = 65_536;
/// Argon2id time cost (iterations).
pub const KDF_T_COST: u32 = 3;
/// Argon2id parallelism factor.
pub const KDF_P_COST: u32 = 1;
/// KDF algorithm identifier.
pub const KDF_ALGORITHM: &str = "argon2id";
/// Cipher algorithm identifier stored alongside ciphertext rows.
pub const CIPHER_ALGORITHM: &str = "xchacha20poly1305";

// ── Master-key seal / unseal helpers ─────────────────────────────────────────

/// Builds a row sealed with the process DEK for the identity given here.
///
/// Store the row under exactly this identity: the value does not open under
/// another one. The plaintext is registered for log redaction under it too.
///
/// # Errors
///
/// Returns an error when no master key is configured or sealing fails.
pub fn build_sealed_record(
    plaintext: &[u8],
    kind: &str,
    provider: &str,
    account_type: &str,
    account_id: &str,
    name: &str,
) -> Result<EncryptedSecretRecord> {
    let dek = require_master_key(None)?;
    register_plaintext(
        &cache_key_parts(kind, Some(provider), account_type, Some(account_id), name),
        plaintext,
    );
    let (ciphertext, nonce) = seal_with_dek(
        plaintext,
        &dek,
        &SealedFor::SecretRow {
            kind,
            provider: Some(provider),
            account_type,
            account_id: Some(account_id),
            name,
        },
    )?;
    let now = now_str();
    Ok(EncryptedSecretRecord {
        id: None,
        kind: kind.to_string(),
        provider: Some(provider.to_string()),
        account_type: account_type.to_string(),
        account_id: Some(account_id.to_string()),
        name: name.to_string(),
        format: FORMAT_SEALED_V2.to_string(),
        ciphertext,
        kdf_algorithm: None,
        kdf_salt: None,
        kdf_m_cost: None,
        kdf_t_cost: None,
        kdf_p_cost: None,
        cipher_algorithm: Some(CIPHER_ALGORITHM.to_string()),
        cipher_nonce: Some(nonce),
        created_at: now.clone(),
        updated_at: now,
    })
}

/// Unseals a `sealed-v2` record with the process DEK.
///
/// The record's identity columns are authenticated: a value copied from
/// another row does not open. Any other format is refused.
///
/// Successful unseals are cached process-wide (keyed by secret identity +
/// ciphertext fingerprint) so repeated loads during acquire/scan do not
/// re-decrypt. Callers — including content-source plugins — need not cache.
/// The plaintext is registered for log redaction before it is returned.
///
/// # Errors
///
/// Returns an error when no master key is configured, or as
/// [`unseal_secret_with`].
pub fn unseal_secret(record: &EncryptedSecretRecord) -> Result<Vec<u8>> {
    if let Some(cached) = cache_get(record) {
        register_plaintext(&cache_key_for(record), &cached);
        return Ok(cached);
    }
    let dek = require_master_key(None)?;
    let plain = unseal_secret_with(record, &dek)?;
    register_plaintext(&cache_key_for(record), &plain);
    cache_put(record, &plain);
    Ok(plain)
}

/// Unseals a record with an explicit DEK, bypassing the cache.
///
/// # Arguments
///
/// * `record` - The row as the database returned it.
/// * `dek` - The key to try, such as one not yet configured for the process.
///
/// # Errors
///
/// Returns an error when the record is not `sealed-v2`, has no nonce, or
/// does not open with `dek` under its own identity.
pub fn unseal_secret_with(record: &EncryptedSecretRecord, dek: &MasterKey) -> Result<Vec<u8>> {
    if record.format != FORMAT_SEALED_V2 {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "secret {} was sealed by an older Bookclerk (format {:?}) and is not readable; \
             connect or set it again",
            record.name,
            record.format
        )));
    }
    let nonce = record.cipher_nonce.as_deref().ok_or_else(|| {
        LibraryError::Other(anyhow::anyhow!(
            "{FORMAT_SEALED_V2} record {} missing cipher_nonce",
            record.name
        ))
    })?;
    unseal_with_dek(&record.ciphertext, nonce, dek, &record.sealed_for())
}

/// Encode arbitrary bytes as a `b64:`-prefixed string.
#[must_use]
pub fn bytes_to_b64_string(bytes: &[u8]) -> String {
    format!("b64:{}", BASE64.encode(bytes))
}

/// Decode a `b64:`-prefixed string to bytes. Returns `None` if not prefixed.
#[must_use]
pub fn b64_string_to_bytes(s: &str) -> Option<Vec<u8>> {
    s.strip_prefix("b64:").and_then(|b| BASE64.decode(b).ok())
}

// ── Internal helpers ──────────────────────────────────────────────────────────

/// RFC 3339 UTC timestamp for `created_at` / `updated_at`.
#[doc(hidden)]
pub fn now_str() -> String {
    Utc::now().to_rfc3339()
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master_key::{configure_master_key, master_key_test_lock};
    use tempfile::tempdir;

    #[test]
    fn dek_identity_change_clears_unseal_cache() {
        let _dek = master_key_test_lock();
        clear_plaintext_cache_for_tests();
        let dir1 = tempdir().unwrap();
        let dir2 = tempdir().unwrap();
        configure_master_key(dir1.path()).unwrap();
        let record = build_sealed_record(
            b"cached-plain",
            secret_kind::SOURCE_AUTH,
            "libro",
            secret_account_type::INTEGRATION,
            "c",
            "c.libro.auth",
        )
        .unwrap();
        assert_eq!(unseal_secret(&record).unwrap(), b"cached-plain");
        // Install a different DEK — wrap of the same key would NOT clear; a new
        // master.key must flush so we do not return the old plaintext.
        configure_master_key(dir2.path()).unwrap();
        assert!(
            unseal_secret(&record).is_err(),
            "stale plaintext must not be served after DEK identity change"
        );
        clear_plaintext_cache_for_tests();
    }

    #[test]
    fn sealing_and_unsealing_register_for_redaction() {
        let _dek = master_key_test_lock();
        let _registry = bookclerk_config::secrets_registry_test_lock();
        clear_plaintext_cache_for_tests();
        let dir = tempdir().unwrap();
        configure_master_key(dir.path()).unwrap();
        let seal = |token: &str, account: &str| {
            build_sealed_record(
                format!(r#"{{"access_token":"{token}","email":"reader@example.com"}}"#).as_bytes(),
                secret_kind::SOURCE_AUTH,
                "libro",
                secret_account_type::INTEGRATION,
                account,
                "auth",
            )
            .unwrap()
        };
        let sealed = seal("first-login-7f3a9c", "s3-registry");
        assert!(bookclerk_config::contains_registered_secret(
            "guest said first-login-7f3a9c"
        ));

        // A plugin's secret setting is secret whatever it looks like.
        build_sealed_record(
            br#"{"value":"correct horse battery staple"}"#,
            secret_kind::PLUGIN_INSTANCE,
            "echo",
            secret_account_type::PLUGIN_INSTANCE,
            "s3-registry",
            "token",
        )
        .unwrap();
        assert!(bookclerk_config::contains_registered_secret(
            "guest said correct horse battery staple"
        ));

        // Another process's row, which only an unseal can register here.
        bookclerk_config::unregister_secret("first-login-7f3a9c");
        let key = cache_key_for(&sealed);
        let elsewhere = seal("restart-token-51d0", "s3-registry");
        forget_deleted_key(&key);
        bookclerk_config::unregister_secret("restart-token-51d0");
        assert!(!bookclerk_config::contains_registered_secret(
            "restart-token-51d0"
        ));
        for _cached in [false, true] {
            unseal_secret(&elsewhere).unwrap();
            assert!(bookclerk_config::contains_registered_secret(
                "restart-token-51d0"
            ));
            // Labels in the credential stay readable.
            assert!(!bookclerk_config::contains_registered_secret(
                "reader@example.com"
            ));
            bookclerk_config::retire_sealed_secrets(|row| row == redaction_row(&key));
            bookclerk_config::unregister_secret("restart-token-51d0");
        }

        seal("account-token-9b1e", "s3-registry");
        // Rows that may still be there, and another provider's, stay known.
        cache_invalidate_account("s3-registry");
        forget_deleted_account("audible", secret_account_type::INTEGRATION, "s3-registry");
        bookclerk_config::unregister_secret("account-token-9b1e");
        assert!(bookclerk_config::contains_registered_secret(
            "account-token-9b1e"
        ));
        forget_deleted_account("libro", secret_account_type::INTEGRATION, "s3-registry");
        bookclerk_config::unregister_secret("account-token-9b1e");
        assert!(!bookclerk_config::contains_registered_secret(
            "account-token-9b1e"
        ));
        clear_plaintext_cache_for_tests();
    }

    #[tokio::test]
    async fn b64_roundtrip() {
        let bytes = vec![0u8, 1, 2, 200, 255];
        let encoded = bytes_to_b64_string(&bytes);
        assert!(encoded.starts_with("b64:"));
        let decoded = b64_string_to_bytes(&encoded).unwrap();
        assert_eq!(decoded, bytes);
    }

    /// A copy of a sealed value under any other identity (another kind,
    /// provider, account namespace, account or name) does not open, so a
    /// database writer can't have the host hand it to someone else.
    #[test]
    fn a_sealed_value_opens_only_under_its_own_identity() {
        let _dek = master_key_test_lock();
        clear_plaintext_cache_for_tests();
        let dir = tempdir().unwrap();
        configure_master_key(dir.path()).unwrap();
        let sealed = build_sealed_record(
            b"victim",
            secret_kind::OPERATOR_TOKEN,
            "daemon",
            secret_account_type::OPERATOR,
            "default",
            "operator",
        )
        .unwrap();
        assert_eq!(unseal_secret(&sealed).unwrap(), b"victim");
        /// One change to a row's identity columns.
        type Move = fn(&mut EncryptedSecretRecord);
        let moved: [(&str, Move); 7] = [
            ("kind", |r| r.kind = secret_kind::PLUGIN_INSTANCE.into()),
            ("provider", |r| r.provider = Some("evil".into())),
            ("no provider", |r| r.provider = None),
            ("account_type", |r| {
                r.account_type = secret_account_type::PLUGIN_INSTANCE.into();
            }),
            ("account_id", |r| r.account_id = Some("other".into())),
            ("no account_id", |r| r.account_id = None),
            ("name", |r| r.name = "other".into()),
        ];
        for (field, change) in moved {
            let mut row = sealed.clone();
            change(&mut row);
            assert!(unseal_secret(&row).is_err(), "moved to another {field}");
        }
        // Bytes can't slide from one field into the next either.
        let mut shifted = sealed.clone();
        shifted.account_id = Some("defaultope".into());
        shifted.name = "rator".into();
        assert!(unseal_secret(&shifted).is_err());
        clear_plaintext_cache_for_tests();
    }

    /// An absent field is not an empty one, and the cache keeps them apart
    /// as the seal does.
    #[test]
    fn a_cached_value_opens_only_under_its_own_identity() {
        let _dek = master_key_test_lock();
        clear_plaintext_cache_for_tests();
        let dir = tempdir().unwrap();
        configure_master_key(dir.path()).unwrap();
        let sealed = build_sealed_record(
            b"cached",
            secret_kind::SOURCE_AUTH,
            "",
            secret_account_type::INTEGRATION,
            "",
            "alice.auth",
        )
        .unwrap();
        assert_eq!(unseal_secret(&sealed).unwrap(), b"cached");
        let mut no_provider = sealed.clone();
        no_provider.provider = None;
        assert!(unseal_secret(&no_provider).is_err());
        let mut no_account = sealed.clone();
        no_account.account_id = None;
        assert!(unseal_secret(&no_account).is_err());
        assert_eq!(unseal_secret(&sealed).unwrap(), b"cached");
        clear_plaintext_cache_for_tests();
    }

    /// Formats of earlier builds bound nothing to the row, so they are
    /// refused rather than read: the format column is as writable as the rest.
    #[test]
    fn unseal_refuses_every_other_format() {
        let _dek = master_key_test_lock();
        clear_plaintext_cache_for_tests();
        let dir = tempdir().unwrap();
        configure_master_key(dir.path()).unwrap();
        let mut record = build_sealed_record(
            b"plain",
            secret_kind::SOURCE_AUTH,
            "libro",
            secret_account_type::INTEGRATION,
            "alice",
            "alice.libro.auth",
        )
        .unwrap();
        for format in ["sealed-v1", "json-encrypted", "json", ""] {
            record.format = format.into();
            let err = unseal_secret(&record).unwrap_err().to_string();
            assert!(err.contains("older Bookclerk"), "{format}: {err}");
            assert!(err.contains("alice.libro.auth"), "{format}: {err}");
        }
        clear_plaintext_cache_for_tests();
    }
}
