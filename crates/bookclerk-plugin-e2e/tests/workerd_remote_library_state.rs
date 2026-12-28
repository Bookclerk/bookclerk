//! A remote library's own database, through the calls the daemon makes.
//!
//! The Audiobookshelf plugin, as shipped (`integration-audiobookshelf`'s
//! committed `modules/`), syncs listening progress from a loopback server
//! that never changes. It remembers what it sent in its `LISTENING_STATE`
//! database, so a guest started again sends nothing the second time.
//! Without that database it sends every row at every start, and with one
//! that cannot be opened it does not start.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;
#[path = "support/sqlite_guest.rs"]
mod sqlite;

use std::path::{Path, PathBuf};

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_integrations::Integration;
use bookclerk_library::{LibraryStore, NewBook, UserRole};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, load_external_database, open_library_store,
    prepared_open_from_resolved, DiscoveredPlugin, ExternalIntegration, PluginDatabases,
    PluginGrantStore, SessionServices,
};
use bookclerk_plugin_sdk::ExtensibleConfig;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The plugin's id in `plugin.toml`.
const ID: &str = "audiobookshelf";

/// The book the server's one listener is reading.
const ASIN: &str = "B00REMOTE1";

/// Starts a server with one user, half way through one book.
///
/// # Returns
///
/// Its loopback port.
async fn server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut chunk = [0_u8; 4096];
                    match stream.read(&mut chunk).await {
                        Ok(n) if n > 0 => head.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or_default();
                let (status, body) = match path.split('?').next().unwrap_or_default() {
                    "/api/users" => (
                        "200 OK",
                        json!({ "users": [{ "id": "u1", "username": "riley" }] }),
                    ),
                    "/api/users/u1" => (
                        "200 OK",
                        json!({ "id": "u1", "mediaProgress": [{
                            "libraryItemId": "i1",
                            "duration": 3600,
                            "progress": 0.5,
                            "currentTime": 1800,
                            "isFinished": false,
                            "lastUpdate": 1_700_000_000_000_i64,
                        }] }),
                    ),
                    "/api/items/i1" => (
                        "200 OK",
                        json!({ "media": { "metadata": { "title": "A Title", "asin": ASIN } } }),
                    ),
                    _ => ("404 Not Found", json!({})),
                };
                let body = body.to_string();
                let _ = stream
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                             content-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    port
}

/// Installs the packaged plugin and approves what it asks for, reaching only
/// the server at `port`.
fn install(config: &Config, port: u16) -> DiscoveredPlugin {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/optional/integration-audiobookshelf");
    let files: &Path = &config.paths().files_dir;
    let root = files.join("plugins").join(ID);
    std::fs::create_dir_all(root.join("modules")).expect("install dir");
    std::fs::copy(source.join("plugin.toml"), root.join("plugin.toml")).expect("manifest");
    for module in std::fs::read_dir(source.join("modules")).expect("bundle") {
        let module = module.expect("module");
        std::fs::copy(module.path(), root.join("modules").join(module.file_name()))
            .expect("module copy");
    }
    let plugin = discover_plugins(config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == ID)
        .expect("plugin discovered");
    let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
    grant.operator_denied_domains = std::mem::take(&mut grant.domains);
    let host = format!("127.0.0.1:{port}");
    grant.operator_added_domains.insert(host.clone());
    grant.domains.insert(host);
    grant.operator_added_cidrs.insert("127.0.0.1/32".into());
    grant.address_cidrs.insert("127.0.0.1/32".into());
    let mut grants = PluginGrantStore::default();
    grants.upsert(grant);
    grants.save(files).expect("write plugin-grants.json");
    plugin
}

/// Starts the plugin, syncs once and stops it.
///
/// # Returns
///
/// How many positions reached the library.
///
/// # Errors
///
/// Returns the host's refusal to start the plugin.
async fn start_and_sync(
    plugin: &DiscoveredPlugin,
    config: &Config,
    library: &LibraryStore,
    port: u16,
    databases: Option<PluginDatabases>,
) -> bookclerk_plugin_host::Result<usize> {
    let integration = tokio::time::timeout(
        ng_harness::SPAWN_TIMEOUT,
        ExternalIntegration::spawn_prepared(
            plugin,
            config,
            SessionServices {
                databases,
                ..SessionServices::default()
            },
            prepared_open_from_resolved(
                ExtensibleConfig::json(&json!({ "base_url": format!("http://127.0.0.1:{port}") })),
                ExtensibleConfig::json(&json!({ "api_key": "key" })),
                0,
            ),
            false,
        ),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))?;
    Ok(tokio::time::timeout(
        ng_harness::RPC_TIMEOUT,
        integration.sync_listening_progress(library),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("the listening sync timed out"))
    .expect("the listening sync succeeds"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_remote_library_sends_only_what_changed() {
    let Some(guest) = sqlite::guest() else {
        return;
    };
    let port = server().await;
    let files = tempfile::tempdir().expect("tempdir");
    let mut config = Config {
        paths: Some(Paths::from_files_dir(files.path().to_path_buf())),
        ..Default::default()
    };
    config.plugins.isolation = Isolation::Required;
    config.paths().ensure_dirs().expect("files dirs");
    sqlite::install(&config.paths().files_dir, &guest);
    let registry = load_external_database(&config).await.expect("sqlite guest");
    let library = open_library_store(&config, &registry)
        .await
        .expect("library");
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
        .expect("patron");
    library
        .link_portal_identity_to_user(ID, "u1", patron.id, None)
        .await
        .expect("link");
    let plugin = install(&config, port);
    let active = registry.active().expect("the sqlite guest");
    let databases = PluginDatabases::new(active, library.clone());

    for (databases, sent, case) in [
        (Some(databases.clone()), 1, "first"),
        (Some(databases.clone()), 0, "again, nothing changed"),
        (None, 1, "without its database"),
    ] {
        let synced = start_and_sync(&plugin, &config, &library, port, databases)
            .await
            .unwrap_or_else(|err| panic!("{case}: {err}"));
        assert_eq!(synced, sent, "{case}");
    }

    // A database that cannot be opened stops the plugin: running without it
    // would look as if everything were new.
    let key = plugin.plugin_key().canonical();
    library
        .remove_plugin_databases(key, None)
        .await
        .expect("forget the database");
    library
        .record_plugin_database(key, "LISTENING_STATE", "other", "other", "unit")
        .await
        .expect("a database another adapter holds");
    let refused = start_and_sync(&plugin, &config, &library, port, Some(databases))
        .await
        .expect_err("the plugin must not start")
        .to_string();
    assert!(refused.contains("LISTENING_STATE"), "{refused}");
}
