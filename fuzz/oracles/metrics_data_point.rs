//! Shared oracle for the `metrics_data_point` fuzz target and the
//! `bookclerk-workerd` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A data point is what a plugin writes on a `[[metrics.datasets]]`
//! binding. Byte 0 modulo 2 picks what the rest is:
//!
//! 0. a `/metrics/write` JSON body, which
//!    `bookclerk_workerd::granted_metrics::parse_data_points` reads;
//! 1. points built from bytes (as a native guest's Cap'n Proto
//!    `writeDataPoints` call carries them), which
//!    `bookclerk_plugin_abi::metrics_datasets::check_data_points` checks
//!    before the host samples and aggregates them.
//!
//! The invariants:
//!
//! - parsing and checking never panic;
//! - a body is accepted exactly when an independent reading of the JSON
//!   (a `serde_json::Value` walk, a strict base64 decoder of its own and a
//!   restatement of the limits) accepts it, unless the body names a key
//!   twice, which the `Value` reading cannot see: then the body the reading
//!   kept must be accepted;
//! - accepted points equal the independent reading's points;
//! - a refusal is `invalid_params`, or `limit_exceeded` for more than
//!   `maxDataPointsPerInvocation` points;
//! - built points pass the check exactly when the restated limits hold.

use bookclerk_plugin_abi::metrics_datasets::{
    check_data_points, MAX_DATA_POINTS_PER_INVOCATION, MAX_DATA_POINT_BLOBS,
    MAX_DATA_POINT_BLOB_BYTES, MAX_DATA_POINT_DOUBLES, MAX_DATA_POINT_INDEXES,
    MAX_DATA_POINT_INDEX_BYTES,
};
use bookclerk_plugin_abi::{DataPoint, DataPointValue, PluginErrorCode};
use bookclerk_workerd::granted_metrics::parse_data_points;
use serde_json::Value;

/// Largest input worth parsing; points at every limit are far smaller.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// A `u32` limit as a `usize`.
fn cap(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    if selector % 2 == 0 {
        check_body(rest);
    } else {
        check_built(rest);
    }
}

/// What the independent reading makes of a body.
enum Reading {
    /// Not the body's shape (malformed JSON, a wrong type, an unknown key,
    /// bad base64).
    Malformed,
    /// Well formed, with these points.
    Points(Vec<DataPoint>),
}

/// Checks a `/metrics/write` body against the independent reading.
fn check_body(body: &[u8]) {
    let parsed = parse_data_points(body);
    let value: Option<Value> = serde_json::from_slice(body).ok();
    let reading = value.as_ref().map_or(Reading::Malformed, read_body);
    match (&parsed, &reading) {
        (Ok(points), Reading::Points(expected)) => {
            assert_eq!(points, expected, "accepted points differ from the reading");
            assert!(limits_hold(expected), "accepted points past a limit");
        }
        (Ok(_), Reading::Malformed) => panic!("accepted a body the reading refuses"),
        (Err(err), Reading::Malformed) => assert_eq!(err.code, PluginErrorCode::InvalidParams),
        (Err(err), Reading::Points(expected)) => {
            if expected.len() > cap(MAX_DATA_POINTS_PER_INVOCATION) {
                assert_eq!(err.code, PluginErrorCode::LimitExceeded);
            } else if !limits_hold(expected) {
                assert_eq!(err.code, PluginErrorCode::InvalidParams);
            } else {
                // Well formed by the reading and within the limits: only a
                // key named twice tells the two apart, and the body the
                // reading kept must then be accepted.
                assert_eq!(err.code, PluginErrorCode::InvalidParams);
                let kept =
                    serde_json::to_vec(value.as_ref().unwrap_or(&Value::Null)).unwrap_or_default();
                assert_eq!(
                    parse_data_points(&kept).ok().as_ref(),
                    Some(expected),
                    "refused a well-formed body within the limits"
                );
            }
        }
    }
}

/// Reads a body's points the independent way.
fn read_body(value: &Value) -> Reading {
    let Some(object) = value.as_object() else {
        return Reading::Malformed;
    };
    if object.len() != 1 {
        return Reading::Malformed;
    }
    let Some(Value::Array(points)) = object.get("points") else {
        return Reading::Malformed;
    };
    let mut out = Vec::with_capacity(points.len());
    for point in points {
        let Some(fields) = point.as_object() else {
            return Reading::Malformed;
        };
        if fields
            .keys()
            .any(|key| !matches!(key.as_str(), "blobs" | "doubles" | "indexes"))
        {
            return Reading::Malformed;
        }
        let Some(blobs) = read_values(fields.get("blobs")) else {
            return Reading::Malformed;
        };
        let Some(indexes) = read_values(fields.get("indexes")) else {
            return Reading::Malformed;
        };
        let doubles = match fields.get("doubles") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                let mut doubles = Vec::with_capacity(items.len());
                for item in items {
                    let Some(number) = item.as_f64() else {
                        return Reading::Malformed;
                    };
                    doubles.push(number);
                }
                doubles
            }
            Some(_) => return Reading::Malformed,
        };
        out.push(DataPoint {
            blobs,
            doubles,
            indexes,
        });
    }
    Reading::Points(out)
}

/// Reads a `blobs` or `indexes` list; `None` when it is malformed.
fn read_values(list: Option<&Value>) -> Option<Vec<DataPointValue>> {
    let Some(list) = list else {
        return Some(Vec::new());
    };
    let items = list.as_array()?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(match item {
            Value::Null => DataPointValue::Null,
            Value::String(text) => DataPointValue::Text(text.clone()),
            Value::Object(fields) => match fields.get("b64") {
                Some(Value::String(text)) => DataPointValue::Bytes(strict_base64(text)?),
                _ => return None,
            },
            _ => return None,
        });
    }
    Some(out)
}

/// Standard base64 with canonical padding and zero trailing bits; `None`
/// for anything else.
fn strict_base64(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let pad = bytes.iter().rev().take_while(|&&b| b == b'=').count();
    if pad > 2 {
        return None;
    }
    let body = &bytes[..bytes.len() - pad];
    let mut sextets = Vec::with_capacity(body.len());
    for &b in body {
        sextets.push(match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        });
    }
    let mut out = Vec::with_capacity(sextets.len() * 3 / 4);
    for chunk in sextets.chunks(4) {
        let mut acc: u32 = 0;
        for &s in chunk {
            acc = (acc << 6) | u32::from(s);
        }
        match chunk.len() {
            4 => out.extend_from_slice(&acc.to_be_bytes()[1..]),
            3 => {
                if acc & 0b11 != 0 {
                    return None;
                }
                out.extend_from_slice(&(acc >> 2).to_be_bytes()[2..]);
            }
            2 => {
                if acc & 0b1111 != 0 {
                    return None;
                }
                out.push(u8::try_from(acc >> 4).ok()?);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The size of a blob or index, restated.
fn size(value: &DataPointValue) -> usize {
    match value {
        DataPointValue::Null => 0,
        DataPointValue::Text(text) => text.len(),
        DataPointValue::Bytes(bytes) => bytes.len(),
    }
}

/// Whether points are within every limit, restated.
fn limits_hold(points: &[DataPoint]) -> bool {
    points.len() <= cap(MAX_DATA_POINTS_PER_INVOCATION)
        && points.iter().all(|point| {
            point.blobs.len() <= cap(MAX_DATA_POINT_BLOBS)
                && point.doubles.len() <= cap(MAX_DATA_POINT_DOUBLES)
                && point.doubles.iter().all(|d| d.is_finite())
                && point.indexes.len() <= cap(MAX_DATA_POINT_INDEXES)
                && point.blobs.iter().map(size).sum::<usize>() <= cap(MAX_DATA_POINT_BLOB_BYTES)
                && point
                    .indexes
                    .iter()
                    .all(|index| size(index) <= cap(MAX_DATA_POINT_INDEX_BYTES))
        })
}

/// Builds points from bytes and checks them against the restated limits.
///
/// Each point reads a header of four bytes (blob count, double count,
/// index count, a size scale), then its values: a blob or index is a kind
/// byte (null, text or bytes) and a length that the scale multiplies, so a
/// short input still reaches the byte caps; a double is eight bytes.
fn check_built(mut rest: &[u8]) {
    let mut points = Vec::new();
    let mut written = 0u64;
    if let Some((&w, tail)) = rest.split_first() {
        written = u64::from(w);
        rest = tail;
    }
    while rest.len() >= 4 && points.len() < 300 {
        let (header, tail) = rest.split_at(4);
        rest = tail;
        let scale = usize::from(header[3]) + 1;
        let take_value = |rest: &mut &[u8]| -> DataPointValue {
            let Some((&kind, tail)) = rest.split_first() else {
                return DataPointValue::Null;
            };
            *rest = tail;
            let Some((&len, tail)) = rest.split_first() else {
                return DataPointValue::Null;
            };
            *rest = tail;
            let n = usize::from(len) * scale;
            match kind % 3 {
                0 => DataPointValue::Null,
                1 => DataPointValue::Text("é".repeat(n / 2) + &"a".repeat(n % 2)),
                _ => DataPointValue::Bytes(vec![kind; n]),
            }
        };
        let blobs = (0..usize::from(header[0] % 24))
            .map(|_| take_value(&mut rest))
            .collect();
        let mut doubles = Vec::new();
        for _ in 0..usize::from(header[1] % 24) {
            let Some((bytes, tail)) = rest.split_first_chunk::<8>() else {
                break;
            };
            rest = tail;
            doubles.push(f64::from_le_bytes(*bytes));
        }
        let indexes = (0..usize::from(header[2] % 3))
            .map(|_| take_value(&mut rest))
            .collect();
        points.push(DataPoint {
            blobs,
            doubles,
            indexes,
        });
    }
    let total = written.saturating_add(u64::try_from(points.len()).unwrap_or(u64::MAX));
    let within_count = total <= u64::from(MAX_DATA_POINTS_PER_INVOCATION);
    match check_data_points(&points, written) {
        Ok(()) => {
            assert!(within_count, "accepted past the per-invocation count");
            assert!(limits_hold(&points), "accepted a point past a limit");
        }
        Err(err) if !within_count => assert_eq!(err.code, PluginErrorCode::LimitExceeded),
        Err(err) => {
            assert_eq!(err.code, PluginErrorCode::InvalidParams);
            assert!(!limits_hold(&points), "refused points within the limits");
        }
    }
}
