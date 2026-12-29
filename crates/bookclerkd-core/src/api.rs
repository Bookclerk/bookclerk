//! The shared daemon state ([`AppState`]) and the request helpers every
//! route handler uses: the API deadline middleware, trace continuation, and
//! small answers shared across handlers. The router itself is assembled in
//! the daemon.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bookclerk_config::trace_context::TraceParent;
use bookclerk_config::{Config, ListenAddrs};
use bookclerk_integrations::IntegrationRegistry;
use bookclerk_library::{LibraryStore, NewTitleRequestSource};
use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
use bookclerk_source::SourceRegistry;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Notify, RwLock, Semaphore};
use tokio::time::timeout;
use tracing::{Instrument as _, Level};

use crate::auth::OperatorAuthState;

/// Shared daemon state.
pub struct AppState {
    /// Live daemon config swapped under `reload_lock`; handlers clone then drop the read lock.
    pub config: Arc<RwLock<Config>>,
    /// Shared library store; clone the handle and drop the lock before awaiting DB I/O.
    pub library: Arc<RwLock<LibraryStore>>,
    /// The database plugin guest loaded at startup. Reload refuses a config
    /// that names a different database target, so it is not replaced while
    /// the daemon runs.
    pub database_registry: Arc<RwLock<DatabaseRegistry>>,
    /// Wakes the durable job worker when a new row is admitted.
    pub job_notify: Arc<Notify>,
    /// How this node splits its machine between its own work and each
    /// library it is a branch of ([`crate::library_link::capacity`]).
    pub capacity: Arc<crate::library_link::capacity::CapacityShares>,
    /// Shared barrier covering admission, claim, and handler execution.
    ///
    /// Workers and admission hold a read permit. Reload no longer swaps the
    /// database, so the daemon itself never takes the write permit; tests
    /// take it to wait until no worker is between admission and claim.
    pub job_runtime: Arc<RwLock<()>>,
    /// Serialize scan/acquire work so jobs do not thrash the same accounts.
    ///
    /// This is about store rate limits and the shared `StorageIndex`, not about
    /// CPU: codec concurrency is bounded by the media worker pool instead.
    /// Letting independent books acquire in parallel needs a concurrency-safe
    /// storage index first.
    pub work_lock: Mutex<()>,
    /// Cap concurrent discover/embed work so ONNX load + inference cannot saturate
    /// the Tokio blocking pool (and starve accept / `/health`) under page refresh.
    pub discover_gate: Arc<Semaphore>,
    /// This node's in-memory index of the library's work vectors, read by
    /// search by meaning and "more like this".
    pub work_vectors: Arc<crate::work_vectors::WorkVectors>,
    /// The jobs Discover's event consumer last queued for a change the
    /// whole library reads.
    pub taste_jobs: crate::taste_jobs::TasteJobs,
    /// Loaded integration guests used by watchers, the portal, and listening sync.
    pub integrations: Arc<RwLock<IntegrationRegistry>>,
    /// Loaded storefront source guests used by scan, acquire, and discover.
    pub sources: Arc<RwLock<SourceRegistry>>,
    /// Loaded output destinations that receive acquire artifacts.
    pub destinations: Arc<RwLock<DestinationRegistry>>,
    /// Operator auth runtime (enabled flag + token + sessions). Replaced on reload.
    ///
    /// Readers clone the inner [`Arc`] and drop the `RwLock` immediately so login /
    /// authorize paths never hold the writer out across handler `.await`s.
    pub auth: Arc<RwLock<Arc<OperatorAuthState>>>,
    /// Serializes config reload so candidate runtime swaps are not interleaved.
    pub reload_lock: Mutex<()>,
    /// Wakes the HTTP server to rebind when `daemon.listen` changes on config reload.
    pub listen_reload: Arc<Notify>,
    /// Last successfully bound listen set; used to roll back a failed rebind.
    pub last_bound_listen: RwLock<Option<ListenAddrs>>,
    /// Addresses the web listeners hold now, which can be fewer than
    /// configured: an address another program has is skipped. Decides where
    /// a sign-in link may point (see [`crate::origin::sign_in_origin`]).
    pub bound_addrs: RwLock<Vec<std::net::SocketAddr>>,
    /// Optional tray handle so reload can refresh token / auth_enabled / listen.
    pub tray: RwLock<Option<bookclerk_tray::SharedTrayConfig>>,
    /// Single-use tray Open Bookclerk ticket (hash + deadline). Replaced on prepare; restart clears it.
    pub tray_handoff: Mutex<Option<TrayHandoffTicket>>,
    /// Guest sessions for deployed instances. One map for the process lifetime.
    pub deployment_runtime: OnceLock<Arc<bookclerk_plugin_host::LiveDeploymentRuntime>>,
    /// Where the node API's TLS listener is bound, while it is. That listener
    /// starts with the server and outlives config reloads, so a reload that
    /// turns auth off is checked against it as well as the new config.
    pub node_api_tls_bound: std::sync::Mutex<Option<std::net::SocketAddr>>,
    /// Counts replacements of [`Self::library`]; the library-link and clerk
    /// supervisors restart their host clients when it changes. Reload refuses
    /// a different database target, so the daemon does not bump it today.
    pub library_swaps: tokio::sync::watch::Sender<u64>,
    /// Membership last verified against deployment and grant authority.
    pub catalog_lease: Mutex<crate::event_worker::CatalogLease>,
    /// Signs cover URLs into same-origin paths and serves the processed
    /// images (`GET /api/covers/{token}/{size}`).
    pub covers: Arc<crate::covers::CoverService>,
    /// Signs store sample URLs into same-origin paths and keeps encoded
    /// book samples (`GET /api/samples/{token}`,
    /// `GET /api/library/editions/{id}/sample`).
    pub samples: Arc<crate::samples::SampleService>,
    /// The daemon's behavior that feature crates start through the state
    /// (see [`crate::hooks`]); set by the daemon when it builds the state.
    /// A state without it takes no branch copy and reconciles nothing.
    pub hooks: OnceLock<Arc<dyn crate::hooks::DaemonHooks>>,
}

/// Whose browser may use a one-time sign-in code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayHandoffHolder {
    /// Whoever was given the code: `bookclerk login` printed it for someone
    /// who may open it in any browser on this computer.
    AnyoneHere,
    /// Only a program of the user the daemon runs as: the tray opened that
    /// user's own browser, and the code may show in its command line.
    DaemonUser,
}

/// In-process tray Open Bookclerk ticket: hash of a one-time code plus expiry.
pub struct TrayHandoffTicket {
    /// SHA-256 hex of the plaintext code returned to the tray (never the code itself).
    pub code_hash: String,
    /// Instant after which GET must fail closed.
    pub deadline: Instant,
    /// Whose browser may use the code.
    pub holder: TrayHandoffHolder,
}

impl AppState {
    /// Cheap clone of the live library handle; drop the read lock before awaiting DB I/O.
    pub async fn library_snapshot(&self) -> LibraryStore {
        self.library.read().await.clone()
    }

    /// The storage registry with every slot's role read again from its
    /// stored `core.intake` document, for a routing decision (where an
    /// acquire writes, which drop folders are listed): a role changed since
    /// a guest started takes effect here, not at its next restart.
    pub async fn storage_registry(&self) -> tokio::sync::RwLockReadGuard<'_, DestinationRegistry> {
        let library = self.library_snapshot().await;
        let registry = self.destinations.read().await;
        registry.refresh_roles(&library).await;
        registry
    }

    /// Clone the live operator auth `Arc` and drop the lock before further `.await`s.
    pub async fn auth_snapshot(&self) -> Arc<OperatorAuthState> {
        self.auth.read().await.clone()
    }

    /// Reconciler session map for this process. The first call creates it.
    #[must_use]
    pub fn deployment_runtime(&self) -> Arc<bookclerk_plugin_host::LiveDeploymentRuntime> {
        self.deployment_runtime
            .get_or_init(|| {
                Arc::new(bookclerk_plugin_host::LiveDeploymentRuntime::new(
                    Arc::clone(&self.config),
                    Arc::clone(&self.library),
                    Arc::clone(&self.sources),
                    Arc::clone(&self.integrations),
                    Arc::clone(&self.destinations),
                ))
            })
            .clone()
    }
}

/// The request's one valid `traceparent` header, whoever sent it.
///
/// W3C trace context makes more than one `traceparent` invalid, so two or
/// more read as none, as does a malformed one. The caller decides whether
/// the sender may continue that trace.
///
/// # Arguments
///
/// * `headers` - The request's headers.
///
/// # Returns
///
/// The parsed `traceparent`, or `None`.
#[doc(hidden)]
pub fn single_traceparent(headers: &axum::http::HeaderMap) -> Option<TraceParent> {
    let mut values = headers.get_all(TRACEPARENT).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    TraceParent::parse(value.as_bytes())
}

/// Runs the rest of a request in the caller's trace, once the handler has
/// checked the caller's own credentials.
///
/// A route whose handler authenticates the caller itself (a node's signed
/// artifact request, an upload or copy grant, a portal session) is public
/// to the auth layers, so its `http.request` span starts a fresh trace
/// (see [`trusted_traceparent`]). Once the handler has admitted the caller,
/// it calls this: with a valid `traceparent` the work runs in a root
/// `http.authenticated` span that continues the caller's trace and names
/// the request's own trace in `request_trace_id`; the request's span logs
/// the trace it hands over as `linked_trace_id`. Without one the work runs
/// as it would have.
///
/// # Arguments
///
/// * `parent` - The admitted request's [`single_traceparent`], read before
///   the handler hands its headers on.
/// * `work` - The rest of the handler.
///
/// # Returns
///
/// What `work` answers.
#[doc(hidden)]
pub async fn in_callers_trace<F>(parent: Option<TraceParent>, work: F) -> F::Output
where
    F: std::future::Future,
{
    let Some(parent) = parent else {
        return work.await;
    };
    let request_trace = bookclerk_config::trace_context::traceparent_of(&tracing::Span::current());
    let span = tracing::span!(
        parent: None,
        Level::INFO,
        "http.authenticated",
        request_trace_id = tracing::field::Empty,
    );
    if let Some(request_trace) = &request_trace {
        span.record("request_trace_id", request_trace.trace_id_hex());
    }
    bookclerk_config::trace_context::set_remote_parent(&span, &parent);
    tracing::debug!(
        linked_trace_id = %parent.trace_id_hex(),
        "continuing the caller's trace after its credentials passed"
    );
    work.instrument(span).await
}

/// How long one browser sign-in page may take: the store's own page is
/// fetched through the plugin, and a slow store page should load rather than
/// be cut off.
const SIGN_IN_PAGE_BUDGET: Duration = Duration::from_secs(30);

/// The `text/plain` body of the 504 [`api_timeout_middleware`] returns.
#[doc(hidden)]
pub const API_TIMEOUT_MESSAGE: &str = "request timed out";

/// Enforces per-path API deadlines and returns 504 when a `/api/` handler overruns its budget.
#[doc(hidden)]
pub async fn api_timeout_middleware(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().to_string();
    // Keep `/health` free of the API timeout so liveness probes stay cheap.
    if path == "/health" || !path.starts_with("/api/") {
        return next.run(req).await;
    }
    // A host's streamed upload runs as long as its file takes; the handler
    // watches the job's fence instead. Only those PUTs: the commit is an
    // ordinary bounded request and keeps the normal deadline.
    if is_streamed_upload(req.method(), &path) {
        return next.run(req).await;
    }
    // Multi-store purchase / Audnexus detail work is intentionally slower than
    // the default control-plane budget; shelf cards batch these in the viewport.
    let budget = api_timeout_for_path(&path);
    let started = std::time::Instant::now();
    match timeout(budget, next.run(req)).await {
        Ok(res) => res,
        Err(_) => {
            tracing::warn!(
                %method,
                path,
                budget_secs = budget.as_secs(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "request timed out in api timeout middleware"
            );
            (StatusCode::GATEWAY_TIMEOUT, API_TIMEOUT_MESSAGE).into_response()
        }
    }
}

/// The largest body a sign-in request may have, in bytes: what axum's own
/// extractors allow.
const MAX_SIGN_IN_BODY: usize = 2 * 1024 * 1024;

/// Runs a request that signs someone in to its end even when the caller
/// hangs up or its deadline passes. The attempt is counted before it is
/// checked, so a handler that is dropped half way would leave an attempt
/// counted that nobody checked.
///
/// The body is read first, while the request can still be dropped, so a
/// caller who never finishes sending leaves nothing running.
///
/// # Arguments
///
/// * `req` - Any request; one [`signs_in`] does not name passes
///   straight through.
/// * `next` - The rest of the router.
///
/// # Returns
///
/// The handler's answer; 413 for a body over [`MAX_SIGN_IN_BODY`] and 400
/// for one that breaks off.
///
/// # Panics
///
/// Panics when the handler did, as it would without this layer.
#[doc(hidden)]
pub async fn finish_sign_ins(req: Request, next: Next) -> Response {
    if !signs_in(req.method(), req.uri().path()) {
        return next.run(req).await;
    }
    let (parts, body) = req.into_parts();
    let body = match axum::body::to_bytes(body, MAX_SIGN_IN_BODY).await {
        Ok(body) => body,
        Err(err) => {
            let too_long = std::error::Error::source(&err)
                .is_some_and(|source| source.is::<http_body_util::LengthLimitError>());
            return if too_long {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            }
            .into_response();
        }
    };
    let req = Request::from_parts(parts, axum::body::Body::from(body));
    finish(next.run(req)).await
}

/// Runs `work` to its end even when the caller stops waiting for it.
///
/// # Arguments
///
/// * `work` - What must not stop half way, such as checking a counted
///   attempt. Its waits need limits of their own.
///
/// # Returns
///
/// The answer of `work`, or 503 while the runtime shuts down.
///
/// # Panics
///
/// Panics when `work` did.
#[doc(hidden)]
pub async fn finish<F>(work: F) -> Response
where
    F: std::future::Future<Output = Response> + Send + 'static,
{
    match bookclerk_config::task::spawn(work).await {
        Ok(res) => res,
        Err(err) => match err.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        },
    }
}

/// Whether [`finish_sign_ins`] covers a request: those whose handler holds
/// a counted attempt while it checks a credential. Requests of someone who
/// is signed in are not among them: a change they gave up on, such as a new
/// set of recovery codes, must not be made without an answer. Neither is
/// the player sign-in, which reads its own, smaller body and then uses
/// [`finish`].
#[doc(hidden)]
pub fn signs_in(method: &axum::http::Method, path: &str) -> bool {
    *method == axum::http::Method::POST
        && matches!(
            path,
            "/api/auth/password"
                | "/api/auth/totp/login"
                | "/api/auth/passkeys/login/begin"
                | "/api/auth/passkeys/login/finish"
                | "/api/auth/password-reset/finish"
                | "/api/portal/redeem"
                | "/api/portal/login/integration"
        )
}

/// True for a host's streamed file upload, `PUT
/// /api/node/v1/uploads/{upload_id}/files/{index}`, the one request that
/// runs without the API deadline ([`api_timeout_middleware`]).
#[doc(hidden)]
pub fn is_streamed_upload(method: &axum::http::Method, path: &str) -> bool {
    *method == axum::http::Method::PUT
        && path
            .strip_prefix(bookclerk_node_proto::UPLOADS_PATH)
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(_, rest)| rest.starts_with("files/"))
}

/// Selects the request deadline in seconds for a control-plane path (8s default; longer for discover
/// and joining or leaving a library).
#[doc(hidden)]
pub fn api_timeout_for_path(path: &str) -> Duration {
    match path {
        "/api/discover/purchase-hints"
        | "/api/discover/purchase-hints/batch"
        | "/api/discover/title-meta"
        | "/api/discover/title-meta/batch"
        | "/api/discover/title-reviews"
        | "/api/discover/title-sample" => Duration::from_secs(25),
        // Parallel store searches (~7s each) + optional page enrich (~3.5s).
        "/api/discover/search" => Duration::from_secs(16),
        // Leave library waits for the library to hear `node.leaving`
        // (`library_link::LEAVE_NOTICE_TIMEOUT`, through a fresh connection
        // when no client runs) before it records the leave.
        "/api/config/join/leave" => Duration::from_secs(30),
        // A join redeems with the library (at most
        // `library_link::join::REDEEM_TIMEOUT`), then waits for the new
        // link's client (`library_link::start_link_now`).
        // Their own bounded waits add up to 29 s; the rest is margin for the
        // database round trips around them.
        "/api/config/join/callback" | "/api/config/join/invite" => Duration::from_secs(45),
        // Signing in with a library card reads the library, or redeems the
        // code with it (connect and request timeouts in
        // `bookclerk_node_client::endpoint`).
        "/api/config/clerk/inspect" | "/api/config/clerk/start" | "/api/config/clerk/callback" => {
            Duration::from_secs(45)
        }
        // A clerk's store routes ask the library while the page waits
        // (connect and request timeouts in `bookclerk_node_client::endpoint`),
        // so an unreachable one is answered as `unreachable`.
        "/api/config/clerk/stores"
        | "/api/config/clerk/stores/sign-in"
        | "/api/config/clerk/stores/password" => Duration::from_secs(45),
        // The library's side waits for the store, and answers before the
        // clerk's request timeout (30 s) gives up on it.
        bookclerk_node_proto::CLERK_STORE_SIGN_IN_PATH
        | bookclerk_node_proto::CLERK_STORE_PASSWORD_PATH => Duration::from_secs(28),
        // Linking a patron's account reads the library, or redeems the code
        // with it, as a library card sign-in does.
        "/api/me/linked-libraries/start" | "/api/me/linked-libraries/callback" => {
            Duration::from_secs(45)
        }
        // Unlinking retires the link here first, then asks the library to
        // end its session (bounded by the clerk call's 10 s), so the answer
        // can say whether it did.
        "/api/me/linked-libraries/unlink" => Duration::from_secs(20),
        // Reading a library dials it (connect and request timeouts in
        // `bookclerk_node_client::endpoint`), so an unreachable one is
        // answered as `unreachable` rather than cut off.
        "/api/config/join/inspect" | "/api/config/join/start" => Duration::from_secs(45),
        // Adding or disconnecting store connections calls each library
        // once, concurrently, bounded by
        // `library_link::connections::LIBRARY_CALL_TIMEOUT` (12 s), and may
        // first wait for one other such request (as long again); the rest
        // is margin for the database round trips around them.
        "/api/config/join/connections" | "/api/config/join/connections/disconnect" => {
            Duration::from_secs(30)
        }
        // Cutting a sample the first time waits on a download and the
        // media worker (`crate::samples::ROUTE_BUDGET`).
        sample if crate::samples::is_sample_path(sample) => crate::samples::ROUTE_BUDGET,
        // A notifier's deliverability check waits for checkers that read a
        // delivered message (`deliverabilityCheckDeadlineMs`).
        check if crate::route_budgets::is_deliverability_path(check) => {
            crate::route_budgets::DELIVERABILITY_ROUTE_BUDGET
        }
        // An integration may have to start its plugin first, and answers
        // within a limit of its own; the rest is for the database.
        "/api/portal/login/integration" => {
            bookclerk_integrations::INTEGRATION_SIGN_IN_TIMEOUT + Duration::from_secs(10)
        }
        sign_in if sign_in.starts_with(bookclerk_integrations::SIGN_IN_MOUNT) => {
            SIGN_IN_PAGE_BUDGET
        }
        // Observability reads first wait for the other nodes' stores
        // (`observability_fanout::FAN_OUT_DEADLINE`), then for this node's.
        "/api/observability/query" => crate::route_budgets::QUERY_ROUTE_BUDGET,
        trace if crate::route_budgets::is_trace_path(trace) => {
            crate::route_budgets::TRACE_ROUTE_BUDGET
        }
        _ => Duration::from_secs(8),
    }
}

/// Whether the caller may see prices and store links (the "See prices
/// and store links" member control). Discover answers and wishlist rows
/// drop both for a patron it is off for.
#[doc(hidden)]
pub async fn caller_sees_prices(state: &AppState, headers: &HeaderMap) -> bool {
    crate::patron_scopes::caller_may(
        state,
        headers,
        bookclerk_control_plane::MemberControl::SeePrices,
    )
    .await
}

/// Rejects a title-metadata query that has no title, ASIN, or ISBN, or that
/// names more than [`bookclerk_discover::TITLE_META_MAX_STORE_EDITIONS`]
/// store editions.
#[doc(hidden)]
pub fn validate_title_meta_query(
    body: &bookclerk_discover::TitleMetaQuery,
) -> Result<(), (StatusCode, String)> {
    bookclerk_discover::check_title_meta_query(body)
        .map_err(|problem| (StatusCode::BAD_REQUEST, problem.to_string()))
}

/// Maps an internal error into HTTP 500 plus the display string.
#[doc(hidden)]
pub fn internal_err(err: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
}
/// Header name of the W3C trace context.
#[doc(hidden)]
pub const TRACEPARENT: &str = "traceparent";

#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema)]
/// Wishlist / title-request create body from Discover or the portal.
#[doc(hidden)]
pub struct CreateRequestBody {
    /// Required title text; empty values are rejected with 400.
    #[schema(example = "The Left Hand of Darkness")]
    pub title: String,
    /// Optional author list as a single display string.
    #[schema(example = "Ursula K. Le Guin")]
    pub authors: Option<String>,
    /// Optional Audible ASIN used for work-key identity.
    #[schema(example = "B002V0QK4C")]
    pub asin: Option<String>,
    /// Optional ISBN used for work-key identity.
    #[schema(example = "9780441478125")]
    pub isbn: Option<String>,
    /// Optional operator or member note stored on the request.
    #[schema(example = "Book club pick for March")]
    pub notes: Option<String>,
    /// Known storefront editions to persist as `title_request_sources`.
    #[serde(default)]
    pub store_editions: Vec<bookclerk_discover::StoreEdition>,
    /// Optional priced storefront links snapshotted at wishlist time.
    #[serde(default)]
    pub purchase_hints: Vec<bookclerk_discover::PurchaseHint>,
    /// Optional cover image URL snapshotted onto the request.
    #[schema(example = "https://images.example.com/covers/9780441478125.jpg")]
    pub cover_url: Option<String>,
    /// Optional plot/summary text persisted with the request.
    #[schema(
        example = "An envoy to the planet Gethen must win the trust of a people who have no fixed gender."
    )]
    pub description: Option<String>,
    /// Optional subtitle stored on the request and source rows.
    #[schema(example = "A Hainish Novel")]
    pub subtitle: Option<String>,
    /// Optional narrator list as a single display string.
    #[schema(example = "George Guidall")]
    pub(crate) narrators: Option<String>,
    /// Optional series name.
    #[schema(example = "Hainish Cycle")]
    pub(crate) series: Option<String>,
    /// Optional series position as a display string.
    #[schema(example = "4")]
    pub(crate) series_index: Option<String>,
    /// Optional publisher name.
    #[schema(example = "Blackstone Publishing")]
    pub publisher: Option<String>,
    /// Optional runtime in minutes.
    #[schema(example = 560)]
    pub(crate) length_minutes: Option<i64>,
    /// Optional publication date as a display string.
    #[schema(example = "2005-06-21")]
    pub(crate) published_at: Option<String>,
    /// Optional genre list as a single display string.
    #[schema(example = "Science Fiction, Classics")]
    pub genres: Option<String>,
    /// Optional content language code.
    #[schema(example = "en")]
    pub(crate) language: Option<String>,
    /// The request-queue entry this wish joins: its `work_id` and
    /// `recording` as `GET /api/request-queue` answered them. The wish then
    /// names that entry's work and edition; when the queue no longer shows
    /// the entry, the work is found from the title and identifiers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_entry: Option<bookclerk_library::QueueEntryRef>,
}

/// Drops the prices `response` holds for another recording than the card's
/// (see [`bookclerk_discover::retain_card_recording`]).
///
/// A store's title search can answer with another recording of the book.
/// When the listing pool read fails or does not finish by `deadline`, the
/// hints stay unchecked and the response is marked incomplete, so the
/// client shows them for now but asks again rather than keep them.
///
/// # Arguments
///
/// * `library` - The library holding the shared listing pool.
/// * `sources` - Maps each hint's store to its plugin key.
/// * `query` - The card the prices are for.
/// * `response` - The resolved prices, filtered in place.
/// * `deadline` - When the route must answer.
#[doc(hidden)]
pub async fn check_card_recording(
    library: &LibraryStore,
    sources: &bookclerk_source::SourceRegistry,
    query: &bookclerk_discover::PurchaseHintsQuery,
    response: &mut bookclerk_discover::PurchaseHintsResponse,
    deadline: tokio::time::Instant,
) {
    let mut checked = response.clone();
    let check = bookclerk_discover::retain_card_recording(library, sources, query, &mut checked);
    match tokio::time::timeout_at(deadline, check).await {
        Ok(Ok(())) => *response = checked,
        Ok(Err(err)) => {
            tracing::debug!(error = %err, "purchase-hint recording check failed");
            response.incomplete = true;
        }
        Err(_) => {
            tracing::debug!("purchase-hint recording check ran past the deadline");
            response.incomplete = true;
        }
    }
}

/// Builds persistable store-edition rows from editions, purchase hints, or ASIN fallback.
#[doc(hidden)]
pub fn wishlist_sources_from_body(body: &CreateRequestBody) -> Vec<NewTitleRequestSource> {
    let mut out: Vec<NewTitleRequestSource> = Vec::new();
    for ed in &body.store_editions {
        let source = ed.source.trim().to_ascii_lowercase();
        let product_id = ed.product_id.trim();
        if source.is_empty() || product_id.is_empty() {
            continue;
        }
        out.push(NewTitleRequestSource {
            source,
            product_id: product_id.to_string(),
            title: Some(body.title.clone()),
            subtitle: body.subtitle.clone(),
            authors: body.authors.clone(),
            narrators: body.narrators.clone(),
            series: body.series.clone(),
            series_index: body.series_index.clone(),
            asin: body.asin.clone(),
            isbn: body.isbn.clone(),
            description: body.description.clone(),
            publisher: body.publisher.clone(),
            length_minutes: body.length_minutes,
            published_at: body.published_at.clone(),
            categories: body.genres.clone(),
            language: body.language.clone(),
            cover_url: body.cover_url.clone(),
            ..Default::default()
        });
    }
    for hint in &body.purchase_hints {
        out.push(source_from_purchase_hint(hint, body));
    }
    // If the client sent bib fields but no editions, keep a soft identity row
    // so description still persists under a stable key when resolve finds stores.
    if out.is_empty()
        && body
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
    {
        if let Some(asin) = body
            .asin
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.push(NewTitleRequestSource {
                source: String::from("audible"),
                product_id: asin.to_string(),
                title: Some(body.title.clone()),
                subtitle: body.subtitle.clone(),
                authors: body.authors.clone(),
                narrators: body.narrators.clone(),
                series: body.series.clone(),
                series_index: body.series_index.clone(),
                asin: body.asin.clone(),
                isbn: body.isbn.clone(),
                description: body.description.clone(),
                publisher: body.publisher.clone(),
                length_minutes: body.length_minutes,
                published_at: body.published_at.clone(),
                categories: body.genres.clone(),
                language: body.language.clone(),
                cover_url: body.cover_url.clone(),
                ..Default::default()
            });
        }
    }
    out
}

/// Maps one purchase hint onto a `title_request_sources` row, filling bib gaps from the body.
#[doc(hidden)]
pub fn source_from_purchase_hint(
    hint: &bookclerk_discover::PurchaseHint,
    body: &CreateRequestBody,
) -> NewTitleRequestSource {
    NewTitleRequestSource {
        source: hint.source.trim().to_ascii_lowercase(),
        product_id: hint.product_id.trim().to_string(),
        title: hint.title.clone().or_else(|| Some(body.title.clone())),
        subtitle: body.subtitle.clone(),
        authors: body.authors.clone(),
        narrators: body.narrators.clone(),
        series: body.series.clone(),
        series_index: body.series_index.clone(),
        asin: body.asin.clone(),
        isbn: body.isbn.clone(),
        description: body.description.clone(),
        publisher: body.publisher.clone(),
        length_minutes: body.length_minutes,
        published_at: body.published_at.clone(),
        categories: body.genres.clone(),
        language: body.language.clone(),
        cover_url: body.cover_url.clone(),
        url: hint.url.clone(),
        price_cents: hint.price_cents,
        currency: hint.currency.clone(),
        price_label: hint.price_label.clone(),
        list_price_cents: hint.list_price_cents,
        list_price_label: hint.list_price_label.clone(),
        member_price_cents: hint.member_price_cents,
        member_price_label: hint.member_price_label.clone(),
        listing_id: None,
    }
}
