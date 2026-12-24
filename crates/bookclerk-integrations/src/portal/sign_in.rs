//! Browser sign-ins the library serves on its own origin.
//!
//! A storefront that signs in through the browser (Audible's proxied Amazon
//! sign-in, or a provider's OAuth redirect) gets a path under
//! [`SIGN_IN_MOUNT`] with a fresh token. Every request under it is handed to
//! the storefront's `loginRequest`, so the sign-in works wherever the
//! person's browser already reaches the library: a domain name, a local
//! address, a branch, or the hosted demo. The plugin binds no listener.
//!
//! The token admits the request; the library's own session never reaches
//! the plugin (cookies and credentials are removed), and the answer runs in
//! a sandbox with an opaque origin, so the page cannot act as the person on
//! the library ([`bookclerk_plugin_abi::sign_in`]).
//!
//! The last page is the library's own: when the storefront says the
//! browser's part is over, [`finish_page`] answers in its place, with the
//! way back to the app for a person who came from one.
//!
//! A sign-in a clerk starts is opened through a [hand-off](SignInRoutes::hand_off),
//! a one-use path under the same mount: a system starts its browser with the
//! address on a command line, so that address must be worth nothing once the
//! browser has used it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{OriginalUri, Path, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use bookclerk_plugin_abi::sign_in::{
    check_sign_in_response, check_sign_in_target, forwarded_request_headers,
    SIGN_IN_SECURITY_HEADERS,
};
use bookclerk_plugin_abi::{SignInResponse, MAX_SIGN_IN_REQUEST_BODY_BYTES};
use bookclerk_source::{ContentSource, SignInHttpRequest, SignInRoute};
use tracing::warn;

use super::routes::PortalState;

/// Where browser sign-ins are served on the library's origin; each one is
/// `{SIGN_IN_MOUNT}/{token}`.
pub const SIGN_IN_MOUNT: &str = bookclerk_node_proto::STORE_SIGN_IN_MOUNT;

/// The link that brings a Bookclerk app back to the front. It carries
/// nothing: the app only shows itself, and finds the account on its own.
const APP_LINK: &str = "bookclerk://open";

/// Content-Security-Policy of the library's own finish page: no script, no
/// request, no form and no frame around it.
const FINISH_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; \
     form-action 'none'; frame-ancestors 'none'";

/// How long a hand-off waits for the browser to open it.
const HAND_OFF_TTL: Duration = Duration::from_secs(120);

/// How long a sign-in path keeps answering after the login's own time limit,
/// so the last page (the "you can close this tab" page) still loads.
const SIGN_IN_GRACE: Duration = Duration::from_secs(60);

/// The request target as the browser sent it, before the daemon trims a
/// trailing slash. The daemon puts it on requests under [`SIGN_IN_MOUNT`];
/// without it the handler uses the routed URI.
#[derive(Debug, Clone)]
pub struct RawSignInTarget(pub String);

/// Where a sign-in was started, which decides what its last page offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartedFrom {
    /// A browser tab, which the person can close.
    Browser,
    /// A Bookclerk app that [`APP_LINK`] opens.
    App,
}

/// A one-use path that leads the browser to a sign-in.
struct HandOff {
    /// Where the sign-in starts: its own path, or the store's `https://`
    /// page.
    url: String,
    /// When the path stops answering.
    expires_at: Instant,
}

/// A live sign-in, as one request needs it.
pub(crate) struct LiveSignIn {
    /// The storefront that answers its requests.
    source: Arc<dyn ContentSource>,
    /// The storefront's session id, once `loginStart` answered.
    session_id: Option<String>,
    /// The full path served.
    path: String,
    /// Where it was started.
    from: StartedFrom,
}

/// One sign-in the library serves.
struct SignInEntry {
    /// The storefront that answers its requests.
    source: Arc<dyn ContentSource>,
    /// The portal identity signing in.
    identity_id: i64,
    /// Whether the same person started another sign-in to the same store
    /// since. This one still answers, but is no longer the one they wait
    /// for (its tab was usually closed).
    superseded: bool,
    /// The storefront's session id, once `loginStart` answered.
    session_id: Option<String>,
    /// The full path served, `{SIGN_IN_MOUNT}/{token}`.
    path: String,
    /// Where it was started.
    from: StartedFrom,
    /// When the path stops answering.
    expires_at: Instant,
}

/// The sign-ins the library serves now, by token. Cheap to clone.
#[derive(Clone, Default)]
pub struct SignInRoutes {
    /// Live sign-ins by token.
    inner: Arc<Mutex<HashMap<String, SignInEntry>>>,
    /// Unused hand-offs by token.
    hand_offs: Arc<Mutex<HashMap<String, HandOff>>>,
}

/// A fresh token of 128 random bits, 32 lowercase hexadecimal digits.
fn fresh_token() -> String {
    let bytes: [u8; 16] = std::array::from_fn(|_| rand::random::<u8>());
    hex::encode(bytes)
}

impl SignInRoutes {
    /// Opens a sign-in path for `source` that answers for `ttl` plus a short
    /// grace.
    ///
    /// # Arguments
    ///
    /// * `source` - The storefront signing in.
    /// * `identity_id` - The portal identity signing in.
    /// * `ttl` - The login's own time limit.
    /// * `origin` - The library's pinned public origin, if any.
    /// * `from` - Where the person started it.
    ///
    /// # Returns
    ///
    /// The token and the route to hand the storefront.
    pub(crate) fn open(
        &self,
        source: Arc<dyn ContentSource>,
        identity_id: i64,
        ttl: Duration,
        origin: Option<String>,
        from: StartedFrom,
    ) -> (String, SignInRoute) {
        let token = fresh_token();
        let path = format!("{SIGN_IN_MOUNT}/{token}");
        let entry = SignInEntry {
            source,
            identity_id,
            superseded: false,
            session_id: None,
            path: path.clone(),
            from,
            expires_at: Instant::now() + ttl + SIGN_IN_GRACE,
        };
        if let Ok(mut map) = self.inner.lock() {
            let now = Instant::now();
            map.retain(|_, live| live.expires_at > now);
            for live in map.values_mut() {
                live.superseded |= live.identity_id == identity_id
                    && live.source.plugin_key() == entry.source.plugin_key();
            }
            map.insert(token.clone(), entry);
        }
        (token, SignInRoute { path, origin })
    }

    /// Makes a path under [`SIGN_IN_MOUNT`] that leads one browser to `url`
    /// once, within [`HAND_OFF_TTL`].
    ///
    /// # Arguments
    ///
    /// * `url` - Where the sign-in starts, as the storefront answered and
    ///   the host checked it.
    ///
    /// # Returns
    ///
    /// The path, `{SIGN_IN_MOUNT}/{token}`.
    pub(crate) fn hand_off(&self, url: String) -> String {
        let token = fresh_token();
        let path = format!("{SIGN_IN_MOUNT}/{token}");
        if let Ok(mut map) = self.hand_offs.lock() {
            let now = Instant::now();
            map.retain(|_, waiting| waiting.expires_at > now);
            map.insert(
                token,
                HandOff {
                    url,
                    expires_at: now + HAND_OFF_TTL,
                },
            );
        }
        path
    }

    /// Spends the hand-off `token`: where it leads, or `None` when it is
    /// unknown, already used or too old.
    fn take_hand_off(&self, token: &str) -> Option<String> {
        let waiting = self.hand_offs.lock().ok()?.remove(token)?;
        (waiting.expires_at > Instant::now()).then_some(waiting.url)
    }

    /// Records the storefront's session id for `token`.
    pub(crate) fn bind(&self, token: &str, session_id: String) {
        if let Ok(mut map) = self.inner.lock() {
            if let Some(entry) = map.get_mut(token) {
                entry.session_id = Some(session_id);
            }
        }
    }

    /// Stops serving `token`; later requests get `404`.
    pub(crate) fn close(&self, token: &str) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(token);
        }
    }

    /// The ids of the storefronts whose newest sign-in by `identity_id` is
    /// still open, in order.
    pub(crate) fn signing_in(&self, identity_id: i64) -> Vec<String> {
        let Ok(mut map) = self.inner.lock() else {
            return Vec::new();
        };
        let now = Instant::now();
        map.retain(|_, live| live.expires_at > now);
        map.values()
            .filter(|entry| entry.identity_id == identity_id && !entry.superseded)
            .map(|entry| entry.source.id().to_string())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// The live sign-in for `token`, or `None` when there is none.
    pub(crate) fn lookup(&self, token: &str) -> Option<LiveSignIn> {
        let mut map = self.inner.lock().ok()?;
        let now = Instant::now();
        map.retain(|_, live| live.expires_at > now);
        map.get(token).map(|entry| LiveSignIn {
            source: Arc::clone(&entry.source),
            session_id: entry.session_id.clone(),
            path: entry.path.clone(),
            from: entry.from,
        })
    }
}

/// A short HTML page under the sign-in policy.
fn page(status: StatusCode, title: &str, text: &str) -> Response {
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>{title}</title></head><body style=\"font-family:sans-serif;\
         text-align:center;padding-top:3rem\"><h2>{title}</h2><p>{text}</p>\
         </body></html>"
    );
    secure(
        (
            status,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            body,
        )
            .into_response(),
    )
}

/// The library's own last page of a sign-in, in place of the storefront's:
/// its part in the browser is over, and the library connects the account
/// now. A person who came from an app gets a link back to it; the page is
/// outside the store's sandbox because a browser starts no app from there,
/// and holds nothing the store wrote but its declared name.
///
/// # Arguments
///
/// * `store` - The storefront's name.
/// * `from` - Where the person started the sign-in.
fn finish_page(store: &str, from: StartedFrom) -> Response {
    let store = escape_html(store);
    let next = match from {
        StartedFrom::Browser => "<p>You can close this tab.</p>".to_owned(),
        StartedFrom::App => format!(
            "<p><a href=\"{APP_LINK}\" style=\"display:inline-block;padding:.7rem 1.4rem;\
             border-radius:.5rem;background:#1f4e3d;color:#fff;text-decoration:none\">\
             Back to Bookclerk</a></p><p>You can close this tab.</p>"
        ),
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <title>{store} sign-in is done</title></head><body style=\"font-family:sans-serif;\
         text-align:center;padding-top:3rem\"><h2>{store} sign-in is done</h2>\
         <p>Bookclerk is connecting your account now.</p>{next}</body></html>"
    );
    let mut response =
        secure(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response());
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(FINISH_CSP),
    );
    response
}

/// `text` with the characters HTML gives a meaning replaced.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Leads the browser from a spent hand-off to where its sign-in starts.
fn lead_to(url: &str) -> Response {
    let Ok(location) = HeaderValue::from_str(url) else {
        return page(
            StatusCode::BAD_GATEWAY,
            "The store answered something Bookclerk does not serve",
            "Start the sign-in again from Accounts.",
        );
    };
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert(header::LOCATION, location);
    secure(response)
}

/// Adds the sign-in security headers to `response`, replacing any of the same
/// name.
fn secure(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in SIGN_IN_SECURITY_HEADERS {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    response
}

/// Serves one browser request of a sign-in: looks the token up, forwards the
/// request to the storefront and serves its checked answer.
///
/// # Arguments
///
/// * `state` - Portal state holding the live sign-ins.
/// * `token` - The token from the path.
/// * `uri` - The routed request URI (used when the daemon set no
///   [`RawSignInTarget`]).
/// * `request` - The browser's request.
pub(crate) async fn forward(
    state: &PortalState,
    token: &str,
    uri: &OriginalUri,
    request: Request,
) -> Response {
    let Some(LiveSignIn {
        source,
        session_id,
        path,
        from,
    }) = state.sign_ins.lookup(token)
    else {
        return page(
            StatusCode::NOT_FOUND,
            "This sign-in link has ended",
            "Start the sign-in again from Accounts in Bookclerk.",
        );
    };
    let Some(session_id) = session_id else {
        return page(
            StatusCode::SERVICE_UNAVAILABLE,
            "The sign-in is still starting",
            "Reload this page in a moment.",
        );
    };
    let target = request
        .extensions()
        .get::<RawSignInTarget>()
        .map(|raw| raw.0.clone())
        .unwrap_or_else(|| {
            uri.0
                .path_and_query()
                .map_or_else(|| uri.0.path().to_string(), ToString::to_string)
        });
    if check_sign_in_target(&target, &path).is_err() {
        return page(
            StatusCode::BAD_REQUEST,
            "This address is not part of the sign-in",
            "Start the sign-in again from Accounts in Bookclerk.",
        );
    }
    let (parts, body) = request.into_parts();
    let limit = usize::try_from(MAX_SIGN_IN_REQUEST_BODY_BYTES).unwrap_or(usize::MAX);
    let Ok(body) = axum::body::to_bytes(body, limit).await else {
        return page(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The form was too large",
            "Go back and try again.",
        );
    };
    let headers = forwarded_request_headers(
        parts
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_bytes())),
    );
    let forwarded = SignInHttpRequest {
        method: parts.method.as_str().to_string(),
        target,
        headers: headers
            .into_iter()
            .map(|header| (header.name, header.value))
            .collect(),
        body: body.to_vec(),
    };
    let answer = match source.sign_in_request(&session_id, forwarded).await {
        Ok(answer) => answer,
        Err(err) => {
            warn!(error = %err, source = %source.id(), "sign-in page request failed");
            return page(
                StatusCode::BAD_GATEWAY,
                "The store did not answer",
                "Go back and try again, or start the sign-in again from Accounts.",
            );
        }
    };
    let checked = check_sign_in_response(
        SignInResponse {
            status: answer.status,
            headers: answer
                .headers
                .into_iter()
                .map(|(name, value)| bookclerk_plugin_abi::OriginHeader { name, value })
                .collect(),
            body: answer.body,
            finished: answer.finished,
        },
        &path,
    );
    let served = match checked {
        Ok(served) => served,
        Err(err) => {
            warn!(error = %err, source = %source.id(), "sign-in page answer refused");
            return page(
                StatusCode::BAD_GATEWAY,
                "The store answered something Bookclerk does not serve",
                "Start the sign-in again from Accounts.",
            );
        }
    };
    if served.finished {
        return finish_page(source.display_name(), from);
    }
    let mut response = Response::new(Body::from(served.body));
    *response.status_mut() = StatusCode::from_u16(served.status).unwrap_or(StatusCode::OK);
    for kept in served.headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(kept.name.as_bytes()),
            HeaderValue::from_str(&kept.value),
        ) {
            response.headers_mut().insert(name, value);
        }
    }
    secure(response)
}

/// Serves the sign-in page at the token's own path, or, for the one-use
/// path a clerk opened, leads the browser to where its sign-in starts.
#[utoipa::path(
    operation_id = "portal_sign_in_page",
    get,
    path = "/sign-in/{token}",
    params(("token" = String, Path, description = "The sign-in's token, 32 hexadecimal digits.")),
    responses(
        (status = 200, description = "A page of the store's sign-in, in a sandbox with no access to the library.", content_type = "text/html"),
        (status = 302, description = "A redirect within the sign-in, or to the store's own `https://` page."),
        (status = 303, description = "The one-use path a clerk was given: the way to where the sign-in starts. A second request for it gets 404."),
        (status = 400, description = "The address is not part of the sign-in.", content_type = "text/html"),
        (status = 404, description = "No sign-in has this token, or it has ended.", content_type = "text/html"),
        (status = 502, description = "The store failed to answer, or answered something the library does not serve.", content_type = "text/html"),
        (status = 503, description = "The sign-in is still starting.", content_type = "text/html"),
    ),
)]
pub(crate) async fn sign_in_page(
    State(state): State<PortalState>,
    Path(token): Path<String>,
    uri: OriginalUri,
    request: Request,
) -> Response {
    // A HEAD request is routed here too; only a real visit spends the path.
    if request.method() == Method::GET {
        if let Some(url) = state.sign_ins.take_hand_off(&token) {
            return lead_to(&url);
        }
    }
    forward(&state, &token, &uri, request).await
}

/// Takes a form the sign-in page posted to the token's own path.
#[utoipa::path(
    operation_id = "portal_sign_in_form",
    post,
    path = "/sign-in/{token}",
    params(("token" = String, Path, description = "The sign-in's token, 32 hexadecimal digits.")),
    request_body(content = String, description = "The form as the page posted it, at most 1 MiB.", content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 200, description = "The next page of the store's sign-in.", content_type = "text/html"),
        (status = 302, description = "A redirect within the sign-in, or to the store's own `https://` page."),
        (status = 400, description = "The address is not part of the sign-in.", content_type = "text/html"),
        (status = 404, description = "No sign-in has this token, or it has ended.", content_type = "text/html"),
        (status = 413, description = "The form is longer than 1 MiB.", content_type = "text/html"),
        (status = 502, description = "The store failed to answer, or answered something the library does not serve.", content_type = "text/html"),
        (status = 503, description = "The sign-in is still starting.", content_type = "text/html"),
    ),
)]
pub(crate) async fn sign_in_form(
    State(state): State<PortalState>,
    Path(token): Path<String>,
    uri: OriginalUri,
    request: Request,
) -> Response {
    forward(&state, &token, &uri, request).await
}

/// Serves a page under the token's path (`rest` may span several segments).
#[utoipa::path(
    operation_id = "portal_sign_in_subpage",
    get,
    path = "/sign-in/{token}/{*rest}",
    params(
        ("token" = String, Path, description = "The sign-in's token, 32 hexadecimal digits."),
        ("rest" = String, Path, description = "The rest of the path, as the store's page names it; it may span several segments."),
    ),
    responses(
        (status = 200, description = "A page of the store's sign-in, in a sandbox with no access to the library.", content_type = "text/html"),
        (status = 302, description = "A redirect within the sign-in, or to the store's own `https://` page."),
        (status = 400, description = "The address is not part of the sign-in.", content_type = "text/html"),
        (status = 404, description = "No sign-in has this token, or it has ended.", content_type = "text/html"),
        (status = 502, description = "The store failed to answer, or answered something the library does not serve.", content_type = "text/html"),
        (status = 503, description = "The sign-in is still starting.", content_type = "text/html"),
    ),
)]
pub(crate) async fn sign_in_subpage(
    State(state): State<PortalState>,
    Path((token, _rest)): Path<(String, String)>,
    uri: OriginalUri,
    request: Request,
) -> Response {
    forward(&state, &token, &uri, request).await
}

/// Takes a form a sign-in page posted under the token's path.
#[utoipa::path(
    operation_id = "portal_sign_in_subform",
    post,
    path = "/sign-in/{token}/{*rest}",
    params(
        ("token" = String, Path, description = "The sign-in's token, 32 hexadecimal digits."),
        ("rest" = String, Path, description = "The rest of the path, as the store's page names it; it may span several segments."),
    ),
    request_body(content = String, description = "The form as the page posted it, at most 1 MiB.", content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 200, description = "The next page of the store's sign-in.", content_type = "text/html"),
        (status = 302, description = "A redirect within the sign-in, or to the store's own `https://` page."),
        (status = 400, description = "The address is not part of the sign-in.", content_type = "text/html"),
        (status = 404, description = "No sign-in has this token, or it has ended.", content_type = "text/html"),
        (status = 413, description = "The form is longer than 1 MiB.", content_type = "text/html"),
        (status = 502, description = "The store failed to answer, or answered something the library does not serve.", content_type = "text/html"),
        (status = 503, description = "The sign-in is still starting.", content_type = "text/html"),
    ),
)]
pub(crate) async fn sign_in_subform(
    State(state): State<PortalState>,
    Path((token, _rest)): Path<(String, String)>,
    uri: OriginalUri,
    request: Request,
) -> Response {
    forward(&state, &token, &uri, request).await
}

/// Renames the documented tail parameter from axum's `{*rest}` to the
/// OpenAPI form `{rest}`; the router keeps the catch-all.
///
/// # Arguments
///
/// * `doc` - The portal routes' document.
pub(crate) fn document_tail_parameters(doc: &mut utoipa::openapi::OpenApi) {
    let wildcard: Vec<String> = doc
        .paths
        .paths
        .keys()
        .filter(|path| path.contains("{*"))
        .cloned()
        .collect();
    for path in wildcard {
        if let Some(item) = doc.paths.paths.shift_remove(&path) {
            doc.paths.paths.insert(path.replace("{*", "{"), item);
        }
    }
}
