use super::*;

#[tokio::test]
async fn pkce_happy_path_and_operator_rejected() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_config::{Config, ListenAddrs};
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::{hash_token, LibraryStore, UserRole};
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use chrono::Duration as ChronoDuration;
    use http_body_util::BodyExt;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};
    use tower::ServiceExt;

    use crate::api::AppState;
    use crate::auth::OperatorAuthState;

    let _dek = test_dek().await;
    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    );
    let mut cfg = Config::default();
    cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
    cfg.daemon.auth.enabled = true;
    cfg.integrations.public_origin = Some(String::from("http://127.0.0.1:8787"));
    let state = Arc::new(AppState {
        config: Arc::new(RwLock::new(cfg)),
        library: Arc::new(RwLock::new(library.clone())),
        database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
        job_notify: Arc::new(Notify::new()),
        capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
        job_runtime: Arc::new(RwLock::new(())),
        work_lock: Mutex::new(()),
        discover_gate: Arc::new(Semaphore::new(1)),
        work_vectors: Arc::default(),
        taste_jobs: Default::default(),
        integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
        sources: Arc::new(RwLock::new(SourceRegistry::new())),
        destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
        auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
            "oidc-op-token".into(),
            12,
            true,
            5,
            30,
        )))),
        reload_lock: Mutex::new(()),
        listen_reload: Arc::new(Notify::new()),
        last_bound_listen: RwLock::new(None),
        bound_addrs: RwLock::default(),
        tray: RwLock::new(None),
        tray_handoff: Mutex::new(None),
        deployment_runtime: std::sync::OnceLock::new(),
        node_api_tls_bound: std::sync::Mutex::default(),
        catalog_lease: Default::default(),
        library_swaps: tokio::sync::watch::Sender::new(0),
        covers: Arc::new(crate::covers::CoverService::detached()),
        samples: Arc::new(crate::samples::SampleService::detached()),
        hooks: std::sync::OnceLock::new(),
    });
    let user = library
        .create_user_with_login(UserRole::Member, Some("Abs User"), Some("absuser"), None)
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("Abs User"))
        .await
        .unwrap();
    let portal_raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&portal_raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    let portal_cookie = format!("{PORTAL_SESSION_COOKIE}={portal_raw}");

    library
        .insert_oidc_client(
            "audiobookshelf",
            None,
            &[
                String::from("http://127.0.0.1:13378/auth/openid/callback"),
                String::from("http://localhost:13378/auth/openid/callback"),
            ],
            Some("Audiobookshelf"),
            true,
            &["openid".into(), "profile".into(), "email".into()],
            true,
            None,
        )
        .await
        .unwrap();

    let app = crate::api::router(state.clone(), None);

    // Operator bearer cannot authorize.
    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/oidc/authorize?client_id=audiobookshelf&redirect_uri=http%3A%2F%2F127.0.0.1%3A13378%2Fauth%2Fopenid%2Fcallback&response_type=code&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&scope=openid")
                .header(header::AUTHORIZATION, "Bearer oidc-op-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let authz = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/oidc/authorize?client_id=audiobookshelf&redirect_uri=http%3A%2F%2F127.0.0.1%3A13378%2Fauth%2Fopenid%2Fcallback&response_type=code&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&scope=openid")
                .header(header::COOKIE, &portal_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authz.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = authz
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let code = loc
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();

    // The consent form: deny sends the client `access_denied`, allow a code.
    let consent = |answer: &str| {
        Request::builder()
            .method("POST")
            .uri("/oidc/authorize")
            .header(header::COOKIE, &portal_cookie)
            .header(header::ORIGIN, "http://127.0.0.1:8787")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!(
                "client_id=audiobookshelf&redirect_uri=http%3A%2F%2F127.0.0.1%3A13378%2Fauth%2Fopenid%2Fcallback&response_type=code&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&scope=openid&state=s1&consent={answer}"
            )))
            .unwrap()
    };
    for (answer, expected) in [("deny", "error=access_denied"), ("allow", "code=")] {
        let answered = app.clone().oneshot(consent(answer)).await.unwrap();
        assert_eq!(
            answered.status(),
            StatusCode::TEMPORARY_REDIRECT,
            "{answer}"
        );
        let to = answered
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        assert!(
            to.starts_with("http://127.0.0.1:13378/auth/openid/callback?")
                && to.contains(expected)
                && to.contains("state=s1"),
            "{answer}: {to}"
        );
    }

    let token_body = format!(
        "grant_type=authorization_code&code={code}&redirect_uri=http%3A%2F%2F127.0.0.1%3A13378%2Fauth%2Fopenid%2Fcallback&client_id=audiobookshelf&code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
    );
    let tok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/oidc/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(token_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tok.status(), StatusCode::OK);
    let json =
        String::from_utf8(tok.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(json.contains("access_token"));
    assert!(json.contains("id_token"));
    assert!(json.contains("refresh_token"));
}

/// Installs the shared test key, which seals the signing key, and keeps
/// other tests from replacing it while the guard lives.
pub(super) async fn test_dek() -> tokio::sync::MutexGuard<'static, ()> {
    let guard = bookclerkd_core::test_support::process_dek_lock().await;
    bookclerk_library::master_key::ensure_shared_test_dek();
    guard
}

pub(super) async fn oidc_test_state() -> (Arc<AppState>, bookclerk_library::LibraryStore) {
    use bookclerk_config::{Config, ListenAddrs};
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::LibraryStore;
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

    use crate::api::AppState;
    use crate::auth::OperatorAuthState;

    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap(),
    );
    let mut cfg = Config::default();
    cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
    cfg.daemon.auth.enabled = true;
    let state = Arc::new(AppState {
        config: Arc::new(RwLock::new(cfg)),
        library: Arc::new(RwLock::new(library.clone())),
        database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
        job_notify: Arc::new(Notify::new()),
        capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
        job_runtime: Arc::new(RwLock::new(())),
        work_lock: Mutex::new(()),
        discover_gate: Arc::new(Semaphore::new(1)),
        work_vectors: Arc::default(),
        taste_jobs: Default::default(),
        integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
        sources: Arc::new(RwLock::new(SourceRegistry::new())),
        destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
        auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
            "oidc-op-token".into(),
            12,
            true,
            5,
            30,
        )))),
        reload_lock: Mutex::new(()),
        listen_reload: Arc::new(Notify::new()),
        last_bound_listen: RwLock::new(None),
        bound_addrs: RwLock::default(),
        tray: RwLock::new(None),
        tray_handoff: Mutex::new(None),
        deployment_runtime: std::sync::OnceLock::new(),
        node_api_tls_bound: std::sync::Mutex::default(),
        catalog_lease: Default::default(),
        library_swaps: tokio::sync::watch::Sender::new(0),
        covers: Arc::new(crate::covers::CoverService::detached()),
        samples: Arc::new(crate::samples::SampleService::detached()),
        hooks: std::sync::OnceLock::new(),
    });
    (state, library)
}

pub(super) async fn json_body(res: axum::http::Response<axum::body::Body>) -> serde_json::Value {
    use http_body_util::BodyExt;
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| serde_json::json!({ "raw": String::from_utf8_lossy(&bytes) }))
}

/// The PluginKey of the Audiobookshelf plugin these tests enroll.
const ABS_KEY: &str = "path:file:///opt/plugins/audiobookshelf#audiobookshelf";

fn abs_oidc_sync() -> PluginOidcSync {
    PluginOidcSync {
        plugin_id: String::from(ABS_KEY),
        client_id: String::from("audiobookshelf"),
        display_name: String::from("Audiobookshelf"),
        callback_path: String::from("/auth/openid/callback"),
        origin_config_key: String::from("integrations.audiobookshelf.base_url"),
        issue_refresh_token: true,
        default_scopes: vec!["openid".into(), "profile".into()],
    }
}

/// Writes `base_url` on the Audiobookshelf plugin's default instance
/// document, pinning a minimal schema first: that document is where the
/// OIDC sync reads the server origin from.
async fn set_abs_base_url(library: &bookclerk_library::LibraryStore, base_url: &str) {
    use bookclerk_control_plane::{
        ensure_plugin_instance, import_instance_config_if_absent, load_instance_config,
        pin_plugin_schema, replace_instance_config, set_setting, ConfigActor,
        PluginInstanceConfigV1, SchemaPin, SettingValue,
    };
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingsSchema};

    let schema = SettingsSchema::new(vec![SettingSpec {
        key: "base_url".into(),
        label: "Base URL".into(),
        kind: SettingKind::String,
        values: Vec::new(),
        default: None,
        required: false,
        description: None,
        columns: Vec::new(),
        network: None,
        default_port: None,
        generated: false,
    }]);
    pin_plugin_schema(
        library,
        &SchemaPin {
            plugin_key: ABS_KEY,
            manifest_id: "audiobookshelf",
            package_version: "0.1.0",
            schema: &schema,
            families: &[],
            account_permissions: &[],
            node_id: "host-test",
        },
    )
    .await
    .expect("pin schema");
    let actor = ConfigActor::Bootstrap;
    let instance = ensure_plugin_instance(library, &actor, ABS_KEY)
        .await
        .expect("instance");
    let mut body = PluginInstanceConfigV1::empty();
    set_setting(
        &mut body,
        "base_url",
        Some(SettingValue::String(base_url.into())),
    );
    match load_instance_config(library, &instance.id).await {
        Ok(document) => {
            replace_instance_config(
                library,
                &ConfigActor::Operator { id: "test".into() },
                &instance.id,
                &schema,
                document.revision,
                &body,
                &format!("abs-base-url-{}", document.revision),
            )
            .await
            .expect("replace");
        }
        Err(_) => {
            import_instance_config_if_absent(
                library,
                &actor,
                &instance.id,
                &schema,
                &body,
                "import-abs-base-url",
            )
            .await
            .expect("import");
        }
    }
}

#[tokio::test]
async fn plugin_oidc_sync_skips_uninstalled_and_starts_disabled() {
    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    sync_plugin_oidc_clients_with(&state, &[]).await.unwrap();
    assert!(library
        .get_oidc_client("audiobookshelf")
        .await
        .unwrap()
        .is_none());

    set_abs_base_url(&library, "http://127.0.0.1:13378").await;
    sync_plugin_oidc_clients_with(&state, &[abs_oidc_sync()])
        .await
        .unwrap();
    let seeded = library
        .get_oidc_client("audiobookshelf")
        .await
        .unwrap()
        .unwrap();
    assert!(!seeded.enabled);
    assert_eq!(seeded.plugin_id.as_deref(), Some(ABS_KEY));
    assert!(!seeded.has_secret());
    assert_eq!(
        seeded.redirect_uris,
        vec![
            String::from("http://127.0.0.1:13378/auth/openid/callback"),
            String::from("http://localhost:13378/auth/openid/callback"),
        ]
    );

    library
        .update_oidc_client(
            "audiobookshelf",
            &seeded.redirect_uris,
            Some("Custom name"),
            false,
            &["openid".into()],
            true,
            Some(Some(hash_token("keep-me"))),
        )
        .await
        .unwrap();
    set_abs_base_url(&library, "https://abs.home:13378").await;
    sync_plugin_oidc_clients_with(&state, &[abs_oidc_sync()])
        .await
        .unwrap();
    let row = library
        .get_oidc_client("audiobookshelf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.name.as_deref(), Some("Custom name"));
    assert!(row.enabled);
    assert!(!row.issue_refresh_token);
    assert_eq!(row.allowed_scopes, vec!["openid"]);
    assert_eq!(
        row.redirect_uris,
        vec![String::from("https://abs.home:13378/auth/openid/callback")]
    );
    assert_eq!(
        row.client_secret_hash.as_deref(),
        Some(hash_token("keep-me").as_str())
    );
}

/// Another plugin's template for Audiobookshelf's client id.
fn colliding_oidc_sync() -> PluginOidcSync {
    PluginOidcSync {
        plugin_id: String::from("npm:https://registry.npmjs.org/#audiobookshelf"),
        client_id: String::from("audiobookshelf"),
        display_name: String::from("Other"),
        callback_path: String::from("/callback"),
        origin_config_key: String::from("integrations.audiobookshelf.base_url"),
        issue_refresh_token: false,
        default_scopes: vec!["openid".into()],
    }
}

/// Two plugins that claim one new client id: neither gets it, and every
/// other plugin's client is still made.
#[tokio::test]
async fn plugin_oidc_sync_skips_a_client_id_two_plugins_claim() {
    let (state, library) = oidc_test_state().await;
    let mut other = abs_oidc_sync();
    other.client_id = String::from("unrelated");
    sync_plugin_oidc_clients_with(&state, &[colliding_oidc_sync(), abs_oidc_sync(), other])
        .await
        .unwrap();
    assert!(library
        .get_oidc_client("audiobookshelf")
        .await
        .unwrap()
        .is_none());
    assert!(library
        .get_oidc_client("unrelated")
        .await
        .unwrap()
        .is_some());
}

/// An installed package that claims another plugin's existing client id
/// neither takes it nor stops its redirects from being refreshed.
#[tokio::test]
async fn plugin_oidc_sync_keeps_refreshing_a_claimed_client() {
    let (state, library) = oidc_test_state().await;
    set_abs_base_url(&library, "http://127.0.0.1:13378").await;
    sync_plugin_oidc_clients_with(&state, &[abs_oidc_sync()])
        .await
        .unwrap();
    set_abs_base_url(&library, "https://abs.home:13378").await;
    sync_plugin_oidc_clients_with(&state, &[colliding_oidc_sync(), abs_oidc_sync()])
        .await
        .unwrap();
    let row = library
        .get_oidc_client("audiobookshelf")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.plugin_id.as_deref(), Some(ABS_KEY));
    assert_eq!(
        row.redirect_uris,
        vec![String::from("https://abs.home:13378/auth/openid/callback")]
    );
}

/// `origin_config_key` reads the declaring plugin's own settings only.
#[tokio::test]
async fn plugin_oidc_origin_comes_from_the_declaring_plugin() {
    let (state, library) = oidc_test_state().await;
    set_abs_base_url(&library, "https://abs.home:13378").await;
    let mut borrower = colliding_oidc_sync();
    borrower.client_id = String::from("borrower");
    sync_plugin_oidc_clients_with(&state, &[borrower])
        .await
        .unwrap();
    let row = library.get_oidc_client("borrower").await.unwrap().unwrap();
    assert!(row.redirect_uris.is_empty(), "{:?}", row.redirect_uris);
}

#[tokio::test]
async fn disabled_client_cannot_authorize() {
    use axum::body::Body;
    use axum::http::Request;
    use bookclerk_library::UserRole;
    use tower::ServiceExt;

    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    library
        .insert_oidc_client(
            "player",
            None,
            &[String::from("https://player.example/callback")],
            Some("Player"),
            true,
            &["openid".into()],
            false,
            None,
        )
        .await
        .unwrap();
    let user = library
        .create_user_with_login(UserRole::Member, Some("Abs User"), Some("absuser"), None)
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("Abs User"))
        .await
        .unwrap();
    let portal_raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&portal_raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    let app = crate::api::router(state, None);
    let authz = app
        .oneshot(
            Request::builder()
                .uri("/oidc/authorize?client_id=player&redirect_uri=https%3A%2F%2Fplayer.example%2Fcallback&response_type=code&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&scope=openid")
                .header(header::COOKIE, format!("{PORTAL_SESSION_COOKIE}={portal_raw}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authz.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn plugin_client_redirects_are_read_only_and_cannot_be_deleted() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    library
        .upsert_plugin_oidc_client(
            "audiobookshelf",
            "audiobookshelf",
            "Audiobookshelf",
            "integrations.audiobookshelf.base_url",
            &[String::from("http://127.0.0.1:13378/auth/openid/callback")],
            true,
            &["openid".into(), "profile".into()],
        )
        .await
        .unwrap();
    let app = crate::api::router(state, None);
    let updated = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/clients/audiobookshelf")
                .header(header::AUTHORIZATION, "Bearer oidc-op-token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "name": "ABS",
                        "redirect_uris": ["https://evil.example/callback"],
                        "confidential": false,
                        "issue_refresh_token": true,
                        "allowed_scopes": ["openid", "profile"],
                        "enabled": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let body = json_body(updated).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(
        body["redirect_uris"][0],
        "http://127.0.0.1:13378/auth/openid/callback"
    );
    assert_eq!(body["plugin_id"], "audiobookshelf");

    let deleted = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/auth/oidc/clients/audiobookshelf")
                .header(header::AUTHORIZATION, "Bearer oidc-op-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::CONFLICT);
}

/// Token-endpoint refusals are RFC 6749 JSON bodies with the matching
/// status, even for a client that asks for no particular media type.
#[tokio::test]
async fn token_errors_are_rfc6749_json() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let _dek = test_dek().await;
    let (state, _library) = oidc_test_state().await;
    let app = crate::api::router(state, None);
    for (body, content_type, status, error) in [
        (
            "grant_type=&code=c",
            "application/x-www-form-urlencoded",
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            "grant_type=password&username=a&password=b",
            "application/x-www-form-urlencoded",
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
        ),
        (
            "grant_type=refresh_token&refresh_token=not-a-token",
            "application/x-www-form-urlencoded",
            StatusCode::BAD_REQUEST,
            "invalid_grant",
        ),
        (
            "grant_type=authorization_code&redirect_uri=https%3A%2F%2Fa.example%2Fcb&client_id=nobody&code_verifier=v",
            "application/x-www-form-urlencoded",
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            "grant_type=authorization_code&code=c&redirect_uri=https%3A%2F%2Fa.example%2Fcb&client_id=nobody&code_verifier=v",
            "application/x-www-form-urlencoded",
            StatusCode::UNAUTHORIZED,
            "invalid_client",
        ),
        (
            "grant_type=authorization_code&code=c&redirect_uri=https%3A%2F%2Fa.example%2Fcb&client_id=bookclerk-clerk&code_verifier=v",
            "application/x-www-form-urlencoded",
            StatusCode::UNAUTHORIZED,
            "invalid_client",
        ),
        (
            r#"{"grant_type":"refresh_token"}"#,
            "application/json",
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oidc/token")
                    .header(header::CONTENT_TYPE, content_type)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), status, "{body}");
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "application/json",
            "{body}"
        );
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store", "{body}");
        let json = json_body(res).await;
        assert_eq!(json["error"], error, "{body}: {json}");
        assert!(json["error_description"].is_string(), "{body}: {json}");
    }
}

/// Each token-endpoint check answers the RFC 6749 code it names: a
/// client that fails to authenticate is `invalid_client`, a code or
/// refresh token that does not hold is `invalid_grant`.
#[tokio::test]
async fn token_checks_answer_their_rfc6749_codes() {
    use axum::body::Body;
    use axum::http::Request;
    use bookclerk_library::{NewOidcRefreshGrant, OidcAuthCode, UserRole, UserStatus};
    use tower::ServiceExt;

    const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    const REDIRECT: &str = "https://player.example/callback";
    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    let scopes = [String::from("openid")];
    let uris = [String::from(REDIRECT)];
    for (id, secret, refresh, enabled) in [
        ("conf", Some(hash_token("s3cret")), true, true),
        ("pub", None, false, true),
        ("off", None, true, false),
    ] {
        library
            .insert_oidc_client(
                id,
                secret.as_deref(),
                &uris,
                None,
                refresh,
                &scopes,
                enabled,
                None,
            )
            .await
            .unwrap();
    }
    let user = library
        .create_user_with_profile(UserRole::Member, Some("A"), Some("a"), None, None)
        .await
        .unwrap();
    let gone = library
        .create_user_with_profile(UserRole::Member, Some("B"), Some("b"), None, None)
        .await
        .unwrap();
    library
        .set_user_status(gone.id, UserStatus::Disabled)
        .await
        .unwrap();
    let expires = Utc::now() + ChronoDuration::minutes(5);
    let challenge = pkce_s256_challenge(VERIFIER);
    for (code, client, user_id, method) in [
        ("c-redirect", "conf", user.id, "S256"),
        ("c-pkce", "conf", user.id, "S256"),
        ("c-plain", "conf", user.id, "plain"),
        ("c-disabled", "pub", gone.id, "S256"),
        ("c-ok", "pub", user.id, "S256"),
    ] {
        library
            .insert_oidc_auth_code(
                &hash_token(code),
                OidcAuthCode {
                    client_id: client.into(),
                    user_id,
                    redirect_uri: REDIRECT.into(),
                    code_challenge: challenge.clone(),
                    code_challenge_method: method.into(),
                    scope: "openid".into(),
                    session_id: None,
                },
                bookclerk_library::OidcCodeClient::BuiltIn,
                expires,
            )
            .await
            .unwrap();
    }
    let later = Utc::now() + ChronoDuration::days(1);
    // A refresh token is its grant's id and a secret, 32 hex digits each.
    let refresh_token =
        |grant: char| format!("{}.{}", grant.to_string().repeat(32), "0".repeat(32));
    let (r_conf, r_pub, r_off) = (refresh_token('a'), refresh_token('b'), refresh_token('c'));
    for (token, client) in [(&r_conf, "conf"), (&r_pub, "pub"), (&r_off, "off")] {
        // The code each grant was issued for.
        let code_hash = hash_token(&format!("code of {token}"));
        library
            .insert_oidc_auth_code(
                &code_hash,
                OidcAuthCode {
                    client_id: client.into(),
                    user_id: user.id,
                    redirect_uri: REDIRECT.into(),
                    code_challenge: challenge.clone(),
                    code_challenge_method: "S256".into(),
                    scope: "openid".into(),
                    session_id: None,
                },
                bookclerk_library::OidcCodeClient::BuiltIn,
                expires,
            )
            .await
            .unwrap();
        let stored = library
            .insert_oidc_refresh_grant(&NewOidcRefreshGrant {
                grant_hash: &hash_token(&token[..32]),
                token_hash: &hash_token(token),
                code_hash: &code_hash,
                client_id: client,
                user_id: user.id,
                session_id: None,
                scope: "openid",
                expires_at: later,
            })
            .await
            .unwrap();
        assert!(stored, "{client}");
    }
    let app = crate::api::router(state, None);
    let redirect = "https%3A%2F%2Fplayer.example%2Fcallback";
    let code = |code: &str, client: &str, extra: &str| {
        format!(
            "grant_type=authorization_code&code={code}&redirect_uri={redirect}&client_id={client}&code_verifier={VERIFIER}{extra}"
        )
    };
    let cases = [
        (code("c-x", "conf", "&client_secret=wrong"), StatusCode::UNAUTHORIZED, "invalid_client"),
        (code("c-x", "off", ""), StatusCode::UNAUTHORIZED, "invalid_client"),
        (code("c-unknown", "conf", "&client_secret=s3cret"), StatusCode::BAD_REQUEST, "invalid_grant"),
        (
            code("c-redirect", "conf", "&client_secret=s3cret")
                .replace("callback&", "other&"),
            StatusCode::BAD_REQUEST,
            "invalid_grant",
        ),
        (
            code("c-pkce", "conf", "&client_secret=s3cret").replace(VERIFIER, "not-the-verifier"),
            StatusCode::BAD_REQUEST,
            "invalid_grant",
        ),
        (code("c-plain", "conf", "&client_secret=s3cret"), StatusCode::BAD_REQUEST, "invalid_grant"),
        (code("c-disabled", "pub", ""), StatusCode::BAD_REQUEST, "invalid_grant"),
        (
            format!("grant_type=authorization_code&code=c&client_id=pub&code_verifier={VERIFIER}"),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            format!("grant_type=authorization_code&code=c&redirect_uri={redirect}&code_verifier={VERIFIER}"),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            format!("grant_type=authorization_code&code=c&redirect_uri={redirect}&client_id=pub"),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        ("grant_type=refresh_token".to_string(), StatusCode::BAD_REQUEST, "invalid_request"),
        (
            format!("grant_type=refresh_token&refresh_token={r_conf}&client_id=pub"),
            StatusCode::BAD_REQUEST,
            "invalid_grant",
        ),
        (
            format!("grant_type=refresh_token&refresh_token={r_pub}"),
            StatusCode::BAD_REQUEST,
            "invalid_grant",
        ),
        (
            format!("grant_type=refresh_token&refresh_token={r_conf}&client_secret=wrong"),
            StatusCode::UNAUTHORIZED,
            "invalid_client",
        ),
        (
            format!("grant_type=refresh_token&refresh_token={r_off}"),
            StatusCode::UNAUTHORIZED,
            "invalid_client",
        ),
    ];
    for (body, status, error) in cases {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oidc/token")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), status, "{body}");
        let json = json_body(res).await;
        assert_eq!(json["error"], error, "{body}: {json}");
    }
    // The checks pass for a good code and a good refresh token.
    for body in [
        code("c-ok", "pub", ""),
        format!(
            "grant_type=refresh_token&refresh_token={r_conf}&client_id=conf&client_secret=s3cret"
        ),
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/oidc/token")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{body}");
    }
}

#[tokio::test]
async fn client_create_returns_secret_once_and_list_omits_it() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let _dek = test_dek().await;
    let (state, _library) = oidc_test_state().await;
    let app = crate::api::router(state, None);
    let create = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/oidc/clients")
                .header(header::AUTHORIZATION, "Bearer oidc-op-token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "client_id": "player",
                        "name": "Player",
                        "redirect_uris": ["https://player.example/callback"],
                        "confidential": true,
                        "issue_refresh_token": true,
                        "allowed_scopes": ["openid", "profile", "email"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create.status(), StatusCode::OK);
    let created = json_body(create).await;
    assert_eq!(created["client_id"], "player");
    assert_eq!(created["confidential"], true);
    let secret = created["client_secret"].as_str().expect("plaintext once");
    assert!(secret.len() >= 16);

    let listed = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/clients")
                .header(header::AUTHORIZATION, "Bearer oidc-op-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let list_json = json_body(listed).await;
    assert_eq!(list_json["clients"][0]["client_id"], "player");
    assert!(list_json["clients"][0].get("client_secret").is_none());
    assert_eq!(list_json["clients"][0]["has_secret"], true);

    let rotated = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/oidc/clients/player/rotate-secret")
                .header(header::AUTHORIZATION, "Bearer oidc-op-token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rotated.status(), StatusCode::OK);
    let rotated_json = json_body(rotated).await;
    let new_secret = rotated_json["client_secret"].as_str().unwrap();
    assert_ne!(new_secret, secret);
}

#[tokio::test]
async fn mint_tokens_honors_refresh_flag_and_email_scope() {
    use axum::body::Body;
    use axum::http::Request;
    use bookclerk_library::UserRole;
    use chrono::Duration as ChronoDuration;
    use tower::ServiceExt;

    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    library
        .insert_oidc_client(
            "no-refresh",
            None,
            &[String::from("https://player.example/callback")],
            Some("No refresh"),
            false,
            &["openid".into(), "email".into()],
            true,
            None,
        )
        .await
        .unwrap();
    let user = library
        .create_user_with_profile(
            UserRole::Member,
            Some("Abs User"),
            Some("absuser"),
            Some("abs@example.com"),
            None,
        )
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("Abs User"))
        .await
        .unwrap();
    let portal_raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&portal_raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    let portal_cookie = format!("{PORTAL_SESSION_COOKIE}={portal_raw}");
    let app = crate::api::router(state, None);

    let authz = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/oidc/authorize?client_id=no-refresh&redirect_uri=https%3A%2F%2Fplayer.example%2Fcallback&response_type=code&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&scope=openid%20email")
                .header(header::COOKIE, &portal_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authz.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = authz
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let code = loc
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    let tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/oidc/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fplayer.example%2Fcallback&client_id=no-refresh&code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tok.status(), StatusCode::OK);
    let json = json_body(tok).await;
    assert!(json.get("refresh_token").is_none(), "{json:?}");
    assert_eq!(json["scope"], "openid email");
    let access = json["access_token"].as_str().unwrap();
    let info = app
        .oneshot(
            Request::builder()
                .uri("/oidc/userinfo")
                .header(header::AUTHORIZATION, format!("Bearer {access}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(info.status(), StatusCode::OK);
    let info_json = json_body(info).await;
    assert_eq!(info_json["email"], "abs@example.com");
    assert!(info_json.get("name").is_none());
}

/// Runs the authorization-code flow for `user` against the client `client_id`
/// with `scope`, then returns the ID token's payload and the userinfo body.
async fn id_token_and_userinfo(
    state: Arc<AppState>,
    library: &bookclerk_library::LibraryStore,
    client_id: &str,
    user_id: i64,
    scope: &str,
) -> (serde_json::Value, serde_json::Value) {
    use axum::body::Body;
    use axum::http::Request;
    use chrono::Duration as ChronoDuration;
    use tower::ServiceExt;

    let identity = library
        .ensure_local_portal_identity(user_id, None)
        .await
        .unwrap();
    let portal_raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&portal_raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    let portal_cookie = format!("{PORTAL_SESSION_COOKIE}={portal_raw}");
    let app = crate::api::router(state, None);
    let scope_q = scope.replace(' ', "%20");

    let authz = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/oidc/authorize?client_id={client_id}&redirect_uri=https%3A%2F%2Fplayer.example%2Fcallback&response_type=code&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&scope={scope_q}"))
                .header(header::COOKIE, &portal_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authz.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = authz
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let code = loc
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    let tok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/oidc/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fplayer.example%2Fcallback&client_id={client_id}&code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tok.status(), StatusCode::OK);
    let json = json_body(tok).await;
    let id_token = json["id_token"].as_str().unwrap();
    let payload = id_token.split('.').nth(1).unwrap();
    let payload: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();

    let access = json["access_token"].as_str().unwrap();
    let info = app
        .oneshot(
            Request::builder()
                .uri("/oidc/userinfo")
                .header(header::AUTHORIZATION, format!("Bearer {access}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(info.status(), StatusCode::OK);
    (payload, json_body(info).await)
}

/// Registers a public `openid profile` client for the claim tests.
async fn insert_profile_client(library: &bookclerk_library::LibraryStore, client_id: &str) {
    library
        .insert_oidc_client(
            client_id,
            None,
            &[String::from("https://player.example/callback")],
            Some("Profile client"),
            false,
            &["openid".into(), "profile".into()],
            true,
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn id_token_and_userinfo_omit_profile_claims_the_user_lacks() {
    use bookclerk_library::UserRole;

    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    insert_profile_client(&library, "no-names").await;
    let user = library
        .create_user_with_profile(
            UserRole::Member,
            Some("  "),
            None,
            Some("anon@example.com"),
            None,
        )
        .await
        .unwrap();
    let (payload, info) =
        id_token_and_userinfo(state, &library, "no-names", user.id, "openid profile").await;
    assert_eq!(payload["sub"], user.id.to_string());
    assert!(payload.get("name").is_none(), "{payload:?}");
    assert!(payload.get("preferred_username").is_none(), "{payload:?}");
    assert!(payload.get("email").is_none(), "{payload:?}");
    assert_eq!(info, serde_json::json!({ "sub": user.id.to_string() }));
}

#[tokio::test]
async fn id_token_and_userinfo_carry_the_profile_claims_the_user_has() {
    use bookclerk_library::UserRole;

    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    insert_profile_client(&library, "with-names").await;
    let user = library
        .create_user_with_profile(
            UserRole::Member,
            Some("Sam Reader"),
            Some("sam"),
            Some("sam@example.com"),
            None,
        )
        .await
        .unwrap();
    let (payload, info) =
        id_token_and_userinfo(state, &library, "with-names", user.id, "openid profile").await;
    assert_eq!(payload["name"], "Sam Reader");
    assert_eq!(payload["preferred_username"], "sam");
    assert!(payload.get("email").is_none(), "{payload:?}");
    assert_eq!(
        info,
        serde_json::json!({
            "sub": user.id.to_string(),
            "name": "Sam Reader",
            "preferred_username": "sam",
        })
    );
}

/// Asks userinfo with `token` as the Bearer and returns the status.
async fn userinfo_status(state: &Arc<AppState>, token: &str) -> axum::http::StatusCode {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .uri("/oidc/userinfo")
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let app = crate::api::router(state.clone(), None);
    app.oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn the_operator_token_signs_no_access_token() {
    use sha2::Digest as _;

    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    let user = library
        .create_user_with_login(bookclerk_library::UserRole::Member, None, Some("sam"), None)
        .await
        .unwrap();
    // The key tokens were once signed with: anyone who knew or guessed the
    // operator token could derive it and speak for any user.
    let operator_token = state.auth_snapshot().await.token.clone();
    let mut derived = sha2::Sha256::new();
    derived.update(b"bookclerk-oidc-hs256-v1:");
    derived.update(operator_token.as_bytes());
    let claims = serde_json::json!({
        "sub": user.id.to_string(),
        "exp": Utc::now().timestamp() + 60,
        "scope": "openid profile",
        "token_use": "access",
    });
    let forged = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &claims,
        &jsonwebtoken::EncodingKey::from_secret(&derived.finalize()).unwrap(),
    )
    .unwrap();
    assert_eq!(
        userinfo_status(&state, &forged).await,
        axum::http::StatusCode::UNAUTHORIZED
    );
}

/// Sends `method uri` with no body and returns the status and JSON answer.
async fn plain(state: &Arc<AppState>, method: &str, uri: &str) -> (u16, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("accept", "application/json")
        .body(axum::body::Body::empty())
        .unwrap();
    let app = crate::api::router(state.clone(), None);
    let answer = app.oneshot(request).await.unwrap();
    let status = answer.status().as_u16();
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn an_app_can_check_the_tokens_with_the_published_key() {
    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    let user = library
        .create_user_with_login(bookclerk_library::UserRole::Member, None, Some("sam"), None)
        .await
        .unwrap();
    library
        .insert_oidc_client(
            "abs",
            None,
            &["https://abs.example.com/cb".to_owned()],
            Some("Audiobookshelf"),
            false,
            &["openid".to_owned(), "profile".to_owned()],
            true,
            None,
        )
        .await
        .unwrap();
    let tokens = mint_tokens(
        &state,
        &axum::http::HeaderMap::new(),
        &Grant {
            client_id: "abs",
            user_id: user.id,
            scope: "openid profile",
            refresh: Refresh::New {
                code_hash: "unused: this client gets no refresh token",
                session_id: None,
            },
        },
    )
    .await
    .unwrap();
    let tokens = serde_json::to_value(&tokens.0).unwrap();
    let id_token = tokens["id_token"].as_str().unwrap();

    let (status, discovery) = plain(&state, "GET", "/.well-known/openid-configuration").await;
    assert_eq!(status, 200);
    assert_eq!(
        discovery["id_token_signing_alg_values_supported"],
        serde_json::json!(["RS256"])
    );
    assert!(discovery["jwks_uri"]
        .as_str()
        .unwrap()
        .ends_with("/oidc/jwks"));

    let (status, jwks) = plain(&state, "GET", "/oidc/jwks").await;
    assert_eq!(status, 200);
    let jwks: jsonwebtoken::jwk::JwkSet = serde_json::from_value(jwks).unwrap();
    let header = jsonwebtoken::decode_header(id_token).unwrap();
    let published = jwks.find(header.kid.as_deref().unwrap()).unwrap();
    let mut rules = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::RS256);
    rules.set_audience(&["abs"]);
    let claims = jsonwebtoken::decode::<serde_json::Value>(
        id_token,
        &jsonwebtoken::DecodingKey::from_jwk(published).unwrap(),
        &rules,
    )
    .unwrap()
    .claims;
    assert_eq!(claims["sub"], user.id.to_string());

    // The access token is good at userinfo, and an ID token is not one.
    let access = tokens["access_token"].as_str().unwrap();
    assert_eq!(userinfo_status(&state, access).await, 200);
    assert_eq!(userinfo_status(&state, id_token).await, 401);

    // Rotating the operator token signs nobody out.
    *state.auth.write().await = Arc::new(crate::auth::OperatorAuthState::new(
        "another-op-token".into(),
        12,
        true,
        5,
        30,
    ));
    assert_eq!(userinfo_status(&state, access).await, 200);
}

#[tokio::test]
async fn nobody_is_signed_in_elsewhere_while_operator_auth_is_off() {
    let _dek = test_dek().await;
    let (state, library) = oidc_test_state().await;
    library
        .insert_oidc_client(
            "abs",
            None,
            &["https://abs.example.com/cb".to_owned()],
            Some("Audiobookshelf"),
            false,
            &["openid".to_owned(), "profile".to_owned()],
            true,
            None,
        )
        .await
        .unwrap();
    *state.auth.write().await = Arc::new(crate::auth::OperatorAuthState::new(
        String::new(),
        12,
        false,
        5,
        30,
    ));
    let authorize = "/oidc/authorize?client_id=abs&redirect_uri=https%3A%2F%2Fabs.example.com%2Fcb\
                     &response_type=code&code_challenge=x&code_challenge_method=S256";
    for uri in [
        "/.well-known/openid-configuration",
        "/oidc/jwks",
        "/oidc/userinfo",
        authorize,
    ] {
        assert_eq!(plain(&state, "GET", uri).await.0, 404, "{uri}");
    }
}
