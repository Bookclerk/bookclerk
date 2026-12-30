//! Portal route tests: the typed success bodies (`PortalOk`, `SourceConnected`,
//! `OAuthStartUrl`) and the per-route refusals the document declares, driven
//! through the router with an in-memory library and stub sources.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use bookclerk_config::{Config, IntegrationsConfig};
use bookclerk_library::{LibraryStore, UserRole};
use bookclerk_source::{
    ContentSource, LoginOptions, OAuthProgress, PortalAuthMode, SourceAccount, SourceBrand,
    SourceError, SourceRegistry,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tower::ServiceExt;

use super::{
    portal_spa_router, ConnectedAccount, PortalState, MAX_PACE_BODY_BYTES, SESSION_COOKIE,
};
use crate::portal::sign_in::{SignInAccess, StartedFrom};
use crate::portal::SignInBrowser;
use crate::registry::IntegrationRegistry;
use crate::tickets::session_for_identity;

/// Brand every stub source reports.
const BRAND: SourceBrand = SourceBrand {
    id: "stub",
    name: "Stub",
    bg: "#000000",
    fg: "#ffffff",
    accent: "#111111",
    icon_url: "https://example.invalid/icon",
};

/// The login URL the OAuth stub hands the portal.
const LOGIN_URL: &str = "https://login.example/oauth?state=stub";

/// The id of the [`StubSource`] whose titles are free to take.
const OPEN_STORE: &str = "openbooks";

/// What the `libro` [`StubSource`] may ask an account's owner for.
static COVERS_PERMISSION: std::sync::LazyLock<[bookclerk_source::DeclaredAccountPermission; 1]> =
    std::sync::LazyLock::new(|| {
        [bookclerk_source::DeclaredAccountPermission {
            key: bookclerk_plugin_abi::PermissionKey::parse("covers").unwrap(),
            title: "Look up covers".into(),
            description: "Sends the book's title.".into(),
        }]
    });

/// A source that signs in however the test says, without a store.
struct StubSource {
    /// Display id and alias target (`libro`, `audible`).
    id: &'static str,
    /// Provenance-qualified plugin key.
    key: &'static str,
    /// Portal sign-in mode.
    mode: PortalAuthMode,
    /// When set, every login fails with this store message.
    refusal: Option<&'static str>,
    /// When set, a login stores its account (as a real storefront's login
    /// does) and then the operator stops this user from connecting, before
    /// the login returns.
    stops_member: Option<Arc<std::sync::OnceLock<(LibraryStore, i64)>>>,
}

#[async_trait::async_trait]
impl ContentSource for StubSource {
    fn id(&self) -> &str {
        self.id
    }

    fn plugin_key(&self) -> &str {
        self.key
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        self.mode
    }

    fn offers_open_titles(&self) -> bool {
        self.id == OPEN_STORE
    }

    fn portal_brand(&self) -> SourceBrand {
        BRAND
    }

    fn account_permissions(&self) -> &[bookclerk_source::DeclaredAccountPermission] {
        match self.id {
            "libro" => &COVERS_PERMISSION[..],
            _ => &[],
        }
    }

    async fn login(
        &self,
        scope: &bookclerk_library::SourceScope,
        opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        if let Some(refusal) = self.refusal {
            return Err(SourceError::auth(refusal));
        }
        let account_id = opts.email.unwrap_or_else(|| "oauth-user".into());
        // A login stores the account and its sign-in, as a real
        // storefront's login does, before the portal links it.
        scope
            .upsert_account(&account_id, &opts.marketplace, None, true)
            .await
            .unwrap();
        scope
            .save_source_auth(&account_id, "auth", b"stub-login-token")
            .await
            .unwrap();
        if let Some((library, user_id)) = self.stops_member.as_ref().and_then(|s| s.get()) {
            // `linked@…` stands for an account another login of the same
            // store account connected while this one ran.
            if account_id.starts_with("linked@") {
                let other = library
                    .create_user(bookclerk_library::UserRole::Member, Some("Other"), None)
                    .await
                    .unwrap();
                let identity = library
                    .ensure_local_portal_identity(other.id, None)
                    .await
                    .unwrap();
                library
                    .link_account(identity.id, self.key, &account_id, self.id)
                    .await
                    .unwrap();
            }
            allow_linking(library, *user_id, false).await;
        }
        Ok(SourceAccount {
            account_id,
            source: self.id.into(),
            marketplace: opts.marketplace,
            label: opts.label,
            scan_enabled: true,
        })
    }

    async fn login_with_oauth_progress(
        &self,
        scope: &bookclerk_library::SourceScope,
        opts: LoginOptions,
        on_progress: &(dyn Fn(OAuthProgress) + Send + Sync),
    ) -> bookclerk_source::Result<SourceAccount> {
        on_progress(OAuthProgress::LoginUrl {
            url: LOGIN_URL.into(),
            qr: None,
            session_id: None,
        });
        self.login(scope, opts).await
    }

    async fn list_accounts(
        &self,
        _scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        Err(SourceError::api("the portal stub does not scan"))
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        Err(SourceError::api("the portal stub does not fetch"))
    }
}

/// A password store (`libro`) and an OAuth store (`audible`), both signing in.
fn stores() -> Vec<Arc<dyn ContentSource>> {
    vec![
        Arc::new(StubSource {
            id: "libro",
            key: "test:source-libro",
            mode: PortalAuthMode::Password,
            refusal: None,
            stops_member: None,
        }),
        Arc::new(StubSource {
            id: "audible",
            key: "test:source-audible",
            mode: PortalAuthMode::Oauth,
            refusal: None,
            stops_member: None,
        }),
    ]
}

/// The portal router over an in-memory library, with a signed-in session.
///
/// # Returns
///
/// The router, the library, and the `Cookie` header value of a live session.
async fn harness(sources: Vec<Arc<dyn ContentSource>>) -> (Router, LibraryStore, String) {
    let (app, library, cookie, _) = harness_with_ends(sources).await;
    (app, library, cookie)
}

/// What the portal's sign-in end hook was called with, in order.
type SignInEnds = Arc<std::sync::Mutex<Vec<Option<ConnectedAccount>>>>;

/// [`harness`], with the calls of the sign-in end hook.
async fn harness_with_ends(
    sources: Vec<Arc<dyn ContentSource>>,
) -> (Router, LibraryStore, String, SignInEnds) {
    let (state, library, cookie, ends) = harness_state(sources).await;
    (portal_spa_router(state), library, cookie, ends)
}

/// The state behind [`harness_with_ends`], for a test that serves more than
/// the portal's routes from it.
async fn harness_state(
    sources: Vec<Arc<dyn ContentSource>>,
) -> (PortalState, LibraryStore, String, SignInEnds) {
    // Logins seal their sign-in; a test that reads it back configures (and
    // holds) its own key first.
    if bookclerk_library::require_master_key(None).is_err() {
        let keys = tempfile::tempdir().unwrap();
        bookclerk_library::configure_master_key(keys.path()).unwrap();
        std::mem::forget(keys);
    }
    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    );
    let user = library
        .create_user(UserRole::Member, Some("Reader"), None)
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("Reader"))
        .await
        .unwrap();
    let session = session_for_identity(&library, &IntegrationsConfig::default(), &identity)
        .await
        .unwrap();
    let mut registry = SourceRegistry::new();
    for source in sources {
        registry.register(source);
    }
    let ends = SignInEnds::default();
    let state = PortalState {
        config: Arc::new(RwLock::new(Config::default())),
        library: Arc::new(RwLock::new(library.clone())),
        integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
        sources: Arc::new(RwLock::new(registry)),
        image_src: Arc::new(|url: &str| Some(format!("/signed/{url}"))),
        sign_ins: crate::portal::SignInRoutes::default(),
        on_sign_in_end: {
            let ends = Arc::clone(&ends);
            Arc::new(move |end| ends.lock().unwrap().push(end))
        },
        sign_in_browser: Arc::new(|| Box::pin(async { SignInBrowser::Here })),
        sign_in_gate: Arc::new(OpenGate),
    };
    (state, library, format!("{SESSION_COOKIE}={session}"), ends)
}

/// Waits until the sign-in end hook ran, and answers its calls.
async fn wait_for_end(ends: &SignInEnds) -> Vec<Option<ConnectedAccount>> {
    for _ in 0..500 {
        let calls = ends.lock().unwrap().clone();
        if !calls.is_empty() {
            return calls;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the sign-in never ended");
}

/// A finished login hands its account to the end hook, a password login and
/// a browser one alike, and a refused password login hands it nothing.
#[tokio::test]
async fn a_connected_account_reaches_the_sign_in_end_hook() {
    let (app, _library, cookie, ends) = harness_with_ends(stores()).await;
    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        std::mem::take(&mut *ends.lock().unwrap()),
        vec![Some(ConnectedAccount {
            plugin_key: "test:source-libro".into(),
            account_id: "reader@example.com".into(),
        })]
    );
    let (status, _, _) = call(
        &app,
        "POST",
        "/sources/audible/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(ends.lock().unwrap().is_empty());

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/audible/oauth/start",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        wait_for_end(&ends).await,
        vec![Some(ConnectedAccount {
            plugin_key: "test:source-audible".into(),
            account_id: "oauth-user".into(),
        })]
    );
    // The page that hears of the end finds the account and no open sign-in.
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(body["signing_in"], json!([]));
    assert!(body["connections"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["account_id"] == "oauth-user"));
}

/// Sends one request and decodes its JSON body.
///
/// # Returns
///
/// The status, the response headers and the decoded body.
async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, body)
}

/// The credentials the password tests send.
fn credentials() -> Value {
    let password = ["pass", "word"].concat();
    json!({"email": "reader@example.com", "password": password})
}

/// Logout answers `PortalOk`, expires the cookie, and the session is gone afterwards.
#[tokio::test]
async fn logout_clears_the_cookie_and_ends_the_session() {
    let (app, _library, cookie) = harness(stores()).await;

    let (status, headers, body) = call(&app, "POST", "/logout", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"ok": true}));
    let set_cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(set_cookie.contains("Max-Age=0"), "{set_cookie}");

    let (status, _, body) = call(&app, "GET", "/me", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "session expired"}));

    let (status, _, body) = call(&app, "GET", "/me", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "not signed in"}));

    // Signing out without a session is still a success.
    let (status, _, body) = call(&app, "POST", "/logout", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"ok": true}));
}

/// A password login answers `SourceConnected` on both routes, the link shows
/// under connections, and revoke unlinks it once.
#[tokio::test]
async fn password_login_connects_the_account_and_revoke_unlinks_it() {
    let (app, library, cookie) = harness(stores()).await;
    let connected = json!({
        "ok": true,
        "account_id": "reader@example.com",
        "source": "libro",
        "plugin_key": "test:source-libro",
    });

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, connected);

    // The legacy alias answers the same body.
    let (status, _, body) = call(
        &app,
        "POST",
        "/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, connected);

    let (status, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["connections"].as_array().map(Vec::len), Some(1));
    // Brand logos go out through the daemon's image hook, never as the
    // plugin's remote URL.
    assert_eq!(
        body["connections"][0]["brand"]["logo"],
        "/signed/https://example.invalid/icon"
    );
    let (status, _, body) = call(&app, "GET", "/sources", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["sources"][0]["brand"]["logo"],
        "/signed/https://example.invalid/icon"
    );

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/connections/reader@example.com/revoke",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));
    let account = library
        .list_accounts()
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.account_id == "reader@example.com")
        .unwrap();
    assert_eq!(account.connection_status, "revoked");

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/connections/reader@example.com/revoke",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"error": "account not linked to this identity"})
    );
}

/// A failed credential delete answers 503 and keeps the link (with scanning
/// already off), and the repeated revoke finishes the cleanup instead of
/// answering "not linked".
#[tokio::test]
async fn revoke_keeps_the_link_when_the_credential_delete_fails() {
    use sea_orm::ConnectionTrait;

    let (app, library, cookie) = harness(stores()).await;
    let revoke = "/sources/libro/connections/reader@example.com/revoke";
    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Hide the secrets table so the credential delete fails.
    library
        .db()
        .execute_unprepared("ALTER TABLE encrypted_secrets RENAME TO hidden_secrets")
        .await
        .unwrap();
    let (status, _, body) = call(&app, "POST", revoke, Some(&cookie), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let message = body["error"].as_str().unwrap_or_default();
    assert!(message.starts_with("revoke cleanup failed: "), "{message}");
    let account = library
        .list_accounts()
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.account_id == "reader@example.com")
        .unwrap();
    // Scanning went off before the failed step; the link stays for the retry.
    assert_eq!(account.connection_status, "revoked");
    assert!(!account.scan_enabled);
    let (status, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["connections"].as_array().map(Vec::len), Some(1));

    library
        .db()
        .execute_unprepared("ALTER TABLE hidden_secrets RENAME TO encrypted_secrets")
        .await
        .unwrap();
    let (status, _, body) = call(&app, "POST", revoke, Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"ok": true}));
    let (status, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["connections"].as_array().map(Vec::len), Some(0));
    let account = library
        .list_accounts()
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.account_id == "reader@example.com")
        .unwrap();
    assert_eq!(account.connection_status, "revoked");
}

/// The list Accounts reads leaves out a storefront with nothing to connect;
/// the list Discover reads names it.
#[tokio::test]
async fn catalog_only_storefronts_are_listed_only_when_asked_for() {
    let mut sources = stores();
    sources.push(Arc::new(StubSource {
        id: "lists",
        key: "test:source-lists",
        mode: PortalAuthMode::None,
        refusal: None,
        stops_member: None,
    }));
    let (app, _library, cookie) = harness(sources).await;
    let list = |uri: &'static str| {
        let (app, cookie) = (app.clone(), cookie.clone());
        async move {
            let (status, _, body) = call(&app, "GET", uri, Some(&cookie), None).await;
            assert_eq!(status, StatusCode::OK);
            let mut listed: Vec<(String, String)> = body["sources"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| {
                    let text = |field: &str| s[field].as_str().unwrap().to_string();
                    (text("id"), text("auth"))
                })
                .collect();
            listed.sort();
            listed
        }
    };
    let pair = |id: &str, auth: &str| (id.to_string(), auth.to_string());
    let connectable = vec![pair("audible", "oauth"), pair("libro", "password")];
    assert_eq!(list("/sources").await, connectable);
    assert_eq!(
        list("/sources?include_catalog_only=false").await,
        connectable
    );
    assert_eq!(
        list("/sources?include_catalog_only=true").await,
        [
            pair("audible", "oauth"),
            pair("libro", "password"),
            pair("lists", "none")
        ]
    );
}

/// A store with free titles says so in the list, and the account a
/// patron's free titles are held through is no connection of theirs.
#[tokio::test]
async fn an_open_store_is_listed_as_one_and_shows_no_connection() {
    let mut sources = stores();
    sources.push(Arc::new(StubSource {
        id: OPEN_STORE,
        key: "test:source-openbooks",
        mode: PortalAuthMode::None,
        refusal: None,
        stops_member: None,
    }));
    let (app, library, cookie) = harness(sources).await;
    let all = "/sources?include_catalog_only=true";
    let (_, _, body) = call(&app, "GET", all, Some(&cookie), None).await;
    for source in body["sources"].as_array().unwrap() {
        assert_eq!(source["open_titles"], source["id"] == OPEN_STORE, "{body}");
    }

    let (_, _, me) = call(&app, "GET", "/me", Some(&cookie), None).await;
    let who = |field: &str| me[field].as_str().unwrap().to_string();
    let identity = library
        .get_portal_identity(&who("provider"), &who("external_user_id"))
        .await
        .unwrap()
        .unwrap()
        .id;
    let account = bookclerk_control_plane::open_store_account(
        &library,
        Some(identity),
        "test:source-openbooks",
        OPEN_STORE,
        "us",
    )
    .await
    .unwrap();
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(body["connections"], json!([]), "{body}");
    let route = format!("/sources/{OPEN_STORE}/connections/{account}/scan");
    let on = Some(json!({"enabled": true}));
    let (status, _, body) = call(&app, "POST", &route, Some(&cookie), on).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        json!({"error": "this store keeps no library to check"})
    );
}

/// Each refusal a password login documents carries its exact message.
#[tokio::test]
async fn password_login_refusals_name_their_cause() {
    let mut sources = stores();
    sources.push(Arc::new(StubSource {
        id: "chirp",
        key: "test:source-chirp",
        mode: PortalAuthMode::Password,
        refusal: Some("internal: authentication error: oauth/token failed (401 Unauthorized): {\"error\":\"invalid_grant\"}"),
        stops_member: None,
    }));
    let (app, _library, cookie) = harness(sources).await;

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/login",
        None,
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "not signed in"}));

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/nope/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({"error": "unknown source"}));

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/audible/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"error": "this source uses OAuth; call /oauth/start instead"})
    );

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/chirp/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"error": "internal: authentication error: oauth/token failed (401 Unauthorized): {\"error\":\"invalid_grant\"}"})
    );
}

/// An OAuth start answers `OAuthStartUrl` on both routes and refuses a
/// password source and a signed-out caller.
#[tokio::test]
async fn oauth_start_returns_the_login_url() {
    let (app, _library, cookie) = harness(stores()).await;

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/audible/oauth/start",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let address = body["url"].as_str().unwrap();
    assert_eq!(introduced(&app, address, &cookie).await, LOGIN_URL);
    let host = url::Url::parse(LOGIN_URL).unwrap();
    let (_, _, page) = sign_in_page(&app, "GET", address, Some(&cookie)).await;
    let says = format!("continues at <strong>{}</strong>", host.host_str().unwrap());
    assert!(page.contains(&says), "{page}");

    // The legacy alias answers the same body.
    let (status, _, body) = call(&app, "POST", "/audible/start", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let address = body["url"].as_str().unwrap();
    assert_eq!(introduced(&app, address, &cookie).await, LOGIN_URL);

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/oauth/start",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"error": "this source uses password login; call /login instead"})
    );

    let (status, _, body) = call(&app, "POST", "/sources/audible/oauth/start", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "not signed in"}));
}

/// A catalog-only storefront (no sign-in) is left off the connect list,
/// and both sign-in routes refuse it by name.
#[tokio::test]
async fn a_catalog_only_store_is_not_offered_and_refuses_sign_in() {
    let mut sources = stores();
    sources.push(Arc::new(StubSource {
        id: "bestsellers",
        key: "test:feeds-bestsellers",
        mode: PortalAuthMode::None,
        refusal: None,
        stops_member: None,
    }));
    let (app, _library, cookie) = harness(sources).await;

    let (status, _, body) = call(&app, "GET", "/sources", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert!(!ids.contains(&"bestsellers"), "{ids:?}");
    assert!(ids.contains(&"libro"), "{ids:?}");

    for (path, body) in [
        ("/sources/bestsellers/login", Some(credentials())),
        ("/sources/bestsellers/oauth/start", None),
    ] {
        let (status, _, reply) = call(&app, "POST", path, Some(&cookie), body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(
            reply,
            json!({"error": "this source has no sign-in"}),
            "{path}"
        );
    }
}

/// A member the operator stopped from connecting store accounts is
/// refused on every connect route, and connects again once allowed.
#[tokio::test]
async fn a_member_the_operator_stopped_cannot_connect() {
    let (app, library, cookie) = harness(stores()).await;
    let member = library.list_users().await.unwrap()[0].id;
    allow_linking(&library, member, false).await;
    let refused = json!({"error": "this library's administrator hasn't allowed you to connect store accounts here"});
    for (path, body) in [
        ("/sources/libro/login", Some(credentials())),
        ("/sources/audible/oauth/start", None),
        ("/audible/start", None),
    ] {
        let (status, _, answer) = call(&app, "POST", path, Some(&cookie), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {answer}");
        assert_eq!(answer, refused, "{path}");
    }
    assert!(library.list_accounts().await.unwrap().is_empty());

    allow_linking(&library, member, true).await;
    let (status, _, answer) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

/// A login that finishes after the operator stopped the member leaves no
/// usable account: the account it stored is revoked with scans off and
/// never linked.
#[tokio::test]
async fn a_login_the_operator_stopped_midway_is_taken_back() {
    let _dek = crate::master_key_test_lock().await;
    let keys = tempfile::tempdir().unwrap();
    bookclerk_library::configure_master_key(keys.path()).unwrap();
    let stop = Arc::new(std::sync::OnceLock::new());
    let sources: Vec<Arc<dyn ContentSource>> = vec![Arc::new(StubSource {
        id: "libro",
        key: "test:source-libro",
        mode: PortalAuthMode::Password,
        refusal: None,
        stops_member: Some(Arc::clone(&stop)),
    })];
    let (app, library, cookie) = harness(sources).await;
    let member = library.list_users().await.unwrap()[0].id;
    stop.set((library.clone(), member)).ok().unwrap();

    let (status, _, answer) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    let accounts = library.list_accounts().await.unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].connection_status, "revoked");
    assert!(!accounts[0].scan_enabled);
    let scope = bookclerk_library::SourceScope::new(library.clone(), "test:source-libro", "libro");
    assert!(scope
        .load_source_auth("reader@example.com", "auth")
        .await
        .unwrap()
        .is_none());
    let identity = library
        .ensure_local_portal_identity(member, None)
        .await
        .unwrap();
    assert!(library
        .list_account_links(identity.id)
        .await
        .unwrap()
        .is_empty());

    // The revoked row stays behind. A later login the operator stops the
    // same way finds it there, but the row was not in use, so the new
    // credential is taken back too.
    allow_linking(&library, member, true).await;
    let (status, _, answer) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    let accounts = library.list_accounts().await.unwrap();
    assert_eq!(accounts[0].connection_status, "revoked");
    assert!(scope
        .load_source_auth("reader@example.com", "auth")
        .await
        .unwrap()
        .is_none());
}

/// A refused login never takes back an account another login connected
/// while it ran.
#[tokio::test]
async fn a_refused_login_keeps_an_account_another_login_connected() {
    let _dek = crate::master_key_test_lock().await;
    let keys = tempfile::tempdir().unwrap();
    bookclerk_library::configure_master_key(keys.path()).unwrap();
    let stop = Arc::new(std::sync::OnceLock::new());
    let sources: Vec<Arc<dyn ContentSource>> = vec![Arc::new(StubSource {
        id: "libro",
        key: "test:source-libro",
        mode: PortalAuthMode::Password,
        refusal: None,
        stops_member: Some(Arc::clone(&stop)),
    })];
    let (app, library, cookie) = harness(sources).await;
    let member = library.list_users().await.unwrap()[0].id;
    stop.set((library.clone(), member)).ok().unwrap();

    let (status, _, answer) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some({
            let mut body = credentials();
            body["email"] = json!("linked@example.com");
            body
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    let accounts = library.list_accounts().await.unwrap();
    assert_eq!(accounts.len(), 1);
    assert_ne!(accounts[0].connection_status, "revoked");
    let scope = bookclerk_library::SourceScope::new(library.clone(), "test:source-libro", "libro");
    assert!(scope
        .load_source_auth("linked@example.com", "auth")
        .await
        .unwrap()
        .is_some());
}

/// The pace route stores each mode for a linked account, reports the pace and
/// the next automatic download as they now stand, ends a cool-down, and
/// refuses a body that is not JSON or names an account the caller has not
/// linked.
#[tokio::test]
async fn the_pace_route_sets_each_mode_and_refuses_what_it_should() {
    let (app, library, cookie) = harness(stores()).await;
    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let pace = "/sources/libro/connections/reader@example.com/pace";

    // A custom pace with a download inside its gap: the next automatic
    // download waits for the gap.
    library
        .record_account_download(
            &bookclerk_library::DownloadId::new(),
            "test:source-libro",
            "reader@example.com",
            chrono::Utc::now(),
            None,
            bookclerk_library::DownloadStarter::Host,
        )
        .await
        .unwrap();
    let (status, _, body) = call(
        &app,
        "POST",
        pace,
        Some(&cookie),
        Some(json!({"mode": "custom", "downloads_per_day": 5, "min_gap_seconds": 600})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["mode"], "custom");
    assert_eq!(body["downloads_per_day"], 5);
    assert_eq!(body["min_gap_seconds"], 600);
    assert_eq!(body["custom_downloads_per_day"], 5);
    assert_eq!(body["custom_min_gap_seconds"], 600);
    assert_eq!(body["downloads_last_day"], 1);
    assert!(body["next_automatic_at"].is_string(), "{body}");

    // A cool-down shows until it is cleared; clearing alone needs no mode.
    library
        .extend_account_cooldown(
            "test:source-libro",
            "reader@example.com",
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .unwrap();
    let (status, _, body) = call(
        &app,
        "POST",
        pace,
        Some(&cookie),
        Some(json!({"mode": "unlimited"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["mode"], "unlimited");
    assert!(body["cooldown_until"].is_string(), "{body}");
    assert_eq!(body["custom_downloads_per_day"], Value::Null);
    let (status, _, body) = call(
        &app,
        "POST",
        pace,
        Some(&cookie),
        Some(json!({"clear_cooldown": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["mode"], "unlimited");
    assert_eq!(body["cooldown_until"], Value::Null);
    assert_eq!(body["next_automatic_at"], Value::Null);

    // The alias of the store reaches the same account.
    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/test:source-libro/connections/reader@example.com/pace",
        Some(&cookie),
        Some(json!({"mode": "default"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["mode"], "default");

    // An account the caller has not linked.
    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/connections/someone@example.com/pace",
        Some(&cookie),
        Some(json!({"mode": "default"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"error": "account not linked to this identity"})
    );

    // A body that breaks the rules.
    let (status, _, body) = call(
        &app,
        "POST",
        pace,
        Some(&cookie),
        Some(json!({"mode": "custom"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // A body not declared as JSON.
    let request = Request::builder()
        .method("POST")
        .uri(pace)
        .header(header::COOKIE, &cookie)
        .body(Body::from(r#"{"mode":"default"}"#))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // A body over the cap is refused before it is parsed; one at the cap
    // is read.
    let at_cap = |len: usize| {
        let body = r#"{"mode":"default"}"#;
        format!("{}{body}", " ".repeat(len - body.len()))
    };
    for (len, expected) in [
        (MAX_PACE_BODY_BYTES, StatusCode::OK),
        (MAX_PACE_BODY_BYTES + 1, StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri(pace)
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(at_cap(len)))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected, "{len} bytes");
    }
}

/// The store-sync switch of a store with nothing to sync is refused, and
/// the refusal leaves the stored switch as it was.
#[tokio::test]
async fn the_sync_switch_refuses_a_store_with_nothing_to_sync_before_writing() {
    let (app, library, cookie) = harness(stores()).await;
    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(credentials()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/libro/connections/reader@example.com/personal-sync",
        Some(&cookie),
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let stored = library
        .personal_sync_status("test:source-libro", "reader@example.com")
        .await
        .unwrap();
    assert!(stored.enabled, "the refused request changed nothing");
}

/// A question about an outside service appears once a download asked it, its
/// owner answers it, and signing the account out forgets the answer.
#[tokio::test]
async fn only_the_owner_answers_a_permission_the_plugin_declares() {
    const KEY: &str = "test:source-libro";
    const ACCOUNT: &str = "reader@example.com";
    let (app, library, cookie) = harness(stores()).await;
    let route = "/sources/libro/connections/reader@example.com/permissions/covers";
    let unasked = format!("{route}?question=none");
    let allow = || Some(json!({"enabled": true}));
    let (status, _, body) = call(&app, "POST", &unasked, Some(&cookie), allow()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        json!({"error": "account not linked to this identity"})
    );
    let login = "/sources/libro/login";
    let (status, _, body) = call(&app, "POST", login, Some(&cookie), Some(credentials())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = call(&app, "POST", &unasked, Some(&cookie), allow()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "nothing was asked: {body}");
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(body["connections"][0]["permissions"], json!([]));

    let wants = |permission: &str| {
        bookclerk_plugin_abi::AccountPermission::parse(permission, "covers.example:8443").unwrap()
    };
    let covers = wants("covers");
    // One the plugin does not declare is neither shown nor answered.
    for needed in [&covers, &wants("contacts")] {
        library
            .ask_account_permission(KEY, ACCOUNT, needed)
            .await
            .unwrap();
    }
    let stored = library.account_permissions(KEY, ACCOUNT).await.unwrap();
    let id_of = |permission: &str| {
        let found = stored
            .iter()
            .find(|q| q.about.permission.as_str() == permission);
        found.unwrap().id.as_str().to_owned()
    };
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(
        body["connections"][0]["permissions"],
        json!([{
            "permission": "covers",
            "title": "Look up covers",
            "description": "Sends the book's title.",
            "service": "covers.example:8443",
            "question": id_of("covers"),
            "answer": "asked",
        }])
    );
    let shown = format!("{route}?question={}", id_of("covers"));
    let (status, _, _) = call(&app, "POST", &shown, None, allow()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // A page that showed another question answers nothing.
    for refused in [
        route.to_owned(),
        format!("{route}?question=old"),
        format!(
            "/sources/libro/connections/reader@example.com/permissions/contacts?question={}",
            id_of("contacts")
        ),
    ] {
        let (status, _, body) = call(&app, "POST", &refused, Some(&cookie), allow()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let allowed = library.allowed_account_permissions(KEY, ACCOUNT).await;
        assert_eq!(allowed.unwrap(), []);
    }
    let (status, _, body) = call(&app, "POST", &shown, Some(&cookie), allow()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["answer"], "allowed");
    let allowed = library.allowed_account_permissions(KEY, ACCOUNT).await;
    assert_eq!(allowed.unwrap(), [covers]);

    let revoke = "/sources/libro/connections/reader@example.com/revoke";
    let (status, _, body) = call(&app, "POST", revoke, Some(&cookie), Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let left = library.account_permissions(KEY, ACCOUNT).await.unwrap();
    assert!(left.is_empty());
}

/// A store that runs only on a branch or another node is asked about from
/// what the library pinned, and the answer is taken here.
#[tokio::test]
async fn a_permission_is_answered_where_the_store_is_not_deployed() {
    use bookclerk_control_plane::{pin_plugin_schema, AccountPermissionManifest, SchemaPin};
    const KEY: &str = "test:source-elsewhere";
    let (app, library, cookie) = harness(Vec::new()).await;
    let user = library.list_users().await.unwrap()[0].id;
    let person = library.ensure_local_portal_identity(user, None).await;
    let identity = person.unwrap().id;
    library
        .upsert_account(KEY, "a1", "us", None, true, "elsewhere")
        .await
        .unwrap();
    library
        .link_account(identity, KEY, "a1", "elsewhere")
        .await
        .unwrap();
    let covers = bookclerk_plugin_abi::AccountPermission::parse("covers", "one.example").unwrap();
    library
        .ask_account_permission(KEY, "a1", &covers)
        .await
        .unwrap();
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(body["connections"][0]["permissions"], json!([]), "{body}");

    let declared = [AccountPermissionManifest {
        key: "covers".into(),
        title: "Look up covers".into(),
        description: "Sends the book's title.".into(),
    }];
    let schema = Default::default();
    // The same version pinned again with a question it lacked takes it up.
    for account_permissions in [&[][..], &declared[..]] {
        let pin = SchemaPin {
            plugin_key: KEY,
            manifest_id: "elsewhere",
            package_version: "1.0.0",
            schema: &schema,
            families: &[],
            account_permissions,
            node_id: "node-b",
        };
        let pinned = pin_plugin_schema(&library, &pin).await.unwrap();
        assert_eq!(pinned.schema.account_permissions, account_permissions);
    }
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    let shown = &body["connections"][0]["permissions"][0];
    assert_eq!(shown["title"], "Look up covers", "{body}");
    let route = format!(
        "/sources/elsewhere/connections/a1/permissions/covers?question={}",
        shown["question"].as_str().unwrap()
    );
    let allow = Some(json!({"enabled": true}));
    let (status, _, body) = call(&app, "POST", &route, Some(&cookie), allow).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let allowed = library.allowed_account_permissions(KEY, "a1").await;
    assert_eq!(allowed.unwrap(), [covers]);
}

/// A person turns the checks of their own account off and on; a stranger's
/// or a revoked account is refused and stays as it was.
#[tokio::test]
async fn a_person_chooses_whether_their_account_is_checked_for_new_books() {
    let (app, library, cookie) = harness(stores()).await;
    let route = "/sources/libro/connections/reader@example.com/scan";
    let off = || Some(json!({"enabled": false}));
    let (status, _, body) = call(&app, "POST", route, Some(&cookie), off()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        json!({"error": "account not linked to this identity"})
    );
    let login = "/sources/libro/login";
    let (status, _, body) = call(&app, "POST", login, Some(&cookie), Some(credentials())).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut book = bookclerk_library::NewBook::minimal("L1", "reader@example.com", "us", "Emma");
    book.plugin_key = "test:source-libro".into();
    book.source = "libro".into();
    library.upsert_book(&book).await.unwrap();
    library
        .finish_scan_pass("test:source-libro", "reader@example.com", "", true)
        .await
        .unwrap();
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    let scan = &body["connections"][0]["scan"];
    assert_eq!(scan["enabled"], true, "{body}");
    assert_eq!(scan["title_count"], 1, "{body}");
    assert!(scan["checked_at"].is_string(), "{body}");

    let (status, _, body) = call(&app, "POST", route, Some(&cookie), off()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false, "{body}");
    let stored = library
        .get_account("test:source-libro", "reader@example.com")
        .await
        .unwrap()
        .unwrap();
    assert!(!stored.scan_enabled);
    let (status, _, _) = call(&app, "POST", route, None, off()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // The write itself checks the link: an account another identity has is left alone.
    let account = ("test:source-libro", "reader@example.com");
    let changed = library
        .set_connected_scan_enabled(i64::MAX, account.0, account.1, true)
        .await
        .unwrap();
    assert!(!changed);
    let stored = library.get_account(account.0, account.1).await.unwrap();
    assert!(!stored.unwrap().scan_enabled);
    let bad = Some(json!({"enabled": "yes"}));
    let (status, _, body) = call(&app, "POST", route, Some(&cookie), bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    library
        .revoke_credentials("test:source-libro", "reader@example.com")
        .await
        .unwrap();
    let on = Some(json!({"enabled": true}));
    let (status, _, body) = call(&app, "POST", route, Some(&cookie), on).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let stored = library
        .get_account("test:source-libro", "reader@example.com")
        .await
        .unwrap()
        .unwrap();
    assert!(!stored.scan_enabled, "a revoked account stays off");
}

/// Overrides the "Link store accounts" member control of `user_id`.
async fn allow_linking(library: &bookclerk_library::LibraryStore, user_id: i64, allowed: bool) {
    bookclerk_control_plane::set_member_control_overrides(
        library,
        user_id,
        bookclerk_control_plane::ControlOverrides {
            link_accounts: Some(allowed),
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

/// A browser-sign-in store: it hands out the offered path, serves pages
/// under it, and finishes once the test releases it.
struct SignInStub {
    /// Released when the test is done with the pages.
    finish: Arc<tokio::sync::Notify>,
    /// Every request the host forwarded, as the store saw it.
    seen: Arc<std::sync::Mutex<Vec<bookclerk_source::SignInHttpRequest>>>,
}

#[async_trait::async_trait]
impl ContentSource for SignInStub {
    fn id(&self) -> &str {
        "audible"
    }

    fn plugin_key(&self) -> &str {
        "test:source-audible"
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::Oauth
    }

    fn portal_brand(&self) -> SourceBrand {
        BRAND
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        Err(SourceError::auth("browser sign-in only"))
    }

    async fn login_with_oauth_progress(
        &self,
        _scope: &bookclerk_library::SourceScope,
        opts: LoginOptions,
        on_progress: &(dyn Fn(OAuthProgress) + Send + Sync),
    ) -> bookclerk_source::Result<SourceAccount> {
        let route = opts.sign_in.expect("the portal offers a sign-in path");
        on_progress(OAuthProgress::LoginUrl {
            url: route.path,
            qr: None,
            session_id: Some("stub-session".into()),
        });
        self.finish.notified().await;
        Err(SourceError::auth("the test ended the sign-in"))
    }

    async fn sign_in_request(
        &self,
        session_id: &str,
        request: bookclerk_source::SignInHttpRequest,
    ) -> bookclerk_source::Result<bookclerk_source::SignInHttpResponse> {
        assert_eq!(session_id, "stub-session");
        let target = request.target.clone();
        self.seen.lock().unwrap().push(request);
        if target.ends_with("/fail") {
            return Err(SourceError::api("the store is down"));
        }
        let headers = if target.ends_with("/away") {
            vec![("location".into(), "/api/library/acquire".into())]
        } else {
            vec![
                ("content-type".into(), "text/html".into()),
                ("set-cookie".into(), "store=1".into()),
                ("x-store".into(), "1".into()),
            ]
        };
        Ok(bookclerk_source::SignInHttpResponse {
            status: if target.ends_with("/repeat") {
                307
            } else {
                200
            },
            headers,
            body: b"<form method=post>".to_vec(),
            finished: target.ends_with("/done"),
            form: if target.ends_with("/form") {
                vec![store_form(&target)]
            } else {
                Vec::new()
            },
        })
    }

    async fn list_accounts(
        &self,
        _scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        Ok(Vec::new())
    }

    async fn scan(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        Err(SourceError::api("the sign-in stub does not scan"))
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        Err(SourceError::api("the sign-in stub does not fetch"))
    }
}

/// The form [`SignInStub`] asks the library to show.
fn store_form(action: &str) -> bookclerk_plugin_abi::SignInForm {
    use bookclerk_plugin_abi::{SignInField, SignInFieldKind, SignInFieldOption, SignInForm};
    let field = |name: &str, kind, value: Option<&str>| SignInField {
        name: name.into(),
        label: format!("Store {name}"),
        kind,
        value: value.map(Into::into),
        options: Vec::new(),
    };
    SignInForm {
        action: action.into(),
        note: None,
        error: Some("Your password is <b>wrong</b>".into()),
        fields: vec![
            SignInField {
                options: vec![
                    SignInFieldOption {
                        value: "us".into(),
                        label: "US".into(),
                    },
                    SignInFieldOption {
                        value: "uk".into(),
                        label: "UK".into(),
                    },
                ],
                ..field("region", SignInFieldKind::Choice, Some("uk"))
            },
            field("email", SignInFieldKind::Username, Some("a\"b@example.com")),
            field("password", SignInFieldKind::Password, None),
            field("again", SignInFieldKind::Hidden, Some("1")),
        ],
        submit_label: "Sign in".into(),
        other_label: Some("Use the store's page".into()),
    }
}

/// The `name=value` a page cookie's `Set-Cookie` line gives the browser,
/// once it was set for `path` alone.
fn page_cookie(headers: &HeaderMap, path: &str) -> String {
    let set: Vec<_> = headers.get_all(header::SET_COOKIE).iter().collect();
    assert_eq!(set.len(), 1);
    let line = set[0].to_str().unwrap();
    assert!(line.starts_with("bookclerk_sign_in_page="), "{line}");
    let scope = format!("; Path={path}; HttpOnly; SameSite=Lax; Max-Age=660");
    assert!(line.contains(&scope), "{line}");
    line.split(';').next().unwrap().to_owned()
}

/// Opens the address a started sign-in answered, with the browser's
/// `cookie`, and returns where the library's own page there leads on to, once
/// that page named the plugin and the person.
async fn introduced(app: &Router, address: &str, cookie: &str) -> String {
    let (status, _, _) = sign_in_page(app, "GET", address, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another browser");
    let (status, headers, body) = sign_in_page(app, "GET", address, Some(cookie)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(policy.starts_with("default-src 'none'"), "{policy}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    for says in [
        "The plugin <strong>audible</strong> runs this sign-in",
        "Never enter your Bookclerk password",
        "will be connected to <strong>Reader</strong>",
    ] {
        assert!(body.contains(says), "{says}: {body}");
    }
    let (_, rest) = body.split_once("<a href=\"").expect("a way on");
    let on = rest.split_once('"').expect("an address").0.to_owned();
    if on.starts_with(crate::portal::SIGN_IN_MOUNT) {
        page_cookie(&headers, &on);
    }
    on
}

/// Visits a one-use address and returns the path it sends the browser on to,
/// with the cookie that opens it.
async fn sent_on(app: &Router, address: &str) -> (String, String) {
    let (status, headers, body) = sign_in_page(app, "GET", address, None).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{body}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let path = headers[header::LOCATION].to_str().unwrap().to_owned();
    let cookie = page_cookie(&headers, &path);
    (path, cookie)
}

/// Sends one sign-in page request the way bookclerkd does (the raw target
/// kept beside the routed path) and returns the status, headers and body.
async fn sign_in_page(
    app: &Router,
    method: &str,
    target: &str,
    cookie: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    let headers: Vec<_> = cookie
        .map(|cookie| ("cookie", cookie))
        .into_iter()
        .collect();
    sign_in_page_with(app, method, target, &headers, Body::from("email=a"), true).await
}

/// [`sign_in_page`] with chosen headers and body, and with or without the
/// raw target bookclerkd records.
async fn sign_in_page_with(
    app: &Router,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: Body,
    raw: bool,
) -> (StatusCode, HeaderMap, String) {
    let routed = target
        .strip_prefix("/api/portal")
        .expect("a sign-in target under the portal");
    let mut request = Request::builder().method(method).uri(routed);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(body).unwrap();
    if raw {
        request
            .extensions_mut()
            .insert(crate::portal::RawSignInTarget(target.to_string()));
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// A browser sign-in is served on the library's own origin: the start hands
/// out a path under the sign-in mount, its pages reach the store without the
/// library's cookie, the store's answer loses every field but the safe ones
/// and gains the sandbox policy, escapes are refused, and the path stops
/// answering once the sign-in ends.
#[tokio::test]
async fn browser_sign_in_pages_are_served_by_token() {
    let finish = Arc::new(tokio::sync::Notify::new());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stub: Arc<dyn ContentSource> = Arc::new(SignInStub {
        finish: Arc::clone(&finish),
        seen: Arc::clone(&seen),
    });
    let (app, library, cookie, ends) = harness_with_ends(vec![stub]).await;

    let (status, _, body) = call(
        &app,
        "POST",
        "/sources/audible/oauth/start",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The library's own page comes first, as often as the person opens it.
    let opened = body["url"].as_str().unwrap();
    let page = introduced(&app, opened, &cookie).await;
    assert_eq!(introduced(&app, opened, &cookie).await, page);
    assert_ne!(page, opened);
    let token = page
        .strip_prefix(&format!("{}/", crate::portal::SIGN_IN_MOUNT))
        .unwrap();
    assert_eq!(token.len(), 32, "{page}");

    let (status, headers, body) = sign_in_page(
        &app,
        "POST",
        &format!("{page}/ap/signin?x=1"),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, "<form method=post>");
    assert_eq!(headers[header::CONTENT_TYPE], "text/html");
    // The store's own cookie is dropped; the library's ties the pages to
    // this browser.
    page_cookie(&headers, &page);
    assert!(headers.get("x-store").is_none());
    assert!(headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .starts_with("sandbox "));
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].target, format!("{page}/ap/signin?x=1"));
        assert_eq!(seen[0].body, b"email=a");
        assert!(seen[0].headers.iter().all(|(name, _)| name != "cookie"));
    }

    // A form the store asks for is the library's own page, outside the
    // sandbox, with the store's text as text.
    let (status, headers, body) =
        sign_in_page(&app, "POST", &format!("{page}/form"), Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(policy.starts_with("default-src 'none'"), "{policy}");
    assert!(policy.contains("form-action 'self' https:"), "{policy}");
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    for shown in [
        "<p role=\"alert\"",
        "Your password is &lt;b&gt;wrong&lt;/b&gt;",
        "not your Bookclerk password",
        "<option value=\"uk\" selected>UK</option>",
        "value=\"a&quot;b@example.com\"",
        "autocomplete=\"username\"",
        "autocomplete=\"current-password\"",
        "<input type=\"hidden\" name=\"again\" value=\"1\">",
        "name=\"other\" value=\"1\" formnovalidate",
        "name=\"username.email\"",
        "name=\"password.password\"",
    ] {
        assert!(body.contains(shown), "{shown} is not in {body}");
    }
    seen.lock().unwrap().pop();

    // What the form sends reaches the store under its own names. The second
    // button leaves the credentials out, and a login of the library itself,
    // or one that could not be checked, never gets there.
    let send = |body: &'static str| {
        let (app, target, cookie) = (app.clone(), format!("{page}/repeat"), cookie.clone());
        async move {
            let headers = [("cookie", cookie.as_str())];
            sign_in_page_with(&app, "POST", &target, &headers, Body::from(body), true).await
        }
    };
    let (status, _, _) =
        send("region=uk&username.email=a%40example.com&password.password=p%26w").await;
    // A redirect that would send the form again becomes one that does not.
    assert_eq!(status, StatusCode::SEE_OTHER);
    let sent = seen.lock().unwrap().pop().unwrap();
    assert_eq!(sent.body, b"region=uk&email=a%40example.com&password=p%26w");
    // A password is scrubbed from logs, as typed and as sent on.
    assert!(!bookclerk_config::contains_registered_secret(
        "form pa&ss 71"
    ));
    send("username.email=me&password.password=form+pa%26ss+71").await;
    seen.lock().unwrap().pop().unwrap();
    for quoted in ["form pa&ss 71", "form+pa%26ss+71"] {
        let line = bookclerk_config::redact_str(&format!("refused {quoted}"));
        assert!(!line.contains(quoted), "{line}");
    }
    send("region=uk&username.email=me&password.password=ours&other=1").await;
    let sent = seen.lock().unwrap().pop().unwrap();
    assert_eq!(sent.body, b"region=uk&other=1");
    let before = seen.lock().unwrap().len();
    for (body, refused) in [
        (
            "username.email=me&password.password=ours",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "username.email=me&password.password=often",
            StatusCode::TOO_MANY_REQUESTS,
        ),
        ("password.password=fault", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let (status, _, _) = send(body).await;
        assert_eq!(status, refused, "{body}");
    }
    assert_eq!(seen.lock().unwrap().len(), before);

    // A store answer that redirects out of the path is not served.
    let (status, headers, _) =
        sign_in_page(&app, "GET", &format!("{page}/away"), Some(&cookie)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(headers.get(header::LOCATION).is_none());
    // A target that walks out of the path never reaches the store.
    let (status, _, _) =
        sign_in_page(&app, "GET", &format!("{page}/a/%2e%2e/b"), Some(&cookie)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(seen.lock().unwrap().len(), 2);
    // A store that fails, a form over the cap, and a request whose raw
    // target was not kept (so the routed path, outside the sign-in path,
    // is what is checked) are each refused with a page.
    let (status, headers, _) =
        sign_in_page(&app, "GET", &format!("{page}/fail"), Some(&cookie)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .starts_with("sandbox "));
    let big = Body::from(vec![b'a'; 2 * 1024 * 1024]);
    let (status, _, _) = sign_in_page_with(
        &app,
        "POST",
        &format!("{page}/ap"),
        &[("cookie", &cookie)],
        big,
        true,
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _, _) = sign_in_page_with(
        &app,
        "GET",
        &page,
        &[("cookie", &cookie)],
        Body::empty(),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(seen.lock().unwrap().len(), 3);
    // Another token is not a sign-in.
    let other = format!("{}/{}", crate::portal::SIGN_IN_MOUNT, "0".repeat(32));
    let (status, _, _) = sign_in_page(&app, "GET", &other, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The person it belongs to sees it open; another person does not.
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(body["signing_in"], json!(["audible"]));
    let other = library
        .create_user(UserRole::Member, Some("Other"), None)
        .await
        .unwrap();
    let other = library
        .ensure_local_portal_identity(other.id, None)
        .await
        .unwrap();
    let other = session_for_identity(&library, &IntegrationsConfig::default(), &other)
        .await
        .unwrap();
    let other = format!("{SESSION_COOKIE}={other}");
    let (_, _, body) = call(&app, "GET", "/connections", Some(&other), None).await;
    assert_eq!(body["signing_in"], json!([]));

    // Once the sign-in ends, its path stops answering, and a failed one
    // reports no account.
    finish.notify_one();
    assert_eq!(wait_for_end(&ends).await, vec![None]);
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(body["signing_in"], json!([]));
    for _ in 0..200 {
        let (status, _, _) = sign_in_page(&app, "GET", &page, Some(&cookie)).await;
        if status == StatusCode::NOT_FOUND {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the sign-in path still answers after the sign-in ended");
}

/// Only the browser of the person who started a sign-in is shown its pages:
/// another one, or another person's, gets a refusal and the store hears
/// nothing. A form from the sandbox carries no cookie, so its answer waits
/// for the request that does; a form from another site is refused.
#[tokio::test]
async fn only_the_browser_that_started_a_sign_in_is_shown_its_pages() {
    let finish = Arc::new(tokio::sync::Notify::new());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stub: Arc<dyn ContentSource> = Arc::new(SignInStub {
        finish: Arc::clone(&finish),
        seen: Arc::clone(&seen),
    });
    let (app, library, cookie, ends) = harness_with_ends(vec![stub]).await;
    let start = "/sources/audible/oauth/start";
    let (_, _, body) = call(&app, "POST", start, Some(&cookie), None).await;
    let opened = body["url"].as_str().unwrap().to_owned();
    let page = introduced(&app, &opened, &cookie).await;
    let step = format!("{page}/ap/signin");
    let forwarded = || seen.lock().unwrap().len();

    let other = library
        .create_user(UserRole::Owner, Some("Other"), None)
        .await
        .unwrap();
    let other = library
        .ensure_local_portal_identity(other.id, None)
        .await
        .unwrap();
    let other = session_for_identity(&library, &IntegrationsConfig::default(), &other)
        .await
        .unwrap();
    let other = format!("{SESSION_COOKIE}={other}");
    let html = "text/html,application/xhtml+xml,*/*;q=0.8";
    let stranger: [&[(&str, &str)]; 6] = [
        &[],
        &[("cookie", &other)],
        &[("cookie", "bookclerk_sign_in_page=0")],
        &[("accept", html)],
        &[
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ],
        &[("sec-fetch-mode", "no-cors"), ("sec-fetch-dest", "embed")],
    ];
    for headers in stranger {
        let (status, answer, _) =
            sign_in_page_with(&app, "GET", &opened, headers, Body::empty(), true).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}");
        assert!(answer.get(header::SET_COOKIE).is_none());
        for method in ["GET", "HEAD", "POST"] {
            let (status, answer, _) =
                sign_in_page_with(&app, method, &step, headers, Body::empty(), true).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {headers:?}");
            assert!(answer.get(header::SET_COOKIE).is_none());
        }
    }
    let foreign = [("origin", "https://login.example")];
    let (status, _, _) =
        sign_in_page_with(&app, "POST", &step, &foreign, Body::empty(), true).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(forwarded(), 0);

    // The person's own first page gives their browser the cookie; from then
    // on it is enough.
    let (status, headers, _) = sign_in_page(&app, "GET", &page, Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let browser = page_cookie(&headers, &page);
    let (status, headers, _) = sign_in_page(&app, "GET", &step, Some(&browser)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.get(header::SET_COOKIE).is_none());

    // What a page in the sandbox loads carries no cookie and is served.
    for part in [
        [("sec-fetch-mode", "cors"), ("sec-fetch-dest", "empty")],
        [("sec-fetch-mode", "no-cors"), ("sec-fetch-dest", "script")],
        [("accept", "image/avif,*/*;q=0.8"), ("origin", "null")],
    ] {
        let (status, _, _) =
            sign_in_page_with(&app, "GET", &step, &part, Body::empty(), true).await;
        assert_eq!(status, StatusCode::OK, "{part:?}");
    }

    // A form from the sandbox: the store gets it at once, and the browser
    // fetches the answer once, with its cookie.
    let before = forwarded();
    let sandbox = [("origin", "null")];
    let post = || sign_in_page_with(&app, "POST", &step, &sandbox, Body::from("otp=1"), true);
    let (status, headers, body) = post().await;
    assert_eq!((status, body.as_str()), (StatusCode::SEE_OTHER, ""));
    assert_eq!(headers[header::LOCATION], step.as_str());
    assert_eq!(forwarded(), before + 1);
    assert_eq!(seen.lock().unwrap()[before].body, b"otp=1");
    let (status, _, _) = sign_in_page(&app, "GET", &step, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, headers, body) = sign_in_page(&app, "GET", &step, Some(&browser)).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, "<form method=post>")
    );
    assert!(headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .starts_with("sandbox "));
    assert_eq!(forwarded(), before + 1);
    let (_, _, _) = sign_in_page(&app, "GET", &step, Some(&browser)).await;
    assert_eq!(forwarded(), before + 2, "a kept answer is served once");

    // When the store answers such a form with one the library writes, the
    // browser fetches the library's page.
    let form = format!("{page}/form");
    let (status, headers, _) =
        sign_in_page_with(&app, "POST", &form, &sandbox, Body::from("otp=1"), true).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[header::LOCATION], form.as_str());
    let before = forwarded();
    let (status, headers, body) = sign_in_page(&app, "GET", &form, Some(&browser)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("name=\"password.password\""), "{body}");
    assert!(headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .starts_with("default-src 'none'"));
    assert_eq!(forwarded(), before);

    // The last form's answer outlives the sign-in; the page that says it is
    // done is the library's own and needs no second request.
    let done = format!("{page}/done");
    let (status, _, body) =
        sign_in_page_with(&app, "POST", &done, &sandbox, Body::empty(), true).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("sign-in is done"), "{body}");
    post().await;
    finish.notify_one();
    wait_for_end(&ends).await;
    let (status, _, _) = sign_in_page(&app, "GET", &step, Some(&browser)).await;
    assert_eq!(status, StatusCode::OK);
}

/// The page cookie is `Secure` on the library's `https` address, and not on
/// the local `http` one the desktop app's window has the browser open.
#[test]
fn the_page_cookie_fits_the_address_the_pages_open_on() {
    let stub: Arc<dyn ContentSource> = Arc::new(SignInStub {
        finish: Arc::new(tokio::sync::Notify::new()),
        seen: Arc::new(std::sync::Mutex::new(Vec::new())),
    });
    let (_, route, mut access) = crate::portal::SignInRoutes::default().open(
        stub,
        1,
        std::time::Duration::from_secs(60),
        Some("https://library.example".to_owned()),
        StartedFrom::App,
    );
    let secure = |access: &SignInAccess| {
        let answer = access.give(&route.path, axum::response::Response::default());
        page_cookie(answer.headers(), &route.path);
        let line = answer.headers()[header::SET_COOKIE].to_str().unwrap();
        line.ends_with("; Secure")
    };
    assert!(secure(&access));
    access.open_on("http://localhost:8787");
    assert!(!secure(&access));
}

/// A sign-in the desktop app's window starts opens in the system browser: the
/// answer is a one-use address on the app's localhost origin that leads on to
/// the sign-in, whose last page has the way back to the app. While the app
/// serves no such address, nothing is started.
#[tokio::test]
async fn the_desktop_window_s_sign_in_opens_on_its_localhost_address() {
    let stub: Arc<dyn ContentSource> = Arc::new(SignInStub {
        finish: Arc::new(tokio::sync::Notify::new()),
        seen: Arc::new(std::sync::Mutex::new(Vec::new())),
    });
    let (mut state, _library, cookie, _) = harness_state(vec![stub]).await;
    let start = "/sources/audible/oauth/start";

    state.sign_in_browser = Arc::new(|| Box::pin(async { SignInBrowser::Unreachable }));
    let app = portal_spa_router(state.clone());
    let (status, _, body) = call(&app, "POST", start, Some(&cookie), None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let (_, _, body) = call(&app, "GET", "/connections", Some(&cookie), None).await;
    assert_eq!(body["signing_in"], json!([]));

    state.sign_in_browser =
        Arc::new(|| Box::pin(async { SignInBrowser::System("http://localhost:8787".into()) }));
    let app = portal_spa_router(state);
    let (status, _, body) = call(&app, "POST", start, Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let opened = body["url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://localhost:8787")
        .expect("the app's own address")
        .to_string();
    let (again, browser) = sent_on(&app, &opened).await;
    assert_ne!(again, opened);
    let page = introduced(&app, &again, &browser).await;
    assert_eq!(
        introduced(&app, &again, &browser).await,
        page,
        "the browser can go back"
    );
    let (status, _, _) = sign_in_page(&app, "GET", &opened, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the address works once");
    let (status, _, _) = sign_in_page(&app, "GET", &page, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, body) =
        sign_in_page(&app, "GET", &format!("{page}/done"), Some(&browser)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("href=\"bookclerk://open\""), "{body}");
}

/// A second try at a store replaces the first in the list of open sign-ins,
/// so an abandoned tab doesn't keep the store listed once the second ends;
/// the first still answers.
#[tokio::test]
async fn a_newer_sign_in_replaces_the_earlier_one_in_the_list() {
    let stub: Arc<dyn ContentSource> = Arc::new(SignInStub {
        finish: Arc::new(tokio::sync::Notify::new()),
        seen: Arc::new(std::sync::Mutex::new(Vec::new())),
    });
    let routes = crate::portal::SignInRoutes::default();
    let ttl = std::time::Duration::from_secs(60);
    let (first, ..) = routes.open(Arc::clone(&stub), 1, ttl, None, StartedFrom::Browser);
    let (other, ..) = routes.open(Arc::clone(&stub), 2, ttl, None, StartedFrom::Browser);
    let (second, ..) = routes.open(stub, 1, ttl, None, StartedFrom::Browser);
    assert_eq!(routes.signing_in(1), ["audible"]);
    routes.close(&second);
    assert!(routes.signing_in(1).is_empty());
    assert!(routes.lookup(&first).is_some());
    assert_eq!(routes.signing_in(2), ["audible"]);
    routes.close(&other);
    assert!(routes.signing_in(2).is_empty());
}

/// A key failure answers exactly as the library error it converts to: an
/// invalid nonce is a 400 with the same text, through either error type.
#[test]
fn key_errors_answer_like_their_library_error() {
    let message = "a claim redeem nonce is 64 hex digits";
    let portal = super::PortalError::from(bookclerk_library::KeyError::Invalid(message.into()));
    assert_eq!(portal.status, StatusCode::BAD_REQUEST);
    assert_eq!(portal.message, message);

    let integration =
        crate::error::IntegrationError::from(bookclerk_library::KeyError::Invalid(message.into()));
    assert!(matches!(
        &integration,
        crate::error::IntegrationError::Library(bookclerk_library::LibraryError::Invalid(m))
            if m == message
    ));
    let portal = super::PortalError::from(integration);
    assert_eq!(portal.status, StatusCode::BAD_REQUEST);
    assert!(portal.message.contains(message));
}

/// A clerk starts its person's sign-in with their card: the answer is a
/// path that leads one browser to the sign-in, the list says it is open,
/// and the last page is the library's own, with the way back to the app
/// only for a clerk that is one.
#[tokio::test]
async fn a_clerk_starts_a_sign_in_through_a_one_use_path() {
    let finish = Arc::new(tokio::sync::Notify::new());
    let stub: Arc<dyn ContentSource> = Arc::new(SignInStub {
        finish: Arc::clone(&finish),
        seen: Arc::new(std::sync::Mutex::new(Vec::new())),
    });
    let (state, library, cookie, _) = harness_state(vec![stub]).await;
    let identity = portal_identity(&library, &cookie).await;
    let app = portal_spa_router(state.clone());
    let clerk = crate::portal::clerk_store_router(state)
        .layer(axum::Extension(crate::portal::CardIdentity(identity)));

    for in_app in [true, false] {
        let (status, _, body) = call(
            &clerk,
            "POST",
            "/stores/sign-in",
            None,
            Some(json!({"store": "audible", "app": in_app})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let path = body["path"].as_str().unwrap().to_owned();
        assert!(bookclerk_node_proto::is_sign_in_page_path(&path), "{path}");

        let (_, _, body) = call(&clerk, "GET", "/stores", None, None).await;
        assert_eq!(body["may_connect"], true);
        assert_eq!(body["stores"][0]["id"], "audible");
        assert_eq!(body["stores"][0]["auth"], "browser");
        assert_eq!(body["stores"][0]["signing_in"], true);

        // Asking without visiting does not spend it; the visit does.
        let (status, _, _) = sign_in_page(&app, "HEAD", &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (again, browser) = sent_on(&app, &path).await;
        assert_ne!(again, path);
        let start = introduced(&app, &again, &browser).await;
        let (status, _, _) = sign_in_page(&app, "GET", &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _, _) = sign_in_page(&app, "GET", &start, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, body) = sign_in_page(&app, "GET", &start, Some(&browser)).await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::OK, "<form method=post>")
        );
        let (status, headers, body) =
            sign_in_page(&app, "GET", &format!("{start}/done"), Some(&browser)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("sign-in is done"), "{body}");
        assert_eq!(body.contains("href=\"bookclerk://open\""), in_app, "{body}");
        let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(policy.starts_with("default-src 'none'"), "{policy}");
    }
}

/// The portal identity `cookie`'s session belongs to.
async fn portal_identity(library: &LibraryStore, cookie: &str) -> i64 {
    let token = cookie.split_once('=').unwrap().1;
    crate::tickets::identity_from_session(library, token)
        .await
        .unwrap()
        .unwrap()
        .id
}

/// A clerk's requests follow the Accounts page's rules: a password store
/// connects and is listed, an unknown store, a store that signs in another
/// way and a person the administrator stopped are refused, and a request
/// the daemon added no card to is never served, whatever cookie it carries.
#[tokio::test]
async fn a_clerk_connects_a_password_store_under_the_accounts_rules() {
    // Two plugins under one id: neither can be named, so neither is listed.
    let mut sources = stores();
    for key in ["test:source-twin-a", "test:source-twin-b"] {
        sources.push(Arc::new(StubSource {
            id: "twin",
            key,
            mode: PortalAuthMode::Password,
            refusal: None,
            stops_member: None,
        }));
    }
    let (state, library, cookie, ends) = harness_state(sources).await;
    let identity = portal_identity(&library, &cookie).await;
    let app = portal_spa_router(state.clone());
    let bare = crate::portal::clerk_store_router(state);
    let clerk = bare
        .clone()
        .layer(axum::Extension(crate::portal::CardIdentity(identity)));
    let start = |store: &str| json!({"store": store, "app": true});
    let password = |store: &str| {
        let mut body = credentials();
        body["store"] = json!(store);
        body
    };

    // The password is scrubbed from logs from here on; one too long to be a
    // password reaches no store.
    let mut first = password("libro");
    let typed = ["shelf", "ladder", "lamp"].join("-");
    first["password"] = json!(typed);
    assert!(!bookclerk_config::contains_registered_secret(&typed));
    let (status, _, body) = call(&clerk, "POST", "/stores/password", None, Some(first)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(bookclerk_config::contains_registered_secret(&typed));
    let mut long = credentials();
    long["password"] = json!("x".repeat(1025));
    let (status, _, _) = call(
        &app,
        "POST",
        "/sources/libro/login",
        Some(&cookie),
        Some(long),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(ends.lock().unwrap().len(), 1);
    let (_, _, body) = call(&clerk, "GET", "/stores", None, None).await;
    assert_eq!(
        body["accounts"],
        json!([{"store": "libro", "account_id": "reader@example.com", "label": null, "active": true}])
    );
    let auths: std::collections::BTreeMap<&str, &str> = body["stores"]
        .as_array()
        .unwrap()
        .iter()
        .map(|store| {
            (
                store["id"].as_str().unwrap(),
                store["auth"].as_str().unwrap(),
            )
        })
        .collect();
    let want = [("audible", "browser"), ("libro", "password")];
    assert_eq!(auths, want.into());
    let text = body.to_string();
    assert!(bookclerk_node_proto::parse_clerk_stores(text.as_bytes()).is_some());

    for (path, body) in [
        ("/stores/sign-in", start("nope")),
        ("/stores/sign-in", start("libro")),
        ("/stores/password", password("audible")),
    ] {
        let (status, _, answer) = call(&clerk, "POST", path, None, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {answer}");
    }

    let member = library.list_users().await.unwrap()[0].id;
    allow_linking(&library, member, false).await;
    for (path, body) in [
        ("/stores/sign-in", start("audible")),
        ("/stores/password", password("libro")),
    ] {
        let (status, _, _) = call(&clerk, "POST", path, None, Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    let (_, _, body) = call(&clerk, "GET", "/stores", None, None).await;
    assert_eq!(body["may_connect"], false);

    let (status, _, _) = call(&bare, "GET", "/stores", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
}

/// A gate that holds nothing back; the daemon's own is tested there.
struct OpenGate;

#[async_trait::async_trait]
impl crate::portal::SignInGate for OpenGate {
    async fn begin(
        &self,
        _request: &axum::http::request::Parts,
        _attempt: crate::portal::PortalAttempt<'_>,
    ) -> std::result::Result<Box<dyn crate::portal::CountedAttempt>, crate::portal::GateRefusal>
    {
        Ok(Box::new(Self))
    }

    async fn is_library_login(
        &self,
        _identity_id: i64,
        username: Option<&str>,
        password: &str,
    ) -> std::result::Result<bool, crate::portal::GateRefusal> {
        use crate::portal::GateRefusal;
        match password {
            "ours" => Ok(username == Some("me")),
            "often" => Err(GateRefusal::TooMany(std::time::Duration::from_secs(9))),
            "fault" => Err(GateRefusal::Unavailable),
            _ => Ok(false),
        }
    }
}

#[async_trait::async_trait]
impl crate::portal::CountedAttempt for OpenGate {
    async fn settle(self: Box<Self>, _outcome: crate::portal::AttemptOutcome) {}
}

/// What a caller without a session reads names no database or address,
/// while what they can act on stays.
#[test]
fn faults_before_sign_in_keep_their_detail_to_the_log() {
    use crate::error::IntegrationError;
    use bookclerk_library::LibraryError;
    let answer = |err| {
        let err = super::PortalError::before_sign_in("test", err);
        (err.status, err.message)
    };
    for err in [
        IntegrationError::Library(LibraryError::Schema("table secret_rows".into())),
        IntegrationError::Library(LibraryError::Unavailable("secret_rows deadline".into())),
        IntegrationError::Library(LibraryError::Other(anyhow::anyhow!("secret_rows"))),
        IntegrationError::Other(anyhow::anyhow!("secret_rows")),
    ] {
        let (status, message) = answer(err);
        assert!(!message.contains("secret_rows"), "{status} {message}");
    }
    for err in [
        IntegrationError::message(super::CLAIM_REFUSED),
        IntegrationError::Library(LibraryError::Other(anyhow::anyhow!(super::CLAIM_REFUSED))),
    ] {
        assert_eq!(
            answer(err),
            (StatusCode::BAD_REQUEST, super::CLAIM_REFUSED.to_string())
        );
    }
}

/// An integration whose system never answers a sign-in.
struct Silent;

#[async_trait::async_trait]
impl crate::Integration for Silent {
    fn id(&self) -> &str {
        "silent"
    }

    async fn start(&self, _ctx: crate::IntegrationContext) -> crate::Result<()> {
        Ok(())
    }

    async fn deliver_domain_event(
        &self,
        _event: bookclerk_plugin_abi::DomainEvent,
    ) -> crate::Result<bookclerk_plugin_abi::EventResult> {
        Ok(bookclerk_plugin_abi::EventResult::Ack)
    }

    async fn health(&self) -> crate::Result<crate::IntegrationHealth> {
        Err(crate::error::IntegrationError::message("unused"))
    }

    async fn authenticate_user(
        &self,
        _username: &str,
        _password: &str,
    ) -> crate::Result<crate::ExternalUser> {
        std::future::pending().await
    }
}

/// No answer is an outage: it does not count as a wrong password.
#[tokio::test(start_paused = true)]
async fn an_integration_that_never_answers_a_sign_in_is_an_outage() {
    let typed = format!("probe-{}", std::process::id());
    let err = super::authenticate_in_time(&Silent, "dana", &typed)
        .await
        .expect_err("no answer");
    assert!(
        matches!(err, crate::error::IntegrationError::Unavailable(_)),
        "{err:?}"
    );
    assert_eq!(
        super::refusal_or_fault(&err),
        crate::portal::AttemptOutcome::NotChecked
    );
}
