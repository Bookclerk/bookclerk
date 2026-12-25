//! Joining a library with an invite: the token in the link
//! ([`InviteToken`]), what the joining install sends
//! ([`InviteEnrollRequest`]) and what the library answers
//! ([`InviteEnrollAnswer`]).
//!
//! The token's secret stays on the joining install; the request carries a
//! signature made with the key it derives ([`crate::sign_invite`]).

use std::fmt;

use serde::de::{Deserializer, Error as _};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::library_key::LibraryKey;
use crate::step_up::strict_object;

/// Version tag that starts every invite token.
pub const INVITE_TOKEN_PREFIX: &str = "bcn1";

/// Longest invite token read, far above what a library mints.
pub const MAX_INVITE_TOKEN_BYTES: usize = 1024;

/// Characters of a link id: the hex of 16 random bytes.
const LINK_ID_LEN: usize = 32;

/// A parsed invite token. `Debug` prints no secret.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteToken {
    /// Public link id: 32 lowercase hex characters.
    pub link_id: String,
    /// The link's secret (base64url, no padding).
    pub secret: Zeroizing<String>,
    /// The library's identity key, for the joining install to pin.
    pub library_key: LibraryKey,
    /// SPKI pin of the library's self-signed certificate, when it has one.
    pub spki_pin: Option<String>,
}

impl fmt::Debug for InviteToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteToken")
            .field("link_id", &self.link_id)
            .field("library_key", &self.library_key)
            .field("spki_pin", &self.spki_pin)
            .finish_non_exhaustive()
    }
}

impl InviteToken {
    /// The token's text: `bcn1.<link_id>.<secret>.<library_key>`, and
    /// `.<spki_pin>` when there is one.
    #[must_use]
    pub fn to_text(&self) -> Zeroizing<String> {
        let mut text = format!(
            "{INVITE_TOKEN_PREFIX}.{}.{}.{}",
            self.link_id,
            self.secret.as_str(),
            self.library_key
        );
        if let Some(pin) = &self.spki_pin {
            text.push('.');
            text.push_str(pin);
        }
        Zeroizing::new(text)
    }
}

/// Parses an invite token, or a whole link whose fragment is the token.
/// Whitespace around it is ignored.
///
/// # Returns
///
/// `None` for anything but the text [`InviteToken::to_text`] writes.
#[must_use]
pub fn parse_invite_token(raw: &str) -> Option<InviteToken> {
    let raw = raw.trim();
    let token = raw.rsplit_once('#').map_or(raw, |(_, fragment)| fragment);
    if token.len() > MAX_INVITE_TOKEN_BYTES {
        return None;
    }
    let mut parts = token.split('.');
    if parts.next() != Some(INVITE_TOKEN_PREFIX) {
        return None;
    }
    let link_id = parts.next().filter(|id| is_link_id(id))?;
    let secret = parts.next().filter(|secret| is_base64url(secret))?;
    let library_key = LibraryKey::parse(parts.next()?).ok()?;
    let spki_pin = match parts.next() {
        Some(pin) if is_base64url(pin) => Some(pin.to_string()),
        Some(_) => return None,
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(InviteToken {
        link_id: link_id.to_string(),
        secret: Zeroizing::new(secret.to_string()),
        library_key,
        spki_pin,
    })
}

/// True for an invite's link id: 32 lowercase hex characters.
#[must_use]
pub fn is_link_id(raw: &str) -> bool {
    raw.len() == LINK_ID_LEN
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// True for base64url text without padding that is not empty.
fn is_base64url(raw: &str) -> bool {
    !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `POST /api/node/v1/enroll` body. Keys and the signature are base64url
/// without padding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct InviteEnrollRequest {
    /// Link id from the token.
    #[schema(example = "9f2c7b1e4a8d3c6f0b5e2a7d4c1f8e3b")]
    pub link_id: String,
    /// Ed25519 signature over the library's key, the link id, both public
    /// keys and the version, with the key the link's secret derives. The
    /// secret itself is never sent.
    #[schema(
        example = "5vJ0Yq3cT8mXbN1kLrW6hZ2sPdG9fA4uEoV7iCyQxR0tKjMzB5wHnS8gUaDlFe3pI6OvTqX1mYcZkRbW2sJhNA"
    )]
    pub sig: String,
    /// Ed25519 public signing key.
    #[schema(example = "Nflg3bNZ7h6Q7aePwVccVzry1BxzaqtguKtJlkfPE0M")]
    pub sign_pk: String,
    /// X25519 public box key.
    #[schema(example = "hSDwCYkwp1R0i33ctD73Wg2_Og0mOBr066SpjqqbTmo")]
    pub box_pk: String,
    /// Host's Bookclerk version.
    #[serde(default)]
    #[schema(example = "0.4.0")]
    pub software_version: String,
}

impl Serialize for InviteEnrollRequest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for InviteEnrollRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::deserialize(strict_object(deserializer)?).map_err(D::Error::custom)
    }
}

/// Reads a `POST /api/node/v1/enroll` body, as the route does.
///
/// # Errors
///
/// Returns the reader's error for anything but one object with exactly the
/// fields of [`InviteEnrollRequest`], each written once.
pub fn parse_invite_enroll(body: &[u8]) -> serde_json::Result<InviteEnrollRequest> {
    serde_json::from_slice(body)
}

/// `POST /api/node/v1/enroll` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct InviteEnrollAnswer {
    /// The library the node joined.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    pub library_id: String,
    /// The node id minted for it.
    #[schema(example = "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c")]
    pub node_id: String,
    /// The library's Ed25519 signature over the
    /// [`crate::EnrollAnswerContext`]: this answer and the public keys it
    /// recorded. The node checks it with the key its invite names.
    #[schema(
        example = "5vJ0Yq3cT8mXbN1kLrW6hZ2sPdG9fA4uEoV7iCyQxR0tKjMzB5wHnS8gUaDlFe3pI6OvTqX1mYcZkRbW2sJhNA"
    )]
    pub sig: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A token with a pin.
    fn token() -> InviteToken {
        InviteToken {
            link_id: "0123456789abcdef0123456789abcdef".into(),
            secret: Zeroizing::new("the-secret_1".into()),
            library_key: LibraryKey::of_seed(&[7; 32]),
            spki_pin: Some("abc_-1".into()),
        }
    }

    #[test]
    fn a_token_reads_back_with_and_without_a_pin() {
        let pinned = token();
        let text = pinned.to_text();
        assert_eq!(parse_invite_token(&text), Some(pinned.clone()));
        let link = format!(" https://owner.example/enroll#{}\n", text.as_str());
        assert_eq!(parse_invite_token(&link), Some(pinned.clone()));
        let plain = InviteToken {
            spki_pin: None,
            ..pinned
        };
        assert_eq!(parse_invite_token(&plain.to_text()), Some(plain.clone()));
        assert!(!format!("{plain:?}").contains("the-secret_1"));
    }

    #[test]
    fn a_token_without_the_library_key_or_with_more_parts_is_refused() {
        let id = "0123456789abcdef0123456789abcdef";
        let key = LibraryKey::of_seed(&[7; 32]);
        for bad in [
            String::new(),
            format!("bcn2.{id}.s.{key}"),
            format!("bcn1.{id}.s"),
            format!("bcn1.{id}.s.abc"),
            format!("bcn1.{id}..{key}"),
            format!("bcn1.{}.s.{key}", id.to_uppercase()),
            format!("bcn1.{id}.s.{key}."),
            format!("bcn1.{id}.s.{key}.pin.more"),
            format!("bcn1.{id}.{}.{key}", "s".repeat(MAX_INVITE_TOKEN_BYTES)),
        ] {
            assert_eq!(parse_invite_token(&bad), None, "{bad}");
        }
    }

    #[test]
    fn an_enroll_request_is_one_plain_object() {
        let request = InviteEnrollRequest {
            link_id: "l".into(),
            sig: "s".into(),
            sign_pk: "a".into(),
            box_pk: "b".into(),
            software_version: "1".into(),
        };
        let text = serde_json::to_vec(&request).unwrap();
        assert_eq!(parse_invite_enroll(&text).unwrap(), request);
        for bad in [
            r#"["l","s","a","b","1"]"#,
            r#"{"link_id":"l","sig":"s","sign_pk":"a","sign_pk":"c","box_pk":"b"}"#,
            r#"{"link_id":"l","sig":"s","sign_pk":"a","box_pk":"b","secret":"x"}"#,
            r#"{"link_id":"l","sign_pk":"a","box_pk":"b"}"#,
        ] {
            assert!(parse_invite_enroll(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
