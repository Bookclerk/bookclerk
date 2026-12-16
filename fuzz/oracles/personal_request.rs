//! Shared oracle for the `personal_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in patron sends about their store sync
//! and reviews. An input's first byte picks the part under test:
//!
//! - `r`: the rest is the `review` object of
//!   `PUT /api/library/works/{id}/state`, read by
//!   [`parse_review_request`]. Accepted exactly when it is one JSON object
//!   with no repeated keys, a `text` string whose trimmed text is 1 to
//!   8192 bytes with no control character but line breaks and tabs, and
//!   otherwise only `title` (`null` or a string whose trimmed text is at
//!   most 256 bytes with no control character) and `post_to_store` (a
//!   boolean).
//!   An accepted review keeps the trimmed text, the trimmed headline (none
//!   when blank) and the tick (off when absent).
//! - `w`: the rest is a work-state edit carrying only its `review` key,
//!   read by [`parse_work_state_review`]. Accepted exactly when it is one
//!   JSON object whose only key is `review`, written at most once: left
//!   out keeps the stored review, `null` removes it, and an object is
//!   checked as under `r`.
//! - `s`: the rest is the body of
//!   `POST /api/portal/sources/{source}/connections/{account_id}/personal-sync`,
//!   read by [`parse_personal_sync_request`]. Accepted exactly when it is
//!   one JSON object whose only key is `enabled`, a boolean, written once.
//!
//! The bodies are checked against this file's own reading of the bytes,
//! key by key. A refused body is `Invalid`, never another error. Any other
//! first byte is not checked.

use bookclerk_library::{
    parse_personal_sync_request, parse_review_request, parse_work_state_review, CheckedReviewEdit,
    LibraryError,
};
use serde_json::Value;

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
        b'w' => check_work_state(rest),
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

/// A review the oracle expects: trimmed headline (none when blank),
/// trimmed text and the tick.
type WantReview = (Option<String>, String, bool);

/// What the oracle expects of one review value: `None` when it must be
/// refused.
fn want_review(value: &Tree) -> Option<WantReview> {
    let Tree::Object(fields) = value else {
        return None;
    };
    if !keys_once(fields) {
        return None;
    }
    let mut text = None;
    let mut title = None;
    let mut post = false;
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("text", Tree::Leaf(Value::String(t))) => text = Some(t.trim().to_owned()),
            ("title", Tree::Leaf(Value::Null)) => {}
            ("title", Tree::Leaf(Value::String(t))) => {
                let t = t.trim();
                if t.len() > DOCUMENTED_TITLE_BYTES || t.chars().any(char::is_control) {
                    return None;
                }
                title = (!t.is_empty()).then(|| t.to_owned());
            }
            ("post_to_store", Tree::Leaf(Value::Bool(on))) => post = *on,
            _ => return None,
        }
    }
    let text = text.filter(|t| {
        !t.is_empty()
            && t.len() <= DOCUMENTED_TEXT_BYTES
            && !t
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    })?;
    Some((title, text, post))
}

/// Asserts an accepted review matches the oracle's.
fn assert_review(checked: &bookclerk_library::CheckedReview, want: &WantReview, data: &[u8]) {
    let (title, text, post) = want;
    let shown = String::from_utf8_lossy(data);
    assert_eq!(&checked.review.text, text, "{shown:?}");
    assert_eq!(&checked.review.title, title, "{shown:?}");
    assert_eq!(checked.post_to_store, *post, "{shown:?}");
}

/// Checks one review object.
fn check_review(data: &[u8]) -> bool {
    let got = parse_review_request(data);
    let Some(want) = parse_tree(data).as_ref().and_then(want_review) else {
        assert_refused(&got, data);
        return false;
    };
    let checked =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_review(&checked, &want, data);
    true
}

/// What the oracle expects of a work-state edit's review.
enum WantEdit {
    /// Left out.
    Keep,
    /// `null`.
    Remove,
    /// A review to store.
    Set(WantReview),
}

/// Checks one work-state edit carrying only `review`.
fn check_work_state(data: &[u8]) -> bool {
    let got = parse_work_state_review(data);
    let want = parse_tree(data).and_then(|tree| {
        let Tree::Object(fields) = tree else {
            return None;
        };
        match fields.as_slice() {
            [] => Some(WantEdit::Keep),
            [(key, Tree::Leaf(Value::Null))] if key == "review" => Some(WantEdit::Remove),
            [(key, value)] if key == "review" => want_review(value).map(WantEdit::Set),
            _ => None,
        }
    });
    let Some(want) = want else {
        assert_refused(&got, data);
        return false;
    };
    let shown = String::from_utf8_lossy(data);
    let edit = got.unwrap_or_else(|err| panic!("{shown:?} refused: {err:?}"));
    match (&edit, &want) {
        (CheckedReviewEdit::Keep, WantEdit::Keep)
        | (CheckedReviewEdit::Remove, WantEdit::Remove) => {}
        (CheckedReviewEdit::Set(checked), WantEdit::Set(want)) => {
            assert_review(checked, want, data)
        }
        _ => panic!("{shown:?}: got {edit:?}"),
    }
    true
}

/// Checks one personal-sync body.
fn check_sync(data: &[u8]) -> bool {
    let got = parse_personal_sync_request(data);
    let want = parse_tree(data).and_then(|tree| match tree {
        Tree::Object(fields) => match fields.as_slice() {
            [(key, Tree::Leaf(Value::Bool(on)))] if key == "enabled" => Some(*on),
            _ => None,
        },
        Tree::Leaf(_) | Tree::Array => None,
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

/// A JSON value with every object's entries kept in the order written,
/// repeated keys included (a `serde_json::Value` keeps only the last).
#[derive(Debug)]
enum Tree {
    /// An object's entries.
    Object(Vec<(String, Tree)>),
    /// An array (its items are never checked).
    Array,
    /// A scalar.
    Leaf(Value),
}

impl<'de> serde::Deserialize<'de> for Tree {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        /// Builds a [`Tree`] node.
        struct Node;

        impl<'de> serde::de::Visitor<'de> for Node {
            type Value = Tree;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::from(v)))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::from(v)))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::from(v)))
            }

            fn visit_str<E>(self, v: &str) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::String(v.to_owned())))
            }

            fn visit_string<E>(self, v: String) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::String(v)))
            }

            fn visit_unit<E>(self) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::Null))
            }

            fn visit_none<E>(self) -> Result<Tree, E> {
                Ok(Tree::Leaf(Value::Null))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Tree, A::Error> {
                while seq.next_element::<Tree>()?.is_some() {}
                Ok(Tree::Array)
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Tree, A::Error> {
                let mut out = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Tree>()? {
                    out.push((key, value));
                }
                Ok(Tree::Object(out))
            }
        }

        d.deserialize_any(Node)
    }
}

/// The body as a [`Tree`]; `None` for bytes that are not one JSON value.
fn parse_tree(data: &[u8]) -> Option<Tree> {
    use serde::Deserialize as _;
    let mut de = serde_json::Deserializer::from_slice(data);
    let tree = Tree::deserialize(&mut de).ok()?;
    de.end().ok()?;
    Some(tree)
}

/// Whether no key of `fields` is written twice.
fn keys_once(fields: &[(String, Tree)]) -> bool {
    let mut seen = std::collections::HashSet::new();
    fields.iter().all(|(key, _)| seen.insert(key.as_str()))
}
