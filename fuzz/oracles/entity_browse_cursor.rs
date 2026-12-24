//! Shared oracle for the `entity_browse_cursor` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the `cursor` query parameter of the Library browse
//! lists `GET /api/library/series`, `/authors` and `/narrators`
//! ([`EntityBrowseCursor::decode`]): a token the caller sends back, so any
//! bytes.
//! The invariant, checked against this file's own base64url decoder and an
//! untyped reading of the JSON: a token is accepted exactly when it is at
//! most 2048 bytes of unpadded base64url whose bytes are one JSON object
//! with the key `id` and at most `name_key` besides, each written once,
//! each a string of at most 1024 bytes with no U+0000 (which SQL-v1
//! cannot bind).
//! An accepted token yields those strings and
//! its re-encoding decodes to the same cursor; a refused one is `Invalid`.
//!
//! The same token is also read as the `cursor` of `GET /api/library/works`
//! ordered or filtered by taste ([`TastePageCursor::decode`]) for a page
//! whose key is [`PAGE_KEY`]. It is accepted exactly when it is a browse
//! cursor whose `name_key` is a `u64` in canonical decimal, a colon and that
//! key; with any other key after the colon it belongs to another page, and
//! otherwise it is invalid.

use bookclerk_library::{EntityBrowseCursor, LibraryError, TastePageCursor, TastePageCursorError};
use serde::de::{Deserializer as _, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

/// Longest token the route accepts, in bytes.
const MAX_TOKEN_BYTES: usize = 2048;

/// Longest field the route accepts, in bytes.
const MAX_FIELD_BYTES: usize = 1024;

/// Key of the page a token is read for: a SHA-256 in hex, as the route's.
const PAGE_KEY: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The token bytes.
///
/// # Returns
///
/// True when the decoder accepted the token.
///
/// # Panics
///
/// When the decoder disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let Ok(token) = std::str::from_utf8(data) else {
        // A query string reaches the decoder as text.
        return false;
    };
    let got = EntityBrowseCursor::decode(token);
    let expected = expected(token);
    check_taste_page(token, expected.as_ref());
    match expected {
        None => {
            assert!(
                matches!(got, Err(LibraryError::Invalid(_))),
                "{token:?}: {got:?}"
            );
            false
        }
        Some((name_key, id)) => {
            let cursor = got.unwrap_or_else(|err| panic!("{token:?} refused: {err:?}"));
            assert_eq!(cursor.name_key, name_key);
            assert_eq!(cursor.id, id);
            let again = EntityBrowseCursor::decode(&cursor.encode())
                .unwrap_or_else(|err| panic!("re-encoded cursor refused: {err:?}"));
            assert_eq!(again, cursor);
            true
        }
    }
}

/// Checks how `token`, whose browse cursor fields are `fields`, is read as a
/// taste page's.
///
/// # Panics
///
/// When the decoder disagrees with the documented reading.
fn check_taste_page(token: &str, fields: Option<&(Option<String>, String)>) {
    let got = TastePageCursor::decode(token, PAGE_KEY);
    let want = match fields {
        Some((Some(name_key), id)) => taste_position(name_key).map(|(position, key)| {
            (key == PAGE_KEY)
                .then(|| (id.clone(), position))
                .ok_or(TastePageCursorError::OtherPage)
        }),
        _ => None,
    };
    let want = want.unwrap_or(Err(TastePageCursorError::Invalid));
    match (got, want) {
        (Ok(cursor), Ok((after, position))) => {
            assert_eq!((&cursor.after, cursor.position), (&after, position));
            assert_eq!(
                TastePageCursor::decode(&cursor.encode(PAGE_KEY), PAGE_KEY),
                Ok(cursor)
            );
        }
        (got, want) => assert_eq!(got.err(), want.err(), "{token:?}"),
    }
}

/// Reads `position:key`, digit by digit; `None` when it is not that.
fn taste_position(name_key: &str) -> Option<(u64, &str)> {
    let colon = name_key.bytes().position(|b| b == b':')?;
    let digits = &name_key.as_bytes()[..colon];
    if digits.is_empty() || (digits.len() > 1 && digits[0] == b'0') {
        return None;
    }
    let mut position = 0u64;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        position = position
            .checked_mul(10)?
            .checked_add(u64::from(digit - b'0'))?;
    }
    Some((position, &name_key[colon + 1..]))
}

/// The documented reading of `token`.
fn expected(token: &str) -> Option<(Option<String>, String)> {
    if token.len() > MAX_TOKEN_BYTES {
        return None;
    }
    let bytes = base64url_decode(token)?;
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(&bytes) else {
        return None;
    };
    let written = written_keys(&bytes)?;
    if written.len() != fields.len()
        || !fields.contains_key("id")
        || fields.keys().any(|k| k != "id" && k != "name_key")
    {
        return None;
    }
    let field = |key: &str| match fields.get(key) {
        Some(Value::String(s)) if s.len() <= MAX_FIELD_BYTES && !s.contains('\0') => {
            Some(s.clone())
        }
        _ => None,
    };
    let name_key = match fields.get("name_key") {
        None => None,
        Some(_) => Some(field("name_key")?),
    };
    Some((name_key, field("id")?))
}

/// Decodes unpadded base64url (RFC 4648 section 5) the strict way: no
/// padding, no other characters, and zero bits in a final partial group.
fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some(u32::from(c - b'A')),
            b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }
    let input = text.as_bytes();
    if input.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    for chunk in input.chunks(4) {
        let mut acc = 0u32;
        for &c in chunk {
            acc = (acc << 6) | value(c)?;
        }
        match chunk.len() {
            4 => out.extend_from_slice(&acc.to_be_bytes()[1..]),
            3 => {
                if acc & 0b11 != 0 {
                    return None;
                }
                out.extend_from_slice(&(acc >> 2).to_be_bytes()[2..]);
            }
            2 => {
                if acc & 0b1111 != 0 {
                    return None;
                }
                out.extend_from_slice(&(acc >> 4).to_be_bytes()[3..]);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The top-level object's keys as written (repeats kept), when `data` is
/// an object.
fn written_keys(data: &[u8]) -> Option<Vec<String>> {
    /// Collects an object's keys in the order written.
    struct Keys;

    impl<'de> Visitor<'de> for Keys {
        type Value = Vec<String>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vec<String>, A::Error> {
            let mut keys = Vec::new();
            while let Some((key, IgnoredAny)) = map.next_entry::<String, IgnoredAny>()? {
                keys.push(key);
            }
            Ok(keys)
        }
    }

    let mut de = serde_json::Deserializer::from_slice(data);
    let keys = de.deserialize_map(Keys).ok()?;
    let mut distinct = keys.clone();
    distinct.sort();
    distinct.dedup();
    (distinct.len() == keys.len()).then_some(keys)
}
