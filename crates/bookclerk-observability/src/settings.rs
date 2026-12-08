//! The library's observability settings document (`core.observability`).
//!
//! One library-wide document, shaped like the `observability` block of a
//! Cloudflare Workers Wrangler file, says which signals are recorded and
//! which observability destinations receive them. It lives in the database
//! like all other configuration; there is no TOML table or environment
//! variable for it.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_plugin_manifest::TemporalityKind;
use serde::{Deserialize, Serialize};

/// Namespace of the library-scoped observability document.
pub const OBSERVABILITY_NAMESPACE: &str = "core.observability";

/// Schema version of [`ObservabilitySettingsV1`].
pub const OBSERVABILITY_SCHEMA_VERSION: i64 = 1;

/// Fewest seconds between two metrics collections.
pub const MIN_METRICS_INTERVAL_SECS: u32 = 10;

/// Most seconds between two metrics collections.
pub const MAX_METRICS_INTERVAL_SECS: u32 = 3600;

/// Most destinations one signal may name.
pub const MAX_SIGNAL_DESTINATIONS: usize = 16;

/// Most `logs.targets` directives.
pub const MAX_TARGET_DIRECTIVES: usize = 64;

/// Longest destination name, service name or environment, in bytes.
pub const MAX_NAME_BYTES: usize = 128;

/// Typed `core.observability` document, schema version 1.
///
/// Every field has a default, so `{}` is a valid document: observability
/// off, nothing sent anywhere.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ObservabilitySettingsV1 {
    /// Master switch. While `false` nothing is recorded for any destination,
    /// whatever the signal blocks say.
    #[serde(default)]
    pub enabled: bool,
    /// Share of units of work (0.0 to 1.0) whose logs and traces are kept,
    /// unless a signal sets its own rate.
    #[serde(default = "one")]
    #[schema(example = 1.0)]
    pub head_sampling_rate: f64,
    /// The logs signal.
    #[serde(default)]
    pub logs: LogsSettings,
    /// The traces signal.
    #[serde(default)]
    pub traces: TracesSettings,
    /// The metrics signal.
    #[serde(default)]
    pub metrics: MetricsSettings,
    /// Per-destination options, keyed by destination name. A destination
    /// with no entry uses [`DestinationOptions::default`].
    #[serde(default)]
    pub destinations: BTreeMap<String, DestinationOptions>,
}

impl Default for ObservabilitySettingsV1 {
    fn default() -> Self {
        Self {
            enabled: false,
            head_sampling_rate: 1.0,
            logs: LogsSettings::default(),
            traces: TracesSettings::default(),
            metrics: MetricsSettings::default(),
            destinations: BTreeMap::new(),
        }
    }
}

/// The logs signal: invocation logs, custom logs and errors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LogsSettings {
    /// Whether logs are recorded at all.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Share of units of work whose logs are kept; the top-level rate when
    /// absent. Decided once per unit of work, so a kept invocation keeps
    /// every one of its logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sampling_rate: Option<f64>,
    /// Whether each finished unit of work (a web request, a job, an event
    /// delivery, a scheduled pass, a plugin call) writes one invocation log
    /// with its outcome and duration.
    #[serde(default = "yes")]
    pub invocation_logs: bool,
    /// Least severe level sent.
    #[serde(default)]
    pub level: LogLevel,
    /// Per-target overrides of `level`, each `target=level` (for example
    /// `bookclerk_library::jobs=debug`); the longest matching target prefix
    /// wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// Keep logs in the local store when one is deployed.
    #[serde(default = "yes")]
    pub persist: bool,
    /// Destination names that receive logs.
    #[serde(default)]
    pub destinations: Vec<String>,
}

impl Default for LogsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            head_sampling_rate: None,
            invocation_logs: true,
            level: LogLevel::default(),
            targets: Vec::new(),
            persist: true,
            destinations: Vec::new(),
        }
    }
}

/// The traces signal: spans of the host's units of work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TracesSettings {
    /// Whether traces are recorded at all.
    #[serde(default)]
    pub enabled: bool,
    /// Share of traces kept; the top-level rate when absent. Decided once
    /// per trace at its root span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sampling_rate: Option<f64>,
    /// Keep traces in the local store when one is deployed.
    #[serde(default = "yes")]
    pub persist: bool,
    /// Destination names that receive traces.
    #[serde(default)]
    pub destinations: Vec<String>,
}

impl Default for TracesSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            head_sampling_rate: None,
            persist: true,
            destinations: Vec::new(),
        }
    }
}

/// The metrics signal: built-in metrics collected every interval.
///
/// Metrics have no head sampling: an aggregate costs the same however busy
/// the library is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MetricsSettings {
    /// Whether metrics are recorded at all.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Seconds between two collections, 10 to 3600.
    #[serde(default = "sixty")]
    #[schema(example = 60)]
    pub interval: u32,
    /// Whether the host's built-in metrics are recorded.
    #[serde(default = "yes")]
    pub built_in: bool,
    /// Keep metrics in the local store when one is deployed.
    #[serde(default = "yes")]
    pub persist: bool,
    /// Destinations that receive metrics: a bare name (cumulative
    /// temporality) or an object choosing the temporality.
    #[serde(default)]
    pub destinations: Vec<MetricsDestination>,
}

impl Default for MetricsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: 60,
            built_in: true,
            persist: true,
            destinations: Vec::new(),
        }
    }
}

/// One entry of `metrics.destinations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum MetricsDestination {
    /// A destination name; its plugin's declared temporality applies.
    Name(String),
    /// A destination name and the temporality it receives.
    Detailed {
        /// Destination name.
        name: String,
        /// `cumulative` (Prometheus, Mimir, Grafana Cloud) or `delta`
        /// (Datadog, New Relic); the plugin's declared temporality when
        /// absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        temporality: Option<Temporality>,
    },
}

impl MetricsDestination {
    /// The destination name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Name(name) | Self::Detailed { name, .. } => name,
        }
    }

    /// The temporality this entry chooses, if it chooses one.
    #[must_use]
    pub fn temporality(&self) -> Option<TemporalityKind> {
        match self {
            Self::Name(_) => None,
            Self::Detailed { temporality, .. } => temporality.map(Temporality::kind),
        }
    }
}

/// Metrics temporality a destination entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Temporality {
    /// Running totals since the process started.
    Cumulative,
    /// Change since the previous collection.
    Delta,
}

impl Temporality {
    /// The manifest's spelling of this temporality.
    #[must_use]
    pub fn kind(self) -> TemporalityKind {
        match self {
            Self::Cumulative => TemporalityKind::Cumulative,
            Self::Delta => TemporalityKind::Delta,
        }
    }
}

/// Options for one destination.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DestinationOptions {
    /// How much is removed before records reach the destination.
    #[serde(default)]
    pub redaction: Redaction,
    /// `service.name` sent to this destination; `bookclerkd` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    /// `deployment.environment.name` sent to this destination, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    /// Whether `host.name` is sent. Off by default: it can name a person's
    /// computer.
    #[serde(default)]
    pub host_name: bool,
}

/// Redaction level of one destination.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Redaction {
    /// Registered secrets, secret-looking fields and email addresses are
    /// removed; titles and paths are kept, as on stderr.
    #[default]
    Secrets,
    /// Also hides titles, paths and account ids, as diagnostics reports do.
    Reports,
}

/// A log severity, least to most severe.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// Everything.
    Trace,
    /// Debug and above.
    Debug,
    /// Info and above.
    #[default]
    Info,
    /// Warnings and errors.
    Warn,
    /// Errors only.
    Error,
}

impl LogLevel {
    /// Parses a level name (`trace`, `debug`, `info`, `warn`, `error`).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "trace" => Some(Self::Trace),
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "warn" | "warning" => Some(Self::Warn),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    /// Whether a `tracing` event at `level` passes this threshold.
    #[must_use]
    pub fn admits(self, level: tracing::Level) -> bool {
        Self::of(level) >= self
    }

    /// The level of a `tracing` event.
    #[must_use]
    pub fn of(level: tracing::Level) -> Self {
        match level {
            tracing::Level::TRACE => Self::Trace,
            tracing::Level::DEBUG => Self::Debug,
            tracing::Level::INFO => Self::Info,
            tracing::Level::WARN => Self::Warn,
            tracing::Level::ERROR => Self::Error,
        }
    }
}

/// A rejected settings document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidSettings(pub String);

impl std::fmt::Display for InvalidSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid observability settings: {}", self.0)
    }
}

impl std::error::Error for InvalidSettings {}

/// One parsed `logs.targets` directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetDirective {
    /// Target prefix it applies to.
    pub prefix: String,
    /// Least severe level kept for that prefix.
    pub level: LogLevel,
}

/// Parses one `target=level` directive.
///
/// # Errors
///
/// Returns an error when the directive has no `=`, an empty or malformed
/// target, or an unknown level.
pub fn parse_directive(raw: &str) -> Result<TargetDirective, InvalidSettings> {
    let (prefix, level) = raw
        .split_once('=')
        .ok_or_else(|| InvalidSettings(format!("logs.targets entry `{raw}` is not target=level")))?;
    let prefix = prefix.trim();
    if prefix.is_empty()
        || prefix.len() > MAX_NAME_BYTES
        || !prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':' || c == '-')
    {
        return Err(InvalidSettings(format!(
            "logs.targets entry `{raw}` names no valid target"
        )));
    }
    let level = LogLevel::parse(level)
        .ok_or_else(|| InvalidSettings(format!("logs.targets entry `{raw}` has an unknown level")))?;
    Ok(TargetDirective {
        prefix: prefix.to_string(),
        level,
    })
}

impl ObservabilitySettingsV1 {
    /// Rejects values outside the document's bounds.
    ///
    /// Destination names are only checked for shape here; whether a name
    /// matches a destination plugin instance that carries the signal is
    /// checked by the caller, which knows the installed plugins.
    ///
    /// # Errors
    ///
    /// Returns an error naming the first field out of range.
    pub fn validate(&self) -> Result<(), InvalidSettings> {
        check_rate("head_sampling_rate", Some(self.head_sampling_rate))?;
        check_rate("logs.head_sampling_rate", self.logs.head_sampling_rate)?;
        check_rate("traces.head_sampling_rate", self.traces.head_sampling_rate)?;
        if self.logs.targets.len() > MAX_TARGET_DIRECTIVES {
            return Err(InvalidSettings(format!(
                "logs.targets holds more than {MAX_TARGET_DIRECTIVES} entries"
            )));
        }
        for raw in &self.logs.targets {
            parse_directive(raw)?;
        }
        if !(MIN_METRICS_INTERVAL_SECS..=MAX_METRICS_INTERVAL_SECS).contains(&self.metrics.interval)
        {
            return Err(InvalidSettings(format!(
                "metrics.interval must be {MIN_METRICS_INTERVAL_SECS}..={MAX_METRICS_INTERVAL_SECS}"
            )));
        }
        check_names("logs.destinations", self.logs.destinations.iter().map(String::as_str))?;
        check_names(
            "traces.destinations",
            self.traces.destinations.iter().map(String::as_str),
        )?;
        check_names(
            "metrics.destinations",
            self.metrics.destinations.iter().map(MetricsDestination::name),
        )?;
        for (name, options) in &self.destinations {
            check_name("destinations", name)?;
            if let Some(service) = &options.service_name {
                check_text(&format!("destinations.{name}.service_name"), service)?;
            }
            if let Some(environment) = &options.environment {
                check_text(&format!("destinations.{name}.environment"), environment)?;
            }
        }
        Ok(())
    }

    /// The options for destination `name`, or the defaults.
    #[must_use]
    pub fn options_for(&self, name: &str) -> DestinationOptions {
        self.destinations.get(name).cloned().unwrap_or_default()
    }

    /// The logs sampling rate in effect.
    #[must_use]
    pub fn logs_rate(&self) -> f64 {
        self.logs.head_sampling_rate.unwrap_or(self.head_sampling_rate)
    }

    /// The traces sampling rate in effect.
    #[must_use]
    pub fn traces_rate(&self) -> f64 {
        self.traces
            .head_sampling_rate
            .unwrap_or(self.head_sampling_rate)
    }

    /// Every destination name the signal blocks reference, once each.
    #[must_use]
    pub fn referenced_destinations(&self) -> BTreeSet<&str> {
        self.logs
            .destinations
            .iter()
            .map(String::as_str)
            .chain(self.traces.destinations.iter().map(String::as_str))
            .chain(self.metrics.destinations.iter().map(MetricsDestination::name))
            .collect()
    }
}

/// `true`, for serde defaults.
fn yes() -> bool {
    true
}

/// `1.0`, for serde defaults.
fn one() -> f64 {
    1.0
}

/// `60`, for serde defaults.
fn sixty() -> u32 {
    60
}

/// Rejects a sampling rate outside 0.0..=1.0 (or not a number).
fn check_rate(field: &str, rate: Option<f64>) -> Result<(), InvalidSettings> {
    match rate {
        Some(rate) if !(0.0..=1.0).contains(&rate) => Err(InvalidSettings(format!(
            "{field} must be between 0 and 1"
        ))),
        _ => Ok(()),
    }
}

/// Rejects a destination list that is too long, repeats a name or holds a
/// malformed one.
fn check_names<'a>(
    field: &str,
    names: impl Iterator<Item = &'a str>,
) -> Result<(), InvalidSettings> {
    let mut seen = BTreeSet::new();
    for name in names {
        check_name(field, name)?;
        if !seen.insert(name) {
            return Err(InvalidSettings(format!("{field} names `{name}` twice")));
        }
    }
    if seen.len() > MAX_SIGNAL_DESTINATIONS {
        return Err(InvalidSettings(format!(
            "{field} names more than {MAX_SIGNAL_DESTINATIONS} destinations"
        )));
    }
    Ok(())
}

/// Rejects an empty, overlong or control-character destination name.
fn check_name(field: &str, name: &str) -> Result<(), InvalidSettings> {
    check_text(field, name)
}

/// Rejects empty, overlong or control-character text.
fn check_text(field: &str, text: &str) -> Result<(), InvalidSettings> {
    if text.trim().is_empty() || text.len() > MAX_NAME_BYTES || text.chars().any(char::is_control)
    {
        return Err(InvalidSettings(format!(
            "{field}: `{}` must be 1..={MAX_NAME_BYTES} bytes of text",
            text.escape_debug()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_document_is_valid_and_sends_nothing() {
        let settings: ObservabilitySettingsV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, ObservabilitySettingsV1::default());
        settings.validate().unwrap();
        assert!(!settings.enabled);
        assert!(settings.referenced_destinations().is_empty());
    }

    #[test]
    fn signal_rates_fall_back_to_the_top_level_rate() {
        let settings: ObservabilitySettingsV1 = serde_json::from_str(
            r#"{"enabled":true,"head_sampling_rate":0.5,"traces":{"enabled":true,"head_sampling_rate":0.1}}"#,
        )
        .unwrap();
        assert!((settings.logs_rate() - 0.5).abs() < f64::EPSILON);
        assert!((settings.traces_rate() - 0.1).abs() < f64::EPSILON);
    }

    #[test]
    fn metrics_destinations_take_a_name_or_an_object() {
        let settings: ObservabilitySettingsV1 = serde_json::from_str(
            r#"{"metrics":{"destinations":["grafana",{"name":"datadog","temporality":"delta"}]}}"#,
        )
        .unwrap();
        let entries = &settings.metrics.destinations;
        assert_eq!(entries[0].name(), "grafana");
        assert_eq!(entries[0].temporality(), None);
        assert_eq!(entries[1].temporality(), Some(TemporalityKind::Delta));
        assert_eq!(
            serde_json::to_value(entries).unwrap(),
            serde_json::json!(["grafana", {"name":"datadog","temporality":"delta"}])
        );
    }

    #[test]
    fn out_of_range_values_are_refused() {
        let cases = [
            (r#"{"head_sampling_rate":1.5}"#, "head_sampling_rate"),
            (r#"{"logs":{"head_sampling_rate":-0.1}}"#, "logs.head_sampling_rate"),
            (r#"{"metrics":{"interval":5}}"#, "metrics.interval"),
            (r#"{"logs":{"destinations":["a","a"]}}"#, "twice"),
            (r#"{"logs":{"destinations":[""]}}"#, "logs.destinations"),
            (r#"{"logs":{"targets":["bookclerk"]}}"#, "target=level"),
            (r#"{"logs":{"targets":["bookclerk=loud"]}}"#, "unknown level"),
            (r#"{"destinations":{"x":{"service_name":"a\nb"}}}"#, "service_name"),
        ];
        for (json, needle) in cases {
            let settings: ObservabilitySettingsV1 = serde_json::from_str(json).unwrap();
            let err = settings.validate().unwrap_err();
            assert!(err.0.contains(needle), "{json}: {err}");
        }
    }

    #[test]
    fn unknown_keys_are_refused() {
        assert!(serde_json::from_str::<ObservabilitySettingsV1>(r#"{"exporter":"x"}"#).is_err());
        assert!(serde_json::from_str::<ObservabilitySettingsV1>(r#"{"logs":{"lvl":"x"}}"#).is_err());
    }

    #[test]
    fn directives_parse_target_and_level() {
        assert_eq!(
            parse_directive("bookclerk_library::jobs=debug").unwrap(),
            TargetDirective {
                prefix: "bookclerk_library::jobs".into(),
                level: LogLevel::Debug
            }
        );
        assert!(LogLevel::Warn.admits(tracing::Level::ERROR));
        assert!(!LogLevel::Warn.admits(tracing::Level::INFO));
    }
}
