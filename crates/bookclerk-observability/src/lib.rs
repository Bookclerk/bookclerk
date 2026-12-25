//! Observability for Bookclerk hosts, on the Cloudflare Workers model.
//!
//! Three signals (logs, traces and metrics) go to observability
//! destinations: named instances of plugins that export the
//! `observabilityDestination` entrypoint. This crate holds everything
//! between the tap in `bookclerk_config::telemetry_tap` and those plugins,
//! and knows nothing about any platform:
//!
//! | Module | Role |
//! | --- | --- |
//! | [`settings`] | The library's `core.observability` document |
//! | [`plan`] | That document resolved against the destinations running here |
//! | [`sampling`] | Head sampling, one decision per trace |
//! | [`record`] | OTLP log records, spans and invocation logs |
//! | [`encode`] | OTLP export requests in JSON or protobuf |
//! | [`metrics`] | Built-in metrics |
//! | [`datasets`] | Custom metrics from plugins' `[[metrics.datasets]]` |
//! | [`exponential`] | Exponential histograms for those datasets |
//! | [`pipeline`] | Lanes per destination and signal, batching and sending |
//!
//! See `docs/adr/observability-destinations.md` and
//! `docs/server/observability.md`.

pub mod datasets;
pub mod encode;
pub mod exponential;
pub mod metrics;
pub mod pipeline;
pub mod plan;
pub mod query_tables;
pub mod record;
pub mod records;
pub mod sampling;
pub mod settings;
pub mod tail;

pub use bookclerk_plugin_manifest::ObservabilityManifest;
pub use encode::ResourceBase;
pub use pipeline::{Pipeline, Sender};
pub use plan::{DestinationKey, Plan, RunningDestination};
pub use settings::{DestinationsByName, InvalidSettings, ObservabilitySettingsV1};
