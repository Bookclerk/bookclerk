//! Cross-origin and browser-hardening headers for every response the daemon
//! sends.
//!
//! The daemon's web app, API, covers and downloads belong to one origin and
//! carry per-user data behind a session cookie or bearer token, so every
//! response is closed to other origins, and says so with explicit headers
//! rather than leaving each browser to assume a policy from a missing one:
//!
//! | Header | Value | Effect |
//! | --- | --- | --- |
//! | `Cross-Origin-Resource-Policy` | `same-origin` | No other site can load a response as an image, script, style or media (the open image in email, one pixel, excepted). |
//! | `Cross-Origin-Opener-Policy` | `same-origin` | A page that opens the app, or that it opens, gets no window handle. |
//! | `Cross-Origin-Embedder-Policy` | `require-corp` | The app's pages load only resources that opt in; they load only their own. |
//! | `X-Frame-Options` | `DENY` | No framing, beside the CSP's `frame-ancestors 'none'`. |
//! | `X-Content-Type-Options` | `nosniff` | Browsers keep to the declared `Content-Type`. |
//! | `Referrer-Policy` | `strict-origin-when-cross-origin`, unless the handler chose a stricter one | Other sites see at most the origin, never a path. |
//! | `Origin-Agent-Cluster` | `?1` | The origin gets its own agent cluster. |
//! | `X-Permitted-Cross-Domain-Policies` | `none` | No legacy cross-domain policy files. |
//! | `X-XSS-Protection` | `0` | Turns off old browsers' XSS filter, which could leak page content; the CSP is what stops injected script. |
//!
//! No response carries an `Access-Control-*` grant: [`apply`] removes any a
//! handler set, so scripts on other origins can never read an answer.
//! Clients that are not browsers (the CLI, other nodes, integrations) do not
//! apply these headers and are unaffected.

use axum::extract::Request;
use axum::http::header::{self, HeaderName};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

/// Headers [`apply`] sets on every response, replacing any value a handler
/// chose.
#[doc(hidden)]
pub const CLOSED_HEADERS: &[(&str, &str)] = &[
    ("cross-origin-resource-policy", "same-origin"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-embedder-policy", "require-corp"),
    ("x-frame-options", "DENY"),
    ("x-content-type-options", "nosniff"),
    ("origin-agent-cluster", "?1"),
    ("x-permitted-cross-domain-policies", "none"),
    ("x-xss-protection", "0"),
];

/// `Referrer-Policy` for responses whose handler chose none. A handler may
/// set a stricter one, such as the tray hand-off's `no-referrer`, which
/// [`apply`] keeps.
pub(crate) const DEFAULT_REFERRER_POLICY: &str = "strict-origin-when-cross-origin";

/// CORS grants no response may carry.
const CORS_GRANTS: &[HeaderName] = &[
    header::ACCESS_CONTROL_ALLOW_ORIGIN,
    header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
    header::ACCESS_CONTROL_ALLOW_METHODS,
    header::ACCESS_CONTROL_ALLOW_HEADERS,
    header::ACCESS_CONTROL_EXPOSE_HEADERS,
    header::ACCESS_CONTROL_MAX_AGE,
];

/// Gives every response [`CLOSED_HEADERS`], a [`DEFAULT_REFERRER_POLICY`]
/// unless its handler set one, and strips any CORS grant. A WebSocket
/// upgrade (`101`) passes through untouched.
///
/// A browser sign-in page (under [`bookclerk_integrations::SIGN_IN_MOUNT`])
/// drops `Cross-Origin-Embedder-Policy`: the store's page loads its scripts
/// and images from the store's own sites, which send no
/// `Cross-Origin-Resource-Policy`, so `require-corp` would block them. The
/// page keeps the `sandbox` policy its handler set, which gives it an opaque
/// origin with no access to the library.
///
/// The open image (under
/// [`bookclerk_library::engagement::OPEN_IMAGE_PATH`]) may be loaded by any
/// site, since a webmail page shows it. It is the same pixel for everyone.
///
/// # Arguments
///
/// * `req` - The incoming request.
/// * `next` - The rest of the stack.
///
/// # Returns
///
/// The inner response with the closed headers set.
#[doc(hidden)]
pub async fn apply(req: Request, next: Next) -> Response {
    let sign_in_page = req
        .uri()
        .path()
        .starts_with(bookclerk_integrations::SIGN_IN_MOUNT);
    let open_image = req
        .uri()
        .path()
        .starts_with(bookclerk_library::engagement::OPEN_IMAGE_PATH);
    let mut res = next.run(req).await;
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        return res;
    }
    let headers = res.headers_mut();
    for (name, value) in CLOSED_HEADERS {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    if !headers.contains_key(header::REFERRER_POLICY) {
        headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static(DEFAULT_REFERRER_POLICY),
        );
    }
    for name in CORS_GRANTS {
        headers.remove(name);
    }
    if sign_in_page {
        headers.remove(EMBEDDER_POLICY);
    }
    if open_image {
        headers.insert(
            HeaderName::from_static(RESOURCE_POLICY),
            HeaderValue::from_static("cross-origin"),
        );
    }
    res
}

/// The `Cross-Origin-Resource-Policy` header, which [`apply`] opens for the
/// open image alone.
const RESOURCE_POLICY: &str = "cross-origin-resource-policy";

/// The `Cross-Origin-Embedder-Policy` header, which [`apply`] leaves off
/// browser sign-in pages.
const EMBEDDER_POLICY: &str = "cross-origin-embedder-policy";

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    /// A router whose one route answers with a CORS grant and a permissive
    /// CORP, wrapped in [`apply`].
    fn app() -> Router {
        Router::new()
            .route(
                "/",
                get(|| async {
                    (
                        [
                            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
                            (header::ACCESS_CONTROL_ALLOW_CREDENTIALS, "true"),
                            (
                                HeaderName::from_static("cross-origin-resource-policy"),
                                "cross-origin",
                            ),
                            (header::REFERRER_POLICY, "no-referrer"),
                        ],
                        "ok",
                    )
                }),
            )
            .layer(axum::middleware::from_fn(apply))
    }

    #[tokio::test]
    async fn closes_a_response_and_strips_cors_grants() {
        let res = app()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::ORIGIN, "https://elsewhere.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        for (name, value) in CLOSED_HEADERS {
            assert_eq!(res.headers().get(*name).unwrap(), value, "{name}");
            assert_eq!(res.headers().get_all(*name).iter().count(), 1, "{name}");
        }
        for name in CORS_GRANTS {
            assert!(res.headers().get(name).is_none(), "{name}");
        }
        assert_eq!(
            res.headers().get(header::REFERRER_POLICY).unwrap(),
            "no-referrer",
            "a handler's own policy stays"
        );
    }

    #[tokio::test]
    async fn sets_the_default_referrer_policy_when_none_was_chosen() {
        let app = Router::new()
            .route("/", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(apply));
        let res = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            res.headers().get(header::REFERRER_POLICY).unwrap(),
            DEFAULT_REFERRER_POLICY
        );
    }

    #[tokio::test]
    async fn sign_in_pages_drop_only_the_embedder_policy() {
        let page = format!("{}/abc", bookclerk_integrations::SIGN_IN_MOUNT);
        let app = Router::new()
            .route(
                &page,
                get(|| async {
                    (
                        [(header::CONTENT_SECURITY_POLICY, "sandbox allow-forms")],
                        "page",
                    )
                }),
            )
            .layer(axum::middleware::from_fn(apply));
        let res = app
            .oneshot(Request::builder().uri(&page).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert!(res.headers().get(EMBEDDER_POLICY).is_none());
        for (name, value) in CLOSED_HEADERS {
            if *name != EMBEDDER_POLICY {
                assert_eq!(res.headers().get(*name).unwrap(), value, "{name}");
            }
        }
        assert_eq!(
            res.headers().get(header::CONTENT_SECURITY_POLICY).unwrap(),
            "sandbox allow-forms",
            "the page keeps its sandbox"
        );
    }

    #[tokio::test]
    async fn only_the_open_image_may_be_shown_by_other_sites() {
        let app = Router::new()
            .fallback(|| async { "ok" })
            .layer(axum::middleware::from_fn(apply));
        for (path, policy) in [
            ("/m/token.gif", "cross-origin"),
            ("/m", "same-origin"),
            ("/media", "same-origin"),
            ("/api/covers/m/x.gif", "same-origin"),
        ] {
            let res = app
                .clone()
                .oneshot(Request::get(path).body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.headers()[RESOURCE_POLICY], policy, "{path}");
        }
    }

    #[test]
    fn every_header_name_is_valid_lowercase() {
        for (name, value) in CLOSED_HEADERS {
            assert_eq!(*name, name.to_ascii_lowercase());
            assert!(HeaderName::from_bytes(name.as_bytes()).is_ok(), "{name}");
            assert!(HeaderValue::from_str(value).is_ok(), "{value}");
        }
    }
}
