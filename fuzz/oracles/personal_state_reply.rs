//! Shared oracle for the `personal_state_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `ContentSource.readPersonalState` or
//! `writePersonalState` reply a storefront guest could return, framed with
//! the request it answers. Byte 0 picks the reply: even is a read, odd a
//! write. Byte 1 is how many product ids the host asked for or sent (`p0`,
//! `p1`, …); for a read, byte 2 is the length of the cursor it sent, then
//! that many cursor bytes (read as Latin-1 text). The rest is the unpacked
//! message. The invariants:
//!
//! - decoding and validation never panic;
//! - [`validate_read_personal_state`] and [`validate_write_personal_state`]
//!   accept the reply exactly when the independent restatement below finds
//!   every rule kept;
//! - an accepted reply re-encodes, decodes back equal, and is accepted again.

use bookclerk_plugin_abi::{
    decode_read_personal_state_bytes, decode_write_personal_state_bytes,
    encode_read_personal_state_bytes, encode_write_personal_state_bytes,
    validate_read_personal_state, validate_write_personal_state, PersonalStateEntry,
    ReadPersonalStateResult, WritePersonalStateResult, MAX_PERSONAL_STATE_BATCH,
    MAX_REFRESHED_CREDENTIAL_BYTES, MAX_REVIEW_TEXT_BYTES, MAX_REVIEW_TITLE_BYTES,
    MAX_SCAN_CURSOR_BYTES,
};

/// Largest input worth decoding; real replies at every cap are far smaller.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// Longest product id, restated.
const PRODUCT_ID_BYTES: usize = 256;

/// Longest outcome code or message, restated.
const OUTCOME_TEXT_BYTES: usize = 1024;

/// A thousand hours in milliseconds: the longest timeline, restated.
const TIMELINE_MS: u64 = 3_600_000_000;

/// The top of the largest rating scale (points out of 100), restated.
const RATING_STEPS: u32 = 100;

/// Longest store reference, restated.
const STORE_REF_BYTES: usize = 256;

/// Whether `day` is a `YYYY-MM-DD` date from year 1000 on, checked by
/// chrono's calendar rather than the host's own arithmetic.
fn day_kept(day: &str) -> bool {
    day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
        && chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
            .is_ok_and(|d| chrono::Datelike::year(&d) >= 1000)
}

/// Whether `text` holds a character of Unicode category Cc other than those
/// `allowed` lists, checked by code point ranges (C0, DEL, C1).
fn has_control(text: &str, allowed: &[char]) -> bool {
    text.chars().any(|c| {
        let code = u32::from(c);
        (code < 0x20 || (0x7f..=0x9f).contains(&code)) && !allowed.contains(&c)
    })
}

/// Whether a product id is non-empty, within its bound and free of
/// control characters, restated.
fn id_kept(id: &str) -> bool {
    !id.is_empty() && id.len() <= PRODUCT_ID_BYTES && !has_control(id, &[])
}

/// One entry's rules restated.
fn entry_kept(entry: &PersonalStateEntry) -> bool {
    let id_ok = id_kept(&entry.product_id);
    let timeline_ok = entry.position_ms.is_none_or(|ms| ms <= TIMELINE_MS)
        && entry.runtime_ms.is_none_or(|ms| ms <= TIMELINE_MS);
    let ratings_ok = [
        entry.rating_overall,
        entry.rating_performance,
        entry.rating_story,
    ]
    .iter()
    .all(|r| r.is_none_or(|stars| stars <= 5));
    let title_ok = entry
        .review_title
        .as_deref()
        .is_none_or(|t| t.len() <= MAX_REVIEW_TITLE_BYTES && !has_control(t, &[]));
    let text_ok = entry
        .review_text
        .as_deref()
        .is_none_or(|t| t.len() <= MAX_REVIEW_TEXT_BYTES && !has_control(t, &['\n', '\r', '\t']));
    let steps_ok = entry.rating_steps.is_none_or(|s| s <= RATING_STEPS);
    let days_ok = [entry.started_on.as_deref(), entry.finished_on.as_deref()]
        .iter()
        .all(|d| d.is_none_or(day_kept));
    let ref_ok = entry
        .store_ref
        .as_deref()
        .is_none_or(|r| r.len() <= STORE_REF_BYTES && !has_control(r, &[]));
    id_ok && timeline_ok && ratings_ok && title_ok && text_ok && steps_ok && days_ok && ref_ok
}

/// Whether the ids are unique and, when `asked` is not empty, each one of
/// them.
fn ids_kept<'a>(ids: impl Iterator<Item = &'a str>, asked: &[String], must_be_asked: bool) -> bool {
    let ids: Vec<&str> = ids.collect();
    let unique = ids.iter().enumerate().all(|(i, id)| !ids[..i].contains(id));
    let asked_ok = ids
        .iter()
        .all(|id| (!must_be_asked && asked.is_empty()) || asked.iter().any(|a| a == id));
    unique && asked_ok
}

/// Whether refreshed credentials fit, restated.
fn credentials_kept(credentials: Option<&Vec<u8>>) -> bool {
    credentials.is_none_or(|c| c.len() as u64 <= u64::from(MAX_REFRESHED_CREDENTIAL_BYTES))
}

/// The read rules restated.
fn read_kept(result: &ReadPersonalStateResult, asked: &[String], cursor: &str) -> bool {
    let cursor_cap = MAX_SCAN_CURSOR_BYTES as usize;
    result.entries.len() <= MAX_PERSONAL_STATE_BATCH
        && result.entries.iter().all(entry_kept)
        && ids_kept(
            result.entries.iter().map(|e| e.product_id.as_str()),
            asked,
            false,
        )
        && result.next_cursor.len() <= cursor_cap
        && result.sync_token.len() <= cursor_cap
        && (result.next_cursor.is_empty() || result.next_cursor != cursor)
        && credentials_kept(result.refreshed_credentials.as_ref())
}

/// Whether the stop is told whole and within its bounds, restated: with a
/// code, both texts fit; without one, nothing else is said either.
fn stop_kept(result: &WritePersonalStateResult) -> bool {
    let reason = result.stop_message.as_deref().map_or(0, str::len);
    match result.stop_code.as_deref().map_or(0, str::len) {
        0 => reason == 0 && matches!(result.stop_retry_after_ms, None | Some(0)),
        code => code <= OUTCOME_TEXT_BYTES && reason <= OUTCOME_TEXT_BYTES,
    }
}

/// The write rules restated.
fn write_kept(result: &WritePersonalStateResult, sent: &[String]) -> bool {
    result.outcomes.len() <= MAX_PERSONAL_STATE_BATCH
        && ids_kept(
            result.outcomes.iter().map(|o| o.product_id.as_str()),
            sent,
            true,
        )
        && result.outcomes.iter().all(|o| {
            id_kept(&o.product_id)
                && o.code
                    .as_deref()
                    .is_none_or(|t| t.len() <= OUTCOME_TEXT_BYTES)
                && o.message
                    .as_deref()
                    .is_none_or(|t| t.len() <= OUTCOME_TEXT_BYTES)
        })
        && stop_kept(result)
        && credentials_kept(result.refreshed_credentials.as_ref())
}

/// Runs every invariant on one input; panics on a violation.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let [selector, count, rest @ ..] = data else {
        return;
    };
    let ids: Vec<String> = (0..*count).map(|i| format!("p{i}")).collect();
    if selector % 2 == 1 {
        let Ok(result) = decode_write_personal_state_bytes(rest) else {
            return;
        };
        let verdict = validate_write_personal_state(&result, &ids);
        assert_eq!(
            verdict.is_ok(),
            write_kept(&result, &ids),
            "write validation disagrees with the oracle: {verdict:?}"
        );
        if verdict.is_ok() {
            let bytes = encode_write_personal_state_bytes(&result)
                .unwrap_or_else(|err| panic!("an accepted write reply must encode: {err}"));
            let again = decode_write_personal_state_bytes(&bytes)
                .unwrap_or_else(|err| panic!("an encoded write reply must decode: {err}"));
            assert_eq!(again, result, "an accepted write reply round-trips");
            assert!(validate_write_personal_state(&again, &ids).is_ok());
        }
        return;
    }
    let [cursor_len, rest @ ..] = rest else {
        return;
    };
    let cursor_len = usize::from(*cursor_len).min(rest.len());
    let (cursor, message) = rest.split_at(cursor_len);
    let cursor: String = cursor.iter().map(|b| char::from(*b)).collect();
    let Ok(result) = decode_read_personal_state_bytes(message) else {
        return;
    };
    let verdict = validate_read_personal_state(&result, &ids, &cursor);
    assert_eq!(
        verdict.is_ok(),
        read_kept(&result, &ids, &cursor),
        "read validation disagrees with the oracle: {verdict:?}"
    );
    if verdict.is_ok() {
        let bytes = encode_read_personal_state_bytes(&result)
            .unwrap_or_else(|err| panic!("an accepted read reply must encode: {err}"));
        let again = decode_read_personal_state_bytes(&bytes)
            .unwrap_or_else(|err| panic!("an encoded read reply must decode: {err}"));
        assert_eq!(again, result, "an accepted read reply round-trips");
        assert!(validate_read_personal_state(&again, &ids, &cursor).is_ok());
    }
}
