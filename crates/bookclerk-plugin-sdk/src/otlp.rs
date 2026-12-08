//! Turns an OTLP/HTTP receiver's answer into an [`ObservabilityOutcome`].
//!
//! An observability destination receives batches whose body is already one
//! OTLP export request, so most destinations only send it and map the answer.
//! [`otlp_outcome`] follows the OTLP/HTTP specification for that answer:
//! `2xx` with an optional partial success, `408`, `429`, `502`, `503` and
//! `504` worth retrying (honouring `Retry-After`), and anything else refused
//! for good. It is sans-IO and matches the TypeScript (`otlpOutcome`) and
//! Python (`otlp_outcome`) helpers.

use bookclerk_plugin_abi::{
    ObservabilityOutcome, ObservabilityPartial, ObservabilityRetry,
    MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_RETRY_AFTER_MS,
};
use chrono::{DateTime, Utc};

/// HTTP statuses the OTLP/HTTP specification says to retry.
pub const RETRYABLE_STATUSES: [u16; 5] = [408, 429, 502, 503, 504];

/// The largest rejected-record count read from an answer (2^53 - 1).
///
/// A larger count is read as this one, so the TypeScript SDK, whose
/// numbers are exact only up to here, reads every answer as the Rust and
/// Python SDKs do.
pub const MAX_REJECTED_RECORDS: u64 = (1 << 53) - 1;

/// What an OTLP export response's `partial_success` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtlpPartialSuccess {
    /// Records (log records, spans or data points) the receiver refused.
    pub rejected: u64,
    /// The receiver's reason or warning; empty when it gave none.
    pub message: String,
}

/// Turns one OTLP/HTTP answer into an outcome.
///
/// # Arguments
///
/// * `status` - The HTTP status code.
/// * `retry_after` - The `Retry-After` header, if any.
/// * `content_type` - The `Content-Type` header, if any.
/// * `body` - The response body.
/// * `now` - The current time, for an HTTP-date `Retry-After`.
///
/// # Returns
///
/// `Ok`, `Partial` (some records refused, never retried), `Retry` (with the
/// receiver's wait, capped at [`MAX_OBSERVABILITY_RETRY_AFTER_MS`]) or
/// `Failed` with the receiver's message.
#[must_use]
pub fn otlp_outcome(
    status: u16,
    retry_after: Option<&str>,
    content_type: Option<&str>,
    body: &[u8],
    now: DateTime<Utc>,
) -> ObservabilityOutcome {
    if (200..300).contains(&status) {
        return match parse_partial_success(content_type, body) {
            Some(partial) if partial.rejected > 0 => {
                ObservabilityOutcome::Partial(ObservabilityPartial {
                    rejected_records: partial.rejected,
                    message: some_message(&partial.message),
                })
            }
            _ => ObservabilityOutcome::Ok,
        };
    }
    let reason = clip(&format!(
        "HTTP {status}{}",
        status_message(content_type, body)
    ));
    if RETRYABLE_STATUSES.contains(&status) {
        return ObservabilityOutcome::Retry(ObservabilityRetry {
            retry_after_ms: parse_retry_after(retry_after, now),
            message: Some(reason),
        });
    }
    ObservabilityOutcome::Failed(reason)
}

/// Turns a failed send (no answer at all) into an outcome worth retrying.
///
/// # Arguments
///
/// * `error` - What the HTTP client reported.
///
/// # Returns
///
/// A `Retry` outcome with no wait, so the host backs off on its own.
#[must_use]
pub fn outcome_from_network_error(error: &dyn std::fmt::Display) -> ObservabilityOutcome {
    ObservabilityOutcome::Retry(ObservabilityRetry {
        retry_after_ms: None,
        message: Some(clip(&format!("network: {error}"))),
    })
}

/// Parses a `Retry-After` header: delay seconds or an HTTP date.
///
/// # Arguments
///
/// * `value` - The header, if any.
/// * `now` - The current time.
///
/// # Returns
///
/// The wait in milliseconds, capped at [`MAX_OBSERVABILITY_RETRY_AFTER_MS`],
/// or `None` when the header is absent or unreadable.
#[must_use]
pub fn parse_retry_after(value: Option<&str>, now: DateTime<Utc>) -> Option<u32> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    let cap = u64::from(MAX_OBSERVABILITY_RETRY_AFTER_MS);
    let wait_ms = if text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse::<u64>()
            .map_or(cap, |secs| secs.saturating_mul(1000))
    } else {
        let at = DateTime::parse_from_rfc2822(text).ok()?;
        let millis = at
            .with_timezone(&Utc)
            .signed_duration_since(now)
            .num_milliseconds();
        u64::try_from(millis).unwrap_or(0)
    };
    u32::try_from(wait_ms.min(cap)).ok()
}

/// Reads the `partial_success` of an OTLP export response, in either
/// encoding.
///
/// The three signals share its layout: field 1 holds the rejected count,
/// field 2 the message.
///
/// # Arguments
///
/// * `content_type` - The `Content-Type` header, if any.
/// * `body` - The response body.
///
/// # Returns
///
/// The partial success, or `None` when the body has none or cannot be read
/// (an unreadable `2xx` body still means the batch was taken).
#[must_use]
pub fn parse_partial_success(
    content_type: Option<&str>,
    body: &[u8],
) -> Option<OtlpPartialSuccess> {
    if body.is_empty() {
        return None;
    }
    if is_json(content_type) {
        let parsed: serde_json::Value = serde_json::from_slice(body).ok()?;
        let partial = parsed.get("partialSuccess")?.as_object()?;
        let mut rejected = 0;
        for key in ["rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"] {
            let count = partial.get(key).map_or(0, json_count);
            if count > 0 {
                rejected = count;
            }
        }
        let message = partial
            .get("errorMessage")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        return Some(OtlpPartialSuccess { rejected, message });
    }
    let outer = protobuf_fields(body)?;
    let inner = outer.iter().find_map(|field| match field {
        (1, Field::Bytes(bytes)) => Some(*bytes),
        _ => None,
    })?;
    let mut partial = OtlpPartialSuccess {
        rejected: 0,
        message: String::new(),
    };
    for field in protobuf_fields(inner)? {
        match field {
            (1, Field::Varint(count)) => partial.rejected = count.min(MAX_REJECTED_RECORDS),
            (2, Field::Bytes(bytes)) => {
                partial.message = String::from_utf8_lossy(bytes).into_owned()
            }
            _ => {}
        }
    }
    Some(partial)
}

/// Reads a JSON rejected count: a string of ASCII digits (protobuf JSON's
/// spelling of a 64-bit integer) or a whole, non-negative number.
///
/// # Returns
///
/// The count, at most [`MAX_REJECTED_RECORDS`]; `0` for anything else.
fn json_count(value: &serde_json::Value) -> u64 {
    let count = match value {
        serde_json::Value::String(text)
            if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) =>
        {
            text.parse::<u64>().unwrap_or(u64::MAX)
        }
        serde_json::Value::Number(number) => match number.as_u64() {
            Some(count) => count,
            None => number
                .as_f64()
                .filter(|n| n.is_finite() && *n > 0.0 && n.fract() == 0.0)
                // A whole float prints as its digits, so this reads it
                // exactly; one past `u64` saturates and is capped below.
                .map_or(0, |n| format!("{n:.0}").parse::<u64>().unwrap_or(u64::MAX)),
        },
        _ => 0,
    };
    count.min(MAX_REJECTED_RECORDS)
}

/// Says whether a content type is `application/json` (parameters ignored).
fn is_json(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
}

/// One protobuf field value this module reads.
enum Field<'a> {
    /// A varint field.
    Varint(u64),
    /// A length-delimited field.
    Bytes(&'a [u8]),
}

/// Splits a protobuf message into varint and length-delimited fields,
/// skipping fixed-width ones.
///
/// # Returns
///
/// `(field number, value)` pairs, or `None` when the message is malformed.
fn protobuf_fields(data: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    let mut fields = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let (tag, next) = read_varint(data, at)?;
        at = next;
        let number = tag >> 3;
        if number == 0 {
            return None;
        }
        match tag & 7 {
            0 => {
                let (value, next) = read_varint(data, at)?;
                fields.push((number, Field::Varint(value)));
                at = next;
            }
            2 => {
                let (length, next) = read_varint(data, at)?;
                let length = usize::try_from(length).ok()?;
                let end = next.checked_add(length).filter(|end| *end <= data.len())?;
                fields.push((number, Field::Bytes(data.get(next..end)?)));
                at = end;
            }
            1 => at = at.checked_add(8).filter(|end| *end <= data.len())?,
            5 => at = at.checked_add(4).filter(|end| *end <= data.len())?,
            _ => return None,
        }
    }
    Some(fields)
}

/// Reads one base-128 varint starting at `at`.
///
/// # Returns
///
/// The value and the offset after it, or `None` past the end or past ten
/// bytes.
fn read_varint(data: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for i in 0..10 {
        let byte = *data.get(at.checked_add(i)?)?;
        value |= u64::from(byte & 0x7f).checked_shl(u32::try_from(7 * i).ok()?)?;
        if byte & 0x80 == 0 {
            return Some((value, at + i + 1));
        }
    }
    None
}

/// Reads the message of an error body (`google.rpc.Status`), if any.
///
/// # Returns
///
/// `": <message>"`, or an empty string.
fn status_message(content_type: Option<&str>, body: &[u8]) -> String {
    if body.is_empty() {
        return String::new();
    }
    let kind = content_type.unwrap_or_default().to_ascii_lowercase();
    let message = if is_json(content_type) {
        serde_json::from_slice::<serde_json::Value>(body)
            .ok()
            .and_then(|value| value.get("message")?.as_str().map(str::to_owned))
            .unwrap_or_default()
    } else if kind.starts_with("application/x-protobuf") {
        protobuf_fields(body)
            .and_then(|fields| {
                fields.into_iter().find_map(|field| match field {
                    (2, Field::Bytes(bytes)) => Some(String::from_utf8_lossy(bytes).into_owned()),
                    _ => None,
                })
            })
            .unwrap_or_default()
    } else if kind.starts_with("text/") {
        let cap = usize::try_from(MAX_OBSERVABILITY_MESSAGE_BYTES).unwrap_or(usize::MAX);
        String::from_utf8_lossy(body.get(..cap.min(body.len())).unwrap_or_default())
            .trim()
            .to_owned()
    } else {
        String::new()
    };
    if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    }
}

/// Clips a message, or `None` when it is empty.
fn some_message(message: &str) -> Option<String> {
    (!message.is_empty()).then(|| clip(message))
}

/// Cuts a message to [`MAX_OBSERVABILITY_MESSAGE_BYTES`] on a character
/// boundary.
fn clip(message: &str) -> String {
    let cap = usize::try_from(MAX_OBSERVABILITY_MESSAGE_BYTES).unwrap_or(usize::MAX);
    if message.len() <= cap {
        return message.to_owned();
    }
    let mut end = cap;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message.get(..end).unwrap_or_default().to_owned()
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-08T00:00:00Z")
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or_default()
    }

    fn varint(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = u8::try_from(n & 0x7f).unwrap_or(0);
            n >>= 7;
            if n == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn protobuf_response(rejected: u64, message: &str) -> Vec<u8> {
        let mut inner = vec![0x08];
        inner.extend(varint(rejected));
        inner.push(0x12);
        inner.extend(varint(message.len() as u64));
        inner.extend(message.as_bytes());
        let mut out = vec![0x0a];
        out.extend(varint(inner.len() as u64));
        out.extend(inner);
        out
    }

    #[test]
    fn success_and_partial_success() {
        assert_eq!(
            otlp_outcome(200, None, Some("application/x-protobuf"), b"", now()),
            ObservabilityOutcome::Ok
        );
        let warning = br#"{"partialSuccess":{"errorMessage":"slow"}}"#;
        assert_eq!(
            otlp_outcome(200, None, Some("application/json"), warning, now()),
            ObservabilityOutcome::Ok
        );
        for key in ["rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"] {
            let body = format!(r#"{{"partialSuccess":{{"{key}":"3","errorMessage":"bad"}}}}"#);
            assert_eq!(
                otlp_outcome(
                    200,
                    None,
                    Some("application/json; charset=utf-8"),
                    body.as_bytes(),
                    now()
                ),
                ObservabilityOutcome::Partial(ObservabilityPartial {
                    rejected_records: 3,
                    message: Some("bad".into())
                })
            );
        }
        assert_eq!(
            otlp_outcome(
                200,
                None,
                Some("application/x-protobuf"),
                &protobuf_response(7, "too old"),
                now()
            ),
            ObservabilityOutcome::Partial(ObservabilityPartial {
                rejected_records: 7,
                message: Some("too old".into())
            })
        );
        assert_eq!(
            otlp_outcome(200, None, None, &[0x0a, 0x7f], now()),
            ObservabilityOutcome::Ok
        );
    }

    #[test]
    fn retry_and_failure() {
        for status in RETRYABLE_STATUSES {
            assert_eq!(
                otlp_outcome(status, Some("2"), None, b"", now()),
                ObservabilityOutcome::Retry(ObservabilityRetry {
                    retry_after_ms: Some(2000),
                    message: Some(format!("HTTP {status}"))
                })
            );
        }
        assert_eq!(
            otlp_outcome(
                400,
                None,
                Some("application/json"),
                br#"{"code":3,"message":"bad payload"}"#,
                now()
            ),
            ObservabilityOutcome::Failed("HTTP 400: bad payload".into())
        );
        assert_eq!(
            otlp_outcome(401, None, Some("text/plain"), b"no key\n", now()),
            ObservabilityOutcome::Failed("HTTP 401: no key".into())
        );
        assert_eq!(
            otlp_outcome(
                403,
                None,
                Some("application/x-protobuf"),
                b"\x08\x10\x12\x04nope",
                now()
            ),
            ObservabilityOutcome::Failed("HTTP 403: nope".into())
        );
        let long = "é".repeat(2000);
        let ObservabilityOutcome::Failed(message) =
            otlp_outcome(400, None, Some("text/plain"), long.as_bytes(), now())
        else {
            panic!("expected failed");
        };
        assert!(message.len() <= MAX_OBSERVABILITY_MESSAGE_BYTES as usize);
        assert_eq!(
            outcome_from_network_error(&"refused"),
            ObservabilityOutcome::Retry(ObservabilityRetry {
                retry_after_ms: None,
                message: Some("network: refused".into())
            })
        );
    }

    #[test]
    fn retry_after_forms() {
        assert_eq!(parse_retry_after(None, now()), None);
        assert_eq!(parse_retry_after(Some(""), now()), None);
        assert_eq!(parse_retry_after(Some("soon"), now()), None);
        assert_eq!(parse_retry_after(Some("0"), now()), Some(0));
        assert_eq!(
            parse_retry_after(Some("Tue, 08 Dec 2026 00:00:30 GMT"), now()),
            Some(30_000)
        );
        assert_eq!(
            parse_retry_after(Some("Mon, 07 Dec 2026 00:00:00 GMT"), now()),
            Some(0)
        );
        assert_eq!(
            parse_retry_after(Some("99999"), now()),
            Some(MAX_OBSERVABILITY_RETRY_AFTER_MS)
        );
        assert_eq!(
            parse_retry_after(Some(&"9".repeat(400)), now()),
            Some(MAX_OBSERVABILITY_RETRY_AFTER_MS)
        );
    }

    #[test]
    fn arbitrary_bodies_never_panic() {
        let mut state = 7u64;
        for _ in 0..2000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let len = usize::try_from(state >> 58).unwrap_or(0);
            let body: Vec<u8> = (0..len)
                .map(|i| u8::try_from((state >> (i % 56)) & 0xff).unwrap_or(0))
                .collect();
            for kind in ["application/x-protobuf", "application/json", "text/plain"] {
                assert!(matches!(
                    otlp_outcome(200, None, Some(kind), &body, now()),
                    ObservabilityOutcome::Ok | ObservabilityOutcome::Partial(_)
                ));
                assert!(matches!(
                    otlp_outcome(400, None, Some(kind), &body, now()),
                    ObservabilityOutcome::Failed(_)
                ));
            }
        }
    }
}
