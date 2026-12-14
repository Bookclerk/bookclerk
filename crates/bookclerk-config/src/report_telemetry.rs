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
//! observability is on, so a report has it even with no destination, but
//! only while reports can be sent ([`set_recording`]).

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// Whether failed or slowest rows were left out to keep the section
    /// within [`MAX_TELEMETRY_BYTES`], so an empty failed list does not mean
    /// every unit ended `ok`.
    #[serde(skip_serializing_if = "is_false")]
    pub trimmed: bool,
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

/// Whether `b` is `false` (serde leaves such fields out).
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
fn is_false(b: &bool) -> bool {
    !*b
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

    /// Adds another series' totals to these.
    fn merge(&mut self, other: &Self) {
        self.count = self.count.saturating_add(other.count);
        self.total_ms = self.total_ms.saturating_add(other.total_ms);
        self.max_ms = self.max_ms.max(other.max_ms);
        for (mine, theirs) in self.buckets.iter_mut().zip(other.buckets.iter()) {
            *mine = mine.saturating_add(*theirs);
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
    /// The slowest units that ended in this minute, at most
    /// [`MAX_SLOWEST_UNITS`], in no order. Kept per minute so that when an
    /// old minute leaves the window, the slowest of the minutes still in it
    /// take its units' places.
    slowest: Vec<Unit>,
    /// The failed units that ended in this minute, the earliest to end
    /// first, at most [`MAX_FAILED_UNITS`]. Kept per minute for the same
    /// reason, and so a minute dated past the clock (it stepped back) does
    /// not push out failures that are still reported.
    failed: Vec<Unit>,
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
}

impl Window {
    /// Adds one finished unit, as of minute `now` (minutes since the
    /// epoch). A unit that ended before the window, or more than a minute
    /// after `now` (the clock stepped back since), is left out, so a date
    /// the clock no longer agrees with cannot hold the window.
    fn add(&mut self, unit: Unit, now: u64) {
        let index = unit.end_ms / MINUTE_MS;
        let first = now.saturating_add(1).saturating_sub(WINDOW_MINUTES);
        let last = now.saturating_add(1);
        self.forget_before(first);
        if index < first || index > last {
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
            if unit.key.outcome != Outcome::Ok {
                // Kept in end order, whatever order units arrive in; the
                // earliest to end goes first when the list is full.
                let at = minute.failed.partition_point(|u| u.end_ms <= unit.end_ms);
                minute.failed.insert(at, unit.clone());
                if minute.failed.len() > MAX_FAILED_UNITS {
                    minute.failed.remove(0);
                }
            }
            keep_if_slow(&mut minute.slowest, unit);
        }
    }

    /// Drops every minute before minute `first`. Minutes dated after the
    /// clock (it stepped back) are kept: the copy leaves them out, and they
    /// come back once the clock catches up.
    fn forget_before(&mut self, first: u64) {
        while self.minutes.front().is_some_and(|m| m.index < first) {
            self.minutes.pop_front();
        }
    }

    /// A copy of what the window holds as of minute `now`, taken quickly so
    /// the lock is not held while the section is built. Units dated after
    /// minute `now` (the clock stepped back since) stay in the window but
    /// are left out of the copy.
    fn copy(&mut self, now: u64) -> Copied {
        self.forget_before(now.saturating_add(1).saturating_sub(WINDOW_MINUTES));
        let past = |m: &&Minute| m.index <= now;
        Copied {
            minutes: self
                .minutes
                .iter()
                .filter(past)
                .map(|m| {
                    (
                        m.index,
                        m.series
                            .iter()
                            .map(|(k, t)| (k.clone(), t.clone()))
                            .collect(),
                        m.overflow,
                    )
                })
                .collect(),
            failed: self
                .minutes
                .iter()
                .rev()
                .filter(past)
                .flat_map(|m| m.failed.iter().rev())
                .take(MAX_FAILED_UNITS)
                .cloned()
                .collect(),
            slowest: self
                .minutes
                .iter()
                .filter(past)
                .fold(Vec::new(), |mut slowest, m| {
                    for unit in &m.slowest {
                        keep_if_slow(&mut slowest, unit.clone());
                    }
                    slowest
                }),
        }
    }
}

/// Adds `unit` to `slowest` while it holds fewer than
/// [`MAX_SLOWEST_UNITS`], or in place of its fastest unit when `unit` took
/// longer.
///
/// # Arguments
///
/// * `slowest` - The units kept so far, in no order.
/// * `unit` - The unit that may join them.
fn keep_if_slow(slowest: &mut Vec<Unit>, unit: Unit) {
    if slowest.len() < MAX_SLOWEST_UNITS {
        slowest.push(unit);
    } else if let Some((i, fastest)) = slowest
        .iter()
        .enumerate()
        .min_by_key(|(_, u)| (u.duration_ms, u.end_ms))
    {
        if unit.duration_ms > fastest.duration_ms {
            if let Some(slot) = slowest.get_mut(i) {
                *slot = unit;
            }
        }
    }
}

/// One minute as [`Window::copy`] takes it: its index, its series and its
/// overflow.
type CopiedMinute = (u64, Vec<(SeriesKey, Totals)>, u64);

/// What [`Window::copy`] takes out of the window.
#[derive(Debug, Default)]
struct Copied {
    /// Per minute: its index, its series and its overflow, oldest first.
    minutes: Vec<CopiedMinute>,
    /// Failed units, newest first.
    failed: Vec<Unit>,
    /// The slowest units, in no order.
    slowest: Vec<Unit>,
}

impl Copied {
    /// The section, within [`MAX_TELEMETRY_BYTES`], or `None` when the
    /// window held no unit.
    fn build(mut self) -> Option<ReportTelemetry> {
        if self.minutes.is_empty() && self.failed.is_empty() && self.slowest.is_empty() {
            return None;
        }
        self.slowest.sort_by(|a, b| {
            b.duration_ms
                .cmp(&a.duration_ms)
                .then(b.end_ms.cmp(&a.end_ms))
        });
        let mut section = ReportTelemetry {
            interval_ms: MINUTE_MS,
            minutes: self
                .minutes
                .into_iter()
                .map(|(index, series, overflow)| minute_row(index, series, overflow))
                .collect(),
            failed: self.failed.iter().map(unit_row).collect(),
            slowest: self.slowest.iter().map(unit_row).collect(),
            trimmed: false,
        };
        fit(&mut section, MAX_TELEMETRY_BYTES);
        Some(section)
    }
}

/// Bytes of `value`'s JSON (`usize::MAX` if it cannot be written).
fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |v| v.len())
}

/// Bytes of a JSON array whose items take `sizes` bytes each.
fn array_len(sizes: &[usize]) -> usize {
    sizes
        .iter()
        .fold(0_usize, |n, s| n.saturating_add(*s))
        .saturating_add(sizes.len().saturating_sub(1))
}

/// Trims `section` until its JSON fits in `budget` bytes: the oldest
/// minutes go first (the newest is kept), then the oldest failed units and
/// the fastest of the slowest, then the last minute. Each row is written
/// once to measure it.
fn fit(section: &mut ReportTelemetry, budget: usize) {
    let base = json_len(&ReportTelemetry {
        interval_ms: section.interval_ms,
        minutes: Vec::new(),
        failed: Vec::new(),
        slowest: Vec::new(),
        trimmed: true,
    });
    let mut minutes: Vec<usize> = section.minutes.iter().map(json_len).collect();
    let mut failed: Vec<usize> = section.failed.iter().map(json_len).collect();
    let mut slowest: Vec<usize> = section.slowest.iter().map(json_len).collect();
    let size = |m: &[usize], f: &[usize], s: &[usize]| {
        base.saturating_add(array_len(m))
            .saturating_add(array_len(f))
            .saturating_add(array_len(s))
    };
    let mut dropped_minutes = 0;
    while size(&minutes, &failed, &slowest) > budget && minutes.len() > 1 {
        minutes.remove(0);
        dropped_minutes += 1;
    }
    while size(&minutes, &failed, &slowest) > budget && (!failed.is_empty() || !slowest.is_empty())
    {
        if failed.len() >= slowest.len() {
            failed.pop();
        } else {
            slowest.pop();
        }
    }
    if size(&minutes, &failed, &slowest) > budget {
        minutes.clear();
        dropped_minutes = section.minutes.len();
    }
    section
        .minutes
        .drain(..dropped_minutes.min(section.minutes.len()));
    if failed.len() < section.failed.len() || slowest.len() < section.slowest.len() {
        section.trimmed = true;
    }
    section.failed.truncate(failed.len());
    section.slowest.truncate(slowest.len());
}

/// A label cut to [`MAX_LABEL_CHARS`].
fn cut(text: &str) -> String {
    text.chars().take(MAX_LABEL_CHARS).collect()
}

/// The report row of one minute, its series most units first. Labels are
/// redacted here, and series whose redacted labels match are merged.
fn minute_row(index: u64, series: Vec<(SeriesKey, Totals)>, overflow: u64) -> MinuteRow {
    let mut merged: HashMap<SeriesKey, Totals> = HashMap::with_capacity(series.len());
    for (mut key, totals) in series {
        key.plugin = key.plugin.as_deref().map(redact_str);
        key.op = key.op.as_deref().map(redact_str);
        merged.entry(key).or_default().merge(&totals);
    }
    let mut rows: Vec<SeriesRow> = merged
        .into_iter()
        .map(|(key, totals)| SeriesRow {
            kind: key.kind.as_str(),
            outcome: key.outcome.as_str(),
            p50_ms: totals.quantile(50),
            p95_ms: totals.quantile(95),
            plugin: key.plugin,
            op: key.op,
            status: key.status,
            count: totals.count,
            total_ms: totals.total_ms,
            max_ms: totals.max_ms,
        })
        .collect();
    rows.sort_by(|a, b| {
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
        start_unix_ms: index.saturating_mul(MINUTE_MS),
        series: rows,
        overflow,
    }
}

/// The report row of one unit, its labels redacted.
fn unit_row(unit: &Unit) -> UnitRow {
    UnitRow {
        end_unix_ms: unit.end_ms,
        kind: unit.key.kind.as_str(),
        outcome: unit.key.outcome.as_str(),
        plugin: unit.key.plugin.as_deref().map(redact_str),
        op: unit.key.op.as_deref().map(redact_str),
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
        .map(|p| cut(&plugin_label(&p)));
    let status = match kind {
        // Only real HTTP statuses: the collector refuses others.
        InvocationKind::Request => status_code(span).filter(|code| (100..=599).contains(code)),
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
            op: operation(kind, span).map(|op| cut(&op)),
            status,
        },
        end_ms: unix_ms(span.end_time),
        duration_ms,
        trace_id: span.span_context.trace_id().to_bytes(),
        span_id: span.span_context.span_id().to_bytes(),
    })
}

/// A plugin key as the section names it: a key that holds a folder
/// (`path:file:///home/…/example`, a plugin installed from a local folder)
/// becomes `path:` and the folder's last part, and a key whose index is a
/// local file (`registry:file:///…/index.json#author/name`) becomes
/// `registry:local#author/name`, so no path leaves the machine; any other
/// key is kept.
///
/// # Arguments
///
/// * `key` - The span's `plugin` or `plugin_id` value.
///
/// # Returns
///
/// The label.
fn plugin_label(key: &str) -> Cow<'_, str> {
    let path = key.strip_prefix("path:").or_else(|| {
        let drive = matches!(
            key.as_bytes(),
            [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic()
        );
        (drive || key.starts_with(['/', '\\']) || key.contains(":\\") || key.starts_with("file:"))
            .then_some(key)
    });
    match path {
        Some(path) => {
            let last = path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default();
            Cow::Owned(format!("path:{last}"))
        }
        // A registry or package index read from a local folder
        // (`registry:file:///…/index.json#author/name`): the folder goes,
        // the scheme and package stay.
        None if key
            .split_once(':')
            .is_some_and(|(_, source)| source.starts_with("file:")) =>
        {
            let scheme = key.split_once(':').map_or("", |(scheme, _)| scheme);
            match key.rsplit_once('#') {
                Some((_, package)) => Cow::Owned(format!("{scheme}:local#{package}")),
                None => Cow::Owned(format!("{scheme}:local")),
            }
        }
        None => Cow::Borrowed(key),
    }
}

/// Records units into a window while reports can be sent.
#[derive(Debug)]
struct Recorder {
    /// The window, the generation it belongs to, and the Unix ms recording
    /// last started at (`None` while it is off).
    state: Mutex<RecorderState>,
    /// The recording generation: odd while recording, even while off, and
    /// raised by one on every start and stop. Read without the lock first,
    /// so an install that shares no reports pays one atomic load per span.
    generation: AtomicU64,
}

/// What [`Recorder`] keeps under its lock.
#[derive(Debug)]
struct RecorderState {
    /// The units recorded in the current generation.
    window: Window,
    /// The generation `window` belongs to (equal to
    /// [`Recorder::generation`] whenever the lock is free).
    generation: u64,
}

impl Recorder {
    /// A recorder that is off.
    const fn new() -> Self {
        Self {
            state: Mutex::new(RecorderState {
                window: Window {
                    minutes: VecDeque::new(),
                },
                generation: 0,
            }),
            generation: AtomicU64::new(0),
        }
    }

    /// The generation to pass to [`Recorder::record`], or `None` while
    /// recording is off.
    fn recording(&self) -> Option<u64> {
        let generation = self.generation.load(Ordering::Acquire);
        (generation % 2 == 1).then_some(generation)
    }

    /// Starts or stops recording. Stopping empties the window. Either one
    /// starts a new generation, so a unit read under the old one is never
    /// added. No wall-clock time is compared, so a clock that steps back
    /// does not hold recording up.
    fn set(&self, on: bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if (state.generation % 2 == 1) == on {
            return;
        }
        let generation = state.generation.wrapping_add(1);
        *state = RecorderState {
            window: Window::default(),
            generation,
        };
        self.generation.store(generation, Ordering::Release);
    }

    /// Adds `unit` as of minute `now` when `generation` (from
    /// [`Recorder::recording`]) is still the current one. Checked under the
    /// lock, so a unit read just before recording stopped, or across a quick
    /// stop and start, is not added to the new window.
    ///
    /// `now` reads the clock (minutes since the epoch) under the lock, so
    /// a call that waited for the lock does not act on a stale minute.
    fn record(&self, unit: Unit, generation: u64, now: impl FnOnce() -> u64) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if generation % 2 == 1 && state.generation == generation {
            state.window.add(unit, now());
        }
    }

    /// The section as of the minute `now` reads under the lock; the section
    /// is built after the lock is released.
    fn snapshot(&self, now: impl FnOnce() -> u64) -> Option<ReportTelemetry> {
        let copied = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let minute = now();
            state.window.copy(minute)
        };
        copied.build()
    }
}

/// The process's recorder.
static RECORDER: Recorder = Recorder::new();

/// Starts or stops recording (the diagnostics handle follows
/// `diagnostics.share_reports` with it). Stopping empties the window, and
/// units handed over while it was off are never added.
///
/// # Arguments
///
/// * `on` - Whether reports can be sent from now on.
pub fn set_recording(on: bool) {
    RECORDER.set(on);
}

/// The recorder's current generation: it changes each time recording
/// starts or stops, so an upload that read it before copying the window
/// can tell, just before it sends, whether sharing was turned off (or off
/// and on again) since.
#[must_use]
pub fn generation() -> u64 {
    RECORDER.generation.load(Ordering::Acquire)
}

/// The current minute since the Unix epoch.
fn current_minute() -> u64 {
    unix_ms(SystemTime::now()) / MINUTE_MS
}

/// Counts a finished span when it ends a unit of work and reports can be
/// sent; any other span is ignored.
///
/// # Arguments
///
/// * `span` - The finished span, as the OpenTelemetry SDK hands it over.
pub fn record(span: &SpanData) {
    let Some(generation) = RECORDER.recording() else {
        return;
    };
    if let Some(unit) = unit_of(span) {
        RECORDER.record(unit, generation, current_minute);
    }
}

/// The section for a report sent now, or `None` when no unit of work ended
/// in the last [`WINDOW_MINUTES`] minutes. The window is copied under its
/// lock; the section is built after the lock is released.
#[must_use]
pub fn snapshot() -> Option<ReportTelemetry> {
    RECORDER.snapshot(current_minute)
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

    impl Window {
        /// Adds `u` with a clock that never runs back: now is the newest
        /// minute seen.
        fn push(&mut self, u: Unit) {
            let now = (u.end_ms / MINUTE_MS).max(self.minutes.back().map_or(0, |m| m.index));
            self.add(u, now);
        }

        /// The section as of `now_ms`.
        fn snapshot(&mut self, now_ms: u64) -> Option<ReportTelemetry> {
            self.copy(now_ms / MINUTE_MS).build()
        }
    }

    #[test]
    fn a_unit_dated_past_the_clock_cannot_hold_the_window() {
        let mut w = Window::default();
        let now = at(0) / MINUTE_MS;
        // A unit stamped an hour ahead (the clock stepped back since).
        w.add(
            unit(InvocationKind::Job, Outcome::Ok, "j", at(60), 5),
            now + 60,
        );
        w.add(unit(InvocationKind::Job, Outcome::Ok, "j", at(0), 5), now);
        w.add(unit(InvocationKind::Job, Outcome::Ok, "j", at(90), 5), now);
        let s = w.snapshot(at(0)).expect("units");
        assert_eq!(s.minutes.len(), 1);
        assert_eq!(s.minutes[0].start_unix_ms, at(0) - 1_000);
        assert_eq!(s.slowest.len(), 1);
    }

    #[test]
    fn failures_still_reported_survive_a_clock_step_back() {
        let failed = |end_ms| unit(InvocationKind::Job, Outcome::Exception, "j", end_ms, 5);
        let mut w = Window::default();
        let now = at(0) / MINUTE_MS;
        w.add(failed(at(0)), now);
        for i in 0..MAX_FAILED_UNITS as u64 {
            w.add(failed(at(1) + i), now + 1);
        }
        // The clock goes back to minute 0: minute 1 is left out of the
        // report, and minute 0's failure is still there to show.
        let s = w.snapshot(at(0)).expect("units");
        assert_eq!(s.failed.len(), 1);
        assert_eq!(s.failed[0].end_unix_ms, at(0));
        // Once the clock catches up, minute 1 comes back whole.
        let s = w.snapshot(at(1)).expect("units");
        assert_eq!(s.failed.len(), MAX_FAILED_UNITS);
        assert_eq!(s.minutes.len(), 2);
    }

    #[test]
    fn a_stale_clock_read_keeps_newer_minutes() {
        let job = |end_ms| unit(InvocationKind::Job, Outcome::Ok, "j", end_ms, 5);
        let mut w = Window::default();
        let now = at(0) / MINUTE_MS;
        w.add(job(at(2)), now + 2);
        // A call that read minute 0 before the one above took the lock.
        w.add(job(at(0)), now);
        let s = w.snapshot(at(2)).expect("units");
        assert_eq!(s.minutes.len(), 2);
    }

    #[test]
    fn a_section_that_lost_rows_to_its_budget_says_so() {
        let mut w = Window::default();
        for i in 0..MAX_FAILED_UNITS as u64 {
            w.push(unit(
                InvocationKind::Job,
                Outcome::Exception,
                &"x".repeat(MAX_LABEL_CHARS),
                at(0) + i,
                5,
            ));
        }
        let mut section = w.copy(at(0) / MINUTE_MS).build().expect("units");
        assert!(!section.trimmed);
        fit(&mut section, 1_024);
        assert!(section.trimmed);
        assert!(section.failed.len() < MAX_FAILED_UNITS);
    }

    #[test]
    fn series_whose_redacted_labels_match_are_merged() {
        let mut a = Totals::default();
        a.add(10);
        let mut b = Totals::default();
        b.add(30);
        let key = |op: &str| SeriesKey {
            kind: InvocationKind::Job,
            outcome: Outcome::Ok,
            plugin: None,
            op: Some(op.to_string()),
            status: None,
        };
        let row = minute_row(1, vec![(key("same"), a.clone()), (key("same"), b)], 0);
        assert_eq!(row.series.len(), 1);
        assert_eq!((row.series[0].count, row.series[0].total_ms), (2, 40));
        let row = minute_row(1, vec![(key("one"), a.clone()), (key("two"), a)], 0);
        assert_eq!(row.series.len(), 2);
    }

    /// Minute `n` after an arbitrary start, in Unix milliseconds.
    fn at(n: u64) -> u64 {
        (29_000_000 + n) * MINUTE_MS + 1_000
    }

    #[test]
    fn units_add_up_per_minute_and_series() {
        let mut w = Window::default();
        for ms in [10, 20, 30, 4_000] {
            w.push(unit(
                InvocationKind::Request,
                Outcome::Ok,
                "GET /a",
                at(0),
                ms,
            ));
        }
        w.push(unit(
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
        w.push(unit(
            InvocationKind::Job,
            Outcome::Exception,
            "scan",
            at(0),
            5,
        ));
        w.push(unit(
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
        w.push(unit(InvocationKind::Event, Outcome::Ok, "e", at(5), 5));
        w.push(unit(InvocationKind::Event, Outcome::Ok, "e", at(3), 5));
        w.push(unit(InvocationKind::Event, Outcome::Ok, "e", at(4), 5));
        let s = w.snapshot(at(5)).expect("units");
        let starts: Vec<u64> = s.minutes.iter().map(|m| m.start_unix_ms).collect();
        assert_eq!(starts, vec![at(3) - 1_000, at(4) - 1_000, at(5) - 1_000]);
    }

    #[test]
    fn series_past_the_cap_count_as_overflow() {
        let mut w = Window::default();
        for i in 0..MAX_SERIES_PER_MINUTE + 5 {
            w.push(unit(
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
            w.push(unit(
                InvocationKind::Job,
                Outcome::Canceled,
                "j",
                at(0) + i,
                i,
            ));
        }
        for i in 0..MAX_SLOWEST_UNITS as u64 + 3 {
            w.push(unit(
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
    fn slow_units_of_later_minutes_take_the_places_of_expired_ones() {
        let mut w = Window::default();
        for _ in 0..MAX_SLOWEST_UNITS {
            w.push(unit(InvocationKind::Job, Outcome::Ok, "j", at(0), 1_000));
        }
        for _ in 0..MAX_SLOWEST_UNITS {
            w.push(unit(InvocationKind::Job, Outcome::Ok, "j", at(1), 500));
        }
        // Minute 0 has left the window; minute 1's units are still in it.
        let s = w.snapshot(at(WINDOW_MINUTES)).expect("units");
        assert_eq!(s.slowest.len(), MAX_SLOWEST_UNITS);
        assert!(s.slowest.iter().all(|u| u.duration_ms == 500));
        // While both minutes are in the window, the slower ones win.
        let mut w = Window::default();
        for _ in 0..MAX_SLOWEST_UNITS {
            w.push(unit(InvocationKind::Job, Outcome::Ok, "j", at(0), 1_000));
        }
        w.push(unit(InvocationKind::Job, Outcome::Ok, "j", at(1), 500));
        let s = w.snapshot(at(1)).expect("units");
        assert_eq!(s.slowest.len(), MAX_SLOWEST_UNITS);
        assert!(s.slowest.iter().all(|u| u.duration_ms == 1_000));
    }

    #[test]
    fn the_section_fits_its_byte_budget() {
        let mut w = Window::default();
        let long = "x".repeat(MAX_LABEL_CHARS);
        for m in 0..WINDOW_MINUTES {
            for i in 0..MAX_SERIES_PER_MINUTE {
                w.push(unit(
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
        // Ended now, so a snapshot taken right after never sees it as a
        // unit from a minute still to come.
        let end = SystemTime::now();
        let start = end
            .checked_sub(std::time::Duration::from_millis(1_500))
            .unwrap_or(end);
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
            end_time: end,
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
    fn units_are_recorded_only_while_reports_can_be_sent() {
        let job = |end_ms| unit(InvocationKind::Job, Outcome::Ok, "j", end_ms, 5);
        let now = at(0) / MINUTE_MS;
        let r = Recorder::new();
        assert_eq!(r.recording(), None);
        r.record(job(at(0)), 0, || now);
        assert!(r.snapshot(|| now).is_none());
        r.set(true);
        let first = r.recording().expect("recording");
        r.record(job(at(0)), first, || now);
        assert_eq!(r.snapshot(|| now).map(|s| s.slowest.len()), Some(1));
        r.set(false);
        assert_eq!(r.recording(), None);
        assert!(r.snapshot(|| now).is_none());
        // A unit read while recording was on, handed over after it stopped.
        r.record(job(at(0) + 20), first, || now);
        assert!(r.snapshot(|| now).is_none());
        r.set(true);
        let second = r.recording().expect("recording");
        r.record(job(at(0) + 40), second, || now);
        assert_eq!(r.snapshot(|| now).map(|s| s.slowest.len()), Some(1));
    }

    #[test]
    fn a_unit_read_before_a_quick_stop_and_start_is_not_added() {
        let job = |end_ms| unit(InvocationKind::Job, Outcome::Ok, "j", end_ms, 5);
        let now = at(0) / MINUTE_MS;
        let r = Recorder::new();
        r.set(true);
        let stale = r.recording().expect("recording");
        // Stopped and started again before the unit was handed over, even
        // within the millisecond it ended in.
        r.set(false);
        r.set(true);
        r.record(job(at(0)), stale, || now);
        assert!(r.snapshot(|| now).is_none());
        let current = r.recording().expect("recording");
        r.record(job(at(0)), current, || now);
        assert_eq!(r.snapshot(|| now).map(|s| s.slowest.len()), Some(1));
    }

    #[test]
    fn recording_keeps_going_after_the_clock_steps_back() {
        let job = |end_ms| unit(InvocationKind::Job, Outcome::Ok, "j", end_ms, 5);
        let r = Recorder::new();
        r.set(true);
        let current = r.recording().expect("recording");
        // Started at 12:00, then the clock is corrected to 11:00: units
        // that end at 11:00 still count.
        let earlier = at(0) - 3_600_000;
        r.record(job(earlier), current, || earlier / MINUTE_MS);
        assert_eq!(
            r.snapshot(|| earlier / MINUTE_MS).map(|s| s.slowest.len()),
            Some(1)
        );
    }

    #[test]
    fn the_process_recorder_counts_finished_spans() {
        use opentelemetry::KeyValue;
        set_recording(true);
        // An odd generation is a recording one.
        assert_eq!(generation() % 2, 1);
        record(&span(
            "plugin.call",
            vec![
                KeyValue::new("plugin", "recording-test"),
                KeyValue::new("method", "recordingTest"),
            ],
        ));
        assert!(snapshot().is_some_and(|s| s
            .slowest
            .iter()
            .any(|u| u.op.as_deref() == Some("recordingTest"))));
    }

    #[test]
    fn failed_units_are_ordered_by_when_they_ended() {
        let mut w = Window::default();
        let failed = |end_ms| unit(InvocationKind::Job, Outcome::Exception, "j", end_ms, 5);
        for i in 0..MAX_FAILED_UNITS as u64 {
            w.push(failed(at(0) + 100 + i));
        }
        // Arrives last but ended first: it is the one left out.
        w.push(failed(at(0)));
        w.push(failed(at(0) + 50));
        let s = w.snapshot(at(0)).expect("units");
        assert_eq!(s.failed.len(), MAX_FAILED_UNITS);
        assert_eq!(
            s.failed[0].end_unix_ms,
            at(0) + 100 + MAX_FAILED_UNITS as u64 - 1
        );
        assert!(s
            .failed
            .windows(2)
            .all(|p| p[0].end_unix_ms >= p[1].end_unix_ms));
        assert!(s.failed.iter().all(|u| u.end_unix_ms != at(0)));
    }

    #[test]
    fn a_snapshot_leaves_out_units_dated_after_it() {
        let mut w = Window::default();
        let now = at(1) / MINUTE_MS;
        w.add(
            unit(InvocationKind::Job, Outcome::Exception, "j", at(1), 9),
            now,
        );
        w.add(unit(InvocationKind::Job, Outcome::Ok, "j", at(0), 5), now);
        // The clock stepped back one minute.
        let s = w.snapshot(at(0)).expect("units");
        assert_eq!(s.minutes.len(), 1);
        assert!(s.failed.is_empty());
        assert_eq!(s.slowest.len(), 1);
        assert_eq!(s.slowest[0].duration_ms, 5);
    }

    #[test]
    fn plugin_keys_that_hold_a_folder_keep_only_its_last_part() {
        assert_eq!(
            plugin_label("path:file:///home/alice/plugins/example"),
            "path:example"
        );
        assert_eq!(
            plugin_label("path:file:///home/alice/plugins/example/"),
            "path:example"
        );
        assert_eq!(plugin_label("/srv/plugins/x"), "path:x");
        assert_eq!(plugin_label("C:\\Users\\a\\p"), "path:p");
        assert_eq!(plugin_label("C:/Users/a/p"), "path:p");
        assert_eq!(plugin_label("\\\\server\\share\\p"), "path:p");
        assert_eq!(
            plugin_label("registry:file:///home/alice/private/index.json#community/echo"),
            "registry:local#community/echo"
        );
        assert_eq!(
            plugin_label("registry:https://plugins.example/index.json#author/foo"),
            "registry:https://plugins.example/index.json#author/foo"
        );
        assert_eq!(
            plugin_label("registry:https://plugins.example/releases/file:index.json#author/foo"),
            "registry:https://plugins.example/releases/file:index.json#author/foo"
        );
        assert_eq!(plugin_label("libro"), "libro");
        assert_eq!(
            plugin_label("platform:bookclerk/sqlite"),
            "platform:bookclerk/sqlite"
        );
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
