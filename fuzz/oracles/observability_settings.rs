//! Shared oracle for the `observability_settings` fuzz target and the
//! `bookclerk-observability` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The library's observability settings reach
//! [`parse_settings`] from an operator over the web API
//! (`PUT /api/config/domains/core.observability`) and from the stored
//! `core.observability` document, and [`check_destinations`] then checks
//! where they route each signal. The input is the settings document. The
//! invariants, checked against an independent reading built on
//! `serde_json::Value` and a separate duplicate-key scan:
//!
//! - the parser accepts exactly the documents the oracle accepts: one
//!   object of the documented keys at every level with no key repeated,
//!   booleans where booleans go, sampling rates from 0 to 1, a metrics
//!   interval of 10 to 3,600 whole seconds, the documented level,
//!   redaction and temporality names, at most 64 `target=level`
//!   directives, at most 16 distinct destination names per signal (tail
//!   consumers, `{"service": name}` objects, included) and 64
//!   destination option entries, and names, service names and
//!   environments of 1 to 128 bytes of text with no control character;
//! - accepted settings equal the oracle's reading field by field and
//!   survive a JSON round trip;
//! - routing them to a fixed set of instances (`otlp` with every signal,
//!   `loki` with logs only, and two instances sharing the name `twin`) is
//!   refused exactly when the oracle finds a route (tail consumers
//!   included) to an unknown name, a
//!   shared name, or an instance whose plugin does not carry the signal.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use bookclerk_observability::settings::{
    check_destinations, parse_settings, DestinationsByName, LogLevel, MetricsDestination,
    Redaction, Temporality,
};
use bookclerk_observability::ObservabilitySettingsV1;
use bookclerk_plugin_manifest::{
    HistogramKind, ObservabilityEncodingKind, ObservabilityManifest, ObservabilitySignalKind,
    TemporalityKind,
};
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::Deserialize as _;
use serde_json::{Map, Value};

/// Largest input worth checking: well past any document within bounds.
pub const MAX_INPUT_BYTES: usize = 128 * 1024;

/// Walks any JSON value and reports whether some object repeats a key.
struct Duplicates;

impl<'de> Visitor<'de> for Duplicates {
    type Value = bool;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<bool, E> {
        Ok(false)
    }
    fn visit_unit<E: de::Error>(self) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
        let mut found = false;
        while let Some(inner) = seq.next_element::<DuplicateScan>()? {
            found |= inner.0;
        }
        Ok(found)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
        let mut keys = BTreeSet::new();
        let mut found = false;
        while let Some(key) = map.next_key::<String>()? {
            found |= !keys.insert(key);
            found |= map.next_value::<DuplicateScan>()?.0;
        }
        Ok(found)
    }
}

/// The result of a [`Duplicates`] walk.
struct DuplicateScan(bool);

impl<'de> serde::Deserialize<'de> for DuplicateScan {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(Duplicates).map(DuplicateScan)
    }
}

/// One signal block as the oracle reads it.
#[derive(Debug, PartialEq)]
struct Block {
    /// `enabled`.
    enabled: bool,
    /// `head_sampling_rate`, when given.
    rate: Option<f64>,
    /// `persist`.
    persist: bool,
    /// Destination names, in order.
    destinations: Vec<String>,
}

/// One destination's options as the oracle reads them.
#[derive(Debug, PartialEq, Eq)]
struct Options {
    /// `secrets` or `reports`.
    redaction: String,
    /// `service_name`.
    service: Option<String>,
    /// `environment`.
    environment: Option<String>,
    /// `host_name`.
    host_name: bool,
}

/// The oracle's reading of an accepted document.
#[derive(Debug, PartialEq)]
struct Reading {
    /// `enabled`.
    enabled: bool,
    /// `head_sampling_rate`.
    rate: f64,
    /// The `logs` block.
    logs: Block,
    /// `logs.invocation_logs`.
    invocation_logs: bool,
    /// `logs.level`.
    level: String,
    /// `logs.targets`.
    targets: Vec<String>,
    /// The `traces` block.
    traces: Block,
    /// `metrics.enabled`.
    metrics_enabled: bool,
    /// `metrics.interval`.
    interval: u64,
    /// `metrics.built_in`.
    built_in: bool,
    /// `metrics.datasets`.
    datasets: bool,
    /// `metrics.persist`.
    metrics_persist: bool,
    /// `metrics.destinations`: name and temporality, when given.
    metrics: Vec<(String, Option<String>)>,
    /// `tail_consumers`: service names, in order.
    tail: Vec<String>,
    /// The `destinations` table.
    options: BTreeMap<String, Options>,
}

/// Whether `text` is a valid name, service name or environment.
fn text_ok(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 128 && !text.chars().any(char::is_control)
}

/// Whether `raw` is a valid `target=level` directive.
fn directive_ok(raw: &str) -> bool {
    let Some((prefix, level)) = raw.split_once('=') else {
        return false;
    };
    let prefix = prefix.trim();
    let prefix_ok = !prefix.is_empty()
        && prefix.len() <= 128
        && prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-'));
    let level = level.trim().to_ascii_lowercase();
    prefix_ok && ["trace", "debug", "info", "warn", "warning", "error"].contains(&level.as_str())
}

/// The object at `value`, refusing any key outside `keys`.
fn table<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Map<String, Value>> {
    let map = value.as_object()?;
    map.keys()
        .all(|k| keys.contains(&k.as_str()))
        .then_some(map)
}

/// A boolean field, `default` when absent.
fn flag(map: &Map<String, Value>, key: &str, default: bool) -> Option<bool> {
    map.get(key).map_or(Some(default), Value::as_bool)
}

/// An optional sampling rate: absent or null is `None`.
fn rate(map: &Map<String, Value>, key: &str) -> Option<Option<f64>> {
    match map.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(value) => {
            let rate = value.as_f64()?;
            (0.0..=1.0).contains(&rate).then_some(Some(rate))
        }
    }
}

/// A list of at most 16 distinct valid destination names.
fn names(map: &Map<String, Value>) -> Option<Vec<String>> {
    let Some(value) = map.get("destinations") else {
        return Some(Vec::new());
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in value.as_array()? {
        let name = item.as_str()?;
        if !text_ok(name) || !seen.insert(name) {
            return None;
        }
        out.push(name.to_string());
    }
    (out.len() <= 16).then_some(out)
}

/// An optional text field: absent or null is `None`.
fn text(map: &Map<String, Value>, key: &str) -> Option<Option<String>> {
    match map.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(value) => {
            let text = value.as_str()?;
            text_ok(text).then(|| Some(text.to_string()))
        }
    }
}

/// Reads `data` the way the documentation describes, or `None` to refuse.
fn read(data: &[u8]) -> Option<Reading> {
    let mut de = serde_json::Deserializer::from_slice(data);
    let dup = DuplicateScan::deserialize(&mut de).ok()?;
    de.end().ok()?;
    if dup.0 {
        return None;
    }
    let document: Value = serde_json::from_slice(data).ok()?;
    let top = table(
        &document,
        &[
            "enabled",
            "head_sampling_rate",
            "logs",
            "traces",
            "metrics",
            "tail_consumers",
            "destinations",
        ],
    )?;
    let empty = Value::Object(Map::new());
    let logs = table(
        top.get("logs").unwrap_or(&empty),
        &[
            "enabled",
            "head_sampling_rate",
            "invocation_logs",
            "level",
            "targets",
            "persist",
            "destinations",
        ],
    )?;
    let traces = table(
        top.get("traces").unwrap_or(&empty),
        &["enabled", "head_sampling_rate", "persist", "destinations"],
    )?;
    let metrics = table(
        top.get("metrics").unwrap_or(&empty),
        &[
            "enabled",
            "interval",
            "built_in",
            "datasets",
            "persist",
            "destinations",
        ],
    )?;
    let level = match logs.get("level") {
        None => "info".to_string(),
        Some(value) => {
            let level = value.as_str()?;
            if !["trace", "debug", "info", "warn", "error"].contains(&level) {
                return None;
            }
            level.to_string()
        }
    };
    let targets = match logs.get("targets") {
        None => Vec::new(),
        Some(value) => value
            .as_array()?
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|raw| directive_ok(raw))
                    .map(str::to_string)
            })
            .collect::<Option<Vec<_>>>()?,
    };
    if targets.len() > 64 {
        return None;
    }
    let interval = match metrics.get("interval") {
        None => 60,
        Some(value) => value.as_u64()?,
    };
    if !(10..=3600).contains(&interval) {
        return None;
    }
    let mut metric_routes = Vec::new();
    if let Some(value) = metrics.get("destinations") {
        for entry in value.as_array()? {
            match entry {
                Value::String(name) => metric_routes.push((name.clone(), None)),
                Value::Object(_) => {
                    let detail = table(entry, &["name", "temporality"])?;
                    let name = detail.get("name")?.as_str()?.to_string();
                    let temporality = match detail.get("temporality") {
                        None | Some(Value::Null) => None,
                        Some(value) => {
                            let t = value.as_str()?;
                            if !["cumulative", "delta"].contains(&t) {
                                return None;
                            }
                            Some(t.to_string())
                        }
                    };
                    metric_routes.push((name, temporality));
                }
                _ => return None,
            }
        }
    }
    let mut seen = BTreeSet::new();
    if metric_routes.len() > 16
        || !metric_routes
            .iter()
            .all(|(name, _)| text_ok(name) && seen.insert(name.clone()))
    {
        return None;
    }
    let mut tail = Vec::new();
    if let Some(value) = top.get("tail_consumers") {
        for entry in value.as_array()? {
            let entry = table(entry, &["service"])?;
            let service = entry.get("service")?.as_str()?;
            if !text_ok(service) || tail.iter().any(|t| t == service) {
                return None;
            }
            tail.push(service.to_string());
        }
        if tail.len() > 16 {
            return None;
        }
    }
    let mut options = BTreeMap::new();
    if let Some(value) = top.get("destinations") {
        for (name, entry) in value.as_object()? {
            let entry = table(
                entry,
                &["redaction", "service_name", "environment", "host_name"],
            )?;
            let redaction = match entry.get("redaction") {
                None => "secrets".to_string(),
                Some(value) => {
                    let r = value.as_str()?;
                    if !["secrets", "reports"].contains(&r) {
                        return None;
                    }
                    r.to_string()
                }
            };
            if !text_ok(name) {
                return None;
            }
            options.insert(
                name.clone(),
                Options {
                    redaction,
                    service: text(entry, "service_name")?,
                    environment: text(entry, "environment")?,
                    host_name: flag(entry, "host_name", false)?,
                },
            );
        }
        if options.len() > 64 {
            return None;
        }
    }
    let top_rate = match top.get("head_sampling_rate") {
        None => 1.0,
        Some(value) => {
            let r = value.as_f64()?;
            if !(0.0..=1.0).contains(&r) {
                return None;
            }
            r
        }
    };
    Some(Reading {
        enabled: flag(top, "enabled", false)?,
        rate: top_rate,
        logs: Block {
            enabled: flag(logs, "enabled", true)?,
            rate: rate(logs, "head_sampling_rate")?,
            persist: flag(logs, "persist", true)?,
            destinations: names(logs)?,
        },
        invocation_logs: flag(logs, "invocation_logs", true)?,
        level,
        targets,
        traces: Block {
            enabled: flag(traces, "enabled", false)?,
            rate: rate(traces, "head_sampling_rate")?,
            persist: flag(traces, "persist", true)?,
            destinations: names(traces)?,
        },
        metrics_enabled: flag(metrics, "enabled", true)?,
        interval,
        built_in: flag(metrics, "built_in", true)?,
        datasets: flag(metrics, "datasets", true)?,
        metrics_persist: flag(metrics, "persist", true)?,
        metrics: metric_routes,
        tail,
        options,
    })
}

/// The parser's settings in the oracle's terms.
fn reading_of(settings: &ObservabilitySettingsV1) -> Reading {
    let level = match settings.logs.level {
        LogLevel::Trace => "trace",
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Warn => "warn",
        LogLevel::Error => "error",
    };
    Reading {
        enabled: settings.enabled,
        rate: settings.head_sampling_rate,
        logs: Block {
            enabled: settings.logs.enabled,
            rate: settings.logs.head_sampling_rate,
            persist: settings.logs.persist,
            destinations: settings.logs.destinations.clone(),
        },
        invocation_logs: settings.logs.invocation_logs,
        level: level.to_string(),
        targets: settings.logs.targets.clone(),
        traces: Block {
            enabled: settings.traces.enabled,
            rate: settings.traces.head_sampling_rate,
            persist: settings.traces.persist,
            destinations: settings.traces.destinations.clone(),
        },
        metrics_enabled: settings.metrics.enabled,
        interval: u64::from(settings.metrics.interval),
        built_in: settings.metrics.built_in,
        datasets: settings.metrics.datasets,
        metrics_persist: settings.metrics.persist,
        metrics: settings
            .metrics
            .destinations
            .iter()
            .map(|d| match d {
                MetricsDestination::Name(name) => (name.clone(), None),
                MetricsDestination::Detailed { name, temporality } => (
                    name.clone(),
                    temporality.map(|t| {
                        match t {
                            Temporality::Cumulative => "cumulative",
                            Temporality::Delta => "delta",
                        }
                        .to_string()
                    }),
                ),
            })
            .collect(),
        tail: settings
            .tail_consumers
            .iter()
            .map(|c| c.service.clone())
            .collect(),
        options: settings
            .destinations
            .iter()
            .map(|(name, o)| {
                (
                    name.clone(),
                    Options {
                        redaction: match o.redaction {
                            Redaction::Secrets => "secrets",
                            Redaction::Reports => "reports",
                        }
                        .to_string(),
                        service: o.service_name.clone(),
                        environment: o.environment.clone(),
                        host_name: o.host_name,
                    },
                )
            })
            .collect(),
    }
}

/// The fixed instances settings are routed to.
fn installed() -> DestinationsByName<ObservabilityManifest> {
    let table = |signals: &[ObservabilitySignalKind]| ObservabilityManifest {
        signals: signals.to_vec(),
        encoding: ObservabilityEncodingKind::OtlpProtobuf,
        temporality: TemporalityKind::Cumulative,
        histograms: HistogramKind::Explicit,
        max_batch_bytes: 1 << 20,
        max_batch_records: 1000,
        max_record_bytes: 1 << 16,
        flush_interval: 10,
        store: false,
    };
    [
        ("otlp".to_string(), table(&ObservabilitySignalKind::ALL)),
        ("loki".to_string(), table(&[ObservabilitySignalKind::Logs])),
        ("twin".to_string(), table(&ObservabilitySignalKind::ALL)),
        ("twin".to_string(), table(&ObservabilitySignalKind::ALL)),
    ]
    .into_iter()
    .collect()
}

/// Whether the oracle would route every signal of `reading`.
fn routes_ok(reading: &Reading) -> bool {
    let fits = |name: &str, logs_only_ok: bool| match name {
        "otlp" => true,
        "loki" => logs_only_ok,
        _ => false,
    };
    reading.logs.destinations.iter().all(|n| fits(n, true))
        && reading.traces.destinations.iter().all(|n| fits(n, false))
        && reading.metrics.iter().all(|(n, _)| fits(n, false))
        && reading.tail.iter().all(|n| fits(n, false))
}

/// Checks every invariant for one input.
///
/// # Panics
///
/// Panics when the parser and the oracle disagree.
// A disagreement is the finding, so the oracle panics on purpose.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let parsed = parse_settings(data);
    let expected = read(data);
    match (parsed, expected) {
        (Ok(settings), Some(reading)) => {
            assert_eq!(
                reading_of(&settings),
                reading,
                "settings differ from the oracle"
            );
            let again = serde_json::to_vec(&settings).expect("settings serialize");
            let round = parse_settings(&again).expect("settings survive a round trip");
            assert_eq!(round, settings, "round trip changed the settings");
            assert_eq!(
                check_destinations(&settings, &installed()).is_ok(),
                routes_ok(&reading),
                "routing disagrees with the oracle"
            );
        }
        (Err(_), None) => {}
        (Ok(settings), None) => panic!("parser accepted what the oracle refuses: {settings:?}"),
        (Err(err), Some(reading)) => {
            panic!("parser refused what the oracle accepts ({err}): {reading:?}")
        }
    }
}
