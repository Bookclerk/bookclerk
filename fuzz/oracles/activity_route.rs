//! Shared oracle for the `activity_route` fuzz target and the
//! `bookclerk-workerd` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `POST /activity/<op>` or `POST /patrons/<op>` call a
//! workerd isolate sends on the granted reverse channel: the first byte
//! picks the path (`0` to `6` index `ACTIVITY_ROUTE_PATHS`; anything else is
//! a path the route does not serve) and the rest is the JSON body.
//! [`parse_activity_call`] must:
//!
//! - never panic;
//! - refuse an unknown path with `not_found`, and nothing else with it;
//! - fail with nothing but `invalid_params`, `invalid_cursor` and, for text
//!   that is no link code, `not_found`, and refuse a body that is not a JSON object;
//! - accept only calls inside the ABI rules, restated here: one patron named
//!   one way, one book named one way, ids, text and stars within bounds, and
//!   a link label that reads as what it is, and one link code, with an
//!   account exactly when it is a patron's;
//! - ask for the consent scope of the kind the body names (a list that names
//!   none asks for wishes), so a call is never checked against another
//!   area's approval;
//! - parse what it accepts the same way again after the call is written back
//!   out in the route's JSON form.

use bookclerk_plugin_abi::activity::ActivityArea;
use bookclerk_plugin_abi::{
    ActivityChange, BookRef, LinkCodeKind, PluginErrorCode, LINK_CODE_CHARS,
    MAX_ACTIVITY_CURSOR_BYTES, MAX_ACTIVITY_ID_BYTES, MAX_ACTIVITY_PAGE,
    MAX_PATRON_EXTERNAL_ID_BYTES, MAX_PATRON_LINK_LABEL_BYTES, MAX_REVIEW_TEXT_BYTES,
    MAX_REVIEW_TITLE_BYTES,
};
use bookclerk_workerd::granted_activity::{
    parse_activity_call, ActivityCall, RouteExternalId, ACTIVITY_ROUTE_PATHS,
};
use serde_json::Value;

/// An ABI limit as a length.
fn cap(max: u32) -> usize {
    usize::try_from(max).unwrap_or(usize::MAX)
}

/// An optional field that was sent: absent and empty mean the same.
fn sent(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.is_empty())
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

/// The book rule, restated: exactly one name, and a store only for a
/// product id.
fn book_ok(book: &BookRef) -> bool {
    let names: Vec<&str> = [
        &book.work_id,
        &book.edition_id,
        &book.product_id,
        &book.asin,
        &book.isbn,
    ]
    .into_iter()
    .filter_map(sent)
    .collect();
    let store_ok = match sent(&book.plugin_key) {
        Some(store) => id_ok(store) && sent(&book.product_id).is_some(),
        None => true,
    };
    names.len() == 1 && id_ok(names[0]) && store_ok
}

/// The star rule, restated: left out, or one of the ten half steps.
fn stars_ok(stars: Option<f64>) -> bool {
    stars.is_none_or(|stars| (0..=10).any(|halves| stars == f64::from(halves) / 2.0))
}

/// The cursor rule, restated.
fn cursor_ok(cursor: &Option<String>) -> bool {
    sent(cursor).is_none_or(|text| {
        text.len() <= cap(MAX_ACTIVITY_CURSOR_BYTES)
            && text.bytes().all(|b| (0x21..=0x7e).contains(&b))
    })
}

/// The outside id rule, restated.
fn external_ok(id: &str) -> bool {
    (1..=cap(MAX_PATRON_EXTERNAL_ID_BYTES)).contains(&id.len()) && !id.chars().any(char::is_control)
}

/// The link label rule, restated.
fn label_ok(label: &str) -> bool {
    !label.trim().is_empty()
        && label.len() <= cap(MAX_PATRON_LINK_LABEL_BYTES)
        && !label.chars().any(|c| {
            c.is_control()
                || "\u{ad}\u{61c}\u{200b}\u{200e}\u{202a}\u{202e}\u{2066}\u{2069}\u{3164}\u{feff}"
                    .contains(c)
        })
}

/// The link code rule, restated: eight symbols of Crockford's base 32 in
/// either case, its three look-alike letters included, among spaces and
/// hyphens.
fn code_ok(code: &str) -> bool {
    let symbols: Vec<char> = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    symbols.len() == cap(LINK_CODE_CHARS)
        && symbols
            .iter()
            .all(|c| c.is_ascii_alphanumeric() && !"uU".contains(*c))
}

/// Whether a change keeps its own rules.
fn change_ok(change: &ActivityChange) -> bool {
    match change {
        ActivityChange::AddWish(wish) => {
            book_ok(&wish.book)
                && [&wish.title, &wish.authors]
                    .into_iter()
                    .filter_map(sent)
                    .all(|text| !text.chars().any(char::is_control))
        }
        ActivityChange::RemoveWish(book) => book_ok(book),
        ActivityChange::AddFollow(follow) | ActivityChange::RemoveFollow(follow) => {
            id_ok(&follow.id)
        }
        ActivityChange::SetPosition(set) => book_ok(&set.book),
        ActivityChange::SetFinished(set) => book_ok(&set.book),
        ActivityChange::SetReadingStatus(set) => book_ok(&set.book),
        ActivityChange::SetRating(set) => {
            let stars = [set.overall, set.performance, set.story];
            book_ok(&set.book)
                && stars.into_iter().all(stars_ok)
                && stars.into_iter().flatten().any(|stars| stars != 0.0)
        }
        ActivityChange::SetReview(set) => {
            book_ok(&set.book)
                && !set.text.trim().is_empty()
                && set.text.len() <= MAX_REVIEW_TEXT_BYTES
                && sent(&set.title).is_none_or(|title| title.len() <= MAX_REVIEW_TITLE_BYTES)
        }
        ActivityChange::RemoveRating(remove) | ActivityChange::RemoveReview(remove) => {
            book_ok(&remove.book)
        }
    }
}

/// The part of the scope tree a `kind` in the body belongs to.
fn area_of(kind: &str) -> &'static str {
    match kind {
        "wish" | "addWish" | "removeWish" => "activity.wishlist",
        "follow" | "addFollow" | "removeFollow" => "activity.follows",
        "progress" | "readingStatus" | "setPosition" | "setFinished" | "setReadingStatus" => {
            "activity.progress"
        }
        "rating" | "setRating" | "removeRating" => "activity.ratings",
        "review" | "setReview" | "removeReview" => "activity.reviews",
        other => panic!("accepted an unknown kind {other:?}"),
    }
}

/// The `kind` a list body names: absent is the wire's zero value, `wish`, and
/// the JSON form of an enum also allows `{"<kind>": null}`.
fn listed_kind(kind: Option<&Value>) -> &str {
    match kind {
        None => "wish",
        Some(Value::String(kind)) => kind,
        Some(Value::Object(tagged)) if tagged.len() == 1 => {
            tagged.keys().next().map_or("", String::as_str)
        }
        Some(other) => panic!("accepted a kind {other}"),
    }
}

/// Writes an accepted call back out as its route JSON body.
fn route_body(call: &ActivityCall) -> Vec<u8> {
    let encoded = match call {
        ActivityCall::List(query) => serde_json::to_vec(query),
        ActivityCall::Change(edit) => serde_json::to_vec(edit),
        ActivityCall::Patrons(params) => serde_json::to_vec(params),
        ActivityCall::Link(params) => serde_json::to_vec(params),
        ActivityCall::Redeem(params) => serde_json::to_vec(params),
        ActivityCall::Linked(id) | ActivityCall::Unlink(id) => {
            serde_json::to_vec(&RouteExternalId {
                external_id: id.clone(),
            })
        }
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
    let Some(path) = ACTIVITY_ROUTE_PATHS.get(usize::from(selector)).copied() else {
        let code = parse_activity_call("/activity/unknown", body)
            .err()
            .map(|err| err.code);
        assert_eq!(code, Some(PluginErrorCode::NotFound), "unknown path");
        return;
    };
    let call = match parse_activity_call(path, body) {
        Ok(call) => call,
        Err(err) => {
            let no_such_code = err.code == PluginErrorCode::NotFound && path == "/patrons/redeem";
            assert!(
                no_such_code
                    || matches!(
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
    match &call {
        ActivityCall::List(query) => {
            assert_eq!(path, "/activity/list");
            assert!(sent(&query.patron_id).is_none_or(patron_ok), "patron id");
            assert!(sent(&query.work_id).is_none_or(id_ok), "work id");
            assert!(cursor_ok(&query.cursor), "cursor");
            assert!(query.limit.unwrap_or(0) <= MAX_ACTIVITY_PAGE, "limit");
            let kind = listed_kind(fields.get("kind"));
            let scope = ActivityArea::of_kind(query.kind).read_scope();
            assert_eq!(scope, format!("{}:read", area_of(kind)), "scope");
        }
        ActivityCall::Change(edit) => {
            assert_eq!(path, "/activity/change");
            assert!(patron_ok(&edit.patron_id), "patron id");
            assert!(change_ok(&edit.change), "accepted {:?}", edit.change);
            let kind = fields
                .get("change")
                .and_then(|change| change.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let scope = ActivityArea::of_change(&edit.change).write_scope();
            assert_eq!(scope, format!("{}:write", area_of(kind)), "scope");
        }
        ActivityCall::Patrons(params) => {
            assert_eq!(path, "/patrons/list");
            assert!(sent(&params.cursor).is_none_or(patron_ok), "patron cursor");
            assert!(params.limit.unwrap_or(0) <= MAX_ACTIVITY_PAGE, "limit");
        }
        ActivityCall::Link(params) => {
            assert_eq!(path, "/patrons/link");
            assert!(external_ok(&params.external_id), "outside id");
            assert!(label_ok(&params.label), "label {:?}", params.label);
        }
        ActivityCall::Linked(id) => {
            assert_eq!(path, "/patrons/linked");
            assert!(external_ok(id), "outside id");
        }
        ActivityCall::Unlink(id) => {
            assert_eq!(path, "/patrons/unlink");
            assert!(external_ok(id), "outside id");
        }
        ActivityCall::Redeem(params) => {
            assert_eq!(path, "/patrons/redeem");
            assert!(
                params.code.is_some() != params.code_hash.is_some(),
                "one code"
            );
            assert!(params.code.as_deref().is_none_or(code_ok), "code");
            assert!(
                params
                    .code_hash
                    .as_deref()
                    .is_none_or(|hash| hash.len() == 43
                        && hash
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))),
                "code hash"
            );
            let patron = params.kind == LinkCodeKind::Patron;
            assert_eq!(params.external_id.is_some(), patron, "outside id");
            assert_eq!(params.label.is_some(), patron, "label");
            assert!(
                params.external_id.as_deref().is_none_or(external_ok),
                "outside id"
            );
            assert!(params.label.as_deref().is_none_or(label_ok), "label");
        }
    }
    match parse_activity_call(path, &route_body(&call)) {
        Ok(again) => assert_eq!(again, call, "{path}: written back out differently"),
        Err(err) => panic!("{path}: refused its own call written back out: {err}"),
    }
}
