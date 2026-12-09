//! One bootstrap for every host process.
//!
//! `bookclerk` (CLI) and `bookclerkd` open the control plane the same way:
//! bootstrap configuration → library database → secret root and host
//! identity → database-backed core domains → plugin enrollment. After that,
//! plugins are loaded only from the deployments the database says are
//! present on this node, with `CONFIG` / `SECRETS` resolved from their
//! instance documents. There is no `config.toml` path for plugin settings
//! and no process that enrolls differently from another.
//!
//! The CLI spawns guests for the lifetime of one command and does not write
//! deployment observations; the daemon's reconciler owns those.

use std::collections::HashMap;
use std::sync::Arc;

use bookclerk_config::Config;
use bookclerk_integrations::IntegrationRegistry;
use bookclerk_library::control_plane::{
    bootstrap_control_plane, default_instance_for_key, list_present_deployments_for_node,
    load_plugin_instance, overlay_core_documents, ControlPlaneSession, PluginDeployment,
    PluginInstance,
};
use bookclerk_library::LibraryStore;
use bookclerk_source::SourceRegistry;

use crate::discover::DiscoveredPlugin;
use crate::enrollment::{enroll_local_plugins, EnrolledPlugin};
use crate::host::{DatabaseRegistry, DestinationRegistry, ExternalIntegration, ExternalSource};
use crate::instance_bindings::prepare_open_for_instance;
use crate::rpc_session::SessionServices;
use crate::Result;

/// A deployment the database wants present on this node, joined with the
/// instance row and the local install it will run.
#[derive(Debug, Clone)]
pub struct PresentDeployment {
    /// Desired row.
    pub deployment: PluginDeployment,
    /// Instance the row runs.
    pub instance: PluginInstance,
    /// Install discovered on this node, when there is one.
    pub plugin: Option<DiscoveredPlugin>,
}

/// Open control plane for this process.
pub struct HostControlPlane {
    /// Bootstrap config with the database-backed domains overlaid.
    pub config: Config,
    /// Database adapters discovered for bootstrap.
    pub database_registry: DatabaseRegistry,
    /// Open library.
    pub store: LibraryStore,
    /// Node identity, library id, and core documents.
    pub session: ControlPlaneSession,
    /// Plugins enrolled on this pass.
    pub enrolled: Vec<EnrolledPlugin>,
    /// Deployments desired present on this node, in deployment-id order.
    pub present: Vec<PresentDeployment>,
    /// Default instance id per plugin key, for routing a bare key.
    pub default_instances: HashMap<String, String>,
    /// Guests of plugins in several families, by plugin instance id: each is
    /// spawned once and shared by every registry this process loads, so the
    /// integration side runs on the registry entrypoint's session.
    pub(crate) shared: tokio::sync::Mutex<HashMap<String, SharedGuest>>,
}

/// A guest whose session serves a registry entrypoint and the integration
/// family together.
#[derive(Clone)]
pub(crate) enum SharedGuest {
    /// A storefront that also belongs to the integration family.
    Source(Arc<ExternalSource>, OpenedWith),
    /// A storage plugin that also belongs to the integration family.
    Storage(crate::host::SpawnedDestination, OpenedWith),
}

impl SharedGuest {
    /// The session both registries call.
    fn session(&self) -> &Arc<crate::rpc_session::PluginSession> {
        match self {
            Self::Source(source, _) => source.session(),
            Self::Storage(spawned, _) => &spawned.session,
        }
    }

    /// What the session's `open` received.
    fn opened(&self) -> &OpenedWith {
        match self {
            Self::Source(_, opened) | Self::Storage(_, opened) => opened,
        }
    }
}

/// The `open` payloads and grant a shared guest started with, which its
/// integration side reports as its own.
#[derive(Clone)]
pub(crate) struct OpenedWith {
    /// `CONFIG` passed to `open`.
    config: bookclerk_plugin_sdk::ExtensibleConfig,
    /// `SECRETS` passed to `open`.
    secrets: bookclerk_plugin_sdk::ExtensibleConfig,
    /// Whether the host may call the guest's credential login.
    allow_credential_login: bool,
}

/// True when a plugin with `manifest` exports a registry entrypoint this
/// process loads (`storefront` or `storage`) and also belongs to the
/// integration family, so one guest serves both registries.
fn shares_session(manifest: &crate::PluginManifest) -> bool {
    (manifest.has_entrypoint(crate::Entrypoint::Storefront)
        || manifest.has_entrypoint(crate::Entrypoint::Storage))
        && manifest
            .families()
            .contains(&crate::PluginFamily::Integration)
}

/// True when the storage side of a plugin with `manifest` runs on its
/// [`shares_session`] guest. A plugin that is also a storefront shares its
/// guest with the source registry, which has no storage side, so its
/// storage runs in a guest of its own, as before guests were shared, rather
/// than going missing.
fn storage_shares_guest(manifest: &crate::PluginManifest) -> bool {
    shares_session(manifest) && !manifest.has_entrypoint(crate::Entrypoint::Storefront)
}

/// Opens the library database and the control plane for `config`.
///
/// # Errors
///
/// Returns an error when the database cannot be opened, the secret root or
/// node identity cannot be established, or enrollment fails as a whole.
pub async fn open_host_control_plane(config: &Config) -> Result<HostControlPlane> {
    let database_registry = crate::load_external_database(config).await?;
    let store = crate::open_library_store(config, &database_registry)
        .await
        .map_err(library_err)?;
    open_host_control_plane_with_store(config, database_registry, store).await
}

/// [`open_host_control_plane`] on a library that is already open.
///
/// The daemon's config reload uses this so it does not reopen the database.
///
/// # Errors
///
/// Returns an error when bootstrap or enrollment fails.
pub async fn open_host_control_plane_with_store(
    config: &Config,
    database_registry: DatabaseRegistry,
    store: LibraryStore,
) -> Result<HostControlPlane> {
    let mut config = config.clone();
    if let Some(active) = database_registry.active() {
        active.bind_runtime_config(&mut config);
    }
    let NodeEnrollment {
        config,
        session,
        enrolled,
    } = enroll_node(&config, &store).await?;
    let (present, default_instances) =
        present_deployments(&store, &session.node.node_id, &enrolled).await?;
    Ok(HostControlPlane {
        config,
        database_registry,
        store,
        session,
        enrolled,
        present,
        default_instances,
        shared: tokio::sync::Mutex::default(),
    })
}

/// Result of [`enroll_node`]: the bootstrap half of a host control plane.
pub struct NodeEnrollment {
    /// Bootstrap config with the database-backed domains overlaid.
    pub config: Config,
    /// Node identity, library id, and core documents.
    pub session: ControlPlaneSession,
    /// Plugins enrolled on this pass.
    pub enrolled: Vec<EnrolledPlugin>,
}

/// Bootstraps the control plane on an open library and enrolls every local
/// plugin, without loading any guest.
///
/// The daemon's config reload uses this: guests stay with the deployment
/// reconciler, which picks up the enrolled deployments on its next pass.
///
/// # Errors
///
/// Returns an error when the secret root or node identity cannot be
/// established, or enrollment fails as a whole.
pub async fn enroll_node(config: &Config, store: &LibraryStore) -> Result<NodeEnrollment> {
    let mut config = config.clone();
    let paths = config.paths().clone();
    let scratch_dir = config.download_cache_dir();
    let session = bootstrap_control_plane(
        store,
        &paths.files_dir,
        &scratch_dir,
        config.auth_password().as_deref(),
        &config,
    )
    .await
    .map_err(|err| crate::PluginError::message(err.to_string()))?;
    overlay_core_documents(&mut config, &session);
    let enrolled = enroll_local_plugins(store, &config, &session.node.node_id).await?;
    Ok(NodeEnrollment {
        config,
        session,
        enrolled,
    })
}

/// Joins present deployment rows with instances and discovered installs.
async fn present_deployments(
    store: &LibraryStore,
    node_id: &str,
    enrolled: &[EnrolledPlugin],
) -> Result<(Vec<PresentDeployment>, HashMap<String, String>)> {
    let by_key: HashMap<&str, &DiscoveredPlugin> = enrolled
        .iter()
        .map(|one| (one.plugin.plugin_key().canonical(), &one.plugin))
        .collect();
    let rows = list_present_deployments_for_node(store, node_id)
        .await
        .map_err(library_err)?;
    let mut present = Vec::with_capacity(rows.len());
    let mut default_instances = HashMap::new();
    for deployment in rows {
        let Some(instance) = load_plugin_instance(store, &deployment.plugin_instance_id)
            .await
            .map_err(library_err)?
        else {
            continue;
        };
        if !default_instances.contains_key(&instance.plugin_key) {
            if let Some(default) = default_instance_for_key(store, &instance.plugin_key)
                .await
                .map_err(library_err)?
            {
                default_instances.insert(instance.plugin_key.clone(), default.id.to_string());
            }
        }
        let plugin = by_key
            .get(instance.plugin_key.as_str())
            .map(|p| (*p).clone());
        present.push(PresentDeployment {
            deployment,
            instance,
            plugin,
        });
    }
    Ok((present, default_instances))
}

impl HostControlPlane {
    /// This node's id.
    #[must_use]
    pub fn node_id(&self) -> &str {
        &self.session.node.node_id
    }

    /// Present deployments whose plugin is installed here and exports `entrypoint`.
    fn present_with(
        &self,
        entrypoint: crate::Entrypoint,
    ) -> impl Iterator<Item = (&PresentDeployment, &DiscoveredPlugin)> {
        self.present.iter().filter_map(move |row| {
            let plugin = row.plugin.as_ref()?;
            plugin
                .manifest
                .has_entrypoint(entrypoint)
                .then_some((row, plugin))
        })
    }

    /// Present deployments whose plugin is installed here and is an integration.
    fn present_integrations(
        &self,
    ) -> impl Iterator<Item = (&PresentDeployment, &DiscoveredPlugin)> {
        self.present.iter().filter_map(|row| {
            let plugin = row.plugin.as_ref()?;
            (plugin
                .manifest
                .has_entrypoint(crate::Entrypoint::RemoteLibrary)
                || plugin
                    .manifest
                    .families()
                    .contains(&crate::PluginFamily::Integration))
            .then_some((row, plugin))
        })
    }

    /// The guest of a plugin in several families for `row`, spawned on the
    /// first call through its registry entrypoint and the same guest on
    /// every later one, whichever registry asks.
    ///
    /// A storefront spawns as [`ExternalSource`] with `services`; a storage
    /// plugin spawns as a destination, which builds its own services.
    ///
    /// # Errors
    ///
    /// Returns an error when the guest cannot start or `open` fails.
    async fn shared_guest(
        &self,
        row: &PresentDeployment,
        plugin: &DiscoveredPlugin,
        services: &SessionServices,
        prepared: crate::instance_bindings::PreparedOpen,
    ) -> Result<SharedGuest> {
        let mut shared = self.shared.lock().await;
        if let Some(guest) = shared.get(row.instance.id.as_str()) {
            return Ok(guest.clone());
        }
        let opened = OpenedWith {
            config: prepared.bindings.config.clone(),
            secrets: prepared.bindings.secrets.clone(),
            allow_credential_login: allow_credential_login(&prepared.granted_config),
        };
        let guest = if plugin
            .manifest
            .has_entrypoint(crate::Entrypoint::Storefront)
        {
            let mut source =
                ExternalSource::spawn_prepared(plugin, &self.config, services.clone(), prepared)
                    .await?;
            source.bind_plugin_instance(row.instance.id.as_str());
            SharedGuest::Source(Arc::new(source), opened)
        } else {
            // The integration side runs on this session, so it gets the
            // command's services, as an integration spawn would.
            let services = SessionServices {
                event_outbox: services
                    .event_outbox
                    .clone()
                    .or_else(|| Some(self.store.clone())),
                webhooks: Some(row.instance.id.clone()),
                ..services.clone()
            };
            let spawned =
                crate::host::spawn_deployed_storage_with(plugin, &self.config, prepared, services)
                    .await?;
            SharedGuest::Storage(spawned, opened)
        };
        shared.insert(row.instance.id.to_string(), guest.clone());
        Ok(guest)
    }

    /// Spawns every present storefront deployment and registers it under its
    /// instance id, with the plugin's default instance recorded for routing.
    ///
    /// A guest that fails to start is logged and skipped so the rest of the
    /// command still runs.
    ///
    /// # Errors
    ///
    /// Returns an error when the files directory is unavailable.
    pub async fn load_sources(&self, services: &SessionServices) -> Result<SourceRegistry> {
        let files_dir = self.config.paths().files_dir.clone();
        let mut registry = SourceRegistry::new();
        for (row, plugin) in self.present_with(crate::Entrypoint::Storefront) {
            let prepared =
                match prepare_open_for_instance(&self.store, &files_dir, plugin, &row.instance.id)
                    .await
                {
                    Ok(prepared) => prepared,
                    Err(err) => {
                        tracing::warn!(
                            id = %plugin.manifest.id,
                            plugin_instance_id = %row.instance.id,
                            %err,
                            "skipping storefront: instance bindings did not resolve"
                        );
                        continue;
                    }
                };
            if shares_session(&plugin.manifest) {
                match self.shared_guest(row, plugin, services, prepared).await {
                    Ok(SharedGuest::Source(source, _)) => registry.register(source),
                    Ok(SharedGuest::Storage(..)) => {}
                    Err(err) => tracing::warn!(
                        id = %plugin.manifest.id,
                        plugin_instance_id = %row.instance.id,
                        %err,
                        "skipping storefront: guest failed to start"
                    ),
                }
                continue;
            }
            match ExternalSource::spawn_prepared(plugin, &self.config, services.clone(), prepared)
                .await
            {
                Ok(mut source) => {
                    source.bind_plugin_instance(row.instance.id.as_str());
                    registry.register(Arc::new(source));
                }
                Err(err) => tracing::warn!(
                    id = %plugin.manifest.id,
                    plugin_instance_id = %row.instance.id,
                    %err,
                    "skipping storefront: guest failed to start"
                ),
            }
        }
        for (key, instance) in &self.default_instances {
            registry.set_default_instance(key, instance);
        }
        Ok(registry)
    }

    /// Spawns every present integration deployment.
    ///
    /// # Errors
    ///
    /// Returns an error when the files directory is unavailable.
    pub async fn load_integrations(
        &self,
        services: &SessionServices,
    ) -> Result<IntegrationRegistry> {
        let files_dir = self.config.paths().files_dir.clone();
        let mut registry = IntegrationRegistry::new();
        for (row, plugin) in self.present_integrations() {
            let prepared =
                match prepare_open_for_instance(&self.store, &files_dir, plugin, &row.instance.id)
                    .await
                {
                    Ok(prepared) => prepared,
                    Err(err) => {
                        tracing::warn!(
                            id = %plugin.manifest.id,
                            plugin_instance_id = %row.instance.id,
                            %err,
                            "skipping integration: instance bindings did not resolve"
                        );
                        continue;
                    }
                };
            if shares_session(&plugin.manifest) {
                match self.shared_guest(row, plugin, services, prepared).await {
                    Ok(shared) => {
                        let opened = shared.opened().clone();
                        let mut integration = ExternalIntegration::on_session(
                            plugin,
                            Arc::clone(shared.session()),
                            opened.config,
                            opened.secrets,
                            opened.allow_credential_login,
                        );
                        integration.bind_plugin_instance(row.instance.id.as_str());
                        registry.register(Arc::new(integration));
                    }
                    Err(err) => tracing::warn!(
                        id = %plugin.manifest.id,
                        plugin_instance_id = %row.instance.id,
                        %err,
                        "skipping integration: guest failed to start"
                    ),
                }
                continue;
            }
            let allow_credential_login = allow_credential_login(&prepared.granted_config);
            match ExternalIntegration::spawn_prepared(
                plugin,
                &self.config,
                services.clone(),
                prepared,
                allow_credential_login,
            )
            .await
            {
                Ok(mut integration) => {
                    integration.bind_plugin_instance(row.instance.id.as_str());
                    registry.register(Arc::new(integration));
                }
                Err(err) => tracing::warn!(
                    id = %plugin.manifest.id,
                    plugin_instance_id = %row.instance.id,
                    %err,
                    "skipping integration: guest failed to start"
                ),
            }
        }
        Ok(registry)
    }

    /// Spawns every present storage deployment.
    ///
    /// # Errors
    ///
    /// Returns an error when a present destination guest cannot start: a
    /// destination the database wants here that does not come up would
    /// otherwise silently drop acquire output.
    pub async fn load_destinations(&self) -> Result<DestinationRegistry> {
        let files_dir = self.config.paths().files_dir.clone();
        let mut registry = DestinationRegistry::default();
        for (row, plugin) in self.present_with(crate::Entrypoint::Storage) {
            let prepared =
                prepare_open_for_instance(&self.store, &files_dir, plugin, &row.instance.id)
                    .await?;
            let role = crate::host::storage_role(&self.store, row.instance.id.as_str()).await?;
            let spawned = if storage_shares_guest(&plugin.manifest) {
                let services = SessionServices::from_outbox(Some(&self.store));
                match self.shared_guest(row, plugin, &services, prepared).await? {
                    SharedGuest::Storage(spawned, _) => spawned,
                    SharedGuest::Source(..) => {
                        return Err(crate::PluginError::message(format!(
                            "plugin `{}` shares a storefront guest but declares no storefront",
                            plugin.manifest.id
                        )));
                    }
                }
            } else {
                crate::host::spawn_deployed_storage(
                    plugin,
                    &self.config,
                    Some(&self.store),
                    Some(&row.instance.id),
                    // This host is building its destination registry, so
                    // there is none yet to serve buckets from.
                    None,
                    prepared,
                )
                .await?
            };
            registry
                .publish_spawned(row.instance.id.as_str(), spawned, role)
                .map_err(crate::PluginError::message)?;
        }
        Ok(registry)
    }
}

/// `allow_credential_login` from the resolved `CONFIG`; absent means allowed.
#[must_use]
pub fn allow_credential_login(granted_config: &serde_json::Value) -> bool {
    granted_config
        .get("allow_credential_login")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}

/// Loads an already-open host control plane's deployments again, for callers
/// that changed desired state and want a fresh view without re-enrolling.
///
/// # Errors
///
/// Returns an error when the deployment table cannot be read.
pub async fn refresh_present(
    store: &LibraryStore,
    node_id: &str,
    enrolled: &[EnrolledPlugin],
) -> Result<(Vec<PresentDeployment>, HashMap<String, String>)> {
    present_deployments(store, node_id, enrolled).await
}

/// Maps a library error onto the host error type.
fn library_err(err: bookclerk_library::LibraryError) -> crate::PluginError {
    crate::PluginError::message(err.to_string())
}

#[cfg(test)]
mod tests {
    //! Which plugins share one guest between registries.

    use super::{shares_session, storage_shares_guest};

    /// Parses a minimal manifest with `entrypoints` and `extra` tables.
    fn manifest(entrypoints: &str, extra: &str) -> crate::PluginManifest {
        crate::PluginManifest::parse(&format!(
            "api_version = 3\nid = \"probe\"\nversion = \"0.1.0\"\nruntime = \"native\"\n\
             command = \"./probe\"\nentrypoints = [{entrypoints}]\n\
             media = {{ works = [\"book\"], lists = [\"audio\"], fetches = [\"audio\"] }}\n\
             \n[capabilities.network]\nmode = \"deny\"\n{extra}"
        ))
        .expect("manifest parses")
    }

    #[test]
    fn a_registry_plugin_that_consumes_events_shares_its_guest() {
        let consumer = "\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n";
        assert!(shares_session(&manifest("\"storefront\"", consumer)));
        assert!(!shares_session(&manifest("\"storefront\"", "")));
    }

    #[test]
    fn a_storefront_keeps_its_storage_in_a_guest_of_its_own() {
        let consumer = "\n[[events.consumers]]\ntype = \"book_acquired\"\nschema_versions = [1]\n";
        let storage = |extra: &str| {
            crate::PluginManifest::parse(&format!(
                "api_version = 3\nid = \"probe\"\nversion = \"0.1.0\"\nruntime = \"native\"\n\
                 command = \"./probe\"\nentrypoints = [\"storage\"]\n\
                 \n[capabilities.network]\nmode = \"deny\"\n{extra}"
            ))
            .expect("storage manifest parses")
        };
        assert!(storage_shares_guest(&storage(consumer)));
        assert!(!storage_shares_guest(&storage("")));
        assert!(!storage_shares_guest(&manifest(
            "\"storefront\", \"storage\"",
            consumer
        )));
    }
}
