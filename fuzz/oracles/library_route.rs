//! Shared oracle for the `library_route` fuzz target and the
//! `bookclerk-workerd` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `POST /library/<op>` or `POST /discover/<op>` call a
//! workerd isolate sends on the granted reverse channel: the first byte
//! picks the path (`0` to `12` index `LIBRARY_ROUTE_PATHS`; anything else is
//! a path the route does not serve) and the rest is the JSON body.
//! [`parse_library_call`] must:
//!
//! - never panic;
//! - refuse an unknown path with `not_found`, and nothing else with it;
//! - fail with nothing but `invalid_params` and `invalid_cursor`, and refuse
//!   a body that is not a JSON object;
//! - accept only calls inside the ABI rules, restated here over the JSON the
//!   isolate sent rather than the decoded call: a patron named one way, one
//!   book named one way, matched books with titles, and ids, words, pages
//!   and the books' text within bounds;
//! - parse what it accepts the same way again after the call is written back
//!   out in the route's JSON form.

use bookclerk_plugin_abi::{
    PluginErrorCode, MAX_ACTIVITY_CURSOR_BYTES, MAX_ACTIVITY_ID_BYTES, MAX_ACTIVITY_PAGE,
    MAX_MATCH_BOOKS, MAX_MATCH_TEXT_BYTES, MAX_OFFER_BOOKS, MAX_SEARCH_TEXT_BYTES,
    MAX_STORE_BOOK_PAGE,
};
use bookclerk_workerd::granted_library::{
    parse_library_call, LibraryCall, RoutePatron, LIBRARY_ROUTE_PATHS,
};
use serde_json::{Map, Value};

/// An ABI limit as a length.
fn cap(max: u32) -> usize {
    usize::try_from(max).unwrap_or(usize::MAX)
}

/// A text field that was sent: absent, null and empty mean the same.
fn sent<'a>(fields: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    match fields.get(name) {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.as_str()).filter(|text| !text.is_empty()),
        Some(other) => panic!("accepted {name} as {other}"),
    }
}

/// The patron id rule, restated: the decimal form of a positive `i64`.
fn patron_ok(id: &str) -> bool {
    id.parse::<i64>()
        .is_ok_and(|patron| patron > 0 && patron.to_string() == id)
}

/// The identifier rule, restated.
fn id_ok(id: &str) -> bool {
    (1..=cap(MAX_ACTIVITY_ID_BYTES)).contains(&id.len())
        && id.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// The fields of a [`BookRef`](bookclerk_plugin_abi::BookRef), in the
/// schema's order.
const BOOK_REF: [&str; 6] = [
    "workId",
    "editionId",
    "productId",
    "pluginKey",
    "asin",
    "isbn",
];

/// The fields of a [`MatchBook`](bookclerk_plugin_abi::MatchBook), in the
/// schema's order.
const MATCH_BOOK: [&str; 7] = [
    "asin",
    "isbn",
    "title",
    "authors",
    "series",
    "genres",
    "description",
];

/// A book's fields by name. The JSON form also allows an array of them in the
/// order of `names`.
fn book_fields(book: &Value, names: &[&str]) -> Option<Map<String, Value>> {
    match book {
        Value::Object(book) => Some(book.clone()),
        Value::Array(values) if values.len() <= names.len() => Some(
            names
                .iter()
                .map(|name| (*name).to_string())
                .zip(values.iter().cloned())
                .collect(),
        ),
        _ => None,
    }
}

/// The book rule, restated: exactly one name, and a store only for a
/// product id.
fn book_ok(fields: &Map<String, Value>) -> bool {
    let book = fields.get("book");
    let Some(book) = book.and_then(|book| book_fields(book, &BOOK_REF)) else {
        return false;
    };
    let book = &book;
    let names: Vec<&str> = ["workId", "editionId", "productId", "asin", "isbn"]
        .into_iter()
        .filter_map(|name| sent(book, name))
        .collect();
    let store_ok = sent(book, "pluginKey")
        .is_none_or(|store| id_ok(store) && sent(book, "productId").is_some());
    names.len() == 1 && id_ok(names[0]) && store_ok
}

/// The rule for matched books, restated: some, not too many, each with a
/// title and sound ids, and together no more text than allowed. A radar
/// request can only name a single book and up to six axes.
fn matched_ok(fields: &Map<String, Value>) -> bool {
    let Some(Value::Array(books)) = fields.get("books") else {
        return false;
    };
    match fields.get("radarLimit") {
        None | Some(Value::Null) => {}
        Some(n) if books.len() == 1 && matches!(n.as_u64(), Some(1..=6)) => {}
        _ => return false,
    }
    let most = match fields.get("withOffers") {
        Some(Value::Bool(true)) => MAX_OFFER_BOOKS,
        _ => MAX_MATCH_BOOKS,
    };
    let mut bytes = 0;
    let each = books.iter().all(|book| {
        let Some(book) = book_fields(book, &MATCH_BOOK) else {
            return false;
        };
        bytes += ["title", "authors", "series", "genres", "description"]
            .into_iter()
            .filter_map(|name| sent(&book, name))
            .map(str::len)
            .sum::<usize>();
        sent(&book, "title").is_some_and(|title| !title.trim().is_empty())
            && sent(&book, "asin").is_none_or(id_ok)
            && sent(&book, "isbn").is_none_or(id_ok)
    });
    each && (1..=cap(most)).contains(&books.len()) && bytes <= cap(MAX_MATCH_TEXT_BYTES)
}

/// The rule for words, restated.
fn words_ok(text: &str) -> bool {
    text.len() <= cap(MAX_SEARCH_TEXT_BYTES) && !text.chars().any(char::is_control)
}

/// The page rule, restated: a cursor in visible ASCII, and a limit.
fn page_ok(fields: &Map<String, Value>, most: u32) -> bool {
    let cursor = sent(fields, "cursor").is_none_or(|text| {
        text.len() <= cap(MAX_ACTIVITY_CURSOR_BYTES)
            && text.bytes().all(|b| (0x21..=0x7e).contains(&b))
    });
    let limit = match fields.get("limit") {
        None | Some(Value::Null) => true,
        Some(limit) => limit.as_u64().is_some_and(|limit| limit <= u64::from(most)),
    };
    cursor && limit
}

/// The digest rule, restated: a SHA-256 in lowercase hex.
fn digest_ok(digest: &str) -> bool {
    digest.len() == 64 && digest.chars().all(|c| "0123456789abcdef".contains(c))
}

/// Writes an accepted call back out as its route JSON body.
fn route_body(call: &LibraryCall) -> Vec<u8> {
    let encoded = match call {
        LibraryCall::Search(params) => serde_json::to_vec(params),
        LibraryCall::Get(params) => serde_json::to_vec(params),
        LibraryCall::Names(params) => serde_json::to_vec(params),
        LibraryCall::Downloads(params) => serde_json::to_vec(params),
        LibraryCall::Request(params) => serde_json::to_vec(params),
        LibraryCall::Holdings(params) => serde_json::to_vec(params),
        LibraryCall::Stores(params) => serde_json::to_vec(params),
        LibraryCall::Shelves(patron) => serde_json::to_vec(&RoutePatron {
            patron_id: patron.clone(),
        }),
        LibraryCall::Shelf(params) => serde_json::to_vec(params),
        LibraryCall::Fingerprints(params) => serde_json::to_vec(params),
        LibraryCall::Fingerprint(params) => serde_json::to_vec(params),
        LibraryCall::Listings(params) => serde_json::to_vec(params),
        LibraryCall::Matches(params) => serde_json::to_vec(params),
    };
    match encoded {
        Ok(bytes) => bytes,
        Err(err) => panic!("an accepted call does not serialize: {err}"),
    }
}

/// Checks the route parser's invariants for one input.
///
/// # Panics
///
/// Panics when an invariant fails.
pub fn check(data: &[u8]) {
    let Some((&selector, body)) = data.split_first() else {
        return;
    };
    let Some(path) = LIBRARY_ROUTE_PATHS.get(usize::from(selector)).copied() else {
        let code = parse_library_call("/library/unknown", body)
            .err()
            .map(|err| err.code);
        assert_eq!(code, Some(PluginErrorCode::NotFound), "unknown path");
        return;
    };
    let call = match parse_library_call(path, body) {
        Ok(call) => call,
        Err(err) => {
            assert!(
                matches!(
                    err.code,
                    PluginErrorCode::InvalidParams | PluginErrorCode::InvalidCursor
                ),
                "{path}: unexpected {:?}",
                err.code
            );
            return;
        }
    };
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(body) else {
        panic!("{path}: accepted a body that is not an object");
    };
    // Whose view it is; a shelf and a match are always one patron's.
    let patrons = match path {
        "/library/holdings" | "/discover/shelves" | "/discover/shelf" | "/discover/matches" => {
            "patronId"
        }
        _ => "forPatron",
    };
    let patron = match path {
        // Downloads, fingerprints and listings are nobody's.
        "/library/downloads"
        | "/library/fingerprints"
        | "/library/fingerprint"
        | "/library/listings" => None,
        _ => sent(&fields, patrons),
    };
    assert!(patron.is_none_or(patron_ok), "{path}: patron {patron:?}");
    assert!(
        patron.is_some() || path == "/discover/search" || !path.starts_with("/discover/"),
        "{path}: whose taste?"
    );
    let ok = match &call {
        LibraryCall::Search(_) => {
            sent(&fields, "query").is_none_or(words_ok) && page_ok(&fields, MAX_ACTIVITY_PAGE)
        }
        LibraryCall::Get(_) | LibraryCall::Request(_) => book_ok(&fields),
        LibraryCall::Names(_) => page_ok(&fields, MAX_ACTIVITY_PAGE),
        LibraryCall::Downloads(_) | LibraryCall::Holdings(_) => {
            sent(&fields, "workId").is_none_or(id_ok) && page_ok(&fields, MAX_ACTIVITY_PAGE)
        }
        LibraryCall::Stores(_) => {
            sent(&fields, "query").is_some_and(|text| words_ok(text) && text.trim().len() >= 2)
                && page_ok(&fields, MAX_STORE_BOOK_PAGE)
        }
        LibraryCall::Shelves(patron) => sent(&fields, "patronId") == Some(patron.as_str()),
        LibraryCall::Shelf(_) => {
            sent(&fields, "shelfId").is_some_and(id_ok) && page_ok(&fields, MAX_STORE_BOOK_PAGE)
        }
        LibraryCall::Fingerprints(_) | LibraryCall::Listings(_) => {
            page_ok(&fields, MAX_ACTIVITY_PAGE)
        }
        LibraryCall::Matches(_) => matched_ok(&fields),
        LibraryCall::Fingerprint(_) => sent(&fields, "digest").is_some_and(digest_ok),
    };
    assert!(ok, "{path}: accepted {call:?}");
    match parse_library_call(path, &route_body(&call)) {
        Ok(again) => assert_eq!(again, call, "{path}: written back out differently"),
        Err(err) => panic!("{path}: refused its own call written back out: {err}"),
    }
}
