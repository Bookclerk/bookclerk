//! Observability on this node: the pipeline from the tap to observability
//! destinations, its settings refresh, and the `core.observability` web API.
//!
//! The pipeline itself lives in `bookclerk-observability` and knows nothing
//! about plugins; [`IntegrationSender`] hands its batches to destination
//! plugin instances running here. Each node sends its own logs, traces and
//! metrics through the destinations deployed on it, and re-reads the
//! settings document on every `configuration.changed` delivery plus a slow
//! backstop, so a change applies everywhere without a restart.

use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_control_plane::{
    list_all_plugin_instances, load_library_row, load_observability_settings,
    load_or_create_node_identity, replace_observability_settings, ConfigActor,
    ObservabilityReplace,
};
use bookclerk_observability::settings::{
    check_destinations, destination_name, parse_settings, ObservabilitySettingsV1,
};
use bookclerk_observability::{
    DestinationKey, DestinationsByName, Pipeline, Plan, ResourceBase, RunningDestination, Sender,
};
use bookclerk_plugin_abi::{ObservabilityBatch, ObservabilityOutcome, PluginError};
use bookclerk_plugin_manifest::ObservabilityManifest;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tracing::Instrument as _;

use crate::api::AppState;
use crate::config_authority::{events_error, RevisionConflict};
use crate::http_error::ErrorMessage;

/// The process's pipeline, once [`start`] ran.
static PIPELINE: OnceLock<Pipeline> = OnceLock::new();

/// Wakes the settings refresh.
static REFRESH: Notify = Notify::const_new();

/// Slowest the plan is re-resolved without a wake: picks up destination
/// instances that started or stopped here.
const BACKSTOP: Duration = Duration::from_secs(30);

/// Hands batches to destination plugin instances running on this node.
struct IntegrationSender {
    /// The daemon, without keeping it alive.
    state: Weak<AppState>,
}

#[async_trait]
impl Sender for IntegrationSender {
    async fn send(
        &self,
        destination: &DestinationKey,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError> {
        let Some(state) = self.state.upgrade() else {
            return Err(PluginError::unavailable("the daemon is stopping"));
        };
        let integration = {
            let integrations = state.integrations.read().await;
            integrations
                .all()
                .iter()
                .find(|i| i.plugin_instance_id() == Some(destination.0.as_str()))
                .cloned()
        };
        let Some(integration) = integration else {
            return Err(PluginError::unavailable(
                "the destination instance is not running on this node",
            ));
        };
        integration
            .observability_send(batch)
            .await
            .unwrap_or_else(|err| Err(PluginError::unavailable(err.to_string())))
    }

    fn is_awake(&self, destination: &DestinationKey) -> bool {
        let Some(state) = self.state.upgrade() else {
            return true;
        };
        // A registry being rebuilt counts as awake: the batch goes on its
        // flush interval rather than waiting a minute.
        let Ok(integrations) = state.integrations.try_read() else {
            return true;
        };
        integrations
            .all()
            .iter()
            .find(|i| i.plugin_instance_id() == Some(destination.0.as_str()))
            .is_none_or(|i| !i.is_asleep())
    }
}

/// Starts the pipeline, installs it as the tap's sink and starts its
/// settings refresh. Calling it again does nothing.
pub(crate) fn start(state: &Arc<AppState>) {
    if PIPELINE.get().is_some() {
        return;
    }
    let sender = Arc::new(IntegrationSender {
        state: Arc::downgrade(state),
    });
    let pipeline = Pipeline::start(sender, ResourceBase::default());
    if PIPELINE.set(pipeline.clone()).is_err() {
        return;
    }
    bookclerk_config::telemetry_tap::install_sink(Some(Arc::new(pipeline)));
    let state = Arc::clone(state);
    bookclerk_config::task::spawn_service("observability.refresh", async move {
        loop {
            let pass = bookclerk_config::task::pass_span("observability.refresh");
            async {
                if let Err(err) = refresh(&state).await {
                    tracing::warn!(error = %err, "observability settings refresh failed");
                }
            }
            .instrument(pass)
            .await;
            tokio::select! {
                () = REFRESH.notified() => {}
                () = tokio::time::sleep(BACKSTOP) => {}
            }
        }
    });
}

/// Asks the refresh to re-read the settings now.
pub(crate) fn wake() {
    REFRESH.notify_one();
}

/// Sends what the pipeline holds, for at most a few seconds.
pub(crate) async fn shutdown() {
    if let Some(pipeline) = PIPELINE.get() {
        bookclerk_config::telemetry_tap::install_sink(None);
        pipeline.shutdown().await;
    }
}

/// Re-reads the settings and the destinations running here, and applies the
/// plan when it changed.
async fn refresh(state: &AppState) -> anyhow::Result<()> {
    let Some(pipeline) = PIPELINE.get() else {
        return Ok(());
    };
    let library = state.library_snapshot().await;
    let settings = load_observability_settings(&library)
        .await?
        .map(|doc| doc.body)
        .unwrap_or_default();
    let resource = resource_base(state, &library).await;
    let running = running_destinations(state, &library).await?;
    let stores: Vec<(String, RunningDestination)> = running
        .unique
        .iter()
        .filter(|(_, destination)| destination.manifest.store)
        .map(|(name, destination)| (name.clone(), destination.clone()))
        .collect();
    let (plan, mut notes) = Plan::resolve(
        &settings,
        resource,
        |name| running.unique.get(name).cloned(),
        &stores,
    );
    notes.extend(running.ambiguous.iter().map(|name| {
        format!("destination `{name}` names more than one instance here; it receives nothing")
    }));
    if *pipeline.plan() != plan {
        for note in notes {
            tracing::info!(note = %note, "observability destination not used here");
        }
        tracing::info!(
            destinations = plan.destinations.len(),
            "applied observability settings"
        );
        pipeline.apply(plan);
    }
    Ok(())
}

/// What the OTel resource says about this node.
async fn resource_base(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
) -> ResourceBase {
    let files_dir = state.config.read().await.paths().files_dir.clone();
    ResourceBase {
        service_version: env!("CARGO_PKG_VERSION").to_string(),
        node_id: load_or_create_node_identity(&files_dir)
            .map(|node| node.node_id)
            .unwrap_or_default(),
        library_id: load_library_row(library)
            .await
            .ok()
            .flatten()
            .map(|row| row.library_id)
            .unwrap_or_default(),
        host_name: host_name(),
    }
}

/// This machine's host name, when the platform tells it.
fn host_name() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// The destination instances running here, by destination name.
pub(crate) async fn running_destinations(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
) -> anyhow::Result<DestinationsByName<RunningDestination>> {
    let destinations: Vec<(String, String, ObservabilityManifest)> = {
        let integrations = state.integrations.read().await;
        integrations
            .all()
            .iter()
            .filter_map(|i| {
                Some((
                    i.plugin_instance_id()?.to_string(),
                    i.id().to_string(),
                    i.observability_destination()?,
                ))
            })
            .collect()
    };
    if destinations.is_empty() {
        return Ok(DestinationsByName::default());
    }
    let instances = list_all_plugin_instances(library).await?;
    Ok(destinations
        .into_iter()
        .filter_map(|(instance_id, plugin_id, manifest)| {
            let instance = instances.iter().find(|i| i.id.as_str() == instance_id)?;
            Some((
                destination_name(&instance.display_name, &plugin_id),
                RunningDestination {
                    key: DestinationKey(instance_id),
                    manifest,
                },
            ))
        })
        .collect())
}

/// Longest a settings write waits to list the installed plugins.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);

/// The `[observability]` table of each destination instance installed in
/// the library, by destination name, for checking a settings document.
///
/// # Errors
///
/// Answers 503 when the plugins cannot be listed, and the database error's
/// response when the instances cannot be read.
async fn installed_destinations(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
) -> Result<DestinationsByName<ObservabilityManifest>, Response> {
    let config = state.config.read().await.clone();
    // Unlike the settings page's best-effort listing, a failed discovery
    // must not read as "no such destination".
    let unavailable = |reason: String| {
        tracing::warn!(error = %reason, "plugin discovery for observability settings failed");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ErrorMessage::new(
                "the installed plugins could not be listed; try again".to_string(),
            )),
        )
            .into_response()
    };
    let task = bookclerk_config::task::spawn_blocking(move || {
        bookclerk_plugin_host::discover_plugins(&config)
    });
    let plugins = match tokio::time::timeout(DISCOVERY_TIMEOUT, task).await {
        Ok(Ok(Ok(plugins))) => plugins,
        Ok(Ok(Err(err))) => return Err(unavailable(err.to_string())),
        Ok(Err(err)) => return Err(unavailable(err.to_string())),
        Err(_) => return Err(unavailable("timed out".into())),
    };
    let instances = list_all_plugin_instances(library)
        .await
        .map_err(events_error)?;
    Ok(instances
        .iter()
        .filter_map(|instance| {
            let plugin = plugins
                .iter()
                .find(|p| p.plugin_key().canonical() == instance.plugin_key)?;
            let table = plugin.manifest.observability.clone()?;
            Some((
                destination_name(&instance.display_name, &plugin.manifest.id),
                table,
            ))
        })
        .collect())
}

/// Body of `GET /api/config/domains/core.observability` and of an applied
/// `PUT`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ObservabilityDomainResponse {
    /// Compare-and-swap revision; send it back as `expected_revision`. 0
    /// while nobody has written the document and the defaults apply.
    #[schema(example = 3)]
    revision: i64,
    /// RFC 3339 time of the last write, when there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-12-08T07:10:00Z")]
    updated_at: Option<String>,
    /// Audit identity of the last writer, when there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "operator")]
    updated_by: Option<String>,
    /// The settings at that revision.
    settings: ObservabilitySettingsV1,
}

/// JSON body for `PUT /api/config/domains/core.observability`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PutObservabilityDomainRequest {
    /// Revision the caller read (0 for the defaults of an absent document).
    /// A mismatch is a conflict.
    #[schema(example = 3)]
    expected_revision: i64,
    /// The replacement document.
    // Read by the same strict parser as the stored document.
    #[schema(value_type = ObservabilitySettingsV1)]
    settings: Box<serde_json::value::RawValue>,
}

/// `GET /api/config/domains/core.observability`.
#[utoipa::path(
    get,
    path = "/api/config/domains/core.observability",
    responses(
        (status = 200, description = "The `core.observability` settings, or the defaults at revision 0 when none were saved.", body = ObservabilityDomainResponse),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub(crate) async fn get_observability_domain(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ObservabilityDomainResponse>, Response> {
    let library = state.library_snapshot().await;
    let doc = load_observability_settings(&library)
        .await
        .map_err(events_error)?;
    Ok(Json(match doc {
        Some(doc) => ObservabilityDomainResponse {
            revision: doc.revision,
            updated_at: Some(doc.updated_at),
            updated_by: Some(doc.updated_by),
            settings: doc.body,
        },
        None => ObservabilityDomainResponse {
            revision: 0,
            updated_at: None,
            updated_by: None,
            settings: ObservabilitySettingsV1::default(),
        },
    }))
}

/// `PUT /api/config/domains/core.observability`.
#[utoipa::path(
    put,
    path = "/api/config/domains/core.observability",
    request_body = PutObservabilityDomainRequest,
    responses(
        (status = 200, description = "The settings after the change.", body = ObservabilityDomainResponse),
        (status = 400, description = "A value is out of range, or a destination name matches no observability destination instance that carries the signal.", body = ErrorMessage, example = json!({"error": "destination `loki` does not carry traces"})),
        (status = 409, description = "`expected_revision` is stale; `current_revision` is the revision to retry against.", body = RevisionConflict, example = json!({"error": "revision_conflict", "current_revision": 4})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
        (status = 503, description = "The installed plugins could not be listed to check the destination names; nothing was written.", body = ErrorMessage, example = json!({"error": "the installed plugins could not be listed; try again"})),
    ),
)]
pub(crate) async fn put_observability_domain(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PutObservabilityDomainRequest>,
) -> Result<Json<ObservabilityDomainResponse>, Response> {
    let bad = |message: String| {
        (StatusCode::BAD_REQUEST, Json(ErrorMessage::new(message))).into_response()
    };
    let settings =
        parse_settings(body.settings.get().as_bytes()).map_err(|err| bad(err.to_string()))?;
    let library = state.library_snapshot().await;
    let installed = installed_destinations(&state, &library).await?;
    check_destinations(&settings, &installed).map_err(|err| bad(err.0))?;
    let outcome = replace_observability_settings(
        &library,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        body.expected_revision,
        &settings,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    .map_err(events_error)?;
    match outcome {
        ObservabilityReplace::Applied(doc) => {
            wake();
            Ok(Json(ObservabilityDomainResponse {
                revision: doc.revision,
                updated_at: Some(doc.updated_at),
                updated_by: Some(doc.updated_by),
                settings: doc.body,
            }))
        }
        ObservabilityReplace::Replayed { revision }
        | ObservabilityReplace::Conflict {
            current_revision: revision,
        } => Err((
            StatusCode::CONFLICT,
            Json(RevisionConflict {
                error: "revision_conflict",
                current_revision: revision,
            }),
        )
            .into_response()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_authority::control_plane_test_state;
    use crate::test_support::enrolled;
    use bookclerk_plugin_abi::{MetricsTemporality, ObservabilityEncoding, ObservabilitySignal};
    use http_body_util::BodyExt;

    /// A one-record logs batch.
    fn batch() -> ObservabilityBatch {
        ObservabilityBatch {
            signal: ObservabilitySignal::Logs,
            encoding: ObservabilityEncoding::OtlpJson,
            body: b"{}".to_vec(),
            record_count: 1,
            attempt: 1,
            dropped_records: None,
            temporality: MetricsTemporality::Cumulative,
            first_time_unix_nano: 1,
            last_time_unix_nano: 1,
        }
    }

    /// A PUT body at revision 0 carrying `settings` (JSON text).
    fn put_body(settings: &str) -> PutObservabilityDomainRequest {
        serde_json::from_str(&format!(
            r#"{{"expected_revision":0,"settings":{settings}}}"#
        ))
        .unwrap()
    }

    /// The JSON body of an error response.
    async fn body_of(response: Response) -> (StatusCode, serde_json::Value) {
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn the_domain_reads_defaults_then_applies_and_refuses_stale_writes() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (store, _session, mut config, files) = enrolled().await;
        config.paths = Some(bookclerk_config::Paths::from_files_dir(
            files.path().to_path_buf(),
        ));
        let state = Arc::new(control_plane_test_state(store, config));

        let Json(current) = get_observability_domain(State(state.clone()))
            .await
            .unwrap();
        let current = serde_json::to_value(&current).unwrap();
        assert_eq!(current["revision"], 0);
        assert!(current.get("updated_at").is_none());
        assert_eq!(current["settings"]["enabled"], false);

        let invalid = put_body(r#"{"head_sampling_rate":2.0}"#);
        let (status, body) = body_of(
            put_observability_domain(State(state.clone()), Json(invalid))
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"]
            .as_str()
            .unwrap()
            .contains("head_sampling_rate"));

        let unknown = put_body(r#"{"enabled":true,"logs":{"destinations":["nowhere"]}}"#);
        let (status, body) = body_of(
            put_observability_domain(State(state.clone()), Json(unknown))
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"].as_str().unwrap().contains("nowhere"),
            "{body}"
        );

        let request = || put_body(r#"{"enabled":true,"head_sampling_rate":0.5}"#);
        let Json(applied) = put_observability_domain(State(state.clone()), Json(request()))
            .await
            .unwrap();
        let applied = serde_json::to_value(&applied).unwrap();
        assert_eq!(applied["revision"], 1);
        assert_eq!(applied["updated_by"], "operator");
        assert_eq!(applied["settings"]["head_sampling_rate"], 0.5);

        let Json(read) = get_observability_domain(State(state.clone()))
            .await
            .unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap()["revision"], 1);

        let (status, body) = body_of(
            put_observability_domain(State(state.clone()), Json(request()))
                .await
                .unwrap_err(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            body,
            serde_json::json!({"error": "revision_conflict", "current_revision": 1})
        );
    }

    #[tokio::test]
    async fn batches_for_instances_not_running_here_are_refused() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (store, _session, mut config, files) = enrolled().await;
        config.paths = Some(bookclerk_config::Paths::from_files_dir(
            files.path().to_path_buf(),
        ));
        let state = Arc::new(control_plane_test_state(store, config));
        let key = DestinationKey("missing".into());
        let sender = IntegrationSender {
            state: Arc::downgrade(&state),
        };
        let err = sender.send(&key, batch()).await.unwrap_err();
        assert!(err.to_string().contains("not running"), "{err}");
        assert!(sender.is_awake(&key));
        {
            let _writer = state.integrations.write().await;
            assert!(sender.is_awake(&key), "a registry being rebuilt is awake");
        }
        let library = state.library_snapshot().await;
        assert!(running_destinations(&state, &library)
            .await
            .unwrap()
            .unique
            .is_empty());
        let resource = resource_base(&state, &library).await;
        assert_eq!(resource.service_version, env!("CARGO_PKG_VERSION"));
        assert!(!resource.library_id.is_empty());
        assert_eq!(resource.host_name, host_name());
        // No pipeline was started in this process: nothing to refresh.
        refresh(&state).await.unwrap();
        drop(state);
        let err = sender.send(&key, batch()).await.unwrap_err();
        assert!(err.to_string().contains("stopping"), "{err}");
        assert!(sender.is_awake(&key));
    }
}
