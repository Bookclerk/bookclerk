//! On a clerk: connecting store accounts on a library this install holds a
//! card for.
//!
//! A clerk runs no storefront and opens no port, so the library signs in to
//! the store for it ([`bookclerk_node_proto::ClerkStores`]). These routes
//! send the library's clerk routes with the card, for this install's own
//! Accounts page:
//!
//! - `GET /api/config/clerk/stores` lists the library's stores and the
//!   person's accounts there;
//! - `POST /api/config/clerk/stores/sign-in` starts a browser sign-in and
//!   answers the address to open in the system browser: a one-use page on
//!   the library's own origin, never one the library names elsewhere;
//! - `POST /api/config/clerk/stores/password` passes an email and password
//!   to the library, for a store that takes them. They are never stored or
//!   logged here.
//!
//! The library decides everything, as it does on its own Accounts page. Its
//! answers are read by the strict parsers of `bookclerk-node-proto`, and of
//! a refusal only the status is read.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bookclerk_control_plane::{load_clerk_card, load_clerk_link};
use bookclerk_node_client::OwnerEndpoint;
use bookclerk_node_proto::{
    is_store_id, parse_clerk_sign_in_page, parse_clerk_stores, ClerkStorePassword,
    ClerkStoreSignIn, ClerkStores, CLERK_AUTH_SCHEME, CLERK_STORES_PATH, CLERK_STORE_PASSWORD_PATH,
    CLERK_STORE_SIGN_IN_PATH, MAX_CLERK_STORES_BYTES,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::api::AppState;
use crate::auth::UserCaller;
use crate::library_link::join::join_error;
use crate::node_api::branch::require_branch_admin;

/// Longest email or password passed on, in bytes.
const MAX_CREDENTIAL_BYTES: usize = 1024;

/// Which library a clerk's Accounts page asks about.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ClerkStoresQuery {
    /// A library this install holds an active card for.
    #[param(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    library_id: String,
}

/// `POST /api/config/clerk/stores/sign-in` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClerkStoreSignInBody {
    /// The library that connects the account: one this install holds an
    /// active card for.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    library_id: String,
    /// The store to sign in to, by the id `GET /api/config/clerk/stores`
    /// lists.
    #[schema(example = "audible")]
    store: String,
    /// Whether the caller is the desktop app, which `bookclerk://` links
    /// open: the last page then has a link back to it.
    #[schema(example = true)]
    app: bool,
}

/// `POST /api/config/clerk/stores/password` body. Its `Debug` prints
/// neither the email nor the password.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClerkStorePasswordBody {
    /// The library that connects the account: one this install holds an
    /// active card for.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    library_id: String,
    /// The store to sign in to.
    #[schema(example = "libro")]
    store: String,
    /// The account's email or user name at the store.
    #[schema(example = "reader@example.com")]
    email: String,
    /// The account's password at the store; sent to the library over its
    /// verified connection, never stored or logged here.
    #[schema(value_type = String, example = "correct horse battery staple")]
    password: Zeroizing<String>,
}

impl std::fmt::Debug for ClerkStorePasswordBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClerkStorePasswordBody")
            .field("library_id", &self.library_id)
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

/// `POST /api/config/clerk/stores/sign-in` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ClerkStoreSignInPage {
    /// The page to open in the system browser. It works once, within two
    /// minutes.
    #[schema(
        example = "https://books.example.com/api/portal/sign-in/3f9a1c7e5b2d4a6f8e0c1b3d5f7a9c2e"
    )]
    url: String,
}

/// A library this install holds an active card for, ready to be asked.
struct CardedLibrary {
    /// The library's id.
    library_id: String,
    /// The library's address and pin.
    endpoint: OwnerEndpoint,
    /// The library's origin, as the card's link stores it.
    origin: String,
    /// The `Authorization` value.
    authorization: Zeroizing<String>,
}

/// Loads the card for `library_id`.
///
/// # Errors
///
/// The refusal to answer: 404 `not_found` without an active card, 502
/// `unreachable` when the stored origin cannot be dialled, 500 when the
/// library database fails.
async fn carded_library(state: &AppState, library_id: &str) -> Result<CardedLibrary, Response> {
    let store = state.library_snapshot().await;
    let link = match load_clerk_link(&store, library_id.trim()).await {
        Ok(Some(link)) if link.is_active() => link,
        Ok(_) => {
            return Err(join_error(
                StatusCode::NOT_FOUND,
                "not_found",
                "no such library card",
            ))
        }
        Err(err) => return Err(crate::config_authority::events_error(err)),
    };
    let card = load_clerk_card(&store, &link)
        .await
        .map_err(crate::config_authority::events_error)?;
    bookclerk_config::register_secret(card.expose());
    let endpoint = OwnerEndpoint::new(&link.origin, link.spki_pin.as_deref())
        .map_err(|_| refused(StatusCode::BAD_GATEWAY))?;
    Ok(CardedLibrary {
        library_id: link.library_id,
        endpoint,
        origin: link.origin.trim_end_matches('/').to_owned(),
        authorization: Zeroizing::new(format!("{CLERK_AUTH_SCHEME} {}", card.expose())),
    })
}

/// What this install answers when the library could not be asked, or
/// answered something it does not read: 502 for no answer, and
/// `library_error` otherwise.
fn refused(status: StatusCode) -> Response {
    if status == StatusCode::BAD_GATEWAY {
        join_error(
            StatusCode::BAD_GATEWAY,
            "unreachable",
            "the library could not be reached",
        )
    } else {
        join_error(
            StatusCode::BAD_GATEWAY,
            "library_error",
            "the library could not do that; it may need an update",
        )
    }
}

/// The answer to a status the library refused with. Only the status is
/// read: the library's words are not shown as this install's.
///
/// # Arguments
///
/// * `status` - The status the library answered.
fn refusal_for(status: u16) -> Response {
    match status {
        400 => join_error(
            StatusCode::BAD_REQUEST,
            "store_refused",
            "the store did not accept this sign-in; check the details and try again",
        ),
        401 => join_error(
            StatusCode::BAD_GATEWAY,
            "card_refused",
            "the library no longer accepts this library card; sign in to it again",
        ),
        403 => join_error(
            StatusCode::FORBIDDEN,
            "not_allowed",
            "the library doesn't let you connect store accounts from here",
        ),
        409 => join_error(
            StatusCode::CONFLICT,
            "disconnected",
            "the account was disconnected while the sign-in finished; sign in again",
        ),
        503 => join_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "library_busy",
            "the library is busy; try again in a moment",
        ),
        _ => refused(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// `POST`s `body` to `path` on the library and answers what it said.
///
/// # Errors
///
/// 502 `unreachable` when the library could not be asked.
async fn ask<T: Serialize>(
    library: &CardedLibrary,
    path: &'static str,
    body: &T,
) -> Result<(u16, Vec<u8>), Response> {
    let body = serde_json::to_vec(body)
        .map(Zeroizing::new)
        .map_err(|_| refused(StatusCode::INTERNAL_SERVER_ERROR))?;
    let asked = library
        .endpoint
        .post_json_authorized(path, &library.authorization, &body)
        .await;
    asked.map_err(|err| {
        tracing::warn!(library_id = %library.library_id, path, error = %err, "could not ask the library about its stores");
        refused(StatusCode::BAD_GATEWAY)
    })
}

/// `GET /api/config/clerk/stores`: the stores a library this install holds
/// a card for can connect accounts of, and the accounts the card's person
/// has there. The library is asked each time; nothing is kept here.
#[utoipa::path(
    get,
    path = "/api/config/clerk/stores",
    params(ClerkStoresQuery),
    responses(
        (status = 200, description = "The library's stores and the person's accounts there.", body = ClerkStores),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner (`forbidden`), or the library refused the card's person (`not_allowed`).", body = crate::http_error::ErrorAnswer, example = json!({"error": "forbidden"})),
        (status = 404, description = "This install holds no active card for that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "no such library card"})),
        (status = 502, description = "The library could not be reached (`unreachable`), no longer accepts the card (`card_refused`), or answered something this install does not read, such as an older version that has no such route (`library_error`).", body = crate::http_error::ErrorDetail, example = json!({"error": "unreachable", "detail": "the library could not be reached"})),
        (status = 503, description = "The library could not check the card just now (`library_busy`).", body = crate::http_error::ErrorDetail, example = json!({"error": "library_busy", "detail": "the library is busy; try again in a moment"})),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_clerk_stores(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Query(query): Query<ClerkStoresQuery>,
) -> Response {
    if let Err(refused) = require_branch_admin(&state, caller).await {
        return refused;
    }
    let library = match carded_library(&state, &query.library_id).await {
        Ok(library) => library,
        Err(refused) => return refused,
    };
    let asked = library
        .endpoint
        .get_authorized(
            CLERK_STORES_PATH,
            &library.authorization,
            MAX_CLERK_STORES_BYTES,
        )
        .await;
    match asked {
        Ok((200, body)) => match parse_clerk_stores(&body) {
            Some(stores) => Json(stores).into_response(),
            None => {
                tracing::warn!(library_id = %library.library_id, "the library's store list was not readable");
                refused(StatusCode::INTERNAL_SERVER_ERROR)
            }
        },
        // A lookup the library's database refused, not a store's refusal.
        Ok((400, _)) => refused(StatusCode::INTERNAL_SERVER_ERROR),
        Ok((status, _)) => refusal_for(status),
        Err(err) => {
            tracing::warn!(library_id = %library.library_id, error = %err, "could not read the library's stores");
            refused(StatusCode::BAD_GATEWAY)
        }
    }
}

/// `POST /api/config/clerk/stores/sign-in`: starts a browser sign-in to a
/// store on a library this install holds a card for, and answers the page
/// to open in the system browser.
///
/// The library links the account to the card's person when the sign-in ends;
/// `GET /api/config/clerk/stores` shows the store as signing in until then.
#[utoipa::path(
    post,
    path = "/api/config/clerk/stores/sign-in",
    request_body = ClerkStoreSignInBody,
    responses(
        (status = 200, description = "The page to open, once.", body = ClerkStoreSignInPage),
        (status = 400, description = "The store id is malformed (`invalid_request`), or the library could not start a browser sign-in to that store (`store_refused`).", body = crate::http_error::ErrorDetail, example = json!({"error": "invalid_request", "detail": "invalid store"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner (`forbidden`), or the library's administrator does not let the person connect store accounts (`not_allowed`).", body = crate::http_error::ErrorAnswer, example = json!({"error": "not_allowed", "detail": "the library doesn't let you connect store accounts from here"})),
        (status = 404, description = "This install holds no active card for that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "no such library card"})),
        (status = 502, description = "The library could not be reached (`unreachable`), no longer accepts the card (`card_refused`), or answered something this install does not read (`library_error`).", body = crate::http_error::ErrorDetail, example = json!({"error": "unreachable", "detail": "the library could not be reached"})),
        (status = 503, description = "The library could not check the card just now (`library_busy`).", body = crate::http_error::ErrorDetail, example = json!({"error": "library_busy", "detail": "the library is busy; try again in a moment"})),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_clerk_store_sign_in(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Json(body): Json<ClerkStoreSignInBody>,
) -> Response {
    if let Err(refused) = require_branch_admin(&state, caller).await {
        return refused;
    }
    if !is_store_id(&body.store) {
        return join_error(StatusCode::BAD_REQUEST, "invalid_request", "invalid store");
    }
    let library = match carded_library(&state, &body.library_id).await {
        Ok(library) => library,
        Err(refused) => return refused,
    };
    let request = ClerkStoreSignIn {
        store: body.store,
        app: body.app,
    };
    let (status, answer) = match ask(&library, CLERK_STORE_SIGN_IN_PATH, &request).await {
        Ok(answered) => answered,
        Err(refused) => return refused,
    };
    if status != 200 {
        return refusal_for(status);
    }
    let Some(page) = parse_clerk_sign_in_page(&answer) else {
        tracing::warn!(library_id = %library.library_id, "the library's sign-in page was not readable");
        return refused(StatusCode::INTERNAL_SERVER_ERROR);
    };
    tracing::info!(library_id = %library.library_id, store = %request.store, "started a store sign-in on the library");
    let url = format!("{}{}", library.origin, page.path);
    let mut response = Json(ClerkStoreSignInPage { url }).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

/// `POST /api/config/clerk/stores/password`: connects an account of a store
/// that takes an email and a password, on a library this install holds a
/// card for.
#[utoipa::path(
    post,
    path = "/api/config/clerk/stores/password",
    request_body = ClerkStorePasswordBody,
    responses(
        (status = 204, description = "The library connected the account."),
        (status = 400, description = "The store id is malformed or a field is empty or over 1024 bytes (`invalid_request`), or the store did not accept the sign-in (`store_refused`).", body = crate::http_error::ErrorDetail, example = json!({"error": "store_refused", "detail": "the store did not accept this sign-in; check the details and try again"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner (`forbidden`), or the library's administrator does not let the person connect store accounts (`not_allowed`).", body = crate::http_error::ErrorAnswer, example = json!({"error": "not_allowed", "detail": "the library doesn't let you connect store accounts from here"})),
        (status = 404, description = "This install holds no active card for that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "no such library card"})),
        (status = 409, description = "The account was disconnected while the sign-in finished (`disconnected`).", body = crate::http_error::ErrorDetail, example = json!({"error": "disconnected", "detail": "the account was disconnected while the sign-in finished; sign in again"})),
        (status = 502, description = "The library could not be reached or took longer than 30 seconds (`unreachable`), no longer accepts the card (`card_refused`), or answered with another error (`library_error`).", body = crate::http_error::ErrorDetail, example = json!({"error": "unreachable", "detail": "the library could not be reached"})),
        (status = 503, description = "The library could not check the card just now (`library_busy`).", body = crate::http_error::ErrorDetail, example = json!({"error": "library_busy", "detail": "the library is busy; try again in a moment"})),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_clerk_store_password(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Json(body): Json<ClerkStorePasswordBody>,
) -> Response {
    if let Err(refused) = require_branch_admin(&state, caller).await {
        return refused;
    }
    let email = body.email.trim();
    let fits = |text: &str| !text.is_empty() && text.len() <= MAX_CREDENTIAL_BYTES;
    if !is_store_id(&body.store) || !fits(email) || !fits(&body.password) {
        return join_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "a store, an email and a password are needed",
        );
    }
    let library = match carded_library(&state, &body.library_id).await {
        Ok(library) => library,
        Err(refused) => return refused,
    };
    let request = ClerkStorePassword {
        store: body.store.clone(),
        email: email.to_owned(),
        password: body.password.clone(),
    };
    match ask(&library, CLERK_STORE_PASSWORD_PATH, &request).await {
        Ok((204, _)) => {
            tracing::info!(library_id = %library.library_id, store = %request.store, "connected a store account on the library");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok((status, _)) => refusal_for(status),
        Err(refused) => refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_of_the_library_gets_its_own_answer() {
        for (status, want) in [
            (400, StatusCode::BAD_REQUEST),
            (401, StatusCode::BAD_GATEWAY),
            (403, StatusCode::FORBIDDEN),
            (404, StatusCode::BAD_GATEWAY),
            (409, StatusCode::CONFLICT),
            (500, StatusCode::BAD_GATEWAY),
            (503, StatusCode::SERVICE_UNAVAILABLE),
        ] {
            assert_eq!(refusal_for(status).status(), want, "{status}");
        }
    }

    #[test]
    fn a_password_never_prints() {
        let body = ClerkStorePasswordBody {
            library_id: "lib".into(),
            store: "libro".into(),
            email: "reader@example.com".into(),
            password: Zeroizing::new("hunter2".into()),
        };
        let printed = format!("{body:?}");
        assert!(!printed.contains("hunter2") && !printed.contains("reader"));
    }
}
