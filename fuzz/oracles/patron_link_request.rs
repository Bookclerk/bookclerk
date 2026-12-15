//! Shared oracle for the `patron_link_request` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in patron's browser sends a branch's
//! patron link routes; the callback body carries what a library put on
//! the browser's address. An input's first byte picks the body under
//! test:
//!
//! - `l`: the rest is the body of `POST /api/me/linked-libraries/start`
//!   or `/unlink`, read by [`parse_patron_link_library`]. Accepted exactly
//!   when it is at most [`MAX_PATRON_LINK_BODY_BYTES`], one JSON object
//!   with no key written twice and no key besides `library_id`, and that
//!   value is a string whose trimmed text is 1 to 128 ASCII letters,
//!   digits, `-`, `_`, `.` or `:`. The trimmed text is what is kept.
//! - `c`: the rest is the body of `POST /api/me/linked-libraries/callback`,
//!   read by [`parse_patron_link_callback`]. Accepted exactly when it is
//!   at most [`MAX_PATRON_LINK_BODY_BYTES`], one JSON object with no key
//!   written twice and no keys besides `code` and `state` (strings) and
//!   `error` (a string or `null`). The values are kept as sent; a missing
//!   one is empty or none.
//!
//! The bodies are checked against this file's own reading of the bytes,
//! key by key, rather than the typed bodies. Any other first byte is not
//! checked.

use bookclerk_node_proto::{
    parse_patron_link_callback, parse_patron_link_library, MAX_PATRON_LINK_BODY_BYTES,
};
use serde_json::{Map, Value};

/// Longest library id the routes document.
const DOCUMENTED_LIBRARY_ID_BYTES: usize = 128;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A selector byte, then the body.
///
/// # Returns
///
/// True when the parser accepted the body.
///
/// # Panics
///
/// When a parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let Some((selector, rest)) = data.split_first() else {
        return false;
    };
    match selector {
        b'l' => check_library(rest),
        b'c' => check_callback(rest),
        _ => false,
    }
}

/// Checks one start or unlink body.
fn check_library(data: &[u8]) -> bool {
    let got = parse_patron_link_library(data);
    let want = fits(data)
        .then(|| object_once(data))
        .flatten()
        .and_then(|fields| match fields.as_slice() {
            [(key, Value::String(id))] if key == "library_id" => {
                let id = id.trim();
                let ok = (1..=DOCUMENTED_LIBRARY_ID_BYTES).contains(&id.len())
                    && id.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')
                    });
                ok.then(|| id.to_owned())
            }
            _ => None,
        });
    assert_eq!(got, want, "{:?}", String::from_utf8_lossy(data));
    want.is_some()
}

/// Checks one callback body.
fn check_callback(data: &[u8]) -> bool {
    let got = parse_patron_link_callback(data);
    let want = fits(data)
        .then(|| object_once(data))
        .flatten()
        .and_then(|fields| {
            let (mut code, mut state, mut error) = (String::new(), String::new(), None);
            for (key, value) in fields {
                match (key.as_str(), value) {
                    ("code", Value::String(text)) => code = text,
                    ("state", Value::String(text)) => state = text,
                    ("error", Value::String(text)) => error = Some(text),
                    ("error", Value::Null) => error = None,
                    _ => return None,
                }
            }
            Some((code, state, error))
        });
    let Some((code, state, error)) = want else {
        assert!(
            got.is_none(),
            "{:?}: {got:?}",
            String::from_utf8_lossy(data)
        );
        return false;
    };
    let Some(body) = got else {
        panic!("{:?} refused", String::from_utf8_lossy(data));
    };
    assert_eq!(body.code, code, "{:?}", String::from_utf8_lossy(data));
    assert_eq!(body.state, state, "{:?}", String::from_utf8_lossy(data));
    assert_eq!(body.error, error, "{:?}", String::from_utf8_lossy(data));
    true
}

/// True when a body is within the documented size.
fn fits(data: &[u8]) -> bool {
    data.len() <= MAX_PATRON_LINK_BODY_BYTES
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
