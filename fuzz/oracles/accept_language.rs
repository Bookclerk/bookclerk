//! Shared oracle for the `accept_language` fuzz target and the
//! `bookclerk-audible-catalog` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a browser's `Accept-Language` header, which whoever opens
//! the library's Audible sign-in page controls; the answer preselects the
//! store on that page. Bytes that are not UTF-8 never reach the reader (the
//! HTTP layer refuses them), so they are skipped.
//!
//! The invariants, checked against a table walk written without the crate's
//! helpers:
//!
//! - the answer is `None` or one of `MARKETPLACES`;
//! - it is the first tag (comma-separated, weight after `;` ignored,
//!   subtags split on `-` or `_`) whose first two-letter alphabetic subtag
//!   after the language is a known region, or else whose language is a
//!   known language;
//! - reading the same header twice gives the same answer.

use bookclerk_audible_catalog::{marketplace_for_languages, MARKETPLACES};

/// Region subtags (lower case) and the marketplace each names.
const REGIONS: &[(&str, &str)] = &[
    ("us", "us"),
    ("ca", "ca"),
    ("gb", "uk"),
    ("uk", "uk"),
    ("ie", "uk"),
    ("au", "au"),
    ("nz", "au"),
    ("fr", "fr"),
    ("be", "fr"),
    ("de", "de"),
    ("at", "de"),
    ("ch", "de"),
    ("jp", "jp"),
    ("it", "it"),
    ("in", "in"),
    ("es", "es"),
    ("br", "br"),
];

/// Language subtags (lower case) and the marketplace each points to.
const LANGUAGES: &[(&str, &str)] = &[
    ("en", "us"),
    ("de", "de"),
    ("fr", "fr"),
    ("ja", "jp"),
    ("it", "it"),
    ("es", "es"),
    ("pt", "br"),
    ("hi", "in"),
];

/// Looks `key` up in a two-column table.
fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// The oracle's own reading of the header.
fn expected(header: &str) -> Option<&'static str> {
    for item in header.split(',') {
        let tag = match item.find(';') {
            Some(at) => &item[..at],
            None => item,
        };
        let lowered = tag.trim().to_ascii_lowercase().replace('_', "-");
        let subtags: Vec<&str> = lowered.split('-').collect();
        let region = subtags
            .iter()
            .skip(1)
            .find(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()));
        if let Some(found) = region.and_then(|r| lookup(REGIONS, r)) {
            return Some(found);
        }
        if let Some(found) = lookup(LANGUAGES, subtags[0]) {
            return Some(found);
        }
    }
    None
}

/// Checks every invariant for one input.
///
/// # Panics
///
/// Panics when an invariant does not hold.
pub fn check(data: &[u8]) {
    let Ok(header) = std::str::from_utf8(data) else {
        return;
    };
    let got = marketplace_for_languages(header);
    if let Some(code) = got {
        assert!(MARKETPLACES.contains(&code), "{header:?} -> {code}");
    }
    assert_eq!(got, expected(header), "{header:?}");
    assert_eq!(got, marketplace_for_languages(header), "not deterministic");
}
