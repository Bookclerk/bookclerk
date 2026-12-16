//! Tests for the observability tap.

use super::*;
use crate::trace_context::{otel_layer, trace_id_layer};
use std::sync::Mutex;
use tracing_subscriber::layer::SubscriberExt as _;

/// A copied span's name and its string attributes.
type KeptSpan = (String, Vec<(String, String)>);

/// A sink that keeps what it is given.
#[derive(Default)]
struct Keep {
    /// Copied logs.
    logs: Mutex<Vec<TapLog>>,
    /// Copied span names and their attributes.
    spans: Mutex<Vec<KeptSpan>>,
}

impl TelemetrySink for Keep {
    fn wants_log(&self, level: &Level, _target: &str) -> bool {
        *level <= Level::INFO
    }

    fn log(&self, record: TapLog) {
        self.logs.lock().expect("logs").push(record);
    }

    fn wants_spans(&self) -> bool {
        true
    }

    fn span(&self, span: SpanData) {
        let attributes = span
            .attributes
            .iter()
            .map(|kv| (kv.key.to_string(), kv.value.to_string()))
            .collect();
        self.spans
            .lock()
            .expect("spans")
            .push((span.name.to_string(), attributes));
    }
}

/// The tap's sink is process-wide, so tests that install one take turns.
static TURNS: Mutex<()> = Mutex::new(());

#[test]
fn nothing_is_copied_without_a_sink_and_events_are_redacted_with_one() {
    let _turn = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    let subscriber = tracing_subscriber::registry()
        .with(otel_layer())
        .with(trace_id_layer())
        .with(TapLayer);
    tracing::subscriber::with_default(subscriber, || {
        install_sink(None);
        tracing::info!("before any sink");
        let keep = Arc::new(Keep::default());
        install_sink(Some(keep.clone()));
        let span = crate::root_span!("job", kind = "library.scan");
        span.in_scope(|| {
            tracing::info!(token = "abc123", count = 3, "scanned");
            tracing::debug!("too quiet");
        });
        drop(span);
        tracing::info!(plugin = "pk-1", "a plugin line");
        install_sink(None);
        let logs = keep.logs.lock().expect("logs");
        assert_eq!(logs.len(), 2, "{logs:?}");
        assert_eq!(logs[0].message, "scanned");
        assert!(logs[0].trace_id.is_some() && logs[0].span_id.is_some());
        assert!(logs[0]
            .fields
            .iter()
            .any(|(k, v)| k == "token" && v != "abc123"));
        assert!(logs[0].fields.iter().any(|(k, v)| k == "count" && v == "3"));
        assert_eq!(logs[1].plugin.as_deref(), Some("pk-1"));
        assert!(logs[1].trace_id.is_none());
        let spans = keep.spans.lock().expect("spans");
        assert!(spans.iter().any(|(name, _)| name == "job"), "{spans:?}");
    });
}

#[test]
fn sending_is_never_copied() {
    let _turn = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    let subscriber = tracing_subscriber::registry()
        .with(otel_layer())
        .with(trace_id_layer())
        .with(TapLayer);
    tracing::subscriber::with_default(subscriber, || {
        let keep = Arc::new(Keep::default());
        install_sink(Some(keep.clone()));
        send_span().in_scope(|| {
            tracing::info!("sending a batch");
            tracing::info_span!("plugin.call", method = "logs").in_scope(|| {
                tracing::warn!("the destination said no");
            });
        });
        install_sink(None);
        assert!(keep.logs.lock().expect("logs").is_empty());
        assert!(keep.spans.lock().expect("spans").is_empty());
    });
}

#[test]
fn span_attributes_are_redacted_under_their_key() {
    let mut attributes = vec![
        KeyValue::new("api_key", "hunter2"),
        KeyValue::new("method", "logs"),
        KeyValue::new("count", 3),
    ];
    redact_attributes(&mut attributes);
    assert_ne!(attributes[0].value.as_str(), "hunter2");
    assert_eq!(attributes[1].value.as_str(), "logs");
    assert_eq!(attributes[2].value, Value::I64(3));
}

#[test]
fn span_error_descriptions_are_scrubbed() {
    let mut status = Status::error("upstream said: Authorization Bearer abc.def-123");
    redact_status(&mut status);
    let Status::Error { description } = &status else {
        panic!("still an error");
    };
    assert!(!description.contains("abc.def-123"), "{description}");
    let mut ok = Status::Ok;
    redact_status(&mut ok);
    assert_eq!(ok, Status::Ok);
}

#[test]
fn hex_ids_parse_only_at_their_length() {
    assert_eq!(hex_bytes::<2>("0aff"), Some([0x0a, 0xff]));
    assert_eq!(hex_bytes::<2>("0af"), None);
    assert_eq!(hex_bytes::<2>("zzzz"), None);
    assert_ne!(random_bytes::<8>(), [0u8; 8]);
}

/// A sink that takes only data points, and counts the points it is handed.
#[derive(Default)]
struct KeepPoints {
    /// Points handed over, by dataset name.
    points: Mutex<Vec<(String, usize)>>,
}

impl TelemetrySink for KeepPoints {
    fn wants_log(&self, _level: &Level, _target: &str) -> bool {
        false
    }

    fn log(&self, _record: TapLog) {}

    fn wants_spans(&self) -> bool {
        false
    }

    fn span(&self, _span: SpanData) {}

    fn wants_data_points(&self) -> bool {
        true
    }

    fn data_points(&self, dataset: &Arc<TapDataset>, points: Vec<TapDataPoint>) {
        self.points
            .lock()
            .expect("points")
            .push((dataset.dataset.clone(), points.len()));
    }
}

#[test]
fn data_points_reach_only_a_sink_that_wants_them() {
    let _turn = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    let dataset = Arc::new(TapDataset {
        plugin_id: "demo".into(),
        plugin_key: "demo".into(),
        dataset: "downloads".into(),
        blobs: Vec::new(),
        doubles: Vec::new(),
    });
    let point = TapDataPoint {
        time_unix_nano: 1,
        blobs: Vec::new(),
        doubles: vec![1.0],
        index: None,
        sample_interval: 1,
    };
    install_sink(None);
    assert!(!wants_data_points());
    send_data_points(&dataset, vec![point.clone()]);

    // The default methods: a sink that never asked takes nothing.
    let keep = Arc::new(Keep::default());
    install_sink(Some(keep.clone()));
    assert!(!wants_data_points());
    send_data_points(&dataset, vec![point.clone()]);
    keep.data_points(&dataset, vec![point.clone()]);

    let points = Arc::new(KeepPoints::default());
    install_sink(Some(points.clone()));
    assert!(wants_data_points());
    send_data_points(&dataset, Vec::new());
    send_data_points(&dataset, vec![point.clone(), point]);
    install_sink(None);
    assert_eq!(
        *points.points.lock().expect("points"),
        vec![("downloads".to_string(), 2)]
    );
}
