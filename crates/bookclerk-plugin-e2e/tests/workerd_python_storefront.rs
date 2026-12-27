//! A storefront written in Python (`fixtures/python-storefront`), called
//! through the host's own storefront adapter in a jailed workerd isolate:
//! sign-in keeps the credentials the guest made, a scan follows its pages
//! into the library with the instance's settings applied, and a fetch
//! drains every kind of body the Python SDK takes (`bytes`, and a function
//! called when the host reads the file, answering bytes or a `Response`).

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;

use std::path::PathBuf;

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_library::{LibraryStore, SourceScope};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, open_host_control_plane_with_store, DatabaseRegistry,
    PluginGrantStore, SessionServices,
};
use bookclerk_source::{DownloadOptions, FetchOptions, LoginOptions, ScanOptions, SourceError};
use uuid::Uuid;

/// The fixture's id in `plugin.toml`.
const PLUGIN_ID: &str = "python_store";

/// The text in the fixture's module that the test replaces with the password
/// the store accepts in this run.
const PASSWORD_SLOT: &str = "@PASSWORD@";

/// The account the test signs in.
const EMAIL: &str = "reader@example.com";

/// Awaits a guest call within the harness deadline.
async fn within<T>(what: &str, call: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(ng_harness::RPC_TIMEOUT, call)
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline(&format!("{what} timed out")))
}

/// A password sign-in for [`EMAIL`].
fn sign_in(password: &str) -> LoginOptions {
    LoginOptions {
        marketplace: "us".into(),
        email: Some(EMAIL.into()),
        password: Some(password.into()),
        ..LoginOptions::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_python_storefront_signs_in_scans_and_fetches() {
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/python-storefront");
    let files = tempfile::tempdir().expect("tempdir");
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    paths.ensure_dirs().expect("files dirs");
    let root = paths.files_dir.join("plugins").join(PLUGIN_ID);
    std::fs::create_dir_all(root.join("modules")).expect("install dir");
    std::fs::copy(fixture.join("plugin.toml"), root.join("plugin.toml")).expect("fixture copy");
    // Made up for this run, so no password sits in the source.
    let password = Uuid::new_v4().to_string();
    let module = std::fs::read_to_string(fixture.join("modules/plugin.py")).expect("fixture");
    assert_eq!(module.matches(PASSWORD_SLOT).count(), 1);
    std::fs::write(
        root.join("modules/plugin.py"),
        module.replace(PASSWORD_SLOT, &password),
    )
    .expect("fixture module");
    let mut config = Config {
        paths: Some(paths),
        ..Default::default()
    };
    config.plugins.isolation = Isolation::Required;
    let plugin = discover_plugins(&config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == PLUGIN_ID)
        .expect("plugin discovered");
    let mut grants = PluginGrantStore::default();
    grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    grants
        .save(&config.paths().files_dir)
        .expect("write plugin-grants.json");
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("memory store"),
    );
    let cp =
        open_host_control_plane_with_store(&config, DatabaseRegistry::default(), store.clone())
            .await
            .expect("control plane");
    let sources = tokio::time::timeout(
        ng_harness::SPAWN_TIMEOUT,
        cp.load_sources(&SessionServices::default()),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
    .expect("load sources");
    let source = sources.get(PLUGIN_ID).expect("the storefront starts");
    let scope = SourceScope::new(store.clone(), plugin.plugin_key().canonical(), PLUGIN_ID);

    // A refusal the guest raises arrives with its reason, and keeps nothing.
    let other = Uuid::new_v4().to_string();
    let refused = within("sign-in", source.login(&scope, sign_in(&other)))
        .await
        .expect_err("a wrong password");
    assert!(refused.to_string().contains("wrong password"), "{refused}");
    assert!(scope.list_accounts().await.expect("accounts").is_empty());

    let account = within("sign-in", source.login(&scope, sign_in(&password)))
        .await
        .expect("sign-in");
    assert_eq!(account.account_id, EMAIL);
    let kept = scope
        .load_credentials_json(EMAIL)
        .await
        .expect("read")
        .expect("the sign-in is kept");
    assert_eq!(kept["token"], "python-token");

    let summary = within("scan", source.scan(&scope, ScanOptions::default()))
        .await
        .expect("scan");
    assert_eq!((summary.books_upserted, summary.pages), (3, 2));
    let mut titles: Vec<String> = store
        .all_acquire_titles(None)
        .await
        .expect("titles")
        .into_iter()
        .map(|row| row.title)
        .collect();
    titles.sort();
    // The shelf is the setting's default, as `CONFIG` delivers it.
    assert_eq!(titles, ["First (unset)", "Second (unset)", "Third (unset)"]);

    let options = FetchOptions {
        download: DownloadOptions::default(),
        cache_dir: files.path().join("fetch"),
        files_dir: files.path().to_path_buf(),
        budget: None,
        cancel: None,
        resume_dir: None,
    };
    let fetched = within("fetch", source.fetch_title(&scope, EMAIL, "P-2", &options))
        .await
        .expect("fetch");
    let parts: Vec<Vec<u8>> = fetched
        .parts
        .iter()
        .map(|part| std::fs::read(&part.path).expect("a drained part"))
        .collect();
    assert_eq!(
        parts,
        [
            b"ID3 first part of P-2".to_vec(),
            b"ID3 second part of P-2".to_vec(),
            b"ID3 third part of P-2".to_vec()
        ]
    );
    let missing: SourceError = within("fetch", source.fetch_title(&scope, EMAIL, "P-9", &options))
        .await
        .expect_err("a title the store does not have");
    assert!(missing.to_string().contains("no title P-9"), "{missing}");
}
