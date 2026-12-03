//! Shared oracle for the `storage_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one storage guest's reply to an intent operation. Byte 0
//! modulo 7 selects the reply: 0 a `moveMany` page, 1 a `deleteMany`
//! result, 2 a `headMany` result, 3 a `changes` page, 4 a hinted `list`
//! page, 5 a `translateKeys` result and 6 a streamed `put` result; the rest
//! is the Cap'n Proto message (unpacked). The invariants:
//!
//! - decoding and validation never panic;
//! - a decoded reply survives encode then decode unchanged;
//! - each validator accepts the reply, against a fixed request, exactly
//!   when the independent restatement below does;
//! - a per-key outcome whose wire error code is anything but readable, empty
//!   text decodes as a failure, read straight from the message below, so a
//!   failure can never turn into a success (which a round trip cannot see);
//! - a `put` result reports `conditionCheckedFirst` exactly as the message
//!   carries it, read straight from the message below, so a write whose
//!   condition the guest only probed can never read as atomic.

use bookclerk_plugin_abi::{
    decode_storage_reply_bytes, encode_storage_reply_bytes, validate_changes_page,
    validate_head_many, validate_key_outcomes, validate_move_many_page, validate_translated_keys,
    ChangesPage, KeyOutcome, KeyPair, MoveManyPage, MoveManyRequest, MoveManyTarget, MoveOptions,
    ObjectMetadata, StorageReply, StorageReplyKind, MAX_BATCH_KEYS, MAX_CHANGES_CURSOR_BYTES,
    MAX_CHANGES_PAGE, MAX_LIST_PAGE, MAX_SCALAR_BYTES, MAX_TRANSLATED_KEY_BYTES,
};

/// For each per-key outcome in a `moveMany` or `deleteMany` reply, read
/// from the raw message: true when the guest sent a failure, that is an
/// error whose code is not readable, empty text. `None` when the message
/// does not parse this far.
fn raw_failures(kind: StorageReplyKind, bytes: &[u8]) -> Option<Vec<bool>> {
    use bookclerk_plugin_abi::plugin_capnp::{delete_many_result, key_outcome, move_many_page};

    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some((bytes.len() / 8).saturating_add(16)));
    opts.nesting_limit(32);
    let message = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts).ok()?;
    let failed = |o: key_outcome::Reader<'_>| -> Option<bool> {
        if !o.has_error() {
            return Some(false);
        }
        let code = o.get_error().ok()?.get_code();
        Some(!matches!(code, Ok(t) if t.as_bytes().is_empty()))
    };
    let list = match kind {
        StorageReplyKind::MoveMany => message
            .get_root::<move_many_page::Reader<'_>>()
            .ok()?
            .get_results()
            .ok()?,
        StorageReplyKind::DeleteMany => message
            .get_root::<delete_many_result::Reader<'_>>()
            .ok()?
            .get_results()
            .ok()?,
        _ => return None,
    };
    list.iter().map(failed).collect()
}

/// The `conditionCheckedFirst` bit of a `put` result, read from the raw
/// message. `None` when the message does not parse this far.
fn raw_condition_checked_first(bytes: &[u8]) -> Option<bool> {
    use bookclerk_plugin_abi::plugin_capnp::put_result;

    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some((bytes.len() / 8).saturating_add(16)));
    opts.nesting_limit(32);
    let message = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts).ok()?;
    Some(
        message
            .get_root::<put_result::Reader<'_>>()
            .ok()?
            .get_condition_checked_first(),
    )
}

/// Largest input worth decoding; a real reply page is well under 1 MiB.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// Keys the host "sent" for the batch operations.
const SENT: [&str; 2] = ["a/1.m4b", "a/2.m4b"];

/// Source prefix of the fixed prefix move.
const PREFIX: &str = "a/";

/// Cursor the host "sent" with the fixed prefix move and change-feed read.
const SENT_CURSOR: &str = "c1";

/// The key rule restated: non-empty, no NUL, at most one scalar long.
fn key_ok(key: &str) -> bool {
    !key.is_empty() && !key.contains('\0') && key.len() <= MAX_SCALAR_BYTES as usize
}

/// The fixed sent keys as owned strings.
fn sent() -> Vec<String> {
    SENT.iter().map(|k| (*k).to_string()).collect()
}

/// Outcomes naming exactly the sent keys, in order.
fn outcomes_match(results: &[KeyOutcome]) -> bool {
    results.len() == SENT.len() && results.iter().zip(SENT).all(|(r, k)| r.key == k)
}

/// The prefix-page rules restated.
fn prefix_page_ok(page: &MoveManyPage) -> bool {
    page.results.len() <= MAX_BATCH_KEYS as usize
        && page
            .results
            .iter()
            .all(|r| r.key.starts_with(PREFIX) && key_ok(&r.key))
        && page
            .next_cursor
            .as_deref()
            .is_none_or(|c| c.len() <= MAX_CHANGES_CURSOR_BYTES as usize && c != SENT_CURSOR)
}

/// The change-feed rules restated.
fn changes_ok(page: &ChangesPage) -> bool {
    page.changes.len() <= MAX_CHANGES_PAGE as usize
        && !page.cursor.is_empty()
        && page.cursor.len() <= MAX_CHANGES_CURSOR_BYTES as usize
        && !(page.more && page.cursor == SENT_CURSOR)
        && page.changes.iter().all(|c| key_ok(&c.key))
}

/// The probe rules restated.
fn head_ok(objects: &[Option<ObjectMetadata>]) -> bool {
    objects.len() == SENT.len()
        && objects
            .iter()
            .zip(SENT)
            .all(|(m, k)| m.as_ref().is_none_or(|m| m.key == k))
}

/// The translated-key rules restated, segment by segment: one key per
/// sent host key, each non-empty, within the cap, no control character,
/// no leading separator and no empty or dot segment.
fn translated_ok(keys: &[String]) -> bool {
    keys.len() == SENT.len()
        && keys.iter().all(|key| {
            let mut segments = Vec::new();
            let mut current = String::new();
            for c in key.chars() {
                if c == '/' || c == '\\' {
                    segments.push(std::mem::take(&mut current));
                } else {
                    current.push(c);
                }
            }
            segments.push(current);
            !key.is_empty()
                && key.len() <= MAX_TRANSLATED_KEY_BYTES
                && key.chars().all(|c| !c.is_control())
                && segments
                    .iter()
                    .all(|s| !s.is_empty() && s.as_str() != "." && s.as_str() != "..")
        })
}

/// Checks one fuzz input against the invariants above.
///
/// # Panics
///
/// Panics when an invariant does not hold.
// A failed expectation is the invariant breaking, which is what the fuzzer
// reports.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((&selector, bytes)) = data.split_first() else {
        return;
    };
    let kind = match selector % 7 {
        0 => StorageReplyKind::MoveMany,
        1 => StorageReplyKind::DeleteMany,
        2 => StorageReplyKind::HeadMany,
        3 => StorageReplyKind::Changes,
        4 => StorageReplyKind::List,
        5 => StorageReplyKind::TranslateKeys,
        _ => StorageReplyKind::Put,
    };
    let Ok(reply) = decode_storage_reply_bytes(kind, bytes) else {
        return;
    };
    let decoded_failures = match &reply {
        StorageReply::MoveMany(page) => Some(&page.results),
        StorageReply::DeleteMany(results) => Some(results),
        _ => None,
    };
    if let (Some(results), Some(raw)) = (decoded_failures, raw_failures(kind, bytes)) {
        assert_eq!(
            results.len(),
            raw.len(),
            "outcome count changed in decoding"
        );
        for (outcome, failed) in results.iter().zip(raw) {
            assert_eq!(
                outcome.error.is_some(),
                failed,
                "outcome for {:?} decoded with the wrong success/failure",
                outcome.key
            );
        }
    }
    let encoded = encode_storage_reply_bytes(&reply).expect("re-encode a decoded reply");
    let again = decode_storage_reply_bytes(kind, &encoded).expect("decode a re-encoded reply");
    assert_eq!(again, reply, "storage reply does not round-trip");

    match &reply {
        StorageReply::MoveMany(page) => {
            let pairs = MoveManyRequest {
                target: MoveManyTarget::Pairs(
                    SENT.iter()
                        .map(|k| KeyPair {
                            from: (*k).to_string(),
                            to: format!("b/{k}"),
                        })
                        .collect(),
                ),
                cursor: None,
                limit: 0,
                options: MoveOptions::default(),
            };
            assert_eq!(
                validate_move_many_page(&pairs, page).is_ok(),
                outcomes_match(&page.results) && page.next_cursor.is_none(),
                "pairs page verdict"
            );
            let prefix = MoveManyRequest {
                target: MoveManyTarget::Prefix(KeyPair {
                    from: PREFIX.into(),
                    to: "b/".into(),
                }),
                cursor: Some(SENT_CURSOR.into()),
                limit: 0,
                options: MoveOptions::default(),
            };
            assert_eq!(
                validate_move_many_page(&prefix, page).is_ok(),
                prefix_page_ok(page),
                "prefix page verdict"
            );
        }
        StorageReply::DeleteMany(results) => {
            assert_eq!(
                validate_key_outcomes("deleteMany", &sent(), results).is_ok(),
                outcomes_match(results),
                "deleteMany verdict"
            );
        }
        StorageReply::HeadMany(objects) => {
            assert_eq!(
                validate_head_many(&sent(), objects).is_ok(),
                head_ok(objects),
                "headMany verdict"
            );
        }
        StorageReply::Changes(page) => {
            assert_eq!(
                validate_changes_page(Some(SENT_CURSOR), page).is_ok(),
                changes_ok(page),
                "changes verdict"
            );
        }
        StorageReply::List(page) => {
            assert!(
                page.objects.len() <= MAX_LIST_PAGE as usize,
                "list page above its cap decoded"
            );
        }
        StorageReply::Put(put) => {
            assert_eq!(
                Some(put.condition_checked_first),
                raw_condition_checked_first(bytes),
                "put result decoded with the wrong conditionCheckedFirst"
            );
        }
        StorageReply::TranslateKeys(keys) => {
            assert!(
                keys.len() <= MAX_BATCH_KEYS as usize,
                "translateKeys result above its cap decoded"
            );
            assert_eq!(
                validate_translated_keys(&sent(), keys).is_ok(),
                translated_ok(keys),
                "translateKeys verdict"
            );
        }
    }
}
