//! Tail items: the body of an `ObservabilityDestination.tail` batch.
//!
//! A tail consumer (Cloudflare's Tail Workers, adapted) receives every
//! finished unit of work, a request, job, event delivery, scheduled pass or
//! plugin call, with the logs and exceptions recorded while it ran. The
//! host builds the items from the logs and spans it already taps, after
//! redaction; a batch body is a JSON array of [`TailItem`], whatever the
//! destination's encoding. The field names follow Cloudflare's `TailItem`
//! (`scriptName`, `event`, `eventTimestamp`, `logs`, `exceptions`,
//! `outcome`) where Bookclerk has the same thing.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Most log lines one tail item carries; later lines are dropped and the
/// item is marked [`TailItem::truncated`].
pub const MAX_TAIL_ITEM_LOGS: usize = 1_000;

/// `scriptName` of work the host itself ran (requests, jobs, passes).
pub const TAIL_HOST_SCRIPT_NAME: &str = "bookclerkd";

/// One finished unit of work and what it logged.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailItem {
    /// Who ran it: [`TAIL_HOST_SCRIPT_NAME`] for the host, or the plugin's
    /// key for a plugin call.
    pub script_name: String,
    /// What started it.
    pub event: TailEvent,
    /// When it started, in milliseconds since the Unix epoch.
    pub event_timestamp: u64,
    /// How long it ran, in milliseconds.
    pub wall_time_ms: u64,
    /// How it ended.
    pub outcome: TailOutcome,
    /// The log lines recorded while it ran, oldest first, at most
    /// [`MAX_TAIL_ITEM_LOGS`].
    #[serde(default)]
    pub logs: Vec<TailLog>,
    /// The errors it ended with or logged at `ERROR`, oldest first.
    #[serde(default)]
    pub exceptions: Vec<TailException>,
    /// The W3C trace id, 32 lower-case hex digits.
    pub trace_id: String,
    /// The span id of the unit of work, 16 lower-case hex digits.
    pub span_id: String,
    /// `true` when logs were dropped to keep the item within its caps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// What started a unit of work; only the fields its kind has are set.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailEvent {
    /// The kind of work.
    pub kind: TailEventKind,
    /// The HTTP method of a request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// The matched route template of a request (never the raw path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// The HTTP status a request answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// The kind of a job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_kind: Option<String>,
    /// The type of a delivered event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
    /// The service a pass belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// The plugin a delivery or call went to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// The plugin method a call ran (Cloudflare's `rpcMethod`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_method: Option<String>,
}

/// The kinds of work a tail item describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TailEventKind {
    /// An HTTP request to the web API or the app.
    #[default]
    Request,
    /// A queued job.
    Job,
    /// One event delivered to one plugin.
    Event,
    /// One pass of a background service or the scheduler.
    Scheduled,
    /// One call into a plugin.
    PluginCall,
}

/// How a unit of work ended, in Cloudflare's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TailOutcome {
    /// It finished.
    #[default]
    Ok,
    /// It failed.
    Exception,
    /// It ran past its deadline.
    ExceededDeadline,
    /// It was cancelled.
    Canceled,
}

/// One log line of a tail item.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailLog {
    /// When it was logged, in milliseconds since the Unix epoch.
    pub timestamp: u64,
    /// `TRACE`, `DEBUG`, `INFO`, `WARN` or `ERROR`.
    pub level: String,
    /// The message, after redaction.
    pub message: String,
    /// The line's structured fields, after redaction.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub fields: Map<String, Value>,
}

/// One error of a tail item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailException {
    /// When it happened, in milliseconds since the Unix epoch.
    pub timestamp: u64,
    /// The error's kind (`error.type`), or `Error` when it has none.
    pub name: String,
    /// The error's message, after redaction.
    pub message: String,
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn items_use_cloudflare_names_and_skip_empty_fields() {
        let item = TailItem {
            script_name: TAIL_HOST_SCRIPT_NAME.into(),
            event: TailEvent {
                kind: TailEventKind::PluginCall,
                plugin: Some("loki".into()),
                ..TailEvent::default()
            },
            event_timestamp: 5,
            wall_time_ms: 2,
            outcome: TailOutcome::ExceededDeadline,
            trace_id: "t".into(),
            span_id: "s".into(),
            ..TailItem::default()
        };
        let text = serde_json::to_string(&item).expect("encodes");
        assert_eq!(
            text,
            r#"{"scriptName":"bookclerkd","event":{"kind":"pluginCall","plugin":"loki"},"eventTimestamp":5,"wallTimeMs":2,"outcome":"exceededDeadline","logs":[],"exceptions":[],"traceId":"t","spanId":"s"}"#
        );
        let back: TailItem = serde_json::from_str(&text).expect("decodes");
        assert_eq!(back, item);
    }
}
