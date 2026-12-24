//! Shared oracle for the `listening_history_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one `RemoteLibrary.listeningSessions` reply a guest could
//! return, as an unpacked message. The invariants:
//!
//! - decoding and reading never panic;
//! - [`read_listening_history`] refuses exactly a page over the ABI's size
//!   limits or a cursor with a NUL;
//! - every session the host keeps is one the restatement below keeps, in
//!   the reply's order, with the values it works out in whole seconds and
//!   floating point rather than through `Duration`.

use bookclerk_plugin_abi::{
    decode_listening_sessions_bytes, encode_listening_sessions_bytes, read_listening_history,
    ListeningSession,
};

/// Largest input worth decoding.
pub const MAX_INPUT_BYTES: usize = 512 * 1024;

/// The end of the year 9999, in Unix milliseconds.
const LAST_MS: u64 = 253_402_300_799_999;

/// Whether a session has something to count, and how many milliseconds
/// (to within one, since the product here rounds differently).
fn heard(session: &ListeningSession) -> Option<f64> {
    let named = |id: &str| (1..=200).contains(&id.len()) && !id.bytes().any(|byte| byte == 0);
    if !named(&session.session_id) || !named(&session.external_user_id) {
        return None;
    }
    if session.ended_at_unix_ms > LAST_MS || session.started_at_unix_ms > session.ended_at_unix_ms {
        return None;
    }
    if !session.listened_seconds.is_finite() || session.listened_seconds <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)] // Both ends are below 2^53.
    let ran = (session.ended_at_unix_ms - session.started_at_unix_ms) as f64;
    Some((session.listened_seconds * 1000.0).min(ran))
}

/// Runs the invariants on one input.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Ok(reply) = decode_listening_sessions_bytes(data) else {
        return;
    };
    let too_big = reply.items.len() > 256
        || reply.cursor.len() > 262_144
        || reply.cursor.bytes().any(|byte| byte == 0);
    let page = match read_listening_history(reply.clone()) {
        Ok(page) => page,
        Err(_) => {
            assert!(too_big, "a page within the limits is read");
            return;
        }
    };
    assert!(
        !too_big,
        "a page over the limits, or with a NUL in its cursor, is refused"
    );
    assert_eq!(page.cursor, reply.cursor);
    assert_eq!(page.more, reply.more);

    let mut kept = page.sessions.iter().peekable();
    for session in &reply.items {
        let expected = heard(session);
        // Too short to count as a whole millisecond.
        if expected.is_some_and(|ms| ms < 0.999) {
            continue;
        }
        // At one millisecond the rounding decides, so both answers are right.
        if expected.is_some_and(|ms| ms < 1.001) {
            if kept
                .peek()
                .is_some_and(|kept| kept.session_id == session.session_id && kept.listened_ms == 1)
            {
                kept.next();
            }
            continue;
        }
        let Some(expected) = expected else { continue };
        let Some(found) = kept.next() else {
            panic!("a usable session was dropped: {session:?}");
        };
        assert_eq!(found.session_id, session.session_id);
        assert_eq!(found.external_user_id, session.external_user_id);
        assert_eq!(
            u64::try_from(found.started_at_ms).ok(),
            Some(session.started_at_unix_ms)
        );
        assert_eq!(
            u64::try_from(found.ended_at_ms).ok(),
            Some(session.ended_at_unix_ms)
        );
        #[allow(clippy::cast_precision_loss)] // At most the span above.
        let difference = (found.listened_ms as f64 - expected).abs();
        assert!(difference <= 1.0, "{found:?} for {session:?}");
        let short = |text: &Option<String>| {
            text.clone().filter(|text| {
                (1..=64).contains(&text.len()) && !text.bytes().any(|byte| byte == 0)
            })
        };
        assert_eq!(found.asin, short(&session.asin));
        assert_eq!(found.isbn, short(&session.isbn));
    }
    assert!(kept.next().is_none(), "a session came from nowhere");

    let encoded = encode_listening_sessions_bytes(&reply);
    let again = encoded
        .ok()
        .and_then(|bytes| decode_listening_sessions_bytes(&bytes).ok());
    if reply
        .items
        .iter()
        .all(|item| !item.listened_seconds.is_nan())
    {
        assert_eq!(again.as_ref(), Some(&reply), "a reply round-trips");
    }
}
