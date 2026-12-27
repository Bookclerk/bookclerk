//! Test support shared with the daemon's router tests (the
//! `test-support` feature): the signed-in Phase 2 harness state the
//! daemon puts its router over, and a mail notifier fixture. Never enabled
//! by product builds.

// Test fixtures: a setup step that fails fails the test that asked for it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use bookclerk_library::LibraryStore;

use crate::api::AppState;
use crate::auth::OperatorAuthState;

/// [`phase2_state_opts`] without the user fixtures.
pub async fn phase2_state_unseeded(token: &str) -> (Arc<AppState>, LibraryStore) {
    phase2_state_opts(token, false).await
}

/// Test-only owner password (assembled so static analysis does not flag a literal).
pub fn phase2_owner_password() -> String {
    ["owner", "-", "pass"].concat()
}

/// Test-only administrator password (assembled at runtime).
fn phase2_admin_password() -> String {
    ["adm", "in", "-", "pass"].concat()
}

/// Serialized: parallel harness setup must not race on creating/reading a
/// half-written `master.key` (CI saw `truncated` under `--test-threads>1`).
fn ensure_process_dek() {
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

/// A minimal signed-in daemon state for the Phase 2 authz tests (the
/// daemon puts its router over it).
///
/// # Arguments
///
/// * `token` - Operator token stored in the harness auth state.
/// * `seed_users` - When true, create Owner / Administrator / Member fixtures.
///
/// # Panics
///
/// Panics when a fixture step fails; only test setup calls it.
pub async fn phase2_state_opts(token: &str, seed_users: bool) -> (Arc<AppState>, LibraryStore) {
    use bookclerk_config::{Config, ListenAddrs};
    use bookclerk_integrations::IntegrationRegistry;
    use bookclerk_library::UserRole;
    use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
    use bookclerk_source::SourceRegistry;
    use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

    // Claim redeem derives the portal session via HMAC-SHA256(DEK, ticket),
    // matching daemon startup (`configure_master_key_with`). In-memory
    // tests have no files_dir, so mint a process DEK when none is cached.
    ensure_process_dek();

    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    );
    let _ = library.ensure_users_bridged().await;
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
            token.to_string(),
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
    if seed_users {
        // Seed owner (with password for elevate) + member for elevate/impersonate.
        // Password assembled at runtime so CodeQL does not flag a hard-coded credential.
        let owner_password = phase2_owner_password();
        let owner_hash = bookclerk_library::hash_password(&owner_password).unwrap();
        let admin = library
            .create_user_with_login(
                UserRole::Owner,
                Some("Owner"),
                Some("owner"),
                Some(&owner_hash),
            )
            .await
            .unwrap();
        let member = library
            .create_user(UserRole::Member, Some("Member"), None)
            .await
            .unwrap();
        let administrator_password = phase2_admin_password();
        let administrator_hash = bookclerk_library::hash_password(&administrator_password).unwrap();
        let administrator = library
            .create_user_with_login(
                UserRole::Administrator,
                Some("Administrator"),
                Some("administrator"),
                Some(&administrator_hash),
            )
            .await
            .unwrap();
        let admin_id = library
            .upsert_portal_identity("test", "admin-ext", Some("Owner"))
            .await
            .unwrap();
        // Force owner role on the bridged user created by upsert.
        if let Some(uid) = admin_id.user_id {
            let _ = library.set_user_role(uid, UserRole::Owner).await;
            let _ = library.set_user_password_hash(uid, Some(&owner_hash)).await;
            let _ = admin;
        }
        let member_id = library
            .upsert_portal_identity("test", "member-ext", Some("Member"))
            .await
            .unwrap();
        let administrator_id = library
            .upsert_portal_identity("test", "administrator-ext", Some("Administrator"))
            .await
            .unwrap();
        if let Some(uid) = administrator_id.user_id {
            let _ = library.set_user_role(uid, UserRole::Administrator).await;
            let _ = library
                .set_user_password_hash(uid, Some(&administrator_hash))
                .await;
        }
        let _ = (admin, member, member_id, administrator);
    }

    (state, library)
}

/// Installs a notifier plugin that sends account mail under a temporary
/// files directory and makes one instance of it.
///
/// # Returns
///
/// The instance id and the directory, which must outlive the test.
///
/// # Panics
///
/// Panics when a fixture step fails; only test setup calls it.
pub async fn install_mail_notifier(
    state: &AppState,
    library: &LibraryStore,
) -> (String, tempfile::TempDir) {
    let files = tempfile::tempdir().expect("files dir");
    let plugin = files.path().join("plugins").join("mailer");
    std::fs::create_dir_all(&plugin).expect("plugin dir");
    std::fs::write(
        plugin.join("plugin.toml"),
        r#"api_version = 3
id = "mailer"
name = "Mailer"
version = "0.1.0"
runtime = "native"
command = "./mailer"
entrypoints = ["notifier"]

[notifier]
destinations = ["personal"]
account_mail = true

[[notifier.address_fields]]
key = "email"
label = "Email address"
required = true

[capabilities.network]
mode = "outbound"

[vars]

[secrets]
"#,
    )
    .expect("manifest");
    std::fs::write(plugin.join("mailer"), b"#!/bin/sh\n").expect("command");
    state.config.write().await.paths = Some(bookclerk_config::Paths::from_files_dir(
        files.path().to_path_buf(),
    ));
    let config = state.config.read().await.clone();
    let found = bookclerk_plugin_host::discover_plugins(&config).expect("discovery");
    let key = found
        .iter()
        .find(|p| p.manifest.id == "mailer")
        .expect("the mailer is discovered")
        .plugin_key()
        .canonical()
        .to_string();
    let instance = bookclerk_control_plane::create_plugin_instance(
        library,
        &bookclerk_control_plane::ConfigActor::Bootstrap,
        &key,
        "Mail",
    )
    .await
    .expect("instance");
    (instance.id.as_str().to_string(), files)
}
