//! Reference grammar for the Library's browser search and expected memberships.
//! A NUL after the query introduces up to two editions with six NUL-separated
//! fields each. In its absence the input controls the query alone.

use std::ops::Range;
use std::sync::LazyLock;

use bookclerk_library::control_plane::{
    WindowEntry, WindowEntryEdition, WindowSearch, WindowSnapshot,
};
use bookclerk_library::WorkSort;
use bookclerk_node_proto::{Availability, CatalogMetadata, LookupEdition};
use regex::Regex;

/// The ECMAScript whitespace set used by the browser's search expression and trim.
const SPACE: &str = r"\x09-\x0d\x20\u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// The browser expression, with ASCII word characters and ECMAScript whitespace.
// The pattern is a fixed literal, so compiling it cannot fail.
#[allow(clippy::expect_used)]
static TERMS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?:([A-Za-z0-9_]+):)?(?:"([^"]*)"|([^{SPACE}]+))"#
    ))
    .expect("fixed linked-search grammar")
});

/// JavaScript trim on either end of a captured term, including a quoted phrase.
// The pattern is a fixed literal, so compiling it cannot fail.
#[allow(clippy::expect_used)]
static TRIM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"\A[{SPACE}]+|[{SPACE}]+\z")).expect("fixed search whitespace")
});

/// Title, subtitle, author, narrator, series and product ID, in that order.
type Edition<'a> = [&'a str; 6];

/// Which columns to search and the lowercase substring sought within them.
type Term = (Range<usize>, String);

/// Tokenizes a query via the browser's regex grammar. A field outside the
/// six names leaves the entire token, minus quotation marks, as ordinary text.
// The grammar's two alternatives guarantee group 2 or group 3 matched.
#[allow(clippy::expect_used)]
fn reference_terms(query: &str) -> Vec<Term> {
    TERMS
        .captures_iter(query)
        .filter_map(|cap| {
            let field = cap.get(1).map(|m| m.as_str().to_ascii_lowercase());
            let text = cap
                .get(2)
                .or_else(|| cap.get(3))
                .expect("a phrase or a word")
                .as_str();
            let folded = TRIM.replace_all(text, "").to_lowercase();
            let (columns, folded) = match field.as_deref() {
                None => (0..5, folded),
                Some("title") => (0..2, folded),
                Some("author") => (2..3, folded),
                Some("narrator") => (3..4, folded),
                Some("series") => (4..5, folded),
                Some("asin" | "isbn") => (5..6, folded),
                Some(_) => {
                    let literal = cap[0].to_lowercase().replace('"', "");
                    (0..5, TRIM.replace_all(&literal, "").into_owned())
                }
            };
            (!folded.is_empty()).then_some((columns, folded))
        })
        .collect()
}

/// Four reference works include missing fields, an empty entry and a work
/// whose terms can match different editions. The input can add a fifth work.
fn inventory(extra: Option<&str>) -> Vec<Vec<Edition<'_>>> {
    let mut works = vec![
        vec![
            [
                "Night Sky",
                "A Field Guide",
                "Ada Gale",
                "",
                "Orbit",
                "ASIN-001",
            ],
            ["Far Side", "", "", "Sam Reed", "Études", "ISBN-002"],
        ],
        vec![[
            "Rain", "Open Sky", "Sam Reed", "Ada Gale", "Atlas", "AB-789",
        ]],
        vec![["Unknown:Deep Space", "", "Díaz", "", "", "SKU-007"]],
        Vec::new(),
    ];
    if let Some(raw) = extra {
        let values: Vec<_> = raw.split('\0').take(12).collect();
        works.push(
            values
                .chunks(6)
                .map(|fields| {
                    let mut edition = [""; 6];
                    edition[..fields.len()].copy_from_slice(fields);
                    edition
                })
                .collect(),
        );
    }
    works
}

/// Projects a plain fixture into the public types used by WindowSearch. The
/// metadata's ASIN and ISBN deliberately differ from the exposed product ID.
fn window_entry(index: usize, editions: &[Edition<'_>]) -> WindowEntry {
    let optional = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    let key = index.to_string();
    WindowEntry {
        key: key.clone(),
        work_id: None,
        editions: editions
            .iter()
            .map(
                |[title, subtitle, author, narrator, series, product]| WindowEntryEdition {
                    parent_library_id: "other".into(),
                    owner_origin: "https://other.example".into(),
                    yours: true,
                    copy: None,
                    work_ref: key.clone(),
                    edition: LookupEdition {
                        store: "shop".into(),
                        marketplace: "us".into(),
                        product_id: (*product).into(),
                        availability: Availability::Owned,
                        formats: Vec::new(),
                        metadata: CatalogMetadata {
                            title: (*title).into(),
                            subtitle: optional(subtitle),
                            authors: optional(author),
                            narrators: optional(narrator),
                            series: optional(series),
                            asin: Some("metadata-only-asin".into()),
                            isbn: Some("metadata-only-isbn".into()),
                            ..Default::default()
                        },
                    },
                },
            )
            .collect(),
    }
}

/// Checks that each returned work contains every term in the eligible columns
/// across its editions, then walks one-result pages to verify the same set
/// reaches a caller. The returned bitmask identifies the matching fixture works.
pub(super) fn check(input: &[u8]) -> u8 {
    let input = String::from_utf8_lossy(input);
    if let Some((query, fields)) = input.split_once('\0') {
        // A NUL can also arrive in q as %00. Exercise the complete query as
        // well as the same bytes interpreted as the mutable-edition fixture.
        check_query(&input, None);
        check_query(query, Some(fields))
    } else {
        check_query(&input, None)
    }
}

/// Compares the public search API and page traversal against the model.
// The oracle feeds its own continuations and numeric fixture keys back in.
#[allow(clippy::expect_used)]
fn check_query(query: &str, extra: Option<&str>) -> u8 {
    let works = inventory(extra);
    let terms = reference_terms(query);
    let search = WindowSearch::parse(query);
    let mut expected = 0;
    let mut entries = Vec::new();
    for (index, editions) in works.iter().enumerate() {
        let accepted = terms.iter().all(|(columns, needle)| {
            editions
                .iter()
                .flat_map(|edition| &edition[columns.clone()])
                .any(|cell| cell.to_lowercase().contains(needle))
        });
        let entry = window_entry(index, editions);
        assert_eq!(
            search.matches(&entry),
            accepted,
            "query {query:?}, work {index}"
        );
        if accepted {
            expected |= 1 << index;
        }
        entries.push(entry);
    }
    let snapshot = WindowSnapshot::from_entries(1, entries);
    let mut actual = 0;
    let mut cursor = None;
    loop {
        let (page, next) = snapshot
            .page(WorkSort::Title, cursor.as_deref(), 1, |entry| {
                search.matches(entry)
            })
            .expect("a continuation issued by this search page");
        for entry in &page {
            let index = entry.key.parse::<usize>().expect("fixture work index");
            let bit = 1u8 << index;
            assert_eq!(actual & bit, 0, "repeated search result");
            actual |= bit;
        }
        if next.is_none() {
            break;
        }
        assert_eq!(page.len(), 1, "a nonfinal search page must advance");
        cursor = next;
    }
    assert_eq!(actual, expected, "filtered pages for {query:?}");
    actual
}
