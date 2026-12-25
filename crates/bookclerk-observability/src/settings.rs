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

/// Most entries in the `destinations` options table.
pub const MAX_DESTINATION_OPTIONS: usize = 64;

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
    #[schema(example = true)]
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
    /// Tail consumers, as Wrangler's `tail_consumers`: destinations that
    /// receive every finished unit of work with the logs and exceptions
    /// recorded while it ran. Head sampling does not apply; the logs level
    /// filter does. Delivery is bounded: an item keeps at most 1,000 lines
    /// and fits the plugin's `max_record_bytes`, so lines and exceptions
    /// can be cut (the item is then marked `truncated`), and an item too
    /// large even without them is dropped.
    #[serde(default)]
    #[schema(example = json!([{"service": "tail"}]))]
    pub tail_consumers: Vec<TailConsumer>,
    /// Per-destination options, keyed by destination name. A destination
    /// with no entry uses [`DestinationOptions::default`].
    #[serde(default, deserialize_with = "unique_keys")]
    #[schema(example = json!({"otlp": {"redaction": "secrets"}}))]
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
            tail_consumers: Vec::new(),
            destinations: BTreeMap::new(),
        }
    }
}

/// One tail consumer (`tail_consumers` entry), shaped as Wrangler's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TailConsumer {
    /// The destination name of the instance that receives the items; its
    /// plugin must carry the `tail` signal.
    #[schema(example = "tail")]
    pub service: String,
}

/// The logs signal: invocation logs, custom logs and errors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LogsSettings {
    /// Whether logs are recorded at all.
    #[serde(default = "yes")]
    #[schema(example = true)]
    pub enabled: bool,
    /// Share of units of work whose logs are kept; the top-level rate when
    /// absent. Decided once per unit of work, so a kept invocation keeps
    /// every one of its logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 1.0)]
    pub head_sampling_rate: Option<f64>,
    /// Whether each finished unit of work (a web request, a job, an event
    /// delivery, a scheduled pass, a plugin call) writes one invocation log
    /// with its outcome and duration.
    #[serde(default = "yes")]
    #[schema(example = true)]
    pub invocation_logs: bool,
    /// Least severe level sent.
    #[serde(default)]
    pub level: LogLevel,
    /// Per-target overrides of `level`, each `target=level` (for example
    /// `bookclerk_library::jobs=debug`); the longest matching target prefix
    /// wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(example = json!(["bookclerk_library::jobs=debug"]))]
    pub targets: Vec<String>,
    /// Keep logs in the local store when one is deployed.
    #[serde(default = "yes")]
    #[schema(example = true)]
    pub persist: bool,
    /// Destination names that receive logs.
    #[serde(default)]
    #[schema(example = json!(["otlp"]))]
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
    #[schema(example = true)]
    pub enabled: bool,
    /// Share of traces kept; the top-level rate when absent. Decided once
    /// per trace at its root span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 0.1)]
    pub head_sampling_rate: Option<f64>,
    /// Keep traces in the local store when one is deployed.
    #[serde(default = "yes")]
    #[schema(example = true)]
    pub persist: bool,
    /// Destination names that receive traces.
    #[serde(default)]
    #[schema(example = json!(["otlp"]))]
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
    #[schema(example = true)]
    pub enabled: bool,
    /// Seconds between two collections, 10 to 3600.
    #[serde(default = "sixty")]
    #[schema(example = 60)]
    pub interval: u32,
    /// Whether the host's built-in metrics are recorded.
    #[serde(default = "yes")]
    #[schema(example = true)]
    pub built_in: bool,
    /// Whether data points plugins write to their `[[metrics.datasets]]`
    /// bindings become metrics.
    #[serde(default = "yes")]
    #[schema(example = true)]
    pub datasets: bool,
    /// Keep metrics in the local store when one is deployed.
    #[serde(default = "yes")]
    #[schema(example = true)]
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
            datasets: true,
            persist: true,
            destinations: Vec::new(),
        }
    }
}

/// One entry of `metrics.destinations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum MetricsDestination {
    /// A destination name; its plugin's declared temporality applies.
    Name(String),
    /// A destination name and the temporality it receives.
    Detailed {
        /// Destination name.
        #[schema(example = "otlp")]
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
    #[schema(example = "bookclerkd")]
    pub service_name: Option<String>,
    /// `deployment.environment.name` sent to this destination, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "home")]
    pub environment: Option<String>,
    /// Whether `host.name` is sent. Off by default: it can name a person's
    /// computer.
    #[serde(default)]
    #[schema(example = false)]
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
    let (prefix, level) = raw.split_once('=').ok_or_else(|| {
        InvalidSettings(format!("logs.targets entry `{raw}` is not target=level"))
    })?;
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
    let level = LogLevel::parse(level).ok_or_else(|| {
        InvalidSettings(format!("logs.targets entry `{raw}` has an unknown level"))
    })?;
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
        check_names(
            "logs.destinations",
            self.logs.destinations.iter().map(String::as_str),
        )?;
        check_names(
            "traces.destinations",
            self.traces.destinations.iter().map(String::as_str),
        )?;
        check_names(
            "metrics.destinations",
            self.metrics
                .destinations
                .iter()
                .map(MetricsDestination::name),
        )?;
        check_names(
            "tail_consumers",
            self.tail_consumers.iter().map(|c| c.service.as_str()),
        )?;
        if self.destinations.len() > MAX_DESTINATION_OPTIONS {
            return Err(InvalidSettings(format!(
                "destinations holds more than {MAX_DESTINATION_OPTIONS} entries"
            )));
        }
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
        self.logs
            .head_sampling_rate
            .unwrap_or(self.head_sampling_rate)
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
            .chain(
                self.metrics
                    .destinations
                    .iter()
                    .map(MetricsDestination::name),
            )
            .chain(self.tail_consumers.iter().map(|c| c.service.as_str()))
            .collect()
    }
}

/// The destination name of a plugin instance: its display name, or its
/// plugin's id for the default instance (which has none).
#[must_use]
pub fn destination_name(display_name: &str, plugin_id: &str) -> String {
    if display_name.trim().is_empty() {
        plugin_id.to_string()
    } else {
        display_name.to_string()
    }
}

/// Destination instances by destination name, with the names more than one
/// instance answers to set apart: a route to such a name is ambiguous, so
/// it reaches neither instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationsByName<T> {
    /// Names exactly one instance answers to.
    pub unique: BTreeMap<String, T>,
    /// Names two or more instances answer to.
    pub ambiguous: BTreeSet<String>,
}

impl<T> Default for DestinationsByName<T> {
    fn default() -> Self {
        Self {
            unique: BTreeMap::new(),
            ambiguous: BTreeSet::new(),
        }
    }
}

impl<T> FromIterator<(String, T)> for DestinationsByName<T> {
    fn from_iter<I: IntoIterator<Item = (String, T)>>(entries: I) -> Self {
        let mut out = Self::default();
        for (name, value) in entries {
            if out.ambiguous.contains(&name) {
                continue;
            }
            if out.unique.remove(&name).is_some() {
                out.ambiguous.insert(name);
            } else {
                out.unique.insert(name, value);
            }
        }
        out
    }
}

/// Refuses a document that names a destination no installed observability
/// destination instance answers to, or routes a signal to one whose plugin
/// does not carry it.
///
/// # Arguments
///
/// * `settings` - The document to check.
/// * `installed` - Each destination instance's `[observability]` table, by
///   destination name, with the names several instances share.
///
/// # Errors
///
/// Returns an error naming the first destination that does not fit.
pub fn check_destinations(
    settings: &ObservabilitySettingsV1,
    installed: &DestinationsByName<bookclerk_plugin_manifest::ObservabilityManifest>,
) -> Result<(), InvalidSettings> {
    use bookclerk_plugin_manifest::ObservabilitySignalKind as Signal;
    let routes = settings
        .logs
        .destinations
        .iter()
        .map(|name| (name.as_str(), Signal::Logs))
        .chain(
            settings
                .traces
                .destinations
                .iter()
                .map(|name| (name.as_str(), Signal::Traces)),
        )
        .chain(
            settings
                .metrics
                .destinations
                .iter()
                .map(|d| (d.name(), Signal::Metrics)),
        )
        .chain(
            settings
                .tail_consumers
                .iter()
                .map(|c| (c.service.as_str(), Signal::Tail)),
        );
    for (name, signal) in routes {
        if installed.ambiguous.contains(name) {
            return Err(InvalidSettings(format!(
                "more than one observability destination instance is named `{name}`; rename one"
            )));
        }
        let Some(table) = installed.unique.get(name) else {
            return Err(InvalidSettings(format!(
                "no observability destination instance is named `{name}`"
            )));
        };
        if !table.sends(signal) {
            return Err(InvalidSettings(format!(
                "destination `{name}` does not carry {}",
                signal.as_str()
            )));
        }
    }
    Ok(())
}

/// The keys [`ObservabilitySettingsV1::set_key`] accepts, besides
/// `destinations.<name>.<option>`.
pub const SETTING_KEYS: &[&str] = &[
    "enabled",
    "head_sampling_rate",
    "logs.enabled",
    "logs.head_sampling_rate",
    "logs.invocation_logs",
    "logs.level",
    "logs.targets",
    "logs.persist",
    "logs.destinations",
    "traces.enabled",
    "traces.head_sampling_rate",
    "traces.persist",
    "traces.destinations",
    "metrics.enabled",
    "metrics.interval",
    "metrics.built_in",
    "metrics.datasets",
    "metrics.persist",
    "metrics.destinations",
    "tail_consumers",
];

impl ObservabilitySettingsV1 {
    /// Sets one dotted key from text, as `bookclerk observability set`
    /// takes it. Lists are comma-separated; an empty value clears a list or
    /// an optional field. A metrics destination is `name` or
    /// `name:delta` / `name:cumulative`. The result is not validated: call
    /// [`Self::validate`] after.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown key or a value of the wrong type.
    pub fn set_key(&mut self, key: &str, value: &str) -> Result<(), InvalidSettings> {
        let value = value.trim();
        let flag = || parse_bool(key, value);
        let rate = || -> Result<Option<f64>, InvalidSettings> {
            if value.is_empty() {
                return Ok(None);
            }
            value
                .parse::<f64>()
                .map(Some)
                .map_err(|_| InvalidSettings(format!("{key} must be a number from 0 to 1")))
        };
        match key {
            "enabled" => self.enabled = flag()?,
            "head_sampling_rate" => {
                self.head_sampling_rate =
                    rate()?.ok_or_else(|| InvalidSettings(format!("{key} needs a value")))?;
            }
            "logs.enabled" => self.logs.enabled = flag()?,
            "logs.head_sampling_rate" => self.logs.head_sampling_rate = rate()?,
            "logs.invocation_logs" => self.logs.invocation_logs = flag()?,
            "logs.level" => {
                self.logs.level = LogLevel::parse(value).ok_or_else(|| {
                    InvalidSettings(format!("{key} must be trace, debug, info, warn or error"))
                })?;
            }
            "logs.targets" => self.logs.targets = list(value),
            "logs.persist" => self.logs.persist = flag()?,
            "logs.destinations" => self.logs.destinations = list(value),
            "traces.enabled" => self.traces.enabled = flag()?,
            "traces.head_sampling_rate" => self.traces.head_sampling_rate = rate()?,
            "traces.persist" => self.traces.persist = flag()?,
            "traces.destinations" => self.traces.destinations = list(value),
            "metrics.enabled" => self.metrics.enabled = flag()?,
            "metrics.interval" => {
                self.metrics.interval = value
                    .parse()
                    .map_err(|_| InvalidSettings(format!("{key} must be a number of seconds")))?;
            }
            "metrics.built_in" => self.metrics.built_in = flag()?,
            "metrics.datasets" => self.metrics.datasets = flag()?,
            "metrics.persist" => self.metrics.persist = flag()?,
            "metrics.destinations" => {
                self.metrics.destinations = list(value)
                    .into_iter()
                    .map(|entry| match entry.rsplit_once(':') {
                        Some((name, "delta")) => Ok(MetricsDestination::Detailed {
                            name: name.to_string(),
                            temporality: Some(Temporality::Delta),
                        }),
                        Some((name, "cumulative")) => Ok(MetricsDestination::Detailed {
                            name: name.to_string(),
                            temporality: Some(Temporality::Cumulative),
                        }),
                        Some((_, other)) => Err(InvalidSettings(format!(
                            "{key}: `{other}` is not delta or cumulative"
                        ))),
                        None => Ok(MetricsDestination::Name(entry)),
                    })
                    .collect::<Result<_, _>>()?;
            }
            "tail_consumers" => {
                self.tail_consumers = list(value)
                    .into_iter()
                    .map(|service| TailConsumer { service })
                    .collect();
            }
            _ => return self.set_destination_key(key, value),
        }
        Ok(())
    }

    /// Sets one `destinations.<name>.<option>` key.
    fn set_destination_key(&mut self, key: &str, value: &str) -> Result<(), InvalidSettings> {
        let unknown = || InvalidSettings(format!("`{key}` is not an observability setting"));
        let rest = key.strip_prefix("destinations.").ok_or_else(unknown)?;
        let (name, option) = rest.rsplit_once('.').ok_or_else(unknown)?;
        let entry = self.destinations.entry(name.to_string()).or_default();
        let text = || (!value.is_empty()).then(|| value.to_string());
        match option {
            "redaction" => {
                entry.redaction = match value {
                    "secrets" => Redaction::Secrets,
                    "reports" => Redaction::Reports,
                    _ => return Err(InvalidSettings(format!("{key} must be secrets or reports"))),
                };
            }
            "service_name" => entry.service_name = text(),
            "environment" => entry.environment = text(),
            "host_name" => entry.host_name = parse_bool(key, value)?,
            _ => return Err(unknown()),
        }
        if *entry == DestinationOptions::default() {
            self.destinations.remove(name);
        }
        Ok(())
    }
}

/// Parses `true` / `false` (also `on` / `off`, `yes` / `no`, `1` / `0`).
fn parse_bool(key: &str, value: &str) -> Result<bool, InvalidSettings> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => Err(InvalidSettings(format!("{key} must be true or false"))),
    }
}

/// Splits a comma-separated list, dropping empty entries.
fn list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect()
}

/// Parses and validates a settings document as an operator or the
/// database hands it over: JSON with only the documented keys, none
/// repeated, inside the document's bounds.
///
/// # Errors
///
/// Returns an error when the body is not such a document.
pub fn parse_settings(body: &[u8]) -> Result<ObservabilitySettingsV1, InvalidSettings> {
    let shape: serde_json::Value =
        serde_json::from_slice(body).map_err(|err| InvalidSettings(err.to_string()))?;
    require_tables(&shape)?;
    let settings: ObservabilitySettingsV1 =
        serde_json::from_slice(body).map_err(|err| InvalidSettings(err.to_string()))?;
    settings.validate()?;
    Ok(settings)
}

/// Refuses the array spelling serde would otherwise take for a table: the
/// document, its signal blocks, each destination's options, each
/// detailed metrics destination and each tail consumer are JSON objects.
fn require_tables(document: &serde_json::Value) -> Result<(), InvalidSettings> {
    use serde_json::Value;
    let table = |what: &str, value: Option<&Value>| match value {
        None | Some(Value::Object(_)) => Ok(()),
        Some(_) => Err(InvalidSettings(format!("{what} must be a JSON object"))),
    };
    table("the document", Some(document))?;
    for block in ["logs", "traces", "metrics"] {
        table(block, document.get(block))?;
    }
    table("destinations", document.get("destinations"))?;
    if let Some(Value::Object(options)) = document.get("destinations") {
        for (name, value) in options {
            table(&format!("destinations.{name}"), Some(value))?;
        }
    }
    if let Some(Value::Array(entries)) = document
        .get("metrics")
        .and_then(|metrics| metrics.get("destinations"))
    {
        for entry in entries {
            if !matches!(entry, Value::String(_) | Value::Object(_)) {
                return Err(InvalidSettings(
                    "metrics.destinations entries are names or objects".into(),
                ));
            }
        }
    }
    if let Some(Value::Array(entries)) = document.get("tail_consumers") {
        for entry in entries {
            table("tail_consumers entries", Some(entry))?;
        }
    }
    Ok(())
}

/// Reads the `destinations` table, refusing a name given twice (a plain
/// map would keep the last silently).
fn unique_keys<'de, D>(deserializer: D) -> Result<BTreeMap<String, DestinationOptions>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    /// Builds the map one entry at a time.
    struct Unique;

    impl<'de> serde::de::Visitor<'de> for Unique {
        type Value = BTreeMap<String, DestinationOptions>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a table of destination options")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((name, options)) = map.next_entry::<String, DestinationOptions>()? {
                if out.contains_key(&name) {
                    return Err(serde::de::Error::custom(format!(
                        "destinations names `{name}` twice"
                    )));
                }
                out.insert(name, options);
            }
            Ok(out)
        }
    }

    deserializer.deserialize_map(Unique)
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
        Some(rate) if !(0.0..=1.0).contains(&rate) => {
            Err(InvalidSettings(format!("{field} must be between 0 and 1")))
        }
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
    if text.trim().is_empty() || text.len() > MAX_NAME_BYTES || text.chars().any(char::is_control) {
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
    fn metrics_datasets_default_on_and_can_be_set() {
        let mut settings: ObservabilitySettingsV1 = serde_json::from_str("{}").unwrap();
        assert!(settings.metrics.datasets);
        settings.set_key("metrics.datasets", "false").unwrap();
        assert!(!settings.metrics.datasets);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["metrics"]["datasets"], serde_json::json!(false));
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
            (
                r#"{"logs":{"head_sampling_rate":-0.1}}"#,
                "logs.head_sampling_rate",
            ),
            (r#"{"metrics":{"interval":5}}"#, "metrics.interval"),
            (r#"{"logs":{"destinations":["a","a"]}}"#, "twice"),
            (r#"{"logs":{"destinations":[""]}}"#, "logs.destinations"),
            (r#"{"logs":{"targets":["bookclerk"]}}"#, "target=level"),
            (
                r#"{"logs":{"targets":["bookclerk=loud"]}}"#,
                "unknown level",
            ),
            (
                r#"{"destinations":{"x":{"service_name":"a\nb"}}}"#,
                "service_name",
            ),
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
        assert!(
            serde_json::from_str::<ObservabilitySettingsV1>(r#"{"logs":{"lvl":"x"}}"#).is_err()
        );
    }

    #[test]
    fn keys_set_from_text() {
        let mut settings = ObservabilitySettingsV1::default();
        for (key, value) in [
            ("enabled", "true"),
            ("traces.head_sampling_rate", "0.1"),
            ("logs.destinations", "grafana, loki"),
            ("metrics.destinations", "grafana,datadog:delta"),
            ("destinations.loki.redaction", "reports"),
            ("logs.level", "warn"),
        ] {
            settings.set_key(key, value).unwrap();
        }
        settings.validate().unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.logs.destinations, vec!["grafana", "loki"]);
        assert_eq!(
            settings.metrics.destinations[1].temporality(),
            Some(TemporalityKind::Delta)
        );
        assert_eq!(settings.options_for("loki").redaction, Redaction::Reports);
        settings
            .set_key("destinations.loki.redaction", "secrets")
            .unwrap();
        assert!(settings.destinations.is_empty(), "defaults leave no entry");
        settings.set_key("traces.head_sampling_rate", "").unwrap();
        assert_eq!(settings.traces.head_sampling_rate, None);
        assert!(settings.set_key("exporter", "x").is_err());
        assert!(settings
            .set_key("metrics.destinations", "x:hourly")
            .is_err());
        assert!(settings.set_key("logs.enabled", "maybe").is_err());
    }

    #[test]
    fn a_signal_must_reach_an_instance_that_carries_it() {
        use bookclerk_plugin_manifest::{
            HistogramKind, ObservabilityEncodingKind, ObservabilityManifest,
            ObservabilitySignalKind,
        };
        let table = |signals: &[ObservabilitySignalKind]| ObservabilityManifest {
            signals: signals.to_vec(),
            encoding: ObservabilityEncodingKind::OtlpJson,
            temporality: TemporalityKind::Cumulative,
            histograms: HistogramKind::Explicit,
            max_batch_bytes: 1 << 20,
            max_batch_records: 100,
            max_record_bytes: 1 << 16,
            flush_interval: 10,
            store: false,
        };
        let installed: DestinationsByName<_> = [
            ("otlp".to_string(), table(&ObservabilitySignalKind::ALL)),
            ("loki".to_string(), table(&[ObservabilitySignalKind::Logs])),
            ("twin".to_string(), table(&ObservabilitySignalKind::ALL)),
            ("twin".to_string(), table(&ObservabilitySignalKind::ALL)),
            ("twin".to_string(), table(&ObservabilitySignalKind::ALL)),
        ]
        .into_iter()
        .collect();
        assert_eq!(installed.unique.len(), 2);
        assert!(installed.ambiguous.contains("twin"));
        let twin: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"logs":{"destinations":["twin"]}}"#).unwrap();
        assert!(check_destinations(&twin, &installed)
            .unwrap_err()
            .0
            .contains("more than one"));
        let ok: ObservabilitySettingsV1 = serde_json::from_str(
            r#"{"logs":{"destinations":["otlp","loki"]},"traces":{"destinations":["otlp"]},"metrics":{"destinations":["otlp"]}}"#,
        )
        .unwrap();
        check_destinations(&ok, &installed).unwrap();
        let wrong: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"traces":{"destinations":["loki"]}}"#).unwrap();
        assert!(check_destinations(&wrong, &installed)
            .unwrap_err()
            .0
            .contains("does not carry traces"));
        let unknown: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"logs":{"destinations":["datadog"]}}"#).unwrap();
        assert!(check_destinations(&unknown, &installed)
            .unwrap_err()
            .0
            .contains("`datadog`"));
        let tail: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"tail_consumers":[{"service":"loki"}]}"#).unwrap();
        assert!(check_destinations(&tail, &installed)
            .unwrap_err()
            .0
            .contains("does not carry tail"));
        let tail: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"tail_consumers":[{"service":"otlp"}]}"#).unwrap();
        check_destinations(&tail, &installed).unwrap();
        assert!(tail.referenced_destinations().contains("otlp"));
        assert_eq!(destination_name("", "otlp"), "otlp");
        assert_eq!(destination_name("Grafana Cloud", "otlp"), "Grafana Cloud");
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

    #[test]
    fn every_key_sets_its_field() {
        let mut settings = ObservabilitySettingsV1::default();
        for (key, value) in [
            ("head_sampling_rate", "0.5"),
            ("logs.enabled", "off"),
            ("logs.head_sampling_rate", "0.25"),
            ("logs.invocation_logs", "no"),
            ("logs.level", "TRACE"),
            ("logs.targets", "bookclerk_library=debug, hyper=error"),
            ("logs.persist", "0"),
            ("traces.enabled", "yes"),
            ("traces.persist", "false"),
            ("traces.destinations", "tempo"),
            ("metrics.enabled", "on"),
            ("metrics.interval", "30"),
            ("metrics.built_in", "1"),
            ("metrics.persist", "false"),
            ("metrics.destinations", "a:cumulative,b"),
            ("destinations.tempo.service_name", "shelf"),
            ("destinations.tempo.environment", "prod"),
            ("destinations.tempo.host_name", "true"),
        ] {
            settings.set_key(key, value).unwrap();
        }
        settings.validate().unwrap();
        assert!((settings.head_sampling_rate - 0.5).abs() < f64::EPSILON);
        assert!(!settings.logs.enabled && !settings.logs.invocation_logs && !settings.logs.persist);
        assert_eq!(settings.logs.head_sampling_rate, Some(0.25));
        assert_eq!(settings.logs.level, LogLevel::Trace);
        assert_eq!(settings.logs.targets.len(), 2);
        assert!(settings.traces.enabled && !settings.traces.persist);
        assert_eq!(settings.traces.destinations, vec!["tempo"]);
        assert!(settings.metrics.enabled && settings.metrics.built_in && !settings.metrics.persist);
        assert_eq!(settings.metrics.interval, 30);
        assert_eq!(
            settings.metrics.destinations[0].temporality(),
            Some(TemporalityKind::Cumulative)
        );
        assert_eq!(settings.metrics.destinations[1].temporality(), None);
        let tempo = settings.options_for("tempo");
        assert_eq!(tempo.service_name.as_deref(), Some("shelf"));
        assert_eq!(tempo.environment.as_deref(), Some("prod"));
        assert!(tempo.host_name);
        settings
            .set_key("destinations.tempo.environment", "")
            .unwrap();
        assert_eq!(settings.options_for("tempo").environment, None);
        for (key, value, needle) in [
            ("head_sampling_rate", "", "needs a value"),
            ("logs.head_sampling_rate", "half", "number from 0 to 1"),
            ("logs.level", "loud", "trace, debug"),
            ("metrics.interval", "soon", "number of seconds"),
            ("destinations.tempo.redaction", "none", "secrets or reports"),
            (
                "destinations.tempo.colour",
                "red",
                "not an observability setting",
            ),
            ("destinations.tempo", "x", "not an observability setting"),
            ("destinations.tempo.host_name", "maybe", "true or false"),
        ] {
            let err = settings.set_key(key, value).unwrap_err();
            assert!(err.0.contains(needle), "{key}: {err}");
        }
    }

    #[test]
    fn levels_parse_and_map_from_tracing() {
        for (name, level) in [
            ("trace", LogLevel::Trace),
            ("debug", LogLevel::Debug),
            ("info", LogLevel::Info),
            ("warning", LogLevel::Warn),
            ("error", LogLevel::Error),
        ] {
            assert_eq!(LogLevel::parse(name), Some(level));
        }
        assert_eq!(LogLevel::of(tracing::Level::TRACE), LogLevel::Trace);
        assert_eq!(LogLevel::of(tracing::Level::DEBUG), LogLevel::Debug);
        assert_eq!(LogLevel::of(tracing::Level::INFO), LogLevel::Info);
        assert_eq!(LogLevel::of(tracing::Level::WARN), LogLevel::Warn);
        assert_eq!(LogLevel::of(tracing::Level::ERROR), LogLevel::Error);
        assert_eq!(Temporality::Cumulative.kind(), TemporalityKind::Cumulative);
        assert_eq!(Temporality::Delta.kind(), TemporalityKind::Delta);
    }

    #[test]
    fn oversized_lists_and_bad_names_are_refused() {
        let mut settings = ObservabilitySettingsV1::default();
        settings.logs.targets = (0..=MAX_TARGET_DIRECTIVES)
            .map(|n| format!("t{n}=info"))
            .collect();
        assert!(settings.validate().unwrap_err().0.contains("more than"));
        settings.logs.targets = vec!["bad target!=info".into()];
        assert!(settings
            .validate()
            .unwrap_err()
            .0
            .contains("no valid target"));
        settings.logs.targets.clear();
        settings.logs.destinations = (0..=MAX_SIGNAL_DESTINATIONS)
            .map(|n| format!("d{n}"))
            .collect();
        assert!(settings.validate().unwrap_err().0.contains("more than"));
        settings.logs.destinations.clear();
        settings.set_key("tail_consumers", "tail, tail").unwrap();
        assert!(settings
            .validate()
            .unwrap_err()
            .0
            .contains("tail_consumers"));
        settings.set_key("tail_consumers", "tail").unwrap();
        assert_eq!(
            settings.tail_consumers,
            [TailConsumer {
                service: "tail".into()
            }]
        );
        settings.validate().unwrap();
        settings.set_key("tail_consumers", "").unwrap();
        assert!(settings.tail_consumers.is_empty());
        settings
            .set_key("destinations.x.environment", "a\nb")
            .unwrap();
        assert!(settings.validate().unwrap_err().0.contains("environment"));
    }

    #[test]
    fn documents_parse_strictly() {
        let settings = parse_settings(
            br#"{"enabled":true,"metrics":{"destinations":[{"name":"otlp","temporality":"delta"}]},"destinations":{"otlp":{"redaction":"reports"}}}"#,
        )
        .unwrap();
        assert_eq!(settings.options_for("otlp").redaction, Redaction::Reports);
        for body in [
            &br#"{"destinations":{"a":{},"a":{}}}"#[..],
            br#"{"enabled":true,"enabled":false}"#,
            br#"{"metrics":{"destinations":[{"name":"a","colour":"red"}]}}"#,
            br#"{"metrics":{"interval":5}}"#,
            br#"[]"#,
            br#"{"logs":[]}"#,
            br#"{"destinations":{"a":[]}}"#,
            br#"{"metrics":{"destinations":[["a"]]}}"#,
            br#"{"tail_consumers":[{"service":"a","environment":"b"}]}"#,
            br#"{"tail_consumers":["a"]}"#,
            br#"{"tail_consumers":[["otlp"]]}"#,
        ] {
            assert!(
                parse_settings(body).is_err(),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
        let many: BTreeMap<String, DestinationOptions> = (0..=MAX_DESTINATION_OPTIONS)
            .map(|n| (format!("d{n}"), DestinationOptions::default()))
            .collect();
        let settings = ObservabilitySettingsV1 {
            destinations: many,
            ..ObservabilitySettingsV1::default()
        };
        assert!(settings.validate().unwrap_err().0.contains("more than"));
    }
}
