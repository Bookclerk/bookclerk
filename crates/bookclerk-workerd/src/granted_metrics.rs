//! The `/metrics/write` route body: data points an isolate writes through a
//! `[[metrics.datasets]]` binding, parsed sans-IO so the fuzz target
//! `metrics_data_point` and the route run the same code.
//!
//! The body is JSON:
//!
//! ```json
//! {"points": [{"blobs": ["libro", null, {"b64": "q80="}], "doubles": [1.5], "indexes": ["acct"]}]}
//! ```
//!
//! A blob or index is a string, `null`, or `{"b64": "<base64>"}` for an
//! `ArrayBuffer`. Doubles are JSON numbers. The body, each point and each
//! `{"b64": ...}` value must be JSON objects: serde's derived struct
//! readers also take an array in field order, which `MapOnly` refuses.
//! The parsed points must pass
//! [`check_data_points`], so a body the route accepts is one the host
//! binding accepts.

use base64::Engine as _;
use bookclerk_plugin_abi::metrics_datasets::{check_data_points, MAX_DATA_POINTS_PER_INVOCATION};
use bookclerk_plugin_abi::{DataPoint, DataPointValue, LimitExceeded, PluginError};
use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde::Deserialize;
use std::fmt;
use std::marker::PhantomData;

/// Largest `/metrics/write` request body. A write at every limit is about
/// 8 MiB of JSON; the SDKs split writes into bodies of at most
/// [`METRICS_WRITE_CHUNK_BYTES`], so this only bounds the read.
pub const MAX_METRICS_WRITE_BODY_BYTES: u32 = 4 * 1024 * 1024;

/// The body size the SDKs aim for when they split a write.
pub const METRICS_WRITE_CHUNK_BYTES: u32 = 1024 * 1024;

/// A struct read only from a JSON object.
///
/// Derived `Deserialize` for a struct also accepts a sequence of its fields
/// in declaration order, so `[[]]` would read as `{"points": []}`. This
/// wrapper asks for a map and hands it to the derived reader, which keeps
/// its unknown-field and duplicate-field refusals.
#[derive(Debug)]
struct MapOnly<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for MapOnly<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Visits a map and nothing else.
        struct MapVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapVisitor<T> {
            type Value = MapOnly<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(MapOnly)
            }
        }

        deserializer.deserialize_map(MapVisitor(PhantomData))
    }
}

/// The `{"b64": ...}` form of a blob or index.
#[derive(Debug, Deserialize)]
struct WireBytes {
    /// Standard base64 with padding.
    b64: String,
}

/// One blob or index as JSON carries it.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum WireValue {
    /// A string.
    Text(String),
    /// Bytes, base64, from an object only.
    Bytes(MapOnly<WireBytes>),
}

/// One point as JSON carries it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePoint {
    /// Blob values.
    #[serde(default)]
    blobs: Vec<Option<WireValue>>,
    /// Double values.
    #[serde(default)]
    doubles: Vec<f64>,
    /// The index, at most one.
    #[serde(default)]
    indexes: Vec<Option<WireValue>>,
}

/// The whole body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireWrite {
    /// The points, in write order.
    points: Vec<MapOnly<WirePoint>>,
}

/// One wire value as a data point value.
fn value(wire: Option<WireValue>) -> Result<DataPointValue, PluginError> {
    match wire {
        None => Ok(DataPointValue::Null),
        Some(WireValue::Text(text)) => Ok(DataPointValue::Text(text)),
        Some(WireValue::Bytes(MapOnly(WireBytes { b64 }))) => {
            base64::engine::general_purpose::STANDARD
                .decode(b64.as_bytes())
                .map(DataPointValue::Bytes)
                .map_err(|err| {
                    PluginError::invalid_params(format!("malformed data point bytes: {err}"))
                })
        }
    }
}

/// Parses and checks a `/metrics/write` body.
///
/// # Arguments
///
/// * `body` - The request body.
///
/// # Returns
///
/// The points, each within the per-point limits, at most
/// `maxDataPointsPerInvocation` of them.
///
/// # Errors
///
/// `invalid_params` for a body that is not the JSON above or a point past
/// a limit; `limit_exceeded` for more points than one invocation writes.
pub fn parse_data_points(body: &[u8]) -> Result<Vec<DataPoint>, PluginError> {
    let MapOnly(wire): MapOnly<WireWrite> = serde_json::from_slice(body)
        .map_err(|err| PluginError::invalid_params(format!("malformed data points: {err}")))?;
    let cap = usize::try_from(MAX_DATA_POINTS_PER_INVOCATION).unwrap_or(usize::MAX);
    if wire.points.len() > cap {
        return Err(PluginError::limit_exceeded(LimitExceeded::new(
            "maxDataPointsPerInvocation",
            u64::from(MAX_DATA_POINTS_PER_INVOCATION),
            u64::try_from(wire.points.len()).unwrap_or(u64::MAX),
        )));
    }
    let points = wire
        .points
        .into_iter()
        .map(|MapOnly(point)| {
            Ok(DataPoint {
                blobs: point
                    .blobs
                    .into_iter()
                    .map(value)
                    .collect::<Result<_, PluginError>>()?,
                doubles: point.doubles,
                indexes: point
                    .indexes
                    .into_iter()
                    .map(value)
                    .collect::<Result<_, PluginError>>()?,
            })
        })
        .collect::<Result<Vec<_>, PluginError>>()?;
    check_data_points(&points, 0)?;
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_nulls_and_bytes_parse() {
        let points = parse_data_points(
            br#"{"points":[{"blobs":["libro",null,{"b64":"q80="}],"doubles":[1.5,2],"indexes":["acct"]}]}"#,
        )
        .expect("points");
        assert_eq!(
            points,
            vec![DataPoint {
                blobs: vec![
                    DataPointValue::Text("libro".into()),
                    DataPointValue::Null,
                    DataPointValue::Bytes(vec![0xab, 0xcd]),
                ],
                doubles: vec![1.5, 2.0],
                indexes: vec![DataPointValue::Text("acct".into())],
            }]
        );
    }

    #[test]
    fn malformed_and_oversized_bodies_are_refused() {
        for body in [
            &br#"{"points":[{"doubles":["1"]}]}"#[..],
            br#"{"points":[{"blobs":[{"b64":"***"}]}]}"#,
            br#"{"points":[{"extra":1}]}"#,
            br#"{"points":[{"indexes":["a","b"]}]}"#,
            br#"[]"#,
            br#"[[]]"#,
            br#"{"points":[[[],[],[]]]}"#,
            br#"{"points":[{"blobs":[["q80="]]}]}"#,
        ] {
            assert!(
                parse_data_points(body).is_err(),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
        let many = format!(r#"{{"points":[{}]}}"#, vec!["{}"; 251].join(","));
        let err = parse_data_points(many.as_bytes()).expect_err("too many");
        assert_eq!(
            err.code,
            bookclerk_plugin_abi::PluginErrorCode::LimitExceeded
        );
    }
}
