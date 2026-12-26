//! The key the OIDC provider signs access and ID tokens with.
//!
//! One random RSA key per library, made the first time it is needed and
//! kept sealed in `encrypted_secrets`, so every node that shares the
//! database signs with the same one. It has nothing to do with the operator
//! token: a token says nothing about the operator token, and rotating that
//! one leaves the provider's tokens valid. Apps check signatures with the
//! public half, published at `GET /oidc/jwks`.

use std::sync::Arc;

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use bookclerk_library::secrets::{
    build_sealed_record, get_secret, insert_secret_if_absent, secret_account_type, secret_kind,
    unseal_secret,
};
use bookclerk_library::LibraryStore;
use bookclerk_player_api::access_token::{AccessToken, AccessTokenKey};
use jsonwebtoken::jwk::{AlgorithmParameters, Jwk, ThumbprintHash};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::api::AppState;

/// The one algorithm tokens are signed and checked with.
const ALGORITHM: Algorithm = Algorithm::RS256;

/// `account_id` and `name` of the library's one key row.
const KEY_ROW: &str = "default";

/// `provider` of the key row: the daemon's own secrets.
const KEY_PROVIDER: &str = "daemon";

/// The library's signing key, ready to sign and check.
pub struct SigningKey {
    /// The private key.
    signs: EncodingKey,
    /// The public key, as this daemon checks its own access tokens.
    checks: AccessTokenKey,
    /// The public key as apps read it.
    public: PublicSigningKey,
}

/// `GET /oidc/jwks`: the public keys that check this library's tokens.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct JwksDocument {
    /// The keys; the token's `kid` header names the one it was signed with.
    keys: Vec<PublicSigningKey>,
}

/// One RSA public key as a JSON Web Key (RFC 7517).
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PublicSigningKey {
    /// Key type, always `RSA`.
    #[schema(example = "RSA")]
    kty: &'static str,
    /// What the key is for, always `sig`.
    #[serde(rename = "use")]
    #[schema(example = "sig")]
    usage: &'static str,
    /// The signature algorithm, always `RS256`.
    #[schema(example = "RS256")]
    alg: &'static str,
    /// The key's id: its SHA-256 thumbprint (RFC 7638).
    #[schema(example = "NzbLsXh8uDCcd-6MNwXF4W_7noWXFZAfHkxZsRGC9Xs")]
    kid: String,
    /// The modulus, base64url.
    #[schema(example = "0vx7agoebGcQSuuPiLJXZptN9nndrQmbXEps2aiAFbWhM78LhWx4cbbfAAtVT86z…")]
    n: String,
    /// The public exponent, base64url.
    #[schema(example = "AQAB")]
    e: String,
}

impl SigningKey {
    /// Reads a key from its PKCS#8 PEM.
    ///
    /// # Errors
    ///
    /// When the bytes are not an RSA private key.
    fn from_pem(pem: &[u8]) -> anyhow::Result<Self> {
        let signs = EncodingKey::from_rsa_pem(pem)?;
        let jwk = Jwk::from_encoding_key(&signs, ALGORITHM)?;
        let kid = jwk.thumbprint(ThumbprintHash::SHA256)?;
        let AlgorithmParameters::RSA(rsa) = &jwk.algorithm else {
            anyhow::bail!("the signing key is not an RSA key");
        };
        Ok(Self {
            checks: AccessTokenKey::from_components(&rsa.n, &rsa.e)?,
            public: PublicSigningKey {
                kty: "RSA",
                usage: "sig",
                alg: "RS256",
                kid,
                n: rsa.n.clone(),
                e: rsa.e.clone(),
            },
            signs,
        })
    }

    /// Signs `claims` as a JWT whose header names this key.
    ///
    /// # Errors
    ///
    /// When the claims cannot be serialized or signed.
    pub fn sign(&self, claims: &Value) -> anyhow::Result<String> {
        let mut header = Header::new(ALGORITHM);
        header.kid = Some(self.public.kid.clone());
        Ok(jsonwebtoken::encode(&header, claims, &self.signs)?)
    }

    /// Reads an access token this key signed that has not expired.
    ///
    /// # Returns
    ///
    /// `None` for any other text; [`AccessTokenKey::verify`] has the rules.
    #[must_use]
    pub fn verify(&self, token: &str) -> Option<AccessToken> {
        self.checks.verify(token)
    }
}

/// The library's signing key, made and stored on first use.
///
/// Two nodes that make one at the same time both read back the row that was
/// stored first.
///
/// # Errors
///
/// When the row cannot be read, unsealed or stored, or holds no RSA key.
pub async fn signing_key(library: &LibraryStore) -> anyhow::Result<SigningKey> {
    if let Some(key) = stored_key(library).await? {
        return Ok(key);
    }
    // Finding two primes takes a noticeable fraction of a second, and
    // `/oidc/jwks` is open to all: one request makes the key, others wait.
    static MAKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _making = MAKING.lock().await;
    if let Some(key) = stored_key(library).await? {
        return Ok(key);
    }
    let made = bookclerk_config::task::spawn_blocking(make_key).await??;
    let record = build_sealed_record(
        &made,
        secret_kind::OIDC_SIGNING_KEY,
        KEY_PROVIDER,
        secret_account_type::OPERATOR,
        KEY_ROW,
        KEY_ROW,
    )?;
    insert_secret_if_absent(library.db(), &record).await?;
    stored_key(library)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the OIDC signing key was not stored"))
}

/// The stored key, or `None` when the library has none yet.
///
/// # Errors
///
/// When the row cannot be read or unsealed, or holds no RSA key.
async fn stored_key(library: &LibraryStore) -> anyhow::Result<Option<SigningKey>> {
    let row = get_secret(
        library.db(),
        secret_kind::OIDC_SIGNING_KEY,
        Some(KEY_PROVIDER),
        secret_account_type::OPERATOR,
        Some(KEY_ROW),
        KEY_ROW,
    )
    .await?;
    let Some(row) = row else { return Ok(None) };
    let pem = Zeroizing::new(unseal_secret(&row)?);
    hide_in_logs(&pem);
    SigningKey::from_pem(&pem).map(Some)
}

/// Registers a private key with log and diagnostics redaction.
///
/// The whole PEM, and the same text as JSON or a debug format writes it,
/// with each line break as `\\n`.
///
/// # Arguments
///
/// * `pem` - The key's PKCS#8 PEM.
fn hide_in_logs(pem: &[u8]) {
    if let Ok(text) = std::str::from_utf8(pem) {
        bookclerk_config::register_secret(text);
        let on_one_line = Zeroizing::new(text.trim().replace('\n', "\\n"));
        bookclerk_config::register_secret(on_one_line.as_str());
    }
}

/// A new random 2048-bit RSA key, as PKCS#8 PEM.
///
/// Logs hide it from here on.
///
/// # Errors
///
/// When the key cannot be generated.
fn make_key() -> anyhow::Result<Zeroizing<Vec<u8>>> {
    let pair = KeyPair::generate(KeySize::Rsa2048)
        .map_err(|_| anyhow::anyhow!("no RSA key could be made"))?;
    let der = AsDer::<Pkcs8V1Der<'_>>::as_der(&pair)
        .map_err(|_| anyhow::anyhow!("the RSA key could not be encoded"))?;
    let body = Zeroizing::new(STANDARD.encode(der.as_ref()));
    let mut pem = Zeroizing::new(Vec::with_capacity(body.len() * 2));
    pem.extend_from_slice(b"-----BEGIN PRIVATE KEY-----\n");
    for line in body.as_bytes().chunks(64) {
        pem.extend_from_slice(line);
        pem.push(b'\n');
    }
    pem.extend_from_slice(b"-----END PRIVATE KEY-----\n");
    hide_in_logs(&pem);
    Ok(pem)
}

/// The public keys an app checks this library's ID and access tokens with.
///
/// Answered only while operator authentication is on, like the rest of the
/// provider.
#[utoipa::path(
    get,
    path = "/oidc/jwks",
    responses(
        (status = 200, description = "The public signing keys, as a JSON Web Key Set.", body = JwksDocument),
        (status = 404, description = "Operator authentication is off, so this library signs nobody in elsewhere."),
        (status = 500, description = "The signing key could not be read or made."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn jwks(State(state): State<Arc<AppState>>) -> Result<Json<JwksDocument>, StatusCode> {
    crate::oidc::provider_is_on(&state).await?;
    let library = state.library_snapshot().await;
    let key = signing_key(&library).await.map_err(|err| {
        tracing::error!(error = %err, "OIDC signing key not available");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(Json(JwksDocument {
        keys: vec![key.public],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    /// Claims that expire `secs` from now.
    fn claims(secs: i64) -> Value {
        serde_json::json!({ "sub": "1", "aud": "app", "token_use": "access", "exp": Utc::now().timestamp() + secs })
    }

    #[test]
    fn only_its_own_unexpired_tokens_verify() {
        let key = SigningKey::from_pem(&make_key().unwrap()).unwrap();
        let token = key.sign(&claims(60)).unwrap();
        assert_eq!(key.verify(&token).unwrap().user_id, 1);
        let header = jsonwebtoken::decode_header(&token).unwrap();
        assert_eq!(header.alg, Algorithm::RS256);
        assert_eq!(header.kid.as_deref(), Some(key.public.kid.as_str()));

        assert!(key.verify(&key.sign(&claims(-1)).unwrap()).is_none());
        let no_expiry = key
            .sign(&serde_json::json!({ "sub": "1", "token_use": "access" }))
            .unwrap();
        assert!(key.verify(&no_expiry).is_none());
        let other = SigningKey::from_pem(&make_key().unwrap()).unwrap();
        assert!(other.verify(&token).is_none());

        // A public key is no shared secret: an HS256 token keyed with it is
        // refused, and so is an unsigned one.
        let hs256 = jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &claims(60),
            &EncodingKey::from_secret(key.public.n.as_bytes()).unwrap(),
        )
        .unwrap();
        assert!(key.verify(&hs256).is_none());
        let unsigned = token.rsplit_once('.').unwrap().0;
        assert!(key.verify(&format!("{unsigned}.")).is_none());
    }

    #[test]
    fn a_new_key_is_hidden_in_logs() {
        let pem = make_key().unwrap();
        let pem = std::str::from_utf8(&pem).unwrap();
        assert!(bookclerk_config::contains_registered_secret(pem));
        let quoted = format!("{pem:?}");
        assert!(bookclerk_config::contains_registered_secret(&quoted));
    }

    #[tokio::test]
    async fn a_stored_key_is_hidden_in_logs() {
        let (_state, library) =
            crate::test_support::phase2_state_unseeded("operator-token-for-tests").await;
        // Stored by another process: this one never made it.
        let pem = make_key().unwrap();
        let text = std::str::from_utf8(&pem).unwrap();
        let quoted = text.trim().replace('\n', "\\n");
        bookclerk_config::unregister_secret(text);
        bookclerk_config::unregister_secret(&quoted);
        assert!(!bookclerk_config::contains_registered_secret(text));
        let record = build_sealed_record(
            &pem,
            secret_kind::OIDC_SIGNING_KEY,
            KEY_PROVIDER,
            secret_account_type::OPERATOR,
            KEY_ROW,
            KEY_ROW,
        )
        .unwrap();
        insert_secret_if_absent(library.db(), &record)
            .await
            .unwrap();

        signing_key(&library).await.unwrap();
        assert!(bookclerk_config::contains_registered_secret(text));
        assert!(bookclerk_config::contains_registered_secret(&quoted));
    }

    #[test]
    fn bytes_that_are_no_key_are_an_error() {
        assert!(SigningKey::from_pem(b"not a key").is_err());
    }
}
