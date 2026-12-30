//! Wake, idle sleep and retirement of [`OnDemandSource`] against an
//! in-process storefront double.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_library::{LibraryStore, SourceScope};
use bookclerk_source::{
    CatalogHit, ContentSource, FetchOptions, ImportCredentialsOptions, LoginOptions,
    PortalAuthMode, PurchaseHintOpts, ScanOptions, ScanSummary, SourceAccount, SourceBrand,
    SourceError, SourceFetch, SourcePurchaseHint,
};

use super::{storefront_activates_on_demand, AwakeSource, OnDemandSource};
use crate::activation::{Guest, GuestStarter, OnDemandStatus};

/// Brand the double reports.
const BRAND: SourceBrand = SourceBrand {
    id: "fakestore",
    name: "Fake Store",
    bg: "#000000",
    fg: "#ffffff",
    accent: "#888888",
    icon_url: "",
};

/// Storefront double that counts the calls it answers.
struct FakeSource {
    /// Cleared when the double is told its process exited.
    running: AtomicBool,
    /// Calls this guest answered.
    calls: AtomicUsize,
}

impl FakeSource {
    /// A running double.
    fn new() -> Arc<Self> {
        Arc::new(Self {
            running: AtomicBool::new(true),
            calls: AtomicUsize::new(0),
        })
    }

    /// Counts one answered call.
    fn answered(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl ContentSource for FakeSource {
    fn id(&self) -> &str {
        "fakestore"
    }

    fn plugin_key(&self) -> &str {
        "local:fakestore"
    }

    fn display_name(&self) -> &str {
        "Fake Store"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["fake"]
    }

    fn portal_auth_mode(&self) -> PortalAuthMode {
        PortalAuthMode::Password
    }

    fn portal_brand(&self) -> SourceBrand {
        BRAND
    }

    fn sort_key(&self) -> u32 {
        7
    }

    fn answers_catalog_detail_by_isbn(&self) -> bool {
        true
    }

    fn answers_catalog_detail_by_product_id(&self) -> bool {
        true
    }

    fn answers_catalog_detail_by_asin(&self) -> bool {
        true
    }

    fn answers_customer_reviews(&self) -> bool {
        true
    }

    fn answers_price_by_isbn(&self) -> bool {
        true
    }

    fn answers_store_records(&self) -> bool {
        true
    }

    async fn fetch_store_records(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::StoreRecords> {
        self.answered();
        Ok(Default::default())
    }

    async fn login(
        &self,
        _scope: &SourceScope,
        _opts: LoginOptions,
    ) -> bookclerk_source::Result<SourceAccount> {
        self.answered();
        Err(SourceError::api("login refused by the double"))
    }

    async fn import_credentials(
        &self,
        _scope: &SourceScope,
        _path: &std::path::Path,
        _opts: ImportCredentialsOptions,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        self.answered();
        Ok(Vec::new())
    }

    async fn revoke_credentials(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
    ) -> bookclerk_source::Result<()> {
        self.answered();
        Ok(())
    }

    async fn list_accounts(
        &self,
        _scope: &SourceScope,
    ) -> bookclerk_source::Result<Vec<SourceAccount>> {
        panic!("the proxy lists accounts from the library");
    }

    async fn scan(
        &self,
        _scope: &SourceScope,
        _opts: ScanOptions,
    ) -> bookclerk_source::Result<ScanSummary> {
        self.answered();
        Ok(ScanSummary::default())
    }

    async fn fetch_title(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &FetchOptions,
    ) -> bookclerk_source::Result<SourceFetch> {
        self.answered();
        Ok(SourceFetch {
            parts: Vec::new(),
            m4b_path: None,
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        })
    }

    async fn refresh_credentials(
        &self,
        _scope: &SourceScope,
        _account_id: &str,
        _within: Duration,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CredentialRefresh>> {
        self.answered();
        Ok(Some(bookclerk_source::CredentialRefresh {
            refreshed: true,
            valid_until_unix_ms: None,
        }))
    }

    async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        self.answered();
        Ok(Some(CatalogHit {
            product_id: product_id.to_string(),
            ..CatalogHit::default()
        }))
    }

    async fn catalog_detail_by_isbn(
        &self,
        isbn: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        self.catalog_detail(isbn).await
    }

    async fn catalog_detail_by_asin(
        &self,
        asin: &str,
        _region: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        self.catalog_detail(asin).await
    }

    async fn customer_reviews(
        &self,
        query: &bookclerk_plugin_sdk::ListReviewsParams,
    ) -> bookclerk_source::Result<bookclerk_plugin_sdk::CustomerReviews> {
        self.answered();
        Ok(bookclerk_plugin_sdk::CustomerReviews {
            next_page: Some(query.page + 1),
            ..Default::default()
        })
    }

    async fn purchase_hint(
        &self,
        _opts: &PurchaseHintOpts,
    ) -> bookclerk_source::Result<Option<SourcePurchaseHint>> {
        self.answered();
        Ok(None)
    }

    async fn list_deals(&self, _limit: usize) -> bookclerk_source::Result<Vec<CatalogHit>> {
        self.answered();
        Ok(Vec::new())
    }

    fn answers_feeds(&self) -> bool {
        true
    }

    async fn list_feeds(
        &self,
    ) -> bookclerk_source::Result<Vec<bookclerk_plugin_abi::FeedDescriptor>> {
        self.answered();
        Ok(vec![bookclerk_plugin_abi::FeedDescriptor {
            feed_id: "top".into(),
            title: "Top".into(),
            ..Default::default()
        }])
    }

    async fn read_feed(
        &self,
        query: &bookclerk_source::FeedQuery,
    ) -> bookclerk_source::Result<Option<bookclerk_source::FeedHits>> {
        self.answered();
        Ok(Some(bookclerk_source::FeedHits {
            list_date: Some("2026-12-06".into()),
            entries: vec![bookclerk_source::FeedHit {
                rank: 1,
                previous_rank: None,
                weeks_on_list: None,
                hit: CatalogHit {
                    product_id: query.feed_id.clone(),
                    ..CatalogHit::default()
                },
            }],
            next_cursor: None,
        }))
    }
}

#[async_trait]
impl Guest for FakeSource {
    fn guest_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn guest_pid(&self) -> Option<u32> {
        self.guest_running().then_some(5150)
    }

    async fn stop_guest(&self) -> std::result::Result<(), String> {
        self.running.store(false, Ordering::SeqCst);
        Ok(())
    }
}

/// Guests a [`FakeStarter`] started, shared with the test.
type Started = Arc<std::sync::Mutex<Vec<Arc<FakeSource>>>>;

/// Starter double that hands out fresh [`FakeSource`]s.
struct FakeStarter {
    /// Every guest started on demand, in order.
    started: Started,
}

#[async_trait]
impl GuestStarter<dyn AwakeSource> for FakeStarter {
    async fn start_guest(&self) -> std::result::Result<Arc<dyn AwakeSource>, String> {
        let guest = FakeSource::new();
        self.started
            .lock()
            .expect("started guests")
            .push(Arc::clone(&guest));
        Ok(guest)
    }
}

/// Proxy over a first double that sleeps after `idle`.
fn proxy(idle: Duration) -> (Arc<OnDemandSource>, Arc<FakeSource>, Started) {
    let first = FakeSource::new();
    let started: Started = Arc::new(std::sync::Mutex::new(Vec::new()));
    let proxy = OnDemandSource::wrap(
        Arc::clone(&first) as Arc<dyn AwakeSource>,
        "store-instance",
        Box::new(FakeStarter {
            started: Arc::clone(&started),
        }),
        idle,
    );
    (proxy, first, started)
}

/// A library scope backed by a fresh SQLite file.
async fn scope(dir: &tempfile::TempDir) -> SourceScope {
    let db = bookclerk_plugin_database_sqlite::open_library(&dir.path().join("library.db"))
        .await
        .expect("open sqlite");
    LibraryStore::from_connection(db).scope("local:fakestore", "fakestore")
}

/// Waits until `proxy` has stopped its guest.
async fn wait_asleep(proxy: &OnDemandSource) {
    for _ in 0..100 {
        if !proxy.is_awake() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("idle storefront did not sleep");
}

#[tokio::test]
async fn a_sleeping_storefront_keeps_its_identity_and_lists_accounts_without_waking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let scope = scope(&dir).await;
    let (proxy, first, started) = proxy(Duration::from_millis(30));
    wait_asleep(&proxy).await;
    assert!(!first.guest_running());
    assert_eq!(proxy.id(), "fakestore");
    assert_eq!(proxy.plugin_key(), "local:fakestore");
    assert_eq!(proxy.plugin_instance_id(), Some("store-instance"));
    assert_eq!(proxy.display_name(), "Fake Store");
    assert_eq!(proxy.aliases(), &["fake"]);
    assert_eq!(proxy.portal_auth_mode(), PortalAuthMode::Password);
    assert_eq!(proxy.portal_brand(), BRAND);
    assert_eq!(proxy.sort_key(), 7);
    assert!(proxy.answers_catalog_detail_by_isbn());
    assert!(proxy.answers_catalog_detail_by_product_id());
    assert!(proxy.answers_catalog_detail_by_asin());
    assert!(proxy.answers_customer_reviews());
    assert!(proxy.answers_price_by_isbn());
    assert!(!proxy.answers_price_by_asin());
    assert!(proxy.answers_feeds());
    assert!(proxy.config_options().is_empty());
    assert_eq!(ContentSource::guest_pid(proxy.as_ref()), None);
    assert!(proxy
        .list_accounts(&scope)
        .await
        .expect("accounts")
        .is_empty());
    assert_eq!(proxy.wakes(), 0);
    assert!(started.lock().expect("started").is_empty());
}

#[tokio::test]
async fn storefront_calls_wake_one_guest_and_reach_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let scope = scope(&dir).await;
    let (proxy, _first, started) = proxy(Duration::from_millis(30));
    wait_asleep(&proxy).await;
    let opts = FetchOptions {
        download: bookclerk_source::DownloadOptions::default(),
        cache_dir: dir.path().to_path_buf(),
        budget: None,
        cancel: None,
        resume_dir: None,
    };

    let login = proxy
        .login(&scope, LoginOptions::default())
        .await
        .expect_err("the double refuses login");
    assert!(login.to_string().contains("refused"), "{login}");
    assert!(proxy
        .login_with_oauth_progress(&scope, LoginOptions::default(), &|_| {})
        .await
        .is_err());
    proxy
        .import_credentials(&scope, dir.path(), ImportCredentialsOptions::default())
        .await
        .expect("import");
    proxy
        .revoke_credentials(&scope, "acct")
        .await
        .expect("revoke");
    proxy
        .scan(&scope, ScanOptions::default())
        .await
        .expect("scan");
    proxy
        .fetch_title(&scope, "acct", "title-1", &opts)
        .await
        .expect("fetch");
    assert!(proxy.answers_store_records());
    proxy
        .fetch_store_records(&scope, "acct", "title-1", &opts)
        .await
        .expect("records");
    assert!(proxy
        .catalog_detail("B0001")
        .await
        .expect("detail")
        .is_some());
    assert!(proxy
        .catalog_detail_by_isbn("9780000000001")
        .await
        .expect("isbn")
        .is_some());
    let by_asin = proxy.catalog_detail_by_asin("B000000001", "us").await;
    assert!(by_asin.expect("asin").is_some());
    let reviews = proxy
        .customer_reviews(&bookclerk_plugin_sdk::ListReviewsParams {
            page: 1,
            ..Default::default()
        })
        .await
        .expect("reviews");
    assert_eq!(reviews.next_page, Some(2));
    assert!(proxy
        .purchase_hint(&PurchaseHintOpts::default())
        .await
        .expect("hint")
        .is_none());
    assert_eq!(
        proxy
            .purchase_hints(&[PurchaseHintOpts::default(), PurchaseHintOpts::default()])
            .await
            .expect("hints")
            .len(),
        2
    );
    let answers = proxy
        .purchase_hint_answers(&[PurchaseHintOpts::default()])
        .await
        .expect("answers");
    assert_eq!(answers.len(), 1);
    assert!(answers[0].hint.is_none() && answers[0].records.is_empty());
    assert!(proxy.list_deals(5).await.expect("deals").is_empty());
    assert_eq!(proxy.list_feeds().await.expect("feeds")[0].feed_id, "top");
    let page = proxy
        .read_feed(&bookclerk_source::FeedQuery {
            feed_id: "top".into(),
            region: String::new(),
            cursor: String::new(),
            limit: 0,
        })
        .await
        .expect("feed page")
        .expect("feeds answered");
    assert_eq!(page.entries[0].hit.product_id, "top");

    assert_eq!(proxy.wakes(), 1);
    let guests = started.lock().expect("started").clone();
    assert_eq!(guests.len(), 1);
    assert_eq!(guests[0].calls.load(Ordering::SeqCst), 18);
    assert_eq!(ContentSource::guest_pid(proxy.as_ref()), Some(5150));
    assert_eq!(proxy.idle_timeout(), Duration::from_millis(30));
}

#[tokio::test]
async fn a_retired_storefront_stops_its_guest_and_never_wakes() {
    let (proxy, first, started) = proxy(Duration::from_secs(60));
    proxy.retire().await;
    assert!(proxy.is_retired());
    assert!(!first.guest_running());
    let err = proxy.list_deals(1).await.expect_err("retired");
    assert!(err.to_string().contains("was stopped"), "{err}");
    assert!(started.lock().expect("started").is_empty());
    assert!(!proxy.sleep_if_idle().await, "nothing left to stop");
}

/// A manifest with `entrypoints` and `extra` TOML appended.
fn manifest(runtime: &str, entrypoints: &str, extra: &str) -> crate::PluginManifest {
    let command = if runtime == "native" {
        "command = \"./probe\"\n"
    } else {
        ""
    };
    let text = format!(
        "api_version = 3\nid = \"probe\"\nversion = \"0.1.0\"\nruntime = \"{runtime}\"\n{command}\
         entrypoints = [{entrypoints}]\n\n[capabilities.network]\nmode = \"deny\"\n\n{extra}"
    );
    bookclerk_plugin_manifest::parse(&text).expect("manifest")
}

/// `[media]` for a storefront or metadata plugin.
const MEDIA: &str = "[media]\nworks = [\"book\"]\nlists = [\"audio\"]\n";

/// `[workerd]` and a module for a Python isolate.
const PYTHON: &str = "[workerd]\ncompatibility_date = \"2026-08-01\"\n\
compatibility_flags = [\"python_workers\", \"disable_python_external_sdk\"]\n\
main_module = \"plugin.py\"\n\n[[modules]]\nname = \"plugin.py\"\n\
path = \"plugin.py\"\ntype = \"python\"\n";

#[test]
fn python_storefronts_sleep() {
    assert!(storefront_activates_on_demand(&manifest(
        "workerd",
        "\"storefront\"",
        &format!("{MEDIA}\n{PYTHON}")
    )));
}

#[test]
fn only_plain_storefronts_sleep() {
    assert!(storefront_activates_on_demand(&manifest(
        "native",
        "\"storefront\"",
        MEDIA
    )));
    assert!(!storefront_activates_on_demand(&manifest(
        "native",
        "\"storefront\", \"metadata\"",
        MEDIA
    )));
    assert!(!storefront_activates_on_demand(&manifest(
        "native",
        "\"storage\"",
        ""
    )));
}

#[tokio::test]
async fn a_sleeping_storefront_wakes_to_refresh_a_sign_in() {
    let dir = tempfile::tempdir().expect("tempdir");
    let scope = scope(&dir).await;
    let (proxy, _first, started) = proxy(Duration::from_millis(30));
    wait_asleep(&proxy).await;
    let refresh = proxy
        .refresh_credentials(&scope, "a", Duration::from_secs(60))
        .await
        .expect("refresh")
        .expect("the storefront refreshes on request");
    assert!(refresh.refreshed);
    assert_eq!(started.lock().expect("started guests").len(), 1);
}

/// Starter double whose guest never gets ready.
struct StuckStarter;

#[async_trait]
impl GuestStarter<dyn AwakeSource> for StuckStarter {
    async fn start_guest(&self) -> std::result::Result<Arc<dyn AwakeSource>, String> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_refresh_gives_up_on_a_storefront_that_does_not_start() {
    let dir = tempfile::tempdir().expect("tempdir");
    let scope = scope(&dir).await;
    let proxy = OnDemandSource::wrap(
        FakeSource::new() as Arc<dyn AwakeSource>,
        "store-instance",
        Box::new(StuckStarter),
        Duration::from_millis(30),
    );
    wait_asleep(&proxy).await;
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let refresh = proxy
        .refresh_credentials(&scope, "a", Duration::from_secs(60))
        .await;
    assert!(refresh.is_err());
    assert!(started.elapsed() < crate::host::WAKE_LIMIT + Duration::from_secs(1));
}
