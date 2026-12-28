//! Shared oracle for the `audible_library_item` fuzz target and the
//! `bookclerk-plugin-source-audible` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one item of an Audible library answer, as JSON. The host
//! joins the people of a library by the contributor ids a scan sends, so an
//! id on the wrong name would make two authors one.
//!
//! The invariants, checked against a walk of `serde_json`'s own `Value`
//! rather than the plugin's mapping:
//!
//! - reading never panics, and an item becomes a book exactly when it has a
//!   string `asin` and a string `title` that is not blank;
//! - the book keeps the item's ASIN as its product id;
//! - its credits are exactly the `authors` and then the `narrators` entries
//!   with a string `name` that is not blank, in order, each as its trimmed
//!   name and role;
//! - a credit has a contributor id exactly when its own entry has a string
//!   `asin` that, trimmed and upper-cased, is ten ASCII letters or digits,
//!   and it is that one;
//! - reading the same item twice gives the same book.

use bookclerk_plugin_source_audible::item_to_scan_book;
use bookclerk_storefront::records::CreditRole;
use serde_json::Value;

/// Largest input worth reading; a real item is about 10 KiB.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// A credit as the oracle compares it: name, role and contributor id.
type Person = (String, CreditRole, Option<String>);

/// The credits the entries of `field` must yield, restated.
fn expected_people(item: &Value, field: &str, role: CreditRole) -> Vec<Person> {
    let mut people = Vec::new();
    for entry in item
        .get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        let asin = entry
            .get("asin")
            .and_then(Value::as_str)
            .map(|asin| asin.trim().to_ascii_uppercase())
            .filter(|asin| asin.len() == 10 && asin.bytes().all(|b| b.is_ascii_alphanumeric()));
        people.push((name.trim().to_owned(), role, asin));
    }
    people
}

/// Checks one input against every invariant.
///
/// # Returns
///
/// How many contributor ids the book carries, so the replay test can tell
/// that the checks on them ran.
///
/// # Panics
///
/// Panics when the plugin breaks an invariant.
pub fn check(data: &[u8]) -> usize {
    let Ok(item) = serde_json::from_slice::<Value>(data) else {
        return 0;
    };
    let text = |key: &str| item.get(key).and_then(Value::as_str);
    let book = item_to_scan_book(&item, "acct", "us");
    assert_eq!(
        book.is_some(),
        text("asin").is_some() && text("title").is_some_and(|t| !t.trim().is_empty()),
        "an item is a book exactly with an ASIN and a title"
    );
    let Some(book) = book else {
        return 0;
    };
    assert_eq!(Some(book.product_id.as_str()), text("asin"));
    let people: Vec<Person> = book
        .credits
        .iter()
        .map(|c| (c.name.clone(), c.role, c.store_contributor_id.clone()))
        .collect();
    let mut expected = expected_people(&item, "authors", CreditRole::Author);
    expected.extend(expected_people(&item, "narrators", CreditRole::Narrator));
    assert_eq!(people, expected, "each person keeps their own id");
    assert_eq!(
        format!("{:?}", item_to_scan_book(&item, "acct", "us")),
        format!("{:?}", Some(&book)),
        "reading is repeatable"
    );
    people.iter().filter(|(_, _, id)| id.is_some()).count()
}
