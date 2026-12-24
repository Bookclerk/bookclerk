//! Shared oracle for the `biography_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the body of `PUT /api/contributors/{id}/biography`,
//! which a library's operator, an Owner or an Administrator sends to write
//! the library's own biography of an author or narrator
//! ([`parse_biography_request`]). The invariant, checked against this
//! file's own reading of the bytes as an untyped JSON value: a body is
//! accepted exactly when it is one JSON object with the key `text` written
//! once and no other, a string that holds 1 to 32,768 bytes once its CRLF
//! line ends are LF and it is trimmed, with no control characters besides
//! line breaks and tabs. An accepted body yields that text; a refused one
//! is `Invalid`, never another error.

use bookclerk_library::{parse_biography_request, LibraryError};
use serde::de::{Deserializer as _, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

/// Largest input worth checking: the longest text with room for escapes.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// Longest biography the route documents, in bytes.
const DOCUMENTED_MAX_BYTES: usize = 32_768;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The request body bytes.
///
/// # Returns
///
/// True when the parser accepted the body.
///
/// # Panics
///
/// When the parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let got = parse_biography_request(data);
    match expected(data) {
        None => {
            assert!(
                matches!(got, Err(LibraryError::Invalid(_))),
                "{:?}: {got:?}",
                String::from_utf8_lossy(data)
            );
            false
        }
        Some(text) => {
            let accepted = got.unwrap_or_else(|err| {
                panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data))
            });
            assert_eq!(accepted.as_str(), text);
            true
        }
    }
}

/// The text the documented rules read from the body, or `None` when they
/// refuse it.
fn expected(data: &[u8]) -> Option<String> {
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(data) else {
        return None;
    };
    // An untyped object keeps only the last of a repeated key, so count the
    // keys as written.
    if keys_written(data) != 1 || fields.len() != 1 {
        return None;
    }
    let Some(Value::String(text)) = fields.get("text") else {
        return None;
    };
    let mut lines = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' && chars.peek() == Some(&'\n') {
            continue;
        }
        lines.push(c);
    }
    let text = lines.trim();
    let plain = text
        .chars()
        .all(|c| matches!(c, '\n' | '\t') || !c.is_control());
    (plain && (1..=DOCUMENTED_MAX_BYTES).contains(&text.len())).then(|| text.to_string())
}

/// How many keys the top-level JSON object in `data` writes, repeats
/// included. `data` already parsed as an object.
fn keys_written(data: &[u8]) -> usize {
    /// Counts an object's keys.
    struct Keys;

    impl<'de> Visitor<'de> for Keys {
        type Value = usize;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<usize, A::Error> {
            let mut keys = 0;
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {
                keys += 1;
            }
            Ok(keys)
        }
    }

    serde_json::Deserializer::from_slice(data)
        .deserialize_map(Keys)
        .unwrap_or(0)
}
