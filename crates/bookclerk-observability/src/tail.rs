//! Tail items for tail consumers: each finished unit of work with the logs
//! recorded while it ran.
//!
//! While a tail consumer exists, [`TailCollector`] holds each trace's
//! tapped logs (by span) and the parents of the trace's ended spans. When a
//! span that ends a unit of work finishes ([`InvocationKind::of_span`]), it
//! takes the logs of its own span and of its ended descendants that no
//! nested unit of work took first, and [`tail_item`] turns them into one
//! JSON [`TailItem`] per consumer, at that consumer's redaction level.
//! Nothing is sampled. Memory is bounded: [`TAIL_BUFFER_BYTES`] in all, the
//! least recently touched trace dropped first, and traces idle for
//! [`TAIL_TRACE_IDLE`] dropped. A dropped trace is remembered for a while,
//! so the items of its later units of work say they are `truncated`.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use bookclerk_config::telemetry_tap::TapLog;
use bookclerk_plugin_abi::tail::{
    TailEvent, TailEventKind, TailException, TailItem, TailLog, TailOutcome, MAX_TAIL_ITEM_LOGS,
    TAIL_HOST_SCRIPT_NAME,
};
use opentelemetry::trace::{SpanId, Status};
use opentelemetry_sdk::trace::SpanData;
use serde_json::{Map, Value};
use tracing::Level;

use crate::record::{
    attribute, nanos, redact, status_code, InvocationKind, Outcome, PLUGIN_ATTRIBUTE,
};
use crate::settings::Redaction;

/// Bytes of logs the collector holds across all traces: 8 MiB.
pub const TAIL_BUFFER_BYTES: usize = 8 * 1024 * 1024;

/// A trace with no new log or span for this long is dropped.
pub const TAIL_TRACE_IDLE: Duration = Duration::from_secs(15 * 60);

/// Most logs one trace holds before later ones are dropped.
const MAX_TRACE_LOGS: usize = 10 * MAX_TAIL_ITEM_LOGS;

/// Deepest chain of spans followed from a log to the unit of work.
const MAX_SPAN_DEPTH: usize = 256;

/// Bytes a parent link is counted as.
const PARENT_BYTES: usize = 32;

/// Most dropped traces remembered at once; the oldest is forgotten first.
const MAX_DROPPED_TRACES: usize = 4096;

/// Field read as an error's kind.
const ERROR_TYPE_FIELD: &str = "error.type";

/// One held log and the span it was recorded in.
#[derive(Debug)]
struct Held {
    /// The span it was recorded in.
    span: [u8; 8],
    /// The log, redacted at the secrets level.
    log: TapLog,
    /// Bytes it is counted as.
    bytes: usize,
}

/// What one trace holds.
#[derive(Debug)]
struct Trace {
    /// Logs not yet taken, oldest first.
    logs: Vec<Held>,
    /// Ended spans that are not units of work, to their parents.
    parents: HashMap<[u8; 8], [u8; 8]>,
    /// Bytes held for the trace.
    bytes: usize,
    /// Last time a log or span of the trace arrived.
    touched: Instant,
    /// Whether logs of the trace were dropped for its cap.
    overflowed: bool,
}

impl Trace {
    /// An empty trace touched at `now`.
    fn new(now: Instant) -> Self {
        Self {
            logs: Vec::new(),
            parents: HashMap::new(),
            bytes: 0,
            touched: now,
            overflowed: false,
        }
    }
}

/// The collector's shared state.
#[derive(Debug, Default)]
struct State {
    /// Traces by id.
    traces: HashMap<[u8; 16], Trace>,
    /// Bytes held in all.
    bytes: usize,
    /// Traces dropped while holding logs or links, to when they were
    /// dropped: their later items lost lines and are marked `truncated`.
    dropped: HashMap<[u8; 16], Instant>,
}

impl State {
    /// Drops idle traces, then the least recently touched ones until
    /// `incoming` more bytes fit.
    fn make_room(&mut self, now: Instant, incoming: usize) {
        let idle: Vec<[u8; 16]> = self
            .traces
            .iter()
            .filter(|(_, trace)| now.duration_since(trace.touched) >= TAIL_TRACE_IDLE)
            .map(|(id, _)| *id)
            .collect();
        for id in idle {
            self.drop_trace(id, now);
        }
        while self.bytes.saturating_add(incoming) > TAIL_BUFFER_BYTES {
            let Some(oldest) = self
                .traces
                .iter()
                .min_by_key(|(_, trace)| trace.touched)
                .map(|(id, _)| *id)
            else {
                break;
            };
            self.drop_trace(oldest, now);
        }
    }

    /// Drops trace `id` and remembers that it lost what it held.
    fn drop_trace(&mut self, id: [u8; 16], now: Instant) {
        let Some(trace) = self.traces.remove(&id) else {
            return;
        };
        self.bytes = self.bytes.saturating_sub(trace.bytes);
        self.remember_loss(id, now);
    }

    /// Remembers that trace `id` lost lines, so its units of work that end
    /// later report `truncated`.
    fn remember_loss(&mut self, id: [u8; 16], now: Instant) {
        self.dropped
            .retain(|_, at| now.duration_since(*at) < TAIL_TRACE_IDLE);
        if self.dropped.len() >= MAX_DROPPED_TRACES {
            if let Some(oldest) = self
                .dropped
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(id, _)| *id)
            {
                self.dropped.remove(&oldest);
            }
        }
        self.dropped.insert(id, now);
    }
}

/// The logs a finished unit of work takes.
#[derive(Debug, Default)]
pub struct Finished {
    /// Its logs, oldest first.
    pub logs: Vec<TapLog>,
    /// Whether some of its trace's logs were dropped for the caps.
    pub truncated: bool,
}

/// Groups tapped logs by the unit of work they ran in.
#[derive(Debug, Default)]
pub struct TailCollector {
    /// Held traces.
    state: Mutex<State>,
}

impl TailCollector {
    /// Holds `log` until the unit of work it ran in ends. A log outside a
    /// trace belongs to no unit of work and is not held.
    pub fn log(&self, log: &TapLog) {
        let (Some(trace_id), Some(span)) = (log.trace_id, log.span_id) else {
            return;
        };
        let bytes = log_bytes(log);
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.make_room(now, bytes);
        if !state.traces.contains_key(&trace_id) {
            let mut trace = Trace::new(now);
            // A trace dropped earlier lost lines its units of work own.
            trace.overflowed = state.dropped.remove(&trace_id).is_some();
            state.traces.insert(trace_id, trace);
        }
        let Some(trace) = state.traces.get_mut(&trace_id) else {
            return;
        };
        trace.touched = now;
        if trace.logs.len() >= MAX_TRACE_LOGS || bytes > TAIL_BUFFER_BYTES {
            trace.overflowed = true;
            return;
        }
        trace.logs.push(Held {
            span,
            log: log.clone(),
            bytes,
        });
        trace.bytes = trace.bytes.saturating_add(bytes);
        state.bytes = state.bytes.saturating_add(bytes);
    }

    /// Notes that a span ended.
    ///
    /// # Arguments
    ///
    /// * `data` - The finished span.
    ///
    /// # Returns
    ///
    /// The logs it takes when it ends a unit of work, else `None`.
    pub fn span(&self, data: &SpanData) -> Option<Finished> {
        let trace_id = data.span_context.trace_id().to_bytes();
        let span = data.span_context.span_id().to_bytes();
        let parent =
            (data.parent_span_id != SpanId::INVALID).then(|| data.parent_span_id.to_bytes());
        let unit = InvocationKind::of_span(&data.name).is_some();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !unit {
            // Only a trace already holding logs can need the link: a span's
            // logs arrive before it ends.
            let parent = parent?;
            if !state.traces.contains_key(&trace_id) {
                return None;
            }
            let now = Instant::now();
            state.make_room(now, PARENT_BYTES);
            if let Some(trace) = state.traces.get_mut(&trace_id) {
                trace.touched = now;
                if trace.parents.insert(span, parent).is_none() {
                    trace.bytes = trace.bytes.saturating_add(PARENT_BYTES);
                    state.bytes = state.bytes.saturating_add(PARENT_BYTES);
                }
            }
            return None;
        }
        let Some(trace) = state.traces.get_mut(&trace_id) else {
            // Nothing held: complete unless the trace was dropped.
            let truncated = if parent.is_none() {
                state.dropped.remove(&trace_id).is_some()
            } else {
                state.dropped.contains_key(&trace_id)
            };
            return Some(Finished {
                logs: Vec::new(),
                truncated,
            });
        };
        let mut taken = Vec::new();
        let mut freed = 0usize;
        let mut kept = Vec::with_capacity(trace.logs.len());
        for held in std::mem::take(&mut trace.logs) {
            if belongs(&trace.parents, held.span, span) {
                freed = freed.saturating_add(held.bytes);
                taken.push(held.log);
            } else {
                kept.push(held);
            }
        }
        trace.logs = kept;
        let descendants: Vec<[u8; 8]> = trace
            .parents
            .keys()
            .copied()
            .filter(|child| belongs(&trace.parents, *child, span))
            .collect();
        for child in descendants {
            trace.parents.remove(&child);
            freed = freed.saturating_add(PARENT_BYTES);
        }
        let truncated = trace.overflowed;
        trace.bytes = trace.bytes.saturating_sub(freed);
        let done = parent.is_none() || (trace.logs.is_empty() && trace.parents.is_empty());
        let held = trace.bytes;
        if done {
            state.traces.remove(&trace_id);
            state.bytes = state.bytes.saturating_sub(freed.saturating_add(held));
            if parent.is_none() {
                state.dropped.remove(&trace_id);
            } else if truncated {
                // A refused line may be an enclosing unit's: keep the loss
                // for the units still running.
                state.remember_loss(trace_id, Instant::now());
            }
        } else {
            state.bytes = state.bytes.saturating_sub(freed);
        }
        Some(Finished {
            logs: taken,
            truncated,
        })
    }

    /// Bytes held now.
    #[must_use]
    pub fn held_bytes(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bytes
    }

    /// Drops everything held, as when the last tail consumer goes away.
    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.traces.clear();
        state.dropped.clear();
        state.bytes = 0;
    }
}

/// Whether span `from` is `target` or ended inside it.
fn belongs(parents: &HashMap<[u8; 8], [u8; 8]>, mut from: [u8; 8], target: [u8; 8]) -> bool {
    for _ in 0..MAX_SPAN_DEPTH {
        if from == target {
            return true;
        }
        match parents.get(&from) {
            Some(parent) => from = *parent,
            None => return false,
        }
    }
    false
}

/// Bytes a held log is counted as.
fn log_bytes(log: &TapLog) -> usize {
    let fields: usize = log
        .fields
        .iter()
        .map(|(key, value)| key.len().saturating_add(value.len()).saturating_add(8))
        .sum();
    128usize
        .saturating_add(log.message.len())
        .saturating_add(log.target.len())
        .saturating_add(log.plugin.as_ref().map_or(0, String::len))
        .saturating_add(fields)
}

/// Milliseconds of a nanosecond time.
fn millis(nanos: u64) -> u64 {
    nanos / 1_000_000
}

/// The tail item of a finished unit of work, encoded as JSON and cut to
/// `max_bytes`.
///
/// # Arguments
///
/// * `data` - The span that ended the unit of work.
/// * `finished` - The logs it took.
/// * `redaction` - The consumer's redaction level.
/// * `max_bytes` - The consumer's `max_record_bytes`.
///
/// # Returns
///
/// The JSON item, its later logs dropped (and `truncated` set) when it is
/// too large; `None` when `data` does not end a unit of work or the item
/// does not fit even without logs.
#[must_use]
pub fn tail_item(
    data: &SpanData,
    finished: &Finished,
    redaction: Redaction,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let kind = InvocationKind::of_span(&data.name)?;
    let text = |key: &str| attribute(data, key).map(|value| value.into_owned());
    let mut event = TailEvent {
        kind: match kind {
            InvocationKind::Request => TailEventKind::Request,
            InvocationKind::Job => TailEventKind::Job,
            InvocationKind::Event => TailEventKind::Event,
            InvocationKind::Scheduled => TailEventKind::Scheduled,
            InvocationKind::PluginCall => TailEventKind::PluginCall,
        },
        ..TailEvent::default()
    };
    match kind {
        InvocationKind::Request => {
            event.method = text("method");
            event.route = text("route");
            event.status = status_code(data);
        }
        InvocationKind::Job => event.job_kind = text("job_kind"),
        InvocationKind::Event => {
            event.event_type = text("event_type");
            // `event.deliver` names the receiving instance `plugin_id`.
            event.plugin = text("plugin_id").or_else(|| text("plugin"));
        }
        InvocationKind::Scheduled => {
            event.service = text("service").or_else(|| Some(data.name.to_string()));
        }
        InvocationKind::PluginCall => {
            event.plugin = text("plugin");
            event.rpc_method = text("method");
        }
    }
    let script_name = match kind {
        InvocationKind::PluginCall => event.plugin.clone(),
        InvocationKind::Request
        | InvocationKind::Job
        | InvocationKind::Event
        | InvocationKind::Scheduled => None,
    }
    .unwrap_or_else(|| TAIL_HOST_SCRIPT_NAME.to_string());
    let outcome = match Outcome::of_span(data) {
        Outcome::Ok => TailOutcome::Ok,
        Outcome::Exception => TailOutcome::Exception,
        Outcome::Canceled => TailOutcome::Canceled,
        Outcome::ExceededDeadline => TailOutcome::ExceededDeadline,
    };
    let mut exceptions: Vec<TailException> = finished
        .logs
        .iter()
        .filter(|log| log.level == Level::ERROR)
        .map(|log| TailException {
            timestamp: millis(log.time_unix_nano),
            name: log
                .fields
                .iter()
                .find(|(key, _)| key == ERROR_TYPE_FIELD)
                .map_or_else(|| "Error".to_string(), |(_, value)| value.clone()),
            message: redact(redaction, "message", &log.message),
        })
        .collect();
    if let Status::Error { description } = &data.status {
        if !description.is_empty() {
            exceptions.push(TailException {
                timestamp: millis(nanos(data.end_time)),
                name: text(ERROR_TYPE_FIELD).unwrap_or_else(|| "Error".to_string()),
                message: redact(redaction, "message", description),
            });
        }
    }
    let mut truncated = finished.truncated || finished.logs.len() > MAX_TAIL_ITEM_LOGS;
    let logs: Vec<TailLog> = finished
        .logs
        .iter()
        .take(MAX_TAIL_ITEM_LOGS)
        .map(|log| tail_log(log, redaction))
        .collect();
    let start = nanos(data.start_time);
    let wall = data
        .end_time
        .duration_since(data.start_time)
        .unwrap_or_default();
    let mut item = TailItem {
        script_name,
        event,
        event_timestamp: millis(start),
        wall_time_ms: u64::try_from(wall.as_millis()).unwrap_or(u64::MAX),
        outcome,
        logs: Vec::new(),
        exceptions,
        trace_id: hex(&data.span_context.trace_id().to_bytes()),
        span_id: hex(&data.span_context.span_id().to_bytes()),
        truncated: true,
    };
    // Sized with `truncated` set, so setting it later never overflows.
    let base = serde_json::to_vec(&item).ok()?.len();
    if base > max_bytes {
        item.exceptions.clear();
        if serde_json::to_vec(&item).ok()?.len() > max_bytes {
            return None;
        }
        truncated = true;
    }
    let mut room = max_bytes.saturating_sub(serde_json::to_vec(&item).ok()?.len());
    for log in logs {
        let size = serde_json::to_vec(&log).map_or(usize::MAX, |b| b.len().saturating_add(1));
        if size > room {
            truncated = true;
            break;
        }
        room -= size;
        item.logs.push(log);
    }
    item.truncated = truncated;
    serde_json::to_vec(&item).ok()
}

/// One tail log line at `redaction`.
fn tail_log(log: &TapLog, redaction: Redaction) -> TailLog {
    let mut fields: Map<String, Value> = log
        .fields
        .iter()
        .map(|(key, value)| (key.clone(), Value::String(redact(redaction, key, value))))
        .collect();
    if let Some(plugin) = &log.plugin {
        fields.insert(PLUGIN_ATTRIBUTE.to_string(), Value::String(plugin.clone()));
    }
    TailLog {
        timestamp: millis(log.time_unix_nano),
        level: log.level.as_str().to_string(),
        message: redact(redaction, "message", &log.message),
        fields,
    }
}

/// Lower-case hex of `bytes`.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

#[cfg(test)]
#[path = "tail_tests.rs"]
mod tests;
