//! Runtime application of database-backed `[events]` and `[output]`
//! configuration.
//!
//! The dispatcher and pruner read [`bookclerk_config::Config::events`] on each
//! tick, and every acquire, convert, and packaging pass reads
//! [`bookclerk_config::Config::output`] when it starts. This module publishes
//! committed `core.events` and `core.output` revisions into those structs.
//! Local delivery-task count is chosen when the event runtime starts and stays
//! at that count until process restart; retention, the in-flight cap, and
//! every output setting follow the latest applied revision.

use bookclerk_library::EntityKind;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Extension;
use axum::Json;
use bookclerk_control_plane::{
    load_events, load_library_row, load_output, overlay_events, overlay_output, replace_events,
    replace_output, ConfigActor, ConfigurationDocument, EventsReplace, EventsSettingsV1,
    OutputReplace, OutputSettingsV1, EVENTS_NAMESPACE,
};
use bookclerk_library::LibraryStore;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::AppState;
use crate::auth::NodeAdminCaller;
use crate::http_error::ErrorMessage;
use crate::playback::BoundedJson;

/// Operator actor recorded on configuration commits from the daemon.
pub fn operator_actor() -> ConfigActor {
    ConfigActor::Operator {
        id: "operator".into(),
    }
}

/// Re-reads `core.events` and `core.output` on each `configuration.changed`
/// delivery on this node's queue, plus a slow backstop pass, until the
/// process stops.
pub fn spawn_config_reconciler(state: Arc<AppState>) {
    crate::node_queue::spawn_woken_loop(
        "config_reconciler",
        state,
        crate::node_queue::config_wait,
        |state| async move {
            if let Err(err) = reconcile_events(&state).await {
                tracing::warn!(error = %err, "configuration reconcile failed");
            }
            if let Err(err) = reconcile_output(&state).await {
                tracing::warn!(error = %err, "core.output reconcile failed");
            }
            crate::observability::wake();
        },
    );
}

/// How a loaded document may replace in-memory `[events]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventsPublish {
    /// Apply only a strictly newer revision of the same library.
    Monotonic,
    /// Install this database's document, even when its revision is lower.
    DatabaseSwap,
}

/// One `core.events` read tied to the library that stored it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedEvents {
    /// `library_identity.library_id` read with the document.
    pub library_id: String,
    /// Typed document and revision.
    pub document: bookclerk_control_plane::ConfigurationDocument<EventsSettingsV1>,
}

// While set on this task, publication reads fail before touching the database.
// Only in test builds; `test-support` keeps it for the `router` test target.
#[cfg(any(test, feature = "test-support"))]
tokio::task_local! {
    pub static FAIL_EVENTS_PUBLICATION_READ: ();
}

/// Reads `core.events` and the library id that owns it.
///
/// Callers keep this value and publish it later. A newer publication can land
/// in between; [`publish_loaded`] then refuses to move the effective revision
/// backwards.
///
/// # Errors
///
/// Returns an error when the library row or the document cannot be read. The
/// in-memory config is left unchanged.
pub async fn load_events_publication(library: &LibraryStore) -> anyhow::Result<LoadedEvents> {
    #[cfg(any(test, feature = "test-support"))]
    if FAIL_EVENTS_PUBLICATION_READ.try_with(|_| ()).is_ok() {
        anyhow::bail!("injected events publication read failure");
    }
    let row = load_library_row(library)
        .await?
        .ok_or_else(|| anyhow::anyhow!("library identity is not initialized"))?;
    let document = load_events(library).await?;
    Ok(LoadedEvents {
        library_id: row.library_id,
        document,
    })
}

/// Applies `loaded` onto `config` when `mode` allows it.
///
/// Returns whether the effective body changed. Equal revisions of the same
/// library are left alone. A different library is applied only for
/// [`EventsPublish::DatabaseSwap`].
pub(crate) fn install_events(
    config: &mut bookclerk_config::Config,
    loaded: &LoadedEvents,
    mode: EventsPublish,
) -> bool {
    match mode {
        EventsPublish::DatabaseSwap => {
            overlay_events(config, &loaded.document, &loaded.library_id);
            true
        }
        EventsPublish::Monotonic => {
            if let Some(current) = config.events_authority.as_deref() {
                if current != loaded.library_id {
                    return false;
                }
                if config
                    .events_revision
                    .is_some_and(|revision| loaded.document.revision <= revision)
                {
                    return false;
                }
            }
            overlay_events(config, &loaded.document, &loaded.library_id);
            true
        }
    }
}

/// Merges a freshly read document into `candidate` without regressing `live`.
///
/// `database_swap` is the explicit reconnect signal. A library id that differs
/// from `live` is also a swap, so a stale revision number from the previous
/// database cannot win by being larger.
pub fn finish_reload_events(
    live: &bookclerk_config::Config,
    candidate: &mut bookclerk_config::Config,
    fresh: &LoadedEvents,
    database_swap: bool,
) {
    candidate.events = live.events.clone();
    candidate.events_revision = live.events_revision;
    candidate.events_authority = live.events_authority.clone();
    let mode = if database_swap
        || live
            .events_authority
            .as_deref()
            .is_some_and(|id| id != fresh.library_id)
    {
        EventsPublish::DatabaseSwap
    } else {
        EventsPublish::Monotonic
    };
    install_events(candidate, fresh, mode);
}

/// Publishes `loaded` under the config write lock.
///
/// The lock is the barrier between this publication and reload's final assign.
pub async fn publish_loaded(state: &AppState, loaded: &LoadedEvents, mode: EventsPublish) -> bool {
    let mut config = state.config.write().await;
    let applied = install_events(&mut config, loaded, mode);
    if applied {
        tracing::info!(
            revision = loaded.document.revision,
            library_id = %loaded.library_id,
            "applied core.events from the database"
        );
    }
    applied
}

/// Applies a newer library events document onto the live config.
///
/// The read and the publication are separate so a newer revision can commit
/// before a stale read is released. The stale publication then leaves the
/// effective body and revision unchanged.
///
/// # Errors
///
/// Returns an error when the document cannot be read. The in-memory config is
/// left unchanged, so a bad revision is not announced as applied.
pub async fn reconcile_events(state: &AppState) -> anyhow::Result<()> {
    let library = state.library_snapshot().await;
    let loaded = load_events_publication(&library).await?;
    publish_loaded(state, &loaded, EventsPublish::Monotonic).await;
    Ok(())
}

/// JSON body for `PUT /api/config/domains/core.events`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutEventsDomainRequest {
    /// Revision the caller read. A mismatch is a conflict.
    #[schema(example = 12)]
    pub expected_revision: i64,
    /// Replacement `[events]` document.
    #[schema(example = 30)]
    pub retention_days: u64,
    /// Replacement dead-letter retention.
    #[schema(example = 90)]
    pub dead_letter_retention_days: u64,
    /// Replacement concurrency cap.
    #[schema(example = 4)]
    pub concurrency: u32,
}

/// `GET /api/config/domains/core.events`.
#[utoipa::path(
    get,
    path = "/api/config/domains/core.events",
    responses(
        (status = 200, description = "The `core.events` settings.", body = EventsDomainResponse),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_events_domain(
    State(state): State<Arc<AppState>>,
) -> Result<Json<EventsDomainResponse>, Response> {
    let library = state.library_snapshot().await;
    let doc = load_events(&library).await.map_err(events_error)?;
    Ok(Json(EventsDomainResponse::from_document(&doc)))
}

/// `PUT /api/config/domains/core.events`.
#[utoipa::path(
    put,
    path = "/api/config/domains/core.events",
    request_body = PutEventsDomainRequest,
    responses(
        (status = 200, description = "The settings after the change, or a `replayed: true` note with the committed revision when another write landed between this one and its read-back.", body = EventsDomainChange),
        (status = 400, description = "A value is outside its range.", body = ErrorMessage, example = json!({"error": "invalid configuration: retention_days must be 1..=3650"})),
        (status = 409, description = "`expected_revision` is stale; `current_revision` is the revision to retry against.", body = RevisionConflict, example = json!({"error": "revision_conflict", "current_revision": 7})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_events_domain(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PutEventsDomainRequest>,
) -> Result<Json<EventsDomainChange>, Response> {
    let replacement = EventsSettingsV1 {
        retention_days: body.retention_days,
        dead_letter_retention_days: body.dead_letter_retention_days,
        concurrency: body.concurrency,
    };
    let library = state.library_snapshot().await;
    let outcome = replace_events(
        &library,
        &operator_actor(),
        body.expected_revision,
        &replacement,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    .map_err(events_error)?;
    match outcome {
        EventsReplace::Applied(doc) => {
            let library_id = library_id_of(&library).await?;
            publish_events(state.as_ref(), &doc, &library_id).await;
            Ok(Json(EventsDomainChange::Applied(
                EventsDomainResponse::from_document(&doc),
            )))
        }
        EventsReplace::Replayed { revision } => Ok(Json(EventsDomainChange::Replayed(
            DomainReplayed::new(EVENTS_NAMESPACE, revision),
        ))),
        EventsReplace::Conflict { current_revision } => Err(conflict(current_revision)),
    }
}

/// Applies `events.*` settings keys through compare-and-swap.
///
/// # Errors
///
/// Returns 400 for invalid values and 409 when `expected` revision lost.
pub async fn commit_events_settings(
    state: &AppState,
    updates: &[(String, String)],
) -> Result<(), Response> {
    if updates.is_empty() {
        return Ok(());
    }
    let library = state.library_snapshot().await;
    let current = load_events(&library).await.map_err(events_error)?;
    let mut body = current.body.clone();
    for (key, value) in updates {
        apply_events_key(&mut body, key, value).map_err(|err| {
            tracing::warn!(error = %err, "rejected events settings update");
            StatusCode::BAD_REQUEST.into_response()
        })?;
    }
    if body == current.body {
        return Ok(());
    }
    let outcome = replace_events(
        &library,
        &operator_actor(),
        current.revision,
        &body,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    .map_err(events_error)?;
    match outcome {
        EventsReplace::Applied(doc) => {
            let library_id = library_id_of(&library).await?;
            publish_events(state, &doc, &library_id).await;
            Ok(())
        }
        EventsReplace::Replayed { .. } => Ok(()),
        EventsReplace::Conflict { current_revision } => Err(conflict(current_revision)),
    }
}

/// Applies `cache.*` settings keys to the library's `core.cache` document
/// under compare-and-swap, creating it from the defaults when absent. Each
/// node applies the change at its next heartbeat.
///
/// # Errors
///
/// Returns 400 for an invalid value and 409 when the document kept
/// changing underneath.
pub async fn commit_cache_settings(
    state: &AppState,
    updates: &[(String, String)],
) -> Result<(), Response> {
    if updates.is_empty() {
        return Ok(());
    }
    let library = state.library_snapshot().await;
    bookclerk_control_plane::update_cache_settings(&library, &operator_actor(), |body| {
        for (key, value) in updates {
            body.set(key, value)?;
        }
        Ok(())
    })
    .await
    .map(|_| ())
    .map_err(|err| {
        tracing::warn!(error = %err, "rejected cache settings update");
        events_error(err)
    })
}

/// Copies a committed events document into the live daemon config.
async fn publish_events(
    state: &AppState,
    doc: &bookclerk_control_plane::ConfigurationDocument<EventsSettingsV1>,
    library_id: &str,
) {
    let loaded = LoadedEvents {
        library_id: library_id.to_string(),
        document: doc.clone(),
    };
    publish_loaded(state, &loaded, EventsPublish::Monotonic).await;
}

/// Library id stored beside the secret fingerprint.
async fn library_id_of(library: &LibraryStore) -> Result<String, Response> {
    let row = load_library_row(library).await.map_err(events_error)?;
    row.map(|row| row.library_id).ok_or_else(|| {
        events_error(bookclerk_library::LibraryError::missing(
            EntityKind::LibraryIdentity,
        ))
    })
}

/// Applies one `events.*` settings key onto a typed document.
fn apply_events_key(body: &mut EventsSettingsV1, key: &str, value: &str) -> Result<(), String> {
    match key {
        "events.retention_days" => {
            body.retention_days = value
                .parse()
                .map_err(|_| "events.retention_days must be an integer".to_string())?;
        }
        "events.dead_letter_retention_days" => {
            body.dead_letter_retention_days = value
                .parse()
                .map_err(|_| "events.dead_letter_retention_days must be an integer".to_string())?;
        }
        "events.concurrency" => {
            body.concurrency = value
                .parse()
                .map_err(|_| "events.concurrency must be an integer".to_string())?;
        }
        other => return Err(format!("unsupported events setting key: {other}")),
    }
    body.validate().map_err(|err| err.to_string())
}

/// Where a configuration domain document lives and which revision it is at:
/// the metadata every domain response carries before its settings.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct DomainRevision {
    /// Domain namespace (`core.events` or `core.output`).
    #[schema(example = "core.events")]
    pub namespace: String,
    /// Scope type: `library` for a shared document, `node` for one node's.
    #[schema(example = "library")]
    pub scope_type: String,
    /// Scope id: `singleton` for the library, else the node id.
    #[schema(example = "singleton")]
    pub scope_id: String,
    /// Version of the document's schema, starting at 1.
    #[schema(example = 1)]
    pub schema_version: i64,
    /// Compare-and-swap revision; send it back as `expected_revision`.
    #[schema(example = 12)]
    pub revision: i64,
    /// RFC 3339 time of the last write.
    #[schema(example = "2026-10-28T19:07:00Z")]
    pub updated_at: String,
    /// Audit identity of the last writer.
    #[schema(example = "operator")]
    pub updated_by: String,
}

impl DomainRevision {
    /// The metadata of `doc`, whatever its body.
    fn of<T>(doc: &ConfigurationDocument<T>) -> Self {
        Self {
            namespace: doc.namespace.clone(),
            scope_type: doc.scope_type.clone(),
            scope_id: doc.scope_id.clone(),
            schema_version: doc.schema_version,
            revision: doc.revision,
            updated_at: doc.updated_at.clone(),
            updated_by: doc.updated_by.clone(),
        }
    }
}

/// Body of `GET /api/config/domains/core.events` and of a `PUT` that was
/// applied: the revision metadata, then the `[events]` settings themselves.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct EventsDomainResponse {
    /// Where the document lives and which revision it is at.
    #[serde(flatten)]
    pub revision: DomainRevision,
    /// The settings at that revision.
    #[serde(flatten)]
    pub settings: EventsSettingsV1,
}

impl EventsDomainResponse {
    /// Restates a stored document as the API body.
    fn from_document(doc: &ConfigurationDocument<EventsSettingsV1>) -> Self {
        Self {
            revision: DomainRevision::of(doc),
            settings: doc.body.clone(),
        }
    }
}

/// Body of a `PUT` to a configuration domain whose write committed but
/// could not be read back as the current document: another write landed
/// between the commit and the read-back, so only the committed revision is
/// reported (the library also returns it when a request id is replayed).
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct DomainReplayed {
    /// Domain namespace (`core.events` or `core.output`).
    #[schema(example = "core.events")]
    pub namespace: String,
    /// Always `true`: the write was a replay.
    #[schema(example = true)]
    pub replayed: bool,
    /// Revision the earlier write produced.
    #[schema(example = 12)]
    pub revision: i64,
}

impl DomainReplayed {
    /// A replay note for `namespace` at `revision`.
    pub fn new(namespace: &str, revision: i64) -> Self {
        Self {
            namespace: namespace.to_string(),
            replayed: true,
            revision,
        }
    }
}

/// Body of `PUT /api/config/domains/core.events`: the settings after the
/// change, or a replay note.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum EventsDomainChange {
    /// The change was written; these are the settings now.
    Applied(EventsDomainResponse),
    /// The write committed; another write landed before the read-back.
    Replayed(DomainReplayed),
}

/// Body of a `409 Conflict` from a compare-and-swap write whose
/// `expected_revision` lost to a newer revision.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RevisionConflict {
    /// Always `revision_conflict`.
    #[schema(example = "revision_conflict")]
    pub error: &'static str,
    /// The revision to read and retry against.
    #[schema(example = 13)]
    pub current_revision: i64,
}

/// One `core.output` read tied to the library that stored it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedOutput {
    /// `library_identity.library_id` read with the document.
    pub library_id: String,
    /// Typed document and revision.
    pub document: ConfigurationDocument<OutputSettingsV1>,
}

/// Reads `core.output` and the library id that owns it.
///
/// # Errors
///
/// Returns an error when the library row or the document cannot be read. The
/// in-memory config is left unchanged.
pub async fn load_output_publication(library: &LibraryStore) -> anyhow::Result<LoadedOutput> {
    let row = load_library_row(library)
        .await?
        .ok_or_else(|| anyhow::anyhow!("library identity is not initialized"))?;
    let document = load_output(library).await?;
    Ok(LoadedOutput {
        library_id: row.library_id,
        document,
    })
}

/// Applies `loaded` onto `config` when `mode` allows it, under the same
/// monotonic, per-library rule as [`install_events`].
pub(crate) fn install_output(
    config: &mut bookclerk_config::Config,
    loaded: &LoadedOutput,
    mode: EventsPublish,
) -> bool {
    if mode == EventsPublish::Monotonic {
        if let Some(current) = config.output_authority.as_deref() {
            if current != loaded.library_id {
                return false;
            }
            if config
                .output_revision
                .is_some_and(|revision| loaded.document.revision <= revision)
            {
                return false;
            }
        }
    }
    overlay_output(config, &loaded.document, &loaded.library_id);
    true
}

/// Merges a freshly read output document into `candidate` without
/// regressing `live` (see [`finish_reload_events`]).
///
/// `candidate.output.in_progress` is host-local bootstrap from the reloaded
/// `config.toml` and is kept.
pub fn finish_reload_output(
    live: &bookclerk_config::Config,
    candidate: &mut bookclerk_config::Config,
    fresh: &LoadedOutput,
    database_swap: bool,
) {
    let in_progress = candidate.output.in_progress.clone();
    candidate.output = live.output.clone();
    candidate.output.in_progress = in_progress;
    candidate.output_revision = live.output_revision;
    candidate.output_authority = live.output_authority.clone();
    let mode = if database_swap
        || live
            .output_authority
            .as_deref()
            .is_some_and(|id| id != fresh.library_id)
    {
        EventsPublish::DatabaseSwap
    } else {
        EventsPublish::Monotonic
    };
    install_output(candidate, fresh, mode);
}

/// Publishes `loaded` under the config write lock.
pub async fn publish_loaded_output(
    state: &AppState,
    loaded: &LoadedOutput,
    mode: EventsPublish,
) -> bool {
    let mut config = state.config.write().await;
    let applied = install_output(&mut config, loaded, mode);
    if applied {
        tracing::info!(
            revision = loaded.document.revision,
            library_id = %loaded.library_id,
            "applied core.output from the database"
        );
    }
    applied
}

/// Applies a newer library output document onto the live config.
///
/// # Errors
///
/// Returns an error when the document cannot be read. The in-memory config is
/// left unchanged.
pub async fn reconcile_output(state: &AppState) -> anyhow::Result<()> {
    let library = state.library_snapshot().await;
    let loaded = load_output_publication(&library).await?;
    publish_loaded_output(state, &loaded, EventsPublish::Monotonic).await;
    Ok(())
}

/// JSON body for `PUT /api/config/domains/core.output`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutOutputDomainRequest {
    /// Revision the caller read. A mismatch is a conflict.
    #[schema(example = 12)]
    pub expected_revision: i64,
    /// Complete replacement document (schema version 1).
    pub document: OutputSettingsV1,
}

/// `GET /api/config/domains/core.output`.
#[utoipa::path(
    get,
    path = "/api/config/domains/core.output",
    responses(
        (status = 200, description = "The `core.output` settings.", body = OutputDomainResponse),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_output_domain(
    State(state): State<Arc<AppState>>,
) -> Result<Json<OutputDomainResponse>, Response> {
    let library = state.library_snapshot().await;
    let doc = load_output(&library).await.map_err(events_error)?;
    Ok(Json(OutputDomainResponse::from_document(&doc)))
}

/// `PUT /api/config/domains/core.output`.
#[utoipa::path(
    put,
    path = "/api/config/domains/core.output",
    request_body = PutOutputDomainRequest,
    responses(
        (status = 200, description = "The settings after the change, or a `replayed: true` note with the committed revision when another write landed between this one and its read-back.", body = OutputDomainChange),
        (status = 400, description = "The body is invalid, or a key or value is not an output setting.", body = ErrorMessage, example = json!({"error": "invalid configuration: cover_size must be `native` or a pixel size 1..=10000"})),
        (status = 409, description = "`expected_revision` is stale; `current_revision` is the revision to retry against.", body = RevisionConflict, example = json!({"error": "revision_conflict", "current_revision": 7})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_output_domain(
    State(state): State<Arc<AppState>>,
    Json(body): Json<PutOutputDomainRequest>,
) -> Result<Json<OutputDomainChange>, Response> {
    let library = state.library_snapshot().await;
    let outcome = replace_output(
        &library,
        &operator_actor(),
        body.expected_revision,
        &body.document,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    .map_err(events_error)?;
    match outcome {
        OutputReplace::Applied(doc) => {
            let library_id = library_id_of(&library).await?;
            publish_output(state.as_ref(), &doc, &library_id).await;
            Ok(Json(OutputDomainChange::Applied(Box::new(
                OutputDomainResponse::from_document(&doc),
            ))))
        }
        OutputReplace::Replayed { revision } => Ok(Json(OutputDomainChange::Replayed(
            DomainReplayed::new(bookclerk_control_plane::OUTPUT_NAMESPACE, revision),
        ))),
        OutputReplace::Conflict { current_revision } => Err(conflict(current_revision)),
    }
}

/// Applies `output.*` settings keys to `core.output` through compare-and-swap.
///
/// Every key is applied to one copy of the current document, which is then
/// validated and written as a single revision.
///
/// `expected_revision` is the revision the caller read. When it is given and
/// the stored document has moved on, nothing is written and the call is a
/// conflict, so a stale editor cannot overwrite a concurrent change.
///
/// # Errors
///
/// Returns 400 for unknown keys or invalid values and 409 when
/// `expected_revision` is stale or the revision lost to a concurrent write.
pub async fn commit_output_settings(
    state: &AppState,
    updates: &[(String, String)],
    expected_revision: Option<i64>,
) -> Result<(), Response> {
    if updates.is_empty() {
        return Ok(());
    }
    let library = state.library_snapshot().await;
    let current = load_output(&library).await.map_err(events_error)?;
    if expected_revision.is_some_and(|expected| expected != current.revision) {
        return Err(conflict(current.revision));
    }
    let mut body = current.body.clone();
    for (key, value) in updates {
        body.set(key, value).map_err(|err| {
            tracing::warn!(%key, error = %err, "rejected output settings update");
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response()
        })?;
    }
    if body == current.body {
        return Ok(());
    }
    let outcome = replace_output(
        &library,
        &operator_actor(),
        current.revision,
        &body,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    .map_err(events_error)?;
    match outcome {
        OutputReplace::Applied(doc) => {
            let library_id = library_id_of(&library).await?;
            publish_output(state, &doc, &library_id).await;
            Ok(())
        }
        OutputReplace::Replayed { .. } => Ok(()),
        OutputReplace::Conflict { current_revision } => Err(conflict(current_revision)),
    }
}

/// Copies a committed output document into the live daemon config.
async fn publish_output(
    state: &AppState,
    doc: &ConfigurationDocument<OutputSettingsV1>,
    library_id: &str,
) {
    let loaded = LoadedOutput {
        library_id: library_id.to_string(),
        document: doc.clone(),
    };
    publish_loaded_output(state, &loaded, EventsPublish::Monotonic).await;
}

/// Body of `GET /api/config/domains/core.output` and of a `PUT` that was
/// applied: the revision metadata and the `[output]` document.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct OutputDomainResponse {
    /// Where the document lives and which revision it is at.
    #[serde(flatten)]
    pub revision: DomainRevision,
    /// The settings at that revision (schema version 1).
    pub document: OutputSettingsV1,
}

impl OutputDomainResponse {
    /// Restates a stored document as the API body.
    fn from_document(doc: &ConfigurationDocument<OutputSettingsV1>) -> Self {
        Self {
            revision: DomainRevision::of(doc),
            document: doc.body.clone(),
        }
    }
}

/// Body of `PUT /api/config/domains/core.output`: the settings after the
/// change, or a replay note.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
pub enum OutputDomainChange {
    /// The change was written; these are the settings now (boxed: the
    /// output document is far larger than a replay note).
    Applied(Box<OutputDomainResponse>),
    /// The write committed; another write landed before the read-back.
    Replayed(DomainReplayed),
}

/// Re-reads local plugin deployments on each `deployment.changed` or
/// `configuration.changed` delivery on this node's queue, plus a slow
/// backstop pass, until the process stops.
pub fn spawn_deployment_reconciler(state: Arc<AppState>) {
    crate::node_queue::spawn_woken_loop(
        "deployment_reconciler",
        state,
        crate::node_queue::deployment_wait,
        |state| async move {
            if let Err(err) = reconcile_deployments(&state).await {
                tracing::warn!(error = %err, "plugin deployment reconcile failed");
            }
        },
    );
}

/// Reconciles this node's deployments: installs, spawns, respawns, and
/// retires guests until the live registries match `plugin_deployments`.
///
/// One pass runs at a time; the periodic tick and an on-demand pass after a
/// config reload queue behind each other.
pub async fn reconcile_deployments(state: &AppState) -> anyhow::Result<()> {
    let runtime = state.deployment_runtime();
    let _pass = runtime.reconcile_lock().lock().await;
    let config = state.config.read().await.clone();
    let store = state.library.read().await.clone();
    let node = bookclerk_control_plane::load_or_create_node_identity(&config.paths().files_dir)?;
    let packages = bookclerk_plugin_host::load_authorized_local_packages(&config.paths().files_dir)
        .map_err(|err| anyhow::anyhow!(err))?;
    let snapshot = bookclerk_plugin_host::reconcile_deployment_catalog(
        &store,
        &config,
        &node.node_id,
        &packages,
        runtime.as_ref(),
    )
    .await?;
    crate::event_worker::deployment_reconciled(state, snapshot).await;
    Ok(())
}

/// This node's view of one deployment row, with its latest observation.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct PluginDeploymentView {
    /// Deployment row id.
    #[schema(example = "8c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    pub deployment_id: String,
    /// Node the row targets.
    #[schema(example = "node-7f3a9c")]
    pub node_id: String,
    /// What the row asks the node to do: `present` / `absent` from an
    /// operator, `placed` / `unplaced` from the scheduler.
    #[schema(example = "present")]
    pub desired: bookclerk_control_plane::DesiredState,
    /// Compare-and-swap revision of the desired row.
    #[schema(example = 3)]
    pub revision: i64,
    /// Latest observation status from that node, when it reported one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "healthy")]
    pub status: Option<String>,
    /// Observation detail (error text, redacted).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "")]
    pub detail: Option<String>,
    /// Document revision the running guest applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 5)]
    pub applied_config_revision: Option<i64>,
    /// RFC 3339 time of the observation.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-10-28T19:07:00Z")]
    pub observed_at: Option<String>,
}

/// Instance document as the API renders it: values and secret *names* only.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct InstanceConfigView {
    /// Compare-and-swap revision.
    #[schema(example = 5)]
    pub revision: i64,
    /// Scalar settings the operator wrote.
    #[schema(example = json!({"root": "/srv/audiobooks", "multi_destination": "sync_missing"}))]
    pub settings: std::collections::BTreeMap<String, bookclerk_control_plane::SettingValue>,
    /// Secret refs; ciphertext stays in `encrypted_secrets`.
    pub secret_refs: Vec<bookclerk_control_plane::InstanceSecretRefV1>,
}

/// Scheduler placement of one instance: the operator's intent and the last
/// pass's result.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct PlacementView {
    /// Nodes that should run the instance.
    #[schema(schema_with = crate::openapi::replicas_schema)]
    pub replicas: bookclerk_control_plane::Replicas,
    /// Label constraints every chosen node must satisfy.
    #[schema(example = json!(["target=linux-x64-gnu", "!drain"]))]
    pub constraints: Vec<String>,
    /// Compare-and-swap revision of the intent.
    #[schema(example = 2)]
    pub revision: i64,
    /// Replicas the last scheduler pass placed.
    #[schema(example = 1)]
    pub placed: u32,
    /// Why fewer than requested are placed; empty when satisfied.
    #[schema(example = "")]
    pub detail: String,
    /// RFC 3339 time the scheduler last changed the status.
    #[schema(example = "2026-10-28T19:07:00Z")]
    pub scheduled_at: String,
    /// RFC 3339 time of the last intent write.
    #[schema(example = "2026-10-28T19:05:00Z")]
    pub updated_at: String,
}

impl From<bookclerk_control_plane::PluginPlacement> for PlacementView {
    fn from(p: bookclerk_control_plane::PluginPlacement) -> Self {
        Self {
            replicas: p.spec.replicas,
            constraints: p.spec.constraints,
            revision: p.revision,
            placed: p.placed,
            detail: p.detail,
            scheduled_at: p.scheduled_at,
            updated_at: p.updated_at,
        }
    }
}

/// One plugin instance with its schema, document, and deployments.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceView {
    /// Instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    pub plugin_instance_id: String,
    /// Canonical plugin key.
    #[schema(example = "local")]
    pub plugin_key: String,
    /// Manifest id recorded with the pinned schema (display alias).
    #[schema(example = "local")]
    pub alias: String,
    /// Operator-facing name; empty for the default instance.
    #[schema(example = "")]
    pub display_name: String,
    /// True when a bare plugin key or alias routes to this instance.
    #[schema(example = true)]
    pub is_default: bool,
    /// RFC 3339 creation time.
    #[schema(example = "2026-10-01T08:00:00Z")]
    pub created_at: String,
    /// Declared settings from the pinned schema.
    #[schema(value_type = Vec<crate::openapi::SettingSpecDoc>)]
    pub schema: Vec<bookclerk_plugin_abi::SettingSpec>,
    /// Families the pinned plugin version provides (`output` for storage,
    /// `source` for a storefront, and so on); empty until a node pins the
    /// plugin. Only an instance of an `output` plugin can be a drop folder
    /// or take a destination filter.
    #[schema(example = json!(["output"]))]
    pub families: Vec<String>,
    /// Current document, when the instance has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<InstanceConfigView>,
    /// Deployment rows across nodes.
    pub deployments: Vec<PluginDeploymentView>,
    /// Scheduler placement; absent when the instance is hand-managed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<PlacementView>,
    /// How outside changes at this destination are followed; absent until
    /// a storage instance's first sync pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_sync: Option<StorageSyncView>,
}

/// The state of a destination's change feed, as the API reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StorageFeedState {
    /// No change feed; scheduled listings alone notice outside changes.
    Off,
    /// The feed answered and missed nothing; listings run once a day.
    Healthy,
    /// The feed may have missed changes; a listing runs at once.
    Gap,
    /// Reading the feed failed; listings cover it until it answers again.
    Failing,
}

impl From<bookclerk_library::FeedState> for StorageFeedState {
    fn from(state: bookclerk_library::FeedState) -> Self {
        use bookclerk_library::FeedState;
        match state {
            FeedState::Off => Self::Off,
            FeedState::Healthy => Self::Healthy,
            FeedState::Gap => Self::Gap,
            FeedState::Failing => Self::Failing,
        }
    }
}

/// How a destination notices changes made outside Bookclerk: its change
/// feed's state and its listings (storage destinations ADR, decision 5).
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct StorageSyncView {
    /// The change feed's state: `off` (no feed; listings alone), `healthy`,
    /// `gap` (the feed may have missed changes; a listing runs at once) or
    /// `failing` (reading the feed failed; listings cover it).
    pub feed_state: StorageFeedState,
    /// The last feed failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "the notification queue refused the request: access denied")]
    pub feed_error: Option<String>,
    /// RFC 3339 time the feed was last read.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-20T21:00:00Z")]
    pub feed_checked_at: Option<String>,
    /// RFC 3339 time the last listing finished.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-20T18:00:00Z")]
    pub listed_at: Option<String>,
    /// RFC 3339 time the next scheduled listing is due.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-21T00:00:00Z")]
    pub next_listing_at: Option<String>,
    /// True while a listing is in progress (it continues on the next
    /// pass).
    #[schema(example = false)]
    pub listing_in_progress: bool,
    /// Why the last listing failed or its removals were held back.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "the listing missed 412 of 1832 known files; removals were not applied")]
    pub listing_error: Option<String>,
    /// Files the destination held after the last listing or feed page.
    #[schema(example = 1832)]
    pub objects: u64,
}

impl From<&bookclerk_library::DestinationFeed> for StorageSyncView {
    fn from(feed: &bookclerk_library::DestinationFeed) -> Self {
        let time = |at: Option<chrono::DateTime<chrono::Utc>>| {
            at.map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        };
        Self {
            feed_state: feed.feed_state.into(),
            feed_error: feed.feed_error.clone(),
            feed_checked_at: time(feed.feed_checked_at),
            listed_at: time(feed.listed_at),
            next_listing_at: time(feed.next_listing_at),
            listing_in_progress: feed.listing_seq.is_some(),
            listing_error: feed.listing_error.clone(),
            objects: feed.objects,
        }
    }
}

/// Every plugin instance joined with its pinned schema, document, and
/// deployments. `node_id` selects whose observation each deployment carries.
///
/// # Errors
///
/// Returns an error when a control-plane read fails.
pub async fn list_plugin_instance_views(
    library: &LibraryStore,
    node_id: &str,
) -> bookclerk_library::Result<Vec<PluginInstanceView>> {
    use bookclerk_control_plane::{
        default_instance_for_key, list_all_plugin_instances, list_deployments_for_instance,
        list_plugin_placements, list_plugin_schemas, load_instance_config, load_observation,
    };
    let mut placements: std::collections::HashMap<String, PlacementView> =
        list_plugin_placements(library)
            .await?
            .into_iter()
            .map(|p| (p.plugin_instance_id.to_string(), PlacementView::from(p)))
            .collect();
    let schemas: std::collections::HashMap<String, bookclerk_control_plane::PinnedPluginSchema> =
        list_plugin_schemas(library)
            .await?
            .into_iter()
            .map(|schema| (schema.plugin_key.clone(), schema))
            .collect();
    let mut feeds: std::collections::HashMap<String, StorageSyncView> = library
        .destination_feeds()
        .await?
        .iter()
        .map(|feed| (feed.destination.clone(), StorageSyncView::from(feed)))
        .collect();
    let mut defaults: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut views = Vec::new();
    for instance in list_all_plugin_instances(library).await? {
        if !defaults.contains_key(&instance.plugin_key) {
            if let Some(default) = default_instance_for_key(library, &instance.plugin_key).await? {
                defaults.insert(instance.plugin_key.clone(), default.id.to_string());
            }
        }
        let pinned = schemas.get(&instance.plugin_key);
        let config = match load_instance_config(library, &instance.id).await {
            Ok(document) => Some(InstanceConfigView {
                revision: document.revision,
                settings: document.body.settings,
                secret_refs: document.body.secret_refs,
            }),
            Err(bookclerk_library::LibraryError::NotFound(_)) => None,
            Err(err) => return Err(err),
        };
        let mut deployments = Vec::new();
        for deployment in list_deployments_for_instance(library, &instance.id).await? {
            let observation = if deployment.node_id == node_id {
                load_observation(library, &deployment.deployment_id, node_id).await?
            } else {
                load_observation(library, &deployment.deployment_id, &deployment.node_id).await?
            };
            deployments.push(PluginDeploymentView {
                deployment_id: deployment.deployment_id,
                node_id: deployment.node_id,
                desired: deployment.desired,
                revision: deployment.revision,
                status: observation.as_ref().map(|o| o.status.as_str().to_string()),
                detail: observation
                    .as_ref()
                    .map(|o| o.detail.clone())
                    .filter(|d| !d.is_empty()),
                applied_config_revision: observation
                    .as_ref()
                    .and_then(|o| o.applied_config_revision),
                observed_at: observation.as_ref().map(|o| o.observed_at.clone()),
            });
        }
        views.push(PluginInstanceView {
            plugin_instance_id: instance.id.to_string(),
            plugin_key: instance.plugin_key.clone(),
            alias: pinned
                .map(|schema| schema.manifest_id.clone())
                .unwrap_or_default(),
            display_name: instance.display_name.clone(),
            is_default: defaults
                .get(&instance.plugin_key)
                .is_some_and(|id| *id == instance.id.as_str()),
            created_at: instance.created_at.clone(),
            schema: pinned
                .map(|schema| schema.schema.settings.clone())
                .unwrap_or_default(),
            families: pinned
                .map(|schema| {
                    schema
                        .families
                        .iter()
                        .map(|family| family.as_str().to_string())
                        .collect()
                })
                .unwrap_or_default(),
            config,
            deployments,
            placement: placements.remove(instance.id.as_str()),
            storage_sync: feeds.remove(instance.id.as_str()),
        });
    }
    Ok(views)
}

/// This node's id from `node-identity.json`.
fn this_node_id(config: &bookclerk_config::Config) -> Result<String, Response> {
    bookclerk_control_plane::load_or_create_node_identity(&config.paths().files_dir)
        .map(|node| node.node_id)
        .map_err(events_error)
}

/// `GET /api/config/plugin-instances` body: every instance as this node
/// sees it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstancesResponse {
    /// Id of the node that answered; its deployments carry its own
    /// observations.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// Every plugin instance in the library.
    instances: Vec<PluginInstanceView>,
}

/// `GET /api/config/plugin-instances`.
#[utoipa::path(
    get,
    path = "/api/config/plugin-instances",
    responses(
        (status = 200, description = "Every plugin instance with its deployments.", body = PluginInstancesResponse),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_plugin_instances(
    State(state): State<Arc<AppState>>,
) -> Result<Json<PluginInstancesResponse>, Response> {
    let cfg = state.config.read().await.clone();
    let node_id = this_node_id(&cfg)?;
    let library = state.library_snapshot().await;
    let instances = list_plugin_instance_views(&library, &node_id)
        .await
        .map_err(events_error)?;
    Ok(Json(PluginInstancesResponse { node_id, instances }))
}

/// `POST /api/config/plugin-instances` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct CreatePluginInstance {
    /// Canonical plugin key; the plugin must have a pinned schema.
    #[schema(example = "platform:bookclerk/bookclerk-plugin-source-libro#libro")]
    plugin_key: String,
    /// Operator-facing name.
    #[serde(default)]
    #[schema(example = "Libro.fm (household)")]
    display_name: String,
    /// Make the instance local to this node (H-2): it deploys only there
    /// and is never placed by the scheduler.
    #[serde(default)]
    #[schema(example = "2b7e1c4d-9f3a-4e8b-a6c5-0d1e2f3a4b5c")]
    node_id: Option<String>,
}

/// `POST /api/config/plugin-instances` body: the instance that was created.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceCreated {
    /// Id of the new instance.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Canonical plugin key the instance belongs to.
    #[schema(example = "s3")]
    plugin_key: String,
    /// Operator-facing name, trimmed.
    #[schema(example = "Archive bucket")]
    display_name: String,
    /// Node the instance is local to; `null` for a library-wide instance.
    #[schema(example = "node-7f3a9c")]
    owner_node_id: Option<String>,
}

/// `POST /api/config/plugin-instances`: a second (non-default) instance of
/// a plugin, with an empty document so schema defaults apply. With
/// `node_id`, the instance is local to that node.
#[utoipa::path(
    post,
    path = "/api/config/plugin-instances",
    request_body = CreatePluginInstance,
    responses(
        (status = 200, description = "The new instance.", body = PluginInstanceCreated),
        (status = 400, description = "The body is invalid.", body = ErrorMessage, example = json!({"error": "invalid plugin instance: display_name must be at most 64 bytes without control characters"})),
        (status = 404, description = "No such plugin, or it has no pinned schema.", body = ErrorMessage, example = json!({"error": "settings schema of plugin source-libro not found"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_plugin_instance(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreatePluginInstance>,
) -> Result<Json<PluginInstanceCreated>, Response> {
    use bookclerk_control_plane::{
        create_node_local_instance, create_plugin_instance, import_instance_config_if_absent,
        require_plugin_schema, PluginInstanceConfigV1,
    };
    let library = state.library_snapshot().await;
    let pinned = require_plugin_schema(&library, body.plugin_key.trim())
        .await
        .map_err(events_error)?;
    let name = body.display_name.trim();
    let instance = match body.node_id.as_deref().map(str::trim) {
        Some(node) => {
            create_node_local_instance(&library, &operator_actor(), &pinned.plugin_key, node, name)
                .await
        }
        None => create_plugin_instance(&library, &operator_actor(), &pinned.plugin_key, name).await,
    }
    .map_err(events_error)?;
    import_instance_config_if_absent(
        &library,
        &operator_actor(),
        &instance.id,
        &pinned.schema,
        &PluginInstanceConfigV1::empty(),
        &format!("seed-instance-config-{}", instance.id),
    )
    .await
    .map_err(events_error)?;
    Ok(Json(PluginInstanceCreated {
        plugin_instance_id: instance.id.to_string(),
        plugin_key: instance.plugin_key,
        display_name: instance.display_name,
        owner_node_id: instance.owner_node_id,
    }))
}

/// `DELETE /api/config/plugin-instances/{id}` body.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceDeleted {
    /// Id of the instance that was removed.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Always true: removing an instance that is already gone answers the
    /// same way.
    #[schema(example = true)]
    deleted: bool,
}

/// `DELETE /api/config/plugin-instances/{id}`: removes an instance that has
/// no deployment left.
#[utoipa::path(
    delete,
    path = "/api/config/plugin-instances/{id}",
    params(("id" = String, Path, description = "Plugin instance id.")),
    responses(
        (status = 200, description = "The instance was removed.", body = PluginInstanceDeleted),
        (status = 400, description = "The id is not a plugin instance id.", body = ErrorMessage, example = json!({"error": "invalid plugin instance id: expected a UUID"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "The instance is a default or still deployed.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b still has deployments; set them absent and remove them first"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn delete_plugin_instance_route(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<PluginInstanceDeleted>, Response> {
    use bookclerk_control_plane::{delete_plugin_instance, PluginInstanceId};
    let instance_id = PluginInstanceId::parse(&id).map_err(events_error)?;
    let library = state.library_snapshot().await;
    delete_plugin_instance(&library, &operator_actor(), &instance_id)
        .await
        .map_err(events_error)?;
    Ok(Json(PluginInstanceDeleted {
        plugin_instance_id: instance_id.to_string(),
        deleted: true,
    }))
}

/// `GET /api/config/plugin-instances/{id}/config` body: the stored document
/// and the configuration the guest receives.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceConfigResponse {
    /// Instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Canonical plugin key.
    #[schema(example = "local")]
    plugin_key: String,
    /// Compare-and-swap revision of the document.
    #[schema(example = 5)]
    revision: i64,
    /// Scalar settings the operator wrote.
    #[schema(example = json!({"root": "/srv/audiobooks"}))]
    settings: std::collections::BTreeMap<String, bookclerk_control_plane::SettingValue>,
    /// Secret refs; ciphertext stays in `encrypted_secrets`.
    secret_refs: Vec<bookclerk_control_plane::InstanceSecretRefV1>,
    /// Settings as the guest sees them: schema defaults overlaid with the
    /// stored values. Empty when the plugin has no pinned schema.
    #[schema(example = json!({"root": "/srv/audiobooks", "multi_destination": "sync_missing"}))]
    effective: std::collections::BTreeMap<String, serde_json::Value>,
    /// Declared settings from the pinned schema; empty when there is none.
    #[schema(value_type = Vec<crate::openapi::SettingSpecDoc>)]
    schema: Vec<bookclerk_plugin_abi::SettingSpec>,
}

/// `GET /api/config/plugin-instances/{id}/config`.
#[utoipa::path(
    get,
    path = "/api/config/plugin-instances/{id}/config",
    params(("id" = String, Path, description = "Plugin instance id.")),
    responses(
        (status = 200, description = "The instance's settings document (secrets as names only).", body = PluginInstanceConfigResponse),
        (status = 400, description = "The id is not a plugin instance id.", body = ErrorMessage, example = json!({"error": "invalid plugin instance id: expected a UUID"})),
        (status = 404, description = "No such instance, or it has no document yet.", body = ErrorMessage, example = json!({"error": "configuration of plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_plugin_instance_config(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<PluginInstanceConfigResponse>, Response> {
    use bookclerk_control_plane::{
        load_instance_config, load_plugin_instance, load_plugin_schema, PluginInstanceId,
    };
    let instance_id = PluginInstanceId::parse(&id).map_err(events_error)?;
    let library = state.library_snapshot().await;
    let instance = load_plugin_instance(&library, &instance_id)
        .await
        .map_err(events_error)?
        .ok_or_else(|| {
            events_error(bookclerk_library::LibraryError::not_found(
                EntityKind::PluginInstance,
                &instance_id,
            ))
        })?;
    let document = load_instance_config(&library, &instance_id)
        .await
        .map_err(events_error)?;
    let schema = load_plugin_schema(&library, &instance.plugin_key)
        .await
        .map_err(events_error)?;
    let effective = schema
        .as_ref()
        .map(|pinned| {
            let settings: std::collections::BTreeMap<String, serde_json::Value> = document
                .body
                .settings
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        bookclerk_control_plane::SettingValue::to_json(value),
                    )
                })
                .collect();
            pinned.schema.effective_config(&settings).config
        })
        .unwrap_or_default();
    Ok(Json(PluginInstanceConfigResponse {
        plugin_instance_id: instance_id.to_string(),
        plugin_key: instance.plugin_key,
        revision: document.revision,
        settings: document.body.settings,
        secret_refs: document.body.secret_refs,
        effective,
        schema: schema
            .map(|pinned| pinned.schema.settings)
            .unwrap_or_default(),
    }))
}

/// `PUT /api/config/plugin-instances/{id}/config` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutPluginInstanceConfig {
    /// Revision the caller last observed.
    #[schema(example = 4)]
    expected_revision: i64,
    /// Scalar settings. Secret values are not accepted here.
    #[serde(default)]
    #[schema(example = json!({"container": "m4b"}))]
    settings: std::collections::BTreeMap<String, bookclerk_control_plane::SettingValue>,
    /// Secret refs to keep. Omitted refs are dropped from the document; the
    /// ciphertext stays sealed until the secret is overwritten.
    #[serde(default)]
    #[schema(value_type = Vec<Object>)]
    #[schema(example = json!([{"key": "password", "name": "password"}]))]
    secret_refs: Vec<bookclerk_control_plane::InstanceSecretRefV1>,
    /// Secret values to seal, keyed by the declared `secret` setting. Each
    /// is sealed into `encrypted_secrets` and referenced from the document;
    /// the plaintext is never stored in the document or echoed back.
    #[serde(default)]
    #[schema(example = json!({"password": "correct horse battery staple"}))]
    secrets: std::collections::BTreeMap<String, String>,
}

/// `PUT /api/config/plugin-instances/{id}/config` body: the document after
/// the write.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceConfigChanged {
    /// Instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Revision after the write; unchanged when the same write was
    /// replayed.
    #[schema(example = 6)]
    revision: i64,
    /// Scalar settings now stored.
    #[schema(example = json!({"root": "/srv/audiobooks"}))]
    settings: std::collections::BTreeMap<String, bookclerk_control_plane::SettingValue>,
    /// Secret refs now stored, the newly sealed secrets included.
    secret_refs: Vec<bookclerk_control_plane::InstanceSecretRefV1>,
}

/// `PUT /api/config/plugin-instances/{id}/config`.
///
/// Operator principal only. The route is mounted on the operator router.
/// The document is validated against the plugin's pinned schema, so this
/// node does not need the guest installed.
#[utoipa::path(
    put,
    path = "/api/config/plugin-instances/{id}/config",
    params(("id" = String, Path, description = "Plugin instance id.")),
    request_body = PutPluginInstanceConfig,
    responses(
        (status = 200, description = "The document after the change.", body = PluginInstanceConfigChanged),
        (status = 400, description = "The body is invalid, or a value does not fit the pinned schema.", body = ErrorMessage, example = json!({"error": "invalid configuration: secret `api_token` is empty"})),
        (status = 404, description = "No such instance, or its plugin has no pinned schema.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "`expected_revision` is not the current revision.", body = RevisionConflict, example = json!({"error": "revision_conflict", "current_revision": 7})),
        (status = 500, description = "The configuration could not be read or written. The document and its secrets are saved together or not at all.", body = ErrorMessage, example = json!({"error": "database error: disk I/O error"})),
    ),
)]
pub async fn put_plugin_instance_config(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<PutPluginInstanceConfig>,
) -> Result<Json<PluginInstanceConfigChanged>, Response> {
    use bookclerk_control_plane::{
        load_instance_config, load_plugin_instance, require_plugin_schema, set_secret_ref,
        InstanceSecretValue, PluginInstanceConfigV1, PluginInstanceId,
    };
    let instance_id = PluginInstanceId::parse(&id).map_err(events_error)?;
    let library = state.library_snapshot().await;
    let instance = load_plugin_instance(&library, &instance_id)
        .await
        .map_err(events_error)?
        .ok_or_else(|| {
            events_error(bookclerk_library::LibraryError::not_found(
                EntityKind::PluginInstance,
                &instance_id,
            ))
        })?;
    let pinned = require_plugin_schema(&library, &instance.plugin_key)
        .await
        .map_err(events_error)?;
    let mut document = PluginInstanceConfigV1 {
        settings: body.settings,
        secret_refs: body.secret_refs,
    };
    for (key, plaintext) in &body.secrets {
        pinned.schema.check_secret_key(key).map_err(|err| {
            events_error(bookclerk_library::LibraryError::Invalid(format!(
                "invalid configuration: {err}"
            )))
        })?;
        if plaintext.is_empty() {
            return Err(events_error(bookclerk_library::LibraryError::Invalid(
                format!("invalid configuration: secret `{key}` is empty"),
            )));
        }
        set_secret_ref(&mut document, key);
    }
    document.validate(&pinned.schema).map_err(events_error)?;
    let secrets: Vec<InstanceSecretValue<'_>> = body
        .secrets
        .iter()
        .map(|(name, plaintext)| InstanceSecretValue { name, plaintext })
        .collect();
    write_plugin_instance_config(
        &library,
        &instance,
        &pinned.schema,
        body.expected_revision,
        &document,
        &secrets,
    )
    .await?;
    let doc = load_instance_config(&library, &instance_id)
        .await
        .map_err(events_error)?;
    Ok(Json(PluginInstanceConfigChanged {
        plugin_instance_id: instance_id.to_string(),
        revision: doc.revision,
        settings: doc.body.settings,
        secret_refs: doc.body.secret_refs,
    }))
}

/// Writes an instance document and its new secret values as one change, so a
/// refused write leaves the stored secrets as they were.
///
/// # Errors
///
/// The `409` response when `expected_revision` is not current, and the
/// response for a refused or failed write.
async fn write_plugin_instance_config(
    library: &bookclerk_library::LibraryStore,
    instance: &bookclerk_control_plane::PluginInstance,
    schema: &bookclerk_plugin_abi::SettingsSchema,
    expected_revision: i64,
    document: &bookclerk_control_plane::PluginInstanceConfigV1,
    secrets: &[bookclerk_control_plane::InstanceSecretValue<'_>],
) -> Result<(), Response> {
    use bookclerk_control_plane::InstanceConfigReplace;
    let outcome = bookclerk_control_plane::replace_instance_config_and_secrets(
        library,
        &operator_actor(),
        &instance.plugin_key,
        bookclerk_control_plane::InstanceConfigWrite {
            instance_id: &instance.id,
            schema,
            expected_revision,
            body: document,
            operation_id: &uuid::Uuid::new_v4().to_string(),
        },
        secrets,
    )
    .await
    .map_err(events_error)?;
    match outcome {
        InstanceConfigReplace::Applied(_) | InstanceConfigReplace::Replayed { .. } => Ok(()),
        InstanceConfigReplace::Conflict { current_revision } => Err(conflict(current_revision)),
    }
}

/// The grant an operator gives a guided setup run.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProvisionGrantBody {
    /// An API token the operator created at the provider. It is used for
    /// this one run and never stored, logged or echoed back.
    ApiToken {
        /// The token text.
        #[schema(example = "q9W2...redacted")]
        token: String,
    },
}

impl std::fmt::Debug for ProvisionGrantBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ApiToken { .. } => f.write_str("ApiToken(<redacted>)"),
        }
    }
}

impl ProvisionGrantBody {
    /// The checked token.
    ///
    /// # Errors
    ///
    /// The `400` response for an empty, long or malformed token.
    fn token(&self) -> Result<bookclerk_plugin_host::ProvisionToken, Response> {
        match self {
            Self::ApiToken { token } => bookclerk_plugin_host::ProvisionToken::parse(token)
                .map_err(|reason| bad_request(format!("invalid token: {reason}"))),
        }
    }
}

/// `POST /api/config/plugin-instances/{id}/provision` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProvisionPluginInstance {
    /// Revision the caller last observed; the run is refused before it
    /// starts when it is not current.
    #[schema(example = 2)]
    expected_revision: i64,
    /// The operator's grant for this run.
    grant: ProvisionGrantBody,
    /// The operator's choices, keyed by `[provisioning] inputs`; they are
    /// stored with what the plugin returns.
    #[serde(default)]
    #[schema(example = json!({"bucket": "audiobooks"}))]
    inputs: std::collections::BTreeMap<String, bookclerk_control_plane::SettingValue>,
}

/// `POST /api/config/plugin-instances/{id}/provision` reply: the document
/// after the plugin's settings and credentials were stored.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceProvisioned {
    /// Instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Revision after the write.
    #[schema(example = 3)]
    revision: i64,
    /// Scalar settings now stored.
    #[schema(example = json!({"account_id": "3f4b7e3dcab231cbfdaa90a6a28bd548", "bucket": "audiobooks"}))]
    settings: std::collections::BTreeMap<String, bookclerk_control_plane::SettingValue>,
    /// Secret refs now stored, the newly sealed credentials included.
    secret_refs: Vec<bookclerk_control_plane::InstanceSecretRefV1>,
    /// What the plugin did, for the setup screen.
    #[schema(example = json!(["Created bucket audiobooks", "Created an API token for the bucket"]))]
    summary: Vec<String>,
}

/// `POST /api/config/plugin-instances/{id}/deprovision` body.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeprovisionPluginInstance {
    /// A fresh grant, when the plugin's stored credentials cannot remove
    /// what it created; omitted to use them.
    #[serde(default)]
    grant: Option<ProvisionGrantBody>,
}

/// `POST /api/config/plugin-instances/{id}/deprovision` reply.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceDeprovisioned {
    /// Instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Always true: what the guided setup created is gone.
    #[schema(example = true)]
    deprovisioned: bool,
}

/// A `400` response with `message`.
fn bad_request(message: String) -> Response {
    (StatusCode::BAD_REQUEST, Json(ErrorMessage::new(message))).into_response()
}

/// Maps a failed guided setup run onto a response. A refused answer and a
/// host failure are logged by category only: the plugin's text may repeat
/// a credential it was handed.
pub fn provision_error(instance: &str, err: bookclerk_plugin_host::ProvisionRunError) -> Response {
    use bookclerk_plugin_host::ProvisionRunError;
    let reply = |status: StatusCode, message: String| {
        (status, Json(ErrorMessage::new(message))).into_response()
    };
    match err {
        ProvisionRunError::NotOffered(message) => reply(StatusCode::CONFLICT, message),
        ProvisionRunError::BadInput(message) => reply(StatusCode::BAD_REQUEST, message),
        ProvisionRunError::Refused(refused) => {
            tracing::warn!(plugin_instance_id = instance, code = %refused.code, "guided setup refused");
            let status = match refused.code {
                bookclerk_plugin_abi::PluginErrorCode::InvalidParams
                | bookclerk_plugin_abi::PluginErrorCode::Unauthorized
                | bookclerk_plugin_abi::PluginErrorCode::Forbidden
                | bookclerk_plugin_abi::PluginErrorCode::NotFound
                | bookclerk_plugin_abi::PluginErrorCode::Conflict => {
                    StatusCode::UNPROCESSABLE_ENTITY
                }
                _ => StatusCode::BAD_GATEWAY,
            };
            reply(
                status,
                format!(
                    "the plugin refused ({}): {}",
                    refused.code,
                    bookclerk_plugin_abi::notifications::sanitize_reason(&refused.message)
                ),
            )
        }
        ProvisionRunError::Answer(refusal) => {
            tracing::warn!(plugin_instance_id = instance, %refusal, "guided setup answer refused");
            reply(
                StatusCode::BAD_GATEWAY,
                format!("the plugin's answer was refused: {refusal}"),
            )
        }
        ProvisionRunError::Host(detail) => {
            tracing::warn!(plugin_instance_id = instance, "guided setup could not run");
            reply(
                StatusCode::BAD_GATEWAY,
                format!(
                    "the guided setup could not run: {}",
                    bookclerk_plugin_abi::notifications::sanitize_reason(&detail)
                ),
            )
        }
    }
}

/// The plugin installed on this server that `plugin_key` names.
///
/// # Errors
///
/// The `409` response when it is not installed here.
async fn installed_plugin(
    config: &bookclerk_config::Config,
    plugin_key: &str,
) -> Result<bookclerk_plugin_host::DiscoveredPlugin, Response> {
    let cfg = config.clone();
    let found = bookclerk_config::task::spawn_blocking(move || {
        bookclerk_plugin_host::discover_plugins(&cfg)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default()
    .into_iter()
    .find(|plugin| plugin.plugin_key().canonical() == plugin_key);
    found.ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(ErrorMessage::new(format!(
                "plugin {plugin_key} is not installed on this server; run the guided setup on a \
                 server that has it"
            ))),
        )
            .into_response()
    })
}

/// `POST /api/config/plugin-instances/{id}/provision`: runs the plugin's
/// guided setup with the operator's token and stores what it returns.
///
/// Operator principal only. The plugin must be installed on this server.
/// The token is used for this run only: it is never stored, logged or
/// echoed back. The plugin runs under its normal grant, network included.
/// Its settings and credentials are checked against `[provisioning]
/// outputs` and the pinned schema, then written with the inputs as one
/// revision; the credentials are sealed. A running instance picks up the
/// new revision as it does any configuration change.
#[utoipa::path(
    post,
    path = "/api/config/plugin-instances/{id}/provision",
    params(("id" = String, Path, description = "Plugin instance id.")),
    request_body = ProvisionPluginInstance,
    responses(
        (status = 200, description = "The document after the run.", body = PluginInstanceProvisioned),
        (status = 400, description = "The body, the token or an input is invalid.", body = ErrorMessage, example = json!({"error": "invalid token: the token is empty"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "`expected_revision` is not current, the plugin offers no guided setup, or it is not installed here.", body = ErrorMessage, example = json!({"error": "revision_conflict", "current_revision": 7})),
        (status = 422, description = "The plugin refused the run: a choice it cannot honour, or a token without the permissions it needs.", body = ErrorMessage, example = json!({"error": "the plugin refused (forbidden): the token cannot create R2 buckets"})),
        (status = 502, description = "The plugin could not run, or its answer broke the provisioning contract.", body = ErrorMessage, example = json!({"error": "the plugin's answer was refused: setting `region` is not a declared output"})),
    ),
)]
pub async fn post_plugin_instance_provision(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<ProvisionPluginInstance>,
) -> Result<Json<PluginInstanceProvisioned>, Response> {
    use bookclerk_control_plane::{
        load_instance_config, load_plugin_instance, require_plugin_schema, set_secret_ref,
        InstanceSecretValue, SettingValue,
    };
    let token = body.grant.token()?;
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let instance = load_plugin_instance(&library, &instance_id)
        .await
        .map_err(events_error)?
        .ok_or_else(|| {
            events_error(bookclerk_library::LibraryError::not_found(
                EntityKind::PluginInstance,
                &instance_id,
            ))
        })?;
    let pinned = require_plugin_schema(&library, &instance.plugin_key)
        .await
        .map_err(events_error)?;
    let current = load_instance_config(&library, &instance_id)
        .await
        .map_err(events_error)?;
    if current.revision != body.expected_revision {
        return Err(conflict(current.revision));
    }
    for (key, value) in &body.inputs {
        pinned
            .schema
            .check_setting(key, &value.to_json())
            .map_err(|err| bad_request(format!("invalid input: {err}")))?;
    }
    let config = state.config.read().await.clone();
    let plugin = installed_plugin(&config, &instance.plugin_key).await?;
    let inputs: std::collections::BTreeMap<String, serde_json::Value> = body
        .inputs
        .iter()
        .map(|(key, value)| (key.clone(), value.to_json()))
        .collect();
    let checked = bookclerk_plugin_host::provision_instance(
        &library,
        &config,
        &plugin,
        &instance_id,
        &token,
        &inputs,
    )
    .await
    .map_err(|err| provision_error(instance_id.as_str(), err))?;
    let mut document = current.body.clone();
    document.settings.extend(body.inputs);
    for (key, value) in checked.settings {
        let value: SettingValue = serde_json::from_value(value).map_err(|err| {
            provision_error(
                instance_id.as_str(),
                bookclerk_plugin_host::ProvisionRunError::Host(err.to_string()),
            )
        })?;
        document.settings.insert(key, value);
    }
    for key in checked.secrets.keys() {
        set_secret_ref(&mut document, key);
    }
    document.validate(&pinned.schema).map_err(|err| {
        (
            StatusCode::BAD_GATEWAY,
            Json(ErrorMessage::new(format!(
                "the plugin's answer does not fit its settings: {err}"
            ))),
        )
            .into_response()
    })?;
    let secrets: Vec<InstanceSecretValue<'_>> = checked
        .secrets
        .iter()
        .map(|(name, credential)| InstanceSecretValue {
            name,
            plaintext: credential.expose(),
        })
        .collect();
    write_plugin_instance_config(
        &library,
        &instance,
        &pinned.schema,
        body.expected_revision,
        &document,
        &secrets,
    )
    .await?;
    let doc = load_instance_config(&library, &instance_id)
        .await
        .map_err(events_error)?;
    Ok(Json(PluginInstanceProvisioned {
        plugin_instance_id: instance_id.to_string(),
        revision: doc.revision,
        settings: doc.body.settings,
        secret_refs: doc.body.secret_refs,
        summary: checked.summary,
    }))
}

/// `POST /api/config/plugin-instances/{id}/deprovision`: asks the plugin to
/// remove what its guided setup created, before the instance is deleted.
///
/// Operator principal only. The plugin must be installed on this server and
/// set `[provisioning] deprovision = true`. Without a grant it uses its
/// stored credentials; a plugin whose credentials cannot remove what it made
/// refuses with `unauthorized`, and the operator retries with a token. The
/// instance's settings are left as they are.
#[utoipa::path(
    post,
    path = "/api/config/plugin-instances/{id}/deprovision",
    params(("id" = String, Path, description = "Plugin instance id.")),
    request_body = DeprovisionPluginInstance,
    responses(
        (status = 200, description = "What the guided setup created is gone.", body = PluginInstanceDeprovisioned),
        (status = 400, description = "The body or the token is invalid.", body = ErrorMessage, example = json!({"error": "invalid token: the token holds a space or a control character"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "The plugin does not remove what it creates, or it is not installed here.", body = ErrorMessage, example = json!({"error": "plugin `r2` does not remove what its guided setup creates"})),
        (status = 422, description = "The plugin refused; with `unauthorized`, retry with a token.", body = ErrorMessage, example = json!({"error": "the plugin refused (unauthorized): a token is needed to delete the bucket's API token"})),
        (status = 502, description = "The plugin could not run.", body = ErrorMessage, example = json!({"error": "the guided setup could not run: the plugin did not start"})),
    ),
)]
pub async fn post_plugin_instance_deprovision(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<DeprovisionPluginInstance>,
) -> Result<Json<PluginInstanceDeprovisioned>, Response> {
    use bookclerk_control_plane::load_plugin_instance;
    let token = body
        .grant
        .as_ref()
        .map(ProvisionGrantBody::token)
        .transpose()?;
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let instance = load_plugin_instance(&library, &instance_id)
        .await
        .map_err(events_error)?
        .ok_or_else(|| {
            events_error(bookclerk_library::LibraryError::not_found(
                EntityKind::PluginInstance,
                &instance_id,
            ))
        })?;
    let config = state.config.read().await.clone();
    let plugin = installed_plugin(&config, &instance.plugin_key).await?;
    bookclerk_plugin_host::deprovision_instance(
        &library,
        &config,
        &plugin,
        &instance_id,
        token.as_ref(),
    )
    .await
    .map_err(|err| provision_error(instance_id.as_str(), err))?;
    Ok(Json(PluginInstanceDeprovisioned {
        plugin_instance_id: instance_id.to_string(),
        deprovisioned: true,
    }))
}

/// `GET /api/config/plugin-instances/{id}/provisioning` body: what the
/// setup screen asks for before it runs the plugin's guided setup.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInstanceProvisioning {
    /// Instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// The plugin's `[provisioning]` table; absent when it offers no guided
    /// setup.
    provisioning: Option<ProvisioningView>,
}

/// A plugin's `[provisioning]` table as the setup screen reads it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ProvisioningView {
    /// The provider the grant is for, lowercase.
    #[schema(example = "cloudflare")]
    provider: String,
    /// The grants the plugin accepts, in `plugin.toml` spelling; never empty.
    #[schema(example = json!(["api_token"]))]
    grants: Vec<String>,
    /// Where the operator creates a token at the provider.
    #[schema(example = "https://dash.cloudflare.com/profile/api-tokens")]
    token_url: Option<String>,
    /// The permissions a pasted token needs, one line each.
    #[schema(example = json!(["Account > Workers R2 Storage > Edit"]))]
    token_permissions: Vec<String>,
    /// Setting keys the screen asks for before running.
    #[schema(example = json!(["bucket", "jurisdiction"]))]
    inputs: Vec<String>,
    /// Setting keys the plugin may write back.
    #[schema(example = json!(["account_id", "bucket", "access_key_id", "secret_access_key"]))]
    outputs: Vec<String>,
    /// Whether the plugin removes what it created, which the screen offers
    /// before the instance is deleted.
    #[schema(example = true)]
    deprovision: bool,
}

impl From<&bookclerk_plugin_manifest::ProvisioningManifest> for ProvisioningView {
    fn from(table: &bookclerk_plugin_manifest::ProvisioningManifest) -> Self {
        Self {
            provider: table.provider.clone(),
            grants: table
                .grants
                .iter()
                .map(|grant| grant.as_str().to_string())
                .collect(),
            token_url: table.token_url.clone(),
            token_permissions: table.token_permissions.clone(),
            inputs: table.inputs.clone(),
            outputs: table.outputs.clone(),
            deprovision: table.deprovision,
        }
    }
}

/// `GET /api/config/plugin-instances/{id}/provisioning`: whether the
/// instance's plugin offers a guided setup here, and what it asks for.
///
/// Read from the plugin installed on this server, since the guided setup
/// runs where the plugin is.
#[utoipa::path(
    get,
    path = "/api/config/plugin-instances/{id}/provisioning",
    params(("id" = String, Path, description = "Plugin instance id.")),
    responses(
        (status = 200, description = "The plugin's guided setup, if it offers one.", body = PluginInstanceProvisioning),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "The plugin is not installed on this server.", body = ErrorMessage, example = json!({"error": "plugin r2 is not installed on this server; run the guided setup on a server that has it"})),
    ),
)]
pub async fn get_plugin_instance_provisioning(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<PluginInstanceProvisioning>, Response> {
    use bookclerk_control_plane::load_plugin_instance;
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let instance = load_plugin_instance(&library, &instance_id)
        .await
        .map_err(events_error)?
        .ok_or_else(|| {
            events_error(bookclerk_library::LibraryError::not_found(
                EntityKind::PluginInstance,
                &instance_id,
            ))
        })?;
    let config = state.config.read().await.clone();
    let plugin = installed_plugin(&config, &instance.plugin_key).await?;
    let offered = plugin
        .manifest
        .entrypoints
        .contains(&bookclerk_plugin_manifest::Entrypoint::Provisioning);
    Ok(Json(PluginInstanceProvisioning {
        plugin_instance_id: instance_id.to_string(),
        provisioning: plugin
            .manifest
            .provisioning
            .as_ref()
            .filter(|_| offered)
            .map(ProvisioningView::from),
    }))
}

/// `GET` and `PUT /api/config/plugin-instances/{id}/filter` body: which
/// books a storage destination takes.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DestinationFilterResponse {
    /// The destination's plugin instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Revision of the destination's `core.destination` document; `0` when
    /// none was written, so the destination takes every book.
    #[schema(example = 2)]
    revision: i64,
    /// The filter; no rules take every book.
    #[schema(example = json!({"rules": [{"field": "storefront", "value": "libro", "effect": "include"}]}))]
    filter: bookclerk_config::DestinationFilter,
}

/// Loads `id` as an existing plugin instance.
///
/// # Errors
///
/// Returns the `400` response for an id that is not an instance id, `404`
/// for an unknown instance, and `500` for a failed read.
async fn existing_instance(
    library: &bookclerk_library::LibraryStore,
    id: &str,
) -> Result<bookclerk_control_plane::PluginInstanceId, Response> {
    use bookclerk_control_plane::{load_plugin_instance, PluginInstanceId};
    let instance_id = PluginInstanceId::parse(id).map_err(events_error)?;
    if load_plugin_instance(library, &instance_id)
        .await
        .map_err(events_error)?
        .is_none()
    {
        return Err(events_error(bookclerk_library::LibraryError::not_found(
            EntityKind::PluginInstance,
            &instance_id,
        )));
    }
    Ok(instance_id)
}

/// `GET /api/config/plugin-instances/{id}/filter`: which books the storage
/// destination takes.
#[utoipa::path(
    get,
    path = "/api/config/plugin-instances/{id}/filter",
    params(("id" = String, Path, description = "Plugin instance id of the destination.")),
    responses(
        (status = 200, description = "The destination's filter.", body = DestinationFilterResponse),
        (status = 400, description = "The id is not a plugin instance id.", body = ErrorMessage, example = json!({"error": "invalid plugin instance id: expected a UUID"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 500, description = "The filter could not be read.", body = ErrorMessage, example = json!({"error": "invalid core.destination: destination filter: unknown field `genre`"})),
    ),
)]
pub async fn get_destination_filter(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<DestinationFilterResponse>, Response> {
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let stored =
        bookclerk_control_plane::load_destination_placement(&library, instance_id.as_str())
            .await
            .map_err(events_error)?;
    Ok(Json(match stored {
        Some(document) => DestinationFilterResponse {
            plugin_instance_id: instance_id.to_string(),
            revision: document.revision,
            filter: document.body.filter,
        },
        None => DestinationFilterResponse {
            plugin_instance_id: instance_id.to_string(),
            revision: 0,
            filter: bookclerk_config::DestinationFilter::default(),
        },
    }))
}

/// `PUT /api/config/plugin-instances/{id}/filter`: replaces which books the
/// storage destination takes. Acquires that start afterwards use it; files
/// already stored stay where they are.
///
/// Operator principal only. The route is mounted on the operator router.
#[utoipa::path(
    put,
    path = "/api/config/plugin-instances/{id}/filter",
    params(("id" = String, Path, description = "Plugin instance id of the destination.")),
    request_body = bookclerk_config::DestinationFilter,
    responses(
        (status = 200, description = "The filter after the change.", body = DestinationFilterResponse),
        (status = 400, description = "The filter is invalid.", body = ErrorMessage, example = json!({"error": "invalid: a patron rule takes a user id, not `me`"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "The filter kept changing underneath the write.", body = ErrorMessage, example = json!({"error": "the filter of destination 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b kept changing; retry"})),
        (status = 500, description = "The filter could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_destination_filter(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(filter): Json<bookclerk_config::DestinationFilter>,
) -> Result<Json<DestinationFilterResponse>, Response> {
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let stored = bookclerk_control_plane::set_destination_filter(
        &library,
        &operator_actor(),
        instance_id.as_str(),
        filter,
    )
    .await
    .map_err(events_error)?;
    Ok(Json(DestinationFilterResponse {
        plugin_instance_id: instance_id.to_string(),
        revision: stored.revision,
        filter: stored.body.filter,
    }))
}

/// `GET`, `PUT` and `DELETE /api/config/plugin-instances/{id}/intake` body:
/// whether a storage instance is a drop folder, and its settings.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct IntakeResponse {
    /// The storage instance's plugin instance id.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Revision of the instance's `core.intake` document; `0` when none was
    /// written, so the instance is a destination.
    #[schema(example = 1)]
    revision: i64,
    /// The drop folder's settings; `null` when the instance is a
    /// destination.
    #[schema(example = json!({"settle_seconds": 60, "scan_interval_seconds": 300, "after_ingest": "move", "attribute_to": "owner", "patron": 2, "ignore": []}))]
    intake: Option<bookclerk_config::IntakeSettings>,
}

/// The [`IntakeResponse`] for a stored role document, or for none.
fn intake_response(
    instance_id: &bookclerk_control_plane::PluginInstanceId,
    stored: Option<
        bookclerk_control_plane::ConfigurationDocument<bookclerk_control_plane::IntakeRoleV1>,
    >,
) -> IntakeResponse {
    match stored {
        Some(document) => IntakeResponse {
            plugin_instance_id: instance_id.to_string(),
            revision: document.revision,
            intake: document.body.intake,
        },
        None => IntakeResponse {
            plugin_instance_id: instance_id.to_string(),
            revision: 0,
            intake: None,
        },
    }
}

/// `GET /api/config/plugin-instances/{id}/intake`: whether the storage
/// instance is a drop folder, and its settings.
#[utoipa::path(
    get,
    path = "/api/config/plugin-instances/{id}/intake",
    params(("id" = String, Path, description = "Plugin instance id of the storage instance.")),
    responses(
        (status = 200, description = "The instance's drop folder settings, or `null` for a destination.", body = IntakeResponse),
        (status = 400, description = "The id is not a plugin instance id.", body = ErrorMessage, example = json!({"error": "invalid plugin instance id: expected a UUID"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 500, description = "The settings could not be read.", body = ErrorMessage, example = json!({"error": "invalid core.intake: intake settings: unknown field `colour`"})),
    ),
)]
pub async fn get_intake(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<IntakeResponse>, Response> {
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let stored = bookclerk_control_plane::load_intake_role(&library, instance_id.as_str())
        .await
        .map_err(events_error)?;
    Ok(Json(intake_response(&instance_id, stored)))
}

/// `PUT /api/config/plugin-instances/{id}/intake`: makes the storage
/// instance a drop folder with these settings, or changes a drop folder's
/// settings. Turning a destination into a drop folder is refused while the
/// instance is deployed on any node.
///
/// Operator principal only. The route is mounted on the operator router.
#[utoipa::path(
    put,
    path = "/api/config/plugin-instances/{id}/intake",
    params(("id" = String, Path, description = "Plugin instance id of the storage instance.")),
    request_body(content = bookclerk_config::IntakeSettingsRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "The settings after the change.", body = IntakeResponse),
        (status = 400, description = "The body is not JSON (text), or the patron is not an active user (JSON).", body = ErrorMessage, example = json!({"error": "intake settings: patron 4242 is not an active user"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 413, description = "The body is over 16 KiB.", body = ErrorMessage, example = json!({"error": "the body is at most 16384 bytes"})),
        (status = 415, description = "The body is not sent as `application/json`.", body = String, content_type = "text/plain"),
        (status = 422, description = "The settings are invalid: an unknown or repeated key, a value of the wrong type or out of range, or settings over 12 KiB written out.", body = String, content_type = "text/plain", example = "Failed to deserialize the JSON body into the target type: intake settings: attribute_to = owner needs a patron user id at line 1 column 2"),
        (status = 409, description = "The instance is deployed, or the document kept changing.", body = ErrorMessage, example = json!({"error": "storage instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b is deployed on node-a; undeploy it before changing whether it is a drop folder"})),
        (status = 500, description = "The settings could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_intake(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    BoundedJson(settings): BoundedJson<
        bookclerk_config::IntakeSettings,
        { bookclerk_config::MAX_INTAKE_SETTINGS_BYTES },
    >,
) -> Result<Json<IntakeResponse>, Response> {
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let stored = bookclerk_control_plane::set_intake(
        &library,
        &operator_actor(),
        &instance_id,
        Some(settings),
    )
    .await
    .map_err(events_error)?;
    Ok(Json(intake_response(&instance_id, Some(stored))))
}

/// `DELETE /api/config/plugin-instances/{id}/intake`: makes a drop folder a
/// destination again. Refused while the instance is deployed on any node.
///
/// Operator principal only. The route is mounted on the operator router.
#[utoipa::path(
    delete,
    path = "/api/config/plugin-instances/{id}/intake",
    params(("id" = String, Path, description = "Plugin instance id of the storage instance.")),
    responses(
        (status = 200, description = "The instance is a destination.", body = IntakeResponse),
        (status = 400, description = "The id is not a plugin instance id.", body = ErrorMessage, example = json!({"error": "invalid plugin instance id: expected a UUID"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "The instance is deployed, or the document kept changing.", body = ErrorMessage, example = json!({"error": "storage instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b is deployed on node-a; undeploy it before changing whether it is a drop folder"})),
        (status = 500, description = "The document could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn delete_intake(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<IntakeResponse>, Response> {
    let library = state.library_snapshot().await;
    let instance_id = existing_instance(&library, &id).await?;
    let stored =
        bookclerk_control_plane::set_intake(&library, &operator_actor(), &instance_id, None)
            .await
            .map_err(events_error)?;
    Ok(Json(intake_response(&instance_id, Some(stored))))
}

/// `PUT /api/config/plugin-instances/{id}/deployments/{node_id}` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutPluginDeployment {
    /// What the node should do: `present` or `absent` (the scheduler's
    /// `placed` / `unplaced` are accepted too).
    #[schema(value_type = bookclerk_control_plane::DesiredState)]
    desired: String,
    /// Revision the caller last observed; required when the row exists and
    /// the caller wants compare-and-swap. Omitted means "replace whatever is
    /// current".
    #[serde(default)]
    #[schema(example = 4)]
    expected_revision: Option<i64>,
}

/// `PUT /api/config/plugin-instances/{id}/deployments/{node_id}` body: the
/// deployment row after the write.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginDeploymentChanged {
    /// Deployment row id.
    #[schema(example = "8c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    deployment_id: String,
    /// Instance the row belongs to.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// Node the row targets.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// Desired state now stored.
    #[schema(example = "present")]
    desired: bookclerk_control_plane::DesiredState,
    /// Compare-and-swap revision after the write.
    #[schema(example = 4)]
    revision: i64,
}

/// `PUT /api/config/plugin-instances/{id}/deployments/{node_id}` `409`
/// body: the two conflicts a deployment write can hit.
///
/// The schema is written by hand as an `anyOf`: a revision conflict also
/// satisfies [`ErrorMessage`] (it has an `error` and that schema admits
/// extra properties), so the derived `oneOf` would reject it.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum DeploymentConflict {
    /// `expected_revision` lost to a newer revision of the row.
    Revision(RevisionConflict),
    /// The scheduler places the instance, so its deployments are not
    /// hand-managed; `error` says so and names the way out.
    SchedulerManaged(ErrorMessage),
}

impl utoipa::PartialSchema for DeploymentConflict {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        use utoipa::openapi::schema::{AnyOfBuilder, RefBuilder};
        AnyOfBuilder::new()
            .item(
                RefBuilder::new()
                    .ref_location_from_schema_name("RevisionConflict")
                    .description(Some(
                        "`expected_revision` lost to a newer revision of the row.",
                    )),
            )
            .item(
                RefBuilder::new()
                    .ref_location_from_schema_name("ErrorMessage")
                    .description(Some(
                        "The scheduler places the instance, so its deployments are not \
                     hand-managed; `error` says so and names the way out.",
                    )),
            )
            .description(Some(
                "`PUT /api/config/plugin-instances/{id}/deployments/{node_id}` `409` body: \
                 the two conflicts a deployment write can hit.",
            ))
            .into()
    }
}

impl utoipa::ToSchema for DeploymentConflict {
    fn schemas(
        schemas: &mut Vec<(
            String,
            utoipa::openapi::RefOr<utoipa::openapi::schema::Schema>,
        )>,
    ) {
        use utoipa::PartialSchema;
        schemas.push(("RevisionConflict".to_string(), RevisionConflict::schema()));
        schemas.push(("ErrorMessage".to_string(), ErrorMessage::schema()));
    }
}

/// `PUT /api/config/plugin-instances/{id}/deployments/{node_id}`: the
/// Deployed switch. Creates the row when the node has none.
#[utoipa::path(
    put,
    path = "/api/config/plugin-instances/{id}/deployments/{node_id}",
    params(("id" = String, Path, description = "Plugin instance id."), ("node_id" = String, Path, description = "Node id.")),
    request_body = PutPluginDeployment,
    responses(
        (status = 200, description = "The deployment after the change.", body = PluginDeploymentChanged),
        (status = 400, description = "The body is invalid.", body = ErrorMessage, example = json!({"error": "invalid configuration: desired must be `present`, `absent`, `placed`, or `unplaced`"})),
        (status = 404, description = "No such instance or node.", body = ErrorMessage, example = json!({"error": "node 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e not found"})),
        (status = 409, description = "The instance is placed by the scheduler (an `error` message), or `expected_revision` is stale (`revision_conflict` with `current_revision`).", body = DeploymentConflict, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b is placed by the scheduler (2 replica(s) on region=eu); change it with `bookclerk plugins deploy`, or drop the placement with `bookclerk plugins deploy --manual` first"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_plugin_deployment(
    State(state): State<Arc<AppState>>,
    axum::extract::Path((id, node_id)): axum::extract::Path<(String, String)>,
    Json(body): Json<PutPluginDeployment>,
) -> Result<Json<PluginDeploymentChanged>, Response> {
    use bookclerk_control_plane::{
        ensure_plugin_deployment, list_node_ids, load_deployment_for_node, load_plugin_instance,
        replace_plugin_deployment, DeploymentReplace, PluginInstanceId,
    };
    let instance_id = PluginInstanceId::parse(&id).map_err(events_error)?;
    let library = state.library_snapshot().await;
    load_plugin_instance(&library, &instance_id)
        .await
        .map_err(events_error)?
        .ok_or_else(|| {
            events_error(bookclerk_library::LibraryError::not_found(
                EntityKind::PluginInstance,
                &instance_id,
            ))
        })?;
    bookclerk_control_plane::ensure_hand_managed(&library, &instance_id)
        .await
        .map_err(|err| match err {
            bookclerk_library::LibraryError::Conflict(message) => (
                StatusCode::CONFLICT,
                Json(DeploymentConflict::SchedulerManaged(ErrorMessage::new(
                    message,
                ))),
            )
                .into_response(),
            other => events_error(other),
        })?;
    let node_id = node_id.trim().to_string();
    if !list_node_ids(&library)
        .await
        .map_err(events_error)?
        .contains(&node_id)
    {
        return Err(events_error(bookclerk_library::LibraryError::not_found(
            EntityKind::Node,
            &node_id,
        )));
    }
    let desired =
        bookclerk_control_plane::DesiredState::parse(&body.desired).map_err(events_error)?;
    let existing = load_deployment_for_node(&library, &instance_id, &node_id)
        .await
        .map_err(events_error)?;
    let (existing, expected_revision, created) = match existing {
        Some(current) => (current, body.expected_revision, false),
        None => {
            // `ensure` returns a row another writer (enrollment, a second
            // request) created first, whatever its state. When that state is
            // not the one asked for, replace it against its revision rather
            // than report it as applied.
            let created = ensure_plugin_deployment(
                &library,
                &operator_actor(),
                &instance_id,
                &node_id,
                desired,
            )
            .await
            .map_err(events_error)?;
            let revision = created.revision;
            (created, Some(revision), true)
        }
    };
    let row = match existing {
        current if current.desired == desired && (created || body.expected_revision.is_none()) => {
            current
        }
        current => {
            let expected = expected_revision.unwrap_or(current.revision);
            match replace_plugin_deployment(
                &library,
                &operator_actor(),
                &current.deployment_id,
                expected,
                desired,
                &uuid::Uuid::new_v4().to_string(),
            )
            .await
            .map_err(events_error)?
            {
                DeploymentReplace::Applied(row) => row,
                DeploymentReplace::Replayed { .. } => current,
                DeploymentReplace::Conflict { current_revision } => {
                    return Err((
                        StatusCode::CONFLICT,
                        Json(DeploymentConflict::Revision(RevisionConflict {
                            error: "revision_conflict",
                            current_revision,
                        })),
                    )
                        .into_response())
                }
            }
        }
    };
    Ok(Json(PluginDeploymentChanged {
        deployment_id: row.deployment_id,
        plugin_instance_id: row.plugin_instance_id.to_string(),
        node_id: row.node_id,
        desired: row.desired,
        revision: row.revision,
    }))
}

/// Nodes `caller` may see: every node for an operator, the owned ones for
/// a node owner.
async fn visible_nodes(
    library: &LibraryStore,
    caller: NodeAdminCaller,
) -> Result<Vec<bookclerk_control_plane::NodeRecord>, Response> {
    match caller {
        NodeAdminCaller::Operator => bookclerk_control_plane::list_nodes(library)
            .await
            .map_err(events_error),
        NodeAdminCaller::NodeOwner { user_id } => {
            bookclerk_control_plane::nodes_owned_by(library, user_id)
                .await
                .map_err(events_error)
        }
    }
}

/// The user who owns a node, as the nodes listing shows them.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct NodeOwnerSummary {
    /// The owner's user id.
    #[schema(example = 7)]
    user_id: i64,
    /// Display name, or the login name when none is set; `null` when the
    /// user has neither.
    #[schema(example = "Sam Reader")]
    display_name: Option<String>,
    /// The owner's role.
    role: bookclerk_library::UserRole,
}

/// One node with its latest heartbeat, budget and owner.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct NodeView {
    /// Node id.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// Library the node belongs to.
    #[schema(example = "c0ffee12-3456-4789-8abc-def012345678")]
    library_id: String,
    /// RFC 3339 time the node first enrolled.
    #[schema(example = "2026-10-01T08:00:00Z")]
    created_at: String,
    /// RFC 3339 time of the last heartbeat the node row recorded.
    #[schema(example = "2026-10-28T19:07:00Z")]
    heartbeat_at: String,
    /// Bookclerk version the node runs.
    #[schema(example = "0.3.1")]
    software_version: String,
    /// Database schema the node last applied.
    #[schema(example = "frozen@12+a1b2c3d4")]
    schema_state: String,
    /// True when the node's own binary accepted the schema it reported;
    /// not a comparison with this daemon's schema.
    #[schema(example = true)]
    compatible: bool,
    /// Bookclerk target the node runs on.
    #[schema(example = "linux-x64-gnu")]
    target: String,
    /// Operator-set placement labels.
    #[schema(example = json!(["rack=a"]))]
    labels: Vec<String>,
    /// Labels the scheduler adds for the node (its id and target).
    #[schema(example = json!(["node=node-7f3a9c", "target=linux-x64-gnu"]))]
    implicit_labels: Vec<String>,
    /// True while the last heartbeat is recent enough.
    #[schema(example = true)]
    live: bool,
    /// The node's runtime document, or the defaults when it never wrote
    /// one.
    runtime: bookclerk_control_plane::NodeRuntimeSettingsV1,
    /// The latest heartbeat; `null` before the first one.
    status: Option<bookclerk_control_plane::NodeStatus>,
    /// True for the node that answered the request.
    #[schema(example = true)]
    this_node: bool,
    /// `shared` for a node sharing this library's database, `branch` for an
    /// enrolled branch.
    kind: bookclerk_control_plane::NodeKind,
    /// How the node relates to this library: `shared_branch` (shares its
    /// database), `remote_branch` (a branch reporting a public address in
    /// its heartbeat, `status.public_origin`) or `local_branch` (a branch
    /// with none).
    relationship: bookclerk_control_plane::BranchRelationship,
    /// User id of the node's owner; `null` when unassigned.
    #[schema(example = 7)]
    owner_user_id: Option<i64>,
    /// A branch's sharing setting, as it last reported it; `null` for a
    /// shared node.
    #[schema(example = true)]
    share_books: Option<bool>,
    /// A branch's include-branches setting, as it last reported it;
    /// `null` for a shared node.
    #[schema(example = false)]
    include_branches: Option<bool>,
    /// True for a branch that joined before its owner became an Owner or
    /// Administrator and was not confirmed since
    /// (`POST /api/config/branches/confirm`): it runs only its owner's work.
    #[schema(example = false)]
    needs_confirmation: bool,
    /// The owner, when the node has one and the user still exists.
    owner: Option<NodeOwnerSummary>,
}

/// Every node in `nodes` as a [`NodeView`], with its heartbeat, runtime
/// document and owner looked up.
async fn node_views(
    library: &LibraryStore,
    this_node: &str,
    nodes: &[bookclerk_control_plane::NodeRecord],
) -> Result<Vec<NodeView>, Response> {
    let statuses = node_statuses(library).await?;
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        out.push(node_view(library, node, this_node, statuses.get(&node.node_id)).await?);
    }
    Ok(out)
}

/// One node as a [`NodeView`]: its runtime document (or the defaults) and
/// its owner are read from the library.
async fn node_view(
    library: &LibraryStore,
    node: &bookclerk_control_plane::NodeRecord,
    this_node: &str,
    status: Option<&bookclerk_control_plane::NodeStatus>,
) -> Result<NodeView, Response> {
    let runtime = node_runtime_or_default(library, &node.node_id).await?;
    let owner = match node.owner_user_id {
        Some(user_id) => library
            .get_user(user_id)
            .await
            .map_err(events_error)?
            .map(|user| NodeOwnerSummary {
                user_id: user.id,
                display_name: user.display_name.or(user.login_name),
                role: user.role,
            }),
        None => None,
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    Ok(NodeView {
        node_id: node.node_id.clone(),
        library_id: node.library_id.clone(),
        created_at: node.created_at.clone(),
        heartbeat_at: node.heartbeat_at.clone(),
        software_version: node.software_version.clone(),
        schema_state: node.schema_state.clone(),
        compatible: node.compatible,
        target: node.target.clone(),
        labels: node.labels.clone(),
        implicit_labels: bookclerk_control_plane::effective_node_labels(node)
            .into_iter()
            .filter(|label| !node.labels.contains(label))
            .collect(),
        live: status.is_some_and(|s| s.is_live(now_ms)),
        runtime,
        status: status.cloned(),
        this_node: node.node_id == this_node,
        kind: node.kind,
        relationship: bookclerk_control_plane::BranchRelationship::of(
            node.kind,
            status.and_then(|s| s.public_origin.as_deref()),
        ),
        owner_user_id: node.owner_user_id,
        // A branch's two sharing settings, as it last reported them.
        share_books: node.share_books,
        include_branches: node.include_branches,
        needs_confirmation: node.kind == bookclerk_control_plane::NodeKind::Branch
            && !node.owner_confirmed
            && owner
                .as_ref()
                .is_some_and(|owner| owner.role.is_privileged()),
        owner,
    })
}

/// Which nodes a listing shows the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NodeScope {
    /// The operator sees every node.
    All,
    /// A node owner sees the nodes they own.
    Owned,
}

/// What the caller may do on the nodes it sees.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct NodeCapabilities {
    /// `all` for the operator, `owned` for a node owner.
    #[schema(example = "all")]
    scope: NodeScope,
    /// True: every caller may edit the runtime settings of the nodes it
    /// sees.
    #[schema(example = true)]
    can_edit_runtime: bool,
    /// True for the operator, who may replace placement labels.
    #[schema(example = true)]
    can_edit_labels: bool,
    /// True for the operator, who may assign or clear a node's owner.
    #[schema(example = true)]
    can_assign_owner: bool,
}

impl NodeCapabilities {
    /// The capabilities of `caller`.
    fn of(caller: NodeAdminCaller) -> Self {
        let operator = caller == NodeAdminCaller::Operator;
        Self {
            scope: if operator {
                NodeScope::All
            } else {
                NodeScope::Owned
            },
            can_edit_runtime: true,
            can_edit_labels: operator,
            can_assign_owner: operator,
        }
    }
}

/// `GET /api/config/nodes` body.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct NodesResponse {
    /// Id of the node that answered.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// The nodes the caller administers.
    nodes: Vec<NodeView>,
    /// What the caller may do with them.
    capabilities: NodeCapabilities,
}

/// `GET /api/config/nodes`: every node for an operator; the caller's own
/// nodes for a node owner.
#[utoipa::path(
    get,
    path = "/api/config/nodes",
    responses(
        (status = 200, description = "The nodes the caller administers.", body = NodesResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_nodes(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<NodeAdminCaller>,
) -> Result<Json<NodesResponse>, Response> {
    let cfg = state.config.read().await.clone();
    let this_node = this_node_id(&cfg)?;
    let library = state.library_snapshot().await;
    let nodes = visible_nodes(&library, caller).await?;
    let nodes = node_views(&library, &this_node, &nodes).await?;
    Ok(Json(NodesResponse {
        node_id: this_node,
        nodes,
        capabilities: NodeCapabilities::of(caller),
    }))
}

/// Event delivery backlog across the library.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct DeliveryBacklog {
    /// Deliveries waiting for a consumer.
    #[schema(example = 3)]
    pending: i64,
    /// Deliveries a consumer is handling now.
    #[schema(example = 1)]
    running: i64,
    /// Deliveries that exhausted their retries.
    #[schema(example = 0)]
    dead_letter: i64,
    /// Age of the oldest pending delivery in seconds; `null` when none is
    /// pending.
    #[schema(example = 12)]
    oldest_pending_age_secs: Option<i64>,
}

/// A library lease as the status page shows it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct LeaseView {
    /// Lease name.
    #[schema(example = "scheduler")]
    name: String,
    /// Holder (a node id).
    #[schema(example = "node-7f3a9c")]
    holder: String,
    /// Fencing token; a new holder always gets a larger one.
    #[schema(example = 42)]
    token: i64,
    /// True while the lease has not expired.
    #[schema(example = true)]
    held: bool,
    /// Expiry in Unix milliseconds.
    #[schema(example = 1_793_214_480_000_i64)]
    expires_at_ms: i64,
}

/// Whether the database carries exactly the schema this binary applies.
///
/// The object example is the successful read; a failed read has `state`
/// null, `compatible` false and the `error` text.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(example = json!({"state": "frozen@12+a1b2c3d4", "compatible": true}))]
pub(crate) struct SchemaStateView {
    /// The schema state (`uninitialized`, `unreleased@base<n>+<checksum>`
    /// or `frozen@<n>+<checksum>`); `null` when it could not be read.
    #[schema(example = "frozen@12+a1b2c3d4")]
    state: Option<String>,
    /// True when this binary can run against that schema.
    #[schema(example = true)]
    compatible: bool,
    /// Why the state could not be read; omitted when it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "database is locked")]
    error: Option<String>,
}

/// Library-wide counters every node administrator may see.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct LibrarySummary {
    /// Nodes in the library's node list.
    #[schema(example = 3)]
    nodes: usize,
    /// Nodes whose last heartbeat is recent enough.
    #[schema(example = 3)]
    live: usize,
    /// Live nodes an operator drained.
    #[schema(example = 0)]
    drained: usize,
    /// Enrolled hosts (nodes with their own database).
    #[schema(example = 1)]
    branch_nodes: usize,
    /// CPU the scheduler may commit across live nodes, in millicores.
    #[schema(example = 19_200)]
    cpu_budget_millicores: i64,
    /// CPU the running guests' ceilings add up to, in millicores.
    #[schema(example = 3200)]
    cpu_reserved_millicores: i64,
    /// Memory the scheduler may commit across live nodes, in bytes.
    #[schema(example = 37_748_736_000_i64)]
    memory_budget_bytes: i64,
    /// Memory the running guests' ceilings add up to, in bytes.
    #[schema(example = 2_147_483_648_i64)]
    memory_reserved_bytes: i64,
    /// Guests running across live nodes.
    #[schema(example = 4)]
    running_guests: i64,
    /// Jobs queued or running.
    #[schema(example = 2)]
    active_jobs: i64,
    /// Event delivery backlog.
    deliveries: DeliveryBacklog,
    /// Every library lease, held or expired.
    leases: Vec<LeaseView>,
    /// The database schema against this binary.
    schema: SchemaStateView,
}

/// `GET /api/library-status` body.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LibraryStatusResponse {
    /// Library-wide counters.
    library: LibrarySummary,
    /// Id of the node that answered.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// The nodes the caller administers.
    nodes: Vec<NodeView>,
    /// What the caller may do with them.
    capabilities: NodeCapabilities,
}

/// `GET /api/library-status`: library-wide health every node administrator
/// may see (node counts, committed capacity, active jobs, delivery backlog),
/// plus detail for the nodes the caller may see.
#[utoipa::path(
    get,
    path = "/api/library-status",
    responses(
        (status = 200, description = "Library-wide node health.", body = LibraryStatusResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_library_status(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<NodeAdminCaller>,
) -> Result<Json<LibraryStatusResponse>, Response> {
    let cfg = state.config.read().await.clone();
    let this_node = this_node_id(&cfg)?;
    let library = state.library_snapshot().await;
    let all = bookclerk_control_plane::list_nodes(&library)
        .await
        .map_err(events_error)?;
    let statuses = node_statuses(&library).await?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut live = 0usize;
    let mut drained = 0usize;
    let mut branch_nodes = 0usize;
    let mut cpu_budget = 0i64;
    let mut cpu_reserved = 0i64;
    let mut memory_budget = 0i64;
    let mut memory_reserved = 0i64;
    let mut running_guests = 0i64;
    for node in &all {
        if node.kind == bookclerk_control_plane::NodeKind::Branch {
            branch_nodes += 1;
        }
        let Some(status) = statuses.get(&node.node_id) else {
            continue;
        };
        if !status.is_live(now_ms) {
            continue;
        }
        live += 1;
        if !status.schedulable {
            drained += 1;
        }
        cpu_budget += status.cpu_budget_millicores;
        cpu_reserved += status.reserved.cpu_millicores;
        memory_budget += status.memory_budget_bytes.unwrap_or(0);
        memory_reserved += status.reserved.memory_bytes;
        running_guests += status.running_guests;
    }
    let active_jobs = library.count_active_jobs().await.map_err(events_error)?;
    let events = library
        .event_delivery_metrics()
        .await
        .map_err(events_error)?;
    let visible = visible_nodes(&library, caller).await?;
    let nodes = node_views(&library, &this_node, &visible).await?;
    let leases = bookclerk_control_plane::list_leases(&library)
        .await
        .map_err(events_error)?
        .into_iter()
        .map(|lease| LeaseView {
            held: lease.is_held_at(now_ms),
            name: lease.name,
            holder: lease.holder,
            token: lease.token,
            expires_at_ms: lease.expires_at_ms,
        })
        .collect();
    // Whether the database is exactly the schema this binary applies; the
    // migration lease (above) names the last migrator.
    let schema = match bookclerk_library::current_schema_state(library.db()).await {
        Ok(state) => SchemaStateView {
            state: Some(state.to_string()),
            compatible: bookclerk_library::schema_state_compatible(&state),
            error: None,
        },
        Err(err) => SchemaStateView {
            state: None,
            compatible: false,
            error: Some(err.to_string()),
        },
    };
    Ok(Json(LibraryStatusResponse {
        library: LibrarySummary {
            nodes: all.len(),
            live,
            drained,
            branch_nodes,
            cpu_budget_millicores: cpu_budget,
            cpu_reserved_millicores: cpu_reserved,
            memory_budget_bytes: memory_budget,
            memory_reserved_bytes: memory_reserved,
            running_guests,
            active_jobs,
            deliveries: DeliveryBacklog {
                pending: events.pending,
                running: events.running,
                dead_letter: events.dead_letter,
                oldest_pending_age_secs: events.oldest_pending_age_secs,
            },
            leases,
            schema,
        },
        node_id: this_node,
        nodes,
        capabilities: NodeCapabilities::of(caller),
    }))
}

/// Every node's latest heartbeat, by node id.
async fn node_statuses(
    library: &LibraryStore,
) -> Result<std::collections::HashMap<String, bookclerk_control_plane::NodeStatus>, Response> {
    Ok(bookclerk_control_plane::list_node_statuses(library)
        .await
        .map_err(events_error)?
        .into_iter()
        .map(|status| (status.node_id.clone(), status))
        .collect())
}

/// A node's runtime document, or the defaults when it never wrote one.
async fn node_runtime_or_default(
    library: &LibraryStore,
    node_id: &str,
) -> Result<bookclerk_control_plane::NodeRuntimeSettingsV1, Response> {
    match bookclerk_control_plane::load_node_runtime(library, node_id).await {
        Ok(document) => Ok(document.body),
        Err(bookclerk_library::LibraryError::NotFound(_)) => {
            Ok(bookclerk_control_plane::NodeRuntimeSettingsV1::new())
        }
        Err(err) => Err(events_error(err)),
    }
}

/// The shared branch actor for a node-administration `caller`: the library's
/// shared branch rules (an Owner reaches every shared node) are checked on it.
fn shared_branch_actor(caller: NodeAdminCaller) -> bookclerk_control_plane::EnrollmentActor {
    match caller {
        NodeAdminCaller::Operator => bookclerk_control_plane::EnrollmentActor::Operator {
            id: "operator".into(),
        },
        NodeAdminCaller::NodeOwner { user_id } => {
            bookclerk_control_plane::EnrollmentActor::User { user_id }
        }
    }
}

/// `GET /api/config/shared-branches`: the shared nodes (this one and its shared branches) for
/// Settings → Branches, shaped like `GET /api/config/nodes`. The operator or
/// an Owner sees every one (only the operator may remove one, with
/// `DELETE /api/config/nodes/{node_id}`); another user only the ones they
/// own, which the nodes listing already shows them. Branches are not listed.
#[utoipa::path(
    get,
    path = "/api/config/shared-branches",
    responses(
        (status = 200, description = "This node and its shared branches.", body = SharedBranchesResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 500, description = "The configuration could not be read.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_shared_branches(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<NodeAdminCaller>,
) -> Result<Json<SharedBranchesResponse>, Response> {
    let cfg = state.config.read().await.clone();
    let this_node = this_node_id(&cfg)?;
    let library = state.library_snapshot().await;
    let nodes =
        bookclerk_control_plane::shared_nodes_visible_to(&library, &shared_branch_actor(caller))
            .await
            .map_err(events_error)?;
    let nodes = node_views(&library, &this_node, &nodes).await?;
    Ok(Json(SharedBranchesResponse {
        node_id: this_node,
        nodes,
    }))
}

/// `GET /api/config/shared-branches` body.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SharedBranchesResponse {
    /// Id of the node that answered.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// This node and the shared branches the caller may see.
    nodes: Vec<NodeView>,
}

/// `DELETE /api/config/nodes/{node_id}` body.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SharedNodeRemoved {
    /// Id of the node that was removed, trimmed.
    #[schema(example = "node-2b8d4e")]
    node_id: String,
    /// Always true: a refused removal is an error status instead.
    #[schema(example = true)]
    removed: bool,
}

/// `DELETE /api/config/nodes/{node_id}`: remove a shared node (a shared branch, or
/// any node sharing this database) that is no longer running from the
/// library's node list. Only the operator (or an elevated Owner) may: it
/// deletes the node and its rows, which is hard to undo. A running node,
/// this node, or a branch is refused (a branch is revoked instead).
#[utoipa::path(
    delete,
    path = "/api/config/nodes/{node_id}",
    params(("node_id" = String, Path, description = "Node id.")),
    responses(
        (status = 200, description = "The shared node was removed.", body = SharedNodeRemoved),
        (status = 404, description = "No such node.", body = ErrorMessage, example = json!({"error": "node 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e not found"})),
        (status = 409, description = "The node is still running.", body = ErrorMessage, example = json!({"error": "node 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e is running; stop Bookclerk there first"})),
        (status = 400, description = "The node is this node, or a branch (revoke it instead).", body = ErrorMessage, example = json!({"error": "node 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e is a branch: revoke it instead"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn delete_shared_node(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(node_id): axum::extract::Path<String>,
) -> Result<Json<SharedNodeRemoved>, Response> {
    let cfg = state.config.read().await.clone();
    let this_node = this_node_id(&cfg)?;
    let library = state.library_snapshot().await;
    let actor = shared_branch_actor(NodeAdminCaller::Operator);
    let node_id = node_id.trim().to_string();
    bookclerk_control_plane::remove_shared_node(&library, &actor, &node_id, &this_node)
        .await
        .map_err(events_error)?;
    Ok(Json(SharedNodeRemoved {
        node_id,
        removed: true,
    }))
}

/// `PUT /api/config/nodes/{node_id}/runtime` body: the document after the
/// write.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct NodeRuntimeChanged {
    /// Node id, trimmed.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// Compare-and-swap revision of the runtime document after the write.
    #[schema(example = 4)]
    revision: i64,
    /// The runtime document now stored.
    runtime: bookclerk_control_plane::NodeRuntimeSettingsV1,
}

/// `PUT /api/config/nodes/{node_id}/runtime` body: any subset of the
/// node's runtime document.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutNodeRuntime {
    /// Operator label.
    #[serde(default)]
    #[schema(example = "Study Mac mini")]
    label: Option<String>,
    /// Share of detected CPU the scheduler may commit (1..=100).
    #[serde(default)]
    #[schema(example = 75)]
    cpu_budget_percent: Option<u8>,
    /// Share of detected memory the scheduler may commit (1..=100).
    #[serde(default)]
    #[schema(example = 60)]
    memory_budget_percent: Option<u8>,
    /// False drains the node.
    #[serde(default)]
    #[schema(example = true)]
    schedulable: Option<bool>,
    /// This node's image cache budget in bytes (16 MiB to 1 TiB),
    /// overriding the library's `cache.budget_bytes`. `null` removes the
    /// override; leaving the field out keeps it as it is.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<u64>, nullable, example = 536_870_912_u64)]
    cache_budget_bytes: Option<Option<u64>>,
    /// False keeps the node's graphics card out of every plugin's jail.
    /// A change made on the node itself holds for plugins started after
    /// its next heartbeat. A change written through another node waits
    /// for the node's cached copy of the document (kept up to 60 seconds)
    /// to expire, then holds from the following heartbeat; a plugin
    /// started in between can still get the card. A plugin that is
    /// already running keeps the card until it restarts. The switch
    /// does not reach a branch of another library: set it on the
    /// branch's own install.
    #[serde(default)]
    #[schema(example = true)]
    gpu: Option<bool>,
}

/// Deserializes a field that was present, so `Option<Option<T>>` tells an
/// explicit `null` (`Some(None)`) from a missing field (`None`, by
/// `serde(default)`).
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// `PUT /api/config/nodes/{node_id}/runtime`: edit a node's label, budgets,
/// or drain switch. Applies at that node's next heartbeat. A node owner may
/// edit only the nodes it owns.
#[utoipa::path(
    put,
    path = "/api/config/nodes/{node_id}/runtime",
    params(("node_id" = String, Path, description = "Node id.")),
    request_body = PutNodeRuntime,
    responses(
        (status = 200, description = "The node's runtime settings after the change.", body = NodeRuntimeChanged),
        (status = 400, description = "The body is invalid, or a budget is outside 1..=100.", body = ErrorMessage, example = json!({"error": "invalid configuration: cpu_budget_percent must be between 1 and 100"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "A node owner named a node they do not own (an unknown node included).", body = ErrorMessage, example = json!({"error": "node 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e is not owned by this user"})),
        (status = 404, description = "The operator named a node that does not exist.", body = ErrorMessage, example = json!({"error": "node 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e not found"})),
        (status = 409, description = "Concurrent edits kept changing the document; retry.", body = ErrorMessage, example = json!({"error": "node.runtime for 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e kept changing; retry"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_node_runtime(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<NodeAdminCaller>,
    axum::extract::Path(node_id): axum::extract::Path<String>,
    Json(body): Json<PutNodeRuntime>,
) -> Result<Json<NodeRuntimeChanged>, Response> {
    let library = state.library_snapshot().await;
    let node_id = node_id.trim().to_string();
    let actor = match caller {
        NodeAdminCaller::Operator => {
            bookclerk_control_plane::load_node(&library, &node_id)
                .await
                .map_err(events_error)?;
            operator_actor()
        }
        NodeAdminCaller::NodeOwner { user_id } => {
            bookclerk_control_plane::verify_node_owner(&library, user_id, &node_id)
                .await
                .map_err(events_error)?
        }
    };
    let document =
        bookclerk_control_plane::update_node_runtime(&library, &actor, &node_id, |runtime| {
            if let Some(label) = &body.label {
                runtime.label.clone_from(label);
            }
            if let Some(percent) = body.cpu_budget_percent {
                runtime.cpu_budget_percent = percent;
            }
            if let Some(percent) = body.memory_budget_percent {
                runtime.memory_budget_percent = percent;
            }
            if let Some(schedulable) = body.schedulable {
                runtime.schedulable = schedulable;
            }
            if let Some(budget) = body.cache_budget_bytes {
                runtime.cache_budget_bytes = budget;
            }
            if let Some(gpu) = body.gpu {
                runtime.gpu = gpu;
            }
        })
        .await
        .map_err(events_error)?;
    Ok(Json(NodeRuntimeChanged {
        node_id,
        revision: document.revision,
        runtime: document.body,
    }))
}

/// `PUT /api/config/nodes/{node_id}/labels` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutNodeLabels {
    /// The node's complete operator label set.
    #[schema(example = json!(["region=eu", "gpu"]))]
    labels: Vec<String>,
}

/// `PUT /api/config/nodes/{node_id}/labels`: replace a node's placement
/// labels. The scheduler re-plans on the wakeup this publishes.
#[utoipa::path(
    put,
    path = "/api/config/nodes/{node_id}/labels",
    params(("node_id" = String, Path, description = "Node id.")),
    request_body = PutNodeLabels,
    responses(
        (status = 200, description = "The node after the change.", body = NodeView),
        (status = 400, description = "The body is invalid, or a label is malformed.", body = ErrorMessage, example = json!({"error": "invalid configuration: label `Region=EU` must be `name` or `name=value` using lowercase letters, digits, and `._/-` (at most 63 bytes)"})),
        (status = 404, description = "No such node.", body = ErrorMessage, example = json!({"error": "node 9b1c7d2e-4f3a-4b6c-8d1e-2f3a4b5c6d7e not found"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_node_labels(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(node_id): axum::extract::Path<String>,
    Json(body): Json<PutNodeLabels>,
) -> Result<Json<NodeView>, Response> {
    let cfg = state.config.read().await.clone();
    let this_node = this_node_id(&cfg)?;
    let library = state.library_snapshot().await;
    let node = bookclerk_control_plane::set_node_labels(
        &library,
        &operator_actor(),
        node_id.trim(),
        &body.labels,
    )
    .await
    .map_err(events_error)?;
    let statuses = node_statuses(&library).await?;
    Ok(Json(
        node_view(&library, &node, &this_node, statuses.get(&node.node_id)).await?,
    ))
}

/// `PUT /api/config/nodes/{node_id}/owner` body: the owner after the
/// change.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct NodeOwnerChanged {
    /// Node id.
    #[schema(example = "node-7f3a9c")]
    node_id: String,
    /// User id of the owner; `null` when cleared.
    #[schema(example = 7)]
    owner_user_id: Option<i64>,
}

/// `PUT /api/config/nodes/{node_id}/owner` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutNodeOwner {
    /// User who owns the node, or `null` to clear.
    #[schema(example = 7)]
    user_id: Option<i64>,
}

/// `PUT /api/config/nodes/{node_id}/owner`: assign or clear a node's owner.
/// The owner may then edit that node's runtime settings without operator
/// authority.
#[utoipa::path(
    put,
    path = "/api/config/nodes/{node_id}/owner",
    params(("node_id" = String, Path, description = "Node id.")),
    request_body = PutNodeOwner,
    responses(
        (status = 200, description = "The node's owner after the change.", body = NodeOwnerChanged),
        (status = 400, description = "The user is disabled and cannot own a node.", body = ErrorMessage, example = json!({"error": "user 42 is disabled and cannot own a node"})),
        (status = 404, description = "No such node or user.", body = ErrorMessage, example = json!({"error": "user 42 not found"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_node_owner(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(node_id): axum::extract::Path<String>,
    Json(body): Json<PutNodeOwner>,
) -> Result<Json<NodeOwnerChanged>, Response> {
    let library = state.library_snapshot().await;
    let node = bookclerk_control_plane::set_node_owner(
        &library,
        &operator_actor(),
        node_id.trim(),
        body.user_id,
    )
    .await
    .map_err(events_error)?;
    Ok(Json(NodeOwnerChanged {
        node_id: node.node_id,
        owner_user_id: node.owner_user_id,
    }))
}

/// `PUT /api/config/plugin-instances/{id}/placement` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PutPluginPlacement {
    /// Nodes that should run the instance: a number (0 stops every
    /// replica) or `"all"`.
    #[schema(schema_with = crate::openapi::replicas_schema)]
    replicas: bookclerk_control_plane::Replicas,
    /// Label constraints (`name`, `name=value`, `!name`).
    #[serde(default)]
    #[schema(example = json!(["region=eu", "!gpu"]))]
    constraints: Vec<String>,
    /// Current revision to replace; omit (or 0) to create.
    #[serde(default)]
    #[schema(example = 4)]
    expected_revision: Option<i64>,
}

/// `PUT /api/config/plugin-instances/{id}/placement` body: the placement
/// after the write.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginPlacementChanged {
    /// Instance the scheduler now places.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// The stored intent and the last scheduler pass's result.
    placement: PlacementView,
}

/// `DELETE /api/config/plugin-instances/{id}/placement` body.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginPlacementDeleted {
    /// Instance that is hand-managed again.
    #[schema(example = "3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    plugin_instance_id: String,
    /// True when a placement existed and was removed; false when the
    /// instance was hand-managed already.
    #[schema(example = true)]
    deleted: bool,
}

/// `PUT /api/config/plugin-instances/{id}/placement`: hand the instance's
/// deployments to the scheduler with a replica count and constraints.
#[utoipa::path(
    put,
    path = "/api/config/plugin-instances/{id}/placement",
    params(("id" = String, Path, description = "Plugin instance id.")),
    request_body = PutPluginPlacement,
    responses(
        (status = 200, description = "The scheduler now places the instance.", body = PluginPlacementChanged),
        (status = 400, description = "The body is invalid.", body = ErrorMessage, example = json!({"error": "invalid configuration: replicas must be at most 64"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 409, description = "`expected_revision` is not the current revision.", body = RevisionConflict, example = json!({"error": "revision_conflict", "current_revision": 7})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_plugin_placement_route(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<PutPluginPlacement>,
) -> Result<Json<PluginPlacementChanged>, Response> {
    use bookclerk_control_plane::{
        put_plugin_placement, PlacementSpec, PlacementWrite, PluginInstanceId,
    };
    let instance_id = PluginInstanceId::parse(&id).map_err(events_error)?;
    let library = state.library_snapshot().await;
    let spec = PlacementSpec {
        replicas: body.replicas,
        constraints: body.constraints,
    };
    match put_plugin_placement(
        &library,
        &operator_actor(),
        &instance_id,
        &spec,
        body.expected_revision,
    )
    .await
    .map_err(events_error)?
    {
        PlacementWrite::Applied(placement) => Ok(Json(PluginPlacementChanged {
            plugin_instance_id: instance_id.to_string(),
            placement: PlacementView::from(placement),
        })),
        PlacementWrite::Conflict { current_revision } => Err(conflict(current_revision)),
    }
}

/// `DELETE /api/config/plugin-instances/{id}/placement`: return the
/// instance to hand-managed deployments; its deployments stay as they
/// are.
#[utoipa::path(
    delete,
    path = "/api/config/plugin-instances/{id}/placement",
    params(("id" = String, Path, description = "Plugin instance id.")),
    responses(
        (status = 200, description = "The instance is back to manual deployment.", body = PluginPlacementDeleted),
        (status = 400, description = "The id is not a plugin instance id.", body = ErrorMessage, example = json!({"error": "invalid plugin instance id: expected a UUID"})),
        (status = 404, description = "No such instance.", body = ErrorMessage, example = json!({"error": "plugin instance 3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b not found"})),
        (status = 500, description = "The configuration could not be read or written.", body = ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn delete_plugin_placement_route(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<PluginPlacementDeleted>, Response> {
    use bookclerk_control_plane::{delete_plugin_placement, PluginInstanceId};
    let instance_id = PluginInstanceId::parse(&id).map_err(events_error)?;
    let library = state.library_snapshot().await;
    let deleted = delete_plugin_placement(&library, &operator_actor(), &instance_id)
        .await
        .map_err(events_error)?;
    Ok(Json(PluginPlacementDeleted {
        plugin_instance_id: instance_id.to_string(),
        deleted,
    }))
}

/// 409 body carrying the revision that won.
fn conflict(current_revision: i64) -> Response {
    (
        StatusCode::CONFLICT,
        Json(RevisionConflict {
            error: "revision_conflict",
            current_revision,
        }),
    )
        .into_response()
}

pub use bookclerkd_core::config_authority::events_error;

/// In-memory daemon state for control-plane publication tests, with this
/// daemon's hooks (`bookclerkd_core::test_support::control_plane_test_state`).
#[cfg(any(test, feature = "test-support"))]
pub fn control_plane_test_state(store: LibraryStore, config: bookclerk_config::Config) -> AppState {
    let state = bookclerkd_core::test_support::control_plane_test_state(store, config);
    crate::daemon_hooks::install(&state);
    state
}
