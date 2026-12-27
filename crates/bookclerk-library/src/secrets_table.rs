//! Encrypted secrets store: the `encrypted_secrets` table half.
//!
//! The sealing half (formats, sealing and unsealing, the process-wide unseal
//! cache) lives in `bookclerk_secrets::secrets` and is re-exported here, so
//! `bookclerk_library::secrets::*` names both halves as before. This module
//! keeps the reads and writes of the `encrypted_secrets` table, which need
//! the database; every write invalidates the matching unseal cache entry.

use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};

pub use bookclerk_secrets::secrets::*;

use crate::entities::encrypted_secrets;
use crate::error::{LibraryError, Result};

// ── SecretStore ───────────────────────────────────────────────────────────────

/// Thin wrapper around a [`DatabaseConnection`] for `encrypted_secrets` CRUD.
///
/// Construct with [`SecretStore::new`] or call the standalone `async fn`
/// helpers directly. All methods are `async`.
pub struct SecretStore<'a> {
    /// SeaORM connection used for `encrypted_secrets` CRUD (ciphertext only; unseal is separate).
    db: &'a DatabaseConnection,
}

impl<'a> SecretStore<'a> {
    /// Constructs a store handle over an existing database connection.
    ///
    /// # Arguments
    ///
    /// * `db` - SeaORM connection owned by the caller for the lifetime of this handle.
    ///
    /// # Returns
    ///
    /// A [`SecretStore`] that delegates to the standalone CRUD helpers.
    pub fn new(db: &'a DatabaseConnection) -> Self {
        Self { db }
    }

    /// Inserts or replaces a sealed secret row.
    ///
    /// # Arguments
    ///
    /// * `record` - Fully populated sealed secret identity and ciphertext.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the database write fails.
    pub async fn upsert(&self, record: &EncryptedSecretRecord) -> Result<()> {
        upsert_secret(self.db, record).await
    }

    /// Loads one sealed secret by identity columns, if present.
    ///
    /// # Arguments
    ///
    /// * `kind` - Secret kind (`source_auth`, `s3`, …).
    /// * `provider` - Optional provider / plugin id filter.
    /// * `account_type` - `integration` or `operator`.
    /// * `account_id` - Optional account id filter.
    /// * `name` - Logical secret name within that identity.
    ///
    /// # Returns
    ///
    /// `Ok(Some(record))` when found, `Ok(None)` otherwise.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the database read fails.
    pub async fn get(
        &self,
        kind: &str,
        provider: Option<&str>,
        account_type: &str,
        account_id: Option<&str>,
        name: &str,
    ) -> Result<Option<EncryptedSecretRecord>> {
        get_secret(self.db, kind, provider, account_type, account_id, name).await
    }

    /// Lists sealed secrets with the given `kind`.
    ///
    /// # Arguments
    ///
    /// * `kind` - Secret kind to filter on.
    ///
    /// # Returns
    ///
    /// All matching sealed rows (ciphertext included).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the database read fails.
    pub async fn list(&self, kind: &str) -> Result<Vec<EncryptedSecretRecord>> {
        list_secrets(self.db, kind).await
    }

    /// Deletes one sealed secret by identity columns.
    ///
    /// # Arguments
    ///
    /// * `kind` - Secret kind (`source_auth`, `s3`, …).
    /// * `provider` - Optional provider / plugin id filter.
    /// * `account_type` - `integration` or `operator`.
    /// * `account_id` - Optional account id filter.
    /// * `name` - Logical secret name within that identity.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when the database delete fails.
    pub async fn delete(
        &self,
        kind: &str,
        provider: Option<&str>,
        account_type: &str,
        account_id: Option<&str>,
        name: &str,
    ) -> Result<()> {
        delete_secret(self.db, kind, provider, account_type, account_id, name).await
    }
}

// ── Standalone CRUD functions (typed SeaORM) ──────────────────────────────────

/// Insert or replace a secret in the DB using a single ON CONFLICT statement.
///
/// provider and account_id should always be `Some` for new writes.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn upsert_secret(db: &DatabaseConnection, record: &EncryptedSecretRecord) -> Result<()> {
    upsert_secret_on(db, record).await
}

/// Insert or replace a secret using an open connection or transaction.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn upsert_secret_on<C: ConnectionTrait>(
    db: &C,
    record: &EncryptedSecretRecord,
) -> Result<()> {
    encrypted_secrets::Entity::insert(row_for(record))
        .on_conflict(
            identity_conflict()
                .update_columns([
                    encrypted_secrets::Column::Format,
                    encrypted_secrets::Column::Ciphertext,
                    encrypted_secrets::Column::KdfAlgorithm,
                    encrypted_secrets::Column::KdfSalt,
                    encrypted_secrets::Column::KdfMCost,
                    encrypted_secrets::Column::KdfTCost,
                    encrypted_secrets::Column::KdfPCost,
                    encrypted_secrets::Column::CipherAlgorithm,
                    encrypted_secrets::Column::CipherNonce,
                    encrypted_secrets::Column::UpdatedAt,
                ])
                .to_owned(),
        )
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    forget_cached_secret(record);
    Ok(())
}

/// Stores a secret unless its row already exists, which is left as it is.
///
/// For a secret made on first use: read the row back afterwards, since
/// another node may have stored its own first.
///
/// # Errors
///
/// Returns an error when the database write fails.
pub async fn insert_secret_if_absent(
    db: &DatabaseConnection,
    record: &EncryptedSecretRecord,
) -> Result<()> {
    let written = encrypted_secrets::Entity::insert(row_for(record))
        .on_conflict(identity_conflict().do_nothing().to_owned())
        .exec_without_returning(db)
        .await;
    match written {
        // The row was there already.
        Ok(_) | Err(sea_orm::DbErr::RecordNotInserted) => Ok(()),
        Err(err) => Err(LibraryError::Orm(err)),
    }
}

/// The conflict on a row's identity columns.
fn identity_conflict() -> OnConflict {
    OnConflict::columns([
        encrypted_secrets::Column::Kind,
        encrypted_secrets::Column::Provider,
        encrypted_secrets::Column::AccountType,
        encrypted_secrets::Column::AccountId,
        encrypted_secrets::Column::Name,
    ])
}

/// The row `record` is written as, last changed now.
fn row_for(record: &EncryptedSecretRecord) -> encrypted_secrets::ActiveModel {
    let now = now_str();
    encrypted_secrets::ActiveModel {
        id: sea_orm::NotSet,
        kind: Set(record.kind.clone()),
        provider: Set(record.provider.clone()),
        account_type: Set(record.account_type.clone()),
        account_id: Set(record.account_id.clone()),
        name: Set(record.name.clone()),
        format: Set(record.format.clone()),
        ciphertext: Set(record.ciphertext.clone()),
        kdf_algorithm: Set(record.kdf_algorithm.clone()),
        kdf_salt: Set(record.kdf_salt.clone()),
        kdf_m_cost: Set(record.kdf_m_cost.map(i64::from)),
        kdf_t_cost: Set(record.kdf_t_cost.map(i64::from)),
        kdf_p_cost: Set(record.kdf_p_cost.map(i64::from)),
        cipher_algorithm: Set(record.cipher_algorithm.clone()),
        cipher_nonce: Set(record.cipher_nonce.clone()),
        created_at: Set(if record.created_at.is_empty() {
            now.clone()
        } else {
            record.created_at.clone()
        }),
        updated_at: Set(now),
    }
}

/// Drops the cached plaintext of `record`'s row, for a caller that rewrote
/// the row without [`upsert_secret_on`] (for example in a host batch).
#[doc(hidden)]
pub fn forget_cached_secret(record: &EncryptedSecretRecord) {
    cache_invalidate_key(&cache_key_parts(
        &record.kind,
        record.provider.as_deref(),
        &record.account_type,
        record.account_id.as_deref(),
        &record.name,
    ));
}

/// Fetch a single secret by its composite key. Returns `None` if not found.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn get_secret(
    db: &DatabaseConnection,
    kind: &str,
    provider: Option<&str>,
    account_type: &str,
    account_id: Option<&str>,
    name: &str,
) -> Result<Option<EncryptedSecretRecord>> {
    Ok(
        find_model(db, kind, provider, account_type, account_id, name)
            .await?
            .map(model_to_record),
    )
}

/// List all secrets of a given `kind`.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn list_secrets(
    db: &DatabaseConnection,
    kind: &str,
) -> Result<Vec<EncryptedSecretRecord>> {
    let rows = encrypted_secrets::Entity::find()
        .filter(encrypted_secrets::Column::Kind.eq(kind))
        .all(db)
        .await
        .map_err(LibraryError::Orm)?;
    Ok(rows.into_iter().map(model_to_record).collect())
}

/// Delete integration-account secrets for `account_id` under `provider`
/// (the owning plugin key).
///
/// Operator-typed secrets (e.g. S3 destination credentials) are never
/// matched — they have `account_type = "operator"` and survive account
/// revocation.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn delete_secrets_for_account(
    db: &DatabaseConnection,
    provider: &str,
    account_id: &str,
) -> Result<()> {
    encrypted_secrets::Entity::delete_many()
        .filter(encrypted_secrets::Column::AccountType.eq(secret_account_type::INTEGRATION))
        .filter(encrypted_secrets::Column::Provider.eq(provider))
        .filter(encrypted_secrets::Column::AccountId.eq(account_id))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    forget_deleted_account(provider, secret_account_type::INTEGRATION, account_id);
    Ok(())
}

/// Deletes every secret sealed for one plugin instance: those an operator
/// typed and those the library made.
///
/// # Arguments
///
/// * `db` - The library database.
/// * `instance_id` - The plugin instance's id.
///
/// # Errors
///
/// Returns an error when the delete fails.
pub async fn delete_secrets_for_instance(db: &DatabaseConnection, instance_id: &str) -> Result<()> {
    encrypted_secrets::Entity::delete_many()
        .filter(encrypted_secrets::Column::AccountType.eq(secret_account_type::PLUGIN_INSTANCE))
        .filter(encrypted_secrets::Column::AccountId.eq(instance_id))
        .exec(db)
        .await
        .map_err(LibraryError::Orm)?;
    cache_invalidate_account(instance_id);
    Ok(())
}

/// Delete a secret by its composite key. No-op if it does not exist.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn delete_secret(
    db: &DatabaseConnection,
    kind: &str,
    provider: Option<&str>,
    account_type: &str,
    account_id: Option<&str>,
    name: &str,
) -> Result<()> {
    delete_secret_on(db, kind, provider, account_type, account_id, name).await?;
    forget_deleted_key(&cache_key_parts(
        kind,
        provider,
        account_type,
        account_id,
        name,
    ));
    Ok(())
}

/// Delete a secret by composite key on an open connection or transaction.
///
/// Log redaction keeps the value: the transaction may still roll back and
/// leave the row in place.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn delete_secret_on<C: ConnectionTrait>(
    db: &C,
    kind: &str,
    provider: Option<&str>,
    account_type: &str,
    account_id: Option<&str>,
    name: &str,
) -> Result<()> {
    let mut q = encrypted_secrets::Entity::delete_many()
        .filter(encrypted_secrets::Column::Kind.eq(kind))
        .filter(encrypted_secrets::Column::AccountType.eq(account_type))
        .filter(encrypted_secrets::Column::Name.eq(name));
    q = match provider {
        Some(p) => q.filter(encrypted_secrets::Column::Provider.eq(p)),
        None => q.filter(encrypted_secrets::Column::Provider.is_null()),
    };
    q = match account_id {
        Some(a) => q.filter(encrypted_secrets::Column::AccountId.eq(a)),
        None => q.filter(encrypted_secrets::Column::AccountId.is_null()),
    };
    q.exec(db).await.map_err(LibraryError::Orm)?;
    cache_invalidate_key(&cache_key_parts(
        kind,
        provider,
        account_type,
        account_id,
        name,
    ));
    Ok(())
}

// ── Internal helpers ──────────────────────────────────────────────────────────

/// Loads one `encrypted_secrets` row by composite identity; `None` when missing.
async fn find_model(
    db: &DatabaseConnection,
    kind: &str,
    provider: Option<&str>,
    account_type: &str,
    account_id: Option<&str>,
    name: &str,
) -> Result<Option<encrypted_secrets::Model>> {
    let mut q = encrypted_secrets::Entity::find()
        .filter(encrypted_secrets::Column::Kind.eq(kind))
        .filter(encrypted_secrets::Column::AccountType.eq(account_type))
        .filter(encrypted_secrets::Column::Name.eq(name));
    q = match provider {
        Some(p) => q.filter(encrypted_secrets::Column::Provider.eq(p)),
        None => q.filter(encrypted_secrets::Column::Provider.is_null()),
    };
    q = match account_id {
        Some(a) => q.filter(encrypted_secrets::Column::AccountId.eq(a)),
        None => q.filter(encrypted_secrets::Column::AccountId.is_null()),
    };
    q.one(db).await.map_err(LibraryError::Orm)
}

/// Maps a SeaORM row onto [`EncryptedSecretRecord`] (ciphertext stays sealed).
#[must_use]
pub fn model_to_record(model: encrypted_secrets::Model) -> EncryptedSecretRecord {
    EncryptedSecretRecord {
        id: Some(model.id),
        kind: model.kind,
        provider: model.provider,
        account_type: model.account_type,
        account_id: model.account_id,
        name: model.name,
        format: model.format,
        ciphertext: model.ciphertext,
        kdf_algorithm: model.kdf_algorithm,
        kdf_salt: model.kdf_salt,
        kdf_m_cost: model.kdf_m_cost.map(|n| n as u32),
        kdf_t_cost: model.kdf_t_cost.map(|n| n as u32),
        kdf_p_cost: model.kdf_p_cost.map(|n| n as u32),
        cipher_algorithm: model.cipher_algorithm,
        cipher_nonce: model.cipher_nonce,
        created_at: model.created_at,
        updated_at: model.updated_at,
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master_key::{ensure_shared_test_dek, master_key_test_read_lock_async};

    /// Shared process DEK for sealing tests (read-locked so mutators wait).
    async fn setup_dek() -> tokio::sync::RwLockReadGuard<'static, ()> {
        let guard = master_key_test_read_lock_async().await;
        ensure_shared_test_dek();
        guard
    }

    #[tokio::test]
    async fn upsert_sealed_and_get() {
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        let plaintext = b"test-sealed-payload";
        let record = build_sealed_record(
            plaintext,
            secret_kind::SOURCE_AUTH,
            "libro",
            secret_account_type::INTEGRATION,
            "alice",
            "alice.libro.auth",
        )
        .unwrap();
        upsert_secret(&db, &record).await.unwrap();

        let fetched = get_secret(
            &db,
            secret_kind::SOURCE_AUTH,
            Some("libro"),
            secret_account_type::INTEGRATION,
            Some("alice"),
            "alice.libro.auth",
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(fetched.format, FORMAT_SEALED_V2);
        let recovered = unseal_secret(&fetched).unwrap();
        assert_eq!(recovered, plaintext);
        // Second unseal must hit the process cache (same ciphertext).
        let again = unseal_secret(&fetched).unwrap();
        assert_eq!(again, plaintext);
    }

    #[tokio::test]
    async fn unseal_cache_invalidates_on_upsert() {
        let _dek = setup_dek().await;
        clear_unseal_cache();
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        let first = build_sealed_record(
            b"v1",
            secret_kind::SOURCE_AUTH,
            "libro",
            secret_account_type::INTEGRATION,
            "bob",
            "bob.libro.auth",
        )
        .unwrap();
        upsert_secret(&db, &first).await.unwrap();
        let fetched = get_secret(
            &db,
            secret_kind::SOURCE_AUTH,
            Some("libro"),
            secret_account_type::INTEGRATION,
            Some("bob"),
            "bob.libro.auth",
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(unseal_secret(&fetched).unwrap(), b"v1");

        let second = build_sealed_record(
            b"v2",
            secret_kind::SOURCE_AUTH,
            "libro",
            secret_account_type::INTEGRATION,
            "bob",
            "bob.libro.auth",
        )
        .unwrap();
        upsert_secret(&db, &second).await.unwrap();
        let fetched2 = get_secret(
            &db,
            secret_kind::SOURCE_AUTH,
            Some("libro"),
            secret_account_type::INTEGRATION,
            Some("bob"),
            "bob.libro.auth",
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(unseal_secret(&fetched2).unwrap(), b"v2");
    }

    #[tokio::test]
    async fn upsert_replaces_same_composite_key() {
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        for i in 0u8..2 {
            let rec = build_sealed_record(
                &[i],
                secret_kind::S3,
                "s3",
                secret_account_type::OPERATOR,
                "default",
                "default",
            )
            .unwrap();
            upsert_secret(&db, &rec).await.unwrap();
        }
        let all = list_secrets(&db, secret_kind::S3).await.unwrap();
        assert_eq!(all.len(), 1);
        let recovered = unseal_secret(&all[0]).unwrap();
        assert_eq!(recovered, &[1u8]);
    }

    #[tokio::test]
    async fn insert_if_absent_keeps_the_first_secret() {
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        for i in 0u8..2 {
            let rec = build_sealed_record(
                &[i],
                secret_kind::S3,
                "s3",
                secret_account_type::OPERATOR,
                "default",
                "default",
            )
            .unwrap();
            insert_secret_if_absent(&db, &rec).await.unwrap();
        }
        let all = list_secrets(&db, secret_kind::S3).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(unseal_secret(&all[0]).unwrap(), &[0u8]);
    }

    #[tokio::test]
    async fn list_secrets_by_kind() {
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        for (provider, account_id, name) in &[
            ("libro", "alice", "alice.libro.auth"),
            ("chirp", "bob", "bob.chirp.auth"),
        ] {
            let rec = build_sealed_record(
                b"x",
                secret_kind::SOURCE_AUTH,
                provider,
                secret_account_type::INTEGRATION,
                account_id,
                name,
            )
            .unwrap();
            upsert_secret(&db, &rec).await.unwrap();
        }
        let secrets = list_secrets(&db, secret_kind::SOURCE_AUTH).await.unwrap();
        assert_eq!(secrets.len(), 2);
    }

    /// The `SecretStore` handle reads and writes through the same helpers.
    #[tokio::test]
    async fn secret_store_handle_round_trips() {
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        let store = SecretStore::new(&db);
        let rec = build_sealed_record(
            b"handle-payload",
            secret_kind::SOURCE_AUTH,
            "chirp",
            secret_account_type::INTEGRATION,
            "dana",
            "dana.chirp.auth",
        )
        .unwrap();
        store.upsert(&rec).await.unwrap();

        let fetched = store
            .get(
                secret_kind::SOURCE_AUTH,
                Some("chirp"),
                secret_account_type::INTEGRATION,
                Some("dana"),
                "dana.chirp.auth",
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(unseal_secret(&fetched).unwrap(), b"handle-payload");
        assert!(store
            .list(secret_kind::SOURCE_AUTH)
            .await
            .unwrap()
            .iter()
            .any(|r| r.name == "dana.chirp.auth"));

        store
            .delete(
                secret_kind::SOURCE_AUTH,
                Some("chirp"),
                secret_account_type::INTEGRATION,
                Some("dana"),
                "dana.chirp.auth",
            )
            .await
            .unwrap();
        assert!(store
            .get(
                secret_kind::SOURCE_AUTH,
                Some("chirp"),
                secret_account_type::INTEGRATION,
                Some("dana"),
                "dana.chirp.auth",
            )
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn delete_secret_test() {
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        let rec = build_sealed_record(
            b"{}",
            secret_kind::S3,
            "s3",
            secret_account_type::OPERATOR,
            "default",
            "default",
        )
        .unwrap();
        upsert_secret(&db, &rec).await.unwrap();

        delete_secret(
            &db,
            secret_kind::S3,
            Some("s3"),
            secret_account_type::OPERATOR,
            Some("default"),
            "default",
        )
        .await
        .unwrap();

        let result = get_secret(
            &db,
            secret_kind::S3,
            Some("s3"),
            secret_account_type::OPERATOR,
            Some("default"),
            "default",
        )
        .await
        .unwrap();
        assert!(result.is_none());
    }

    /// A delete that may still roll back keeps the value redacted; one that is
    /// final lets it go.
    #[tokio::test]
    async fn only_a_final_delete_ends_redaction() {
        const SECRET: &str = "rollback-secret-4c81";
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        let (kind, owner) = (secret_kind::S3, secret_account_type::OPERATOR);
        let rec =
            build_sealed_record(SECRET.as_bytes(), kind, "s3", owner, "rollback", "key").unwrap();
        upsert_secret(&db, &rec).await.unwrap();
        let is_kept = || {
            // Ends the hour a value lingers after its row is gone.
            bookclerk_config::unregister_secret(SECRET);
            bookclerk_config::contains_registered_secret(SECRET)
        };

        delete_secret_on(&db, kind, Some("s3"), owner, Some("rollback"), "key")
            .await
            .unwrap();
        assert!(is_kept());
        delete_secret(&db, kind, Some("s3"), owner, Some("rollback"), "key")
            .await
            .unwrap();
        assert!(!is_kept());
    }

    #[tokio::test]
    async fn delete_secrets_for_account_only_integration() {
        let _dek = setup_dek().await;
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();

        let auth_rec = build_sealed_record(
            b"auth",
            secret_kind::SOURCE_AUTH,
            "audible",
            secret_account_type::INTEGRATION,
            "alice",
            "alice.audible.auth",
        )
        .unwrap();
        upsert_secret(&db, &auth_rec).await.unwrap();

        // S3 row: account_type=operator, account_id="default" — must never be touched.
        let s3_rec = build_sealed_record(
            b"s3creds",
            secret_kind::S3,
            "s3",
            secret_account_type::OPERATOR,
            "default",
            "default",
        )
        .unwrap();
        upsert_secret(&db, &s3_rec).await.unwrap();

        // Deleting integration secrets for "alice" must not touch the operator S3 row.
        delete_secrets_for_account(&db, "audible", "alice")
            .await
            .unwrap();

        let auth = get_secret(
            &db,
            secret_kind::SOURCE_AUTH,
            Some("audible"),
            secret_account_type::INTEGRATION,
            Some("alice"),
            "alice.audible.auth",
        )
        .await
        .unwrap();
        assert!(auth.is_none(), "source_auth for alice should be deleted");

        let s3 = get_secret(
            &db,
            secret_kind::S3,
            Some("s3"),
            secret_account_type::OPERATOR,
            Some("default"),
            "default",
        )
        .await
        .unwrap();
        assert!(s3.is_some(), "operator S3 row must survive");

        // Also: deleting integration "default" must not delete the operator S3 row.
        delete_secrets_for_account(&db, "s3", "default")
            .await
            .unwrap();
        let s3_still = get_secret(
            &db,
            secret_kind::S3,
            Some("s3"),
            secret_account_type::OPERATOR,
            Some("default"),
            "default",
        )
        .await
        .unwrap();
        assert!(
            s3_still.is_some(),
            "operator S3 row must survive even when deleting account_id='default' as integration"
        );
    }
}
