//! One-click unsubscribe tokens: the link a patron notification carries so
//! its recipient can stop that notification type at that address without
//! signing in (RFC 8058).
//!
//! A token names one patron, one personal destination and one notification
//! type, plus the version of the format and when it was issued, and carries
//! a truncated HMAC-SHA256 over all of that under a key derived from the
//! library's master key. It grants nothing but turning that one type off
//! for that one address, so the routes that take it need no session.
//! Shared branches hold the same master key, so a token any of them issued
//! opens on all of them.
//!
//! The token is one unpadded base64url string of
//! `version (1) || issued_at (u64 BE, Unix seconds) || patron (i64 BE) ||
//! destination (16 UUID bytes) || notification type (the rest) ||
//! tag (MAC_BYTES)`. Decoding rejects non-canonical spellings, so a token
//! has exactly one. [`open`] is the parser for tokens arriving in request
//! paths; it is a function over a string so the `unsubscribe_token` fuzz
//! target drives exactly what the daemon runs.

use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::master_key::MasterKey;

/// The token format this build issues and opens.
pub const TOKEN_VERSION: u8 = 1;

/// Bytes of the HMAC-SHA256 tag a token carries (128 bits).
pub const MAC_BYTES: usize = 16;

/// Longest notification type a token names, in bytes: a plugin id of up to
/// 32 bytes, a colon and a local type id of up to 64.
pub const MAX_TYPE_BYTES: usize = 97;

/// Bytes before the notification type: version, issue time, patron and
/// destination.
const FIXED_BYTES: usize = 1 + 8 + 8 + 16;

/// Longest token [`open`] reads, in characters.
pub const MAX_TOKEN_CHARS: usize = (FIXED_BYTES + MAX_TYPE_BYTES + MAC_BYTES).div_ceil(3) * 4;

/// Domain-separation label for deriving the token key from the master key.
const KEY_DOMAIN: &[u8] = b"bookclerk-unsubscribe-key-v1";

/// HMAC-SHA256, the token MAC.
type TokenMac = Hmac<Sha256>;

/// Base64url without padding; decoding rejects non-canonical trailing bits,
/// so a token has one spelling.
const ENGINE: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The secret that signs unsubscribe tokens, derived from the master key;
/// never printed.
#[derive(Clone)]
pub struct UnsubscribeKey([u8; 32]);

impl UnsubscribeKey {
    /// The library's token key: `HMAC-SHA256(DEK, "bookclerk-unsubscribe-key-v1")`.
    ///
    /// # Arguments
    ///
    /// * `dek` - The process data-encryption key
    ///   ([`crate::master_key::require_master_key`]).
    #[must_use]
    pub fn from_master(dek: &MasterKey) -> Self {
        let mut mac = keyed(dek.as_bytes());
        mac.update(KEY_DOMAIN);
        Self(mac.finalize().into_bytes().into())
    }

    /// A key from its 32 bytes (tests and the fuzz oracle).
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// A fresh MAC under this key.
    fn mac(&self) -> TokenMac {
        keyed(&self.0)
    }
}

impl std::fmt::Debug for UnsubscribeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnsubscribeKey(..)")
    }
}

/// A MAC under `key`.
fn keyed(key: &[u8]) -> TokenMac {
    #[allow(clippy::expect_used)] // HMAC accepts a key of any length.
    TokenMac::new_from_slice(key).expect("hmac key")
}

/// What one token turns off: one notification type at one patron's
/// personal address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsubscribeScope {
    /// The patron (`users.id`), always positive.
    pub patron: i64,
    /// The personal destination (`notify_destinations.id`, a UUID).
    pub destination_id: uuid::Uuid,
    /// The routed notification type id (`book_ready`,
    /// `<plugin>:<type>`), at most [`MAX_TYPE_BYTES`].
    pub notification_type: String,
}

/// An opened token: its scope and when it was issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedToken {
    /// What the token turns off.
    pub scope: UnsubscribeScope,
    /// When it was issued, in Unix seconds.
    pub issued_at: u64,
}

/// Whether `scope` may get a token: a positive patron and a well-formed
/// routed notification type of at most [`MAX_TYPE_BYTES`].
#[must_use]
pub fn is_tokenable(scope: &UnsubscribeScope) -> bool {
    scope.patron > 0
        && scope.notification_type.len() <= MAX_TYPE_BYTES
        && bookclerk_plugin_abi::notifications::is_qualified_notification_type(
            &scope.notification_type,
        )
}

/// The token for `scope`, issued at `issued_at` (Unix seconds).
///
/// # Returns
///
/// `None` when the scope is not [tokenable](is_tokenable).
#[must_use]
pub fn mint(key: &UnsubscribeKey, scope: &UnsubscribeScope, issued_at: u64) -> Option<String> {
    if !is_tokenable(scope) {
        return None;
    }
    let mut bytes = Vec::with_capacity(FIXED_BYTES + scope.notification_type.len() + MAC_BYTES);
    bytes.push(TOKEN_VERSION);
    bytes.extend_from_slice(&issued_at.to_be_bytes());
    bytes.extend_from_slice(&scope.patron.to_be_bytes());
    bytes.extend_from_slice(scope.destination_id.as_bytes());
    bytes.extend_from_slice(scope.notification_type.as_bytes());
    let mut mac = key.mac();
    mac.update(&bytes);
    let tag = mac.finalize().into_bytes();
    bytes.extend_from_slice(&tag[..MAC_BYTES]);
    Some(ENGINE.encode(bytes))
}

/// What a token names, when `key` issued it.
///
/// # Returns
///
/// `None` for a malformed or over-long token, another format version, a
/// wrong or shortened tag, or a scope that is not
/// [tokenable](is_tokenable).
#[must_use]
pub fn open(key: &UnsubscribeKey, token: &str) -> Option<OpenedToken> {
    if token.len() > MAX_TOKEN_CHARS {
        return None;
    }
    let bytes = ENGINE.decode(token).ok()?;
    let body_len = bytes.len().checked_sub(MAC_BYTES)?;
    if body_len <= FIXED_BYTES {
        return None;
    }
    let (body, tag) = bytes.split_at(body_len);
    let mut expected = key.mac();
    expected.update(body);
    // Constant-time comparison of the leftmost MAC_BYTES bytes.
    expected.verify_truncated_left(tag).ok()?;
    let (&version, rest) = body.split_first()?;
    if version != TOKEN_VERSION {
        return None;
    }
    let (issued, rest) = rest.split_first_chunk::<8>()?;
    let (patron, rest) = rest.split_first_chunk::<8>()?;
    let (destination, notification_type) = rest.split_first_chunk::<16>()?;
    let scope = UnsubscribeScope {
        patron: i64::from_be_bytes(*patron),
        destination_id: uuid::Uuid::from_bytes(*destination),
        notification_type: String::from_utf8(notification_type.to_vec()).ok()?,
    };
    is_tokenable(&scope).then_some(OpenedToken {
        scope,
        issued_at: u64::from_be_bytes(*issued),
    })
}

/// Longest one-click POST body the route reads, in bytes.
pub const MAX_BODY_BYTES: usize = 1024;

/// The form pair RFC 8058 requires in a one-click POST.
const ONE_CLICK_PAIR: &[u8] = b"List-Unsubscribe=One-Click";

/// Whether a POST body is the RFC 8058 one-click request: the pair
/// `List-Unsubscribe=One-Click` in an `application/x-www-form-urlencoded`
/// body (also read when no type is sent), or a `multipart/form-data` part
/// named `List-Unsubscribe` whose value is `One-Click`.
///
/// # Arguments
///
/// * `content_type` - The request's `Content-Type`, if any.
/// * `body` - The body, at most [`MAX_BODY_BYTES`].
#[must_use]
pub fn is_one_click_body(content_type: Option<&str>, body: &[u8]) -> bool {
    if body.len() > MAX_BODY_BYTES {
        return false;
    }
    let media = content_type
        .map(|t| t.split_once(';').map_or(t, |(media, _params)| media))
        .map(|t| t.trim().to_ascii_lowercase());
    match media.as_deref() {
        None | Some("application/x-www-form-urlencoded") => body
            .split(|b| *b == b'&')
            .any(|pair| pair == ONE_CLICK_PAIR),
        Some("multipart/form-data") => multipart_has_one_click(body),
        Some(_) => false,
    }
}

/// Whether a multipart body has a part named `List-Unsubscribe` whose
/// value is exactly `One-Click`.
fn multipart_has_one_click(body: &[u8]) -> bool {
    const NAME: &[u8] = b"name=\"List-Unsubscribe\"";
    const VALUE: &[u8] = b"\r\n\r\nOne-Click\r\n";
    let mut rest = body;
    while let Some(at) = find(rest, NAME) {
        rest = &rest[at + NAME.len()..];
        // The part's headers end at the first blank line; the value follows.
        let headers_end = find(rest, b"\r\n\r\n");
        if let Some(end) = headers_end {
            if rest[end..].starts_with(VALUE) {
                return true;
            }
        }
    }
    false
}

/// The first index of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
#[path = "unsubscribe_tests.rs"]
mod tests;
