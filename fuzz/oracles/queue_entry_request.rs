//! Shared oracle for the `queue_entry_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the `queue_entry` field of `POST /api/wishlist`, with
//! which a signed-in user names the entry of the shared request queue their
//! wish joins ([`QueueEntryRef`]). Two invariants, checked against this
//! file's own reading of the bytes as an untyped JSON tree that keeps
//! repeated keys:
//!
//! * A value is accepted exactly when it is one JSON object of a `work_id`
//!   string (not blank, at most 256 bytes, no control character) and an
//!   optional `recording`: `null` or an object of a known `kind`, a boolean
//!   `abridged` and an optional `language` string. No key repeats and there
//!   is no other key.
//! * An accepted value finds, in a fixed queue, only the entry of exactly
//!   that work and recording. One that names no recording may also find the
//!   work's one tracked entry, which such wishes join. A work id that spells
//!   another entry's key finds only its own entry.

use bookclerk_library::{GlobalQueueEntry, QueueEntryRef};
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;

/// Largest input worth checking; a real value is under 200 bytes.
pub const MAX_INPUT_BYTES: usize = 2048;

/// The recording kinds the route documents, written out rather than read
/// from the type.
const KINDS: [&str; 5] = [
    "narration",
    "dramatisation",
    "original_audio",
    "text",
    "graphic",
];

/// One entry of the fixed queue: its work, its recording as kind,
/// abridgement and language, and whether only wishes naming that recording
/// belong to it.
type SampleEntry = (
    &'static str,
    Option<(&'static str, bool, Option<&'static str>)>,
    bool,
);

/// The fixed queue: a work wished in two recordings and in any, one whose
/// single tracked entry takes wishes for any, one with no recording, and one
/// whose id spells another entry's key.
const QUEUE: [SampleEntry; 6] = [
    ("w1", Some(("narration", false, Some("en"))), true),
    ("w1", Some(("dramatisation", false, None)), true),
    ("w1", None, false),
    ("w2", Some(("narration", true, Some("de"))), false),
    ("w3", None, false),
    ("w1#narration:full:en", None, false),
];

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The field's value as JSON.
///
/// # Returns
///
/// True when the value was accepted.
///
/// # Panics
///
/// When the reading or the lookup disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let shown = String::from_utf8_lossy(data);
    let got = serde_json::from_slice::<QueueEntryRef>(data);
    let tree = serde_json::from_slice::<Tree>(data).ok();
    let want = tree.as_ref().and_then(expected);
    let Some((work_id, recording)) = want else {
        assert!(got.is_err(), "{shown:?} accepted: {got:?}");
        return false;
    };
    let got = got.unwrap_or_else(|err| panic!("{shown:?} refused: {err}"));
    assert_eq!(got.work_id(), work_id, "{shown:?}");
    let read = got
        .recording()
        .map(|t| (t.kind.as_str(), t.abridged, t.language.as_deref()));
    assert_eq!(read, recording, "{shown:?}");

    let queue: Vec<GlobalQueueEntry> = QUEUE.iter().map(entry).collect();
    let found = got
        .find(&queue)
        .and_then(|found| queue.iter().position(|e| std::ptr::eq(e, found)));
    let exact = QUEUE
        .iter()
        .position(|(work, track, _)| *work == work_id && *track == recording);
    let joined = || {
        QUEUE
            .iter()
            .position(|(work, _, own)| recording.is_none() && *work == work_id && !own)
    };
    assert_eq!(found, exact.or_else(joined), "{shown:?}");
    true
}

/// The accepted fields of a value: its work id, and its recording's kind,
/// abridgement and language.
type Fields<'a> = (&'a str, Option<(&'a str, bool, Option<&'a str>)>);

/// Applies the documented rules to a value; `None` when it must be refused.
fn expected(tree: &Tree) -> Option<Fields<'_>> {
    let fields = object(tree, &["work_id", "recording"])?;
    let work_id = string(field(fields, "work_id")?)?;
    if work_id.trim().is_empty() || work_id.len() > 256 || work_id.chars().any(char::is_control) {
        return None;
    }
    let recording = match field(fields, "recording") {
        None | Some(Tree::Null) => None,
        Some(track) => {
            let track = object(track, &["kind", "abridged", "language"])?;
            // An enum without data may also be written `{"narration": null}`.
            let kind = match field(track, "kind")? {
                Tree::Object(one) => match one.as_slice() {
                    [(name, Tree::Null)] => name.as_str(),
                    _ => return None,
                },
                kind => string(kind)?,
            };
            if !KINDS.contains(&kind) {
                return None;
            }
            let Tree::Bool(abridged) = field(track, "abridged")? else {
                return None;
            };
            let language = match field(track, "language") {
                None | Some(Tree::Null) => None,
                Some(language) => Some(string(language)?),
            };
            Some((kind, *abridged, language))
        }
    };
    Some((work_id, recording))
}

/// The fields of an object that holds only `keys`, each at most once.
fn object<'a>(tree: &'a Tree, keys: &[&str]) -> Option<&'a [(String, Tree)]> {
    let Tree::Object(fields) = tree else {
        return None;
    };
    let known = fields.iter().all(|(key, _)| keys.contains(&key.as_str()));
    let once = keys
        .iter()
        .all(|key| fields.iter().filter(|(k, _)| k == key).count() <= 1);
    (known && once).then_some(fields.as_slice())
}

/// The value of `key`, when the object has it.
fn field<'a>(fields: &'a [(String, Tree)], key: &str) -> Option<&'a Tree> {
    fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// The text of a JSON string.
fn string(tree: &Tree) -> Option<&str> {
    match tree {
        Tree::Text(text) => Some(text),
        Tree::Null | Tree::Bool(_) | Tree::Object(_) | Tree::Other => None,
    }
}

/// Builds an entry of the fixed queue as the library would read it.
// The rows are constants of this file; one that does not decode is a bug here.
#[allow(clippy::expect_used)]
fn entry((work_id, recording, own_track_only): &SampleEntry) -> GlobalQueueEntry {
    serde_json::from_value(serde_json::json!({
        "work_key": "key",
        "work_id": work_id,
        "recording": recording.map(|(kind, abridged, language)| serde_json::json!({
            "kind": kind, "abridged": abridged, "language": language,
        })),
        "own_track_only": own_track_only,
        "title": "Title",
        "wish_count": 1,
        "sample_uuids": [],
        "first_requested_at": "2026-01-01T00:00:00Z",
        "last_requested_at": "2026-01-01T00:00:00Z",
    }))
    .expect("a sample queue entry")
}

/// A JSON value with every key an object writes, in order, repeats
/// included.
enum Tree {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A string.
    Text(String),
    /// An object's fields as written.
    Object(Vec<(String, Tree)>),
    /// A number or an array, which no field takes.
    Other,
}

impl<'de> Deserialize<'de> for Tree {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Builds a [`Tree`] from whatever value comes.
        struct AnyValue;

        impl<'de> Visitor<'de> for AnyValue {
            type Value = Tree;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON value")
            }

            fn visit_unit<E>(self) -> Result<Tree, E> {
                Ok(Tree::Null)
            }

            fn visit_bool<E>(self, value: bool) -> Result<Tree, E> {
                Ok(Tree::Bool(value))
            }

            fn visit_u64<E>(self, _: u64) -> Result<Tree, E> {
                Ok(Tree::Other)
            }

            fn visit_i64<E>(self, _: i64) -> Result<Tree, E> {
                Ok(Tree::Other)
            }

            fn visit_f64<E>(self, _: f64) -> Result<Tree, E> {
                Ok(Tree::Other)
            }

            fn visit_str<E>(self, value: &str) -> Result<Tree, E> {
                Ok(Tree::Text(value.to_string()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Tree, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Tree::Other)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Tree, A::Error> {
                let mut fields = Vec::new();
                while let Some(field) = map.next_entry::<String, Tree>()? {
                    fields.push(field);
                }
                Ok(Tree::Object(fields))
            }
        }

        deserializer.deserialize_any(AnyValue)
    }
}
