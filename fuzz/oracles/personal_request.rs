//! Shared oracle for the `personal_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in patron sends about their store sync
//! and reviews. An input's first byte picks the part under test:
//!
//! - `r`: the rest is the `review` object of
//!   `PATCH /api/library/works/{id}/state`, read by
//!   [`parse_review_request`]. Accepted exactly when it is one JSON object
//!   with no repeated keys, a `text` string whose trimmed text is 1 to
//!   8192 bytes, and otherwise only `title` (`null` or a string whose
//!   trimmed text is at most 256 bytes) and `post_to_store` (a boolean).
//!   An accepted review keeps the trimmed text, the trimmed headline (none
//!   when blank) and the tick (off when absent).
//! - `s`: the rest is the body of
//!   `POST /api/portal/sources/{source}/connections/{account_id}/personal-sync`,
//!   read by [`parse_personal_sync_request`]. Accepted exactly when it is
//!   one JSON object whose only key is `enabled`, a boolean, written once.
//!
//! The bodies are checked against this file's own reading of the bytes,
//! key by key. A refused body is `Invalid`, never another error. Any other
//! first byte is not checked.

use bookclerk_library::{parse_personal_sync_request, parse_review_request, LibraryError};
use serde_json::{Map, Value};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 32 * 1024;

/// Most bytes the route documents for a review's text.
const DOCUMENTED_TEXT_BYTES: usize = 8192;

/// Most bytes the route documents for a review's headline.
const DOCUMENTED_TITLE_BYTES: usize = 256;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A selector byte, then the body.
///
/// # Returns
///
/// True when the parser accepted the input.
///
/// # Panics
///
/// When a parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((selector, rest)) = data.split_first() else {
        return false;
    };
    match selector {
        b'r' => check_review(rest),
        b's' => check_sync(rest),
        _ => false,
    }
}

/// Asserts `got` is the refusal a bad body gets.
fn assert_refused<T: std::fmt::Debug>(got: &Result<T, LibraryError>, data: &[u8]) {
    assert!(
        matches!(got, Err(LibraryError::Invalid(_))),
        "{:?}: {got:?}",
        String::from_utf8_lossy(data)
    );
}

/// Checks one review object.
fn check_review(data: &[u8]) -> bool {
    let got = parse_review_request(data);
    let want = object_once(data).and_then(|fields| {
        let mut text = None;
        let mut title = None;
        let mut post = false;
        for (key, value) in &fields {
            match (key.as_str(), value) {
                ("text", Value::String(t)) => text = Some(t.trim().to_owned()),
                ("title", Value::Null) => {}
                ("title", Value::String(t)) => {
                    let t = t.trim();
                    if t.len() > DOCUMENTED_TITLE_BYTES {
                        return None;
                    }
                    title = (!t.is_empty()).then(|| t.to_owned());
                }
                ("post_to_store", Value::Bool(on)) => post = *on,
                _ => return None,
            }
        }
        let text = text.filter(|t| !t.is_empty() && t.len() <= DOCUMENTED_TEXT_BYTES)?;
        Some((title, text, post))
    });
    let Some((title, text, post)) = want else {
        assert_refused(&got, data);
        return false;
    };
    let checked =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(
        checked.review.text,
        text,
        "{:?}",
        String::from_utf8_lossy(data)
    );
    assert_eq!(
        checked.review.title,
        title,
        "{:?}",
        String::from_utf8_lossy(data)
    );
    assert_eq!(
        checked.post_to_store,
        post,
        "{:?}",
        String::from_utf8_lossy(data)
    );
    true
}

/// Checks one personal-sync body.
fn check_sync(data: &[u8]) -> bool {
    let got = parse_personal_sync_request(data);
    let want = object_once(data).and_then(|fields| match fields.as_slice() {
        [(key, Value::Bool(on))] if key == "enabled" => Some(*on),
        _ => None,
    });
    let Some(on) = want else {
        assert_refused(&got, data);
        return false;
    };
    let enabled =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(enabled, on, "{:?}", String::from_utf8_lossy(data));
    true
}

/// The fields of a body that is one JSON object with no key written
/// twice; `None` for any other bytes.
fn object_once(data: &[u8]) -> Option<Vec<(String, Value)>> {
    /// Collects an object's entries in the order written.
    struct Entries;

    impl<'de> serde::de::Visitor<'de> for Entries {
        type Value = Vec<(String, Value)>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some((key, value)) = map.next_entry::<String, Value>()? {
                out.push((key, value));
            }
            Ok(out)
        }
    }

    use serde::Deserializer as _;
    let mut de = serde_json::Deserializer::from_slice(data);
    let entries = de.deserialize_map(Entries).ok()?;
    de.end().ok()?;
    let mut seen = Map::new();
    for (key, value) in &entries {
        if seen.insert(key.clone(), value.clone()).is_some() {
            return None;
        }
    }
    Some(entries)
}
