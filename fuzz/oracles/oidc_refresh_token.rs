//! Shared oracle for the `oidc_refresh_token` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the refresh token an app presents to `POST /oidc/token`
//! and `POST /oidc/revoke` ([`OidcRefreshToken::parse`]): anyone who can
//! reach the library can send any text. The invariant: a token is read
//! exactly when it is 65 bytes, a dot at offset 32 and lowercase hex
//! everywhere else. A token that is read is kept byte for byte, its hashes
//! are those of its first 32 bytes and of the whole, and its successor is
//! another token of the same grant that reads back.
//!
//! An input is the token's bytes; one that is not UTF-8 never reaches the
//! parser, because the form decoder refuses it.

use bookclerk_library::{hash_token, OidcRefreshToken};

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The token, as sent.
///
/// # Returns
///
/// True when a token was read.
///
/// # Panics
///
/// When the reading disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let Ok(raw) = std::str::from_utf8(data) else {
        return false;
    };
    let want = data.len() == 65
        && data.iter().enumerate().all(|(at, byte)| {
            if at == 32 {
                *byte == b'.'
            } else {
                b"0123456789abcdef".contains(byte)
            }
        });
    let got = OidcRefreshToken::parse(raw);
    assert_eq!(got.is_some(), want, "{raw:?}");
    let Some(token) = got else { return false };
    assert_eq!(token.expose(), raw);
    assert_eq!(token.grant_hash(), hash_token(&raw[..32]), "{raw:?}");
    assert_eq!(token.token_hash(), hash_token(raw), "{raw:?}");

    let next = token.successor();
    assert_eq!(next.grant_hash(), token.grant_hash(), "{raw:?}");
    assert_ne!(next.token_hash(), token.token_hash(), "{raw:?}");
    let read = OidcRefreshToken::parse(next.expose()).map(|t| t.token_hash());
    assert_eq!(read, Some(next.token_hash()), "{raw:?}");
    true
}
