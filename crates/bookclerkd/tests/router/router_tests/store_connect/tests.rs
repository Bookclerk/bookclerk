use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use bookclerk_control_plane::LiveTopic;
use bookclerk_library::{JobKind, LibraryStore, UserRole};
use bookclerk_source::{
    AccountMatch, ContentSource, FetchOptions, LoginOptions, OAuthProgress, PortalAuthMode,
    ScanOptions, ScanSummary, SourceAccount, SourceBrand, SourceError, SourceFetch,
};
use bookclerkd_core::embedded::as_window;
use tower::ServiceExt;

use crate::auth::tests::portal_cookie_for;

/// The plugin key of [`PasswordStore`].
const STORE: &str = "test:pwstore";

/// A password store that accepts every sign-in.
pub(crate) struct PasswordStore;

#[async_trait::async_trait]
impl ContentSource for PasswordStore {
    fn id(&self) -> &str {
        "pwstore"
    }

    fn plugin_key(&self) -> &str {
        STORE
    }

    fn display_name(&self) -> &str {
        "Password store"
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::Password
    }

    fn portal_brand(&self) -> SourceBrand {
        SourceBrand {
            id: "pwstore",
            name: "Password store",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "https://example.invalid/icon",
        }
    }

    async fn login(
        &self,
        scope: &bookclerk_library::SourceScope,
        opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        let account_id = opts.email.expect("the page sends an email");
        scope
            .upsert_account(&account_id, &opts.marketplace, None, true)
            .await
            .unwrap();
        scope
            .save_source_auth(&account_id, "auth", b"stub-login-token")
            .await
            .unwrap();
        Ok(SourceAccount {
            account_id,
            source: "pwstore".into(),
            marketplace: opts.marketplace,
            label: None,
            scan_enabled: true,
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
        _opts: ScanOptions,
    ) -> bookclerk_source::Result<ScanSummary> {
        Err(SourceError::api("not in this test"))
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &FetchOptions,
    ) -> bookclerk_source::Result<SourceFetch> {
        Err(SourceError::api("not in this test"))
    }
}

/// A store that signs in through the browser and never ends its sign-in.
struct BrowserStore;

#[async_trait::async_trait]
impl ContentSource for BrowserStore {
    fn id(&self) -> &str {
        PasswordStore.id()
    }

    fn plugin_key(&self) -> &str {
        STORE
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::Oauth
    }

    fn portal_brand(&self) -> SourceBrand {
        PasswordStore.portal_brand()
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        Err(SourceError::api("browser sign-in only"))
    }

    async fn login_with_oauth_progress(
        &self,
        _scope: &bookclerk_library::SourceScope,
        opts: LoginOptions,
        on_progress: &(dyn Fn(OAuthProgress) + Send + Sync),
    ) -> bookclerk_source::Result<SourceAccount> {
        on_progress(OAuthProgress::LoginUrl {
            url: opts.sign_in.expect("the portal offers a path").path,
            qr: None,
            session_id: Some("session".into()),
        });
        std::future::pending().await
    }

    async fn list_accounts(
        &self,
        scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        PasswordStore.list_accounts(scope).await
    }

    async fn scan(
        &self,
        scope: &bookclerk_library::SourceScope,
        opts: ScanOptions,
    ) -> bookclerk_source::Result<ScanSummary> {
        PasswordStore.scan(scope, opts).await
    }

    async fn fetch_title(
        &self,
        scope: &bookclerk_library::SourceScope,
        account_id: &str,
        title_id: &str,
        opts: &FetchOptions,
    ) -> bookclerk_source::Result<SourceFetch> {
        PasswordStore
            .fetch_title(scope, account_id, title_id, opts)
            .await
    }
}

/// The desktop window's sign-in goes to the localhost address the app serves
/// at that moment, and is refused while it serves none a browser here can
/// use; a browser's own sign-in stays on the address it is on.
#[tokio::test]
async fn the_window_s_sign_in_follows_the_address_the_app_serves() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::node_api::tests::test_state(&files).await;
    state.sources.write().await.register(Arc::new(BrowserStore));
    let user = store
        .create_user(UserRole::Member, Some("Reader"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user.id, Some("Reader"))
        .await
        .unwrap();
    let cookie = portal_cookie_for(&store, &identity.provider, &identity.external_user_id).await;
    let origin = state.config.read().await.integrations.public_origin.clone();
    let app = crate::api::router(state.clone(), None);
    let start = || {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/portal/sources/pwstore/oauth/start")
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(origin) = &origin {
            request = request.header(header::ORIGIN, origin);
        }
        let app = app.clone();
        let request = request.body(Body::from("{}")).unwrap();
        async move {
            let answer = app.oneshot(request).await.unwrap();
            let status = answer.status();
            let body = axum::body::to_bytes(answer.into_body(), 64 * 1024)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            (status, body["url"].as_str().unwrap_or_default().to_owned())
        }
    };

    for listen in [None, Some("192.0.2.7:9100".into())] {
        *state.last_bound_listen.write().await = listen;
        let (status, _) = as_window(start()).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }
    *state.last_bound_listen.write().await = Some("127.0.0.1:9100".into());
    let (status, url) = as_window(start()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        url.starts_with("http://localhost:9100/api/portal/sign-in/"),
        "{url}"
    );
    let (status, url) = start().await;
    assert_eq!(status, StatusCode::OK);
    assert!(url.starts_with("/api/portal/sign-in/"), "{url}");
}

/// The scan jobs in the queue.
async fn scans(store: &LibraryStore) -> Vec<bookclerk_library::JobRecord> {
    store
        .list_jobs(50)
        .await
        .unwrap()
        .into_iter()
        .filter(|job| job.kind == JobKind::Scan)
        .collect()
}

/// Connecting a store account tells the open pages and queues one scan of
/// that account; connecting it again while the scan waits adds no other, and
/// the scheduled scan of the account folds into it too.
#[tokio::test]
async fn connecting_an_account_scans_it_and_tells_the_pages() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store) = crate::node_api::tests::test_state(&files).await;
    state
        .sources
        .write()
        .await
        .register(Arc::new(PasswordStore));
    let user = store
        .create_user(UserRole::Member, Some("Reader"), None)
        .await
        .unwrap();
    let identity = store
        .ensure_local_portal_identity(user.id, Some("Reader"))
        .await
        .unwrap();
    let cookie = portal_cookie_for(&store, &identity.provider, &identity.external_user_id).await;
    // An account of someone else that no sign-in here may scan.
    store
        .upsert_account(STORE, "other@example.com", "us", None, true, "pwstore")
        .await
        .unwrap();
    let app = crate::api::router(Arc::clone(&state), None);
    let mut pokes = crate::live::subscribe_pokes();

    let mut first = None;
    for _ in 0..2 {
        let password = ["pass", "word"].concat();
        let body = serde_json::json!({"email": "reader@example.com", "password": password});
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/portal/sources/pwstore/login")
                    .header(header::HOST, "127.0.0.1:8787")
                    .header(header::ORIGIN, "http://127.0.0.1:8787")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        // Other tests' pokes reach this process-wide feed too.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while pokes.recv().await.unwrap() != LiveTopic::Accounts {}
        })
        .await
        .expect("the open pages are told");
        for _ in 0..500 {
            if !scans(&store).await.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let jobs = scans(&store).await;
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        assert_eq!(
            jobs[0].payload.account.as_deref(),
            Some("reader@example.com")
        );
        assert_eq!(jobs[0].payload.account_match, AccountMatch::ExactId);
        assert_eq!(*first.get_or_insert(jobs[0].id.clone()), jobs[0].id);
    }

    // A repeat, awaited, and the scan of everything find the queued job.
    let first = first.unwrap();
    let again = crate::jobs::enqueue_connected_scan(&state, STORE, "reader@example.com")
        .await
        .unwrap();
    assert_eq!(again, Some(crate::jobs::AdmitJob::Duplicate(first.clone())));
    let all = crate::jobs::enqueue_scan(
        Arc::clone(&state),
        bookclerk_control_plane::ScanRequester::Operator,
        None,
        None,
        bookclerk_library::JobTrigger::Scheduler,
    )
    .await
    .unwrap();
    assert!(
        all.contains(&crate::jobs::AdmitJob::Duplicate(first)),
        "{all:?}"
    );
    assert_eq!(scans(&store).await.len(), 2, "the other account's own scan");
}
