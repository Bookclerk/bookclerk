//! Test support shared with the daemon crates' test suites (the
//! `test-support` feature): a bootstrapped daemon state without the
//! daemon's hooks, the lock that keeps the process data key stable, and a
//! portal session cookie. Never enabled by product builds.

// Test fixtures: a setup step that fails fails the test that asked for it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use bookclerk_config::Config;
use bookclerk_control_plane::bootstrap_control_plane;
use bookclerk_library::LibraryStore;

use crate::api::AppState;
use crate::auth::PORTAL_SESSION_COOKIE;

/// In-memory daemon state for control-plane publication tests.
pub fn control_plane_test_state(store: LibraryStore, config: bookclerk_config::Config) -> AppState {
    use std::sync::OnceLock;

    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

    AppState {
        config: Arc::new(RwLock::new(config)),
        library: Arc::new(RwLock::new(store)),
        database_registry: Arc::new(RwLock::new(
            bookclerk_plugin_host::DatabaseRegistry::default(),
        )),
        job_notify: Arc::new(Notify::new()),
        capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
        job_runtime: Arc::new(RwLock::new(())),
        work_lock: Mutex::new(()),
        discover_gate: Arc::new(Semaphore::new(1)),
        work_vectors: Arc::default(),
        taste_jobs: Default::default(),
        integrations: Arc::new(RwLock::new(
            bookclerk_integrations::IntegrationRegistry::new(),
        )),
        sources: Arc::new(RwLock::new(bookclerk_source::SourceRegistry::new())),
        destinations: Arc::new(RwLock::new(
            bookclerk_plugin_host::DestinationRegistry::default(),
        )),
        auth: Arc::new(RwLock::new(Arc::new(crate::auth::OperatorAuthState::new(
            "test-token".into(),
            1,
            false,
            1,
            1,
        )))),
        reload_lock: Mutex::new(()),
        listen_reload: Arc::new(Notify::new()),
        last_bound_listen: RwLock::new(None),
        bound_addrs: RwLock::default(),
        tray: RwLock::new(None),
        tray_handoff: Mutex::new(None),
        deployment_runtime: OnceLock::new(),
        node_api_tls_bound: std::sync::Mutex::default(),
        catalog_lease: Default::default(),
        library_swaps: tokio::sync::watch::Sender::new(0),
        covers: Arc::new(crate::covers::CoverService::detached()),
        samples: Arc::new(crate::samples::SampleService::detached()),
        hooks: std::sync::OnceLock::new(),
    }
}

/// A bootstrapped single-node library and its daemon state.
pub async fn test_state(
    files: &tempfile::TempDir,
) -> (Arc<crate::api::AppState>, bookclerk_library::LibraryStore) {
    test_state_with(files, "").await
}

/// [`test_state`] with `config_toml` as the daemon's `config.toml`.
///
/// # Panics
///
/// Panics when the test files directory or library cannot be set up.
pub async fn test_state_with(
    files: &tempfile::TempDir,
    config_toml: &str,
) -> (Arc<crate::api::AppState>, bookclerk_library::LibraryStore) {
    let files_path = files.path();
    std::fs::write(files_path.join("config.toml"), config_toml).unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&files_path.join("library.db"))
        .await
        .unwrap();
    bookclerk_library::apply_host_schema(&db).await.unwrap();
    let store = bookclerk_library::LibraryStore::from_connection(db);
    bootstrap_control_plane(
        &store,
        files_path,
        &files_path.join("cache"),
        None,
        &Config::default(),
    )
    .await
    .unwrap();
    let config = Config::load(
        Some(files_path.to_path_buf()),
        Some(files_path.join("config.toml")),
    )
    .unwrap();
    let state = Arc::new(control_plane_test_state(store.clone(), config));
    (state, store)
}

/// Install a process DEK when tests have not already configured one.
///
/// Production hosts call [`bookclerk_library::configure_master_key_with`] at
/// startup. Claim redeem HMACs the portal session from that key so HTTP
/// retries reuse the same atomic operation id.
///
/// Holds the process DEK stable while a test derives claim fingerprints.
///
/// `oidc_rp` persist tests replace `master.key`; without this lock a redeem
/// retry can HMAC with a different DEK and get 400.
///
/// Bootstrapping the control plane replaces the process DEK too
/// (`align_library_root` installs the files dir's key), and so does a config
/// reload, which re-enrolls the node. Tests that do either hold this lock
/// for their whole run, or they can swap the key between another test's
/// seal and unseal.
pub async fn process_dek_lock() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

/// Gives this process a master key when it has none.
///
/// Serialized: parallel harness setup must not race on creating/reading a
/// half-written `master.key` (CI saw `truncated` under `--test-threads>1`).
///
/// # Panics
///
/// Panics when the key cannot be made; only test setup calls it.
pub fn ensure_process_dek() {
    static INIT: std::sync::Once = std::sync::Once::new();
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    INIT.call_once(|| {
        if bookclerk_library::require_master_key(None).is_ok() {
            return;
        }
        let dir = DIR.get_or_init(|| tempfile::tempdir().expect("test master.key dir"));
        bookclerk_library::configure_master_key(dir.path()).expect("test DEK");
    });
}

/// A portal session cookie (`name=value`) for the identity `external` of
/// `provider`, as a sign-in through that provider would set it.
///
/// # Panics
///
/// When the identity does not exist or the session cannot be stored.
pub async fn portal_cookie_for(
    library: &bookclerk_library::LibraryStore,
    provider: &str,
    external: &str,
) -> String {
    use bookclerk_library::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};
    use uuid::Uuid;

    let identity = library
        .get_portal_identity(provider, external)
        .await
        .unwrap()
        .expect("identity");
    let raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(12),
        )
        .await
        .unwrap();
    format!("{PORTAL_SESSION_COOKIE}={raw}")
}
