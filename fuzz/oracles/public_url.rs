//! Shared oracle for the `public_url` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input, as UTF-8 text, is an address a store or a metadata source
//! gave for a cover. The rules are read here from the text alone, without a
//! URL parser:
//!
//! - An accepted address starts with `https://`, has a host that nothing
//!   signs in to, holds no control character and no backslash, and is at
//!   most 2,048 bytes.
//! - A plainly written address, with a lowercase host name and a path of
//!   plain characters, is accepted.

use bookclerk_library::is_public_url;

/// Longest address accepted, in bytes.
const MAX_BYTES: usize = 2048;

/// Whether `host` is a plain name such as `covers.example`: lowercase labels
/// that start with a letter, the last without a digit, so that no parser
/// reads it as a number or an encoded name.
fn is_plain_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    host.len() <= 253
        && labels.iter().all(|label| {
            (1..=63).contains(&label.len())
                && label.starts_with(|c: char| c.is_ascii_lowercase())
                && label
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
        && labels
            .last()
            .is_some_and(|last| last.chars().all(|c| c.is_ascii_lowercase()))
}

/// Whether `url` is written so that every reader understands the same.
fn is_plain(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    url.len() <= MAX_BYTES
        && is_plain_host(host)
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._~/?&=".contains(c))
}

/// Checks one input against the rules of the module docs.
///
/// Returns whether the address was accepted.
pub fn check(data: &[u8]) -> bool {
    let Ok(url) = std::str::from_utf8(data) else {
        return false;
    };
    let accepted = is_public_url(url);
    if accepted {
        assert!(url.len() <= MAX_BYTES, "an address too long was accepted");
        let rest = url.strip_prefix("https://").expect("an https address");
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..end];
        assert!(!authority.is_empty(), "no host: {url:?}");
        assert!(!authority.contains('@'), "a sign-in: {url:?}");
        assert!(
            !authority.contains(char::is_whitespace),
            "a host with a gap: {url:?}"
        );
        assert!(
            !url.chars().any(|c| c == '\\' || c.is_control()),
            "readers disagree about it: {url:?}"
        );
    }
    assert!(
        accepted || !is_plain(url),
        "a plain address was refused: {url:?}"
    );
    accepted
}
