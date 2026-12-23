use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use bookclerk_control_plane::LiveTopic;
use bookclerk_library::{JobKind, LibraryStore, UserRole};
use bookclerk_source::{
    AccountMatch, ContentSource, FetchOptions, LoginOptions, PortalAuthMode, ScanOptions,
    ScanSummary, SourceAccount, SourceBrand, SourceError, SourceFetch,
};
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
