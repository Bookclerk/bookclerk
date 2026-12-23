//! Shared oracle for the `patron_sharing_request` fuzz target and the
//! `bookclerk-control-plane` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a patron or an Administrator sends to say what
//! patrons may see of each other: the body of `PATCH /api/sharing/library`
//! and `PATCH /api/sharing/me` ([`parse_patron_sharing_patch`]).
//!
//! The invariant, checked against this file's own reading of the bytes as
//! a list of the object's entries in the order written rather than the
//! typed body: the body is one JSON object with at most the keys `places`
//! and `reviews`, each once, with a boolean (the new value) or `null` (no
//! change).
//! An accepted body yields exactly that; a refused one is `Invalid`, never
//! another error.

use bookclerk_control_plane::parse_patron_sharing_patch;
use bookclerk_library::LibraryError;
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::Value;

/// Largest input worth checking: the two entries with room for whitespace.
pub const MAX_INPUT_BYTES: usize = 1024;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The body.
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
    let got = parse_patron_sharing_patch(data).map(|body| (body.places, body.reviews));
    match expected(data) {
        None => {
            assert!(
                matches!(got, Err(LibraryError::Invalid(_))),
                "{:?}: {got:?}",
                String::from_utf8_lossy(data)
            );
            false
        }
        Some(change) => {
            let got = got.unwrap_or_else(|err| {
                panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data))
            });
            assert_eq!(got, change, "{:?}", String::from_utf8_lossy(data));
            true
        }
    }
}

/// The change a body asks for, as the places and reviews it sets, or `None`
/// when it is refused.
fn expected(data: &[u8]) -> Option<(Option<bool>, Option<bool>)> {
    let (mut places, mut reviews) = (None, None);
    for (key, value) in entries(data)? {
        let slot = match key.as_str() {
            "places" => &mut places,
            "reviews" => &mut reviews,
            _ => return None,
        };
        if slot.is_some() {
            return None;
        }
        *slot = Some(match value {
            Value::Bool(shown) => Some(shown),
            Value::Null => None,
            _ => return None,
        });
    }
    Some((places.flatten(), reviews.flatten()))
}

/// The entries of `data` when it is one JSON object and nothing else, in
/// the order written, a repeated key kept as often as it is written.
fn entries(data: &[u8]) -> Option<Vec<(String, Value)>> {
    /// Collects an object's entries.
    struct Entries;

    impl<'de> Visitor<'de> for Entries {
        type Value = Vec<(String, Value)>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut entries = Vec::new();
            while let Some(entry) = map.next_entry()? {
                entries.push(entry);
            }
            Ok(entries)
        }
    }

    let mut de = serde_json::Deserializer::from_slice(data);
    let entries = de.deserialize_any(Entries).ok()?;
    de.end().ok()?;
    Some(entries)
}
