//! Shared oracle for the `take_title_request` fuzz target and the
//! `bookclerk-control-plane` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the body of `POST /api/store-books/take`, which any
//! signed-in user sends to add a free title of an open store
//! ([`parse_take_title`]). The invariant, checked against this file's own
//! reading of the bytes as a list of untyped JSON members rather than the
//! typed body: a body is accepted exactly when it is one JSON object whose
//! members are `store` and `product_id`, each once and a string, where
//! `store` is 1 to 64 lowercase ASCII letters, digits, `.`, `_` and `-`,
//! and `product_id` is 1 to 256 bytes with no control character and no
//! white space at either end. An accepted body yields those two strings
//! unchanged; a refused one is `Invalid`, never another error.

use bookclerk_control_plane::parse_take_title;
use bookclerk_library::LibraryError;
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::Value;

/// Largest input worth checking; a real body is under 400 bytes.
pub const MAX_INPUT_BYTES: usize = 2048;

/// Longest store id the route documents.
const DOCUMENTED_STORE_MAX: usize = 64;

/// Longest product id the route documents, in bytes.
const DOCUMENTED_PRODUCT_MAX: usize = 256;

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
    let got = parse_take_title(data);
    let shown = String::from_utf8_lossy(data);
    if let Some((store, product_id)) = expected(data) {
        let ask = got.unwrap_or_else(|err| panic!("{shown:?} refused: {err:?}"));
        assert_eq!(ask.store, store);
        assert_eq!(ask.product_id, product_id);
        true
    } else {
        assert!(
            matches!(got, Err(LibraryError::Invalid(_))),
            "{shown:?}: {got:?}"
        );
        false
    }
}

/// The store and product id the documented rules read from the body, or
/// `None` when they refuse it.
fn expected(data: &[u8]) -> Option<(String, String)> {
    let mut members = members(data)?;
    // Sorted, so the two may be written in either order.
    members.sort_by(|a, b| a.0.cmp(&b.0));
    let [(first, Value::String(product_id)), (second, Value::String(store))] = members.as_slice()
    else {
        return None;
    };
    let named = first == "product_id" && second == "store";
    (named && store_ok(store) && product_ok(product_id))
        .then(|| (store.clone(), product_id.clone()))
}

/// True for a documented store id, checked byte by byte.
fn store_ok(store: &str) -> bool {
    (1..=DOCUMENTED_STORE_MAX).contains(&store.len())
        && store.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// True for a documented product id.
fn product_ok(product_id: &str) -> bool {
    let ends = [product_id.chars().next(), product_id.chars().next_back()];
    (1..=DOCUMENTED_PRODUCT_MAX).contains(&product_id.len())
        && !product_id.chars().any(char::is_control)
        && !ends.into_iter().flatten().any(char::is_whitespace)
}

/// The members of the JSON object in `data` in the order written, repeats
/// kept; `None` for anything but one object.
fn members(data: &[u8]) -> Option<Vec<(String, Value)>> {
    /// Collects an object's members.
    struct Members;

    impl<'de> Visitor<'de> for Members {
        type Value = Vec<(String, Value)>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut members = Vec::new();
            while let Some(member) = map.next_entry()? {
                members.push(member);
            }
            Ok(members)
        }
    }

    let mut de = serde_json::Deserializer::from_slice(data);
    let members = de.deserialize_map(Members).ok()?;
    de.end().ok()?;
    Some(members)
}
