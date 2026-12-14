//! Shared oracle for the `person_records` fuzz target and the
//! `bookclerk-node-proto` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the `records` list of a `person.push` or `person.records`
//! frame: a person's own state that another library or branch sends, which
//! the receiver writes into its own tables. The invariants are:
//!
//! - parsing never panics, and refuses bytes over the batch size limit;
//! - an accepted batch holds at most the record limit; every record has a
//!   version whose origin is 1 to its limit of ASCII letters, digits, `-`
//!   or `_` and whose time leads the receiver's clock by at most the
//!   allowed lead; every reference names a catalog id or at least one
//!   identifier and at most the identifier limit; no record's kind and key
//!   repeat; positions, ratings, tags and wished titles and people are
//!   within their limits. These are
//!   checked here rather than through the parser's own rule;
//! - an accepted batch serializes and parses back to an equal batch.

use std::collections::BTreeSet;

use bookclerk_node_proto::{
    parse_person_records, PersonState, MAX_BOOKMARK_TITLE_BYTES, MAX_HLC_LEAD_MS,
    MAX_HLC_ORIGIN_BYTES, MAX_PERSON_BATCH_BYTES, MAX_PERSON_MS, MAX_PERSON_RECORDS,
    MAX_PERSON_TAGS, MAX_PERSON_TAG_BYTES, MAX_RATING_TENTHS, MAX_REF_IDENTIFIERS,
    MAX_WISH_AUTHORS, MAX_WISH_AUTHOR_BYTES, MAX_WISH_TITLE_BYTES,
};

/// The receiver's clock the oracle parses at, in milliseconds (seeds stay
/// at or before it).
pub const NOW_MS: u64 = 1_800_000_000_000;

/// Panics unless an item or entity reference is non-empty and within the
/// identifier limit.
fn assert_reference(catalog: Option<&String>, identifiers: usize) {
    assert!(
        catalog.is_some() || identifiers > 0,
        "empty reference accepted"
    );
    assert!(
        identifiers <= MAX_REF_IDENTIFIERS,
        "{identifiers} identifiers accepted"
    );
    if let Some(catalog) = catalog {
        assert_eq!(catalog.len(), 27, "catalog id {catalog:?} accepted");
        assert!(
            catalog
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
            "catalog id {catalog:?} accepted"
        );
    }
}

/// Checks one input against every invariant.
// Oracle code: an accepted record always has a key and re-encoding parsed
// records cannot fail, so a panic here is the finding.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) {
    let parsed = parse_person_records(data, NOW_MS);
    if data.len() > MAX_PERSON_BATCH_BYTES {
        assert!(parsed.is_err(), "oversized batch accepted");
        return;
    }
    let Ok(records) = parsed else {
        return;
    };
    assert!(
        records.len() <= MAX_PERSON_RECORDS,
        "too many records accepted"
    );
    let mut keys = BTreeSet::new();
    for record in &records {
        let origin = &record.hlc.origin;
        assert!(
            !origin.is_empty()
                && origin.len() <= MAX_HLC_ORIGIN_BYTES
                && origin
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "origin {origin:?} accepted"
        );
        assert!(
            record.hlc.ms <= NOW_MS + MAX_HLC_LEAD_MS,
            "version far ahead accepted"
        );
        match &record.record {
            PersonState::Progress { edition, state } => {
                assert_reference(edition.catalog.as_ref(), edition.ids.len());
                if let Some(state) = state {
                    assert!(state.position_ms <= MAX_PERSON_MS, "position accepted");
                    assert!(
                        state.duration_ms.unwrap_or(0) <= MAX_PERSON_MS,
                        "runtime accepted"
                    );
                }
            }
            PersonState::Bookmark {
                edition,
                bookmark,
                state,
            } => {
                assert_reference(edition.catalog.as_ref(), edition.ids.len());
                assert!(
                    !bookmark.is_empty()
                        && bookmark
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                    "bookmark id {bookmark:?} accepted"
                );
                if let Some(state) = state {
                    assert!(state.position_ms <= MAX_PERSON_MS, "position accepted");
                    assert!(
                        state.runtime_ms.unwrap_or(0) <= MAX_PERSON_MS,
                        "bookmark runtime accepted"
                    );
                    assert!(
                        state.title.len() <= MAX_BOOKMARK_TITLE_BYTES
                            && !state.title.chars().any(char::is_control),
                        "bookmark title accepted"
                    );
                }
            }
            PersonState::TitleState { work, state } => {
                assert_reference(work.catalog.as_ref(), work.ids.len());
                if let Some(state) = state {
                    for rating in [
                        state.rating_overall,
                        state.rating_performance,
                        state.rating_story,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        assert!(rating <= MAX_RATING_TENTHS, "rating {rating} accepted");
                    }
                    assert!(
                        state.tags.len() <= MAX_PERSON_TAGS,
                        "too many tags accepted"
                    );
                    let mut tags = BTreeSet::new();
                    for tag in &state.tags {
                        assert!(
                            !tag.is_empty()
                                && tag.len() <= MAX_PERSON_TAG_BYTES
                                && !tag.chars().any(char::is_control)
                                && !tag.chars().any(char::is_whitespace),
                            "tag {tag:?} accepted"
                        );
                        assert!(tags.insert(tag), "repeated tag accepted");
                    }
                }
            }
            PersonState::Follow { entity, .. } => {
                assert_reference(entity.catalog.as_ref(), entity.ids.len());
            }
            PersonState::Exclusion { work, .. }
            | PersonState::Held { work, .. }
            | PersonState::Notified { work, .. } => {
                assert_reference(work.catalog.as_ref(), work.ids.len());
            }
            PersonState::Wish { work, state } => {
                assert_reference(work.catalog.as_ref(), work.ids.len());
                if let Some(state) = state {
                    let plain = |text: &str, max: usize| {
                        !text.is_empty()
                            && text.len() <= max
                            && !text.chars().any(char::is_control)
                            && text.trim() == text
                    };
                    assert!(
                        plain(&state.title, MAX_WISH_TITLE_BYTES),
                        "wish title {:?} accepted",
                        state.title
                    );
                    assert!(
                        state.authors.len() <= MAX_WISH_AUTHORS,
                        "too many wish authors accepted"
                    );
                    for author in &state.authors {
                        assert!(
                            plain(author, MAX_WISH_AUTHOR_BYTES),
                            "wish author {author:?} accepted"
                        );
                    }
                }
            }
        }
        let key = record.record.key().expect("accepted record has a key");
        assert!(
            keys.insert((record.record.kind(), key)),
            "repeated record accepted"
        );
    }
    // The codec round trip, apart from the size gate: encoding writes
    // fields an input may leave out (`finished: false`), so an accepted
    // input near the cap can encode past it.
    let again = serde_json::to_vec(&records).expect("encode accepted batch");
    let decoded: Vec<bookclerk_node_proto::PersonRecord> =
        serde_json::from_slice(&again).expect("decode encoded batch");
    assert_eq!(decoded, records, "accepted batch does not round-trip");
    assert_eq!(
        bookclerk_node_proto::person_records_problem(&decoded, NOW_MS),
        None,
        "re-encoded batch is refused"
    );
    if again.len() <= MAX_PERSON_BATCH_BYTES {
        assert_eq!(
            parse_person_records(&again, NOW_MS).as_ref(),
            Ok(&records),
            "accepted batch does not parse again"
        );
    }
}
