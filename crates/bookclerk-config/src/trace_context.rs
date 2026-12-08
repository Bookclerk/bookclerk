//! W3C trace context for every span: trace and span ids on log lines, and
//! the `traceparent` header that carries a trace between processes.
//!
//! Spans are tracked by OpenTelemetry's SDK through `tracing-opentelemetry`
//! with no exporter linked, so each span gets a W3C trace id (16 bytes) and
//! span id (8 bytes) and nothing leaves the process. [`TraceIdLayer`] keeps
//! those ids on the span the first time it is entered, and the sinks read
//! them from there: [`WithTraceIds`] puts them on stderr lines, and the
//! diagnostics ring and the OS facility add them as fields.
//!
//! A trace starts at a unit of work's root span (a web request, a CLI
//! command). [`set_remote_parent`] continues a trace another process
//! started, from a parsed [`TraceParent`]; [`traceparent_of`] gives the
//! header to send on an outgoing request.
//!
//! [`TraceParent::parse`] reads bytes a client sent, so it is sans-IO and
//! fuzzed (`fuzz/fuzz_targets/traceparent.rs`).

use std::fmt;

use opentelemetry::trace::{
    SpanContext, SpanId, TraceContextExt as _, TraceFlags, TraceId, TraceState, TracerProvider as _,
};
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing::span;
use tracing::subscriber::Interest;
use tracing::Subscriber;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;
use tracing_subscriber::filter::DynFilterFn;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::{LookupSpan, SpanRef};

/// Length of a version `00` `traceparent` value: `00-` + 32 hex + `-` + 16
/// hex + `-` + 2 hex.
const TRACEPARENT_LEN: usize = 55;

/// A parsed W3C `traceparent` header (Trace Context, level 1).
///
/// Only well-formed values are kept: lowercase hex, a known or future
/// version (never `ff`), and trace and parent ids that are not all zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceParent {
    /// The trace's id, never all zeros.
    trace_id: [u8; 16],
    /// The calling span's id, never all zeros.
    parent_id: [u8; 8],
    /// Whether the caller sampled the trace (flag bit 0).
    sampled: bool,
}

impl TraceParent {
    /// Parses a `traceparent` header value.
    ///
    /// Follows the W3C rules for a receiver: a version `00` value is exactly
    /// 55 bytes; a later version may carry more after a `-`, and only its
    /// first four fields are read; version `ff`, uppercase hex and all-zero
    /// ids are refused.
    ///
    /// # Arguments
    ///
    /// * `value` - The header's bytes, as received.
    ///
    /// # Returns
    ///
    /// The trace parent, or `None` when the value is not a valid one.
    #[must_use]
    pub fn parse(value: &[u8]) -> Option<Self> {
        if value.len() < TRACEPARENT_LEN {
            return None;
        }
        let version = hex_byte(value.get(0..2)?)?;
        if version == 0xff {
            return None;
        }
        if version == 0 && value.len() != TRACEPARENT_LEN {
            return None;
        }
        if value.len() > TRACEPARENT_LEN && value.get(TRACEPARENT_LEN) != Some(&b'-') {
            return None;
        }
        if value.get(2) != Some(&b'-')
            || value.get(35) != Some(&b'-')
            || value.get(52) != Some(&b'-')
        {
            return None;
        }
        let mut trace_id = [0_u8; 16];
        for (index, byte) in trace_id.iter_mut().enumerate() {
            let at = 3 + index * 2;
            *byte = hex_byte(value.get(at..at + 2)?)?;
        }
        let mut parent_id = [0_u8; 8];
        for (index, byte) in parent_id.iter_mut().enumerate() {
            let at = 36 + index * 2;
            *byte = hex_byte(value.get(at..at + 2)?)?;
        }
        let flags = hex_byte(value.get(53..55)?)?;
        if trace_id == [0; 16] || parent_id == [0; 8] {
            return None;
        }
        Some(Self {
            trace_id,
            parent_id,
            sampled: flags & 1 == 1,
        })
    }

    /// The trace's id as 32 lowercase hex characters.
    #[must_use]
    pub fn trace_id_hex(&self) -> String {
        hex(&self.trace_id)
    }

    /// The calling span's id as 16 lowercase hex characters.
    #[must_use]
    pub fn parent_id_hex(&self) -> String {
        hex(&self.parent_id)
    }

    /// Whether the caller sampled the trace.
    #[must_use]
    pub fn sampled(&self) -> bool {
        self.sampled
    }

    /// Reads a value stored with a job, event or delivery row.
    ///
    /// # Arguments
    ///
    /// * `value` - The stored text; empty when the row was written outside
    ///   any trace.
    ///
    /// # Returns
    ///
    /// The trace parent, or `None` for an empty or malformed value, so a
    /// bad row starts a fresh trace rather than failing the work.
    #[must_use]
    pub fn from_stored(value: &str) -> Option<Self> {
        Self::parse(value.as_bytes())
    }

    /// The text to store for an optional trace parent: the header value, or
    /// empty for `None`.
    ///
    /// # Arguments
    ///
    /// * `parent` - The trace parent to store, if any.
    ///
    /// # Returns
    ///
    /// The value [`TraceParent::from_stored`] reads back.
    #[must_use]
    pub fn to_stored(parent: Option<&Self>) -> String {
        parent.map(ToString::to_string).unwrap_or_default()
    }
}

/// Serde for an optional [`TraceParent`] carried as its header text.
///
/// A missing, empty or malformed value reads as `None` rather than failing
/// the whole record, and `None` is written as nothing (pair it with
/// `#[serde(default, skip_serializing_if = "Option::is_none")]`).
pub mod serde_opt {
    use super::TraceParent;
    use serde::{Deserialize as _, Deserializer, Serializer};

    /// Writes `value` as its header text.
    ///
    /// # Errors
    ///
    /// Whatever `serializer` returns.
    pub fn serialize<S: Serializer>(
        value: &Option<TraceParent>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(parent) => serializer.collect_str(parent),
            None => serializer.serialize_none(),
        }
    }

    /// Reads a header text, keeping only a valid one.
    ///
    /// # Errors
    ///
    /// When the value is neither a string nor null.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<TraceParent>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        Ok(text.as_deref().and_then(TraceParent::from_stored))
    }
}

impl fmt::Display for TraceParent {
    /// Writes the value as a version `00` header.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "00-{}-{}-{}",
            self.trace_id_hex(),
            self.parent_id_hex(),
            if self.sampled { "01" } else { "00" }
        )
    }
}

/// The value of two lowercase hex digits, or `None` for anything else.
fn hex_byte(pair: &[u8]) -> Option<u8> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    match pair {
        [high, low] => Some(digit(*high)? << 4 | digit(*low)?),
        _ => None,
    }
}

/// `bytes` as lowercase hex.
fn hex(bytes: &[u8]) -> String {
    use fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// The ids of a span, kept on it the first time it is entered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceIds {
    /// The trace's id as 32 lowercase hex characters.
    pub trace_id: String,
    /// The span's id as 16 lowercase hex characters.
    pub span_id: String,
}

/// The OpenTelemetry layer that gives each span its W3C ids, with no
/// exporter. Events never reach it (they are written by the sinks, which
/// read the ids instead), so a long span holds no copy of its events.
///
/// # Returns
///
/// A layer filtered to spans: Bookclerk's own at every level, other
/// crates' from INFO up, matching what the diagnostics ring keeps.
pub fn otel_layer<S>() -> impl Layer<S> + Send + Sync + 'static
where
    S: Subscriber + for<'a> LookupSpan<'a> + Send + Sync,
{
    // The tap's processor stands where a network exporter would; it copies
    // nothing until the daemon installs an observability sink.
    let provider = SdkTracerProvider::builder()
        .with_span_processor(crate::telemetry_tap::TapSpanProcessor)
        .build();
    let tracer = provider.tracer("bookclerk");
    tracing_opentelemetry::layer()
        .with_tracer(tracer)
        .with_location(false)
        .with_threads(false)
        .with_filter(spans_only())
}

/// Whether [`otel_layer`] and [`TraceIdLayer`] track a span or event:
/// spans only, Bookclerk's at every level, others' from INFO up.
fn tracks(metadata: &tracing::Metadata<'_>) -> bool {
    metadata.is_span()
        && (metadata.target().starts_with("bookclerk") || *metadata.level() <= tracing::Level::INFO)
}

/// The filter of [`otel_layer`] and [`TraceIdLayer`]: [`tracks`], decided
/// for every span rather than cached per callsite.
///
/// A per-layer filter records its decision in thread-local state that the
/// next span or event consumes. `tracing::enabled!` (the database trace's
/// level check, and dependencies' `log_enabled!` through `tracing-log`)
/// asks every filter and leaves that state behind, since no event follows.
/// A span whose callsite every filter has cached as `always` skips the
/// question and takes the stale answers instead, which mark it untracked
/// by these layers: the span keeps its fields but gets no ids. Answering
/// `sometimes` for the spans these layers track makes every such span ask
/// afresh. Events and other spans stay `never`, so they cost nothing.
fn spans_only<S>() -> SpansOnly<S> {
    DynFilterFn::new(tracks_in_context as fn(&tracing::Metadata<'_>, &Context<'_, S>) -> bool)
        .with_callsite_filter(
            callsite_interest as fn(&'static tracing::Metadata<'static>) -> Interest,
        )
}

/// The type of [`spans_only`].
type SpansOnly<S> = DynFilterFn<
    S,
    fn(&tracing::Metadata<'_>, &Context<'_, S>) -> bool,
    fn(&'static tracing::Metadata<'static>) -> Interest,
>;

/// [`tracks`] in the shape a [`DynFilterFn`] calls.
fn tracks_in_context<S>(metadata: &tracing::Metadata<'_>, _: &Context<'_, S>) -> bool {
    tracks(metadata)
}

/// A callsite's interest for [`spans_only`]: `sometimes` for what
/// [`tracks`] keeps, so each span is decided afresh, and `never` otherwise.
fn callsite_interest(metadata: &'static tracing::Metadata<'static>) -> Interest {
    if tracks(metadata) {
        Interest::sometimes()
    } else {
        Interest::never()
    }
}

/// [`TraceIdLayer`] behind the same spans-only filter as [`otel_layer`].
///
/// The filter matters as much as the layer: an unfiltered layer would be
/// interested in every event, so a dependency's DEBUG and TRACE events that
/// every sink drops would still be built and dispatched before being
/// discarded.
///
/// # Returns
///
/// The filtered layer. Add it after [`otel_layer`].
pub fn trace_id_layer<S>() -> impl Layer<S> + Send + Sync + 'static
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    TraceIdLayer.with_filter(spans_only())
}

/// Keeps each span's [`TraceIds`] on it the first time it is entered,
/// after [`otel_layer`] has started it. Must sit outside (be added after)
/// [`otel_layer`]; use it through [`trace_id_layer`], which filters it.
#[derive(Debug, Default, Clone, Copy)]
pub struct TraceIdLayer;

impl<S> Layer<S> for TraceIdLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_enter(&self, id: &span::Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else {
            return;
        };
        if span.extensions().get::<TraceIds>().is_some() {
            return;
        }
        // Holds no extensions lock: `get_otel_context` takes one.
        let ids = tracing::dispatcher::get_default(|dispatch| {
            tracing_opentelemetry::get_otel_context(id, dispatch)
        })
        .and_then(|cx| ids_of(&cx));
        if let Some(ids) = ids {
            span.extensions_mut().insert(ids);
        }
    }
}

/// The ids of an OpenTelemetry context's span, when it has valid ones.
fn ids_of(cx: &opentelemetry::Context) -> Option<TraceIds> {
    let span = cx.span();
    let context = span.span_context();
    context.is_valid().then(|| TraceIds {
        trace_id: format!("{:032x}", context.trace_id()),
        span_id: format!("{:016x}", context.span_id()),
    })
}

/// The [`TraceIds`] of the innermost span in `scope` that has them.
///
/// # Arguments
///
/// * `scope` - An event's spans, innermost first.
pub fn ids_in_scope<'a, R>(scope: impl IntoIterator<Item = SpanRef<'a, R>>) -> Option<TraceIds>
where
    R: LookupSpan<'a> + 'a,
{
    scope
        .into_iter()
        .find_map(|span| span.extensions().get::<TraceIds>().cloned())
}

/// Makes `span` continue the trace `parent` started in another process.
/// Call it before the span is first entered; afterwards it does nothing.
///
/// # Arguments
///
/// * `span` - A root span that has not been entered yet.
/// * `parent` - The caller's trace parent.
///
/// The caller's sampled flag is not followed: Bookclerk records every unit
/// of work, so built-in metrics and invocation logs count it, and the
/// observability settings' head sampling decides which traces leave the
/// host. A caller that sent `00` would otherwise hide its requests from
/// both.
pub fn set_remote_parent(span: &tracing::Span, parent: &TraceParent) {
    let context = SpanContext::new(
        TraceId::from_bytes(parent.trace_id),
        SpanId::from_bytes(parent.parent_id),
        TraceFlags::SAMPLED,
        true,
        TraceState::default(),
    );
    // Refused only once the span has started, which the caller avoids.
    let _ = span.set_parent(opentelemetry::Context::new().with_remote_span_context(context));
}

/// The `traceparent` to send on a request made inside `span`.
///
/// # Arguments
///
/// * `span` - The span the request is made in.
///
/// # Returns
///
/// The header value, or `None` when the span has no trace (no subscriber,
/// or a span the trace layer filters out).
#[must_use]
pub fn traceparent_of(span: &tracing::Span) -> Option<TraceParent> {
    let cx = span.context();
    let span = cx.span();
    let context = span.span_context();
    context.is_valid().then(|| TraceParent {
        trace_id: context.trace_id().to_bytes(),
        parent_id: context.span_id().to_bytes(),
        sampled: context.is_sampled(),
    })
}

/// The `traceparent` of the span the caller is in, to store with work it
/// queues (a job, an event) so the work continues the caller's trace.
///
/// # Returns
///
/// The trace parent, or `None` outside any traced span.
#[must_use]
pub fn current_traceparent() -> Option<TraceParent> {
    traceparent_of(&tracing::Span::current())
}

/// How [`WithTraceIds`] adds the ids to a formatted line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineShape {
    /// A JSON object: `"trace_id"` and `"span_id"` become its first keys,
    /// as OpenTelemetry's log data model names them.
    Json,
    /// A text line: ` trace_id=… span_id=…` is added at its end.
    Text,
}

/// An event formatter that adds the event's [`TraceIds`] to what `F`
/// writes. An event outside any traced span is written as `F` writes it.
#[derive(Debug, Clone)]
pub struct WithTraceIds<F> {
    /// The formatter that writes the line.
    inner: F,
    /// Where the ids go.
    shape: LineShape,
}

impl<F> WithTraceIds<F> {
    /// Wraps `inner`.
    ///
    /// # Arguments
    ///
    /// * `inner` - The formatter that writes the line. It must set its own
    ///   ANSI choice, since it writes into a plain buffer first.
    /// * `shape` - Whether `inner` writes JSON or text.
    pub fn new(inner: F, shape: LineShape) -> Self {
        Self { inner, shape }
    }
}

impl<S, N, F> FormatEvent<S, N> for WithTraceIds<F>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
    F: FormatEvent<S, N>,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &tracing::Event<'_>,
    ) -> fmt::Result {
        let Some(ids) = ctx.event_scope().and_then(ids_in_scope) else {
            return self.inner.format_event(ctx, writer, event);
        };
        let mut line = String::new();
        self.inner
            .format_event(ctx, Writer::new(&mut line), event)?;
        writer.write_str(&with_ids(&line, &ids, self.shape))
    }
}

/// `line` with `ids` added as `shape` says.
///
/// # Arguments
///
/// * `line` - One formatted event, usually ending in a newline.
/// * `ids` - The event's trace and span ids.
/// * `shape` - Whether `line` is a JSON object or text.
fn with_ids(line: &str, ids: &TraceIds, shape: LineShape) -> String {
    match shape {
        LineShape::Json => match line.strip_prefix('{') {
            Some(rest) => {
                let comma = if rest.trim_start().starts_with('}') {
                    ""
                } else {
                    ","
                };
                format!(
                    "{{\"trace_id\":\"{}\",\"span_id\":\"{}\"{comma}{rest}",
                    ids.trace_id, ids.span_id
                )
            }
            None => line.to_owned(),
        },
        LineShape::Text => {
            let (body, end) = line
                .strip_suffix('\n')
                .map_or((line, ""), |body| (body, "\n"));
            format!(
                "{body} trace_id={} span_id={}{end}",
                ids.trace_id, ids.span_id
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt as _;

    /// A known-good value from the W3C specification's examples.
    const EXAMPLE: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

    #[test]
    fn a_valid_traceparent_round_trips() {
        let parsed = TraceParent::parse(EXAMPLE.as_bytes()).expect("valid");
        assert_eq!(parsed.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(parsed.parent_id_hex(), "00f067aa0ba902b7");
        assert!(parsed.sampled());
        assert_eq!(parsed.to_string(), EXAMPLE);
        let unsampled = TraceParent::parse(
            &EXAMPLE.as_bytes()[..53]
                .iter()
                .chain(b"00")
                .copied()
                .collect::<Vec<_>>(),
        )
        .expect("valid");
        assert!(!unsampled.sampled());
        // A later version may carry more after a dash.
        let future = format!("cc{}-extra", &EXAMPLE[2..]);
        assert!(TraceParent::parse(future.as_bytes()).is_some());
    }

    #[test]
    fn an_invalid_traceparent_is_refused() {
        for bad in [
            "",
            "00",
            &EXAMPLE[..54],
            &format!("{EXAMPLE}-"),
            &format!("ff{}", &EXAMPLE[2..]),
            &EXAMPLE.to_uppercase(),
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "00_4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e473g-00f067aa0ba902b7-01",
            &format!("cc{}x", &EXAMPLE[2..]),
        ] {
            assert_eq!(TraceParent::parse(bad.as_bytes()), None, "{bad:?}");
        }
    }

    #[test]
    fn ids_go_where_the_shape_says() {
        let ids = TraceIds {
            trace_id: "a".repeat(32),
            span_id: "b".repeat(16),
        };
        assert_eq!(
            with_ids("{\"level\":\"INFO\"}\n", &ids, LineShape::Json),
            format!(
                "{{\"trace_id\":\"{}\",\"span_id\":\"{}\",\"level\":\"INFO\"}}\n",
                ids.trace_id, ids.span_id
            )
        );
        assert_eq!(
            with_ids("{}", &ids, LineShape::Json),
            format!(
                "{{\"trace_id\":\"{}\",\"span_id\":\"{}\"}}",
                ids.trace_id, ids.span_id
            )
        );
        assert_eq!(with_ids("not json", &ids, LineShape::Json), "not json");
        assert_eq!(
            with_ids("INFO hello\n", &ids, LineShape::Text),
            format!(
                "INFO hello trace_id={} span_id={}\n",
                ids.trace_id, ids.span_id
            )
        );
        assert_eq!(
            with_ids("INFO hello", &ids, LineShape::Text),
            format!(
                "INFO hello trace_id={} span_id={}",
                ids.trace_id, ids.span_id
            )
        );
    }

    /// The id layers ask for no events, so adding them leaves a
    /// dependency's DEBUG events disabled when no sink wants them.
    #[test]
    fn the_id_layers_enable_no_events() {
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer());
        tracing::subscriber::with_default(subscriber, || {
            // A target no other test logs to: a callsite's interest is
            // cached across every subscriber in the process.
            assert!(!tracing::event_enabled!(
                target: "trace_id_layer_probe",
                tracing::Level::DEBUG
            ));
            assert!(tracing::span_enabled!(target: "bookclerk", tracing::Level::TRACE));
        });
    }

    /// A child span shares its root's trace id, a remote parent sets the
    /// trace id, and the outgoing header names the current span.
    #[test]
    fn spans_carry_and_pass_on_their_trace() {
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer());
        tracing::subscriber::with_default(subscriber, || {
            let parent = TraceParent::parse(EXAMPLE.as_bytes()).expect("valid");
            let root = tracing::info_span!(target: "bookclerk::test", "root");
            set_remote_parent(&root, &parent);
            let _root = root.enter();
            let child = tracing::debug_span!(target: "bookclerk::test", "child");
            let _child = child.enter();
            let outgoing = traceparent_of(&child).expect("traced");
            assert_eq!(outgoing.trace_id_hex(), parent.trace_id_hex());
            assert_ne!(outgoing.parent_id_hex(), parent.parent_id_hex());
        });
    }

    /// A caller's unsampled flag does not stop the span being recorded, so
    /// the tap still sees it.
    #[test]
    fn an_unsampled_remote_parent_is_still_recorded() {
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer());
        tracing::subscriber::with_default(subscriber, || {
            let unsampled = EXAMPLE.replace("-01", "-00");
            let parent = TraceParent::parse(unsampled.as_bytes()).expect("valid");
            assert!(!parent.sampled());
            let root = tracing::info_span!(target: "bookclerk::test", "root");
            set_remote_parent(&root, &parent);
            let _root = root.enter();
            let outgoing = traceparent_of(&root).expect("traced");
            assert!(outgoing.sampled());
            assert_eq!(outgoing.trace_id_hex(), parent.trace_id_hex());
        });
    }

    /// A stored value reads back as the trace parent that wrote it; an
    /// empty or malformed one reads as none.
    #[test]
    fn stored_values_round_trip_and_bad_ones_read_as_none() {
        let parent = TraceParent::parse(EXAMPLE.as_bytes()).expect("valid");
        let stored = TraceParent::to_stored(Some(&parent));
        assert_eq!(stored, EXAMPLE);
        assert_eq!(TraceParent::from_stored(&stored), Some(parent));
        assert_eq!(TraceParent::to_stored(None), "");
        assert_eq!(TraceParent::from_stored(""), None);
        assert_eq!(TraceParent::from_stored("00-zz"), None);
    }

    /// The serde helper writes the header text, skips `None`, and reads a
    /// malformed or null value as `None` instead of failing the record.
    #[test]
    fn serde_opt_keeps_only_valid_values() {
        #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
        struct Row {
            #[serde(default, with = "serde_opt", skip_serializing_if = "Option::is_none")]
            trace_parent: Option<TraceParent>,
        }
        let parent = TraceParent::parse(EXAMPLE.as_bytes()).expect("valid");
        let text = serde_json::to_string(&Row {
            trace_parent: Some(parent),
        })
        .expect("serialize");
        assert_eq!(text, format!(r#"{{"trace_parent":"{EXAMPLE}"}}"#));
        let back: Row = serde_json::from_str(&text).expect("parse");
        assert_eq!(back.trace_parent, Some(parent));
        assert_eq!(
            serde_json::to_string(&Row { trace_parent: None }).expect("serialize"),
            "{}"
        );
        for input in [
            "{}",
            r#"{"trace_parent":null}"#,
            r#"{"trace_parent":"nope"}"#,
        ] {
            let row: Row = serde_json::from_str(input).expect("lenient");
            assert_eq!(row.trace_parent, None, "{input}");
        }
        assert!(serde_json::from_str::<Row>(r#"{"trace_parent":7}"#).is_err());
    }

    /// Work queued inside a span stores that span's trace, and a span that
    /// continues it shares the trace id.
    #[test]
    fn queued_work_continues_the_callers_trace() {
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer());
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(current_traceparent(), None);
            let request = tracing::info_span!(target: "bookclerk::test", "request");
            let stored =
                request.in_scope(|| TraceParent::to_stored(current_traceparent().as_ref()));
            let queued = TraceParent::from_stored(&stored).expect("traced");
            assert_eq!(
                queued.trace_id_hex(),
                traceparent_of(&request).expect("traced").trace_id_hex()
            );
            let job = tracing::info_span!(target: "bookclerk::test", parent: None, "job");
            set_remote_parent(&job, &queued);
            assert_eq!(
                traceparent_of(&job).expect("traced").trace_id_hex(),
                queued.trace_id_hex()
            );
        });
    }

    /// A `tracing::enabled!` check leaves every per-layer filter's answer
    /// behind with no event to consume it; the next span still gets ids,
    /// even when another filter (here one that keeps everything, as the
    /// diagnostics ring does) has cached its callsite as `always`.
    #[test]
    fn a_span_after_a_level_check_still_gets_ids() {
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::filter::filter_fn;

        /// Whether the probe event found ids in its scope.
        #[derive(Default)]
        struct Seen(Mutex<Option<bool>>);
        /// Records whether the probe event had ids.
        struct Probe(Arc<Seen>);
        impl<S> Layer<S> for Probe
        where
            S: Subscriber + for<'a> LookupSpan<'a>,
        {
            fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
                if event.metadata().target() == "bookclerk::level_check_probe" {
                    let traced = ctx.event_scope(event).and_then(ids_in_scope).is_some();
                    *self.0 .0.lock().unwrap() = Some(traced);
                }
            }
        }

        let seen = Arc::new(Seen::default());
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer())
            .with(Probe(Arc::clone(&seen)).with_filter(filter_fn(|_| true)));
        tracing::subscriber::with_default(subscriber, || {
            // Asked of every filter; only the probe layer's says yes, and
            // no event follows to consume the answers.
            assert!(tracing::enabled!(
                target: "sql_trace_level_check_probe",
                tracing::Level::DEBUG
            ));
            let span = tracing::info_span!(target: "bookclerk::level_check_probe", "request");
            let _entered = span.enter();
            tracing::info!(target: "bookclerk::level_check_probe", "inside");
        });
        assert_eq!(*seen.0.lock().unwrap(), Some(true));
    }
}
