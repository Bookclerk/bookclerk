//! Shared oracle for the `stats_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in caller sends the stats routes. An
//! input's first byte picks the part under test:
//!
//! - `s`: the rest is the body of `PATCH /api/stats/settings`, read by
//!   [`parse_stats_settings_request`]. Accepted exactly when it is one JSON
//!   object with no repeated keys and no keys besides `time_zone`, `goal`
//!   and `notice_seen`, where `time_zone` is absent, `null` or the name of
//!   a zone, `goal` is absent, `null` or an object of exactly `kind`
//!   (`books` or `hours`) and `target` (a whole number from 1 to 8,784),
//!   and `notice_seen` is absent, `null` or a boolean. An accepted body
//!   yields exactly those changes; only `true` marks the note as seen.
//! - `g`: the rest is the body of `PUT /api/stats/goal`, read by
//!   [`parse_shared_goal_request`]. Accepted exactly when it is one JSON
//!   object with the one key `hours`, once, `null` or a whole number from 1
//!   to 1,000,000.
//! - `p`: the rest is the `period` of a stats page, `z` its `tz`, both read
//!   by [`parse_stats_query`]. A period is `week`, `month`, `year` or
//!   `all`; a zone is one the zone data has.
//!
//! The bodies are checked against this file's own reading of the bytes, key
//! by key, rather than the typed bodies. A zone's name is checked by shape:
//! an accepted one is what was sent, letter for letter, and has at most 64
//! bytes of letters, digits, `/`, `_`, `-` and `+`; `Europe/Paris` and `UTC`
//! are always accepted. Whatever is refused is `Invalid`, never another
//! error. Any other first byte, and a query part that is not UTF-8 (it
//! always is), is not checked.

use bookclerk_library::{
    parse_shared_goal_request, parse_stats_query, parse_stats_settings_request, GoalKind,
    LibraryError, StatsPeriod, StatsZone,
};
use serde::de::{MapAccess, SeqAccess, Visitor};

/// Largest input worth checking: a settings body with room for escapes.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// Largest goal a patron may set, as the route documents it.
const DOCUMENTED_TARGET: u64 = 8_784;

/// Largest shared goal, as the route documents it.
const DOCUMENTED_HOURS: u64 = 1_000_000;

/// Longest zone name read, as the route documents it.
const DOCUMENTED_ZONE_BYTES: usize = 64;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - A selector byte, then the body or query part.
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
        b's' => check_settings(rest),
        b'g' => check_goal(rest),
        b'p' => std::str::from_utf8(rest).is_ok_and(check_period),
        b'z' => std::str::from_utf8(rest).is_ok_and(check_zone),
        _ => false,
    }
}

/// Asserts `got` is the refusal bad input gets.
fn assert_refused<T: std::fmt::Debug>(got: &Result<T, LibraryError>, data: &[u8]) {
    assert!(
        matches!(got, Err(LibraryError::Invalid(_))),
        "{:?}: {got:?}",
        String::from_utf8_lossy(data)
    );
}

/// The zone of a name, checked for what an accepted one looks like.
fn zone(name: &str) -> Option<StatsZone> {
    let zone = StatsZone::parse(name);
    if let Some(zone) = &zone {
        assert_eq!(zone.name(), name);
        assert!(name.len() <= DOCUMENTED_ZONE_BYTES, "{name:?}");
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-+".contains(&b)),
            "{name:?}"
        );
    } else {
        assert!(!["Europe/Paris", "UTC"].contains(&name), "{name:?}");
    }
    zone
}

/// Checks one settings body.
fn check_settings(data: &[u8]) -> bool {
    let got = parse_stats_settings_request(data);
    let Some((want_zone, want_goal, want_seen)) = expected_settings(data) else {
        assert_refused(&got, data);
        return false;
    };
    let edit =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    let goal = edit
        .goal
        .map(|goal| goal.map(|goal| (goal.kind, u64::from(goal.target))));
    assert_eq!(
        (edit.time_zone, goal, edit.notice_seen),
        (want_zone, want_goal, want_seen),
        "{:?}",
        String::from_utf8_lossy(data)
    );
    true
}

/// A goal a body asks for: its kind and target.
type Goal = (GoalKind, u64);

/// The changes a settings body asks for by the documented rules; `None`
/// when it must be refused.
fn expected_settings(data: &[u8]) -> Option<(Option<StatsZone>, Option<Option<Goal>>, bool)> {
    let mut want = (None, None, false);
    for (key, value) in object_once(data)? {
        match (key.as_str(), value) {
            ("time_zone" | "notice_seen", Node::Null) => {}
            ("time_zone", Node::String(name)) => want.0 = Some(zone(&name)?),
            ("goal", Node::Null) => want.1 = Some(None),
            ("goal", Node::Object(goal)) => want.1 = Some(Some(expected_goal(goal)?)),
            ("notice_seen", Node::Bool(seen)) => want.2 = seen,
            _ => return None,
        }
    }
    Some(want)
}

/// The goal a settings body's `goal` object asks for.
fn expected_goal(goal: Vec<(String, Node)>) -> Option<Goal> {
    let (mut kind, mut target) = (None, None);
    for (key, value) in once(goal)? {
        match (key.as_str(), &value) {
            ("kind", Node::String(name)) if name == "books" => kind = Some(GoalKind::Books),
            ("kind", Node::String(name)) if name == "hours" => kind = Some(GoalKind::Hours),
            ("target", Node::Number(number)) => target = *number,
            _ => return None,
        }
    }
    Some((
        kind?,
        target.filter(|n| (1..=DOCUMENTED_TARGET).contains(n))?,
    ))
}

/// Checks one shared goal body.
fn check_goal(data: &[u8]) -> bool {
    let got = parse_shared_goal_request(data);
    let want = object_once(data).and_then(|entries| match entries.as_slice() {
        [(key, Node::Null)] if key == "hours" => Some(None),
        [(key, Node::Number(hours))] if key == "hours" => hours
            .filter(|hours| (1..=DOCUMENTED_HOURS).contains(hours))
            .map(Some),
        _ => None,
    });
    let Some(want) = want else {
        assert_refused(&got, data);
        return false;
    };
    let hours =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(hours.map(u64::from), want);
    true
}

/// Checks one period.
fn check_period(name: &str) -> bool {
    let want = [
        ("week", StatsPeriod::Week),
        ("month", StatsPeriod::Month),
        ("year", StatsPeriod::Year),
        ("all", StatsPeriod::All),
    ]
    .into_iter()
    .find(|(known, _)| *known == name)
    .map(|(_, period)| period);
    let got = parse_stats_query(Some(name), None);
    match want {
        Some(want) => {
            let ask = got.unwrap_or_else(|err| panic!("{name:?} refused: {err:?}"));
            assert_eq!((ask.period, ask.zone), (want, None));
        }
        None => assert_refused(&got, name.as_bytes()),
    }
    want.is_some()
}

/// Checks one zone.
fn check_zone(name: &str) -> bool {
    let want = zone(name);
    let got = parse_stats_query(None, Some(name));
    match want {
        Some(want) => {
            let ask = got.unwrap_or_else(|err| panic!("{name:?} refused: {err:?}"));
            assert_eq!((ask.period, ask.zone), (StatsPeriod::Month, Some(want)));
        }
        None => assert_refused(&got, name.as_bytes()),
    }
    want.is_some()
}

/// A JSON value with every entry of an object kept, repeats included: a
/// parsed `serde_json::Value` hides a repeated key.
enum Node {
    /// `null`.
    Null,
    /// A boolean.
    Bool(bool),
    /// A number: its value when it is a whole one from 0 up.
    Number(Option<u64>),
    /// A string.
    String(String),
    /// An object's entries, in the order written.
    Object(Vec<(String, Node)>),
    /// An array, whose items no body takes.
    Array,
}

impl<'de> serde::Deserialize<'de> for Node {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        /// Builds a node from whatever comes.
        struct Any;

        impl<'de> Visitor<'de> for Any {
            type Value = Node;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON value")
            }

            fn visit_unit<E>(self) -> Result<Node, E> {
                Ok(Node::Null)
            }

            fn visit_bool<E>(self, value: bool) -> Result<Node, E> {
                Ok(Node::Bool(value))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Node, E> {
                Ok(Node::Number(Some(value)))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Node, E> {
                Ok(Node::Number(None))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Node, E> {
                Ok(Node::Number(None))
            }

            fn visit_str<E>(self, value: &str) -> Result<Node, E> {
                Ok(Node::String(value.to_string()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
                while seq.next_element::<Node>()?.is_some() {}
                Ok(Node::Array)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Node::Object(entries))
            }
        }

        de.deserialize_any(Any)
    }
}

/// The entries of `data` when it is one JSON object that writes no key
/// twice, and nothing else.
fn object_once(data: &[u8]) -> Option<Vec<(String, Node)>> {
    match serde_json::from_slice(data).ok()? {
        Node::Object(entries) => once(entries),
        _ => None,
    }
}

/// `entries` when no key is written twice.
fn once(entries: Vec<(String, Node)>) -> Option<Vec<(String, Node)>> {
    let once = entries
        .iter()
        .enumerate()
        .all(|(at, (key, _))| entries.iter().take(at).all(|(seen, _)| seen != key));
    once.then_some(entries)
}
