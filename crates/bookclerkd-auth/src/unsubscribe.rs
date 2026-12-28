//! One-click unsubscribe (RFC 8058): the routes a patron notification's
//! unsubscribe link points at.
//!
//! The link carries a token ([`bookclerk_library::unsubscribe`]) naming one
//! patron, one of their personal addresses and one notification type, and
//! the token is the only proof: these routes need no session, cookie or
//! CSRF check, and they sit outside `/api/` so a mail provider can `POST`
//! to the exact URL in the `List-Unsubscribe` header.
//!
//! - `GET /unsubscribe/{token}` never writes. It shows a page that asks
//!   for the click, so a link scanner or preview opening the URL turns
//!   nothing off.
//! - `POST /unsubscribe/{token}` with the body `List-Unsubscribe=One-Click`
//!   turns the type off at that address. It is safe to repeat.
//!
//! A token that does not open, or names an address that is gone, gets the
//! same neutral page, and counts against the client's sign-in throttle (in
//! a bucket of its own) so tokens cannot be guessed at speed.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use bookclerk_library::unsubscribe::{is_one_click_body, open, OpenedToken, UnsubscribeKey};
use tracing::warn;

use crate::api::AppState;
use crate::auth::{too_many_requests, ClientIp};
use crate::http_error::{branded_document, html_escape, BrandedPage};

/// The Content-Security-Policy of the unsubscribe pages: inline styles and
/// a form posting back to this origin, nothing else.
#[doc(hidden)]
pub const PAGE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
     base-uri 'none'; frame-ancestors 'none'";

/// What a page says about the notification type when the catalog has no
/// title for it.
#[doc(hidden)]
pub const UNNAMED_TYPE: &str = "this kind of notification";

/// The neutral page's message, for a token that does not open or an
/// address that is gone.
#[doc(hidden)]
pub const NEUTRAL_MESSAGE: &str =
    "This unsubscribe link can't be used any more. You can choose which \
     notifications you get, and where, in your library's settings.";

/// Shows the page that asks the recipient to confirm turning this
/// notification type off at this address. It never changes anything, so a
/// link scanner opening it turns nothing off.
///
/// Access: anyone holding the link.
#[utoipa::path(
    get,
    path = "/unsubscribe/{token}",
    params(("token" = String, Path, description = "The token from the notification's unsubscribe link.")),
    responses(
        (status = 200, description = "A confirmation page with an Unsubscribe button, or a neutral page when the link can't be used.", body = String, content_type = "text/html"),
        (status = 429, description = "Too many links that could not be used came from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
    ),
)]
pub(crate) async fn get_unsubscribe(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    Path(token): Path<String>,
) -> Response {
    let throttle_key = throttle_key(&client_key);
    let auth = state.auth_snapshot().await;
    if let Some(retry_after) = auth.login_throttle_check(&throttle_key).await {
        return too_many_requests(retry_after);
    }
    let Some(opened) = open_token(&token) else {
        if let Some(retry_after) = auth.record_login_failure(&throttle_key).await {
            return too_many_requests(retry_after);
        }
        return neutral_page();
    };
    let library = state.library_snapshot().await;
    let kind = type_name(&state, &library, &opened).await;
    page(&BrandedPage {
        title: "Unsubscribe",
        eyebrow: "Notifications",
        heading: "Stop these notifications here?",
        message: &format!(
            "You'll stop getting {} at the address this message was sent to. Your other \
                 notifications, and this one at your other addresses, stay as they are.",
            html_escape(&kind)
        ),
        actions: r#"<form method="post"><input type="hidden" name="List-Unsubscribe" value="One-Click"/><button type="submit">Unsubscribe</button></form>"#,
    })
}

/// The RFC 8058 one-click body (`List-Unsubscribe=One-Click`), sent as an
/// `application/x-www-form-urlencoded` form or a `multipart/form-data` part.
#[derive(Debug, utoipa::ToSchema)]
// Schema-only: the handler reads the raw body with
// `bookclerk_library::unsubscribe::is_one_click_body`, so this is never
// constructed.
#[allow(dead_code)]
pub(crate) struct OneClickForm {
    /// Always `One-Click`; any other value is refused.
    #[schema(
        rename = "List-Unsubscribe",
        example = "One-Click",
        pattern = "^One-Click$"
    )]
    list_unsubscribe: String,
}

/// Turns this notification type off at this address: the RFC 8058
/// one-click request a mail provider sends from its Unsubscribe button,
/// and the confirmation page's button.
///
/// With no saved choice for the type, the library's defaults minus this
/// address are saved as the patron's choice; otherwise the address leaves
/// the saved choice. Notifications of that type still waiting to go to
/// the address are dropped. Repeating it changes nothing more. The patron
/// can turn it back on in their settings.
///
/// Access: anyone holding the link.
#[utoipa::path(
    post,
    path = "/unsubscribe/{token}",
    params(("token" = String, Path, description = "The token from the notification's unsubscribe link.")),
    request_body(
        description = "The RFC 8058 one-click request: the field `List-Unsubscribe` with the value `One-Click`, as a form or a multipart form.",
        content(
            (OneClickForm = "application/x-www-form-urlencoded"),
            (OneClickForm = "multipart/form-data"),
        ),
    ),
    responses(
        (status = 200, description = "The type is off at that address, or a neutral page when the link can't be used.", body = String, content_type = "text/html"),
        (status = 400, description = "The body is not the one-click request.", body = String, content_type = "text/html"),
        (status = 429, description = "Too many links that could not be used came from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be changed.", body = String, content_type = "text/html"),
    ),
)]
pub(crate) async fn post_unsubscribe(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    if !is_one_click_body(content_type, &body) {
        let mut res = page(&BrandedPage {
            title: "Unsubscribe",
            eyebrow: "Notifications",
            heading: "Nothing was changed",
            message: "This request did not ask to unsubscribe. Open the link from your \
                          message and use its Unsubscribe button.",
            actions: "",
        });
        *res.status_mut() = StatusCode::BAD_REQUEST;
        return res;
    }
    let throttle_key = throttle_key(&client_key);
    let auth = state.auth_snapshot().await;
    if let Some(retry_after) = auth.login_throttle_check(&throttle_key).await {
        return too_many_requests(retry_after);
    }
    let Some(opened) = open_token(&token) else {
        if let Some(retry_after) = auth.record_login_failure(&throttle_key).await {
            return too_many_requests(retry_after);
        }
        return neutral_page();
    };
    let library = state.library_snapshot().await;
    match library.unsubscribe_patron_address(&opened.scope).await {
        Ok(true) => {}
        Ok(false) => return neutral_page(),
        Err(err) => {
            warn!(error = %err, "one-click unsubscribe could not be saved");
            let mut res = page(&BrandedPage {
                title: "Unsubscribe",
                eyebrow: "Notifications",
                heading: "Something went wrong",
                message: "Your choice could not be saved. Please try again in a moment.",
                actions: "",
            });
            *res.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            return res;
        }
    }
    let kind = type_name(&state, &library, &opened).await;
    page(&BrandedPage {
        title: "Unsubscribed",
        eyebrow: "Notifications",
        heading: "You're unsubscribed",
        message: &format!(
            "You won't get {} at this address any more. You can turn it back on in your \
                 library's settings.",
            html_escape(&kind)
        ),
        actions: "",
    })
}

/// The client's bucket in the sign-in throttle for unsubscribe links, apart
/// from its sign-in bucket.
#[doc(hidden)]
pub fn throttle_key(client_key: &str) -> String {
    format!("unsubscribe:{client_key}")
}

/// The token opened under the library's key; `None` when it does not open
/// or the master key is not loaded.
#[doc(hidden)]
pub fn open_token(token: &str) -> Option<OpenedToken> {
    let dek = bookclerk_library::require_master_key(None).ok()?;
    open(&UnsubscribeKey::from_master(&dek), token)
}

/// How the pages name the token's notification type: its catalog title in
/// quotes, or a generic phrase.
#[doc(hidden)]
pub async fn type_name(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    opened: &OpenedToken,
) -> String {
    crate::notifications_api::type_title(state, library, &opened.scope.notification_type)
        .await
        .map_or_else(
            || UNNAMED_TYPE.to_string(),
            |t| format!("“{t}” notifications"),
        )
}

/// The page for a link that can't be used.
#[doc(hidden)]
pub fn neutral_page() -> Response {
    page(&BrandedPage {
        title: "Unsubscribe",
        eyebrow: "Notifications",
        heading: "This link can't be used",
        message: NEUTRAL_MESSAGE,
        actions: "",
    })
}

/// A branded page with a link to the library's settings, served with the
/// page CSP and never indexed ([`bookclerkd_core::cache_policy`] keeps it out of
/// caches, like the other mailed-link pages).
#[doc(hidden)]
pub fn page(content: &BrandedPage<'_>) -> Response {
    let settings =
        r#"<a class="secondary" href="/settings/notifications">Notification settings</a>"#;
    let actions = if content.actions.is_empty() {
        settings.to_string()
    } else {
        format!("{}\n    {settings}", content.actions)
    };
    let html = branded_document(&BrandedPage {
        actions: &actions,
        ..*content
    });
    let mut res = (StatusCode::OK, Html(html)).into_response();
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PAGE_CSP),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    res
}
