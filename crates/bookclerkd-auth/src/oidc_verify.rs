//! ID token verification for the OIDC RP: fetches the provider's keys and hands
//! them to [`bookclerk_oidc`], which holds everything that reads an answer.

pub use bookclerk_oidc::*;

use openidconnect::core::CoreJwsSigningAlgorithm;
use serde_json::Value;

/// Fetch JWKS and verify an ID token via `openidconnect` (sig, iss, aud/azp, exp, nonce).
///
/// # Errors
///
/// Returns `Err(())` when the value cannot be read or verified; the caller turns that into its own refusal.
#[allow(clippy::result_unit_err)] // Public only for the daemon crate; the move kept its signature.
pub async fn verify_id_token(
    token: &str,
    jwks_uri: &str,
    issuer: &str,
    audience: &str,
    nonce: &str,
    signing_algs: &[CoreJwsSigningAlgorithm],
) -> Result<Value, ()> {
    let jwks: Value = crate::oidc_rp::http_client()?
        .get(jwks_uri)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    verify_id_token_with_jwks(token, &jwks, issuer, audience, nonce, signing_algs)
}
