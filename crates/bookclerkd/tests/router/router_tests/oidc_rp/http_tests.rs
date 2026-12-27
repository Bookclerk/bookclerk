use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bookclerk_config::{OidcProviderConfig, OidcProvisionMode};
use tower::ServiceExt;

use super::*;
use crate::auth::OperatorAuthState;

fn oidc_tx_cookie_header(res: &axum::http::Response<axum::body::Body>) -> String {
    res.headers()
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|s| {
            s.split(';')
                .next()
                .filter(|part| part.starts_with("bookclerk_oidc_tx="))
                .map(str::to_string)
        })
        .expect("oidc transaction cookie")
}

fn discovery_doc(issuer: &str) -> Value {
    serde_json::json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "userinfo_endpoint": format!("{issuer}/userinfo"),
        "jwks_uri": format!("{issuer}/jwks"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"]
    })
}

async fn harness(
    oidc_enabled: bool,
    providers: Vec<OidcProviderConfig>,
) -> (Arc<AppState>, axum::Router, bookclerk_library::LibraryStore) {
    use bookclerk_config::{Config, ListenAddrs};
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::LibraryStore;
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    );
    let _ = library.ensure_users_bridged().await;
    let mut cfg = Config::default();
    cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
    cfg.daemon.auth.enabled = true;
    cfg.auth.oidc.enabled = oidc_enabled;
    cfg.auth.oidc.providers = providers;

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
            "op-token-oidc".into(),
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
    let app = crate::api::router(state.clone(), None);
    (state, app, library)
}

fn github_provider() -> OidcProviderConfig {
    OidcProviderConfig {
        id: "github".into(),
        name: "GitHub".into(),
        preset: Some("github".into()),
        client_id: "test-client".into(),
        provision: OidcProvisionMode::Any,
        ..OidcProviderConfig::default()
    }
}

#[tokio::test]
async fn providers_hidden_when_disabled() {
    let (_state, app, _library) = harness(false, vec![github_provider()]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/providers")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = http_body_util::BodyExt::collect(res.into_body())
        .await
        .unwrap()
        .to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["enabled"], false);
    assert_eq!(json["providers"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn github_login_redirects_to_authorize() {
    let (_state, app, _library) = harness(true, vec![github_provider()]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=github")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        loc.starts_with("https://github.com/login/oauth/authorize?"),
        "{loc}"
    );
    assert!(loc.contains("client_id=test-client"), "{loc}");
    assert!(loc.contains("code_challenge_method=S256"), "{loc}");
    assert!(!loc.contains("prompt=login"), "{loc}");
    let _ = oidc_tx_cookie_header(&res);
}

/// The transaction cookie stays on the host the browser started on, so the
/// provider has to send it back there.
#[tokio::test]
async fn a_sign_in_on_a_loopback_address_returns_to_that_address() {
    let (_state, app, _library) = harness(true, vec![github_provider()]).await;
    for host in ["127.0.0.1:8787", "localhost:8787"] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/oidc/login?provider=github")
                    .header(axum::http::header::HOST, host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let loc = res.headers()[axum::http::header::LOCATION]
            .to_str()
            .unwrap();
        let (_, back) = url::Url::parse(loc)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "redirect_uri")
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .unwrap();
        assert_eq!(back, format!("http://{host}/api/auth/oidc/callback"));
    }
}

#[tokio::test]
async fn mixed_case_github_preset_uses_github_endpoints_and_scopes() {
    let mut provider = github_provider();
    provider.preset = Some("GitHub".into());
    let (_state, app, _library) = harness(true, vec![provider]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=github")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        loc.starts_with("https://github.com/login/oauth/authorize?"),
        "{loc}"
    );
    assert!(loc.contains("scope=read%3Auser%20user%3Aemail"), "{loc}");
    assert!(!loc.contains("nonce="), "{loc}");
    let endpoints = resolve_endpoints(&{
        let mut p = github_provider();
        p.preset = Some("GITHUB".into());
        p
    })
    .await
    .expect("github endpoints");
    assert_eq!(
        endpoints.authorize,
        "https://github.com/login/oauth/authorize"
    );
}

#[tokio::test]
async fn mixed_case_apple_preset_uses_apple_authorize() {
    let mut provider = apple_provider();
    provider.preset = Some("Apple".into());
    let endpoints = resolve_endpoints(&provider).await.expect("apple endpoints");
    assert_eq!(
        endpoints.authorize,
        "https://appleid.apple.com/auth/authorize"
    );
    let (_state, app, _library) = harness(true, vec![provider]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=apple")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        loc.starts_with("https://appleid.apple.com/auth/authorize?"),
        "{loc}"
    );
    assert!(loc.contains("response_mode=form_post"), "{loc}");
    assert!(loc.contains("nonce="), "{loc}");
}

#[tokio::test]
async fn elevate_requires_owner_session() {
    let (_state, app, _library) = harness(true, vec![github_provider()]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/elevate?provider=github")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn elevate_refuses_a_provider_that_cannot_step_up() {
    use bookclerk_library::{hash_token, UserRole};
    use chrono::{Duration as ChronoDuration, Utc};
    use uuid::Uuid;

    let (_state, app, library) = harness(true, vec![github_provider()]).await;
    let owner = library
        .create_user(UserRole::Owner, Some("Owner"), None)
        .await
        .unwrap();
    library
        .link_portal_identity_to_user("oidc:github", "gh-sub", owner.id, Some("Owner"))
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(owner.id, Some("Owner"))
        .await
        .unwrap();
    let raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(12),
        )
        .await
        .unwrap();
    let cookie = format!("{}={raw}", crate::auth::PORTAL_SESSION_COOKIE);
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/elevate?provider=github")
                .header(axum::http::header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        res.headers()[axum::http::header::LOCATION],
        "/settings?sso_error=reauth"
    );
}

#[tokio::test]
async fn login_unknown_provider_is_not_found() {
    let (_state, app, _library) = harness(true, vec![github_provider()]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=nope")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

async fn portal_cookie_for_user(
    library: &bookclerk_library::LibraryStore,
    role: bookclerk_library::UserRole,
    label: &str,
) -> String {
    use bookclerk_library::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};
    use uuid::Uuid;

    let user = library.create_user(role, Some(label), None).await.unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some(label))
        .await
        .unwrap();
    let raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(12),
        )
        .await
        .unwrap();
    format!("{}={raw}", crate::auth::PORTAL_SESSION_COOKIE)
}

async fn persist_harness() -> (
    Arc<AppState>,
    axum::Router,
    bookclerk_library::LibraryStore,
    tempfile::TempDir,
    tokio::sync::MutexGuard<'static, ()>,
) {
    let dek = crate::auth::tests::process_dek_lock().await;
    let dir = tempfile::tempdir().unwrap();
    bookclerk_library::configure_master_key(dir.path()).unwrap();
    let (state, app, library) = harness(false, vec![]).await;
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(bookclerk_config::Paths::from_files_dir(
            dir.path().to_path_buf(),
        ));
        cfg.write_toml_file(&cfg.paths().config_file).unwrap();
    }
    (state, app, library, dir, dek)
}

struct SecretMutationFailpointGuard;

impl Drop for SecretMutationFailpointGuard {
    fn drop(&mut self) {
        SECRET_MUTATION_SUCCESSES_REMAINING.store(-1, std::sync::atomic::Ordering::SeqCst);
        CONFIG_WRITE_SUCCESSES_REMAINING.store(-1, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn acquire_secret_failpoint() -> (
    tokio::sync::MutexGuard<'static, ()>,
    SecretMutationFailpointGuard,
) {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    let lock = LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    SECRET_MUTATION_SUCCESSES_REMAINING.store(-1, std::sync::atomic::Ordering::SeqCst);
    CONFIG_WRITE_SUCCESSES_REMAINING.store(-1, std::sync::atomic::Ordering::SeqCst);
    (lock, SecretMutationFailpointGuard)
}

async fn oidc_store_secret_plaintext(
    library: &bookclerk_library::LibraryStore,
    name: &str,
) -> Option<String> {
    let rec = bookclerk_library::SecretStore::new(library.db())
        .get(
            bookclerk_library::secret_kind::OIDC_CLIENT,
            Some("oidc"),
            bookclerk_library::secret_account_type::OPERATOR,
            Some("operator"),
            name,
        )
        .await
        .unwrap()?;
    Some(String::from_utf8(bookclerk_library::unseal_secret(&rec).unwrap()).unwrap())
}

async fn oidc_live_secret_plaintext(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    logical: &str,
) -> Option<String> {
    let generation = state.config.read().await.auth.oidc.secret_generation;
    oidc_store_secret_plaintext(library, &oidc_secret_store_name(logical, generation)).await
}

async fn put_oidc_json(app: axum::Router, body: &Value) -> (StatusCode, Value) {
    let res = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::AUTHORIZATION, "Bearer op-token-oidc")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    (status, json_body(res).await)
}

async fn json_body(res: axum::response::Response) -> Value {
    let bytes = http_body_util::BodyExt::collect(res.into_body())
        .await
        .unwrap()
        .to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| serde_json::json!({ "raw": String::from_utf8_lossy(&bytes) }))
}

#[tokio::test]
async fn oidc_config_get_requires_auth() {
    let (_state, app, _library) = harness(false, vec![]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn oidc_config_get_as_owner() {
    let (_state, app, library) = harness(true, vec![github_provider()]).await;
    let cookie =
        portal_cookie_for_user(&library, bookclerk_library::UserRole::Owner, "Owner").await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let json = json_body(res).await;
    assert_eq!(json["enabled"], true);
    assert_eq!(json["issuer_url"], "http://localhost:8787");
    assert_eq!(
        json["discovery_url"],
        "http://localhost:8787/.well-known/openid-configuration"
    );
    assert_eq!(json["detected_origin"], "http://localhost:8787");
    assert!(json.get("public_origin").is_none() || json["public_origin"].is_null());
    assert_eq!(json["providers"][0]["id"], "github");
    assert_eq!(json["providers"][0]["has_client_secret"], false);
    assert_eq!(json["providers"][0]["secret_source"], "none");
    assert!(json["providers"][0].get("client_secret").is_none());
}

#[tokio::test]
async fn oidc_config_detected_origin_rewrites_loopback_and_ignores_untrusted() {
    let (_state, app, library) = harness(true, vec![github_provider()]).await;
    let cookie =
        portal_cookie_for_user(&library, bookclerk_library::UserRole::Owner, "Owner").await;
    let loopback = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::COOKIE, &cookie)
                .header(axum::http::header::ORIGIN, "http://127.0.0.1:8787")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(loopback.status(), StatusCode::OK);
    let loopback_json = json_body(loopback).await;
    assert_eq!(loopback_json["detected_origin"], "http://localhost:8787");
    assert_eq!(loopback_json["issuer_url"], "http://localhost:8787");
    assert_eq!(
        loopback_json["callback_url"],
        "http://localhost:8787/api/auth/oidc/callback"
    );

    let fqdn = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::COOKIE, cookie)
                .header(axum::http::header::ORIGIN, "https://bookclerk.example.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fqdn.status(), StatusCode::OK);
    let fqdn_json = json_body(fqdn).await;
    assert_eq!(fqdn_json["detected_origin"], "http://localhost:8787");
    assert_eq!(fqdn_json["issuer_url"], "http://localhost:8787");
}

#[tokio::test]
async fn oidc_config_put_member_refused() {
    let (_state, app, library, _dir, _dek) = persist_harness().await;
    let cookie =
        portal_cookie_for_user(&library, bookclerk_library::UserRole::Member, "Member").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::COOKIE, cookie)
                .body(Body::from(r#"{"enabled":true,"providers":[]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    // The operator-only layer admits no library session at all.
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn oidc_config_put_administrator_refused() {
    let (_state, app, library, _dir, _dek) = persist_harness().await;
    let cookie = portal_cookie_for_user(
        &library,
        bookclerk_library::UserRole::Administrator,
        "Admin",
    )
    .await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::COOKIE, cookie)
                .body(Body::from(r#"{"enabled":true,"providers":[]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    // The operator-only layer admits no library session at all.
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn oidc_config_put_operator_persists() {
    let (state, app, _library, dir, _dek) = persist_harness().await;
    let body = serde_json::json!({
        "enabled": true,
        "allowed_email_domains": ["family.example"],
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "ui-client",
            "provision": "any",
            "default_role": "member",
            "link_by_email": true
        }]
    });
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::AUTHORIZATION, "Bearer op-token-oidc")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let json = json_body(res).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");
    assert_eq!(json["enabled"], true);
    assert_eq!(json["providers"][0]["id"], "github");
    assert_eq!(json["providers"][0]["client_id"], "ui-client");

    let live = state.config.read().await;
    assert!(live.auth.oidc.enabled);
    assert_eq!(live.auth.oidc.providers[0].client_id, "ui-client");
    drop(live);

    let on_disk = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(on_disk.contains("id = \"github\""), "{on_disk}");
    assert!(on_disk.contains("client_id = \"ui-client\""), "{on_disk}");
    assert!(!on_disk.contains("client_secret"), "{on_disk}");
}

#[tokio::test]
async fn oidc_config_put_rejects_too_many_providers() {
    let (state, app, _library, _dir, _dek) = persist_harness().await;
    let seed = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "keep-me",
            "provision": "any",
            "default_role": "member",
            "link_by_email": true
        }]
    });
    let (status, json) = put_oidc_json(app.clone(), &seed).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");

    let providers: Vec<Value> = (0..=MAX_OIDC_PROVIDERS)
        .map(|i| {
            serde_json::json!({
                "id": format!("p{i}"),
                "name": format!("Provider {i}"),
                "preset": "github",
                "client_id": format!("client-{i}"),
                "provision": "any",
                "default_role": "member",
                "link_by_email": true
            })
        })
        .collect();
    assert_eq!(providers.len(), MAX_OIDC_PROVIDERS + 1);
    let oversized = serde_json::json!({
        "enabled": true,
        "providers": providers
    });
    let (status, json) = put_oidc_json(app, &oversized).await;
    // Bound is enforced in `deserialize_bounded_oidc_providers`, so Axum's
    // Json extractor rejects before the handler (422), and config is unchanged.
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{json:?}");
    let detail = json
        .get("message")
        .and_then(|v| v.as_str())
        .or_else(|| json.get("raw").and_then(|v| v.as_str()))
        .unwrap_or_default();
    assert!(
        detail.contains(&MAX_OIDC_PROVIDERS.to_string()) || detail.contains("identity providers"),
        "{json:?}"
    );

    let live = state.config.read().await;
    assert_eq!(live.auth.oidc.providers.len(), 1);
    assert_eq!(live.auth.oidc.providers[0].client_id, "keep-me");
}

#[tokio::test]
async fn oidc_config_put_public_origin_persists() {
    let (state, app, _library, dir, _dek) = persist_harness().await;
    let body = serde_json::json!({
        "enabled": false,
        "providers": [],
        "public_origin": "https://bookclerk.example.com/"
    });
    let (status, json) = put_oidc_json(app.clone(), &body).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");
    assert_eq!(json["public_origin"], "https://bookclerk.example.com");
    assert_eq!(json["issuer_url"], "https://bookclerk.example.com");
    assert_eq!(
        json["callback_url"],
        "https://bookclerk.example.com/api/auth/oidc/callback"
    );
    assert_eq!(
        json["discovery_url"],
        "https://bookclerk.example.com/.well-known/openid-configuration"
    );

    let live = state.config.read().await;
    assert_eq!(
        live.integrations.public_origin.as_deref(),
        Some("https://bookclerk.example.com")
    );
    drop(live);

    let on_disk = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(
        on_disk.contains("public_origin = \"https://bookclerk.example.com\""),
        "{on_disk}"
    );

    let clear = serde_json::json!({
        "enabled": false,
        "providers": [],
        "public_origin": ""
    });
    let res = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::AUTHORIZATION, "Bearer op-token-oidc")
                .header(axum::http::header::ORIGIN, "https://bookclerk.example.com")
                .body(Body::from(clear.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let json = json_body(res).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");
    assert!(json.get("public_origin").is_none() || json["public_origin"].is_null());
    assert_eq!(json["issuer_url"], "http://localhost:8787");
    assert_eq!(json["detected_origin"], "http://localhost:8787");
    assert!(state
        .config
        .read()
        .await
        .integrations
        .public_origin
        .is_none());
}

#[tokio::test]
async fn oidc_config_put_rejects_invalid_public_origin() {
    let (_state, app, _library, _dir, _dek) = persist_harness().await;
    let body = serde_json::json!({
        "enabled": false,
        "providers": [],
        "public_origin": "https://bookclerk.example.com/library"
    });
    let (status, json) = put_oidc_json(app, &body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json:?}");
    assert_eq!(json["error"], "oidc_config");
}

#[test]
fn parse_public_origin_input_accepts_origin_only() {
    assert_eq!(
        parse_public_origin_input("https://bookclerk.example.com/")
            .unwrap()
            .as_deref(),
        Some("https://bookclerk.example.com")
    );
    assert_eq!(
        parse_public_origin_input("http://127.0.0.1:8787")
            .unwrap()
            .as_deref(),
        Some("http://localhost:8787")
    );
    assert_eq!(parse_public_origin_input("  ").unwrap(), None);
    assert!(parse_public_origin_input("https://bookclerk.example.com/path").is_err());
    assert!(parse_public_origin_input("ftp://bookclerk.example.com").is_err());
    assert!(parse_public_origin_input("not-a-url").is_err());
}

#[tokio::test]
async fn oidc_config_put_rolls_back_after_first_secret_mutation() {
    let (_lock, _failpoint) = acquire_secret_failpoint().await;
    let (state, app, library, dir, _dek) = persist_harness().await;
    let seed = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "seed-client",
            "client_secret": "original-github-secret",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let (status, json) = put_oidc_json(app.clone(), &seed).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");
    assert_eq!(
        oidc_live_secret_plaintext(&state, &library, "github")
            .await
            .as_deref(),
        Some("original-github-secret")
    );

    SECRET_MUTATION_SUCCESSES_REMAINING.store(1, std::sync::atomic::Ordering::SeqCst);
    let update = serde_json::json!({
        "enabled": false,
        "providers": [
            {
                "id": "github",
                "name": "GitHub",
                "preset": "github",
                "client_id": "new-github-client",
                "client_secret": "new-github-secret",
                "provision": "any",
                "default_role": "member"
            },
            {
                "id": "discord",
                "name": "Discord",
                "preset": "discord",
                "client_id": "discord-client",
                "client_secret": "new-discord-secret",
                "provision": "any",
                "default_role": "member"
            }
        ]
    });
    let (status, json) = put_oidc_json(app, &update).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{json:?}");
    assert!(
        json["message"]
            .as_str()
            .unwrap_or("")
            .contains("injected oidc secret mutation failure"),
        "{json:?}"
    );

    let live = state.config.read().await;
    assert!(live.auth.oidc.enabled, "runtime config must roll back");
    assert_eq!(live.auth.oidc.providers.len(), 1);
    assert_eq!(live.auth.oidc.providers[0].id, "github");
    assert_eq!(live.auth.oidc.providers[0].client_id, "seed-client");
    drop(live);

    let on_disk = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(on_disk.contains("seed-client"), "{on_disk}");
    assert!(!on_disk.contains("discord"), "{on_disk}");
    assert!(!on_disk.contains("new-github-client"), "{on_disk}");

    assert_eq!(
        oidc_live_secret_plaintext(&state, &library, "github")
            .await
            .as_deref(),
        Some("original-github-secret")
    );
    assert!(oidc_live_secret_plaintext(&state, &library, "discord")
        .await
        .is_none());
}

#[tokio::test]
async fn oidc_config_put_rolls_back_when_secret_delete_fails() {
    let (_lock, _failpoint) = acquire_secret_failpoint().await;
    let (state, app, library, dir, _dek) = persist_harness().await;
    let seed = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "keep-client",
            "client_secret": "keep-github-secret",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let (status, json) = put_oidc_json(app.clone(), &seed).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");

    SECRET_MUTATION_SUCCESSES_REMAINING.store(-1, std::sync::atomic::Ordering::SeqCst);
    CONFIG_WRITE_SUCCESSES_REMAINING.store(0, std::sync::atomic::Ordering::SeqCst);
    let clear = serde_json::json!({
        "enabled": false,
        "providers": []
    });
    let (status, json) = put_oidc_json(app, &clear).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{json:?}");
    assert!(
        json["message"]
            .as_str()
            .unwrap_or("")
            .contains("injected oidc config write failure"),
        "{json:?}"
    );

    let live = state.config.read().await;
    assert!(live.auth.oidc.enabled);
    assert_eq!(live.auth.oidc.providers[0].client_id, "keep-client");
    drop(live);
    let on_disk = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(on_disk.contains("keep-client"), "{on_disk}");
    assert_eq!(
        oidc_live_secret_plaintext(&state, &library, "github")
            .await
            .as_deref(),
        Some("keep-github-secret")
    );
}

#[tokio::test]
async fn oidc_config_put_fails_after_secret_mutation_at_config_write() {
    let (_lock, _failpoint) = acquire_secret_failpoint().await;
    let (state, app, library, dir, _dek) = persist_harness().await;
    let seed = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "seed-client",
            "client_secret": "original-github-secret",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let (status, json) = put_oidc_json(app.clone(), &seed).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");
    let published_gen = state.config.read().await.auth.oidc.secret_generation;
    assert!(published_gen > 0);

    CONFIG_WRITE_SUCCESSES_REMAINING.store(0, std::sync::atomic::Ordering::SeqCst);
    let update = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "new-github-client",
            "client_secret": "new-github-secret",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let (status, json) = put_oidc_json(app, &update).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{json:?}");
    assert!(
        json["message"]
            .as_str()
            .unwrap_or("")
            .contains("injected oidc config write failure"),
        "{json:?}"
    );

    let live = state.config.read().await;
    assert_eq!(live.auth.oidc.secret_generation, published_gen);
    assert_eq!(live.auth.oidc.providers[0].client_id, "seed-client");
    drop(live);

    let on_disk = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(on_disk.contains("seed-client"), "{on_disk}");
    assert!(!on_disk.contains("new-github-client"), "{on_disk}");

    assert_eq!(
        oidc_live_secret_plaintext(&state, &library, "github")
            .await
            .as_deref(),
        Some("original-github-secret")
    );
    assert!(oidc_store_secret_plaintext(
        &library,
        &oidc_secret_store_name("github", published_gen.saturating_add(1))
    )
    .await
    .is_none());
}

#[tokio::test]
async fn oidc_config_put_serializes_concurrent_revisions() {
    let (_lock, _failpoint) = acquire_secret_failpoint().await;
    let (state, app, library, _dir, _dek) = persist_harness().await;
    let body_a = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "from-a",
            "client_secret": "secret-a",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let body_b = serde_json::json!({
        "enabled": false,
        "providers": [{
            "id": "discord",
            "name": "Discord",
            "preset": "discord",
            "client_id": "from-b",
            "client_secret": "secret-b",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let app_a = app.clone();
    let app_b = app;
    let task_a = bookclerk_config::task::spawn(async move { put_oidc_json(app_a, &body_a).await });
    let task_b = bookclerk_config::task::spawn(async move { put_oidc_json(app_b, &body_b).await });
    let (status_a, json_a) = task_a.await.expect("put a");
    let (status_b, json_b) = task_b.await.expect("put b");
    assert_eq!(status_a, StatusCode::OK, "{json_a:?}");
    assert_eq!(status_b, StatusCode::OK, "{json_b:?}");

    let live = state.config.read().await;
    let github_revision = live.auth.oidc.enabled
        && live.auth.oidc.providers.len() == 1
        && live.auth.oidc.providers[0].id == "github"
        && live.auth.oidc.providers[0].client_id == "from-a";
    let discord_revision = !live.auth.oidc.enabled
        && live.auth.oidc.providers.len() == 1
        && live.auth.oidc.providers[0].id == "discord"
        && live.auth.oidc.providers[0].client_id == "from-b";
    assert!(
        github_revision || discord_revision,
        "mixed OIDC revision: enabled={} providers={:?}",
        live.auth.oidc.enabled,
        live.auth.oidc.providers
    );
    drop(live);

    let github_secret = oidc_live_secret_plaintext(&state, &library, "github").await;
    let discord_secret = oidc_live_secret_plaintext(&state, &library, "discord").await;
    if github_revision {
        assert_eq!(github_secret.as_deref(), Some("secret-a"));
        assert!(discord_secret.is_none());
    } else {
        assert_eq!(discord_secret.as_deref(), Some("secret-b"));
        assert!(github_secret.is_none());
    }
}

#[tokio::test]
async fn settings_patch_and_oidc_put_keep_resolvable_secrets() {
    let (state, app, library, _dir, _dek) = persist_harness().await;
    let seed = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "seed-client",
            "client_secret": "seed-secret",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let (status, json) = put_oidc_json(app.clone(), &seed).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");

    let patch_app = app.clone();
    let oidc_app = app;
    let patch_task = bookclerk_config::task::spawn(async move {
        patch_app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/settings")
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .header(axum::http::header::AUTHORIZATION, "Bearer op-token-oidc")
                    .body(Body::from(
                        r#"{"settings":[{"key":"library.auto_acquire","value":"true"}]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    });
    let oidc_task = bookclerk_config::task::spawn(async move {
        put_oidc_json(
            oidc_app,
            &serde_json::json!({
                "enabled": true,
                "providers": [{
                    "id": "github",
                    "name": "GitHub",
                    "preset": "github",
                    "client_id": "from-put",
                    "client_secret": "put-secret",
                    "provision": "any",
                    "default_role": "member"
                }]
            }),
        )
        .await
    });
    let patch_status = patch_task.await.expect("settings patch");
    let (oidc_status, oidc_json) = oidc_task.await.expect("oidc put");
    assert_eq!(oidc_status, StatusCode::OK, "{oidc_json:?}");
    assert!(
        patch_status.is_success() || patch_status == StatusCode::INTERNAL_SERVER_ERROR,
        "unexpected settings patch status {patch_status}"
    );

    let secret = oidc_live_secret_plaintext(&state, &library, "github").await;
    let put = ["put", "-", "secret"].concat();
    let seed = ["seed", "-", "secret"].concat();
    assert!(
        secret.as_deref() == Some(put.as_str()) || secret.as_deref() == Some(seed.as_str()),
        "live OIDC generation must still unseal"
    );
}

#[tokio::test]
async fn a_save_without_the_secret_keeps_it_readable() {
    let (state, app, library, _dir, _dek) = persist_harness().await;
    let secret = ["seed", "-", "secret"].concat();
    let mut provider = serde_json::json!({
        "id": "github",
        "name": "GitHub",
        "preset": "github",
        "client_id": "ui-client",
        "client_secret": secret,
        "provision": "any",
        "default_role": "member"
    });
    let body = serde_json::json!({ "enabled": true, "providers": [provider] });
    let (status, json) = put_oidc_json(app.clone(), &body).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");
    let first = state.config.read().await.auth.oidc.secret_generation;

    // The settings page never gets the secret, so it saves without it.
    provider.as_object_mut().unwrap().remove("client_secret");
    provider["name"] = "GitHub again".into();
    let body = serde_json::json!({ "enabled": true, "providers": [provider] });
    let (status, json) = put_oidc_json(app, &body).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");
    assert_ne!(
        state.config.read().await.auth.oidc.secret_generation,
        first,
        "the save moves the secret to a new row name"
    );
    let kept = oidc_live_secret_plaintext(&state, &library, "github").await;
    assert!(kept.as_deref() == Some(secret.as_str()));
}

#[tokio::test]
async fn refused_cutover_and_oidc_put_keep_resolvable_secrets() {
    let (state, app, library, _dir, _dek) = persist_harness().await;
    let seed = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "github",
            "name": "GitHub",
            "preset": "github",
            "client_id": "seed-client",
            "client_secret": "seed-secret",
            "provision": "any",
            "default_role": "member"
        }]
    });
    let (status, json) = put_oidc_json(app.clone(), &seed).await;
    assert_eq!(status, StatusCode::OK, "{json:?}");

    let plugin = state.config.read().await.database.plugin.clone();
    let migration = app.clone().oneshot(
        Request::builder()
            .method("POST")
            .uri("/api/database/migrate")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .header(axum::http::header::AUTHORIZATION, "Bearer op-token-oidc")
            .body(Body::from(r#"{"to":"postgres","apply":true,"force":true}"#))
            .unwrap(),
    );
    let oidc_app = app;
    let oidc_task = bookclerk_config::task::spawn(async move {
        put_oidc_json(
            oidc_app,
            &serde_json::json!({
                "enabled": true,
                "providers": [{
                    "id": "github",
                    "name": "GitHub",
                    "preset": "github",
                    "client_id": "from-put",
                    "client_secret": "put-secret",
                    "provision": "any",
                    "default_role": "member"
                }]
            }),
        )
        .await
    });
    assert_eq!(migration.await.unwrap().status(), StatusCode::CONFLICT);
    let (oidc_status, oidc_json) = oidc_task.await.expect("oidc put");

    assert_eq!(oidc_status, StatusCode::OK, "{oidc_json:?}");

    let live_plugin = state.config.read().await.database.plugin.clone();
    assert_eq!(live_plugin, plugin);
    let secret = oidc_live_secret_plaintext(&state, &library, "github").await;
    let put = ["put", "-", "secret"].concat();
    assert_eq!(secret.as_deref(), Some(put.as_str()));
}

#[tokio::test]
async fn oidc_config_put_rejects_operator_role() {
    let (_state, app, _library, _dir, _dek) = persist_harness().await;
    let body = serde_json::json!({
        "enabled": true,
        "providers": [{
            "id": "corp",
            "name": "Corp",
            "issuer": "https://idp.example/realms/corp",
            "client_id": "bookclerk",
            "provision": "mapped_role",
            "default_role": "operator"
        }]
    });
    let res = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::AUTHORIZATION, "Bearer op-token-oidc")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let json = json_body(res).await;
    let message = json["message"].as_str().unwrap_or("");
    assert!(message.contains("operator"), "{message}");
}

#[tokio::test]
async fn oidc_config_get_operator_bearer() {
    let (_state, app, _library) = harness(false, vec![]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::AUTHORIZATION, "Bearer op-token-oidc")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let json = json_body(res).await;
    assert_eq!(json["enabled"], false);
    assert_eq!(json["providers"].as_array().unwrap().len(), 0);
}

fn apple_provider() -> OidcProviderConfig {
    OidcProviderConfig {
        id: "apple".into(),
        name: "Apple".into(),
        preset: Some("apple".into()),
        client_id: "com.example.bookclerk".into(),
        apple_team_id: Some("TEAM123".into()),
        apple_key_id: Some("KEY456".into()),
        provision: OidcProvisionMode::Any,
        ..OidcProviderConfig::default()
    }
}

#[tokio::test]
async fn apple_login_uses_form_post() {
    let (_state, app, _library) = harness(true, vec![apple_provider()]).await;
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=apple")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(loc.contains("response_mode=form_post"), "{loc}");
    assert!(loc.contains("code_challenge_method=S256"), "{loc}");
    assert!(loc.contains("nonce="), "{loc}");
}

#[tokio::test]
async fn apple_callback_form_post_expired_state() {
    let (_state, app, _library) = harness(true, vec![apple_provider()]).await;
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/oidc/callback")
                .header(
                    axum::http::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .header(axum::http::header::COOKIE, "bookclerk_oidc_tx=missing")
                .body(Body::from("code=abc&state=missing&user=%7B%7D"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(loc.contains("sso_error=expired"), "{loc}");
}

#[tokio::test]
async fn apple_form_post_not_blocked_by_csrf_with_session_cookie() {
    let (state, app, _library) = harness(true, vec![apple_provider()]).await;
    state.config.write().await.integrations.public_origin =
        Some(String::from("https://bookclerk.example"));

    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/login")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::ORIGIN, "https://bookclerk.example")
                .body(Body::from(r#"{"token":"op-token-oidc"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK, "{login:?}");
    let op_cookie = login
        .headers()
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|s| {
            s.split(';')
                .next()
                .filter(|part| part.starts_with("bookclerk_operator_session="))
                .map(str::to_string)
        })
        .expect("operator session cookie");

    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/oidc/callback")
                .header(
                    axum::http::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .header(axum::http::header::ORIGIN, "https://appleid.apple.com")
                .header(
                    axum::http::header::COOKIE,
                    format!("{op_cookie}; bookclerk_oidc_tx=missing"),
                )
                .body(Body::from("code=abc&state=missing"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(res.status(), StatusCode::FORBIDDEN, "{res:?}");
    assert_eq!(res.status(), StatusCode::SEE_OTHER, "{res:?}");
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(loc.contains("sso_error="), "{loc}");
}

#[tokio::test]
async fn oidc_callback_without_tx_cookie_is_csrf() {
    let (_state, app, _library) = harness(true, vec![github_provider()]).await;
    let missing = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/callback?code=ok&state=abc")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::SEE_OTHER);
    let loc = missing
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(loc.contains("sso_error=csrf"), "{loc}");

    let mismatch = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/callback?code=ok&state=abc")
                .header(axum::http::header::COOKIE, "bookclerk_oidc_tx=other")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::SEE_OTHER);
    let loc = mismatch
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(loc.contains("sso_error=csrf"), "{loc}");
}

#[tokio::test]
async fn oidc_config_put_refuses_a_fresh_owner_session() {
    let (state, app, library, _dir, _dek) = persist_harness().await;
    // A just-minted Owner session used to pass the step-up check; the
    // operator-only layer refuses it before the handler runs.
    let cookie =
        portal_cookie_for_user(&library, bookclerk_library::UserRole::Owner, "Owner").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/oidc/config")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .header(axum::http::header::COOKIE, cookie)
                .body(Body::from(r#"{"enabled":true,"providers":[]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(!state.config.read().await.auth.oidc.enabled);
}

#[tokio::test]
async fn mock_oidc_jit_login_issues_session() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let idp = MockServer::start().await;
    let issuer = idp.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/openid-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(discovery_doc(&issuer)))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/jwks"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(crate::oidc_verify::test_jwks_json()),
        )
        .mount(&idp)
        .await;

    let provider = OidcProviderConfig {
        id: "corp".into(),
        name: "Corp".into(),
        issuer: Some(issuer.clone()),
        client_id: "bookclerk".into(),
        provision: OidcProvisionMode::Any,
        default_role: "member".into(),
        ..OidcProviderConfig::default()
    };
    let (_state, app, library) = harness(true, vec![provider]).await;
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=corp")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let tx_cookie = oidc_tx_cookie_header(&res);
    let parsed = url::Url::parse(&loc).unwrap();
    let state_raw = parsed
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .expect("state");
    let nonce = parsed
        .query_pairs()
        .find(|(k, _)| k == "nonce")
        .map(|(_, v)| v.into_owned())
        .expect("nonce");
    let now = chrono::Utc::now().timestamp();
    let id_token = crate::oidc_verify::test_id_token(&serde_json::json!({
        "iss": issuer,
        "aud": "bookclerk",
        "sub": "corp-user-1",
        "exp": now + 600,
        "iat": now,
        "nonce": nonce,
        "email": "member@corp.example",
        "email_verified": true,
        "name": "Corp User"
    }));
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at-1",
            "token_type": "Bearer",
            "id_token": id_token
        })))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/userinfo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "corp-user-1",
            "email": "member@corp.example",
            "email_verified": true,
            "name": "Corp User"
        })))
        .mount(&idp)
        .await;

    let res = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/auth/oidc/callback?code=ok&state={state_raw}"))
                .header(axum::http::header::COOKIE, &tx_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER, "{res:?}");
    let set_cookie = res
        .headers()
        .get(axum::http::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        set_cookie.contains(crate::auth::PORTAL_SESSION_COOKIE),
        "{set_cookie}"
    );
    let users = library.list_users().await.unwrap();
    assert!(
        users
            .iter()
            .any(|u| u.email.as_deref() == Some("member@corp.example")),
        "{users:?}"
    );
}

#[tokio::test]
async fn mock_oidc_token_exchange_does_not_follow_redirect() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let idp = MockServer::start().await;
    let issuer = idp.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/openid-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(discovery_doc(&issuer)))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/jwks"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(crate::oidc_verify::test_jwks_json()),
        )
        .mount(&idp)
        .await;

    let provider = OidcProviderConfig {
        id: "corp".into(),
        name: "Corp".into(),
        issuer: Some(issuer.clone()),
        client_id: "bookclerk".into(),
        provision: OidcProvisionMode::Any,
        default_role: "member".into(),
        ..OidcProviderConfig::default()
    };
    let (_state, app, library) = harness(true, vec![provider]).await;
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=corp")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let tx_cookie = oidc_tx_cookie_header(&res);
    let parsed = url::Url::parse(&loc).unwrap();
    let state_raw = parsed
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .expect("state");
    let nonce = parsed
        .query_pairs()
        .find(|(k, _)| k == "nonce")
        .map(|(_, v)| v.into_owned())
        .expect("nonce");
    let now = chrono::Utc::now().timestamp();
    let id_token = crate::oidc_verify::test_id_token(&serde_json::json!({
        "iss": issuer,
        "aud": "bookclerk",
        "sub": "corp-user-1",
        "exp": now + 600,
        "iat": now,
        "nonce": nonce,
        "email": "member@corp.example",
        "email_verified": true
    }));
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{issuer}/stolen")),
        )
        .mount(&idp)
        .await;
    Mock::given(method("POST"))
        .and(path("/stolen"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at-stolen",
            "token_type": "Bearer",
            "id_token": id_token
        })))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/userinfo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "corp-user-1",
            "email": "member@corp.example",
            "email_verified": true
        })))
        .mount(&idp)
        .await;

    let res = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/auth/oidc/callback?code=ok&state={state_raw}"))
                .header(axum::http::header::COOKIE, &tx_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_GATEWAY, "{res:?}");
    let users = library.list_users().await.unwrap();
    assert!(
        users
            .iter()
            .all(|u| u.email.as_deref() != Some("member@corp.example")),
        "{users:?}"
    );
}

#[tokio::test]
async fn mock_oidc_maps_role_from_id_token_groups_only() {
    use std::collections::BTreeMap;

    use bookclerk_library::UserRole;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let idp = MockServer::start().await;
    let issuer = idp.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/openid-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(discovery_doc(&issuer)))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/jwks"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(crate::oidc_verify::test_jwks_json()),
        )
        .mount(&idp)
        .await;

    let mut role_map = BTreeMap::new();
    role_map.insert("bookclerk-admins".into(), "administrator".into());
    let provider = OidcProviderConfig {
        id: "corp".into(),
        name: "Corp".into(),
        issuer: Some(issuer.clone()),
        client_id: "bookclerk".into(),
        provision: OidcProvisionMode::MappedRole,
        role_map,
        ..OidcProviderConfig::default()
    };
    let (_state, app, library) = harness(true, vec![provider]).await;
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/login?provider=corp")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let loc = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let tx_cookie = oidc_tx_cookie_header(&res);
    let parsed = url::Url::parse(&loc).unwrap();
    let state_raw = parsed
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .expect("state");
    let nonce = parsed
        .query_pairs()
        .find(|(k, _)| k == "nonce")
        .map(|(_, v)| v.into_owned())
        .expect("nonce");
    let now = chrono::Utc::now().timestamp();
    let id_token = crate::oidc_verify::test_id_token(&serde_json::json!({
        "iss": issuer,
        "aud": "bookclerk",
        "sub": "corp-admin-1",
        "exp": now + 600,
        "iat": now,
        "nonce": nonce,
        "email": "admin@corp.example",
        "email_verified": true,
        "groups": ["bookclerk-admins"]
    }));
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at-1",
            "token_type": "Bearer",
            "id_token": id_token
        })))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/userinfo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "corp-admin-1",
            "email": "admin@corp.example",
            "email_verified": true
        })))
        .mount(&idp)
        .await;

    let res = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/auth/oidc/callback?code=ok&state={state_raw}"))
                .header(axum::http::header::COOKIE, &tx_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SEE_OTHER, "{res:?}");
    let users = library.list_users().await.unwrap();
    assert!(
        users.iter().any(|u| {
            u.email.as_deref() == Some("admin@corp.example") && u.role == UserRole::Administrator
        }),
        "{users:?}"
    );
}

#[tokio::test]
async fn mock_oidc_rejects_unverified_email_link() {
    use bookclerk_library::UserRole;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let idp = MockServer::start().await;
    let issuer = idp.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/openid-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(discovery_doc(&issuer)))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/jwks"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(crate::oidc_verify::test_jwks_json()),
        )
        .mount(&idp)
        .await;

    let owner = {
        let provider = OidcProviderConfig {
            id: "corp".into(),
            name: "Corp".into(),
            issuer: Some(issuer.clone()),
            client_id: "bookclerk".into(),
            provision: OidcProvisionMode::InviteOnly,
            link_by_email: true,
            ..OidcProviderConfig::default()
        };
        let (_state, app, library) = harness(true, vec![provider]).await;
        library
            .create_user_with_profile(
                UserRole::Owner,
                Some("Owner"),
                None,
                Some("owner@corp.example"),
                None,
            )
            .await
            .unwrap();
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/oidc/login?provider=corp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let loc = res
            .headers()
            .get(axum::http::header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let tx_cookie = oidc_tx_cookie_header(&res);
        let parsed = url::Url::parse(&loc).unwrap();
        let state_raw = parsed
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap();
        let nonce = parsed
            .query_pairs()
            .find(|(k, _)| k == "nonce")
            .map(|(_, v)| v.into_owned())
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        let id_token = crate::oidc_verify::test_id_token(&serde_json::json!({
            "iss": issuer,
            "aud": "bookclerk",
            "sub": "attacker",
            "exp": now + 600,
            "iat": now,
            "nonce": nonce,
            "email": "owner@corp.example",
            "email_verified": false
        }));
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "at-1",
                "id_token": id_token
            })))
            .mount(&idp)
            .await;
        let res = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/auth/oidc/callback?code=ok&state={state_raw}"))
                    .header(axum::http::header::COOKIE, &tx_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SEE_OTHER);
        let loc = res
            .headers()
            .get(axum::http::header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(loc.contains("sso_error=no_role"), "{loc}");
        library
    };
    let identities = owner
        .list_portal_identities_for_user(owner.list_users().await.unwrap()[0].id)
        .await
        .unwrap();
    assert!(
        identities.iter().all(|p| !p.provider.starts_with("oidc:")),
        "{identities:?}"
    );
}

/// Runs a whole provider step-up for a linked Owner, with `claims` merged
/// into the ID token, and returns the authorize URL and where the callback
/// sent the browser, with the cookies it set.
async fn step_up(claims: Value) -> (url::Url, String, String) {
    use bookclerk_library::UserRole;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let idp = MockServer::start().await;
    let issuer = idp.uri();
    for (at, body) in [
        ("/.well-known/openid-configuration", discovery_doc(&issuer)),
        ("/jwks", crate::oidc_verify::test_jwks_json()),
        ("/userinfo", serde_json::json!({ "sub": "owner-sub" })),
    ] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&idp)
            .await;
    }
    let provider = OidcProviderConfig {
        id: "corp".into(),
        name: "Corp".into(),
        issuer: Some(issuer.clone()),
        client_id: "bookclerk".into(),
        ..OidcProviderConfig::default()
    };
    let (_state, app, library) = harness(true, vec![provider]).await;
    let session = portal_cookie_for_user(&library, UserRole::Owner, "Owner").await;
    let owner = library.list_users().await.unwrap()[0].id;
    library
        .link_portal_identity_to_user("oidc:corp", "owner-sub", owner, Some("Owner"))
        .await
        .unwrap();
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/elevate?provider=corp")
                .header(axum::http::header::COOKIE, &session)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::TEMPORARY_REDIRECT);
    let tx_cookie = oidc_tx_cookie_header(&res);
    let authorize = url::Url::parse(
        res.headers()[axum::http::header::LOCATION]
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let asked = |name: &str| {
        authorize
            .query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .unwrap()
    };
    assert_eq!(asked("prompt"), "login");
    assert_eq!(asked("max_age"), "0");
    let now = chrono::Utc::now().timestamp();
    let mut id_claims = serde_json::json!({
        "iss": issuer,
        "aud": "bookclerk",
        "sub": "owner-sub",
        "exp": now + 600,
        "iat": now,
        "nonce": asked("nonce"),
    });
    id_claims
        .as_object_mut()
        .unwrap()
        .extend(claims.as_object().unwrap().clone());
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "at-1",
            "token_type": "Bearer",
            "id_token": crate::oidc_verify::test_id_token(&id_claims),
        })))
        .mount(&idp)
        .await;
    let res = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/auth/oidc/callback?code=ok&state={}",
                    asked("state")
                ))
                .header(
                    axum::http::header::COOKIE,
                    format!("{session}; {tx_cookie}"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let text = |name| {
        res.headers()
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect::<Vec<_>>()
            .join("; ")
    };
    let to = text(axum::http::header::LOCATION);
    let cookies = text(axum::http::header::SET_COOKIE);
    (authorize, to, cookies)
}

/// A provider that let a still-signed-in browser through, or that will not
/// say when the person signed in, does not elevate the Owner.
#[tokio::test]
async fn elevation_requires_a_fresh_provider_sign_in() {
    let now = chrono::Utc::now().timestamp();
    let operator = format!("{}=", crate::auth::SESSION_COOKIE);

    let (authorize, to, cookies) = step_up(serde_json::json!({ "auth_time": now })).await;
    let asked: Vec<_> = authorize.query_pairs().into_owned().collect();
    assert!(
        asked.contains(&("prompt".into(), "login".into())),
        "{asked:?}"
    );
    assert!(asked.contains(&("max_age".into(), "0".into())), "{asked:?}");
    assert_eq!(to, "/settings");
    assert!(cookies.contains(&operator), "{cookies}");

    for claims in [
        serde_json::json!({}),
        serde_json::json!({ "auth_time": now - 3600 }),
        // Before this request: the provider reused an earlier sign-in.
        serde_json::json!({ "auth_time": now - 300 }),
        serde_json::json!({ "auth_time": now + 3600 }),
        serde_json::json!({ "auth_time": "yesterday" }),
    ] {
        let (_, to, cookies) = step_up(claims.clone()).await;
        assert!(!cookies.contains(&operator), "{claims}: {cookies}");
        assert!(to.contains("sso_error="), "{claims}: {to}");
    }
}
