//! The refresh token the OpenID provider hands an app.
//!
//! A token names its grant (one app's sign-in by one person), so a token
//! that was already replaced can still end that grant when somebody uses it
//! again. The app presents it to `POST /oidc/token` and `POST /oidc/revoke`;
//! [`OidcRefreshToken::parse`] only reads its shape, and the caller must
//! still find the grant and compare the token's hash.

use bookclerk_secrets::token_hash::hash_token;
use uuid::Uuid;

/// Length of a grant id and of a secret, in bytes: a UUID as lowercase hex.
const PART_BYTES: usize = 32;

/// A refresh token as apps hold it: `<grant id>.<secret>`, each 32 lowercase
/// hex digits.
///
/// It is a credential, so it has no `Debug` and is never logged, and
/// `bookclerk_config::redact` scrubs anything of this shape from logs and
/// reports; the database keeps only [`Self::grant_hash`] and [`Self::token_hash`].
pub struct OidcRefreshToken {
    /// The part every token of one grant shares.
    grant: String,
    /// The whole token.
    raw: String,
}

impl OidcRefreshToken {
    /// Makes the first token of a new grant.
    #[must_use]
    pub fn new_grant() -> Self {
        Self::of_grant(Uuid::new_v4().simple().to_string())
    }

    /// Makes the token that replaces this one: the same grant, a new secret.
    #[must_use]
    pub fn successor(&self) -> Self {
        Self::of_grant(self.grant.clone())
    }

    /// Makes a token of `grant` with a new secret.
    fn of_grant(grant: String) -> Self {
        let raw = format!("{grant}.{}", Uuid::new_v4().simple());
        Self { grant, raw }
    }

    /// Reads a token an app presents.
    ///
    /// # Arguments
    ///
    /// * `raw` - The `refresh_token` or `token` parameter, as sent.
    ///
    /// # Returns
    ///
    /// `None` when it does not have the shape of a token this library gives
    /// out.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let part = |part: &str| {
            part.len() == PART_BYTES && part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let (grant, secret) = raw.split_once('.')?;
        (part(grant) && part(secret)).then(|| Self {
            grant: grant.to_owned(),
            raw: raw.to_owned(),
        })
    }

    /// The token to hand to the app.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.raw
    }

    /// SHA-256 of the grant id in hex, as stored.
    #[must_use]
    pub fn grant_hash(&self) -> String {
        hash_token(&self.grant)
    }

    /// SHA-256 of the whole token in hex, as stored.
    #[must_use]
    pub fn token_hash(&self) -> String {
        hash_token(&self.raw)
    }
}
