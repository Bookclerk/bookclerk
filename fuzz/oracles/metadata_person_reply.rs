//! Shared oracle for the `metadata_person_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `MetadataProvider.person` reply a metadata guest could
//! return, framed with the request it answers. Byte 0 picks how many of
//! three fixed languages the host asked for (`byte % 4`; none means any
//! language), and the rest is the unpacked `MetadataPerson` message. The
//! invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_metadata_person`] accepts the reply exactly when the
//!   independent restatement below finds every rule kept;
//! - an accepted reply re-encodes, decodes back equal, and is accepted again.

use bookclerk_plugin_abi::{
    decode_metadata_person_bytes, encode_metadata_person_bytes, validate_metadata_person,
    CreditRole, MetadataPersonParams, PersonBiography, PersonPicture, MAX_BIOGRAPHY_BYTES,
    MAX_PERSON_ENTRIES, MAX_PERSON_FIELD_BYTES, MAX_PERSON_LABEL_BYTES,
};

/// Largest input worth decoding: a reply at every cap is about 500 KiB.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// The languages a request may name, in order.
pub const LANGUAGES: [&str; 3] = ["en", "de-AT", "fr"];

/// The request byte 0 describes.
///
/// # Arguments
///
/// * `count` - Byte 0: how many of [`LANGUAGES`] the host asked for
///   (`count % 4`).
#[must_use]
pub fn request(count: u8) -> MetadataPersonParams {
    MetadataPersonParams {
        name: "Jane Doe".into(),
        roles: vec![CreditRole::Author],
        ids: Vec::new(),
        work_identifiers: Vec::new(),
        languages: LANGUAGES
            .iter()
            .take(usize::from(count % 4))
            .map(|tag| (*tag).to_string())
            .collect(),
    }
}

/// The lower-cased part of `tag` before its first `-` or `_`.
fn first_subtag(tag: &str) -> String {
    let end = tag.find(['-', '_']).unwrap_or(tag.len());
    tag[..end].to_ascii_lowercase()
}

/// A language tag restated: 2 to 35 bytes, a leading ASCII letter, then
/// ASCII letters, digits and hyphens only; and one of the asked languages.
fn language_kept(tag: &str, params: &MetadataPersonParams) -> bool {
    let bytes = tag.as_bytes();
    (2..=35).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        && (params.languages.is_empty()
            || params
                .languages
                .iter()
                .any(|asked| first_subtag(asked) == first_subtag(tag)))
}

/// One line of visible text within `max` bytes.
fn line_kept(value: &str, max: usize) -> bool {
    value.len() <= max
        && value.chars().all(|c| !c.is_control())
        && value.chars().any(|c| !c.is_whitespace())
}

/// An `https://` address whose host part is present and names no user.
fn address_kept(value: &str) -> bool {
    let Some(rest) = value.get("https://".len()..) else {
        return false;
    };
    let host: String = rest
        .chars()
        .take_while(|c| !matches!(c, '/' | '?' | '#'))
        .collect();
    value.starts_with("https://")
        && value.len() <= MAX_PERSON_FIELD_BYTES
        && value.chars().all(|c| !c.is_control() && !c.is_whitespace())
        && !host.is_empty()
        && host.chars().all(|c| c != '@')
}

/// One biography restated against the request.
fn biography_kept(entry: &PersonBiography, params: &MetadataPersonParams) -> bool {
    language_kept(&entry.language, params)
        && entry.text.len() <= MAX_BIOGRAPHY_BYTES
        && entry.text.chars().any(|c| !c.is_whitespace())
        && entry
            .text
            .chars()
            .all(|c| !c.is_control() || c == '\n' || c == '\r' || c == '\t')
        && line_kept(&entry.source_name, MAX_PERSON_LABEL_BYTES)
        && entry.source_url.iter().all(|url| address_kept(url))
        && entry
            .revision
            .iter()
            .all(|value| line_kept(value, MAX_PERSON_FIELD_BYTES))
        && entry.licence.iter().all(|value| {
            (1..=64).contains(&value.len())
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'+' || b == b'-')
        })
}

/// One picture restated.
fn picture_kept(entry: &PersonPicture) -> bool {
    address_kept(&entry.image_url)
        && line_kept(&entry.source_name, MAX_PERSON_LABEL_BYTES)
        && entry.source_url.iter().all(|url| address_kept(url))
        && entry
            .credit
            .iter()
            .all(|value| line_kept(value, MAX_PERSON_FIELD_BYTES))
        && entry
            .licence
            .iter()
            .all(|value| line_kept(value, MAX_PERSON_LABEL_BYTES))
}

/// Checks one framed input against the invariants above.
///
/// # Panics
///
/// When validation disagrees with the restatement, or an accepted reply
/// does not survive a round trip.
// Fuzz oracle: a failed re-encode of an accepted reply is the finding.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) {
    let [count, message @ ..] = data else {
        return;
    };
    if message.len() > MAX_INPUT_BYTES {
        return;
    }
    let params = request(*count);
    let Ok(reply) = decode_metadata_person_bytes(message) else {
        return;
    };
    let accepted = validate_metadata_person(&reply, &params).is_ok();
    let kept = reply.biographies.len() <= MAX_PERSON_ENTRIES
        && reply.pictures.len() <= MAX_PERSON_ENTRIES
        && reply.biographies.iter().all(|b| biography_kept(b, &params))
        && reply.pictures.iter().all(picture_kept);
    assert_eq!(
        accepted, kept,
        "validate_metadata_person disagrees with the restated rules"
    );
    if accepted {
        let bytes = encode_metadata_person_bytes(&reply).expect("re-encode");
        let again = decode_metadata_person_bytes(&bytes).expect("decode re-encoded");
        assert_eq!(again, reply, "round trip changed the reply");
        assert!(validate_metadata_person(&again, &params).is_ok());
    }
}
