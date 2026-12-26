//! CSRF Origin checks for cookie-authenticated mutating requests.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_config::{CookieWrite, LibraryAddress};

use crate::api::AppState;
use crate::http_error::ErrorJson;

/// Require `Origin` (or `Referer`) matching `integrations.public_origin` host,
/// or same-origin `Host` when that is unset or a loopback address (a sign-in
/// link names the address the daemon holds, which may not be the configured
/// spelling), for cookie-authenticated state-changing requests,
/// whatever their path: the routes outside `/api/` (`/scan`, `/acquire`, the
/// OpenID consent form) take the same cookies, and `SameSite` lets another
/// origin of the same site send them. Exempts login / redeem / bootstrap paths
/// and the Apple `form_post` OIDC callback (cross-site POST; bound by the
/// `bookclerk_oidc_tx` cookie + `state`, not Origin). Requests the desktop
/// window routes in-process carry [`crate::embedded::WindowRequest`] and are
/// exempt: the window refuses other origins itself before routing, and
/// rewrites `Origin` to its loopback address.
///
/// # Returns
///
/// The route's response, or a `403` `forbidden` in the standard JSON error
/// body when a cookie-authenticated state-changing request comes from
/// another origin. The refusal is JSON whatever `Accept` asks for.
pub async fn require_csrf_for_cookies(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    // Reads are the bulk of the traffic and never checked, so they do not
    // wait for the settings.
    if matches!(*req.method(), Method::GET | Method::HEAD) {
        return next.run(req).await;
    }
    if req
        .extensions()
        .get::<crate::embedded::WindowRequest>()
        .is_some()
    {
        return next.run(req).await;
    }
    let public_origin = state
        .config
        .read()
        .await
        .integrations
        .effective_public_origin()
        .map(str::to_owned);
    let headers = req.headers();
    let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let bytes = |name| headers.get(name).map(HeaderValue::as_bytes);
    let write = CookieWrite {
        method: req.method().as_str(),
        path: req.uri().path(),
        cookies: text(header::COOKIE),
        origin: bytes(header::ORIGIN),
        referer: bytes(header::REFERER),
        host: text(header::HOST),
        library: library_address(public_origin.as_deref()),
    };
    if write.allowed() {
        next.run(req).await
    } else {
        (
            StatusCode::FORBIDDEN,
            Json(ErrorJson::for_status(StatusCode::FORBIDDEN)),
        )
            .into_response()
    }
}

/// What the check compares a request's origin with, for the configured
/// `public_origin`.
fn library_address(public_origin: Option<&str>) -> LibraryAddress<'_> {
    match public_origin {
        None => LibraryAddress::Unknown,
        Some(origin) if crate::origin::serves_loopback_only(public_origin) => {
            LibraryAddress::Loopback(origin)
        }
        Some(origin) => LibraryAddress::Public(origin),
    }
}

/// Whether the check leaves `path` alone for `method`
/// ([`bookclerk_config::cookie_write_exempt`]); the API document lists the
/// refusal only on the other routes.
#[doc(hidden)]
pub fn is_csrf_exempt(method: &Method, path: &str) -> bool {
    bookclerk_config::cookie_write_exempt(method.as_str(), path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loopback_public_origin_allows_the_address_a_sign_in_link_names() {
        let ok = |origin: Option<&'static str>, host: &'static str, public: &str| {
            CookieWrite {
                method: "POST",
                path: "/api/me",
                cookies: Some("bookclerk_portal_session=abc"),
                origin: origin.map(str::as_bytes),
                referer: None,
                host: Some(host),
                library: library_address(Some(public)),
            }
            .allowed()
        };
        let (literal, localhost) = ("http://127.0.0.1:8787", "http://localhost:8787");
        assert!(ok(Some(literal), "127.0.0.1:8787", localhost));
        assert!(ok(Some(localhost), "localhost:8787", localhost));
        assert!(!ok(
            Some("https://evil.example"),
            "127.0.0.1:8787",
            localhost
        ));
        assert!(!ok(
            Some("http://127.0.0.1:9000"),
            "127.0.0.1:8787",
            localhost
        ));
        assert!(!ok(
            Some(literal),
            "127.0.0.1:8787",
            "https://books.example"
        ));
        assert!(!ok(
            Some(literal),
            "127.0.0.1:8787",
            "https://localhost:8787"
        ));
        assert!(!ok(None, "127.0.0.1:8787", localhost));
    }

    #[test]
    fn store_sign_in_pages_are_exempt() {
        let page = format!(
            "{}/{}",
            bookclerk_integrations::SIGN_IN_MOUNT,
            "0".repeat(32)
        );
        assert!(is_csrf_exempt(&Method::POST, &page));
        assert!(!is_csrf_exempt(&Method::POST, "/api/portal/sign-ins"));
    }
}
