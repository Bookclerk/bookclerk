//! Shared oracle for the `audible_contributor` fuzz target and the
//! `bookclerk-audible-catalog` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the body of Audible's catalog reply for an author
//! (`/1.0/catalog/contributors/{author asin}`), whose biography and photo
//! the `audible` guest's `listContributor` hands the author's page.
//!
//! The invariants, checked against `serde_json`'s own `Value`:
//!
//! - parsing never panics;
//! - the biography says what the reply's `bio` string says: the same visible
//!   characters in the same order, and none when `bio` is not a string with
//!   any;
//! - it is plain text: the only control character is `\n`, no line starts or
//!   ends with white space, and no two blank lines follow each other;
//! - the photo is the trimmed `profile_image_url` and starts with
//!   `https://`, a host and no white space or control character, or absent;
//! - the name is the trimmed `name` without control characters, or absent;
//! - parsing the same body twice gives the same profile.

use bookclerk_audible_catalog::parse_contributor;
use serde_json::Value;

/// The characters of `text` a reader sees, in order.
fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect()
}

/// Checks one input against every invariant.
///
/// # Panics
///
/// Panics when the parser breaks an invariant.
pub fn check(data: &[u8]) {
    let Ok(reply) = serde_json::from_slice::<Value>(data) else {
        return;
    };
    let Some(contributor) = reply.get("contributor") else {
        return;
    };
    let parsed = parse_contributor(contributor);
    let field = |key: &str| {
        contributor
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let biography = parsed.biography.clone().unwrap_or_default();
    assert_eq!(
        visible(&biography),
        visible(field("bio")),
        "the biography says something else"
    );
    assert_eq!(
        parsed.biography.is_some(),
        !visible(field("bio")).is_empty(),
        "a blank biography is none"
    );
    assert!(
        biography.chars().all(|c| c == '\n' || !c.is_control()),
        "control character in the biography"
    );
    assert!(
        biography.split('\n').all(|line| line.trim() == line),
        "untrimmed line"
    );
    assert!(!biography.contains("\n\n\n"), "two blank lines in a row");
    if let Some(url) = &parsed.image_url {
        assert_eq!(url, field("profile_image_url").trim(), "photo differs");
        let rest = url.strip_prefix("https://").unwrap_or_default();
        assert!(
            rest.chars()
                .next()
                .is_some_and(|c| !matches!(c, '/' | '?' | '#')),
            "photo has no host"
        );
        assert!(!url.chars().any(|c| c.is_whitespace() || c.is_control()));
    }
    if let Some(name) = &parsed.name {
        assert_eq!(name, field("name").trim(), "name differs");
        assert!(!name.is_empty() && !name.chars().any(char::is_control));
    }
    assert_eq!(
        parse_contributor(contributor),
        parsed,
        "parsing twice differs"
    );
}
