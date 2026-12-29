//! Tests of the lease a keeper's refresh holds.

use super::*;

/// An empty library, and the folder it lives in.
async fn library() -> (tempfile::TempDir, LibraryStore) {
    let files = tempfile::tempdir().unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&files.path().join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = LibraryStore::from_connection(db);
    (files, store)
}

/// A store whose refresh notes whether another node could take the
/// account's lease meanwhile.
#[derive(Debug, Default)]
struct LeaseWatcher {
    /// Set when the refresh ran and the lease was held.
    held: std::sync::atomic::AtomicBool,
}

/// What every other call of [`LeaseWatcher`] answers.
fn only_refreshes<T>() -> bookclerk_source::Result<T> {
    Err(bookclerk_source::SourceError::api("only refreshes"))
}

/// Takes the refresh lease of account `a1` as another node would.
async fn lease_elsewhere(store: &LibraryStore) -> Option<bookclerk_control_plane::LibraryLease> {
    bookclerk_control_plane::acquire_lease(
        store,
        "account.refresh.local:watcher.a1",
        "another-node",
        Duration::from_secs(60),
    )
    .await
    .unwrap()
}

#[async_trait::async_trait]
impl bookclerk_source::ContentSource for LeaseWatcher {
    fn id(&self) -> &str {
        "watcher"
    }

    fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
        bookclerk_source::PortalAuthMode::Password
    }

    fn portal_brand(&self) -> bookclerk_source::SourceBrand {
        bookclerk_source::SourceBrand {
            id: "watcher",
            name: "Watcher",
            bg: "#000000",
            fg: "#ffffff",
            accent: "#000000",
            icon_url: "",
        }
    }

    async fn login(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::LoginOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
        only_refreshes()
    }

    async fn list_accounts(
        &self,
        _scope: &bookclerk_library::SourceScope,
    ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
        only_refreshes()
    }

    async fn scan(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _opts: bookclerk_source::ScanOptions,
    ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
        only_refreshes()
    }

    async fn fetch_title(
        &self,
        _scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _title_id: &str,
        _opts: &bookclerk_source::FetchOptions,
    ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
        only_refreshes()
    }

    async fn refresh_credentials(
        &self,
        scope: &bookclerk_library::SourceScope,
        _account_id: &str,
        _within: Duration,
    ) -> bookclerk_source::Result<Option<bookclerk_source::CredentialRefresh>> {
        let held = lease_elsewhere(scope.store()).await.is_none();
        self.held.store(held, std::sync::atomic::Ordering::SeqCst);
        Ok(Some(bookclerk_source::CredentialRefresh {
            refreshed: true,
            valid_until_unix_ms: Some(7),
        }))
    }
}

#[tokio::test]
async fn a_kept_sign_in_is_refreshed_under_its_lease_which_is_then_free() {
    let (_files, store) = library().await;
    let scope = store.scope("local:watcher", "watcher");
    let source = LeaseWatcher::default();
    let done = refresh_under_lease(&source, &scope, "a1", REFRESH_AHEAD)
        .await
        .unwrap()
        .unwrap();
    assert!(done.refreshed);
    assert_eq!(done.valid_until_unix_ms, Some(7));
    assert!(source.held.load(std::sync::atomic::Ordering::SeqCst));
    assert!(lease_elsewhere(&store).await.is_some());
}
