//! Shared oracle for the `audible_catalog` fuzz target and the
//! `bookclerk-audible-catalog` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one answer from Audible's public catalog, as the store sends
//! it to the `audible` guest's Discover search and expansion and to host
//! enrichment. The first byte picks the list: an even byte reads `products`
//! (a search), an odd byte `similar_products` (a title's similar titles).
//! The rest is the body.
//!
//! The invariants, checked against a walk of `serde_json`'s own `Value`
//! rather than the crate's mapping:
//!
//! - parsing never panics, and accepts exactly the bodies that are JSON;
//! - an accepted answer whose list is missing or not an array has no titles;
//! - otherwise the titles are exactly the list's rows that are objects with a
//!   non-empty string `asin` and are neither podcasts nor series placeholders
//!   (a "Series Advisor Placeholder" publisher, or a release or issue year of
//!   2199 or later), in order, each keeping its row's ASIN;
//! - a title's genres are exactly the trimmed, non-blank rung names of its
//!   row's `category_ladders`, first spelling of each kept (case-insensitive),
//!   joined with `; `, and absent when there are none: nothing else in the
//!   row (such as `thesaurus_subject_keywords`, Audible's internal
//!   merchandising flags) ever becomes a genre;
//! - a title's ISBN is the row's string `isbn` without hyphens and spaces,
//!   upper-cased, when that is thirteen digits or nine digits and a digit
//!   or `X`, and absent otherwise;
//! - a title's author ASINs are exactly the row's `authors` entries with a
//!   non-blank string `name` and a string `asin` that, trimmed and
//!   upper-cased, is ten ASCII letters or digits, in order, each as its
//!   trimmed name and upper-cased ASIN;
//! - parsing the same body twice gives the same titles.

use bookclerk_audible_catalog::{parse_catalog_products, CatalogList, CatalogProduct};
use serde_json::Value;

/// The genres a row must yield, restated from the catalog's ladder shape.
fn expected_genres(row: &Value) -> Option<String> {
    let mut names: Vec<String> = Vec::new();
    let ladders = row.get("category_ladders").and_then(Value::as_array);
    for ladder in ladders.into_iter().flatten() {
        let rungs = match ladder {
            Value::Object(obj) => obj.get("ladder").and_then(Value::as_array),
            Value::Array(rungs) => Some(rungs),
            _ => None,
        };
        for rung in rungs.into_iter().flatten() {
            let Some(name) = rung.get("name").and_then(Value::as_str) else {
                continue;
            };
            let name = name.trim();
            if !name.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                names.push(name.to_string());
            }
        }
    }
    (!names.is_empty()).then(|| names.join("; "))
}

/// The top-level genre of each of a row's ladders, restated: the first
/// rung's trimmed, non-empty name, each once (case-insensitive), in ladder
/// order. A ladder whose first rung has no such name adds none.
fn expected_roots(row: &Value) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    let ladders = row.get("category_ladders").and_then(Value::as_array);
    for ladder in ladders.into_iter().flatten() {
        let first = match ladder {
            Value::Object(obj) => obj
                .get("ladder")
                .and_then(Value::as_array)
                .and_then(|r| r.first()),
            Value::Array(rungs) => rungs.first(),
            _ => None,
        };
        let Some(name) = first.and_then(|r| r.get("name")).and_then(Value::as_str) else {
            continue;
        };
        let name = name.trim();
        if !name.is_empty() && !roots.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            roots.push(name.to_string());
        }
    }
    roots
}

/// Whether a row is a podcast show or episode, restated from the catalog's
/// `content_type` and `content_delivery_type` values (case-insensitive; a
/// missing or non-string value is no kind).
fn is_podcast(row: &Value) -> bool {
    let kind = |key: &str| {
        row.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let content = kind("content_type");
    let delivery = kind("content_delivery_type");
    [
        "podcast",
        "podcastepisode",
        "episode",
        "parent",
        "podcastparent",
        "podcast_parent",
        "season",
    ]
    .contains(&content.as_str())
        || ["podcastparent", "podcastepisode", "episode"].contains(&delivery.as_str())
}

/// The abridged flag a row's `format_type` names: exactly `abridged` or
/// `unabridged`, ignoring case and surrounding whitespace.
fn expected_abridged(row: &Value) -> Option<bool> {
    let format = row.get("format_type")?.as_str()?;
    if format.trim().eq_ignore_ascii_case("abridged") {
        Some(true)
    } else if format.trim().eq_ignore_ascii_case("unabridged") {
        Some(false)
    } else {
        None
    }
}

/// The ISBN a row's `isbn` names, restated: hyphens and spaces dropped,
/// upper-cased, then exactly thirteen ASCII digits, or nine ASCII digits
/// followed by a digit or `X`.
fn expected_isbn(row: &Value) -> Option<String> {
    let compact: String = row
        .get("isbn")?
        .as_str()?
        .chars()
        .filter(|c| *c != '-' && *c != ' ')
        .collect::<String>()
        .to_ascii_uppercase();
    let bytes = compact.as_bytes();
    let ok = match bytes.len() {
        13 => bytes.iter().all(u8::is_ascii_digit),
        10 => {
            bytes[..9].iter().all(u8::is_ascii_digit)
                && (bytes[9].is_ascii_digit() || bytes[9] == b'X')
        }
        _ => false,
    };
    ok.then_some(compact)
}

/// The `(name, ASIN)` pairs a row's `authors` must yield, restated: each
/// object entry with a string `name` that is not blank once trimmed and a
/// string `asin` that, trimmed and upper-cased, is ten ASCII letters or
/// digits, in the list's order, keeping the trimmed name.
fn expected_author_asins(row: &Value) -> Vec<(String, String)> {
    let Some(people) = row.get("authors").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut pairs = Vec::new();
    for person in people {
        let (Some(name), Some(asin)) = (
            person.get("name").and_then(Value::as_str),
            person.get("asin").and_then(Value::as_str),
        ) else {
            continue;
        };
        let name = name.trim();
        let asin = asin.trim().to_ascii_uppercase();
        let valid = asin.len() == 10 && asin.bytes().all(|b| b.is_ascii_alphanumeric());
        if !name.is_empty() && valid {
            pairs.push((name.to_owned(), asin));
        }
    }
    pairs
}

/// The ASIN of a row that must become a title, or `None` when it is skipped.
fn expected_asin(row: &Value) -> Option<&str> {
    if !row.is_object() || is_podcast(row) || is_placeholder(row) {
        return None;
    }
    row.get("asin")
        .and_then(Value::as_str)
        .filter(|a| !a.is_empty())
}

/// Whether a row is one of Audible's series placeholders, restated: its
/// string `publisher_name` names a "Series Advisor Placeholder" (any case),
/// or its string `release_date` or `issue_date`, trimmed, starts with four
/// ASCII digits that read 2199 or later.
fn is_placeholder(row: &Value) -> bool {
    let publisher = row
        .get("publisher_name")
        .and_then(Value::as_str)
        .is_some_and(|p| p.to_lowercase().contains("series advisor placeholder"));
    let far_future = ["release_date", "issue_date"].iter().any(|key| {
        row.get(*key).and_then(Value::as_str).is_some_and(|date| {
            let digits = date.trim().as_bytes();
            digits.len() >= 4
                && digits[..4].iter().all(u8::is_ascii_digit)
                && digits[..4]
                    .iter()
                    .fold(0u32, |year, d| year * 10 + u32::from(d - b'0'))
                    >= 2199
        })
    });
    publisher || far_future
}

/// Checks one input against every invariant.
///
/// # Panics
///
/// Panics when the parser breaks an invariant.
pub fn check(data: &[u8]) {
    let Some((&selector, body)) = data.split_first() else {
        return;
    };
    let list = if selector % 2 == 0 {
        CatalogList::Products
    } else {
        CatalogList::SimilarProducts
    };
    let parsed = parse_catalog_products(body, list);
    let value = serde_json::from_slice::<Value>(body);
    let (titles, value) = match (parsed, value) {
        (Ok(titles), Ok(value)) => (titles, value),
        (Err(_), Err(_)) => return,
        (Ok(_), Err(err)) => panic!("accepted a body that is not JSON: {err}"),
        (Err(err), Ok(_)) => panic!("refused a JSON body: {err}"),
    };
    // The documented key of each list, written out rather than read from
    // `CatalogList::key`, so a wrong key in the crate is caught.
    let key = if selector % 2 == 0 {
        "products"
    } else {
        "similar_products"
    };
    let rows: Vec<&Value> = value
        .get(key)
        .and_then(Value::as_array)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default();
    let expected: Vec<(&Value, &str, Option<String>, Vec<String>)> = rows
        .into_iter()
        .filter_map(|row| {
            expected_asin(row).map(|asin| (row, asin, expected_genres(row), expected_roots(row)))
        })
        .collect();
    assert_eq!(
        titles.len(),
        expected.len(),
        "kept {} titles of {} rows",
        titles.len(),
        expected.len()
    );
    for (title, (row, asin, genres, roots)) in titles.iter().zip(&expected) {
        check_title(title, asin, genres.as_deref(), roots);
        assert_eq!(
            title.is_abridged,
            expected_abridged(row),
            "abridged flag is not the row's format_type"
        );
        assert_eq!(title.isbn, expected_isbn(row), "ISBN is not the row's isbn");
        assert_eq!(
            title.author_asins,
            expected_author_asins(row),
            "author ASINs are not the row's named, valid authors"
        );
    }
    // Compared through `Debug`: a rating of NaN (`"NaN"` parses as one) is
    // not equal to itself under `PartialEq`, but prints the same both times.
    let again = parse_catalog_products(body, list).unwrap_or_default();
    assert_eq!(
        format!("{titles:?}"),
        format!("{again:?}"),
        "parsing twice differs"
    );
}

/// Checks one title against the row it came from.
fn check_title(title: &CatalogProduct, asin: &str, genres: Option<&str>, roots: &[String]) {
    assert_eq!(title.asin, asin, "ASIN differs from the row");
    assert_eq!(
        title.categories.as_deref(),
        genres,
        "genres are not the row's ladder names"
    );
    assert_eq!(
        title.genre_roots, roots,
        "top-level genres are not the row's first rungs"
    );
}
