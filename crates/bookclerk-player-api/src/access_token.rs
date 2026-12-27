//! Checks the access tokens apps send to `GET /oidc/userinfo`.
//!
//! The library signs each one as an RS256 JWT with a key of its own
//! (`bookclerkd-auth` holds the private half). An app sends it back in an
//! `Authorization` header, so the text is whatever a caller likes:
//! [`AccessTokenKey::verify`] reads it with the public half alone.

use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde_json::Value;

/// The scope of a token that names none.
const DEFAULT_SCOPE: &str = "openid profile";

/// The public half of the library's signing key, ready to check tokens.
pub struct AccessTokenKey(DecodingKey);

/// What an access token the library signed says, once it was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessToken {
    /// The patron it was issued for: `users.id`, from the `sub` claim.
    pub user_id: i64,
    /// The scopes the patron allowed, separated by spaces.
    pub scope: String,
}

impl AccessTokenKey {
    /// Makes the key from the members of an RSA JSON Web Key.
    ///
    /// # Arguments
    ///
    /// * `n` - The modulus, base64url without padding.
    /// * `e` - The public exponent, base64url without padding.
    ///
    /// # Errors
    ///
    /// When a member is not base64url.
    pub fn from_components(n: &str, e: &str) -> Result<Self, jsonwebtoken::errors::Error> {
        DecodingKey::from_rsa_components(n, e).map(Self)
    }

    /// Reads an access token this key's private half signed and that has
    /// not expired.
    ///
    /// The issuer and audience are not checked: only this library accepts
    /// its access tokens, whichever app they were issued to.
    ///
    /// # Returns
    ///
    /// `None` for any algorithm but RS256, another key or signature, a token
    /// without `exp` or past it, an ID token (`token_use` is not `access`),
    /// and a `sub` that is no user id.
    #[must_use]
    pub fn verify(&self, token: &str) -> Option<AccessToken> {
        let mut rules = Validation::new(Algorithm::RS256);
        rules.validate_aud = false;
        rules.leeway = 0;
        let claims = jsonwebtoken::decode::<Value>(token, &self.0, &rules)
            .ok()?
            .claims;
        let text = |name: &str| claims.get(name).and_then(Value::as_str);
        if text("token_use") != Some("access") {
            return None;
        }
        Some(AccessToken {
            user_id: text("sub")?.parse().ok()?,
            scope: text("scope").unwrap_or(DEFAULT_SCOPE).to_owned(),
        })
    }
}
