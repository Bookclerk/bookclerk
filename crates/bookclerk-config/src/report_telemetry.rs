//! The telemetry section of a diagnostics report: per-minute totals of the
//! units of work this process finished, and the failed and slowest ones.
//!
//! The ring of log lines a report carries covers seconds when the process
//! is busy, and holds no durations. This window covers the last
//! [`WINDOW_MINUTES`] minutes instead, at a cost of one short lock per
//! finished unit of work (a web request, a job, an event delivery, a
//! scheduled pass or a plugin call; see [`crate::invocation`]).
//!
//! It keeps only what the built-in metrics keep as dimensions: the kind,
//! the outcome, the plugin key, the plugin method, the route template, the
//! job kind, the service and the HTTP status. Never a path, title, user or
//! account. Every string is redacted again when a report takes a snapshot.
//!
//! [`crate::telemetry_tap::TapSpanProcessor`] feeds it whether or not
//! observability is on, so a report has it even with no destination.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use opentelemetry_sdk::trace::SpanData;
use serde::Serialize;

use crate::invocation::{attribute, status_code, InvocationKind, Outcome};
use crate::redact::redact_str;

/// Minutes the window covers, the current one included.
pub const WINDOW_MINUTES: u64 = 15;

/// Milliseconds in one row of the window.
const MINUTE_MS: u64 = 60_000;

/// Most series one minute keeps; units past it only count as overflow.
pub const MAX_SERIES_PER_MINUTE: usize = 96;

/// Most failed units (any outcome but `ok`) kept, newest first.
pub const MAX_FAILED_UNITS: usize = 30;

/// Most of the slowest units kept.
pub const MAX_SLOWEST_UNITS: usize = 20;

/// Most bytes the section's JSON may take in a report. Over it, the oldest
/// minutes are left out first, then the oldest units.
pub const MAX_TELEMETRY_BYTES: usize = 64 * 1024;

/// Longest plugin key or operation name kept, in characters.
const MAX_LABEL_CHARS: usize = 160;

/// Upper bounds of the duration buckets, in milliseconds (5 ms to 5 min, as
/// the built-in duration histograms use); one more bucket holds the rest.
const BUCKET_BOUNDS_MS: [u64; 14] = [
    5, 10, 25, 50, 100, 250, 500, 1_000, 2_500, 5_000, 10_000, 30_000, 60_000, 300_000,
];

/// The section a report carries under `telemetry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportTelemetry {
    /// Milliseconds one row of [`Self::minutes`] covers (60 000).
    pub interval_ms: u64,
    /// One row per minute that finished any unit of work, oldest first.
    pub minutes: Vec<MinuteRow>,
    /// Units that did not end `ok`, newest first.
    pub failed: Vec<UnitRow>,
    /// The slowest units in the window, slowest first.
    pub slowest: Vec<UnitRow>,
}

/// The units of work that ended within one minute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MinuteRow {
    /// Start of the minute, Unix milliseconds.
    pub start_unix_ms: u64,
    /// One row per series, most units first.
    pub series: Vec<SeriesRow>,
    /// Units that ended this minute in a series past
    /// [`MAX_SERIES_PER_MINUTE`]; they are in no row.
    #[serde(skip_serializing_if = "is_zero")]
    pub overflow: u64,
}

/// Totals of one series (one combination of the dimensions) in a minute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeriesRow {
    /// What kind of unit: `request`, `job`, `event`, `scheduled` or
    /// `plugin_call`.
    pub kind: &'static str,
    /// How they ended: `ok`, `exception`, `canceled` or `exceededDeadline`.
    pub outcome: &'static str,
    /// The plugin key, for plugin calls and event deliveries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// What ran (see [`operation`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    /// The HTTP status of web requests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Units in the series; at least 1.
    pub count: u64,
    /// Their summed duration, milliseconds.
    pub total_ms: u64,
    /// The longest one, milliseconds.
    pub max_ms: u64,
    /// Median duration, milliseconds: the upper bound of the bucket it
    /// falls in, never above [`Self::max_ms`].
    pub p50_ms: u64,
    /// 95th percentile duration, milliseconds, estimated like
    /// [`Self::p50_ms`].
    pub p95_ms: u64,
}

/// One unit of work, with the ids that find its trace in the log lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitRow {
    /// When it ended, Unix milliseconds.
    pub end_unix_ms: u64,
    /// What kind of unit (as [`SeriesRow::kind`]).
    pub kind: &'static str,
    /// How it ended (as [`SeriesRow::outcome`]).
    pub outcome: &'static str,
    /// The plugin key, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// What ran (see [`operation`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    /// The HTTP status of a web request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// How long it took, milliseconds.
    pub duration_ms: u64,
    /// Its trace id, 32 lower-case hex digits.
    pub trace_id: String,
    /// Its span id, 16 lower-case hex digits.
    pub span_id: String,
}

/// Whether a count is zero (serde skips it then).
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference.
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The dimensions one series is keyed by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SeriesKey {
    /// The kind of unit.
    kind: InvocationKind,
    /// How it ended.
    outcome: Outcome,
    /// The plugin key, when it has one.
    plugin: Option<String>,
    /// What ran.
    op: Option<String>,
    /// The HTTP status of a web request.
    status: Option<u16>,
}

/// Running totals of one series.
#[derive(Debug, Clone, Default)]
struct Totals {
    /// Units counted.
    count: u64,
    /// Summed duration, milliseconds.
    total_ms: u64,
    /// The longest, milliseconds.
    max_ms: u64,
    /// Units per bucket of [`BUCKET_BOUNDS_MS`], plus one past the last.
    buckets: [u64; BUCKET_BOUNDS_MS.len() + 1],
}

impl Totals {
    /// Adds one unit that took `ms`.
    fn add(&mut self, ms: u64) {
        self.count = self.count.saturating_add(1);
        self.total_ms = self.total_ms.saturating_add(ms);
        self.max_ms = self.max_ms.max(ms);
        let bucket = BUCKET_BOUNDS_MS
            .iter()
            .position(|bound| ms <= *bound)
            .unwrap_or(BUCKET_BOUNDS_MS.len());
        if let Some(slot) = self.buckets.get_mut(bucket) {
            *slot = slot.saturating_add(1);
        }
    }

    /// The duration below which `percent` of the units fall, as the upper
    /// bound of its bucket, capped at the longest unit.
    fn quantile(&self, percent: u64) -> u64 {
        // The rank of the unit asked for, counted from 1.
        let rank = self.count.saturating_mul(percent).div_ceil(100).max(1);
        let mut seen = 0_u64;
        for (i, n) in self.buckets.iter().enumerate() {
            seen = seen.saturating_add(*n);
            if seen >= rank {
                return BUCKET_BOUNDS_MS
                    .get(i)
                    .map_or(self.max_ms, |bound| (*bound).min(self.max_ms));
            }
        }
        self.max_ms
    }
}

/// One minute of the window.
#[derive(Debug, Default)]
struct Minute {
    /// Minutes since the Unix epoch.
    index: u64,
    /// Totals per series.
    series: HashMap<SeriesKey, Totals>,
    /// Units past [`MAX_SERIES_PER_MINUTE`].
    overflow: u64,
}

/// One finished unit, as kept for the failed and slowest lists.
#[derive(Debug, Clone)]
struct Unit {
    /// Its series dimensions.
    key: SeriesKey,
    /// When it ended, Unix milliseconds.
    end_ms: u64,
    /// How long it took, milliseconds.
    duration_ms: u64,
    /// Trace id bytes.
    trace_id: [u8; 16],
    /// Span id bytes.
    span_id: [u8; 8],
}

/// The window behind the section.
#[derive(Debug, Default)]
struct Window {
    /// Minutes that finished any unit, oldest first.
    minutes: VecDeque<Minute>,
    /// Failed units, oldest first.
    failed: VecDeque<Unit>,
    /// The slowest units, in no order.
    slowest: Vec<Unit>,
}

impl Window {
    /// Adds one finished unit.
    fn add(&mut self, unit: Unit) {
        let index = unit.end_ms / MINUTE_MS;
        let newest = self.minutes.back().map_or(index, |m| m.index.max(index));
        if index.saturating_add(WINDOW_MINUTES) <= newest {
            // Ended before the window: a unit that took longer than it.
            return;
        }
        let pos = match self.minutes.iter().rposition(|m| m.index <= index) {
            Some(p) if self.minutes.get(p).is_some_and(|m| m.index == index) => p,
            Some(p) => {
                self.minutes.insert(
                    p + 1,
                    Minute {
                        index,
                        ..Minute::default()
                    },
                );
                p + 1
            }
            None => {
                self.minutes.push_front(Minute {
                    index,
                    ..Minute::default()
                });
                0
            }
        };
        if let Some(minute) = self.minutes.get_mut(pos) {
            let room = minute.series.len() < MAX_SERIES_PER_MINUTE;
            match minute.series.get_mut(&unit.key) {
                Some(totals) => totals.add(unit.duration_ms),
                None if room => {
                    let mut totals = Totals::default();
                    totals.add(unit.duration_ms);
                    minute.series.insert(unit.key.clone(), totals);
                }
                None => minute.overflow = minute.overflow.saturating_add(1),
            }
        }
        self.forget_before(newest.saturating_add(1).saturating_sub(WINDOW_MINUTES));

        if unit.key.outcome != Outcome::Ok {
            if self.failed.len() >= MAX_FAILED_UNITS {
                self.failed.pop_front();
            }
            self.failed.push_back(unit.clone());
        }
        if self.slowest.len() < MAX_SLOWEST_UNITS {
            self.slowest.push(unit);
        } else if let Some((i, fastest)) = self
            .slowest
            .iter()
            .enumerate()
            .min_by_key(|(_, u)| (u.duration_ms, u.end_ms))
        {
            // An expired unit gives way too, whatever its duration.
            let expired =
                fastest.end_ms / MINUTE_MS < index.saturating_add(1).saturating_sub(WINDOW_MINUTES);
            if unit.duration_ms > fastest.duration_ms || expired {
                if let Some(slot) = self.slowest.get_mut(i) {
                    *slot = unit;
                }
            }
        }
    }

    /// Drops every minute and unit before minute `first`.
    fn forget_before(&mut self, first: u64) {
        while self.minutes.front().is_some_and(|m| m.index < first) {
            self.minutes.pop_front();
        }
        self.failed.retain(|u| u.end_ms / MINUTE_MS >= first);
        self.slowest.retain(|u| u.end_ms / MINUTE_MS >= first);
    }

    /// The section as of `now_ms`, within [`MAX_TELEMETRY_BYTES`], or `None`
    /// when no unit ended in the window.
    fn snapshot(&mut self, now_ms: u64) -> Option<ReportTelemetry> {
        let current = now_ms / MINUTE_MS;
        self.forget_before(current.saturating_add(1).saturating_sub(WINDOW_MINUTES));
        let minutes: Vec<MinuteRow> = self.minutes.iter().map(minute_row).collect();
        let mut failed: Vec<UnitRow> = self.failed.iter().rev().map(unit_row).collect();
        let mut slowest_units = self.slowest.clone();
        slowest_units.sort_by(|a, b| {
            b.duration_ms
                .cmp(&a.duration_ms)
                .then(b.end_ms.cmp(&a.end_ms))
        });
        let mut slowest: Vec<UnitRow> = slowest_units.iter().map(unit_row).collect();
        if minutes.is_empty() && failed.is_empty() && slowest.is_empty() {
            return None;
        }
        let mut section = ReportTelemetry {
            interval_ms: MINUTE_MS,
            minutes,
            failed: Vec::new(),
            slowest: Vec::new(),
        };
        section.failed.append(&mut failed);
        section.slowest.append(&mut slowest);
        fit(&mut section, MAX_TELEMETRY_BYTES);
        Some(section)
    }
}

/// Trims `section` until its JSON fits in `budget` bytes: the oldest
/// minutes go first (the newest is kept), then the oldest failed units and
/// the fastest of the slowest.
fn fit(section: &mut ReportTelemetry, budget: usize) {
    let size = |s: &ReportTelemetry| serde_json::to_vec(s).map_or(usize::MAX, |v| v.len());
    while size(section) > budget && section.minutes.len() > 1 {
        section.minutes.remove(0);
    }
    while size(section) > budget && (!section.failed.is_empty() || !section.slowest.is_empty()) {
        if section.failed.len() >= section.slowest.len() {
            section.failed.pop();
        } else {
            section.slowest.pop();
        }
    }
    if size(section) > budget {
        section.minutes.clear();
    }
}

/// A label cut to [`MAX_LABEL_CHARS`] and redacted.
fn label(text: &str) -> String {
    redact_str(&text.chars().take(MAX_LABEL_CHARS).collect::<String>())
}

/// The report row of one minute, its series most units first.
fn minute_row(minute: &Minute) -> MinuteRow {
    let mut series: Vec<SeriesRow> = minute
        .series
        .iter()
        .map(|(key, totals)| SeriesRow {
            kind: key.kind.as_str(),
            outcome: key.outcome.as_str(),
            plugin: key.plugin.as_deref().map(label),
            op: key.op.as_deref().map(label),
            status: key.status,
            count: totals.count,
            total_ms: totals.total_ms,
            max_ms: totals.max_ms,
            p50_ms: totals.quantile(50),
            p95_ms: totals.quantile(95),
        })
        .collect();
    series.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then(b.max_ms.cmp(&a.max_ms))
            .then_with(|| a.kind.cmp(b.kind))
            .then_with(|| a.op.cmp(&b.op))
            .then_with(|| a.outcome.cmp(b.outcome))
            .then_with(|| a.plugin.cmp(&b.plugin))
            .then(a.status.cmp(&b.status))
    });
    MinuteRow {
        start_unix_ms: minute.index.saturating_mul(MINUTE_MS),
        series,
        overflow: minute.overflow,
    }
}

/// The report row of one unit.
fn unit_row(unit: &Unit) -> UnitRow {
    UnitRow {
        end_unix_ms: unit.end_ms,
        kind: unit.key.kind.as_str(),
        outcome: unit.key.outcome.as_str(),
        plugin: unit.key.plugin.as_deref().map(label),
        op: unit.key.op.as_deref().map(label),
        status: unit.key.status,
        duration_ms: unit.duration_ms,
        trace_id: hex(&unit.trace_id),
        span_id: hex(&unit.span_id),
    }
}

/// Lower-case hex of `bytes`.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// What a unit ran, by kind: `METHOD /route/{template}` for a web request,
/// the method for a plugin call, the job kind for a job, and the service
/// for a scheduled pass. Event deliveries have none (their plugin says it).
///
/// # Arguments
///
/// * `kind` - The unit's kind.
/// * `span` - The span that ended it.
///
/// # Returns
///
/// The operation, or `None` when the span recorded none.
pub fn operation(kind: InvocationKind, span: &SpanData) -> Option<String> {
    match kind {
        InvocationKind::Request => {
            let method = attribute(span, "method")?;
            let route = attribute(span, "route")?;
            Some(format!("{method} {route}"))
        }
        InvocationKind::PluginCall => attribute(span, "method").map(|m| m.into_owned()),
        InvocationKind::Job => attribute(span, "job_kind").map(|k| k.into_owned()),
        InvocationKind::Scheduled => attribute(span, "service")
            .map(|s| s.into_owned())
            .or_else(|| (span.name == "scheduler.scan").then(|| "scheduler.scan".to_string())),
        InvocationKind::Event => None,
    }
}

/// Unix milliseconds of `time` (0 before the epoch).
fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The unit a finished span ends, or `None` when it ends none.
fn unit_of(span: &SpanData) -> Option<Unit> {
    let kind = InvocationKind::of_span(&span.name)?;
    let plugin = attribute(span, "plugin")
        .or_else(|| attribute(span, "plugin_id"))
        .map(|p| p.into_owned());
    let status = match kind {
        InvocationKind::Request => status_code(span),
        InvocationKind::Job
        | InvocationKind::Event
        | InvocationKind::Scheduled
        | InvocationKind::PluginCall => None,
    };
    let duration_ms = span
        .end_time
        .duration_since(span.start_time)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    Some(Unit {
        key: SeriesKey {
            kind,
            outcome: Outcome::of_span(span),
            plugin,
            op: operation(kind, span),
            status,
        },
        end_ms: unix_ms(span.end_time),
        duration_ms,
        trace_id: span.span_context.trace_id().to_bytes(),
        span_id: span.span_context.span_id().to_bytes(),
    })
}

/// The process's window.
static WINDOW: Mutex<Window> = Mutex::new(Window {
    minutes: VecDeque::new(),
    failed: VecDeque::new(),
    slowest: Vec::new(),
});

/// Counts a finished span when it ends a unit of work; any other span is
/// ignored.
///
/// # Arguments
///
/// * `span` - The finished span, as the OpenTelemetry SDK hands it over.
pub fn record(span: &SpanData) {
    if let Some(unit) = unit_of(span) {
        WINDOW
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add(unit);
    }
}

/// The section for a report sent now, or `None` when no unit of work ended
/// in the last [`WINDOW_MINUTES`] minutes.
#[must_use]
pub fn snapshot() -> Option<ReportTelemetry> {
    WINDOW
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .snapshot(unix_ms(SystemTime::now()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit of `kind` that ended at `end_ms` after `ms`.
    fn unit(kind: InvocationKind, outcome: Outcome, op: &str, end_ms: u64, ms: u64) -> Unit {
        Unit {
            key: SeriesKey {
                kind,
                outcome,
                plugin: None,
                op: Some(op.to_string()),
                status: None,
            },
            end_ms,
            duration_ms: ms,
            trace_id: [1; 16],
            span_id: [2; 8],
        }
    }

    /// Minute `n` after an arbitrary start, in Unix milliseconds.
    fn at(n: u64) -> u64 {
        (29_000_000 + n) * MINUTE_MS + 1_000
    }

    #[test]
    fn units_add_up_per_minute_and_series() {
        let mut w = Window::default();
        for ms in [10, 20, 30, 4_000] {
            w.add(unit(
                InvocationKind::Request,
                Outcome::Ok,
                "GET /a",
                at(0),
                ms,
            ));
        }
        w.add(unit(
            InvocationKind::Request,
            Outcome::Ok,
            "GET /b",
            at(1),
            7,
        ));
        let s = w.snapshot(at(1)).expect("units");
        assert_eq!(s.minutes.len(), 2);
        let a = &s.minutes[0].series[0];
        assert_eq!((a.count, a.total_ms, a.max_ms), (4, 4_060, 4_000));
        assert_eq!(a.p50_ms, 25);
        assert_eq!(a.p95_ms, 4_000);
        assert_eq!(s.minutes[1].series[0].op.as_deref(), Some("GET /b"));
    }

    #[test]
    fn the_window_forgets_old_minutes_and_units() {
        let mut w = Window::default();
        w.add(unit(
            InvocationKind::Job,
            Outcome::Exception,
            "scan",
            at(0),
            5,
        ));
        w.add(unit(
            InvocationKind::Job,
            Outcome::Ok,
            "scan",
            at(WINDOW_MINUTES),
            5,
        ));
        let s = w.snapshot(at(WINDOW_MINUTES)).expect("units");
        assert_eq!(s.minutes.len(), 1);
        assert!(s.failed.is_empty());
        assert!(w.snapshot(at(3 * WINDOW_MINUTES)).is_none());
    }

    #[test]
    fn a_late_unit_lands_in_its_own_minute() {
        let mut w = Window::default();
        w.add(unit(InvocationKind::Event, Outcome::Ok, "e", at(5), 5));
        w.add(unit(InvocationKind::Event, Outcome::Ok, "e", at(3), 5));
        w.add(unit(InvocationKind::Event, Outcome::Ok, "e", at(4), 5));
        let s = w.snapshot(at(5)).expect("units");
        let starts: Vec<u64> = s.minutes.iter().map(|m| m.start_unix_ms).collect();
        assert_eq!(starts, vec![at(3) - 1_000, at(4) - 1_000, at(5) - 1_000]);
    }

    #[test]
    fn series_past_the_cap_count_as_overflow() {
        let mut w = Window::default();
        for i in 0..MAX_SERIES_PER_MINUTE + 5 {
            w.add(unit(
                InvocationKind::PluginCall,
                Outcome::Ok,
                &format!("m{i}"),
                at(0),
                1,
            ));
        }
        let s = w.snapshot(at(0)).expect("units");
        assert_eq!(s.minutes[0].series.len(), MAX_SERIES_PER_MINUTE);
        assert_eq!(s.minutes[0].overflow, 5);
    }

    #[test]
    fn failed_and_slowest_units_are_kept_newest_and_slowest_first() {
        let mut w = Window::default();
        for i in 0..MAX_FAILED_UNITS as u64 + 3 {
            w.add(unit(
                InvocationKind::Job,
                Outcome::Canceled,
                "j",
                at(0) + i,
                i,
            ));
        }
        for i in 0..MAX_SLOWEST_UNITS as u64 + 3 {
            w.add(unit(
                InvocationKind::Job,
                Outcome::Ok,
                "j",
                at(1),
                1_000 + i,
            ));
        }
        let s = w.snapshot(at(1)).expect("units");
        assert_eq!(s.failed.len(), MAX_FAILED_UNITS);
        assert_eq!(s.failed[0].duration_ms, MAX_FAILED_UNITS as u64 + 2);
        assert_eq!(s.slowest.len(), MAX_SLOWEST_UNITS);
        assert_eq!(
            s.slowest[0].duration_ms,
            1_000 + MAX_SLOWEST_UNITS as u64 + 2
        );
        assert_eq!(s.slowest[0].trace_id, "01".repeat(16));
    }

    #[test]
    fn the_section_fits_its_byte_budget() {
        let mut w = Window::default();
        let long = "x".repeat(MAX_LABEL_CHARS);
        for m in 0..WINDOW_MINUTES {
            for i in 0..MAX_SERIES_PER_MINUTE {
                w.add(unit(
                    InvocationKind::Request,
                    Outcome::Exception,
                    &format!("{long}{i}"),
                    at(m),
                    9,
                ));
            }
        }
        let s = w.snapshot(at(WINDOW_MINUTES - 1)).expect("units");
        let bytes = serde_json::to_vec(&s).expect("json").len();
        assert!(bytes <= MAX_TELEMETRY_BYTES, "{bytes}");
        assert!(!s.minutes.is_empty() || !s.failed.is_empty());
        assert_eq!(
            s.minutes.last().map(|m| m.start_unix_ms),
            Some(at(WINDOW_MINUTES - 1) - 1_000)
        );
    }

    /// A finished span named `name` with `attributes`, lasting 1.5 s.
    fn span(name: &'static str, attributes: Vec<opentelemetry::KeyValue>) -> SpanData {
        use opentelemetry::trace::{
            SpanContext, SpanId, SpanKind, Status, TraceFlags, TraceId, TraceState,
        };
        use opentelemetry::InstrumentationScope;
        use opentelemetry_sdk::trace::{SpanEvents, SpanLinks};
        let start = SystemTime::now();
        SpanData {
            span_context: SpanContext::new(
                TraceId::from_bytes([0xab; 16]),
                SpanId::from_bytes([0xcd; 8]),
                TraceFlags::SAMPLED,
                false,
                TraceState::default(),
            ),
            parent_span_id: SpanId::INVALID,
            parent_span_is_remote: false,
            span_kind: SpanKind::Internal,
            name: name.into(),
            start_time: start,
            end_time: start + std::time::Duration::from_millis(1_500),
            attributes,
            dropped_attributes_count: 0,
            events: SpanEvents::default(),
            links: SpanLinks::default(),
            status: Status::Unset,
            instrumentation_scope: InstrumentationScope::builder("bookclerk").build(),
        }
    }

    #[test]
    fn spans_become_units_with_their_dimensions_only() {
        use opentelemetry::KeyValue;
        let request = unit_of(&span(
            "http.request",
            vec![
                KeyValue::new("method", "GET"),
                KeyValue::new("path", "/api/covers/secret-title"),
                KeyValue::new("route", "/api/covers/{id}"),
                KeyValue::new("status", 503_i64),
            ],
        ))
        .expect("a unit");
        assert_eq!(request.key.op.as_deref(), Some("GET /api/covers/{id}"));
        assert_eq!(request.key.status, Some(503));
        assert_eq!(request.key.outcome, Outcome::Exception);
        assert_eq!(request.duration_ms, 1_500);

        let call = unit_of(&span(
            "plugin.call",
            vec![
                KeyValue::new("plugin", "libro"),
                KeyValue::new("method", "titleMeta"),
            ],
        ))
        .expect("a unit");
        assert_eq!(call.key.plugin.as_deref(), Some("libro"));
        assert_eq!(call.key.op.as_deref(), Some("titleMeta"));

        let event = unit_of(&span(
            "event.deliver",
            vec![KeyValue::new("plugin_id", "search")],
        ))
        .expect("a unit");
        assert_eq!(
            (event.key.plugin.as_deref(), event.key.op),
            (Some("search"), None)
        );

        let pass = unit_of(&span(
            "service.pass",
            vec![KeyValue::new("service", "reconciler")],
        ))
        .expect("a unit");
        assert_eq!(pass.key.op.as_deref(), Some("reconciler"));
        assert!(unit_of(&span("db.batch", vec![])).is_none());

        let row = unit_row(&request);
        assert_eq!(row.trace_id, "ab".repeat(16));
        assert_eq!(row.span_id, "cd".repeat(8));
    }

    #[test]
    fn quantiles_never_pass_the_longest_unit() {
        let mut t = Totals::default();
        t.add(3);
        assert_eq!((t.quantile(50), t.quantile(95)), (3, 3));
        t.add(400_000);
        assert_eq!(t.quantile(95), 400_000);
    }
}
