//! On a host joining a library with a sign-in (the OAuth code + PKCE join):
//! the sign-ins in progress.
//!
//! [`create_pending_join`] keeps everything the joining daemon must not
//! hand to the browser: the PKCE verifier and the node's Ed25519 and X25519
//! private keys are sealed with this install's DEK into one
//! `encrypted_secrets` row (`kind = library_join`), and the `pending_joins`
//! row stores only `hash_token(state)` and the public facts of the join.
//! [`open_pending_join`] reads the row when the browser comes back with the
//! owner's code and the same `state`, and [`finish_pending_join`] deletes it
//! once the redeem's outcome is final (a transient failure keeps it, so the
//! join can be retried with the same keys); [`take_pending_join`] does both
//! at once. A row older than [`PENDING_JOIN_TTL`] is refused, and deleted
//! when it is opened.

use crate::EntityKind;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use zeroize::Zeroizing;

use bookclerk_node_proto::LibraryKey;

use super::batch;
use super::library_links::{decode_spki_pin, LibraryLinkKeys};
use crate::entities::pending_joins;
use crate::error::{LibraryError, Result};
use crate::secrets::{
    build_sealed_record, delete_secret, get_secret, secret_account_type, secret_kind, unseal_secret,
};
use crate::store::LibraryStore;
use crate::token_hash::hash_token;

/// How long a sign-in may take before its pending row is refused.
pub const PENDING_JOIN_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// `encrypted_secrets.name` of a pending join's sealed material.
const PENDING_JOIN_SECRET_NAME: &str = "pending_join";

/// Length of each private key.
const KEY_LEN: usize = 32;

/// Longest PKCE verifier stored (RFC 7636 allows up to 128 characters).
const MAX_VERIFIER_BYTES: usize = 128;

/// Longest branch or library name stored.
pub const MAX_JOIN_NAME_BYTES: usize = 64;

/// Fixed-width UTC timestamp, so stored times compare correctly as text.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// What a joining daemon records when it starts a sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPendingJoin {
    /// Owner origin the sign-in goes to.
    pub owner_origin: String,
    /// SPKI pin the operator confirmed for a self-signed owner.
    pub spki_pin: Option<String>,
    /// The library's identity key `GET /api/node/v1/info` reported.
    pub library_key: LibraryKey,
    /// Library id `GET /api/node/v1/info` reported.
    pub parent_library_id: String,
    /// Library name the owner reported.
    pub library_name: String,
    /// Name this install joins as.
    pub branch_name: String,
    /// Redirect URI of the authorization request.
    pub redirect_uri: String,
    /// True when the operator offered to join as a shared branch (the install was
    /// empty); the callback may then apply a shared branch bootstrap.
    pub allow_shared_branch: bool,
}

/// A pending join as stored (no secrets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingJoin {
    /// Owner origin.
    pub owner_origin: String,
    /// Confirmed SPKI pin.
    pub spki_pin: Option<String>,
    /// The library's identity key the redeem's answer must be signed with.
    pub library_key: LibraryKey,
    /// Library id.
    pub parent_library_id: String,
    /// Library name.
    pub library_name: String,
    /// Branch name.
    pub branch_name: String,
    /// Redirect URI.
    pub redirect_uri: String,
    /// True when the operator offered to join as a shared branch.
    pub allow_shared_branch: bool,
    /// RFC 3339 expiry.
    pub expires_at: String,
}

impl TryFrom<pending_joins::Model> for PendingJoin {
    type Error = LibraryError;

    fn try_from(row: pending_joins::Model) -> Result<Self> {
        let library_key = LibraryKey::parse(&row.library_key)
            .map_err(|_| LibraryError::Invalid("pending join library key is malformed".into()))?;
        Ok(Self {
            owner_origin: row.owner_origin,
            spki_pin: row.spki_pin,
            library_key,
            parent_library_id: row.parent_library_id,
            library_name: row.library_name,
            branch_name: row.branch_name,
            redirect_uri: row.redirect_uri,
            allow_shared_branch: row.allow_shared_branch != 0,
            expires_at: row.expires_at,
        })
    }
}

/// A consumed pending join with its secrets. `Debug` prints no secret.
pub struct TakenJoin {
    /// The stored facts.
    pub join: PendingJoin,
    /// The PKCE verifier.
    pub verifier: Zeroizing<String>,
    /// The node keys generated for the join.
    pub keys: LibraryLinkKeys,
}

impl std::fmt::Debug for TakenJoin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TakenJoin")
            .field("join", &self.join)
            .field("keys", &self.keys)
            .finish_non_exhaustive()
    }
}

/// True for a short display name without control characters.
fn is_display_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= MAX_JOIN_NAME_BYTES
        && !name.chars().any(char::is_control)
}

/// Records a sign-in in progress: seals `verifier` and `keys` and writes the
/// row under `hash_token(state)`. Expired rows are purged first.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a malformed origin, pin, name or
/// verifier, an error when no master key is configured, and the write
/// error.
pub async fn create_pending_join(
    store: &LibraryStore,
    join: &NewPendingJoin,
    state: &str,
    verifier: &str,
    keys: &LibraryLinkKeys,
) -> Result<PendingJoin> {
    purge_expired_pending_joins(store).await?;
    let origin = bookclerk_node_proto::canonical_origin(&join.owner_origin)
        .ok_or_else(|| LibraryError::Invalid("owner origin must be an http(s) origin".into()))?;
    if let Some(pin) = join.spki_pin.as_deref() {
        decode_spki_pin(pin)?;
    }
    if !is_display_name(&join.branch_name) {
        return Err(LibraryError::Invalid(format!(
            "branch names must be 1 to {MAX_JOIN_NAME_BYTES} bytes without control characters"
        )));
    }
    // A library is named by its public host, which can be a long DNS name.
    if !bookclerk_node_proto::is_library_name(&join.library_name) {
        return Err(LibraryError::Invalid(format!(
            "library names must be 1 to {} bytes without control characters",
            bookclerk_node_proto::MAX_LIBRARY_NAME_BYTES
        )));
    }
    if state.len() < 16 || verifier.is_empty() || verifier.len() > MAX_VERIFIER_BYTES {
        return Err(LibraryError::Invalid("malformed state or verifier".into()));
    }
    let state_hash = hash_token(state);
    let mut plaintext = Zeroizing::new(Vec::with_capacity(2 * KEY_LEN + verifier.len()));
    plaintext.extend_from_slice(keys.sign_seed());
    plaintext.extend_from_slice(keys.box_secret());
    plaintext.extend_from_slice(verifier.as_bytes());
    let record = build_sealed_record(
        &plaintext,
        secret_kind::LIBRARY_JOIN,
        &join.parent_library_id,
        secret_account_type::OPERATOR,
        &state_hash,
        PENDING_JOIN_SECRET_NAME,
    )?;
    let now = Utc::now();
    let ttl = Duration::from_std(PENDING_JOIN_TTL)
        .map_err(|_| LibraryError::Invalid("pending join ttl out of range".into()))?;
    // The secret and its row land together as one batch to the database
    // plugin: a secret without a row would never be purged. The secret is
    // replaced the way `crate::secrets::upsert_secret_on` replaces it, by its
    // unique key, and keeps the stamp `build_sealed_record` gave it.
    let operation_id = format!("pending-join-create-{}", uuid::Uuid::new_v4());
    store
        .execute_host_batch(batch::request(
            &operation_id,
            vec![
                batch::exec(
                    "DELETE FROM encrypted_secrets \
                     WHERE kind = ? AND provider = ? AND account_type = ? \
                       AND account_id = ? AND name = ?",
                    vec![
                        batch::text(&record.kind),
                        batch::text_opt(record.provider.as_deref()),
                        batch::text(&record.account_type),
                        batch::text_opt(record.account_id.as_deref()),
                        batch::text(&record.name),
                    ],
                ),
                batch::exec(
                    "INSERT INTO encrypted_secrets (\
                        kind, provider, account_type, account_id, name, format, ciphertext, \
                        kdf_algorithm, kdf_salt, kdf_m_cost, kdf_t_cost, kdf_p_cost, \
                        cipher_algorithm, cipher_nonce, created_at, updated_at\
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    vec![
                        batch::text(&record.kind),
                        batch::text_opt(record.provider.as_deref()),
                        batch::text(&record.account_type),
                        batch::text_opt(record.account_id.as_deref()),
                        batch::text(&record.name),
                        batch::text(&record.format),
                        batch::blob(&record.ciphertext),
                        batch::text_opt(record.kdf_algorithm.as_deref()),
                        batch::blob_opt(record.kdf_salt.as_deref()),
                        batch::int_opt(record.kdf_m_cost.map(i64::from)),
                        batch::int_opt(record.kdf_t_cost.map(i64::from)),
                        batch::int_opt(record.kdf_p_cost.map(i64::from)),
                        batch::text_opt(record.cipher_algorithm.as_deref()),
                        batch::blob_opt(record.cipher_nonce.as_deref()),
                        batch::text(&record.created_at),
                        batch::text(&stamp(now)),
                    ],
                ),
                batch::exec(
                    "INSERT INTO pending_joins (\
                        state_hash, owner_origin, spki_pin, library_key, parent_library_id, \
                        library_name, branch_name, redirect_uri, allow_shared_branch, \
                        created_at, expires_at\
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    vec![
                        batch::text(&state_hash),
                        batch::text(&origin),
                        batch::text_opt(join.spki_pin.as_deref()),
                        batch::text(&join.library_key.to_string()),
                        batch::text(&join.parent_library_id),
                        batch::text(join.library_name.trim()),
                        batch::text(join.branch_name.trim()),
                        batch::text(&join.redirect_uri),
                        batch::int(i64::from(join.allow_shared_branch)),
                        batch::text(&stamp(now)),
                        batch::text(&stamp(now + ttl)),
                    ],
                ),
            ],
        ))
        .await?;
    pending_joins::Entity::find_by_id(hash_token(state))
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .ok_or_else(|| LibraryError::missing(EntityKind::PendingJoin))
        .and_then(PendingJoin::try_from)
}

/// Reads the pending join for `state` without consuming it: its facts and
/// unsealed secrets, so a redeem that fails for a reason a retry can fix
/// (the library unreachable, or its answer lost) can be tried again with
/// the same keys. `None` for an unknown, finished or expired state.
///
/// The caller serializes attempts for one state and calls
/// [`finish_pending_join`] once the outcome is final.
///
/// # Errors
///
/// Returns the read error, or [`LibraryError::Invalid`] when the sealed
/// material is malformed.
pub async fn open_pending_join(store: &LibraryStore, state: &str) -> Result<Option<TakenJoin>> {
    let state_hash = hash_token(state);
    let Some(row) = pending_joins::Entity::find_by_id(state_hash.clone())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(None);
    };
    if row.expires_at <= stamp(Utc::now()) {
        finish_pending_join(store, state).await?;
        return Ok(None);
    }
    let Some(record) = get_secret(
        store.db(),
        secret_kind::LIBRARY_JOIN,
        Some(&row.parent_library_id),
        secret_account_type::OPERATOR,
        Some(&state_hash),
        PENDING_JOIN_SECRET_NAME,
    )
    .await?
    else {
        return Ok(None);
    };
    let plaintext = Zeroizing::new(unseal_secret(&record)?);
    if plaintext.len() <= 2 * KEY_LEN {
        return Err(LibraryError::Invalid(
            "pending join secrets are malformed".into(),
        ));
    }
    let mut sign_seed = [0u8; KEY_LEN];
    let mut box_secret = [0u8; KEY_LEN];
    sign_seed.copy_from_slice(&plaintext[..KEY_LEN]);
    box_secret.copy_from_slice(&plaintext[KEY_LEN..2 * KEY_LEN]);
    let keys = LibraryLinkKeys::from_bytes(&sign_seed, &box_secret);
    zeroize::Zeroize::zeroize(&mut sign_seed);
    zeroize::Zeroize::zeroize(&mut box_secret);
    let verifier = std::str::from_utf8(&plaintext[2 * KEY_LEN..])
        .map_err(|_| LibraryError::Invalid("pending join verifier is malformed".into()))?;
    Ok(Some(TakenJoin {
        join: PendingJoin::try_from(row)?,
        verifier: Zeroizing::new(verifier.to_string()),
        keys,
    }))
}

/// Ends the pending join for `state`: deletes its row and sealed material.
///
/// # Returns
///
/// Whether this call removed the row (`false` when another call already
/// did, or there was none).
///
/// # Errors
///
/// Returns the write error.
pub async fn finish_pending_join(store: &LibraryStore, state: &str) -> Result<bool> {
    let state_hash = hash_token(state);
    let Some(row) = pending_joins::Entity::find_by_id(state_hash.clone())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(false);
    };
    // The sealed keys go first: a row left behind by a failed delete is
    // refused when opened (its secret is gone) and purged after its TTL.
    delete_secret(
        store.db(),
        secret_kind::LIBRARY_JOIN,
        Some(&row.parent_library_id),
        secret_account_type::OPERATOR,
        Some(&state_hash),
        PENDING_JOIN_SECRET_NAME,
    )
    .await?;
    let deleted = pending_joins::Entity::delete_many()
        .filter(pending_joins::Column::StateHash.eq(&state_hash))
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(deleted.rows_affected == 1)
}

/// Consumes the pending join for `state`: answers its facts and secrets once
/// and deletes both rows. `None` for an unknown, already consumed, or
/// expired state.
///
/// # Errors
///
/// Returns the read or write error, or [`LibraryError::Invalid`] when the
/// sealed material is malformed.
pub async fn take_pending_join(store: &LibraryStore, state: &str) -> Result<Option<TakenJoin>> {
    let opened = open_pending_join(store, state).await;
    // Single use: only the caller whose delete removed the row goes on. An
    // expired or malformed row goes too.
    let removed = finish_pending_join(store, state).await?;
    match opened? {
        Some(taken) if removed => Ok(Some(taken)),
        _ => Ok(None),
    }
}

/// Deletes every expired pending join and its sealed material. Answers how
/// many rows went.
///
/// # Errors
///
/// Returns the read or write error.
pub async fn purge_expired_pending_joins(store: &LibraryStore) -> Result<u64> {
    let now = stamp(Utc::now());
    let expired = pending_joins::Entity::find()
        .filter(pending_joins::Column::ExpiresAt.lte(&now))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let mut purged = 0;
    for row in expired {
        delete_secret(
            store.db(),
            secret_kind::LIBRARY_JOIN,
            Some(&row.parent_library_id),
            secret_account_type::OPERATOR,
            Some(&row.state_hash),
            PENDING_JOIN_SECRET_NAME,
        )
        .await?;
        let deleted = pending_joins::Entity::delete_many()
            .filter(pending_joins::Column::StateHash.eq(&row.state_hash))
            .exec(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        purged += deleted.rows_affected;
    }
    Ok(purged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master_key::master_key_test_lock_async;
    use sea_orm::sea_query::Expr;

    async fn store_in(dir: &std::path::Path) -> LibraryStore {
        let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.join("library.db"))
            .await
            .expect("open sqlite file");
        crate::apply_host_schema(&db).await.expect("schema");
        crate::configure_master_key(dir).expect("master key");
        LibraryStore::from_connection(db)
    }

    fn new_join() -> NewPendingJoin {
        NewPendingJoin {
            owner_origin: "HTTPS://Owner.Example:443".into(),
            spki_pin: None,
            library_key: bookclerk_node_proto::LibraryKey::of_seed(&[7; 32]),
            parent_library_id: "library-1".into(),
            library_name: "owner.example".into(),
            branch_name: "den".into(),
            redirect_uri: "http://localhost:8787/join/callback".into(),
            allow_shared_branch: false,
        }
    }

    /// External database adapters refuse interactive transactions, so the
    /// secret and the row land as one batch of three statements (#733), and
    /// a retry after a lost reply finds the same join.
    #[tokio::test]
    async fn a_pending_join_is_one_batch_without_an_interactive_transaction() {
        let _lock = master_key_test_lock_async().await;
        let dir = tempfile::tempdir().unwrap();
        crate::configure_master_key(dir.path()).expect("master key");
        for profile in crate::test_support::Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            let keys = LibraryLinkKeys::generate();
            let state = "s".repeat(43);
            let stored = create_pending_join(store, &new_join(), &state, "verifier-1", &keys)
                .await
                .unwrap();
            assert_eq!(stored.owner_origin, "https://owner.example");
            assert_eq!(kit.refused_begins(), 0, "{}", profile.name());
            assert_eq!(kit.batch_sizes(), [3], "{}", profile.name());
            // A lost reply leaves the whole batch applied: the row and its
            // sealed material are both there for the next step.
            let again = LibraryLinkKeys::generate();
            let state2 = "u".repeat(43);
            kit.lose_next_replies(1);
            let err = create_pending_join(store, &new_join(), &state2, "verifier-2", &again)
                .await
                .unwrap_err();
            assert!(matches!(err, LibraryError::Unavailable(_)), "{err}");
            let taken = take_pending_join(store, &state2).await.unwrap().unwrap();
            assert_eq!(taken.verifier.as_str(), "verifier-2");
            assert_eq!(taken.keys.sign_public_key(), again.sign_public_key());
            let first = take_pending_join(store, &state).await.unwrap().unwrap();
            assert_eq!(first.verifier.as_str(), "verifier-1");
            let secrets = crate::secrets::list_secrets(store.db(), secret_kind::LIBRARY_JOIN)
                .await
                .unwrap();
            assert_eq!(
                secrets.len(),
                0,
                "{}: sealed material left behind",
                profile.name()
            );
        }
    }

    #[tokio::test]
    async fn a_pending_join_is_taken_once_with_its_sealed_secrets() {
        let _lock = master_key_test_lock_async().await;
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path()).await;
        let keys = LibraryLinkKeys::generate();
        let state = "s".repeat(43);
        let stored = create_pending_join(&store, &new_join(), &state, "verifier-1", &keys)
            .await
            .unwrap();
        assert_eq!(stored.owner_origin, "https://owner.example");
        // Neither the state nor the verifier is stored in plain form.
        let rows = pending_joins::Entity::find().all(store.db()).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_ne!(rows[0].state_hash, state);
        assert!(!format!("{rows:?}").contains("verifier-1"));

        assert!(take_pending_join(&store, "other-state-value-xx")
            .await
            .unwrap()
            .is_none());
        let taken = take_pending_join(&store, &state).await.unwrap().unwrap();
        assert_eq!(taken.verifier.as_str(), "verifier-1");
        assert_eq!(taken.keys.sign_public_key(), keys.sign_public_key());
        assert_eq!(taken.keys.box_public_key(), keys.box_public_key());
        assert!(!format!("{taken:?}").contains("verifier-1"));
        assert!(take_pending_join(&store, &state).await.unwrap().is_none());
        let secrets = crate::secrets::list_secrets(store.db(), secret_kind::LIBRARY_JOIN)
            .await
            .unwrap();
        assert!(secrets.is_empty(), "the sealed material goes with the row");
    }

    #[tokio::test]
    async fn an_expired_pending_join_is_refused_and_purged() {
        let _lock = master_key_test_lock_async().await;
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path()).await;
        let state = "t".repeat(43);
        create_pending_join(
            &store,
            &new_join(),
            &state,
            "v",
            &LibraryLinkKeys::generate(),
        )
        .await
        .unwrap();
        pending_joins::Entity::update_many()
            .col_expr(
                pending_joins::Column::ExpiresAt,
                Expr::value("2000-01-01T00:00:00.000000Z"),
            )
            .exec(store.db())
            .await
            .unwrap();
        assert!(take_pending_join(&store, &state).await.unwrap().is_none());

        let again = "u".repeat(43);
        create_pending_join(
            &store,
            &new_join(),
            &again,
            "v",
            &LibraryLinkKeys::generate(),
        )
        .await
        .unwrap();
        pending_joins::Entity::update_many()
            .col_expr(
                pending_joins::Column::ExpiresAt,
                Expr::value("2000-01-01T00:00:00.000000Z"),
            )
            .exec(store.db())
            .await
            .unwrap();
        assert_eq!(purge_expired_pending_joins(&store).await.unwrap(), 1);
        assert!(
            crate::secrets::list_secrets(store.db(), secret_kind::LIBRARY_JOIN)
                .await
                .unwrap()
                .is_empty()
        );

        let mut bad = new_join();
        bad.branch_name = "a\nb".into();
        assert!(matches!(
            create_pending_join(&store, &bad, &again, "v", &LibraryLinkKeys::generate()).await,
            Err(LibraryError::Invalid(_))
        ));
    }
}
