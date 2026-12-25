//! Shared oracle for the `passkey_claim` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the user handle and credential id of a passkey sign-in
//! that named no account, from `POST /api/auth/passkeys/login/finish`
//! ([`claimed_passkey`]): anyone who can reach the library can send any
//! bytes. The invariant: a claim is read exactly when the handle is sixteen
//! bytes, `bookcler` in ASCII followed by a big-endian id from 1 to
//! `i64::MAX`, and the credential id is 1 to 1023 bytes. A claim that is
//! read names that id, its handle is the one the library gives that user,
//! and its stored spelling of the credential id decodes to the same bytes.
//!
//! An input is one byte, zero for an assertion with no handle and else the
//! handle's length, then the handle, then the credential id.

use bookclerk_library::{claimed_passkey, passkey_user_handle};

/// Largest input worth checking: a length, a handle and an id over the
/// longest allowed.
pub const MAX_INPUT_BYTES: usize = 1200;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The handle and credential id, as the module says.
///
/// # Returns
///
/// True when a claim was read.
///
/// # Panics
///
/// When the reading disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let Some((length, rest)) = data.split_first() else {
        return false;
    };
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let (handle, credential_id) = rest.split_at(usize::from(*length).min(rest.len()));
    let handle = (*length > 0).then_some(handle);

    let id = handle.filter(|h| h.len() == 16).and_then(|h| {
        let id = h[8..]
            .iter()
            .fold(0_u128, |id, byte| id * 256 + u128::from(*byte));
        (h[..8] == *b"bookcler" && id > 0 && id < 1 << 63).then_some(id)
    });
    let want = id.filter(|_| (1..=1023).contains(&credential_id.len()));

    let got = claimed_passkey(handle, credential_id);
    assert_eq!(
        got.as_ref().and_then(|c| u128::try_from(c.user_id).ok()),
        want,
        "{data:?}"
    );
    let Some(claim) = got else { return false };
    assert_eq!(
        Some(passkey_user_handle(claim.user_id).as_bytes().as_slice()),
        handle,
        "{data:?}"
    );
    assert_eq!(
        decode(&claim.credential_id).as_deref(),
        Some(credential_id),
        "{data:?}"
    );
    true
}

/// Decodes base64url without padding, written out here so the check does not
/// lean on the encoder it checks.
fn decode(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = Vec::new();
    let (mut bits, mut held) = (0_u32, 0_u32);
    for byte in text.bytes() {
        let digit = ALPHABET.iter().position(|a| *a == byte)?;
        bits = (bits << 6) | u32::try_from(digit).ok()?;
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push(u8::try_from(bits >> held).ok()?);
            bits &= (1 << held) - 1;
        }
    }
    (bits == 0).then_some(out)
}
