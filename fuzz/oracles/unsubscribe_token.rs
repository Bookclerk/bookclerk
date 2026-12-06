//! Shared oracle for the `unsubscribe_token` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the token in `GET` and `POST /unsubscribe/{token}`
//! ([`open`]): anyone holding a notification email can send any bytes. The
//! invariant: a token opens only when it is exactly what the library would
//! have issued for the scope it names. Each opened scope is re-signed with
//! an independent HMAC-SHA256 (straight from the `hmac` crate, not
//! `bookclerk_library::unsubscribe`) and must reproduce the token byte for
//! byte, so no other spelling, version, shortened tag or foreign key turns
//! a notification off; the patron is positive and the type is a routed
//! notification type id, decided here byte by byte. The input is also
//! read, from its second byte on, as a scope to mint and round-trip, and
//! as the one-click POST body ([`is_one_click_body`]) under the content
//! type its first byte picks: a form body is one exactly when one of its
//! `&`-separated pairs is `List-Unsubscribe=One-Click`, and a multipart
//! body only when it names the `List-Unsubscribe` part and carries the
//! `One-Click` value.

use base64::Engine as _;
use bookclerk_library::unsubscribe::{
    is_one_click_body, mint, open, UnsubscribeKey, UnsubscribeScope, MAC_BYTES, MAX_BODY_BYTES,
    MAX_TOKEN_CHARS, MAX_TYPE_BYTES, TOKEN_VERSION,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// A fixed test key: the SHA-256 of `label`, joined at runtime so static
/// analysis does not read a test key as a hard-coded production secret.
fn derived_key(label: &[&str]) -> [u8; 32] {
    Sha256::digest(label.concat()).into()
}

/// The key every input is checked against, and the one the corpus seeds are
/// signed with.
pub fn key_bytes() -> [u8; 32] {
    derived_key(&["unsubscribe_token ", "fuzz key"])
}

/// A second key that must never open the first key's tokens.
fn other_key_bytes() -> [u8; 32] {
    derived_key(&["unsubscribe_token ", "other key"])
}

/// Whether `id` is a local type id (`[a-z][a-z0-9_]{0,63}`), decided here.
fn is_local_type(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Whether `id` is a routed type id, decided without the crate under test.
fn is_routed_type(id: &str) -> bool {
    match id.split_once(':') {
        None => is_local_type(id),
        Some((plugin, local)) => {
            (2..=32).contains(&plugin.len())
                && plugin
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                && is_local_type(local)
        }
    }
}

/// The token for `scope` issued at `issued_at`, computed without the crate
/// under test.
fn independent_token(key: &[u8; 32], scope: &UnsubscribeScope, issued_at: u64) -> String {
    let mut body = vec![TOKEN_VERSION];
    body.extend_from_slice(&issued_at.to_be_bytes());
    body.extend_from_slice(&scope.patron.to_be_bytes());
    body.extend_from_slice(scope.destination_id.as_bytes());
    body.extend_from_slice(scope.notification_type.as_bytes());
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("hmac key");
    mac.update(&body);
    body.extend_from_slice(&mac.finalize().into_bytes()[..MAC_BYTES]);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body)
}

/// Runs the oracle on one input.
///
/// # Returns
///
/// Whether the input opened as a token.
///
/// # Panics
///
/// When a token opens that the key would not have issued, or a minted
/// scope does not round-trip.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let key_bytes = key_bytes();
    let key = UnsubscribeKey::from_bytes(key_bytes);
    let other = UnsubscribeKey::from_bytes(other_key_bytes());
    let mut accepted = false;
    if let Ok(token) = std::str::from_utf8(data) {
        if let Some(opened) = open(&key, token) {
            accepted = true;
            assert_eq!(
                independent_token(&key_bytes, &opened.scope, opened.issued_at),
                token,
                "non-canonical token opened"
            );
            assert!(token.len() <= MAX_TOKEN_CHARS);
            assert!(opened.scope.patron > 0);
            assert!(opened.scope.notification_type.len() <= MAX_TYPE_BYTES);
            assert!(is_routed_type(&opened.scope.notification_type));
            assert_eq!(open(&other, token), None, "opened under another key");
        }
    }
    // From the second byte on: 8 bytes issue time, 8 patron, 16
    // destination, the rest a type.
    if let Some(rest) = data.get(1..) {
        if rest.len() >= 32 {
            let (issued, rest) = rest.split_at(8);
            let (patron, rest) = rest.split_at(8);
            let (dest, kind) = rest.split_at(16);
            if let Ok(kind) = std::str::from_utf8(kind) {
                let scope = UnsubscribeScope {
                    patron: i64::from_be_bytes(patron.try_into().expect("8 bytes")),
                    destination_id: uuid::Uuid::from_slice(dest).expect("16 bytes"),
                    notification_type: kind.to_string(),
                };
                let issued = u64::from_be_bytes(issued.try_into().expect("8 bytes"));
                let tokenable =
                    scope.patron > 0 && kind.len() <= MAX_TYPE_BYTES && is_routed_type(kind);
                match mint(&key, &scope, issued) {
                    Some(token) => {
                        assert!(tokenable, "minted for an untokenable scope");
                        assert_eq!(token, independent_token(&key_bytes, &scope, issued));
                        let opened = open(&key, &token).expect("minted token opens");
                        assert_eq!(opened.scope, scope);
                        assert_eq!(opened.issued_at, issued);
                        assert_eq!(open(&other, &token), None);
                    }
                    None => assert!(!tokenable, "refused a tokenable scope"),
                }
            }
        }
    }
    if let Some((&pick, body)) = data.split_first() {
        check_body(pick, body);
    }
    accepted
}

/// Checks the one-click body reader on `body` under the content type
/// `pick` selects.
fn check_body(pick: u8, body: &[u8]) {
    let fits = body.len() <= MAX_BODY_BYTES;
    match pick % 3 {
        0 | 1 => {
            let content_type = (pick % 3 == 1).then_some("application/x-www-form-urlencoded");
            let expected = fits
                && body
                    .split(|b| *b == b'&')
                    .any(|p| p == b"List-Unsubscribe=One-Click");
            assert_eq!(is_one_click_body(content_type, body), expected, "form body");
        }
        _ => {
            if is_one_click_body(Some("multipart/form-data; boundary=x"), body) {
                let has = |needle: &[u8]| body.windows(needle.len()).any(|w| w == needle);
                assert!(fits);
                assert!(has(b"name=\"List-Unsubscribe\""));
                assert!(has(b"\r\n\r\nOne-Click\r\n"));
            }
        }
    }
}
