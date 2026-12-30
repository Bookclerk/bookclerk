//! Axum routes for portal claim / account linking (`/api/portal`).

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use axum::extract::{Path, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use bookclerk_config::{session_cookie_flags, Config};
use bookclerk_library::{
    classify_session_client, hash_new_password, hash_token, parse_claim_redeem_nonce, LibraryStore,
};
use bookclerk_source::{
    ContentSource, DeclaredAccountPermission, LoginOptions, PortalAuthMode, SourceRegistry,
};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tracing::{info, warn};

use super::brands::{integration_brand, Brand};
use super::gate::{AttemptOutcome, GateRefusal, PortalAttempt, SignInGate};
use super::sign_in::{
    document_tail_parameters, HandOffUse, SignInAccess, SignInRoutes, StartedFrom, StartedSignIn,
    SIGN_IN_TTL,
};

use crate::error::IntegrationError;
use crate::registry::IntegrationRegistry;
use crate::tickets::{
    identity_from_session, inspect_claim_ticket, mint_claim_ticket,
    redeem_ticket_to_session_with_client, session_for_identity,
};
use crate::types::ExternalUser;

/// Cookie name for the portal session token shared by `/api/portal` and the SPA.
const SESSION_COOKIE: &str = "bookclerk_portal_session";

/// What the library says of a ticket that does not redeem.
const CLAIM_REFUSED: &str = "claim ticket invalid, expired, or already redeemed";

/// Longest the redeem of a claim ticket may take. It ends before the API's
/// default deadline would cut it off, so a slow library is answered as a
/// fault and does not count as a refused ticket.
pub const CLAIM_REDEEM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(7);

/// Longest the portal waits for an integration to check a username and
/// password, a cold start of its plugin included. The daemon's API deadline
/// for the route is longer, so a slow answer is told as an outage and does
/// not count as a wrong password.
pub const INTEGRATION_SIGN_IN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Drop the next N successful redeem HTTP responses after the DB commit.
///
/// Production stays at 0. Tests inject a committed-but-lost first reply so the
/// retry can recover the receipt through the real handler.
pub fn redeem_lose_next_responses(n: i32) {
    REDEEM_LOSE_HTTP_RESPONSES.store(n, Ordering::SeqCst);
}

/// Remaining successful redeem replies to drop after the ticket is committed (tests only).
static REDEEM_LOSE_HTTP_RESPONSES: AtomicI32 = AtomicI32::new(0);

/// Shared state for portal handlers.
#[derive(Clone)]
pub struct PortalState {
    /// Loaded Bookclerk configuration shared with portal handlers.
    pub config: Arc<RwLock<Config>>,
    /// Open library store used for identity / ticket / session rows.
    pub library: Arc<RwLock<LibraryStore>>,
    /// Configured outbound integration registry.
    pub integrations: Arc<RwLock<IntegrationRegistry>>,
    /// Content-source registry used for portal store connect / OAuth.
    pub sources: Arc<RwLock<SourceRegistry>>,
    /// Turns a brand's remote logo URL into a source the web app may load
    /// from its own origin, or `None` when it cannot; the daemon signs it
    /// through its cover service.
    pub image_src: ImageSrc,
    /// Browser sign-ins served on the library's origin, by token.
    pub sign_ins: SignInRoutes,
    /// Runs when a store sign-in ends, connected or not; the daemon tells
    /// the open pages and scans a connected account.
    pub on_sign_in_end: SignInEndHook,
    /// Says where the request being answered can have a sign-in opened.
    pub sign_in_browser: SignInBrowserHook,
    /// Holds back repeated attempts at the routes that need no session.
    pub sign_in_gate: Arc<dyn SignInGate>,
}

/// Where the person who starts a sign-in has a browser that can open it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInBrowser {
    /// The request came from a browser already on the library's address.
    Here,
    /// The request came from the desktop app's window, which shows no
    /// store's page: the system browser opens it on this origin, such as
    /// `http://localhost:8787`.
    System(String),
    /// The request came from the desktop app's window, and the app serves
    /// no address on this computer for a browser to open.
    Unreachable,
}

/// See [`PortalState::sign_in_browser`]. It runs inside the request it
/// answers for.
pub type SignInBrowserHook =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = SignInBrowser> + Send>> + Send + Sync>;

/// See [`PortalState::image_src`].
pub type ImageSrc = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// A store account a sign-in connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedAccount {
    /// The storefront's PluginKey.
    pub plugin_key: String,
    /// The store account id, unique within the storefront.
    pub account_id: String,
}

/// See [`PortalState::on_sign_in_end`]. The account is `None` when a
/// browser sign-in failed, ran out of time or was not allowed to connect.
pub type SignInEndHook = Arc<dyn Fn(Option<ConnectedAccount>) + Send + Sync>;

impl PortalState {
    /// Clones the current library store so a handler can drop the state lock.
    pub(super) async fn library_snapshot(&self) -> LibraryStore {
        self.library.read().await.clone()
    }
}

/// The SPA Accounts / claim routes, before state: the daemon nests them at
/// `/api/portal` and lists them in its OpenAPI document.
///
/// # Returns
///
/// The routes, relative to their mount point.
// The legacy aliases are deprecated in the document and still served.
#[allow(deprecated)]
pub fn portal_spa_routes() -> OpenApiRouter<PortalState> {
    let mut router = OpenApiRouter::new()
        .routes(routes!(redeem))
        .routes(routes!(login_integration))
        .routes(routes!(logout))
        .routes(routes!(me))
        .routes(routes!(sources))
        .routes(routes!(source_password_login))
        .routes(routes!(source_oauth_start))
        // Legacy aliases kept for older SPA / smoke clients.
        .routes(routes!(libro_login_legacy))
        .routes(routes!(audible_start))
        .routes(routes!(connections))
        .routes(routes!(revoke_connection))
        .routes(routes!(set_connection_pace))
        .routes(routes!(set_connection_personal_sync))
        .routes(routes!(set_connection_permission))
        .routes(routes!(set_connection_scan))
        // Browser sign-ins the library serves for storefronts.
        .routes(routes!(
            super::sign_in::sign_in_page,
            super::sign_in::sign_in_form
        ))
        .routes(routes!(
            super::sign_in::sign_in_subpage,
            super::sign_in::sign_in_subform
        ));
    document_tail_parameters(router.get_openapi_mut());
    router
}

/// The SPA Accounts / claim routes with their state, ready to nest.
///
/// # Arguments
///
/// * `state` - Shared portal state.
pub fn portal_spa_router(state: PortalState) -> Router {
    portal_spa_routes().split_for_parts().0.with_state(state)
}

/// Resolve a portal identity from the request cookie, if present and valid.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `headers` - Incoming HTTP headers (cookie lookup).
///
/// # Returns
///
/// `Some(...)` when found / applicable; otherwise `None`.
pub async fn portal_identity_from_headers(
    library: &LibraryStore,
    headers: &HeaderMap,
) -> Option<bookclerk_library::PortalIdentity> {
    let raw = cookie_value(headers, SESSION_COOKIE)?;
    identity_from_session(library, &raw).await.ok().flatten()
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for `POST /redeem` (claim ticket plus retry nonce).
struct RedeemBody {
    /// Raw claim-ticket token to redeem into a portal session.
    #[schema(example = "3f9a1c7e5b2d4a6f8e0c1b3d5f7a9c2e4b6d8f0a1c3e5b7d9f2a4c6e8b0d1f3a")]
    ticket: String,
    /// Browser-generated one-time nonce persisted across HTTP retries.
    #[schema(example = "a7c3e9f1b5d2486e0f3a9c7b1d5e2f8a4c6b0d9e3f7a1c5b8d2e6f0a4c8b1d3e")]
    nonce: String,
    /// Required when the linked local user has no password (invite / reset).
    #[serde(default)]
    #[schema(example = "correct horse battery staple")]
    password: Option<String>,
}

/// Redeems a claim ticket, optionally setting a first password, and sets the session cookie.
#[utoipa::path(
    operation_id = "portal_redeem",
    post,
    path = "/redeem",
    request_body = RedeemBody,
    responses(
        (status = 200, description = "Signed in; the response sets the portal session cookie.", body = PortalOk),
        (status = 400, description = "The ticket or nonce is invalid, used or expired, the ticket's integration is not deployed here, a first local claim needs a password of at least 8 characters, or the library refused the claim (the body carries its message).", body = PortalErrorBody, examples(
            ("ticket" = (summary = "The ticket does not redeem.", value = json!({"error": "claim ticket invalid, expired, or already redeemed"}))),
            ("password_required" = (summary = "A first local claim must set a password.", value = json!({"error": "password required — set a password to finish claim login"}))),
            ("password_short" = (summary = "The password is shorter than 8 characters.", value = json!({"error": "password must be at least 8 characters"}))),
            ("integration_missing" = (summary = "The ticket's integration is not deployed on this host.", value = json!({"error": "integration `audiobookshelf` is not deployed on this host"}))),
        )),
        (status = 429, description = "Too many tickets from this client did not redeem; try again after `Retry-After` seconds.", body = PortalErrorBody, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "Too many failed sign-in attempts. Try again in 45 seconds."})),
        (status = 503, description = "The library's atomic redeem did not answer in time or its reply was lost; redeem again with the same ticket and nonce.", body = PortalErrorBody, example = json!({"error": "The library did not answer in time. Try again."})),
    ),
)]
async fn redeem(
    State(state): State<PortalState>,
    request: Parts,
    Json(body): Json<RedeemBody>,
) -> Result<Response, PortalError> {
    let nonce = parse_claim_redeem_nonce(&body.nonce).map_err(PortalError::from)?;
    let attempt = state
        .sign_in_gate
        .begin(&request, PortalAttempt::Claim)
        .await
        .map_err(PortalError::refused)?;
    let redeemed = tokio::time::timeout(
        CLAIM_REDEEM_TIMEOUT,
        redeem_counted(&state, &request.headers, &body, nonce),
    )
    .await
    .unwrap_or_else(|_| {
        // Trying again with the same nonce also recovers a redeem that went
        // through after all.
        Err(RedeemError::Other(PortalError::unavailable(
            "The library did not answer in time. Try again.",
        )))
    });
    let (outcome, answer) = match redeemed {
        Ok(res) => (AttemptOutcome::Succeeded, Ok(res)),
        Err(RedeemError::Ticket(err)) => (
            ticket_outcome(&err),
            Err(PortalError::before_sign_in("claim redeem", err)),
        ),
        // The ticket was good; what else was sent, or a fault, stopped it.
        Err(RedeemError::Other(err)) => (AttemptOutcome::NotChecked, Err(err)),
    };
    attempt.settle(outcome).await;
    answer
}

/// Why [`redeem_counted`] signed nobody in.
enum RedeemError {
    /// Checking or redeeming the ticket failed.
    Ticket(IntegrationError),
    /// Something else did, such as a missing first password.
    Other(PortalError),
}

impl From<PortalError> for RedeemError {
    fn from(err: PortalError) -> Self {
        Self::Other(err)
    }
}

/// [`redeem`] once the attempt is counted for the client.
///
/// # Arguments
///
/// * `state` - Shared portal state.
/// * `headers` - The request's headers.
/// * `body` - The ticket and the first password, when there is one.
/// * `nonce` - The body's nonce, checked for its form.
///
/// # Errors
///
/// [`RedeemError::Ticket`] when the ticket does not redeem, with this nonce
/// if it was redeemed before, or the library fails while it is checked;
/// [`RedeemError::Other`] for the rest.
async fn redeem_counted(
    state: &PortalState,
    headers: &HeaderMap,
    body: &RedeemBody,
    nonce: &str,
) -> Result<Response, RedeemError> {
    let library = state.library_snapshot().await;
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let client = classify_session_client(ua, ua.is_none());
    let raw_ticket = body.ticket.trim();
    // Peek first so a missing/too-short invite password does not burn the ticket.
    // Already-redeemed tickets are allowed through so a lost HTTP reply can
    // recover the committed receipt; unredeemed expired tickets still fail.
    let inspected = inspect_claim_ticket(&library, raw_ticket)
        .await
        .map_err(RedeemError::Ticket)?;
    let identity = &inspected.identity;
    if identity.provider != "local"
        && state
            .integrations
            .read()
            .await
            .get(&identity.provider)
            .is_none()
    {
        return Err(PortalError::bad(format!(
            "integration `{}` is not deployed on this host",
            identity.provider
        ))
        .into());
    }

    let password_plain = body
        .password
        .as_deref()
        .filter(|password| !password.trim().is_empty());
    let mut password_hash = None;
    let mut password_fingerprint = None;
    if identity.provider == "local" {
        if let Some(user_id) = identity.user_id {
            let existing = library
                .get_user_password_hash(user_id)
                .await
                .map_err(|err| PortalError::before_sign_in("claim redeem", err.into()))?;
            if existing.is_none() && !inspected.redeemed {
                let password = password_plain.ok_or_else(|| {
                    PortalError::bad("password required — set a password to finish claim login")
                })?;
                bookclerk_library::check_new_password(password)
                    .map_err(|problem| PortalError::bad(problem.to_string()))?;
                password_hash = Some(
                    hash_new_password(password)
                        .await
                        .map_err(|err| PortalError::before_sign_in("claim redeem", err.into()))?,
                );
            }
        }
    }
    if let Some(password) = password_plain {
        let dek = bookclerk_library::require_master_key(None).map_err(|err| {
            PortalError::before_sign_in(
                "claim redeem",
                bookclerk_library::LibraryError::from(err).into(),
            )
        })?;
        password_fingerprint = Some(bookclerk_library::derive_claim_password_fingerprint(
            &dek, nonce, password,
        ));
    }
    let integrations = state.config.read().await.integrations.clone();

    let (session, identity) = redeem_ticket_to_session_with_client(
        &library,
        &integrations,
        raw_ticket,
        nonce,
        Some(&client),
        password_hash.as_deref(),
        password_fingerprint.as_deref(),
    )
    .await
    .map_err(RedeemError::Ticket)?;

    // `try_update` is 1.95+ and does not compile on the 1.94 MSRV. `fetch_update`
    // is slated for deprecation (1.99); the allow keeps `-D warnings` green once
    // it lands. Switch to `try_update` when MSRV reaches 1.95.
    #[allow(deprecated)]
    let lose_response = REDEEM_LOSE_HTTP_RESPONSES
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
            (v > 0).then_some(v - 1)
        })
        .is_ok();
    if lose_response {
        return Err(PortalError::unavailable(
            "database temporarily unavailable — retry the same redeem",
        )
        .into());
    }

    info!(
        identity_id = identity.id,
        provider = %identity.provider,
        "claim ticket redeemed"
    );
    Ok(session_response(session, state).await)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for `POST /login/integration` (provider credential login).
struct IntegrationLoginBody {
    /// Integration plugin id (must be enabled in config).
    #[schema(example = "audiobookshelf")]
    provider: String,
    /// Provider login name forwarded to `authenticate_user`.
    #[schema(example = "dana")]
    username: String,
    /// Provider password; never logged.
    #[schema(example = "correct horse battery staple")]
    password: String,
}

/// Authenticates against an enabled integration and mints a portal session.
#[utoipa::path(
    operation_id = "portal_login_integration",
    post,
    path = "/login/integration",
    request_body = IntegrationLoginBody,
    responses(
        (status = 200, description = "Signed in through the integration; the response sets the portal session cookie.", body = PortalOk),
        (status = 400, description = "The integration is not deployed here, does not take a username and password, or refused them, or the library database refused the step.", body = PortalErrorBody, examples(
            ("not_deployed" = (summary = "No such integration on this host.", value = json!({"error": "integration `audiobookshelf` is not deployed on this host"}))),
            ("no_credential_login" = (summary = "The integration signs in another way.", value = json!({"error": "integration `audiobookshelf` does not support credential login"}))),
            ("refused" = (summary = "The integration rejected the credentials.", value = json!({"error": "The sign-in was refused. Check the username and password, and try again."}))),
            ("library_failed" = (summary = "The library database refused the step.", value = json!({"error": "The library could not complete the sign-in. Try again."}))),
        )),
        (status = 429, description = "Too many failed attempts from this client or for this account; try again after `Retry-After` seconds.", body = PortalErrorBody, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "Too many failed sign-in attempts. Try again in 45 seconds."})),
        (status = 503, description = "The integration's system did not answer, which does not count as a failed attempt, or the library did not.", body = PortalErrorBody, example = json!({"error": "The app this account belongs to did not answer. Try again later."})),
    ),
)]
async fn login_integration(
    State(state): State<PortalState>,
    request: Parts,
    Json(body): Json<IntegrationLoginBody>,
) -> Result<Response, PortalError> {
    if state
        .integrations
        .read()
        .await
        .get(&body.provider)
        .is_none()
    {
        return Err(PortalError::bad(format!(
            "integration `{}` is not deployed on this host",
            body.provider
        )));
    }
    let integration = state
        .integrations
        .read()
        .await
        .get(&body.provider)
        .ok_or_else(|| PortalError::bad("unknown integration provider"))?;
    if !integration.supports_credential_login() {
        return Err(PortalError::bad(format!(
            "integration `{}` does not support credential login",
            body.provider
        )));
    }
    let username = body.username.trim();
    let attempt = state
        .sign_in_gate
        .begin(
            &request,
            PortalAttempt::Integration {
                // Not as typed: the registry accepts several spellings.
                provider: integration
                    .plugin_instance_id()
                    .unwrap_or_else(|| integration.id()),
                username,
            },
        )
        .await
        .map_err(PortalError::refused)?;
    // The integration can quote the password in what it logs or answers.
    let _held = bookclerk_config::hold_secret(&body.password);
    let user = match authenticate_in_time(integration.as_ref(), username, &body.password).await {
        Ok(user) => {
            attempt.settle(AttemptOutcome::Succeeded).await;
            user
        }
        Err(err) => {
            let outcome = refusal_or_fault(&err);
            attempt.settle(outcome).await;
            // What the integration's system answered can name internal hosts
            // and is for the operator, not for whoever tries to sign in.
            let mut detail = err.to_string();
            // `hold_secret` leaves short values alone.
            if !body.password.is_empty() {
                detail = detail.replace(&body.password, bookclerk_config::REDACTED);
            }
            warn!(provider = %body.provider, error = %detail, "integration sign-in failed");
            return Err(match outcome {
                AttemptOutcome::Refused => PortalError::bad(
                    "The sign-in was refused. Check the username and password, and try again.",
                ),
                AttemptOutcome::NotChecked | AttemptOutcome::Succeeded => PortalError::unavailable(
                    "The app this account belongs to did not answer. Try again later.",
                ),
            });
        }
    };
    let identity = {
        let library = state.library_snapshot().await;
        library
            .upsert_portal_identity(
                &user.provider,
                &user.external_user_id,
                user.display_name.as_deref(),
            )
            .await
            .map_err(|err| PortalError::before_sign_in("integration sign-in", err.into()))?
    };
    let cfg = state.config.read().await;
    let library = state.library_snapshot().await;
    let session = session_for_identity(&library, &cfg.integrations, &identity)
        .await
        .map_err(|err| PortalError::before_sign_in("integration sign-in", err))?;
    drop(cfg);
    Ok(session_response(session, &state).await)
}

/// Revokes the portal session row and clears the session cookie.
#[utoipa::path(
    operation_id = "portal_logout",
    post,
    path = "/logout",
    responses(
        (status = 200, description = "Signed out; the cookie is cleared.", body = PortalOk),
    ),
)]
async fn logout(State(state): State<PortalState>, headers: HeaderMap) -> Response {
    if let Some(raw) = cookie_value(&headers, SESSION_COOKIE) {
        let library = state.library_snapshot().await;
        let hash = hash_token(&raw);
        if let Err(err) = library.delete_portal_session(&hash).await {
            warn!(error = %err, "failed to revoke portal session");
        }
    }
    let flags = {
        let cfg = state.config.read().await;
        session_cookie_flags(cfg.integrations.effective_public_origin())
    };
    let cookie = format!("{SESSION_COOKIE}=; {flags}; Max-Age=0");
    let mut out = HeaderMap::new();
    if let Ok(v) = axum::http::HeaderValue::from_str(&cookie) {
        out.append(header::SET_COOKIE, v);
    }
    (StatusCode::OK, out, Json(PortalOk { ok: true })).into_response()
}

/// Returns the signed-in portal identity, or 401 when the cookie is missing or expired.
#[utoipa::path(
    operation_id = "portal_me",
    get,
    path = "/me",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The signed-in identity.", body = MeResponse),
        (status = 400, description = "The library database refused the lookup.", body = PortalErrorBody, example = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"})),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
    ),
)]
async fn me(
    State(state): State<PortalState>,
    headers: HeaderMap,
) -> Result<Json<MeResponse>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    Ok(Json(MeResponse {
        provider: identity.provider,
        external_user_id: identity.external_user_id,
        label: identity.label,
    }))
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /me`.
struct MeResponse {
    /// Identity provider id (`local` or an integration plugin id).
    #[schema(example = "local")]
    provider: String,
    /// Provider-scoped user id stored on the portal identity row.
    #[schema(example = "user:7")]
    external_user_id: String,
    /// Optional display label from the identity row.
    #[schema(example = "Dana Reader")]
    label: Option<String>,
}

/// Query of `GET /sources`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct SourcesQuery {
    /// Also list catalog-only storefronts (`auth` is `none`): they publish
    /// lists and prices but have no account to connect.
    #[serde(default)]
    #[param(example = true)]
    include_catalog_only: bool,
}

/// Lists the deployed content sources (one per plugin, through its default
/// instance) with portal auth mode, config options, and brand colors.
///
/// Only storefronts an account can be connected to, unless
/// `include_catalog_only` is set.
#[utoipa::path(
    operation_id = "portal_sources",
    get,
    path = "/sources",
    params(SourcesQuery),
    responses(
        (status = 200, description = "Deployed content sources.", body = SourcesResponse),
    ),
)]
async fn sources(
    State(state): State<PortalState>,
    Query(query): Query<SourcesQuery>,
) -> Json<SourcesResponse> {
    let sources = state.sources.read().await;
    let mut list = Vec::new();
    for s in sources.routed() {
        // A catalog-only storefront (feeds, no sign-in) has nothing to
        // connect, so only a caller that lists stores asks for it.
        if !query.include_catalog_only && !s.portal_auth_mode().connects_accounts() {
            continue;
        }
        let brand = Brand::from(s.portal_brand());
        let config_options: Vec<SourceConfigOptionInfo> = s
            .config_options()
            .iter()
            .map(|opt| SourceConfigOptionInfo {
                key: opt.key.into(),
                label: opt.label.into(),
                values: opt
                    .values
                    .iter()
                    .map(|v| ConfigOptionValueInfo {
                        id: v.id.into(),
                        label: v.label.into(),
                    })
                    .collect(),
            })
            .collect();
        list.push(SourceInfo {
            id: s.id().into(),
            name: s.display_name().into(),
            auth: s.portal_auth_mode().as_str().into(),
            open_titles: s.offers_open_titles(),
            config_options,
            brand: BrandInfo {
                bg: brand.bg.into(),
                fg: brand.fg.into(),
                accent: brand.accent.into(),
                logo: (state.image_src)(brand.logo_href()).unwrap_or_default(),
            },
        });
    }
    Json(SourcesResponse { sources: list })
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /sources`.
struct SourcesResponse {
    /// Enabled storefronts the SPA may offer for connect / login. A
    /// catalog-only storefront (no sign-in) is listed only when asked for.
    sources: Vec<SourceInfo>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One enabled storefront as shown on the portal Accounts page.
struct SourceInfo {
    /// Source plugin id (`audible`, `libro`, …).
    #[schema(example = "libro")]
    id: String,
    /// Operator-facing storefront name.
    #[schema(example = "Libro.fm")]
    name: String,
    /// Portal auth mode (`password` or `oauth`; catalog-only `none` stores
    /// are not listed).
    #[schema(example = "password")]
    auth: String,
    /// Whether the store's titles are free and need no sign-in, so any of
    /// them can be added with `POST /api/store-books/take`.
    #[schema(example = false)]
    open_titles: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// Store-specific knobs the SPA can present (omitted when empty).
    config_options: Vec<SourceConfigOptionInfo>,
    /// Storefront colors and logo href for the Accounts UI.
    brand: BrandInfo,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One storefront config option (key, label, allowed values).
struct SourceConfigOptionInfo {
    /// Config table key (for example `container`).
    #[schema(example = "container")]
    key: String,
    /// Operator-facing option name.
    #[schema(example = "Container")]
    label: String,
    /// Allowed values the SPA may offer for this option.
    values: Vec<ConfigOptionValueInfo>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One allowed value for a storefront config option.
struct ConfigOptionValueInfo {
    /// Stored option value (for example `m4b`).
    #[schema(example = "m4b")]
    id: String,
    /// Operator-facing value label.
    #[schema(example = "M4B")]
    label: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// CSS colors and logo href for a storefront or integration brand.
struct BrandInfo {
    /// Background color (`#RRGGBB`).
    #[schema(example = "#1F4E3D")]
    bg: String,
    /// Foreground / text color (`#RRGGBB`).
    #[schema(example = "#F4F1EA")]
    fg: String,
    /// Accent color (`#RRGGBB`).
    #[schema(example = "#2F6B53")]
    accent: String,
    /// Same-origin logo image (a 128 px copy of the brand's icon), or empty
    /// when there is none.
    #[schema(
        example = "/api/images/aHR0cHM6Ly93d3cuZ29vZ2xlLmNvbS9zMi9mYXZpY29ucz9kb21haW49bGlicm8uZm0mc3o9MTI4.N14rqh66Bok9-eCqJKBNoQ"
    )]
    logo: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for password-store connect (`email` + `password`).
struct PasswordLoginBody {
    /// Store account email / username.
    #[schema(example = "reader@example.com")]
    email: String,
    /// Store account password; never logged.
    #[schema(example = "correct horse battery staple")]
    password: String,
}

/// Connects a password storefront, upserts the account, and links it to the signed-in identity.
#[utoipa::path(
    operation_id = "portal_source_password_login",
    post,
    path = "/sources/{id}/login",
    params(("id" = String, Path, description = "Source plugin id.")),
    request_body = PasswordLoginBody,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The account was connected.", body = SourceConnected),
        (status = 400, description = "No deployed source has that id, the source signs in through OAuth or has no sign-in, or the store or the library database refused the step (the body carries its message).", body = PortalErrorBody, examples(
            ("unknown_source" = (summary = "No deployed source has that id or alias.", value = json!({"error": "unknown source"}))),
            ("oauth_source" = (summary = "The source signs in through OAuth.", value = json!({"error": "this source uses OAuth; call /oauth/start instead"}))),
            ("no_sign_in" = (summary = "The source is catalog-only and has no sign-in.", value = json!({"error": "this source has no sign-in"}))),
            ("store_refused" = (summary = "The store rejected the email or password.", value = json!({"error": "internal: authentication error: oauth/token failed (401 Unauthorized): {\"error\":\"invalid_grant\"}"}))),
            ("library_failed" = (summary = "The library database refused the step.", value = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"}))),
        )),
        (status = 403, description = "The library's administrator has not allowed the caller to connect store accounts here.", body = PortalErrorBody, example = json!({"error": "this library's administrator hasn't allowed you to connect store accounts here"})),
        (status = 409, description = "The account has no saved sign-in when the login links it: a refused login of the same store account, or a revoke, took it back meanwhile (or the store's login saved none). Signing in again connects it.", body = PortalErrorBody, example = json!({"error": SIGN_IN_TAKEN_BACK})),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
    ),
)]
async fn source_password_login(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PasswordLoginBody>,
) -> Result<Json<SourceConnected>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    connect_with_password(&state, identity.id, &id, &body.email, body.password)
        .await
        .map(Json)
}

/// Signs in to a password storefront for `identity_id`, upserts the account
/// it answers and links it to them.
///
/// The work runs on its own task: a caller that stops waiting (a clerk whose
/// request timed out, a closed tab) must not leave an account the store
/// signed in to saved and linked to nobody.
///
/// # Arguments
///
/// * `state` - Portal state.
/// * `identity_id` - The portal identity that gets the account.
/// * `id` - The storefront's plugin id or alias.
/// * `email` - The account's email or user name at the store.
/// * `password` - The account's password at the store.
///
/// # Errors
///
/// 400 for a storefront that is unknown, not deployed here or takes no
/// password, or that refused the sign-in; 403 when the person may not
/// connect accounts; 409 when the sign-in was taken back meanwhile.
pub(super) async fn connect_with_password(
    state: &PortalState,
    identity_id: i64,
    id: &str,
    email: &str,
    password: String,
) -> Result<SourceConnected, PortalError> {
    let (state, id, email) = (state.clone(), id.to_owned(), email.to_owned());
    bookclerk_config::task::spawn(async move {
        sign_in_with_password(&state, identity_id, &id, &email, password).await
    })
    .await
    .unwrap_or_else(|_| Err(PortalError::unavailable("the sign-in stopped; try again")))
}

/// Does the work of [`connect_with_password`], with the same arguments and
/// errors.
async fn sign_in_with_password(
    state: &PortalState,
    identity_id: i64,
    id: &str,
    email: &str,
    password: String,
) -> Result<SourceConnected, PortalError> {
    require_may_connect(state, identity_id).await?;
    let source = find_source(state, id)
        .await
        .ok_or_else(|| PortalError::bad("unknown source"))?;
    require_source_enabled(state, source.id()).await?;
    match source.portal_auth_mode() {
        PortalAuthMode::Password => {}
        PortalAuthMode::Oauth => {
            return Err(PortalError::bad(
                "this source uses OAuth; call /oauth/start instead",
            ));
        }
        PortalAuthMode::None => {
            return Err(PortalError::bad("this source has no sign-in"));
        }
    }

    if password.len() > bookclerk_node_proto::MAX_CLERK_STORE_CREDENTIAL_BYTES {
        return Err(PortalError::bad("the password is too long"));
    }
    // Before anything that could quote it in a log or an error.
    let _typed = bookclerk_config::hold_secret(&password);

    let source_id = source.id();
    let plugin_key = source.plugin_key().to_string();
    let library = state.library_snapshot().await;
    let scope = bookclerk_source::source_scope(&library, source.as_ref());
    let known = known_account_ids(&scope).await?;
    let account = source
        .login(
            &scope,
            LoginOptions {
                marketplace: "us".into(),
                label: None,
                email: Some(email.trim().to_string()),
                password: Some(password),
                force: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|e| PortalError::bad(e.to_string()))?;
    // The operator may have stopped this member while the store answered.
    // The login already stored the account, so a new one is taken back.
    if let Err(refused) = require_may_connect(state, identity_id).await {
        undo_refused_login(&library, &plugin_key, &account.account_id, &known).await;
        return Err(refused);
    }

    // The link batch marks the account active with scans on together with
    // the link, and only while its sign-in is still stored.
    scope
        .ensure_account(
            &account.account_id,
            &account.marketplace,
            account.label.as_deref(),
        )
        .await?;
    link_after_login(
        &library,
        identity_id,
        &plugin_key,
        &account.account_id,
        source_id,
        account.scan_enabled,
    )
    .await?;
    (state.on_sign_in_end)(Some(ConnectedAccount {
        plugin_key: plugin_key.clone(),
        account_id: account.account_id.clone(),
    }));
    Ok(SourceConnected {
        ok: true,
        account_id: account.account_id,
        source: source_id.to_string(),
        plugin_key,
    })
}

/// Starts interactive OAuth for an OAuth storefront and returns the browser login URL.
///
/// Once the person finishes in the browser, the account is linked to them
/// and a scan of it is queued. The URL opens the library's own page, which
/// names the plugin and leads on to its sign-in. The desktop app's window gets an address on
/// this computer to open in the system browser.
#[utoipa::path(
    operation_id = "portal_source_oauth_start",
    post,
    path = "/sources/{id}/oauth/start",
    params(("id" = String, Path, description = "Source plugin id.")),
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The browser login URL.", body = OAuthStartUrl),
        (status = 400, description = "No deployed source has that id, the source signs in with a password or has no sign-in, the store produced no login URL in time, the login stopped before it produced one, or the library database refused the step.", body = PortalErrorBody, examples(
            ("unknown_source" = (summary = "No deployed source has that id or alias.", value = json!({"error": "unknown source"}))),
            ("password_source" = (summary = "The source signs in with a password.", value = json!({"error": "this source uses password login; call /login instead"}))),
            ("no_sign_in" = (summary = "The source is catalog-only and has no sign-in.", value = json!({"error": "this source has no sign-in"}))),
            ("url_timeout" = (summary = "The store produced no login URL within five seconds.", value = json!({"error": "timed out waiting for OAuth login URL"}))),
            ("login_stopped" = (summary = "The store login failed before it produced a URL.", value = json!({"error": "OAuth login URL channel closed"}))),
            ("library_failed" = (summary = "The library database refused the step.", value = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"}))),
        )),
        (status = 403, description = "The library's administrator has not allowed the caller to connect store accounts here.", body = PortalErrorBody, example = json!({"error": "this library's administrator hasn't allowed you to connect store accounts here"})),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
        (status = 503, description = "The desktop app's window asked, and the app serves no address on this computer for the browser to open.", body = PortalErrorBody, example = json!({"error": "your browser can't open the sign-in yet, because this app isn't reachable at localhost; another program may be using its address. Try again in a moment"})),
    ),
)]
async fn source_oauth_start(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<OAuthStartUrl>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    let url = match (state.sign_in_browser)().await {
        SignInBrowser::Here => {
            let started =
                start_browser_sign_in(&state, identity.id, &id, StartedFrom::Browser, None).await?;
            state
                .sign_ins
                .hand_off(started, HandOffUse::WhileOpen(SIGN_IN_TTL))
        }
        SignInBrowser::System(origin) => {
            let started =
                start_browser_sign_in(&state, identity.id, &id, StartedFrom::App, Some(&origin))
                    .await?;
            // A one-use path, as for a clerk: the address is about to stand
            // on the browser's command line.
            format!(
                "{origin}{}",
                state
                    .sign_ins
                    .hand_off(started, HandOffUse::Once(SIGN_IN_TTL))
            )
        }
        SignInBrowser::Unreachable => return Err(PortalError::unavailable(NO_LOCAL_ADDRESS)),
    };
    Ok(Json(OAuthStartUrl { url }))
}

/// What the desktop app says when no browser could open its sign-in page.
const NO_LOCAL_ADDRESS: &str = "your browser can't open the sign-in yet, because this app \
     isn't reachable at localhost; another program may be using its address. Try again in a moment";

/// Starts a browser sign-in to a storefront for `identity_id`.
///
/// # Arguments
///
/// * `state` - Portal state.
/// * `identity_id` - The portal identity that gets the account.
/// * `id` - The storefront's plugin id or alias.
/// * `from` - Where the person started it.
/// * `local_origin` - The origin the browser opens it on when the library
///   has no public one, if known.
///
/// # Returns
///
/// The sign-in, for [`SignInRoutes::hand_off`](super::SignInRoutes::hand_off).
///
/// # Errors
///
/// 400 for a storefront that is unknown, not deployed here, does not sign in
/// through the browser or named no address in time; 403 when the person may
/// not connect accounts.
pub(super) async fn start_browser_sign_in(
    state: &PortalState,
    identity_id: i64,
    id: &str,
    from: StartedFrom,
    local_origin: Option<&str>,
) -> Result<StartedSignIn, PortalError> {
    require_may_connect(state, identity_id).await?;
    let source = find_source(state, id)
        .await
        .ok_or_else(|| PortalError::bad("unknown source"))?;
    require_source_enabled(state, source.id()).await?;
    match source.portal_auth_mode() {
        PortalAuthMode::Oauth => {}
        PortalAuthMode::Password => {
            return Err(PortalError::bad(
                "this source uses password login; call /login instead",
            ));
        }
        PortalAuthMode::None => {
            return Err(PortalError::bad("this source has no sign-in"));
        }
    }
    let store = source.display_name().to_string();
    let plugin = source.id().to_string();
    let person = person_name(state, identity_id).await?;
    let (url, mut access) =
        start_source_oauth_session(state, source, identity_id, from, local_origin).await?;
    if let Some(origin) = local_origin {
        access.open_on(origin);
    }
    Ok(StartedSignIn {
        url,
        store,
        plugin,
        person,
        access,
    })
}

/// The name people know the portal identity `identity_id` by: the patron's
/// display name, else what they sign in with, else the identity's own label.
///
/// # Arguments
///
/// * `state` - Portal state holding the library.
/// * `identity_id` - The identity that signs in.
async fn person_name(state: &PortalState, identity_id: i64) -> Result<String, PortalError> {
    let library = state.library_snapshot().await;
    let identity = library
        .get_portal_identity_by_id(identity_id)
        .await?
        .ok_or_else(|| PortalError::bad("this sign-in belongs to nobody here"))?;
    let user = match identity.user_id {
        Some(id) => library.get_user(id).await?,
        None => None,
    };
    Ok(user
        .and_then(|user| user.display_name.or(user.login_name))
        .or(identity.label)
        .unwrap_or(identity.external_user_id))
}

/// Legacy `POST /libro/login` alias that forwards to the Libro password-login handler.
#[utoipa::path(
    operation_id = "portal_libro_login_legacy",
    post,
    path = "/libro/login",
    request_body = PasswordLoginBody,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The account was connected.", body = SourceConnected),
        (status = 400, description = "The Libro.fm source is not deployed here, or the store or the library database refused the step (the body carries its message).", body = PortalErrorBody, examples(
            ("not_deployed" = (summary = "The Libro.fm source is not deployed on this host.", value = json!({"error": "unknown source"}))),
            ("store_refused" = (summary = "The store rejected the email or password.", value = json!({"error": "internal: authentication error: oauth/token failed (401 Unauthorized): {\"error\":\"invalid_grant\"}"}))),
            ("library_failed" = (summary = "The library database refused the step.", value = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"}))),
        )),
        (status = 403, description = "The library's administrator has not allowed the caller to connect store accounts here.", body = PortalErrorBody, example = json!({"error": "this library's administrator hasn't allowed you to connect store accounts here"})),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
    ),
)]
#[deprecated(note = "legacy alias; call the `/sources/{id}/...` route instead")]
async fn libro_login_legacy(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Json(body): Json<PasswordLoginBody>,
) -> Result<Json<SourceConnected>, PortalError> {
    source_password_login(State(state), headers, Path("libro".into()), Json(body)).await
}

/// Legacy `POST /audible/start` alias that forwards to Audible OAuth start.
#[utoipa::path(
    operation_id = "portal_audible_start",
    post,
    path = "/audible/start",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The browser login URL.", body = OAuthStartUrl),
        (status = 400, description = "The Audible source is not deployed here, the store produced no login URL in time, the login stopped before it produced one, or the library database refused the step.", body = PortalErrorBody, examples(
            ("not_deployed" = (summary = "The Audible source is not deployed on this host.", value = json!({"error": "unknown source"}))),
            ("url_timeout" = (summary = "The store produced no login URL within five seconds.", value = json!({"error": "timed out waiting for OAuth login URL"}))),
            ("login_stopped" = (summary = "The store login failed before it produced a URL.", value = json!({"error": "OAuth login URL channel closed"}))),
            ("library_failed" = (summary = "The library database refused the step.", value = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"}))),
        )),
        (status = 403, description = "The library's administrator has not allowed the caller to connect store accounts here.", body = PortalErrorBody, example = json!({"error": "this library's administrator hasn't allowed you to connect store accounts here"})),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
        (status = 503, description = "The desktop app's window asked, and the app serves no address on this computer for the browser to open.", body = PortalErrorBody, example = json!({"error": "your browser can't open the sign-in yet, because this app isn't reachable at localhost; another program may be using its address. Try again in a moment"})),
    ),
)]
#[deprecated(note = "legacy alias; call the `/sources/{id}/...` route instead")]
async fn audible_start(
    State(state): State<PortalState>,
    headers: HeaderMap,
) -> Result<Json<OAuthStartUrl>, PortalError> {
    source_oauth_start(State(state), headers, Path("audible".into())).await
}

/// Start interactive OAuth via [`ContentSource::login_with_oauth_progress`].
///
/// The sign-in is served on the library's own origin under a fresh
/// `/api/portal/sign-in/{token}` path, so the link works wherever the
/// person's browser reaches the library; the URL returned is that path (or
/// the store's own `https://` page), which the library's introduction page
/// leads to.
async fn start_source_oauth_session(
    state: &PortalState,
    source: Arc<dyn ContentSource>,
    identity_id: i64,
    from: StartedFrom,
    local_origin: Option<&str>,
) -> Result<(String, SignInAccess), PortalError> {
    use bookclerk_source::{LoginOptions, OAuthProgress};
    use tokio::sync::mpsc;

    let library = state.library_snapshot().await;
    let origin = state
        .config
        .read()
        .await
        .integrations
        .effective_public_origin()
        .or(local_origin)
        .map(|origin| origin.trim_end_matches('/').to_string());
    let (token, route, access) =
        state
            .sign_ins
            .open(Arc::clone(&source), identity_id, SIGN_IN_TTL, origin, from);
    let sign_ins = state.sign_ins.clone();
    let progress_routes = sign_ins.clone();
    let progress_token = token.clone();
    let (url_tx, mut url_rx) = mpsc::channel::<String>(1);

    let on_end = Arc::clone(&state.on_sign_in_end);
    bookclerk_config::task::spawn(async move {
        let connected = run_browser_sign_in(
            &library,
            source.as_ref(),
            identity_id,
            LoginOptions {
                force: true,
                sign_in: Some(route),
                timeout_secs: Some(SIGN_IN_TTL.as_secs()),
                ..Default::default()
            },
            &move |progress| {
                if let OAuthProgress::LoginUrl {
                    url, session_id, ..
                } = &progress
                {
                    // Bind before the web app gets the URL, so its first
                    // request finds the session.
                    if let Some(session_id) = session_id {
                        progress_routes.bind(&progress_token, session_id.clone());
                    }
                    let _ = url_tx.try_send(url.clone());
                }
            },
        )
        .await;
        // Closed once the account is linked, not before: a page that sees
        // the sign-in gone then finds the connection.
        sign_ins.close(&token);
        on_end(connected);
    });

    let url = tokio::time::timeout(std::time::Duration::from_secs(5), url_rx.recv())
        .await
        .map_err(|_| PortalError::bad("timed out waiting for OAuth login URL"))?
        .ok_or_else(|| PortalError::bad("OAuth login URL channel closed"))?;
    Ok((url, access))
}

/// Runs one browser sign-in to its end and links the account it signed in
/// to. A failure is logged: the store's own page already told the person.
///
/// # Arguments
///
/// * `library` - The library.
/// * `source` - The storefront signing in.
/// * `identity_id` - The portal identity the sign-in runs for.
/// * `opts` - The login options, with the route its pages are served on.
/// * `on_progress` - Receives the login URL once the store has one.
///
/// # Returns
///
/// The account connected, or `None` when none was.
async fn run_browser_sign_in(
    library: &LibraryStore,
    source: &dyn ContentSource,
    identity_id: i64,
    opts: LoginOptions,
    on_progress: &(dyn Fn(bookclerk_source::OAuthProgress) + Send + Sync),
) -> Option<ConnectedAccount> {
    let source_id = source.id();
    let plugin_key = source.plugin_key();
    let scope = bookclerk_source::source_scope(library, source);
    let known = match known_account_ids(&scope).await {
        Ok(known) => known,
        Err(err) => {
            warn!(error = %err.message, source = %source_id, "portal OAuth login could not read the accounts");
            return None;
        }
    };
    let account = match source
        .login_with_oauth_progress(&scope, opts, on_progress)
        .await
    {
        Ok(account) => account,
        Err(err) => {
            warn!(%err, source = %source_id, "portal OAuth login failed");
            return None;
        }
    };
    // The operator may have stopped this member while the browser sign-in
    // ran.
    let allowed = bookclerk_control_plane::identity_may_connect_accounts(library, identity_id)
        .await
        .unwrap_or(false);
    if !allowed {
        warn!(
            source = %source_id,
            "portal OAuth login finished after connecting was turned off; not linked"
        );
        undo_refused_login(library, plugin_key, &account.account_id, &known).await;
        return None;
    }
    match link_after_login(
        library,
        identity_id,
        plugin_key,
        &account.account_id,
        source_id,
        account.scan_enabled,
    )
    .await
    {
        Ok(()) => {
            info!(
                account = %account.account_id,
                source = %source_id,
                "portal OAuth login completed"
            );
            Some(ConnectedAccount {
                plugin_key: plugin_key.to_string(),
                account_id: account.account_id,
            })
        }
        Err(err) => {
            warn!(
                error = %err.message,
                source = %source_id,
                "portal OAuth login finished but the account was not linked"
            );
            None
        }
    }
}

/// Lists store accounts linked to the signed-in identity, including disabled sources.
///
/// `signing_in` names the stores the caller has a browser sign-in open for on
/// this host. A store leaves it once that sign-in ends, and a connected
/// account is listed by then.
#[utoipa::path(
    operation_id = "portal_connections",
    get,
    path = "/connections",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "Store accounts linked to the caller.", body = ConnectionsResponse),
        (status = 400, description = "The library database refused the lookup.", body = PortalErrorBody, example = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"})),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
    ),
)]
async fn connections(
    State(state): State<PortalState>,
    headers: HeaderMap,
) -> Result<Json<ConnectionsResponse>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    let library = state.library_snapshot().await;
    // Before the links: a sign-in that ends in between is still listed as
    // open, and the next read finds its account.
    let signing_in = state.sign_ins.signing_in(identity.id);
    let links = library.list_account_links(identity.id).await?;
    let mut connections = Vec::new();
    for link in links {
        let acct = library
            .get_account(&link.plugin_key, &link.account_id)
            .await?;
        let brand = if let Some(s) = find_source(&state, &link.source).await {
            Some(Brand::from(s.portal_brand()))
        } else {
            state
                .integrations
                .read()
                .await
                .get(&link.source)
                .and_then(|i| i.portal_brand())
                .or_else(|| integration_brand(&link.source))
        };
        // Still list (and allow revoke of) connections even when the source
        // plugin is not deployed here — only new connect/login needs it.
        let content = find_source(&state, &link.plugin_key).await;
        // The account a patron's free titles are held through is nothing
        // they connected, and there is nothing at the store to check.
        if content.as_ref().is_some_and(|s| s.offers_open_titles()) {
            continue;
        }
        let source_enabled = content.is_some();
        let scan = scan_view(&library, &link.plugin_key, &link.account_id, acct.as_ref()).await?;
        let personal_sync = match content.as_ref() {
            Some(content) => {
                personal_sync_view(
                    &library,
                    content.as_ref(),
                    &link.plugin_key,
                    &link.account_id,
                )
                .await?
            }
            None => None,
        };
        let declared = declared_permissions(&library, content.as_deref(), &link.plugin_key).await?;
        let permissions =
            permission_views(&library, &declared, &link.plugin_key, &link.account_id).await?;
        let pace = pace_view(
            &library,
            &link.plugin_key,
            &link.account_id,
            content.map(|c| c.acquire_pace()),
        )
        .await?;
        connections.push(ConnectionInfo {
            plugin_key: link.plugin_key,
            account_id: link.account_id,
            source: link.source,
            label: acct.as_ref().and_then(|a| a.label.clone()),
            connection_status: acct
                .map(|a| a.connection_status)
                .unwrap_or_else(|| "active".into()),
            source_enabled,
            scan,
            brand: brand.map(|b| BrandInfo {
                bg: b.bg.into(),
                fg: b.fg.into(),
                accent: b.accent.into(),
                logo: (state.image_src)(b.logo_href()).unwrap_or_default(),
            }),
            pace,
            personal_sync,
            permissions,
        });
    }
    Ok(Json(ConnectionsResponse {
        connections,
        signing_in,
    }))
}

/// How one store account is checked for new books.
#[derive(Debug, Serialize, utoipa::ToSchema)]
struct ConnectionScanView {
    /// Whether scheduled scans include the account.
    #[schema(example = true)]
    enabled: bool,
    /// When a scan last read the account to its end (RFC 3339); absent before the first
    /// one.
    #[schema(example = "2026-12-23T15:00:00Z")]
    #[serde(skip_serializing_if = "Option::is_none")]
    checked_at: Option<String>,
    /// Titles the library holds through the account.
    #[schema(example = 42)]
    title_count: u64,
}

/// How `account` is checked for new books.
///
/// # Errors
///
/// Returns the library error.
async fn scan_view(
    library: &bookclerk_library::LibraryStore,
    plugin_key: &str,
    account_id: &str,
    account: Option<&bookclerk_library::AccountRecord>,
) -> Result<ConnectionScanView, PortalError> {
    let state = library.scan_state(plugin_key, account_id).await?;
    Ok(ConnectionScanView {
        enabled: account.is_some_and(|account| account.scan_enabled),
        checked_at: state
            .and_then(|state| state.last_read_at())
            .map(seconds_rfc3339),
        title_count: library
            .count_account_holdings(plugin_key, account_id)
            .await?,
    })
}

/// Largest body `set_connection_scan` reads, in bytes.
const MAX_SCAN_BODY_BYTES: usize = 256;

/// Body of the scan route.
// Describes the body for the API document; the route reads it with
// `bookclerk_library::parse_account_scan_request`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct ConnectionScanRequestBody {
    /// Whether scheduled scans include the account.
    #[schema(example = false)]
    enabled: bool,
}

/// Sets whether one of the caller's own store accounts is checked for new
/// books.
///
/// An account that is not checked keeps its books and can still be scanned
/// by name. Turning the checks on starts no scan; the next scheduled one
/// includes the account.
#[utoipa::path(
    operation_id = "portal_set_connection_scan",
    post,
    path = "/sources/{source}/connections/{account_id}/scan",
    params(("source" = String, Path, description = "Source plugin id or PluginKey."), ("account_id" = String, Path, description = "Store account id.")),
    request_body(content = ConnectionScanRequestBody, content_type = "application/json"),
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The switch was stored; the account's checks as they now stand.", body = ConnectionScanView),
        (status = 400, description = "The body is not `{\"enabled\": true|false}`, or the account is not linked to this identity or is signed out.", body = PortalErrorBody, examples(
            ("invalid" = (summary = "Not a boolean.", value = json!({"error": "invalid input: scan body: invalid type: string \"yes\", expected a boolean at line 1 column 16"}))),
            ("not_linked" = (summary = "No link between this identity and the account.", value = json!({"error": "account not linked to this identity"}))),
            ("signed_out" = (summary = "The account was revoked.", value = json!({"error": "this account is signed out; connect it again"}))),
            ("open_store" = (summary = "The store's titles are free to take, with no library to check.", value = json!({"error": "this store keeps no library to check"}))),
        )),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
        (status = 413, description = "The body is longer than 256 bytes.", body = PortalErrorBody, example = json!({"error": "the body is at most 256 bytes"})),
        (status = 415, description = "The request did not declare an `application/json` body.", body = PortalErrorBody, examples(
            ("not_json" = (summary = "No JSON Content-Type.", value = json!({"error": "the body must be sent as application/json"}))),
        )),
    ),
)]
async fn set_connection_scan(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Path((source, account_id)): Path<(String, String)>,
    body: axum::body::Body,
) -> Result<Json<ConnectionScanView>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    let body = read_json_body(&headers, body, MAX_SCAN_BODY_BYTES).await?;
    let enabled = bookclerk_library::parse_account_scan_request(&body)
        .map_err(|err| PortalError::bad(format!("invalid input: {err}")))?;
    let library = state.library_snapshot().await;
    let links = library.list_account_links(identity.id).await?;
    let Some(link) = links.iter().find(|l| {
        l.account_id == account_id
            && (l.plugin_key == source || l.source.eq_ignore_ascii_case(&source))
    }) else {
        return Err(PortalError::bad("account not linked to this identity"));
    };
    if find_source(&state, &link.plugin_key)
        .await
        .is_some_and(|s| s.offers_open_titles())
    {
        return Err(PortalError::bad("this store keeps no library to check"));
    }
    if !library
        .set_connected_scan_enabled(identity.id, &link.plugin_key, &link.account_id, enabled)
        .await?
    {
        return Err(PortalError::bad(
            "this account is signed out; connect it again",
        ));
    }
    let account = library
        .get_account(&link.plugin_key, &link.account_id)
        .await?;
    let view = scan_view(
        &library,
        &link.plugin_key,
        &link.account_id,
        account.as_ref(),
    )
    .await?;
    Ok(Json(view))
}

/// The patron's own state that syncs with one store account, for the
/// Accounts page (`docs/adr/store-personal-state.md`).
#[derive(Debug, Serialize, utoipa::ToSchema)]
struct PersonalSyncView {
    /// Whether position, finished, ratings and reviews sync with the
    /// account.
    #[schema(example = true)]
    enabled: bool,
    /// The fields Bookclerk reads from the store: `position`, `finished`,
    /// `ratings`, `review`.
    #[schema(example = json!(["position", "finished", "ratings", "review"]))]
    reads: Vec<&'static str>,
    /// The fields Bookclerk writes to the store. A review is written only
    /// when the patron ticks "Also post on the store" for it.
    #[schema(example = json!(["position", "finished", "ratings", "review"]))]
    writes: Vec<&'static str>,
    /// When the last pull finished (RFC 3339).
    #[schema(example = "2026-12-16T04:00:00Z")]
    pulled_at: Option<String>,
    /// When the last push finished (RFC 3339).
    #[schema(example = "2026-12-16T04:01:00Z")]
    pushed_at: Option<String>,
    /// Why the last sync failed, when it did.
    #[schema(example = json!(null))]
    last_error: Option<String>,
}

/// The names of the fields `fields` declares.
fn personal_field_names(fields: &bookclerk_plugin_abi::PersonalFields) -> Vec<&'static str> {
    [
        (fields.position, "position"),
        (fields.finished, "finished"),
        (fields.ratings, "ratings"),
        (fields.review, "review"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect()
}

/// The personal-state sync of one account, or `None` when its store syncs
/// none.
///
/// # Errors
///
/// Returns the library error.
async fn personal_sync_view(
    library: &bookclerk_library::LibraryStore,
    content: &dyn ContentSource,
    plugin_key: &str,
    account_id: &str,
) -> Result<Option<PersonalSyncView>, PortalError> {
    let support = content.personal_state_support();
    if !support.any() {
        return Ok(None);
    }
    let status = library.personal_sync_status(plugin_key, account_id).await?;
    Ok(Some(PersonalSyncView {
        enabled: status.enabled,
        reads: personal_field_names(&support.reads),
        writes: personal_field_names(&support.writes),
        pulled_at: status.pulled_at.map(seconds_rfc3339),
        pushed_at: status.pushed_at.map(seconds_rfc3339),
        last_error: status.last_error,
    }))
}

/// `at` as RFC 3339 text to the second, in UTC.
fn seconds_rfc3339(at: chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Largest body `set_connection_personal_sync` reads, in bytes.
const MAX_PERSONAL_SYNC_BODY_BYTES: usize = 256;

/// Body of the personal-sync route.
// Describes the body for the API document; the route reads it with
// `bookclerk_library::parse_personal_sync_request`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct PersonalSyncRequestBody {
    /// Whether the account's position, finished, ratings and reviews sync.
    #[schema(example = false)]
    enabled: bool,
}

/// Turns the sync of the caller's own listening position, finished flags,
/// ratings and reviews with one of their store accounts on or off.
///
/// On by default for a store that declares personal-state fields; a review
/// is still posted only when the patron ticks "Also post on the store".
#[utoipa::path(
    operation_id = "portal_set_connection_personal_sync",
    post,
    path = "/sources/{source}/connections/{account_id}/personal-sync",
    params(("source" = String, Path, description = "Source plugin id or PluginKey."), ("account_id" = String, Path, description = "Store account id.")),
    request_body(content = PersonalSyncRequestBody, content_type = "application/json"),
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The switch was stored; the account's sync as it now stands.", body = PersonalSyncView),
        (status = 400, description = "The body is not `{\"enabled\": true|false}`, the account is not linked to this identity, or its store syncs no personal state.", body = PortalErrorBody, examples(
            ("invalid" = (summary = "Not a boolean.", value = json!({"error": "invalid input: personal-sync body: invalid type: string \"yes\", expected a boolean at line 1 column 16"}))),
            ("not_linked" = (summary = "No link between this identity and the account.", value = json!({"error": "account not linked to this identity"}))),
            ("unsupported" = (summary = "The store syncs nothing.", value = json!({"error": "this store syncs no personal state"}))),
        )),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
        (status = 413, description = "The body is longer than 256 bytes.", body = PortalErrorBody, example = json!({"error": "the body is at most 256 bytes"})),
        (status = 415, description = "The request did not declare an `application/json` body.", body = PortalErrorBody, examples(
            ("not_json" = (summary = "No JSON Content-Type.", value = json!({"error": "the body must be sent as application/json"}))),
        )),
    ),
)]
async fn set_connection_personal_sync(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Path((source, account_id)): Path<(String, String)>,
    body: axum::body::Body,
) -> Result<Json<PersonalSyncView>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    let body = read_json_body(&headers, body, MAX_PERSONAL_SYNC_BODY_BYTES).await?;
    let enabled = bookclerk_library::parse_personal_sync_request(&body)
        .map_err(|err| PortalError::bad(format!("invalid input: {err}")))?;
    let library = state.library_snapshot().await;
    let links = library.list_account_links(identity.id).await?;
    let Some(link) = links.iter().find(|l| {
        l.account_id == account_id
            && (l.plugin_key == source || l.source.eq_ignore_ascii_case(&source))
    }) else {
        return Err(PortalError::bad("account not linked to this identity"));
    };
    // A store with nothing to sync has no switch: refuse before writing.
    let Some(content) = find_source(&state, &link.plugin_key)
        .await
        .filter(|content| content.personal_state_support().any())
    else {
        return Err(PortalError::bad("this store syncs no personal state"));
    };
    library
        .set_personal_sync_enabled(&link.plugin_key, &link.account_id, enabled)
        .await?;
    personal_sync_view(
        &library,
        content.as_ref(),
        &link.plugin_key,
        &link.account_id,
    )
    .await?
    .map(Json)
    .ok_or_else(|| PortalError::bad("this store syncs no personal state"))
}

/// Whether a store's plugin may use one outside service with one store
/// account (`docs/server/stores.md#outside-services`).
#[derive(Debug, Serialize, utoipa::ToSchema)]
struct ConnectionPermissionView {
    /// Key of the permission in the plugin's manifest; names it in the route
    /// that answers it.
    #[schema(example = "cover_lookup")]
    permission: String,
    /// The plugin's own short name for what it asks for.
    #[schema(example = "Look up covers elsewhere")]
    title: String,
    /// The plugin's own account of what the service gets and why.
    #[schema(example = "Sends the book's title to the service.")]
    description: String,
    /// The outside service, as a plain name or a host name with an optional
    /// port; never a URL.
    #[schema(example = "covers.example.com")]
    service: String,
    /// Id of this question, to send back with the answer; new whenever the
    /// service changes.
    #[schema(example = "6f1c1f0e-6f0b-4a53-9a51-0c6b7d6f3f0a")]
    question: String,
    /// `asked` while the owner has not answered, then `allowed` or
    /// `refused`. The plugin may use the service only while it is `allowed`.
    #[schema(example = "asked")]
    answer: &'static str,
}

/// The outside services a store's plugin may ask an account's owner for:
/// from the plugin while it is deployed here, and otherwise from the version
/// the library pinned, since a branch or another node may be the one that
/// downloads and needs the answer.
///
/// # Arguments
///
/// * `content` - The deployed storefront, when this node has it.
/// * `plugin_key` - The storefront's key.
///
/// # Errors
///
/// Returns the library error.
async fn declared_permissions(
    library: &bookclerk_library::LibraryStore,
    content: Option<&dyn ContentSource>,
    plugin_key: &str,
) -> Result<Vec<DeclaredAccountPermission>, PortalError> {
    if let Some(content) = content {
        return Ok(content.account_permissions().to_vec());
    }
    let pinned = bookclerk_control_plane::load_plugin_schema(library, plugin_key).await?;
    Ok(pinned
        .map(|pinned| pinned.account_permissions)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
            Some(DeclaredAccountPermission {
                key: bookclerk_plugin_abi::PermissionKey::parse(&row.key)?,
                title: row.title.trim().to_owned(),
                description: row.description.trim().to_owned(),
            })
        })
        .collect())
}

/// The questions one account's owner is asked, for the permissions its
/// plugin declares, in the plugin's order. A stored question about a
/// permission the plugin no longer declares is left out.
///
/// # Errors
///
/// Returns the library error.
async fn permission_views(
    library: &bookclerk_library::LibraryStore,
    declared: &[DeclaredAccountPermission],
    plugin_key: &str,
    account_id: &str,
) -> Result<Vec<ConnectionPermissionView>, PortalError> {
    if declared.is_empty() {
        return Ok(Vec::new());
    }
    let asked = library.account_permissions(plugin_key, account_id).await?;
    Ok(declared
        .iter()
        .filter_map(|declared| {
            let question = asked
                .iter()
                .find(|question| question.about.permission == declared.key)?;
            Some(ConnectionPermissionView {
                permission: declared.key.as_str().to_owned(),
                title: declared.title.clone(),
                description: declared.description.clone(),
                service: question.about.service.as_str().to_owned(),
                question: question.id.as_str().to_owned(),
                answer: question.answer.as_str(),
            })
        })
        .collect())
}

/// Query of the permission route.
#[derive(Debug, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct PermissionQuery {
    /// The `question` the owner was shown. The answer is refused when the
    /// account is asked another one by now.
    question: String,
}

/// Largest body `set_connection_permission` reads, in bytes.
const MAX_PERMISSION_BODY_BYTES: usize = 256;

/// Body of the permission route.
// Describes the body for the API document; the route reads it with
// `bookclerk_library::parse_account_permission_request`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct PermissionRequestBody {
    /// Whether the store's plugin may use the service with this account.
    #[schema(example = true)]
    enabled: bool,
}

/// Answers whether a store's plugin may use an outside service with one of
/// the caller's own store accounts.
///
/// The answer covers the permission and the service shown on the account
/// only: another service is asked about again.
#[utoipa::path(
    operation_id = "portal_set_connection_permission",
    post,
    path = "/sources/{source}/connections/{account_id}/permissions/{permission}",
    params(("source" = String, Path, description = "Source plugin id or PluginKey."), ("account_id" = String, Path, description = "Store account id."), ("permission" = String, Path, description = "Key of the permission, as the account lists it."), PermissionQuery),
    request_body(content = PermissionRequestBody, content_type = "application/json"),
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The answer was stored; the question as it now stands.", body = ConnectionPermissionView),
        (status = 400, description = "The body is not `{\"enabled\": true|false}`, the account is not linked to this identity, no download has needed the permission, or the question is now about another service.", body = PortalErrorBody, examples(
            ("invalid" = (summary = "Not a boolean.", value = json!({"error": "invalid input: permission body: invalid type: string \"yes\", expected a boolean at line 1 column 16"}))),
            ("not_linked" = (summary = "No link between this identity and the account.", value = json!({"error": "account not linked to this identity"}))),
            ("not_asked" = (summary = "Nothing to answer.", value = json!({"error": "no download from this account has asked for this permission"}))),
            ("service_changed" = (summary = "The plugin asks about another service since.", value = json!({"error": "the service changed since the page was loaded; reload it and answer again"}))),
        )),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
        (status = 413, description = "The body is longer than 256 bytes.", body = PortalErrorBody, example = json!({"error": "the body is at most 256 bytes"})),
        (status = 415, description = "The request did not declare an `application/json` body.", body = PortalErrorBody, examples(
            ("not_json" = (summary = "No JSON Content-Type.", value = json!({"error": "the body must be sent as application/json"}))),
        )),
    ),
)]
async fn set_connection_permission(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Path((source, account_id, permission)): Path<(String, String, String)>,
    Query(query): Query<PermissionQuery>,
    body: axum::body::Body,
) -> Result<Json<ConnectionPermissionView>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    let body = read_json_body(&headers, body, MAX_PERMISSION_BODY_BYTES).await?;
    let allowed = bookclerk_library::parse_account_permission_request(&body)
        .map_err(|err| PortalError::bad(format!("invalid input: {err}")))?;
    let library = state.library_snapshot().await;
    let links = library.list_account_links(identity.id).await?;
    let Some(link) = links.iter().find(|l| {
        l.account_id == account_id
            && (l.plugin_key == source || l.source.eq_ignore_ascii_case(&source))
    }) else {
        return Err(PortalError::bad("account not linked to this identity"));
    };
    let not_asked =
        || PortalError::bad("no download from this account has asked for this permission");
    // Only a permission the plugin declares is shown to its owner, so only
    // such a one is answered.
    let content = find_source(&state, &link.plugin_key).await;
    let declared = declared_permissions(&library, content.as_deref(), &link.plugin_key).await?;
    let key = declared
        .iter()
        .find(|declared| declared.key.as_str() == permission)
        .map(|declared| declared.key.clone())
        .ok_or_else(not_asked)?;
    let view = || async {
        let views =
            permission_views(&library, &declared, &link.plugin_key, &link.account_id).await?;
        views
            .into_iter()
            .find(|view| view.permission == key.as_str())
            .ok_or_else(not_asked)
    };
    view().await?;
    // The answer is about the service the owner saw, never one that took its
    // place while the page was open.
    if !library
        .answer_account_permission(
            identity.id,
            &link.plugin_key,
            &link.account_id,
            &key,
            &bookclerk_library::PermissionQuestionId::from_client(query.question),
            allowed,
        )
        .await?
    {
        return Err(PortalError::bad(
            "the service changed since the page was loaded; reload it and answer again",
        ));
    }
    view().await.map(Json)
}

/// How fast Bookclerk downloads from one store account when it starts the
/// downloads itself, for the Accounts page.
#[derive(Debug, Serialize, utoipa::ToSchema)]
struct PaceView {
    /// `default` (the store's pace), `custom` or `unlimited`.
    #[schema(example = "default")]
    mode: &'static str,
    /// Downloads allowed in any rolling 24 hours now in force; `null` for
    /// no daily budget.
    #[schema(example = 100)]
    downloads_per_day: Option<u32>,
    /// Seconds between two downloads now in force.
    #[schema(example = 30)]
    min_gap_seconds: u64,
    /// The store's declared daily budget; `null` when it declares none or
    /// its plugin is not deployed here.
    #[schema(example = 100)]
    store_downloads_per_day: Option<u32>,
    /// The store's declared gap in seconds; `null` when its plugin is not
    /// deployed here.
    #[schema(example = 30)]
    store_min_gap_seconds: Option<u64>,
    /// Custom daily budget the operator set, when `mode` is `custom`.
    #[schema(example = json!(null))]
    custom_downloads_per_day: Option<u32>,
    /// Custom gap the operator set, when `mode` is `custom`.
    #[schema(example = json!(null))]
    custom_min_gap_seconds: Option<u32>,
    /// Downloads from this account in the last 24 hours, by hand or not.
    #[schema(example = 12)]
    downloads_last_day: usize,
    /// End of the cool-down the store asked for (RFC 3339), when one is
    /// running.
    #[schema(example = json!(null))]
    cooldown_until: Option<String>,
    /// When the next automatic download may start (RFC 3339); `null` when
    /// one may start now.
    #[schema(example = json!(null))]
    next_automatic_at: Option<String>,
}

/// Builds the [`PaceView`] of one account.
///
/// # Arguments
///
/// * `library` - The library store.
/// * `plugin_key` - The account's plugin.
/// * `account_id` - The account.
/// * `declared` - The storefront's declared pace, when its plugin is
///   deployed here (otherwise the host default stands in).
///
/// # Errors
///
/// Returns an error when the pace state cannot be read.
async fn pace_view(
    library: &LibraryStore,
    plugin_key: &str,
    account_id: &str,
    declared: Option<bookclerk_library::pacing::AcquirePace>,
) -> Result<PaceView, PortalError> {
    use bookclerk_library::pacing::{decide, PaceOverride, PaceVerdict};
    let now = chrono::Utc::now();
    let state = library
        .account_pace_state(plugin_key, account_id, now)
        .await?;
    let store = declared.unwrap_or_default();
    let pace = store.with_override(&state.override_);
    let (custom_downloads_per_day, custom_min_gap_seconds) = match state.override_ {
        PaceOverride::Custom {
            downloads_per_day,
            min_gap_seconds,
        } => (
            downloads_per_day.map(std::num::NonZeroU32::get),
            min_gap_seconds,
        ),
        PaceOverride::Default | PaceOverride::Unlimited => (None, None),
    };
    let rfc3339 =
        |at: chrono::DateTime<chrono::Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let next_automatic_at = match decide(&pace, &state.window, state.cooldown_until, now) {
        PaceVerdict::Go => None,
        PaceVerdict::Wait { until, .. } => Some(rfc3339(until)),
    };
    Ok(PaceView {
        mode: state.override_.mode_str(),
        downloads_per_day: pace.downloads_per_day.map(std::num::NonZeroU32::get),
        min_gap_seconds: pace.min_gap.as_secs(),
        store_downloads_per_day: declared
            .and_then(|d| d.downloads_per_day)
            .map(std::num::NonZeroU32::get),
        store_min_gap_seconds: declared.map(|d| d.min_gap.as_secs()),
        custom_downloads_per_day,
        custom_min_gap_seconds,
        downloads_last_day: state.window.count(),
        cooldown_until: state
            .cooldown_until
            .filter(|until| *until > now)
            .map(rfc3339),
        next_automatic_at,
    })
}

/// Largest pace body `set_connection_pace` reads, in bytes; a longer one
/// is answered `413` before it is parsed.
const MAX_PACE_BODY_BYTES: usize = 4096;

/// Changes how fast Bookclerk downloads from one of the caller's store
/// accounts when it starts the downloads itself, and returns the result.
///
/// The body sets `mode` (`default`, `custom` or `unlimited`); a custom pace
/// carries `downloads_per_day` (1 to 10000) and/or `min_gap_seconds` (0 to
/// 86400). `clear_cooldown: true` also ends a cool-down the store asked
/// for. Downloads a person starts are never held, whatever the pace.
#[utoipa::path(
    operation_id = "portal_set_connection_pace",
    post,
    path = "/sources/{source}/connections/{account_id}/pace",
    params(("source" = String, Path, description = "Source plugin id or PluginKey."), ("account_id" = String, Path, description = "Store account id.")),
    request_body(content = PaceRequestBody, content_type = "application/json"),
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The pace was stored; the account's pace as it now stands.", body = PaceView),
        (status = 400, description = "The body breaks a rule, or the account is not linked to this identity.", body = PortalErrorBody, examples(
            ("invalid" = (summary = "A custom pace with no values.", value = json!({"error": "invalid input: pace body: a custom pace needs downloads_per_day or min_gap_seconds"}))),
            ("not_linked" = (summary = "No link between this identity and the account.", value = json!({"error": "account not linked to this identity"}))),
        )),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
        (status = 413, description = "The body is longer than 4096 bytes.", body = PortalErrorBody, example = json!({"error": "the body is at most 4096 bytes"})),
        (status = 415, description = "The request did not declare an `application/json` body.", body = PortalErrorBody, examples(
            ("not_json" = (summary = "No JSON Content-Type.", value = json!({"error": "the body must be sent as application/json"}))),
        )),
    ),
)]
async fn set_connection_pace(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Path((source, account_id)): Path<(String, String)>,
    body: axum::body::Body,
) -> Result<Json<PaceView>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    let body = read_json_body(&headers, body, MAX_PACE_BODY_BYTES).await?;
    let request = bookclerk_library::pacing::parse_pace_request(&body)?;
    let library = state.library_snapshot().await;
    let links = library.list_account_links(identity.id).await?;
    let Some(link) = links.iter().find(|l| {
        l.account_id == account_id
            && (l.plugin_key == source || l.source.eq_ignore_ascii_case(&source))
    }) else {
        return Err(PortalError::bad("account not linked to this identity"));
    };
    if let Some(override_) = &request.override_ {
        library
            .set_account_pace_override(&link.plugin_key, &link.account_id, override_)
            .await?;
    }
    if request.clear_cooldown {
        library
            .clear_account_cooldown(&link.plugin_key, &link.account_id)
            .await?;
    }
    let declared = find_source(&state, &link.plugin_key)
        .await
        .map(|c| c.acquire_pace());
    Ok(Json(
        pace_view(&library, &link.plugin_key, &link.account_id, declared).await?,
    ))
}

/// Request body of the pace route, for the API reference (the route reads
/// the raw bytes with `bookclerk_library::pacing::parse_pace_request`).
#[derive(Debug, utoipa::ToSchema)]
// Read by the schema only; the route parses the bytes itself.
#[allow(dead_code)]
struct PaceRequestBody {
    /// `default`, `custom` or `unlimited`. Leave it out to only end the
    /// cool-down (then `clear_cooldown` must be `true`) and keep the stored
    /// pace.
    #[schema(example = "custom")]
    mode: Option<PaceModeSchema>,
    /// Custom downloads per rolling 24 hours; `custom` only.
    #[schema(example = 20, minimum = 1, maximum = 10000)]
    downloads_per_day: Option<u32>,
    /// Custom seconds between downloads; `custom` only.
    #[schema(example = 60, minimum = 0, maximum = 86400)]
    min_gap_seconds: Option<u32>,
    /// Also end a cool-down the store asked for.
    #[schema(example = false)]
    clear_cooldown: Option<bool>,
}

/// The `mode` of a [`PaceRequestBody`], for the API reference.
#[derive(Debug, utoipa::ToSchema)]
#[schema(rename_all = "snake_case")]
// Read by the schema only; the route parses the bytes itself.
#[allow(dead_code)]
enum PaceModeSchema {
    /// The storefront's declared pace.
    Default,
    /// The custom values in the same body.
    Custom,
    /// No budget and no gap (the store's cool-down still applies).
    Unlimited,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /connections`.
struct ConnectionsResponse {
    /// Linked store accounts the SPA may show or revoke.
    connections: Vec<ConnectionInfo>,
    /// Ids of the stores the caller has a browser sign-in open for on this
    /// host, in order. A sign-in ends when it connects an account, fails or
    /// runs out of time (five minutes).
    #[schema(example = json!(["audible"]))]
    signing_in: Vec<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One linked store account on the portal Accounts page.
struct ConnectionInfo {
    /// Store account id (unique within its source).
    #[schema(example = "reader@example.com")]
    account_id: String,
    /// Source plugin id that owns this account.
    #[schema(example = "libro")]
    source: String,
    /// Provenance-qualified PluginKey that owns the account.
    #[schema(example = "platform:bookclerk/bookclerk-plugin-source-libro#libro")]
    plugin_key: String,
    /// Operator-facing account label when the store provided one.
    #[schema(example = "Household")]
    label: Option<String>,
    /// Connection state (`active`, revoked, …); defaults to `active` if the account row is missing.
    #[schema(example = "active")]
    connection_status: String,
    /// Whether `[sources.<id>] enabled` is currently true (new connects blocked when false).
    #[schema(example = true)]
    source_enabled: bool,
    /// How the account is checked for new books.
    scan: ConnectionScanView,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Storefront or integration brand when a plugin or fallback palette is available.
    brand: Option<BrandInfo>,
    /// How fast Bookclerk downloads from this account when it starts the
    /// downloads itself.
    pace: PaceView,
    /// The patron's own state that syncs with this account; absent when
    /// its store syncs none or its plugin is not deployed here.
    #[serde(skip_serializing_if = "Option::is_none")]
    personal_sync: Option<PersonalSyncView>,
    /// The outside services a download from this account needed, each with
    /// its owner's answer; empty until a download needed one.
    permissions: Vec<ConnectionPermissionView>,
}

/// Marks a store account revoked, signs it out, deletes its stored credentials, then unlinks it.
///
/// The account is addressed by `(source, account_id)`: the same store id may
/// exist under two plugins. `source` is the alias or plugin key of the link.
///
/// Links are exclusive (one identity per account), so the caller's link is
/// the account's only one and revoking it always clears the credentials.
/// Every step runs while the link still exists, in this order: the account
/// is marked revoked (which also turns scanning off, so no job picks it up
/// half-cleaned) and its holdings and scan checkpoints go; the plugin signs
/// it out at the store (for example, Audible deregisters its device), best
/// effort; then one atomic batch, guarded on the link and serialized with
/// logins of the same store account, marks it revoked again, deletes its
/// `encrypted_secrets` rows and removes the link. Any failed library step
/// answers 503 and keeps the link, so the same request retries the
/// cleanup. Already-acquired library rows stay (product policy).
#[utoipa::path(
    operation_id = "portal_revoke_connection",
    post,
    path = "/sources/{source}/connections/{account_id}/revoke",
    params(("source" = String, Path, description = "Source plugin id."), ("account_id" = String, Path, description = "Store account id.")),
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The account was marked revoked, its stored credentials were deleted, and it was unlinked.", body = PortalOk),
        (status = 400, description = "The account is not linked to this identity (also when a concurrent revoke unlinked it first), or the library database refused to read this identity's links (the body carries its message).", body = PortalErrorBody, examples(
            ("not_linked" = (summary = "No link between this identity and the account.", value = json!({"error": "account not linked to this identity"}))),
            ("library_failed" = (summary = "The library database refused the read.", value = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"}))),
        )),
        (status = 401, description = "The caller is not signed in, or the portal session expired.", body = PortalErrorBody, examples(
            ("not_signed_in" = (summary = "No portal session cookie.", value = json!({"error": "not signed in"}))),
            ("session_expired" = (summary = "The cookie names a session that is gone.", value = json!({"error": "session expired"}))),
        )),
        (status = 503, description = "A cleanup step failed: marking the account revoked, or the batch that deletes its stored credentials and removes the link. The account stays linked, so repeating the request runs the cleanup again. When the cleanup task itself stopped, the daemon log names it; a repeat either finishes the cleanup or, if the unlink had already run, answers 400 `account not linked to this identity`.", body = PortalErrorBody, examples(
            ("step_failed" = (summary = "The library database refused a cleanup step.", value = json!({"error": "revoke cleanup failed: ORM / database plugin error: Execution Error: error returned from database: database is locked"}))),
            ("task_stopped" = (summary = "The cleanup task panicked.", value = json!({"error": "revoke cleanup failed: task 12 panicked"}))),
        )),
    ),
)]
async fn revoke_connection(
    State(state): State<PortalState>,
    headers: HeaderMap,
    Path((source, account_id)): Path<(String, String)>,
) -> Result<Json<PortalOk>, PortalError> {
    let identity = require_identity(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let links = library.list_account_links(identity.id).await?;
    let Some(link) = links.iter().find(|l| {
        l.account_id == account_id
            && (l.plugin_key == source || l.source.eq_ignore_ascii_case(&source))
    }) else {
        return Err(PortalError::bad("account not linked to this identity"));
    };
    let plugin_key = link.plugin_key.clone();
    let content = find_source(&state, &plugin_key).await;
    // Runs as its own task so the API deadline cancelling this handler can
    // never stop the cleanup between two of its steps.
    let cleanup = bookclerk_config::task::spawn(async move {
        // Mark the account revoked first: scanning goes off before its
        // credentials do, so no job runs against a half-cleaned account.
        library
            .revoke_credentials(&plugin_key, &account_id)
            .await
            .map_err(cleanup_failed)?;
        // Let the plugin sign the account out at the store (for example,
        // deregister the login device) while its credentials still exist.
        // Best effort and time-bounded by the plugin host: a missing plugin
        // or store error never blocks revoke.
        if let Some(content) = content {
            let scope = bookclerk_source::source_scope(&library, content.as_ref());
            if let Err(err) = content.revoke_credentials(&scope, &account_id).await {
                warn!(%account_id, %err, "store sign-out failed on revoke");
            }
        } else {
            warn!(
                %account_id,
                %plugin_key,
                "plugin not deployed on this host; revoking without store sign-out"
            );
        }
        // One atomic batch, guarded on the link and serialized with logins
        // of the same store account: the account is marked revoked, its
        // sealed credentials deleted and the link removed together, so a
        // failure leaves the link (and the retry) in place and a
        // concurrent reconnect can never leave live credentials unlinked.
        match bookclerk_control_plane::revoke_account_link(
            &library,
            identity.id,
            &plugin_key,
            &account_id,
        )
        .await
        .map_err(cleanup_failed)?
        {
            bookclerk_control_plane::LinkRevoked::Revoked => Ok(()),
            bookclerk_control_plane::LinkRevoked::NotLinked => {
                Err(PortalError::bad("account not linked to this identity"))
            }
        }
    });
    cleanup
        .await
        .map_err(|err| PortalError::unavailable(format!("revoke cleanup failed: {err}")))??;
    Ok(Json(PortalOk { ok: true }))
}

/// Message of the 409 a login answers when its sign-in was taken back
/// before it could link the account.
const SIGN_IN_TAKEN_BACK: &str =
    "this account has no saved sign-in (it was disconnected while the sign-in finished); sign in again";

/// Links the account a login signed in to, as one atomic batch serialized
/// with a refused login's cleanup and with revokes of the same store
/// account ([`bookclerk_control_plane::link_signed_in_account`]).
///
/// # Errors
///
/// Answers 400 when another identity holds the account, 409 when the
/// account's sign-in was taken back before the link, and the library
/// error otherwise.
async fn link_after_login(
    library: &bookclerk_library::LibraryStore,
    identity_id: i64,
    plugin_key: &str,
    account_id: &str,
    source: &str,
    scan_enabled: bool,
) -> Result<(), PortalError> {
    use bookclerk_control_plane::SignInLink;
    match bookclerk_control_plane::link_signed_in_account(
        library,
        identity_id,
        plugin_key,
        account_id,
        source,
        scan_enabled,
    )
    .await?
    {
        SignInLink::Linked | SignInLink::AlreadyYours => Ok(()),
        SignInLink::LinkedToSomeoneElse => Err(PortalError::bad(format!(
            "account `{account_id}` is already linked to another user"
        ))),
        SignInLink::SignInTakenBack => Err(PortalError::conflict(SIGN_IN_TAKEN_BACK)),
    }
}

/// Maps a failed revoke cleanup step to a retryable 503 and logs it.
///
/// The account is still linked when a step fails, so the same request can
/// run the cleanup again.
fn cleanup_failed(err: bookclerk_library::LibraryError) -> PortalError {
    warn!(%err, "revoke cleanup step failed; account stays linked");
    PortalError::unavailable(format!("revoke cleanup failed: {err}"))
}

/// Resolves the portal identity from the session cookie, or returns 401.
pub(super) async fn require_identity(
    state: &PortalState,
    headers: &HeaderMap,
) -> Result<bookclerk_library::PortalIdentity, PortalError> {
    let raw = cookie_value(headers, SESSION_COOKIE)
        .ok_or_else(|| PortalError::unauthorized("not signed in"))?;
    let library = state.library_snapshot().await;
    identity_from_session(&library, &raw)
        .await?
        .ok_or_else(|| PortalError::unauthorized("session expired"))
}

/// Rejects connect/login when no deployment of the source runs on this host.
async fn require_source_enabled(state: &PortalState, id: &str) -> Result<(), PortalError> {
    if find_source(state, id).await.is_none() {
        return Err(PortalError::bad(format!(
            "source `{id}` is not deployed on this host"
        )));
    }
    Ok(())
}

/// Refuses with 403 when the library's operator turned off connecting
/// store accounts for the user behind `identity_id`.
async fn require_may_connect(state: &PortalState, identity_id: i64) -> Result<(), PortalError> {
    let library = state.library_snapshot().await;
    if bookclerk_control_plane::identity_may_connect_accounts(&library, identity_id).await? {
        Ok(())
    } else {
        Err(PortalError::forbidden(ACCOUNTS_NOT_ALLOWED))
    }
}

/// The ids of the usable accounts `scope`'s storefront already has, read
/// before a login so a refused login can tell an account it added (or
/// brought back from `revoked`) from one that was already in use here.
async fn known_account_ids(
    scope: &bookclerk_library::SourceScope,
) -> Result<std::collections::HashSet<String>, PortalError> {
    Ok(scope
        .list_accounts()
        .await?
        .into_iter()
        .filter(|account| account.connection_status != "revoked")
        .map(|account| account.account_id)
        .collect())
}

/// How many times a refused login's cleanup batch is tried before the
/// failure is left to the log.
const UNDO_ATTEMPTS: usize = 3;

/// Takes back an account a login stored when the operator's rule refused
/// it afterwards: its secrets are deleted and the account is marked
/// revoked with scans off, so nothing can use it.
///
/// An account that was already in use here before the login (in
/// `known`), or that someone's link holds when the cleanup runs (another
/// login of it finished meanwhile), is left as it is: the cleanup is one
/// atomic batch guarded on the account having no link. The batch is
/// idempotent, so a failed one is tried again, up to [`UNDO_ATTEMPTS`]
/// times.
async fn undo_refused_login(
    library: &bookclerk_library::LibraryStore,
    plugin_key: &str,
    account_id: &str,
    known: &std::collections::HashSet<String>,
) {
    if known.contains(account_id) {
        return;
    }
    for attempt in 1..=UNDO_ATTEMPTS {
        match bookclerk_control_plane::revoke_unlinked_account(library, plugin_key, account_id)
            .await
        {
            Ok(()) => return,
            Err(err) if attempt == UNDO_ATTEMPTS => {
                warn!(error = %err, plugin_key, "could not take back a refused login's account");
            }
            Err(_) => {}
        }
    }
}

/// Message of the 403 a connect answers when the operator does not let
/// the caller connect store accounts on this library.
const ACCOUNTS_NOT_ALLOWED: &str =
    "this library's administrator hasn't allowed you to connect store accounts here";

/// Looks up a content source by plugin id or alias.
async fn find_source(state: &PortalState, id_or_alias: &str) -> Option<Arc<dyn ContentSource>> {
    state.sources.read().await.get(id_or_alias)
}

/// Sets the portal session cookie (`Path=/`, TTL from `portal_session_ttl_hours`) and returns `{ ok: true }`.
async fn session_response(session: String, state: &PortalState) -> Response {
    let cfg = state.config.read().await;
    let max_age = cfg.integrations.portal_session_ttl_hours * 3600;
    let flags = session_cookie_flags(cfg.integrations.effective_public_origin());
    // Path=/ so the SPA (and /api/portal) can share the session cookie.
    let cookie = format!("{SESSION_COOKIE}={session}; {flags}; Max-Age={max_age}");
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(PortalOk { ok: true }),
    )
        .into_response()
}

/// Extracts a named cookie value from the `Cookie` header, if present.
pub(super) fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie.split(';') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix(name) {
            if let Some(v) = rest.strip_prefix('=') {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Mint a claim ticket for an external user (daemon watcher / CLI).
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `config` - Loaded Bookclerk configuration.
/// * `user` - External user identity from an integration login/watcher.
/// * `created_by` - Actor string recorded on the claim ticket (`daemon`, CLI user, …).
///
/// # Returns
///
/// On success, `crate::Result<crate::tickets::MintedClaimTicket>`.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn mint_for_external_user(
    library: &LibraryStore,
    config: &Config,
    user: &ExternalUser,
    created_by: &str,
) -> crate::Result<crate::tickets::MintedClaimTicket> {
    let minted = mint_claim_ticket(library, &config.integrations, user, created_by).await?;
    if let Some(url) = crate::tickets::ticket_portal_url(&config.integrations, &minted.token) {
        info!(%url, identity = minted.identity.id, "minted claim ticket");
    } else {
        info!(
            token = %minted.token,
            identity = minted.identity.id,
            "minted claim ticket (set integrations.public_origin to log a URL)"
        );
    }
    Ok(minted)
}

/// Reads a body declared as JSON, at most `max` bytes of it, for a parser
/// that takes bytes.
///
/// # Errors
///
/// 415 when the request does not declare `application/json`, and 413 for a
/// longer body.
pub(super) async fn read_json_body(
    headers: &HeaderMap,
    body: axum::body::Body,
    max: usize,
) -> Result<axum::body::Bytes, PortalError> {
    let declared_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"));
    if !declared_json {
        return Err(PortalError::not_json());
    }
    axum::body::to_bytes(body, max)
        .await
        .map_err(|_| PortalError::too_large(max))
}

/// Has `integration` check a username and password, for at most
/// [`INTEGRATION_SIGN_IN_TIMEOUT`].
///
/// # Errors
///
/// The integration's error, or [`IntegrationError::Unavailable`] when it did
/// not answer in time.
async fn authenticate_in_time(
    integration: &dyn crate::Integration,
    username: &str,
    password: &str,
) -> crate::Result<ExternalUser> {
    let asked = integration.authenticate_user(username, password);
    tokio::time::timeout(INTEGRATION_SIGN_IN_TIMEOUT, asked)
        .await
        .unwrap_or_else(|_| {
            Err(IntegrationError::Unavailable(format!(
                "no answer within {} seconds",
                INTEGRATION_SIGN_IN_TIMEOUT.as_secs()
            )))
        })
}

/// How a claim ticket that did not redeem counts. The library's own refusal,
/// such as another nonce for a ticket already redeemed, is no fault of it.
fn ticket_outcome(err: &IntegrationError) -> AttemptOutcome {
    match err {
        IntegrationError::Library(bookclerk_library::LibraryError::Other(detail))
            if detail.to_string() == CLAIM_REFUSED =>
        {
            AttemptOutcome::Refused
        }
        other => refusal_or_fault(other),
    }
}

/// How a failed check counts: a refusal, unless what checks it failed or
/// did not answer.
fn refusal_or_fault(err: &IntegrationError) -> AttemptOutcome {
    match err {
        IntegrationError::Library(_)
        | IntegrationError::Config(_)
        | IntegrationError::RateLimited { .. }
        | IntegrationError::Unavailable(_) => AttemptOutcome::NotChecked,
        IntegrationError::Api { status, .. } if *status >= 500 => AttemptOutcome::NotChecked,
        IntegrationError::Api { .. }
        | IntegrationError::Other(_)
        | IntegrationError::Message(_) => AttemptOutcome::Refused,
    }
}

#[derive(Debug)]
/// Handler error mapped to an HTTP status and `{ "error": ... }` JSON body.
pub(super) struct PortalError {
    /// HTTP status returned to the SPA.
    status: StatusCode,
    /// Operator-facing error text (no structured code).
    message: String,
    /// How long to wait before asking again, sent as `Retry-After`.
    retry_after: Option<std::time::Duration>,
}

impl PortalError {
    /// Builds a 429 for a client or account with too many refused sign-ins.
    fn too_many(retry_after: std::time::Duration) -> Self {
        let secs = retry_after.as_secs().max(1);
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: format!(
                "Too many failed sign-in attempts. Try again in {secs} second{}.",
                if secs == 1 { "" } else { "s" }
            ),
            retry_after: Some(retry_after),
        }
    }

    /// The answer to an attempt the sign-in throttle did not let through.
    fn refused(refusal: GateRefusal) -> Self {
        match refusal {
            GateRefusal::TooMany(retry_after) => Self::too_many(retry_after),
            GateRefusal::Unavailable => {
                Self::unavailable("The library did not answer in time. Try again.")
            }
        }
    }

    /// The answer to a caller who has not signed in: what they can act on
    /// as it is, and for a fault of the library a general message, with the
    /// detail in the log.
    ///
    /// # Arguments
    ///
    /// * `route` - What was being done, for the log line.
    /// * `err` - The failure.
    fn before_sign_in(route: &'static str, err: IntegrationError) -> Self {
        use bookclerk_library::LibraryError as E;
        let err = match err {
            IntegrationError::Library(err) => err,
            other @ (IntegrationError::Message(_) | IntegrationError::RateLimited { .. }) => {
                return other.into()
            }
            other @ (IntegrationError::Api { .. }
            | IntegrationError::Config(_)
            | IntegrationError::Unavailable(_)
            | IntegrationError::Other(_)) => {
                warn!(route, error = %other, "sign-in could not be completed");
                return Self::bad("The library could not complete the sign-in. Try again.");
            }
        };
        match err {
            E::Unavailable(detail) => {
                warn!(route, error = %detail, "sign-in could not be completed");
                Self::unavailable("The library did not answer in time. Try again.")
            }
            // The ticket was used up between the check and the redeem.
            E::Other(detail) if detail.to_string() == CLAIM_REFUSED => Self::bad(CLAIM_REFUSED),
            err @ (E::Schema(_)
            | E::Orm(_)
            | E::Config(_)
            | E::Io(_)
            | E::OutcomeUnknown { .. }
            | E::Other(_)) => {
                warn!(route, error = %err, "sign-in could not be completed");
                Self::bad("The library could not complete the sign-in. Try again.")
            }
            err @ (E::NotFound(_)
            | E::LastAdministrator
            | E::LastOwner
            | E::InvalidEmail
            | E::Conflict(_)
            | E::Forbidden(_)
            | E::Invalid(_)
            | E::LimitExceeded(_)) => err.into(),
        }
    }

    /// Builds a 400 response for invalid input or a disabled/unknown source.
    pub(super) fn bad(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
            retry_after: None,
        }
    }

    /// Builds a 413 response for a body longer than `max` bytes.
    fn too_large(max: usize) -> Self {
        Self {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: format!("the body is at most {max} bytes"),
            retry_after: None,
        }
    }

    /// Builds a 415 response for a body that is not declared as JSON.
    fn not_json() -> Self {
        Self {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            message: "the body must be sent as application/json".into(),
            retry_after: None,
        }
    }

    /// Builds a 403 response for a step the library's operator does not
    /// allow this caller.
    fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: msg.into(),
            retry_after: None,
        }
    }

    /// Builds a 401 response for a missing or expired portal session.
    fn unauthorized(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: msg.into(),
            retry_after: None,
        }
    }

    /// Builds a 409 whose message names the conflicting change.
    fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
            retry_after: None,
        }
    }

    /// Builds a 503 response for a transient store outage (redeem retry path).
    fn unavailable(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: msg.into(),
            retry_after: None,
        }
    }
}

impl From<bookclerk_library::LibraryError> for PortalError {
    fn from(value: bookclerk_library::LibraryError) -> Self {
        match value {
            bookclerk_library::LibraryError::Unavailable(msg) => Self::unavailable(msg),
            other => Self::bad(other.to_string()),
        }
    }
}

impl From<bookclerk_library::KeyError> for PortalError {
    /// Answers a key or sealing failure exactly as the library error it
    /// converts to.
    fn from(value: bookclerk_library::KeyError) -> Self {
        bookclerk_library::LibraryError::from(value).into()
    }
}

impl From<crate::error::IntegrationError> for PortalError {
    fn from(value: crate::error::IntegrationError) -> Self {
        match value {
            crate::error::IntegrationError::Library(
                bookclerk_library::LibraryError::Unavailable(msg),
            ) => Self::unavailable(msg),
            other => Self::bad(other.to_string()),
        }
    }
}

/// JSON body of every portal error response.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PortalErrorBody {
    /// Operator-facing error text (no structured code).
    #[schema(example = "not signed in")]
    pub error: String,
}

/// JSON body of a portal route that has nothing to report beyond success.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PortalOk {
    /// Always `true`.
    #[schema(example = true)]
    pub ok: bool,
}

/// JSON body of a connected store account.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SourceConnected {
    /// Always `true`.
    #[schema(example = true)]
    pub ok: bool,
    /// The store's id for the account.
    #[schema(example = "reader@example.com")]
    pub account_id: String,
    /// The source's id, as listed by `GET /api/portal/sources`.
    #[schema(example = "libro")]
    pub source: String,
    /// The plugin that owns the account.
    #[schema(example = "bookclerk:source-libro")]
    pub plugin_key: String,
}

/// JSON body of an OAuth start: the browser login URL to open.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct OAuthStartUrl {
    /// The page to open: the library's own, which names the plugin that runs
    /// the sign-in and leads on to it. A path on the library's origin, bound
    /// to this sign-in; started from the desktop app's window, an address on
    /// this computer for the system browser that works once, within two
    /// minutes.
    #[schema(example = "/api/portal/sign-in/0f1e2d3c4b5a69788796a5b4c3d2e1f0")]
    pub url: String,
}

impl IntoResponse for PortalError {
    fn into_response(self) -> Response {
        let mut res = (
            self.status,
            Json(PortalErrorBody {
                error: self.message,
            }),
        )
            .into_response();
        if let Some(retry_after) = self.retry_after {
            res.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from(retry_after.as_secs().max(1)),
            );
        }
        res
    }
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
