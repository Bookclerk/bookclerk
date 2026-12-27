//! Shared oracle for the `exponential_histogram` fuzz target and the
//! `bookclerk-observability` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A plugin chooses the doubles, the blobs and (through sampling) the
//! weights the host aggregates into histograms. Byte 0 modulo 2 picks what
//! the rest drives:
//!
//! 0. two
//!    [`ExponentialHistogram`](bookclerk_observability::exponential::ExponentialHistogram)s
//!    with bucket budgets of their own: values recorded in either, and the
//!    second merged into the first;
//! 1. a [`DatasetMetrics`](bookclerk_observability::datasets::DatasetMetrics):
//!    points, destinations that start and stop asking for exponential
//!    buckets, and snapshots of both temporalities, optionally after enough
//!    series to pass the full-size budget or the series limit.
//!
//! The model keeps every value instead of aggregating it. The invariants:
//!
//! - nothing panics;
//! - the count is the sum of the weights, and equals the zeros plus every
//!   bucket;
//! - neither sign keeps more buckets than its budget, and the first and
//!   last bucket of a sign are in use;
//! - every bucket holds the weight of the values between its bounds, which
//!   the oracle finds by repeated squaring instead of a logarithm;
//! - the scale is no coarser than a budget made necessary;
//! - the sum, smallest and largest value match, and stay finite;
//! - a snapshot has a histogram for exactly the series the model has, and
//!   its explicit buckets count the same values.

use std::collections::BTreeMap;
use std::sync::Arc;

use bookclerk_config::telemetry_tap::{TapAggregation, TapDataPoint, TapDataset, TapDouble};
use bookclerk_observability::datasets::{DatasetMetrics, OVERFLOW_ATTRIBUTE};
use bookclerk_observability::exponential::ExponentialHistogram;
use bookclerk_observability::settings::Redaction;
use bookclerk_plugin_manifest::{HistogramKind, TemporalityKind};
use opentelemetry_proto::tonic::common::v1::{any_value, KeyValue};
use opentelemetry_proto::tonic::metrics::v1::{
    exponential_histogram_data_point::Buckets, metric::Data, ExponentialHistogramDataPoint,
    HistogramDataPoint,
};

/// Most input bytes one case reads.
const MAX_INPUT: usize = 4096;
/// Most merges in one case, so the model's values stay few.
const MAX_MERGES: usize = 8;
/// Restated: the finest scale.
const FINEST_SCALE: i32 = 20;
/// Restated: the scale at which every `f64` fits two buckets.
const COARSEST_SCALE: i32 = -11;
/// Restated: buckets per sign of a full-size histogram.
const FULL_BUDGET: u16 = 160;
/// Restated: buckets per sign past [`FULL_HISTOGRAMS`].
const COARSE_BUDGET: u16 = 20;
/// Restated: full-size histograms per temporality.
const FULL_HISTOGRAMS: usize = 8_000;
/// Restated: series per dataset.
const MAX_SERIES: usize = 1_000;
/// Doubles of the dataset, the most a point may carry.
const DOUBLES: usize = 20;
/// Position of the one double that is a sum, not a histogram.
const SUM_AT: usize = 1;
/// How near a bucket bound (as a ratio) rounding may misplace a value.
/// Placing one at the finest scale multiplies a relative error of about
/// `2^-52` by `2^20`.
const ROUNDING: f64 = 2e-9;

/// A value and how many written ones it stands for.
type Weighted = (f64, u32);

/// Runs the invariants on one input.
///
/// # Panics
///
/// When a histogram breaks one of the invariants.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT {
        return;
    }
    let mut input = Input(data);
    if input.byte() % 2 == 0 {
        check_histograms(&mut input);
    } else {
        check_datasets(&mut input);
    }
}

/// Reads the input front to back; zeros once it is spent.
struct Input<'a>(&'a [u8]);

impl Input<'_> {
    /// Whether nothing is left.
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The next byte.
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        *first
    }

    /// The next `N` bytes.
    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        std::array::from_fn(|_| self.byte())
    }

    /// The next double: any bit pattern, a small integer, a power of two or
    /// one of its neighbours, or a value at the edge of the range.
    fn double(&mut self) -> f64 {
        match self.byte() % 4 {
            0 => f64::from_bits(u64::from_le_bytes(self.bytes())),
            1 => f64::from(i16::from_le_bytes(self.bytes())),
            2 => {
                let exponent = i32::from(i16::from_le_bytes(self.bytes())) % 1100;
                let power = f64::from(exponent).exp2();
                match self.byte() % 4 {
                    0 => power,
                    1 => power.next_up(),
                    2 => power.next_down(),
                    _ => -power,
                }
            }
            _ => match self.byte() % 8 {
                0 => 0.0,
                1 => -0.0,
                2 => f64::MAX,
                3 => f64::MIN,
                4 => f64::from_bits(1),
                5 => f64::INFINITY,
                6 => f64::NAN,
                _ => f64::MIN_POSITIVE,
            },
        }
    }

    /// The next weight: 0, a power of two, or the most one can be.
    fn weight(&mut self) -> u32 {
        match self.byte() % 34 {
            0 => 0,
            33 => u32::MAX,
            power => 1 << (power - 1),
        }
    }
}

/// Values recorded into one histogram, or folded into it.
#[derive(Clone, Default)]
struct Model {
    /// Every value that counts, with its weight.
    values: Vec<Weighted>,
    /// Weighted sum, clamped as it grows; `None` when the order the parts
    /// were added in is unknown.
    sum: Option<f64>,
    /// When the histogram started.
    start: u64,
    /// Buckets per sign it may keep.
    budget: u16,
    /// Values one histogram held under one budget: each may be why the
    /// scale is as coarse as it is.
    reasons: Vec<(Vec<Weighted>, u16)>,
}

impl Model {
    /// An empty one.
    fn new(start: u64, budget: u16) -> Self {
        Self {
            values: Vec::new(),
            sum: Some(0.0),
            start,
            budget,
            reasons: Vec::new(),
        }
    }

    /// Adds `value`, unless it is not finite or stands for nothing.
    fn record(&mut self, value: f64, weight: u32) {
        if value.is_finite() && weight > 0 {
            self.values.push((value, weight));
            self.sum = self
                .sum
                .map(|sum| clamped(sum + clamped(value * f64::from(weight))));
        }
    }

    /// Folds `other` in, keeping this one's budget.
    fn merge(&mut self, other: &Self) {
        self.reasons.extend(other.reasons.iter().cloned());
        self.reasons.push((other.values.clone(), other.budget));
        self.values.extend(&other.values);
        self.sum = self.sum.zip(other.sum).map(|(a, b)| clamped(a + b));
        self.start = self.start.min(other.start);
    }

    /// Weight of every value.
    fn count(&self) -> u64 {
        self.values
            .iter()
            .map(|(_, weight)| u64::from(*weight))
            .sum()
    }

    /// Smallest and largest value.
    fn extremes(&self) -> (f64, f64) {
        self.values
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), (v, _)| {
                (low.min(*v), high.max(*v))
            })
    }

    /// Checks `point` against the values.
    fn check(&self, point: &ExponentialHistogramDataPoint) {
        assert_eq!(point.count, self.count(), "count");
        let zeros: u64 = self
            .values
            .iter()
            .filter(|(value, _)| *value == 0.0)
            .map(|(_, weight)| u64::from(*weight))
            .sum();
        assert_eq!(point.zero_count, zeros, "zeros");
        let (min, max) = self.extremes();
        assert_eq!((point.min, point.max), (Some(min), Some(max)), "extremes");
        let sum = point.sum.expect("a sum");
        assert!(sum.is_finite(), "sum {sum}");
        if let Some(expected) = self.sum {
            assert_eq!(sum, expected, "sum");
        }
        assert!(
            (COARSEST_SCALE..=FINEST_SCALE).contains(&point.scale),
            "scale {}",
            point.scale
        );
        let mut counted = zeros;
        for (negative, buckets) in [(false, &point.positive), (true, &point.negative)] {
            let magnitudes = of_sign(&self.values, negative);
            counted += check_buckets(buckets.as_ref(), &magnitudes, point.scale, self.budget);
        }
        assert_eq!(counted, point.count, "a value is in no bucket or in two");
        assert!(
            point.scale == FINEST_SCALE
                || overflows(&self.values, self.budget, point.scale + 1)
                || self.reasons.iter().any(|(values, budget)| overflows(
                    values,
                    *budget,
                    point.scale + 1
                )),
            "scale {} is coarser than any budget needs",
            point.scale
        );
    }
}

/// `value`, or the largest finite one of its sign.
fn clamped(value: f64) -> f64 {
    value.clamp(f64::MIN, f64::MAX)
}

/// Magnitudes and weights of the values below zero, or above it.
fn of_sign(values: &[Weighted], negative: bool) -> Vec<Weighted> {
    values
        .iter()
        .filter(|(value, _)| *value != 0.0 && (*value < 0.0) == negative)
        .map(|(value, weight)| (value.abs(), *weight))
        .collect()
}

/// Whether `values` may need more than `budget` buckets of one sign at
/// `scale`.
fn overflows(values: &[Weighted], budget: u16, scale: i32) -> bool {
    [false, true].into_iter().any(|negative| {
        let (low, high) = of_sign(values, negative)
            .into_iter()
            .map(|(magnitude, _)| bucket_of(magnitude, scale))
            .fold((i64::MAX, i64::MIN), |(low, high), (from, to)| {
                (low.min(from), high.max(to))
            });
        low <= high && high - low >= i64::from(budget.max(2))
    })
}

/// Checks the buckets of one sign.
///
/// # Returns
///
/// The weight they hold.
fn check_buckets(
    buckets: Option<&Buckets>,
    magnitudes: &[Weighted],
    scale: i32,
    budget: u16,
) -> u64 {
    let Some(buckets) = buckets else {
        assert!(magnitudes.is_empty(), "a sign has values and no buckets");
        return 0;
    };
    let counts = &buckets.bucket_counts;
    assert!(
        counts.len() <= usize::from(budget.max(2)),
        "{} buckets for a budget of {budget}",
        counts.len()
    );
    assert!(
        counts.first().is_some_and(|c| *c > 0) && counts.last().is_some_and(|c| *c > 0),
        "an outer bucket is empty"
    );
    // A value rounding may put in either of two buckets is counted at the
    // later one in `at_least` and at the earlier one in `at_most`.
    let mut at_least: BTreeMap<i64, u64> = BTreeMap::new();
    let mut at_most: BTreeMap<i64, u64> = BTreeMap::new();
    for (magnitude, weight) in magnitudes {
        let (from, to) = bucket_of(*magnitude, scale);
        *at_most.entry(from).or_default() += u64::from(*weight);
        *at_least.entry(to).or_default() += u64::from(*weight);
    }
    let up_to = |sums: &BTreeMap<i64, u64>, index: i64| -> u64 {
        sums.range(..=index).map(|(_, weight)| *weight).sum()
    };
    let before = i64::from(buckets.offset) - 1;
    assert_eq!(up_to(&at_least, before), 0, "values below the first bucket");
    let mut held = 0_u64;
    for (index, count) in (i64::from(buckets.offset)..).zip(counts) {
        held += count;
        let (low, high) = (up_to(&at_least, index), up_to(&at_most, index));
        assert!(
            (low..=high).contains(&held),
            "buckets up to {index} at scale {scale} hold {held}, not {low} to {high}"
        );
    }
    held
}

/// The first and last bucket `magnitude` may be in at `scale`: one bucket,
/// or two when it lies within rounding of the bound between them.
///
/// Bucket `i` holds `(2^(i / 2^scale), 2^((i + 1) / 2^scale)]`. Squaring a
/// number in `[1, 2)` yields the next binary digit of its logarithm, so no
/// logarithm is taken. Powers of two, and every bucket at scale 0 or
/// below, are exact.
fn bucket_of(magnitude: f64, scale: i32) -> (i64, i64) {
    let bits = magnitude.to_bits();
    let (field, mantissa) = (bits >> 52, bits & ((1 << 52) - 1));
    // magnitude = integer * 2^unit, subnormals included.
    let (integer, unit) = if field == 0 {
        (mantissa, -1074)
    } else {
        (
            mantissa | 1 << 52,
            i64::try_from(field).expect("11 bits") - 1075,
        )
    };
    let top = integer.ilog2();
    let exponent = unit + i64::from(top);
    let is_power = integer.is_power_of_two();
    if scale <= 0 {
        let width = 1_i64 << scale.unsigned_abs();
        let index = (exponent - i64::from(is_power)).div_euclid(width);
        return (index, index);
    }
    let steps = 1_i64 << scale.unsigned_abs();
    let base = exponent * steps;
    if is_power {
        return (base - 1, base - 1);
    }
    let mut rest = f64::from_bits(1.0_f64.to_bits() | (integer << (52 - top)) & ((1 << 52) - 1));
    let mut index = 0_i64;
    for _ in 0..scale {
        rest *= rest;
        index *= 2;
        if rest >= 2.0 {
            rest /= 2.0;
            index += 1;
        }
    }
    let from = index - i64::from(rest - 1.0 < ROUNDING);
    let to = index + i64::from(2.0 - rest < ROUNDING);
    (
        base + from.clamp(0, steps - 1),
        base + to.clamp(0, steps - 1),
    )
}

/// Drives two histograms, one of them merged into the other.
fn check_histograms(input: &mut Input<'_>) {
    let budgets: [u16; 2] = std::array::from_fn(|_| match input.byte() % 6 {
        0 => 0,
        1 => 2,
        2 => 3,
        3 => COARSE_BUDGET,
        4 => FULL_BUDGET,
        _ => u16::from(input.byte()),
    });
    let starts = [7, 5];
    let mut histograms: [ExponentialHistogram; 2] =
        std::array::from_fn(|at| ExponentialHistogram::new(starts[at], budgets[at]));
    let mut models: [Model; 2] = std::array::from_fn(|at| Model::new(starts[at], budgets[at]));
    let mut merges = 0;
    while !input.is_empty() {
        let at = match input.byte() % 8 {
            0..=3 => 0,
            4..=6 => 1,
            _ => {
                if merges < MAX_MERGES {
                    merges += 1;
                    let [first, second] = &mut histograms;
                    first.merge(second);
                    let [first, second] = &mut models;
                    first.merge(second);
                    check_histogram(&histograms[0], &models[0]);
                }
                continue;
            }
        };
        let (value, weight) = (input.double(), input.weight());
        histograms[at].record(value, weight);
        models[at].record(value, weight);
    }
    for (histogram, model) in histograms.iter().zip(&models) {
        check_histogram(histogram, model);
    }
}

/// Checks one histogram against its model.
fn check_histogram(histogram: &ExponentialHistogram, model: &Model) {
    let point = histogram.data_point(Vec::new(), None, 9);
    assert_eq!(point.is_none(), model.values.is_empty(), "a point or none");
    if let Some(point) = point {
        assert_eq!(point.start_time_unix_nano, model.start, "start");
        assert_eq!(point.time_unix_nano, 9, "time");
        model.check(&point);
    }
}

/// The blobs of one series; `None` is the overflow series.
type SeriesKey = Option<Vec<Option<String>>>;

/// Attribute text of a data point: the blob's, or `None` without one, or
/// the overflow series.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Label {
    /// A series with this blob.
    Blob(Option<String>),
    /// The overflow series.
    Overflow,
}

/// One histogram double of one series.
#[derive(Clone)]
struct DoubleModel {
    /// Every value.
    all: Model,
    /// The values since a destination asked for exponential buckets.
    exponential: Option<Model>,
}

/// Every series of one temporality.
#[derive(Default)]
struct Aggregate {
    /// Whether a destination asks for exponential buckets.
    wanted: bool,
    /// Exponential histograms kept.
    kept: usize,
    /// Series by blobs, each with its doubles by position.
    series: BTreeMap<SeriesKey, BTreeMap<usize, DoubleModel>>,
}

impl Aggregate {
    /// Adds one point.
    fn record(&mut self, point: &TapDataPoint) {
        let mut key = Some(point.blobs.clone());
        let overflow = usize::from(self.series.contains_key(&None));
        let full = self.series.len() - overflow >= MAX_SERIES;
        if full && !self.series.contains_key(&key) {
            key = None;
        }
        let doubles = self.series.entry(key).or_default();
        for (at, value) in point.doubles.iter().enumerate() {
            if at == SUM_AT {
                continue;
            }
            let start = point.time_unix_nano;
            let double = doubles.entry(at).or_insert_with(|| DoubleModel {
                all: Model::new(start, FULL_BUDGET),
                exponential: None,
            });
            double.all.record(*value, point.sample_interval);
            if double.exponential.is_none() && self.wanted {
                self.kept += 1;
                let budget = if self.kept <= FULL_HISTOGRAMS {
                    FULL_BUDGET
                } else {
                    COARSE_BUDGET
                };
                double.exponential = Some(Model::new(start, budget));
            }
            if let Some(exponential) = &mut double.exponential {
                exponential.record(*value, point.sample_interval);
            }
        }
    }

    /// Starts or stops asking for exponential buckets.
    fn keep(&mut self, wanted: bool) {
        if self.wanted && !wanted {
            self.kept = 0;
            for double in self.series.values_mut().flat_map(BTreeMap::values_mut) {
                double.exponential = None;
            }
        }
        self.wanted = wanted;
    }

    /// The histograms a request at `redaction` holds, by position and
    /// label, picked by `part`.
    fn expected(
        &self,
        redaction: Redaction,
        part: impl Fn(&DoubleModel) -> Option<&Model>,
    ) -> BTreeMap<(usize, Label), Model> {
        let mut out: BTreeMap<(usize, Label), Model> = BTreeMap::new();
        for (key, doubles) in &self.series {
            let label = match key {
                None => Label::Overflow,
                Some(blobs) => {
                    let blob = blobs.first().cloned().flatten();
                    Label::Blob(blob.map(|blob| match redaction {
                        Redaction::Secrets => blob,
                        Redaction::Reports => {
                            bookclerk_config::sanitize_for_remote_upload("kind", &blob)
                        }
                    }))
                }
            };
            for (at, double) in doubles {
                let Some(model) = part(double) else { continue };
                out.entry((*at, label.clone()))
                    .and_modify(|kept| {
                        // Which series receives the others is not part of
                        // the contract: allow the larger budget, let the
                        // smaller explain the scale, and leave the sum.
                        let mut values = kept.values.clone();
                        values.extend(&model.values);
                        kept.reasons.push((values, kept.budget.min(model.budget)));
                        kept.reasons.push((kept.values.clone(), kept.budget));
                        let budget = kept.budget.max(model.budget);
                        kept.merge(model);
                        kept.budget = budget;
                        kept.sum = None;
                    })
                    .or_insert_with(|| model.clone());
            }
        }
        out
    }
}

/// The dataset of the dataset cases: histograms but for one sum.
fn dataset() -> Arc<TapDataset> {
    Arc::new(TapDataset {
        plugin_id: "echo".to_string(),
        plugin_key: "echo".to_string(),
        dataset: "work".to_string(),
        blobs: vec!["kind".to_string()],
        doubles: (0..DOUBLES)
            .map(|at| TapDouble {
                name: format!("d{at}"),
                aggregation: if at == SUM_AT {
                    TapAggregation::Sum
                } else {
                    TapAggregation::Histogram
                },
                unit: String::new(),
            })
            .collect(),
    })
}

/// The dataset aggregation and the model of both temporalities.
struct Datasets {
    /// The dataset.
    schema: Arc<TapDataset>,
    /// What the host keeps.
    metrics: DatasetMetrics,
    /// The cumulative model.
    cumulative: Aggregate,
    /// The delta model.
    delta: Aggregate,
    /// Start of the delta interval.
    delta_start: u64,
    /// The clock, one step per operation.
    now: u64,
    /// Whether the case starts with enough series to reach a limit.
    crowded: bool,
}

impl Datasets {
    /// Adds one point.
    fn record(&mut self, blob: Option<String>, doubles: Vec<f64>, weight: u32) {
        let point = TapDataPoint {
            time_unix_nano: self.now,
            blobs: vec![blob],
            doubles,
            index: None,
            sample_interval: weight,
        };
        self.cumulative.record(&point);
        self.delta.record(&point);
        self.metrics.record(&self.schema, &[point]);
    }

    /// Starts or stops asking for exponential buckets, per temporality.
    fn keep(&mut self, cumulative: bool, delta: bool) {
        self.cumulative.keep(cumulative);
        self.delta.keep(delta);
        self.metrics
            .keep_exponential(|temporality| match temporality {
                TemporalityKind::Cumulative => cumulative,
                TemporalityKind::Delta => delta,
            });
    }

    /// Takes a snapshot and checks every request it makes.
    fn snapshot(&mut self, temporality: TemporalityKind) {
        let snapshot = self.metrics.snapshot(temporality, self.now);
        let (model, start) = match temporality {
            TemporalityKind::Cumulative => (&self.cumulative, None),
            TemporalityKind::Delta => (&self.delta, Some(self.delta_start)),
        };
        // Hiding paths in thousands of blobs is slow and changes nothing
        // about them.
        let levels: &[Redaction] = if self.crowded {
            &[Redaction::Secrets]
        } else {
            &[Redaction::Secrets, Redaction::Reports]
        };
        for &redaction in levels {
            let mut exponential = model.expected(redaction, |double| double.exponential.as_ref());
            let mut explicit = model.expected(redaction, |double| Some(&double.all));
            for histograms in [HistogramKind::Exponential, HistogramKind::Explicit] {
                let request = snapshot.request(redaction, histograms);
                let metrics = request
                    .into_iter()
                    .flat_map(|request| request.resource_metrics)
                    .flat_map(|resource| resource.scope_metrics)
                    .flat_map(|scope| scope.metrics);
                for metric in metrics {
                    let at = metric
                        .name
                        .strip_prefix("work.d")
                        .and_then(|at| at.parse::<usize>().ok());
                    match metric.data.expect("data") {
                        Data::ExponentialHistogram(data) => {
                            assert_eq!(histograms, HistogramKind::Exponential);
                            for point in data.data_points {
                                let key = (at.expect("a double"), label_of(&point.attributes));
                                let model = exponential.remove(&key).expect("one series");
                                assert_eq!(
                                    point.start_time_unix_nano,
                                    start.unwrap_or(model.start)
                                );
                                model.check(&point);
                            }
                        }
                        Data::Histogram(data) => {
                            assert_eq!(histograms, HistogramKind::Explicit);
                            for point in data.data_points {
                                let key = (at.expect("a double"), label_of(&point.attributes));
                                let model = explicit.remove(&key).expect("one series");
                                check_explicit(&model, &point);
                            }
                        }
                        Data::Sum(_) => {}
                        Data::Gauge(_) | Data::Summary(_) => panic!("no such double"),
                    }
                }
            }
            assert!(exponential.is_empty(), "a series has no exponential point");
            assert!(explicit.is_empty(), "a series has no explicit point");
        }
        if temporality == TemporalityKind::Delta {
            self.delta.series.clear();
            self.delta.kept = 0;
            self.delta_start = self.now;
        }
    }
}

/// Which series `attributes` name.
fn label_of(attributes: &[KeyValue]) -> Label {
    if attributes.iter().any(|kv| kv.key == OVERFLOW_ATTRIBUTE) {
        return Label::Overflow;
    }
    let kind = attributes.iter().find(|kv| kv.key == "kind");
    Label::Blob(kind.map(
        |kv| match kv.value.as_ref().and_then(|value| value.value.as_ref()) {
            Some(any_value::Value::StringValue(text)) => text.clone(),
            other => panic!("a blob is {other:?}"),
        },
    ))
}

/// Checks an explicit histogram: its buckets against the bounds it names.
fn check_explicit(model: &Model, point: &HistogramDataPoint) {
    assert_eq!(point.count, model.count(), "explicit count");
    let (min, max) = model.extremes();
    assert_eq!((point.min, point.max), (Some(min), Some(max)));
    let mut counts = vec![0_u64; point.explicit_bounds.len() + 1];
    for (value, weight) in &model.values {
        let at = point.explicit_bounds.partition_point(|bound| bound < value);
        counts[at] += u64::from(*weight);
    }
    assert_eq!(point.bucket_counts, counts, "explicit buckets");
}

/// Drives the dataset aggregation.
fn check_datasets(input: &mut Input<'_>) {
    let header = input.byte();
    // Series that use up the full-size budget, or the series limit.
    let (series, doubles) = match header >> 2 {
        0 => (FULL_HISTOGRAMS / (DOUBLES - 1) + 1, DOUBLES),
        1 => (MAX_SERIES, 1),
        _ => (0, 0),
    };
    let mut datasets = Datasets {
        schema: dataset(),
        metrics: DatasetMetrics::new(1),
        cumulative: Aggregate::default(),
        delta: Aggregate::default(),
        delta_start: 1,
        now: 2,
        crowded: series > 0,
    };
    datasets.keep(header & 1 != 0, header & 2 != 0);
    for at in 0..series {
        datasets.record(Some(format!("filler{at}")), vec![1.0; doubles], 1);
    }
    // Reading thousands of series is slow, so a crowded case reads once
    // before the end.
    let mut reads = if datasets.crowded { 1 } else { usize::MAX };
    while !input.is_empty() {
        datasets.now += 1;
        match input.byte() % 16 {
            read @ 0..=1 => {
                if reads > 0 {
                    reads -= 1;
                    datasets.snapshot(if read == 0 {
                        TemporalityKind::Cumulative
                    } else {
                        TemporalityKind::Delta
                    });
                }
            }
            2 => {
                let wanted = input.byte();
                datasets.keep(wanted & 1 != 0, wanted & 2 != 0);
            }
            _ => {
                let blob = match input.byte() % 6 {
                    0 => None,
                    1 => Some(String::new()),
                    2 => Some("scan".to_string()),
                    // Alike once the reports level hides the home folders.
                    3 => Some("/home/ada/one.m4b".to_string()),
                    4 => Some("/home/bob/one.m4b".to_string()),
                    _ => Some(format!("s{}", input.byte())),
                };
                // The boundary before this one lets only finite doubles and
                // weights above zero through.
                let weight = input.weight().max(1);
                let count = usize::from(input.byte() % 4);
                let doubles = (0..count)
                    .map(|_| {
                        Some(input.double())
                            .filter(|v| v.is_finite())
                            .unwrap_or(0.0)
                    })
                    .collect();
                datasets.record(blob, doubles, weight);
            }
        }
    }
    datasets.now += 1;
    datasets.snapshot(TemporalityKind::Cumulative);
    datasets.snapshot(TemporalityKind::Delta);
}
