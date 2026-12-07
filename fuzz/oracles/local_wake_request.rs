//! Shared oracle for the `local_wake_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the body of the daemon's local wake route,
//! `POST /api/local/wake` ([`parse_wake_request`]). The route parses it
//! only for a direct loopback caller with the operator token, or for any
//! direct loopback caller while operator authentication is off, so any
//! bytes.
//!
//! The invariant, checked against an untyped reading of the JSON: a body
//! is accepted exactly when it is at most 1024 bytes of one JSON object
//! whose only key, written once, is `topics`, an array of strings each
//! naming a topic (`jobs`, `events`, `deliveries`, `control`, `links`).
//! An accepted body yields exactly the named topics.

use bookclerk_library::commit_signal::{parse_wake_request, CommitTopic};
use bookclerk_library::LibraryError;
use serde::de::{Deserializer as _, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

/// Longest body the route reads, in bytes.
const MAX_BODY_BYTES: usize = 1024;

/// The topic names, as this oracle states them (independent of the
/// parser's own name table).
const NAMES: [(&str, CommitTopic); 5] = [
    ("jobs", CommitTopic::Jobs),
    ("events", CommitTopic::Events),
    ("deliveries", CommitTopic::Deliveries),
    ("control", CommitTopic::Control),
    ("links", CommitTopic::Links),
];

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The request body.
///
/// # Returns
///
/// True when the parser accepted the body.
///
/// # Panics
///
/// When the parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    let got = parse_wake_request(data);
    match expected(data) {
        None => {
            assert!(
                matches!(got, Err(LibraryError::Invalid(_))),
                "{:?}: {got:?}",
                String::from_utf8_lossy(data)
            );
            false
        }
        Some(topics) => {
            let set = got.unwrap_or_else(|err| {
                panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data))
            });
            for (_, topic) in NAMES {
                assert_eq!(
                    set.contains(topic),
                    topics.contains(&topic),
                    "{:?}: {topic:?}",
                    String::from_utf8_lossy(data)
                );
            }
            true
        }
    }
}

/// The documented reading of `data`: the named topics, or `None` for a
/// refused body.
fn expected(data: &[u8]) -> Option<Vec<CommitTopic>> {
    if data.len() > MAX_BODY_BYTES {
        return None;
    }
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(data) else {
        return None;
    };
    if written_keys(data)? != 1 || fields.len() != 1 {
        return None;
    }
    let Value::Array(items) = fields.get("topics")? else {
        return None;
    };
    items
        .iter()
        .map(|item| {
            let name = item.as_str()?;
            NAMES
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, topic)| *topic)
        })
        .collect()
}

/// How many keys the top-level object writes, counting repeats (an
/// untyped `Value` keeps only the last of a repeated key).
fn written_keys(data: &[u8]) -> Option<usize> {
    /// Counts the keys of one map.
    struct Count;
    impl<'de> Visitor<'de> for Count {
        type Value = usize;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<usize, A::Error> {
            let mut n = 0;
            while map.next_key::<IgnoredAny>()?.is_some() {
                map.next_value::<IgnoredAny>()?;
                n += 1;
            }
            Ok(n)
        }
    }
    let mut de = serde_json::Deserializer::from_slice(data);
    de.deserialize_map(Count).ok()
}
