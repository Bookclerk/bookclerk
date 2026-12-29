//! Shared oracle for the `plain_fetch` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one unpacked `PlainFetch` message, a storefront guest's
//! `ContentSource.fetchTitle` reply. The invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_plain_fetch`] accepts the reply exactly when the independent
//!   recount below finds every rule kept, against a fixed declaration that
//!   fetches audio: the carrier is audio, at most 512 files, every file has
//!   a role, a key of 1 to 64 bytes of `[a-z0-9-]` that no other file
//!   repeats, and a validator of at most 256 bytes; there is at most one
//!   `whole`, `cover`, `catalogRecord`, `annotations` and `companionPdf` file,
//!   and the reply has `part`s or `archive`s (which the host expands into
//!   parts) or a `whole` file but not both;
//! - [`validate_store_records`], the check of a records-only reply, accepts
//!   it exactly when every file is the one `catalogRecord` or the one
//!   `annotations` file with a well-formed key and validator; so no reply
//!   passes both checks;
//! - an accepted reply re-encodes, decodes back to the same fields, and is
//!   accepted again. (A standalone message carries no capability table, so
//!   file bodies are not part of the comparison.)

use bookclerk_plugin_abi::{
    decode_plain_fetch_bytes, encode_plain_fetch_bytes, validate_plain_fetch,
    validate_store_records, ChapterKind, ChapterMarker, FetchedFileRole, MediaKind, MediaSupport,
    PlainFetch, WorkKind,
};

/// Largest input worth decoding; real replies are far smaller.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// The storefront declaration every input is checked against.
fn declaration() -> MediaSupport {
    MediaSupport {
        work_kinds: vec![WorkKind::Book],
        lists: vec![MediaKind::Audio, MediaKind::Ebook],
        fetches: vec![MediaKind::Audio],
    }
}

/// Names Windows keeps for devices, listed out in full.
const WINDOWS_DEVICES: [&str; 24] = [
    "con", "prn", "aux", "nul", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Whether `key` is 1 to 64 bytes, each a lowercase ASCII letter, a digit
/// or `-`, restated byte by byte, and names no Windows device.
fn key_is_well_formed(key: &str) -> bool {
    let bytes = key.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        && !WINDOWS_DEVICES.contains(&key)
}

/// The reply rules restated directly: true when the reply keeps them all.
fn keeps_every_rule(fetch: &PlainFetch) -> bool {
    let count = |role: FetchedFileRole| fetch.files.iter().filter(|f| f.role == role).count();
    let parts = count(FetchedFileRole::Part) + count(FetchedFileRole::Archive);
    let wholes = count(FetchedFileRole::Whole);
    let unique = fetch
        .files
        .iter()
        .enumerate()
        .all(|(i, f)| fetch.files[..i].iter().all(|g| g.key != f.key));
    fetch.media_kind == MediaKind::Audio
        && fetch.files.len() <= 512
        && fetch.files.iter().all(|f| {
            f.role != FetchedFileRole::Unspecified
                && key_is_well_formed(&f.key)
                && f.validator.as_ref().is_none_or(|v| v.len() <= 256)
        })
        && unique
        && wholes <= 1
        && count(FetchedFileRole::Cover) <= 1
        && count(FetchedFileRole::CatalogRecord) <= 1
        && count(FetchedFileRole::Annotations) <= 1
        && count(FetchedFileRole::CompanionPdf) <= 1
        && ((parts > 0) != (wholes > 0))
}

/// The rules of a records-only reply restated directly: true when the reply
/// keeps them all.
fn holds_only_records(fetch: &PlainFetch) -> bool {
    let well_formed = |f: &bookclerk_plugin_abi::FetchedStream| {
        key_is_well_formed(&f.key) && f.validator.as_ref().is_none_or(|v| v.len() <= 256)
    };
    let one_of_each = |a: FetchedFileRole, b: FetchedFileRole| {
        matches!(
            (a, b),
            (FetchedFileRole::CatalogRecord, FetchedFileRole::Annotations)
                | (FetchedFileRole::Annotations, FetchedFileRole::CatalogRecord)
        )
    };
    match fetch.files.as_slice() {
        [] => true,
        [one] => {
            well_formed(one)
                && (one.role == FetchedFileRole::CatalogRecord
                    || one.role == FetchedFileRole::Annotations)
        }
        [a, b] => well_formed(a) && well_formed(b) && a.key != b.key && one_of_each(a.role, b.role),
        _ => false,
    }
}

/// One file's fields, without its body.
type FileFields = (
    String,
    FetchedFileRole,
    Option<String>,
    Option<String>,
    Option<u64>,
    Option<u64>,
    u64,
    Option<String>,
);

/// Every field of a reply except the file bodies, for comparing round trips.
type ReplyFields = (
    MediaKind,
    Vec<FileFields>,
    Vec<ChapterMarker>,
    Option<String>,
    Option<Vec<u8>>,
    ChapterKind,
    (u64, u64),
);

/// The comparable fields of `fetch`.
fn fields(fetch: &PlainFetch) -> ReplyFields {
    (
        fetch.media_kind,
        fetch
            .files
            .iter()
            .map(|f| {
                (
                    f.key.clone(),
                    f.role,
                    f.content_type.clone(),
                    f.title.clone(),
                    f.duration_ms,
                    f.size,
                    f.start_offset,
                    f.validator.clone(),
                )
            })
            .collect(),
        fetch.chapters.clone(),
        fetch.pdf_url.clone(),
        fetch.refreshed_credentials.clone(),
        fetch.chapter_kind,
        (fetch.lead_in_cut_ms, fetch.tail_cut_ms),
    )
}

/// Runs every invariant on one input; panics on a violation.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Ok(fetch) = decode_plain_fetch_bytes(data) else {
        return;
    };
    let media = declaration();
    let verdict = validate_plain_fetch(&fetch, &media);
    assert_eq!(
        verdict.is_ok(),
        keeps_every_rule(&fetch),
        "validation disagrees with the oracle: {verdict:?}"
    );
    let records = validate_store_records(&fetch);
    assert_eq!(
        records.is_ok(),
        holds_only_records(&fetch),
        "the records-only check disagrees with the oracle: {records:?}"
    );
    assert!(
        verdict.is_err() || records.is_err(),
        "a reply is an edition or records, never both"
    );
    if verdict.is_ok() {
        let before = fields(&fetch);
        let bytes = encode_plain_fetch_bytes(fetch)
            .unwrap_or_else(|err| panic!("an accepted reply must encode: {err}"));
        let again = decode_plain_fetch_bytes(&bytes)
            .unwrap_or_else(|err| panic!("an encoded reply must decode: {err}"));
        assert_eq!(fields(&again), before, "an accepted reply round-trips");
        assert!(validate_plain_fetch(&again, &media).is_ok());
    }
}
