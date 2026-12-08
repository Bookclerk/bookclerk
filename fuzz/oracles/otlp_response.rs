//! Oracle for the `otlp_response` fuzz target: an OTLP/HTTP receiver's
//! answer to an observability destination, as the SDKs' `otlp_outcome`
//! (`bookclerk-plugin-sdk::otlp`, `otlpOutcome`, `otlp_outcome`) turns it
//! into the outcome the host acts on.
//!
//! The receiver is outside the library: it picks the status, the
//! `Retry-After` and `Content-Type` headers and the body, and a 2xx body
//! carries an export response the SDK decodes with its own protobuf reader.
//! This file restates the rules without that reader (a separate field
//! walker over slices, a separate rejected-count reading) and holds the
//! SDK's answer to it, then checks the bounds the host relies on.
//!
//! Input layout: two bytes of status (little endian, reduced modulo 600),
//! one byte choosing the content type (see [`CONTENT_TYPES`]), one byte of
//! `Retry-After` length (`0xFF` for no header) followed by that many bytes,
//! then the body.
//!
//! The seeds also feed `packages/plugin-sdk/scripts/fixtures/otlp-response-vectors.json`
//! (see [`vector`]), which the TypeScript and Python SDKs replay.

use bookclerk_plugin_abi::{
    ObservabilityOutcome, MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_RETRY_AFTER_MS,
};
use bookclerk_plugin_sdk::otlp::{otlp_outcome, MAX_REJECTED_RECORDS, RETRYABLE_STATUSES};
use chrono::{DateTime, TimeZone as _, Utc};

/// The content types a case can name; `None` is no header.
pub const CONTENT_TYPES: [Option<&str>; 7] = [
    None,
    Some("application/json"),
    Some("Application/JSON; charset=utf-8"),
    Some("application/x-protobuf"),
    Some("text/plain; charset=utf-8"),
    Some("application/octet-stream"),
    Some("text/html"),
];

/// One decoded receiver answer.
#[derive(Debug, Clone)]
pub struct Case {
    /// The HTTP status, below 600.
    pub status: u16,
    /// The `Content-Type` header.
    pub content_type: Option<&'static str>,
    /// The `Retry-After` header, read as UTF-8 with replacement.
    pub retry_after: Option<String>,
    /// The response body.
    pub body: Vec<u8>,
}

/// The clock every case is read at: 2026-12-08T00:00:00Z.
///
/// # Panics
///
/// Never: the date is valid.
#[must_use]
#[allow(clippy::expect_used)]
pub fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 8, 0, 0, 0)
        .single()
        .expect("a valid date")
}

/// Splits fuzz input into a case.
///
/// # Returns
///
/// The case, or `None` when the input is shorter than its header.
#[must_use]
pub fn decode(data: &[u8]) -> Option<Case> {
    let (&[lo, hi, kind, length], rest) = data.split_first_chunk::<4>()?;
    let status = u16::from_le_bytes([lo, hi]) % 600;
    let content_type = CONTENT_TYPES[usize::from(kind) % CONTENT_TYPES.len()];
    let (retry_after, body) = if length == 0xFF {
        (None, rest)
    } else {
        let take = usize::from(length).min(rest.len());
        let (header, body) = rest.split_at(take);
        (Some(String::from_utf8_lossy(header).into_owned()), body)
    };
    Some(Case {
        status,
        content_type,
        retry_after,
        body: body.to_vec(),
    })
}

/// One field of a protobuf message, as the restatement reads it.
enum Wire<'a> {
    /// Wire type 0.
    Varint(u64),
    /// Wire type 2.
    Bytes(&'a [u8]),
    /// Wire types 1 and 5, skipped.
    Fixed,
}

/// Reads a base-128 varint of at most ten bytes from the front of `data`,
/// keeping the low 64 bits.
fn varint(data: &[u8]) -> Option<(u64, &[u8])> {
    let end = data.iter().take(10).position(|b| b & 0x80 == 0)?;
    let (bytes, rest) = data.split_at(end + 1);
    let value = bytes
        .iter()
        .rev()
        .fold(0u128, |acc, b| (acc << 7) | u128::from(b & 0x7f));
    // The mask keeps the low 64 bits, so the conversion cannot fail.
    let low = u64::try_from(value & u128::from(u64::MAX)).unwrap_or(u64::MAX);
    Some((low, rest))
}

/// Walks a whole message, or `None` when any part of it is malformed.
fn walk(mut data: &[u8]) -> Option<Vec<(u64, Wire<'_>)>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let (key, rest) = varint(data)?;
        let number = key >> 3;
        if number == 0 {
            return None;
        }
        let (wire, rest) = match key & 7 {
            0 => {
                let (value, rest) = varint(rest)?;
                (Wire::Varint(value), rest)
            }
            2 => {
                let (length, rest) = varint(rest)?;
                let length = usize::try_from(length).ok().filter(|n| *n <= rest.len())?;
                let (bytes, rest) = rest.split_at(length);
                (Wire::Bytes(bytes), rest)
            }
            1 => (Wire::Fixed, rest.get(8..)?),
            5 => (Wire::Fixed, rest.get(4..)?),
            _ => return None,
        };
        out.push((number, wire));
        data = rest;
    }
    Some(out)
}

/// The rejected count and message a body states, as the rules read them.
fn partial(content_type: Option<&str>, body: &[u8]) -> Option<(u64, String)> {
    if body.is_empty() {
        return None;
    }
    if json(content_type) {
        let value: serde_json::Value = serde_json::from_slice(body).ok()?;
        let object = value.as_object()?.get("partialSuccess")?.as_object()?;
        let rejected = ["rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"]
            .iter()
            .rev()
            .map(|key| object.get(*key).map_or(0, count))
            .find(|n| *n > 0)
            .unwrap_or(0);
        let message = match object.get("errorMessage") {
            Some(serde_json::Value::String(text)) => text.clone(),
            _ => String::new(),
        };
        return Some((rejected, message));
    }
    let fields = walk(body)?;
    let inner = fields.iter().find_map(|(number, wire)| match wire {
        Wire::Bytes(bytes) if *number == 1 => Some(*bytes),
        _ => None,
    })?;
    let inner = walk(inner)?;
    let rejected = inner
        .iter()
        .rev()
        .find_map(|(number, wire)| match wire {
            Wire::Varint(n) if *number == 1 => Some(*n),
            _ => None,
        })
        .unwrap_or(0)
        .min(MAX_REJECTED_RECORDS);
    let message = inner
        .iter()
        .rev()
        .find_map(|(number, wire)| match wire {
            Wire::Bytes(bytes) if *number == 2 => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        })
        .unwrap_or_default();
    Some((rejected, message))
}

/// A JSON rejected count: ASCII digits in a string, or a whole number not
/// below zero; capped at 2^53 - 1, `0` otherwise.
fn count(value: &serde_json::Value) -> u64 {
    let cap = MAX_REJECTED_RECORDS;
    match value {
        serde_json::Value::String(text) => {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return 0;
            }
            // Leading zeros do not count; past 16 digits it is over the cap.
            let digits = text.trim_start_matches('0');
            if digits.len() > 16 {
                return cap;
            }
            digits
                .bytes()
                .fold(0u64, |acc, b| acc * 10 + u64::from(b - b'0'))
                .min(cap)
        }
        serde_json::Value::Number(number) => {
            if let Some(n) = number.as_u64() {
                return n.min(cap);
            }
            match number.as_f64() {
                Some(f) if f.is_finite() && f >= 0.0 && f.trunc() == f => {
                    if f >= 9_007_199_254_740_991.0 {
                        cap
                    } else {
                        // Whole and below 2^53, so the cast is exact.
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let whole = f as u64;
                        whole
                    }
                }
                _ => 0,
            }
        }
        _ => 0,
    }
}

/// Whether the content type's media type is `application/json`.
fn json(content_type: Option<&str>) -> bool {
    let kind = content_type.unwrap_or("");
    let media = kind.split(';').next().unwrap_or_default();
    media.trim().eq_ignore_ascii_case("application/json")
}

/// The `": message"` suffix a refusal's body gives.
fn reason_suffix(content_type: Option<&str>, body: &[u8]) -> String {
    if body.is_empty() {
        return String::new();
    }
    let lower = content_type.unwrap_or("").to_ascii_lowercase();
    let message = if json(content_type) {
        match serde_json::from_slice::<serde_json::Value>(body) {
            Ok(serde_json::Value::Object(map)) => match map.get("message") {
                Some(serde_json::Value::String(text)) => text.clone(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    } else if lower.starts_with("application/x-protobuf") {
        walk(body)
            .and_then(|fields| {
                fields.into_iter().find_map(|(number, wire)| match wire {
                    Wire::Bytes(bytes) if number == 2 => {
                        Some(String::from_utf8_lossy(bytes).into_owned())
                    }
                    _ => None,
                })
            })
            .unwrap_or_default()
    } else if lower.starts_with("text/") {
        let cap = message_cap();
        String::from_utf8_lossy(body.get(..body.len().min(cap)).unwrap_or_default())
            .trim()
            .to_string()
    } else {
        String::new()
    };
    if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    }
}

/// The message cap in bytes.
fn message_cap() -> usize {
    usize::try_from(MAX_OBSERVABILITY_MESSAGE_BYTES).unwrap_or(usize::MAX)
}

/// The longest prefix of `text` within the message cap, on a character
/// boundary.
fn cut(text: &str) -> String {
    let cap = message_cap();
    let mut out = String::new();
    for ch in text.chars() {
        if out.len() + ch.len_utf8() > cap {
            break;
        }
        out.push(ch);
    }
    out
}

/// The wait a `Retry-After` header asks for, in milliseconds.
fn wait(header: Option<&str>) -> Option<u32> {
    let text = header?.trim();
    if text.is_empty() {
        return None;
    }
    let cap = u64::from(MAX_OBSERVABILITY_RETRY_AFTER_MS);
    let millis = if text.bytes().all(|b| b.is_ascii_digit()) {
        // Past ten digits the seconds are far over the cap.
        let digits = text.trim_start_matches('0');
        if digits.len() > 10 {
            cap
        } else {
            digits
                .bytes()
                .fold(0u64, |acc, b| acc * 10 + u64::from(b - b'0'))
                * 1000
        }
    } else {
        // The HTTP-date grammar is left to chrono's RFC 2822 reader; the
        // restatement covers what is done with the date.
        let at = DateTime::parse_from_rfc2822(text).ok()?;
        let ahead = at.timestamp_millis() - now().timestamp_millis();
        u64::try_from(ahead).unwrap_or(0)
    };
    u32::try_from(millis.min(cap)).ok()
}

/// The outcome the rules give a case.
#[must_use]
pub fn expected(case: &Case) -> ObservabilityOutcome {
    use bookclerk_plugin_abi::{ObservabilityPartial, ObservabilityRetry};
    if (200..300).contains(&case.status) {
        return match partial(case.content_type, &case.body) {
            Some((rejected, message)) if rejected > 0 => {
                ObservabilityOutcome::Partial(ObservabilityPartial {
                    rejected_records: rejected,
                    message: (!message.is_empty()).then(|| cut(&message)),
                })
            }
            _ => ObservabilityOutcome::Ok,
        };
    }
    let reason = cut(&format!(
        "HTTP {}{}",
        case.status,
        reason_suffix(case.content_type, &case.body)
    ));
    if RETRYABLE_STATUSES.contains(&case.status) {
        ObservabilityOutcome::Retry(ObservabilityRetry {
            retry_after_ms: wait(case.retry_after.as_deref()),
            message: Some(reason),
        })
    } else {
        ObservabilityOutcome::Failed(reason)
    }
}

/// The SDK's outcome for a case.
#[must_use]
pub fn actual(case: &Case) -> ObservabilityOutcome {
    otlp_outcome(
        case.status,
        case.retry_after.as_deref(),
        case.content_type,
        &case.body,
        now(),
    )
}

/// Holds the SDK's outcome for one input to the restatement and the bounds.
///
/// # Panics
///
/// When the SDK and the restatement disagree, or a bound is broken.
pub fn check(data: &[u8]) {
    let Some(case) = decode(data) else {
        return;
    };
    let got = actual(&case);
    assert_eq!(got, expected(&case), "{case:?}");
    let cap = message_cap();
    let prefix = format!("HTTP {}", case.status);
    match &got {
        ObservabilityOutcome::Ok => assert!((200..300).contains(&case.status)),
        ObservabilityOutcome::Partial(partial) => {
            assert!((200..300).contains(&case.status), "only a 2xx is partial");
            assert!((1..=MAX_REJECTED_RECORDS).contains(&partial.rejected_records));
            if let Some(message) = &partial.message {
                assert!(!message.is_empty() && message.len() <= cap);
            }
        }
        ObservabilityOutcome::Retry(retry) => {
            assert!(RETRYABLE_STATUSES.contains(&case.status));
            assert!(retry
                .retry_after_ms
                .is_none_or(|ms| ms <= MAX_OBSERVABILITY_RETRY_AFTER_MS));
            let message = retry.message.as_deref().unwrap_or_default();
            assert!(message.starts_with(&prefix) && message.len() <= cap);
        }
        ObservabilityOutcome::Failed(message) => {
            assert!(
                !(200..300).contains(&case.status) && !RETRYABLE_STATUSES.contains(&case.status)
            );
            assert!(message.starts_with(&prefix) && message.len() <= cap);
        }
    }
}

/// The JSON shape the TypeScript and Python SDKs give an outcome.
#[must_use]
#[allow(dead_code)] // The fuzz target checks only; the replay writes vectors.
pub fn outcome_json(outcome: &ObservabilityOutcome) -> serde_json::Value {
    use serde_json::json;
    match outcome {
        ObservabilityOutcome::Ok => json!({ "kind": "ok" }),
        ObservabilityOutcome::Partial(partial) => {
            let mut value = json!({ "rejectedRecords": partial.rejected_records });
            if let Some(message) = &partial.message {
                value["message"] = json!(message);
            }
            json!({ "kind": "partial", "value": value })
        }
        ObservabilityOutcome::Retry(retry) => {
            let mut value = json!({});
            if let Some(ms) = retry.retry_after_ms {
                value["retryAfterMs"] = json!(ms);
            }
            if let Some(message) = &retry.message {
                value["message"] = json!(message);
            }
            json!({ "kind": "retry", "value": value })
        }
        ObservabilityOutcome::Failed(message) => json!({ "kind": "failed", "value": message }),
    }
}

/// One seed as the SDK replays read it, with the Rust outcome.
#[must_use]
#[allow(dead_code)] // The fuzz target checks only; the replay writes vectors.
pub fn vector(seed: &str, case: &Case) -> serde_json::Value {
    let hex: String = case.body.iter().map(|b| format!("{b:02x}")).collect();
    serde_json::json!({
        "seed": seed,
        "status": case.status,
        "contentType": case.content_type,
        "retryAfter": case.retry_after,
        "bodyHex": hex,
        "nowMs": now().timestamp_millis(),
        "outcome": outcome_json(&actual(case)),
    })
}
