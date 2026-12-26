//! This library's own identity key.
//!
//! The library signs what it answers its branches with one Ed25519 key, so
//! that a proxy or tunnel that ends its TLS cannot put in keys of its own
//! (see [`bookclerk_node_proto::LibraryKey`]). [`library_identity`] makes
//! the key on first use and seals it with the library's DEK into
//! `encrypted_secrets` (`kind = library_key`). Shared branches share that
//! row, so every server of the library signs with the same key. Branches
//! pin its public half, so it is never replaced.

use zeroize::Zeroizing;

use bookclerk_node_proto::{EnrollAnswerContext, LibraryKey, WelcomeContext};

use crate::error::{LibraryError, Result};
use crate::secrets::{
    build_sealed_record, get_secret, insert_secret_if_absent, secret_account_type, secret_kind,
    unseal_secret, EncryptedSecretRecord,
};
use crate::store::LibraryStore;

/// `encrypted_secrets.name` of the identity seed.
const LIBRARY_KEY_NAME: &str = "identity";

/// Length of the Ed25519 seed.
const SEED_LEN: usize = 32;

/// The library's id and its signing key. `Debug` shows only public parts.
#[derive(Clone)]
pub struct LibraryIdentity {
    /// Library id.
    library_id: String,
    /// Ed25519 seed.
    seed: Zeroizing<[u8; SEED_LEN]>,
}

impl LibraryIdentity {
    /// The library id.
    #[must_use]
    pub fn library_id(&self) -> &str {
        &self.library_id
    }

    /// The public key branches pin.
    #[must_use]
    pub fn key(&self) -> LibraryKey {
        LibraryKey::of_seed(&self.seed)
    }

    /// Signs a node socket's `welcome`.
    #[must_use]
    pub fn sign_welcome(&self, ctx: &WelcomeContext<'_>) -> String {
        bookclerk_node_proto::sign_welcome(&self.seed, ctx)
    }

    /// Signs the answer to an enrollment.
    #[must_use]
    pub fn sign_enroll_answer(&self, ctx: &EnrollAnswerContext<'_>) -> String {
        bookclerk_node_proto::sign_enroll_answer(&self.seed, ctx)
    }
}

impl std::fmt::Debug for LibraryIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LibraryIdentity")
            .field("library_id", &self.library_id)
            .field("key", &self.key())
            .finish_non_exhaustive()
    }
}

/// This library's identity, making its key on first use. Two servers that
/// ask at once get the same key: the first row stored wins and both read it
/// back.
///
/// # Errors
///
/// Returns [`LibraryError::Unavailable`] while the library has no identity
/// row, an error when no master key is configured or the stored key does not
/// open with it, and the read or write error.
pub async fn library_identity(store: &LibraryStore) -> Result<LibraryIdentity> {
    let library_id = super::load_library_row(store)
        .await?
        .ok_or_else(|| LibraryError::Unavailable("library identity is not initialized".into()))?
        .library_id;
    if let Some(record) = stored_key(store, &library_id).await? {
        return open(library_id, &record);
    }
    let mut seed = Zeroizing::new([0u8; SEED_LEN]);
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        seed.as_mut_slice(),
    );
    let record = build_sealed_record(
        seed.as_slice(),
        secret_kind::LIBRARY_KEY,
        &library_id,
        secret_account_type::OPERATOR,
        &library_id,
        LIBRARY_KEY_NAME,
    )?;
    insert_secret_if_absent(store.db(), &record).await?;
    let record = stored_key(store, &library_id)
        .await?
        .ok_or_else(|| LibraryError::Unavailable("the library key was not stored".into()))?;
    let identity = open(library_id, &record)?;
    tracing::info!(library_key = %identity.key(), "the library has its identity key");
    Ok(identity)
}

/// The sealed identity row, when there is one.
async fn stored_key(
    store: &LibraryStore,
    library_id: &str,
) -> Result<Option<EncryptedSecretRecord>> {
    get_secret(
        store.db(),
        secret_kind::LIBRARY_KEY,
        Some(library_id),
        secret_account_type::OPERATOR,
        Some(library_id),
        LIBRARY_KEY_NAME,
    )
    .await
}

/// Opens the sealed identity row of `library_id`.
fn open(library_id: String, record: &EncryptedSecretRecord) -> Result<LibraryIdentity> {
    let plaintext = Zeroizing::new(unseal_secret(record)?);
    let seed: &[u8; SEED_LEN] = plaintext
        .as_slice()
        .try_into()
        .map_err(|_| LibraryError::Invalid("the stored library key is malformed".into()))?;
    // The scrubber matches text, so it is told the forms a log could show.
    bookclerk_config::register_secret(Zeroizing::new(hex::encode(seed)).as_str());
    bookclerk_config::register_secret(Zeroizing::new(crate::enrollment::base64_url(seed)).as_str());
    Ok(LibraryIdentity {
        library_id,
        seed: Zeroizing::new(*seed),
    })
}
