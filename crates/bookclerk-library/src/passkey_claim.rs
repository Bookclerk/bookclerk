//! Which account and passkey a sign-in with no username claims.
//!
//! A passkey sign-in that names no account lets the browser offer the
//! passkeys it holds for the library. The one chosen answers with the user
//! handle it was registered under ([`passkey_user_handle`]) and its
//! credential id. Both are the caller's word: [`claimed_passkey`] only reads
//! them, and the caller must still find the passkey stored for that account
//! and verify its signature.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use uuid::Uuid;

/// The high half of every user handle: `bookcler` in ASCII.
const HANDLE_PREFIX: u64 = u64::from_be_bytes(*b"bookcler");

/// Longest credential id WebAuthn allows, in bytes.
pub const MAX_CREDENTIAL_ID_BYTES: usize = 1023;

/// The stable WebAuthn user handle of a user: `bookcler` in ASCII, then the
/// user id as eight big-endian bytes.
///
/// Passkeys keep the handle they were registered with, so this never
/// changes.
///
/// # Arguments
///
/// * `user_id` - `users.id`.
#[must_use]
pub fn passkey_user_handle(user_id: i64) -> Uuid {
    Uuid::from_u64_pair(HANDLE_PREFIX, u64::from_be_bytes(user_id.to_be_bytes()))
}

/// The account and passkey an assertion claims to be, unverified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedPasskey {
    /// `users.id` read from the user handle; always positive.
    pub user_id: i64,
    /// The credential id as it is stored: base64url without padding.
    pub credential_id: String,
}

/// Reads the account and passkey an assertion claims.
///
/// # Arguments
///
/// * `user_handle` - The assertion's `response.userHandle`, when it sent one.
/// * `credential_id` - The assertion's raw credential id.
///
/// # Returns
///
/// `None` when the handle is missing or not one this library gives out, or
/// the credential id is empty or over [`MAX_CREDENTIAL_ID_BYTES`].
#[must_use]
pub fn claimed_passkey(user_handle: Option<&[u8]>, credential_id: &[u8]) -> Option<ClaimedPasskey> {
    let (prefix, id) = Uuid::from_slice(user_handle?).ok()?.as_u64_pair();
    if prefix != HANDLE_PREFIX {
        return None;
    }
    let user_id = i64::try_from(id).ok().filter(|id| *id > 0)?;
    if credential_id.is_empty() || credential_id.len() > MAX_CREDENTIAL_ID_BYTES {
        return None;
    }
    Some(ClaimedPasskey {
        user_id,
        credential_id: URL_SAFE_NO_PAD.encode(credential_id),
    })
}
