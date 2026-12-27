//! Tests of the dataset aggregation.

use super::*;
use bookclerk_config::telemetry_tap::TapDouble;
use opentelemetry_proto::tonic::metrics::v1::metric::Data;

/// The `downloads` dataset of plugin `libro`: blobs `store`, `title`;
/// doubles `bytes` (histogram, `By`), `count` (sum), `speed` (last value),
/// `peak` (max).
fn downloads() -> Arc<TapDataset> {
    Arc::new(TapDataset {
        plugin_id: "libro".into(),
        plugin_key: "libro".into(),
        dataset: "downloads".into(),
        blobs: vec!["store".into(), "title".into()],
        doubles: vec![
            TapDouble {
                name: "bytes".into(),
                aggregation: TapAggregation::Histogram,
                unit: "By".into(),
            },
            TapDouble {
                name: "count".into(),
                aggregation: TapAggregation::Sum,
                unit: String::new(),
            },
            TapDouble {
                name: "speed".into(),
                aggregation: TapAggregation::LastValue,
                unit: String::new(),
            },
            TapDouble {
                name: "peak".into(),
                aggregation: TapAggregation::Max,
                unit: String::new(),
            },
        ],
    })
}

/// A point with `blobs` and `doubles`, standing for `weight` written ones.
fn point(time: u64, blobs: &[&str], doubles: &[f64], weight: u32) -> TapDataPoint {
    TapDataPoint {
        time_unix_nano: time,
        blobs: blobs.iter().map(|b| Some((*b).to_string())).collect(),
        doubles: doubles.to_vec(),
        index: None,
        sample_interval: weight,
    }
}

/// The metric named `name` in the request.
fn metric<'a>(request: &'a ExportMetricsServiceRequest, name: &str) -> &'a Metric {
    request
        .resource_metrics
        .iter()
        .flat_map(|r| &r.scope_metrics)
        .flat_map(|s| &s.metrics)
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("no metric {name}"))
}

/// The string value of attribute `key`.
fn attribute<'a>(attributes: &'a [KeyValue], key: &str) -> Option<&'a str> {
    attributes.iter().find(|kv| kv.key == key).and_then(|kv| {
        match kv.value.as_ref().and_then(|v| v.value.as_ref()) {
            Some(any_value::Value::StringValue(text)) => Some(text.as_str()),
            _ => None,
        }
    })
}

#[test]
fn doubles_aggregate_as_declared_and_weights_count() {
    let metrics = DatasetMetrics::new(1);
    let dataset = downloads();
    metrics.record(
        &dataset,
        &[
            point(10, &["libro", "Dune"], &[7.0, 1.0, 3.0, 2.0], 1),
            point(20, &["libro", "Dune"], &[600.0, 1.0, 5.0, 9.0], 4),
        ],
    );
    let snapshot = metrics.snapshot(TemporalityKind::Cumulative, 30);
    let request = snapshot
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("request");
    let scope = &request.resource_metrics[0].scope_metrics[0];
    assert_eq!(scope.scope.as_ref().map(|s| s.name.as_str()), Some("libro"));

    let Some(Data::Sum(points)) = &metric(&request, "downloads.data_points").data else {
        panic!("data_points is a sum");
    };
    assert!(points.is_monotonic);
    assert_eq!(
        points.data_points[0].value,
        Some(number_data_point::Value::AsInt(5))
    );
    let attributes = &points.data_points[0].attributes;
    assert_eq!(attribute(attributes, "store"), Some("libro"));
    assert_eq!(attribute(attributes, "title"), Some("Dune"));
    assert_eq!(attribute(attributes, PLUGIN_ATTRIBUTE), Some("libro"));

    let bytes = metric(&request, "downloads.bytes");
    assert_eq!(bytes.unit, "By");
    let Some(Data::Histogram(histogram)) = &bytes.data else {
        panic!("bytes is a histogram");
    };
    let h = &histogram.data_points[0];
    assert_eq!(h.count, 5);
    assert_eq!(h.sum, Some(7.0 + 600.0 * 4.0));
    assert_eq!(h.min, Some(7.0));
    assert_eq!(h.max, Some(600.0));
    assert_eq!(h.bucket_counts.iter().sum::<u64>(), 5);

    let Some(Data::Sum(count)) = &metric(&request, "downloads.count").data else {
        panic!("count is a sum");
    };
    assert!(!count.is_monotonic);
    assert_eq!(
        count.data_points[0].value,
        Some(number_data_point::Value::AsDouble(5.0))
    );
    let Some(Data::Gauge(speed)) = &metric(&request, "downloads.speed").data else {
        panic!("speed is a gauge");
    };
    assert_eq!(
        speed.data_points[0].value,
        Some(number_data_point::Value::AsDouble(5.0))
    );
    let Some(Data::Gauge(peak)) = &metric(&request, "downloads.peak").data else {
        panic!("peak is a gauge");
    };
    assert_eq!(
        peak.data_points[0].value,
        Some(number_data_point::Value::AsDouble(9.0))
    );
}

#[test]
fn undeclared_blobs_and_doubles_get_positional_names() {
    let metrics = DatasetMetrics::new(1);
    let dataset = downloads();
    metrics.record(
        &dataset,
        &[point(
            10,
            &["libro", "Dune", "m4b"],
            &[1.0, 1.0, 1.0, 1.0, 42.0],
            1,
        )],
    );
    let request = metrics
        .snapshot(TemporalityKind::Cumulative, 20)
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("request");
    let Some(Data::Sum(extra)) = &metric(&request, "downloads.double5").data else {
        panic!("an undeclared double is a sum");
    };
    assert_eq!(
        attribute(&extra.data_points[0].attributes, "blob3"),
        Some("m4b")
    );
}

#[test]
fn delta_snapshots_reset_and_cumulative_ones_keep_counting() {
    let metrics = DatasetMetrics::new(1);
    let dataset = downloads();
    let count =
        |request: &ExportMetricsServiceRequest| match &metric(request, "downloads.count").data {
            Some(Data::Sum(sum)) => sum.data_points[0].value,
            _ => None,
        };
    metrics.record(&dataset, &[point(10, &["a", "b"], &[1.0, 2.0], 1)]);
    let first = metrics.snapshot(TemporalityKind::Delta, 20);
    assert_eq!(
        count(
            &first
                .request(Redaction::Secrets, HistogramKind::Explicit)
                .expect("first")
        ),
        Some(number_data_point::Value::AsDouble(2.0))
    );
    assert!(metrics.snapshot(TemporalityKind::Delta, 30).is_empty());
    metrics.record(&dataset, &[point(40, &["a", "b"], &[1.0, 3.0], 1)]);
    let delta = metrics
        .snapshot(TemporalityKind::Delta, 50)
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("delta");
    assert_eq!(count(&delta), Some(number_data_point::Value::AsDouble(3.0)));
    let Some(Data::Sum(sum)) = &metric(&delta, "downloads.count").data else {
        panic!("sum");
    };
    assert_eq!(sum.data_points[0].start_time_unix_nano, 30);
    let cumulative = metrics
        .snapshot(TemporalityKind::Cumulative, 60)
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("cumulative");
    assert_eq!(
        count(&cumulative),
        Some(number_data_point::Value::AsDouble(5.0))
    );
}

#[test]
fn the_largest_value_is_per_interval() {
    let metrics = DatasetMetrics::new(1);
    let dataset = downloads();
    metrics.record(
        &dataset,
        &[point(10, &["a", "b"], &[1.0, 1.0, 1.0, 9.0], 1)],
    );
    let _ = metrics.snapshot(TemporalityKind::Cumulative, 20);
    metrics.record(
        &dataset,
        &[point(30, &["a", "b"], &[1.0, 1.0, 1.0, 4.0], 1)],
    );
    let request = metrics
        .snapshot(TemporalityKind::Cumulative, 40)
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("request");
    let Some(Data::Gauge(peak)) = &metric(&request, "downloads.peak").data else {
        panic!("gauge");
    };
    assert_eq!(
        peak.data_points[0].value,
        Some(number_data_point::Value::AsDouble(4.0))
    );
}

#[test]
fn attribute_sets_past_the_limit_fold_into_one_overflow_series() {
    let metrics = DatasetMetrics::new(1);
    let dataset = downloads();
    let points: Vec<TapDataPoint> = (0..MAX_DATASET_SERIES + 5)
        .map(|n| point(10, &["libro", &format!("t{n}")], &[1.0, 1.0], 1))
        .collect();
    assert!(metrics.record(&dataset, &points));
    assert!(!metrics.record(&dataset, &[point(11, &["libro", "new"], &[1.0, 1.0], 1)]));
    let request = metrics
        .snapshot(TemporalityKind::Cumulative, 20)
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("request");
    let Some(Data::Sum(points)) = &metric(&request, "downloads.data_points").data else {
        panic!("sum");
    };
    assert_eq!(points.data_points.len(), MAX_DATASET_SERIES + 1);
    let overflow = points
        .data_points
        .iter()
        .find(|p| p.attributes.iter().any(|kv| kv.key == OVERFLOW_ATTRIBUTE))
        .expect("overflow series");
    assert_eq!(overflow.value, Some(number_data_point::Value::AsInt(6)));
}

#[test]
fn the_reports_level_hides_titles_and_merges_what_it_makes_alike() {
    let metrics = DatasetMetrics::new(1);
    let dataset = downloads();
    metrics.record(
        &dataset,
        &[
            point(10, &["libro", "Dune"], &[1.0, 1.0], 1),
            point(10, &["libro", "Emma"], &[1.0, 2.0], 1),
        ],
    );
    let snapshot = metrics.snapshot(TemporalityKind::Cumulative, 20);
    let open = snapshot
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("open");
    let Some(Data::Sum(points)) = &metric(&open, "downloads.data_points").data else {
        panic!("sum");
    };
    assert_eq!(points.data_points.len(), 2);
    let hidden = snapshot
        .request(Redaction::Reports, HistogramKind::Explicit)
        .expect("hidden");
    let Some(Data::Sum(points)) = &metric(&hidden, "downloads.data_points").data else {
        panic!("sum");
    };
    assert_eq!(points.data_points.len(), 1);
    assert_ne!(
        attribute(&points.data_points[0].attributes, "title"),
        Some("Dune")
    );
    assert_eq!(
        points.data_points[0].value,
        Some(number_data_point::Value::AsInt(2))
    );
}

#[test]
fn requests_merge_into_the_first_resource() {
    let metrics = DatasetMetrics::new(1);
    metrics.record(&downloads(), &[point(10, &["a", "b"], &[1.0], 1)]);
    let extra = metrics
        .snapshot(TemporalityKind::Cumulative, 20)
        .request(Redaction::Secrets, HistogramKind::Explicit);
    let base = ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: None,
            scope_metrics: vec![ScopeMetrics::default()],
            schema_url: String::new(),
        }],
    };
    let merged = merge_requests(Some(base), extra.clone()).expect("merged");
    assert_eq!(merged.resource_metrics.len(), 1);
    assert_eq!(merged.resource_metrics[0].scope_metrics.len(), 2);
    assert_eq!(merge_requests(None, extra.clone()), extra);
    assert!(merge_requests(None, None).is_none());
}

#[test]
fn the_series_limit_is_the_abi_one() {
    assert_eq!(
        u32::try_from(MAX_DATASET_SERIES).ok(),
        Some(bookclerk_plugin_abi::metrics_datasets::MAX_DATASET_SERIES)
    );
}

#[test]
fn a_changed_aggregation_starts_the_double_afresh() {
    let metrics = DatasetMetrics::new(1);
    let before = downloads();
    metrics.record(&before, &[point(10, &["a", "b"], &[1.0, 2.0], 1)]);
    // An update turns `count` from a sum into a histogram.
    let mut changed = (*before).clone();
    changed.doubles[1].aggregation = TapAggregation::Histogram;
    let after = Arc::new(changed);
    metrics.record(&after, &[point(20, &["a", "b"], &[1.0, 3.0], 1)]);
    let request = metrics
        .snapshot(TemporalityKind::Cumulative, 30)
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("request");
    let Some(Data::Histogram(count)) = &metric(&request, "downloads.count").data else {
        panic!("count is now a histogram");
    };
    assert_eq!(count.data_points[0].count, 1);
    assert_eq!(count.data_points[0].sum, Some(3.0));
}

#[test]
fn exponential_histograms_are_kept_only_while_asked_for() {
    let metrics = DatasetMetrics::new(1);
    let dataset = downloads();
    let write = |time, bytes, weight| {
        metrics.record(
            &dataset,
            &[point(time, &["libro", "Dune"], &[bytes], weight)],
        );
    };
    let sent = |temporality, now, histograms| {
        metrics
            .snapshot(temporality, now)
            .request(Redaction::Secrets, histograms)
            .expect("request")
    };
    let has_bytes = |request: &ExportMetricsServiceRequest| {
        request.resource_metrics[0].scope_metrics[0]
            .metrics
            .iter()
            .any(|m| m.name == "downloads.bytes")
    };
    // Nobody asked: the histogram has no exponential form to send.
    write(10, 7.0, 1);
    let request = sent(TemporalityKind::Delta, 15, HistogramKind::Exponential);
    assert!(!has_bytes(&request));

    metrics.keep_exponential(|temporality| temporality == TemporalityKind::Delta);
    write(20, 7.0, 1);
    write(21, 600.0, 4);
    write(22, -1.0, 1);
    write(23, 0.0, 1);
    let snapshot = metrics.snapshot(TemporalityKind::Delta, 30);
    let request = snapshot
        .request(Redaction::Secrets, HistogramKind::Exponential)
        .expect("request");
    let Some(Data::ExponentialHistogram(histogram)) = &metric(&request, "downloads.bytes").data
    else {
        panic!("bytes is an exponential histogram");
    };
    let point = &histogram.data_points[0];
    assert_eq!((point.start_time_unix_nano, point.time_unix_nano), (15, 30));
    assert_eq!((point.count, point.zero_count), (7, 1));
    assert_eq!(point.sum, Some(2406.0));
    assert_eq!((point.min, point.max), (Some(-1.0), Some(600.0)));
    let positive = point.positive.as_ref().expect("positive buckets");
    assert_eq!(positive.bucket_counts.iter().sum::<u64>(), 5);
    assert!(positive.bucket_counts.len() <= usize::from(MAX_BUCKETS));
    // The same interval still has its explicit form.
    let request = snapshot
        .request(Redaction::Secrets, HistogramKind::Explicit)
        .expect("request");
    let Some(Data::Histogram(histogram)) = &metric(&request, "downloads.bytes").data else {
        panic!("bytes is a histogram");
    };
    assert_eq!(histogram.data_points[0].count, 7);
    // The other temporality was not asked for.
    let request = sent(TemporalityKind::Cumulative, 31, HistogramKind::Exponential);
    assert!(!has_bytes(&request));

    // The choice survives a delta collection, and stopping forgets.
    write(40, 1.0, 1);
    let request = sent(TemporalityKind::Delta, 45, HistogramKind::Exponential);
    assert!(has_bytes(&request));
    metrics.keep_exponential(|_| true);
    write(50, 1.0, 1);
    let request = sent(TemporalityKind::Cumulative, 55, HistogramKind::Exponential);
    let Some(Data::ExponentialHistogram(histogram)) = &metric(&request, "downloads.bytes").data
    else {
        panic!("bytes is an exponential histogram");
    };
    assert_eq!(histogram.data_points[0].count, 1);
    assert_eq!(histogram.data_points[0].start_time_unix_nano, 50);
    metrics.keep_exponential(|_| false);
    let request = sent(TemporalityKind::Cumulative, 60, HistogramKind::Exponential);
    assert!(!has_bytes(&request));
}

#[test]
fn redaction_merges_exponential_histograms() {
    let metrics = DatasetMetrics::new(1);
    metrics.keep_exponential(|_| true);
    let dataset = downloads();
    for (title, bytes) in [("Dune", 3.0), ("Emma", 5000.0)] {
        metrics.record(&dataset, &[point(10, &["libro", title], &[bytes], 2)]);
    }
    let request = metrics
        .snapshot(TemporalityKind::Cumulative, 20)
        .request(Redaction::Reports, HistogramKind::Exponential)
        .expect("request");
    let Some(Data::ExponentialHistogram(histogram)) = &metric(&request, "downloads.bytes").data
    else {
        panic!("bytes is an exponential histogram");
    };
    assert_eq!(histogram.data_points.len(), 1);
    let point = &histogram.data_points[0];
    assert_eq!((point.count, point.sum), (4, Some(10_006.0)));
}

#[test]
fn histograms_past_the_full_size_ones_are_coarser() {
    let mut keeper = ExponentialKeeper {
        wanted: true,
        kept: FULL_EXPONENTIAL_HISTOGRAMS - 1,
    };
    assert_eq!(
        keeper.open(1),
        Some(Box::new(ExponentialHistogram::new(1, MAX_BUCKETS)))
    );
    assert_eq!(
        keeper.open(1),
        Some(Box::new(ExponentialHistogram::new(1, COARSE_BUCKETS)))
    );
    keeper.wanted = false;
    assert_eq!(keeper.open(1), None);
}
