//! Shared oracle for the `follow_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in patron sends the follow routes. An
//! input's first byte picks the part under test:
//!
//! - `f`: the rest is the body of `PUT /api/follows/{kind}/{id}`, read by
//!   [`parse_follow_request`]. Accepted exactly when it is one JSON object
//!   with no repeated keys and no keys besides `notify` (`null` or a
//!   boolean) and `wish_track` (`null` or a string whose
//!   trimmed text is blank, or 1 to 64 bytes of ASCII letters, digits,
//!   `:`, `-`, `_` and `*`). An accepted body notifies unless `notify` is
//!   false and keeps the trimmed track, none when blank.
//! - `s`: the rest is the body of `POST /api/series/{id}/wish`, read by
//!   [`parse_series_wish_request`]. Accepted exactly when it is empty,
//!   `null` between JSON whitespace, or one JSON object whose only key is `track`, written once, with the
//!   same rule as `wish_track`.
//! - `i`: the rest is the `{id}` path part, read by
//!   [`FollowEntityId::parse`]. Accepted exactly when it is 1 to 128 ASCII
//!   letters, digits, hyphens or underscores; the id is kept unchanged.
//!
//! The bodies are checked against this file's own reading of the bytes,
//! key by key, rather than the typed bodies. A refused body is `Invalid`,
//! never another error. Any other first byte, and an id that is not UTF-8
//! (a path part always is), is not checked.

use bookclerk_library::{
    parse_follow_request, parse_series_wish_request, FollowEntityId, LibraryError,
};
use serde_json::{Map, Value};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// Most bytes the routes document for a track key.
const DOCUMENTED_TRACK_BYTES: usize = 64;

/// Most bytes the routes document for an id.
const DOCUMENTED_ID_BYTES: usize = 128;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A selector byte, then the body or path part.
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
        b'f' => check_follow(rest),
        b's' => check_series_wish(rest),
        b'i' => check_id(rest),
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

/// The track a `wish_track` or `track` value names by the documented
/// rule: `Some(None)` for none, `None` when it must be refused.
fn expected_track(value: &Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        Value::String(text) => {
            let key = text.trim();
            if key.is_empty() {
                return Some(None);
            }
            let fits = key.len() <= DOCUMENTED_TRACK_BYTES
                && key.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || b == b':' || b == b'-' || b == b'_' || b == b'*'
                });
            fits.then(|| Some(key.to_string()))
        }
        _ => None,
    }
}

/// Checks one follow body.
fn check_follow(data: &[u8]) -> bool {
    let got = parse_follow_request(data);
    let want = object_once(data).and_then(|fields| {
        let mut notify = true;
        let mut track = None;
        for (key, value) in &fields {
            match (key.as_str(), value) {
                ("notify", Value::Bool(on)) => notify = *on,
                ("notify", Value::Null) => {}
                ("wish_track", value) => track = expected_track(value)?,
                _ => return None,
            }
        }
        Some((notify, track))
    });
    let Some((notify, track)) = want else {
        assert_refused(&got, data);
        return false;
    };
    let body =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(body.notify, notify, "{:?}", String::from_utf8_lossy(data));
    assert_eq!(
        body.wish_track,
        track,
        "{:?}",
        String::from_utf8_lossy(data)
    );
    true
}

/// Checks one series wish body.
fn check_series_wish(data: &[u8]) -> bool {
    let got = parse_series_wish_request(data);
    let null = data.trim_ascii_start().strip_prefix(b"null");
    // Form feed is ASCII whitespace but not JSON's.
    let null = null.is_some_and(|rest| rest.iter().all(|b| b" \t\r\n".contains(b)))
        && !data.contains(&b'\x0c');
    let want = if data.is_empty() || null {
        Some(None)
    } else {
        object_once(data).and_then(|fields| {
            let mut track = None;
            for (key, value) in &fields {
                match key.as_str() {
                    "track" => track = expected_track(value)?,
                    _ => return None,
                }
            }
            Some(track)
        })
    };
    let Some(track) = want else {
        assert_refused(&got, data);
        return false;
    };
    let body =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(body.track, track, "{:?}", String::from_utf8_lossy(data));
    true
}

/// Checks one id.
fn check_id(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let want = (1..=DOCUMENTED_ID_BYTES).contains(&data.len())
        && data
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_');
    let got = FollowEntityId::parse(text);
    assert_eq!(got.is_some(), want, "{text:?}");
    if let Some(id) = &got {
        assert_eq!(id.as_str(), text);
    }
    want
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
