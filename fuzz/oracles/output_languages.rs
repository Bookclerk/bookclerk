//! Shared oracle for the `output_languages` fuzz target and the
//! `bookclerk-config` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The languages kept from a delivery with several audio streams reach the
//! host two ways: as the `languages` array of the `core.output` document
//! (the body of `PUT /api/config/domains/core.output` and the stored row),
//! read with `OutputLanguage`'s serde derive and checked with
//! [`validate_output_languages`], and as the `output.languages` setting
//! (settings API and CLI), a comma-separated list read with
//! [`parse_output_languages`]. The input's first byte picks the way (even:
//! the JSON array; odd: the setting) and the rest is the value. The
//! invariants, checked against an independent reading built on
//! `serde_json::Value` and byte-by-byte tag checks:
//!
//! - a tag, trimmed of whitespace, is accepted exactly when it is 1 to 35
//!   bytes, each an ASCII letter, digit, `-` or `_`, and reads as its
//!   lowercase form;
//! - the JSON array is accepted exactly when every element is a string
//!   holding an accepted tag, no two read the same and there are at most
//!   16;
//! - the setting is accepted exactly when every entry that is not blank
//!   holds an accepted tag and at most 16 differ; repeats are dropped,
//!   first one kept;
//! - an accepted list holds the oracle's tags in order, and survives both
//!   a JSON round trip and a round trip through the setting's text form.

use bookclerk_config::{
    format_output_languages, parse_output_languages, validate_output_languages, OutputLanguage,
};
use serde_json::Value;

/// Largest input worth checking: well past the longest valid list.
pub const MAX_INPUT_BYTES: usize = 4 * 1024;

/// Most languages a list may keep.
const MAX_LANGUAGES: usize = 16;

/// Longest tag, in bytes.
const MAX_TAG_BYTES: usize = 35;

/// The oracle's reading of one tag: its lowercase form, or `None` when
/// the tag is refused.
fn oracle_tag(raw: &str) -> Option<String> {
    let tag = raw.trim_matches(char::is_whitespace);
    let fits = (1..=MAX_TAG_BYTES).contains(&tag.len());
    let allowed = tag
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_'));
    (fits && allowed).then(|| {
        tag.bytes()
            .map(|b| char::from(b.to_ascii_lowercase()))
            .collect()
    })
}

/// The oracle's reading of the JSON array form.
fn oracle_array(body: &[u8]) -> Option<Vec<String>> {
    let Value::Array(items) = serde_json::from_slice::<Value>(body).ok()? else {
        return None;
    };
    let mut tags: Vec<String> = Vec::new();
    for item in items {
        let tag = oracle_tag(item.as_str()?)?;
        if tags.contains(&tag) {
            return None;
        }
        tags.push(tag);
    }
    (tags.len() <= MAX_LANGUAGES).then_some(tags)
}

/// The oracle's reading of the setting's comma-separated form.
fn oracle_setting(text: &str) -> Option<Vec<String>> {
    let mut tags: Vec<String> = Vec::new();
    for entry in text.split(',') {
        if entry.chars().all(char::is_whitespace) {
            continue;
        }
        let tag = oracle_tag(entry)?;
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    (tags.len() <= MAX_LANGUAGES).then_some(tags)
}

/// The tags of a list the server read.
fn tags_of(languages: &[OutputLanguage]) -> Vec<String> {
    languages.iter().map(|l| l.as_str().to_owned()).collect()
}

/// Check that an accepted list survives both of its written forms.
///
/// # Panics
///
/// When either round trip changes the list.
// Oracle code: a failed round trip is the invariant breaking.
#[allow(clippy::expect_used)]
fn check_round_trips(languages: &[OutputLanguage]) {
    let json = serde_json::to_vec(languages).expect("an accepted list writes as JSON");
    let back: Vec<OutputLanguage> =
        serde_json::from_slice(&json).expect("an accepted list reads back from JSON");
    assert_eq!(back, languages, "JSON round trip changed the list");
    let text = format_output_languages(languages);
    let back = parse_output_languages(&text).expect("an accepted list reads back from its text");
    assert_eq!(back, languages, "text round trip changed the list");
}

/// Drive one input through the server's reading and compare it with the
/// oracle's.
///
/// # Panics
///
/// When the server and the oracle disagree, or a round trip changes an
/// accepted list.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((&selector, body)) = data.split_first() else {
        return;
    };
    let (read, expected) = if selector % 2 == 0 {
        let read = serde_json::from_slice::<Vec<OutputLanguage>>(body)
            .ok()
            .filter(|languages| validate_output_languages(languages).is_ok());
        (read, oracle_array(body))
    } else {
        let text = String::from_utf8_lossy(body);
        (parse_output_languages(&text).ok(), oracle_setting(&text))
    };
    assert_eq!(
        read.as_deref().map(tags_of),
        expected,
        "server and oracle disagree on {body:?}"
    );
    if let Some(languages) = read {
        check_round_trips(&languages);
    }
}
