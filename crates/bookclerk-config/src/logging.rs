//! Tracing / logging initialization.
//!
//! Sinks:
//! - **stderr** (always): JSON for `bookclerkd`, text for the CLI when `-v` is
//!   set; filtered by `BOOKCLERK_LOG` / `RUST_LOG`
//! - **OS facility** (when available): journald / macOS os_log / Windows Event Log —
//!   same configured filter; Bookclerk does not manage log files or rotation
//! - **diagnostics ring buffer** (always): retains Bookclerk's own events through
//!   TRACE and the database statement trace (other crates' from INFO up, see
//!   [`ring_filter`]) so crash / burst
//!   uploads include deep context even when stderr is quieter
//!
//! Records from the `log` crate reach the same sinks through a bridge that
//! drops what [`UNBRIDGED_LOG_TARGETS`] names: the WebSocket library traces
//! every frame's payload (in hex, which no registered secret matches) and
//! the request head of a handshake, and a frame or a header can carry a
//! bearer token.
//!
//! The CLI default filter is `off` so command tables stay human-readable.
//! `bookclerkd` defaults to JSON at `bookclerk=info,warn`.
//!
//! Stderr is written through a **non-blocking** worker thread. When the consumer
//! of stderr stalls (full pipe to a parent IDE/terminal capture), logging must
//! not park Tokio worker threads — that freezes accept and makes even `/health`
//! time out.

use std::borrow::Cow;
use std::io;
use std::io::IsTerminal;
use std::sync::Mutex;

use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

use crate::diagnostics::{self, DiagnosticsHandle, DiagnosticsLayer, ProcessRole};
use crate::journal::{OsLogFacility, OsLogLayer};
use crate::redact::RedactingWriter;
use crate::settings::DiagnosticsConfig;
use crate::trace_context::{self, LineShape, WithTraceIds};

/// `log` targets whose records reach no sink, by prefix: `tungstenite`
/// (and so `tungstenite::protocol` and `tungstenite::handshake`) writes
/// frame payloads, whole messages and handshake requests at TRACE.
pub const UNBRIDGED_LOG_TARGETS: [&str; 1] = ["tungstenite"];

/// Target prefixes the diagnostics ring keeps through TRACE. Every other
/// target (dependencies such as `h2`, `hyper`, `rustls`, `reqwest`, and
/// `log`-crate records) is kept from INFO up, so their per-frame TRACE events
/// do not crowd Bookclerk's own events out of the ring.
pub const RING_TRACE_TARGETS: [&str; 1] = ["bookclerk"];

/// The tracing target of the database statement trace: one DEBUG event
/// per request a host or plugin sends to the database plugin, carrying
/// statement shapes and counts, never a value.
///
/// The diagnostics ring keeps it at DEBUG ([`ring_filter`]), so a report
/// shows the database requests that led up to it. On the stderr and OS
/// facility sinks it follows [`StatementTraceMode`].
pub const STATEMENT_TRACE_TARGET: &str = "sql_trace";

/// The directive [`StatementTraceMode::AlwaysOn`] adds to the stderr and
/// OS facility filter.
const STATEMENT_TRACE_DIRECTIVE: &str = "sql_trace=debug";

/// Whether the stderr and OS facility sinks log the database statement
/// trace ([`STATEMENT_TRACE_TARGET`]) whatever the filter says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatementTraceMode {
    /// Logged unless the filter names [`STATEMENT_TRACE_TARGET`] itself
    /// (`sql_trace=off` turns it off). The daemon's mode.
    #[default]
    AlwaysOn,
    /// Logged only when the filter asks for it, like any other target.
    /// The CLI's mode, so command output stays readable.
    FollowFilter,
}

/// Level the diagnostics ring keeps for targets outside [`RING_TRACE_TARGETS`].
pub const RING_DEPENDENCY_LEVEL: LevelFilter = LevelFilter::INFO;

/// The diagnostics ring's per-layer filter: TRACE for
/// [`RING_TRACE_TARGETS`] (matched as prefixes, so `bookclerkd` and
/// `bookclerk_library` count), DEBUG for [`STATEMENT_TRACE_TARGET`],
/// [`RING_DEPENDENCY_LEVEL`] for the rest.
#[must_use]
pub fn ring_filter() -> Targets {
    RING_TRACE_TARGETS
        .iter()
        .fold(
            Targets::new().with_default(RING_DEPENDENCY_LEVEL),
            |targets, prefix| targets.with_target(*prefix, LevelFilter::TRACE),
        )
        .with_target(STATEMENT_TRACE_TARGET, LevelFilter::DEBUG)
}

/// True when records of `target` are dropped by the bridge.
fn is_unbridged(target: &str) -> bool {
    UNBRIDGED_LOG_TARGETS.iter().any(|prefix| {
        target
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    })
}

/// The `log` crate's logger: every record becomes a `tracing` event,
/// except those of [`UNBRIDGED_LOG_TARGETS`].
struct LogBridge(tracing_log::LogTracer);

impl log::Log for LogBridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        !is_unbridged(metadata.target()) && log::Log::enabled(&self.0, metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        if !is_unbridged(record.target()) {
            log::Log::log(&self.0, record);
        }
    }

    fn flush(&self) {}
}

/// Installs [`LogBridge`] as the process's `log` logger. A logger already
/// installed stays (a second call, or a host that set its own).
fn install_log_bridge() {
    if log::set_boxed_logger(Box::new(LogBridge(tracing_log::LogTracer::new()))).is_ok() {
        log::set_max_level(log::LevelFilter::Trace);
    }
}

/// Output format for the stderr sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFormat {
    /// Human-oriented text (CLI default).
    #[default]
    Text,
    /// Structured JSON (daemon default / log aggregators).
    Json,
}

/// Options for [`init_tracing_with`].
#[derive(Debug, Clone)]
pub struct TracingOptions {
    /// Stderr format (text vs JSON).
    pub format: LogFormat,
    /// Default `EnvFilter` directive when `BOOKCLERK_LOG` / `RUST_LOG` are unset.
    /// Affects stderr + OS facility only — the diagnostics ring has its own
    /// filter ([`ring_filter`]).
    pub default_level: String,
    /// Identifier for journald / Event Log source / os_log category.
    pub syslog_identifier: String,
    /// Opt-in crash / error-burst upload settings.
    pub diagnostics: DiagnosticsConfig,
    /// Package version embedded in diagnostics uploads.
    pub version: String,
    /// Attempt to attach an OS log facility (no-op when unavailable).
    pub enable_journald: bool,
    /// What kind of process this is, reported in diagnostics uploads.
    pub role: ProcessRole,
    /// Whether stderr and the OS facility log the database statement trace
    /// whatever the filter says.
    pub statement_trace: StatementTraceMode,
}

impl Default for TracingOptions {
    fn default() -> Self {
        Self {
            format: LogFormat::Text,
            default_level: String::from("bookclerk=info,warn"),
            syslog_identifier: String::from("bookclerk"),
            diagnostics: DiagnosticsConfig::default(),
            version: String::from(env!("CARGO_PKG_VERSION")),
            enable_journald: true,
            role: ProcessRole::Daemon,
            statement_trace: StatementTraceMode::AlwaysOn,
        }
    }
}

/// Result of installing the global subscriber.
///
/// Keep this value alive for the process lifetime so the stderr worker thread
/// stays running ([`WorkerGuard`]).
pub struct LoggingHandle {
    /// Diagnostics ring buffer / upload handle.
    pub diagnostics: DiagnosticsHandle,
    /// Whether an OS facility sink was attached.
    pub journald: bool,
    /// Which facility was attached (if any).
    pub os_facility: Option<OsLogFacility>,
    /// The root span of process start-up, opened once the subscriber is
    /// installed. Start-up lines logged inside it carry trace ids; the
    /// host's own start-up work runs in a child of it, in the same trace.
    pub start: tracing::Span,
    /// Keeps the non-blocking stderr worker alive.
    _stderr_guard: WorkerGuard,
}

/// Install a global tracing subscriber (stderr + optional OS facility + diagnostics).
///
/// Filter precedence for stderr/OS facility: `BOOKCLERK_LOG` → `RUST_LOG` →
/// `opts.default_level`. The diagnostics ring buffer is **not** filtered by that
/// directive — it records Bookclerk's own TRACE and above (other crates' INFO
/// and above, see [`ring_filter`]) so uploads retain deep context.
/// Widen local verbosity with e.g. `BOOKCLERK_LOG=bookclerk=debug` when investigating.
///
/// Secrets are redacted on every sink via the public `register_secret` / `redact_str` helpers.
pub fn init_tracing_with(opts: TracingOptions) -> LoggingHandle {
    let filter = EnvFilter::new(sink_directives(
        &[
            std::env::var("BOOKCLERK_LOG").ok(),
            std::env::var(EnvFilter::DEFAULT_ENV).ok(),
        ],
        &opts.default_level,
        opts.statement_trace,
    ));
    // Before the subscriber: `try_init` below would otherwise install a
    // bridge that carries every record.
    install_log_bridge();

    let diag_handle =
        DiagnosticsHandle::new(opts.diagnostics.clone(), opts.version.clone(), opts.role);
    diagnostics::install_global(diag_handle.clone());

    let os_layer = if opts.enable_journald {
        OsLogLayer::new(opts.syslog_identifier.clone()).ok()
    } else {
        None
    };
    let os_facility = os_layer.as_ref().map(OsLogLayer::facility);
    let journald_active = os_facility.is_some();

    // The ring keeps Bookclerk's own events through TRACE and other crates'
    // from INFO up; stderr/OS facility honor EnvFilter.
    let diag_layer = DiagnosticsLayer::new(diag_handle.clone()).with_filter(ring_filter());

    // Non-blocking stderr: a full pipe to a parent process must not stall Tokio.
    let (nb_stderr, stderr_guard) = tracing_appender::non_blocking(std::io::stderr());
    let stderr_writer = SharedRedactingWriter::new(nb_stderr);
    let text_ansi = std::io::stderr().is_terminal();

    // The span ids come first (the trace layer, then the layer that keeps
    // them on each span), so every sink after them can read them.
    let traced = tracing_subscriber::registry()
        .with(trace_context::otel_layer())
        .with(trace_context::trace_id_layer())
        .with(diag_layer)
        // The tap sees at most what the ring keeps, so a dependency's DEBUG
        // and TRACE events stay uninteresting to every layer.
        .with(crate::telemetry_tap::TapLayer.with_filter(ring_filter()));
    let result = match (opts.format, os_layer) {
        (LogFormat::Text, os) => {
            let fmt_layer = fmt::layer()
                .event_format(WithTraceIds::new(text_format(text_ansi), LineShape::Text))
                .with_ansi(text_ansi)
                .with_writer(stderr_writer)
                .with_filter(filter.clone());
            let os = os.map(|os| os.with_filter(filter));
            traced.with(os).with(fmt_layer).try_init()
        }
        (LogFormat::Json, os) => {
            let fmt_layer = fmt::layer()
                .fmt_fields(fmt::format::JsonFields::new())
                .event_format(WithTraceIds::new(
                    fmt::format().json().with_current_span(true),
                    LineShape::Json,
                ))
                .with_ansi(false)
                .with_writer(stderr_writer)
                .with_filter(filter.clone());
            let os = os.map(|os| os.with_filter(filter));
            traced.with(os).with(fmt_layer).try_init()
        }
    };
    let _ = result;

    let start = crate::root_span!("process.start");
    let _entered = start.enter();
    if opts.diagnostics.share_reports {
        let url = opts.diagnostics.effective_submit_url();
        if url.is_empty() {
            tracing::warn!(
                "diagnostics.share_reports=true but collector_url is empty — \
                 set diagnostics.collector_url or bake BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL \
                 at cargo build"
            );
        } else {
            tracing::info!(
                url = %url,
                "diagnostics.share_reports=true — redacted reports will POST to collector"
            );
        }
    }

    drop(_entered);
    LoggingHandle {
        diagnostics: diag_handle,
        journald: journald_active,
        os_facility,
        start,
        _stderr_guard: stderr_guard,
    }
}

/// The text sink's line format: tracing's full format without the target,
/// with colors when stderr is a terminal. The choice is made here, on the
/// format, because [`WithTraceIds`] formats into a plain buffer first.
fn text_format(ansi: bool) -> fmt::format::Format {
    // The ANSI switch on `Format` is the one that survives formatting into
    // a buffer; the writer's own switch is lost there.
    #[allow(deprecated)]
    fmt::format().with_target(false).with_ansi(ansi)
}

/// The stderr and OS facility filter directives.
///
/// The first candidate that is set and parses wins, else `default_level`.
/// In [`StatementTraceMode::AlwaysOn`] the statement trace's directive is
/// added unless the chosen directives name [`STATEMENT_TRACE_TARGET`]
/// themselves, so setting `BOOKCLERK_LOG=bookclerk=debug` keeps the trace
/// and `BOOKCLERK_LOG=bookclerk=info,sql_trace=off` drops it.
///
/// # Arguments
///
/// * `candidates` - `BOOKCLERK_LOG`, then `RUST_LOG`, each when set.
/// * `default_level` - The process's default directives.
/// * `mode` - Whether the statement trace is always logged.
///
/// # Returns
///
/// Directives [`EnvFilter::new`] accepts.
fn sink_directives(
    candidates: &[Option<String>],
    default_level: &str,
    mode: StatementTraceMode,
) -> String {
    let chosen = candidates
        .iter()
        .flatten()
        .find(|directives| EnvFilter::try_new(directives.as_str()).is_ok())
        .map_or(default_level, String::as_str);
    match mode {
        StatementTraceMode::FollowFilter => chosen.to_owned(),
        StatementTraceMode::AlwaysOn if names_target(chosen, STATEMENT_TRACE_TARGET) => {
            chosen.to_owned()
        }
        StatementTraceMode::AlwaysOn if chosen.trim().is_empty() => {
            STATEMENT_TRACE_DIRECTIVE.to_owned()
        }
        StatementTraceMode::AlwaysOn => format!("{chosen},{STATEMENT_TRACE_DIRECTIVE}"),
    }
}

/// True when one of `directives` (comma-separated `EnvFilter` directives)
/// is about `target` itself: `target`, `target=level` or `target[span]…`.
fn names_target(directives: &str, target: &str) -> bool {
    directives.split(',').any(|directive| {
        let name = directive
            .trim()
            .split(['=', '['])
            .next()
            .unwrap_or_default()
            .trim();
        name == target
    })
}

/// Convenience wrapper matching the historical CLI/daemon call site.
pub fn init_tracing(format: LogFormat, default_level: &str) -> LoggingHandle {
    init_tracing_with(TracingOptions {
        format,
        default_level: default_level.to_string(),
        ..TracingOptions::default()
    })
}

/// `MakeWriter` adapter: redact then hand bytes to the non-blocking stderr worker.
#[derive(Clone)]
struct SharedRedactingWriter {
    /// Shared redacting stderr writer; secrets registered with the process are stripped.
    inner: std::sync::Arc<Mutex<RedactingWriter<NonBlocking>>>,
}

impl SharedRedactingWriter {
    /// Wraps a non-blocking stderr worker with the process-wide secret redactor.
    fn new(nb: NonBlocking) -> Self {
        Self {
            inner: std::sync::Arc::new(Mutex::new(RedactingWriter::new(nb))),
        }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedRedactingWriter {
    type Writer = SharedRedactingWriterGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        SharedRedactingWriterGuard { inner: &self.inner }
    }
}

/// `MakeWriter` guard that locks the redactor for one tracing event.
struct SharedRedactingWriterGuard<'a> {
    /// Mutex around the redacting non-blocking writer (poison is recovered).
    inner: &'a Mutex<RedactingWriter<NonBlocking>>,
}

impl io::Write for SharedRedactingWriterGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.flush()
    }
}

/// Remove ECMA-48/ANSI escape sequences so piped guest logs stay plain text.
///
/// `bookclerk-workerd` and other guests may emit colored `tracing_subscriber`
/// lines on stderr. The host re-logs those lines into JSON; leaving CSI codes
/// in place produces `\u001b[…` noise in `daemon.json_logs`.
#[must_use]
pub fn strip_ansi_escapes(input: &str) -> Cow<'_, str> {
    if !input.as_bytes().contains(&0x1b) {
        return Cow::Borrowed(input);
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != 0x1b {
            let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            break;
        }
        match bytes[i] {
            b'[' => {
                // CSI: ESC [ … final byte in 0x40..=0x7E
                i += 1;
                while i < bytes.len() {
                    let c = bytes[i];
                    i += 1;
                    if (0x40..=0x7E).contains(&c) {
                        break;
                    }
                }
            }
            b']' => {
                // OSC: ESC ] … BEL or ESC \
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
            }
            b'(' | b')' => {
                i += 1;
                if i < bytes.len() {
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::strip_ansi_escapes;

    /// Lines a test subscriber wrote.
    #[derive(Clone, Default)]
    struct Lines(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Lines {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// The bridge carries a `log` record to the subscriber, except one of
    /// the WebSocket library's, whose frame traces spell payloads in hex.
    #[test]
    fn the_log_bridge_drops_websocket_library_records() {
        use log::Log as _;

        for (target, dropped) in [
            ("tungstenite", true),
            ("tungstenite::protocol::frame", true),
            ("tungstenite::protocol", true),
            ("tungstenite::handshake::client", true),
            ("tungstenite_other", false),
            ("tokio_tungstenite", false),
            ("hyper::proto", false),
            ("", false),
        ] {
            assert_eq!(super::is_unbridged(target), dropped, "{target:?}");
        }

        let lines = Lines::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(lines.clone())
            .finish();
        let bridge = super::LogBridge(tracing_log::LogTracer::new());
        let record = |target: &'static str, text: &'static str| {
            bridge.log(
                &log::Record::builder()
                    .level(log::Level::Trace)
                    .target(target)
                    .args(format_args!("{text}"))
                    .build(),
            );
        };
        tracing::subscriber::with_default(subscriber, || {
            record("tungstenite::protocol::frame", "writing frame 0x746f6b656e");
            record("tungstenite::protocol", "Received message token");
            record("hyper::proto", "a carried record");
            let frame = log::Metadata::builder()
                .level(log::Level::Trace)
                .target("tungstenite::protocol::frame")
                .build();
            assert!(!bridge.enabled(&frame));
        });
        let written = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        assert!(written.contains("a carried record"), "{written}");
        assert!(!written.contains("746f6b656e"), "{written}");
        assert!(!written.contains("Received message"), "{written}");
    }

    /// The daemon logs the statement trace whatever filter is set, unless
    /// the filter names the trace's target itself; the CLI follows its
    /// filter.
    #[test]
    fn the_statement_trace_is_always_on_unless_named() {
        use super::{names_target, sink_directives, StatementTraceMode};

        let on = StatementTraceMode::AlwaysOn;
        let unset = [None, None];
        assert_eq!(
            sink_directives(&unset, "bookclerk=info,warn", on),
            "bookclerk=info,warn,sql_trace=debug"
        );
        assert_eq!(sink_directives(&unset, "", on), "sql_trace=debug");
        let set = |value: &str| [Some(value.to_owned()), Some("trace".to_owned())];
        assert_eq!(
            sink_directives(&set("bookclerk=debug"), "warn", on),
            "bookclerk=debug,sql_trace=debug"
        );
        assert_eq!(
            sink_directives(&set("bookclerk=info,sql_trace=off"), "warn", on),
            "bookclerk=info,sql_trace=off"
        );
        // A value that does not parse falls through to the next candidate.
        assert_eq!(
            sink_directives(&set("bookclerk=[bad"), "warn", on),
            "trace,sql_trace=debug"
        );
        assert_eq!(
            sink_directives(&unset, "off", StatementTraceMode::FollowFilter),
            "off"
        );

        assert!(names_target("sql_trace", "sql_trace"));
        assert!(names_target("info,sql_trace[x]=trace", "sql_trace"));
        assert!(!names_target("sql_trace_more=debug,info", "sql_trace"));
        assert!(!names_target("bookclerk=debug", "sql_trace"));
    }

    /// With the daemon's directives, the trace's DEBUG events pass the
    /// filter while other targets' DEBUG events still do not.
    #[test]
    fn the_daemon_filter_passes_the_statement_trace() {
        use tracing_subscriber::layer::SubscriberExt as _;

        let lines = Lines::default();
        let directives = super::sink_directives(
            &[None, None],
            "bookclerk=info,warn",
            super::StatementTraceMode::AlwaysOn,
        );
        let subscriber =
            tracing_subscriber::registry().with(tracing_subscriber::Layer::with_filter(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(lines.clone()),
                tracing_subscriber::EnvFilter::new(directives),
            ));
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!(target: "sql_trace", "database request");
            tracing::debug!(target: "bookclerk_library", "quiet detail");
        });
        let written = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        assert!(written.contains("database request"), "{written}");
        assert!(!written.contains("quiet detail"), "{written}");
    }

    /// A JSON line written inside a span leads with that span's trace and
    /// span ids; a text line ends with them; a line outside spans has none.
    #[test]
    fn lines_inside_spans_carry_their_trace_ids() {
        use crate::trace_context::{otel_layer, trace_id_layer, LineShape, WithTraceIds};
        use tracing_subscriber::layer::SubscriberExt as _;

        let json = Lines::default();
        let text = Lines::default();
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer())
            .with(
                tracing_subscriber::fmt::layer()
                    .fmt_fields(tracing_subscriber::fmt::format::JsonFields::new())
                    .event_format(WithTraceIds::new(
                        tracing_subscriber::fmt::format()
                            .json()
                            .with_current_span(true),
                        LineShape::Json,
                    ))
                    .with_writer(json.clone()),
            )
            .with(
                tracing_subscriber::fmt::layer()
                    .event_format(WithTraceIds::new(
                        super::text_format(false),
                        LineShape::Text,
                    ))
                    .with_writer(text.clone()),
            );
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "bookclerk::test", "outside");
            let span = tracing::info_span!(target: "bookclerk::test", "job", job_id = 7);
            let _entered = span.enter();
            tracing::info!(target: "bookclerk::test", "inside");
        });
        let json = String::from_utf8(json.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<serde_json::Value> = json
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line is JSON"))
            .collect();
        assert!(lines[0].get("trace_id").is_none(), "{json}");
        let trace = lines[1]["trace_id"].as_str().expect("trace id");
        let span = lines[1]["span_id"].as_str().expect("span id");
        assert_eq!((trace.len(), span.len()), (32, 16), "{json}");
        assert!(
            json.lines().nth(1).unwrap().starts_with("{\"trace_id\""),
            "{json}"
        );
        assert_eq!(lines[1]["span"]["job_id"], 7, "{json}");
        let text = String::from_utf8(text.0.lock().unwrap().clone()).unwrap();
        let inside = text.lines().nth(1).expect("two lines");
        assert!(
            inside.ends_with(&format!(" trace_id={trace} span_id={span}")),
            "{text}"
        );
        assert!(!text.lines().next().unwrap().contains("trace_id"), "{text}");
    }

    #[test]
    fn strip_ansi_is_noop_without_escapes() {
        let line = "bookclerk-jail: plugin:sqlite [landlock+seccomp]: filesystem=enforced";
        assert!(matches!(
            strip_ansi_escapes(line),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(strip_ansi_escapes(line).as_ref(), line);
    }

    #[test]
    fn strip_ansi_removes_tracing_subscriber_colors() {
        let colored = "\u{1b}[2m2026-08-16T07:48:17.485269Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mbookclerk_workerd\u{1b}[0m\u{1b}[2m:\u{1b}[0m starting isolate \u{1b}[3mplugin\u{1b}[0m\u{1b}[2m=\u{1b}[0mlocal";
        let plain = strip_ansi_escapes(colored);
        assert_eq!(
            plain.as_ref(),
            "2026-08-16T07:48:17.485269Z  INFO bookclerk_workerd: starting isolate plugin=local"
        );
        assert!(!plain.contains('\u{1b}'));
    }
}
