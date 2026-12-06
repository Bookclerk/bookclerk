//! Shared oracle for the `audible_series` fuzz target and the
//! `bookclerk-audible-catalog` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the body of Audible's catalog reply for a series product
//! (`/1.0/catalog/products/{series asin}` with `relationships`), which the
//! `audible` guest's `listSeries` turns into the books (and their series
//! positions) the catalog fill pools.
//!
//! The invariants, checked against a walk of `serde_json`'s own `Value`
//! rather than the crate's mapping:
//!
//! - parsing never panics;
//! - the series' books are exactly the `product.relationships` entries that
//!   are objects with `relationship_to_product` `child` and
//!   `relationship_type` `series`, whose `asin` trimmed and upper-cased is
//!   ten ASCII letters or digits, ordered by their `sort` (a string or
//!   integer that reads as a finite number; entries without one come last),
//!   ties kept in reply order, and each ASIN kept once (its first place);
//! - each book's position is its entry's trimmed, non-empty `sequence`
//!   string or its integer `sequence`, and absent otherwise;
//! - there is no series exactly when no entry qualifies;
//! - the title is the product's trimmed, non-empty string `title`, and the
//!   description its trimmed, non-empty `publisher_summary`, else its
//!   `merchandising_summary`;
//! - parsing the same body twice gives the same series.

use bookclerk_audible_catalog::parse_series_listing;
use serde_json::Value;

/// A field read as text the way the reply carries positions: a trimmed,
/// non-empty string or an integer written out.
fn field_text(entry: &Value, key: &str) -> Option<String> {
    match entry.get(key)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) if n.is_i64() => n.as_i64().map(|n| n.to_string()),
        _ => None,
    }
}

/// A product field that must be a trimmed, non-empty string.
fn product_text(product: &Value, key: &str) -> Option<String> {
    let text = product.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The ASIN of a qualifying entry, restated: ten ASCII letters or digits
/// after trimming, upper-cased.
fn entry_asin(entry: &Value) -> Option<String> {
    let asin = entry.get("asin")?.as_str()?.trim().to_ascii_uppercase();
    (asin.chars().count() == 10 && asin.chars().all(|c| c.is_ascii_alphanumeric())).then_some(asin)
}

/// The books a product must yield, in order, with their positions.
fn expected_books(product: &Value) -> Vec<(String, Option<String>)> {
    let Some(entries) = product.get("relationships").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut ranked: Vec<(Option<f64>, String, Option<String>)> = Vec::new();
    for entry in entries {
        let is = |key: &str, want: &str| entry.get(key).and_then(Value::as_str) == Some(want);
        if !(is("relationship_to_product", "child") && is("relationship_type", "series")) {
            continue;
        }
        let Some(asin) = entry_asin(entry) else {
            continue;
        };
        let sort = field_text(entry, "sort")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|n| n.is_finite());
        ranked.push((sort, asin, field_text(entry, "sequence")));
    }
    // A stable sort keeps reply order among equal keys; unsorted entries
    // go last.
    ranked.sort_by(|a, b| match (a.0, b.0) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    let mut books: Vec<(String, Option<String>)> = Vec::new();
    for (_, asin, sequence) in ranked {
        if !books.iter().any(|(seen, _)| *seen == asin) {
            books.push((asin, sequence));
        }
    }
    books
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
    let Some(product) = reply.get("product") else {
        return;
    };
    let parsed = parse_series_listing(product);
    let books = expected_books(product);
    let Some(series) = parsed.clone() else {
        assert!(
            books.is_empty(),
            "no series from {} qualifying books",
            books.len()
        );
        return;
    };
    assert_eq!(series.books, books, "books are not the series' children");
    assert_eq!(
        series.title,
        product_text(product, "title"),
        "title differs"
    );
    assert_eq!(
        series.description,
        product_text(product, "publisher_summary")
            .or_else(|| product_text(product, "merchandising_summary")),
        "description differs"
    );
    assert_eq!(
        parse_series_listing(product),
        parsed,
        "parsing twice differs"
    );
}
