//! Store sign-in for clerks ([`bookclerk_node_proto::ClerkStores`]).
//!
//! A clerk is a client of the library and runs no storefront, so its person
//! connects a store account on the library, with the same steps and the same
//! rules as on the library's own Accounts page. These routes take a library
//! card and nothing else: the daemon resolves the card before them and hands
//! over the person it belongs to as [`CardIdentity`].

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json, Router};
use bookclerk_node_proto::{
    is_clerk_store_text, is_store_id, parse_clerk_store_password, parse_clerk_store_sign_in,
    ClerkSignInPage, ClerkStore, ClerkStoreAccount, ClerkStoreAuth, ClerkStorePassword,
    ClerkStoreSignIn, ClerkStores, MAX_CLERK_STORES, MAX_CLERK_STORE_ACCOUNTS,
    MAX_CLERK_STORE_REQUEST_BYTES,
};
use bookclerk_source::PortalAuthMode;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::routes::{
    connect_with_password, read_json_body, start_browser_sign_in, PortalError, PortalErrorBody,
    PortalState, SIGN_IN_TIMEOUT_SECS,
};
use super::sign_in::{HandOffUse, StartedFrom};

/// Where the daemon nests [`clerk_store_routes`].
pub const CLERK_STORES_MOUNT: &str = "/api/clerk/v1";

/// The portal identity of the library card a request came with. The daemon
/// adds it once it has checked the card; the routes here answer 500 without
/// it, never a request with no card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardIdentity(pub i64);

/// The clerk store routes, before state: the daemon nests them at
/// [`CLERK_STORES_MOUNT`] behind its library card check and lists them in
/// its OpenAPI document.
///
/// # Returns
///
/// The routes, relative to their mount point.
pub fn clerk_store_routes() -> OpenApiRouter<PortalState> {
    OpenApiRouter::new()
        .routes(routes!(clerk_stores))
        .routes(routes!(clerk_store_sign_in))
        .routes(routes!(clerk_store_password))
}

/// The clerk store routes with their state, ready to nest.
///
/// # Arguments
///
/// * `state` - Shared portal state; the sign-ins it holds must be the ones
///   the portal routes serve.
pub fn clerk_store_router(state: PortalState) -> Router {
    clerk_store_routes().split_for_parts().0.with_state(state)
}

/// Lists the stores the library can connect accounts of and the accounts the
/// card's person has there, for a clerk's Accounts page.
#[utoipa::path(
    operation_id = "clerk_stores",
    get,
    path = "/stores",
    security(("clerkToken" = [])),
    responses(
        (status = 200, description = "The stores and the person's accounts.", body = ClerkStores),
        (status = 400, description = "The library database refused the lookup.", body = PortalErrorBody, example = json!({"error": "ORM / database plugin error: Execution Error: error returned from database: database is locked"})),
        (status = 401, description = "No library card was sent, or it no longer works (`unauthorized`).", body = PortalErrorBody, example = json!({"error": "unauthorized"})),
        (status = 403, description = "The connection failed the transport policy (`transport_insecure`), or the person must enroll a second factor first (`mfa_enrollment_required`).", body = PortalErrorBody, example = json!({"error": "transport_insecure"})),
        (status = 404, description = "The library does not serve clerks on this address (`node_api_unmounted`).", body = PortalErrorBody, example = json!({"error": "node_api_unmounted"})),
        (status = 503, description = "The library could not check the card; try again (`session_check_unavailable`).", body = PortalErrorBody, example = json!({"error": "session_check_unavailable"})),
    ),
)]
async fn clerk_stores(
    State(state): State<PortalState>,
    Extension(CardIdentity(identity_id)): Extension<CardIdentity>,
) -> Result<Json<ClerkStores>, PortalError> {
    let library = state.library_snapshot().await;
    // Read before the links, as the Accounts page's route does: a sign-in
    // that ends in between is still open here, and the next read finds its
    // account.
    let signing_in = state.sign_ins.signing_in(identity_id);
    let links = library.list_account_links(identity_id).await?;
    let may_connect =
        bookclerk_control_plane::identity_may_connect_accounts(&library, identity_id).await?;
    let mut stores = Vec::new();
    let mut accounts = Vec::new();
    // What the clerk would refuse to read is left out here, so one odd
    // name does not hide the other stores.
    let registry = state.sources.read().await;
    for source in registry.routed() {
        let auth = match source.portal_auth_mode() {
            PortalAuthMode::Oauth => ClerkStoreAuth::Browser,
            PortalAuthMode::Password => ClerkStoreAuth::Password,
            PortalAuthMode::None => continue,
        };
        // Two plugins may share an id; it then names neither, here as in a
        // sign-in, and a list with it twice would be refused whole.
        let named = is_store_id(source.id()) && registry.get(source.id()).is_some();
        if !named || stores.len() >= MAX_CLERK_STORES {
            continue;
        }
        let name = Some(source.display_name()).filter(|name| is_clerk_store_text(name));
        stores.push(ClerkStore {
            id: source.id().to_owned(),
            name: name.unwrap_or(source.id()).to_owned(),
            auth,
            signing_in: signing_in.iter().any(|id| id == source.id()),
        });
        for link in links.iter().filter(|l| l.plugin_key == source.plugin_key()) {
            if is_clerk_store_text(&link.account_id) && accounts.len() < MAX_CLERK_STORE_ACCOUNTS {
                accounts.push((source.id().to_owned(), link.clone()));
            }
        }
    }
    drop(registry);
    let mut answered = Vec::with_capacity(accounts.len());
    for (store, link) in accounts {
        let account = library
            .get_account(&link.plugin_key, &link.account_id)
            .await?;
        answered.push(ClerkStoreAccount {
            store,
            account_id: link.account_id,
            active: account
                .as_ref()
                .is_none_or(|account| account.connection_status == "active"),
            label: account
                .and_then(|account| account.label)
                .filter(|label| is_clerk_store_text(label)),
        });
    }
    Ok(Json(ClerkStores {
        may_connect,
        stores,
        accounts: answered,
    }))
}

/// Starts a browser sign-in to a store for the card's person.
///
/// The answer is a path on this library's origin that works once, within two
/// minutes: the clerk opens it in the system browser, and the library's own
/// page leads on to the sign-in. The account is linked, and a scan of it queued, as after
/// a sign-in started on the library's own Accounts page.
#[utoipa::path(
    operation_id = "clerk_store_sign_in",
    post,
    path = "/stores/sign-in",
    request_body = ClerkStoreSignIn,
    security(("clerkToken" = [])),
    responses(
        (status = 200, description = "The one-use path to open.", body = ClerkSignInPage),
        (status = 400, description = "The body is not a valid request, no deployed store has that id, the store does not sign in through the browser, or it named no page in time.", body = PortalErrorBody, example = json!({"error": "unknown source"})),
        (status = 401, description = "No library card was sent, or it no longer works (`unauthorized`).", body = PortalErrorBody, example = json!({"error": "unauthorized"})),
        (status = 403, description = "The library's administrator has not allowed the person to connect store accounts, the connection failed the transport policy (`transport_insecure`), or the person must enroll a second factor first (`mfa_enrollment_required`).", body = PortalErrorBody, example = json!({"error": "this library's administrator hasn't allowed you to connect store accounts here"})),
        (status = 404, description = "The library does not serve clerks on this address (`node_api_unmounted`).", body = PortalErrorBody, example = json!({"error": "node_api_unmounted"})),
        (status = 413, description = "The body is longer than 16384 bytes.", body = PortalErrorBody, example = json!({"error": "the body is at most 16384 bytes"})),
        (status = 415, description = "The request did not declare an `application/json` body.", body = PortalErrorBody, example = json!({"error": "the body must be sent as application/json"})),
        (status = 503, description = "The library could not check the card; try again (`session_check_unavailable`).", body = PortalErrorBody, example = json!({"error": "session_check_unavailable"})),
    ),
)]
async fn clerk_store_sign_in(
    State(state): State<PortalState>,
    Extension(CardIdentity(identity_id)): Extension<CardIdentity>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<ClerkSignInPage>, PortalError> {
    let body = read_json_body(&headers, body, MAX_CLERK_STORE_REQUEST_BYTES).await?;
    let body = parse_clerk_store_sign_in(&body)
        .ok_or_else(|| PortalError::bad("the body must name a store and whether an app asks"))?;
    let from = if body.app {
        StartedFrom::App
    } else {
        StartedFrom::Browser
    };
    let started = start_browser_sign_in(&state, identity_id, &body.store, from, None).await?;
    let open = std::time::Duration::from_secs(SIGN_IN_TIMEOUT_SECS);
    Ok(Json(ClerkSignInPage {
        path: state.sign_ins.hand_off(started, HandOffUse::Once(open)),
    }))
}

/// Signs in to a store that takes an email and a password, for the card's
/// person, and links the account to them.
#[utoipa::path(
    operation_id = "clerk_store_password",
    post,
    path = "/stores/password",
    request_body = ClerkStorePassword,
    security(("clerkToken" = [])),
    responses(
        (status = 204, description = "The account was connected."),
        (status = 400, description = "The body is not a valid request, no deployed store has that id, the store takes no password, or it refused the sign-in (the body carries its message).", body = PortalErrorBody, example = json!({"error": "unknown source"})),
        (status = 401, description = "No library card was sent, or it no longer works (`unauthorized`).", body = PortalErrorBody, example = json!({"error": "unauthorized"})),
        (status = 403, description = "The library's administrator has not allowed the person to connect store accounts, the connection failed the transport policy (`transport_insecure`), or the person must enroll a second factor first (`mfa_enrollment_required`).", body = PortalErrorBody, example = json!({"error": "this library's administrator hasn't allowed you to connect store accounts here"})),
        (status = 404, description = "The library does not serve clerks on this address (`node_api_unmounted`).", body = PortalErrorBody, example = json!({"error": "node_api_unmounted"})),
        (status = 409, description = "The account has no saved sign-in when the login links it: a revoke took it back meanwhile. Signing in again connects it.", body = PortalErrorBody, example = json!({"error": "this account has no saved sign-in (it was disconnected while the sign-in finished); sign in again"})),
        (status = 413, description = "The body is longer than 16384 bytes.", body = PortalErrorBody, example = json!({"error": "the body is at most 16384 bytes"})),
        (status = 415, description = "The request did not declare an `application/json` body.", body = PortalErrorBody, example = json!({"error": "the body must be sent as application/json"})),
        (status = 503, description = "The library could not check the card; try again (`session_check_unavailable`).", body = PortalErrorBody, example = json!({"error": "session_check_unavailable"})),
    ),
)]
async fn clerk_store_password(
    State(state): State<PortalState>,
    Extension(CardIdentity(identity_id)): Extension<CardIdentity>,
    headers: HeaderMap,
    body: Body,
) -> Result<StatusCode, PortalError> {
    let body = read_json_body(&headers, body, MAX_CLERK_STORE_REQUEST_BYTES).await?;
    let ClerkStorePassword {
        store,
        email,
        mut password,
    } = parse_clerk_store_password(&body)
        .ok_or_else(|| PortalError::bad("the body must hold a store, an email and a password"))?;
    connect_with_password(
        &state,
        identity_id,
        &store,
        &email,
        std::mem::take(&mut *password),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
