//! Custom metrics datasets: the limits on a `[[metrics.datasets]]`
//! binding's data points and the checks that apply them.
//!
//! The call, its limits and its sampling are Workers Analytics Engine's
//! `writeDataPoint({ blobs, doubles, indexes })`. Both sides of the wire
//! run [`check_data_points`]: the guest client before a write leaves, so a
//! plugin learns of a refused point without a round trip, and the host
//! server before the point reaches the metrics pipeline.

use crate::{DataPoint, DataPointValue, LimitExceeded, PluginError};

/// Most blobs one data point carries.
pub const MAX_DATA_POINT_BLOBS: u32 = crate::plugin_capnp::MAX_DATA_POINT_BLOBS;

/// Most doubles one data point carries.
pub const MAX_DATA_POINT_DOUBLES: u32 = crate::plugin_capnp::MAX_DATA_POINT_DOUBLES;

/// Most indexes one data point carries.
pub const MAX_DATA_POINT_INDEXES: u32 = crate::plugin_capnp::MAX_DATA_POINT_INDEXES;

/// Largest total size of one data point's blobs, in bytes.
pub const MAX_DATA_POINT_BLOB_BYTES: u32 = crate::plugin_capnp::MAX_DATA_POINT_BLOB_BYTES;

/// Largest data point index, in bytes.
pub const MAX_DATA_POINT_INDEX_BYTES: u32 = crate::plugin_capnp::MAX_DATA_POINT_INDEX_BYTES;

/// Most data points one invocation writes across its dataset bindings.
pub const MAX_DATA_POINTS_PER_INVOCATION: u32 = crate::plugin_capnp::MAX_DATA_POINTS_PER_INVOCATION;

/// Data points a plugin instance keeps in a minute before the host samples.
pub const DATA_POINTS_PER_MINUTE: u32 = crate::plugin_capnp::DATA_POINTS_PER_MINUTE;

/// Distinct blob combinations one dataset keeps per metrics interval.
pub const MAX_DATASET_SERIES: u32 = crate::plugin_capnp::MAX_DATASET_SERIES;

/// A `u32` limit as a `usize`.
fn cap(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The size of one blob or index, in bytes; `0` for `null`.
///
/// # Arguments
///
/// * `value` - A blob or index.
///
/// # Returns
///
/// Its UTF-8 or byte length.
#[must_use]
pub fn value_bytes(value: &DataPointValue) -> usize {
    match value {
        DataPointValue::Null => 0,
        DataPointValue::Text(text) => text.len(),
        DataPointValue::Bytes(bytes) => bytes.len(),
    }
}

/// Checks one data point against the per-point limits.
///
/// # Arguments
///
/// * `point` - The point a plugin wrote.
///
/// # Errors
///
/// `invalid_params` naming the first limit the point breaks: more than
/// [`MAX_DATA_POINT_BLOBS`] blobs, more than [`MAX_DATA_POINT_DOUBLES`]
/// doubles, a double that is not finite, more than
/// [`MAX_DATA_POINT_INDEXES`] indexes, blobs larger than
/// [`MAX_DATA_POINT_BLOB_BYTES`] together, or an index larger than
/// [`MAX_DATA_POINT_INDEX_BYTES`].
pub fn check_data_point(point: &DataPoint) -> Result<(), PluginError> {
    if point.blobs.len() > cap(MAX_DATA_POINT_BLOBS) {
        return Err(PluginError::invalid_params(format!(
            "a data point has at most {MAX_DATA_POINT_BLOBS} blobs"
        )));
    }
    if point.doubles.len() > cap(MAX_DATA_POINT_DOUBLES) {
        return Err(PluginError::invalid_params(format!(
            "a data point has at most {MAX_DATA_POINT_DOUBLES} doubles"
        )));
    }
    if point.doubles.iter().any(|d| !d.is_finite()) {
        return Err(PluginError::invalid_params(
            "a data point's doubles must be finite numbers",
        ));
    }
    if point.indexes.len() > cap(MAX_DATA_POINT_INDEXES) {
        return Err(PluginError::invalid_params(format!(
            "a data point has at most {MAX_DATA_POINT_INDEXES} index"
        )));
    }
    let blob_bytes = point
        .blobs
        .iter()
        .map(value_bytes)
        .fold(0usize, usize::saturating_add);
    if blob_bytes > cap(MAX_DATA_POINT_BLOB_BYTES) {
        return Err(PluginError::invalid_params(format!(
            "a data point's blobs total at most {MAX_DATA_POINT_BLOB_BYTES} bytes"
        )));
    }
    if point
        .indexes
        .iter()
        .any(|index| value_bytes(index) > cap(MAX_DATA_POINT_INDEX_BYTES))
    {
        return Err(PluginError::invalid_params(format!(
            "a data point's index is at most {MAX_DATA_POINT_INDEX_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Checks one `writeDataPoints` call: each point within the per-point
/// limits ([`check_data_point`]), and the invocation's total within
/// [`MAX_DATA_POINTS_PER_INVOCATION`].
///
/// # Arguments
///
/// * `points` - The points of one call, in order.
/// * `written` - Points the invocation wrote in earlier calls (`0` where
///   the caller does not count them; the host does).
///
/// # Errors
///
/// `limit_exceeded` (`maxDataPointsPerInvocation`) when the total passes
/// the limit; otherwise the first bad point's `invalid_params`, its
/// position named.
pub fn check_data_points(points: &[DataPoint], written: u64) -> Result<(), PluginError> {
    let total = written.saturating_add(u64::try_from(points.len()).unwrap_or(u64::MAX));
    if total > u64::from(MAX_DATA_POINTS_PER_INVOCATION) {
        return Err(PluginError::limit_exceeded(LimitExceeded::new(
            "maxDataPointsPerInvocation",
            u64::from(MAX_DATA_POINTS_PER_INVOCATION),
            total,
        )));
    }
    for (at, point) in points.iter().enumerate() {
        check_data_point(point).map_err(|err| {
            PluginError::invalid_params(format!("data point {at}: {}", err.message))
        })?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::PluginErrorCode;

    /// A point with `blobs` text blobs of `size` bytes each.
    fn point(blobs: usize, size: usize) -> DataPoint {
        DataPoint {
            blobs: vec![DataPointValue::Text("a".repeat(size)); blobs],
            doubles: vec![1.0],
            indexes: vec![DataPointValue::Text("x".into())],
        }
    }

    #[test]
    fn a_point_at_every_limit_passes() {
        let mut at_limit = point(20, 16384 / 20);
        at_limit.doubles = vec![0.5; 20];
        at_limit.indexes = vec![DataPointValue::Bytes(vec![7; 96])];
        assert!(check_data_point(&at_limit).is_ok());
        assert!(check_data_point(&DataPoint::default()).is_ok());
    }

    #[test]
    fn each_limit_refuses_one_past_it() {
        let cases = [
            point(21, 1),
            DataPoint {
                doubles: vec![0.0; 21],
                ..DataPoint::default()
            },
            DataPoint {
                doubles: vec![f64::NAN],
                ..DataPoint::default()
            },
            DataPoint {
                doubles: vec![f64::INFINITY],
                ..DataPoint::default()
            },
            DataPoint {
                indexes: vec![DataPointValue::Null, DataPointValue::Null],
                ..DataPoint::default()
            },
            point(2, 8193),
            DataPoint {
                indexes: vec![DataPointValue::Text("i".repeat(97))],
                ..DataPoint::default()
            },
        ];
        for case in cases {
            let err = check_data_point(&case).unwrap_err();
            assert_eq!(err.code, PluginErrorCode::InvalidParams, "{case:?}");
        }
    }

    #[test]
    fn a_call_is_refused_past_the_invocation_limit() {
        let points = vec![DataPoint::default(); 251];
        assert_eq!(
            check_data_points(&points, 0).unwrap_err().code,
            PluginErrorCode::LimitExceeded
        );
        assert!(check_data_points(&points[..250], 0).is_ok());
        assert_eq!(
            check_data_points(&points[..2], 249).unwrap_err().code,
            PluginErrorCode::LimitExceeded
        );
        let mut bad = vec![DataPoint::default(); 3];
        bad[2] = point(21, 1);
        let err = check_data_points(&bad, 0).unwrap_err();
        assert!(err.message.starts_with("data point 2:"), "{}", err.message);
    }
}
