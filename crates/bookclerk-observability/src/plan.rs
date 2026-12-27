//! The settings document resolved against the destination plugins running
//! on this node.

use bookclerk_plugin_manifest::{ObservabilityManifest, ObservabilitySignalKind, TemporalityKind};

use crate::encode::ResourceBase;
use crate::settings::{
    parse_directive, DestinationOptions, LogLevel, ObservabilitySettingsV1, TargetDirective,
};

/// A destination plugin instance, by its stable instance id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DestinationKey(pub String);

impl std::fmt::Display for DestinationKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A destination plugin instance running here, as [`Plan::resolve`] finds
/// it by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningDestination {
    /// Its instance id.
    pub key: DestinationKey,
    /// Its plugin's `[observability]` table.
    pub manifest: ObservabilityManifest,
}

/// One destination and what it receives.
#[derive(Debug, Clone, PartialEq)]
pub struct DestinationPlan {
    /// Its instance id.
    pub key: DestinationKey,
    /// The name the settings document gives it.
    pub name: String,
    /// Its plugin's `[observability]` table.
    pub manifest: ObservabilityManifest,
    /// Its options from the settings document.
    pub options: DestinationOptions,
    /// Whether it receives logs.
    pub logs: bool,
    /// Whether it receives traces.
    pub traces: bool,
    /// The temporality it receives metrics in, when it receives metrics.
    pub metrics: Option<TemporalityKind>,
    /// Whether it receives plugins' custom data points as written: only a
    /// local store does, while `metrics.persist` and `metrics.datasets` are
    /// on.
    pub data_points: bool,
    /// Whether it is a tail consumer: it receives every finished unit of
    /// work with its logs, unsampled.
    pub tail: bool,
}

/// What the tap records and where it goes, for one node.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Least severe level kept, before `directives`.
    pub level: LogLevel,
    /// Per-target overrides, longest prefix first.
    pub directives: Vec<TargetDirective>,
    /// Share of units of work whose logs are kept.
    pub logs_rate: f64,
    /// Share of traces kept.
    pub traces_rate: f64,
    /// Whether invocation logs are written.
    pub invocation_logs: bool,
    /// Seconds between metrics collections, when metrics are collected.
    pub metrics_interval: Option<u32>,
    /// Whether built-in metrics are recorded.
    pub built_in_metrics: bool,
    /// Whether plugins' custom data points become metrics.
    pub dataset_metrics: bool,
    /// Whether some destination (a local store) keeps custom data points
    /// as written, whether or not they also become metrics.
    pub dataset_points: bool,
    /// The destinations that receive something.
    pub destinations: Vec<DestinationPlan>,
    /// OTel resource facts about this node.
    pub resource: ResourceBase,
}

impl Plan {
    /// A plan that records and sends nothing.
    #[must_use]
    pub fn off(resource: ResourceBase) -> Self {
        Self {
            level: LogLevel::Info,
            directives: Vec::new(),
            logs_rate: 0.0,
            traces_rate: 0.0,
            invocation_logs: false,
            metrics_interval: None,
            built_in_metrics: false,
            dataset_metrics: false,
            dataset_points: false,
            destinations: Vec::new(),
            resource,
        }
    }

    /// Resolves `settings` against the destination instances running here.
    ///
    /// A name with no running instance here is left out (it may run on
    /// another node), as is a signal the instance's plugin does not carry.
    ///
    /// # Arguments
    ///
    /// * `settings` - The validated settings document.
    /// * `resource` - OTel resource facts about this node.
    /// * `find` - The running destination instance a name refers to.
    /// * `stores` - The local stores (`[observability] store = true`)
    ///   running here, each by its destination name. Every signal whose
    ///   `persist` setting is on goes to each of them, named in the
    ///   document or not.
    ///
    /// # Returns
    ///
    /// The plan, and one line per destination name left out and why.
    pub fn resolve(
        settings: &ObservabilitySettingsV1,
        resource: ResourceBase,
        find: impl Fn(&str) -> Option<RunningDestination>,
        stores: &[(String, RunningDestination)],
    ) -> (Self, Vec<String>) {
        if !settings.enabled {
            return (Self::off(resource), Vec::new());
        }
        let mut notes = Vec::new();
        let mut destinations: Vec<DestinationPlan> = Vec::new();
        let logs_on = settings.logs.enabled;
        let traces_on = settings.traces.enabled;
        let metrics_on =
            settings.metrics.enabled && (settings.metrics.built_in || settings.metrics.datasets);
        for name in settings.referenced_destinations() {
            let Some(running) = find(name) else {
                notes.push(format!("destination `{name}` does not run on this node"));
                continue;
            };
            let wants = |signal| running.manifest.sends(signal);
            let logs = logs_on
                && settings.logs.destinations.iter().any(|d| d == name)
                && wants(ObservabilitySignalKind::Logs);
            let traces = traces_on
                && settings.traces.destinations.iter().any(|d| d == name)
                && wants(ObservabilitySignalKind::Traces);
            let metrics = if metrics_on && wants(ObservabilitySignalKind::Metrics) {
                settings
                    .metrics
                    .destinations
                    .iter()
                    .find(|d| d.name() == name)
                    .map(|d| d.temporality().unwrap_or(running.manifest.temporality))
            } else {
                None
            };
            let tail = settings.tail_consumers.iter().any(|c| c.service == name)
                && wants(ObservabilitySignalKind::Tail);
            if !logs && !traces && metrics.is_none() && !tail {
                notes.push(format!(
                    "destination `{name}` receives nothing: its signals are off or its plugin does not carry them"
                ));
                continue;
            }
            destinations.push(DestinationPlan {
                key: running.key,
                name: name.to_string(),
                manifest: running.manifest,
                options: settings.options_for(name),
                logs,
                traces,
                metrics,
                data_points: false,
                tail,
            });
        }
        for (name, store) in stores {
            let wants = |signal| store.manifest.sends(signal);
            let logs = logs_on && settings.logs.persist && wants(ObservabilitySignalKind::Logs);
            let traces =
                traces_on && settings.traces.persist && wants(ObservabilitySignalKind::Traces);
            let metrics =
                (metrics_on && settings.metrics.persist && wants(ObservabilitySignalKind::Metrics))
                    .then_some(store.manifest.temporality);
            let data_points = settings.metrics.enabled
                && settings.metrics.datasets
                && settings.metrics.persist
                && wants(ObservabilitySignalKind::DataPoints);
            if let Some(named) = destinations.iter_mut().find(|d| d.key == store.key) {
                named.logs |= logs;
                named.traces |= traces;
                named.metrics = named.metrics.or(metrics);
                named.data_points |= data_points;
                continue;
            }
            if !logs && !traces && metrics.is_none() && !data_points {
                continue;
            }
            destinations.push(DestinationPlan {
                key: store.key.clone(),
                name: name.clone(),
                manifest: store.manifest.clone(),
                options: settings.options_for(name),
                logs,
                traces,
                metrics,
                data_points,
                tail: false,
            });
        }
        if stores.len() > 1 {
            notes.push(format!(
                "{} local stores run on this node; each keeps its own copy",
                stores.len()
            ));
        }
        let mut directives: Vec<TargetDirective> = settings
            .logs
            .targets
            .iter()
            .filter_map(|raw| parse_directive(raw).ok())
            .collect();
        directives.sort_by_key(|d| std::cmp::Reverse(d.prefix.len()));
        let any_metrics = destinations.iter().any(|d| d.metrics.is_some());
        let dataset_points = destinations.iter().any(|d| d.data_points);
        let plan = Self {
            level: settings.logs.level,
            directives,
            logs_rate: settings.logs_rate(),
            traces_rate: settings.traces_rate(),
            invocation_logs: settings.logs.invocation_logs,
            metrics_interval: any_metrics.then_some(settings.metrics.interval),
            built_in_metrics: any_metrics && settings.metrics.built_in,
            dataset_metrics: any_metrics && settings.metrics.datasets,
            dataset_points,
            destinations,
            resource,
        };
        (plan, notes)
    }

    /// Whether any destination receives logs.
    #[must_use]
    pub fn sends_logs(&self) -> bool {
        self.destinations.iter().any(|d| d.logs)
    }

    /// Whether any destination is a tail consumer.
    #[must_use]
    pub fn sends_tail(&self) -> bool {
        self.destinations.iter().any(|d| d.tail)
    }

    /// Whether any destination receives traces.
    #[must_use]
    pub fn sends_traces(&self) -> bool {
        self.destinations.iter().any(|d| d.traces)
    }

    /// Whether a log at `level` from `target` passes the level filter.
    #[must_use]
    pub fn admits(&self, level: tracing::Level, target: &str) -> bool {
        let threshold = self
            .directives
            .iter()
            .find(|d| target.starts_with(d.prefix.as_str()))
            .map_or(self.level, |d| d.level);
        threshold.admits(level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_manifest::{HistogramKind, ObservabilityEncodingKind};

    /// A manifest carrying `signals`.
    fn manifest(signals: &[ObservabilitySignalKind]) -> ObservabilityManifest {
        ObservabilityManifest {
            signals: signals.to_vec(),
            encoding: ObservabilityEncodingKind::OtlpJson,
            temporality: TemporalityKind::Cumulative,
            histograms: HistogramKind::Explicit,
            max_batch_bytes: 1 << 20,
            max_batch_records: 1000,
            max_record_bytes: 1 << 16,
            flush_interval: 5,
            store: false,
        }
    }

    /// A local store carrying every signal.
    fn store() -> (String, RunningDestination) {
        let mut manifest = manifest(&ObservabilitySignalKind::ALL);
        manifest.store = true;
        (
            "store".into(),
            RunningDestination {
                key: DestinationKey("inst-store".into()),
                manifest,
            },
        )
    }

    #[test]
    fn datasets_alone_turn_metrics_on() {
        let mut settings = ObservabilitySettingsV1 {
            enabled: true,
            ..ObservabilitySettingsV1::default()
        };
        settings.metrics.built_in = false;
        let (plan, _) = Plan::resolve(&settings, ResourceBase::default(), find, &[store()]);
        assert!(plan.metrics_interval.is_some());
        assert!(!plan.built_in_metrics);
        assert!(plan.dataset_metrics);
        settings.metrics.datasets = false;
        let (plan, _) = Plan::resolve(&settings, ResourceBase::default(), find, &[store()]);
        assert!(!plan.built_in_metrics && !plan.dataset_metrics);
    }

    #[test]
    fn persisted_signals_reach_a_store_without_being_named() {
        let mut settings = ObservabilitySettingsV1 {
            enabled: true,
            ..ObservabilitySettingsV1::default()
        };
        settings.traces.persist = false;
        let (plan, notes) = Plan::resolve(&settings, ResourceBase::default(), find, &[store()]);
        assert!(notes.is_empty(), "{notes:?}");
        let [only] = plan.destinations.as_slice() else {
            panic!("one destination: {:?}", plan.destinations);
        };
        assert_eq!(only.key, DestinationKey("inst-store".into()));
        assert!(only.logs && !only.traces);
        assert_eq!(only.metrics, Some(TemporalityKind::Cumulative));
    }

    #[test]
    fn a_store_named_in_the_document_is_planned_once() {
        let mut settings = ObservabilitySettingsV1 {
            enabled: true,
            ..ObservabilitySettingsV1::default()
        };
        settings.logs.persist = false;
        settings.logs.destinations = vec!["store".into()];
        settings.traces.enabled = true;
        settings.traces.persist = true;
        let (store_name, running) = store();
        let found = running.clone();
        let (plan, _) = Plan::resolve(
            &settings,
            ResourceBase::default(),
            move |name| (name == "store").then(|| found.clone()),
            &[(store_name, running)],
        );
        let [only] = plan.destinations.as_slice() else {
            panic!("one destination: {:?}", plan.destinations);
        };
        assert!(only.logs && only.traces, "named logs plus persisted traces");
    }

    #[test]
    fn nothing_persisted_leaves_a_store_out() {
        let mut settings = ObservabilitySettingsV1 {
            enabled: true,
            ..ObservabilitySettingsV1::default()
        };
        settings.logs.persist = false;
        settings.traces.persist = false;
        settings.metrics.persist = false;
        let (plan, _) = Plan::resolve(&settings, ResourceBase::default(), find, &[store()]);
        assert!(plan.destinations.is_empty());
        let (_, notes) = Plan::resolve(
            &settings,
            ResourceBase::default(),
            find,
            &[store(), store()],
        );
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    /// Finds `grafana` (all signals) and `loki` (logs only).
    fn find(name: &str) -> Option<RunningDestination> {
        let signals: &[_] = match name {
            "grafana" => &ObservabilitySignalKind::ALL,
            "loki" => &[ObservabilitySignalKind::Logs],
            _ => return None,
        };
        Some(RunningDestination {
            key: DestinationKey(format!("inst-{name}")),
            manifest: manifest(signals),
        })
    }

    #[test]
    fn tail_consumers_need_a_plugin_that_carries_tail_and_no_signal_switch() {
        let settings: ObservabilitySettingsV1 = serde_json::from_str(
            r#"{"enabled":true,"logs":{"enabled":false},"tail_consumers":[{"service":"grafana"},{"service":"loki"}]}"#,
        )
        .unwrap();
        let (plan, notes) = Plan::resolve(&settings, ResourceBase::default(), find, &[store()]);
        let tail: Vec<_> = plan.destinations.iter().filter(|d| d.tail).collect();
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].name, "grafana");
        assert!(!tail[0].logs);
        assert!(plan.sends_tail());
        assert!(
            notes.iter().any(|n| n.contains("`loki` receives nothing")),
            "{notes:?}"
        );
        assert!(
            plan.destinations
                .iter()
                .all(|d| d.name != "store" || !d.tail),
            "a store is never a tail consumer"
        );
        let off: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"tail_consumers":[{"service":"grafana"}]}"#).unwrap();
        let (plan, _) = Plan::resolve(&off, ResourceBase::default(), find, &[]);
        assert!(!plan.sends_tail(), "the master switch still applies");
    }

    #[test]
    fn a_disabled_document_resolves_to_nothing() {
        let settings: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"logs":{"destinations":["grafana"]}}"#).unwrap();
        let (plan, _) = Plan::resolve(&settings, ResourceBase::default(), find, &[]);
        assert!(plan.destinations.is_empty());
    }

    #[test]
    fn signals_reach_only_destinations_whose_plugin_carries_them() {
        let settings: ObservabilitySettingsV1 = serde_json::from_str(
            r#"{"enabled":true,
                "logs":{"destinations":["grafana","loki","elsewhere"],"targets":["bookclerk=warn","bookclerk_library::jobs=debug"]},
                "traces":{"enabled":true,"destinations":["grafana","loki"]},
                "metrics":{"destinations":[{"name":"grafana","temporality":"delta"},"loki"]}}"#,
        )
        .unwrap();
        settings.validate().unwrap();
        let (plan, notes) = Plan::resolve(&settings, ResourceBase::default(), find, &[]);
        assert_eq!(plan.destinations.len(), 2);
        let grafana = &plan.destinations[0];
        assert!(grafana.logs && grafana.traces);
        assert_eq!(grafana.metrics, Some(TemporalityKind::Delta));
        let loki = &plan.destinations[1];
        assert!(loki.logs && !loki.traces && loki.metrics.is_none());
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(plan.metrics_interval, Some(60));
        assert!(plan.admits(tracing::Level::DEBUG, "bookclerk_library::jobs::run"));
        assert!(!plan.admits(tracing::Level::INFO, "bookclerk_library::scan"));
        assert!(plan.admits(tracing::Level::INFO, "hyper"));
    }

    #[test]
    fn a_destination_named_only_for_a_signal_that_is_off_gets_nothing() {
        let settings: ObservabilitySettingsV1 =
            serde_json::from_str(r#"{"enabled":true,"traces":{"destinations":["loki"]}}"#).unwrap();
        let (plan, notes) = Plan::resolve(&settings, ResourceBase::default(), find, &[]);
        assert!(plan.destinations.is_empty());
        assert!(notes[0].contains("receives nothing"), "{notes:?}");
        assert_eq!(DestinationKey("inst-loki".into()).to_string(), "inst-loki");
    }
}
