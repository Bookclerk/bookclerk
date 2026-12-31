//! Shared oracle for the `target_price_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the body of `PUT /api/wishlist/{uuid}/target-price`,
//! which a patron sends to be told once a wished book costs no more than a
//! price ([`parse_target_price_request`]). The invariant, checked against
//! this file's own reading of the bytes as an untyped JSON value: a body is
//! accepted exactly when it is one JSON object with the keys `price_cents`
//! and `currency` and no other or repeated one, `price_cents` is a whole
//! number from 0 to the largest signed 64-bit one, and `currency` is a string
//! of three letters from A to Z. A refused body is `Invalid`, never another
//! error.

use bookclerk_library::{parse_target_price_request, LibraryError, TargetPrice};
use serde::de::{Deserializer as _, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

/// Largest input worth checking; a real body is under 50 bytes.
pub const MAX_INPUT_BYTES: usize = 1024;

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
    let got = parse_target_price_request(data);
    match expected(data) {
        None => {
            assert!(
                matches!(got, Err(LibraryError::Invalid(_))),
                "{:?}: {got:?}",
                String::from_utf8_lossy(data)
            );
            false
        }
        Some(want) => {
            let request = got.unwrap_or_else(|err| {
                panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data))
            });
            assert_eq!(request, want, "{:?}", String::from_utf8_lossy(data));
            true
        }
    }
}

/// Reads the body as an untyped JSON value and applies the documented
/// rules to it; `None` when it must be refused.
fn expected(data: &[u8]) -> Option<TargetPrice> {
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(data) else {
        return None;
    };
    if fields.len() != 2 || has_repeated_top_level_key(data) {
        return None;
    }
    let price_cents = fields.get("price_cents")?.as_u64()?;
    let currency = fields.get("currency")?.as_str()?;
    if currency.chars().count() != 3 || !currency.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    Some(TargetPrice {
        price_cents: i64::try_from(price_cents).ok()?,
        currency: currency.to_owned(),
    })
}

/// True when the top-level JSON object in `data` writes a key twice.
/// `data` already parsed as an object.
fn has_repeated_top_level_key(data: &[u8]) -> bool {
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
    let Ok(mut keys) = de.deserialize_map(Keys) else {
        return false;
    };
    let written = keys.len();
    keys.sort();
    keys.dedup();
    keys.len() != written
}
