//! `/api/observability/*`: read-only SQL over the local observability store.
//!
//! The store is a plugin (`[observability] store = true`) that keeps this
//! node's logs, spans and metrics; these routes hand it a query and show
//! the answer the host checked (`checked_query_rows`). Only the operator
//! and Administrators may query: stored records can name people, books and
//! paths.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_plugin_abi::observability::{CheckedQueryRows, QueryCell, EXTRA_ROWS_REFUSED};
use bookclerk_plugin_abi::{
    ObservabilityHotRequest, ObservabilityQuery, PluginError, PluginErrorCode,
    MAX_OBSERVABILITY_QUERY_ROWS,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::observability_fanout::{tables_named, FanOut, PartialNode};
use bookclerkd_core::route_budgets::{QUERY_HANDLER_DEADLINE, STORE_CALL, TRACE_HANDLER_DEADLINE};
use tokio::time::Instant;

/// Rows a query answers when the request names no `max_rows`.
const DEFAULT_MAX_ROWS: u32 = 1_000;
/// How far back a query reads when the request names no `start`, in hours.
const DEFAULT_QUERY_HOURS: i64 = 1;
/// How far back a trace lookup reads when the request names no `start`.
const DEFAULT_TRACE_HOURS: i64 = 24;
/// Most spans or log records a trace lookup answers.
const TRACE_ROWS: u32 = 5_000;

/// JSON body for `POST /api/observability/query`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ObservabilityQueryRequest {
    /// One SQL `SELECT` over the `logs`, `spans` and `metrics` tables.
    #[schema(
        example = "SELECT time, level, body FROM logs WHERE level = 'ERROR' ORDER BY time DESC"
    )]
    sql: String,
    /// RFC 3339 time of the oldest record to read; an hour ago by default.
    #[serde(default)]
    #[schema(example = "2026-12-09T09:00:00Z")]
    start: Option<String>,
    /// RFC 3339 time to read up to (exclusive); no limit by default.
    #[serde(default)]
    #[schema(example = "2026-12-09T10:00:00Z")]
    end: Option<String>,
    /// Most rows to answer, 1 to 10000; 1000 by default.
    #[serde(default)]
    #[schema(example = 100)]
    max_rows: Option<u32>,
    /// The store's destination name, when more than one runs here; the
    /// first by name otherwise.
    #[serde(default)]
    #[schema(example = "store")]
    store: Option<String>,
}

/// Query parameters of `GET /api/observability/traces/{trace_id}`.
#[derive(Debug, Deserialize, Default, utoipa::ToSchema, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct TraceQuery {
    /// RFC 3339 time of the oldest record to read; a day ago by default.
    #[serde(default)]
    start: Option<String>,
    /// RFC 3339 time to read up to (exclusive); no limit by default.
    #[serde(default)]
    end: Option<String>,
    /// The store's destination name, when more than one runs here.
    #[serde(default)]
    store: Option<String>,
}

/// The rows one query answered.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct QueryAnswer {
    /// Column names in result order.
    #[schema(example = json!(["time", "level", "body"]))]
    columns: Vec<String>,
    /// The rows, one string, number, boolean or null per column.
    /// Timestamps are RFC 3339 text in UTC.
    #[schema(value_type = Vec<Vec<serde_json::Value>>, example = json!([["2026-12-09T09:41:07.120000000Z", "ERROR", "scan failed"]]))]
    rows: Vec<Vec<serde_json::Value>>,
    /// Whether rows were left out (more matched than `max_rows`, or the
    /// answer did not fit the store's reply).
    #[schema(example = false)]
    truncated: bool,
}

impl From<CheckedQueryRows> for QueryAnswer {
    fn from(rows: CheckedQueryRows) -> Self {
        Self {
            columns: rows.columns,
            rows: rows
                .rows
                .into_iter()
                .map(|row| row.into_iter().map(cell_json).collect())
                .collect(),
            truncated: rows.truncated,
        }
    }
}

/// A checked cell as JSON.
fn cell_json(cell: QueryCell) -> serde_json::Value {
    match cell {
        QueryCell::Null => serde_json::Value::Null,
        QueryCell::Bool(value) => serde_json::Value::Bool(value),
        QueryCell::Number(value) => serde_json::Value::Number(value),
        QueryCell::Text(value) => serde_json::Value::String(value),
    }
}

/// Body of `POST /api/observability/query`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ObservabilityQueryResponse {
    /// The store that answered, by destination name.
    #[schema(example = "store")]
    store: String,
    /// The answer.
    #[serde(flatten)]
    answer: QueryAnswer,
    /// Other nodes whose last minutes (the rows their stores had not yet
    /// written to files) the answer lacks: they did not answer in time,
    /// could not, run another Bookclerk version, or sent rows that did not
    /// fit what the query could still read after the store's own files and
    /// the other nodes' rows. Node `*` means the other replicas could not
    /// be listed, so none was asked. Empty when every eligible node's contribution was available.
    partial: Vec<PartialNode>,
}

/// Body of `GET /api/observability/traces/{trace_id}`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct TraceResponse {
    /// The store that answered, by destination name.
    #[schema(example = "store")]
    store: String,
    /// The trace's spans, oldest first.
    spans: QueryAnswer,
    /// The log records written inside the trace, oldest first.
    logs: QueryAnswer,
    /// Other nodes whose last minutes the answer lacks, as in a query.
    partial: Vec<PartialNode>,
}

/// An error response.
fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(ErrorMessage::new(message.into()))).into_response()
}

/// The status a store's refusal answers with.
fn plugin_status(err: &PluginError) -> StatusCode {
    match err.code {
        PluginErrorCode::InvalidParams | PluginErrorCode::LimitExceeded => StatusCode::BAD_REQUEST,
        PluginErrorCode::Unavailable
        | PluginErrorCode::DeadlineExceeded
        | PluginErrorCode::RateLimited
        | PluginErrorCode::Cancelled => StatusCode::SERVICE_UNAVAILABLE,
        PluginErrorCode::Unauthorized
        | PluginErrorCode::Forbidden
        | PluginErrorCode::NotFound
        | PluginErrorCode::Unsupported
        | PluginErrorCode::Internal
        | PluginErrorCode::PayloadTooLarge
        | PluginErrorCode::InvalidCursor
        | PluginErrorCode::Conflict
        | PluginErrorCode::NetworkNotGranted
        | PluginErrorCode::TransactionAborted
        | PluginErrorCode::OutcomeUnknown
        | PluginErrorCode::Unknown => StatusCode::BAD_GATEWAY,
    }
}

/// An RFC 3339 time as nanoseconds since the epoch.
fn parse_time(field: &str, value: &str) -> Result<u64, Response> {
    let bad = || {
        error(
            StatusCode::BAD_REQUEST,
            format!("`{field}` must be an RFC 3339 time such as 2026-12-09T10:00:00Z"),
        )
    };
    let at = DateTime::parse_from_rfc3339(value).map_err(|_| bad())?;
    let nanos = at.timestamp_nanos_opt().ok_or_else(bad)?;
    u64::try_from(nanos).map_err(|_| bad())
}

/// The range a request reads: `start` (default `default_hours` ago) to
/// `end` (default unbounded, 0).
fn range(
    start: Option<&str>,
    end: Option<&str>,
    default_hours: i64,
) -> Result<(u64, u64), Response> {
    let start = match start {
        Some(value) => parse_time("start", value)?,
        None => {
            let since = Utc::now() - chrono::Duration::hours(default_hours);
            since
                .timestamp_nanos_opt()
                .and_then(|n| u64::try_from(n).ok())
                .unwrap_or(0)
        }
    };
    let end = end.map(|value| parse_time("end", value)).transpose()?;
    let end = end.unwrap_or(0);
    if end != 0 && end <= start {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "`end` must come after `start`",
        ));
    }
    Ok((start, end))
}

/// The answer when the store, or the look for it, outlasted the request's
/// deadline.
fn too_slow() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "the observability store did not answer in time; try again or narrow the query",
    )
}

/// The instant `after` from now: a request's deadline.
fn deadline(after: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(after).unwrap_or(now)
}

/// `until`, less `reserved` for what comes after.
fn before(until: Instant, reserved: Duration) -> Instant {
    until.checked_sub(reserved).unwrap_or(until)
}

/// A store found for a request: its name, its plugin instance id and the
/// integration that runs it here.
type FoundStore = (String, String, Arc<dyn bookclerk_integrations::Integration>);

/// The store to ask (the one named, or the first by name), looked up by
/// `until`.
async fn find_store(
    state: &AppState,
    name: Option<&str>,
    until: Instant,
) -> Result<FoundStore, Response> {
    tokio::time::timeout_at(until, look_up_store(state, name))
        .await
        .unwrap_or_else(|_| Err(too_slow()))
}

/// [`find_store`], without a deadline.
async fn look_up_store(state: &AppState, name: Option<&str>) -> Result<FoundStore, Response> {
    let library = state.library_snapshot().await;
    let running = crate::observability::running_destinations(state, &library)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let mut stores: Vec<(&String, &bookclerk_observability::RunningDestination)> = running
        .unique
        .iter()
        .filter(|(_, destination)| destination.manifest.store)
        .collect();
    stores.sort_by(|a, b| a.0.cmp(b.0));
    let chosen = match name {
        Some(name) => stores.into_iter().find(|(store, _)| store.as_str() == name),
        None => stores.into_iter().next(),
    };
    let Some((store, destination)) = chosen else {
        let message = match name {
            Some(name) => format!("no observability store named `{name}` runs on this node"),
            None => "no observability store runs on this node".to_string(),
        };
        return Err(error(StatusCode::NOT_FOUND, message));
    };
    let integration = {
        let integrations = state.integrations.read().await;
        integrations
            .all()
            .iter()
            .find(|i| i.plugin_instance_id() == Some(destination.key.0.as_str()))
            .cloned()
    };
    let integration = integration.ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "the observability store stopped; try again",
        )
    })?;
    Ok((store.clone(), destination.key.0.clone(), integration))
}

/// Asks the store's other replicas for their rows in memory of `tables`
/// in `[start, end)`, for a request that must be done by `until`.
async fn fan_out(
    state: &AppState,
    instance: &str,
    tables: Vec<String>,
    (start, end): (u64, u64),
    until: Instant,
) -> FanOut {
    if tables.is_empty() {
        return FanOut::default();
    }
    crate::observability_fanout::ask_replicas(
        state,
        instance,
        ObservabilityHotRequest {
            tables,
            start_time_unix_nano: start,
            end_time_unix_nano: end,
            max_bytes: 0,
        },
        until,
    )
    .await
}

/// Sends one query to `integration` and waits for its answer until
/// `until`, the wait for its session included.
///
/// # Returns
///
/// The rows, or the store's own refusal.
///
/// # Errors
///
/// The response when the store could not be asked or did not answer.
async fn ask(
    integration: &Arc<dyn bookclerk_integrations::Integration>,
    request: ObservabilityQuery,
    until: Instant,
) -> Result<Result<CheckedQueryRows, PluginError>, Response> {
    tokio::time::timeout_at(until, integration.observability_query(request, until))
        .await
        .map_err(|_| too_slow())?
        .map_err(|err| error(StatusCode::BAD_GATEWAY, err.to_string()))
}

/// Sends one query to `integration` with what the other replicas handed
/// over in `others`. When the store cannot read their rows (a replica on
/// another store version, say), asks once more without them and names the
/// nodes that sent them partial, so one replica cannot fail every query.
/// Nodes whose files the store left out are named too.
///
/// # Arguments
///
/// * `integration` - The store.
/// * `request` - The query; what the replicas handed over is filled in.
/// * `tables` - The tables it reads, whose rows it is sent.
/// * `others` - What the replicas handed over.
/// * `until` - When both tries must be done. The first leaves time for the
///   second.
async fn ask_with_others(
    integration: &Arc<dyn bookclerk_integrations::Integration>,
    mut request: ObservabilityQuery,
    tables: &[String],
    others: &mut FanOut,
    until: Instant,
) -> Result<QueryAnswer, Response> {
    let carries_rows = others.fill(&mut request, tables);
    let first = if carries_rows {
        match ask(integration, request.clone(), before(until, STORE_CALL)).await? {
            Err(err) if err.message.starts_with(EXTRA_ROWS_REFUSED) => {
                let reason = format!("the store could not read its rows: {}", err.message);
                others.drop_rows(tables, &reason);
                others.fill(&mut request, tables);
                None
            }
            answer => Some(answer),
        }
    } else {
        None
    };
    let answer = match first {
        Some(answer) => answer,
        None => ask(integration, request, until).await?,
    };
    let rows = answer.map_err(|err| error(plugin_status(&err), err.message))?;
    others.name_omitted(&rows.omitted_keys);
    Ok(rows.into())
}

/// `POST /api/observability/query`.
#[utoipa::path(
    post,
    path = "/api/observability/query",
    request_body = ObservabilityQueryRequest,
    responses(
        (status = 200, description = "The rows the store answered.", body = ObservabilityQueryResponse),
        (status = 400, description = "The SQL does not parse or plan, is not read-only, names a table the store does not keep, the range is not RFC 3339, or the range holds too many files.", body = ErrorMessage, example = json!({"error": "no table `users`; the store keeps logs, spans and metrics"})),
        (status = 404, description = "No observability store runs on this node.", body = ErrorMessage, example = json!({"error": "no observability store runs on this node"})),
        (status = 502, description = "The store failed or answered something the host refused.", body = ErrorMessage, example = json!({"error": "the answer has 0 columns; 1 to 256 are allowed"})),
        (status = 503, description = "The store could not read its bucket, or stopped.", body = ErrorMessage, example = json!({"error": "could not list logs/2026/12/09/: unavailable"})),
    ),
)]
pub(crate) async fn post_observability_query(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ObservabilityQueryRequest>,
) -> Result<Json<ObservabilityQueryResponse>, Response> {
    // One deadline from here on, inside the route's own, so what is slow
    // takes time from what comes after rather than from the answer.
    let until = deadline(QUERY_HANDLER_DEADLINE);
    let max_rows = body.max_rows.unwrap_or(DEFAULT_MAX_ROWS);
    if max_rows == 0 || max_rows > MAX_OBSERVABILITY_QUERY_ROWS {
        return Err(error(
            StatusCode::BAD_REQUEST,
            format!("`max_rows` is 1 to {MAX_OBSERVABILITY_QUERY_ROWS}"),
        ));
    }
    let (start, end) = range(
        body.start.as_deref(),
        body.end.as_deref(),
        DEFAULT_QUERY_HOURS,
    )?;
    let (store, instance, integration) = find_store(&state, body.store.as_deref(), until).await?;
    let tables = tables_named(&body.sql);
    let mut others = fan_out(&state, &instance, tables.clone(), (start, end), until).await;
    let answer = ask_with_others(
        &integration,
        ObservabilityQuery {
            sql: body.sql,
            start_time_unix_nano: start,
            end_time_unix_nano: end,
            max_rows,
            ..ObservabilityQuery::default()
        },
        &tables,
        &mut others,
        until,
    )
    .await?;
    Ok(Json(ObservabilityQueryResponse {
        store,
        answer,
        partial: others.partial,
    }))
}

/// A trace id as the store keeps it: 32 lower-case hex digits.
fn trace_id(raw: &str) -> Option<String> {
    (raw.len() == 32 && raw.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| raw.to_ascii_lowercase())
}

/// `GET /api/observability/traces/{trace_id}`.
#[utoipa::path(
    get,
    path = "/api/observability/traces/{trace_id}",
    params(
        ("trace_id" = String, Path, description = "The trace id: 32 hex digits."),
        TraceQuery,
    ),
    responses(
        (status = 200, description = "The trace's spans and the log records written inside it.", body = TraceResponse),
        (status = 400, description = "The trace id is not 32 hex digits, or the range is not RFC 3339 or holds too many files.", body = ErrorMessage, example = json!({"error": "a trace id is 32 hex digits"})),
        (status = 404, description = "No observability store runs on this node.", body = ErrorMessage, example = json!({"error": "no observability store runs on this node"})),
        (status = 502, description = "The store failed or answered something the host refused.", body = ErrorMessage, example = json!({"error": "the rows are not a JSON array of arrays of scalars"})),
        (status = 503, description = "The store could not read its bucket, or stopped.", body = ErrorMessage, example = json!({"error": "could not list spans/2026/12/09/: unavailable"})),
    ),
)]
pub(crate) async fn get_observability_trace(
    State(state): State<Arc<AppState>>,
    Path(raw): Path<String>,
    Query(query): Query<TraceQuery>,
) -> Result<Json<TraceResponse>, Response> {
    let until = deadline(TRACE_HANDLER_DEADLINE);
    let id = trace_id(&raw)
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "a trace id is 32 hex digits"))?;
    let (start, end) = range(
        query.start.as_deref(),
        query.end.as_deref(),
        DEFAULT_TRACE_HOURS,
    )?;
    let (store, instance, integration) = find_store(&state, query.store.as_deref(), until).await?;
    let mut others = fan_out(
        &state,
        &instance,
        vec!["spans".into(), "logs".into()],
        (start, end),
        until,
    )
    .await;
    let request = |sql: String| ObservabilityQuery {
        sql,
        start_time_unix_nano: start,
        end_time_unix_nano: end,
        max_rows: TRACE_ROWS,
        ..ObservabilityQuery::default()
    };
    // `id` is hex digits only, so it is safe inside the literal.
    let spans_sql = format!("SELECT * FROM spans WHERE trace_id = '{id}' ORDER BY start_time");
    // The logs still need up to two calls after the spans.
    let spans_until = before(until, STORE_CALL.saturating_mul(2));
    let spans = ask_with_others(
        &integration,
        request(spans_sql),
        &["spans".into()],
        &mut others,
        spans_until,
    )
    .await?;
    let logs_sql = format!("SELECT * FROM logs WHERE trace_id = '{id}' ORDER BY time");
    let logs = ask_with_others(
        &integration,
        request(logs_sql),
        &["logs".into()],
        &mut others,
        until,
    )
    .await?;
    Ok(Json(TraceResponse {
        store,
        spans,
        logs,
        partial: others.partial,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::observability_fanout::Contribution;
    use http_body_util::BodyExt;
    use serde_json::json;

    /// The status and JSON body of a response.
    async fn body_of(response: Response) -> (StatusCode, serde_json::Value) {
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[test]
    fn trace_ids_are_32_hex_digits() {
        assert_eq!(
            trace_id(&"AB".repeat(16)).as_deref(),
            Some(&*"ab".repeat(16))
        );
        assert_eq!(trace_id("abc"), None);
        assert_eq!(trace_id(&format!("{}'--", "a".repeat(29))), None);
        assert_eq!(trace_id(&"g".repeat(32)), None);
    }

    #[test]
    fn ranges_default_and_check_their_order() {
        let (start, end) = range(None, None, 1).unwrap();
        assert!(start > 0);
        assert_eq!(end, 0);
        let (start, end) = range(
            Some("2026-12-09T09:00:00Z"),
            Some("2026-12-09T10:00:00+00:00"),
            1,
        )
        .unwrap();
        assert_eq!(start, 1_796_806_800_000_000_000);
        assert_eq!(end, 1_796_810_400_000_000_000);
        assert!(range(
            Some("2026-12-09T10:00:00Z"),
            Some("2026-12-09T09:00:00Z"),
            1
        )
        .is_err());
        assert!(range(Some("yesterday"), None, 1).is_err());
        assert!(range(Some("1960-01-01T00:00:00Z"), None, 1).is_err());
    }

    #[test]
    fn store_refusals_map_to_statuses() {
        assert_eq!(
            plugin_status(&PluginError::invalid_params("x")),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            plugin_status(&PluginError::unavailable("x")),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            plugin_status(&PluginError::internal("x")),
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn checked_cells_become_json() {
        let answer = QueryAnswer::from(CheckedQueryRows {
            columns: vec!["a".into(), "b".into(), "c".into(), "d".into()],
            rows: vec![vec![
                QueryCell::Null,
                QueryCell::Bool(true),
                QueryCell::Number(3.into()),
                QueryCell::Text("x".into()),
            ]],
            truncated: true,
            omitted_keys: vec![],
        });
        assert_eq!(
            serde_json::to_value(&answer).unwrap(),
            json!({"columns": ["a", "b", "c", "d"], "rows": [[null, true, 3, "x"]], "truncated": true})
        );
    }

    /// A store that answers every query with the scripted reply and
    /// records the SQL it was asked.
    pub(crate) struct FakeStore {
        /// The plugin instance it runs as.
        pub(crate) instance: String,
        /// The reply to every query.
        reply: Result<CheckedQueryRows, PluginError>,
        /// The SQL of every query.
        pub(crate) asked: std::sync::Mutex<Vec<ObservabilityQuery>>,
        /// How long it takes to answer a query.
        takes: Duration,
        /// The answer to every `hotRows` ask.
        pub(crate) hot: std::sync::Mutex<
            Option<Result<bookclerk_plugin_abi::observability::CheckedHotRows, PluginError>>,
        >,
    }

    #[async_trait::async_trait]
    impl bookclerk_integrations::Integration for FakeStore {
        fn id(&self) -> &str {
            "store"
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            Some(&self.instance)
        }

        fn observability_destination(
            &self,
        ) -> Option<bookclerk_plugin_manifest::ObservabilityManifest> {
            serde_json::from_value(json!({
                "signals": ["logs", "traces", "metrics"],
                "encoding": "otlp-protobuf",
                "store": true
            }))
            .ok()
        }

        async fn observability_query(
            &self,
            request: ObservabilityQuery,
            until: Instant,
        ) -> bookclerk_integrations::Result<Result<CheckedQueryRows, PluginError>> {
            // Rows with no bytes stand for another replica's rows this
            // store cannot decode.
            let unreadable = request.extra_rows.iter().any(|t| t.parquet.is_empty());
            self.asked.lock().unwrap().push(request);
            assert!(until > Instant::now(), "asked past the deadline");
            tokio::time::sleep(self.takes).await;
            if unreadable {
                return Ok(Err(PluginError::invalid_params(format!(
                    "{EXTRA_ROWS_REFUSED}: not this store's columns"
                ))));
            }
            Ok(self.reply.clone())
        }

        async fn observability_hot_rows(
            &self,
            _request: ObservabilityHotRequest,
            _until: Instant,
        ) -> bookclerk_integrations::Result<
            Result<bookclerk_plugin_abi::observability::CheckedHotRows, PluginError>,
        > {
            match self.hot.lock().unwrap().clone() {
                Some(answer) => Ok(answer),
                None => Err(bookclerk_integrations::IntegrationError::message("stopped")),
            }
        }

        async fn start(
            &self,
            _ctx: bookclerk_integrations::IntegrationContext,
        ) -> bookclerk_integrations::Result<()> {
            Ok(())
        }

        async fn deliver_domain_event(
            &self,
            _event: bookclerk_plugin_abi::DomainEvent,
        ) -> bookclerk_integrations::Result<bookclerk_plugin_abi::EventResult> {
            Ok(bookclerk_plugin_abi::EventResult::Ack)
        }

        async fn health(
            &self,
        ) -> bookclerk_integrations::Result<bookclerk_integrations::IntegrationHealth> {
            Ok(bookclerk_integrations::IntegrationHealth {
                id: "store".into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }
    }

    /// A daemon with no store running, and its library.
    pub(crate) async fn daemon() -> (
        Arc<AppState>,
        bookclerk_library::LibraryStore,
        tempfile::TempDir,
    ) {
        let (store, _session, mut config, files) = crate::test_support::enrolled().await;
        config.paths = Some(bookclerk_config::Paths::from_files_dir(
            files.path().to_path_buf(),
        ));
        let state = Arc::new(crate::config_authority::control_plane_test_state(
            store.clone(),
            config,
        ));
        (state, store, files)
    }

    /// Runs a fake store named `name` answering `reply`.
    pub(crate) async fn run_store(
        state: &AppState,
        library: &bookclerk_library::LibraryStore,
        name: &str,
        reply: Result<CheckedQueryRows, PluginError>,
    ) -> Arc<FakeStore> {
        let instance = bookclerk_control_plane::create_plugin_instance(
            library,
            &bookclerk_control_plane::ConfigActor::Bootstrap,
            "platform:bookclerk/store",
            name,
        )
        .await
        .unwrap();
        let fake = Arc::new(FakeStore {
            instance: instance.id.as_str().to_string(),
            reply,
            asked: std::sync::Mutex::new(Vec::new()),
            takes: Duration::ZERO,
            hot: std::sync::Mutex::new(None),
        });
        state.integrations.write().await.register(fake.clone());
        fake
    }

    /// A store that answers one row and takes `takes` for each query.
    fn slow_store(takes: Duration, omitted_keys: Vec<String>) -> Arc<FakeStore> {
        Arc::new(FakeStore {
            instance: "i".into(),
            reply: Ok(CheckedQueryRows {
                columns: vec!["n".into()],
                rows: vec![vec![QueryCell::Number(1.into())]],
                truncated: false,
                omitted_keys,
            }),
            asked: std::sync::Mutex::new(Vec::new()),
            takes,
            hot: std::sync::Mutex::new(None),
        })
    }

    /// What `node` handed over: rows of `table` the fake store refuses.
    fn unreadable(node: &str, table: &str) -> Contribution {
        Contribution {
            node: node.into(),
            tables: vec![bookclerk_plugin_abi::ObservabilityHotTable {
                table: table.into(),
                parquet: Vec::new(),
            }],
            skip_keys: vec![format!("after:{node}-1")],
            paged_out_keys: vec![],
        }
    }

    #[tokio::test]
    async fn unreadable_rows_from_a_replica_name_it_partial() {
        let fake = slow_store(Duration::ZERO, vec!["after:0c-1".into()]);
        let integration: Arc<dyn bookclerk_integrations::Integration> = fake.clone();
        let mut others = FanOut {
            contributions: vec![
                unreadable("node-b", "logs"),
                unreadable("node-s", "spans"),
                Contribution {
                    node: "node-c".into(),
                    paged_out_keys: vec!["after:0c-1".into()],
                    ..Contribution::default()
                },
            ],
            partial: Vec::new(),
        };
        let request = ObservabilityQuery {
            sql: "SELECT 1".into(),
            max_rows: 1,
            ..ObservabilityQuery::default()
        };
        let until = deadline(QUERY_HANDLER_DEADLINE);
        let answer = ask_with_others(&integration, request, &["logs".into()], &mut others, until)
            .await
            .expect("answered without the rows");
        assert_eq!(answer.rows.len(), 1);
        let asked = fake.asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0].extra_rows.len(), 1, "only the query's own table");
        assert!(asked[1].extra_rows.is_empty());
        assert!(asked[1].skip_keys.is_empty(), "no rows of this query came");
        assert_eq!(asked[1].paged_out_keys, ["after:0c-1"]);
        let partial: Vec<&str> = others.partial.iter().map(|p| p.node.as_str()).collect();
        assert_eq!(partial, ["node-b", "node-c"], "node-s sent only spans");
    }

    /// Serves the query route the way the daemon does, over `store`: its
    /// API deadline outside, and inside a handler that has already spent
    /// `spent` on finding the store and asking the other nodes.
    async fn through_the_middleware(store: Arc<FakeStore>, spent: Duration) -> Response {
        use tower::ServiceExt as _;
        let handler = move || {
            let store: Arc<dyn bookclerk_integrations::Integration> = store.clone();
            async move {
                let until = deadline(QUERY_HANDLER_DEADLINE);
                tokio::time::sleep(spent).await;
                let mut others = FanOut {
                    contributions: vec![unreadable("node-b", "logs")],
                    partial: Vec::new(),
                };
                let request = ObservabilityQuery::default();
                ask_with_others(&store, request, &["logs".into()], &mut others, until)
                    .await
                    .map(|answer| Json((answer, others.partial)))
            }
        };
        axum::Router::new()
            .route("/api/observability/query", axum::routing::post(handler))
            .layer(axum::middleware::from_fn(
                bookclerkd_core::api::api_timeout_middleware,
            ))
            .oneshot(
                axum::http::Request::post("/api/observability/query")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_refusal_still_leaves_time_for_the_answer_without_it() {
        // Finding the store and the fan-out took nearly all they may, and
        // the store takes nearly a whole call to refuse the rows and as
        // long again to answer without them.
        let store = slow_store(Duration::from_millis(29_500), vec![]);
        let spent = Duration::from_millis(12_900);
        let started = Instant::now();
        let (status, body) = body_of(through_the_middleware(store.clone(), spent).await).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(started.elapsed() > Duration::from_secs(70));
        assert_eq!(store.asked.lock().unwrap().len(), 2);
        assert_eq!(body[1][0]["node"], "node-b");
    }

    #[tokio::test(start_paused = true)]
    async fn a_store_that_never_answers_is_an_error_not_a_timeout() {
        let store = slow_store(Duration::from_secs(3_600), vec![]);
        let response = through_the_middleware(store, Duration::ZERO).await;
        let (status, body) = body_of(response).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            body["error"].as_str().unwrap().contains("in time"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn queries_and_traces_reach_the_store() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (state, library, _files) = daemon().await;
        let rows = CheckedQueryRows {
            columns: vec!["n".into()],
            rows: vec![vec![QueryCell::Number(1.into())]],
            truncated: false,
            omitted_keys: vec![],
        };
        let second = run_store(&state, &library, "zz", Ok(rows.clone())).await;
        let first = run_store(&state, &library, "aa", Ok(rows)).await;
        let body: ObservabilityQueryRequest = serde_json::from_value(json!({
            "sql": "SELECT count(*) AS n FROM logs",
            "start": "2026-12-09T09:00:00Z",
            "max_rows": 5
        }))
        .unwrap();
        let Json(answer) = post_observability_query(State(Arc::clone(&state)), Json(body))
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&answer).unwrap(),
            json!({"store": "aa", "columns": ["n"], "rows": [[1]], "truncated": false, "partial": []})
        );
        let asked = first.asked.lock().unwrap().clone();
        assert_eq!(asked[0].max_rows, 5);
        assert_eq!(asked[0].start_time_unix_nano, 1_796_806_800_000_000_000);
        assert_eq!(asked[0].end_time_unix_nano, 0);

        let id = "AB".repeat(16);
        let Json(trace) = get_observability_trace(
            State(Arc::clone(&state)),
            Path(id),
            Query(TraceQuery {
                store: Some("zz".into()),
                ..TraceQuery::default()
            }),
        )
        .await
        .unwrap();
        assert_eq!(trace.store, "zz");
        let asked = second.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 2);
        assert!(asked[0]
            .sql
            .contains(&format!("trace_id = '{}'", "ab".repeat(16))));
        assert!(asked[1].sql.starts_with("SELECT * FROM logs"));
    }

    #[tokio::test]
    async fn store_refusals_keep_their_message() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (state, library, _files) = daemon().await;
        run_store(
            &state,
            &library,
            "",
            Err(PluginError::invalid_params("no table `users`")),
        )
        .await;
        let body: ObservabilityQueryRequest =
            serde_json::from_value(json!({"sql": "SELECT * FROM users"})).unwrap();
        let response = post_observability_query(State(state), Json(body))
            .await
            .unwrap_err();
        let (status, body) = body_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "no table `users`");
    }

    #[tokio::test]
    async fn without_a_store_the_routes_answer_not_found() {
        let _dek = bookclerkd_core::test_support::process_dek_lock().await;
        let (state, _library, _files) = daemon().await;
        let body: ObservabilityQueryRequest =
            serde_json::from_value(json!({"sql": "SELECT 1"})).unwrap();
        let response = post_observability_query(State(Arc::clone(&state)), Json(body))
            .await
            .unwrap_err();
        let (status, body) = body_of(response).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "no observability store runs on this node");

        let body: ObservabilityQueryRequest =
            serde_json::from_value(json!({"sql": "SELECT 1", "max_rows": 0})).unwrap();
        let response = post_observability_query(State(Arc::clone(&state)), Json(body))
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let response = get_observability_trace(
            State(Arc::clone(&state)),
            Path("a".repeat(32)),
            Query(TraceQuery {
                store: Some("mine".into()),
                ..TraceQuery::default()
            }),
        )
        .await
        .unwrap_err();
        let (status, body) = body_of(response).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(
            body["error"],
            "no observability store named `mine` runs on this node"
        );
        let response = get_observability_trace(
            State(state),
            Path("nope".into()),
            Query(TraceQuery::default()),
        )
        .await
        .unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}
