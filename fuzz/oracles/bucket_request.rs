//! Shared oracle for the `bucket_request` fuzz target and the
//! `bookclerk-workerd` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A bucket request is what a plugin sends on a `[[buckets]]` binding, and
//! the operator prefix the host joins its keys to. Byte 0 modulo 4 picks
//! what the rest is:
//!
//! 0. a `POST /bucket/<op>` body, byte 1 modulo 3 picking `head`, `list`
//!    or `delete`;
//! 1. a key or list prefix as text, sent in a well-formed body;
//! 2. the query of `GET /bucket/get` (byte 1 odd) or `PUT /bucket/put`;
//! 3. an operator prefix and a key the backend listed, split at the first
//!    NUL byte.
//!
//! The invariants:
//!
//! - parsing never panics;
//! - a key is accepted exactly when the independent scan below finds 1 to
//!   1024 bytes of segments joined by `/`, none empty, `.` or `..`, none
//!   holding a backslash or a control character, and none ending in
//!   `.bookclerk-meta.json` in any ASCII case, with or without dots and
//!   spaces after it; a list prefix and an operator prefix by the matching
//!   rules, without the reserved ending;
//! - every accepted key, joined to an accepted operator prefix, starts with
//!   that prefix, has no dot segment, and strips back to the key, so no key
//!   a guest sends can name an object outside its prefix;
//! - a listed key strips to a guest key exactly when it lies under the
//!   prefix and the rest is a valid key, and that key joins back to it.

use bookclerk_plugin_abi::bucket::{list_prefix, BucketKey, BucketPrefix};
use bookclerk_workerd::granted_bucket::{parse_bucket_call, parse_bucket_query, BucketCall};

/// Largest input worth parsing: the route caps a body at 16 KiB.
pub const MAX_INPUT_BYTES: usize = 32 * 1024;

/// Key cap in bytes (R2's).
const KEY: usize = 1024;
/// Operator prefix cap in bytes, trailing `/` included.
const PREFIX: usize = 512;

/// A fixed operator prefix the guest keys are joined to.
const OPERATOR: &str = "observability/logs/";

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    match selector % 4 {
        0 => {
            let Some((&op, body)) = rest.split_first() else {
                return;
            };
            let op = ["head", "list", "delete"][usize::from(op % 3)];
            match parse_bucket_call(op, body) {
                Ok(BucketCall::Head(key) | BucketCall::Delete(key)) => {
                    assert!(valid_key(key.as_str()), "accepted key {key:?}");
                    joined_stays_inside(&key);
                }
                Ok(BucketCall::List(options)) => {
                    assert!(
                        valid_list_prefix(&options.prefix),
                        "accepted prefix {options:?}"
                    );
                    assert!(options
                        .cursor
                        .as_ref()
                        .is_none_or(|c| !c.is_empty() && c.len() <= 4096));
                    assert!(options.limit <= bookclerk_plugin_abi::MAX_LIST_PAGE);
                }
                Err(err) => {
                    assert_eq!(
                        err.code,
                        bookclerk_plugin_abi::PluginErrorCode::InvalidParams
                    );
                }
            }
        }
        1 => {
            let Ok(text) = std::str::from_utf8(rest) else {
                return;
            };
            let body = serde_json::json!({ "key": text }).to_string();
            let head = parse_bucket_call("head", body.as_bytes());
            assert_eq!(head.is_ok(), valid_key(text), "key {text:?}");
            assert_eq!(
                BucketKey::parse(text).is_ok(),
                valid_key(text),
                "key {text:?}"
            );
            if let Ok(BucketCall::Head(key)) = head {
                assert_eq!(key.as_str(), text);
                joined_stays_inside(&key);
            }
            let body = serde_json::json!({ "prefix": text }).to_string();
            let listed = parse_bucket_call("list", body.as_bytes());
            assert_eq!(
                listed.is_ok(),
                valid_list_prefix(text),
                "list prefix {text:?}"
            );
            if let Ok(prefix) = list_prefix(text) {
                let operator = BucketPrefix::parse(OPERATOR)
                    .unwrap_or_else(|err| panic!("fixed prefix parses: {err}"));
                let scoped = operator.scope_list(&prefix);
                assert!(scoped.starts_with(OPERATOR));
                assert!(!has_dot_segment(&scoped[OPERATOR.len()..]), "{scoped:?}");
            }
        }
        2 => {
            let Some((&ranged, query)) = rest.split_first() else {
                return;
            };
            let Ok(query) = std::str::from_utf8(query) else {
                return;
            };
            let ranged = ranged % 2 == 1;
            if let Ok((key, range)) = parse_bucket_query(query, ranged) {
                assert!(valid_key(key.as_str()), "accepted key {key:?}");
                joined_stays_inside(&key);
                if let Some(range) = range {
                    assert!(ranged, "a put took a range: {query:?}");
                    assert_ne!(range.length, Some(0), "{query:?}");
                }
            }
        }
        _ => {
            let (prefix, stored) = match rest.iter().position(|b| *b == 0) {
                Some(at) => (&rest[..at], &rest[at + 1..]),
                None => (rest, &[][..]),
            };
            let (Ok(prefix), Ok(stored)) =
                (std::str::from_utf8(prefix), std::str::from_utf8(stored))
            else {
                return;
            };
            let parsed = BucketPrefix::parse(prefix);
            assert_eq!(
                parsed.is_ok(),
                valid_operator_prefix(prefix),
                "prefix {prefix:?}"
            );
            let Ok(operator) = parsed else {
                return;
            };
            assert!(operator.as_str().ends_with('/') && !operator.as_str().ends_with("//"));
            let expected = stored
                .strip_prefix(operator.as_str())
                .filter(|rest| valid_key(rest));
            let stripped = operator.strip(stored);
            assert_eq!(stripped.as_deref(), expected, "{operator} {stored:?}");
            if let Some(key) = stripped {
                let key = BucketKey::parse(&key)
                    .unwrap_or_else(|err| panic!("a stripped key parses: {err}"));
                assert_eq!(operator.scope(&key), stored);
            }
        }
    }
}

/// Joins `key` to the fixed operator prefix and checks it cannot leave it.
fn joined_stays_inside(key: &BucketKey) {
    let operator =
        BucketPrefix::parse(OPERATOR).unwrap_or_else(|err| panic!("fixed prefix parses: {err}"));
    let joined = operator.scope(key);
    assert!(joined.starts_with(OPERATOR), "{joined:?}");
    assert!(!has_dot_segment(&joined), "{joined:?}");
    assert_eq!(operator.strip(&joined).as_deref(), Some(key.as_str()));
}

/// Whether any `/`-separated piece of `text` is `.` or `..`.
fn has_dot_segment(text: &str) -> bool {
    text.split('/').any(|piece| piece == "." || piece == "..")
}

/// One segment scan: the byte length of a segment run, refusing the
/// characters no segment may hold.
fn bad_char(c: char) -> bool {
    c == '\\' || c.is_control()
}

/// The key rules: whole segments, none of them a name the destination
/// keeps for itself.
fn valid_key(text: &str) -> bool {
    let folded = text.to_ascii_lowercase();
    let ending = ".bookclerk-meta.json";
    let reserved = folded.split('/').any(|segment| {
        segment.rfind(ending).is_some_and(|at| {
            segment[at + ending.len()..]
                .chars()
                .all(|c| c == '.' || c == ' ')
        })
    });
    valid_segments(text) && !reserved
}

/// The segment rules, restated as one pass over the characters.
fn valid_segments(text: &str) -> bool {
    if text.is_empty() || text.len() > KEY {
        return false;
    }
    let mut segment = String::new();
    for c in text.chars().chain(std::iter::once('/')) {
        if c == '/' {
            if segment.is_empty() || segment == "." || segment == ".." {
                return false;
            }
            segment.clear();
        } else if bad_char(c) {
            return false;
        } else {
            segment.push(c);
        }
    }
    true
}

/// The list prefix rules: empty, or whole valid segments each followed by
/// `/`, then an optional partial segment that is not a dot segment.
fn valid_list_prefix(text: &str) -> bool {
    if text.len() > KEY {
        return false;
    }
    if text.is_empty() {
        return true;
    }
    match text.rfind('/') {
        None => valid_partial(text),
        Some(at) => valid_segments(&text[..at]) && valid_partial(&text[at + 1..]),
    }
}

/// The partial last segment of a list prefix.
fn valid_partial(text: &str) -> bool {
    text != "." && text != ".." && !text.chars().any(bad_char)
}

/// The operator prefix rules: whole segments of at most 511 bytes, with one
/// optional trailing `/`.
fn valid_operator_prefix(text: &str) -> bool {
    let body = text.strip_suffix('/').unwrap_or(text);
    body.len() < PREFIX && valid_segments(body)
}
