//! `POST /api/store-books/take`: a free book enters the library through
//! the caller's own account and queues one download; a store that sells
//! its books, an unknown book, a patron without the control and one whose
//! scope hides the book are refused and leave nothing behind.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use bookclerk_control_plane::{
    set_member_control_overrides, set_patron_scope, ControlOverrides, PatronScope, RuleEffect,
    ScopeField, ScopeRule,
};
use bookclerk_library::{JobKind, LibraryStore};
use bookclerk_plugin_abi::{Credit, CreditRole, ExpressionKind, MediaKind, WorkKind};
use bookclerk_source::{
    CatalogHit, ContentSource, FetchOptions, LoginOptions, PortalAuthMode, ScanOptions,
    ScanSummary, SourceAccount, SourceBrand, SourceError, SourceFetch,
};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

/// The operator token of the harness.
const TOKEN: &str = "op-token-free";

/// A store with no sign-in: `free` gives its books away, any other id does
/// not say so.
struct OpenStore(&'static str);

#[async_trait::async_trait]
impl ContentSource for OpenStore {
    fn id(&self) -> &str {
        self.0
    }

    fn plugin_key(&self) -> &str {
        self.0
    }

    fn display_name(&self) -> &str {
        "Free store"
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::None
    }

    fn portal_brand(&self) -> SourceBrand {
        SourceBrand {
            id: "free",
            name: "Free store",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#111111",
            icon_url: "https://example.invalid/icon",
        }
    }

    fn offers_open_titles(&self) -> bool {
        self.0 == "free"
    }

    async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        let answered = match product_id {
            "47" => "47",
            // The store answers about another book.
            "48" => "47",
            "503" => return Err(SourceError::api("the store is down")),
            _ => return Ok(None),
        };
        Ok(Some(CatalogHit {
            product_id: answered.into(),
            title: "Emma".into(),
            media_kind: MediaKind::Audio,
            work_kind: WorkKind::Book,
            expression_kind: ExpressionKind::Narration,
            credits: vec![Credit {
                name: "Jane Austen".into(),
                role: CreditRole::Author,
                ..Credit::default()
            }],
            ..CatalogHit::default()
        }))
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        Err(SourceError::api("no sign-in"))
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
        Err(SourceError::api("nothing to scan"))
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

/// Sends `body` as the operator, or with `cookie`.
async fn take(app: &axum::Router, cookie: Option<&str>, body: Value) -> (StatusCode, Value) {
    let request = Request::post("/api/store-books/take").header("content-type", "application/json");
    let request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}")),
    };
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

/// The request for a book of the free store.
fn book(product_id: &str) -> Value {
    json!({"store": "free", "product_id": product_id})
}

/// The harness with the free store and one that sells its books, and the
/// cookie and user id of a member.
async fn harness() -> (axum::Router, LibraryStore, String, i64) {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let mut sources = state.sources.write().await;
    sources.register(Arc::new(OpenStore("free")));
    sources.register(Arc::new(OpenStore("sells")));
    drop(sources);
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let user = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    (app, library, cookie, user)
}

#[tokio::test]
async fn a_member_adds_a_free_book_and_its_download_is_queued_once() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (app, library, cookie, _) = harness().await;

    let (status, taken) = take(&app, Some(&cookie), book("47")).await;
    assert_eq!(status, StatusCode::OK, "{taken}");
    let job_id = taken["job_id"].as_str().expect("a download").to_string();
    let job = library.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(job.kind, JobKind::Acquire);
    assert!(!job.payload.paced, "a person asked for it");

    let accounts = library.list_accounts_for_plugin("free").await.unwrap();
    assert_eq!(accounts.len(), 1, "{accounts:?}");
    assert!(!accounts[0].scan_enabled, "there is nothing to scan");

    // Asking again finds the same book, account and download.
    let (status, again) = take(&app, Some(&cookie), book("47")).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, taken);
    let accounts = library.list_accounts_for_plugin("free").await.unwrap();
    assert_eq!(accounts.len(), 1, "{accounts:?}");

    // The operator holds the same work through an account of its own.
    let (status, theirs) = take(&app, None, book("47")).await;
    assert_eq!(status, StatusCode::OK, "{theirs}");
    assert_eq!(theirs["work_id"], taken["work_id"]);
    let accounts = library.list_accounts_for_plugin("free").await.unwrap();
    assert_eq!(accounts.len(), 2, "{accounts:?}");
}

#[tokio::test]
async fn a_book_that_cannot_be_taken_is_refused_and_leaves_nothing() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let (app, library, cookie, user) = harness().await;
    let member = Some(cookie.as_str());

    for (body, expected) in [
        (book(" 47"), StatusCode::BAD_REQUEST),
        (
            json!({"store": "sells", "product_id": "47"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"store": "absent", "product_id": "47"}),
            StatusCode::NOT_FOUND,
        ),
        (book("1"), StatusCode::NOT_FOUND),
        (book("48"), StatusCode::NOT_FOUND),
        (book("503"), StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let (status, answer) = take(&app, member, body.clone()).await;
        assert_eq!(status, expected, "{body}: {answer}");
    }
    let (status, _) = take(&app, Some("nobody=1"), book("47")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // A patron whose scope hides the author finds no such book.
    let hide = PatronScope {
        rules: vec![ScopeRule {
            field: ScopeField::Author,
            value: "Jane Austen".into(),
            effect: RuleEffect::Exclude,
        }],
        ..PatronScope::default()
    };
    set_patron_scope(&library, user, Some(hide)).await.unwrap();
    let (status, answer) = take(&app, member, book("47")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    set_patron_scope(&library, user, None).await.unwrap();

    // Nor may one who can't connect stores bring a book in this way.
    let overrides = ControlOverrides {
        link_accounts: Some(false),
        ..ControlOverrides::default()
    };
    set_member_control_overrides(&library, user, overrides)
        .await
        .unwrap();
    let (status, answer) = take(&app, member, book("47")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");

    let accounts = library.list_accounts_for_plugin("free").await.unwrap();
    assert!(accounts.is_empty(), "{accounts:?}");
}
