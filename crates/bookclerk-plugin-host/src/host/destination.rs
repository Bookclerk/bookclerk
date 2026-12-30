//! [`StorageBackend`] adapter over an external output plugin process.
//!
//! Destinations speak Cap'n Proto `api_version = 3` only and are spawned for
//! a plugin instance whose document supplies bucket, prefix, and endpoint.
//! The host never grants the guest filesystem access to acquire scratch or
//! the output library. Credentials travel in `SECRETS`, never in `CONFIG`.

use std::sync::Arc;

use bookclerk_config::{
    AfterIngest, Config, DestinationId, DestinationNaming, IntakeSettings, NamingProfile,
};
use bookclerk_storage::StorageBackend;

use crate::discover::DiscoveredPlugin;
use crate::on_demand_storage::{HeldSession, OnDemandStorage};
use crate::rpc_session::{PluginSession, PluginStorage};
use crate::Result as PluginResult;

/// A storage guest that has been spawned and not yet published.
#[derive(Clone)]
pub(crate) struct SpawnedDestination {
    /// Guest session.
    pub session: Arc<PluginSession>,
    /// Storage backend over `session`.
    backend: Arc<dyn StorageBackend>,
    /// Key layout from the instance document.
    settings: DestinationSettings,
}

/// The parts of a spawned storage guest an on-demand proxy wraps.
pub(crate) struct OnDemandParts {
    /// Guest session.
    pub session: Arc<PluginSession>,
    /// Storage backend over `session`.
    pub backend: Arc<dyn StorageBackend>,
    /// Key layout from the instance document.
    pub settings: DestinationSettings,
}

impl SpawnedDestination {
    /// The storage side of a guest another registry entrypoint spawned (a
    /// storefront), on that guest's opened session.
    ///
    /// Such a guest is never the platform's own filesystem output, which
    /// has a spawn path of its own, so it gets a generic storage backend.
    ///
    /// # Arguments
    ///
    /// * `session` - The opened guest session.
    /// * `settings` - Key layout the guest was opened with, from
    ///   [`DestinationSettings::of_prepared`].
    #[must_use]
    pub(crate) fn on_session(session: Arc<PluginSession>, settings: DestinationSettings) -> Self {
        Self {
            backend: Arc::new(PluginStorage::new(Arc::clone(&session))),
            session,
            settings,
        }
    }

    /// Splits a storage guest into the parts an on-demand proxy wraps.
    #[must_use]
    pub(crate) fn on_demand_parts(self) -> OnDemandParts {
        OnDemandParts {
            session: self.session,
            backend: self.backend,
            settings: self.settings,
        }
    }
}

/// What the host does with a deployed storage instance.
///
/// The role comes from the instance's `core.intake` document. It is read
/// when the guest starts and again by
/// [`DestinationRegistry::refresh_roles`] before every routing decision,
/// so the registered role follows the stored one even when the document
/// changes after the guest was published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageRole {
    /// An acquire destination: acquired books are written to it.
    Destination,
    /// A drop folder: the host lists it and ingests what lands there, and
    /// never writes acquired books to it.
    Intake,
}

/// Reads the role of the storage instance `plugin_instance_id`.
///
/// # Errors
///
/// Returns an error when the instance's `core.intake` document cannot be
/// read or is invalid; the guest is then not published, rather than
/// published as a destination a drop folder's settings may have meant to
/// keep acquired books out of.
pub async fn storage_role(
    store: &bookclerk_library::LibraryStore,
    plugin_instance_id: &str,
) -> PluginResult<StorageRole> {
    let settings = bookclerk_control_plane::intake_settings(store, plugin_instance_id)
        .await
        .map_err(|err| {
            crate::PluginError::message(format!(
                "storage instance {plugin_instance_id}: cannot read its role: {err}"
            ))
        })?;
    Ok(match settings {
        Some(_) => StorageRole::Intake,
        None => StorageRole::Destination,
    })
}

/// The role a deployed slot is registered under, shared by the slot's
/// copies so a refresh reaches every registry that holds it.
#[derive(Debug)]
struct RoleCell(std::sync::RwLock<RegisteredRole>);

/// A slot's registered role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegisteredRole {
    /// The role the stored document gave when last read.
    Known(StorageRole),
    /// The document could not be read at the last refresh: the slot is
    /// neither a destination nor a drop folder until it can, so nothing is
    /// written to a folder a drop folder setting may mean to keep acquired
    /// books out of.
    Unreadable,
}

impl RoleCell {
    /// A cell holding `role`.
    fn new(role: StorageRole) -> Arc<Self> {
        Arc::new(Self(std::sync::RwLock::new(RegisteredRole::Known(role))))
    }

    /// The registered role, `None` while it is unreadable.
    fn get(&self) -> Option<StorageRole> {
        match *self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            RegisteredRole::Known(role) => Some(role),
            RegisteredRole::Unreadable => None,
        }
    }

    /// Records the role a refresh read.
    fn set(&self, role: RegisteredRole) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = role;
    }
}

/// One deployed drop folder as the intake runner sees it.
#[derive(Clone)]
pub struct DeployedIntake {
    /// The drop folder's plugin instance id.
    pub id: DestinationId,
    /// Storage backend over the folder's guest.
    pub backend: Arc<dyn StorageBackend>,
    /// Key layout from the instance document (its `prefix`).
    pub settings: DestinationSettings,
}

/// One deployed destination as acquire sees it.
#[derive(Clone)]
pub struct DeployedDestination {
    /// The destination's id: its plugin instance id.
    pub id: DestinationId,
    /// Storage backend over the destination's guest.
    pub backend: Arc<dyn StorageBackend>,
    /// Key layout from the instance document.
    pub settings: DestinationSettings,
}

/// Key layout settings the host reads from a deployed destination's instance
/// document: a storage plugin declares `prefix` and the naming overrides
/// as `[[settings]]`, and acquire needs them to plan storage keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DestinationSettings {
    /// Key prefix under the destination root or bucket.
    pub prefix: String,
    /// Naming overrides; unset values inherit global `[output]`.
    pub naming: DestinationNaming,
    /// The instance document revision the guest was opened with (0 when
    /// unknown). A branch upload's grant pins it, so a configuration change
    /// between the grant's files (a moved `root`, another bucket) refuses
    /// the rest instead of splitting the title across two backends.
    pub config_revision: i64,
    /// Whether the host verified the installed platform filesystem backend at spawn.
    platform_filesystem: bool,
}

impl DestinationSettings {
    /// The layout settings and document revision `prepared` opens a guest
    /// with.
    #[must_use]
    pub(crate) fn of_prepared(prepared: &crate::instance_bindings::PreparedOpen) -> Self {
        Self {
            config_revision: prepared.config_revision,
            ..Self::from_granted_config(&prepared.granted_config)
        }
    }

    /// Reads the layout settings from a resolved `CONFIG` object.
    #[must_use]
    pub fn from_granted_config(granted: &serde_json::Value) -> Self {
        let text = |key: &str| {
            granted
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        Self {
            prefix: text("prefix").unwrap_or_default(),
            naming: DestinationNaming {
                naming_profile: text("naming_profile")
                    .as_deref()
                    .and_then(NamingProfile::parse),
                folder_template: text("folder_template"),
                file_template: text("file_template"),
                chapter_file_template: text("chapter_file_template"),
            },
            config_revision: 0,
            platform_filesystem: false,
        }
    }

    /// Applies the drop folder policy supported by this deployment.
    ///
    /// Bucket cleanup needs a provider-enforced delete that this instance's
    /// service was found to keep, not only one its plugin declares. Without
    /// it the source stays in place, including unsuccessful imports and old archives.
    #[must_use]
    pub fn effective_intake(
        &self,
        mut settings: IntakeSettings,
        capabilities: bookclerk_storage::StorageCapabilities,
    ) -> IntakeSettings {
        if !self.platform_filesystem && !capabilities.delete_if_match {
            settings.after_ingest = AfterIngest::Leave;
            settings.prune_imported_days = None;
        }
        settings
    }
}

/// The identity of a guest session, kept while an on-demand guest sleeps so
/// session lookups still match it.
struct SessionIdentity {
    /// Owning account of the session.
    account_id: String,
    /// Plugin-instance key the session was spawned under.
    instance_key: String,
    /// Plugin id of the session.
    id: String,
    /// Display alias of the session.
    alias: String,
}

impl SessionIdentity {
    /// Copies the identity of a running session.
    fn of(session: &PluginSession) -> Self {
        Self {
            account_id: session.account_id().to_string(),
            instance_key: session.instance_key().to_string(),
            id: session.id().to_string(),
            alias: session.alias().to_string(),
        }
    }
}

/// How a deployed slot reaches its guest.
#[derive(Clone)]
enum SlotGuest {
    /// A session that runs until the deployment is retired.
    Resident(Arc<PluginSession>),
    /// A proxy that starts the guest on a call and stops it when idle. The
    /// slot holds no session, so a sleeping guest's process can end.
    OnDemand {
        /// The storage proxy.
        proxy: Arc<OnDemandStorage>,
        /// The session identity captured from the first guest.
        identity: Arc<SessionIdentity>,
    },
}

impl SlotGuest {
    /// Account the guest serves storage lookups for: its session's owning
    /// account, except that a guest in the integration family too runs
    /// under the host-shared isolation key ([`storage_account`]) and still
    /// answers the operator's lookups.
    fn account_id(&self) -> &str {
        match self {
            Self::Resident(session) if session.account_id() == crate::HOST_SHARED_ACCOUNT => {
                crate::OPERATOR_ACCOUNT
            }
            Self::Resident(session) => session.account_id(),
            Self::OnDemand { identity, .. } => &identity.account_id,
        }
    }

    /// Plugin-instance key of the guest's session.
    fn instance_key(&self) -> &str {
        match self {
            Self::Resident(session) => session.instance_key(),
            Self::OnDemand { identity, .. } => &identity.instance_key,
        }
    }

    /// True when `plugin_id` names this guest by id or alias.
    fn matches(&self, plugin_id: &str) -> bool {
        match self {
            Self::Resident(session) => {
                crate::identity_matches_occupancy(session.id(), session.alias(), plugin_id)
            }
            Self::OnDemand { identity, .. } => {
                crate::identity_matches_occupancy(&identity.id, &identity.alias, plugin_id)
            }
        }
    }

    /// True when both reach the same guest.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Resident(a), Self::Resident(b)) => Arc::ptr_eq(a, b),
            (Self::OnDemand { proxy: a, .. }, Self::OnDemand { proxy: b, .. }) => Arc::ptr_eq(a, b),
            (Self::Resident(_), Self::OnDemand { .. })
            | (Self::OnDemand { .. }, Self::Resident(_)) => false,
        }
    }

    /// A handle a caller can lend the guest's session from.
    fn handle(&self) -> DestinationSession {
        match self {
            Self::Resident(session) => DestinationSession::Resident(Arc::clone(session)),
            Self::OnDemand { proxy, .. } => DestinationSession::OnDemand(Arc::clone(proxy)),
        }
    }
}

/// A deployed destination's guest, as handed to a job that calls the
/// guest's entrypoints directly.
#[derive(Clone)]
pub enum DestinationSession {
    /// A guest that is always running.
    Resident(Arc<PluginSession>),
    /// A guest that sleeps while idle; [`Self::lend`] starts it.
    OnDemand(Arc<OnDemandStorage>),
}

impl DestinationSession {
    /// The guest's session, starting the guest when it sleeps; it stays
    /// awake until the returned value is dropped.
    ///
    /// # Errors
    ///
    /// Returns an error when an on-demand guest was retired or cannot start.
    pub async fn lend(&self) -> std::result::Result<HeldSession, String> {
        match self {
            Self::Resident(session) => Ok(HeldSession::resident(Arc::clone(session))),
            Self::OnDemand(proxy) => proxy.session().await,
        }
    }
}

/// One reconciler-spawned destination, addressed by plugin instance id.
#[derive(Clone)]
struct DeployedSlot {
    /// How the slot reaches its guest.
    guest: SlotGuest,
    /// Storage backend over the guest.
    backend: Arc<dyn StorageBackend>,
    /// The destination's id: the plugin instance id the slot is keyed by.
    id: DestinationId,
    /// Key layout from the instance document.
    settings: DestinationSettings,
    /// Destination or drop folder, as last read from the stored role.
    role: Arc<RoleCell>,
}

/// Long-lived external output plugins loaded at host startup.
#[derive(Default, Clone)]
pub struct DestinationRegistry {
    /// Sessions keyed by plugin instance id.
    ///
    /// Two instances of one plugin key each keep their own guest. Reload
    /// copies these slots.
    deployed: std::collections::HashMap<String, DeployedSlot>,
}

impl DestinationRegistry {
    /// The storage backend of the destination deployed under plugin
    /// instance id `id`, or `None` when no destination (a drop folder is
    /// not one) is deployed under it.
    #[must_use]
    pub fn destination_backend(&self, id: &str) -> Option<Arc<dyn StorageBackend>> {
        self.deployed
            .get(id)
            .filter(|slot| slot.role.get() == Some(StorageRole::Destination))
            .map(|slot| Arc::clone(&slot.backend))
    }

    /// Every deployed destination, one per plugin instance, by id. No kind
    /// of storage plugin comes first: each translates the host's keys
    /// itself.
    ///
    /// Several instances of one plugin are separate destinations. Drop
    /// folders ([`StorageRole::Intake`]) are not destinations and are left
    /// out; see [`Self::intakes`].
    #[must_use]
    pub fn destinations(&self) -> Vec<DeployedDestination> {
        let mut out: Vec<DeployedDestination> = self
            .deployed
            .values()
            .filter(|slot| slot.role.get() == Some(StorageRole::Destination))
            .map(|slot| DeployedDestination {
                id: slot.id.clone(),
                backend: Arc::clone(&slot.backend),
                settings: slot.settings.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Reads every deployed slot's role from its stored `core.intake`
    /// document again, so [`Self::destinations`] and [`Self::intakes`]
    /// answer by the role stored now rather than the one the guest started
    /// under. A slot whose document cannot be read drops out of both until
    /// a later refresh reads it.
    ///
    /// Call it before a routing decision: an acquire choosing where to
    /// write, the drop folder runner choosing what to list.
    pub async fn refresh_roles(&self, store: &bookclerk_library::LibraryStore) {
        let slots: Vec<(String, Arc<RoleCell>)> = self
            .deployed
            .iter()
            .map(|(id, slot)| (id.clone(), Arc::clone(&slot.role)))
            .collect();
        for (id, cell) in slots {
            let role = match storage_role(store, &id).await {
                Ok(role) => RegisteredRole::Known(role),
                Err(err) => {
                    tracing::warn!(
                        plugin_instance_id = %id,
                        error = %err,
                        "storage role unreadable; the instance is neither a destination nor a drop folder until it can be read"
                    );
                    RegisteredRole::Unreadable
                }
            };
            cell.set(role);
        }
    }

    /// Every deployed drop folder, sorted by id.
    #[must_use]
    pub fn intakes(&self) -> Vec<DeployedIntake> {
        let mut out: Vec<DeployedIntake> = self
            .deployed
            .values()
            .filter(|slot| slot.role.get() == Some(StorageRole::Intake))
            .map(|slot| DeployedIntake {
                id: slot.id.clone(),
                backend: Arc::clone(&slot.backend),
                settings: slot.settings.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Plugin session for `plugin_id` and `account_id`, when that guest was loaded.
    ///
    /// `plugin_id` may be the canonical PluginKey (how sessions are stored) or
    /// a display alias. Aliases are installation-unique; two occupants sharing
    /// an alias is invalid state and fails closed rather than returning a twin.
    #[must_use]
    pub fn plugin_session(&self, plugin_id: &str, account_id: &str) -> Option<DestinationSession> {
        self.require_plugin_session(plugin_id, account_id).ok()
    }

    /// [`Self::plugin_session`] that reports same-key ambiguity.
    ///
    /// # Errors
    ///
    /// Returns an error when no guest is loaded, or when more than one session
    /// matches `plugin_id`.
    pub fn require_plugin_session(
        &self,
        plugin_id: &str,
        account_id: &str,
    ) -> std::result::Result<DestinationSession, String> {
        if let Some(slot) = self.deployed.get(plugin_id) {
            if slot.guest.account_id() == account_id {
                return Ok(slot.guest.handle());
            }
        }
        let mut hits: Vec<&SlotGuest> = Vec::new();
        for slot in self.deployed.values() {
            let guest = &slot.guest;
            if hits.iter().any(|existing| existing.same(guest)) {
                continue;
            }
            let exact = guest.instance_key() == crate::plugin_instance_key(plugin_id, account_id);
            let alias = guest.account_id() == account_id && guest.matches(plugin_id);
            if exact || alias {
                hits.push(guest);
            }
        }
        match hits.len() {
            1 => Ok(hits[0].handle()),
            0 => Err(format!(
                "no plugin session for plugin `{plugin_id}` (guest not loaded)"
            )),
            count => Err(format!(
                "plugin `{plugin_id}` matches {count} destination sessions; pass a plugin instance id. candidates: {}",
                hits.iter()
                    .map(|guest| guest.instance_key())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Records a reconciler-spawned guest under `plugin_instance_id`, which
    /// is also the destination's id.
    ///
    /// # Errors
    ///
    /// Returns an error when `plugin_instance_id` is not a valid
    /// destination id; nothing is recorded then.
    fn note_deployed_instance(
        &mut self,
        plugin_instance_id: &str,
        guest: SlotGuest,
        backend: Arc<dyn StorageBackend>,
        settings: DestinationSettings,
        role: StorageRole,
    ) -> std::result::Result<(), String> {
        let id = DestinationId::new(plugin_instance_id)?;
        self.deployed.insert(
            plugin_instance_id.to_string(),
            DeployedSlot {
                guest,
                backend,
                id,
                settings,
                role: RoleCell::new(role),
            },
        );
        Ok(())
    }

    /// Drops the deployed slot for `plugin_instance_id`.
    ///
    /// The session is dropped with the slot. Callers that still track the
    /// guest separately must drop that handle too, or the process stays up.
    pub(crate) fn remove_deployed(&mut self, plugin_instance_id: &str) {
        self.deployed.remove(plugin_instance_id);
    }

    /// Records `spawned` as the destination `plugin_instance_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when `plugin_instance_id` is not a valid
    /// destination id. The session is dropped then, so the process exits,
    /// and the error becomes the observation.
    pub(crate) fn publish_spawned(
        &mut self,
        plugin_instance_id: &str,
        spawned: SpawnedDestination,
        role: StorageRole,
    ) -> std::result::Result<Arc<PluginSession>, String> {
        self.note_deployed_instance(
            plugin_instance_id,
            SlotGuest::Resident(Arc::clone(&spawned.session)),
            spawned.backend,
            spawned.settings,
            role,
        )?;
        Ok(spawned.session)
    }

    /// Records an on-demand storage proxy as the destination
    /// `plugin_instance_id`.
    ///
    /// `first` is the guest the deployment started; its session identity is
    /// kept for session lookups while the guest sleeps, and the slot keeps
    /// no reference to the session itself.
    ///
    /// # Errors
    ///
    /// Returns an error when `plugin_instance_id` is not a valid
    /// destination id.
    pub(crate) fn publish_on_demand(
        &mut self,
        plugin_instance_id: &str,
        first: &PluginSession,
        proxy: Arc<OnDemandStorage>,
        settings: DestinationSettings,
        role: StorageRole,
    ) -> std::result::Result<(), String> {
        let backend: Arc<dyn StorageBackend> = Arc::clone(&proxy) as Arc<dyn StorageBackend>;
        self.note_deployed_instance(
            plugin_instance_id,
            SlotGuest::OnDemand {
                proxy,
                identity: Arc::new(SessionIdentity::of(first)),
            },
            backend,
            settings,
            role,
        )
    }

    /// Copies deployed sessions from this registry onto `candidate`.
    ///
    /// `deployed_instances` is the set of present plugin instance ids. Reload
    /// builds `candidate` without those plugin keys. Only sessions the
    /// reconciler bound to one of those ids are copied, including the
    /// backend they own. A transitional session for the same key is left
    /// behind.
    pub fn reattach_owned(
        &self,
        candidate: &mut Self,
        deployed_instances: &std::collections::BTreeSet<String>,
    ) {
        for (instance_id, slot) in &self.deployed {
            if !deployed_instances.contains(instance_id) {
                continue;
            }
            candidate.deployed.insert(instance_id.clone(), slot.clone());
        }
    }
}

/// Spawns one deployed storage plugin without touching the destination registry.
///
/// The caller publishes the result under the registry write lock. Spawn and
/// `open` stay outside that lock so acquire readers are not blocked for the
/// whole jail start.
///
/// `prepared` is the deployment's resolved bindings and `instance_id` the
/// deployed instance, whose inbound webhooks back the guest's `WEBHOOKS`
/// binding. `buckets` is the node's storage destinations behind the guest's
/// approved and mapped `[[buckets]]` bindings; `None` hands out none. This
/// function does not look up an instance by plugin key.
///
/// # Errors
///
/// Returns an error when the guest cannot start or `open` fails.
pub(crate) async fn spawn_deployed_storage(
    plugin: &DiscoveredPlugin,
    config: &Config,
    store: Option<&bookclerk_library::LibraryStore>,
    instance_id: Option<&bookclerk_control_plane::PluginInstanceId>,
    buckets: Option<Arc<dyn crate::BucketBackends>>,
    databases: Option<crate::PluginDatabases>,
    prepared: crate::instance_bindings::PreparedOpen,
) -> PluginResult<SpawnedDestination> {
    let services = crate::SessionServices {
        webhooks: instance_id.cloned(),
        buckets,
        databases,
        ..crate::SessionServices::from_outbox(store)
    };
    spawn_deployed_storage_with(plugin, config, prepared, services).await
}

/// [`spawn_deployed_storage`] with the session services the caller built:
/// the deployment's, for a storage plugin in the integration family too,
/// so its `AI`, `SOCKETS`, `WEBHOOKS` and `EVENTS` bindings are the ones
/// an integration spawn would give it. The first-party local output keeps
/// no event outbox or webhooks unless it is in the integration family too.
///
/// # Errors
///
/// Returns an error when the guest cannot start or `open` fails.
pub(crate) async fn spawn_deployed_storage_with(
    plugin: &DiscoveredPlugin,
    config: &Config,
    prepared: crate::instance_bindings::PreparedOpen,
    services: crate::SessionServices,
) -> PluginResult<SpawnedDestination> {
    let settings = DestinationSettings {
        platform_filesystem: crate::is_first_party_local_output(plugin),
        ..DestinationSettings::of_prepared(&prepared)
    };
    // First-party identity is the PluginKey plus verified provenance, never
    // the manifest alias: a `local` alias twin spawns as a generic storage
    // guest.
    if settings.platform_filesystem {
        // A local output that is also an integration keeps every service an
        // integration spawn would give it (its outbox backs `EVENTS`, queues,
        // KV and webhooks); a storage-only one keeps none of the outbox side.
        let services = if is_integration(plugin) {
            services
        } else {
            crate::SessionServices {
                sockets: services.sockets,
                ai: services.ai,
                buckets: services.buckets,
                databases: services.databases,
                ..crate::SessionServices::default()
            }
        };
        let (storage, session) =
            super::destination_local::spawn_local_prepared(plugin, config, prepared, services)
                .await?;
        return Ok(SpawnedDestination {
            session,
            backend: Arc::new(storage),
            settings,
        });
    }
    let session = Arc::new(
        PluginSession::spawn_with(
            plugin,
            config,
            prepared.spawn_config_table,
            storage_account(plugin),
            &[],
            services,
        )
        .await?,
    );
    session.open(prepared.bindings).await?;
    Ok(SpawnedDestination::on_session(session, settings))
}

/// True when `plugin` is also in the integration family.
fn is_integration(plugin: &DiscoveredPlugin) -> bool {
    plugin
        .manifest
        .families()
        .contains(&crate::PluginFamily::Integration)
}

/// Isolation key a storage guest runs under: the operator's, or the
/// host-shared key when its plugin is also in the integration family, since
/// a guest in an account-bearing family never runs as the operator.
pub(crate) fn storage_account(plugin: &DiscoveredPlugin) -> &'static str {
    if is_integration(plugin) {
        crate::HOST_SHARED_ACCOUNT
    } else {
        crate::OPERATOR_ACCOUNT
    }
}

#[cfg(test)]
mod registry_tests {
    //! Every deployed storage guest is a destination named by its plugin
    //! instance: ids, order and several instances of one plugin.

    use std::sync::Arc;
    use std::time::Duration;

    use super::{
        DestinationRegistry, DestinationSettings, SessionIdentity, SlotGuest, StorageRole,
    };

    /// Records an on-demand destination slot of plugin `plugin` under
    /// `instance`, storing into `dir`.
    fn deploy(
        registry: &mut DestinationRegistry,
        instance: &str,
        plugin: &str,
        dir: &tempfile::TempDir,
    ) -> std::result::Result<(), String> {
        deploy_as(registry, instance, plugin, dir, StorageRole::Destination)
    }

    /// [`deploy`] with the slot's role.
    fn deploy_as(
        registry: &mut DestinationRegistry,
        instance: &str,
        plugin: &str,
        dir: &tempfile::TempDir,
        role: StorageRole,
    ) -> std::result::Result<(), String> {
        let (proxy, _first, _started) =
            crate::on_demand_storage::tests::proxy(dir, Duration::from_secs(60));
        let backend: Arc<dyn bookclerk_storage::StorageBackend> = proxy.clone();
        registry.note_deployed_instance(
            instance,
            SlotGuest::OnDemand {
                proxy,
                identity: Arc::new(SessionIdentity {
                    account_id: crate::OPERATOR_ACCOUNT.into(),
                    instance_key: instance.into(),
                    id: plugin.into(),
                    alias: plugin.into(),
                }),
            },
            backend,
            DestinationSettings {
                prefix: format!("{instance}/"),
                ..DestinationSettings::default()
            },
            role,
        )
    }

    /// A bucket binding reaches only a deployed destination's backend,
    /// through the registry, never a drop folder's.
    #[tokio::test]
    async fn bucket_backends_resolve_deployed_destinations_only() {
        use crate::BucketBackends;
        let dirs: Vec<_> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
        let mut registry = DestinationRegistry::default();
        deploy(&mut registry, "books", "local", &dirs[0]).unwrap();
        deploy_as(
            &mut registry,
            "drop",
            "local",
            &dirs[1],
            StorageRole::Intake,
        )
        .unwrap();
        assert!(registry.destination_backend("books").is_some());
        assert!(registry.destination_backend("drop").is_none());
        assert!(registry.destination_backend("missing").is_none());
        let shared = Arc::new(tokio::sync::RwLock::new(registry));
        let weak = Arc::downgrade(&shared);
        assert!(weak.backend("books").await.is_some());
        assert!(weak.backend("drop").await.is_none());
    }

    #[tokio::test]
    async fn a_drop_folder_is_never_a_destination() {
        let dirs: Vec<_> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
        let mut registry = DestinationRegistry::default();
        deploy(&mut registry, "books", "local", &dirs[0]).unwrap();
        deploy_as(
            &mut registry,
            "drop",
            "local",
            &dirs[1],
            StorageRole::Intake,
        )
        .unwrap();
        let destinations: Vec<String> = registry
            .destinations()
            .into_iter()
            .map(|dest| dest.id.to_string())
            .collect();
        assert_eq!(destinations, ["books"]);
        let intakes: Vec<String> = registry
            .intakes()
            .into_iter()
            .map(|intake| intake.id.to_string())
            .collect();
        assert_eq!(intakes, ["drop"]);
    }

    #[tokio::test]
    async fn a_refresh_registers_the_role_stored_since_the_guest_started() {
        use bookclerk_control_plane::{create_plugin_instance, set_intake, ConfigActor};
        let key_dir = tempfile::tempdir().unwrap();
        bookclerk_library::configure_master_key(key_dir.path()).unwrap();
        let db = bookclerk_plugin_database_sqlite::open_memory()
            .await
            .unwrap();
        bookclerk_library::apply_host_schema(&db).await.unwrap();
        let store = bookclerk_library::LibraryStore::from_connection(db);
        let actor = ConfigActor::Operator {
            id: "operator:test".into(),
        };
        let reader = store
            .create_user(bookclerk_library::UserRole::Member, Some("Reader"), None)
            .await
            .unwrap()
            .id;
        let instance = create_plugin_instance(&store, &actor, "local", "Shelf")
            .await
            .unwrap();
        // Drop folder settings need a plugin pinned as storage.
        let schema = bookclerk_plugin_abi::SettingsSchema::default();
        bookclerk_control_plane::pin_plugin_schema(
            &store,
            &bookclerk_control_plane::SchemaPin {
                plugin_key: "local",
                manifest_id: "local",
                package_version: "0.1.0",
                schema: &schema,
                families: &[bookclerk_control_plane::PluginFamily::Output],
                account_permissions: &[],
                node_id: "node-test",
            },
        )
        .await
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut registry = DestinationRegistry::default();
        deploy(&mut registry, instance.id.as_str(), "local", &dir).unwrap();
        // A copy taken before the change (as reload takes) sees it too.
        let copy = registry.clone();
        registry.refresh_roles(&store).await;
        assert_eq!(registry.destinations().len(), 1);

        set_intake(
            &store,
            &actor,
            &instance.id,
            Some(bookclerk_config::IntakeSettings::for_patron(reader)),
        )
        .await
        .unwrap();
        assert_eq!(registry.destinations().len(), 1, "until the next refresh");
        registry.refresh_roles(&store).await;
        assert!(registry.destinations().is_empty(), "never written to");
        assert!(copy.destinations().is_empty());
        let intakes: Vec<String> = registry
            .intakes()
            .into_iter()
            .map(|intake| intake.id.to_string())
            .collect();
        assert_eq!(intakes, [instance.id.as_str().to_string()]);
    }

    #[tokio::test]
    async fn every_storage_instance_is_a_destination_by_id() {
        let dirs: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let mut registry = DestinationRegistry::default();
        assert!(registry.destinations().is_empty());
        deploy(&mut registry, "a-r2", "r2", &dirs[0]).unwrap();
        deploy(&mut registry, "z-local", "local", &dirs[1]).unwrap();
        deploy(&mut registry, "b-r2", "r2", &dirs[2]).unwrap();

        let deployed = registry.destinations();
        let ids: Vec<&str> = deployed.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(
            ids,
            ["a-r2", "b-r2", "z-local"],
            "by instance id, whatever the plugin; two r2 instances are two destinations"
        );
        assert_eq!(deployed[1].settings.prefix, "b-r2/");

        // A third-party destination stores through its backend like any other.
        deployed[1]
            .backend
            .put(
                "a/b.m4b",
                bytes::Bytes::from_static(b"audio"),
                bookclerk_storage::ObjectMeta::default(),
            )
            .await
            .unwrap();
        assert!(dirs[2].path().join("a/b.m4b").exists());

        registry.remove_deployed("a-r2");
        let ids: Vec<String> = registry
            .destinations()
            .iter()
            .map(|d| d.id.to_string())
            .collect();
        assert_eq!(ids, ["b-r2", "z-local"]);
    }

    #[tokio::test]
    async fn an_instance_id_that_is_not_a_destination_id_is_not_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = DestinationRegistry::default();
        let err = deploy(&mut registry, "Not/An/Id", "r2", &dir).unwrap_err();
        assert!(err.contains("invalid destination id"), "{err}");
        assert!(registry.destinations().is_empty());
    }

    #[tokio::test]
    async fn acquire_and_listing_use_every_deployed_destination() {
        let config = bookclerk_config::Config::default();
        let empty = DestinationRegistry::default();
        let Err(err) =
            crate::build_acquire_destinations(&config, &empty, &std::collections::BTreeMap::new())
        else {
            panic!("no destination must refuse an acquire");
        };
        assert!(err.to_string().contains("no output destination"), "{err}");
        let Err(err) = crate::build_storage_backend(&empty) else {
            panic!("no destination must refuse listing");
        };
        assert!(err.to_string().contains("no output destination"), "{err}");

        let dirs: Vec<_> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
        let mut registry = DestinationRegistry::default();
        deploy(&mut registry, "a-r2", "r2", &dirs[0]).unwrap();
        let single = crate::build_storage_backend(&registry).unwrap();
        single
            .put(
                "one.m4b",
                bytes::Bytes::from_static(b"audio"),
                bookclerk_storage::ObjectMeta::default(),
            )
            .await
            .unwrap();
        assert!(dirs[0].path().join("one.m4b").exists());

        deploy(&mut registry, "z-local", "local", &dirs[1]).unwrap();
        let acquire = crate::build_acquire_destinations(
            &config,
            &registry,
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            acquire.primary.as_str(),
            "a-r2",
            "the first destination by id leads, whatever its plugin"
        );
        let ids: Vec<&str> = acquire.items.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["a-r2", "z-local"]);
        assert!(crate::build_storage_backend(&registry).is_ok());
    }
}
