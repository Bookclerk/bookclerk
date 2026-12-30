//! Shared oracle for the `show_request` fuzz target and the
//! `bookclerk-control-plane` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is what a signed-in user sends to follow a show: the bodies
//! of `POST /api/shows` ([`parse_add_show`]) and `PUT
//! /api/shows/{id}/follow` ([`parse_show_follow`]). Each input is read as
//! both. The invariants, checked against this file's own reading of the
//! bytes as untyped JSON members rather than the typed bodies:
//!
//! - a follow body is accepted exactly when it is one JSON object whose
//!   members are at most `notify` (true, false or null) and `downloads`
//!   (`none`, `new` or null), each once;
//! - an accepted add body is such an object with an `address`, and maybe a
//!   `store` id, where the address without the white space around it is at
//!   most 2048 bytes, has no white space or control character in it, and
//!   starts with `https://` or `http://`; it is yielded unchanged;
//! - an add body that is such an object, whose address names its host in
//!   plain letters, is accepted;
//! - a refusal is `Invalid`, and neither it nor an accepted body's `Debug`
//!   text repeats the address, which may be somebody's key.

use bookclerk_control_plane::{parse_add_show, parse_show_follow};
use bookclerk_library::{EpisodeDownloads, LibraryError, ShowFollowChoice};
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::Value;

/// Largest input worth checking: an address of the most bytes, each escaped.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// Longest address the route documents, in bytes.
const DOCUMENTED_ADDRESS_MAX: usize = 2048;

/// Longest store id the route documents.
const DOCUMENTED_STORE_MAX: usize = 64;

/// Shortest address whose absence from a message is worth asserting; a
/// shorter one can be a word of the message.
const TELLING_BYTES: usize = 16;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The request body bytes.
///
/// # Returns
///
/// Whether the input was accepted as a show to add, and as a follow.
///
/// # Panics
///
/// When a parser disagrees with the oracle.
pub fn check(data: &[u8]) -> (bool, bool) {
    if data.len() > MAX_INPUT_BYTES {
        return (false, false);
    }
    let members = members(data);
    (
        check_add(data, members.as_deref()),
        check_follow(data, members.as_deref()),
    )
}

/// Checks the body of a show to add.
fn check_add(data: &[u8], members: Option<&[(String, Value)]>) -> bool {
    let got = parse_add_show(data);
    let expected = members.and_then(expected_add);
    let said = match &got {
        Ok(ask) => format!("{ask:?}"),
        Err(err) => format!("{err} {err:?}"),
    };
    for (name, value) in members.unwrap_or_default() {
        if let Value::String(address) = value {
            let telling = name == "address" && address.trim().len() >= TELLING_BYTES;
            assert!(
                !telling || !said.contains(address.trim()),
                "the address is repeated: {said}"
            );
        }
    }
    match (got, expected) {
        (Ok(ask), Some(want)) => {
            assert_eq!(ask.address.as_str(), want.address);
            assert_eq!(ask.store.as_deref(), want.store);
            assert_eq!(ask.choice, want.choice);
            true
        }
        (Ok(_), None) => panic!("accepted: {:?}", String::from_utf8_lossy(data)),
        (Err(err), want) => {
            assert!(matches!(err, LibraryError::Invalid(_)), "{err:?}");
            if let Some(want) = want {
                assert!(!names_a_plain_host(want.address), "refused a plain address");
            }
            false
        }
    }
}

/// Checks the body of a follow.
fn check_follow(data: &[u8], members: Option<&[(String, Value)]>) -> bool {
    let got = parse_show_follow(data);
    let expected = members.and_then(|members| {
        no_others(members, &["notify", "downloads"]).then(|| choice(members))?
    });
    match (got, expected) {
        (Ok(got), Some(want)) => {
            assert_eq!(got, want);
            true
        }
        (Err(LibraryError::Invalid(_)), None) => false,
        (got, want) => panic!("{:?}: {got:?}, not {want:?}", String::from_utf8_lossy(data)),
    }
}

/// What the documented rules read from the body of a show to add.
struct Add<'a> {
    /// The address without the white space around it.
    address: &'a str,
    /// The store named.
    store: Option<&'a str>,
    /// What is wanted of the show.
    choice: ShowFollowChoice,
}

/// The show the documented rules read, or `None` when they refuse the body.
fn expected_add(members: &[(String, Value)]) -> Option<Add<'_>> {
    if !no_others(members, &["address", "store", "notify", "downloads"]) {
        return None;
    }
    let Some(Value::String(address)) = member(members, "address") else {
        return None;
    };
    let address = address.trim_matches(char::is_whitespace);
    let lower = address.to_ascii_lowercase();
    let web = lower.starts_with("https://") || lower.starts_with("http://");
    let clean = address
        .chars()
        .all(|c| !c.is_whitespace() && !c.is_control());
    if !web || !clean || address.len() > DOCUMENTED_ADDRESS_MAX {
        return None;
    }
    let store = match member(members, "store") {
        None | Some(Value::Null) => None,
        Some(Value::String(store)) if store_ok(store) => Some(store.as_str()),
        Some(_) => return None,
    };
    Some(Add {
        address,
        store,
        choice: choice(members)?,
    })
}

/// Whether the address is one no URL parser may refuse: a host of dotted
/// names in letters and digits that ends in one of letters, then nothing or
/// a path of letters, digits, `.`, `_`, `-`, `/`, `?`, `=` and `&`.
fn names_a_plain_host(address: &str) -> bool {
    let rest = address.split_once("://").map_or("", |(_, rest)| rest);
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let labels: Vec<&str> = host.split('.').collect();
    let plain = labels.iter().all(|label| {
        (1..=63).contains(&label.len()) && label.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    let ends_in_letters = labels
        .last()
        .is_some_and(|label| label.bytes().all(|b| b.is_ascii_alphabetic()));
    plain
        && ends_in_letters
        && host.len() <= 253
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/?=&".contains(&b))
}

/// The follow's two members; `None` when either has a wrong value.
fn choice(members: &[(String, Value)]) -> Option<ShowFollowChoice> {
    let notify = match member(members, "notify") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(notify)) => Some(*notify),
        Some(_) => return None,
    };
    let downloads = match member(members, "downloads") {
        None | Some(Value::Null) => None,
        Some(Value::String(rule)) if rule == "none" => Some(EpisodeDownloads::None),
        Some(Value::String(rule)) if rule == "new" => Some(EpisodeDownloads::New),
        // An enum of plain names may also be written as an object that maps
        // the name to null.
        Some(Value::Object(rule)) if rule.len() == 1 => match rule.iter().next() {
            Some((name, Value::Null)) if name == "none" => Some(EpisodeDownloads::None),
            Some((name, Value::Null)) if name == "new" => Some(EpisodeDownloads::New),
            _ => return None,
        },
        Some(_) => return None,
    };
    Some(ShowFollowChoice { notify, downloads })
}

/// The value of the member `name`.
fn member<'a>(members: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    members.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

/// Whether every member is one of `names` and none is repeated.
fn no_others(members: &[(String, Value)], names: &[&str]) -> bool {
    members.iter().enumerate().all(|(at, (name, _))| {
        names.contains(&name.as_str()) && members[..at].iter().all(|(n, _)| n != name)
    })
}

/// True for a documented store id, checked byte by byte.
fn store_ok(store: &str) -> bool {
    (1..=DOCUMENTED_STORE_MAX).contains(&store.len())
        && store.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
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
