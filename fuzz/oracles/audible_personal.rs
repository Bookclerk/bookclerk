//! Shared oracle for the `audible_personal` fuzz target and the
//! `bookclerk-audible-catalog` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the body of one of Audible's signed personal-state replies
//! (`annotations/lastpositions`, `stats/status/finished`,
//! `library/reviews/{asin}`, `catalog/review`, `content/{asin}/metadata`,
//! `collections/__WISHLIST/items` or `collections/__WISHLIST`), which the
//! `audible` guest's `readPersonalState`, `writePersonalState` and
//! `listWantedTitles` read. Every parser sees every input, since the store
//! controls all of them. The input is also read as the cursor of
//! `listWantedTitles`, which carries Audible's token back.
//!
//! The invariants, checked against a walk of `serde_json`'s own `Value`
//! rather than the crate's mapping:
//!
//! - parsing never panics, and parsing the same body twice gives the same
//!   answer;
//! - a body that is not JSON is refused by every parser, and a JSON body
//!   without the expected list (when it is not an object, or the key holds
//!   something other than a list or null) is refused;
//! - the positions are exactly the first entry per ASIN (ten ASCII letters
//!   or digits after trimming, upper-cased) whose `last_position_heard`
//!   has status `exists` in any case, in reply order, with a whole
//!   `position_ms` from 0 to `MAX_PERSONAL_TIMELINE_MS` or else marked as
//!   not reading;
//! - each finished mark names a qualifying ASIN once with a boolean the
//!   reply gave that ASIN, and the continuation is the reply's own
//!   non-empty visible-ASCII `continuation_token` of at most
//!   `MAX_FINISHED_CONTINUATION_BYTES`, else none, and the page is marked
//!   unusable exactly when the reply named some other non-null, non-empty
//!   token;
//! - a review's ratings equal the first entry's whole-number ratings from 1
//!   to `MAX_STAR_RATING`, and there is a review exactly when a rating or a
//!   non-blank title or body is there;
//! - the content reference is refused exactly when the body is not JSON
//!   or has no `content_metadata` object, and otherwise is the reply's own
//!   trimmed `content_reference.acr` when that is 1 to `MAX_ACR_BYTES` of
//!   visible ASCII, else none;
//! - the wishlist is exactly the first entry per ASIN in reply order, with a
//!   continuation read as for the finished marks, and the state token is the
//!   reply's own `state_token` under the same bounds, else none;
//! - a wishlist cursor is taken exactly when it is empty or a whole number
//!   without a sign or leading zeros, a dot and a token under the same
//!   bounds, not both zero and empty, and a taken one is written back
//!   byte for byte; the continuation of a wishlist page makes such a cursor;
//! - entries built from these answers the way the guest builds them pass
//!   the host's own reply check (`validate_read_personal_state`): ids,
//!   bounds, star range, review text length and control characters. The
//!   guest's own assembly is covered by its unit tests.

use bookclerk_audible_catalog::personal::{
    parse_collection_state, parse_content_acr, parse_finished_page, parse_last_positions,
    parse_user_review, parse_wishlist_page, review_saved, PersonalReplyError, WishlistPlace,
    MAX_ACR_BYTES, MAX_FINISHED_CONTINUATION_BYTES,
};
use bookclerk_plugin_abi::{
    validate_read_personal_state, FinishedState, PersonalStateEntry, ReadPersonalStateResult,
    MAX_PERSONAL_TIMELINE_MS, MAX_STAR_RATING,
};
use serde_json::Value;

/// The ASIN of `entry`, restated: ten ASCII letters or digits after
/// trimming, upper-cased.
fn entry_asin(entry: &Value) -> Option<String> {
    let asin = entry.get("asin")?.as_str()?.trim().to_ascii_uppercase();
    (asin.len() == 10 && asin.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(asin)
}

/// The list `key` of `reply`, as the parsers must read it: `Ok(None)` for a
/// refusal, an empty list for an object without it.
fn expected_list<'a>(reply: &'a Value, key: &str) -> Option<Vec<&'a Value>> {
    match reply.get(key) {
        Some(Value::Array(items)) => Some(items.iter().collect()),
        None | Some(Value::Null) if reply.is_object() => Some(Vec::new()),
        _ => None,
    }
}

/// The positions the reply must yield.
fn expected_positions(entries: &[&Value]) -> Vec<(String, Option<u64>)> {
    let mut out: Vec<(String, Option<u64>)> = Vec::new();
    for entry in entries {
        let Some(asin) = entry_asin(entry) else {
            continue;
        };
        let Some(heard) = entry.get("last_position_heard") else {
            continue;
        };
        let exists = heard
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("exists"));
        let ms = match heard.get("position_ms").and_then(Value::as_u64) {
            Some(ms) if ms <= MAX_PERSONAL_TIMELINE_MS => Some(ms),
            _ => None,
        };
        if exists && !out.iter().any(|(a, _)| *a == asin) {
            out.push((asin, ms));
        }
    }
    out
}

/// A whole-star rating as the reply gives it.
fn stars(ratings: Option<&Value>, key: &str) -> Option<u32> {
    let n = ratings?.get(key)?.as_u64()?;
    u32::try_from(n)
        .ok()
        .filter(|n| (1..=MAX_STAR_RATING).contains(n))
}

/// Whether `cursor` is one `listWantedTitles` may have written, restated.
fn is_own_cursor(cursor: &[u8]) -> bool {
    let Some(dot) = cursor.iter().position(|&b| b == b'.') else {
        return cursor.is_empty();
    };
    let (skip, token) = (&cursor[..dot], &cursor[dot + 1..]);
    let whole = match skip {
        [b'0'] => !token.is_empty(),
        [b'1'..=b'9', rest @ ..] => rest.iter().all(u8::is_ascii_digit),
        _ => false,
    };
    // Within `usize`: shorter than its largest value, or as long and no
    // greater digit by digit.
    let largest = usize::MAX.to_string();
    let fits = (skip.len(), skip) <= (largest.len(), largest.as_bytes());
    whole
        && fits
        && token.len() <= MAX_FINISHED_CONTINUATION_BYTES
        && token.iter().all(|b| (0x21..=0x7e).contains(b))
}

/// Checks the input as a wishlist cursor.
fn check_cursor(data: &[u8]) {
    let Ok(cursor) = std::str::from_utf8(data) else {
        return;
    };
    let place = WishlistPlace::parse(cursor);
    assert_eq!(
        place.is_some(),
        is_own_cursor(data),
        "the cursor {cursor:?}"
    );
    if let Some(place) = place.filter(|_| !cursor.is_empty()) {
        assert_eq!(place.cursor(), cursor, "a cursor reads back");
    }
}

/// Checks one body against every parser.
///
/// # Panics
///
/// Panics when an invariant breaks.
pub fn check(data: &[u8]) {
    check_cursor(data);
    let reply: Option<Value> = serde_json::from_slice(data).ok();

    // Positions.
    let positions = parse_last_positions(data);
    assert_eq!(
        positions,
        parse_last_positions(data),
        "positions are deterministic"
    );
    let want = reply
        .as_ref()
        .and_then(|r| expected_list(r, "asin_last_position_heard_annots"));
    match (&positions, &want, &reply) {
        (Err(PersonalReplyError::NotJson), _, None) => {}
        (Err(PersonalReplyError::MissingList(_)), None, Some(_)) => {}
        (Ok(got), Some(entries), Some(_)) => {
            let got: Vec<(String, Option<u64>)> = got
                .iter()
                .map(|p| (p.asin.clone(), p.position_ms))
                .collect();
            assert_eq!(got, expected_positions(entries), "positions");
        }
        (got, _, _) => panic!("positions answered {got:?} for this reply"),
    }

    // Finished marks.
    let finished = parse_finished_page(data);
    assert_eq!(
        finished,
        parse_finished_page(data),
        "finished is deterministic"
    );
    let want = reply
        .as_ref()
        .and_then(|r| expected_list(r, "mark_as_finished_status_list"));
    match (&finished, &want, &reply) {
        (Err(PersonalReplyError::NotJson), _, None) => {}
        (Err(PersonalReplyError::MissingList(_)), None, Some(_)) => {}
        (Ok(page), Some(entries), Some(reply)) => {
            let mut seen: Vec<&str> = Vec::new();
            for mark in &page.marks {
                assert!(!seen.contains(&mark.asin.as_str()), "{} twice", mark.asin);
                seen.push(&mark.asin);
                assert!(
                    entries
                        .iter()
                        .any(|e| entry_asin(e).as_deref() == Some(mark.asin.as_str())
                            && e.get("is_marked_as_finished").and_then(Value::as_bool)
                                == Some(mark.finished)),
                    "{} has a mark the reply did not give it",
                    mark.asin
                );
            }
            let qualifying: Vec<String> = entries
                .iter()
                .filter(|e| {
                    e.get("is_marked_as_finished")
                        .and_then(Value::as_bool)
                        .is_some()
                })
                .filter_map(|e| entry_asin(e))
                .fold(Vec::new(), |mut kept, a| {
                    if !kept.contains(&a) {
                        kept.push(a);
                    }
                    kept
                });
            assert_eq!(seen.len(), qualifying.len(), "one mark per qualifying ASIN");
            let token = reply
                .get("continuation_token")
                .and_then(Value::as_str)
                .filter(|t| {
                    !t.is_empty()
                        && t.len() <= MAX_FINISHED_CONTINUATION_BYTES
                        && t.bytes().all(|b| (0x21..=0x7e).contains(&b))
                });
            assert_eq!(page.continuation.as_deref(), token, "continuation");
            let named = reply
                .get("continuation_token")
                .is_some_and(|t| !t.is_null() && t.as_str() != Some(""));
            assert_eq!(
                page.unusable_continuation,
                named && token.is_none(),
                "an unusable token is told apart from the last page"
            );
        }
        (got, _, _) => panic!("finished answered {got:?} for this reply"),
    }

    // The account holder's review.
    let review = parse_user_review(data);
    assert_eq!(review, parse_user_review(data), "review is deterministic");
    let want = reply.as_ref().and_then(|r| expected_list(r, "review_list"));
    match (&review, &want, &reply) {
        (Err(PersonalReplyError::NotJson), _, None) => {}
        (Err(PersonalReplyError::MissingList(_)), None, Some(_)) => {}
        (Ok(got), Some(entries), Some(_)) => {
            let first = entries.first().filter(|e| e.is_object());
            let ratings = first.and_then(|e| e.get("ratings"));
            let want_ratings = (
                stars(ratings, "overall_rating"),
                stars(ratings, "performance_rating"),
                stars(ratings, "story_rating"),
            );
            match got {
                Some(r) => {
                    assert_eq!((r.overall, r.performance, r.story), want_ratings, "ratings");
                }
                None => {
                    assert_eq!(want_ratings, (None, None, None), "a rated review was lost");
                    let text = |key: &str| {
                        first
                            .and_then(|e| e.get(key))
                            .and_then(Value::as_str)
                            .is_some_and(|s| {
                                s.chars().any(|c| !c.is_whitespace() && !c.is_control())
                            })
                    };
                    // Entities may decode to nothing printable, and a guided
                    // review may hold no answer, so only a body of plain
                    // letters must survive.
                    let plain = |key: &str| {
                        first
                            .and_then(|e| e.get(key))
                            .and_then(Value::as_str)
                            .is_some_and(|s| {
                                s.chars().any(|c| c.is_ascii_alphanumeric())
                                    && !s.contains('&')
                                    && !s.trim_start().starts_with('[')
                            })
                    };
                    assert!(
                        !(text("title") && plain("title")) && !(text("body") && plain("body")),
                        "a review with text was lost"
                    );
                }
            }
        }
        (got, _, _) => panic!("review answered {got:?} for this reply"),
    }

    // The saved-review check is total.
    let _ = review_saved(data);

    // The content reference a position write names.
    let acr = parse_content_acr(data);
    assert_eq!(acr, parse_content_acr(data), "the ACR is deterministic");
    let metadata = reply
        .as_ref()
        .map(|r| r.get("content_metadata").filter(|m| m.is_object()));
    match (&acr, &metadata) {
        (Err(PersonalReplyError::NotJson), None) => {}
        (Err(PersonalReplyError::MissingObject("content_metadata")), Some(None)) => {}
        (Ok(got), Some(Some(metadata))) => {
            let want = metadata
                .get("content_reference")
                .and_then(|r| r.get("acr"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|a| {
                    !a.is_empty()
                        && a.len() <= MAX_ACR_BYTES
                        && a.bytes().all(|b| (0x21..=0x7e).contains(&b))
                });
            assert_eq!(got.as_deref(), want, "the ACR");
        }
        (got, _) => panic!("the ACR answered {got:?} for this reply"),
    }

    // The wishlist and the token its changes name.
    let wishlist = parse_wishlist_page(data);
    assert_eq!(
        wishlist,
        parse_wishlist_page(data),
        "wishlist is deterministic"
    );
    let want = reply.as_ref().and_then(|r| expected_list(r, "items"));
    let usable = |key: &str| {
        reply
            .as_ref()
            .and_then(|r| r.get(key))
            .and_then(Value::as_str)
            .filter(|t| {
                !t.is_empty()
                    && t.len() <= MAX_FINISHED_CONTINUATION_BYTES
                    && t.bytes().all(|b| (0x21..=0x7e).contains(&b))
            })
    };
    match (&wishlist, &want, &reply) {
        (Err(PersonalReplyError::NotJson), _, None) => {}
        (Err(PersonalReplyError::MissingList(_)), None, Some(_)) => {}
        (Ok(page), Some(entries), Some(reply)) => {
            let mut asins: Vec<String> = Vec::new();
            for asin in entries.iter().filter_map(|e| entry_asin(e)) {
                if !asins.contains(&asin) {
                    asins.push(asin);
                }
            }
            let got: Vec<String> = page.items.iter().map(|i| i.asin.clone()).collect();
            assert_eq!(got, asins, "the wishlist's titles");
            let token = usable("continuation_token");
            assert_eq!(
                page.continuation.as_deref(),
                token,
                "the wishlist's next page"
            );
            let named = reply
                .get("continuation_token")
                .is_some_and(|t| !t.is_null() && t.as_str() != Some(""));
            assert_eq!(
                page.unusable_continuation,
                named && token.is_none(),
                "an unusable wishlist token is told apart from the last page"
            );
            if token.is_some() {
                let next = WishlistPlace {
                    token: page.continuation.clone(),
                    skip: 0,
                };
                assert_eq!(
                    WishlistPlace::parse(&next.cursor()),
                    Some(next),
                    "the next page's cursor"
                );
            }
        }
        (got, _, _) => panic!("the wishlist answered {got:?} for this reply"),
    }
    match (parse_collection_state(data), &reply) {
        (Err(PersonalReplyError::NotJson), None) => {}
        (Ok(got), Some(_)) => {
            assert_eq!(got.as_deref(), usable("state_token"), "the state token");
        }
        (got, _) => panic!("the state token answered {got:?} for this reply"),
    }

    // What the guest builds from these answers passes the host's check.
    let mut entries: Vec<PersonalStateEntry> = Vec::new();
    let mut seen_ids: Vec<String> = Vec::new();
    for p in positions.iter().flatten() {
        seen_ids.push(p.asin.clone());
        entries.push(PersonalStateEntry {
            product_id: p.asin.clone(),
            position_ms: p.position_ms,
            position_changed_at_unix_ms: Some(p.changed_at_ms),
            ..PersonalStateEntry::default()
        });
    }
    if let Ok(page) = &finished {
        for m in &page.marks {
            if seen_ids.contains(&m.asin) {
                continue;
            }
            seen_ids.push(m.asin.clone());
            entries.push(PersonalStateEntry {
                product_id: m.asin.clone(),
                finished: if m.finished {
                    FinishedState::Finished
                } else {
                    FinishedState::Unfinished
                },
                finished_changed_at_unix_ms: Some(m.changed_at_ms),
                ..PersonalStateEntry::default()
            });
        }
    }
    let mut checks: Vec<Vec<PersonalStateEntry>> = entries
        .chunks(bookclerk_plugin_abi::MAX_PERSONAL_STATE_BATCH)
        .map(<[PersonalStateEntry]>::to_vec)
        .collect();
    // The review is checked in a reply of its own, so its stand-in id can't
    // repeat an ASIN the other lists named.
    if let Ok(Some(r)) = &review {
        let id = "B0REVIEW00".to_owned();
        checks.push(vec![PersonalStateEntry {
            product_id: id,
            rating_overall: r.overall,
            rating_performance: r.performance,
            rating_story: r.story,
            ratings_changed_at_unix_ms: Some(r.changed_at_ms),
            review_title: r.title.clone(),
            review_text: r.text.clone(),
            review_changed_at_unix_ms: Some(r.changed_at_ms),
            ..PersonalStateEntry::default()
        }]);
    }
    for part in &checks {
        let ids: Vec<String> = part.iter().map(|e| e.product_id.clone()).collect();
        let result = ReadPersonalStateResult {
            entries: part.to_vec(),
            ..ReadPersonalStateResult::default()
        };
        validate_read_personal_state(&result, &ids, "")
            .unwrap_or_else(|err| panic!("the host refuses what the guest built: {err}"));
    }
}
