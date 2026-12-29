//! Reconcile plugin deployments onto this node.
//!
//! The loop selects `plugin_deployments` for the local [`NodeId`] only. Other
//! nodes are not installed and do not receive observation writes. A row whose
//! desired state is `absent` retires the running guest and records `retired`;
//! a `present` row is installed, spawned, and health-checked. Startup does not
//! download plugins: a missing ledger row is installed only when the caller
//! supplies a local package. A plugin already discovered on disk is left in
//! place.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_config::Config;
use bookclerk_control_plane::{
    bounded_observation_detail, current_process_incarnation, default_instance_for_key,
    list_deployments_for_node, load_active_version, load_instance_config, load_observation,
    load_plugin_instance, resolve_instance_bindings, stale_against_pin, upsert_observation,
    ConfigActor, DeploymentObservation, DeploymentStatus, PluginVersion,
};
use bookclerk_library::{LibraryError, LibraryStore};
use bookclerk_plugin_catalog::{InstallLedger, Installer, PluginKey};
use bookclerk_plugin_sdk::ExtensibleConfig;
use chrono::Utc;

use crate::consent::PluginGrantStore;
use crate::instance_bindings::binding_grant_flags;
use crate::webhook_request::WebhookRefusal;
use crate::Result;

/// Local archive the reconciler may install when the ledger has no row.
#[derive(Debug, Clone)]
pub struct LocalPackage {
    /// Archive path (`tar.gz` or `zip`).
    pub archive: PathBuf,
    /// Install-grade package manifest for `archive`.
    pub manifest: bookclerk_plugin_catalog::BookclerkPackageManifest,
}

/// Operator-placed archives keyed by canonical plugin key.
///
/// A key that two packages both resolve to is removed from the map and
/// recorded in [`Self::is_conflicted`]. Neither package is installed.
#[derive(Clone, Default)]
pub struct AuthorizedLocalPackages {
    /// Archives that resolved to exactly one canonical key.
    packages: HashMap<String, LocalPackage>,
    /// Keys that two archives both claimed. Neither archive is kept.
    conflicted: BTreeSet<String>,
}

impl std::fmt::Debug for AuthorizedLocalPackages {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthorizedLocalPackages")
            .field("packages", &self.packages.keys().collect::<Vec<_>>())
            .field("conflicted", &self.conflicted)
            .finish()
    }
}

impl AuthorizedLocalPackages {
    /// Package for `key`, when exactly one authorized archive resolved to it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&LocalPackage> {
        self.packages.get(key)
    }

    /// True when two archives resolved to `key` and neither was kept.
    #[must_use]
    pub fn is_conflicted(&self, key: &str) -> bool {
        self.conflicted.contains(key)
    }

    /// True when no archive was loaded and no key collided.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty() && self.conflicted.is_empty()
    }

    /// Canonical keys that have exactly one package.
    pub fn keys(&self) -> std::collections::hash_map::Keys<'_, String, LocalPackage> {
        self.packages.keys()
    }

    /// Inserts `package` under `key`, clearing a previous conflict on that key.
    pub fn insert(&mut self, key: String, package: LocalPackage) {
        self.conflicted.remove(&key);
        self.packages.insert(key, package);
    }
}

/// Directory under the files dir that holds operator-placed package archives.
pub const AUTHORIZED_PACKAGE_DIR: &str = "plugin-packages";

/// Spawn request after config resolution.
#[derive(Debug, Clone)]
pub struct DeploymentSpawn {
    /// Instance this deployment runs. Not derived from the plugin key.
    pub plugin_instance_id: String,
    /// Canonical plugin key.
    pub plugin_key: String,
    /// Installed tree, when discovery or install produced one.
    pub plugin_root: Option<PathBuf>,
    /// Granted `CONFIG` payload.
    pub config: ExtensibleConfig,
    /// Granted `SECRETS` payload.
    pub secrets: ExtensibleConfig,
    /// Document revision the spawn applies.
    pub config_revision: i64,
    /// Installed version the tree was materialized from; `None` for a
    /// host-local tree.
    pub installed: Option<Arc<PluginVersion>>,
    /// [`crate::grant_revision`] of the approval the guest starts under. The
    /// reconciler replaces a guest whose approval has changed since.
    pub grant_revision: String,
    /// Names of the `[[webhooks]]` rows that approval lets the plugin
    /// receive; the public route serves no others.
    pub webhooks: BTreeSet<String>,
}

impl DeploymentSpawn {
    /// The `[[webhooks]]` rows of `manifest` the approval covers.
    fn approved_webhooks(
        &self,
        manifest: &bookclerk_plugin_manifest::PluginManifest,
    ) -> Vec<bookclerk_plugin_manifest::WebhookManifest> {
        manifest
            .webhooks
            .iter()
            .filter(|row| self.webhooks.contains(&row.name))
            .cloned()
            .collect()
    }

    /// The installed version to run, or `None` for a host-local tree.
    fn installed_version(&self) -> Option<String> {
        self.installed
            .as_ref()
            .map(|version| version.version.clone())
    }
}

/// Result of spawn plus the health RPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnHealth {
    /// Health succeeded.
    Healthy,
    /// The guest did not start. No config revision was applied.
    SpawnFailed {
        /// Bounded later by the observation writer.
        detail: String,
    },
    /// The guest started and health failed. The install tree stays.
    HealthFailed {
        /// Bounded later by the observation writer.
        detail: String,
    },
}

/// Install health and spawn for one deployment row.
#[async_trait]
pub trait DeploymentRuntime: Send + Sync {
    /// Spawn the guest and run health. Health is the deployment observation;
    /// there is no pre-commit gate and nothing to roll back.
    async fn spawn_and_health(&self, request: &DeploymentSpawn) -> SpawnHealth;

    /// True when the guest spawned for `plugin_instance_id` is still running.
    ///
    /// The default is true so a runtime that does not track processes keeps
    /// the healthy-observation skip. [`LiveDeploymentRuntime`] checks the
    /// session.
    async fn guest_still_running(&self, plugin_instance_id: &str) -> bool {
        let _ = plugin_instance_id;
        true
    }

    /// Tree the running guest for `plugin_instance_id` was spawned from.
    ///
    /// `None` (the default) means unknown and never forces a respawn.
    async fn guest_root(&self, plugin_instance_id: &str) -> Option<PathBuf> {
        let _ = plugin_instance_id;
        None
    }

    /// [`crate::grant_revision`] of the approval the running guest for
    /// `plugin_instance_id` was started under.
    ///
    /// `None` (the default) means unknown and never forces a respawn.
    async fn guest_grant_revision(&self, plugin_instance_id: &str) -> Option<String> {
        let _ = plugin_instance_id;
        None
    }

    /// Stops a guest this process is running for `plugin_instance_id`.
    ///
    /// Used when a storefront is disabled. The default does nothing so a
    /// runtime that does not track processes still compiles. The deployment
    /// row is left in place so a later enable can start it again.
    async fn retire_instance(&self, plugin_instance_id: &str) {
        let _ = plugin_instance_id;
    }

    /// Instance ids this process is still tracking.
    ///
    /// The default is empty. [`LiveDeploymentRuntime`] returns the guest map
    /// so a deployment row that disappeared can be retired.
    async fn tracked_instance_ids(&self) -> Vec<String> {
        Vec::new()
    }
}

/// One discovery pass shared by every deployment that still needs install or spawn.
///
/// Idle healthy deployments never call [`SharedPlugins::root`].
struct SharedPlugins<'a> {
    /// Live config whose plugin directories are hashed at most once.
    config: &'a Config,
    /// `None` until the first deployment on this tick needs a root.
    cached: std::sync::Mutex<Option<Vec<crate::DiscoveredPlugin>>>,
    /// Installed version and approved grant already read on this pass, by plugin key.
    catalog_versions: BTreeMap<String, (String, String)>,
    /// Package version per installed root, parsed at most once per tick.
    versions: std::sync::Mutex<HashMap<PathBuf, String>>,
}

impl<'a> SharedPlugins<'a> {
    /// Discovery cache for one reconcile tick.
    fn new(config: &'a Config) -> Self {
        Self {
            config,
            cached: std::sync::Mutex::new(None),
            catalog_versions: BTreeMap::new(),
            versions: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Reads the active version for reconciliation and records the authority
    /// that gives deployed instances their event membership.
    async fn active_version(
        &mut self,
        store: &LibraryStore,
        key: &str,
    ) -> bookclerk_library::Result<Option<PluginVersion>> {
        let version = load_active_version(store, key).await?;
        if let Some(active) = &version {
            self.catalog_versions.insert(
                key.to_owned(),
                (active.version.clone(), active.grant_json.clone()),
            );
        } else {
            self.catalog_versions.remove(key);
        }
        Ok(version)
    }

    /// Semver `version` of the manifest installed at `root`.
    ///
    /// # Panics
    ///
    /// Panics when the version cache lock is poisoned.
    fn installed_version(&self, root: &Path) -> std::result::Result<String, String> {
        if let Some(version) = self
            .versions
            .lock()
            .expect("installed version cache")
            .get(root)
        {
            return Ok(version.clone());
        }
        let version = installed_manifest(root)?
            .package_version()
            .map_err(|err| err.to_string())?;
        self.versions
            .lock()
            .expect("installed version cache")
            .insert(root.to_path_buf(), version.clone());
        Ok(version)
    }

    /// Install directory for `canonical`, hashing plugin trees only on the first call.
    ///
    /// # Panics
    ///
    /// Panics when the discovery cache lock is poisoned.
    fn root(&self, canonical: &str) -> Option<PathBuf> {
        self.plugin(canonical).map(|plugin| plugin.root)
    }

    /// The discovered plugin for `canonical`, if this node has its tree.
    fn plugin(&self, canonical: &str) -> Option<crate::DiscoveredPlugin> {
        let mut cached = self.cached.lock().expect("shared plugin discovery");
        if cached.is_none() {
            *cached = Some(crate::discover_plugins(self.config).unwrap_or_default());
        }
        cached.as_ref().and_then(|plugins| {
            plugins
                .iter()
                .find(|plugin| plugin.plugin_key().canonical() == canonical)
                .cloned()
        })
    }
}

/// Reconciles every present deployment for `node_id`.
///
/// # Errors
///
/// Returns an error when the deployment list cannot be read. A single row's
/// install, spawn, or observation failure is stored on that row and does not
/// stop the others.
pub async fn reconcile_local_deployments(
    store: &LibraryStore,
    config: &Config,
    node_id: &str,
    packages: &AuthorizedLocalPackages,
    runtime: &dyn DeploymentRuntime,
) -> Result<()> {
    reconcile_deployment_catalog(store, config, node_id, packages, runtime).await?;
    Ok(())
}

/// Membership inputs observed while reconciling this node. Comparing two
/// snapshots requires no second database or filesystem discovery pass.
#[derive(Debug, PartialEq, Eq)]
pub struct DeploymentCatalogSnapshot {
    /// Desired instances, including dormant subscribers.
    present: BTreeSet<String>,
    /// Instances whose guest is registered at the end of the pass.
    running: BTreeSet<String>,
    /// Active installed versions and their current approved grants.
    versions: BTreeMap<String, (String, String)>,
}

/// Reconciles deployments and returns the inputs that determine event membership.
///
/// # Errors
///
/// Returns the same deployment read errors as [`reconcile_local_deployments`].
pub async fn reconcile_deployment_catalog(
    store: &LibraryStore,
    config: &Config,
    node_id: &str,
    packages: &AuthorizedLocalPackages,
    runtime: &dyn DeploymentRuntime,
) -> Result<DeploymentCatalogSnapshot> {
    let rows = list_deployments_for_node(store, node_id)
        .await
        .map_err(library_err)?;
    let (deployments, absent): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|deployment| deployment.desired.runs());
    let present: std::collections::BTreeSet<String> = deployments
        .iter()
        .map(|deployment| deployment.plugin_instance_id.as_str().to_string())
        .collect();
    let incarnation = current_process_incarnation().to_string();
    let tracked = runtime.tracked_instance_ids().await;
    for deployment in absent {
        let instance_id = deployment.plugin_instance_id.as_str();
        let was_tracked = tracked.iter().any(|id| id == instance_id);
        if was_tracked {
            runtime.retire_instance(instance_id).await;
        }
        let already_retired = load_observation(store, &deployment.deployment_id, node_id)
            .await
            .map_err(library_err)?
            .is_some_and(|existing| existing.status == DeploymentStatus::Retired);
        if was_tracked || !already_retired {
            record_observation(
                store,
                &deployment.deployment_id,
                node_id,
                &incarnation,
                DeploymentStatus::Retired,
                "desired absent",
                None,
            )
            .await;
        }
    }
    let mut discovered = SharedPlugins::new(config);
    for deployment in deployments {
        if let Err(err) = reconcile_one(
            store,
            config,
            node_id,
            &deployment,
            packages,
            runtime,
            &mut discovered,
        )
        .await
        {
            tracing::warn!(
                deployment_id = %deployment.deployment_id,
                error = %err,
                "deployment reconcile failed before an observation write"
            );
        }
    }
    let mut running = BTreeSet::new();
    for instance_id in runtime.tracked_instance_ids().await {
        if present.contains(&instance_id) {
            running.insert(instance_id);
        } else {
            runtime.retire_instance(&instance_id).await;
        }
    }
    sweep_unreferenced_versions(store, config, &present).await;
    Ok(DeploymentCatalogSnapshot {
        present,
        running,
        versions: discovered.catalog_versions,
    })
}

/// Removes cached version digests no present deployment on this node
/// still runs, no installed theme needs and no owner approval still covers
/// (after [`crate::VERSION_CACHE_GRACE`]). A digest list that cannot be
/// read sweeps nothing.
async fn sweep_unreferenced_versions(
    store: &LibraryStore,
    config: &Config,
    present: &std::collections::BTreeSet<String>,
) {
    let files_dir = config.paths().files_dir.clone();
    if !crate::version_cache_root(&files_dir).is_dir() {
        return;
    }
    // Owner trees have no local deployment row; the operator's approvals
    // keep them while they are consented.
    let mut keep = match bookclerk_control_plane::approved_remote_payload_digests(store).await {
        Ok(digests) => digests,
        Err(err) => {
            tracing::warn!(error = %err, "owner approvals unreadable; skipping the version cache sweep");
            return;
        }
    };
    match crate::themes::installed_theme_digests(store).await {
        Ok(digests) => keep.extend(digests),
        Err(err) => {
            tracing::warn!(error = %err, "installed themes unreadable; skipping the version cache sweep");
            return;
        }
    }
    for instance_id in present {
        let Ok(id) = bookclerk_control_plane::PluginInstanceId::parse(instance_id) else {
            continue;
        };
        let Ok(Some(instance)) = load_plugin_instance(store, &id).await else {
            continue;
        };
        if let Ok(Some(version)) = load_active_version(store, &instance.plugin_key).await {
            if let Ok(artifact) = crate::host_artifact(&version) {
                keep.insert(artifact.payload_root_sha256.clone());
            }
        }
    }
    let swept = bookclerk_config::task::spawn_blocking(move || {
        crate::sweep_version_cache(&files_dir, &keep, crate::VERSION_CACHE_GRACE)
    })
    .await;
    match swept {
        Ok(Ok(0)) => {}
        Ok(Ok(removed)) => tracing::info!(removed, "swept unreferenced version cache entries"),
        Ok(Err(err)) => tracing::warn!(error = %err, "version cache sweep failed"),
        Err(err) => tracing::warn!(error = %err, "version cache sweep task failed"),
    }
}

/// A boxed [`record_observation`] write, as [`reconcile_one`]'s `note`
/// returns it so the caller's poll frame holds only a pointer.
type ObservationWrite<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;

/// Installs or spawns one deployment and records the observation.
async fn reconcile_one(
    store: &LibraryStore,
    config: &Config,
    node_id: &str,
    deployment: &bookclerk_control_plane::PluginDeployment,
    packages: &AuthorizedLocalPackages,
    runtime: &dyn DeploymentRuntime,
    discovered: &mut SharedPlugins<'_>,
) -> Result<()> {
    let incarnation = current_process_incarnation().to_string();
    let deployment_id = deployment.deployment_id.clone();
    // Boxed in the closure's own frame: an unboxed future would put a whole
    // `record_observation` state machine in this function's poll frame for
    // every `note(..).await` site below, and unoptimized builds give each
    // site its own slot (over 200 KiB in all, enough to overflow the 1 MiB
    // main-thread stack of a debug daemon on Windows).
    let note = |status, detail: String, revision| -> ObservationWrite<'_> {
        let deployment_id = deployment_id.clone();
        let incarnation = incarnation.clone();
        let node_id = node_id.to_string();
        Box::pin(async move {
            record_observation(
                store,
                &deployment_id,
                &node_id,
                &incarnation,
                status,
                &detail,
                revision,
            )
            .await;
        })
    };

    let Some(instance) = load_plugin_instance(store, &deployment.plugin_instance_id)
        .await
        .map_err(library_err)?
    else {
        note(
            DeploymentStatus::Error,
            "plugin instance is missing".into(),
            None,
        )
        .await;
        return Ok(());
    };

    let plugin_key = match PluginKey::parse(&instance.plugin_key) {
        Ok(key) => key,
        Err(err) => {
            note(DeploymentStatus::Error, err.to_string(), None).await;
            return Ok(());
        }
    };
    if packages.is_conflicted(plugin_key.canonical()) {
        note(
            DeploymentStatus::Error,
            format!(
                "two authorized packages resolve to `{}`",
                plugin_key.canonical()
            ),
            None,
        )
        .await;
        return Ok(());
    }
    let files_dir = config.paths().files_dir.clone();

    let existing = load_observation(store, &deployment.deployment_id, node_id)
        .await
        .map_err(library_err)?;
    // The active installed version names what runs; a host-local tree (a
    // platform guest, a development tree) is used only for a plugin with no
    // library install.
    let backing_off = existing
        .as_ref()
        .is_some_and(|existing| error_backoff_active(existing, &incarnation));
    let mut active = match discovered.active_version(store, &instance.plugin_key).await {
        Ok(active) => active,
        Err(err) => {
            if !backing_off {
                note(DeploymentStatus::Error, err.to_string(), None).await;
            }
            return Ok(());
        }
    };
    // A failed guest can still be a dormant subscriber. Observe its active
    // authority during spawn backoff as well, so a lost wake cannot strand it.
    if backing_off {
        return Ok(());
    }

    let mut local_root = None;
    if active.is_none() {
        let ledger = InstallLedger::load(&files_dir)
            .map_err(|err| crate::PluginError::message(err.to_string()))?;
        let in_ledger = ledger.get(&plugin_key).is_some();
        let mut root = installed_root(&files_dir, &plugin_key);
        if root.is_none() {
            root = discovered.root(plugin_key.canonical());
        }
        if !in_ledger && root.is_none() {
            let Some(package) = packages.get(&instance.plugin_key) else {
                note(DeploymentStatus::Error, "not installed".into(), None).await;
                return Ok(());
            };
            // An operator-placed package becomes a library install from this
            // node; every node placed on it then materializes the same
            // digest. The consent the operator approved for the key rides on
            // the installed version.
            let grant = PluginGrantStore::load(&files_dir)?
                .get_by_plugin_key(&instance.plugin_key)
                .cloned();
            let request = crate::VersionRequest {
                plugin_key: instance.plugin_key.clone(),
                package: package.manifest.clone(),
                archive: Some(package.archive.clone()),
                target: None,
                coordinate: String::new(),
                offline: true,
                publisher_verified: false,
                grant,
                activate: crate::Activate::IfNone,
            };
            if let Err(err) = crate::add_package_version(
                store,
                &ConfigActor::Bootstrap,
                &files_dir,
                node_id,
                request,
            )
            .await
            {
                note(DeploymentStatus::Error, err.to_string(), None).await;
                return Ok(());
            }
            active = match discovered.active_version(store, &instance.plugin_key).await {
                Ok(active) => active,
                Err(err) => {
                    note(DeploymentStatus::Error, err.to_string(), None).await;
                    return Ok(());
                }
            };
        } else {
            local_root = root;
        }
    }

    let document_revision = match load_instance_config(store, &instance.id).await {
        Ok(document) => document.revision,
        Err(err) => {
            note(DeploymentStatus::Error, err.to_string(), None).await;
            return Ok(());
        }
    };
    // Whether the guest that runs is the one this pass would start.
    let up_to_date = async |root: &Path, grant: &crate::PluginGrant| {
        let instance_id = deployment.plugin_instance_id.as_str();
        existing.as_ref().is_some_and(|existing| {
            existing.status == DeploymentStatus::Healthy
                && existing.incarnation == incarnation
                && existing.applied_config_revision == Some(document_revision)
        }) && runtime.guest_still_running(instance_id).await
            // A newly activated version changes the tree; the guest is
            // respawned from the new digest.
            && runtime
                .guest_root(instance_id)
                .await
                .is_none_or(|running| running == root)
            // So does a changed approval: a running guest keeps the one it
            // started under, and an installed version's has no watcher.
            && runtime
                .guest_grant_revision(instance_id)
                .await
                .is_none_or(|running| running == crate::consent::grant_revision(grant))
    };

    let (grant, root, installed) = if let Some(version) = active {
        let grant = match crate::version_grant(&version) {
            Ok(grant) => grant,
            Err(err) => {
                note(DeploymentStatus::Error, err.to_string(), None).await;
                return Ok(());
            }
        };
        // The tree is hashed, and replaced when it changed, only before a
        // guest starts from it: not on every pass, and not under a guest
        // that runs from it.
        let cached = crate::host_artifact(&version).and_then(|artifact| {
            crate::version_cache_path(&files_dir, &artifact.payload_root_sha256)
        });
        if let Ok(cached) = cached {
            if cached.join("plugin.toml").is_file() && up_to_date(&cached, &grant).await {
                return Ok(());
            }
        }
        let root = match crate::materialize_version(store, &files_dir, &version).await {
            Ok(root) => root,
            Err(err) => {
                note(DeploymentStatus::Error, err.to_string(), None).await;
                return Ok(());
            }
        };
        (grant, root, Some(Arc::new(version)))
    } else {
        let Some(root) = local_root else {
            note(DeploymentStatus::Error, "not installed".into(), None).await;
            return Ok(());
        };
        let grants = PluginGrantStore::load(&files_dir)?;
        let grant = match grants.get_by_plugin_key(&instance.plugin_key).cloned() {
            Some(grant) => Some(grant),
            // A verified platform guest grants itself (the rule enrollment
            // used to deploy it `present`); persist that grant before the
            // first spawn instead of refusing for want of it.
            // `ensure_platform_grant` refuses anything but a verified
            // platform artifact inside the installer envelope.
            None => discovered
                .plugin(plugin_key.canonical())
                .and_then(|plugin| crate::consent::ensure_platform_grant(&files_dir, &plugin).ok()),
        };
        let Some(grant) = grant else {
            note(
                DeploymentStatus::Error,
                "plugin grant is missing; deployment was not spawned".into(),
                None,
            )
            .await;
            return Ok(());
        };
        // Cheap checks first. A host-local package older than the pinned
        // schema version is not spawned (its documents may already carry the
        // newer shape). An installed plugin's pin is its active version.
        let local_version = match discovered.installed_version(&root) {
            Ok(version) => version,
            Err(err) => {
                note(DeploymentStatus::Error, err, None).await;
                return Ok(());
            }
        };
        match stale_against_pin(store, plugin_key.canonical(), &local_version).await {
            Ok(None) => {}
            Ok(Some(pinned)) => {
                let instance_id = deployment.plugin_instance_id.as_str();
                if runtime
                    .tracked_instance_ids()
                    .await
                    .iter()
                    .any(|id| id == instance_id)
                {
                    runtime.retire_instance(instance_id).await;
                }
                note(
                    DeploymentStatus::Error,
                    format!(
                        "installed version {local_version} is older than {} pinned by node {}; not spawned",
                        pinned.package_version, pinned.recorded_by_node
                    ),
                    None,
                )
                .await;
                return Ok(());
            }
            Err(err) => {
                note(DeploymentStatus::Error, err.to_string(), None).await;
                return Ok(());
            }
        }
        (grant, root, None)
    };
    if up_to_date(&root, &grant).await {
        return Ok(());
    }
    // The installed manifest's `[[settings]]` is the schema this spawn
    // validates against; keys the operator wrote under an older manifest
    // are dropped and logged by the resolver.
    let schema = match installed_settings_schema(&root) {
        Ok(schema) => schema,
        Err(err) => {
            note(DeploymentStatus::Error, err, None).await;
            return Ok(());
        }
    };
    // A version that needs a scope nobody approved is not started, and the
    // guest that runs meanwhile is left alone.
    if let Ok(manifest) = installed_manifest(&root) {
        let requested = crate::consent::consent_request(&manifest, &plugin_key);
        if let Err(err) = crate::consent::require_scopes(&manifest.id, &grant.scopes, &requested) {
            note(DeploymentStatus::Error, err.to_string(), None).await;
            return Ok(());
        }
    }
    let mut request = match resolve_spawn(store, &instance, &grant, &schema).await {
        Ok(request) => request,
        Err(err) => {
            note(DeploymentStatus::Error, err, None).await;
            return Ok(());
        }
    };
    note(DeploymentStatus::Materialized, String::new(), None).await;
    // The ceilings this guest's jail will enforce; the heartbeat sums them
    // into the node's reservations.
    let reservation = installed_manifest(&root).ok().map(|manifest| {
        crate::jail::guest_reservation(&manifest, Some(&grant), &config.plugins.jail)
    });
    request.plugin_root = Some(root);
    request.installed = installed;
    note(
        DeploymentStatus::Running,
        String::new(),
        Some(request.config_revision),
    )
    .await;
    match runtime.spawn_and_health(&request).await {
        SpawnHealth::Healthy => {
            note(
                DeploymentStatus::Healthy,
                String::new(),
                Some(request.config_revision),
            )
            .await;
            if let Err(err) = bookclerk_control_plane::record_deployment_reservation(
                store,
                &deployment.deployment_id,
                node_id,
                reservation
                    .unwrap_or_else(bookclerk_control_plane::GuestReservation::default_guest),
            )
            .await
            {
                tracing::warn!(error = %err, "deployment reservation write failed");
            }
        }
        SpawnHealth::SpawnFailed { detail } => {
            log_start_failure(&plugin_key, &detail, existing.as_ref(), &incarnation);
            note(DeploymentStatus::Error, detail, None).await;
        }
        SpawnHealth::HealthFailed { detail } => {
            log_start_failure(&plugin_key, &detail, existing.as_ref(), &incarnation);
            note(
                DeploymentStatus::Error,
                detail,
                Some(request.config_revision),
            )
            .await;
        }
    }
    Ok(())
}

/// Resolves `CONFIG` / `SECRETS` for `instance` against `schema` into a spawn request.
async fn resolve_spawn(
    store: &LibraryStore,
    instance: &bookclerk_control_plane::PluginInstance,
    grant: &crate::PluginGrant,
    schema: &bookclerk_plugin_abi::SettingsSchema,
) -> std::result::Result<DeploymentSpawn, String> {
    let flags = binding_grant_flags(grant);
    let bindings = resolve_instance_bindings(store, &instance.id, &flags, schema)
        .await
        .map_err(|err| err.to_string())?;
    if !bindings.dropped_keys.is_empty() {
        tracing::warn!(
            plugin_key = %instance.plugin_key,
            plugin_instance_id = %instance.id,
            dropped = ?bindings.dropped_keys,
            "instance document keys not declared by the installed manifest were dropped"
        );
    }
    Ok(DeploymentSpawn {
        plugin_instance_id: instance.id.to_string(),
        plugin_key: instance.plugin_key.clone(),
        plugin_root: None,
        config: bindings.config,
        secrets: bindings.secrets,
        config_revision: bindings.config_revision,
        installed: None,
        grant_revision: crate::consent::grant_revision(grant),
        webhooks: crate::consent::granted_webhook_names(grant),
    })
}

/// The manifest installed at `root`.
fn installed_manifest(
    root: &Path,
) -> std::result::Result<bookclerk_plugin_manifest::PluginManifest, String> {
    let text = std::fs::read_to_string(root.join("plugin.toml"))
        .map_err(|err| format!("read plugin.toml: {err}"))?;
    bookclerk_plugin_manifest::parse(&text).map_err(|err| format!("plugin.toml: {err}"))
}

/// `[[settings]]` of the manifest installed at `root`.
fn installed_settings_schema(
    root: &Path,
) -> std::result::Result<bookclerk_plugin_abi::SettingsSchema, String> {
    installed_manifest(root).map(|manifest| manifest.settings_schema())
}

/// Whether to skip a respawn because this process saw the deployment fail
/// less than 30 seconds ago.
///
/// An error left by an earlier process does not count: a daemon that stops
/// during a pass records one for every guest it no longer starts, and the
/// next process would leave those plugins down although nothing is wrong
/// with them.
///
/// # Arguments
///
/// * `existing` - The node's stored observation of the deployment.
/// * `incarnation` - This process's incarnation id.
fn error_backoff_active(existing: &DeploymentObservation, incarnation: &str) -> bool {
    if existing.status != DeploymentStatus::Error || existing.incarnation != incarnation {
        return false;
    }
    let Ok(observed) = chrono::DateTime::parse_from_rfc3339(&existing.observed_at) else {
        return false;
    };
    Utc::now().signed_duration_since(observed.with_timezone(&Utc)) < chrono::TimeDelta::seconds(30)
}

/// `plugins/<fs-id>` after a committed install.
fn installed_root(files_dir: &Path, plugin_key: &PluginKey) -> Option<PathBuf> {
    let root = files_dir.join("plugins").join(plugin_key.fs_id());
    root.is_dir().then_some(root)
}

/// Upserts this node's observation. A failed write is retried next tick.
async fn record_observation(
    store: &LibraryStore,
    deployment_id: &str,
    node_id: &str,
    incarnation: &str,
    status: DeploymentStatus,
    detail: &str,
    applied_config_revision: Option<i64>,
) {
    let detail = if status == DeploymentStatus::Healthy {
        String::new()
    } else {
        bounded_observation_detail(&bookclerk_config::redact_str(detail))
    };
    let observation = DeploymentObservation {
        deployment_id: deployment_id.to_string(),
        node_id: node_id.to_string(),
        incarnation: incarnation.to_string(),
        status,
        detail,
        applied_config_revision,
        observed_at: Utc::now().to_rfc3339(),
    };
    if let Err(err) = upsert_observation(store, &observation).await {
        tracing::warn!(
            deployment_id,
            error = %err,
            "deployment observation upsert failed; retrying next tick"
        );
    }
}

/// Logs why a guest did not start, once: the same failure is stored again on
/// every retry, and a plugin that never starts would fill the log.
///
/// # Arguments
///
/// * `plugin_key` - The plugin that did not start.
/// * `detail` - Why, as the observation records it.
/// * `existing` - The node's observation from before this attempt.
/// * `incarnation` - This process's incarnation id.
fn log_start_failure(
    plugin_key: &PluginKey,
    detail: &str,
    existing: Option<&DeploymentObservation>,
    incarnation: &str,
) {
    let detail = bounded_observation_detail(&bookclerk_config::redact_str(detail));
    let known = existing.is_some_and(|existing| {
        existing.status == DeploymentStatus::Error
            && existing.incarnation == incarnation
            && existing.detail == detail
    });
    if !known {
        tracing::warn!(plugin = plugin_key.canonical(), %detail, "plugin did not start");
    }
}

/// Maps a library error onto the host error type.
fn library_err(err: LibraryError) -> crate::PluginError {
    crate::PluginError::message(err.to_string())
}

/// Guest this process spawned for one instance, kept alive across registry
/// replacement when two instances share a plugin key.
struct TrackedGuest {
    /// Process this deployment runs; its liveness is the skip check.
    process: GuestProcess,
    /// Tree the guest was spawned from.
    root: Option<PathBuf>,
    /// Approval the guest was started under ([`crate::grant_revision`]).
    grant_revision: String,
    /// Installed version the guest runs; `None` for a host-local tree.
    version: Option<String>,
    /// `CONFIG` passed to `open`.
    config: ExtensibleConfig,
    /// `SECRETS` passed to `open`; the public webhook route reads a row's
    /// signing secret from it.
    secrets: ExtensibleConfig,
    /// The manifest's `[[webhooks]]` rows, which the public route checks
    /// requests against.
    webhooks: Arc<Vec<bookclerk_plugin_manifest::WebhookManifest>>,
}

/// How a tracked deployment's guest process is held.
enum GuestProcess {
    /// One session started by the reconciler that runs until retired.
    Resident(Arc<crate::PluginSession>),
    /// A proxy that starts the guest on demand and stops it when idle.
    OnDemand(Arc<dyn crate::OnDemandStatus>),
}

impl GuestProcess {
    /// True while the deployment needs no respawn: a resident guest is
    /// still running, or an on-demand proxy has not been retired (it starts
    /// its own guest on the next call).
    fn deployed(&self) -> bool {
        match self {
            Self::Resident(session) => session.guest_running(),
            Self::OnDemand(proxy) => !proxy.is_retired(),
        }
    }

    /// Native guest pid, when a guest is running.
    fn guest_pid(&self) -> Option<u32> {
        match self {
            Self::Resident(session) => session.guest_pid(),
            Self::OnDemand(proxy) => proxy.guest_pid(),
        }
    }

    /// Ends a process the deployment no longer tracks.
    ///
    /// A resident session stops once the registries drop it. An on-demand
    /// proxy is retired, because a job may still hold it in a registry
    /// snapshot and would otherwise start the removed deployment again.
    async fn retire(&self) {
        match self {
            Self::Resident(_) => {}
            Self::OnDemand(proxy) => proxy.retire().await,
        }
    }
}

/// Production runtime: spawn through the existing host adapters and register
/// the session on the live registry.
pub struct LiveDeploymentRuntime {
    /// Live daemon config.
    pub config: Arc<tokio::sync::RwLock<Config>>,
    /// Open library, used for instance bindings.
    pub store: Arc<tokio::sync::RwLock<LibraryStore>>,
    /// Storefront sessions the reconciler owns.
    pub sources: Arc<tokio::sync::RwLock<bookclerk_source::SourceRegistry>>,
    /// Integration sessions the reconciler owns.
    pub integrations: Arc<tokio::sync::RwLock<bookclerk_integrations::IntegrationRegistry>>,
    /// Destination sessions the reconciler owns.
    pub destinations: Arc<tokio::sync::RwLock<crate::DestinationRegistry>>,
    /// The node's model router over [`Self::integrations`]: behind every
    /// granted `AI` binding, and what the host's own features run models
    /// through.
    pub ai: Arc<bookclerk_integrations::AiRouter>,
    /// Sessions keyed by plugin instance id.
    guests: std::sync::Mutex<HashMap<String, TrackedGuest>>,
    /// Lifecycle context for integrations this process starts.
    integration_context: std::sync::Mutex<bookclerk_integrations::IntegrationContext>,
    /// Serializes reconcile passes: the periodic tick and an on-demand pass
    /// after a config reload must not install or spawn the same deployment
    /// twice.
    reconcile_lock: tokio::sync::Mutex<()>,
    /// Idle time after which an on-demand integration's guest is stopped.
    on_demand_idle: std::time::Duration,
    /// Idle time after which an on-demand storefront's guest is stopped.
    storefront_idle: std::time::Duration,
    /// Idle time after which an on-demand storage guest is stopped.
    storage_idle: std::time::Duration,
    /// What the daemon supplies to run the library's ingress; `None` never
    /// spawns an ingress plugin.
    ingress_host: std::sync::Mutex<Option<Arc<dyn crate::IngressHost>>>,
    /// Running ingress guests keyed by plugin instance id (at most one while
    /// the settings are consistent).
    ingress: std::sync::Mutex<HashMap<String, Arc<crate::ingress::IngressGuest>>>,
    /// How often a running ingress is asked whether it is serving.
    ingress_health_interval: std::time::Duration,
    /// What installs model plugins' models on this node; `None` installs
    /// none and starts no download.
    model_delivery: std::sync::Mutex<Option<crate::ModelDelivery>>,
    /// The database plugin that keeps plugins' own databases; `None` hands
    /// no guest a `[[databases]]` binding.
    plugin_databases: std::sync::Mutex<Option<Arc<crate::host::ExternalDatabase>>>,
}

impl LiveDeploymentRuntime {
    /// Runtime bound to the daemon's live registries.
    #[must_use]
    pub fn new(
        config: Arc<tokio::sync::RwLock<Config>>,
        store: Arc<tokio::sync::RwLock<LibraryStore>>,
        sources: Arc<tokio::sync::RwLock<bookclerk_source::SourceRegistry>>,
        integrations: Arc<tokio::sync::RwLock<bookclerk_integrations::IntegrationRegistry>>,
        destinations: Arc<tokio::sync::RwLock<crate::DestinationRegistry>>,
    ) -> Self {
        Self {
            config,
            store,
            sources,
            ai: Arc::new(bookclerk_integrations::AiRouter::new(Arc::clone(
                &integrations,
            ))),
            integrations,
            destinations,
            guests: std::sync::Mutex::new(HashMap::new()),
            integration_context: std::sync::Mutex::new(
                bookclerk_integrations::IntegrationContext::default(),
            ),
            reconcile_lock: tokio::sync::Mutex::new(()),
            on_demand_idle: crate::TRIGGER_IDLE_TIMEOUT,
            storefront_idle: crate::STOREFRONT_IDLE_TIMEOUT,
            storage_idle: crate::STORAGE_IDLE_TIMEOUT,
            ingress_host: std::sync::Mutex::new(None),
            ingress: std::sync::Mutex::new(HashMap::new()),
            ingress_health_interval: crate::INGRESS_HEALTH_INTERVAL,
            model_delivery: std::sync::Mutex::new(None),
            plugin_databases: std::sync::Mutex::new(None),
        }
    }

    /// Serves guests' approved `[[databases]]` from `database`. Until it is
    /// set, guests start without theirs.
    pub fn set_plugin_databases(&self, database: Arc<crate::host::ExternalDatabase>) {
        *self
            .plugin_databases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(database);
    }

    /// What opens a guest's own databases, recorded in `store`.
    fn plugin_databases(&self, store: &LibraryStore) -> Option<crate::PluginDatabases> {
        self.plugin_databases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .map(|database| crate::PluginDatabases::new(database, store.clone()))
    }

    /// Lets this node install the models its model plugins pin. Until it is
    /// set, no model is looked for or downloaded.
    pub fn set_model_delivery(&self, delivery: crate::ModelDelivery) {
        *self
            .model_delivery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(delivery);
    }

    /// What installs models on this node, when the daemon set it.
    #[must_use]
    pub fn model_delivery(&self) -> Option<crate::ModelDelivery> {
        self.model_delivery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Hands the model delivery what `plugin` should have, when the
    /// package pins models (`models.json`) and a delivery is set.
    fn deliver_models(
        &self,
        plugin: &crate::DiscoveredPlugin,
        config: &Config,
        request: &DeploymentSpawn,
    ) {
        let Some(delivery) = self.model_delivery() else {
            return;
        };
        if let Some(want) = crate::model_delivery::model_want(plugin, config, request) {
            delivery.ensure(want);
        }
    }

    /// Stores what the daemon supplies to run the library's ingress. Until
    /// it is set, ingress plugins are not spawned.
    pub fn set_ingress_host(&self, host: Arc<dyn crate::IngressHost>) {
        *self
            .ingress_host
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(host);
    }

    /// The daemon's ingress host, when set.
    fn ingress_host(&self) -> Option<Arc<dyn crate::IngressHost>> {
        self.ingress_host
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Asks the ingress guest serving `plugin_instance_id`, if any, to stop,
    /// and forgets it.
    async fn stop_ingress(&self, plugin_instance_id: &str) {
        let guest = self
            .ingress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(plugin_instance_id);
        if let Some(guest) = guest {
            guest.stop(self.ingress_host().as_ref()).await;
        }
    }

    /// True when an ingress guest runs for `plugin_instance_id` but the
    /// daemon no longer admits it (another instance became active, or
    /// ingress was turned off); that guest is stopped.
    pub(crate) async fn ingress_withdrawn(&self, plugin_instance_id: &str) -> bool {
        let running = self
            .ingress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(plugin_instance_id);
        if !running {
            return false;
        }
        let admitted = match self.ingress_host() {
            Some(host) => host.admit(plugin_instance_id).await.is_ok(),
            None => false,
        };
        if admitted {
            return false;
        }
        self.stop_ingress(plugin_instance_id).await;
        self.forget_guest(plugin_instance_id).await;
        true
    }

    /// Shortens the on-demand idle timeout so tests see a guest sleep.
    #[cfg(test)]
    pub(crate) fn set_on_demand_idle_timeout(&mut self, idle: std::time::Duration) {
        self.on_demand_idle = idle;
        self.storefront_idle = idle;
        self.storage_idle = idle;
    }

    /// The on-demand proxy registered for `plugin_instance_id`, if this
    /// process tracks one.
    ///
    /// Only reads the map, so a poisoned lock still yields it.
    #[must_use]
    pub fn on_demand(&self, plugin_instance_id: &str) -> Option<Arc<dyn crate::OnDemandStatus>> {
        match &self
            .guests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(plugin_instance_id)?
            .process
        {
            GuestProcess::OnDemand(proxy) => Some(Arc::clone(proxy)),
            GuestProcess::Resident(_) => None,
        }
    }

    /// Lock a caller holds for the duration of one reconcile pass.
    #[must_use]
    pub fn reconcile_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.reconcile_lock
    }

    /// Stores the daemon lifecycle context used when a deployment starts an integration.
    ///
    /// # Panics
    ///
    /// Panics when the integration-context lock is poisoned.
    pub fn set_integration_context(&self, ctx: bookclerk_integrations::IntegrationContext) {
        *self
            .integration_context
            .lock()
            .expect("deployment integration context") = ctx;
    }

    /// Context passed to [`bookclerk_integrations::Integration::start`].
    ///
    /// # Panics
    ///
    /// Panics when the integration-context lock is poisoned.
    fn integration_context(&self) -> bookclerk_integrations::IntegrationContext {
        self.integration_context
            .lock()
            .expect("deployment integration context")
            .clone()
    }

    /// Stops every registry entry for `plugin_instance_id` and drops the guest.
    ///
    /// Sources, integrations, and storage slots all hold the session. Removing
    /// only the source leaves an integration claiming events or a destination
    /// still accepting writes. Other instances of the same plugin key stay.
    pub async fn retire_plugin_instance(&self, plugin_instance_id: &str) {
        self.stop_ingress(plugin_instance_id).await;
        let retired = self
            .integrations
            .write()
            .await
            .take_instance(plugin_instance_id);
        for integration in retired {
            if let Err(err) = bookclerk_integrations::Integration::stop(integration.as_ref()).await
            {
                tracing::warn!(
                    plugin_instance_id,
                    error = %err,
                    "retired integration stop failed"
                );
            }
        }
        self.destinations
            .write()
            .await
            .remove_deployed(plugin_instance_id);
        self.sources
            .write()
            .await
            .remove_instance(plugin_instance_id);
        if let Some(delivery) = self.model_delivery() {
            delivery.forget(plugin_instance_id);
        }
        self.forget_guest(plugin_instance_id).await;
    }

    /// Drops the tracked guest for `plugin_instance_id` without taking the source registry.
    ///
    /// Config reload already holds that registry. Dropping this entry stops a
    /// resident process once the registry no longer keeps the session; an
    /// on-demand proxy is retired so no snapshot of it can wake it again.
    ///
    /// # Panics
    ///
    /// Panics when the deployment guest lock is poisoned.
    pub async fn forget_guest(&self, plugin_instance_id: &str) {
        let removed = self
            .guests
            .lock()
            .expect("deployment guests")
            .remove(plugin_instance_id);
        if let Some(guest) = removed {
            guest.process.retire().await;
        }
    }

    /// `CONFIG` JSON the live `open` call delivered for `plugin_instance_id`.
    ///
    /// # Panics
    ///
    /// Panics when the deployment guest lock is poisoned.
    #[must_use]
    pub fn opened_config_json(&self, plugin_instance_id: &str) -> Option<serde_json::Value> {
        self.guests
            .lock()
            .expect("deployment guests")
            .get(plugin_instance_id)
            .and_then(|guest| guest.config.json_value().ok())
    }

    /// `SECRETS` JSON the live `open` call delivered for `plugin_instance_id`.
    ///
    /// # Panics
    ///
    /// Panics when the deployment guest lock is poisoned.
    #[cfg(test)]
    #[must_use]
    pub fn opened_secrets_json(&self, plugin_instance_id: &str) -> Option<serde_json::Value> {
        self.guests
            .lock()
            .expect("deployment guests")
            .get(plugin_instance_id)
            .and_then(|guest| guest.secrets.json_value().ok())
    }

    /// Installed version the guest for `plugin_instance_id` runs, which stays
    /// an older one while the active version waits for approval.
    ///
    /// # Returns
    ///
    /// `None` when this process runs no guest for the instance, or runs it
    /// from a host-local tree.
    ///
    /// # Panics
    ///
    /// Panics when the deployment guest lock is poisoned.
    #[must_use]
    pub fn running_version(&self, plugin_instance_id: &str) -> Option<String> {
        self.guests
            .lock()
            .expect("deployment guests")
            .get(plugin_instance_id)
            .and_then(|guest| guest.version.clone())
    }

    /// Native guest pid for `plugin_instance_id`, when this process spawned it.
    ///
    /// # Panics
    ///
    /// Panics when the deployment guest lock is poisoned.
    #[must_use]
    pub fn tracked_guest_pid(&self, plugin_instance_id: &str) -> Option<u32> {
        self.guests
            .lock()
            .expect("deployment guests")
            .get(plugin_instance_id)
            .and_then(|guest| guest.process.guest_pid())
    }

    /// The `[[webhooks]]` row `name` of the instance this node runs, with
    /// the value of the setting its signature rule names (a shared secret or
    /// a public key) when it names one and the operator set it.
    ///
    /// # Returns
    ///
    /// `None` when this node runs no guest for `plugin_instance_id` or its
    /// manifest declares no row `name`.
    #[must_use]
    pub fn webhook_endpoint(
        &self,
        plugin_instance_id: &str,
        name: &str,
    ) -> Option<crate::webhook_binding::WebhookEndpoint> {
        let guests = self
            .guests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let guest = guests.get(plugin_instance_id)?;
        let row = guest.webhooks.iter().find(|row| row.name == name)?.clone();
        let setting = |document: &ExtensibleConfig, key: &str| {
            document.json_value().ok().and_then(|values| {
                values
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(|value| zeroize::Zeroizing::new(value.as_bytes().to_vec()))
            })
        };
        let key = match &row.signature {
            bookclerk_plugin_manifest::WebhookSignature::None => None,
            bookclerk_plugin_manifest::WebhookSignature::HmacSha256(rule) => {
                setting(&guest.secrets, &rule.secret_setting)
            }
            bookclerk_plugin_manifest::WebhookSignature::Ed25519(rule) => {
                setting(&guest.config, &rule.public_key_setting)
            }
        };
        Some(crate::webhook_binding::WebhookEndpoint { row, key })
    }

    /// Tells the instance's resident guest that requests wait for webhook
    /// `event.name`, without waiting for its answer.
    ///
    /// A sleeping on-demand guest is not started: it pulls on its next call,
    /// and a storage guest's feed is read on its next sync pass.
    pub fn wake_webhook(
        &self,
        plugin_instance_id: &str,
        event: bookclerk_plugin_abi::WebhookDelivered,
    ) {
        let session = match &self
            .guests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(plugin_instance_id)
            .map(|guest| &guest.process)
        {
            Some(GuestProcess::Resident(session)) => Arc::clone(session),
            Some(GuestProcess::OnDemand(_)) | None => return,
        };
        if !session.guest_running() {
            return;
        }
        let instance = plugin_instance_id.to_string();
        bookclerk_config::task::spawn(async move {
            if let Err(err) = session.deliver_webhook_wake(event).await {
                tracing::debug!(
                    plugin_instance_id = %instance,
                    error = %err,
                    "webhook wake not delivered"
                );
            }
        });
    }

    /// Has the instance's guest answer one verified request for a
    /// `respond = true` webhook, starting the guest when it sleeps.
    ///
    /// A guest that starts too slowly for this request still finishes
    /// starting, so the sender's next try finds it running.
    ///
    /// # Arguments
    ///
    /// * `plugin_instance_id` - The instance the webhook belongs to.
    /// * `request` - The verified request.
    /// * `timeout` - Longest the sender waits, the start included.
    ///
    /// # Errors
    ///
    /// [`WebhookRefusal::Unavailable`] when this node runs no such guest, it
    /// cannot start, or its handler is missing or fails;
    /// [`WebhookRefusal::TimedOut`] when no answer came in `timeout`.
    pub async fn respond_webhook(
        &self,
        plugin_instance_id: &str,
        request: bookclerk_plugin_abi::WebhookRequest,
        timeout: std::time::Duration,
    ) -> std::result::Result<bookclerk_plugin_abi::WebhookResponse, WebhookRefusal> {
        /// The guest to ask, taken out of the map so no lock is held while
        /// it answers.
        enum Answerer {
            /// A running session.
            Session(Arc<crate::PluginSession>),
            /// A proxy that starts the guest.
            Proxy(Arc<dyn crate::OnDemandStatus>),
        }
        let answerer = match &self
            .guests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(plugin_instance_id)
            .ok_or(WebhookRefusal::Unavailable)?
            .process
        {
            GuestProcess::Resident(session) => Answerer::Session(Arc::clone(session)),
            GuestProcess::OnDemand(proxy) => Answerer::Proxy(Arc::clone(proxy)),
        };
        let webhook = request.name.clone();
        let answer = tokio::time::timeout(timeout, async {
            match answerer {
                Answerer::Session(session) => session.respond_webhook(request).await,
                Answerer::Proxy(proxy) => proxy.respond_webhook(request).await,
            }
        })
        .await;
        match answer {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(err)) => {
                tracing::warn!(
                    plugin_instance_id,
                    webhook,
                    error = %err,
                    "plugin did not answer a webhook"
                );
                Err(WebhookRefusal::Unavailable)
            }
            Err(_) => {
                tracing::warn!(
                    plugin_instance_id,
                    webhook,
                    timeout_ms = timeout.as_millis(),
                    "plugin did not answer a webhook in time"
                );
                Err(WebhookRefusal::TimedOut)
            }
        }
    }

    /// Replaces the tracked session for one instance and retires the one it
    /// replaces (see [`GuestProcess::retire`]).
    ///
    /// # Panics
    ///
    /// Panics when the deployment guest lock is poisoned.
    async fn remember(&self, plugin_instance_id: &str, guest: TrackedGuest) {
        let replaced = self
            .guests
            .lock()
            .expect("deployment guests")
            .insert(plugin_instance_id.to_string(), guest);
        if let Some(replaced) = replaced {
            replaced.process.retire().await;
        }
    }
}

/// Loads operator-placed archives under `$FILES_DIR/plugin-packages/<name>/`.
///
/// Each directory holds `package.json` (a [`BookclerkPackageManifest`](bookclerk_plugin_catalog::BookclerkPackageManifest))
/// and `archive.tar.gz`. Artifact URLs must be `file:` paths inside that
/// directory. The reconciler does not download plugins. A missing directory
/// is an empty map.
///
/// # Errors
///
/// Returns an error when `plugin-packages` itself cannot be read. One bad
/// package is skipped and does not abort the rest of the directory.
pub fn load_authorized_local_packages(files_dir: &Path) -> Result<AuthorizedLocalPackages> {
    let root = files_dir.join(AUTHORIZED_PACKAGE_DIR);
    if !root.exists() {
        return Ok(AuthorizedLocalPackages::default());
    }
    let root = root
        .canonicalize()
        .map_err(|err| crate::PluginError::message(format!("plugin-packages: {err}")))?;
    if !root.is_dir() {
        return Err(crate::PluginError::message(
            "plugin-packages is not a directory",
        ));
    }
    let mut loaded = AuthorizedLocalPackages::default();
    for entry in std::fs::read_dir(&root)
        .map_err(|err| crate::PluginError::message(format!("plugin-packages: {err}")))?
    {
        let entry =
            entry.map_err(|err| crate::PluginError::message(format!("plugin-packages: {err}")))?;
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        if let Err(err) = load_one_authorized_package(files_dir, &root, &dir, &mut loaded) {
            tracing::warn!(
                path = %dir.display(),
                error = %err,
                "skipping authorized plugin package"
            );
        }
    }
    Ok(loaded)
}

/// Loads one package directory. A bad package is skipped by the caller.
fn load_one_authorized_package(
    files_dir: &Path,
    root: &Path,
    dir: &Path,
    packages: &mut AuthorizedLocalPackages,
) -> Result<()> {
    let dir = dir
        .canonicalize()
        .map_err(|err| crate::PluginError::message(format!("plugin-packages: {err}")))?;
    if !dir.starts_with(root) {
        return Err(crate::PluginError::message(
            "plugin package directory escapes plugin-packages",
        ));
    }
    let manifest_path = dir.join("package.json");
    let archive = dir.join("archive.tar.gz");
    if !manifest_path.is_file() || !archive.is_file() {
        return Err(crate::PluginError::message(format!(
            "plugin package {} needs package.json and archive.tar.gz",
            dir.display()
        )));
    }
    let archive = archive
        .canonicalize()
        .map_err(|err| crate::PluginError::message(format!("plugin package archive: {err}")))?;
    if !archive.starts_with(&dir) {
        return Err(crate::PluginError::message(
            "plugin package archive escapes its directory",
        ));
    }
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|err| crate::PluginError::message(format!("plugin package manifest: {err}")))?;
    let manifest: bookclerk_plugin_catalog::BookclerkPackageManifest = serde_json::from_str(&text)
        .map_err(|err| crate::PluginError::message(format!("plugin package manifest: {err}")))?;
    manifest
        .validate_for_install()
        .map_err(|err| crate::PluginError::message(err.to_string()))?;
    for artifact in &manifest.artifacts {
        if !local_artifact_url(&artifact.url, &dir) {
            return Err(crate::PluginError::message(format!(
                "plugin package `{}` artifact URL is not a file inside {}",
                manifest.id,
                dir.display()
            )));
        }
    }
    let plugins_root = files_dir.join("plugins");
    let coordinate = Installer::local_archive_coordinate(&archive, &manifest);
    let key = Installer::plugin_key_for(&coordinate, &manifest.id, &plugins_root)
        .map_err(|err| crate::PluginError::message(err.to_string()))?;
    insert_authorized_package(
        packages,
        key.canonical(),
        LocalPackage { archive, manifest },
    )
}

/// Records one resolved package. A second package for the same key drops both.
pub(crate) fn insert_authorized_package(
    packages: &mut AuthorizedLocalPackages,
    canonical: &str,
    package: LocalPackage,
) -> Result<()> {
    if packages.packages.contains_key(canonical) || packages.conflicted.contains(canonical) {
        packages.packages.remove(canonical);
        packages.conflicted.insert(canonical.to_string());
        return Err(crate::PluginError::message(format!(
            "two authorized packages resolve to `{canonical}`"
        )));
    }
    packages.packages.insert(canonical.to_string(), package);
    Ok(())
}

/// True when `url` is a `file:` path that stays inside `package_dir`.
fn local_artifact_url(url: &str, package_dir: &Path) -> bool {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    if parsed.scheme() != "file" {
        return false;
    }
    let Ok(path) = parsed.to_file_path() else {
        return false;
    };
    path.canonicalize()
        .is_ok_and(|canon| canon.starts_with(package_dir))
}

#[async_trait]
impl DeploymentRuntime for LiveDeploymentRuntime {
    async fn retire_instance(&self, plugin_instance_id: &str) {
        self.retire_plugin_instance(plugin_instance_id).await;
    }

    async fn spawn_and_health(&self, request: &DeploymentSpawn) -> SpawnHealth {
        let config = self.config.read().await.clone();
        let store = self.store.read().await.clone();
        let mut services = crate::SessionServices::with_event_outbox(store.clone());
        services.ai = Some(Arc::clone(&self.ai));
        services.buckets = Some(Arc::new(Arc::downgrade(&self.destinations)));
        services.databases = self.plugin_databases(&store);
        services.webhooks =
            bookclerk_control_plane::PluginInstanceId::parse(&request.plugin_instance_id).ok();
        let Some(root) = request.plugin_root.as_deref() else {
            return SpawnHealth::SpawnFailed {
                detail: "installed plugin was not discovered".into(),
            };
        };
        let opened = match &request.installed {
            Some(version) => {
                crate::open_installed_plugin(root, version).map_err(|err| err.to_string())
            }
            None => open_installed_plugin(root, &config.paths().files_dir),
        };
        let plugin = match opened {
            Ok(plugin) => plugin,
            Err(err) => {
                return SpawnHealth::SpawnFailed { detail: err };
            }
        };
        self.deliver_models(&plugin, &config, request);
        let prepared = crate::instance_bindings::prepared_open_from_resolved(
            request.config.clone(),
            request.secrets.clone(),
            request.config_revision,
        );
        if plugin
            .manifest
            .has_entrypoint(crate::Entrypoint::Storefront)
        {
            return spawn_storefront(self, &plugin, &config, &store, services, request, prepared)
                .await;
        }
        // A registry entrypoint's spawn also registers the guest's
        // integration side on the same session (and a storefront's its
        // storage side), so a plugin in several families runs as one guest.
        if plugin.manifest.has_entrypoint(crate::Entrypoint::Ingress) {
            return spawn_ingress(self, &plugin, &config, services, request, prepared).await;
        }
        if plugin.manifest.has_entrypoint(crate::Entrypoint::Storage) {
            return spawn_storage(self, &plugin, &config, &store, services, request, prepared)
                .await;
        }
        if plugin
            .manifest
            .has_entrypoint(crate::Entrypoint::RemoteLibrary)
            || plugin
                .manifest
                .families()
                .contains(&crate::PluginFamily::Integration)
        {
            return spawn_integration(self, &plugin, &config, services, request, prepared).await;
        }
        if plugin
            .manifest
            .has_entrypoint(crate::Entrypoint::DatabaseAdapter)
        {
            return SpawnHealth::SpawnFailed {
                detail: "database connect bootstrap is not spawned by the deployment loop".into(),
            };
        }
        SpawnHealth::SpawnFailed {
            detail: "plugin has no entrypoint this node reconciles".into(),
        }
    }

    async fn guest_still_running(&self, plugin_instance_id: &str) -> bool {
        if self.ingress_withdrawn(plugin_instance_id).await {
            return false;
        }
        self.guests
            .lock()
            .expect("deployment guests")
            .get(plugin_instance_id)
            .is_some_and(|guest| guest.process.deployed())
    }

    async fn guest_root(&self, plugin_instance_id: &str) -> Option<PathBuf> {
        self.guests
            .lock()
            .expect("deployment guests")
            .get(plugin_instance_id)
            .and_then(|guest| guest.root.clone())
    }

    async fn guest_grant_revision(&self, plugin_instance_id: &str) -> Option<String> {
        self.guests
            .lock()
            .expect("deployment guests")
            .get(plugin_instance_id)
            .map(|guest| guest.grant_revision.clone())
    }

    async fn tracked_instance_ids(&self) -> Vec<String> {
        self.guests
            .lock()
            .expect("deployment guests")
            .keys()
            .cloned()
            .collect()
    }
}

/// Builds a discovered plugin from an install tree that is not committed yet.
fn open_installed_plugin(
    plugin_root: &Path,
    files_dir: &Path,
) -> std::result::Result<crate::DiscoveredPlugin, String> {
    let text = std::fs::read_to_string(plugin_root.join("plugin.toml"))
        .map_err(|err| format!("read plugin.toml: {err}"))?;
    let manifest =
        bookclerk_plugin_manifest::parse(&text).map_err(|err| format!("plugin.toml: {err}"))?;
    // Same resolution as discovery: a native guest's own binary, or the
    // `bookclerk-workerd` launcher for a `runtime = "workerd"` package.
    let command = crate::discover::resolve_spawn_command(plugin_root, &manifest)
        .map_err(|err| err.to_string())?;
    if !command.is_file() {
        return Err(format!("staged guest is missing {}", command.display()));
    }
    crate::DiscoveredPlugin::try_new(
        manifest,
        plugin_root.to_path_buf(),
        command,
        Some(files_dir),
    )
    .map_err(|err| err.to_string())
}

/// What [`register_integration_side`] replaced, so a failure later in the
/// spawn can put it back.
pub(crate) struct ReplacedIntegrations(
    /// The integrations that were registered for the instance, now stopped.
    pub(crate) Vec<Arc<dyn bookclerk_integrations::Integration>>,
);

/// Gives a guest spawned for a registry entrypoint (`storefront`, `storage`
/// or `ingress`) its place in the integration registry too, on the same
/// session, when its manifest also puts it in the integration family (for
/// example a storefront with `[[events.consumers]]`).
///
/// One guest serves every family it declares: events, queue messages, jobs
/// and the other integration entrypoints reach the process that serves the
/// registry entrypoint. Such a guest stays resident, because the on-demand
/// predicates require a single family. `broker`, the deployment's socket
/// broker when the guest was spawned with one, delivers socket events to
/// the integration side. Whatever the integration registry
/// held for this instance is stopped and returned, also when the plugin is
/// no longer an integration.
///
/// # Errors
///
/// The health or `start` failure; the previous integrations are restarted
/// and registered again, and nothing new is registered.
async fn register_integration_side(
    runtime: &LiveDeploymentRuntime,
    plugin: &crate::DiscoveredPlugin,
    request: &DeploymentSpawn,
    session: &Arc<crate::PluginSession>,
    opened: (
        bookclerk_plugin_sdk::ExtensibleConfig,
        bookclerk_plugin_sdk::ExtensibleConfig,
    ),
    allow_credential_login: bool,
    broker: Option<&crate::SocketBroker>,
) -> std::result::Result<ReplacedIntegrations, String> {
    let side = if plugin
        .manifest
        .families()
        .contains(&crate::PluginFamily::Integration)
    {
        let lookup = crate::host::lookup_account::LookupAccount::for_instance(
            &plugin.manifest,
            &opened.0,
            Arc::clone(&runtime.store),
            Arc::clone(&runtime.sources),
            &request.plugin_key,
            &request.plugin_instance_id,
        );
        let mut side = crate::ExternalIntegration::on_session(
            plugin,
            Arc::clone(session),
            opened.0,
            opened.1,
            allow_credential_login,
        );
        side.bind_plugin_instance(&request.plugin_instance_id);
        if let Some(lookup) = lookup {
            side.bind_lookup_account(lookup);
        }
        side.check_health().await.map_err(|err| err.to_string())?;
        let side = Arc::new(side);
        if let Some(broker) = broker {
            let sink: Arc<dyn crate::SocketSink> = side.clone();
            broker.set_sink(Arc::downgrade(&sink));
        }
        Some(side as Arc<dyn bookclerk_integrations::Integration>)
    } else {
        None
    };
    let replaced = take_integrations(runtime, &request.plugin_instance_id).await;
    let Some(side) = side else {
        return Ok(replaced);
    };
    if let Err(err) = side.start(runtime.integration_context()).await {
        restore_integrations(runtime, &request.plugin_instance_id, replaced).await;
        return Err(err.to_string());
    }
    runtime.integrations.write().await.register(side);
    Ok(replaced)
}

/// Undoes [`register_integration_side`] after a later step of the spawn
/// failed: stops and drops the new registration and restarts the ones it
/// replaced.
pub(crate) async fn undo_integration_side(
    runtime: &LiveDeploymentRuntime,
    instance_id: &str,
    replaced: ReplacedIntegrations,
) {
    drop(take_integrations(runtime, instance_id).await);
    restore_integrations(runtime, instance_id, replaced).await;
}

/// Takes every integration registered for `instance_id` out of the registry
/// and stops it. A failed stop is logged; the integration is still taken.
pub(crate) async fn take_integrations(
    runtime: &LiveDeploymentRuntime,
    instance_id: &str,
) -> ReplacedIntegrations {
    let taken = runtime
        .integrations
        .write()
        .await
        .take_instance(instance_id);
    for side in &taken {
        if let Err(err) = bookclerk_integrations::Integration::stop(side.as_ref()).await {
            tracing::warn!(
                plugin_instance_id = %instance_id,
                error = %err,
                "integration stop failed"
            );
        }
    }
    ReplacedIntegrations(taken)
}

/// Restarts and registers integrations a failed spawn had stopped.
pub(crate) async fn restore_integrations(
    runtime: &LiveDeploymentRuntime,
    instance_id: &str,
    replaced: ReplacedIntegrations,
) {
    let context = runtime.integration_context();
    for previous in replaced.0 {
        if let Err(err) =
            bookclerk_integrations::Integration::start(previous.as_ref(), context.clone()).await
        {
            tracing::warn!(
                plugin_instance_id = %instance_id,
                error = %err,
                "could not restart the previous integration"
            );
        }
        runtime.integrations.write().await.register(previous);
    }
}

/// The socket broker a registry guest's deployment owns: one when the
/// manifest declares `[sockets]` and the guest is in the integration family
/// too, whose integration side receives the socket events. A guest in one
/// family gets none here (an integration or ingress spawn builds its own).
pub(crate) fn deployment_socket_broker(
    plugin: &crate::DiscoveredPlugin,
    config: &Config,
) -> Option<crate::SocketBroker> {
    (plugin.manifest.sockets.is_some()
        && plugin
            .manifest
            .families()
            .contains(&crate::PluginFamily::Integration))
    .then(|| crate::SocketBroker::new(plugin.clone(), config.clone()))
}

/// Spawns a storefront session with the deployment's resolved bindings.
///
/// A plugin that also exports `storage` serves its destination (or drop
/// folder) from the same guest, as it does its integration side.
async fn spawn_storefront(
    runtime: &LiveDeploymentRuntime,
    plugin: &crate::DiscoveredPlugin,
    config: &Config,
    store: &LibraryStore,
    services: crate::SessionServices,
    request: &DeploymentSpawn,
    prepared: crate::PreparedOpen,
) -> SpawnHealth {
    // As in `spawn_storage`: an unreadable role spawns nothing.
    let storage = if plugin.manifest.has_entrypoint(crate::Entrypoint::Storage) {
        match crate::host::storage_role(store, &request.plugin_instance_id).await {
            Ok(role) => Some((
                role,
                crate::host::DestinationSettings::of_prepared(&prepared),
            )),
            Err(err) => {
                return SpawnHealth::SpawnFailed {
                    detail: err.to_string(),
                }
            }
        }
    } else {
        None
    };
    let record = if crate::storefront_activates_on_demand(&plugin.manifest) {
        crate::describe_record::DescribeRecord::plan(
            plugin,
            config,
            &request.plugin_instance_id,
            request.config_revision,
        )
        .await
        .map(|(record, _)| record)
    } else {
        None
    };
    let starter = crate::storefront_activates_on_demand(&plugin.manifest).then(|| SourceStarter {
        plugin: plugin.clone(),
        config: config.clone(),
        services: services.clone(),
        prepared: prepared.clone(),
        plugin_instance_id: request.plugin_instance_id.clone(),
        record: record.clone(),
    });
    // Known from an earlier start: register it asleep, and let the first
    // call start it.
    if let (Some(starter), Some(record)) = (&starter, &record) {
        if let Some(describe) = record.read().await {
            let proxy = crate::OnDemandSource::asleep(
                plugin,
                &describe,
                &request.plugin_instance_id,
                Box::new(starter.clone()),
                runtime.storefront_idle,
            );
            drop(take_integrations(runtime, &request.plugin_instance_id).await);
            runtime
                .destinations
                .write()
                .await
                .remove_deployed(&request.plugin_instance_id);
            tracing::debug!(
                plugin_instance_id = %request.plugin_instance_id,
                "storefront registered asleep; its first call starts it"
            );
            let guest = TrackedGuest {
                process: GuestProcess::OnDemand(proxy.clone()),
                root: request.plugin_root.clone(),
                grant_revision: request.grant_revision.clone(),
                version: request.installed_version(),
                config: prepared.bindings.config.clone(),
                secrets: prepared.bindings.secrets.clone(),
                webhooks: Arc::new(request.approved_webhooks(&plugin.manifest)),
            };
            publish_storefront(runtime, request, guest, proxy).await;
            return SpawnHealth::Healthy;
        }
    }
    let allow_credential_login =
        crate::host_control_plane::allow_credential_login(&prepared.granted_config);
    let broker = deployment_socket_broker(plugin, config);
    let services = crate::SessionServices {
        sockets: broker.clone().or(services.sockets),
        ..services
    };
    let mut source =
        match crate::ExternalSource::spawn_prepared(plugin, config, services, prepared).await {
            Ok(source) => source,
            Err(err) => {
                return SpawnHealth::SpawnFailed {
                    detail: err.to_string(),
                }
            }
        };
    source.bind_plugin_instance(&request.plugin_instance_id);
    let root = request.plugin_root.clone();
    let opened_config = source.opened_config().clone();
    let opened_secrets = source.opened_secrets().clone();
    let resident_session = Arc::clone(source.session());
    let describe = resident_session.describe_snapshot().clone();
    match source.check_health().await {
        Ok(()) => {
            let replaced = match register_integration_side(
                runtime,
                plugin,
                request,
                &resident_session,
                (opened_config.clone(), opened_secrets.clone()),
                allow_credential_login,
                broker.as_ref(),
            )
            .await
            {
                Ok(replaced) => replaced,
                Err(detail) => return SpawnHealth::HealthFailed { detail },
            };
            let published = {
                let mut destinations = runtime.destinations.write().await;
                match storage {
                    Some((role, settings)) => destinations
                        .publish_spawned(
                            &request.plugin_instance_id,
                            crate::host::SpawnedDestination::on_session(
                                Arc::clone(&resident_session),
                                settings,
                            ),
                            role,
                        )
                        .map(drop),
                    // An earlier version of the plugin may have been a
                    // storage plugin too; its guest is replaced here.
                    None => {
                        destinations.remove_deployed(&request.plugin_instance_id);
                        Ok(())
                    }
                }
            };
            if let Err(detail) = published {
                undo_integration_side(runtime, &request.plugin_instance_id, replaced).await;
                return SpawnHealth::SpawnFailed { detail };
            }
            // A storefront that may sleep is registered behind a proxy that
            // keeps its place in the registry while the guest is stopped.
            let (registered, process): (Arc<dyn bookclerk_source::ContentSource>, GuestProcess) =
                match starter {
                    Some(starter) => {
                        let proxy = crate::OnDemandSource::wrap(
                            Arc::new(source),
                            &request.plugin_instance_id,
                            Box::new(starter),
                            runtime.storefront_idle,
                        );
                        (proxy.clone(), GuestProcess::OnDemand(proxy))
                    }
                    None => (Arc::new(source), GuestProcess::Resident(resident_session)),
                };
            if let Some(record) = &record {
                record.keep(&describe).await;
            }
            let guest = TrackedGuest {
                process,
                root,
                grant_revision: request.grant_revision.clone(),
                version: request.installed_version(),
                config: opened_config,
                secrets: opened_secrets,
                webhooks: Arc::new(request.approved_webhooks(&plugin.manifest)),
            };
            publish_storefront(runtime, request, guest, registered).await;
            SpawnHealth::Healthy
        }
        Err(err) => SpawnHealth::HealthFailed {
            detail: err.to_string(),
        },
    }
}

/// Tracks a storefront's guest and gives it its place in the source
/// registry, as the default for its plugin key when the library says so.
async fn publish_storefront(
    runtime: &LiveDeploymentRuntime,
    request: &DeploymentSpawn,
    guest: TrackedGuest,
    registered: Arc<dyn bookclerk_source::ContentSource>,
) {
    runtime.remember(&request.plugin_instance_id, guest).await;
    let default_instance = {
        let store = runtime.store.read().await.clone();
        default_instance_for_key(&store, &request.plugin_key)
            .await
            .ok()
            .flatten()
            .map(|instance| instance.id.to_string())
    };
    let mut sources = runtime.sources.write().await;
    sources.register(registered);
    if let Some(default_instance) = default_instance {
        sources.set_default_instance(&request.plugin_key, &default_instance);
    }
}

/// Spawns an integration session with the deployment's resolved bindings.
async fn spawn_integration(
    runtime: &LiveDeploymentRuntime,
    plugin: &crate::DiscoveredPlugin,
    config: &Config,
    services: crate::SessionServices,
    request: &DeploymentSpawn,
    prepared: crate::PreparedOpen,
) -> SpawnHealth {
    let allow_credential_login =
        crate::host_control_plane::allow_credential_login(&prepared.granted_config);
    // The instance's socket broker belongs to the deployment, so every guest
    // it starts (and each on-demand wake) shares the sockets. It reaches the
    // network the deployed guest would.
    let mut services = services;
    if plugin.manifest.sockets.is_some() {
        services.sockets = Some(crate::SocketBroker::new(plugin.clone(), config.clone()));
    }
    let broker = services.sockets.clone();
    // A guest that holds sockets opens them when it starts, so it starts with
    // the host; so does one that keeps what it knows in its process.
    let record =
        if crate::activates_on_demand(&plugin.manifest) && plugin.manifest.sockets.is_none() {
            crate::describe_record::DescribeRecord::plan(
                plugin,
                config,
                &request.plugin_instance_id,
                request.config_revision,
            )
            .await
            .filter(|(_, grant)| crate::on_demand::state_survives_sleep(&plugin.manifest, grant))
        } else {
            None
        };
    let starter = crate::activates_on_demand(&plugin.manifest).then(|| ExternalStarter {
        plugin: plugin.clone(),
        config: config.clone(),
        services: services.clone(),
        prepared: prepared.clone(),
        allow_credential_login,
        plugin_instance_id: request.plugin_instance_id.clone(),
        context: Arc::new(std::sync::Mutex::new(
            bookclerk_integrations::IntegrationContext::default(),
        )),
        record: record.as_ref().map(|(record, _)| record.clone()),
    });
    // Known from an earlier start: register it asleep, and let the first
    // call or trigger start it.
    if let (Some(starter), Some((record, grant))) = (&starter, &record) {
        if let Some(describe) = record.read().await {
            let proxy = crate::OnDemandIntegration::asleep(
                (plugin, &describe, grant),
                allow_credential_login,
                &request.plugin_instance_id,
                Box::new(starter.clone()),
                Arc::clone(&starter.context),
                runtime.on_demand_idle,
            );
            let guest = TrackedGuest {
                process: GuestProcess::OnDemand(proxy.clone()),
                root: request.plugin_root.clone(),
                grant_revision: request.grant_revision.clone(),
                version: request.installed_version(),
                config: prepared.bindings.config.clone(),
                secrets: prepared.bindings.secrets.clone(),
                webhooks: Arc::new(request.approved_webhooks(&plugin.manifest)),
            };
            tracing::debug!(
                plugin_instance_id = %request.plugin_instance_id,
                "integration registered asleep; its first call starts it"
            );
            return publish_integration(runtime, request, guest, proxy).await;
        }
    }
    let mut integration = match crate::ExternalIntegration::spawn_prepared(
        plugin,
        config,
        services,
        prepared,
        allow_credential_login,
    )
    .await
    {
        Ok(integration) => integration,
        Err(err) => {
            return SpawnHealth::SpawnFailed {
                detail: err.to_string(),
            }
        }
    };
    integration.bind_plugin_instance(&request.plugin_instance_id);
    // A remote library without its database grant keeps its memory in the
    // process, so it stays resident.
    let starter = starter.filter(|_| {
        crate::on_demand::state_survives_sleep(&plugin.manifest, integration.session().grant())
    });
    let root = request.plugin_root.clone();
    let opened_config = integration.opened_config().clone();
    let opened_secrets = integration.opened_secrets().clone();
    let resident_session = Arc::clone(integration.session());
    let describe = resident_session.describe_snapshot().clone();
    match integration.check_health().await {
        Ok(()) => {
            // A plugin that may sleep is registered behind a proxy that
            // keeps its place in the registry while the guest sleeps.
            let (registered, process): (
                Arc<dyn bookclerk_integrations::Integration>,
                GuestProcess,
            ) = match starter {
                Some(starter) => {
                    let shared = Arc::clone(&starter.context);
                    let proxy = crate::OnDemandIntegration::wrap(
                        Arc::new(integration),
                        &request.plugin_instance_id,
                        Box::new(starter),
                        shared,
                        runtime.on_demand_idle,
                        crate::ON_DEMAND_USER_POLL_INTERVAL,
                    );
                    if let Some(broker) = &broker {
                        let sink: Arc<dyn crate::SocketSink> = proxy.clone();
                        broker.set_sink(Arc::downgrade(&sink));
                    }
                    (proxy.clone(), GuestProcess::OnDemand(proxy))
                }
                None => {
                    let integration = Arc::new(integration);
                    if let Some(broker) = &broker {
                        let sink: Arc<dyn crate::SocketSink> = integration.clone();
                        broker.set_sink(Arc::downgrade(&sink));
                    }
                    (integration, GuestProcess::Resident(resident_session))
                }
            };
            let guest = TrackedGuest {
                process,
                root,
                grant_revision: request.grant_revision.clone(),
                version: request.installed_version(),
                config: opened_config,
                secrets: opened_secrets,
                webhooks: Arc::new(request.approved_webhooks(&plugin.manifest)),
            };
            let health = publish_integration(runtime, request, guest, registered).await;
            if let (SpawnHealth::Healthy, Some((record, _))) = (&health, &record) {
                record.keep(&describe).await;
            }
            health
        }
        Err(err) => SpawnHealth::HealthFailed {
            detail: err.to_string(),
        },
    }
}

/// Starts `registered` in place of whatever integration served its
/// instance and tracks its guest.
///
/// The one it replaces is stopped first, so two never hold the same
/// resources, and is started and registered again when the new one fails.
async fn publish_integration(
    runtime: &LiveDeploymentRuntime,
    request: &DeploymentSpawn,
    guest: TrackedGuest,
    registered: Arc<dyn bookclerk_integrations::Integration>,
) -> SpawnHealth {
    let context = runtime.integration_context();
    let retired = runtime
        .integrations
        .write()
        .await
        .take_instance(&request.plugin_instance_id);
    for previous in &retired {
        if let Err(err) = bookclerk_integrations::Integration::stop(previous.as_ref()).await {
            tracing::warn!(
                plugin_instance_id = %request.plugin_instance_id,
                error = %err,
                "retired integration stop failed"
            );
        }
    }
    if let Err(err) = registered.start(context.clone()).await {
        for previous in retired {
            if let Err(restart) =
                bookclerk_integrations::Integration::start(previous.as_ref(), context.clone()).await
            {
                tracing::warn!(
                    plugin_instance_id = %request.plugin_instance_id,
                    error = %restart,
                    "could not restart the previous integration"
                );
            }
            runtime.integrations.write().await.register(previous);
        }
        return SpawnHealth::HealthFailed {
            detail: err.to_string(),
        };
    }
    runtime.integrations.write().await.register(registered);
    // This spawn is reached only by a manifest without a storefront,
    // storage or ingress entrypoint, so a version that dropped one
    // of those leaves nothing behind once its replacement is up.
    runtime.stop_ingress(&request.plugin_instance_id).await;
    runtime
        .destinations
        .write()
        .await
        .remove_deployed(&request.plugin_instance_id);
    runtime
        .sources
        .write()
        .await
        .remove_instance(&request.plugin_instance_id);
    runtime.remember(&request.plugin_instance_id, guest).await;
    SpawnHealth::Healthy
}

/// Spawns the library's active ingress: refuses an instance the daemon does
/// not admit, hands a relay `ORIGIN`, then runs health and `start` and
/// reports the origin. The guest stays resident; any guest it replaces is
/// asked to stop first, so two relays never hold the same address.
async fn spawn_ingress(
    runtime: &LiveDeploymentRuntime,
    plugin: &crate::DiscoveredPlugin,
    config: &Config,
    services: crate::SessionServices,
    request: &DeploymentSpawn,
    prepared: crate::PreparedOpen,
) -> SpawnHealth {
    let instance = request.plugin_instance_id.as_str();
    let Some(host) = runtime.ingress_host() else {
        return SpawnHealth::SpawnFailed {
            detail: "this host does not run ingress plugins".into(),
        };
    };
    // Whatever serves this instance now stops first: it is either replaced
    // below or no longer admitted.
    runtime.stop_ingress(instance).await;
    runtime.forget_guest(instance).await;
    if let Err(detail) = host.admit(instance).await {
        return SpawnHealth::SpawnFailed { detail };
    }
    let mut services = services;
    if plugin.manifest.sockets.is_some() {
        services.sockets = Some(crate::SocketBroker::new(plugin.clone(), config.clone()));
    }
    // `connect_spawned` drops it again unless the manifest is a relay.
    services.origin = Some(host.origin());
    let broker = services.sockets.clone();
    let opened_config = prepared.bindings.config.clone();
    let opened_secrets = prepared.bindings.secrets.clone();
    let allow_credential_login =
        crate::host_control_plane::allow_credential_login(&prepared.granted_config);
    let session = match crate::PluginSession::spawn_with(
        plugin,
        config,
        prepared.spawn_config_table.clone(),
        crate::HOST_SHARED_ACCOUNT,
        &[],
        services,
    )
    .await
    {
        Ok(session) => Arc::new(session),
        Err(err) => {
            return SpawnHealth::SpawnFailed {
                detail: err.to_string(),
            }
        }
    };
    if let Err(err) = session.open(prepared.bindings).await {
        return SpawnHealth::SpawnFailed {
            detail: err.to_string(),
        };
    }
    let guest = Arc::new(crate::ingress::IngressGuest::new(
        Arc::clone(&session) as Arc<dyn crate::ingress::IngressSession>,
        instance,
    ));
    if let Some(broker) = &broker {
        let sink: Arc<dyn crate::SocketSink> = guest.clone();
        broker.set_sink(Arc::downgrade(&sink));
    }
    let replaced = match register_integration_side(
        runtime,
        plugin,
        request,
        &session,
        (opened_config.clone(), opened_secrets.clone()),
        allow_credential_login,
        // The ingress guest is the broker's sink.
        None,
    )
    .await
    {
        Ok(replaced) => replaced,
        Err(detail) => return SpawnHealth::HealthFailed { detail },
    };
    if let Err(health) = serve_ingress(runtime, &host, guest, instance).await {
        undo_integration_side(runtime, &request.plugin_instance_id, replaced).await;
        return health;
    }
    runtime
        .remember(
            instance,
            TrackedGuest {
                process: GuestProcess::Resident(session),
                root: request.plugin_root.clone(),
                grant_revision: request.grant_revision.clone(),
                version: request.installed_version(),
                config: opened_config,
                secrets: opened_secrets,
                // An ingress guest that is also an integration keeps its
                // `WEBHOOKS` binding on the shared session, so the public
                // route serves its declared rows; an ingress-only guest has
                // none.
                webhooks: Arc::new(
                    if plugin
                        .manifest
                        .families()
                        .contains(&crate::PluginFamily::Integration)
                    {
                        request.approved_webhooks(&plugin.manifest)
                    } else {
                        Vec::new()
                    },
                ),
            },
        )
        .await;
    SpawnHealth::Healthy
}

/// Brings a spawned ingress guest up: health, then `start`, then the
/// daemon's acceptance of the origin it reports. A refused origin stops the
/// guest. On success the guest is watched and tracked as the instance's
/// ingress.
///
/// # Errors
///
/// The deployment observation for the step that failed.
pub(crate) async fn serve_ingress(
    runtime: &LiveDeploymentRuntime,
    host: &Arc<dyn crate::IngressHost>,
    guest: Arc<crate::ingress::IngressGuest>,
    instance: &str,
) -> std::result::Result<(), SpawnHealth> {
    if let Err(detail) = guest.health().await {
        return Err(SpawnHealth::HealthFailed { detail });
    }
    let started = guest
        .start()
        .await
        .map_err(|detail| SpawnHealth::HealthFailed { detail })?;
    if let Err(detail) = host.started(instance, started).await {
        guest.stop(Some(host)).await;
        return Err(SpawnHealth::HealthFailed { detail });
    }
    guest.watch_health(runtime.ingress_health_interval);
    runtime
        .ingress
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(instance.to_string(), guest);
    Ok(())
}

/// Everything a woken on-demand integration needs to start again exactly as
/// the deployment first started it.
#[derive(Clone)]
struct ExternalStarter {
    /// Discovered plugin the deployment spawned.
    plugin: crate::DiscoveredPlugin,
    /// Host config at the deployment spawn; a config reload respawns the
    /// deployment, replacing this starter.
    config: Config,
    /// Session services for the guest.
    services: crate::SessionServices,
    /// Resolved `open` bindings for the instance's applied revision.
    prepared: crate::PreparedOpen,
    /// Whether the guest may run credential login.
    allow_credential_login: bool,
    /// Deployment instance the guest serves.
    plugin_instance_id: String,
    /// Lifecycle context the proxy last received from the daemon.
    context: crate::on_demand::SharedContext,
    /// What the guest describes, kept for the next launch.
    record: Option<crate::describe_record::DescribeRecord>,
}

impl ExternalStarter {
    /// Spawns, health-checks and starts one guest.
    ///
    /// # Errors
    ///
    /// Returns the failure of any of the three as text.
    async fn spawn(&self) -> std::result::Result<crate::ExternalIntegration, String> {
        let ctx = self.context.lock().expect("on-demand context").clone();
        let mut integration = crate::ExternalIntegration::spawn_prepared(
            &self.plugin,
            &self.config,
            self.services.clone(),
            self.prepared.clone(),
            self.allow_credential_login,
        )
        .await
        .map_err(|err| err.to_string())?;
        integration.bind_plugin_instance(&self.plugin_instance_id);
        integration
            .check_health()
            .await
            .map_err(|err| err.to_string())?;
        bookclerk_integrations::Integration::start(&integration, ctx)
            .await
            .map_err(|err| err.to_string())?;
        Ok(integration)
    }
}

#[async_trait]
impl crate::activation::GuestStarter<dyn crate::on_demand::AwakeGuest> for ExternalStarter {
    async fn start_guest(
        &self,
    ) -> std::result::Result<Arc<dyn crate::on_demand::AwakeGuest>, String> {
        let started = self.spawn().await;
        note_start(
            self.record.as_ref(),
            started
                .as_ref()
                .ok()
                .map(|guest| guest.session().describe_snapshot()),
        )
        .await;
        Ok(Arc::new(started?))
    }
}

/// Everything a woken on-demand storefront needs to start again exactly as
/// the deployment first started it.
#[derive(Clone)]
struct SourceStarter {
    /// Discovered plugin the deployment spawned.
    plugin: crate::DiscoveredPlugin,
    /// Host config at the deployment spawn; a config reload respawns the
    /// deployment, replacing this starter.
    config: Config,
    /// Session services for the guest.
    services: crate::SessionServices,
    /// Resolved `open` bindings for the instance's applied revision.
    prepared: crate::PreparedOpen,
    /// Deployment instance the guest serves.
    plugin_instance_id: String,
    /// What the guest describes, kept for the next launch.
    record: Option<crate::describe_record::DescribeRecord>,
}

impl SourceStarter {
    /// Spawns and health-checks one guest.
    ///
    /// # Errors
    ///
    /// Returns the failure of either as text.
    async fn spawn(&self) -> std::result::Result<crate::ExternalSource, String> {
        let mut source = crate::ExternalSource::spawn_prepared(
            &self.plugin,
            &self.config,
            self.services.clone(),
            self.prepared.clone(),
        )
        .await
        .map_err(|err| err.to_string())?;
        source.bind_plugin_instance(&self.plugin_instance_id);
        source.check_health().await.map_err(|err| err.to_string())?;
        Ok(source)
    }
}

/// Keeps what a woken guest described for the next launch, or drops the
/// record when it did not start, so that launch starts it and reports why.
async fn note_start(
    record: Option<&crate::describe_record::DescribeRecord>,
    describe: Option<&bookclerk_plugin_abi::PluginDescribe>,
) {
    let Some(record) = record else {
        return;
    };
    match describe {
        Some(describe) => record.keep(describe).await,
        None => record.forget().await,
    }
}

#[async_trait]
impl crate::activation::GuestStarter<dyn crate::on_demand_source::AwakeSource> for SourceStarter {
    async fn start_guest(
        &self,
    ) -> std::result::Result<Arc<dyn crate::on_demand_source::AwakeSource>, String> {
        let started = self.spawn().await;
        note_start(
            self.record.as_ref(),
            started
                .as_ref()
                .ok()
                .map(|guest| guest.session().describe_snapshot()),
        )
        .await;
        Ok(Arc::new(started?))
    }
}

/// Starts a fresh storage guest when an on-demand storage proxy wakes.
struct StorageStarter {
    /// Discovered plugin the deployment spawned.
    plugin: crate::DiscoveredPlugin,
    /// Host config at the deployment spawn; a config reload respawns the
    /// deployment, replacing this starter.
    config: Config,
    /// Library store whose outbox the guest's session publishes through.
    store: LibraryStore,
    /// Resolved `open` bindings for the instance's applied revision.
    prepared: crate::PreparedOpen,
    /// Deployed instance whose webhooks back the guest's `WEBHOOKS` binding.
    instance_id: Option<bookclerk_control_plane::PluginInstanceId>,
    /// Node destinations behind the guest's `[[buckets]]` bindings, kept so
    /// a guest woken on demand gets the same buckets as its first spawn.
    buckets: Option<Arc<dyn crate::BucketBackends>>,
    /// The database plugin behind the guest's `[[databases]]`, kept so a
    /// guest woken on demand gets its databases again.
    databases: Option<crate::PluginDatabases>,
}

#[async_trait]
impl crate::activation::GuestStarter<dyn crate::on_demand_storage::AwakeStorage>
    for StorageStarter
{
    async fn start_guest(
        &self,
    ) -> std::result::Result<Arc<dyn crate::on_demand_storage::AwakeStorage>, String> {
        let spawned = crate::host::spawn_deployed_storage(
            &self.plugin,
            &self.config,
            Some(&self.store),
            self.instance_id.as_ref(),
            self.buckets.clone(),
            self.databases.clone(),
            self.prepared.clone(),
        )
        .await
        .map_err(|err| err.to_string())?;
        let parts = spawned.on_demand_parts();
        Ok(Arc::new(crate::on_demand_storage::StorageGuest {
            session: parts.session,
            backend: parts.backend,
        }))
    }
}

/// Drops the storefront registered for the instance of `request`, left by an
/// earlier version of the plugin that exported one.
async fn retire_source_side(runtime: &LiveDeploymentRuntime, request: &DeploymentSpawn) {
    runtime
        .sources
        .write()
        .await
        .remove_instance(&request.plugin_instance_id);
}

/// Spawns a storage session with the deployment's resolved bindings.
async fn spawn_storage(
    runtime: &LiveDeploymentRuntime,
    plugin: &crate::DiscoveredPlugin,
    config: &Config,
    store: &LibraryStore,
    services: crate::SessionServices,
    request: &DeploymentSpawn,
    prepared: crate::PreparedOpen,
) -> SpawnHealth {
    // The role is read again before every routing decision
    // (`DestinationRegistry::refresh_roles`), so a role stored after this
    // read still takes effect. An unreadable role spawns nothing rather
    // than a destination a drop folder meant to keep out.
    let role = match crate::host::storage_role(store, &request.plugin_instance_id).await {
        Ok(role) => role,
        Err(err) => {
            return SpawnHealth::SpawnFailed {
                detail: err.to_string(),
            }
        }
    };
    let tracked_config = prepared.bindings.config.clone();
    let tracked_secrets = prepared.bindings.secrets.clone();
    let allow_credential_login =
        crate::host_control_plane::allow_credential_login(&prepared.granted_config);
    let instance_id =
        bookclerk_control_plane::PluginInstanceId::parse(&request.plugin_instance_id).ok();
    let starter = crate::storage_activates_on_demand(&plugin.manifest).then(|| StorageStarter {
        plugin: plugin.clone(),
        config: config.clone(),
        store: store.clone(),
        prepared: prepared.clone(),
        instance_id: instance_id.clone(),
        buckets: services.buckets.clone(),
        databases: services.databases.clone(),
    });
    // A guest in the integration family too gets the deployment's services
    // (its `AI` router, socket broker and outbox), as an integration spawn
    // would; a storage-only guest keeps the storage set plus its buckets.
    let broker = deployment_socket_broker(plugin, config);
    let spawned = if plugin
        .manifest
        .families()
        .contains(&crate::PluginFamily::Integration)
    {
        crate::host::spawn_deployed_storage_with(
            plugin,
            config,
            prepared,
            crate::SessionServices {
                sockets: broker.clone(),
                ..services
            },
        )
        .await
    } else {
        // Only the buckets and databases carry over; the rest of the deployment's
        // services go before the storage-only guest starts, as they did.
        let buckets = services.buckets.clone();
        let databases = services.databases.clone();
        drop(services);
        crate::host::spawn_deployed_storage(
            plugin,
            config,
            Some(store),
            instance_id.as_ref(),
            buckets,
            databases,
            prepared,
        )
        .await
    };
    let spawned = match spawned {
        Ok(spawned) => spawned,
        Err(err) => {
            return SpawnHealth::SpawnFailed {
                detail: err.to_string(),
            };
        }
    };
    // A storage-only guest sleeps behind a proxy that keeps its place in
    // the registry; a guest that also has another family stays resident.
    if let Some(starter) = starter {
        let parts = spawned.on_demand_parts();
        let proxy = crate::OnDemandStorage::wrap(
            Arc::new(crate::on_demand_storage::StorageGuest {
                session: Arc::clone(&parts.session),
                backend: parts.backend,
            }),
            &request.plugin_instance_id,
            Box::new(starter),
            runtime.storage_idle,
        );
        let published = runtime.destinations.write().await.publish_on_demand(
            &request.plugin_instance_id,
            &parts.session,
            Arc::clone(&proxy),
            parts.settings,
            role,
        );
        if let Err(detail) = published {
            crate::OnDemandStatus::retire(proxy.as_ref()).await;
            return SpawnHealth::SpawnFailed { detail };
        }
        retire_source_side(runtime, request).await;
        runtime
            .remember(
                &request.plugin_instance_id,
                TrackedGuest {
                    process: GuestProcess::OnDemand(proxy),
                    root: request.plugin_root.clone(),
                    grant_revision: request.grant_revision.clone(),
                    version: request.installed_version(),
                    config: tracked_config,
                    secrets: tracked_secrets,
                    webhooks: Arc::new(request.approved_webhooks(&plugin.manifest)),
                },
            )
            .await;
        return SpawnHealth::Healthy;
    }
    let replaced = match register_integration_side(
        runtime,
        plugin,
        request,
        &spawned.session,
        (tracked_config.clone(), tracked_secrets.clone()),
        allow_credential_login,
        broker.as_ref(),
    )
    .await
    {
        Ok(replaced) => replaced,
        Err(detail) => return SpawnHealth::HealthFailed { detail },
    };
    let published = runtime.destinations.write().await.publish_spawned(
        &request.plugin_instance_id,
        spawned,
        role,
    );
    let session = match published {
        Ok(session) => session,
        Err(detail) => {
            undo_integration_side(runtime, &request.plugin_instance_id, replaced).await;
            return SpawnHealth::SpawnFailed { detail };
        }
    };
    retire_source_side(runtime, request).await;
    runtime
        .remember(
            &request.plugin_instance_id,
            TrackedGuest {
                process: GuestProcess::Resident(session),
                root: request.plugin_root.clone(),
                grant_revision: request.grant_revision.clone(),
                version: request.installed_version(),
                config: tracked_config,
                secrets: tracked_secrets,
                webhooks: Arc::new(request.approved_webhooks(&plugin.manifest)),
            },
        )
        .await;
    SpawnHealth::Healthy
}

#[cfg(test)]
mod open_staged_tests {
    //! Opening a staged package that has no installed version, the path a
    //! demo or `cargo dev` image takes for plugins it ships beside the host.

    use super::open_installed_plugin;

    /// Writes `manifest` as the package's `plugin.toml` in a fresh directory.
    fn staged(manifest: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("plugin.toml"), manifest).expect("write plugin.toml");
        dir
    }

    #[test]
    fn a_workerd_package_without_command_resolves_the_launcher() {
        let pkg = staged(
            r#"api_version = 3
id = "workerd_covers"
name = "Workerd covers"
version = "0.1.0"
runtime = "workerd"
entrypoints = ["mediaDownload"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"

[[modules]]
name = "index.js"
path = "index.js"
type = "js"

[capabilities.network]
mode = "deny"
"#,
        );
        std::fs::write(pkg.path().join("index.js"), "export default {};").expect("module");
        let files = tempfile::tempdir().expect("files dir");
        let opened = open_installed_plugin(pkg.path(), files.path());
        match crate::spawn_plan::locate_launcher() {
            Ok(launcher) => {
                let plugin = opened.expect("staged workerd package opens");
                assert_eq!(plugin.command, launcher);
            }
            // Without a built launcher the error names it, never a missing
            // `command`, which a workerd manifest does not have.
            Err(_) => {
                let err = opened.expect_err("no launcher to spawn through");
                assert!(!err.contains("missing command"), "{err}");
                assert!(err.contains("bookclerk-workerd"), "{err}");
            }
        }
    }

    #[test]
    fn a_native_package_whose_binary_is_absent_is_refused() {
        let pkg = staged(
            r#"api_version = 3
id = "native_gone"
name = "Native with no binary"
version = "0.1.0"
runtime = "native"
command = "guest"
entrypoints = ["mediaDownload"]

[capabilities.network]
mode = "deny"
"#,
        );
        let files = tempfile::tempdir().expect("files dir");
        let err = open_installed_plugin(pkg.path(), files.path()).expect_err("refused");
        assert!(err.contains("staged guest is missing"), "{err}");
    }
}

#[cfg(test)]
mod webhook_answer_tests {
    //! The public webhook route's view of a tracked guest.

    use std::sync::Arc;
    use std::time::Duration;

    use bookclerk_plugin_abi::{WebhookRequest, WebhookResponse};

    use super::{ExtensibleConfig, GuestProcess, LiveDeploymentRuntime, TrackedGuest};
    use crate::webhook_request::WebhookRefusal;

    /// An on-demand guest that echoes a body, fails on `fail` and never
    /// answers `hang`.
    struct Echo;

    #[async_trait::async_trait]
    impl crate::OnDemandStatus for Echo {
        fn is_retired(&self) -> bool {
            false
        }

        async fn retire(&self) {}

        fn is_awake(&self) -> bool {
            false
        }

        fn guest_pid(&self) -> Option<u32> {
            None
        }

        fn wakes(&self) -> u64 {
            0
        }

        fn idle_timeout(&self) -> Duration {
            Duration::ZERO
        }

        async fn respond_webhook(&self, request: WebhookRequest) -> crate::Result<WebhookResponse> {
            match request.body.as_slice() {
                b"fail" => Err(crate::PluginError::message("the handler's own detail")),
                b"hang" => std::future::pending().await,
                _ => Ok(WebhookResponse {
                    status: 200,
                    body: request.body,
                    ..WebhookResponse::default()
                }),
            }
        }
    }

    /// Asks `runtime`'s instance `echo` to answer `body`.
    async fn ask(
        runtime: &LiveDeploymentRuntime,
        body: &str,
    ) -> Result<WebhookResponse, WebhookRefusal> {
        let request = WebhookRequest {
            name: "commands".into(),
            body: body.as_bytes().to_vec(),
            ..WebhookRequest::default()
        };
        let wait = Duration::from_millis(200);
        runtime.respond_webhook("echo", request, wait).await
    }

    /// `CONFIG` or `SECRETS` holding `json`.
    fn document(json: &str) -> ExtensibleConfig {
        ExtensibleConfig {
            payload: json.as_bytes().to_vec(),
            ..ExtensibleConfig::default()
        }
    }

    #[tokio::test]
    async fn a_tracked_guest_answers_and_its_failures_are_told_apart() {
        let files = tempfile::tempdir().expect("tempdir");
        let runtime = crate::ingress::tests::runtime(&files).await;
        assert_eq!(ask(&runtime, "hi").await, Err(WebhookRefusal::Unavailable));
        assert!(runtime.webhook_endpoint("echo", "commands").is_none());

        let rows = serde_json::json!([
            { "name": "commands", "respond": true, "signature": {
                "scheme": "ed25519", "header": "x-signature",
                "public_key_setting": "sender_key" } },
            { "name": "notes", "signature": {
                "scheme": "hmac-sha256", "header": "x-signature",
                "secret_setting": "sender_key" } },
        ]);
        let guest = TrackedGuest {
            process: GuestProcess::OnDemand(Arc::new(Echo)),
            root: None,
            grant_revision: String::new(),
            version: None,
            config: document(r#"{"sender_key":"public"}"#),
            secrets: document(r#"{"sender_key":"shared"}"#),
            webhooks: Arc::new(serde_json::from_value(rows).expect("rows")),
        };
        runtime.remember("echo", guest).await;

        // A public key is an ordinary setting and a shared secret a sealed
        // one; neither is looked up in the other's document.
        for (name, key) in [("commands", "public"), ("notes", "shared")] {
            let endpoint = runtime.webhook_endpoint("echo", name).expect("the row");
            assert_eq!(endpoint.key.expect("key").as_slice(), key.as_bytes());
        }
        assert!(runtime.webhook_endpoint("echo", "other").is_none());
        assert_eq!(ask(&runtime, "hi").await.expect("answer").body, b"hi");
        let failed = ask(&runtime, "fail").await;
        assert_eq!(failed, Err(WebhookRefusal::Unavailable));
        assert_eq!(ask(&runtime, "hang").await, Err(WebhookRefusal::TimedOut));
    }
}
