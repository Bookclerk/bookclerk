//! Browser sign-ins the library serves on its own origin.
//!
//! A storefront that signs in through the browser (Audible's proxied Amazon
//! sign-in, or a provider's OAuth redirect) gets a path under
//! [`SIGN_IN_MOUNT`] with a fresh token. Every request under it is handed to
//! the storefront's `loginRequest`, so the sign-in works wherever the
//! person's browser already reaches the library: a domain name, a local
//! address, a branch, or the hosted demo. The plugin binds no listener.
//!
//! The library's own session never reaches the plugin (cookies and
//! credentials are removed), and the answer runs in a sandbox with an opaque
//! origin, so the page cannot act as the person on the library
//! ([`bookclerk_plugin_abi::sign_in`]).
//!
//! The last page is the library's own: when the storefront says the
//! browser's part is over, [`finish_page`] answers in its place, with the
//! way back to the app for a person who came from one.
//!
//! The first page is the library's own too. A sign-in is opened through a
//! [hand-off](SignInRoutes::hand_off), another path under the same mount,
//! whose [`introduction_page`] names the plugin that serves what follows and
//! says what never to type there: the plugin's pages stand on the library's
//! address, and nothing else tells them from the library's. For a clerk or
//! the desktop app the path works once and sends the browser on to a fresh one:
//! a system starts its browser with the address on a command line, so that
//! address must be worth nothing once the browser has used it.
//!
//! # Whose browser may open a page
//!
//! The store account signed in to belongs to the person who started the
//! sign-in, so nobody else may be led into one: a page, the introduction
//! included, is shown only to that person's session or to a browser that
//! carries the sign-in's page cookie ([`PageProof`]). The first page they
//! open sets it, and so does a one-use path, which is why the introduction
//! names whose account the sign-in connects. The token alone opens nothing.
//!
//! A form posted from the sandbox comes from an opaque origin, so browsers
//! send no `SameSite=Lax` cookie with it, and `SameSite=None` needs `https`,
//! which a library on a local address may not have. Such a form still
//! reaches the store, but its answer is [kept](SignInRoutes::keep) and the
//! browser is sent to fetch it with a `GET`, which carries the cookie.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{OriginalUri, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use bookclerk_config::{cookie_secure_suffix, hold_secret};
use bookclerk_plugin_abi::sign_in::{
    check_sign_in_response, check_sign_in_target, forwarded_request_headers, ServedSignIn,
    SubmittedForm, SIGN_IN_OTHER_FIELD, SIGN_IN_PASSWORD_PREFIX, SIGN_IN_SECURITY_HEADERS,
    SIGN_IN_USERNAME_PREFIX,
};
use bookclerk_plugin_abi::{
    SignInField, SignInFieldKind, SignInForm, SignInResponse, MAX_SIGN_IN_REQUEST_BODY_BYTES,
};
use bookclerk_source::{ContentSource, SignInHttpRequest, SignInRoute};
use tracing::warn;

use super::gate::LoginCheckRefused;
use super::routes::{require_identity, PortalState};
use super::sign_in_visit::{
    carries_page_cookie, opens_kept_answer, sign_in_visit, SignInAdmission, SignInVisit,
};

/// Where browser sign-ins are served on the library's origin; each one is
/// `{SIGN_IN_MOUNT}/{token}`.
pub const SIGN_IN_MOUNT: &str = bookclerk_node_proto::STORE_SIGN_IN_MOUNT;

/// The link that brings a Bookclerk app back to the front. It carries
/// nothing: the app only shows itself, and finds the account on its own.
const APP_LINK: &str = "bookclerk://open";

/// Content-Security-Policy of the library's own first and last pages: no
/// script, no request, no form and no frame around them.
const OWN_PAGE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; \
     form-action 'none'; frame-ancestors 'none'";

/// Content-Security-Policy of the page [`form_page`] writes: as
/// [`OWN_PAGE_CSP`], with the form. Its address is the checked one the page
/// was written with, so nothing else needs a narrower rule; `https:` lets
/// the answer send the browser on to the store.
const FORM_PAGE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; \
     form-action 'self' https:; frame-ancestors 'none'";

/// How long a one-use hand-off waits for the browser to open it.
const HAND_OFF_TTL: Duration = Duration::from_secs(120);

/// How long a browser sign-in may take before the store gives up.
pub(crate) const SIGN_IN_TTL: Duration = Duration::from_secs(600);

/// How long a sign-in path keeps answering after the login's own time limit,
/// so the last page (the "you can close this tab" page) still loads.
const SIGN_IN_GRACE: Duration = Duration::from_secs(60);

/// The cookie that ties a sign-in's pages to one browser. Its path is that
/// sign-in's, so several can run side by side.
const PAGE_COOKIE: &str = "bookclerk_sign_in_page";

/// The value of a sign-in's [`PAGE_COOKIE`]: 128 random bits, hexadecimal.
/// It is scrubbed from logs and diagnostics until its last copy is dropped.
#[derive(Clone)]
pub(crate) struct PageProof {
    /// The cookie's value.
    value: String,
    /// The registry's hold on the value ([`hold_secret`]), which keeps it
    /// scrubbed while any copy of the proof lives. Only its drop matters.
    _scrubbed: Arc<dyn Send + Sync>,
}

impl PageProof {
    /// A fresh proof.
    fn fresh() -> Self {
        let value = fresh_token();
        Self {
            _scrubbed: Arc::new(hold_secret(&value)),
            value,
        }
    }

    /// Whether the browser that sent `headers` carries this proof.
    fn is_in(&self, headers: &HeaderMap) -> bool {
        carries_page_cookie(&raw_fields(headers), PAGE_COOKIE, &self.value)
    }

    /// What the request with `method` and `headers` needs before a page of
    /// the sign-in is shown.
    fn visit(&self, method: &Method, headers: &HeaderMap) -> SignInVisit {
        sign_in_visit(
            method.as_str(),
            &raw_fields(headers),
            PAGE_COOKIE,
            &self.value,
        )
    }

    /// The `Set-Cookie` line that gives this proof to a browser.
    ///
    /// # Arguments
    ///
    /// * `path` - The full path to send it to: the sign-in's, or one of its
    ///   hand-offs'.
    /// * `origin` - The origin the browser opens it on, when known; an
    ///   `https` one makes the cookie `Secure`.
    fn cookie(&self, path: &str, origin: Option<&str>) -> Option<HeaderValue> {
        let max_age = (SIGN_IN_TTL + SIGN_IN_GRACE).as_secs();
        HeaderValue::from_str(&format!(
            "{PAGE_COOKIE}={}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={max_age}{}",
            self.value,
            cookie_secure_suffix(origin)
        ))
        .ok()
    }
}

/// The fields of `headers` as the sign-in rules read them.
fn raw_fields(headers: &HeaderMap) -> Vec<(&str, &[u8])> {
    headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_bytes()))
        .collect()
}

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

/// A sign-in that was started and waits for the person's browser.
#[derive(Clone)]
pub(crate) struct StartedSignIn {
    /// Where the plugin's part starts: the sign-in's own path, or the
    /// provider's `https://` page.
    pub(crate) url: String,
    /// The storefront's name, as its plugin declares it.
    pub(crate) store: String,
    /// The plugin's id, which the plugin cannot make read like another's.
    pub(crate) plugin: String,
    /// The name of the person whose account it connects.
    pub(crate) person: String,
    /// What a browser needs to open its pages.
    pub(crate) access: SignInAccess,
}

/// Which browsers may open a sign-in's pages.
#[derive(Clone)]
pub(crate) struct SignInAccess {
    /// The sign-in's path.
    path: String,
    /// The portal identity signing in, whose session may open them.
    identity_id: i64,
    /// What another browser must carry.
    proof: PageProof,
    /// The origin the pages are opened on, when known.
    origin: Option<String>,
}

impl SignInAccess {
    /// Says that the pages are opened on `origin` rather than the library's
    /// public one, which decides whether their cookie is `Secure`.
    pub(crate) fn open_on(&mut self, origin: &str) {
        self.origin = Some(origin.to_owned());
    }

    /// Whether the browser that sent `headers` may be shown a page.
    async fn admits(&self, state: &PortalState, headers: &HeaderMap) -> bool {
        self.proof.is_in(headers) || self.is_starter(state, headers).await
    }

    /// Whether the browser is signed in to the library as the person the
    /// sign-in belongs to.
    async fn is_starter(&self, state: &PortalState, headers: &HeaderMap) -> bool {
        require_identity(state, headers)
            .await
            .is_ok_and(|identity| identity.id == self.identity_id)
    }

    /// Adds the page cookie for `path` to `response`.
    pub(crate) fn give(&self, path: &str, mut response: Response) -> Response {
        if let Some(cookie) = self.proof.cookie(path, self.origin.as_deref()) {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
        response
    }
}

/// How often a hand-off's path answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HandOffUse {
    /// To the first visit, within [`HAND_OFF_TTL`]: the address may be read
    /// off a command line. That visit is sent on to a fresh path that works
    /// [while the sign-in may still finish](Self::WhileOpen), for this long,
    /// so the browser can go back to the page or reload it.
    Once(Duration),
    /// While the sign-in may still finish: the web app opens it in a tab of
    /// the same browser, where the person may go back or reload.
    WhileOpen(Duration),
}

/// A path that leads the browser to a sign-in.
struct HandOff {
    /// The sign-in it leads to.
    started: StartedSignIn,
    /// For a one-use path, how long the path its first visit is sent on to
    /// works.
    once: Option<Duration>,
    /// When the path stops answering.
    expires_at: Instant,
}

/// What a visit to a hand-off's path answers.
enum HandOffVisit {
    /// The page that introduces the sign-in.
    Introduce(StartedSignIn),
    /// A redirect to this path, for the one visit of a one-use path, whose
    /// browser may open the sign-in from then on.
    SendOn(String, SignInAccess),
}

/// A store's answer to a posted form, waiting for the browser to fetch it.
struct KeptAnswer {
    /// The request target it answered, which the browser asks for again.
    target: String,
    /// The sign-in's proof, which that request must carry.
    proof: PageProof,
    /// The page that shows it.
    answer: Response,
    /// When it is thrown away.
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
    /// The portal identity signing in.
    identity_id: i64,
    /// Which browsers may open its pages.
    access: SignInAccess,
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
    /// Which browsers may open its pages.
    access: SignInAccess,
}

/// The sign-ins the library serves now, by token. Cheap to clone.
#[derive(Clone, Default)]
pub struct SignInRoutes {
    /// Live sign-ins by token.
    inner: Arc<Mutex<HashMap<String, SignInEntry>>>,
    /// Unused hand-offs by token.
    hand_offs: Arc<Mutex<HashMap<String, HandOff>>>,
    /// Answers to posted forms by token, at most one each. Apart from the
    /// sign-ins, so the page that says why one failed outlives it.
    kept: Arc<Mutex<HashMap<String, KeptAnswer>>>,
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
    /// The token, the route to hand the storefront, and which browsers may
    /// open its pages.
    pub(crate) fn open(
        &self,
        source: Arc<dyn ContentSource>,
        identity_id: i64,
        ttl: Duration,
        origin: Option<String>,
        from: StartedFrom,
    ) -> (String, SignInRoute, SignInAccess) {
        let token = fresh_token();
        let path = format!("{SIGN_IN_MOUNT}/{token}");
        let access = SignInAccess {
            path: path.clone(),
            identity_id,
            proof: PageProof::fresh(),
            origin: origin.clone(),
        };
        let entry = SignInEntry {
            source,
            identity_id,
            superseded: false,
            session_id: None,
            path: path.clone(),
            from,
            expires_at: Instant::now() + ttl + SIGN_IN_GRACE,
            access: access.clone(),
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
        (token, SignInRoute { path, origin }, access)
    }

    /// Makes a path under [`SIGN_IN_MOUNT`] whose page introduces a started
    /// sign-in and leads the browser to it.
    ///
    /// # Arguments
    ///
    /// * `started` - The sign-in, with the address the storefront answered
    ///   and the host checked.
    /// * `works` - How often the path answers.
    ///
    /// # Returns
    ///
    /// The path, `{SIGN_IN_MOUNT}/{token}`.
    pub(crate) fn hand_off(&self, started: StartedSignIn, works: HandOffUse) -> String {
        let token = fresh_token();
        let path = format!("{SIGN_IN_MOUNT}/{token}");
        let (once, ttl) = match works {
            HandOffUse::Once(then) => (Some(then), HAND_OFF_TTL),
            HandOffUse::WhileOpen(ttl) => (None, ttl),
        };
        if let Ok(mut map) = self.hand_offs.lock() {
            let now = Instant::now();
            map.retain(|_, waiting| waiting.expires_at > now);
            map.insert(
                token,
                HandOff {
                    started,
                    once,
                    expires_at: now + ttl,
                },
            );
        }
        path
    }

    /// Visits the hand-off `token`, which spends a one-use one: what to
    /// answer, or `None` when it is unknown, already used or too old.
    fn visit_hand_off(&self, token: &str) -> Option<HandOffVisit> {
        let (started, then) = {
            let mut map = self.hand_offs.lock().ok()?;
            let waiting = map.get(token)?;
            let live = waiting.expires_at > Instant::now();
            if live && waiting.once.is_none() {
                return Some(HandOffVisit::Introduce(waiting.started.clone()));
            }
            let spent = map.remove(token)?;
            (spent.started, spent.once.filter(|_| live)?)
        };
        let access = started.access.clone();
        let path = self.hand_off(started, HandOffUse::WhileOpen(then));
        Some(HandOffVisit::SendOn(path, access))
    }

    /// Keeps the answer to a form posted under `token`, in place of an
    /// earlier one, until the browser asks for its target again.
    fn keep(&self, token: &str, target: String, proof: PageProof, answer: Response) {
        if let Ok(mut map) = self.kept.lock() {
            let now = Instant::now();
            map.retain(|_, kept| kept.expires_at > now);
            map.insert(
                token.to_owned(),
                KeptAnswer {
                    target,
                    proof,
                    answer,
                    expires_at: now + SIGN_IN_GRACE,
                },
            );
        }
    }

    /// The answer kept for `target` under `token`, once, for a request that
    /// opens it ([`opens_kept_answer`]).
    fn take_kept(&self, token: &str, target: &str, parts: &Parts) -> Option<Response> {
        let mut map = self.kept.lock().ok()?;
        let kept = map.get(token)?;
        if !opens_kept_answer(
            parts.method.as_str(),
            target,
            &kept.target,
            &raw_fields(&parts.headers),
            PAGE_COOKIE,
            &kept.proof.value,
        ) {
            return None;
        }
        let kept = map.remove(token)?;
        (kept.expires_at > Instant::now()).then_some(kept.answer)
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
            identity_id: entry.identity_id,
            access: entry.access.clone(),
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
            "<p><a href=\"{APP_LINK}\" style=\"{BUTTON_STYLE}\">\
             Back to Bookclerk</a></p><p>You can close this tab.</p>"
        ),
    };
    own_page(
        &format!("{store} sign-in is done"),
        &format!("<p>Bookclerk is connecting your account now.</p>{next}"),
    )
}

/// The library's own first page of a sign-in: which plugin serves the pages
/// that follow, where they are, and what never to type there. Everything
/// after it is written by the plugin or the store, on the library's address
/// or wherever the plugin sent the browser, so this is the one page that can
/// say so.
///
/// # Arguments
///
/// * `started` - The sign-in it leads to.
fn introduction_page(started: &StartedSignIn) -> Response {
    let store = escape_html(&started.store);
    let plugin = escape_html(&started.plugin);
    let person = escape_html(&started.person);
    let href = escape_html(&started.url);
    let place = match url::Url::parse(&started.url)
        .ok()
        .and_then(|url| url.host_str().map(escape_html))
    {
        Some(host) => format!("It continues at <strong>{host}</strong>."),
        None => {
            "Its pages open at this library's address, but Bookclerk did not write them.".to_owned()
        }
    };
    own_page(
        &format!("Sign in to {store}"),
        &format!(
            "<p>The plugin <strong>{plugin}</strong> runs this sign-in. {place}</p>\
             <p>Enter only your {store} account there. Never enter your Bookclerk password, \
             passkey or codes.</p>\
             <p>Your {store} account will be connected to <strong>{person}</strong> in this \
             library. If that is not you, or someone sent you this link, close this tab.</p>\
             <p><a href=\"{href}\" style=\"{BUTTON_STYLE}\">Continue to {store}</a></p>"
        ),
    )
}

/// The library's own page around a form the storefront asks for. The page is
/// written here, from checked plain text, so it can stand outside the
/// sandbox: password managers fill it, and it can hold nothing the person
/// does not see.
///
/// # Arguments
///
/// * `store` - The storefront's name.
/// * `form` - The checked form.
fn form_page(store: &str, form: &SignInForm) -> Response {
    let store = escape_html(store);
    let mut content = String::from("<div style=\"max-width:22rem;margin:0 auto;text-align:left\">");
    if let Some(error) = &form.error {
        content.push_str(&format!(
            "<p role=\"alert\" style=\"padding:.7rem;border:1px solid #b3261e;\
             border-radius:.5rem;color:#b3261e\">{}</p>",
            escape_html(error)
        ));
    }
    if let Some(note) = &form.note {
        content.push_str(&format!("<p>{}</p>", escape_html(note)));
    }
    content.push_str(&format!(
        "<p>Enter your {store} account, not your Bookclerk password.</p>\
         <form method=\"post\" action=\"{}\">",
        escape_html(&form.action)
    ));
    for field in &form.fields {
        content.push_str(&form_field(field));
    }
    content.push_str(&format!(
        "<p><button type=\"submit\" style=\"{BUTTON_STYLE};{FORM_BUTTON_STYLE}\">{}</button></p>",
        escape_html(&form.submit_label)
    ));
    if let Some(other) = &form.other_label {
        content.push_str(&format!(
            "<p><button type=\"submit\" name=\"{SIGN_IN_OTHER_FIELD}\" value=\"1\" formnovalidate \
             style=\"{FORM_BUTTON_STYLE};padding:.7rem;border:1px solid #1f4e3d;\
             border-radius:.5rem;background:#fff;color:#1f4e3d\">{}</button></p>",
            escape_html(other)
        ));
    }
    content.push_str("</form></div>");
    let mut response = own_page(&format!("Sign in to {store}"), &content);
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(FORM_PAGE_CSP),
    );
    response
}

/// One field of [`form_page`], as HTML.
fn form_field(field: &SignInField) -> String {
    let name = escape_html(&field.name);
    let value = escape_html(field.value.as_deref().unwrap_or_default());
    let input = match field.kind {
        SignInFieldKind::Hidden => {
            return format!("<input type=\"hidden\" name=\"{name}\" value=\"{value}\">");
        }
        SignInFieldKind::Username => format!(
            "<input id=\"{name}\" name=\"{SIGN_IN_USERNAME_PREFIX}{name}\" value=\"{value}\" type=\"text\" \
             inputmode=\"email\" autocomplete=\"username\" autocapitalize=\"none\" \
             spellcheck=\"false\" required style=\"{FIELD_STYLE}\">"
        ),
        SignInFieldKind::Password => format!(
            "<input id=\"{name}\" name=\"{SIGN_IN_PASSWORD_PREFIX}{name}\" type=\"password\" \
             autocomplete=\"current-password\" required style=\"{FIELD_STYLE}\">"
        ),
        SignInFieldKind::Choice => {
            let options: String = field
                .options
                .iter()
                .map(|option| {
                    let chosen = if field.value.as_deref() == Some(option.value.as_str()) {
                        " selected"
                    } else {
                        ""
                    };
                    format!(
                        "<option value=\"{}\"{chosen}>{}</option>",
                        escape_html(&option.value),
                        escape_html(&option.label)
                    )
                })
                .collect();
            format!(
                "<select id=\"{name}\" name=\"{name}\" style=\"{FIELD_STYLE}\">{options}</select>"
            )
        }
    };
    format!(
        "<p><label for=\"{name}\" style=\"font-weight:600\">{}</label>{input}</p>",
        escape_html(&field.label)
    )
}

/// Keeps a login of the library itself from a plugin: a browser fills in the
/// one it saved for this address when it knows none of the store's.
///
/// # Returns
///
/// The page to answer with when `form` may not be handed on.
async fn refuse_library_login(
    state: &PortalState,
    identity_id: i64,
    form: Option<&SubmittedForm>,
) -> Option<Response> {
    let form = form?;
    for password in &form.passwords {
        let checked = state
            .sign_in_gate
            .is_library_login(identity_id, form.username.as_deref(), password)
            .await;
        return Some(match checked {
            Ok(false) => continue,
            Ok(true) => page(
                StatusCode::UNPROCESSABLE_ENTITY,
                "That is your Bookclerk password",
                "It was not sent to the store. Your browser may have filled it in. Go back \
                 and enter your store account, or use the button below the form if both have \
                 the same password.",
            ),
            Err(LoginCheckRefused::TooMany(wait)) => {
                let mut response = page(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many tries",
                    "Wait a few minutes, then go back and try again.",
                );
                response.headers_mut().insert(
                    header::RETRY_AFTER,
                    HeaderValue::from(wait.as_secs().max(1)),
                );
                response
            }
            Err(LoginCheckRefused::Failed) => page(
                StatusCode::SERVICE_UNAVAILABLE,
                "Bookclerk is busy",
                "Go back and try again in a moment.",
            ),
        });
    }
    None
}

/// Inline style of a field [`form_page`] shows; 16px keeps phones from
/// zooming in on it.
const FIELD_STYLE: &str = "display:block;box-sizing:border-box;width:100%;margin-top:.3rem;\
     padding:.6rem;border:1px solid #767676;border-radius:.4rem;font-size:16px";

/// Inline style the buttons of [`form_page`] share.
const FORM_BUTTON_STYLE: &str = "width:100%;box-sizing:border-box;border-style:solid;\
     border-width:1px;border-color:#1f4e3d;font:inherit;cursor:pointer";

/// Inline style of the one button on the library's own pages.
const BUTTON_STYLE: &str = "display:inline-block;padding:.7rem 1.4rem;border-radius:.5rem;\
     background:#1f4e3d;color:#fff;text-decoration:none";

/// One of the library's own pages of a sign-in, outside the store's sandbox.
///
/// # Arguments
///
/// * `title` - The title and heading, as HTML.
/// * `content` - What follows the heading, as HTML.
fn own_page(title: &str, content: &str) -> Response {
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <title>{title}</title></head><body style=\"font-family:sans-serif;\
         text-align:center;padding:3rem 1rem 0\"><h2>{title}</h2>{content}</body></html>"
    );
    let mut response =
        secure(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response());
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(OWN_PAGE_CSP),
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

/// Serves one browser request of a sign-in: checks that this browser may
/// open it, forwards the request to the storefront and serves its checked
/// answer.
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
    let target = request
        .extensions()
        .get::<RawSignInTarget>()
        .map(|raw| raw.0.clone())
        .unwrap_or_else(|| {
            uri.0
                .path_and_query()
                .map_or_else(|| uri.0.path().to_string(), ToString::to_string)
        });
    let (parts, body) = request.into_parts();
    if let Some(kept) = state.sign_ins.take_kept(token, &target, &parts) {
        return kept;
    }
    let Some(live) = state.sign_ins.lookup(token) else {
        return page(
            StatusCode::NOT_FOUND,
            "This sign-in link has ended",
            "Start the sign-in again from Accounts in Bookclerk.",
        );
    };
    let access = live.access.clone();
    let visit = access.proof.visit(&parts.method, &parts.headers);
    let starter = visit != SignInVisit::Open && access.is_starter(state, &parts.headers).await;
    let admission = visit.settle(starter);
    let fetch_again = match admission {
        SignInAdmission::Refuse => return started_elsewhere(),
        SignInAdmission::FetchAgain => true,
        SignInAdmission::Answer | SignInAdmission::AnswerWithCookie => false,
    };
    let response = answer(state, token, live, target, parts, body, fetch_again).await;
    if admission == SignInAdmission::AnswerWithCookie {
        access.give(&access.path, response)
    } else {
        response
    }
}

/// The page for a browser that is not the one a sign-in was started in.
fn started_elsewhere() -> Response {
    page(
        StatusCode::FORBIDDEN,
        "This sign-in was started somewhere else",
        "It connects a store account to the person who started it, so only their browser can \
         open it. To connect yours, start from Accounts in Bookclerk.",
    )
}

/// Forwards one admitted request of `live` to its storefront and serves the
/// checked answer.
///
/// # Arguments
///
/// * `state` - Portal state holding the live sign-ins.
/// * `token` - The sign-in's token.
/// * `live` - The sign-in.
/// * `target` - The request target as the browser sent it.
/// * `parts` - The request's head.
/// * `body` - The request's body.
/// * `fetch_again` - Whether the request is a form that came without the page
///   cookie, so that the page it answers with is kept for a `GET` with it.
async fn answer(
    state: &PortalState,
    token: &str,
    live: LiveSignIn,
    target: String,
    parts: Parts,
    body: Body,
    fetch_again: bool,
) -> Response {
    let LiveSignIn {
        source,
        session_id,
        path,
        from,
        identity_id,
        access,
    } = live;
    let Some(session_id) = session_id else {
        return page(
            StatusCode::SERVICE_UNAVAILABLE,
            "The sign-in is still starting",
            "Reload this page in a moment.",
        );
    };
    if check_sign_in_target(&target, &path).is_err() {
        return page(
            StatusCode::BAD_REQUEST,
            "This address is not part of the sign-in",
            "Start the sign-in again from Accounts in Bookclerk.",
        );
    }
    let limit = usize::try_from(MAX_SIGN_IN_REQUEST_BODY_BYTES).unwrap_or(usize::MAX);
    let Ok(body) = axum::body::to_bytes(body, limit).await else {
        return page(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The form was too large",
            "Go back and try again.",
        );
    };
    let submitted = SubmittedForm::read(&body);
    // Before the check or the plugin, either of which could quote one in an
    // error that is logged.
    let _typed: Vec<_> = submitted
        .iter()
        .flat_map(|form| &form.passwords)
        .map(|password| hold_secret(password))
        .collect();
    if let Some(refusal) = refuse_library_login(state, identity_id, submitted.as_ref()).await {
        return refusal;
    }
    let from_form = submitted.is_some();
    let body = submitted.map_or_else(|| body.to_vec(), SubmittedForm::into_body);
    let headers = forwarded_request_headers(
        parts
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_bytes())),
    );
    let forwarded = SignInHttpRequest {
        method: parts.method.as_str().to_string(),
        target: target.clone(),
        headers: headers
            .into_iter()
            .map(|header| (header.name, header.value))
            .collect(),
        body,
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
            form: answer.form,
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
    // A redirect shows nothing here, and where it leads is a GET.
    let redirects = served.headers.iter().any(|kept| kept.name == "location");
    let response = serve(source.display_name(), served, from_form);
    if fetch_again && !redirects {
        let again = secure(Redirect::to(&target).into_response());
        state.sign_ins.keep(token, target, access.proof, response);
        return again;
    }
    response
}

/// Serves a storefront's checked answer: a page under the sign-in policy, or
/// the form it describes as the library's own page.
///
/// # Arguments
///
/// * `store` - The storefront's name, for the form's page.
/// * `served` - The checked answer.
/// * `from_form` - Whether it answers a submitted form.
fn serve(store: &str, served: ServedSignIn, from_form: bool) -> Response {
    if let Some(form) = served.form {
        return form_page(store, &form);
    }
    let mut response = Response::new(Body::from(served.body));
    let mut status = StatusCode::from_u16(served.status).unwrap_or(StatusCode::OK);
    // These two make the browser send the form again, password and all, to
    // wherever the plugin points.
    if from_form
        && matches!(
            status,
            StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT
        )
    {
        status = StatusCode::SEE_OTHER;
    }
    *response.status_mut() = status;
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

/// Serves the sign-in page at the token's own path, or, for the path a
/// started sign-in was handed out under, the library's own page that
/// introduces it.
#[utoipa::path(
    operation_id = "portal_sign_in_page",
    get,
    path = "/sign-in/{token}",
    params(("token" = String, Path, description = "The sign-in's token, 32 hexadecimal digits.")),
    responses(
        (status = 200, description = "The library's own page that names the plugin and leads to its sign-in, for the path a started sign-in was handed out under, or a page of the store's sign-in, in a sandbox with no access to the library.", content_type = "text/html"),
        (status = 302, description = "A redirect within the sign-in, or to the store's own `https://` page."),
        (status = 303, description = "The path was handed out for one use: the browser is sent on to the library's own page, and a second request gets 404."),
        (status = 400, description = "The address is not part of the sign-in.", content_type = "text/html"),
        (status = 403, description = "The browser is neither signed in as the person who started the sign-in nor the one that opened its first page.", content_type = "text/html"),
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
    // A HEAD request is routed here too; only a real visit counts.
    if request.method() == Method::GET {
        match state.sign_ins.visit_hand_off(&token) {
            Some(HandOffVisit::Introduce(started)) => {
                let access = &started.access;
                if !access.admits(&state, request.headers()).await {
                    return started_elsewhere();
                }
                return access.give(&access.path, introduction_page(&started));
            }
            Some(HandOffVisit::SendOn(path, access)) => {
                let response = secure(Redirect::to(&path).into_response());
                return access.give(&path, response);
            }
            None => {}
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
        (status = 303, description = "The next page is ready at the same address. A form from the sandbox carries no cookie, so the browser fetches the page with a request that does."),
        (status = 400, description = "The address is not part of the sign-in.", content_type = "text/html"),
        (status = 403, description = "The browser is neither signed in as the person who started the sign-in nor the one that opened its first page.", content_type = "text/html"),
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
        (status = 403, description = "The browser is neither signed in as the person who started the sign-in nor the one that opened its first page.", content_type = "text/html"),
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
        (status = 403, description = "The browser is neither signed in as the person who started the sign-in nor the one that opened its first page.", content_type = "text/html"),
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

#[cfg(test)]
mod tests {
    use bookclerk_config::redact_str;

    use super::*;

    /// The proof admits a browser to a live sign-in, so no log line may show
    /// it for as long as the sign-in, or an answer kept for it, holds a copy.
    #[test]
    fn a_page_proof_is_scrubbed_while_any_copy_lives() {
        let proof = PageProof::fresh();
        let value = proof.value.clone();
        let line = format!("cookie {PAGE_COOKIE}={value}; Path=/");
        assert!(!redact_str(&line).contains(&value));

        let kept = proof.clone();
        drop(proof);
        assert!(!redact_str(&line).contains(&value));
        drop(kept);
    }
}
