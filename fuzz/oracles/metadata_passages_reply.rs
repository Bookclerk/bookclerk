//! Shared oracle for the `metadata_passages_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `MetadataProvider.passages` reply a metadata guest could
//! return, framed with the request it answers. Byte 0 picks how many of
//! three fixed languages the host asked for (`byte % 4`; none means any
//! language), and the rest is the unpacked `MetadataPassages` message. The
//! invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_metadata_passages`] accepts the reply exactly when the
//!   independent restatement below finds every rule kept;
//! - an accepted reply re-encodes, decodes back equal, and is accepted again.

use bookclerk_plugin_abi::{
    decode_metadata_passages_bytes, encode_metadata_passages_bytes, validate_metadata_passages,
    Identifier, IdentifierScheme, MetadataPassage, MetadataPassages, MetadataPassagesParams,
    PassageKind, MAX_PASSAGES, MAX_PASSAGE_BYTES, MAX_PASSAGE_FIELD_BYTES,
};

/// Largest input worth decoding: a reply at every cap is about 600 KiB.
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
pub fn request(count: u8) -> MetadataPassagesParams {
    MetadataPassagesParams {
        identifiers: vec![Identifier {
            scheme: IdentifierScheme::OpenLibraryWork,
            value: "OL21745884W".into(),
            marketplace: None,
        }],
        languages: LANGUAGES
            .iter()
            .take(usize::from(count % 4))
            .map(|tag| (*tag).to_string())
            .collect(),
    }
}

/// A language tag restated: 2 to 35 bytes, a leading ASCII letter, then
/// ASCII letters, digits and hyphens only.
fn tag_kept(tag: &str) -> bool {
    let bytes = tag.as_bytes();
    (2..=35).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
}

/// The lower-cased part of `tag` before its first `-` or `_`.
fn first_subtag(tag: &str) -> String {
    let end = tag.find(['-', '_']).unwrap_or(tag.len());
    tag[..end].to_ascii_lowercase()
}

/// One passage restated against the request.
fn passage_kept(passage: &MetadataPassage, params: &MetadataPassagesParams) -> bool {
    let asked = params.languages.is_empty()
        || params
            .languages
            .iter()
            .any(|tag| first_subtag(tag) == first_subtag(&passage.language));
    let no_controls = |value: &str| value.chars().all(|c| !c.is_control());
    let url = &passage.source_url;
    let host_first = url
        .get("https://".len()..)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| !matches!(c, '/' | '?' | '#'));
    passage.kind != PassageKind::Unspecified
        && tag_kept(&passage.language)
        && asked
        && passage.text.len() <= MAX_PASSAGE_BYTES
        && passage.text.chars().any(|c| !c.is_whitespace())
        && passage
            .text
            .chars()
            .all(|c| !c.is_control() || c == '\n' || c == '\r' || c == '\t')
        && url.starts_with("https://")
        && host_first
        && url.len() <= MAX_PASSAGE_FIELD_BYTES
        && url.chars().all(|c| !c.is_control() && !c.is_whitespace())
        && passage.revision.chars().any(|c| !c.is_whitespace())
        && passage.revision.len() <= MAX_PASSAGE_FIELD_BYTES
        && no_controls(&passage.revision)
        && (1..=64).contains(&passage.licence.len())
        && passage
            .licence
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'+' || b == b'-')
        && passage.title.len() <= MAX_PASSAGE_FIELD_BYTES
        && no_controls(&passage.title)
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
    let Ok(reply) = decode_metadata_passages_bytes(message) else {
        return;
    };
    let accepted = validate_metadata_passages(&reply, &params).is_ok();
    let kept = reply.passages.len() <= MAX_PASSAGES
        && reply.passages.iter().all(|p| passage_kept(p, &params));
    assert_eq!(
        accepted, kept,
        "validate_metadata_passages disagrees with the restated rules"
    );
    if accepted {
        let bytes = encode_metadata_passages_bytes(&reply).expect("re-encode");
        let again = decode_metadata_passages_bytes(&bytes).expect("decode re-encoded");
        assert_eq!(again, reply, "round trip changed the reply");
        assert!(validate_metadata_passages(&again, &params).is_ok());
    }
}
