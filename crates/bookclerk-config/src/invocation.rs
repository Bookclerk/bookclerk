//! The units of work a host finishes: what kind each is and how it ended.
//!
//! A unit of work is a web request, a job, an event delivery, a scheduled
//! pass or a plugin call, each ending with one span. These names are shared
//! by the observability pipeline (invocation logs and built-in metrics) and
//! by the diagnostics report's telemetry section, so both read a span the
//! same way.

use std::borrow::Cow;

use opentelemetry::trace::Status;
use opentelemetry::Value;
use opentelemetry_sdk::trace::SpanData;

/// What kind of unit of work an invocation is, as Cloudflare's invocation
/// logs and the built-in metrics name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InvocationKind {
    /// A web request (`http.request`).
    Request,
    /// A job run (`job`).
    Job,
    /// An event delivery (`event.deliver`).
    Event,
    /// A scheduled pass (`service.pass`, `scheduler.scan`).
    Scheduled,
    /// A host-to-plugin call (`plugin.call`).
    PluginCall,
}

impl InvocationKind {
    /// The kind of a span that ends a unit of work, by span name.
    #[must_use]
    pub fn of_span(name: &str) -> Option<Self> {
        match name {
            "http.request" => Some(Self::Request),
            "job" => Some(Self::Job),
            "event.deliver" => Some(Self::Event),
            "service.pass" | "scheduler.scan" => Some(Self::Scheduled),
            "plugin.call" => Some(Self::PluginCall),
            _ => None,
        }
    }

    /// The `kind` dimension and attribute value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Job => "job",
            Self::Event => "event",
            Self::Scheduled => "scheduled",
            Self::PluginCall => "plugin_call",
        }
    }
}

/// How a unit of work ended, in Cloudflare's outcome names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// It finished.
    Ok,
    /// It failed.
    Exception,
    /// It was cancelled.
    Canceled,
    /// It ran past its deadline.
    ExceededDeadline,
}

impl Outcome {
    /// The `outcome` attribute value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Exception => "exception",
            Self::Canceled => "canceled",
            Self::ExceededDeadline => "exceededDeadline",
        }
    }

    /// The outcome of a finished span: its `outcome` field when it recorded
    /// one, else its status (an error status is an exception, as is a web
    /// request answered with a 5xx).
    #[must_use]
    pub fn of_span(span: &SpanData) -> Self {
        if let Some(recorded) = attribute(span, "outcome") {
            match recorded.as_ref() {
                "canceled" | "cancelled" => return Self::Canceled,
                "exceededDeadline" | "deadline_exceeded" | "timed_out" => {
                    return Self::ExceededDeadline
                }
                "exception" | "error" | "failed" => return Self::Exception,
                "ok" | "succeeded" | "done" => return Self::Ok,
                _ => {}
            }
        }
        if matches!(span.status, Status::Error { .. }) {
            return Self::Exception;
        }
        if status_code(span).is_some_and(|code| code >= 500) {
            return Self::Exception;
        }
        Self::Ok
    }
}

/// A span's attribute as text, when it has one.
#[must_use]
pub fn attribute<'a>(span: &'a SpanData, key: &str) -> Option<Cow<'a, str>> {
    span.attributes
        .iter()
        .find(|kv| kv.key.as_str() == key)
        .map(|kv| kv.value.as_str())
}

/// The HTTP status a web request span recorded, if any.
#[must_use]
pub fn status_code(span: &SpanData) -> Option<u16> {
    let kv = span
        .attributes
        .iter()
        .find(|kv| kv.key.as_str() == "status")?;
    match &kv.value {
        Value::I64(code) => u16::try_from(*code).ok(),
        other => other.as_str().parse().ok(),
    }
}
