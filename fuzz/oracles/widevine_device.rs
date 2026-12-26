//! Shared oracle for the `widevine_device` fuzz target and the Audible
//! plugin's corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a Widevine device file (`.wvd`), as a third-party
//! provisioning service answers it. An accepted file is sealed with the
//! account's credentials and used for every later Widevine download.
//!
//! The layout is read here a second time, by plain slicing: `WVD`, a
//! version, three flag bytes, then a private key and a client id, each
//! behind a big-endian `u16` length. The invariants:
//!
//! - an accepted file is within the size cap, has that layout under version
//!   1 or 2, and its key is one DER sequence that fills its field;
//! - an accepted file cut anywhere inside the layout is refused;
//! - what follows the client id never changes the answer, below the cap;
//! - a refusal's text stays short, so it cannot quote the file.

use bookclerk_plugin_source_audible::{check_wvd, MAX_WVD_BYTES};

/// Largest input worth trying: past the cap, so the cap itself is reached.
pub const MAX_INPUT_BYTES: usize = 40 * 1024;

/// Longest refusal text expected, in bytes.
const MAX_REFUSAL_BYTES: usize = 256;

/// The `u16`-prefixed field at `at` and the offset after it.
fn field(bytes: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let len = bytes.get(at..at + 2)?;
    let start = at + 2;
    let end = start + usize::from(len[0]) * 256 + usize::from(len[1]);
    Some((bytes.get(start..end)?, end))
}

/// The private key of a well-laid-out file and where its layout ends.
fn layout(bytes: &[u8]) -> Option<(&[u8], usize)> {
    if !matches!(bytes, [b'W', b'V', b'D', 1 | 2, _, _, _, ..]) {
        return None;
    }
    let (key, after_key) = field(bytes, 7)?;
    let (_client_id, end) = field(bytes, after_key)?;
    Some((key, end))
}

/// Whether `der` is one DER `SEQUENCE` whose length covers all of it.
fn is_one_sequence(der: &[u8]) -> bool {
    let (header, len) = match der {
        [0x30, len @ 0..=0x7f, ..] => (2, usize::from(*len)),
        [0x30, 0x81, len, ..] => (3, usize::from(*len)),
        [0x30, 0x82, high, low, ..] => (4, usize::from(*high) * 256 + usize::from(*low)),
        _ => return false,
    };
    der.len() == header + len
}

/// Checks every invariant above for one input.
///
/// # Panics
///
/// Panics when the device check breaks an invariant.
pub fn check(bytes: &[u8]) {
    let verdict = check_wvd(bytes);
    let laid_out = layout(bytes);
    if let Err(err) = &verdict {
        assert!(
            err.to_string().len() <= MAX_REFUSAL_BYTES,
            "a refusal quotes the file"
        );
    }

    if let Some((_, end)) = laid_out {
        // Read again without the ignored tail, and with one more byte.
        if bytes.len() <= MAX_WVD_BYTES {
            assert_eq!(
                check_wvd(&bytes[..end]).is_ok(),
                verdict.is_ok(),
                "the bytes after the client id changed the answer"
            );
        }
        if bytes.len() < MAX_WVD_BYTES {
            let mut longer = bytes.to_vec();
            longer.push(0);
            assert_eq!(check_wvd(&longer).is_ok(), verdict.is_ok());
        }
    }

    if verdict.is_ok() {
        assert!(bytes.len() <= MAX_WVD_BYTES, "accepted past the size cap");
        let (key, end) = laid_out.expect("an accepted file has the device layout");
        assert!(is_one_sequence(key), "accepted a key that is not one value");
        for cut in [0, 3, 7, 9, 9 + key.len() / 2, 9 + key.len(), end - 1] {
            assert!(
                check_wvd(&bytes[..cut]).is_err(),
                "accepted the first {cut} of {end} bytes"
            );
        }
    }
}
