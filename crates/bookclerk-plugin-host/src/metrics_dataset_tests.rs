//! Tests of the host-served dataset bindings.

use super::*;

#[test]
fn the_first_points_of_a_minute_are_kept_whole() {
    let now = Instant::now();
    let mut sampler = Sampler::new(now);
    for _ in 0..DATA_POINTS_PER_MINUTE {
        assert_eq!(sampler.admit(0, b"a", now), Some(1));
    }
}

#[test]
fn past_the_budget_a_busy_index_is_sampled_by_powers_of_two() {
    let now = Instant::now();
    let mut sampler = Sampler::new(now);
    let mut weight = 0u64;
    let mut kept = 0u64;
    let written = 20_000u64;
    for _ in 0..written {
        if let Some(w) = sampler.admit(0, b"busy", now) {
            assert!(w.is_power_of_two());
            weight += u64::from(w);
            kept += 1;
        }
    }
    assert!(kept < written / 4, "kept {kept} of {written}");
    // The weights stand for what was written, give or take the points
    // kept whole before the budget ran out.
    let error = weight.abs_diff(written);
    assert!(
        error * 10 < written,
        "weight {weight} for {written} written"
    );
}

#[test]
fn a_quiet_index_keeps_its_share_while_a_busy_one_is_sampled() {
    let now = Instant::now();
    let mut sampler = Sampler::new(now);
    for _ in 0..DATA_POINTS_PER_MINUTE * 2 {
        let _ = sampler.admit(0, b"busy", now);
    }
    // A second index arrives late; its first points are within its share.
    assert_eq!(sampler.admit(0, b"quiet", now), Some(1));
}

#[test]
fn the_hard_cap_drops_the_rest_of_the_minute_and_a_new_minute_resets() {
    let now = Instant::now();
    let mut sampler = Sampler::new(now);
    // Every point on its own index is within its share, so only the hard
    // cap stops them.
    let mut kept = 0u32;
    for n in 0..(DATA_POINTS_PER_MINUTE * (HARD_CAP_FACTOR + 1)) {
        if sampler.admit(0, &n.to_le_bytes(), now).is_some() {
            kept += 1;
        }
    }
    assert!(kept <= DATA_POINTS_PER_MINUTE * HARD_CAP_FACTOR);
    let later = now + WINDOW;
    assert_eq!(sampler.admit(0, b"a", later), Some(1));
}

#[test]
fn sample_intervals_double_with_the_count() {
    assert_eq!(sample_interval(10, 64), 1);
    assert_eq!(sample_interval(64, 64), 1);
    assert_eq!(sample_interval(65, 64), 2);
    assert_eq!(sample_interval(128, 64), 2);
    assert_eq!(sample_interval(129, 64), 4);
}

#[test]
fn blobs_are_redacted_text_or_hex() {
    assert_eq!(blob_text("store", &DataPointValue::Null), None);
    assert_eq!(
        blob_text("store", &DataPointValue::Bytes(vec![0xab, 0x01])),
        Some("ab01".to_string())
    );
    let token = blob_text("token", &DataPointValue::Text("s3cr3t-value".into()));
    assert_ne!(token.as_deref(), Some("s3cr3t-value"));
    assert_eq!(
        blob_text("store", &DataPointValue::Text("libro".into())),
        Some("libro".to_string())
    );
}

/// A manifest declaring the `DOWNLOADS` and `ERRORS` datasets.
fn manifest() -> PluginManifest {
    bookclerk_plugin_manifest::parse(
        r#"
api_version = 3
id = "demo"
version = "1.0.0"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[metrics.datasets]]
binding = "DOWNLOADS"
dataset = "downloads"
blobs = ["store"]

[[metrics.datasets.doubles]]
name = "bytes"
aggregation = "histogram"
unit = "By"

[[metrics.datasets]]
binding = "ERRORS"
dataset = "errors"
"#,
    )
    .expect("manifest")
}

#[test]
fn only_approved_datasets_are_bound() {
    let manifest = manifest();
    let mut grant = crate::consent::consent_request_alias(&manifest);
    assert!(grant.bindings.contains("metrics:DOWNLOADS"));
    assert!(grant.bindings.contains("metrics:ERRORS"));
    assert_eq!(
        grant.metrics_blobs.get("DOWNLOADS"),
        Some(&vec!["store".to_string()])
    );
    grant.bindings.remove("metrics:ERRORS");
    let datasets = HostDatasets::new("demo", &manifest, &grant).expect("one dataset");
    let names: Vec<String> = datasets.bindings().into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, vec!["DOWNLOADS".to_string()]);
    let dataset = &datasets.datasets[0].1;
    assert_eq!(dataset.doubles[0].aggregation, TapAggregation::Histogram);
    assert_eq!(dataset.plugin_key, "demo");
    grant.bindings.remove("metrics:DOWNLOADS");
    assert!(HostDatasets::new("demo", &manifest, &grant).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn a_write_past_the_limits_is_refused() {
    let manifest = manifest();
    let grant = crate::consent::consent_request_alias(&manifest);
    let datasets = HostDatasets::new("demo", &manifest, &grant).expect("datasets");
    let (_, binding) = datasets.bindings().remove(0);
    let ok = binding
        .write_data_points(vec![DataPoint {
            blobs: vec![DataPointValue::Text("libro".into())],
            doubles: vec![1.0],
            indexes: Vec::new(),
        }])
        .await
        .expect("written");
    assert_eq!(ok.accepted, 1);
    let err = binding
        .write_data_points(vec![DataPoint {
            blobs: Vec::new(),
            doubles: vec![f64::NAN],
            indexes: Vec::new(),
        }])
        .await
        .expect_err("not finite");
    assert_eq!(
        err.code,
        bookclerk_plugin_abi::PluginErrorCode::InvalidParams
    );
}
