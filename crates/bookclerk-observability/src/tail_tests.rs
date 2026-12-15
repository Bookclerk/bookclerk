//! Tests for grouping logs into tail items.

use super::*;
use opentelemetry::trace::SpanContext;
use opentelemetry::trace::{TraceFlags, TraceId, TraceState};
use opentelemetry::KeyValue;

/// Trace of every test span.
const TRACE: [u8; 16] = [7; 16];

/// A finished span `name` with id `id`, under `parent` (`0` for a root).
fn span(name: &'static str, id: u8, parent: u8, attributes: Vec<KeyValue>) -> SpanData {
    let mut data = crate::metrics::tests::finished(name, attributes);
    data.span_context = SpanContext::new(
        TraceId::from_bytes(TRACE),
        SpanId::from_bytes([id; 8]),
        TraceFlags::SAMPLED,
        false,
        TraceState::default(),
    );
    data.parent_span_id = if parent == 0 {
        SpanId::INVALID
    } else {
        SpanId::from_bytes([parent; 8])
    };
    data
}

/// A log `message` at `level` recorded in span `id`.
fn log_in(id: u8, level: Level, message: &str) -> TapLog {
    TapLog {
        time_unix_nano: 5_000_000,
        level,
        target: "bookclerk::test".into(),
        message: message.into(),
        fields: vec![("title".into(), "Dune".into())],
        trace_id: Some(TRACE),
        span_id: Some([id; 8]),
        plugin: None,
    }
}

/// The messages of `finished`.
fn messages(finished: &Finished) -> Vec<&str> {
    finished.logs.iter().map(|l| l.message.as_str()).collect()
}

#[test]
fn a_unit_of_work_takes_its_own_and_its_descendants_logs() {
    let collector = TailCollector::default();
    // request (1) > db.batch (2) > db.query (3); request > plugin.call (4).
    collector.log(&log_in(1, Level::INFO, "start"));
    collector.log(&log_in(3, Level::DEBUG, "query"));
    assert!(collector.span(&span("db.query", 3, 2, vec![])).is_none());
    assert!(collector.span(&span("db.batch", 2, 1, vec![])).is_none());
    collector.log(&log_in(4, Level::WARN, "plugin said"));
    let call = collector
        .span(&span("plugin.call", 4, 1, vec![]))
        .expect("a unit of work");
    assert_eq!(messages(&call), ["plugin said"]);
    collector.log(&log_in(1, Level::INFO, "end"));
    let request = collector
        .span(&span("http.request", 1, 0, vec![]))
        .expect("a unit of work");
    assert_eq!(messages(&request), ["start", "query", "end"]);
    assert!(!request.truncated);
    // The root ended: nothing of the trace is held.
    assert_eq!(collector.held_bytes(), 0);
}

#[test]
fn logs_outside_a_trace_or_of_other_traces_are_not_taken() {
    let collector = TailCollector::default();
    let mut loose = log_in(1, Level::INFO, "loose");
    loose.trace_id = None;
    collector.log(&loose);
    assert_eq!(collector.held_bytes(), 0);
    let mut other = log_in(1, Level::INFO, "other trace");
    other.trace_id = Some([9; 16]);
    collector.log(&other);
    let job = collector.span(&span("job", 1, 0, vec![])).expect("unit");
    assert!(job.logs.is_empty());
    assert!(collector.held_bytes() > 0);
    collector.clear();
    assert_eq!(collector.held_bytes(), 0);
}

#[test]
fn a_nested_unit_of_work_keeps_the_trace_for_its_parent() {
    let collector = TailCollector::default();
    collector.log(&log_in(5, Level::INFO, "sibling"));
    let inner = collector
        .span(&span("event.deliver", 6, 5, vec![]))
        .expect("unit");
    assert!(inner.logs.is_empty());
    let outer = collector.span(&span("job", 5, 0, vec![])).expect("unit");
    assert_eq!(messages(&outer), ["sibling"]);
}

#[test]
fn a_trace_past_its_log_cap_marks_its_items_truncated() {
    let collector = TailCollector::default();
    for _ in 0..=MAX_TRACE_LOGS {
        collector.log(&log_in(1, Level::TRACE, "x"));
    }
    let job = collector.span(&span("job", 1, 0, vec![])).expect("unit");
    assert_eq!(job.logs.len(), MAX_TRACE_LOGS);
    assert!(job.truncated);
}

#[test]
fn the_buffer_drops_the_least_recently_touched_trace() {
    let collector = TailCollector::default();
    let big = "y".repeat(1024 * 1024);
    for trace in 1..=9u8 {
        let mut log = log_in(1, Level::INFO, &big);
        log.trace_id = Some([trace; 16]);
        collector.log(&log);
    }
    assert!(collector.held_bytes() <= TAIL_BUFFER_BYTES);
    let state = collector.state.lock().unwrap();
    assert!(
        !state.traces.contains_key(&[1; 16]),
        "the oldest went first"
    );
    assert!(state.traces.contains_key(&[9; 16]));
}

#[test]
fn items_carry_the_event_outcome_logs_and_exceptions() {
    let collector = TailCollector::default();
    let mut failed = log_in(1, Level::ERROR, "lookup failed");
    failed
        .fields
        .push((ERROR_TYPE_FIELD.into(), "DbError".into()));
    collector.log(&log_in(1, Level::INFO, "copying Dune"));
    collector.log(&failed);
    let mut data = span(
        "http.request",
        1,
        0,
        vec![
            KeyValue::new("method", "GET"),
            KeyValue::new("route", "/api/works/{id}"),
            KeyValue::new("status", 500_i64),
        ],
    );
    data.status = Status::error("database is locked");
    let finished = collector.span(&data).expect("unit");
    let json = tail_item(&data, &finished, Redaction::Secrets, 64 * 1024).expect("fits");
    let item: TailItem = serde_json::from_slice(&json).unwrap();
    assert_eq!(item.script_name, TAIL_HOST_SCRIPT_NAME);
    assert_eq!(item.event.kind, TailEventKind::Request);
    assert_eq!(item.event.method.as_deref(), Some("GET"));
    assert_eq!(item.event.route.as_deref(), Some("/api/works/{id}"));
    assert_eq!(item.event.status, Some(500));
    assert_eq!(item.outcome, TailOutcome::Exception);
    assert_eq!(item.wall_time_ms, 250);
    assert_eq!(item.logs.len(), 2);
    assert_eq!(item.logs[0].timestamp, 5);
    assert_eq!(item.logs[0].fields["title"], "Dune");
    assert_eq!(item.exceptions.len(), 2);
    assert_eq!(item.exceptions[0].name, "DbError");
    assert_eq!(item.exceptions[1].message, "database is locked");
    assert_eq!(item.trace_id, "07".repeat(16));
    assert_eq!(item.span_id, "01".repeat(8));
    assert!(!item.truncated);

    // Stricter redaction hides titles, as diagnostics reports do.
    let json = tail_item(&data, &finished, Redaction::Reports, 64 * 1024).expect("fits");
    let item: TailItem = serde_json::from_slice(&json).unwrap();
    assert_ne!(item.logs[0].fields["title"], "Dune");
}

#[test]
fn plugin_calls_name_the_plugin_and_method() {
    let data = span(
        "plugin.call",
        2,
        0,
        vec![
            KeyValue::new("plugin", "loki"),
            KeyValue::new("method", "logs"),
        ],
    );
    let json = tail_item(&data, &Finished::default(), Redaction::Secrets, 4096).expect("fits");
    let item: TailItem = serde_json::from_slice(&json).unwrap();
    assert_eq!(item.script_name, "loki");
    assert_eq!(item.event.kind, TailEventKind::PluginCall);
    assert_eq!(item.event.rpc_method.as_deref(), Some("logs"));
    for (name, kind) in [
        ("job", TailEventKind::Job),
        ("event.deliver", TailEventKind::Event),
        ("service.pass", TailEventKind::Scheduled),
    ] {
        let json = tail_item(
            &span(name, 2, 0, vec![]),
            &Finished::default(),
            Redaction::Secrets,
            4096,
        )
        .expect("fits");
        let item: TailItem = serde_json::from_slice(&json).unwrap();
        assert_eq!(item.event.kind, kind);
        assert_eq!(item.script_name, TAIL_HOST_SCRIPT_NAME);
    }
    let pass: TailItem = serde_json::from_slice(
        &tail_item(
            &span("service.pass", 2, 0, vec![]),
            &Finished::default(),
            Redaction::Secrets,
            4096,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(pass.event.service.as_deref(), Some("service.pass"));
    // Attributes as `event.deliver` records them in the event worker.
    let delivery: TailItem = serde_json::from_slice(
        &tail_item(
            &span(
                "event.deliver",
                2,
                0,
                vec![
                    KeyValue::new("plugin_id", "abs"),
                    KeyValue::new("event_type", "book.added"),
                ],
            ),
            &Finished::default(),
            Redaction::Secrets,
            4096,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(delivery.event.plugin.as_deref(), Some("abs"));
    assert_eq!(delivery.event.event_type.as_deref(), Some("book.added"));
    assert!(tail_item(
        &span("db.batch", 2, 0, vec![]),
        &Finished::default(),
        Redaction::Secrets,
        4096
    )
    .is_none());
}

#[test]
fn large_items_lose_their_later_logs_then_their_exceptions() {
    let data = span("job", 1, 0, vec![]);
    let finished = Finished {
        logs: (0..50)
            .map(|n| log_in(1, Level::ERROR, &format!("line {n} {}", "z".repeat(100))))
            .collect(),
        truncated: false,
    };
    let json = tail_item(&data, &finished, Redaction::Secrets, 16 * 1024).expect("fits");
    assert!(json.len() <= 16 * 1024);
    let item: TailItem = serde_json::from_slice(&json).unwrap();
    assert!(item.truncated);
    assert!(!item.logs.is_empty() && item.logs.len() < 50);
    assert!(item.logs[0].message.starts_with("line 0 "), "earliest kept");

    // Exceptions alone are larger than the cap: they go, the item stays.
    let json = tail_item(&data, &finished, Redaction::Secrets, 1024).expect("fits");
    let item: TailItem = serde_json::from_slice(&json).unwrap();
    assert!(item.exceptions.is_empty() && item.truncated);
    assert!(json.len() <= 1024);

    // Not even the bare item fits.
    assert!(tail_item(&data, &finished, Redaction::Secrets, 64).is_none());

    // More logs than an item carries.
    let many = Finished {
        logs: (0..=MAX_TAIL_ITEM_LOGS)
            .map(|_| log_in(1, Level::INFO, "x"))
            .collect(),
        truncated: false,
    };
    let item: TailItem =
        serde_json::from_slice(&tail_item(&data, &many, Redaction::Secrets, 1 << 20).unwrap())
            .unwrap();
    assert_eq!(item.logs.len(), MAX_TAIL_ITEM_LOGS);
    assert!(item.truncated);
}

#[test]
fn idle_traces_are_dropped() {
    let collector = TailCollector::default();
    collector.log(&log_in(1, Level::INFO, "old"));
    {
        let mut state = collector.state.lock().unwrap();
        let trace = state.traces.get_mut(&TRACE).unwrap();
        trace.touched = Instant::now()
            .checked_sub(TAIL_TRACE_IDLE + Duration::from_secs(1))
            .unwrap();
    }
    let mut fresh = log_in(1, Level::INFO, "new");
    fresh.trace_id = Some([3; 16]);
    collector.log(&fresh);
    let state = collector.state.lock().unwrap();
    assert!(!state.traces.contains_key(&TRACE));
    assert_eq!(
        state.bytes,
        state.traces.values().map(|t| t.bytes).sum::<usize>()
    );
}

#[test]
fn parent_links_stay_inside_the_buffer() {
    let collector = TailCollector::default();
    collector.log(&log_in(1, Level::INFO, "start"));
    {
        let mut state = collector.state.lock().unwrap();
        // Another trace fills the buffer to the last link's worth.
        let full = TAIL_BUFFER_BYTES - state.bytes;
        let mut other = Trace::new(Instant::now().checked_sub(Duration::from_secs(1)).unwrap());
        other.bytes = full;
        state.traces.insert([3; 16], other);
        state.bytes += full;
    }
    assert!(collector.span(&span("db.query", 2, 1, vec![])).is_none());
    assert!(collector.held_bytes() <= TAIL_BUFFER_BYTES);
    let state = collector.state.lock().unwrap();
    assert!(
        !state.traces.contains_key(&[3; 16]),
        "the least recently touched trace made room"
    );
    assert_eq!(state.traces[&TRACE].parents.len(), 1);
    assert_eq!(
        state.bytes,
        state.traces.values().map(|t| t.bytes).sum::<usize>()
    );
}

#[test]
fn units_of_a_dropped_trace_are_truncated() {
    let collector = TailCollector::default();
    collector.log(&log_in(2, Level::INFO, "lost"));
    collector.log(&log_in(3, Level::INFO, "also lost"));
    {
        let mut state = collector.state.lock().unwrap();
        state.drop_trace(TRACE, Instant::now());
    }
    // A unit that finds nothing held reports the loss.
    let call = collector
        .span(&span("plugin.call", 2, 1, vec![]))
        .expect("a unit of work");
    assert!(call.logs.is_empty());
    assert!(call.truncated);
    // A trace held again after the drop keeps reporting it.
    collector.log(&log_in(1, Level::INFO, "after"));
    let request = collector
        .span(&span("http.request", 1, 0, vec![]))
        .expect("a unit of work");
    assert_eq!(messages(&request), ["after"]);
    assert!(request.truncated);
    // The root ended: the drop is forgotten.
    assert!(collector.state.lock().unwrap().dropped.is_empty());
    let quiet = collector
        .span(&span("http.request", 1, 0, vec![]))
        .expect("a unit of work");
    assert!(!quiet.truncated);
}

#[test]
fn a_nested_unit_emptying_an_overflowed_trace_keeps_the_loss() {
    let collector = TailCollector::default();
    collector.log(&log_in(2, Level::INFO, "nested"));
    // A line refused at the cap may have been the root's.
    collector
        .state
        .lock()
        .unwrap()
        .traces
        .get_mut(&TRACE)
        .unwrap()
        .overflowed = true;
    let call = collector
        .span(&span("plugin.call", 2, 1, vec![]))
        .expect("a unit of work");
    assert_eq!(messages(&call), ["nested"]);
    assert!(call.truncated);
    let request = collector
        .span(&span("http.request", 1, 0, vec![]))
        .expect("a unit of work");
    assert!(request.truncated, "the root still reports the loss");
    assert!(collector.state.lock().unwrap().dropped.is_empty());
}

#[test]
fn dropped_traces_are_remembered_up_to_a_cap() {
    let mut state = State::default();
    let now = Instant::now();
    for n in 0..=MAX_DROPPED_TRACES {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&u64::try_from(n).unwrap().to_be_bytes());
        state.traces.insert(id, Trace::new(now));
        state.drop_trace(id, now + Duration::from_millis(u64::try_from(n).unwrap()));
    }
    assert_eq!(state.dropped.len(), MAX_DROPPED_TRACES);
    assert!(
        !state.dropped.contains_key(&[0u8; 16]),
        "the oldest went first"
    );
    // Dropping a trace that is not held remembers nothing.
    state.drop_trace([0xff; 16], now);
    assert!(!state.dropped.contains_key(&[0xff; 16]));
}

#[test]
fn hex_is_lower_case() {
    assert_eq!(hex(&[0xab, 0x01]), "ab01");
}
