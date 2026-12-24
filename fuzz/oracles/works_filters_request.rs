//! Shared oracle for the `works_filters_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the `filters` query value a signed-in caller sends
//! `GET /api/library/works`, read by [`parse_works_filters`]. It is
//! accepted exactly when it is one JSON object whose keys are facets, each
//! written once and naming a list of strings, where:
//!
//! - a text facet's values (`author`, `narrator`, `series`, `genre`,
//!   `publisher`, `source`, `tag`, `library_tag`, `collection`) are, once
//!   the white space around them is dropped, at most
//!   [`MAX_WORKS_FILTER_VALUE_BYTES`] bytes and, except under `series`,
//!   not empty;
//! - a named facet's values (`progress`, `status`, `media_kind`, `kind`,
//!   `match`) are names it has;
//! - no more than [`MAX_WORKS_FILTER_VALUES`] values are left once repeats
//!   within a facet are dropped, where a `genre` counts once more for each
//!   `,`, `;`, `|` or `>` in it.
//!
//! The same text is also read as the taste's part of a store search
//! (`GET /api/discover/search`, [`ByTaste::parse`]): what comes before its
//! first line break as `sort`, the rest as `min_match`, and a text with no
//! line break as `min_match` alone. `for_you` alone orders by the taste;
//! `min_match` is refused unless it is blank, `60` or `80`.
//!
//! The filters are checked against this file's own reading of the text,
//! key by key as untyped JSON. Refused text is `Invalid`, never another
//! error.

use bookclerk_library::{
    parse_works_filters, AcquireStatus, ByTaste, LibraryError, ListeningStage, MatchFloor,
    WorksFilters, MAX_WORKS_FILTER_VALUES, MAX_WORKS_FILTER_VALUE_BYTES,
};
use bookclerk_resolve::{MediaKind, WorkKind};
use serde_json::Value;

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The query value, percent-decoded. Bytes that are not UTF-8
///   are skipped: the route's query reader never passes them on.
///
/// # Returns
///
/// True when the text was accepted as `filters`.
///
/// # Panics
///
/// When the parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    check_by_taste(text);
    let got = parse_works_filters(text);
    let Some(want) = expected(text) else {
        assert!(
            matches!(got, Err(LibraryError::Invalid(_))),
            "{text:?}: {got:?}"
        );
        return false;
    };
    let filters = got.unwrap_or_else(|err| panic!("{text:?} refused: {err:?}"));
    assert_eq!(filters, want, "{text:?}");
    // Tags, progress and the taste are the caller's own; every facet named
    // makes one filter but the match, which is a floor instead, and none
    // makes one that lets everything through unasked.
    assert_eq!(
        filters.is_personal(),
        !(want.tag.is_empty() && want.progress.is_empty() && want.taste_match.is_empty()),
        "{text:?}"
    );
    assert_eq!(
        filters.page_filters(Some(1)).is_empty(),
        filters.values() == want.taste_match.len(),
        "{text:?}"
    );
    let lowest = want.taste_match.iter().map(|floor| floor.percent()).min();
    assert_eq!(
        filters.match_floor().map(MatchFloor::percent),
        lowest,
        "{text:?}"
    );
    true
}

/// Reads `text` as the `sort` and `min_match` of a store search.
fn check_by_taste(text: &str) {
    let (sort, min_match) = match text.split_once('\n') {
        Some((sort, min_match)) => (Some(sort), min_match),
        None => (None, text),
    };
    let bare = |value: &str| value.trim_matches(char::is_whitespace).to_string();
    let name = bare(min_match);
    let got = ByTaste::parse(sort, Some(min_match));
    if !name.is_empty() && floor(&name).is_none() {
        assert!(
            matches!(got, Err(LibraryError::Invalid(_))),
            "{text:?}: {got:?}"
        );
        return;
    }
    let order = sort.is_some_and(|sort| bare(sort) == "for_you");
    let want = ByTaste {
        order,
        floor: floor(&name),
    };
    let got = got.unwrap_or_else(|err| panic!("{text:?} refused: {err:?}"));
    assert_eq!(got, want, "{text:?}");
    assert_eq!(got.needs_all(), order || !name.is_empty(), "{text:?}");
    // A search that does not name a least match filters by none.
    let unnamed = ByTaste { order, floor: None };
    assert!(
        matches!(ByTaste::parse(sort, None), Ok(got) if got == unnamed),
        "{text:?}"
    );
}

/// A list of strings, repeats dropped after `read`, which refuses with
/// `None`.
fn list<T: PartialEq>(value: &Value, read: impl Fn(&str) -> Option<T>) -> Option<Vec<T>> {
    let mut out = Vec::new();
    for item in value.as_array()? {
        let item = read(item.as_str()?)?;
        if !out.contains(&item) {
            out.push(item);
        }
    }
    Some(out)
}

/// A text facet's value.
fn text_value(raw: &str, blank: bool) -> Option<String> {
    let text = raw.trim_matches(char::is_whitespace);
    (text.len() <= MAX_WORKS_FILTER_VALUE_BYTES && (blank || !text.is_empty()))
        .then(|| text.to_string())
}

/// A stage by the name the documentation gives it.
fn stage(name: &str) -> Option<ListeningStage> {
    match name {
        "listening" => Some(ListeningStage::Listening),
        "not_started" => Some(ListeningStage::NotStarted),
        "finished" => Some(ListeningStage::Finished),
        "not_finished" => Some(ListeningStage::NotFinished),
        _ => None,
    }
}

/// An acquire state by the name the documentation gives it.
fn status(name: &str) -> Option<AcquireStatus> {
    match name {
        "not_acquired" => Some(AcquireStatus::NotAcquired),
        "queued" => Some(AcquireStatus::Queued),
        "downloading" => Some(AcquireStatus::Downloading),
        "acquired" => Some(AcquireStatus::Acquired),
        "error" => Some(AcquireStatus::Error),
        _ => None,
    }
}

/// A media kind by the name the documentation gives it.
fn media(name: &str) -> Option<MediaKind> {
    match name {
        "audio" => Some(MediaKind::Audio),
        "ebook" => Some(MediaKind::Ebook),
        "print" => Some(MediaKind::Print),
        _ => None,
    }
}

/// A kind of work by the name the documentation gives it.
fn kind(name: &str) -> Option<WorkKind> {
    match name {
        "book" => Some(WorkKind::Book),
        "podcast" => Some(WorkKind::Podcast),
        _ => None,
    }
}

/// A least match by the percent the documentation gives it.
fn floor(name: &str) -> Option<MatchFloor> {
    match name {
        "60" => Some(MatchFloor::Good),
        "80" => Some(MatchFloor::Strong),
        _ => None,
    }
}

/// The filters the documented rule reads from `text`; `None` when it must
/// be refused.
fn expected(text: &str) -> Option<WorksFilters> {
    let entries = object(text)?;
    let mut seen: Vec<&str> = Vec::new();
    let mut filters = WorksFilters::default();
    let mut values = 0_usize;
    for (key, value) in &entries {
        if seen.contains(&key.as_str()) {
            return None;
        }
        seen.push(key);
        let texts = |blank| list(value, |raw| text_value(raw, blank));
        let into = match key.as_str() {
            "progress" => {
                filters.progress = list(value, stage)?;
                values += filters.progress.len();
                continue;
            }
            "status" => {
                filters.status = list(value, status)?;
                values += filters.status.len();
                continue;
            }
            "media_kind" => {
                filters.media_kind = list(value, media)?;
                values += filters.media_kind.len();
                continue;
            }
            "kind" => {
                filters.kind = list(value, kind)?;
                values += filters.kind.len();
                continue;
            }
            "match" => {
                filters.taste_match = list(value, floor)?;
                values += filters.taste_match.len();
                continue;
            }
            "author" => &mut filters.author,
            "narrator" => &mut filters.narrator,
            "series" => &mut filters.series,
            "genre" => &mut filters.genre,
            "publisher" => &mut filters.publisher,
            "source" => &mut filters.source,
            "tag" => &mut filters.tag,
            "library_tag" => &mut filters.library_tag,
            "collection" => &mut filters.collection,
            _ => return None,
        };
        *into = texts(key == "series")?;
        values += into.len();
        if key == "genre" {
            values += into
                .iter()
                .flat_map(|genre| genre.bytes())
                .filter(|byte| b",;|>".contains(byte))
                .count();
        }
    }
    (values <= MAX_WORKS_FILTER_VALUES).then_some(filters)
}

/// The entries of text that is one JSON object, in the order written,
/// repeats kept; `None` for any other text.
fn object(text: &str) -> Option<Vec<(String, Value)>> {
    /// Collects an object's entries in the order written.
    struct Entries;

    impl<'de> serde::de::Visitor<'de> for Entries {
        type Value = Vec<(String, Value)>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(entry) = map.next_entry::<String, Value>()? {
                out.push(entry);
            }
            Ok(out)
        }
    }

    use serde::Deserializer as _;
    let mut de = serde_json::Deserializer::from_str(text);
    let entries = de.deserialize_map(Entries).ok()?;
    de.end().ok()?;
    Some(entries)
}
