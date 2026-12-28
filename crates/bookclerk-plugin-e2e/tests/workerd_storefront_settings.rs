//! A storefront's settings, from the instance document to the running guest.
//!
//! The GraphicAudio plugin, as shipped (`source-graphicaudio`'s committed
//! `modules/`), is enrolled and deployed on a library, then opened by the
//! host's own control plane in a jailed workerd isolate. Its `access`
//! setting picks between two services, so where its requests arrive says
//! what `CONFIG` held:
//!
//! - **`device`**: sign-in and scan call the Access App, also for an account
//!   stored with a token and no password.
//! - **Another value**: the same credentials sign in and scan at the web
//!   store, so a gateway that drops settings fails the `device` cases.
//! - **Its own database**: a second scan sends nothing the first one sent,
//!   whichever way the host started the plugin.
//! - **Not covered**: without the `config` grant the plugin does not start,
//!   and a stored setting its manifest does not declare never reaches it.
//!
//! Both services are loopback listeners, and the grant reaches nothing
//! else: a guest that fell back to its default addresses would be refused
//! by the host instead of calling the real store.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;
#[path = "support/sqlite_guest.rs"]
mod sqlite;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_control_plane::{
    default_instance_for_key, load_instance_config, parse_setting_text, replace_instance_config,
    require_plugin_schema, set_setting, ConfigActor, InstanceConfigReplace,
};
use bookclerk_library::{LibraryStore, SourceScope};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, load_external_database, open_host_control_plane_with_store,
    open_library_store, reconcile_local_deployments, AuthorizedLocalPackages, DatabaseRegistry,
    DiscoveredPlugin, HostControlPlane, LiveDeploymentRuntime, PluginGrantStore, SessionServices,
};
use bookclerk_source::{ContentSource, LoginOptions, ScanOptions};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::RwLock;

/// The plugin's id in `plugin.toml`.
const PLUGIN_ID: &str = "graphicaudio";

/// The account every case signs in or scans.
const EMAIL: &str = "reader@example.com";

/// The activation token the fake Access App gives and accepts.
const TOKEN: &str = "device-token-1";

/// The master key unlocked for one install serves the whole process, so one
/// case runs at a time.
static ONE_INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// One request a fake service saw.
#[derive(Clone, Debug)]
struct Seen {
    /// Method and path, such as `GET /access/api/products`.
    line: String,
    /// The `authorization` header, when sent.
    authorization: Option<String>,
    /// The body.
    body: String,
}

/// Which of GraphicAudio's two services a listener plays.
#[derive(Clone, Copy)]
enum Service {
    /// The Access App API, behind `base_url`.
    AccessApp,
    /// The web store, behind `store_url`. It is always down: which service
    /// was asked is the point, not what it answers.
    Store,
}

/// A loopback HTTP service that records its requests.
struct Fake {
    /// The loopback port.
    port: u16,
    /// What it saw, in order.
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Fake {
    /// Starts `service` on a free loopback port.
    async fn start(service: Service) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(answer(stream, service, Arc::clone(&log)));
            }
        });
        Self { port, seen }
    }

    /// Takes the request lines seen since the last call.
    fn take(&self) -> Vec<Seen> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

/// Reads one request, records it and answers for `service`.
async fn answer(mut stream: TcpStream, service: Service, log: Arc<Mutex<Vec<Seen>>>) {
    let mut raw = Vec::new();
    let (head, body_start, length) = loop {
        let mut chunk = [0_u8; 4096];
        match stream.read(&mut chunk).await {
            Ok(n) if n > 0 => raw.extend_from_slice(&chunk[..n]),
            _ => return,
        }
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
        let length = header(&head, "content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        break (head, end + 4, length);
    };
    while raw.len() < body_start + length {
        let mut chunk = [0_u8; 4096];
        match stream.read(&mut chunk).await {
            Ok(n) if n > 0 => raw.extend_from_slice(&chunk[..n]),
            _ => return,
        }
    }
    let line = head
        .lines()
        .next()
        .and_then(|l| l.rsplit_once(' '))
        .map(|(line, _)| line.to_owned())
        .unwrap_or_default();
    let authorization = header(&head, "authorization");
    let (status, body) = match (service, line.as_str()) {
        (Service::AccessApp, "POST /access/activation/login") => {
            ("200 OK", json!({ "token": TOKEN }))
        }
        (Service::AccessApp, "GET /access/api/products")
            if authorization.as_deref() == Some(TOKEN) =>
        {
            ("200 OK", json!([{ "Id": "7", "ProductName": "Seven" }]))
        }
        _ => ("503 Service Unavailable", json!({})),
    };
    log.lock().unwrap().push(Seen {
        line,
        authorization,
        body: String::from_utf8_lossy(&raw[body_start..]).into_owned(),
    });
    let body = body.to_string();
    let _ = stream
        .write_all(
            format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await;
}

/// The trimmed value of the header `name` (lower case) in a request head.
fn header(head: &str, name: &str) -> Option<String> {
    head.lines().skip(1).find_map(|l| {
        let (key, value) = l.split_once(':')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_owned())
    })
}

/// A library with the packaged plugin installed and approved, and the two
/// services its settings name.
struct Install {
    /// Keeps the files directory alive.
    files: tempfile::TempDir,
    /// The host configuration.
    config: Config,
    /// The library the control plane opens on.
    store: LibraryStore,
    /// The database guest behind the plugin's own databases; empty when the
    /// library is in memory.
    databases: DatabaseRegistry,
    /// The Access App.
    app: Fake,
    /// The web store.
    web: Fake,
}

impl Install {
    /// Installs and enrolls the plugin, then stores its settings with
    /// `access` set to the given value.
    async fn new(access: &str) -> Self {
        Self::with_database(access, None).await
    }

    /// [`Self::new`] with the library, and the plugin's own database, in the
    /// SQLite guest at the given path.
    async fn with_database(access: &str, guest: Option<&Path>) -> Self {
        let app = Fake::start(Service::AccessApp).await;
        let web = Fake::start(Service::Store).await;
        let files = tempfile::tempdir().expect("tempdir");
        let paths = Paths::from_files_dir(files.path().to_path_buf());
        paths.ensure_dirs().expect("files dirs");
        let root = paths.files_dir.join("plugins").join(PLUGIN_ID);
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../bookclerk-plugins/optional/source-graphicaudio");
        std::fs::create_dir_all(root.join("modules")).expect("install dir");
        std::fs::copy(source.join("plugin.toml"), root.join("plugin.toml")).expect("manifest");
        for module in std::fs::read_dir(source.join("modules")).expect("bundle") {
            let module = module.expect("module");
            std::fs::copy(module.path(), root.join("modules").join(module.file_name()))
                .expect("module copy");
        }
        let mut config = Config {
            paths: Some(paths),
            ..Default::default()
        };
        config.plugins.isolation = Isolation::Required;
        let (databases, store) = if let Some(guest) = guest {
            sqlite::install(&config.paths().files_dir, guest);
            let databases = load_external_database(&config).await.expect("sqlite guest");
            let store = open_library_store(&config, &databases)
                .await
                .expect("library");
            (databases, store)
        } else {
            let memory = bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("memory store");
            (
                DatabaseRegistry::default(),
                LibraryStore::from_connection(memory),
            )
        };
        let install = Self {
            files,
            config,
            store,
            databases,
            app,
            web,
        };
        install.approve(true);
        // Enrollment pins the settings schema and creates the instance.
        install.open().await;
        install
            .set(&[
                ("access", access),
                (
                    "base_url",
                    &format!("http://127.0.0.1:{}/access", install.app.port),
                ),
                (
                    "store_url",
                    &format!("http://127.0.0.1:{}", install.web.port),
                ),
            ])
            .await;
        install
    }

    /// The installed plugin.
    fn plugin(&self) -> DiscoveredPlugin {
        discover_plugins(&self.config)
            .expect("discover")
            .into_iter()
            .find(|found| found.manifest.id == PLUGIN_ID)
            .expect("plugin discovered")
    }

    /// Approves what the manifest asks for, with its store hosts replaced by
    /// the two loopback services, and the `config` binding only when asked.
    fn approve(&self, with_config: bool) {
        let plugin = self.plugin();
        let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
        grant.operator_denied_domains = std::mem::take(&mut grant.domains);
        for port in [self.app.port, self.web.port] {
            let host = format!("127.0.0.1:{port}");
            grant.operator_added_domains.insert(host.clone());
            grant.domains.insert(host);
        }
        grant.operator_added_cidrs.insert("127.0.0.1/32".into());
        grant.address_cidrs.insert("127.0.0.1/32".into());
        if !with_config {
            assert!(
                grant.bindings.remove("config"),
                "the manifest asks for CONFIG"
            );
        }
        let mut grants = PluginGrantStore::default();
        grants.upsert(grant);
        grants
            .save(&self.config.paths().files_dir)
            .expect("write plugin-grants.json");
    }

    /// Opens the control plane, as the CLI does: enrolls what is installed
    /// and lists what is deployed.
    async fn open(&self) -> HostControlPlane {
        let cp = open_host_control_plane_with_store(
            &self.config,
            self.databases.clone(),
            self.store.clone(),
        )
        .await
        .expect("control plane");
        assert_eq!(cp.present.len(), 1, "the approved plugin is deployed");
        cp
    }

    /// Writes settings to the default instance's document.
    async fn set(&self, settings: &[(&str, &str)]) {
        let plugin = self.plugin();
        let key = plugin.plugin_key().canonical();
        let pinned = require_plugin_schema(&self.store, key)
            .await
            .expect("schema");
        let instance = default_instance_for_key(&self.store, key)
            .await
            .expect("instance")
            .expect("enrollment created the instance");
        let document = load_instance_config(&self.store, &instance.id)
            .await
            .expect("document");
        let mut body = document.body.clone();
        for (name, text) in settings {
            let value = parse_setting_text(&pinned.schema, name, text).expect("declared setting");
            set_setting(&mut body, name, Some(value));
        }
        let outcome = replace_instance_config(
            &self.store,
            &ConfigActor::Operator { id: "test".into() },
            &instance.id,
            &pinned.schema,
            document.revision,
            &body,
            "storefront-settings",
        )
        .await
        .expect("replace");
        assert!(matches!(outcome, InstanceConfigReplace::Applied(_)));
    }

    /// Starts the deployed storefront; `None` when the host refused it.
    async fn start(&self) -> Option<Arc<dyn ContentSource>> {
        let cp = self.open().await;
        let sources = tokio::time::timeout(
            ng_harness::SPAWN_TIMEOUT,
            cp.load_sources(&SessionServices::default()),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
        .expect("load sources");
        sources.get(PLUGIN_ID)
    }

    /// Starts the deployed storefront as the daemon does, through the
    /// deployment reconciler.
    async fn start_as_daemon(&self) -> (LiveDeploymentRuntime, Arc<dyn ContentSource>) {
        let node = self.open().await.session.node.node_id;
        let runtime = LiveDeploymentRuntime::new(
            Arc::new(RwLock::new(self.config.clone())),
            Arc::new(RwLock::new(self.store.clone())),
            Arc::default(),
            Arc::default(),
            Arc::default(),
        );
        if let Some(database) = self.databases.active() {
            runtime.set_plugin_databases(database);
        }
        tokio::time::timeout(
            ng_harness::SPAWN_TIMEOUT,
            reconcile_local_deployments(
                &self.store,
                &self.config,
                &node,
                &AuthorizedLocalPackages::default(),
                &runtime,
            ),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
        .expect("reconcile");
        let source = runtime.sources.read().await.get(PLUGIN_ID);
        (runtime, source.expect("the storefront starts"))
    }

    /// The plugin's view of the library.
    fn scope(&self) -> SourceScope {
        SourceScope::new(
            self.store.clone(),
            self.plugin().plugin_key().canonical(),
            PLUGIN_ID,
        )
    }

    /// Stores the account with a device token, and a password when given.
    async fn keep_account(&self, password: Option<&str>) {
        let scope = self.scope();
        scope
            .upsert_account(EMAIL, "us", None, true)
            .await
            .expect("account");
        let mut credentials = json!({
            "token": TOKEN,
            "client_id": "bookclerk-test",
            "email": EMAIL,
            "marketplace": "us",
        });
        if let Some(password) = password {
            credentials["password"] = Value::from(password);
        }
        scope
            .save_credentials_json(EMAIL, &credentials)
            .await
            .expect("credentials");
    }

    /// Signs in with a password, as Accounts does.
    async fn login(&self, source: &Arc<dyn ContentSource>) -> bookclerk_source::Result<()> {
        let options = LoginOptions {
            marketplace: "us".into(),
            email: Some(EMAIL.into()),
            password: Some("hunter2 & co".into()),
            ..LoginOptions::default()
        };
        tokio::time::timeout(
            ng_harness::RPC_TIMEOUT,
            source.login(&self.scope(), options),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("sign-in timed out"))
        .map(drop)
    }

    /// Scans the account.
    ///
    /// # Returns
    ///
    /// How many titles reached the library.
    async fn scan(&self, source: &Arc<dyn ContentSource>) -> bookclerk_source::Result<usize> {
        tokio::time::timeout(
            ng_harness::RPC_TIMEOUT,
            source.scan(&self.scope(), ScanOptions::default()),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("scan timed out"))
        .map(|summary| summary.books_upserted)
    }

    /// Asserts that a sign-in and a scan of an account with both a token
    /// and a password go to the web store, and none of it to the Access App.
    async fn assert_uses_the_store(&self, source: &Arc<dyn ContentSource>) {
        self.keep_account(Some("hunter2")).await;
        for step in ["sign-in", "scan"] {
            let failed = match step {
                "sign-in" => self.login(source).await.is_err(),
                _ => self.scan(source).await.is_err(),
            };
            assert!(failed, "{step}: the store is down");
            let asked = self.web.take();
            assert_eq!(
                asked.first().map(|seen| seen.line.as_str()),
                Some("GET /customer/account/login/"),
                "{step}: {asked:?}"
            );
            assert!(self.app.take().is_empty(), "{step} left the device path");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_access_signs_in_and_scans_through_the_access_app() {
    let _one = ONE_INSTALL.lock().await;
    let install = Install::new("device").await;
    let source = install.start().await.expect("the storefront starts");

    install.login(&source).await.expect("device sign-in");
    let asked = install.app.take();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].line, "POST /access/activation/login");
    assert!(
        asked[0].body.contains("password=hunter2+%26+co"),
        "the sign-in is a form"
    );
    let kept = install
        .scope()
        .load_credentials_json(EMAIL)
        .await
        .expect("read")
        .expect("the sign-in is kept");
    assert_eq!(kept["token"], TOKEN);

    // The saved token alone, then with a password: without the setting the
    // second one would scan at the web store.
    for password in [None, Some("hunter2")] {
        install.keep_account(password).await;
        assert_eq!(install.scan(&source).await.expect("device scan"), 1);
        let asked = install.app.take();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0].line, "GET /access/api/products");
        assert_eq!(asked[0].authorization.as_deref(), Some(TOKEN));
    }
    assert!(install.web.take().is_empty(), "nothing asked the web store");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_access_value_signs_in_and_scans_at_the_store() {
    let _one = ONE_INSTALL.lock().await;
    for access in ["web", "zip"] {
        let install = Install::new(access).await;
        let source = install.start().await.expect("the storefront starts");
        install.assert_uses_the_store(&source).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grant_without_config_starts_no_storefront() {
    let _one = ONE_INSTALL.lock().await;
    let install = Install::new("device").await;
    install.approve(false);
    install.keep_account(None).await;
    assert!(
        install.start().await.is_none(),
        "a storefront must not run without the settings it declares"
    );
    assert!(install.app.take().is_empty());
    assert!(install.web.take().is_empty());

    // Approving `config` is all that was missing.
    install.approve(true);
    let source = install.start().await.expect("the storefront starts");
    assert_eq!(install.scan(&source).await.expect("device scan"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_the_manifest_does_not_declare_is_not_delivered() {
    let _one = ONE_INSTALL.lock().await;
    let install = Install::new("device").await;
    // The next release drops `access`; the stored `device` stays behind.
    let path = install
        .files
        .path()
        .join("plugins")
        .join(PLUGIN_ID)
        .join("plugin.toml");
    let manifest = std::fs::read_to_string(&path).expect("manifest");
    let start = manifest
        .find("[[settings]]\nkey = \"access\"")
        .expect("the manifest declares access");
    let end = start
        + 1
        + manifest[start + 1..]
            .find("[[settings]]\n")
            .expect("another setting follows");
    let version = install.plugin().manifest.version.expect("version");
    let next = format!("{}{}", &manifest[..start], &manifest[end..]).replacen(
        &format!("version = \"{version}\""),
        "version = \"99.0.0\"",
        1,
    );
    std::fs::write(&path, next).expect("next release");
    assert_eq!(install.plugin().manifest.version.as_deref(), Some("99.0.0"));
    install.approve(true);

    // The plugin's own default is the web store. The addresses in the same
    // document still arrive, or no request would reach it.
    let source = install.start().await.expect("the storefront starts");
    install.assert_uses_the_store(&source).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_scan_sends_only_what_changed_since_the_first() {
    let _one = ONE_INSTALL.lock().await;
    let Some(guest) = sqlite::guest() else {
        return;
    };
    let install = Install::with_database("device", Some(&guest)).await;
    install.keep_account(None).await;
    // The plugin remembers what it sent in its own `SCAN_STATE` database,
    // also when it starts again.
    for (round, sent) in [("first", 1), ("second", 0)] {
        let source = install.start().await.expect("the storefront starts");
        assert_eq!(
            install.scan(&source).await.expect("scan"),
            sent,
            "{round} scan"
        );
    }
    let (_runtime, source) = install.start_as_daemon().await;
    let sent = install.scan(&source).await.expect("scan");
    assert_eq!(sent, 0, "a scan by the daemon's own guest");
}
