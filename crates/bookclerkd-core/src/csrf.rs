//! CSRF Origin checks for cookie-authenticated mutating requests.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::api::AppState;
use crate::auth::{PORTAL_SESSION_COOKIE, SESSION_COOKIE};
use crate::http_error::ErrorJson;

/// Require `Origin` (or `Referer`) matching `integrations.public_origin` host,
/// or same-origin `Host`, for cookie-authenticated state-changing requests,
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
    if !is_mutating(req.method()) {
        return next.run(req).await;
    }
    let path = req.uri().path();
    // A browser sign-in's pages are admitted by the token in their path and
    // never act on the library session (the host strips cookies before the
    // store sees them), so their forms carry no CSRF proof.
    if is_csrf_exempt(req.method(), path) || path.starts_with(bookclerk_integrations::SIGN_IN_MOUNT)
    {
        return next.run(req).await;
    }
    if req
        .extensions()
        .get::<crate::embedded::WindowRequest>()
        .is_some()
    {
        return next.run(req).await;
    }
    if !has_session_cookie(req.headers()) {
        // Bearer / anonymous — CSRF does not apply.
        return next.run(req).await;
    }
    let cfg = state.config.read().await;
    let public_origin = cfg
        .integrations
        .effective_public_origin()
        .map(str::to_owned);
    drop(cfg);
    if origin_ok(req.headers(), public_origin.as_deref()) {
        next.run(req).await
    } else {
        (
            StatusCode::FORBIDDEN,
            Json(ErrorJson::for_status(StatusCode::FORBIDDEN)),
        )
            .into_response()
    }
}

/// True for POST, PUT, PATCH, and DELETE (state-changing methods).
fn is_mutating(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

/// Paths whose routes never act on a session cookie: the token in an
/// unsubscribe or webhook address is its whole credential (and the
/// unsubscribe page withholds its address, so its own form names no origin),
/// and a player app sends its card's token.
const COOKIELESS_PREFIXES: &[&str] = &["/unsubscribe/", "/hooks/", "/player/"];

/// True for login, redeem, bootstrap, and IdP callback paths that cannot send
/// Origin, and for routes that never act on a session cookie (the
/// `COOKIELESS_PREFIXES`, and the OpenID token endpoints, which authenticate
/// the client).
#[doc(hidden)]
pub fn is_csrf_exempt(method: &Method, path: &str) -> bool {
    // The sign-in shares its path with the route that sets a password, which
    // acts on the session and is checked.
    if path == "/api/auth/password" {
        return *method == Method::POST;
    }
    COOKIELESS_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || matches!(
            path,
            "/api/auth/login"
                | "/api/auth/bootstrap"
                | "/api/auth/tray-handoff"
                | "/api/auth/tray-handoff/prepare"
                | "/api/portal/redeem"
                | "/api/portal/login/integration"
                | "/api/auth/oidc/callback"
                | "/api/auth/passkeys/login/begin"
                | "/api/auth/passkeys/login/finish"
                | "/api/auth/totp/login"
                | "/oidc/token"
                | "/oidc/revoke"
        )
}

/// True when the request carries an operator or portal session cookie (CSRF applies).
fn has_session_cookie(headers: &axum::http::HeaderMap) -> bool {
    let Some(cookie) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    cookie.split(';').any(|part| {
        let part = part.trim();
        part.starts_with(&format!("{SESSION_COOKIE}="))
            || part.starts_with(&format!("{PORTAL_SESSION_COOKIE}="))
    })
}

/// Accepts Origin/Referer matching `public_origin`, or same-host when origin is unset.
fn origin_ok(headers: &axum::http::HeaderMap, public_origin: Option<&str>) -> bool {
    let host_header = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        return origin_matches(origin, public_origin, host_header.as_deref());
    }
    if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) {
        return origin_matches(referer, public_origin, host_header.as_deref());
    }
    // No Origin/Referer: allow same-process tools that send Host only when
    // public_origin is unset (loopback / direct). When public_origin is set,
    // require an explicit Origin.
    public_origin.is_none()
}

/// Compares the Origin/Referer host to `public_origin`, or to `Host` when unset.
fn origin_matches(origin_or_url: &str, public_origin: Option<&str>, host: Option<&str>) -> bool {
    let origin_host = host_from_url(origin_or_url);
    if let Some(pub_origin) = public_origin {
        if let Some(expected) = host_from_url(pub_origin) {
            return origin_host.as_deref() == Some(expected.as_str());
        }
    }
    // public_origin unset → same-origin Host check.
    match (origin_host.as_deref(), host) {
        (Some(o), Some(h)) => hosts_equal(o, h),
        _ => false,
    }
}

/// Host\[:port\] from an http(s) URL or bare host; `None` for other schemes.
fn host_from_url(url: &str) -> Option<String> {
    let url = url.trim();
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        let hostport = rest.split('/').next()?.split('?').next()?;
        return Some(hostport.to_ascii_lowercase());
    }
    // Bare host:port
    if url.contains("://") {
        return None;
    }
    Some(url.split('/').next()?.to_ascii_lowercase())
}

/// Case-insensitive host\[:port\] equality.
fn hosts_equal(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;
    use axum::http::HeaderValue;

    #[test]
    fn public_origin_requires_matching_origin() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        headers.insert(header::HOST, HeaderValue::from_static("bookclerk.example"));
        assert!(!origin_ok(&headers, Some("https://bookclerk.example"),));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://bookclerk.example"),
        );
        assert!(origin_ok(&headers, Some("https://bookclerk.example")));
    }

    #[test]
    fn unset_public_origin_allows_same_host() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:8787"),
        );
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8787"));
        assert!(origin_ok(&headers, None));
    }

    #[test]
    fn oidc_callback_is_csrf_exempt() {
        let post = |path: &str| is_csrf_exempt(&Method::POST, path);
        assert!(post("/api/auth/oidc/callback"));
        assert!(post("/api/auth/tray-handoff"));
        assert!(post("/api/auth/tray-handoff/prepare"));
        assert!(!post("/api/auth/logout"));
        // Signing in, but not setting a password.
        assert!(post("/api/auth/password"));
        assert!(!is_csrf_exempt(&Method::PUT, "/api/auth/password"));
    }

    #[test]
    fn only_routes_without_cookies_are_exempt_outside_the_api() {
        for path in [
            "/unsubscribe/token",
            "/hooks/token/name",
            "/player/login",
            "/oidc/token",
            "/oidc/revoke",
        ] {
            assert!(is_csrf_exempt(&Method::POST, path), "{path}");
        }
        for path in [
            "/scan",
            "/acquire",
            "/jobs/1/cancel",
            "/integrations/audiobookshelf/scan",
            "/oidc/authorize",
        ] {
            assert!(!is_csrf_exempt(&Method::POST, path), "{path}");
        }
    }
}
