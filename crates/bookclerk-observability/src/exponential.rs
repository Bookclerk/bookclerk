//! Base-2 exponential histograms for the custom metrics datasets, as the
//! OpenTelemetry SDKs build them.
//!
//! At scale `s` the bucket with index `i` holds the magnitudes in
//! `(base^i, base^(i + 1)]`, where `base = 2^(2^-s)`. A histogram starts at
//! the finest scale and halves its resolution, merging neighbouring
//! buckets, whenever its values no longer fit the buckets it may keep.
//! Counts are weighted, because a sampled data point stands for several
//! written ones.

use opentelemetry_proto::tonic::common::v1::KeyValue;
use opentelemetry_proto::tonic::metrics::v1::{
    exponential_histogram_data_point::Buckets as OtlpBuckets, ExponentialHistogramDataPoint,
};

/// Finest scale, where every histogram starts; the SDKs' default.
pub const MAX_SCALE: u8 = 20;

/// Most buckets per sign; the SDKs' default.
pub const MAX_BUCKETS: u16 = 160;

/// Bits of an `f64` mantissa.
const MANTISSA_BITS: u32 = f64::MANTISSA_DIGITS - 1;

/// The buckets of one sign, dense from the lowest index in use.
#[derive(Debug, Clone, Default, PartialEq)]
struct Buckets {
    /// Index of the first entry of `counts`.
    offset: i32,
    /// Weighted count per bucket; empty until a value lands here.
    counts: Vec<u64>,
}

impl Buckets {
    /// Lowest and highest index in use, `None` when empty.
    fn range(&self) -> Option<(i32, i32)> {
        let len = i32::try_from(self.counts.len()).ok()?;
        (len > 0).then(|| (self.offset, self.offset + len - 1))
    }

    /// Adds `count` to the bucket at `index`, growing to reach it. The
    /// caller has made the range fit.
    fn add(&mut self, index: i32, count: u64) {
        if self.counts.is_empty() {
            self.offset = index;
        }
        if let Ok(missing @ 1..) = usize::try_from(self.offset - index) {
            self.counts
                .splice(0..0, std::iter::repeat_n(0, missing))
                .for_each(drop);
            self.offset = index;
        }
        let Ok(at) = usize::try_from(index - self.offset) else {
            return;
        };
        if self.counts.len() <= at {
            self.counts.resize(at + 1, 0);
        }
        if let Some(bucket) = self.counts.get_mut(at) {
            *bucket = bucket.saturating_add(count);
        }
    }

    /// Merges every `2^by` neighbouring buckets into one.
    fn downscale(&mut self, by: u32) {
        let old = std::mem::take(self);
        for (index, count) in (old.offset..).zip(old.counts) {
            self.add(index >> by, count);
        }
    }

    /// The OTLP form, `None` when empty.
    fn otlp(&self) -> Option<OtlpBuckets> {
        (!self.counts.is_empty()).then(|| OtlpBuckets {
            offset: self.offset,
            bucket_counts: self.counts.clone(),
        })
    }
}

/// One exponential histogram.
#[derive(Debug, Clone, PartialEq)]
pub struct ExponentialHistogram {
    /// When it started, in nanoseconds since the Unix epoch.
    start: u64,
    /// Most buckets per sign.
    max_buckets: u16,
    /// Resolution: each step down merges the buckets in pairs.
    scale: i32,
    /// Weighted count of every value.
    count: u64,
    /// Weighted sum.
    sum: f64,
    /// Smallest value.
    min: f64,
    /// Largest value.
    max: f64,
    /// Weighted count of zeros.
    zeros: u64,
    /// Buckets of the positive values.
    positive: Buckets,
    /// Buckets of the negative values, by magnitude.
    negative: Buckets,
}

impl ExponentialHistogram {
    /// An empty histogram.
    ///
    /// # Arguments
    ///
    /// * `start` - When it starts, in nanoseconds since the Unix epoch.
    /// * `max_buckets` - Most buckets it keeps per sign, at least 2.
    #[must_use]
    pub fn new(start: u64, max_buckets: u16) -> Self {
        Self {
            start,
            max_buckets: max_buckets.max(2),
            scale: i32::from(MAX_SCALE),
            count: 0,
            sum: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            zeros: 0,
            positive: Buckets::default(),
            negative: Buckets::default(),
        }
    }

    /// Adds one finite value that stands for `weight` written ones; any
    /// other value is ignored, as the SDKs do.
    pub fn record(&mut self, value: f64, weight: u32) {
        if !value.is_finite() || weight == 0 {
            return;
        }
        let weight_count = u64::from(weight);
        self.count = self.count.saturating_add(weight_count);
        self.sum =
            crate::datasets::finite(self.sum + crate::datasets::finite(value * f64::from(weight)));
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        if value == 0.0 {
            self.zeros = self.zeros.saturating_add(weight_count);
            return;
        }
        let magnitude = value.abs();
        let is_negative = value < 0.0;
        let index = bucket_index(magnitude, self.scale);
        let used = if is_negative {
            self.negative.range()
        } else {
            self.positive.range()
        };
        let (low, high) = used.map_or((index, index), |(low, high)| {
            (low.min(index), high.max(index))
        });
        self.downscale(steps_to_fit(low, high, self.max_buckets));
        let index = bucket_index(magnitude, self.scale);
        if is_negative {
            self.negative.add(index, weight_count);
        } else {
            self.positive.add(index, weight_count);
        }
    }

    /// Folds `other` into this histogram, at the coarser of the two scales
    /// or below it.
    pub fn merge(&mut self, other: &Self) {
        self.start = self.start.min(other.start);
        self.count = self.count.saturating_add(other.count);
        self.sum = crate::datasets::finite(self.sum + other.sum);
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
        self.zeros = self.zeros.saturating_add(other.zeros);
        let mut other = other.clone();
        let scale = self.scale.min(other.scale);
        self.downscale(self.scale.abs_diff(scale));
        other.downscale(other.scale.abs_diff(scale));
        let steps = [
            (&self.positive, &other.positive),
            (&self.negative, &other.negative),
        ]
        .into_iter()
        .filter_map(|(a, b)| {
            // A sign only `other` has must fit too: it may keep more buckets.
            let (low, high) = [a.range(), b.range()]
                .into_iter()
                .flatten()
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
            Some(steps_to_fit(low, high, self.max_buckets))
        })
        .max()
        .unwrap_or(0);
        self.downscale(steps);
        other.downscale(steps);
        for (mine, theirs) in [
            (&mut self.positive, other.positive),
            (&mut self.negative, other.negative),
        ] {
            for (index, count) in (theirs.offset..).zip(theirs.counts) {
                mine.add(index, count);
            }
        }
    }

    /// The histogram as an OTLP data point.
    ///
    /// # Arguments
    ///
    /// * `attributes` - The series' attributes.
    /// * `interval_start` - Start of a delta interval; a cumulative point
    ///   passes `None` and starts when the histogram did.
    /// * `now` - When it was read, in nanoseconds since the Unix epoch.
    ///
    /// # Returns
    ///
    /// The point, or `None` when nothing was recorded.
    #[must_use]
    pub fn data_point(
        &self,
        attributes: Vec<KeyValue>,
        interval_start: Option<u64>,
        now: u64,
    ) -> Option<ExponentialHistogramDataPoint> {
        (self.count > 0).then(|| ExponentialHistogramDataPoint {
            attributes,
            start_time_unix_nano: interval_start.unwrap_or(self.start),
            time_unix_nano: now,
            count: self.count,
            sum: Some(self.sum),
            scale: self.scale,
            zero_count: self.zeros,
            positive: self.positive.otlp(),
            negative: self.negative.otlp(),
            min: Some(self.min),
            max: Some(self.max),
            ..ExponentialHistogramDataPoint::default()
        })
    }

    /// Lowers the scale by `steps`.
    fn downscale(&mut self, steps: u32) {
        if steps == 0 {
            return;
        }
        self.scale = self.scale.saturating_sub_unsigned(steps);
        self.positive.downscale(steps);
        self.negative.downscale(steps);
    }
}

/// How many times the resolution must halve before the buckets `low..=high`
/// number at most `max_buckets`.
fn steps_to_fit(mut low: i32, mut high: i32, max_buckets: u16) -> u32 {
    let mut steps = 0;
    while high.abs_diff(low) >= u32::from(max_buckets) {
        low >>= 1;
        high >>= 1;
        steps += 1;
    }
    steps
}

/// The index of the bucket holding `magnitude` at `scale`.
///
/// Exact powers of two are bucket bounds at every scale and land in the
/// bucket they close; other values are placed by their logarithm, as the
/// SDKs do.
fn bucket_index(magnitude: f64, scale: i32) -> i32 {
    let (fraction, exponent) = split(magnitude);
    // fraction * 2^exponent with fraction in [1, 2): a power of two closes
    // the bucket below.
    let is_power = fraction == 1.0;
    let Ok(up) = u32::try_from(scale) else {
        return (exponent - i32::from(is_power)) >> scale.unsigned_abs();
    };
    let steps = 1_i32 << up;
    if is_power {
        return exponent * steps - 1;
    }
    // The logarithm lies in (0, 1), so the product is below 2^20 and the
    // cast only drops its fraction.
    #[allow(clippy::cast_possible_truncation)]
    let within = (fraction.log2() * f64::from(steps)).ceil() as i32;
    exponent * steps + within.clamp(1, steps) - 1
}

/// Splits a positive finite value into a fraction in `[1, 2)` and a power
/// of two.
fn split(value: f64) -> (f64, i32) {
    if value < f64::MIN_POSITIVE {
        // Subnormal: lift it into the normal range first.
        let lift = f64::from_bits(u64::from(1023 + MANTISSA_BITS) << MANTISSA_BITS);
        let (fraction, exponent) = split(value * lift);
        return (fraction, exponent - 52);
    }
    let bits = value.to_bits();
    let exponent = i32::try_from((bits >> MANTISSA_BITS) & 0x7ff).unwrap_or(0) - 1023;
    let mantissa = bits & ((1 << MANTISSA_BITS) - 1);
    (f64::from_bits(1.0_f64.to_bits() | mantissa), exponent)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A histogram of `values`, each of weight 1.
    fn of(values: &[f64], max_buckets: u16) -> ExponentialHistogram {
        let mut histogram = ExponentialHistogram::new(1, max_buckets);
        for value in values {
            histogram.record(*value, 1);
        }
        histogram
    }

    /// The bounds of bucket `index` at `scale`.
    fn bounds(index: i32, scale: i32) -> (f64, f64) {
        let width = 2f64.powi(-scale);
        (
            (f64::from(index) * width).exp2(),
            (f64::from(index + 1) * width).exp2(),
        )
    }

    #[test]
    fn a_value_lies_inside_its_bucket_at_every_scale() {
        for scale in -10..=i32::from(MAX_SCALE) {
            for value in [
                0.001, 0.25, 0.3, 0.999, 1.0, 1.000_001, 1.5, 2.0, 3.0, 4.0, 1e-9, 12_345.678, 1e15,
            ] {
                let (low, high) = bounds(bucket_index(value, scale), scale);
                let slack = value * 1e-9;
                assert!(
                    low - slack <= value && value <= high + slack,
                    "{value} at scale {scale}: ({low}, {high}]"
                );
            }
        }
        // Powers of two are bounds, and a bound belongs to the bucket below.
        assert_eq!(bucket_index(1.0, 0), -1);
        assert_eq!(bucket_index(1.0, 20), -1);
        assert_eq!(bucket_index(2.0, 3), 7);
        assert_eq!(bucket_index(4.0, -1), 0);
        assert_eq!(bucket_index(4.1, -1), 1);
        // The extremes of f64.
        assert_eq!(bucket_index(f64::from_bits(1), 0), -1075);
        assert_eq!(bucket_index(f64::MIN_POSITIVE, 0), -1023);
        assert_eq!(bucket_index(f64::MAX, 0), 1023);
    }

    #[test]
    fn the_scale_drops_until_the_values_fit() {
        let one = of(&[3.0], MAX_BUCKETS);
        assert_eq!(one.scale, 20);
        assert_eq!(one.positive.counts, [1]);

        let values = [1e-3, 0.5, 1.0, 7.0, 1e4];
        for max_buckets in [2, 20, MAX_BUCKETS] {
            let wide = of(&values, max_buckets);
            assert!(wide.positive.counts.len() <= usize::from(max_buckets));
            assert_eq!(wide.positive.counts.iter().sum::<u64>(), 5);
            for value in values {
                let at = bucket_index(value, wide.scale) - wide.positive.offset;
                let at = usize::try_from(at).unwrap();
                assert!(wide.positive.counts[at] > 0, "{value}");
            }
        }
        // One step finer would not fit.
        let wide = of(&values, MAX_BUCKETS);
        let finer = wide.scale + 1;
        assert!(
            bucket_index(1e4, finer) - bucket_index(1e-3, finer) >= i32::from(MAX_BUCKETS),
            "scale {}",
            wide.scale
        );
        let all = of(&[f64::from_bits(1), f64::MAX], 2);
        assert_eq!(all.positive.counts.iter().sum::<u64>(), 2);
        assert!(all.scale >= -11, "{}", all.scale);
    }

    #[test]
    fn signs_zeros_and_weights_are_counted() {
        let mut histogram = ExponentialHistogram::new(5, MAX_BUCKETS);
        histogram.record(-2.0, 3);
        histogram.record(0.0, 2);
        histogram.record(4.0, 1);
        histogram.record(f64::NAN, 1);
        histogram.record(f64::INFINITY, 1);
        histogram.record(9.0, 0);
        let point = histogram.data_point(Vec::new(), None, 9).unwrap();
        assert_eq!((point.start_time_unix_nano, point.time_unix_nano), (5, 9));
        assert_eq!((point.count, point.zero_count), (6, 2));
        assert_eq!(point.sum, Some(-2.0));
        assert_eq!((point.min, point.max), (Some(-2.0), Some(4.0)));
        assert_eq!(point.negative.unwrap().bucket_counts, [3]);
        assert_eq!(point.positive.unwrap().bucket_counts, [1]);
        assert_eq!(
            histogram
                .data_point(Vec::new(), Some(7), 9)
                .unwrap()
                .start_time_unix_nano,
            7
        );
        assert!(ExponentialHistogram::new(1, 2)
            .data_point(Vec::new(), None, 2)
            .is_none());
    }

    #[test]
    fn merging_equals_recording_everything_once() {
        let (a, b) = ([0.01, 0.2, -3.0, 0.0], [5.0, 700.0, -0.5]);
        let mut merged = of(&a, MAX_BUCKETS);
        merged.merge(&of(&b, MAX_BUCKETS));
        let whole = of(&[a.as_slice(), &b].concat(), MAX_BUCKETS);
        assert_eq!(merged.scale, whole.scale);
        assert_eq!(merged.positive, whole.positive);
        assert_eq!(merged.negative, whole.negative);
        assert_eq!((merged.count, merged.zeros), (whole.count, whole.zeros));
        let mut empty = ExponentialHistogram::new(1, MAX_BUCKETS);
        empty.merge(&whole);
        assert_eq!(empty, whole);
    }

    #[test]
    fn merging_a_finer_histogram_keeps_to_the_receivers_buckets() {
        for sign in [1.0, -1.0] {
            let values = [sign, sign * 1.000_02];
            let fine = of(&values, MAX_BUCKETS);
            assert!(fine.positive.counts.len() + fine.negative.counts.len() > 20);
            let mut coarse = of(&[0.0], 20);
            coarse.merge(&fine);
            assert_eq!(coarse, of(&[0.0, values[0], values[1]], 20));
        }
    }
}
