//! The listening history of a remote library, read by the host from a
//! running workerd guest (`fixtures/listening-history`) through the call
//! the daemon's listening sync makes.
//!
//! - **With a history**: every page is asked for, a session that says
//!   nothing usable is left out, what is left counts for the linked patron,
//!   and the next sync goes on from the stored cursor.
//! - **Without one**: a guest that does not implement `listeningSessions`
//!   answers `unsupported`, and the sync of positions still succeeds.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;

use std::path::PathBuf;

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_integrations::Integration;
use bookclerk_library::{LibraryStore, NewBook, UserRole};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, prepared_open_from_resolved, DiscoveredPlugin,
    ExternalIntegration, PluginGrantStore, SessionServices,
};
use bookclerk_plugin_sdk::ExtensibleConfig;
use serde_json::json;

/// The fixture's id in `plugin.toml`.
const ID: &str = "history_probe";

/// The book the fixture's sessions are about.
const ASIN: &str = "B00HISTORY";

/// Installs the fixture with `main_module` as its entry, approves what its
/// manifest asks for, and spawns it as a deployed integration.
///
/// # Returns
///
/// The running integration, and the files directory it lives in.
async fn spawn(main_module: &str) -> (ExternalIntegration, tempfile::TempDir) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/listening-history");
    let files = tempfile::tempdir().expect("tempdir");
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let root = paths.files_dir.join("plugins").join(ID);
    std::fs::create_dir_all(root.join("modules")).expect("install dir");
    let manifest = std::fs::read_to_string(source.join("plugin.toml")).expect("manifest");
    let entry = "main_module = \"index.js\"";
    assert!(manifest.contains(entry), "the fixture names its entry");
    std::fs::write(
        root.join("plugin.toml"),
        manifest.replace(entry, &format!("main_module = \"{main_module}\"")),
    )
    .expect("manifest copy");
    for module in ["index.js", "without.js"] {
        std::fs::copy(
            source.join("modules").join(module),
            root.join("modules").join(module),
        )
        .expect("module copy");
    }
    let mut config = Config {
        paths: Some(paths),
        ..Default::default()
    };
    config.plugins.isolation = Isolation::Required;
    let plugin: DiscoveredPlugin = discover_plugins(&config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == ID)
        .expect("plugin discovered");
    let mut grants = PluginGrantStore::default();
    grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    grants
        .save(&config.paths().files_dir)
        .expect("write plugin-grants.json");
    let empty = || ExtensibleConfig::json(&json!({}));
    let integration = tokio::time::timeout(
        ng_harness::SPAWN_TIMEOUT,
        ExternalIntegration::spawn_prepared(
            &plugin,
            &config,
            SessionServices::default(),
            prepared_open_from_resolved(empty(), empty(), 0),
            false,
        ),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
    .unwrap_or_else(|err| panic!("spawn through the workerd front door failed: {err}"));
    (integration, files)
}

/// A library in memory that holds [`ASIN`], and a patron linked to the
/// fixture's user `u1` under `provider`.
///
/// # Returns
///
/// The library and the patron's id.
async fn library(provider: &str) -> (LibraryStore, i64) {
    let library = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("memory store"),
    );
    library
        .upsert_account("audible", "a1", "us", None, true, "audible")
        .await
        .expect("account");
    library
        .upsert_book(&NewBook::minimal(ASIN, "a1", "us", "A Title"))
        .await
        .expect("book");
    let patron = library
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .expect("patron")
        .id;
    library
        .link_portal_identity_to_user(provider, "u1", patron, None)
        .await
        .expect("link");
    (library, patron)
}

/// Runs one listening sync, as the daemon does.
async fn sync(integration: &ExternalIntegration, library: &LibraryStore) {
    tokio::time::timeout(
        ng_harness::RPC_TIMEOUT,
        integration.sync_listening_progress(library),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("the listening sync timed out"))
    .expect("the listening sync succeeds");
}

/// Milliseconds `patron` listened, over everything the library holds.
async fn heard(library: &LibraryStore, patron: i64) -> u64 {
    library
        .listening_slots(&[patron], 0..i64::MAX)
        .await
        .expect("slots")
        .iter()
        .map(|slot| slot.listened_ms)
        .sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_guests_history_counts_for_the_linked_patron_once() {
    let (integration, _files) = spawn("index.js").await;
    let (library, patron) = library(integration.id()).await;
    // The second sync asks from the stored cursor and finds nothing new.
    for _ in 0..2 {
        sync(&integration, &library).await;
        assert_eq!(heard(&library, patron).await, 1_800_000 + 600_500);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_guest_without_a_history_still_syncs_positions() {
    let (integration, _files) = spawn("without.js").await;
    let (library, patron) = library(integration.id()).await;
    sync(&integration, &library).await;
    assert_eq!(heard(&library, patron).await, 0);
}
