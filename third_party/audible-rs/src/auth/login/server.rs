//! `account login server` (AUD-60): a loopback reverse-proxy that serves
//! Amazon's sign-in through itself, so a real browser — including a phone via a
//! printed QR code — can complete the login while we capture the OAuth
//! authorization code. A convenience/fallback path on top of the scripted
//! login (AUD-59); it also clears the `br` redirect in a real browser.
//!
//! The user first lands on a small Amazon-styled **config page** (pick the
//! marketplace, device, pre-merger username). On submit the server builds the
//! device/PKCE/authorize URL for that choice and redirects the browser into
//! the proxied Amazon sign-in.
//!
//! Design (mirroring the maintainer's `myaudible` prototype): one upstream
//! reqwest client holds the Amazon session (cookie jar + init cookies); the
//! browser stays "dumb" (its cookies are ignored, upstream `Set-Cookie` is
//! dropped). Served HTML is rewritten so navigation/forms stay on the proxy
//! while assets load from Amazon. As soon as an upstream response carries the
//! authorization code (incl. the `br` maplanding 302), it is captured. No
//! secrets are logged.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::OsRng;
use chacha20poly1305::aead::rand_core::RngCore;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use regex::Regex;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};

use crate::api::locale::{self, Locale};
use crate::auth::device::{Device, DeviceKind};
use bookclerk_plugin_sdk::http::header::{self, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use url::Url;

use super::challenge::Challenge;
use super::internal::{BROWSER_USER_AGENT, auth_code, maplanding_redirect_policy, submit};
use super::page::Page;
use super::{LoginError, Pkce, authorize_url, generate_frc, metadata1, username_login_supported};

/// Grace time after capture so the browser's success page flushes before the
/// listener is dropped.
const FLUSH_GRACE: Duration = Duration::from_millis(800);

/// Pre-fill values for the config page (from the CLI flags; all optional).
pub struct LoginDefaults {
    pub country_code: Option<String>,
    pub device: DeviceKind,
    pub username: bool,
    pub name: Option<String>,
    pub marketplaces: Option<String>,
    pub default_marketplaces: Option<String>,
    pub plain: bool,
    /// Served inside another app's web UI (Bookclerk's library) rather than
    /// opened from the CLI: the config page asks only for the marketplace,
    /// preselected from the browser's language when `country_code` is
    /// `None`, and the finish and error pages point back to that app instead
    /// of a terminal. The other fields keep their values unasked.
    pub embedded: bool,
    /// Reads a browser's `Accept-Language` into a marketplace code to
    /// preselect on the embedded config page when `country_code` is `None`
    /// (the embedding app supplies it; an answer that is not a known
    /// marketplace is ignored).
    pub preselect: Option<fn(&str) -> Option<&'static str>>,
}

/// The login choice + captured code, returned by [`LoginServer::run`].
pub struct ServerLogin {
    pub code: String,
    pub locale: Locale,
    pub device: Device,
    pub pkce: Pkce,
    pub with_username: bool,
    pub name: Option<String>,
    /// CSV of marketplaces the account owns books on (for later data commands).
    pub marketplaces: Option<String>,
    /// CSV subset the global `-m` defaults to when omitted later.
    pub default_marketplaces: Option<String>,
    /// Write the auth file unencrypted (no password).
    pub plain: bool,
}

/// The active sign-in session, created once the config form is submitted.
struct ActiveSession {
    upstream: crate::HttpClient,
    /// `https://www.amazon.de` (or the Audible host for username login).
    amazon_base: String,
    locale: Locale,
    device: Device,
    pkce: Pkce,
    with_username: bool,
    name: Option<String>,
    marketplaces: Option<String>,
    default_marketplaces: Option<String>,
    plain: bool,
    /// An Amazon page the submitted email and password led to, for the
    /// browser to continue on (a one-time code, say). Served once.
    pending: Option<PendingPage>,
}

/// A page Amazon already answered, waiting for the browser to open it.
struct PendingPage {
    /// Its path and query on Amazon, where its relative links resolve.
    path_and_query: String,
    /// Its HTML as Amazon sent it.
    html: String,
}

/// Shared proxy state (cheap to clone; the reqwest client is internally Arc'd).
struct ProxyState {
    /// The session path prefix on the proxy, e.g. `/9f3a…`.
    proxy_prefix: String,
    /// The captured authorization code is sent here.
    code_tx: mpsc::Sender<String>,
    /// Pre-fill values for the config page.
    defaults: LoginDefaults,
    /// Set after the config form is submitted.
    session: Mutex<Option<ActiveSession>>,
    /// Held while an email and password are with Amazon, so a double click
    /// signs in once.
    submitting: Mutex<()>,
    /// Whether an email and password already yielded the authorization code.
    /// Another submit then gets the finish page and leaves the session, whose
    /// PKCE verifier belongs to that code, alone.
    captured: AtomicBool,
}

/// A login proxy. Build with [`LoginServer::bind`] (guest TCP) or
/// [`LoginServer::prepare`] + [`LoginServer::run_with_accept`] (host-forwarded
/// streams), or [`LoginServer::prepare_at`] + [`LoginServer::into_handler`]
/// (the host hands over one buffered request at a time).
pub struct LoginServer {
    listener: Option<TcpListener>,
    local_port: u16,
    state: Arc<ProxyState>,
    code_rx: mpsc::Receiver<String>,
}

impl LoginServer {
    /// Prepare proxy state without binding a socket (host owns TCP / tunnel).
    pub fn prepare(defaults: LoginDefaults) -> Self {
        let mut token = [0u8; 16];
        OsRng.fill_bytes(&mut token);
        Self::prepare_at(defaults, &format!("/{}", hex::encode(token)))
    }

    /// Prepare proxy state served under `proxy_prefix`, a path the caller
    /// chose (for example a host route such as `/api/portal/sign-in/<token>`).
    /// It must start with `/`, carry an unguessable token, and have no
    /// trailing slash; every page, form and redirect stays under it.
    pub fn prepare_at(defaults: LoginDefaults, proxy_prefix: &str) -> Self {
        let proxy_prefix = proxy_prefix.trim_end_matches('/').to_owned();
        let (code_tx, code_rx) = mpsc::channel(1);
        let state = Arc::new(ProxyState {
            proxy_prefix,
            code_tx,
            defaults,
            session: Mutex::new(None),
            submitting: Mutex::new(()),
            captured: AtomicBool::new(false),
        });
        Self {
            listener: None,
            local_port: 0,
            state,
            code_rx,
        }
    }

    /// Binds the proxy. No Amazon session is created yet — that happens when
    /// the user submits the config page.
    pub async fn bind(addr: SocketAddr, defaults: LoginDefaults) -> Result<Self, LoginError> {
        let mut server = Self::prepare(defaults);
        let listener = TcpListener::bind(addr).await?;
        server.local_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        server.listener = Some(listener);
        Ok(server)
    }

    /// The actually bound port (relevant when binding to port 0).
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    /// The path to open in the browser — the config page.
    pub fn landing_path(&self) -> String {
        format!("{}/", self.state.proxy_prefix)
    }

    /// Splits the server into a per-request handler and a waiter, for a host
    /// that hands each browser request over itself (a Workers-style `fetch`
    /// handler) instead of giving the server a socket or stream.
    pub fn into_handler(self) -> (LoginHandler, LoginWaiter) {
        let LoginServer { state, code_rx, .. } = self;
        (
            LoginHandler {
                state: Arc::clone(&state),
            },
            LoginWaiter { state, code_rx },
        )
    }

    /// Serves until login completes or `timeout`, accepting from `accept`.
    ///
    /// `accept` should yield the next duplex stream (TCP or tunnel). It is
    /// polled until capture/timeout; failed accepts are logged and retried.
    pub async fn run_with_accept<F, Fut, S>(
        self,
        timeout: Duration,
        mut accept: F,
    ) -> Result<ServerLogin, LoginError>
    where
        F: FnMut() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::io::Result<S>> + Send,
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let LoginServer { state, code_rx, .. } = self;

        let accept_state = Arc::clone(&state);
        let accept_loop = tokio::spawn(async move {
            loop {
                let stream = match accept().await {
                    Ok(stream) => stream,
                    Err(error) => {
                        tracing::debug!(%error, "login server accept failed");
                        continue;
                    }
                };
                let state = Arc::clone(&accept_state);
                tokio::spawn(async move {
                    let io = TokioIo::new(stream);
                    let service = service_fn(move |req| handle(req, Arc::clone(&state)));
                    if let Err(error) = http1::Builder::new().serve_connection(io, service).await {
                        tracing::debug!(%error, "login server connection error");
                    }
                });
            }
        });

        let login = LoginWaiter { state, code_rx }.wait(timeout).await;
        accept_loop.abort();
        login
    }

    /// Serves the bound TCP listener until login completes or `timeout`.
    pub async fn run(mut self, timeout: Duration) -> Result<ServerLogin, LoginError> {
        let listener = self.listener.take().ok_or_else(|| {
            LoginError::LoginFailed(
                "LoginServer::run requires bind(); use run_with_accept for tunnels".into(),
            )
        })?;
        // Re-wrap so run_with_accept can move state; port already cached.
        let LoginServer {
            state,
            code_rx,
            local_port,
            ..
        } = self;
        let server = LoginServer {
            listener: None,
            local_port,
            state,
            code_rx,
        };
        let listener = Arc::new(listener);
        server
            .run_with_accept(timeout, move || {
                let listener = Arc::clone(&listener);
                async move {
                    let (stream, _) = listener.accept().await?;
                    Ok(stream)
                }
            })
            .await
    }
}

/// Answers browser requests one at a time for a host that serves the sign-in
/// itself ([`LoginServer::into_handler`]). Cheap to clone.
#[derive(Clone)]
pub struct LoginHandler {
    state: Arc<ProxyState>,
}

impl LoginHandler {
    /// The path to open in the browser — the config page.
    pub fn landing_path(&self) -> String {
        format!("{}/", self.state.proxy_prefix)
    }

    /// Answers one buffered browser request. `target` is the path and query
    /// in origin form; `headers` are name/value pairs. Upstream failures
    /// become a `502` page, as on a socket.
    ///
    /// # Errors
    ///
    /// [`LoginError::LoginFailed`] when the method, target or a header is not
    /// valid HTTP.
    pub async fn answer<'h>(
        &self,
        method: &str,
        target: &str,
        headers: impl IntoIterator<Item = (&'h str, &'h str)>,
        body: Vec<u8>,
    ) -> Result<BufferedResponse, LoginError> {
        let mut builder = Request::builder().method(method).uri(target);
        for (name, value) in headers {
            builder = builder.header(name, value);
        }
        let request = builder
            .body(())
            .map_err(|error| LoginError::LoginFailed(format!("sign-in request: {error}")))?;
        let (parts, ()) = request.into_parts();
        let response = route(parts, Bytes::from(body), &self.state)
            .await
            .unwrap_or_else(|error| {
                tracing::debug!(%error, "login proxy error");
                html_response(
                    StatusCode::BAD_GATEWAY,
                    pages(self.state.defaults.embedded).bad_gateway,
                )
            });
        let (parts, body) = response.into_parts();
        let finished = parts.extensions.get::<Finished>().is_some();
        let form = parts.extensions.get::<LoginForm>().cloned();
        // `Full` holds one chunk and never fails.
        let body = body
            .collect()
            .await
            .map(|collected| collected.to_bytes().to_vec())
            .unwrap_or_default();
        let headers = parts
            .headers
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect();
        Ok(BufferedResponse {
            status: parts.status.as_u16(),
            headers,
            body,
            finished,
            form,
        })
    }
}

/// One answer of [`LoginHandler::answer`], fully buffered.
pub struct BufferedResponse {
    /// HTTP status code.
    pub status: u16,
    /// Header name/value pairs, names lowercase.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
    /// Whether the browser's part is over: this is the page shown once the
    /// authorization code was captured.
    pub finished: bool,
    /// The form this answer asks for, for an embedding app that writes the
    /// page itself; `body` then holds the config page.
    pub form: Option<LoginForm>,
}

/// The embedded sign-in form ([`LoginDefaults::embedded`]): the marketplace
/// with the Amazon email and password. It posts, URL-encoded, the fields
/// `marketplace`, `email` and `password`, and `restart=1` when `restart` is
/// set; `other=1` signs in on Amazon's own page instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginForm {
    /// The path the form posts to.
    pub action: String,
    /// What went wrong, in Amazon's own words where it said so.
    pub error: Option<String>,
    /// The marketplaces to choose from: country code and label.
    pub marketplaces: Vec<(String, String)>,
    /// The country code to start with.
    pub marketplace: String,
    /// The email to start with; empty at first.
    pub email: String,
    /// Whether a sign-in is already running, which this form replaces.
    pub restart: bool,
}

/// Marks (as a response extension) the page that ends the browser's part.
#[derive(Clone, Copy)]
struct Finished;

/// Waits for the sign-in a [`LoginHandler`] serves to capture its code.
pub struct LoginWaiter {
    state: Arc<ProxyState>,
    code_rx: mpsc::Receiver<String>,
}

impl LoginWaiter {
    /// Waits until the browser sign-in yields the authorization code, or
    /// `timeout`, and returns the login choice with it.
    pub async fn wait(mut self, timeout: Duration) -> Result<ServerLogin, LoginError> {
        let captured = tokio::select! {
            captured = self.code_rx.recv() => {
                tokio::time::sleep(FLUSH_GRACE).await;
                captured.ok_or(LoginError::Cancelled)
            }
            _ = tokio::time::sleep(timeout) => Err(LoginError::LoginFailed(
                "no sign-in completed within the time limit".to_owned(),
            )),
        };
        let code = captured?;
        let session = self
            .state
            .session
            .lock()
            .await
            .take()
            .ok_or_else(|| LoginError::LoginFailed("internal: no active session".to_owned()))?;
        Ok(ServerLogin {
            code,
            locale: session.locale,
            device: session.device,
            pkce: session.pkce,
            with_username: session.with_username,
            name: session.name,
            marketplaces: session.marketplaces,
            default_marketplaces: session.default_marketplaces,
            plain: session.plain,
        })
    }
}

/// Builds the upstream client: the Amazon session jar seeded with the init
/// cookies that suppress most captchas. Redirects are **not** followed — they
/// are passed through to the browser (see [`proxy`]) so its address bar stays
/// in sync and Amazon's multi-step pages keep resolving relative links. The
/// jar is returned too, for [`sign_in_with`] to share.
fn build_upstream_client(
    amazon_base: &str,
) -> Result<
    (
        crate::HttpClient,
        Arc<bookclerk_plugin_sdk::http::CookieJar>,
    ),
    LoginError,
> {
    let jar = bookclerk_plugin_sdk::http::CookieJar::new();
    if let Ok(base) = Url::parse(&format!("{amazon_base}/")) {
        for cookie in init_cookies() {
            jar.add_cookie_str(&cookie, &base);
        }
    }
    let client = crate::HttpClient::builder()
        .connect_timeout(crate::api::client::CONNECT_TIMEOUT)
        .user_agent(BROWSER_USER_AGENT)
        .cookie_provider(Arc::clone(&jar))
        .redirect(bookclerk_plugin_sdk::http::redirect::Policy::none())
        .build()?;
    Ok((client, jar))
}

/// `frc` / `map-md` / `amzn-app-id` — the device-context cookies the app sets
/// to reduce captchas (mirrors the reference's `build_init_cookies`).
fn init_cookies() -> Vec<String> {
    let frc = generate_frc();
    let map_md = STANDARD
        .encode(
            serde_json::json!({
                "device_user_dictionary": [],
                "device_registration_data": { "software_version": "35602678" },
                "app_identifier": { "app_version": "3.56.2", "bundle_id": "com.audible.iphone" },
            })
            .to_string(),
        )
        .trim_end_matches('=')
        .to_owned();
    vec![
        format!("frc={frc}; Path=/"),
        format!("map-md={map_md}; Path=/"),
        "amzn-app-id=MAPiOSLib/6.0/ToHideRetailLink; Path=/".to_owned(),
    ]
}

/// Per-connection request handler: config page, form submit, proxy, or 404.
async fn handle(
    req: Request<Incoming>,
    state: Arc<ProxyState>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = req.into_parts();
    let routed = match body.collect().await {
        Ok(body) => route(parts, body.to_bytes(), &state).await,
        Err(error) => Err(LoginError::LoginFailed(format!(
            "reading the browser request: {error}"
        ))),
    };
    Ok(routed.unwrap_or_else(|error| {
        tracing::debug!(%error, "login proxy error");
        html_response(
            StatusCode::BAD_GATEWAY,
            pages(state.defaults.embedded).bad_gateway,
        )
    }))
}

async fn route(
    parts: hyper::http::request::Parts,
    body: Bytes,
    state: &ProxyState,
) -> Result<Response<Full<Bytes>>, LoginError> {
    // Only serve under the unguessable session prefix.
    let Some(rest) = parts.uri.path().strip_prefix(&state.proxy_prefix) else {
        return Ok(html_response(
            StatusCode::NOT_FOUND,
            pages(state.defaults.embedded).not_found,
        ));
    };

    // The config page and its submit endpoint.
    if parts.method == Method::GET && (rest.is_empty() || rest == "/") {
        let in_progress = state.session.lock().await.is_some();
        let preferred = parts
            .headers
            .get(hyper::header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok())
            .filter(|_| state.defaults.country_code.is_none())
            .and_then(|value| state.defaults.preselect.and_then(|read| read(value)))
            .filter(|code| locale::find(code).is_some());
        return Ok(config_page(
            state,
            StatusCode::OK,
            None,
            in_progress,
            preferred,
            "",
        ));
    }
    if parts.method == Method::POST && rest == "/__start" {
        return start_session(body, state).await;
    }

    // Everything else is proxied to Amazon — once a session exists.
    let active = {
        let guard = state.session.lock().await;
        guard
            .as_ref()
            .map(|session| (session.upstream.clone(), session.amazon_base.clone()))
    };
    let Some((upstream, amazon_base)) = active else {
        // Not configured yet — send the browser back to the config page.
        return Ok(redirect_response(&format!("{}/", state.proxy_prefix)));
    };
    if parts.method == Method::GET
        && let Some(html) = take_pending(state, rest, parts.uri.query()).await
    {
        return Ok(html_owned(
            StatusCode::OK,
            rewrite_html(&html, &amazon_base, &state.proxy_prefix),
        ));
    }

    proxy(parts, body, state, &upstream, &amazon_base).await
}

/// Handles the config-form submit: build the device/PKCE/authorize URL for the
/// chosen marketplace, store the session, and redirect into the proxied login.
async fn start_session(
    bytes: Bytes,
    state: &ProxyState,
) -> Result<Response<Full<Bytes>>, LoginError> {
    let mut marketplace = state.defaults.country_code.clone().unwrap_or_default();
    let mut device = state.defaults.device;
    let mut name = state.defaults.name.clone();
    let mut marketplaces = state.defaults.marketplaces.clone();
    let mut default_marketplaces = state.defaults.default_marketplaces.clone();
    // Checkboxes are absent when unchecked, so the submitted form is the source
    // of truth (the CLI default only pre-checks the box).
    // An embedded page never shows the checkboxes, so their defaults stand.
    let mut username = state.defaults.embedded && state.defaults.username;
    let mut plain = state.defaults.embedded && state.defaults.plain;
    let mut restart = false;
    let mut other = false;
    let mut email = None;
    let mut password = String::new();
    let trimmed_opt = |value: std::borrow::Cow<'_, str>| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };
    for (key, value) in url::form_urlencoded::parse(&bytes) {
        match key.as_ref() {
            "marketplace" => marketplace = value.into_owned(),
            "device" => device = value.parse().unwrap_or(device),
            "username" => username = true,
            "plain" => plain = true,
            "restart" => restart = true,
            "name" => name = trimmed_opt(value),
            "marketplaces" => marketplaces = trimmed_opt(value),
            "default_marketplaces" => default_marketplaces = trimmed_opt(value),
            "email" => email = Some(value.trim().to_owned()),
            "password" => password = value.into_owned(),
            "other" => other = true,
            _ => {}
        }
    }
    // A form without the credential fields, or its second button, signs in
    // on Amazon's own page.
    let email = email.filter(|_| state.defaults.embedded && !other);
    let typed_email = email.clone().unwrap_or_default();
    let answer = |status, error: &str, in_progress| {
        config_page(
            state,
            status,
            Some(error),
            in_progress,
            Some(&marketplace),
            &typed_email,
        )
    };

    let (_submitting, waited) = match state.submitting.try_lock() {
        Ok(held) => (held, false),
        Err(_) => (state.submitting.lock().await, true),
    };
    if state.captured.load(Ordering::Acquire) {
        return Ok(finish_response(state.defaults.embedded));
    }
    // The second click of a double click: the browser shows this answer and
    // drops the first one, so it goes where that one led.
    if waited
        && let Some(pending) = state
            .session
            .lock()
            .await
            .as_ref()
            .and_then(|session| session.pending.as_ref())
    {
        return Ok(redirect_response(&format!(
            "{}{}",
            state.proxy_prefix, pending.path_and_query
        )));
    }

    // A second submit while a sign-in runs used to replace the whole
    // session (device + PKCE + upstream cookie jar): the first tab kept
    // browsing on the new session and its completed sign-in then failed
    // registration with a mismatched verifier — after the user
    // successfully authenticated (audit 2026-07-18, A7). Only a form
    // carrying the restart marker (rendered while a sign-in runs, so the
    // page said what a submit does) may replace it; the accidental
    // re-submit (back button, second tab) is refused with the choice.
    let in_progress = state.session.lock().await.is_some();
    if in_progress && !restart {
        return Ok(answer(
            StatusCode::CONFLICT,
            "A sign-in is already in progress (another tab or an earlier \
             submit). Finish it there, or submit this page to restart — \
             restarting abandons the sign-in in progress.",
            true,
        ));
    }

    let Some(locale) = locale::find(&marketplace) else {
        return Ok(answer(
            StatusCode::OK,
            "Please choose a marketplace.",
            in_progress,
        ));
    };
    if username && !username_login_supported(&locale) {
        return Ok(answer(
            StatusCode::OK,
            "Audible-username login is only available for DE, US and UK.",
            in_progress,
        ));
    }
    if email.is_some() && (typed_email.is_empty() || password.is_empty()) {
        return Ok(answer(
            StatusCode::OK,
            "Enter your Amazon email or phone number and its password.",
            in_progress,
        ));
    }

    let device_obj = Device::generate(device);
    let pkce = Pkce::generate();
    let authorize = authorize_url(&device_obj, &pkce, &locale, username);
    let url = Url::parse(&authorize).map_err(|_| LoginError::InvalidRedirect)?;
    let amazon_base = format!(
        "{}://{}",
        url.scheme(),
        url.host_str().unwrap_or("www.amazon.com")
    );
    let path_and_query = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let (upstream, jar) = build_upstream_client(&amazon_base)?;

    let signed_in = match &email {
        None => None,
        Some(email) => match sign_in_with(jar, &authorize, email, &password).await? {
            SignedIn::Refused(message) => {
                return Ok(answer(StatusCode::OK, &message, in_progress));
            }
            reached => Some(reached),
        },
    };
    // Where the browser goes on: the page Amazon answered, or its first one.
    let (code, pending) = match signed_in {
        Some(SignedIn::Code(code)) => (Some(code), None),
        Some(SignedIn::Page { url, html })
            if url.as_str().starts_with(&format!("{amazon_base}/")) =>
        {
            let path_and_query = match url.query() {
                Some(query) => format!("{}?{query}", url.path()),
                None => url.path().to_owned(),
            };
            (
                None,
                Some(PendingPage {
                    path_and_query,
                    html,
                }),
            )
        }
        Some(SignedIn::Page { .. } | SignedIn::Refused(_)) | None => (None, None),
    };
    let path_and_query = pending
        .as_ref()
        .map_or(path_and_query, |page| page.path_and_query.clone());

    let mut session = state.session.lock().await;
    *session = Some(ActiveSession {
        upstream,
        amazon_base,
        locale,
        device: device_obj,
        pkce,
        with_username: username,
        name,
        marketplaces,
        default_marketplaces,
        plain,
        pending,
    });
    if let Some(code) = code {
        state.captured.store(true, Ordering::Release);
        let _ = state.code_tx.try_send(code);
        return Ok(finish_response(state.defaults.embedded));
    }
    drop(session);

    Ok(redirect_response(&format!(
        "{}{path_and_query}",
        state.proxy_prefix
    )))
}

/// Where an email and password led.
enum SignedIn {
    /// Signed in: the authorization code.
    Code(String),
    /// Amazon wants something only the person can answer (a one-time code, a
    /// puzzle, an approval), on this page.
    Page {
        /// The page's address.
        url: Url,
        /// Its HTML as Amazon sent it.
        html: String,
    },
    /// Amazon refused, with its own message.
    Refused(String),
}

impl SignedIn {
    /// Reads the page a submit led to.
    fn read(url: Url, html: String) -> Self {
        if let Some(code) = auth_code(&url) {
            return Self::Code(code);
        }
        let refused = {
            let page = Page::parse(&html);
            // A challenge page may carry a message too; the browser shows
            // both on Amazon's page.
            match Challenge::detect(&page) {
                Some(_) => None,
                None => page.error_message(),
            }
        };
        match refused {
            Some(message) => Self::Refused(message),
            None => Self::Page { url, html },
        }
    }
}

/// Signs in with an email and password the way [`super::internal`] does, up
/// to the first page that needs the person.
///
/// Amazon asks for the email and the password on one page or on two.
/// Neither value is logged or kept.
///
/// # Arguments
///
/// * `jar` - The session's cookies, which the proxy goes on with.
/// * `authorize` - The authorize URL of the session's device and PKCE pair.
/// * `email` - The email or phone number of the Amazon account.
/// * `password` - Its password.
///
/// # Errors
///
/// [`LoginError`] when Amazon could not be reached or its form has an
/// address that is none.
async fn sign_in_with(
    jar: Arc<bookclerk_plugin_sdk::http::CookieJar>,
    authorize: &str,
    email: &str,
    password: &str,
) -> Result<SignedIn, LoginError> {
    let http = crate::HttpClient::builder()
        .connect_timeout(crate::api::client::CONNECT_TIMEOUT)
        .user_agent(BROWSER_USER_AGENT)
        .cookie_provider(jar)
        .redirect(maplanding_redirect_policy())
        .build()?;
    let metadata =
        metadata1::encrypt_metadata(&metadata1::meta_audible_app(BROWSER_USER_AGENT, authorize));
    let first = http.get(authorize).send().await?;
    let mut url = first.url().clone();
    let mut html = first.text().await?;
    // The email page, then the password page; or one page for both.
    for first in [true, false] {
        let form = {
            let page = Page::parse(&html);
            if Challenge::detect(&page).is_some() {
                None
            } else {
                page.form(None)
            }
        };
        let Some(form) = form.filter(|form| {
            form.inputs.contains_key("password") || first && form.inputs.contains_key("email")
        }) else {
            break;
        };
        // The email page has a password field too, for password managers.
        let email_only = |name: &str, value: &str| {
            form.inputs
                .get(name)
                .is_some_and(|held| held.eq_ignore_ascii_case(value))
        };
        let asks_password = form.inputs.contains_key("password")
            && !(first
                && (email_only("appAction", "SIGNIN_PWD_COLLECT")
                    || email_only("subPageType", "SignInClaimCollect")));
        let mut inputs = form.inputs;
        inputs.insert("email".to_owned(), email.to_owned());
        inputs.insert("metadata1".to_owned(), metadata.clone());
        if asks_password {
            inputs.insert("password".to_owned(), password.to_owned());
        } else {
            inputs.remove("password");
        }
        (url, html) = submit(&http, &url, &form.action, &inputs).await?;
        if asks_password {
            break;
        }
        // The email alone may be refused already.
        match SignedIn::read(url, html) {
            SignedIn::Page {
                url: next,
                html: page,
            } => (url, html) = (next, page),
            ended => return Ok(ended),
        }
    }
    Ok(SignedIn::read(url, html))
}

/// Takes the pending page when the browser asks for its address.
///
/// # Arguments
///
/// * `state` - The proxy's state.
/// * `path` - The requested path without the session prefix.
/// * `query` - The requested query.
async fn take_pending(state: &ProxyState, path: &str, query: Option<&str>) -> Option<String> {
    let mut session = state.session.lock().await;
    let pending = &mut session.as_mut()?.pending;
    let (at, asked) = match pending.as_ref()?.path_and_query.split_once('?') {
        Some((at, asked)) => (at, Some(asked)),
        None => (pending.as_ref()?.path_and_query.as_str(), None),
    };
    if at != path || asked != query {
        return None;
    }
    pending.take().map(|page| page.html)
}

/// Proxies one browser request to Amazon, capturing the code or rewriting HTML.
async fn proxy(
    parts: hyper::http::request::Parts,
    body: Bytes,
    state: &ProxyState,
    upstream: &crate::HttpClient,
    amazon_base: &str,
) -> Result<Response<Full<Bytes>>, LoginError> {
    // The browser navigated to maplanding carrying the code — capture before
    // replaying (also covers `br`, whose maplanding 302s onward).
    if let Some(code) = code_from_query(parts.uri.query()) {
        let _ = state.code_tx.try_send(code);
        return Ok(finish_response(state.defaults.embedded));
    }

    let rest = parts
        .uri
        .path()
        .strip_prefix(&state.proxy_prefix)
        .unwrap_or("/");
    let rest = if rest.is_empty() { "/" } else { rest };
    let mut upstream_url = format!("{amazon_base}{rest}");
    if let Some(query) = parts.uri.query() {
        upstream_url.push('?');
        upstream_url.push_str(query);
    }

    let headers = forward_headers(&parts.headers);

    let method = bookclerk_plugin_sdk::http::Method::from_bytes(parts.method.as_str().as_bytes())
        .unwrap_or(bookclerk_plugin_sdk::http::Method::GET);
    let mut request = upstream.request(method, &upstream_url).headers(headers);
    if !body.is_empty() {
        request = request.body(body.to_vec());
    }
    let response = request.send().await?;
    let status = StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::OK);

    // Pass redirects THROUGH to the browser (Location rewritten onto the proxy)
    // so its address bar stays in sync and relative links keep resolving against
    // the right path — flattening redirects here breaks Amazon's multi-step
    // pages (e.g. the OTP method choice), which 302 across paths.
    if status.is_redirection() {
        let location = response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let Some(location) = location else {
            return Ok(Response::builder()
                .status(status)
                .body(Full::new(Bytes::new()))
                .expect("valid response"));
        };
        // The redirect may carry the authorization code straight away.
        if let Some(code) = location
            .split_once('?')
            .and_then(|(_, query)| code_from_query(Some(query)))
        {
            let _ = state.code_tx.try_send(code);
            return Ok(finish_response(state.defaults.embedded));
        }
        let location = rewrite_location(&location, amazon_base, &state.proxy_prefix);
        return Ok(Response::builder()
            .status(status)
            .header(hyper::header::LOCATION, location)
            .body(Full::new(Bytes::new()))
            .expect("valid response"));
    }

    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_owned();
    // The HTTP client decodes the codings it offered and drops their
    // `Content-Encoding`; one it could not decode would reach the browser as
    // raw compressed bytes (the host keeps no `Content-Encoding` on sign-in
    // answers), so refuse it instead of serving garbage.
    if let Some(encoding) = foreign_content_encoding(response.headers()) {
        return Err(LoginError::LoginFailed(format!(
            "Amazon answered in a content coding the client does not decode: {encoding:?}"
        )));
    }
    let bytes = response.bytes().await?;

    let out = if content_type.contains("text/html") {
        let html = String::from_utf8_lossy(&bytes);
        Bytes::from(rewrite_html(&html, amazon_base, &state.proxy_prefix).into_bytes())
    } else {
        bytes
    };

    Ok(Response::builder()
        .status(status)
        .header(hyper::header::CONTENT_TYPE, content_type)
        .body(Full::new(out))
        .expect("valid response"))
}

/// The `Content-Encoding` left on an upstream answer the client did not
/// decode, when it is anything but `identity` (or absent), trimmed and
/// lowercased.
///
/// # Arguments
///
/// * `headers` - The upstream response headers.
fn foreign_content_encoding(headers: &HeaderMap) -> Option<String> {
    let encoding = headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|coding| coding.trim().to_ascii_lowercase())
        .filter(|coding| !coding.is_empty() && coding != "identity")
        .collect::<Vec<_>>();
    if encoding.is_empty() {
        None
    } else {
        Some(encoding.join(", "))
    }
}

/// Forwards the browser's request headers to Amazon, dropping ones that must be
/// recomputed or that would leak the proxy/browser transport state.
///
/// The browser's `Accept-Encoding` is dropped: the HTTP client offers the
/// codings it decodes itself.
fn forward_headers(incoming: &hyper::HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in incoming {
        let drop = matches!(
            name.as_str(),
            "host"
                | "cookie"
                | "accept-encoding"
                | "content-length"
                | "connection"
                | "proxy-connection"
                | "upgrade-insecure-requests"
                | "te"
        );
        if drop {
            continue;
        }
        if let (Ok(header_name), Ok(header_value)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            out.insert(header_name, header_value);
        }
    }
    out
}

/// Rewrites served HTML so navigation/forms stay on the proxy while assets load
/// from Amazon directly. Ported from the reference's `rewrite_html`.
fn rewrite_html(html: &str, amazon_base: &str, proxy_prefix: &str) -> String {
    static SCHEMELESS: OnceLock<Regex> = OnceLock::new();
    static REL_ASSET: OnceLock<Regex> = OnceLock::new();
    static REL_NAV: OnceLock<Regex> = OnceLock::new();
    static UEDATA: OnceLock<Regex> = OnceLock::new();

    let schemeless = SCHEMELESS
        .get_or_init(|| Regex::new(r#"(?i)((?:src|style)=['"]?)//"#).expect("valid regex"));
    let rel_asset =
        REL_ASSET.get_or_init(|| Regex::new(r#"(?i)((?:src|style)=['"]?)/"#).expect("valid regex"));
    let rel_nav = REL_NAV.get_or_init(|| {
        Regex::new(r#"(?i)((?:href|action|data-refresh-url)=['"]?)/"#).expect("valid regex")
    });
    let uedata = UEDATA.get_or_init(|| Regex::new(r"/ap/uedata").expect("valid regex"));

    // Order matters: scheme-less (`//host`) before single-slash (`/path`).
    let out = schemeless.replace_all(html, "${1}https://");
    let out = rel_asset.replace_all(&out, format!("${{1}}{amazon_base}/"));
    let out = rel_nav.replace_all(&out, format!("${{1}}{proxy_prefix}/"));
    // Absolute Amazon nav links -> the proxy.
    let abs_nav = Regex::new(&format!(
        r#"(?i)((?:href|action)=['"]?){}"#,
        regex::escape(amazon_base)
    ))
    .expect("valid regex");
    let out = abs_nav.replace_all(&out, format!("${{1}}{proxy_prefix}"));
    let out = uedata.replace_all(&out, format!("{amazon_base}/ap/uedata"));
    out.into_owned()
}

/// Extracts `openid.oa2.authorization_code` from a query string, if present.
fn code_from_query(query: Option<&str>) -> Option<String> {
    super::auth_code_from_pairs(url::form_urlencoded::parse(query?.as_bytes()))
}

/// Rewrites a redirect `Location` onto the proxy: an absolute Amazon URL or a
/// root-relative path is moved under the session prefix; anything else (a
/// path-relative target, or a foreign host) is left for the browser to resolve.
fn rewrite_location(location: &str, amazon_base: &str, proxy_prefix: &str) -> String {
    if let Some(rest) = location.strip_prefix(amazon_base) {
        format!("{proxy_prefix}{rest}")
    } else if location.starts_with('/') && !location.starts_with("//") {
        format!("{proxy_prefix}{location}")
    } else {
        location.to_owned()
    }
}

/// The Amazon-styled config page (marketplace / device / pre-merger).
/// The finish and error pages, worded for the CLI or for an embedding app.
struct Pages {
    /// Shown once the authorization code is captured.
    success: &'static str,
    /// Shown for a path outside the session prefix.
    not_found: &'static str,
    /// Shown when Amazon could not be reached.
    bad_gateway: &'static str,
}

/// The pages for [`LoginDefaults::embedded`] or the CLI.
fn pages(embedded: bool) -> Pages {
    if embedded {
        Pages {
            success: EMBEDDED_SUCCESS_PAGE,
            not_found: EMBEDDED_NOT_FOUND_PAGE,
            bad_gateway: EMBEDDED_BAD_GATEWAY_PAGE,
        }
    } else {
        Pages {
            success: SUCCESS_PAGE,
            not_found: NOT_FOUND_PAGE,
            bad_gateway: BAD_GATEWAY_PAGE,
        }
    }
}

/// The `checked` attribute of a form checkbox that starts `on`, or nothing.
fn checked_attr(on: bool) -> &'static str {
    if on { " checked" } else { "" }
}

/// The config page, with the [`LoginForm`] an embedding app may write
/// instead.
///
/// # Arguments
///
/// * `state` - The proxy's state.
/// * `status` - The HTTP status.
/// * `error` - What went wrong, if anything.
/// * `in_progress` - Whether a sign-in runs that this page would replace.
/// * `preferred` - The marketplace to start with, by country code.
/// * `email` - The email to start with.
fn config_page(
    state: &ProxyState,
    status: StatusCode,
    error: Option<&str>,
    in_progress: bool,
    preferred: Option<&str>,
    email: &str,
) -> Response<Full<Bytes>> {
    let mut response = html_owned(status, landing_html(state, error, in_progress, preferred));
    if state.defaults.embedded {
        let marketplace = preferred
            .filter(|code| locale::find(code).is_some())
            .or(state.defaults.country_code.as_deref())
            .unwrap_or("us");
        response.extensions_mut().insert(LoginForm {
            action: format!("{}/__start", state.proxy_prefix),
            error: error
                .or(in_progress.then_some(
                    "A sign-in is already in progress in another tab. Finish it there, \
                     or sign in here to replace it.",
                ))
                .map(str::to_owned),
            marketplaces: locale::LOCALES
                .iter()
                .map(|entry| {
                    (
                        entry.country_code.to_owned(),
                        format!("audible.{}", entry.domain),
                    )
                })
                .collect(),
            marketplace: marketplace.to_ascii_lowercase(),
            email: email.to_owned(),
            restart: in_progress,
        });
    }
    response
}

/// The HTML of [`config_page`].
fn landing_html(
    state: &ProxyState,
    error: Option<&str>,
    in_progress: bool,
    preferred: Option<&str>,
) -> String {
    let defaults = &state.defaults;
    let default_cc = defaults
        .country_code
        .as_deref()
        .or(preferred.filter(|_| defaults.embedded))
        .unwrap_or(if defaults.embedded { "us" } else { "de" });
    let mut options = String::new();
    for entry in locale::LOCALES {
        let selected = if entry.country_code.eq_ignore_ascii_case(default_cc) {
            " selected"
        } else {
            ""
        };
        options.push_str(&format!(
            "<option value=\"{cc}\"{selected}>{cc_up} — audible.{dom}</option>",
            cc = entry.country_code,
            cc_up = entry.country_code.to_uppercase(),
            dom = entry.domain,
        ));
    }
    let iphone = if matches!(defaults.device, DeviceKind::IPhone) {
        " selected"
    } else {
        ""
    };
    let android = if matches!(defaults.device, DeviceKind::Android) {
        " selected"
    } else {
        ""
    };
    let checked = checked_attr(defaults.username);
    let plain_checked = checked_attr(defaults.plain);
    let marketplaces = html_escape(defaults.marketplaces.as_deref().unwrap_or(""));
    let default_marketplaces = html_escape(defaults.default_marketplaces.as_deref().unwrap_or(""));
    let error_block = match error {
        Some(message) => format!("<div class=\"err\">{}</div>", html_escape(message)),
        None if in_progress => "<div class=\"err\">A sign-in is already in progress \
             (another tab or an earlier submit). Finish it there — submitting this \
             page restarts and abandons it.</div>"
            .to_owned(),
        None => String::new(),
    };
    // Only a form rendered while a sign-in runs carries the restart marker:
    // an accidental re-submit of the ORIGINAL form (back button, second
    // tab) lacks it and is refused instead of silently stranding the
    // sign-in in progress (audit 2026-07-18, A7).
    let restart_field = if in_progress {
        "<input type=\"hidden\" name=\"restart\" value=\"1\">"
    } else {
        ""
    };
    let action = format!("{}/__start", state.proxy_prefix);
    let (heading_hint, button) = if defaults.embedded {
        (
            "<p class=\"hint\">Choose the Audible store you buy from, then sign in with your Amazon account on the next page.</p>",
            "Continue to Amazon",
        )
    } else {
        ("", "Continue to sign-in")
    };
    let extra_fields = if defaults.embedded {
        String::new()
    } else {
        format!(
            r##"  <label class="fld" for="device">Device <span class="help" tabindex="0" aria-label="help">?</span><span class="tip">The device profile to register as. iPhone is the default; Android matters for Widevine DRM and Spatial/Atmos audio.</span></label>
  <select id="device" name="device">
   <option value="iphone"{iphone}>iPhone</option>
   <option value="android"{android}>Android</option>
  </select>

  <label class="fld" for="marketplaces">Marketplaces <span class="hint">(optional)</span> <span class="help" tabindex="0" aria-label="help">?</span><span class="tip">Every marketplace you own audiobooks on, comma-separated (e.g. us,uk,de). Saved for later 'library sync'/'list'; it adds no extra device registrations. Empty = just the registration marketplace.</span></label>
  <input id="marketplaces" type="text" name="marketplaces" value="{marketplaces}" placeholder="e.g. us,uk,de">

  <label class="fld" for="default_marketplaces">Default marketplaces <span class="hint">(optional)</span> <span class="help" tabindex="0" aria-label="help">?</span><span class="tip">Which of the marketplaces above the global -m defaults to when omitted on later commands (a comma-separated subset). Empty = the registration marketplace.</span></label>
  <input id="default_marketplaces" type="text" name="default_marketplaces" value="{default_marketplaces}" placeholder="subset of Marketplaces">

  <div class="row"><input id="username" type="checkbox" name="username" value="1"{checked}>
   <label for="username" class="cbl">Pre-merger Audible username login</label>
   <span class="help" tabindex="0" aria-label="help">?</span><span class="tip">Sign in with an old Audible username instead of an Amazon email. Only for accounts predating the Amazon merger; DE, US and UK only.</span></div>

  <div class="row"><input id="plain" type="checkbox" name="plain" value="1"{plain_checked}>
   <label for="plain" class="cbl">Store the auth file unprotected (no password)</label>
   <span class="help" tabindex="0" aria-label="help">?</span><span class="tip">Store the auth file without a password (no encryption). Convenient, but not recommended — anyone with the file can use your account.</span></div>

"##
        )
    };

    format!(
        r##"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Audible — sign in</title>
<style>
 body{{background:#fff;font-family:"Amazon Ember",Arial,sans-serif;color:#111;margin:0;padding:24px}}
 .card{{max-width:340px;margin:0 auto;border:1px solid #ddd;border-radius:8px;padding:20px}}
 h1{{font-size:26px;font-weight:400;margin:0 0 14px}}
 .brand{{color:#f8991c;font-weight:700;letter-spacing:.5px}}
 .fld{{position:relative;display:block;font-weight:700;font-size:13px;margin:12px 0 4px}}
 select,input[type=text]{{width:100%;box-sizing:border-box;padding:7px;border:1px solid #888c8c;border-radius:3px;font-size:15px}}
 .row{{position:relative;display:flex;align-items:center;gap:8px;margin-top:14px}}
 .row input{{width:auto}}
 .cbl{{margin:0;font-weight:400;font-size:14px}}
 .hint{{color:#565959;font-size:12px;margin:4px 0 0}}
 .help{{display:inline-flex;align-items:center;justify-content:center;width:15px;height:15px;
   border:1px solid #999;border-radius:50%;font-size:10px;font-weight:700;color:#555;
   cursor:help;outline:none;vertical-align:middle;margin-left:4px}}
 .tip{{display:none;position:absolute;left:0;top:100%;width:100%;box-sizing:border-box;z-index:20;
   margin-top:4px;background:#232f3e;color:#fff;font-size:12px;font-weight:400;line-height:1.45;
   padding:8px 10px;border-radius:6px;box-shadow:0 3px 10px rgba(0,0,0,.35)}}
 .help:hover ~ .tip,.help:focus ~ .tip{{display:block}}
 button{{margin-top:18px;width:100%;padding:9px;background:linear-gradient(#f7dfa5,#f0c14b);
   border:1px solid #a88734;border-radius:8px;font-size:15px;cursor:pointer}}
 button:hover{{background:linear-gradient(#f5d78e,#eeb933)}}
 .err{{background:#fff3f3;border:1px solid #d9534f;color:#c40000;padding:8px;border-radius:4px;font-size:13px;margin-bottom:12px}}
</style></head>
<body><div class="card">
 <h1><span class="brand">audible</span> sign in</h1>
 {heading_hint}
 {error_block}
 <form method="post" action="{action}">{restart_field}
  <label class="fld" for="marketplace">Marketplace <span class="help" tabindex="0" aria-label="help">?</span><span class="tip">Which Audible marketplace to register this device on. One registration works for your whole account, so pick the store you mainly use.</span></label>
  <select id="marketplace" name="marketplace">{options}</select>

{extra_fields}  <button type="submit">{button}</button>
 </form>
</div></body></html>"##
    )
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html_response(status: StatusCode, body: &'static str) -> Response<Full<Bytes>> {
    html_owned(status, body.to_owned())
}

/// The page that ends the browser's part, marked [`Finished`].
fn finish_response(embedded: bool) -> Response<Full<Bytes>> {
    let mut response = html_response(StatusCode::OK, pages(embedded).success);
    response.extensions_mut().insert(Finished);
    response
}

fn html_owned(status: StatusCode, body: String) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(hyper::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(Full::new(Bytes::from(body.into_bytes())))
        .expect("valid response")
}

fn redirect_response(location: &str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(hyper::header::LOCATION, location)
        .body(Full::new(Bytes::new()))
        .expect("valid response")
}

const SUCCESS_PAGE: &str = "<!doctype html><html><head><meta charset=utf-8>\
<title>Login complete</title></head>\
<body style=\"font-family:sans-serif;text-align:center;padding-top:3rem\">\
<h2>&#9989; Login complete</h2>\
<p>You can close this tab and return to the terminal.</p></body></html>";

const EMBEDDED_SUCCESS_PAGE: &str = "<!doctype html><html><head><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width,initial-scale=1\">\
<title>Signed in to Audible</title></head>\
<body style=\"font-family:sans-serif;text-align:center;padding-top:3rem\">\
<h2>&#9989; Signed in to Audible</h2>\
<p>You can close this tab and go back to your library.</p></body></html>";

const EMBEDDED_NOT_FOUND_PAGE: &str = "<!doctype html><html><body><h2>Sign-in not found</h2>\
<p>This sign-in link has expired. Start again from Accounts in your library.</p></body></html>";

const EMBEDDED_BAD_GATEWAY_PAGE: &str = "<!doctype html><html><body><h2>Could not reach Amazon</h2>\
<p>Try again in a moment, or start again from Accounts in your library.</p></body></html>";

const NOT_FOUND_PAGE: &str = "<!doctype html><html><body><h2>404</h2>\
<p>Open the sign-in URL printed in the terminal.</p></body></html>";

const BAD_GATEWAY_PAGE: &str = "<!doctype html><html><body><h2>Upstream error</h2>\
<p>Could not reach Amazon. Try again, or use <code>account login --external</code>.</p></body></html>";

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state(defaults: LoginDefaults) -> ProxyState {
        let (code_tx, _code_rx) = mpsc::channel(1);
        ProxyState {
            proxy_prefix: "/tok".to_owned(),
            code_tx,
            defaults,
            session: Mutex::new(None),
            submitting: Mutex::new(()),
            captured: AtomicBool::new(false),
        }
    }

    #[test]
    fn landing_page_lists_marketplaces_and_honours_defaults() {
        let state = test_state(LoginDefaults {
            country_code: Some("us".to_owned()),
            device: DeviceKind::Android,
            username: true,
            name: Some("my-acct".to_owned()),
            marketplaces: Some("us,uk".to_owned()),
            default_marketplaces: None,
            plain: true,
            embedded: false,
            preselect: None,
        });
        let html = landing_html(&state, None, false, None);
        assert!(html.contains(r#"action="/tok/__start""#), "{html}");
        // No sign-in running: the form carries no restart marker (an
        // accidental re-submit must be refusable, A7).
        assert!(!html.contains("name=\"restart\""), "{html}");
        let html = landing_html(&state, None, true, None);
        assert!(html.contains("name=\"restart\""), "{html}");
        assert!(html.contains("already in progress"), "{html}");
        // The marketplaces field is offered and pre-filled; every option has a help tip.
        assert!(
            html.contains(r#"name="marketplaces" value="us,uk""#),
            "{html}"
        );
        assert!(html.contains(r#"name="default_marketplaces""#), "{html}");
        assert!(html.contains(r#"class="help""#), "{html}");
        assert!(html.contains(r#"class="tip""#), "{html}");
        // Every marketplace is offered, with the default pre-selected.
        assert!(html.contains(r#"<option value="de""#), "{html}");
        assert!(html.contains(r#"<option value="us" selected"#), "{html}");
        // Device + username + plain defaults are reflected. Account name is no
        // longer solicited — identity comes from the Audible customer id.
        assert!(
            html.contains(r#"<option value="android" selected"#),
            "{html}"
        );
        assert!(
            html.contains("checkbox\" name=\"username\" value=\"1\" checked"),
            "{html}"
        );
        assert!(
            html.contains("checkbox\" name=\"plain\" value=\"1\" checked"),
            "{html}"
        );
        assert!(
            !html.contains(r#"name="name""#) && !html.contains("Account name"),
            "{html}"
        );
    }

    #[test]
    fn landing_page_shows_and_escapes_errors() {
        let state = test_state(LoginDefaults {
            country_code: None,
            device: DeviceKind::IPhone,
            username: false,
            name: None,
            marketplaces: None,
            default_marketplaces: None,
            plain: false,
            embedded: false,
            preselect: None,
        });
        let html = landing_html(&state, Some("bad <x> & \"y\""), false, None);
        assert!(html.contains("bad &lt;x&gt; &amp; &quot;y&quot;"), "{html}");
        assert!(!html.contains(r#"name="name""#), "{html}");
    }

    #[test]
    fn rewrite_keeps_nav_on_proxy_and_assets_on_amazon() {
        let html = concat!(
            r#"<a href="/ap/signin">x</a>"#,
            r#"<form action="/ap/signin"></form>"#,
            r#"<img src="/img/logo.png">"#,
            r#"<x style="/css/a.css">"#,
            r#"<script src="//m.media-amazon.com/x.js"></script>"#,
            r#"<a href="https://www.amazon.de/gp/help">help</a>"#,
        );
        let out = rewrite_html(html, "https://www.amazon.de", "/tok");
        assert!(out.contains(r#"href="/tok/ap/signin""#), "{out}");
        assert!(out.contains(r#"action="/tok/ap/signin""#), "{out}");
        assert!(
            out.contains(r#"src="https://www.amazon.de/img/logo.png""#),
            "{out}"
        );
        assert!(
            out.contains(r#"style="https://www.amazon.de/css/a.css""#),
            "{out}"
        );
        assert!(
            out.contains(r#"src="https://m.media-amazon.com/x.js""#),
            "{out}"
        );
        assert!(out.contains(r#"href="/tok/gp/help""#), "{out}");
    }

    #[test]
    fn rewrite_points_uedata_at_amazon() {
        let out = rewrite_html(
            r#"<script>var u="/ap/uedata?x=1";</script>"#,
            "https://www.amazon.de",
            "/tok",
        );
        assert!(out.contains("https://www.amazon.de/ap/uedata"), "{out}");
    }

    #[test]
    fn captures_code_from_query() {
        assert_eq!(
            code_from_query(Some("a=1&openid.oa2.authorization_code=ABC&b=2")).as_deref(),
            Some("ABC")
        );
        assert_eq!(code_from_query(Some("a=1")), None);
        assert_eq!(code_from_query(None), None);
    }

    #[test]
    fn forwarded_requests_leave_the_codings_to_the_client() {
        let mut incoming = hyper::HeaderMap::new();
        incoming.insert(
            "accept-encoding",
            "gzip, deflate, br, zstd".parse().unwrap(),
        );
        incoming.insert("sec-fetch-mode", "navigate".parse().unwrap());
        incoming.insert("cookie", "library=secret".parse().unwrap());
        let out = forward_headers(&incoming);
        assert!(out.get(header::ACCEPT_ENCODING).is_none());
        assert_eq!(out.get("sec-fetch-mode").unwrap(), "navigate");
        assert!(out.get(header::COOKIE).is_none());
    }

    #[test]
    fn encoded_upstream_answers_are_spotted() {
        let mut headers = HeaderMap::new();
        assert_eq!(foreign_content_encoding(&headers), None);
        headers.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static("Identity"),
        );
        assert_eq!(foreign_content_encoding(&headers), None);
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(" GZIP "));
        assert_eq!(foreign_content_encoding(&headers).as_deref(), Some("gzip"));
        headers.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static("identity, br"),
        );
        assert_eq!(foreign_content_encoding(&headers).as_deref(), Some("br"));
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(" , "));
        assert_eq!(foreign_content_encoding(&headers), None);
    }

    #[test]
    fn rewrites_redirect_locations_onto_the_proxy() {
        let base = "https://www.amazon.de";
        // Absolute same-host and root-relative targets move under the prefix.
        assert_eq!(
            rewrite_location("https://www.amazon.de/ap/cvf?x=1", base, "/tok"),
            "/tok/ap/cvf?x=1"
        );
        assert_eq!(rewrite_location("/ap/mfa", base, "/tok"), "/tok/ap/mfa");
        // Scheme-relative and path-relative targets are left for the browser.
        assert_eq!(rewrite_location("//cdn/x", base, "/tok"), "//cdn/x");
        assert_eq!(rewrite_location("verify?y=2", base, "/tok"), "verify?y=2");
    }

    /// Defaults for the embedded sign-in.
    fn embedded() -> LoginDefaults {
        LoginDefaults {
            country_code: None,
            device: DeviceKind::Android,
            username: false,
            name: None,
            marketplaces: None,
            default_marketplaces: None,
            plain: true,
            embedded: true,
            preselect: None,
        }
    }

    /// Amazon's email page, password page and what the password leads to.
    async fn amazon(after_password: wiremock::ResponseTemplate) -> wiremock::MockServer {
        use wiremock::matchers::{body_string_contains, method, path};
        use wiremock::{Mock, ResponseTemplate};
        let html =
            |body: &str| ResponseTemplate::new(200).set_body_raw(body.to_owned(), "text/html");
        let server = wiremock::MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ap/signin"))
            .respond_with(html(
                r#"<form name="signIn" action="/ap/email"><input type="hidden" name="appAction" value="SIGNIN_PWD_COLLECT"><input type="hidden" name="subPageType" value="SignInClaimCollect"><input name="email"><input name="password" type="password"></form>"#,
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/ap/email"))
            .and(body_string_contains("email=nobody"))
            .respond_with(html(
                r#"<div id="auth-error-message-box"><ul><li><span>We cannot find an account with that email address</span></li></ul></div><form name="signIn" action="/ap/email"><input name="email"></form>"#,
            ))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/ap/email"))
            .respond_with(html(
                r#"<form name="signIn" action="/ap/password"><input type="hidden" name="email" value="x"><input name="password" type="password"></form>"#,
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/ap/password"))
            .and(body_string_contains(format!("password={}", password())))
            .respond_with(after_password)
            .mount(&server)
            .await;
        server
    }

    /// The password these tests sign in with, made for each run.
    fn password() -> &'static str {
        static PASSWORD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        PASSWORD.get_or_init(|| format!("pw{}", rand::random::<u64>()))
    }

    async fn sign_in(server: &wiremock::MockServer, email: &str) -> SignedIn {
        let jar = bookclerk_plugin_sdk::http::CookieJar::new();
        sign_in_with(
            jar,
            &format!("{}/ap/signin", server.uri()),
            email,
            password(),
        )
        .await
        .unwrap()
    }

    /// The email and password go to Amazon's two pages, and its own message
    /// comes back when it refuses either; the email alone is sent first.
    #[tokio::test]
    async fn a_refused_sign_in_carries_amazons_message() {
        let server = amazon(wiremock::ResponseTemplate::new(200).set_body_raw(
            r#"<div id="auth-error-message-box"><ul><li><span>Your password is incorrect</span></li></ul></div><form name="signIn"></form>"#,
            "text/html",
        ))
        .await;
        let SignedIn::Refused(message) = sign_in(&server, "a@example.com").await else {
            panic!("not refused");
        };
        assert_eq!(message, "Your password is incorrect");
        let SignedIn::Refused(message) = sign_in(&server, "nobody").await else {
            panic!("not refused");
        };
        assert!(message.contains("cannot find an account"), "{message}");
        let requests = server.received_requests().await.unwrap();
        for request in requests.iter().filter(|r| r.url.path() == "/ap/email") {
            let body = String::from_utf8_lossy(&request.body);
            assert!(!body.contains("password="), "{body}");
        }
    }

    #[tokio::test]
    async fn an_accepted_sign_in_yields_the_code() {
        let server = amazon(wiremock::ResponseTemplate::new(302).insert_header(
            "location",
            "/ap/maplanding?openid.oa2.authorization_code=CODE",
        ))
        .await;
        let SignedIn::Code(code) = sign_in(&server, "a@example.com").await else {
            panic!("no code");
        };
        assert_eq!(code, "CODE");
    }

    #[tokio::test]
    async fn a_challenge_goes_on_in_the_browser() {
        let server = amazon(wiremock::ResponseTemplate::new(200).set_body_raw(
            r#"<form id="auth-mfa-form" action="/ap/mfa"><input name="otpCode"></form>"#,
            "text/html",
        ))
        .await;
        let SignedIn::Page { url, html } = sign_in(&server, "a@example.com").await else {
            panic!("no page");
        };
        assert_eq!(url.path(), "/ap/password");
        assert!(html.contains("otpCode"));

        // The page waits for the browser and is served once, on the proxy.
        let state = test_state(embedded());
        *state.session.lock().await = Some(ActiveSession {
            upstream: build_upstream_client(&server.uri()).unwrap().0,
            amazon_base: server.uri(),
            locale: locale::find("us").unwrap(),
            device: Device::generate(DeviceKind::Android),
            pkce: Pkce::generate(),
            with_username: false,
            name: None,
            marketplaces: None,
            default_marketplaces: None,
            plain: true,
            pending: Some(PendingPage {
                path_and_query: "/ap/password?a=1".to_owned(),
                html,
            }),
        });
        // A second click that waited for the first goes on to the page too.
        let body = "marketplace=us&email=a%40example.com&password=pw";
        let held = state.submitting.lock().await;
        let release = async {
            tokio::task::yield_now().await;
            drop(held);
        };
        let (second, ()) = tokio::join!(start_session(Bytes::from(body), &state), release);
        let second = second.unwrap();
        assert_eq!(
            second.headers()[hyper::header::LOCATION],
            "/tok/ap/password?a=1"
        );
        assert!(take_pending(&state, "/ap/password", None).await.is_none());
        let request = || {
            let (parts, ()) = Request::builder()
                .uri("/tok/ap/password?a=1")
                .body(())
                .unwrap()
                .into_parts();
            parts
        };
        let page = route(request(), Bytes::new(), &state).await.unwrap();
        let page = page.into_body().collect().await.unwrap().to_bytes();
        let page = String::from_utf8_lossy(&page);
        assert!(page.contains(r#"action="/tok/ap/mfa""#), "{page}");
        assert!(
            take_pending(&state, "/ap/password", Some("a=1"))
                .await
                .is_none()
        );
    }

    /// The form an embedding app writes carries the choices, keeps what was
    /// typed except the password, and says when it would replace a sign-in.
    #[tokio::test]
    async fn the_embedded_form_keeps_the_email_and_asks_again() {
        let state = test_state(embedded());
        let submit = async |body: &str| {
            let answer = start_session(Bytes::from(body.to_owned()), &state)
                .await
                .unwrap();
            answer.extensions().get::<LoginForm>().cloned().unwrap()
        };
        let form = submit("marketplace=uk&email=a%40example.com&password=").await;
        assert_eq!(form.action, "/tok/__start");
        assert_eq!(form.marketplace, "uk");
        assert_eq!(form.email, "a@example.com");
        assert!(form.error.unwrap().contains("password"));
        assert!(!form.restart);
        assert!(form.marketplaces.iter().any(|(code, _)| code == "de"));
        let form = submit("marketplace=xx&email=a&password=b").await;
        assert_eq!(form.marketplace, "us");
        assert!(state.session.lock().await.is_none());

        // The second button skips the credentials and goes to Amazon.
        let answer = start_session(
            Bytes::from_static(b"marketplace=us&email=&password=&other=1"),
            &state,
        )
        .await
        .unwrap();
        assert_eq!(answer.status(), StatusCode::SEE_OTHER);
        assert!(state.session.lock().await.is_some());
        let form = submit("marketplace=us&email=a&password=b").await;
        assert!(form.restart, "a running sign-in is not replaced silently");

        // Once a code is captured, another submit is told so.
        state.captured.store(true, Ordering::Release);
        let answer = start_session(
            Bytes::from_static(b"marketplace=us&email=a&password=b"),
            &state,
        )
        .await
        .unwrap();
        assert!(answer.extensions().get::<Finished>().is_some());
    }

    #[test]
    fn embedded_page_asks_only_for_the_marketplace() {
        let state = test_state(LoginDefaults {
            country_code: None,
            device: DeviceKind::Android,
            username: false,
            name: None,
            marketplaces: None,
            default_marketplaces: None,
            plain: true,
            embedded: true,
            preselect: None,
        });
        let html = landing_html(&state, None, false, Some("uk"));
        assert!(
            html.contains(r#"<option value="uk" selected>"#),
            "uk is not preselected"
        );
        assert!(html.contains("Continue to Amazon"), "no continue button");
        for absent in [
            "name=\"device\"",
            "name=\"plain\"",
            "name=\"username\"",
            "name=\"marketplaces\"",
        ] {
            assert!(!html.contains(absent), "{absent} is on the page");
        }
        let html = landing_html(&state, None, false, None);
        assert!(
            html.contains(r#"<option value="us" selected>"#),
            "us is not the default"
        );
        assert!(!pages(true).success.contains("terminal"));
        assert!(!pages(true).not_found.contains("terminal"));
        assert!(pages(false).success.contains("terminal"));
    }
}
