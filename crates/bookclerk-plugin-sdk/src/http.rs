//! Native guest HTTP through the workerd socket proxy.
//!
//! When [`crate::SOCKET_PROXY_ENV`] is unset (crate tests, host-owned D1),
//! this module wraps [`reqwest::Client`] over ambient TCP. When the proxy
//! is set, every request is `CONNECT` + rustls over the Unix or Windows
//! named-pipe proxy — nested `NetPolicy::Deny` guests must not call
//! `socket(AF_INET)`. When [`crate::NESTED_NATIVE_JAIL_ENV`] is `1` without a
//! proxy, construction fails closed rather than falling back to ambient TCP.
//!
//! While the host sets [`crate::USER_AGENT_ENV`], every request hop carries
//! the host's `User-Agent` unless its host is one the operator approved in
//! [`crate::OWN_USER_AGENT_HOSTS_ENV`] and the guest set its own agent.
//!
//! Fetch domain grants do **not** imply TCP. Native manifests must declare
//! `capabilities.network.tcp` (or rely on a host overlay) for each
//! `host:port` this client dials.

#![allow(clippy::missing_docs_in_private_items)]

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use cookie_store::CookieStore;
use futures::Stream;
use http_body::Body;
use http_body_util::{BodyExt, Full};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio_rustls::client::TlsStream;
use url::Url;

use crate::error::{Result, SdkError};
use crate::net::{
    connect, nested_native_jail_requested, ConnectOptions, SecureTransport, SocketAddress,
    NESTED_NATIVE_JAIL_ENV, OWN_USER_AGENT_HOSTS_ENV, SOCKET_PROXY_ENV, USER_AGENT_ENV,
};
use bookclerk_plugin_manifest::{normalize_tcp_host, EgressPolicy};

pub use http::header;

pub mod content_coding;
pub use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};

/// Errors from [`Client`] / [`RequestBuilder`].
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct Error {
    /// What went wrong, for logs.
    message: String,
    /// The status the server answered, when that is what failed.
    status: Option<StatusCode>,
}

impl Error {
    fn new(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            status: None,
        }
    }

    /// The HTTP status the server answered, when the request failed because
    /// of it ([`Response::error_for_status`]); `None` for any other failure.
    #[must_use]
    pub fn status(&self) -> Option<StatusCode> {
        self.status
    }

    /// True when the message looks like a timeout (retry hint).
    #[must_use]
    pub fn is_timeout(&self) -> bool {
        self.message.to_ascii_lowercase().contains("timeout")
    }

    /// True when the message looks like a connect/DNS failure (retry hint).
    #[must_use]
    pub fn is_connect(&self) -> bool {
        let s = self.message.to_ascii_lowercase();
        s.contains("connect") || s.contains("dns") || s.contains("resolve")
    }

    /// True when the error is a transport-class failure worth retrying.
    #[must_use]
    pub fn is_request(&self) -> bool {
        self.is_timeout() || self.is_connect() || {
            let s = self.message.to_ascii_lowercase();
            s.contains("reset") || s.contains("broken pipe") || s.contains("connection")
        }
    }
}

impl From<SdkError> for Error {
    fn from(err: SdkError) -> Self {
        Self::new(err.to_string())
    }
}

impl From<reqwest::Error> for Error {
    fn from(err: reqwest::Error) -> Self {
        Self {
            message: err.to_string(),
            status: err.status(),
        }
    }
}

impl From<url::ParseError> for Error {
    fn from(err: url::ParseError) -> Self {
        Self::new(format!("url: {err}"))
    }
}

/// Result alias for guest HTTP.
pub type HttpResult<T> = std::result::Result<T, Error>;

/// Shared cookie jar (reqwest path + proxied `cookie_store`).
#[derive(Clone)]
pub struct CookieJar {
    reqwest: Arc<reqwest::cookie::Jar>,
    store: Arc<Mutex<CookieStore>>,
}

impl CookieJar {
    /// Empty jar shared across clients in one guest process.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            reqwest: Arc::new(reqwest::cookie::Jar::default()),
            store: Arc::new(Mutex::new(CookieStore::default())),
        })
    }

    /// Seeds a `Set-Cookie` line (Amazon login init cookies).
    pub fn add_cookie_str(&self, cookie: &str, url: &Url) {
        self.reqwest.add_cookie_str(cookie, url);
        let mut store = self
            .store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = store.parse(cookie, url);
    }
}

impl Default for CookieJar {
    fn default() -> Self {
        Self {
            reqwest: Arc::new(reqwest::cookie::Jar::default()),
            store: Arc::new(Mutex::new(CookieStore::default())),
        }
    }
}

/// Redirect follow policy (reqwest-compatible names).
pub mod redirect {
    /// How many hops to follow after the initial request.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Policy {
        /// Do not follow `Location`.
        None,
        /// Follow at most `n` hops.
        Limited(usize),
        /// Follow at most 10 hops, but stop when the current URL's query
        /// contains `needle` (OAuth `authorization_code` capture — do not
        /// follow the post-maplanding hop that would drop the code).
        StopOnQueryContains(&'static str),
    }

    impl Policy {
        /// [`Policy::None`].
        #[must_use]
        pub fn none() -> Self {
            Self::None
        }

        /// [`Policy::Limited`].
        #[must_use]
        pub fn limited(max: usize) -> Self {
            Self::Limited(max)
        }
    }

    impl Default for Policy {
        fn default() -> Self {
            Self::Limited(10)
        }
    }
}

/// Builder for [`Client`].
#[derive(Clone)]
pub struct ClientBuilder {
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
    user_agent: Option<String>,
    cookies: Option<Arc<CookieJar>>,
    cookie_store: bool,
    redirect: redirect::Policy,
    default_headers: HeaderMap,
    disable_compression: bool,
}

impl Default for ClientBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientBuilder {
    /// Empty builder (10-hop redirects, no cookies).
    #[must_use]
    pub fn new() -> Self {
        Self {
            timeout: None,
            connect_timeout: None,
            user_agent: None,
            cookies: None,
            cookie_store: false,
            redirect: redirect::Policy::default(),
            default_headers: HeaderMap::new(),
            disable_compression: false,
        }
    }

    /// Overall request timeout (connect + headers + body).
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// CONNECT / TCP timeout (ambient reqwest path).
    #[must_use]
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = Some(timeout);
        self
    }

    /// Alias for [`Self::timeout`] (audible-rs `read_timeout`).
    #[must_use]
    pub fn read_timeout(self, timeout: Duration) -> Self {
        self.timeout(timeout)
    }

    /// Default `User-Agent`.
    #[must_use]
    pub fn user_agent(mut self, value: impl Into<String>) -> Self {
        self.user_agent = Some(value.into());
        self
    }

    /// Enable reqwest / proxied cookie jars (separate stores; one process is
    /// either proxied or ambient).
    #[must_use]
    pub fn cookie_store(mut self, enable: bool) -> Self {
        self.cookie_store = enable;
        self
    }

    /// Shared jar for Magento-style login + follow-up clients.
    #[must_use]
    pub fn cookie_provider(mut self, jar: Arc<CookieJar>) -> Self {
        self.cookies = Some(jar);
        self
    }

    /// Redirect policy.
    #[must_use]
    pub fn redirect(mut self, policy: redirect::Policy) -> Self {
        self.redirect = policy;
        self
    }

    /// Default headers merged into every request (request wins on conflict).
    #[must_use]
    pub fn default_headers(mut self, headers: HeaderMap) -> Self {
        self.default_headers = headers;
        self
    }

    /// Do not advertise gzip/br/deflate (CloudFront CENC URLs 403 on those),
    /// and hand back a compressed answer as the origin sent it.
    ///
    /// Without it, every request that sets no `Accept-Encoding` of its own
    /// offers `gzip, deflate, br`, and an answer in one of those codings is
    /// decoded as it streams in, its `Content-Encoding` and
    /// `Content-Length` removed (on the socket-proxy path, as reqwest does
    /// on the ambient one).
    #[must_use]
    pub fn no_gzip(mut self) -> Self {
        self.disable_compression = true;
        self
    }

    /// See [`Self::no_gzip`].
    #[must_use]
    pub fn no_brotli(self) -> Self {
        self.no_gzip()
    }

    /// See [`Self::no_gzip`].
    #[must_use]
    pub fn no_deflate(self) -> Self {
        self.no_gzip()
    }

    /// Builds the client.
    ///
    /// # Errors
    ///
    /// Returns when nested Deny is set without a socket proxy, when the
    /// ambient reqwest client cannot be constructed, or when the proxied
    /// rustls config fails.
    pub fn build(self) -> HttpResult<Client> {
        Client::from_builder(self)
    }
}

/// HTTP client: ambient reqwest, or CONNECT+rustls through the socket proxy.
#[derive(Clone)]
pub struct Client {
    inner: Inner,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.inner {
            Inner::Direct(..) => "direct",
            #[cfg(any(unix, windows))]
            Inner::Proxied(_) => "proxied",
        };
        f.debug_struct("Client").field("mode", &kind).finish()
    }
}

#[derive(Clone)]
enum Inner {
    /// Ambient reqwest client, with the guest's client-level `User-Agent`
    /// (from `default_headers` or [`ClientBuilder::user_agent`]) kept apart
    /// so the host agent rule can see it.
    Direct(reqwest::Client, Option<String>),
    #[cfg(any(unix, windows))]
    Proxied(Box<ProxiedClient>),
}

#[cfg(any(unix, windows))]
#[derive(Clone)]
struct ProxiedClient {
    hyper: hyper_util::client::legacy::Client<SocketProxyConnector, Full<Bytes>>,
    timeout: Option<Duration>,
    user_agent: Option<String>,
    cookies: Option<Arc<CookieJar>>,
    redirect: redirect::Policy,
    default_headers: HeaderMap,
    /// Whether requests offer `gzip, deflate, br` and answers in those
    /// codings are decoded (off after [`ClientBuilder::no_gzip`]).
    decompress: bool,
}

/// Something [`Client::get`] / [`Client::request`] can target.
pub trait IntoUrlArg {
    /// Owned URL string.
    fn into_url_arg(self) -> String;
}

impl IntoUrlArg for String {
    fn into_url_arg(self) -> String {
        self
    }
}

impl IntoUrlArg for &String {
    fn into_url_arg(self) -> String {
        self.clone()
    }
}

impl IntoUrlArg for &str {
    fn into_url_arg(self) -> String {
        self.to_owned()
    }
}

impl IntoUrlArg for Url {
    fn into_url_arg(self) -> String {
        self.into()
    }
}

impl IntoUrlArg for &Url {
    fn into_url_arg(self) -> String {
        self.as_str().to_owned()
    }
}

/// The environment a shared default [`Client`] was built for: whether
/// requests dial through the host's socket proxy and whether the nested
/// jail forbids ambient TCP. Both are fixed for a guest's life; a change
/// (only tests make one) builds a fresh default client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DefaultClientMode {
    /// [`crate::SOCKET_PROXY_ENV`] is set.
    socket_proxy: bool,
    /// The nested native jail is requested.
    nested_jail: bool,
}

impl DefaultClientMode {
    /// The mode the process is in now.
    fn current() -> Self {
        Self {
            socket_proxy: use_socket_proxy(),
            nested_jail: nested_native_jail_requested(),
        }
    }
}

impl Client {
    /// Default client (ambient or proxied from env).
    ///
    /// # Panics
    ///
    /// Panics when [`crate::SOCKET_PROXY_ENV`] or nested Deny is in force and
    /// the proxied client cannot be built. Does not fall back to ambient TCP.
    /// Ambient reqwest construction failure without those env vars also panics
    /// only if the last-resort `reqwest::Client::new` cannot be created.
    ///
    /// Every call in one plugin process hands out a clone of the same
    /// client, so its requests share one connection pool and reuse TLS
    /// connections instead of handshaking per call. That client holds no
    /// cookie jar and no default headers, so sharing it carries nothing
    /// from one request (or account) to the next; a client that needs
    /// cookies or its own headers is built with [`Client::builder`] and
    /// keeps its own pool. The sharing never crosses processes, so it never
    /// crosses a plugin's sandbox.
    #[must_use]
    pub fn new() -> Self {
        static SHARED: Mutex<Option<(DefaultClientMode, Client)>> = Mutex::new(None);
        let mode = DefaultClientMode::current();
        let mut shared = SHARED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((built_for, client)) = shared.as_ref() {
            if *built_for == mode {
                return client.clone();
            }
        }
        let client = Self::build_default();
        *shared = Some((mode, client.clone()));
        client
    }

    /// Builds the default client [`Client::new`] shares.
    ///
    /// # Panics
    ///
    /// As [`Client::new`].
    fn build_default() -> Self {
        match Self::builder().build() {
            Ok(client) => client,
            Err(err) if use_socket_proxy() || nested_native_jail_requested() => {
                panic!("HTTP client failed under nested Deny / SOCKET_PROXY: {err}");
            }
            Err(_) => Self {
                inner: Inner::Direct(reqwest::Client::new(), None),
            },
        }
    }

    /// Builder.
    #[must_use]
    pub fn builder() -> ClientBuilder {
        ClientBuilder::new()
    }

    /// # Errors
    ///
    /// Returns when nested Deny is set without [`crate::SOCKET_PROXY_ENV`],
    /// when the ambient reqwest builder fails, or when the proxied rustls
    /// config fails.
    fn from_builder(builder: ClientBuilder) -> HttpResult<Self> {
        if !use_socket_proxy() {
            if nested_native_jail_requested() {
                return Err(Error::new(format!(
                    "{SOCKET_PROXY_ENV} is required when {NESTED_NATIVE_JAIL_ENV}=1; \
                     nested Deny forbids ambient TCP"
                )));
            }
            return Ok(Self {
                inner: Inner::Direct(direct_reqwest(&builder)?, client_user_agent(&builder)),
            });
        }
        #[cfg(any(unix, windows))]
        {
            let connector = SocketProxyConnector {
                tls: rustls_client_config()?,
            };
            let hyper =
                hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                    .build(connector);
            let cookies = if builder.cookie_store {
                Some(match builder.cookies {
                    Some(jar) => jar,
                    None => CookieJar::new(),
                })
            } else {
                builder.cookies
            };
            Ok(Self {
                inner: Inner::Proxied(Box::new(ProxiedClient {
                    hyper,
                    timeout: builder.timeout.or(builder.connect_timeout),
                    user_agent: builder.user_agent,
                    cookies,
                    redirect: builder.redirect,
                    default_headers: builder.default_headers,
                    decompress: !builder.disable_compression,
                })),
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(Self {
                inner: Inner::Direct(direct_reqwest(&builder)?, client_user_agent(&builder)),
            })
        }
    }

    /// `GET`.
    #[must_use]
    pub fn get(&self, url: impl IntoUrlArg) -> RequestBuilder {
        self.request(Method::GET, url)
    }

    /// `POST`.
    #[must_use]
    pub fn post(&self, url: impl IntoUrlArg) -> RequestBuilder {
        self.request(Method::POST, url)
    }

    /// `PUT`.
    #[must_use]
    pub fn put(&self, url: impl IntoUrlArg) -> RequestBuilder {
        self.request(Method::PUT, url)
    }

    /// `DELETE`.
    #[must_use]
    pub fn delete(&self, url: impl IntoUrlArg) -> RequestBuilder {
        self.request(Method::DELETE, url)
    }

    /// Arbitrary method.
    #[must_use]
    pub fn request(&self, method: Method, url: impl IntoUrlArg) -> RequestBuilder {
        RequestBuilder {
            client: self.clone(),
            method,
            url: url.into_url_arg(),
            headers: HeaderMap::new(),
            body: Vec::new(),
            query: Vec::new(),
            timeout: None,
        }
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

/// In-flight request.
pub struct RequestBuilder {
    client: Client,
    method: Method,
    url: String,
    headers: HeaderMap,
    body: Vec<u8>,
    query: Vec<(String, String)>,
    timeout: Option<Duration>,
}

impl RequestBuilder {
    /// Extra header.
    #[must_use]
    pub fn header<K, V>(mut self, key: K, value: V) -> Self
    where
        HeaderName: TryFrom<K>,
        HeaderValue: TryFrom<V>,
    {
        let Ok(k) = HeaderName::try_from(key) else {
            return self;
        };
        let Ok(v) = HeaderValue::try_from(value) else {
            return self;
        };
        self.headers.insert(k, v);
        self
    }

    /// Merge headers (existing keys on `self` win).
    #[must_use]
    pub fn headers(mut self, headers: HeaderMap) -> Self {
        for (k, v) in headers {
            if let Some(k) = k {
                self.headers.entry(k).or_insert(v);
            }
        }
        self
    }

    /// `Authorization: Bearer`.
    #[must_use]
    pub fn bearer_auth(self, token: impl AsRef<str>) -> Self {
        self.header(header::AUTHORIZATION, format!("Bearer {}", token.as_ref()))
    }

    /// JSON body + `Content-Type`.
    #[must_use]
    pub fn json<T: Serialize>(mut self, value: &T) -> Self {
        match serde_json::to_vec(value) {
            Ok(bytes) => {
                self.body = bytes;
                self.headers
                    .entry(header::CONTENT_TYPE)
                    .or_insert(HeaderValue::from_static("application/json"));
            }
            Err(_) => self.body.clear(),
        }
        self
    }

    /// `application/x-www-form-urlencoded`.
    #[must_use]
    pub fn form<T: Serialize>(mut self, value: &T) -> Self {
        match serde_urlencoded::to_string(value) {
            Ok(s) => {
                self.body = s.into_bytes();
                self.headers
                    .entry(header::CONTENT_TYPE)
                    .or_insert(HeaderValue::from_static(
                        "application/x-www-form-urlencoded",
                    ));
            }
            Err(_) => self.body.clear(),
        }
        self
    }

    /// Raw body bytes.
    #[must_use]
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// Query string pairs (serde_urlencoded).
    ///
    /// Values are decoded after `serde_urlencoded` so the URL encoder emits
    /// them once (reqwest-compatible). Storing the encoded form would turn
    /// `,` into `%252C` and Audible catalog search into HTTP 400.
    #[must_use]
    pub fn query<T: Serialize>(mut self, query: &T) -> Self {
        if let Ok(s) = serde_urlencoded::to_string(query) {
            for (k, v) in url::form_urlencoded::parse(s.as_bytes()) {
                self.query.push((k.into_owned(), v.into_owned()));
            }
        }
        self
    }

    /// Per-request timeout override.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Dispatch.
    ///
    /// # Errors
    ///
    /// Returns when the URL is invalid, CONNECT/TLS fails, or the origin errors.
    pub async fn send(self) -> HttpResult<Response> {
        let inner = self.client.inner.clone();
        match inner {
            Inner::Direct(http, agent) => self.send_direct(http, agent).await,
            #[cfg(any(unix, windows))]
            Inner::Proxied(proxy) => self.send_proxied(*proxy).await,
        }
    }

    /// # Errors
    ///
    /// Returns when the URL is invalid or the ambient HTTP request fails.
    async fn send_direct(
        self,
        http: reqwest::Client,
        client_agent: Option<String>,
    ) -> HttpResult<Response> {
        self.send_direct_with(http, client_agent.as_deref(), host_user_agent_rule())
            .await
    }

    /// [`Self::send_direct`] under an explicit user-agent `rule`.
    ///
    /// # Errors
    ///
    /// Returns when the URL is invalid or the ambient HTTP request fails.
    async fn send_direct_with(
        self,
        http: reqwest::Client,
        client_agent: Option<&str>,
        rule: Option<&EgressPolicy>,
    ) -> HttpResult<Response> {
        let mut url = Url::parse(&self.url)?;
        append_query(&mut url, &self.query);
        let mut req = http.request(reqwest_method(&self.method), url.as_str());
        for (k, v) in &self.headers {
            req = req.header(k.as_str(), v.as_bytes());
        }
        if !self.body.is_empty() {
            req = req.body(self.body);
        }
        if let Some(timeout) = self.timeout {
            req = req.timeout(timeout);
        }
        if rule.is_some() {
            // reqwest follows redirects itself and reuses this hop's agent, so
            // the per-hop rule holds on the socket-proxy path only. Jailed
            // guests always take that path; this one is ambient and
            // diagnostic. The request's own agent wins over the client's, as
            // reqwest itself would merge them.
            let mut built = req.build()?;
            let requested = built
                .headers()
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
                .or_else(|| client_agent.map(str::to_string));
            let url = built.url().clone();
            apply_user_agent(rule, &url, requested.as_deref(), built.headers_mut());
            let resp = http.execute(built).await?;
            return Ok(Response {
                status: reqwest_status(resp.status()),
                headers: reqwest_headers(resp.headers()),
                url: resp.url().clone(),
                inner: ResponseInner::Direct(resp),
            });
        }
        let resp = req.send().await?;
        Ok(Response {
            status: reqwest_status(resp.status()),
            headers: reqwest_headers(resp.headers()),
            url: resp.url().clone(),
            inner: ResponseInner::Direct(resp),
        })
    }

    #[cfg(any(unix, windows))]
    /// # Errors
    ///
    /// Returns on CONNECT/TLS failure, timeout, or when the origin errors.
    async fn send_proxied(self, proxy: ProxiedClient) -> HttpResult<Response> {
        let timeout = self.timeout.or(proxy.timeout);
        let fut = self.send_proxied_inner(proxy);
        match timeout {
            Some(t) => tokio::time::timeout(t, fut)
                .await
                .map_err(|_| Error::new("http timeout"))?,
            None => fut.await,
        }
    }

    #[cfg(any(unix, windows))]
    /// # Errors
    ///
    /// Returns when CONNECT, TLS, or an origin hop fails, or redirects exceed the policy.
    async fn send_proxied_inner(self, proxy: ProxiedClient) -> HttpResult<Response> {
        let mut url = Url::parse(&self.url)?;
        append_query(&mut url, &self.query);
        let mut method = self.method.clone();
        let mut body = self.body;
        let mut headers = proxy.default_headers.clone();
        for (k, v) in self.headers {
            if let Some(k) = k {
                headers.insert(k, v);
            }
        }
        if proxy.decompress {
            headers
                .entry(header::ACCEPT_ENCODING)
                .or_insert(HeaderValue::from_static(content_coding::ACCEPT_ENCODING));
        }
        if let Some(ua) = &proxy.user_agent {
            headers.entry(header::USER_AGENT).or_insert_with(|| {
                HeaderValue::from_str(ua).unwrap_or(HeaderValue::from_static("bookclerk-plugin"))
            });
        }
        let max_hops = match proxy.redirect {
            redirect::Policy::None => 0,
            redirect::Policy::Limited(n) => n,
            redirect::Policy::StopOnQueryContains(_) => 10,
        };
        let requested_user_agent = headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let mut hop = 0_usize;
        loop {
            apply_user_agent(
                host_user_agent_rule(),
                &url,
                requested_user_agent.as_deref(),
                &mut headers,
            );
            apply_cookies(&proxy.cookies, &url, &mut headers);
            let resp = proxy_once(
                &proxy.hyper,
                &method,
                &url,
                &headers,
                body.clone(),
                proxy.decompress,
            )
            .await?;
            store_cookies(&proxy.cookies, &url, &resp.headers);
            if let redirect::Policy::StopOnQueryContains(needle) = proxy.redirect {
                if url.query().is_some_and(|q| q.contains(needle)) {
                    return Ok(resp);
                }
            }
            if hop < max_hops {
                if let Some(loc) = redirect_location(&url, &resp.headers, resp.status) {
                    hop += 1;
                    if redirect_to_get(resp.status, &method) {
                        method = Method::GET;
                        body.clear();
                    }
                    // Match workerd egress.js: strip Fetch credentials across origins.
                    if loc.origin() != url.origin() {
                        headers.remove(header::AUTHORIZATION);
                        headers.remove(header::COOKIE);
                        headers.remove(header::PROXY_AUTHORIZATION);
                        headers.remove("cookie2");
                    }
                    url = loc;
                    continue;
                }
            }
            return Ok(resp);
        }
    }
}

/// Origin response.
pub struct Response {
    status: StatusCode,
    headers: HeaderMap,
    url: Url,
    inner: ResponseInner,
}

enum ResponseInner {
    Direct(reqwest::Response),
    #[cfg(any(unix, windows))]
    Proxied(ProxiedBody),
}

/// A socket-proxy response body, decoded as it arrives when the origin
/// compressed it in a coding [`content_coding::Decoder`] handles.
#[cfg(any(unix, windows))]
struct ProxiedBody {
    incoming: hyper::body::Incoming,
    /// Boxed: the flate2 decoders keep their whole state inline.
    decoder: Option<Box<content_coding::Decoder>>,
    /// Set once the body has ended (and the decoder has been finished).
    done: bool,
}

#[cfg(any(unix, windows))]
impl ProxiedBody {
    /// The next non-empty chunk of the (decoded) body.
    ///
    /// # Errors
    ///
    /// Returns on an I/O failure or a body that is not valid for its coding.
    fn poll_chunk(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<HttpResult<Bytes>>> {
        use std::task::Poll;
        loop {
            if self.done {
                return Poll::Ready(None);
            }
            match std::pin::Pin::new(&mut self.incoming).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Err(err))) => {
                    self.done = true;
                    return Poll::Ready(Some(Err(Error::new(err.to_string()))));
                }
                Poll::Ready(Some(Ok(frame))) => {
                    let Ok(data) = frame.into_data() else {
                        continue;
                    };
                    let out = match &mut self.decoder {
                        None => data,
                        Some(decoder) => match decoder.feed(&data) {
                            Ok(out) => out,
                            Err(err) => {
                                self.done = true;
                                return Poll::Ready(Some(Err(decode_error(&err))));
                            }
                        },
                    };
                    if !out.is_empty() {
                        return Poll::Ready(Some(Ok(out)));
                    }
                }
                Poll::Ready(None) => {
                    self.done = true;
                    let Some(decoder) = &mut self.decoder else {
                        return Poll::Ready(None);
                    };
                    return match decoder.finish() {
                        Ok(out) if out.is_empty() => Poll::Ready(None),
                        Ok(out) => Poll::Ready(Some(Ok(out))),
                        Err(err) => Poll::Ready(Some(Err(decode_error(&err)))),
                    };
                }
            }
        }
    }

    /// [`Self::poll_chunk`] as a future.
    ///
    /// # Errors
    ///
    /// See [`Self::poll_chunk`].
    async fn chunk(&mut self) -> HttpResult<Option<Bytes>> {
        std::future::poll_fn(|cx| self.poll_chunk(cx))
            .await
            .transpose()
    }

    /// The whole (decoded) body.
    ///
    /// # Errors
    ///
    /// See [`Self::poll_chunk`].
    async fn collect(mut self) -> HttpResult<Bytes> {
        if self.decoder.is_none() {
            return collect_incoming(self.incoming).await;
        }
        let mut out = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            out.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(out))
    }
}

/// The error for a compressed body that does not decode.
#[cfg(any(unix, windows))]
fn decode_error(err: &std::io::Error) -> Error {
    Error::new(format!("response body does not decode: {err}"))
}

impl Response {
    /// HTTP status.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Response headers (after cookie extraction on the proxied path).
    #[must_use]
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Final URL after redirects.
    #[must_use]
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// `Content-Length` when the origin sent a valid header.
    #[must_use]
    pub fn content_length(&self) -> Option<u64> {
        self.headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok())
    }

    /// Fail on 4xx/5xx.
    ///
    /// # Errors
    ///
    /// Returns when the status is a client or server error.
    pub fn error_for_status(self) -> HttpResult<Self> {
        if self.status.is_client_error() || self.status.is_server_error() {
            return Err(Error {
                message: format!("HTTP {} for {}", self.status, self.url),
                status: Some(self.status),
            });
        }
        Ok(self)
    }

    /// Entire body.
    ///
    /// # Errors
    ///
    /// Returns on I/O or decode failure.
    pub async fn bytes(self) -> HttpResult<Bytes> {
        match self.inner {
            ResponseInner::Direct(resp) => Ok(resp.bytes().await?),
            #[cfg(any(unix, windows))]
            ResponseInner::Proxied(body) => body.collect().await,
        }
    }

    /// UTF-8 body (lossy).
    ///
    /// # Errors
    ///
    /// Returns on I/O failure.
    pub async fn text(self) -> HttpResult<String> {
        let bytes = self.bytes().await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// JSON body.
    ///
    /// # Errors
    ///
    /// Returns on I/O or JSON decode failure.
    pub async fn json<T: DeserializeOwned>(self) -> HttpResult<T> {
        let bytes = self.bytes().await?;
        serde_json::from_slice(&bytes).map_err(|err| Error::new(format!("json: {err}")))
    }

    /// Next body chunk (download loops).
    ///
    /// # Errors
    ///
    /// Returns on I/O failure.
    pub async fn chunk(&mut self) -> HttpResult<Option<Bytes>> {
        match &mut self.inner {
            ResponseInner::Direct(resp) => Ok(resp.chunk().await?),
            #[cfg(any(unix, windows))]
            ResponseInner::Proxied(body) => body.chunk().await,
        }
    }

    /// Streaming body (audible-rs / throttled downloads).
    #[must_use]
    pub fn bytes_stream(self) -> ByteStream {
        match self.inner {
            ResponseInner::Direct(resp) => ByteStream {
                inner: ByteStreamInner::Direct(Box::pin(resp.bytes_stream())),
            },
            #[cfg(any(unix, windows))]
            ResponseInner::Proxied(body) => ByteStream {
                inner: ByteStreamInner::Proxied(body),
            },
        }
    }
}

/// [`Stream`] of body chunks from [`Response::bytes_stream`].
pub struct ByteStream {
    inner: ByteStreamInner,
}

enum ByteStreamInner {
    Direct(std::pin::Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>),
    #[cfg(any(unix, windows))]
    Proxied(ProxiedBody),
}

impl Stream for ByteStream {
    type Item = HttpResult<Bytes>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match &mut this.inner {
            ByteStreamInner::Direct(stream) => match stream.as_mut().poll_next(cx) {
                std::task::Poll::Ready(Some(Ok(b))) => std::task::Poll::Ready(Some(Ok(b))),
                std::task::Poll::Ready(Some(Err(err))) => {
                    std::task::Poll::Ready(Some(Err(err.into())))
                }
                std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
                std::task::Poll::Pending => std::task::Poll::Pending,
            },
            #[cfg(any(unix, windows))]
            ByteStreamInner::Proxied(body) => body.poll_chunk(cx),
        }
    }
}

/// CONNECT then rustls to `address` (HTTPS origins).
///
/// # Errors
///
/// Returns when the proxy is missing, CONNECT is denied, or TLS fails.
#[cfg(any(unix, windows))]
pub async fn connect_tls(address: SocketAddress) -> Result<TlsStream<crate::net::ProxyStream>> {
    let hostname = address.hostname.clone();
    wrap_tls(
        &hostname,
        connect(
            address,
            ConnectOptions {
                secure_transport: SecureTransport::Off,
                allow_half_open: false,
            },
        )
        .await?
        .into_stream(),
    )
    .await
}

/// Upgrades a stream to TLS for a protocol that is not HTTP: SMTP after
/// `STARTTLS` or on an implicit-TLS port, IMAP, LDAP and the like.
///
/// Pass the stream from [`crate::net::PluginSocket::into_stream`] (after a
/// `connect` with [`SecureTransport::StartTls`] once the server agreed to
/// the upgrade, or straight away for TLS from the first byte). The server's
/// certificate is verified for `hostname` against Mozilla's root
/// certificates, as for HTTPS, and no ALPN protocol is offered.
///
/// # Errors
///
/// Returns when `hostname` is not a valid TLS server name or the handshake
/// fails (including a certificate that does not verify).
pub async fn start_tls<S>(hostname: &str, stream: S) -> Result<TlsStream<S>>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    static CELL: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let config = cached_client_config(&CELL, Vec::new())?;
    let server_name = rustls::pki_types::ServerName::try_from(hostname.to_string())
        .map_err(|err| SdkError::message(format!("tls server name `{hostname}`: {err}")))?;
    tokio_rustls::TlsConnector::from(config)
        .connect(server_name, stream)
        .await
        .map_err(|err| SdkError::message(format!("tls handshake {hostname}: {err}")))
}

/// The host's user-agent rule, read once from [`USER_AGENT_ENV`] and
/// [`OWN_USER_AGENT_HOSTS_ENV`]; `None` when the host did not set it (crate
/// tests, host-owned clients), which leaves agents as the caller set them.
fn host_user_agent_rule() -> Option<&'static EgressPolicy> {
    static RULE: OnceLock<Option<EgressPolicy>> = OnceLock::new();
    RULE.get_or_init(|| {
        let agent = std::env::var(USER_AGENT_ENV).ok()?;
        let hosts = std::env::var(OWN_USER_AGENT_HOSTS_ENV).unwrap_or_default();
        Some(user_agent_rule(&agent, &hosts))
    })
    .as_ref()
}

/// Builds the user-agent rule from the two environment values.
///
/// # Arguments
///
/// * `agent` - The host's agent; blank falls back to the SDK build's own.
/// * `hosts` - Comma-separated own-agent hosts; invalid entries and `*` are
///   dropped (fail closed: those hosts get the host's agent).
fn user_agent_rule(agent: &str, hosts: &str) -> EgressPolicy {
    let mut rule = EgressPolicy::deny();
    let agent = agent.trim();
    rule.user_agent = (!agent.is_empty()).then(|| agent.to_string());
    rule.own_user_agent_hosts = hosts.split(',').filter_map(normalize_tcp_host).collect();
    rule
}

/// Sets the `User-Agent` for one request hop under the host's rule.
///
/// # Arguments
///
/// * `rule` - The host's rule; `None` leaves `headers` untouched.
/// * `url` - This hop's URL; its host decides whether `requested` is kept.
/// * `requested` - The agent the guest set before the first hop.
/// * `headers` - Outgoing headers, updated in place.
fn apply_user_agent(
    rule: Option<&EgressPolicy>,
    url: &Url,
    requested: Option<&str>,
    headers: &mut HeaderMap,
) {
    let Some(rule) = rule else {
        return;
    };
    let host = url.host_str().unwrap_or_default();
    let agent = rule.user_agent_for(host, requested);
    // A host agent that is not a valid header value falls back to this
    // build's own, which always is.
    let value = HeaderValue::from_str(&agent)
        .or_else(|_| HeaderValue::from_str(&bookclerk_plugin_manifest::host_user_agent()));
    if let Ok(value) = value {
        headers.insert(header::USER_AGENT, value);
    }
}

fn use_socket_proxy() -> bool {
    #[cfg(any(unix, windows))]
    {
        std::env::var_os(SOCKET_PROXY_ENV).is_some()
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// The guest's client-level `User-Agent`, merged as the proxied path merges it.
///
/// # Arguments
///
/// * `builder` - Client options the guest chose.
///
/// # Returns
///
/// The agent from `default_headers`, else [`ClientBuilder::user_agent`], else
/// `None`.
fn client_user_agent(builder: &ClientBuilder) -> Option<String> {
    builder
        .default_headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| builder.user_agent.clone())
}

/// # Errors
///
/// Returns when the reqwest builder rejects the requested options.
fn direct_reqwest(builder: &ClientBuilder) -> HttpResult<reqwest::Client> {
    let mut b = reqwest::Client::builder();
    if let Some(t) = builder.timeout {
        b = b.timeout(t);
    }
    if let Some(t) = builder.connect_timeout {
        b = b.connect_timeout(t);
    }
    if let Some(ua) = &builder.user_agent {
        b = b.user_agent(ua);
    }
    if let Some(jar) = &builder.cookies {
        b = b.cookie_provider(jar.reqwest.clone());
    } else if builder.cookie_store {
        b = b.cookie_store(true);
    }
    b = match builder.redirect {
        redirect::Policy::None => b.redirect(reqwest::redirect::Policy::none()),
        redirect::Policy::Limited(n) => b.redirect(reqwest::redirect::Policy::limited(n)),
        redirect::Policy::StopOnQueryContains(needle) => {
            b.redirect(reqwest::redirect::Policy::custom(move |attempt| {
                let code_seen = attempt
                    .previous()
                    .iter()
                    .any(|url| url.query().is_some_and(|q| q.contains(needle)));
                if code_seen {
                    attempt.stop()
                } else if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else {
                    attempt.follow()
                }
            }))
        }
    };
    if builder.disable_compression {
        b = b.no_gzip().no_brotli().no_deflate();
    }
    if !builder.default_headers.is_empty() {
        b = b.default_headers(builder.default_headers.clone());
    }
    Ok(b.build()?)
}

fn append_query(url: &mut Url, query: &[(String, String)]) {
    if query.is_empty() {
        return;
    }
    let mut pairs = url.query_pairs_mut();
    for (k, v) in query {
        pairs.append_pair(k, v);
    }
}

fn reqwest_method(method: &Method) -> reqwest::Method {
    reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::GET)
}

fn reqwest_status(status: reqwest::StatusCode) -> StatusCode {
    StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

fn reqwest_headers(headers: &reqwest::header::HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (k, v) in headers {
        if let Ok(v) = HeaderValue::from_bytes(v.as_bytes()) {
            out.append(k.clone(), v);
        }
    }
    out
}

#[cfg(any(unix, windows))]
/// # Errors
///
/// Returns when the proxied response body cannot be collected.
async fn collect_incoming(incoming: hyper::body::Incoming) -> HttpResult<Bytes> {
    let collected = incoming
        .collect()
        .await
        .map_err(|err| Error::new(err.to_string()))?;
    Ok(collected.to_bytes())
}

#[cfg(any(unix, windows))]
fn apply_cookies(jar: &Option<Arc<CookieJar>>, url: &Url, headers: &mut HeaderMap) {
    let Some(jar) = jar else {
        return;
    };
    let store = jar
        .store
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cookie = store
        .get_request_values(url)
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    if cookie.is_empty() {
        // Clear a prior hop's Cookie so an empty jar for this origin cannot
        // leave stale credentials on the next request.
        headers.remove(header::COOKIE);
        return;
    }
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        headers.insert(header::COOKIE, v);
    }
}

#[cfg(any(unix, windows))]
fn store_cookies(jar: &Option<Arc<CookieJar>>, url: &Url, headers: &HeaderMap) {
    let Some(jar) = jar else {
        return;
    };
    let mut store = jar
        .store
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for val in headers.get_all(header::SET_COOKIE) {
        let Ok(s) = val.to_str() else {
            continue;
        };
        let _ = store.parse(s, url);
    }
}

#[cfg(any(unix, windows))]
fn redirect_to_get(status: StatusCode, method: &Method) -> bool {
    let code = status.as_u16();
    (matches!(code, 301 | 302) && *method == Method::POST)
        || (code == 303 && *method != Method::GET && *method != Method::HEAD)
}

#[cfg(any(unix, windows))]
fn redirect_location(current: &Url, headers: &HeaderMap, status: StatusCode) -> Option<Url> {
    if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let loc = headers.get(header::LOCATION)?.to_str().ok()?;
    current.join(loc).ok()
}

#[cfg(any(unix, windows))]
/// # Errors
///
/// Returns when the request cannot be built or the proxied origin hop fails.
async fn proxy_once(
    hyper: &hyper_util::client::legacy::Client<SocketProxyConnector, Full<Bytes>>,
    method: &Method,
    url: &Url,
    headers: &HeaderMap,
    body: Vec<u8>,
    decompress: bool,
) -> HttpResult<Response> {
    let uri: http::Uri = url
        .as_str()
        .parse()
        .map_err(|err| Error::new(format!("{err}")))?;
    let mut req = http::Request::builder().method(method.clone()).uri(uri);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let req = req
        .body(Full::new(Bytes::from(body)))
        .map_err(|err| Error::new(err.to_string()))?;
    let resp = hyper
        .request(req)
        .await
        .map_err(|err| Error::new(err.to_string()))?;
    let status = resp.status();
    let mut headers = resp.headers().clone();
    // A HEAD answer or a 204/304 has no body to decode.
    let bodiless = *method == Method::HEAD
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED;
    let decoder = if decompress && !bodiless {
        content_coding::Decoder::for_headers(&headers).map(Box::new)
    } else {
        None
    };
    if decoder.is_some() {
        content_coding::strip_encoding_headers(&mut headers);
    }
    Ok(Response {
        status,
        headers,
        url: url.clone(),
        inner: ResponseInner::Proxied(ProxiedBody {
            incoming: resp.into_body(),
            decoder,
            done: false,
        }),
    })
}

#[cfg(any(unix, windows))]
/// # Errors
///
/// Returns when the TLS server name is invalid or the handshake fails.
async fn wrap_tls(
    hostname: &str,
    stream: crate::net::ProxyStream,
) -> Result<TlsStream<crate::net::ProxyStream>> {
    let config = rustls_client_config()?;
    let server_name = rustls::pki_types::ServerName::try_from(hostname.to_string())
        .map_err(|err| SdkError::message(format!("tls server name `{hostname}`: {err}")))?;
    tokio_rustls::TlsConnector::from(config)
        .connect(server_name, stream)
        .await
        .map_err(|err| SdkError::message(format!("tls handshake {hostname}: {err}")))
}

#[cfg(any(unix, windows))]
/// # Errors
///
/// Returns when the rustls client config cannot be built (see
/// [`cached_client_config`]).
fn rustls_client_config() -> Result<Arc<rustls::ClientConfig>> {
    static CELL: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    cached_client_config(&CELL, vec![b"http/1.1".to_vec()])
}

/// Returns the client config cached in `cell`, building it on first use.
///
/// The config verifies servers against Mozilla's root certificates (the
/// `webpki-roots` bundle), uses the aws-lc-rs crypto provider with rustls'
/// safe default protocol versions (TLS 1.2 and 1.3), and offers `alpn` as its
/// ALPN protocols (none when empty). The provider is passed to the builder
/// rather than read from the process default, so a config never depends on
/// which provider another part of the guest installed first.
///
/// # Arguments
///
/// * `cell` - The caller's cache; it holds one config for the guest's life.
/// * `alpn` - ALPN protocol ids, most preferred first.
///
/// # Errors
///
/// Returns when the provider supports none of the default protocol versions,
/// which cannot happen with aws-lc-rs and the `tls12` feature.
fn cached_client_config(
    cell: &OnceLock<Arc<rustls::ClientConfig>>,
    alpn: Vec<Vec<u8>>,
) -> Result<Arc<rustls::ClientConfig>> {
    if let Some(config) = cell.get() {
        return Ok(Arc::clone(config));
    }
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| SdkError::message(format!("tls client config: {err}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn;
    // Two first uses racing build two equal configs; the first one stored wins.
    Ok(Arc::clone(cell.get_or_init(|| Arc::new(config))))
}

#[cfg(any(unix, windows))]
#[derive(Clone)]
struct SocketProxyConnector {
    tls: Arc<rustls::ClientConfig>,
}

#[cfg(any(unix, windows))]
impl tower_service::Service<http::Uri> for SocketProxyConnector {
    type Response = hyper_util::rt::TokioIo<MaybeTls>;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    type Future = std::pin::Pin<
        Box<
            dyn std::future::Future<Output = std::result::Result<Self::Response, Self::Error>>
                + Send,
        >,
    >;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::result::Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, dst: http::Uri) -> Self::Future {
        let tls = Arc::clone(&self.tls);
        Box::pin(async move { connect_uri(dst, tls).await })
    }
}

#[cfg(any(unix, windows))]
/// # Errors
///
/// Returns when CONNECT, TLS, or URI parsing fails.
async fn connect_uri(
    dst: http::Uri,
    tls: Arc<rustls::ClientConfig>,
) -> std::result::Result<hyper_util::rt::TokioIo<MaybeTls>, Box<dyn std::error::Error + Send + Sync>>
{
    let scheme = dst.scheme_str().unwrap_or("http");
    let host = dst
        .host()
        .ok_or_else(|| SdkError::message("http uri missing host"))?
        .to_string();
    let port = dst
        .port_u16()
        .unwrap_or(if scheme == "https" { 443 } else { 80 });
    let stream = connect(
        SocketAddress {
            hostname: host.clone(),
            port,
        },
        ConnectOptions::default(),
    )
    .await?
    .into_stream();
    let io = if scheme == "https" {
        let server_name = rustls::pki_types::ServerName::try_from(host.clone())
            .map_err(|err| SdkError::message(format!("tls server name `{host}`: {err}")))?;
        let tls_stream = tokio_rustls::TlsConnector::from(tls)
            .connect(server_name, stream)
            .await
            .map_err(|err| SdkError::message(format!("tls handshake {host}: {err}")))?;
        MaybeTls::tls(tls_stream)
    } else {
        MaybeTls::plain(stream)
    };
    Ok(hyper_util::rt::TokioIo::new(io))
}

#[cfg(any(unix, windows))]
trait ProxyIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}

#[cfg(any(unix, windows))]
impl<T> ProxyIo for T where T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}

#[cfg(any(unix, windows))]
struct MaybeTls {
    inner: Box<dyn ProxyIo>,
}

#[cfg(any(unix, windows))]
impl MaybeTls {
    fn plain(stream: crate::net::ProxyStream) -> Self {
        Self {
            inner: Box::new(stream),
        }
    }

    fn tls(stream: TlsStream<crate::net::ProxyStream>) -> Self {
        Self {
            inner: Box::new(stream),
        }
    }
}

#[cfg(any(unix, windows))]
impl hyper_util::client::legacy::connect::Connection for MaybeTls {
    fn connected(&self) -> hyper_util::client::legacy::connect::Connected {
        hyper_util::client::legacy::connect::Connected::new()
    }
}

#[cfg(any(unix, windows))]
impl tokio::io::AsyncRead for MaybeTls {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.inner).poll_read(cx, buf)
    }
}

#[cfg(any(unix, windows))]
impl tokio::io::AsyncWrite for MaybeTls {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut *self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.inner).poll_shutdown(cx)
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::missing_panics_doc, clippy::await_holding_lock)]
mod tests {
    use super::*;
    use crate::net::SOCKET_PROXY_ENV_LOCK;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn proxied_http_get_through_fake_connect_proxy() {
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("http.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 1024];
            let n = stream.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("CONNECT example.test:80"), "{req}");
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut rest = vec![0_u8; 1024];
            let n = stream.read(&mut rest).await.unwrap();
            let http = String::from_utf8_lossy(&rest[..n]);
            assert!(http.starts_with("GET /ping"), "{http}");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nping")
                .await
                .unwrap();
        });
        std::env::set_var(SOCKET_PROXY_ENV, &path);
        let client = Client::builder()
            .redirect(redirect::Policy::none())
            .build()
            .unwrap();
        let resp = client
            .get("http://example.test/ping")
            .send()
            .await
            .expect("proxied get");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.text().await.unwrap(), "ping");
        server.await.unwrap();
        std::env::remove_var(SOCKET_PROXY_ENV);
    }

    /// Serves one proxied request on a fake CONNECT proxy at `path` with
    /// `answer`, and returns the origin request's head.
    fn serve_one(
        listener: tokio::net::UnixListener,
        answer: Vec<u8>,
    ) -> tokio::task::JoinHandle<String> {
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 1024];
            let _ = stream.read(&mut buf).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0_u8; 1];
                stream.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
            }
            stream.write_all(&answer).await.unwrap();
            String::from_utf8(head).unwrap().to_ascii_lowercase()
        })
    }

    #[tokio::test]
    async fn proxied_answers_are_decoded_unless_compression_is_off() {
        use std::io::Write as _;
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let page = "<!doctype html><title>Sign in</title>".repeat(200);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(page.as_bytes()).unwrap();
        let gz = gz.finish().unwrap();
        // Sent chunked, split mid-stream, so decoding spans frames.
        let half = gz.len() / 2;
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Encoding: gzip\r\n\
             Transfer-Encoding: chunked\r\n\r\n{half:x}\r\n"
        )
        .into_bytes();
        answer.extend_from_slice(&gz[..half]);
        answer.extend_from_slice(format!("\r\n{:x}\r\n", gz.len() - half).as_bytes());
        answer.extend_from_slice(&gz[half..]);
        answer.extend_from_slice(b"\r\n0\r\n\r\n");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("http.sock");
        std::env::set_var(SOCKET_PROXY_ENV, &path);

        // Default client: offers the codings and hands back the page.
        let server = serve_one(
            tokio::net::UnixListener::bind(&path).unwrap(),
            answer.clone(),
        );
        let resp = Client::builder()
            .build()
            .unwrap()
            .get("http://example.test/signin")
            .send()
            .await
            .unwrap();
        assert!(resp.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/html"
        );
        assert_eq!(resp.text().await.unwrap(), page);
        let head = server.await.unwrap();
        assert!(
            head.contains("\r\naccept-encoding: gzip, deflate, br\r\n"),
            "{head}"
        );

        // The caller's own Accept-Encoding wins; the answer is still decoded.
        std::fs::remove_file(&path).unwrap();
        let server = serve_one(
            tokio::net::UnixListener::bind(&path).unwrap(),
            answer.clone(),
        );
        let mut resp = Client::builder()
            .build()
            .unwrap()
            .get("http://example.test/signin")
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .unwrap();
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.unwrap() {
            body.extend_from_slice(&chunk);
        }
        assert_eq!(body, page.as_bytes());
        assert!(server.await.unwrap().contains("accept-encoding: identity"));

        // `no_gzip`: nothing offered, the bytes and their coding left alone.
        std::fs::remove_file(&path).unwrap();
        let server = serve_one(tokio::net::UnixListener::bind(&path).unwrap(), answer);
        let resp = Client::builder()
            .no_gzip()
            .build()
            .unwrap()
            .get("http://example.test/signin")
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
        assert_eq!(resp.bytes().await.unwrap(), gz);
        assert!(!server.await.unwrap().contains("accept-encoding"));
        std::env::remove_var(SOCKET_PROXY_ENV);
    }

    /// Sends one request through a fresh fake proxy answering `answer`.
    async fn proxied_once(path: &std::path::Path, method: Method, answer: &[u8]) -> Response {
        let _ = std::fs::remove_file(path);
        let server = serve_one(
            tokio::net::UnixListener::bind(path).unwrap(),
            answer.to_vec(),
        );
        let resp = Client::builder()
            .build()
            .unwrap()
            .request(method, "http://example.test/x")
            .send()
            .await
            .unwrap();
        // The fake proxy is done once it has written the answer.
        let _ = server.await;
        resp
    }

    #[tokio::test]
    async fn proxied_decoding_streams_and_reports_every_ending() {
        use futures::StreamExt as _;
        use std::io::Write as _;
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("http.sock");
        std::env::set_var(SOCKET_PROXY_ENV, &path);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&b"stream me ".repeat(300)).unwrap();
        let gz = gz.finish().unwrap();
        let framed = |body: &[u8], length: usize| {
            let mut answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {length}\r\n\r\n"
            )
            .into_bytes();
            answer.extend_from_slice(body);
            answer
        };

        // A decoded body read as a stream.
        let resp = proxied_once(&path, Method::GET, &framed(&gz, gz.len())).await;
        let mut stream = resp.bytes_stream();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            body.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(body, b"stream me ".repeat(300));

        // Whole framing, half a gzip stream: the end is the error.
        let half = &gz[..gz.len() / 2];
        let mut resp = proxied_once(&path, Method::GET, &framed(half, half.len())).await;
        let mut ended_in_error = false;
        loop {
            match resp.chunk().await {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(err) => {
                    assert!(err.to_string().contains("does not decode"), "{err}");
                    ended_in_error = true;
                    break;
                }
            }
        }
        assert!(ended_in_error);
        assert!(
            resp.chunk().await.unwrap().is_none(),
            "nothing after the end"
        );

        // The connection drops before the declared length: the transport's error.
        let resp = proxied_once(&path, Method::GET, &framed(half, gz.len())).await;
        assert!(resp.bytes().await.is_err());

        // HEAD and 204 answers keep their coding and are not decoded.
        let resp = proxied_once(&path, Method::HEAD, &framed(&[], gz.len())).await;
        assert_eq!(
            resp.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
        let resp = proxied_once(
            &path,
            Method::GET,
            b"HTTP/1.1 204 No Content\r\nContent-Encoding: gzip\r\n\r\n",
        )
        .await;
        assert_eq!(
            resp.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
        assert!(resp.bytes().await.unwrap().is_empty());
        std::env::remove_var(SOCKET_PROXY_ENV);
    }

    #[tokio::test]
    async fn a_proxied_body_that_does_not_decode_is_an_error() {
        let _guard = SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("http.sock");
        std::env::set_var(SOCKET_PROXY_ENV, &path);
        let server = serve_one(
            tokio::net::UnixListener::bind(&path).unwrap(),
            b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 9\r\n\r\nnot gzip!"
                .to_vec(),
        );
        let resp = Client::builder()
            .build()
            .unwrap()
            .get("http://example.test/x")
            .send()
            .await
            .unwrap();
        let err = resp.bytes().await.unwrap_err();
        assert!(err.to_string().contains("does not decode"), "{err}");
        server.await.unwrap();
        std::env::remove_var(SOCKET_PROXY_ENV);
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod query_encoding_tests {
    use super::*;

    fn agent_for(
        rule: Option<&EgressPolicy>,
        url: &str,
        requested: Option<&str>,
    ) -> Option<String> {
        let mut headers = HeaderMap::new();
        if let Some(own) = requested {
            headers.insert(header::USER_AGENT, HeaderValue::from_str(own).unwrap());
        }
        apply_user_agent(rule, &Url::parse(url).unwrap(), requested, &mut headers);
        headers
            .get(header::USER_AGENT)
            .map(|v| v.to_str().unwrap().to_string())
    }

    #[test]
    fn host_agent_replaces_the_guest_agent_off_approved_hosts() {
        let rule = user_agent_rule(
            "bookclerk/9.9.9 (+https://bookclerk.app)",
            "*.libro.fm, *, bad%host",
        );
        assert_eq!(rule.own_user_agent_hosts, vec!["*.libro.fm".to_string()]);
        let host = Some("bookclerk/9.9.9 (+https://bookclerk.app)".to_string());
        // No agent of its own: the host's.
        assert_eq!(agent_for(Some(&rule), "https://libro.fm/api", None), host);
        // Its own agent on an approved host is kept, on a redirect hop too.
        assert_eq!(
            agent_for(Some(&rule), "https://api.libro.fm/x", Some("okhttp/4.12.0")).as_deref(),
            Some("okhttp/4.12.0")
        );
        // Anywhere else, the host's agent replaces it.
        assert_eq!(
            agent_for(
                Some(&rule),
                "https://evil-libro.fm/x",
                Some("okhttp/4.12.0")
            ),
            host
        );
        assert_eq!(
            agent_for(
                Some(&rule),
                "https://www.graphicaudio.net/",
                Some("Mozilla/5.0 Chrome")
            ),
            host
        );
        // No host rule (crate tests, host-owned clients): untouched.
        assert_eq!(
            agent_for(None, "https://example.com/", Some("custom/1")).as_deref(),
            Some("custom/1")
        );
        assert_eq!(agent_for(None, "https://example.com/", None), None);
    }

    #[tokio::test]
    async fn the_shared_default_client_reuses_its_connection_and_keeps_no_cookies() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let accepts = Arc::clone(&accepted);
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                accepts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0_u8; 4096];
                    loop {
                        let Ok(n) = s.read(&mut buf).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                        let cookie = request
                            .lines()
                            .find_map(|l| l.strip_prefix("cookie:").map(|v| v.trim().to_string()))
                            .unwrap_or_default();
                        // Every answer tries to set a session cookie.
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nset-cookie: session=secret; Path=/\r\n\
                             content-length: {}\r\n\r\n{cookie}",
                            cookie.len()
                        );
                        if s.write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        // Three `Client::new()` calls, as storefront code makes one per
        // request; the environment lock is released before any await.
        let clients: Vec<Client> = {
            let _guard = crate::net::SOCKET_PROXY_ENV_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let previous_jail = std::env::var_os(NESTED_NATIVE_JAIL_ENV);
            std::env::remove_var(NESTED_NATIVE_JAIL_ENV);
            let clients = (0..3).map(|_| Client::new()).collect();
            match previous_jail {
                Some(v) => std::env::set_var(NESTED_NATIVE_JAIL_ENV, v),
                None => std::env::remove_var(NESTED_NATIVE_JAIL_ENV),
            }
            clients
        };
        let url = format!("http://127.0.0.1:{port}/");
        for client in clients {
            let body = client.get(url.clone()).send().await.unwrap();
            assert_eq!(body.text().await.unwrap(), "", "no cookie is replayed");
        }
        assert_eq!(
            accepted.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the calls share one kept-alive connection"
        );
    }

    #[tokio::test]
    async fn direct_requests_follow_the_host_agent_rule() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            for _ in 0..4 {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = vec![0_u8; 4096];
                let n = s.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let agent = request
                    .lines()
                    .find_map(|l| l.strip_prefix("user-agent:").map(|v| v.trim().to_string()))
                    .unwrap_or_default();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{agent}",
                    agent.len()
                );
                s.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let http = reqwest::Client::new();
        let client = Client {
            inner: Inner::Direct(http.clone(), None),
        };
        let url = format!("http://127.0.0.1:{port}/");
        let replaced = user_agent_rule("bookclerk/9 (+https://bookclerk.app)", "");
        let resp = client
            .get(url.clone())
            .header(header::USER_AGENT, "own/1")
            .send_direct_with(http.clone(), None, Some(&replaced))
            .await
            .unwrap();
        assert_eq!(
            resp.text().await.unwrap(),
            "bookclerk/9 (+https://bookclerk.app)"
        );
        let kept = user_agent_rule("bookclerk/9 (+https://bookclerk.app)", "127.0.0.1");
        let resp = client
            .get(url.clone())
            .header(header::USER_AGENT, "own/1")
            .send_direct_with(http.clone(), None, Some(&kept))
            .await
            .unwrap();
        assert_eq!(resp.text().await.unwrap(), "own/1");

        // A client-level agent counts as the guest's own too.
        let resp = client
            .get(url.clone())
            .send_direct_with(http.clone(), Some("okhttp/4"), Some(&kept))
            .await
            .unwrap();
        assert_eq!(resp.text().await.unwrap(), "okhttp/4");
        let resp = client
            .get(url)
            .send_direct_with(http, Some("okhttp/4"), Some(&replaced))
            .await
            .unwrap();
        assert_eq!(
            resp.text().await.unwrap(),
            "bookclerk/9 (+https://bookclerk.app)"
        );
    }

    #[test]
    fn invalid_or_blank_host_agent_falls_back_to_this_build() {
        let ours = Some(bookclerk_plugin_manifest::host_user_agent());
        let blank = user_agent_rule("  ", "");
        assert_eq!(agent_for(Some(&blank), "https://example.com/", None), ours);
        let broken = user_agent_rule("bad\nagent", "");
        assert_eq!(agent_for(Some(&broken), "https://example.com/", None), ours);
    }

    #[test]
    fn nested_jail_without_socket_proxy_fails_closed() {
        let _guard = crate::net::SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous_proxy = std::env::var_os(SOCKET_PROXY_ENV);
        let previous_jail = std::env::var_os(NESTED_NATIVE_JAIL_ENV);
        std::env::remove_var(SOCKET_PROXY_ENV);
        std::env::set_var(NESTED_NATIVE_JAIL_ENV, "1");
        let err = Client::builder()
            .build()
            .expect_err("nested Deny must not use ambient TCP");
        assert!(err.to_string().contains("SOCKET_PROXY"), "{err}");
        match previous_proxy {
            Some(v) => std::env::set_var(SOCKET_PROXY_ENV, v),
            None => std::env::remove_var(SOCKET_PROXY_ENV),
        }
        match previous_jail {
            Some(v) => std::env::set_var(NESTED_NATIVE_JAIL_ENV, v),
            None => std::env::remove_var(NESTED_NATIVE_JAIL_ENV),
        }
    }

    /// Audible catalog `response_groups` uses commas. serde_urlencoded emits
    /// `%2C`; appending that string as a raw pair would become `%252C`.
    #[test]
    fn query_encodes_commas_once() {
        let _guard = crate::net::SOCKET_PROXY_ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous_jail = std::env::var_os(NESTED_NATIVE_JAIL_ENV);
        std::env::remove_var(NESTED_NATIVE_JAIL_ENV);
        let req = Client::new()
            .get("https://api.audible.com/1.0/catalog/search")
            .query(&[("response_groups", "product_attrs,product_desc")]);
        let mut url = Url::parse("https://api.audible.com/1.0/catalog/search").unwrap();
        append_query(&mut url, &req.query);
        let serialized = url.as_str();
        assert!(
            !serialized.contains("%252C"),
            "double-encoded comma: {serialized}"
        );
        assert!(
            serialized.contains("product_attrs%2Cproduct_desc"),
            "{serialized}"
        );
        match previous_jail {
            Some(v) => std::env::set_var(NESTED_NATIVE_JAIL_ENV, v),
            None => std::env::remove_var(NESTED_NATIVE_JAIL_ENV),
        }
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tls_config_tests {
    use super::*;

    #[test]
    fn a_client_config_is_built_once_with_the_given_alpn() {
        let cell = OnceLock::new();
        let first = cached_client_config(&cell, vec![b"http/1.1".to_vec()]).unwrap();
        assert_eq!(first.alpn_protocols, vec![b"http/1.1".to_vec()]);
        // A later call returns the cached config, whatever it asks for.
        let again = cached_client_config(&cell, Vec::new()).unwrap();
        assert!(Arc::ptr_eq(&first, &again));

        let plain = cached_client_config(&OnceLock::new(), Vec::new()).unwrap();
        assert!(plain.alpn_protocols.is_empty());
    }

    #[tokio::test]
    async fn start_tls_refuses_a_hostname_that_is_not_a_server_name() {
        let (client, _server) = tokio::io::duplex(64);
        let Err(err) = start_tls("not a host name", client).await else {
            panic!("an invalid server name must be refused before the handshake");
        };
        assert!(err.to_string().contains("tls server name"), "{err}");
    }
}
