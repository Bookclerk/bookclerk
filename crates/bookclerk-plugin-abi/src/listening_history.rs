//! What the host takes from a `RemoteLibrary.listeningSessions` reply.
//!
//! The reply comes from a jailed guest that copies a server's records, so
//! a session is read into values the host can count with: ids within
//! their bounds, times a calendar shows, and a length in whole
//! milliseconds. One session that says nothing usable is left out rather
//! than failing the page, because the guest would answer the same page
//! again for good.

use crate::{ListeningSessionsResult, PluginError, MAX_LIST_PAGE, MAX_SCALAR_BYTES};

/// Longest session or person id read, in bytes.
pub const MAX_LISTENING_ID_BYTES: usize = 200;

/// Longest ASIN or ISBN read, in bytes; a longer one is taken as absent.
pub const MAX_LISTENING_IDENTIFIER_BYTES: usize = 64;

/// Latest time read, in Unix milliseconds: the end of the year 9999.
pub const MAX_LISTENING_TIME_MS: u64 = 253_402_300_799_999;

/// One session as the host counts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardSession {
    /// The server's id for the session; never empty.
    pub session_id: String,
    /// The server's id for the listener; never empty.
    pub external_user_id: String,
    /// Amazon ASIN of the book when known.
    pub asin: Option<String>,
    /// ISBN of the book when known.
    pub isbn: Option<String>,
    /// When it began, in Unix milliseconds.
    pub started_at_ms: i64,
    /// When it last moved on; never before [`Self::started_at_ms`].
    pub ended_at_ms: i64,
    /// Milliseconds heard; more than none, and no more than passed while it
    /// ran.
    pub listened_ms: u64,
}

/// One page of a listening history as the host reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeardPage {
    /// The usable sessions, in the reply's order.
    pub sessions: Vec<HeardSession>,
    /// The guest's mark after the page.
    pub cursor: String,
    /// Whether the guest has more right now.
    pub more: bool,
}

/// Reads one reply.
///
/// # Arguments
///
/// * `reply` - What the guest answered (untrusted).
///
/// # Returns
///
/// The page, without the sessions that hold nothing to count.
///
/// # Errors
///
/// Returns `invalid_params` for more than `MAX_LIST_PAGE` sessions or a
/// cursor over `MAX_SCALAR_BYTES` or with a NUL, which no database stores.
pub fn read_listening_history(reply: ListeningSessionsResult) -> Result<HeardPage, PluginError> {
    let fits = |len: usize, most: u32| u32::try_from(len).is_ok_and(|len| len <= most);
    if !fits(reply.items.len(), MAX_LIST_PAGE) || !fits(reply.cursor.len(), MAX_SCALAR_BYTES) {
        return Err(PluginError::invalid_params(
            "listeningSessions answered a page over the size limit",
        ));
    }
    if reply.cursor.contains('\0') {
        return Err(PluginError::invalid_params(
            "listeningSessions answered a cursor with a NUL",
        ));
    }
    let id = |text: &String| {
        !text.is_empty() && text.len() <= MAX_LISTENING_ID_BYTES && !text.contains('\0')
    };
    let time = |ms: u64| i64::try_from(ms.min(MAX_LISTENING_TIME_MS)).ok();
    let identifier = |text: Option<String>| {
        text.filter(|text| {
            !text.is_empty() && text.len() <= MAX_LISTENING_IDENTIFIER_BYTES && !text.contains('\0')
        })
    };
    let sessions = reply
        .items
        .into_iter()
        .filter_map(|session| {
            let (from, to) = (session.started_at_unix_ms, session.ended_at_unix_ms);
            if !id(&session.session_id)
                || !id(&session.external_user_id)
                || from > to
                || to > MAX_LISTENING_TIME_MS
            {
                return None;
            }
            // Leaves out a negative, infinite or missing (NaN) length.
            if !session.listened_seconds.is_finite() || session.listened_seconds < 0.0 {
                return None;
            }
            // What is left fails only by being longer than a `Duration`
            // holds, so it is capped like any other length over the span.
            let listened_ms = std::time::Duration::try_from_secs_f64(session.listened_seconds)
                .ok()
                .and_then(|heard| u64::try_from(heard.as_millis()).ok())
                .unwrap_or(u64::MAX)
                .min(to - from);
            (listened_ms > 0).then_some(HeardSession {
                session_id: session.session_id,
                external_user_id: session.external_user_id,
                asin: identifier(session.asin),
                isbn: identifier(session.isbn),
                started_at_ms: time(from)?,
                ended_at_ms: time(to)?,
                listened_ms,
            })
        })
        .collect();
    Ok(HeardPage {
        sessions,
        cursor: reply.cursor,
        more: reply.more,
    })
}

/// Decodes a reply from its own message, for the fuzzer and its seeds.
///
/// # Arguments
///
/// * `bytes` - The unpacked message (untrusted).
///
/// # Errors
///
/// Returns the Cap'n Proto error the framing or the codec reports.
pub fn decode_listening_sessions_bytes(bytes: &[u8]) -> capnp::Result<ListeningSessionsResult> {
    let reader = capnp::serialize::read_message(
        &mut std::io::Cursor::new(bytes),
        crate::feed::reader_options(bytes),
    )?;
    crate::generated::read_listening_sessions_result(
        reader.get_root::<crate::plugin_capnp::listening_sessions_result::Reader<'_>>()?,
    )
}

/// Encodes a reply as its own message, the inverse of
/// [`decode_listening_sessions_bytes`].
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_listening_sessions_bytes(reply: &ListeningSessionsResult) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::generated::write_listening_sessions_result(
        message.init_root::<crate::plugin_capnp::listening_sessions_result::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}
