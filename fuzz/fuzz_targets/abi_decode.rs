//! Coverage-guided decoding of guest-produced Cap'n Proto messages
//! (`bookclerk-plugin-abi`): every generated `read_*` codec through
//! `read_any_message`, plus the hand-written database envelope decoders and
//! the hand-written reply helpers every payload-free guest reply and guest
//! error goes through (`read_empty`, `read_error`), and the unit-handle
//! replies backup and restore read (`DbUnitHandleReply`,
//! `StagedUnitCommitReply`), the subscription replies the commit feed
//! reads (`DbSubscriptionReply`, `DbNotificationsReply`), whose decoded
//! values must encode back to themselves, and the `commitTransaction`
//! answer, checked against the outcome oracle in
//! `fuzz/oracles/commit_reply.rs`.
//!
//! The first input byte, or the first two (`fuzz/oracles/abi_decode_selector.rs`),
//! select the decoder; the rest is the unpacked single-segment message. Each decoder runs with the traversal budget the
//! host uses, so the oracle is "no panic and no unbounded allocation" on
//! arbitrary bytes a plugin could return. A decoded `err` member also runs
//! through the `limit_exceeded` parsers (`PluginError::limit`,
//! `LimitExceeded::from_message`), which the host applies to every guest
//! error message, and a parsed record must format back to a message that
//! parses to itself.

#![no_main]

use bookclerk_plugin_abi::{
    decode_db_capabilities_reply_bytes, decode_db_value_bytes, decode_empty_reply_bytes,
    decode_execute_request_bytes, decode_execute_result_reply_bytes,
    decode_notifications_reply_bytes, decode_plugin_error_bytes, decode_staged_commit_reply_bytes,
    decode_subscription_reply_bytes, decode_unit_handle_reply_bytes,
    encoded_notifications_reply_bytes, encoded_subscription_reply_bytes, read_any_message,
    LimitExceeded, PluginError, READ_ANY_COUNT,
};
use libfuzzer_sys::fuzz_target;

/// Hand-written decoders ahead of the generated table.
const HAND_WRITTEN: u16 = 6;

/// Hand-written decoders after the generated table (appended so existing
/// seeds keep their selectors).
const TRAILING: u16 = 5;

#[path = "../oracles/abi_decode_selector.rs"]
mod abi_decode_selector;

#[path = "../oracles/commit_reply.rs"]
mod commit_reply;

/// Largest message worth decoding; the wire caps replies far below this.
const MAX_INPUT_BYTES: usize = 64 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((selector, bytes)) = abi_decode_selector::split(data) else {
        return;
    };
    let total = HAND_WRITTEN + u16::from(READ_ANY_COUNT);
    match selector % (total + TRAILING) {
        0 => {
            let _ = decode_execute_request_bytes(bytes);
        }
        1 => {
            if let Err(err) = decode_execute_result_reply_bytes(bytes) {
                check_limit_parsers(&err);
            }
            check_limit_message(&String::from_utf8_lossy(bytes));
        }
        2 => {
            let _ = decode_db_value_bytes(bytes);
        }
        3 => {
            if let Err(err) = decode_db_capabilities_reply_bytes(bytes) {
                check_limit_parsers(&err);
            }
        }
        4 => {
            if let Err(err) = decode_empty_reply_bytes(bytes) {
                check_limit_parsers(&err);
            }
        }
        5 => {
            if let Ok(err) = decode_plugin_error_bytes(bytes) {
                check_details(&err);
                check_limit_parsers(&err);
            }
        }
        trailing if trailing == total => match decode_unit_handle_reply_bytes(bytes) {
            Ok(handle) => assert!(!handle.id.is_empty(), "a decoded handle has an id"),
            Err(err) => check_limit_parsers(&err),
        },
        trailing if trailing == total + 1 => {
            if let Err(err) = decode_staged_commit_reply_bytes(bytes) {
                check_limit_parsers(&err);
            }
        }
        trailing if trailing == total + 2 => match decode_subscription_reply_bytes(bytes) {
            Ok(id) => {
                assert!(!id.as_str().is_empty(), "a decoded subscription has an id");
                let again = encoded_subscription_reply_bytes(Ok(id.clone())).expect("re-encode");
                assert_eq!(
                    decode_subscription_reply_bytes(&again).expect("decode again"),
                    id
                );
            }
            Err(err) => check_limit_parsers(&err),
        },
        trailing if trailing == total + 3 => match decode_notifications_reply_bytes(bytes) {
            Ok(heard) => {
                let bound =
                    usize::try_from(bookclerk_plugin_abi::db_notify::MAX_SUBSCRIPTION_CHANNELS)
                        .unwrap_or(usize::MAX);
                assert!(heard.channels.len() <= bound, "channel count is bounded");
                let again =
                    encoded_notifications_reply_bytes(Ok(heard.clone())).expect("re-encode");
                assert_eq!(
                    decode_notifications_reply_bytes(&again).expect("decode again"),
                    heard
                );
                check_admission(&heard);
            }
            Err(err) => check_limit_parsers(&err),
        },
        trailing if trailing > total + 3 => commit_reply::check(bytes),
        generated => {
            let table = u8::try_from(generated - HAND_WRITTEN).expect("below READ_ANY_COUNT");
            let _ = read_any_message(table, bytes);
        }
    }
});

/// The host admits a guest's notifications answer
/// ([`bookclerk_plugin_abi::DbNotifications::admit`]) exactly when an
/// independent membership and uniqueness check over the channel names
/// accepts it, and admitting changes nothing. The subscribed set is the
/// host's commit topics.
fn check_admission(heard: &bookclerk_plugin_abi::DbNotifications) {
    const SUBSCRIBED: [&str; 5] = ["jobs", "events", "deliveries", "control", "links"];
    let subscribed: Vec<_> = SUBSCRIBED
        .iter()
        .map(|name| bookclerk_plugin_abi::SubscriptionChannel::parse(name).expect("valid name"))
        .collect();
    let names: Vec<&str> = heard.channels.iter().map(|c| c.as_str()).collect();
    let mut seen = std::collections::HashSet::new();
    let expected = names
        .iter()
        .all(|name| SUBSCRIBED.contains(name) && seen.insert(*name));
    match heard.clone().admit(&subscribed) {
        Ok(admitted) => {
            assert!(expected, "admitted an answer the oracle refuses: {names:?}");
            assert_eq!(&admitted, heard, "admitting changes nothing");
        }
        Err(_) => assert!(!expected, "refused an answer the oracle accepts: {names:?}"),
    }
}

/// Runs the host-side limit parsers over a guest-produced error.
fn check_limit_parsers(err: &PluginError) {
    if let Some(limit) = err.limit() {
        assert_eq!(
            LimitExceeded::from_message(&limit.to_message()).as_ref(),
            Some(&limit),
            "a parsed limit must round-trip through its canonical message"
        );
        assert_eq!(
            LimitExceeded::from_details(&limit.details()).as_ref(),
            Some(&limit)
        );
    }
    check_limit_message(&err.message);
}

/// A guest error's `details` survive decoding only as one JSON object, and
/// what the host keeps serializes to text that parses back to itself.
fn check_details(err: &PluginError) {
    if let Some(details) = &err.details {
        let text = serde_json::Value::Object(details.clone()).to_string();
        let again: Option<serde_json::Map<String, serde_json::Value>> =
            serde_json::from_str(&text).ok();
        assert_eq!(
            again.as_ref(),
            Some(details),
            "kept details must round-trip"
        );
    }
}

/// Parses arbitrary text as a limit message; a hit must round-trip.
fn check_limit_message(message: &str) {
    if let Some(limit) = LimitExceeded::from_message(message) {
        assert_eq!(
            LimitExceeded::from_message(&limit.to_message()),
            Some(limit),
            "a parsed limit must round-trip through its canonical message"
        );
    }
}
