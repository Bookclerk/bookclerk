//! Current-node deployment reconcile: operator packages installed as
//! versions, materialization by digest (also on a second node), activation
//! of another version, a host-local ledger hit, revision apply, foreign host,
//! secrets, desired `absent`, and instance document resolution against the
//! installed `[[settings]]` schema.

#![allow(clippy::missing_docs_in_private_items)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use std::sync::Arc;

use crate::consent::{consent_request, PluginGrant, PluginGrantStore};
use crate::discover::DiscoveredPlugin;
use crate::instance_bindings::prepare_open_for_instance;
use crate::PROCESS_DEK_TEST_LOCK as TEST_LOCK;
use crate::{
    discover_plugins, load_authorized_local_packages, reconcile_local_deployments,
    AuthorizedLocalPackages, DeploymentRuntime, DeploymentSpawn, LiveDeploymentRuntime,
    LocalPackage, SpawnHealth, AUTHORIZED_PACKAGE_DIR,
};
use async_trait::async_trait;
use bookclerk_config::{Config, Isolation};
use bookclerk_control_plane::{activate_version, load_active_version, ARTIFACT_BLOB_SCHEME};
use bookclerk_control_plane::{
    create_plugin_instance, ensure_plugin_deployment, import_instance_config_if_absent,
    load_deployment, load_instance_config, load_observation, replace_instance_config,
    replace_plugin_deployment, seal_instance_secret, ConfigActor, DeploymentReplace,
    DeploymentStatus, DesiredState, InstanceConfigReplace, InstanceSecretRefV1,
    PluginInstanceConfigV1, SettingValue,
};
use bookclerk_library::LibraryStore;
use bookclerk_plugin_catalog::{
    host_bookclerk_target, InstallLedger, InstallOptions, Installer, PluginKey, TrustPolicy,
};

/// Runs `fut` while counting [`discover_plugins`](crate::discover_plugins) calls on this task.
async fn with_discover_count<F, T>(fut: F) -> (T, usize)
where
    F: std::future::Future<Output = T>,
{
    let calls = Arc::new(AtomicUsize::new(0));
    let value = crate::discover::DISCOVER_CALLS
        .scope(Arc::clone(&calls), fut)
        .await;
    (value, calls.load(Ordering::Relaxed))
}

/// Stops `pid` without the `kill` binary, which Windows images do not ship.
#[allow(unsafe_code)]
fn kill_pid(pid: u32) {
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        assert_eq!(rc, 0, "kill {pid}: {}", std::io::Error::last_os_error());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, TerminateProcess, PROCESS_TERMINATE,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            assert!(!handle.is_null(), "OpenProcess {pid}");
            let rc = TerminateProcess(handle, 1);
            let _ = CloseHandle(handle);
            assert_ne!(rc, 0, "TerminateProcess {pid}");
        }
    }
}

struct Probe {
    fail_health: bool,
    spawns: Mutex<Vec<DeploymentSpawn>>,
    retired: Mutex<Vec<String>>,
}

impl Probe {
    fn new(_files: PathBuf, fail_health: bool) -> Self {
        Self {
            fail_health,
            spawns: Mutex::new(Vec::new()),
            retired: Mutex::new(Vec::new()),
        }
    }

    fn last_root(&self) -> PathBuf {
        self.spawns
            .lock()
            .expect("spawns")
            .last()
            .and_then(|spawn| spawn.plugin_root.clone())
            .expect("a spawn with a root")
    }
}

#[async_trait]
impl DeploymentRuntime for Probe {
    async fn spawn_and_health(&self, request: &DeploymentSpawn) -> SpawnHealth {
        let root = request.plugin_root.as_deref().expect("spawn root");
        assert!(
            root.join("plugin.toml").is_file(),
            "tree missing plugin.toml"
        );
        self.spawns.lock().expect("spawns").push(request.clone());
        if self.fail_health {
            SpawnHealth::HealthFailed {
                detail: "forced health failure".into(),
            }
        } else {
            SpawnHealth::Healthy
        }
    }

    async fn guest_root(&self, plugin_instance_id: &str) -> Option<PathBuf> {
        self.spawns
            .lock()
            .expect("spawns")
            .iter()
            .rev()
            .find(|spawn| spawn.plugin_instance_id == plugin_instance_id)
            .and_then(|spawn| spawn.plugin_root.clone())
    }

    async fn guest_grant_revision(&self, plugin_instance_id: &str) -> Option<String> {
        self.spawns
            .lock()
            .expect("spawns")
            .iter()
            .rev()
            .find(|spawn| spawn.plugin_instance_id == plugin_instance_id)
            .map(|spawn| spawn.grant_revision.clone())
    }

    async fn retire_instance(&self, plugin_instance_id: &str) {
        self.retired
            .lock()
            .expect("retired")
            .push(plugin_instance_id.to_string());
    }

    async fn tracked_instance_ids(&self) -> Vec<String> {
        let retired = self.retired.lock().expect("retired").clone();
        let mut ids: Vec<String> = self
            .spawns
            .lock()
            .expect("spawns")
            .iter()
            .map(|spawn| spawn.plugin_instance_id.clone())
            .filter(|id| !retired.iter().any(|retired_id| retired_id == id))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }
}

struct World {
    files: PathBuf,
    store: LibraryStore,
    config: Config,
    node_id: String,
    key: String,
    archive: PathBuf,
    manifest: bookclerk_plugin_catalog::BookclerkPackageManifest,
    instance_id: bookclerk_control_plane::PluginInstanceId,
    deployment_id: String,
}

async fn file_store(path: &Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open(path)
        .await
        .expect("open sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    LibraryStore::from_connection(db)
}

fn mode_body(mode: &str) -> PluginInstanceConfigV1 {
    let mut settings = BTreeMap::new();
    settings.insert("mode".into(), SettingValue::String(mode.into()));
    PluginInstanceConfigV1 {
        settings,
        secret_refs: Vec::new(),
    }
}

/// `plugin.toml` for the fixture storefront: a `mode` enum setting and,
/// with `secrets`, a `token` secret setting behind the `[secrets]` binding.
fn fixture_manifest(id: &str, network_mode: &str, secrets: bool) -> String {
    let mut text = format!(
        "api_version = 3\nid = \"{id}\"\nversion = \"0.1.0\"\nruntime = \"native\"\ncommand = \"./echo\"\n\
         entrypoints = [\"storefront\"]\nmedia = {{ works = [\"book\"], lists = [\"audio\"], fetches = [\"audio\"] }}\n\n[capabilities.network]\nmode = \"{network_mode}\"\n\n\
         [vars]\n\n[[settings]]\nkey = \"mode\"\nlabel = \"Mode\"\ntype = \"enum\"\n\
         values = [{{ id = \"device\", label = \"Device\" }}, {{ id = \"zip\", label = \"ZIP\" }}, \
         {{ id = \"web\", label = \"Web\" }}]\ndefault = \"web\"\n"
    );
    if secrets {
        text.push_str(
            "\n[secrets]\n\n[[settings]]\nkey = \"token\"\nlabel = \"Token\"\ntype = \"secret\"\n",
        );
    }
    text
}

/// Settings schema of the fixture manifest with secrets declared (a superset
/// of the secret-less variant, so documents validate either way).
fn fixture_schema() -> bookclerk_plugin_abi::SettingsSchema {
    bookclerk_plugin_manifest::parse(&fixture_manifest("fxdep", "deny", true))
        .expect("fixture manifest")
        .settings_schema()
}

fn write_archive(dir: &Path, id: &str, secrets: bool) -> PathBuf {
    let staging = dir.join(format!("{id}-stage"));
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(
        staging.join("plugin.toml"),
        fixture_manifest(id, "outbound", secrets),
    )
    .unwrap();
    std::fs::write(staging.join("echo"), b"#!/bin/sh\necho ok\n").unwrap();
    pack_fixture(&staging, dir, id)
}

/// Packs `plugin.toml` and `echo` from `staging` into `dir/<stem>.<ext>`
/// in the format the installer reads for this host's own target.
fn pack_fixture(staging: &Path, dir: &Path, stem: &str) -> PathBuf {
    pack_fixture_for(staging, dir, stem, host_bookclerk_target())
}

/// Packs `plugin.toml` and `echo` from `staging` into `dir/<stem>.<ext>`
/// in the format the installer reads for `target`.
///
/// That is ZIP for `windows-*` targets and tar.gz everywhere else (see
/// `bookclerk_plugin_catalog::Installer`); the wrong one fails to extract
/// ("Could not find EOCD" or "invalid gzip header"). Both are written
/// in-process, so no system `tar` is needed.
fn pack_fixture_for(staging: &Path, dir: &Path, stem: &str, target: &str) -> PathBuf {
    use std::io::Write as _;
    let names = ["plugin.toml", "echo"];
    if target.starts_with("windows-") {
        let archive = dir.join(format!("{stem}.zip"));
        let file = std::fs::File::create(&archive).expect("create zip");
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for name in names {
            zip.start_file(name, options).expect("zip start_file");
            let bytes = std::fs::read(staging.join(name)).expect("read staged file");
            zip.write_all(&bytes).expect("zip write");
        }
        zip.finish().expect("finish zip");
        archive
    } else {
        let archive = dir.join(format!("{stem}.tar.gz"));
        let file = std::fs::File::create(&archive).expect("create tar.gz");
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        for name in names {
            tar.append_path_with_name(staging.join(name), name)
                .expect("tar append");
        }
        tar.into_inner()
            .expect("finish tar")
            .finish()
            .expect("finish gzip")
            .flush()
            .expect("flush tar.gz");
        archive
    }
}

fn package_manifest(id: &str) -> bookclerk_plugin_catalog::BookclerkPackageManifest {
    use bookclerk_plugin_catalog::{ArtifactTarget, BookclerkPackageManifest, PluginKind};
    BookclerkPackageManifest {
        schema_version: 1,
        protocol: None,
        api_version: 1,
        api_version_max: None,
        min_bookclerk: None,
        kind: PluginKind::Source,
        id: id.into(),
        display_name: Some("Fixture".into()),
        description: None,
        coordinate: None,
        artifacts: vec![ArtifactTarget {
            target: host_bookclerk_target().to_string(),
            url: "file://fixture.tar.gz".into(),
            archive_sha256: "ab".repeat(32),
            archive_root: ".".into(),
            executable: "echo".into(),
            executable_sha256: None,
        }],
        sandbox: Default::default(),
        links: Default::default(),
        yanked: false,
        released_at: None,
        publisher: None,
    }
}

fn save_grant(files: &Path, plugin_key: &str, secrets: bool) {
    let mut grant = PluginGrant::empty();
    grant.schema_version = crate::GRANT_SCHEMA_VERSION;
    grant.plugin_key = plugin_key.to_string();
    grant.plugin_id = "fxdep".into();
    grant.bindings.insert("config".into());
    if secrets {
        grant.bindings.insert("secrets".into());
    }
    grant.network_mode = "deny".into();
    grant.approved_at = "2026-01-01T00:00:00Z".into();
    let mut store = PluginGrantStore::default();
    store.upsert(grant);
    store.save(files).expect("save grant");
}

async fn open_world(secrets: bool) -> World {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().to_path_buf();
    let archive = write_archive(&files, "fxdep", secrets);
    let manifest = package_manifest("fxdep");
    let plugins = files.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let coordinate = Installer::local_archive_coordinate(&archive, &manifest);
    let plugin_key = Installer::plugin_key_for(&coordinate, "fxdep", &plugins).expect("plugin key");
    let key = plugin_key.canonical().to_string();
    std::fs::write(files.join("config.toml"), "").unwrap();
    let config =
        Config::load(Some(files.clone()), Some(files.join("config.toml"))).expect("config");
    let store = file_store(&files.join("library.db")).await;
    let scratch = files.join("cache");
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        &files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap");
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, &key, "")
        .await
        .expect("instance");
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &fixture_schema(),
        &mode_body("device"),
        "import-fxdep",
    )
    .await
    .expect("import");
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .expect("deployment");
    save_grant(&files, &key, secrets);
    let world = World {
        files,
        store,
        config,
        node_id: session.node.node_id,
        key,
        archive,
        manifest,
        instance_id: instance.id,
        deployment_id: deployment.deployment_id,
    };
    std::mem::forget(dir);
    world
}

fn packages(world: &World) -> AuthorizedLocalPackages {
    let mut packages = AuthorizedLocalPackages::default();
    packages.insert(
        world.key.clone(),
        LocalPackage {
            archive: world.archive.clone(),
            manifest: world.manifest.clone(),
        },
    );
    packages
}

fn config_mode(spawn: &DeploymentSpawn) -> String {
    spawn
        .config
        .json_value()
        .expect("config json")
        .get("mode")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string()
}

fn secret_value(spawn: &DeploymentSpawn) -> String {
    spawn
        .secrets
        .json_value()
        .expect("secrets json")
        .get("token")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string()
}

async fn observation(world: &World) -> bookclerk_control_plane::DeploymentObservation {
    load_observation(&world.store, &world.deployment_id, &world.node_id)
        .await
        .expect("observation read")
        .expect("observation row")
}

#[tokio::test]
async fn foreign_node_deployment_does_not_install_or_observe() {
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let foreign = "foreign-host-not-local";
    let foreign_row = ensure_plugin_deployment(
        &world.store,
        &ConfigActor::Bootstrap,
        &world.instance_id,
        foreign,
        DesiredState::Present,
    )
    .await
    .expect("foreign deployment");
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &AuthorizedLocalPackages::default(),
        &probe,
    )
    .await
    .expect("reconcile local");
    assert!(probe.spawns.lock().expect("spawns").is_empty());
    assert!(
        load_observation(&world.store, &foreign_row.deployment_id, foreign)
            .await
            .expect("read")
            .is_none(),
        "this process must not upsert the other host's observation"
    );
    assert!(
        load_observation(&world.store, &foreign_row.deployment_id, &world.node_id)
            .await
            .expect("read")
            .is_none()
    );
}

#[tokio::test]
async fn an_operator_package_becomes_the_active_version_and_reaches_healthy() {
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("reconcile");
    let release = load_active_version(&world.store, &world.key)
        .await
        .unwrap()
        .expect("the package was installed as the active version");
    assert_eq!(release.version, "0.1.0");
    assert!(
        release.grant_json.contains("fxdep"),
        "the approved grant rides on the installed version"
    );
    let artifact = crate::host_artifact(&release).unwrap();
    assert!(
        artifact.url.starts_with(ARTIFACT_BLOB_SCHEME),
        "a small archive is stored in the library: {}",
        artifact.url
    );
    let cache = crate::version_cache_path(&world.files, &artifact.payload_root_sha256).unwrap();
    assert!(
        cache.join("plugin.toml").is_file(),
        "materialized by digest"
    );
    let spawns = probe.spawns.lock().expect("spawns").clone();
    assert_eq!(spawns.len(), 1);
    assert_eq!(spawns[0].plugin_root.as_deref(), Some(cache.as_path()));
    assert_eq!(
        spawns[0].installed.as_ref().map(|r| r.version.as_str()),
        Some("0.1.0")
    );
    // A cached tree that was changed on disk is replaced before it runs.
    std::fs::write(cache.join("planted"), b"x").unwrap();
    let again = crate::materialize_version(&world.store, &world.files, &release)
        .await
        .expect("materialized again");
    assert_eq!(again, cache);
    assert!(!cache.join("planted").exists());
    assert!(cache.join("plugin.toml").is_file());
    // Nothing host-local was written: no ledger row, no receipt, no
    // `plugins/<fs-id>` tree.
    let key = PluginKey::parse(&world.key).unwrap();
    assert!(InstallLedger::load(&world.files)
        .unwrap()
        .get(&key)
        .is_none());
    assert!(!world.files.join("plugins").join(key.fs_id()).exists());
    let obs = observation(&world).await;
    assert_eq!(obs.status, DeploymentStatus::Healthy);
    assert!(obs.detail.is_empty());
    assert_eq!(obs.applied_config_revision, Some(1));

    // Health is an observation, not a gate: a failing guest leaves the
    // version active and the digest cached, and nothing is rolled back.
    let failed = open_world(false).await;
    let probe = Probe::new(failed.files.clone(), true);
    reconcile_local_deployments(
        &failed.store,
        &failed.config,
        &failed.node_id,
        &packages(&failed),
        &probe,
    )
    .await
    .expect("reconcile failure");
    let obs = observation(&failed).await;
    assert_eq!(obs.status, DeploymentStatus::Error);
    assert!(
        obs.detail.contains("forced health failure"),
        "{}",
        obs.detail
    );
    let release = load_active_version(&failed.store, &failed.key)
        .await
        .unwrap()
        .expect("still active");
    let artifact = crate::host_artifact(&release).unwrap();
    assert!(
        crate::version_cache_path(&failed.files, &artifact.payload_root_sha256)
            .unwrap()
            .is_dir()
    );
    assert_eq!(
        load_deployment(&failed.store, &failed.deployment_id)
            .await
            .unwrap()
            .unwrap()
            .desired,
        DesiredState::Present
    );
}

/// Installs `version` of the fixture plugin as a version of `world.key`.
async fn publish_version(world: &World, version: &str, activate: crate::Activate) {
    let grant = PluginGrantStore::load(&world.files)
        .unwrap()
        .get_by_plugin_key(&world.key)
        .cloned();
    publish_manifest(
        world,
        version,
        &fixture_manifest("fxdep", "outbound", false),
        grant,
        activate,
    )
    .await;
}

/// Installs `manifest` as `version` of `world.key` under `grant`.
async fn publish_manifest(
    world: &World,
    version: &str,
    manifest: &str,
    grant: Option<PluginGrant>,
    activate: crate::Activate,
) {
    let stage = world.files.join(format!("v{version}-stage"));
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(
        stage.join("plugin.toml"),
        manifest.replace("0.1.0", version),
    )
    .unwrap();
    std::fs::write(stage.join("echo"), format!("#!/bin/sh\necho {version}\n")).unwrap();
    let archive = pack_fixture(&stage, &world.files, &format!("fxdep-{version}"));
    crate::add_package_version(
        &world.store,
        &ConfigActor::Operator { id: "cli".into() },
        &world.files,
        &world.node_id,
        crate::VersionRequest {
            plugin_key: world.key.clone(),
            package: package_manifest("fxdep"),
            archive: Some(archive),
            target: None,
            coordinate: String::new(),
            offline: true,
            publisher_verified: false,
            grant,
            activate,
        },
    )
    .await
    .expect("publish");
}

#[tokio::test]
async fn moving_the_active_version_respawns_from_the_new_digest() {
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let probe = Probe::new(world.files.clone(), false);
    let pass = || async {
        reconcile_local_deployments(
            &world.store,
            &world.config,
            &world.node_id,
            &packages(&world),
            &probe,
        )
        .await
        .expect("reconcile");
    };
    pass().await;
    let first = probe.last_root();
    pass().await;
    assert_eq!(
        probe.spawns.lock().unwrap().len(),
        1,
        "an idle pass does not respawn"
    );

    publish_version(&world, "0.2.0", crate::Activate::Always).await;
    pass().await;
    let second = probe.last_root();
    assert_eq!(probe.spawns.lock().unwrap().len(), 2, "update respawns");
    assert_ne!(first, second, "a new version is a new digest");
    assert_eq!(
        probe
            .spawns
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .installed
            .as_ref()
            .unwrap()
            .version,
        "0.2.0"
    );

    // Rollback is a pointer move; the old digest is still cached.
    activate_version(
        &world.store,
        &ConfigActor::Operator { id: "cli".into() },
        &world.key,
        "0.1.0",
        &world.node_id,
    )
    .await
    .expect("rollback");
    pass().await;
    assert_eq!(probe.spawns.lock().unwrap().len(), 3);
    assert_eq!(probe.last_root(), first);
    assert_eq!(observation(&world).await.status, DeploymentStatus::Healthy);
}

#[tokio::test]
async fn a_version_installed_on_one_node_is_materialized_and_spawned_on_another() {
    let _guard = TEST_LOCK.lock().await;
    // Node A installs the operator package and runs it.
    let world = open_world(false).await;
    let probe_a = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe_a,
    )
    .await
    .expect("host a");
    let release = load_active_version(&world.store, &world.key)
        .await
        .unwrap()
        .expect("published");
    let digest = crate::host_artifact(&release)
        .unwrap()
        .payload_root_sha256
        .clone();

    // Host B: its own files dir, its own connection to the same library,
    // no package and no grant file of its own.
    let files_b = tempfile::tempdir().unwrap();
    let files_b = files_b.keep();
    std::fs::copy(
        bookclerk_library::master_key_path(&world.files),
        bookclerk_library::master_key_path(&files_b),
    )
    .unwrap();
    std::fs::write(files_b.join("config.toml"), "").unwrap();
    let config_b =
        Config::load(Some(files_b.clone()), Some(files_b.join("config.toml"))).expect("config b");
    let store_b = file_store(&world.files.join("library.db")).await;
    let session_b = bookclerk_control_plane::bootstrap_control_plane(
        &store_b,
        &files_b,
        &files_b.join("cache"),
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap b");
    assert_ne!(session_b.node.node_id, world.node_id);
    let deployment_b = ensure_plugin_deployment(
        &store_b,
        &ConfigActor::Operator { id: "cli".into() },
        &world.instance_id,
        &session_b.node.node_id,
        DesiredState::Present,
    )
    .await
    .expect("deployment on b");
    let probe_b = Probe::new(files_b.clone(), false);
    reconcile_local_deployments(
        &store_b,
        &config_b,
        &session_b.node.node_id,
        &AuthorizedLocalPackages::default(),
        &probe_b,
    )
    .await
    .expect("host b");
    let cache_b = crate::version_cache_path(&files_b, &digest).unwrap();
    assert!(
        cache_b.join("plugin.toml").is_file(),
        "host b materialized the digest"
    );
    assert_eq!(probe_b.last_root(), cache_b);
    let spawned = probe_b.spawns.lock().unwrap().last().cloned().unwrap();
    assert_eq!(spawned.plugin_key, world.key);
    assert_eq!(
        config_mode(&spawned),
        "device",
        "host b reads the instance document"
    );
    let obs = load_observation(
        &store_b,
        &deployment_b.deployment_id,
        &session_b.node.node_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    assert!(
        !files_b.join("plugin-grants.json").exists(),
        "node b trusts the version grant, not a host file"
    );
}

#[tokio::test]
async fn absent_retires_running_guest_and_present_brings_it_back() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("present reconcile");
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 1);
    assert!(probe.retired.lock().expect("retired").is_empty());

    let operator = ConfigActor::Operator {
        id: "operator".into(),
    };
    let current = load_deployment(&world.store, &world.deployment_id)
        .await
        .unwrap()
        .unwrap();
    let replaced = replace_plugin_deployment(
        &world.store,
        &operator,
        &world.deployment_id,
        current.revision,
        DesiredState::Absent,
        "disable-fxdep",
    )
    .await
    .expect("set absent");
    let DeploymentReplace::Applied(_) = replaced else {
        panic!("expected apply, got {replaced:?}");
    };
    let (absent, discover_calls) = with_discover_count(reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &AuthorizedLocalPackages::default(),
        &probe,
    ))
    .await;
    absent.expect("absent reconcile");
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 1);
    assert_eq!(
        probe.retired.lock().expect("retired").as_slice(),
        &[world.instance_id.as_str().to_string()]
    );
    assert_eq!(
        discover_calls, 0,
        "an absent row never discovers or installs"
    );
    let obs = observation(&world).await;
    assert_eq!(obs.status, DeploymentStatus::Retired, "{}", obs.detail);

    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &AuthorizedLocalPackages::default(),
        &probe,
    )
    .await
    .expect("idle absent reconcile");
    assert_eq!(
        probe.retired.lock().expect("retired").len(),
        1,
        "a retired guest is not retired again"
    );

    let current = load_deployment(&world.store, &world.deployment_id)
        .await
        .unwrap()
        .unwrap();
    replace_plugin_deployment(
        &world.store,
        &operator,
        &world.deployment_id,
        current.revision,
        DesiredState::Present,
        "enable-fxdep",
    )
    .await
    .expect("set present");
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("present again");
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 2);
    assert_eq!(observation(&world).await.status, DeploymentStatus::Healthy);
}

#[tokio::test]
async fn deleted_deployment_prunes_the_tracked_guest() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("install");
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 1);

    use sea_orm::ConnectionTrait;
    let db = world.store.db();
    db.execute_unprepared(&format!(
        "DELETE FROM plugin_deployment_observations WHERE deployment_id = '{}'",
        world.deployment_id
    ))
    .await
    .expect("delete observations");
    db.execute_unprepared(&format!(
        "DELETE FROM plugin_deployments WHERE deployment_id = '{}'",
        world.deployment_id
    ))
    .await
    .expect("delete deployment");
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &AuthorizedLocalPackages::default(),
        &probe,
    )
    .await
    .expect("prune");
    assert_eq!(
        probe.retired.lock().expect("retired").as_slice(),
        &[world.instance_id.as_str().to_string()]
    );
}

#[tokio::test]
async fn idle_healthy_tick_does_not_hash_and_two_installs_share_discovery() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("first reconcile");
    let (idle, discover_calls) = with_discover_count(reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    ))
    .await;
    idle.expect("idle reconcile");
    assert_eq!(discover_calls, 0);
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 1);

    let mut grants = PluginGrantStore::load(&world.files).expect("grants");
    let mut both = packages(&world);
    for (alias, operation) in [("fxleft", "import-left"), ("fxright", "import-right")] {
        let archive = write_archive(&world.files, alias, false);
        let manifest = package_manifest(alias);
        let plugins = world.files.join("plugins");
        let coordinate = Installer::local_archive_coordinate(&archive, &manifest);
        let key = Installer::plugin_key_for(&coordinate, alias, &plugins)
            .expect("plugin key")
            .canonical()
            .to_string();
        let actor = ConfigActor::Bootstrap;
        let instance = create_plugin_instance(&world.store, &actor, &key, "")
            .await
            .expect("instance");
        import_instance_config_if_absent(
            &world.store,
            &actor,
            &instance.id,
            &fixture_schema(),
            &mode_body("device"),
            operation,
        )
        .await
        .expect("import");
        ensure_plugin_deployment(
            &world.store,
            &actor,
            &instance.id,
            &world.node_id,
            DesiredState::Present,
        )
        .await
        .expect("deployment");
        let mut grant = PluginGrant::empty();
        grant.schema_version = crate::GRANT_SCHEMA_VERSION;
        grant.plugin_key = key.clone();
        grant.plugin_id = alias.into();
        grant.bindings.insert("config".into());
        grant.network_mode = "deny".into();
        grant.approved_at = "2026-01-01T00:00:00Z".into();
        grants.upsert(grant);
        both.insert(key, LocalPackage { archive, manifest });
    }
    grants.save(&world.files).expect("save grants");
    let fresh = Probe::new(world.files.clone(), false);
    let (two, discover_calls) = with_discover_count(reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &both,
        &fresh,
    ))
    .await;
    two.expect("two deployments");
    assert_eq!(fresh.spawns.lock().expect("spawns").len(), 2);
    assert_eq!(discover_calls, 1);
}

#[tokio::test]
async fn ledger_hit_skips_install_and_still_reaches_healthy() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let plugins = world.files.join("plugins");
    let opts = InstallOptions {
        plugins_root: plugins,
        offline: true,
        trust: TrustPolicy::allow_unverified_publisher(),
        skip_health: true,
        ..InstallOptions::default()
    };
    let outcome = Installer::install_local_archive(&world.archive, &world.manifest, &opts)
        .expect("preinstall");
    Installer::commit(&outcome).expect("commit");
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("reconcile");
    assert!(
        load_active_version(&world.store, &world.key)
            .await
            .unwrap()
            .is_none(),
        "a host-local ledger hit publishes nothing"
    );
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 1);
    assert_eq!(observation(&world).await.status, DeploymentStatus::Healthy);
}

/// A failure holds the next spawn back only in the process that saw it: a
/// restarted daemon tries again at once.
#[tokio::test]
async fn an_error_from_an_earlier_process_does_not_delay_the_next_start() {
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let packages = packages(&world);
    let pass = |probe: Arc<Probe>| {
        let (world, packages) = (&world, &packages);
        async move {
            reconcile_local_deployments(
                &world.store,
                &world.config,
                &world.node_id,
                packages,
                &*probe,
            )
            .await
            .expect("reconcile");
        }
    };
    let failing = Arc::new(Probe::new(world.files.clone(), true));
    pass(Arc::clone(&failing)).await;
    let mut failed = observation(&world).await;
    assert_eq!(failed.status, DeploymentStatus::Error);

    let probe = Arc::new(Probe::new(world.files.clone(), false));
    pass(Arc::clone(&probe)).await;
    assert!(
        probe.spawns.lock().expect("spawns").is_empty(),
        "this process waits out its own failure"
    );

    failed.incarnation = "an-earlier-process".into();
    bookclerk_control_plane::upsert_observation(&world.store, &failed)
        .await
        .unwrap();
    pass(Arc::clone(&probe)).await;
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 1);
    assert_eq!(observation(&world).await.status, DeploymentStatus::Healthy);
}

#[tokio::test]
async fn newer_config_revision_respawns_with_the_new_value() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let probe = Probe::new(world.files.clone(), false);
    let packages = packages(&world);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages,
        &probe,
    )
    .await
    .unwrap();
    assert_eq!(config_mode(&probe.spawns.lock().unwrap()[0]), "device");
    let current = load_instance_config(&world.store, &world.instance_id)
        .await
        .unwrap();
    let applied = replace_instance_config(
        &world.store,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        &world.instance_id,
        &fixture_schema(),
        current.revision,
        &mode_body("zip"),
        "bump-mode",
    )
    .await
    .unwrap();
    let InstanceConfigReplace::Applied(_) = applied else {
        panic!("expected apply, got {applied:?}");
    };
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages,
        &probe,
    )
    .await
    .unwrap();
    {
        let spawns = probe.spawns.lock().unwrap();
        assert_eq!(spawns.len(), 2);
        assert_eq!(config_mode(&spawns[1]), "zip");
    }
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages,
        &probe,
    )
    .await
    .unwrap();
    assert_eq!(
        probe.spawns.lock().unwrap().len(),
        2,
        "a healthy tick does not reapply the previous body"
    );
    assert_eq!(
        observation(&world).await.applied_config_revision,
        Some(current.revision + 1)
    );
}

#[tokio::test]
async fn sealed_secret_reaches_spawn_and_a_dangling_ref_does_not() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let world = open_world(true).await;
    let secret = "sealed-token-value";
    seal_instance_secret(
        &world.store,
        &world.instance_id,
        &world.key,
        "device_token",
        secret,
    )
    .await
    .unwrap();
    let mut body = mode_body("device");
    body.secret_refs.push(InstanceSecretRefV1 {
        key: "token".into(),
        name: "device_token".into(),
    });
    let current = load_instance_config(&world.store, &world.instance_id)
        .await
        .unwrap();
    replace_instance_config(
        &world.store,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        &world.instance_id,
        &fixture_schema(),
        current.revision,
        &body,
        "add-secret-ref",
    )
    .await
    .unwrap();
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .unwrap();
    let spawned = probe.spawns.lock().unwrap().len();
    if spawned != 1 {
        let obs = observation(&world).await;
        panic!("expected one spawn, got {spawned}: {obs:?}");
    }
    assert_eq!(secret_value(&probe.spawns.lock().unwrap()[0]), secret);

    // A replaced secret goes in with the revision that restarts the plugin,
    // so a pass that runs right after the write starts it on the new value.
    let replaced = "replaced-token-value";
    let current = load_instance_config(&world.store, &world.instance_id)
        .await
        .unwrap();
    bookclerk_control_plane::replace_instance_config_and_secrets(
        &world.store,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        &world.key,
        bookclerk_control_plane::InstanceConfigWrite {
            instance_id: &world.instance_id,
            schema: &fixture_schema(),
            expected_revision: current.revision,
            body: &body,
            operation_id: "replace-secret",
        },
        &[bookclerk_control_plane::InstanceSecretValue {
            name: "device_token",
            plaintext: replaced,
        }],
    )
    .await
    .unwrap();
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .unwrap();
    {
        let spawns = probe.spawns.lock().unwrap();
        assert_eq!(spawns.len(), 2, "a replaced secret restarts the plugin");
        assert_eq!(secret_value(&spawns[1]), replaced);
    }

    let dangling = open_world(true).await;
    let mut body = mode_body("device");
    body.secret_refs.push(InstanceSecretRefV1 {
        key: "token".into(),
        name: "missing_secret".into(),
    });
    let current = load_instance_config(&dangling.store, &dangling.instance_id)
        .await
        .unwrap();
    replace_instance_config(
        &dangling.store,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        &dangling.instance_id,
        &fixture_schema(),
        current.revision,
        &body,
        "dangling-ref",
    )
    .await
    .unwrap();
    let probe = Probe::new(dangling.files.clone(), false);
    reconcile_local_deployments(
        &dangling.store,
        &dangling.config,
        &dangling.node_id,
        &packages(&dangling),
        &probe,
    )
    .await
    .unwrap();
    assert!(
        probe.spawns.lock().unwrap().is_empty(),
        "dangling ref must not spawn"
    );
    let obs = observation(&dangling).await;
    assert_eq!(obs.status, DeploymentStatus::Error);
    // Observation detail is redacted; secret names may become `[REDACTED]`.
    assert!(
        obs.detail.contains("missing_secret")
            || obs.detail.contains("secret")
            || obs.detail.contains("REDACTED")
            || obs.detail.contains("redact"),
        "unexpected observation detail: {:?}",
        obs.detail
    );
    assert_eq!(
        load_deployment(&dangling.store, &dangling.deployment_id)
            .await
            .unwrap()
            .unwrap()
            .desired,
        DesiredState::Present
    );
}

#[tokio::test]
async fn prepare_open_for_instance_resolves_each_document() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    let store = file_store(&files.join("library.db")).await;
    let scratch = files.join("cache");
    bookclerk_control_plane::bootstrap_control_plane(
        &store,
        files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .unwrap();
    let manifest =
        bookclerk_plugin_manifest::parse(&fixture_manifest("fixture", "deny", true)).unwrap();
    let root = files.join("plugin-src");
    std::fs::create_dir_all(&root).unwrap();
    let plugin = DiscoveredPlugin::for_test(manifest, root.clone(), root.join("echo"));
    let mut grants = PluginGrantStore::default();
    grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    grants.save(files).unwrap();
    let actor = ConfigActor::Bootstrap;
    let schema = plugin.manifest.settings_schema();
    let key = plugin.plugin_key().canonical();

    let first = create_plugin_instance(&store, &actor, key, "")
        .await
        .unwrap();
    import_instance_config_if_absent(
        &store,
        &actor,
        &first.id,
        &schema,
        &mode_body("device"),
        "import-first",
    )
    .await
    .unwrap();
    let prepared = prepare_open_for_instance(&store, files, &plugin, &first.id)
        .await
        .unwrap();
    assert_eq!(prepared.granted_config["mode"], "device");
    assert_eq!(
        prepared.bindings.config.json_value().unwrap()["mode"],
        "device"
    );
    assert_eq!(prepared.config_revision, 1);

    let second = create_plugin_instance(&store, &actor, key, "second")
        .await
        .unwrap();
    import_instance_config_if_absent(
        &store,
        &actor,
        &second.id,
        &schema,
        &PluginInstanceConfigV1::empty(),
        "import-second",
    )
    .await
    .unwrap();
    let prepared = prepare_open_for_instance(&store, files, &plugin, &second.id)
        .await
        .unwrap();
    assert_eq!(
        prepared.granted_config["mode"], "web",
        "an empty document resolves to the schema default"
    );

    let other_manifest =
        bookclerk_plugin_manifest::parse(&fixture_manifest("other", "deny", true)).unwrap();
    let other_root = files.join("other-src");
    std::fs::create_dir_all(&other_root).unwrap();
    let other =
        DiscoveredPlugin::for_test(other_manifest, other_root.clone(), other_root.join("echo"));
    let err = prepare_open_for_instance(&store, files, &other, &first.id)
        .await
        .expect_err("an instance of another plugin must not open");
    assert!(err.to_string().contains("belongs to"), "{err}");
}

#[test]
fn resolver_source_does_not_consult_family_settings() {
    let source = include_str!("instance_bindings.rs");
    let resolve = source
        .split("pub async fn prepare_open_for_instance")
        .nth(1)
        .unwrap();
    assert!(!resolve.contains("settings_table_for"));
    assert!(!resolve.contains("primary_family"));
}

fn audible_binary() -> PathBuf {
    workspace_binary("bookclerk-plugin-source-audible")
}

/// A workspace binary from the current profile's target directory.
fn workspace_binary(name: &str) -> PathBuf {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("target"));
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let candidate = target
        .join(profile)
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        candidate.is_file(),
        "{name} is missing at {}",
        candidate.display()
    );
    candidate
}

fn place_guest_binary(binary: &Path, dest: &Path) {
    let _ = std::fs::remove_file(dest);
    if std::fs::hard_link(binary, dest).is_err() {
        std::fs::copy(binary, dest).expect("copy guest binary");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(dest).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(dest, perms).unwrap();
    }
}

fn stage_audible_tree(files: &Path) -> PathBuf {
    let install = files.join("plugins").join("audible");
    std::fs::create_dir_all(&install).unwrap();
    let toml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/bookclerk-plugins/optional/source-audible/plugin.toml");
    std::fs::copy(toml, install.join("plugin.toml")).unwrap();
    let binary_name = format!(
        "bookclerk-plugin-source-audible{}",
        std::env::consts::EXE_SUFFIX
    );
    if !std::env::consts::EXE_SUFFIX.is_empty() {
        let text = std::fs::read_to_string(install.join("plugin.toml")).unwrap();
        std::fs::write(
            install.join("plugin.toml"),
            text.replace(
                "./bookclerk-plugin-source-audible",
                &format!("./{binary_name}"),
            ),
        )
        .unwrap();
    }
    place_guest_binary(&audible_binary(), &install.join(binary_name));
    install
}

fn live_runtime(store: &LibraryStore, config: &Config) -> LiveDeploymentRuntime {
    LiveDeploymentRuntime::new(
        Arc::new(tokio::sync::RwLock::new(config.clone())),
        Arc::new(tokio::sync::RwLock::new(store.clone())),
        Arc::new(tokio::sync::RwLock::new(
            bookclerk_source::SourceRegistry::new(),
        )),
        Arc::new(tokio::sync::RwLock::new(
            bookclerk_integrations::IntegrationRegistry::new(),
        )),
        Arc::new(tokio::sync::RwLock::new(
            crate::DestinationRegistry::default(),
        )),
    )
}

/// An Audible settings document that sets `bitrate`, or nothing at all.
fn audible_settings(bitrate: Option<&str>) -> PluginInstanceConfigV1 {
    let mut settings = BTreeMap::new();
    if let Some(bitrate) = bitrate {
        settings.insert("bitrate".into(), SettingValue::String(bitrate.into()));
    }
    PluginInstanceConfigV1 {
        settings,
        secret_refs: Vec::new(),
    }
}

async fn save_manifest_grant(files: &Path, plugin: &DiscoveredPlugin) {
    let mut grants = PluginGrantStore::default();
    grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    grants.save(files).unwrap();
}

#[tokio::test]
async fn live_two_instances_same_key_route_to_the_default() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    stage_audible_tree(files);
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let store = file_store(&files.join("library.db")).await;
    let scratch = files.join("cache");
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .unwrap();
    let plugin = discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "audible")
        .expect("staged audible");
    save_manifest_grant(files, &plugin).await;
    let actor = ConfigActor::Bootstrap;
    let key = plugin.plugin_key().canonical();
    let first = create_plugin_instance(&store, &actor, key, "")
        .await
        .unwrap();
    let second = create_plugin_instance(&store, &actor, key, "")
        .await
        .unwrap();
    assert_ne!(first.id, second.id);
    import_instance_config_if_absent(
        &store,
        &actor,
        &first.id,
        &plugin.manifest.settings_schema(),
        &audible_settings(Some("normal")),
        "import-alpha",
    )
    .await
    .unwrap();
    import_instance_config_if_absent(
        &store,
        &actor,
        &second.id,
        &plugin.manifest.settings_schema(),
        &audible_settings(None),
        "import-beta",
    )
    .await
    .unwrap();
    let deploy_a = ensure_plugin_deployment(
        &store,
        &actor,
        &first.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let deploy_b = ensure_plugin_deployment(
        &store,
        &actor,
        &second.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let runtime = live_runtime(&store, &config);
    reconcile_local_deployments(
        &store,
        &config,
        &session.node.node_id,
        &AuthorizedLocalPackages::default(),
        &runtime,
    )
    .await
    .unwrap();
    for deployment in [&deploy_a, &deploy_b] {
        let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    }
    let config_a = runtime
        .opened_config_json(first.id.as_str())
        .expect("first open");
    let config_b = runtime
        .opened_config_json(second.id.as_str())
        .expect("second open");
    assert_eq!(config_a["bitrate"], "normal");
    assert_eq!(
        config_b["bitrate"], "high",
        "schema defaults reach CONFIG when the document sets nothing"
    );
    let sources = runtime.sources.read().await;
    let registered_a = sources
        .get(first.id.as_str())
        .expect("registry reaches the first instance");
    let registered_b = sources
        .get(second.id.as_str())
        .expect("registry reaches the second instance");
    assert_eq!(registered_a.plugin_instance_id(), Some(first.id.as_str()));
    assert_eq!(registered_b.plugin_instance_id(), Some(second.id.as_str()));
    assert_eq!(
        registered_a.guest_pid(),
        runtime.tracked_guest_pid(first.id.as_str())
    );
    assert_eq!(
        registered_b.guest_pid(),
        runtime.tracked_guest_pid(second.id.as_str())
    );
    let routed = sources
        .get(key)
        .expect("a bare plugin key routes to the default instance");
    assert_eq!(
        routed.plugin_instance_id(),
        Some(first.id.as_str()),
        "the oldest instance is the default until one is enrolled"
    );
    assert_eq!(
        sources
            .get("audible")
            .expect("alias routes")
            .plugin_instance_id(),
        Some(first.id.as_str())
    );
    let pinned = sources
        .route(key, Some(second.id.as_str()))
        .expect("a job pin selects the other instance");
    assert_eq!(pinned.plugin_instance_id(), Some(second.id.as_str()));
    assert!(
        sources.route(key, Some("not-an-instance")).is_none(),
        "an unknown pin does not fall back silently"
    );
}

#[tokio::test]
async fn a_killed_storefront_guest_is_replaced_on_its_next_call() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    stage_audible_tree(files);
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let store = file_store(&files.join("library.db")).await;
    let scratch = files.join("cache");
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .unwrap();
    let plugin = discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "audible")
        .expect("staged audible");
    save_manifest_grant(files, &plugin).await;
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, plugin.plugin_key().canonical(), "")
        .await
        .unwrap();
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &plugin.manifest.settings_schema(),
        &audible_settings(Some("normal")),
        "import-live",
    )
    .await
    .unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let runtime = live_runtime(&store, &config);
    reconcile_local_deployments(
        &store,
        &config,
        &session.node.node_id,
        &AuthorizedLocalPackages::default(),
        &runtime,
    )
    .await
    .unwrap();
    let first_pid = runtime
        .tracked_guest_pid(instance.id.as_str())
        .expect("guest pid");
    kill_pid(first_pid);
    // A storefront runs on demand: the deployment stays deployed while its
    // guest is gone, and the next call starts a replacement.
    let proxy = runtime
        .on_demand(instance.id.as_str())
        .expect("storefront runs on demand");
    let mut dead = false;
    for _ in 0..50 {
        if !proxy.is_awake() {
            dead = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(dead, "killed guest still looks alive");
    assert!(DeploymentRuntime::guest_still_running(&runtime, instance.id.as_str()).await);
    reconcile_local_deployments(
        &store,
        &config,
        &session.node.node_id,
        &AuthorizedLocalPackages::default(),
        &runtime,
    )
    .await
    .unwrap();
    assert_eq!(
        proxy.wakes(),
        0,
        "reconcile does not start a sleeping guest"
    );
    let source = runtime
        .sources
        .read()
        .await
        .get(instance.id.as_str())
        .expect("registered while its guest is gone");
    let scope = store.scope(source.plugin_key(), source.id());
    // No account exists, so the call fails after the wake.
    let _ = source.revoke_credentials(&scope, "no-such-account").await;
    assert_eq!(proxy.wakes(), 1);
    let second_pid = runtime
        .tracked_guest_pid(instance.id.as_str())
        .expect("replacement pid");
    assert_ne!(first_pid, second_pid);
    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    a_relaunched_host_leaves_the_storefront_asleep(
        (&store, &config, &session.node.node_id),
        instance.id.as_str(),
        source.as_ref(),
    )
    .await;
    // Removing the deployment retires the proxy, so a job still holding it
    // in a registry snapshot cannot start the removed guest again.
    runtime.retire_plugin_instance(instance.id.as_str()).await;
    assert!(proxy.is_retired());
    assert!(!proxy.is_awake());
    let err = source
        .list_deals(1)
        .await
        .expect_err("a retired storefront refuses calls");
    assert!(err.to_string().contains("stopped"), "{err}");
    // Revoking still deletes the stored credentials without a guest.
    scope
        .save_credentials_json("held-account", &serde_json::json!({ "token": "t" }))
        .await
        .expect("seal credentials");
    source
        .revoke_credentials(&scope, "held-account")
        .await
        .expect("revoke without a guest");
    assert_eq!(
        scope
            .load_credentials_json("held-account")
            .await
            .expect("load credentials"),
        None
    );
    assert_eq!(proxy.wakes(), 1);
}

/// Launches the host again twice over the same library: once with nothing
/// changed, where the storefront registers asleep with the answers `running`
/// gave, and once with a changed install, where it is started and checked.
async fn a_relaunched_host_leaves_the_storefront_asleep(
    (store, config, node_id): (&LibraryStore, &Config, &str),
    instance_id: &str,
    running: &dyn bookclerk_source::ContentSource,
) {
    let relaunched = live_runtime(store, config);
    reconcile_live(store, config, node_id, &relaunched).await;
    let proxy = relaunched.on_demand(instance_id).expect("registered");
    assert!(!proxy.is_awake(), "the launch started no guest");
    assert_eq!(relaunched.tracked_guest_pid(instance_id), None);
    let asleep = relaunched
        .sources
        .read()
        .await
        .get(instance_id)
        .expect("registered asleep");
    assert_eq!(asleep.id(), running.id());
    assert_eq!(asleep.plugin_key(), running.plugin_key());
    assert_eq!(asleep.display_name(), running.display_name());
    assert_eq!(asleep.aliases(), running.aliases());
    assert_eq!(asleep.sort_key(), running.sort_key());
    assert_eq!(asleep.portal_auth_mode(), running.portal_auth_mode());
    assert_eq!(asleep.portal_brand().bg, running.portal_brand().bg);
    assert_eq!(asleep.answers_feeds(), running.answers_feeds());
    assert_eq!(
        asleep.answers_related_listing(),
        running.answers_related_listing()
    );
    assert!(running.answers_store_records());
    assert!(asleep.answers_store_records());
    assert_eq!(
        asleep.answers_price_by_asin(),
        running.answers_price_by_asin()
    );
    assert_eq!(
        format!("{:?}", asleep.personal_state_support()),
        format!("{:?}", running.personal_state_support())
    );
    let scope = store.scope(asleep.plugin_key(), asleep.id());
    let _ = asleep.revoke_credentials(&scope, "no-such-account").await;
    assert_eq!(proxy.wakes(), 1, "the first call starts the guest");
    assert!(proxy.is_awake());
    relaunched.retire_plugin_instance(instance_id).await;

    let manifest = config.paths().files_dir.join("plugins/audible/plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, format!("{text}\n# rebuilt\n")).unwrap();
    let upgraded = live_runtime(store, config);
    reconcile_live(store, config, node_id, &upgraded).await;
    let proxy = upgraded.on_demand(instance_id).expect("registered");
    assert!(proxy.is_awake(), "a changed install is started and checked");
    assert_eq!(proxy.wakes(), 0);
    upgraded.retire_plugin_instance(instance_id).await;
}

#[tokio::test]
async fn broken_guest_health_is_an_error_observation_and_keeps_the_version() {
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let mut config = world.config.clone();
    config.plugins.isolation = Isolation::Off;
    let runtime = live_runtime(&world.store, &config);
    reconcile_local_deployments(
        &world.store,
        &config,
        &world.node_id,
        &packages(&world),
        &runtime,
    )
    .await
    .unwrap();
    let obs = observation(&world).await;
    assert_eq!(obs.status, DeploymentStatus::Error, "{}", obs.detail);
    assert!(
        load_active_version(&world.store, &world.key)
            .await
            .unwrap()
            .is_some(),
        "health never rolls a version back"
    );
    assert_eq!(
        load_deployment(&world.store, &world.deployment_id)
            .await
            .unwrap()
            .unwrap()
            .desired,
        DesiredState::Present
    );
}

#[test]
fn authorized_package_loader_skips_a_remote_artifact_url() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    let package = files.join(AUTHORIZED_PACKAGE_DIR).join("remote");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("archive.tar.gz"), b"not-a-tar").unwrap();
    let archive = package.join("archive.tar.gz").canonicalize().unwrap();
    let manifest = serde_json::json!({
        "schema_version": 1,
        "api_version": 1,
        "kind": "source",
        "id": "fxdep",
        "artifacts": [{
            "target": host_bookclerk_target(),
            "url": "https://example.invalid/fxdep.tar.gz",
            "archive_sha256": "ab".repeat(32),
            "executable": "echo"
        }]
    });
    let _ = archive;
    std::fs::write(
        package.join("package.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let loaded = load_authorized_local_packages(files).expect("bad package is skipped");
    assert!(
        loaded.is_empty(),
        "a remote artifact must not enter the package map"
    );
}

#[test]
fn duplicate_authorized_packages_reject_both() {
    let mut loaded = AuthorizedLocalPackages::default();
    let package = LocalPackage {
        archive: PathBuf::from("archive.tar.gz"),
        manifest: package_manifest("fxdep"),
    };
    crate::deployment::insert_authorized_package(&mut loaded, "path:same", package.clone())
        .expect("first package");
    let err = crate::deployment::insert_authorized_package(&mut loaded, "path:same", package)
        .expect_err("duplicate key");
    assert!(
        err.to_string()
            .contains("two authorized packages resolve to `path:same`"),
        "{err}"
    );
    assert!(loaded.get("path:same").is_none());
    assert!(loaded.is_conflicted("path:same"));
    assert!(loaded.keys().next().is_none());
}

#[tokio::test]
async fn a_host_local_tree_older_than_the_pinned_schema_is_retired_and_not_spawned() {
    use bookclerk_control_plane::{pin_plugin_schema, SchemaPin, SchemaPinChange};
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let world = open_world(false).await;
    preinstall_host_local(&world);
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("first reconcile");
    assert_eq!(probe.spawns.lock().expect("spawns").len(), 1);
    assert_eq!(observation(&world).await.status, DeploymentStatus::Healthy);

    // Another host upgraded the plugin and re-pinned its schema at 0.9.0.
    let pinned = pin_plugin_schema(
        &world.store,
        &SchemaPin {
            plugin_key: &world.key,
            manifest_id: "fxdep",
            package_version: "0.9.0",
            schema: &fixture_schema(),
            families: &[],
            node_id: "host-b",
        },
    )
    .await
    .expect("pin 0.9.0");
    assert!(matches!(
        pinned.change,
        SchemaPinChange::Pinned | SchemaPinChange::Upgraded { .. }
    ));

    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("second reconcile");
    assert_eq!(
        probe.spawns.lock().expect("spawns").len(),
        1,
        "the stale package is not respawned"
    );
    assert_eq!(
        probe.retired.lock().expect("retired").as_slice(),
        [world.instance_id.as_str().to_string()],
        "the running guest is retired"
    );
    let observed = observation(&world).await;
    assert_eq!(observed.status, DeploymentStatus::Error);
    assert!(
        observed
            .detail
            .contains("is older than 0.9.0 pinned by node host-b; not spawned"),
        "{}",
        observed.detail
    );
}

/// Installs the fixture as a host-local tree (ledger + receipt), the path
/// platform guests and development trees still take.
fn preinstall_host_local(world: &World) {
    let opts = InstallOptions {
        plugins_root: world.files.join("plugins"),
        offline: true,
        trust: TrustPolicy::allow_unverified_publisher(),
        skip_health: true,
        ..InstallOptions::default()
    };
    let outcome = Installer::install_local_archive(&world.archive, &world.manifest, &opts)
        .expect("preinstall");
    Installer::commit(&outcome).expect("commit");
}

#[tokio::test]
async fn an_operator_package_older_than_the_pin_is_not_activated() {
    use bookclerk_control_plane::{pin_plugin_schema, SchemaPin};
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    pin_plugin_schema(
        &world.store,
        &SchemaPin {
            plugin_key: &world.key,
            manifest_id: "fxdep",
            package_version: "0.9.0",
            schema: &fixture_schema(),
            families: &[],
            node_id: "host-b",
        },
    )
    .await
    .expect("pin 0.9.0");
    let probe = Probe::new(world.files.clone(), false);
    reconcile_local_deployments(
        &world.store,
        &world.config,
        &world.node_id,
        &packages(&world),
        &probe,
    )
    .await
    .expect("reconcile");
    assert!(probe.spawns.lock().unwrap().is_empty());
    assert!(load_active_version(&world.store, &world.key)
        .await
        .unwrap()
        .is_none());
    let obs = observation(&world).await;
    assert_eq!(obs.status, DeploymentStatus::Error);
    assert!(
        obs.detail
            .contains("0.1.0 is older than 0.9.0 pinned by node host-b; not activated"),
        "{}",
        obs.detail
    );
}

#[tokio::test]
async fn a_verified_platform_guest_without_a_grant_file_persists_its_grant_and_spawns() {
    let _guard = TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().to_path_buf();
    std::fs::write(files.join("config.toml"), "").unwrap();
    let config =
        Config::load(Some(files.clone()), Some(files.join("config.toml"))).expect("config");
    let store = file_store(&files.join("library.db")).await;
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        &files,
        &files.join("cache"),
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap");

    // A host-stamped `local` platform tree inside the installer envelope.
    let key = PluginKey::platform("bookclerk-plugin-destination-local", "local").unwrap();
    let root = files.join("plugins").join(key.fs_id());
    std::fs::create_dir_all(&root).unwrap();
    let text = "api_version = 3\nid = \"local\"\nversion = \"0.1.0\"\nruntime = \"native\"\n\
                command = \"./guest\"\nentrypoints = [\"storage\"]\n\n\
                [capabilities.network]\nmode = \"deny\"\n\n[vars]\n\n[work_fs]\n";
    std::fs::write(root.join("plugin.toml"), text).unwrap();
    std::fs::write(root.join("guest"), b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join("guest"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    let manifest = bookclerk_plugin_manifest::parse(text).unwrap();
    bookclerk_plugin_catalog::stamp_platform_receipt(
        &root,
        &files,
        "bookclerk-plugin-destination-local",
        &manifest,
        "0.1.0",
    )
    .expect("stamp");

    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, key.canonical(), "")
        .await
        .expect("instance");
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &manifest.settings_schema(),
        &PluginInstanceConfigV1::empty(),
        "import-platform-local",
    )
    .await
    .expect("document");
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .expect("deployment");
    assert!(
        PluginGrantStore::load(&files)
            .unwrap()
            .get_by_plugin_key(key.canonical())
            .is_none(),
        "no grant file entry yet"
    );

    let probe = Probe::new(files.clone(), false);
    reconcile_local_deployments(
        &store,
        &config,
        &session.node.node_id,
        &AuthorizedLocalPackages::default(),
        &probe,
    )
    .await
    .expect("reconcile");
    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .expect("observation");
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    assert_eq!(probe.spawns.lock().unwrap().len(), 1);
    assert!(
        PluginGrantStore::load(&files)
            .unwrap()
            .get_by_plugin_key(key.canonical())
            .is_some(),
        "the platform grant is persisted before the first spawn"
    );
    // The running guest's jail ceilings are the host's reservation: the
    // grant defaults here (512 MiB, 80% of a core).
    let (reserved, running) =
        bookclerk_control_plane::node_reservations(&store, &session.node.node_id)
            .await
            .unwrap();
    assert_eq!(running, 1);
    assert_eq!(reserved.memory_bytes, 512 * 1024 * 1024);
    assert_eq!(reserved.cpu_millicores, 800);
}

/// A version whose digests are not canonical SHA-256 never names a cache
/// path: a `..` or absolute payload digest pointing at an unrelated tree
/// that holds a `plugin.toml` is refused rather than reported as
/// materialized, and so is a malformed archive digest.
#[tokio::test]
async fn a_non_canonical_digest_never_names_a_cache_path() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path().join("files");
    let store = file_store(&dir.path().join("library.db")).await;
    // Unrelated trees an owner might point the cache at.
    let sibling = files.join("plugins").join("unrelated");
    let absolute = dir.path().join("elsewhere");
    for tree in [&sibling, &absolute] {
        std::fs::create_dir_all(tree).unwrap();
        std::fs::write(tree.join("plugin.toml"), "id = \"unrelated\"\n").unwrap();
    }
    let version =
        |archive_sha256: &str, payload_root_sha256: &str| bookclerk_control_plane::PluginVersion {
            plugin_key: "path:file:///tmp/store#store".into(),
            version: "1.0.0".into(),
            manifest_id: "store".into(),
            manifest_toml: String::new(),
            settings: Default::default(),
            artifacts: vec![bookclerk_control_plane::PluginArtifact {
                target: crate::host_bookclerk_target().to_string(),
                url: "https://registry.example/store.tar.gz".into(),
                format: "tar.gz".into(),
                archive_root: ".".into(),
                archive_sha256: archive_sha256.into(),
                payload_root_sha256: payload_root_sha256.into(),
                executable: "guest".into(),
            }],
            publisher_verified: false,
            grant_json: String::new(),
            coordinate: String::new(),
            installed_at: String::new(),
            installed_by: String::new(),
        };
    let good = "ab".repeat(32);
    let absolute_digest = absolute.to_string_lossy().into_owned();
    for (archive, payload) in [
        (good.as_str(), "../unrelated"),
        (good.as_str(), absolute_digest.as_str()),
        (good.as_str(), &"AB".repeat(32)),
        (good.as_str(), ""),
        ("../unrelated", good.as_str()),
    ] {
        let err = crate::materialize_owner_version(&store, &files, &version(archive, payload))
            .await
            .expect_err("a non-canonical digest is refused");
        assert!(err.to_string().contains("64 lowercase hex"), "{err}");
        assert!(
            crate::materialize_version(&store, &files, &version(archive, payload))
                .await
                .is_err()
        );
    }
    for bad in ["..", "../unrelated", absolute_digest.as_str(), "ab/cd"] {
        assert!(crate::version_cache_path(&files, bad).is_err(), "{bad}");
    }
    assert!(crate::version_cache_path(&files, &good)
        .unwrap()
        .starts_with(crate::version_cache_root(&files)));
}

/// Stages the native echo example as an event-only integration: the
/// example's binary under a manifest that keeps only its event consumer, so
/// the deployment needs no database or queue binding.
fn stage_event_only_echo_tree(files: &Path) -> PathBuf {
    let install = files.join("plugins").join("echo_native_rust");
    std::fs::create_dir_all(&install).unwrap();
    let binary_name = format!(
        "bookclerk-plugin-echo-native-rust{}",
        std::env::consts::EXE_SUFFIX
    );
    std::fs::write(
        install.join("plugin.toml"),
        format!(
            "api_version = 3\nid = \"echo_native_rust\"\nversion = \"0.1.0\"\n\
             runtime = \"native\"\ncommand = \"./{binary_name}\"\nentrypoints = []\n\n\
             [capabilities.network]\nmode = \"deny\"\n\n[vars]\n\n\
             [[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n"
        ),
    )
    .unwrap();
    place_guest_binary(
        &workspace_binary("bookclerk-plugin-echo-native-rust"),
        &install.join(binary_name),
    );
    install
}

/// True while `pid` names a live process.
fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
            || std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .status()
                .is_ok_and(|status| status.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// One reconcile pass over `runtime` with no operator packages.
async fn reconcile_live(
    store: &LibraryStore,
    config: &Config,
    node_id: &str,
    runtime: &LiveDeploymentRuntime,
) {
    reconcile_local_deployments(
        store,
        config,
        node_id,
        &AuthorizedLocalPackages::default(),
        runtime,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn live_event_only_integration_sleeps_when_idle_and_wakes_on_delivery() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    stage_event_only_echo_tree(files);
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let store = file_store(&files.join("library.db")).await;
    let scratch = files.join("cache");
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .unwrap();
    let plugin = discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "echo_native_rust")
        .expect("staged echo");
    assert!(crate::activates_on_demand(&plugin.manifest));
    save_manifest_grant(files, &plugin).await;
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, plugin.plugin_key().canonical(), "")
        .await
        .unwrap();
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &plugin.manifest.settings_schema(),
        &PluginInstanceConfigV1 {
            settings: BTreeMap::new(),
            secret_refs: Vec::new(),
        },
        "import-echo",
    )
    .await
    .unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let mut runtime = live_runtime(&store, &config);
    runtime.set_on_demand_idle_timeout(std::time::Duration::from_millis(300));
    reconcile_live(&store, &config, &session.node.node_id, &runtime).await;
    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    let instance_id = instance.id.as_str();
    let proxy = runtime
        .on_demand(instance_id)
        .expect("event-only plugin runs on demand");
    let first_pid = runtime.tracked_guest_pid(instance_id).expect("awake pid");
    assert!(proxy.is_awake());

    let mut asleep = false;
    for _ in 0..100 {
        if !proxy.is_awake() && !pid_alive(first_pid) {
            asleep = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(asleep, "idle guest should have stopped");
    assert_eq!(runtime.tracked_guest_pid(instance_id), None);
    assert!(
        DeploymentRuntime::guest_still_running(&runtime, instance_id).await,
        "an asleep deployment needs no respawn"
    );
    reconcile_live(&store, &config, &session.node.node_id, &runtime).await;
    assert!(!proxy.is_awake(), "reconcile leaves an asleep guest asleep");
    let registered = runtime
        .integrations
        .read()
        .await
        .all()
        .iter()
        .find(|integration| integration.plugin_instance_id() == Some(instance_id))
        .cloned()
        .expect("registered while asleep");
    assert_eq!(registered.event_subscriptions().len(), 1);
    let health = registered.health().await.expect("asleep health");
    assert!(health.ok);

    let result = registered
        .deliver_domain_event(bookclerk_plugin_abi::DomainEvent {
            event_id: "evt-1".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            delivery_attempt: 1,
            ..bookclerk_plugin_abi::DomainEvent::default()
        })
        .await
        .expect("delivery wakes the guest");
    assert_eq!(result, bookclerk_plugin_abi::EventResult::Ack);
    assert_eq!(proxy.wakes(), 1);
    let woken_pid = runtime.tracked_guest_pid(instance_id).expect("woken pid");
    assert_ne!(woken_pid, first_pid);
    assert!(registered.health().await.expect("awake health").ok);
    DeploymentRuntime::retire_instance(&runtime, instance_id).await;
    assert!(proxy.is_retired());

    // The host launches again: the plugin is known, so it is registered with
    // its subscriptions but not started until something is delivered.
    let relaunched = live_runtime(&store, &config);
    reconcile_live(&store, &config, &session.node.node_id, &relaunched).await;
    let proxy = relaunched.on_demand(instance_id).expect("registered");
    assert!(!proxy.is_awake(), "the launch started no guest");
    let asleep = relaunched
        .integrations
        .read()
        .await
        .all()
        .iter()
        .find(|integration| integration.plugin_instance_id() == Some(instance_id))
        .cloned()
        .expect("registered asleep");
    assert_eq!(asleep.id(), registered.id());
    assert_eq!(asleep.display_name(), registered.display_name());
    assert_eq!(
        format!("{:?}", asleep.event_subscriptions()),
        format!("{:?}", registered.event_subscriptions())
    );
    assert!(asleep
        .provided_oidc_clients()
        .await
        .expect("sign-in clients")
        .is_empty());
    assert!(
        !proxy.is_awake(),
        "a guest without `oidc` is not woken to be asked for its clients"
    );
    let result = asleep
        .deliver_domain_event(bookclerk_plugin_abi::DomainEvent {
            event_id: "evt-2".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            delivery_attempt: 1,
            ..bookclerk_plugin_abi::DomainEvent::default()
        })
        .await
        .expect("delivery starts the guest");
    assert_eq!(result, bookclerk_plugin_abi::EventResult::Ack);
    assert_eq!(proxy.wakes(), 1);
    DeploymentRuntime::retire_instance(&relaunched, instance_id).await;

    // A guest that cannot start drops its record, so the next launch starts
    // it and reports what is wrong instead of calling it healthy.
    let relaunched = live_runtime(&store, &config);
    reconcile_live(&store, &config, &session.node.node_id, &relaunched).await;
    let binary = files.join("plugins/echo_native_rust").join(format!(
        "bookclerk-plugin-echo-native-rust{}",
        std::env::consts::EXE_SUFFIX
    ));
    let asleep = relaunched.integrations.read().await.all()[0].clone();
    std::fs::remove_file(&binary).unwrap();
    asleep
        .deliver_domain_event(bookclerk_plugin_abi::DomainEvent {
            event_type: "book_acquired".into(),
            schema_version: 1,
            ..bookclerk_plugin_abi::DomainEvent::default()
        })
        .await
        .expect_err("the guest is gone");
    let records = files.join("cache/plugin-describe");
    assert_eq!(std::fs::read_dir(records).unwrap().count(), 0);
}

/// Stages the real first-party `local` destination guest as a host-stamped
/// platform tree under `files`, returning its key and manifest.
fn stage_platform_local_tree(
    files: &Path,
) -> (PluginKey, bookclerk_plugin_manifest::PluginManifest) {
    let key = PluginKey::platform("bookclerk-plugin-destination-local", "local").unwrap();
    let root = files.join("plugins").join(key.fs_id());
    std::fs::create_dir_all(&root).unwrap();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/bookclerk-plugins/platform/destination-local/plugin.toml");
    let text = std::fs::read_to_string(source)
        .unwrap()
        .replace("logo = \"assets/logo.svg\"\n", "")
        .replace("./bookclerk-plugin-destination-local", "./guest");
    std::fs::write(root.join("plugin.toml"), &text).unwrap();
    place_guest_binary(
        &workspace_binary("bookclerk-plugin-destination-local"),
        &root.join("guest"),
    );
    let manifest = bookclerk_plugin_manifest::parse(&text).unwrap();
    bookclerk_plugin_catalog::stamp_platform_receipt(
        &root,
        files,
        "bookclerk-plugin-destination-local",
        &manifest,
        "0.1.0",
    )
    .expect("stamp");
    (key, manifest)
}

/// Waits until `proxy` has stopped its guest.
async fn wait_for_sleep(proxy: &dyn crate::OnDemandStatus) {
    for _ in 0..100 {
        if !proxy.is_awake() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("idle storage guest did not sleep");
}

#[tokio::test]
async fn the_local_destination_sleeps_when_idle_and_wakes_on_its_next_call() {
    drive_local_destination(Isolation::Off).await;
}

/// The jail must let the guest do everything storing books takes, on every
/// system: a guest that works unconfined can still be refused a rename.
#[tokio::test]
async fn the_local_destination_stores_and_moves_books_in_its_jail() {
    let caps = bookclerk_sandbox::capabilities();
    if !caps.filesystem && !caps.spawn_filesystem {
        let demanded = std::env::var("BOOKCLERK_SANDBOX_REQUIRE_ENFORCEMENT")
            .is_ok_and(|value| !value.trim().is_empty());
        assert!(
            !demanded,
            "confinement demanded but unavailable: {}",
            caps.detail
        );
        eprintln!(
            "skipping: this host cannot confine a guest: {}",
            caps.detail
        );
        return;
    }
    drive_local_destination(Isolation::Required).await;
}

/// Deploys the local destination under `isolation`, stores, reads and moves
/// books through it, and checks that it sleeps when idle and wakes when
/// called.
async fn drive_local_destination(isolation: Isolation) {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = isolation;
    let store = file_store(&files.join("library.db")).await;
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        files,
        &files.join("cache"),
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .unwrap();
    let (key, manifest) = stage_platform_local_tree(files);
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, key.canonical(), "")
        .await
        .unwrap();
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &manifest.settings_schema(),
        &PluginInstanceConfigV1::empty(),
        "import-local-on-demand",
    )
    .await
    .unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let mut runtime = live_runtime(&store, &config);
    runtime.set_on_demand_idle_timeout(std::time::Duration::from_millis(300));
    reconcile_local_deployments(
        &store,
        &config,
        &session.node.node_id,
        &AuthorizedLocalPackages::default(),
        &runtime,
    )
    .await
    .unwrap();
    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .expect("observation");
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    let proxy = runtime
        .on_demand(instance.id.as_str())
        .expect("the local destination runs on demand");
    let deployed = runtime.destinations.read().await.destinations();
    assert_eq!(deployed.len(), 1);
    assert_eq!(deployed[0].id.as_str(), instance.id.as_str());
    let local = std::sync::Arc::clone(&deployed[0].backend);
    local
        .put(
            "Author/Book/book.m4b",
            bytes::Bytes::from_static(b"audio"),
            bookclerk_storage::ObjectMeta::default(),
        )
        .await
        .expect("put through the first guest");
    // Moves are atomic renames only where the output folder sits on a
    // local disk; a network or FUSE temp dir takes the cautious path.
    let local_disk = bookclerk_storage::fs_kind::classify(files).is_local();
    exercise_intent_operations(local.as_ref(), local_disk).await;

    wait_for_sleep(proxy.as_ref()).await;
    // A slow runner can let the guest sleep and wake between the calls
    // above (the idle timeout is 300 ms), so count wakes from here.
    let base = proxy.wakes();
    // Identity answers without a guest.
    assert!(!local.instance_id().is_empty());
    assert_eq!(proxy.wakes(), base);
    assert_eq!(
        local.get("Author/Book/book.m4b").await.expect("get wakes"),
        "audio"
    );
    assert_eq!(proxy.wakes(), base + 1, "the read started a fresh guest");

    wait_for_sleep(proxy.as_ref()).await;
    let handle = runtime
        .destinations
        .read()
        .await
        .require_plugin_session(instance.id.as_str(), crate::OPERATOR_ACCOUNT)
        .expect("session handle");
    let held = handle.lend().await.expect("lend wakes the guest");
    assert!(held.session.guest_running());
    assert_eq!(proxy.wakes(), base + 2);
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert!(proxy.is_awake(), "a lent session keeps the guest awake");
    drop(held);
    wait_for_sleep(proxy.as_ref()).await;

    runtime.retire_plugin_instance(instance.id.as_str()).await;
    assert!(proxy.is_retired());
    let err = local
        .exists("Author/Book/book.m4b")
        .await
        .expect_err("a retired destination refuses calls");
    assert!(err.to_string().contains("was stopped"), "{err}");
}

/// Drives every intent operation through the real local guest, which does
/// all of them natively, so the host forwards each one. Its `watch`
/// setting is off, so the change feed answers that it cannot vouch for
/// itself. `local_disk` says whether the output folder is on a local disk,
/// where moves are atomic renames.
async fn exercise_intent_operations(
    local: &dyn bookclerk_storage::StorageBackend,
    local_disk: bool,
) {
    use bookclerk_storage::{ListRequest, MoveOptions, WriteCondition};
    assert_eq!(
        local.capabilities(),
        bookclerk_storage::StorageCapabilities {
            changes: true,
            ..bookclerk_storage::LocalFsBackend::CAPABILITIES
        }
    );
    let put = |key: &'static str| async move {
        local
            .put(
                key,
                bytes::Bytes::from_static(b"x"),
                bookclerk_storage::ObjectMeta::default(),
            )
            .await
            .expect("put");
    };
    put("Intent/a.m4b").await;
    put("Intent/b.m4b").await;
    let options = MoveOptions::default();
    let moved = local
        .move_object("Intent/a.m4b", "Moved/a.m4b", &options)
        .await
        .expect("move");
    assert_eq!(
        moved.atomic, local_disk,
        "a move on a local disk is a rename"
    );
    let results = local
        .move_many(
            &[("Intent/b.m4b".to_string(), "Moved/b.m4b".to_string())],
            &options,
        )
        .await
        .expect("move many");
    assert!(results[0].error.is_none());
    let page = local
        .move_prefix("Moved/", "Final/", None, 10, &options)
        .await
        .expect("move prefix");
    assert!(page.objects_moved >= 2, "{}", page.objects_moved);
    let probes = local
        .head_many(&["Final/a.m4b".to_string(), "Moved/a.m4b".to_string()])
        .await
        .expect("head many");
    assert!(probes[0].is_some() && probes[1].is_none());
    let listed = local
        .list_hinted(&ListRequest {
            prefix: "Final/".into(),
            limit: 10,
            with_signatures: true,
            ..ListRequest::default()
        })
        .await
        .expect("hinted list");
    assert!(listed.page.objects.len() >= 2);
    assert!(listed.signatures_included);
    assert!(listed.page.objects.iter().all(|o| o.signature.is_some()));
    let body = Box::pin(std::io::Cursor::new(b"y".to_vec()));
    let written = local
        .put_stream_conditional(
            "Final/a.m4b",
            body,
            bookclerk_storage::ObjectMeta::default(),
            &WriteCondition::IfNoneMatch,
        )
        .await;
    assert!(matches!(
        written,
        Err(bookclerk_storage::StorageError::Conflict(_))
    ));
    let deleted = local
        .delete_many(&["Final/a.m4b".to_string(), "Final/b.m4b".to_string()])
        .await
        .expect("delete many");
    assert!(deleted.iter().all(|r| r.error.is_none()));
    // Without `watch` the local guest has no feed: its page says so
    // (`feedOff`), which reads as no feed rather than a gap.
    let feed = local.changes(None, 10).await.expect("changes");
    assert!(feed.is_none(), "{feed:?}");
}

/// An artifact for `target` (see [`pack_fixture_for`]) whose `plugin.toml` is the fixture manifest with
/// `extra` prepended (top-level keys) and `command` set, and its digest.
fn variant_archive(
    dir: &Path,
    name: &str,
    extra: &str,
    command: &str,
    target: &str,
) -> (PathBuf, String) {
    let staging = dir.join(format!("{name}-stage"));
    std::fs::create_dir_all(&staging).unwrap();
    let manifest = format!(
        "{extra}{}",
        fixture_manifest("fxdep", "outbound", false)
            .replace("command = \"./echo\"", &format!("command = \"{command}\""))
    );
    std::fs::write(staging.join("plugin.toml"), manifest).unwrap();
    std::fs::write(staging.join("echo"), b"#!/bin/sh\necho ok\n").unwrap();
    let archive = pack_fixture_for(&staging, dir, name, target);
    let digest = bookclerk_plugin_catalog::sha256_file(&archive).expect("digest");
    (archive, digest)
}

/// Publishes a two-artifact package (one per platform) from `artifacts`.
async fn publish_two_artifacts(
    world: &World,
    artifacts: [(&str, (PathBuf, String)); 2],
) -> crate::Result<crate::AddedVersion> {
    let mut package = package_manifest("fxdep");
    let template = package.artifacts[0].clone();
    package.artifacts = artifacts
        .into_iter()
        .map(
            |(target, (archive, digest))| bookclerk_plugin_catalog::ArtifactTarget {
                target: target.into(),
                url: format!("file://{}", archive.display()),
                archive_sha256: digest,
                ..template.clone()
            },
        )
        .collect();
    crate::add_package_version(
        &world.store,
        &ConfigActor::Operator { id: "cli".into() },
        &world.files,
        &world.node_id,
        crate::VersionRequest {
            plugin_key: world.key.clone(),
            package,
            archive: None,
            target: None,
            coordinate: String::new(),
            offline: true,
            publisher_verified: false,
            grant: None,
            activate: crate::Activate::Never,
        },
    )
    .await
}

/// Artifacts of one package that declare different credential sharing are
/// refused: the host would decide from the first while a node runs the
/// other. Only the launch line may differ between platforms.
#[tokio::test]
async fn artifacts_that_disagree_on_credentials_are_refused() {
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let dir = world.files.join("variants");
    std::fs::create_dir_all(&dir).unwrap();
    let shareable = variant_archive(
        &dir,
        "shareable",
        "credentials = \"shareable\"\n",
        "./echo",
        "linux-x64-gnu",
    );
    let keeper = variant_archive(
        &dir,
        "keeper",
        "credentials = \"single_keeper\"\n",
        "./echo",
        "macos-arm64",
    );
    let err = publish_two_artifacts(
        &world,
        [("linux-x64-gnu", shareable), ("macos-arm64", keeper)],
    )
    .await
    .expect_err("disagreeing artifacts are refused");
    assert!(
        err.to_string().contains("different plugin.toml"),
        "unexpected error: {err}"
    );
    assert!(load_active_version(&world.store, &world.key)
        .await
        .unwrap()
        .is_none());

    // A different launch line alone is fine.
    let linux = variant_archive(
        &dir,
        "linux",
        "credentials = \"shareable\"\n",
        "./echo",
        "linux-x64-gnu",
    );
    let mac = variant_archive(
        &dir,
        "mac",
        "credentials = \"shareable\"\n",
        "echo",
        "macos-arm64",
    );
    let added = publish_two_artifacts(&world, [("linux-x64-gnu", linux), ("macos-arm64", mac)])
        .await
        .expect("artifacts differing only in command are accepted");
    assert_eq!(added.version.artifacts.len(), 2);
}

#[tokio::test]
async fn a_storefront_that_consumes_events_serves_both_registries_from_one_guest() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    let install = stage_audible_tree(files);
    // The same storefront, now also in the integration family.
    let toml = install.join("plugin.toml");
    let mut text = std::fs::read_to_string(&toml).unwrap();
    text.push_str("\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n");
    std::fs::write(&toml, text).unwrap();
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let store = file_store(&files.join("library.db")).await;
    let scratch = files.join("cache");
    let session = bookclerk_control_plane::bootstrap_control_plane(
        &store,
        files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .unwrap();
    let plugin = discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "audible")
        .expect("staged audible");
    assert_eq!(
        plugin.manifest.families(),
        [
            crate::PluginFamily::Source,
            crate::PluginFamily::Integration
        ]
    );
    save_manifest_grant(files, &plugin).await;
    let actor = ConfigActor::Bootstrap;
    let instance = create_plugin_instance(&store, &actor, plugin.plugin_key().canonical(), "")
        .await
        .unwrap();
    import_instance_config_if_absent(
        &store,
        &actor,
        &instance.id,
        &plugin.manifest.settings_schema(),
        &audible_settings(None),
        "import-two-families",
    )
    .await
    .unwrap();
    let deployment = ensure_plugin_deployment(
        &store,
        &actor,
        &instance.id,
        &session.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let runtime = live_runtime(&store, &config);
    reconcile_local_deployments(
        &store,
        &config,
        &session.node.node_id,
        &AuthorizedLocalPackages::default(),
        &runtime,
    )
    .await
    .unwrap();
    let obs = load_observation(&store, &deployment.deployment_id, &session.node.node_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    assert!(
        runtime.on_demand(instance.id.as_str()).is_none(),
        "a guest in two families stays resident"
    );
    let source = runtime
        .sources
        .read()
        .await
        .get(instance.id.as_str())
        .expect("the storefront is registered");
    let integration = runtime
        .integrations
        .read()
        .await
        .get(instance.id.as_str())
        .expect("its event consumer is registered too");
    assert_eq!(
        integration
            .event_subscriptions()
            .into_iter()
            .map(|s| s.event_type)
            .collect::<Vec<_>>(),
        ["book_acquired"]
    );
    // One guest: the source's process is the one the deployment tracks.
    assert_eq!(
        source.guest_pid(),
        runtime.tracked_guest_pid(instance.id.as_str())
    );

    // Retiring the instance takes it out of both registries.
    runtime.retire_plugin_instance(instance.id.as_str()).await;
    assert!(runtime
        .sources
        .read()
        .await
        .get(instance.id.as_str())
        .is_none());
    assert!(runtime
        .integrations
        .read()
        .await
        .get(instance.id.as_str())
        .is_none());
}

/// A refresh sink that records the accounts a guest refused as kept
/// elsewhere.
#[derive(Default)]
struct RecordingSink {
    /// Accounts reported to [`crate::RefreshedCredentialSink::kept_elsewhere_refused`].
    refused: Mutex<Vec<String>>,
}

#[async_trait]
impl crate::RefreshedCredentialSink for RecordingSink {
    async fn refreshed(&self, _account_id: &str, _credentials: Vec<u8>) {}

    fn latest(&self, _account_id: &str) -> Option<Vec<u8>> {
        None
    }

    fn kept_elsewhere_refused(&self, account_id: &str) {
        self.refused.lock().unwrap().push(account_id.to_owned());
    }
}

#[tokio::test]
async fn a_handed_sign_in_kept_elsewhere_is_not_refreshed_and_the_refusal_reaches_the_sink() {
    use base64::Engine as _;
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    stage_audible_tree(files);
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let plugin = discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "audible")
        .expect("staged audible");
    save_manifest_grant(files, &plugin).await;
    // An Audible sign-in whose access token expired long ago.
    let authfile = serde_json::json!({
        "country_code": "us",
        "identity": {"customer_id": "amzn1.account.TEST"},
        "bearer": {
            "access_token": "Atna|expired",
            "refresh_token": "Atnr|synthetic",
            "expires": 1.0
        }
    });
    let credentials = serde_json::to_vec(&serde_json::json!({
        "authfile_b64": base64::engine::general_purpose::STANDARD.encode(
            serde_json::to_vec(&serde_json::json!({
                "format": "audible-rs-auth",
                "version": 1,
                "data": authfile,
            }))
            .unwrap()
        ),
    }))
    .unwrap();
    let prepared = crate::instance_bindings::prepared_open_from_resolved(
        bookclerk_plugin_sdk::ExtensibleConfig::json(&serde_json::json!({})),
        bookclerk_plugin_sdk::ExtensibleConfig::default(),
        1,
    );
    let sink = Arc::new(RecordingSink::default());
    let source = crate::ExternalSource::spawn_prepared(
        &plugin,
        &config,
        crate::SessionServices::default(),
        prepared,
    )
    .await
    .expect("the storefront starts")
    .with_handed_credentials(vec![bookclerk_plugin_sdk::AccountCredential {
        account_id: "kept@example.com".into(),
        credentials,
        refresh_kept_elsewhere: true,
    }])
    .with_refresh_sink(Arc::clone(&sink) as Arc<dyn crate::RefreshedCredentialSink>);
    let err = source
        .scan_handed(
            bookclerk_source::ScanOptions {
                accounts: Vec::new(),
                account_match: bookclerk_source::AccountMatch::IdOrLabel,
                page_size: 50,
                import_episodes: false,
                import_plus_titles: false,
                cancel: None,
            },
            &std::collections::HashMap::new(),
        )
        .await
        .expect_err("an expired sign-in a branch keeps is refused, not refreshed");
    assert!(
        matches!(err, bookclerk_source::SourceError::Auth(_)),
        "{err}"
    );
    assert_eq!(*sink.refused.lock().unwrap(), ["kept@example.com"]);
}

/// Stages the local destination as an unstamped host-local tree whose
/// manifest also consumes `book_acquired`, so it is in two families.
fn stage_local_consumer_tree(files: &Path) {
    let root = files.join("plugins").join("local");
    std::fs::create_dir_all(&root).unwrap();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/bookclerk-plugins/platform/destination-local/plugin.toml");
    let mut text = std::fs::read_to_string(source)
        .unwrap()
        .replace("logo = \"assets/logo.svg\"\n", "")
        .replace("./bookclerk-plugin-destination-local", "./guest");
    text.push_str("\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n");
    std::fs::write(root.join("plugin.toml"), &text).unwrap();
    place_guest_binary(
        &workspace_binary("bookclerk-plugin-destination-local"),
        &root.join("guest"),
    );
}

#[tokio::test]
async fn storage_and_storefront_consumers_share_one_guest_in_the_daemon_and_the_cli() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    let install = stage_audible_tree(files);
    let toml = install.join("plugin.toml");
    let mut text = std::fs::read_to_string(&toml).unwrap();
    text.push_str("\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n");
    std::fs::write(&toml, text).unwrap();
    stage_local_consumer_tree(files);
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let plugins = discover_plugins(&config).unwrap();
    let mut grants = PluginGrantStore::default();
    for plugin in &plugins {
        grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    }
    grants.save(files).unwrap();
    let store = file_store(&files.join("library.db")).await;

    let cp = crate::host_control_plane::open_host_control_plane_with_store(
        &config,
        crate::DatabaseRegistry::default(),
        store.clone(),
    )
    .await
    .unwrap();
    let instance_of = |id: &str| {
        cp.present
            .iter()
            .find(|row| row.plugin.as_ref().is_some_and(|p| p.manifest.id == id))
            .unwrap_or_else(|| panic!("{id} is present"))
            .instance
            .id
            .to_string()
    };
    let audible = instance_of("audible");
    let local = instance_of("local");

    // The daemon: the storage guest stays resident and serves both registries.
    let runtime = live_runtime(&store, &cp.config);
    reconcile_live(&store, &cp.config, cp.node_id(), &runtime).await;
    assert!(
        runtime.on_demand(&local).is_none(),
        "two families stay resident"
    );
    for row in &cp.present {
        let obs = load_observation(&store, &row.deployment.deployment_id, cp.node_id())
            .await
            .unwrap()
            .expect("observation");
        assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    }
    let deployed = runtime.destinations.read().await.destinations();
    assert_eq!(deployed.len(), 1);
    assert_eq!(deployed[0].id.as_str(), local);
    // It runs under the host-shared isolation key, yet storage jobs still
    // find it under the operator's account.
    let handle = runtime
        .destinations
        .read()
        .await
        .require_plugin_session(&local, crate::OPERATOR_ACCOUNT)
        .expect("the storage session answers operator lookups");
    let held = handle.lend().await.unwrap();
    assert_eq!(held.session.account_id(), crate::HOST_SHARED_ACCOUNT);
    drop(held);
    assert!(runtime.integrations.read().await.get(&local).is_some());
    assert!(runtime.integrations.read().await.get(&audible).is_some());
    runtime.retire_plugin_instance(&local).await;
    runtime.retire_plugin_instance(&audible).await;
    assert!(runtime.integrations.read().await.get(&local).is_none());
    assert!(runtime.destinations.read().await.destinations().is_empty());

    // The CLI: each registry load reuses the one guest per instance.
    let services = crate::SessionServices::default();
    let sources = cp.load_sources(&services).await.unwrap();
    assert!(sources.get(&audible).is_some());
    let integrations = cp.load_integrations(&services).await.unwrap();
    assert!(integrations.get(&audible).is_some());
    assert!(integrations.get(&local).is_some());
    let destinations = cp.load_destinations().await.unwrap();
    assert_eq!(destinations.destinations().len(), 1);
    assert_eq!(cp.shared.lock().await.len(), 2, "one guest per instance");
    // A second load hands back the same guests rather than spawning more.
    let again = cp.load_integrations(&services).await.unwrap();
    assert!(again.get(&local).is_some());
    assert_eq!(cp.shared.lock().await.len(), 2);
}

/// Installs the native contract fixture, which can be a storefront and a
/// storage destination, with `entrypoints`; returns its install directory.
fn stage_native_fixture(files: &Path, entrypoints: &str) -> PathBuf {
    let install = files.join("plugins").join("native_fixture");
    std::fs::create_dir_all(&install).unwrap();
    let media = if entrypoints.contains("storefront") {
        "\n[media]\nworks = [\"book\"]\nlists = [\"audio\"]\nfetches = [\"audio\"]\n"
    } else {
        ""
    };
    std::fs::write(
        install.join("plugin.toml"),
        format!(
            "api_version = 3\nid = \"native_fixture\"\nversion = \"1.0.0\"\n\
             runtime = \"native\"\ncommand = \"./guest\"\nentrypoints = [{entrypoints}]\n\n\
             [vars]\n\n[capabilities.network]\nmode = \"deny\"\n{media}"
        ),
    )
    .unwrap();
    // Only the manifest changes from one version to the next, and Windows
    // refuses to replace the program of a guest that is still running.
    let guest = install.join("guest");
    if !guest.exists() {
        place_guest_binary(
            &workspace_binary("bookclerk-workerd-native-fixture"),
            &guest,
        );
    }
    install
}

/// One guest answers for both families, and a storage call gets through while
/// a fetch is running.
#[tokio::test]
async fn a_storefront_with_storage_serves_both_registries_from_one_guest() {
    /// The fixture's capabilities, as the manifest lists them.
    const BOTH: &str = "\"storefront\", \"storage\"";
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    let install = stage_native_fixture(files, BOTH);
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let plugin = discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "native_fixture")
        .expect("staged fixture");
    save_manifest_grant(files, &plugin).await;
    let store = file_store(&files.join("library.db")).await;
    let cp = crate::host_control_plane::open_host_control_plane_with_store(
        &config,
        crate::DatabaseRegistry::default(),
        store.clone(),
    )
    .await
    .unwrap();
    assert_eq!(cp.present.len(), 1);
    let id = cp.present[0].instance.id.to_string();

    // The daemon: the source and the destination are one process.
    let runtime = live_runtime(&store, &cp.config);
    reconcile_live(&store, &cp.config, cp.node_id(), &runtime).await;
    let obs = load_observation(
        &store,
        &cp.present[0].deployment.deployment_id,
        cp.node_id(),
    )
    .await
    .unwrap()
    .expect("observation");
    assert_eq!(obs.status, DeploymentStatus::Healthy, "{}", obs.detail);
    let daemon_pids = |runtime: &LiveDeploymentRuntime| {
        let (sources, destinations) = (
            Arc::clone(&runtime.sources),
            Arc::clone(&runtime.destinations),
        );
        let id = id.clone();
        async move {
            let source = sources
                .read()
                .await
                .get(&id)
                .and_then(|source| source.guest_pid());
            let handle = destinations
                .read()
                .await
                .plugin_session(&id, crate::OPERATOR_ACCOUNT);
            let storage = match handle {
                Some(handle) => handle.lend().await.unwrap().session.guest_pid(),
                None => None,
            };
            (source, storage)
        }
    };
    let (source, storage) = daemon_pids(&runtime).await;
    assert!(source.is_some(), "the storefront is registered");
    assert_eq!(source, storage, "one guest serves both");
    assert_eq!(source, runtime.tracked_guest_pid(&id));
    let deployed = runtime.destinations.read().await.destinations();
    assert_eq!(deployed.len(), 1);
    let meta = bookclerk_storage::ObjectMeta::default();
    deployed[0]
        .backend
        .put("a/b.m4b", bytes::Bytes::from_static(b"audio"), meta)
        .await
        .unwrap();
    assert!(deployed[0].backend.exists("a/b.m4b").await.unwrap());

    // A download does not hold storage calls back: this one ends only once
    // the object it waits for is stored.
    let fetching = runtime.sources.read().await.get(&id).expect("source");
    let scope =
        bookclerk_library::SourceScope::new(store.clone(), "native_fixture", "native_fixture");
    let opts = bookclerk_source::FetchOptions {
        download: bookclerk_source::DownloadOptions::default(),
        cache_dir: files.join("cache"),
        files_dir: files.to_path_buf(),
        budget: None,
        cancel: None,
        resume_dir: None,
    };
    let fetch = fetching.fetch_title(&scope, "acct", "during-the-fetch", &opts);
    let put = async {
        // The guest stores this object as its fetch starts.
        let started = "fetching/during-the-fetch";
        while !deployed[0].backend.exists(started).await.unwrap() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        deployed[0]
            .backend
            .put(
                "during-the-fetch",
                bytes::Bytes::from_static(b"audio"),
                bookclerk_storage::ObjectMeta::default(),
            )
            .await
            .unwrap();
    };
    let (fetched, ()) = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        tokio::join!(fetch, put)
    })
    .await
    .expect("the upload does not wait for the download");
    let refused = fetched.map(drop).unwrap_err().to_string();
    assert!(refused.contains("stored meanwhile"), "{refused}");

    // A later version without storage leaves no destination behind, and one
    // without the storefront leaves no source behind.
    let request = DeploymentSpawn {
        plugin_instance_id: id.clone(),
        plugin_key: plugin.plugin_key().canonical().to_string(),
        plugin_root: Some(install.clone()),
        config: bookclerk_plugin_sdk::ExtensibleConfig::default(),
        secrets: bookclerk_plugin_sdk::ExtensibleConfig::default(),
        config_revision: 0,
        installed: None,
        grant_revision: String::new(),
        webhooks: BTreeSet::new(),
    };
    stage_native_fixture(files, "\"storefront\"");
    let health = runtime.spawn_and_health(&request).await;
    assert_eq!(health, SpawnHealth::Healthy);
    assert!(runtime.sources.read().await.get(&id).is_some());
    assert!(runtime.destinations.read().await.destinations().is_empty());
    stage_native_fixture(files, "\"storage\"");
    let health = runtime.spawn_and_health(&request).await;
    assert_eq!(health, SpawnHealth::Healthy);
    assert!(runtime.sources.read().await.get(&id).is_none());
    assert_eq!(runtime.destinations.read().await.destinations().len(), 1);
    runtime.retire_plugin_instance(&id).await;
    assert!(runtime.destinations.read().await.destinations().is_empty());

    // The CLI: both loads hand back the same guest, whichever comes first.
    stage_native_fixture(files, BOTH);
    let destinations = cp.load_destinations().await.unwrap();
    assert_eq!(destinations.destinations().len(), 1);
    let sources = cp
        .load_sources(&crate::SessionServices::default())
        .await
        .unwrap();
    let handle = destinations
        .plugin_session(&id, crate::OPERATOR_ACCOUNT)
        .expect("the storage side is registered");
    let storage = handle.lend().await.unwrap().session.guest_pid();
    assert!(storage.is_some());
    assert_eq!(
        sources.get(&id).expect("the storefront").guest_pid(),
        storage
    );
    assert_eq!(cp.shared.lock().await.len(), 1);
}

/// An integration that counts its starts and stops.
struct CountingIntegration {
    /// Instance it is registered under.
    instance: String,
    /// Calls to `start`.
    starts: AtomicUsize,
    /// Calls to `stop`.
    stops: AtomicUsize,
    /// Whether `start` and `stop` fail.
    fail: bool,
}

impl CountingIntegration {
    fn new(instance: &str, fail: bool) -> Arc<Self> {
        Arc::new(Self {
            instance: instance.to_owned(),
            starts: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            fail,
        })
    }

    fn result(&self) -> bookclerk_integrations::Result<()> {
        if self.fail {
            Err(bookclerk_integrations::IntegrationError::Message(
                "refused".into(),
            ))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl bookclerk_integrations::Integration for CountingIntegration {
    fn id(&self) -> &str {
        &self.instance
    }

    fn plugin_instance_id(&self) -> Option<&str> {
        Some(&self.instance)
    }

    async fn start(
        &self,
        _ctx: bookclerk_integrations::IntegrationContext,
    ) -> bookclerk_integrations::Result<()> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.result()
    }

    async fn stop(&self) -> bookclerk_integrations::Result<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.result()
    }

    async fn deliver_domain_event(
        &self,
        _event: bookclerk_integrations::DomainEvent,
    ) -> bookclerk_integrations::Result<bookclerk_integrations::EventResult> {
        Ok(bookclerk_integrations::EventResult::Ack)
    }

    async fn health(
        &self,
    ) -> bookclerk_integrations::Result<bookclerk_integrations::IntegrationHealth> {
        Ok(bookclerk_integrations::IntegrationHealth {
            id: self.instance.clone(),
            enabled: true,
            ok: true,
            detail: None,
        })
    }
}

#[tokio::test]
async fn undoing_an_integration_side_stops_it_and_restores_what_it_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    std::fs::write(files.join("config.toml"), "").unwrap();
    let config = Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    let store = file_store(&files.join("library.db")).await;
    let runtime = live_runtime(&store, &config);
    // The side a spawn registered, which fails to stop, and two it replaced:
    // one restarts, the other refuses and is registered anyway.
    let added = CountingIntegration::new("inst", true);
    runtime
        .integrations
        .write()
        .await
        .register(Arc::clone(&added) as Arc<dyn bookclerk_integrations::Integration>);
    let previous = CountingIntegration::new("inst", false);
    let stubborn = CountingIntegration::new("inst", true);
    crate::deployment::undo_integration_side(
        &runtime,
        "inst",
        crate::deployment::ReplacedIntegrations(vec![
            Arc::clone(&previous) as Arc<dyn bookclerk_integrations::Integration>,
            Arc::clone(&stubborn) as Arc<dyn bookclerk_integrations::Integration>,
        ]),
    )
    .await;
    assert_eq!(added.stops.load(Ordering::SeqCst), 1);
    assert_eq!(previous.starts.load(Ordering::SeqCst), 1);
    assert_eq!(stubborn.starts.load(Ordering::SeqCst), 1);
    let registered = runtime.integrations.write().await.take_instance("inst");
    assert_eq!(registered.len(), 2, "both previous integrations are back");
}

/// A refresh sink that keeps the trait's defaults.
struct DefaultSink;

#[async_trait]
impl crate::RefreshedCredentialSink for DefaultSink {
    async fn refreshed(&self, _account_id: &str, _credentials: Vec<u8>) {}

    fn latest(&self, _account_id: &str) -> Option<Vec<u8>> {
        None
    }
}

#[test]
fn a_sink_ignores_kept_elsewhere_refusals_by_default() {
    let sink: &dyn crate::RefreshedCredentialSink = &DefaultSink;
    sink.kept_elsewhere_refused("kept@example.com");
    assert!(sink.latest("kept@example.com").is_none());
}

#[tokio::test]
async fn a_shared_guest_that_fails_to_start_is_skipped_by_every_registry() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    let install = stage_audible_tree(files);
    let toml = install.join("plugin.toml");
    let mut text = std::fs::read_to_string(&toml).unwrap();
    text.push_str("\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n");
    std::fs::write(&toml, text).unwrap();
    // The guest's executable is not a program.
    let binary = install.join(format!(
        "bookclerk-plugin-source-audible{}",
        std::env::consts::EXE_SUFFIX
    ));
    std::fs::remove_file(&binary).unwrap();
    std::fs::write(&binary, b"not a program").unwrap();
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    let plugin = discover_plugins(&config)
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.manifest.id == "audible")
        .expect("staged audible");
    save_manifest_grant(files, &plugin).await;
    let store = file_store(&files.join("library.db")).await;
    let cp = crate::host_control_plane::open_host_control_plane_with_store(
        &config,
        crate::DatabaseRegistry::default(),
        store,
    )
    .await
    .unwrap();
    assert_eq!(cp.present.len(), 1);
    let services = crate::SessionServices::default();
    let sources = cp.load_sources(&services).await.unwrap();
    assert!(sources.get("audible").is_none());
    let integrations = cp.load_integrations(&services).await.unwrap();
    assert!(integrations.get("audible").is_none());
    assert!(cp.shared.lock().await.is_empty());
}

#[tokio::test]
async fn the_cli_spawns_a_storage_plugin_in_one_family_on_its_own() {
    let _guard = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let files = dir.path();
    std::fs::write(files.join("config.toml"), "").unwrap();
    let mut config =
        Config::load(Some(files.to_path_buf()), Some(files.join("config.toml"))).unwrap();
    config.plugins.isolation = Isolation::Off;
    stage_platform_local_tree(files);
    let store = file_store(&files.join("library.db")).await;
    let cp = crate::host_control_plane::open_host_control_plane_with_store(
        &config,
        crate::DatabaseRegistry::default(),
        store,
    )
    .await
    .unwrap();
    let destinations = cp.load_destinations().await.unwrap();
    assert_eq!(destinations.destinations().len(), 1);
    assert!(cp.shared.lock().await.is_empty(), "nothing to share");
}

#[test]
fn only_a_registry_guest_with_sockets_in_the_integration_family_gets_a_broker() {
    let files = tempfile::tempdir().unwrap();
    let paths = bookclerk_config::Paths::from_files_dir(files.path().to_path_buf());
    let consumer = "\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n";
    for (id, extra) in [
        ("both", format!("{consumer}\n[sockets]\n")),
        ("sockets_only", "\n[sockets]\n".to_owned()),
        ("consumer_only", consumer.to_owned()),
    ] {
        let root = paths.files_dir.join("plugins").join(id);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("guest.sh"), "#!/bin/sh\n").unwrap();
        std::fs::write(
            root.join("plugin.toml"),
            format!(
                "api_version = 3\nid = \"{id}\"\nentrypoints = [\"storage\"]\n\
                 runtime = \"native\"\ncommand = \"./guest.sh\"\n\n\
                 [capabilities.network]\nmode = \"outbound\"\n\
                 tcp = [{{ host = \"abs.example.com\", ports = [443] }}]\n{extra}"
            ),
        )
        .unwrap();
    }
    let config = Config {
        paths: Some(paths),
        ..Config::default()
    };
    let plugins = discover_plugins(&config).unwrap();
    let broker = |id: &str| {
        let plugin = plugins
            .iter()
            .find(|p| p.manifest.id == id)
            .unwrap_or_else(|| panic!("{id} discovered"));
        crate::deployment::deployment_socket_broker(plugin, &config).is_some()
    };
    assert!(broker("both"));
    assert!(!broker("sockets_only"));
    assert!(!broker("consumer_only"));
}

/// Refusing a scope reaches the guest that already runs, and an upgrade
/// nobody was asked about keeps the refusal.
#[tokio::test]
async fn a_refused_scope_respawns_the_guest_and_survives_an_upgrade() {
    let _guard = TEST_LOCK.lock().await;
    let world = open_world(false).await;
    let probe = Probe::new(world.files.clone(), false);
    let pass = || async {
        reconcile_local_deployments(
            &world.store,
            &world.config,
            &world.node_id,
            &packages(&world),
            &probe,
        )
        .await
        .expect("reconcile");
    };
    let manifest = format!(
        "{}\n[[events.consumers]]\ntype = \"book_acquired\"\n\n[[events.consumers]]\ntype = \"progress_updated\"\n",
        fixture_manifest("fxdep", "outbound", false)
    );
    let active = || async {
        load_active_version(&world.store, &world.key)
            .await
            .unwrap()
            .expect("active")
    };
    let actor = ConfigActor::Operator { id: "cli".into() };
    let approve = |grant: PluginGrant, version: &'static str| {
        let (store, actor, key) = (&world.store, &actor, &world.key);
        async move {
            let json = serde_json::to_string(&grant).unwrap();
            bookclerk_control_plane::approve_version_grant(store, actor, key, version, &json)
                .await
                .unwrap();
        }
    };

    publish_manifest(&world, "0.2.0", &manifest, None, crate::Activate::Always).await;
    let version = active().await;
    approve(
        crate::approve_version_request(&version, None, &BTreeSet::new()).unwrap(),
        "0.2.0",
    )
    .await;
    pass().await;
    pass().await;
    assert_eq!(probe.spawns.lock().unwrap().len(), 1);

    let progress: crate::Scope = "activity.progress:read".parse().unwrap();
    let version = active().await;
    let earlier = crate::earlier_version_grant(&world.store, &version)
        .await
        .unwrap();
    let refused =
        crate::approve_version_request(&version, earlier.as_ref(), &[progress.clone()].into())
            .unwrap();
    assert!(!refused.scopes.contains(&progress));
    approve(refused.clone(), "0.2.0").await;
    pass().await;
    assert_eq!(
        probe.spawns.lock().unwrap().len(),
        2,
        "the running guest is replaced"
    );
    assert_eq!(
        probe.spawns.lock().unwrap()[1].grant_revision,
        crate::grant_revision(&refused)
    );
    pass().await;
    assert_eq!(probe.spawns.lock().unwrap().len(), 2, "and only once");

    // The next version has no approval of its own to go by.
    publish_manifest(&world, "0.3.0", &manifest, None, crate::Activate::Always).await;
    let version = active().await;
    assert_eq!(version.version, "0.3.0");
    let earlier = crate::earlier_version_grant(&world.store, &version)
        .await
        .unwrap()
        .expect("the approval of 0.2.0");
    let next = crate::approve_version_request(&version, Some(&earlier), &BTreeSet::new()).unwrap();
    assert!(next.refused_scopes.contains(&progress));
    assert!(!next.scopes.contains(&progress));
    let afresh = crate::approve_version_request(&version, None, &BTreeSet::new()).unwrap();
    assert!(afresh.scopes.contains(&progress));
}

/// Approving an installed version again, or the version after it, keeps the
/// operator's network answers; only starting afresh takes the request as is.
#[tokio::test]
async fn a_version_approved_again_keeps_denied_destinations() {
    let world = open_world(false).await;
    let manifest = fixture_manifest("fxdep", "outbound", false).replace(
        "mode = \"outbound\"\n",
        "mode = \"outbound\"\ntcp = [{ host = \"db.example\", ports = [5432] }, \
         { host = \"ads.example\", ports = [443] }]\n",
    );
    publish_manifest(&world, "0.2.0", &manifest, None, crate::Activate::Always).await;
    let version = load_active_version(&world.store, &world.key)
        .await
        .unwrap()
        .expect("active");
    let approve = |earlier: Option<&PluginGrant>| {
        crate::approve_version_request(&version, earlier, &BTreeSet::new()).unwrap()
    };
    let hosts = |grant: &PluginGrant| -> Vec<String> {
        grant.tcp.iter().map(|tcp| tcp.host.clone()).collect()
    };
    let request = approve(None);
    assert_eq!(hosts(&request), ["ads.example", "db.example"]);

    let mut draft = request.clone();
    draft.tcp.retain(|tcp| tcp.host != "ads.example");
    draft.tcp.insert(crate::TcpGrant {
        host: "mirror.example".into(),
        ports: vec![5432],
    });
    let answered = crate::validate_approved_grant(&draft, &request).unwrap();
    let once = approve(Some(&answered));
    for grant in [&once, &approve(Some(&once))] {
        assert_eq!(hosts(grant), ["db.example", "mirror.example"]);
        assert_eq!(grant.operator_denied_tcp, answered.operator_denied_tcp);
    }

    draft.network_mode = "deny".into();
    let offline = crate::validate_approved_grant(&draft, &request).unwrap();
    assert_eq!(approve(Some(&offline)).network_mode, "deny");
    assert_eq!(hosts(&approve(None)), hosts(&request));
}
