//! Routing durable jobs to nodes that can run them, under library semaphores.
//!
//! A job records at admission the plugin instances the claiming node must
//! run ([`crate::JobPayload::requires`]): an instance the job is pinned to,
//! and for acquire every node-bound destination instance (a `local` output
//! is a disk on the nodes it is deployed to). A node may claim the job only
//! when each of those instances has a deployment on it that should run
//! (`present` or `placed`) and whose last observation there says the guest
//! is up (`running` or `healthy`), the same test delivery routing uses. A job
//! with no requirements stays claimable anywhere. A job pinned to a node
//! ([`crate::JobPayload::node_id`], work on that node's own disk) is claimed
//! by that node only.
//!
//! Before the claim's compare-and-swap, the claimer takes one permit of
//! every library semaphore the job counts against
//! ([`super::semaphore`]): its resource class (`jobs:network`), each
//! required instance (`plugin-instance:<id>`), and each store account it
//! touches (`account:<plugin_key>:<account_id>`, one at a time). Permits live
//! as long as the job's lease, are renewed with its heartbeat, and are
//! released when the job is finalized; a crashed holder's permits expire and
//! are taken over with a new fencing token, after which the stale holder can
//! neither renew them nor finalize the job (whose own lease generation has
//! moved on as well).
//!
//! Before either, the claim filters candidates through the trust predicate
//! ([`super::trust`]): a Branch node only claims jobs whose secrets it is
//! trusted with, and [`super::handoff_routed_job`] repeats that check before
//! the job's secrets would be handed over.
//!
//! A Host also narrows its own claims with a [`JobClaimFilter`]: the job
//! kinds it can run and the plugin keys its operator consented to. A job
//! whose plugins cannot be told from the job itself (a scan of every
//! account, a listen-sync) never passes a filter, and neither does one
//! whose source plugin cannot ([`job_source_plugin_key`]): a Host runs one
//! source guest per job, so an unpinned job whose account id exists under
//! several plugins stays with nodes that hold the database.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use bookclerk_node_proto::ClaimScope;
use bookclerk_storefront::AccountMatch;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use uuid::Uuid;

use super::deployments::{
    list_deployments_for_instance, load_deployment_for_node, load_observation, DeploymentStatus,
};
use super::instances::{list_all_plugin_instances, load_plugin_instance, PluginInstanceId};
use super::semaphore::{
    acquire_permits, release_permits, PermitAcquire, SemaphorePermit, SemaphoreRequest,
};
use super::trust::{
    account_owned, accounts_named_as, claimant_may_run, job_named_account, job_trusted,
    node_trust_in_scope, owned_job_account, remote_has_titles, Claimant, NodeTrust,
};
use crate::config_documents::patron_is_limited;
use crate::entities::accounts;
use crate::error::{LibraryError, Result};
use crate::models::{JobClaimCursor, JobKind, JobPayload, JobRecord, JobResourceClass};
use crate::store::LibraryStore;

/// Permits an account semaphore grants: one job per store account at a time.
pub const ACCOUNT_SEMAPHORE_LIMIT: u32 = 1;

/// Pending candidates read per page of a routed claim attempt (the claim
/// pages on until it claims a job or the ready rows run out).
pub const ROUTED_CLAIM_CANDIDATES: u64 = 16;

/// Name of the library semaphore for one resource class.
#[must_use]
pub fn class_semaphore(class: JobResourceClass) -> String {
    format!("jobs:{}", class.as_str())
}

/// Name of the library semaphore for one plugin instance.
#[must_use]
pub fn instance_semaphore(instance_id: &str) -> String {
    format!("plugin-instance:{instance_id}")
}

/// Name of the library semaphore for one store account.
#[must_use]
pub fn account_semaphore(plugin_key: &str, account_id: &str) -> String {
    format!("account:{plugin_key}:{account_id}")
}

/// Library-wide permit counts a routed claim enforces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobClaimLimits {
    /// Running jobs of the claimed resource class, library-wide.
    pub class: u32,
    /// Running jobs that require one plugin instance, library-wide.
    pub plugin_instance: u32,
}

/// One routed claim attempt by one worker.
#[derive(Debug, Clone)]
pub struct JobClaimRequest<'a> {
    /// Resource class the worker serves.
    pub resource_class: JobResourceClass,
    /// The claiming node (`node-identity.json`). Empty when unknown, in
    /// which case only jobs without requirements are claimable.
    pub node_id: &'a str,
    /// How the node reaches the queue; decides how an unknown node id is
    /// trusted (see [`Claimant`]).
    pub claimant: Claimant,
    /// Worker lease owner written on the job row.
    pub owner: &'a str,
    /// Lease length; permits are taken for the same time.
    pub lease_secs: u64,
    /// Semaphore limits.
    pub limits: JobClaimLimits,
    /// The claimer's own narrowing; `None` claims every job it is trusted
    /// with and can run.
    pub filter: Option<&'a JobClaimFilter>,
    /// Tells which plugin keys are node-bound outputs (the first-party
    /// local destination), as the requirements sweep counts them. When
    /// set, a job's requirements are resolved again before it is claimed,
    /// and a job whose stored requirements no longer match (a deployment
    /// committed since the sweep last rewrote them) is skipped until the
    /// sweep catches up, so no node claims it on its old requirements.
    /// `None` trusts the stored requirements.
    pub node_bound: Option<NodeBoundKey>,
}

/// Tells whether a stored plugin key names a node-bound output
/// ([`JobClaimRequest::node_bound`]).
pub type NodeBoundKey = fn(&str) -> bool;

impl JobClaimRequest<'_> {
    /// Whose work the claim takes: a Host's filter says
    /// ([`JobClaimFilter::scope`]); a claim without one takes every job
    /// the node is trusted with.
    #[must_use]
    pub fn scope(&self) -> ClaimScope {
        self.filter
            .map_or(ClaimScope::AllMembers, |filter| filter.scope)
    }
}

/// What a Host is willing to claim: the job kinds it runs and the plugin
/// keys its operator consented to. Both must admit a job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobClaimFilter {
    /// Job kinds (`scan`, `acquire`, ...).
    pub kinds: BTreeSet<String>,
    /// Canonical plugin keys.
    pub plugin_keys: BTreeSet<String>,
    /// Whose work the Host takes; it narrows what the node is trusted
    /// with ([`super::node_trust_in_scope`]), never widens it.
    pub scope: ClaimScope,
}

impl JobClaimFilter {
    /// True when the filter admits nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty() || self.plugin_keys.is_empty()
    }

    /// True when `job` is of an admitted kind, names the account it runs
    /// for, every plugin it runs ([`job_plugin_keys`]) is admitted, and its
    /// one source plugin can be told ([`job_source_plugin_key`]), so the
    /// Host can select the guest it runs. The account is required even
    /// when the job is pinned to an instance: a Host is handed only that
    /// account's secrets, and a job of every account has none to hand.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    pub async fn admits(&self, store: &LibraryStore, job: &JobRecord) -> Result<bool> {
        if !self.kinds.contains(job.kind.as_str()) {
            return Ok(false);
        }
        if job.payload.account.as_deref().is_none_or(str::is_empty) {
            return Ok(false);
        }
        let admitted = job_plugin_keys(store, job)
            .await?
            .is_some_and(|keys| keys.is_subset(&self.plugin_keys));
        Ok(admitted && job_source_plugin_key(store, job).await?.is_some())
    }
}

/// The one plugin whose source guest runs `job`, or `None` when the job
/// alone does not name exactly one.
///
/// Only a scan or acquire has one: the plugin of the instance it is pinned
/// to, or else the one plugin holding an `accounts` row the account it
/// names resolves to (by id or label, ignoring ASCII case). Required
/// instances ([`crate::JobPayload::requires`], the destinations an acquire
/// writes) never count. An unpinned job of every account, or one whose
/// account name matches rows under several plugins, answers
/// `None`, as do other kinds and unknown instances or accounts.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn job_source_plugin_key(
    store: &LibraryStore,
    job: &JobRecord,
) -> Result<Option<String>> {
    if !matches!(job.kind, JobKind::Scan | JobKind::Acquire) {
        return Ok(None);
    }
    if let Some(raw) = job.payload.plugin_instance_id.as_deref() {
        return instance_plugin_key(store, raw).await;
    }
    let Some(account) = job.payload.account.as_deref().filter(|a| !a.is_empty()) else {
        return Ok(None);
    };
    // Resolved like the claim filter and the secret handoff (id or label).
    let keys: BTreeSet<String> = accounts_named_as(store, account, None, job.payload.account_match)
        .await?
        .into_iter()
        .map(|(plugin_key, _)| plugin_key)
        .collect();
    let mut keys = keys.into_iter();
    Ok(match (keys.next(), keys.next()) {
        (Some(key), None) => Some(key),
        _ => None,
    })
}

/// The plugin keys `job` runs, or `None` when the job alone does not say.
///
/// Only a scan or acquire says: the plugin of the instance it is pinned to
/// and of each instance it requires, plus every plugin holding an
/// `accounts` row with the account it names (within the pinned plugin when
/// pinned). An unpinned acquire that names no account runs the plugins of
/// the library rows it matches. An unpinned scan of every account, an
/// acquire matching no row, any other kind, and a job naming an unknown
/// instance or account answer `None`.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn job_plugin_keys(
    store: &LibraryStore,
    job: &JobRecord,
) -> Result<Option<BTreeSet<String>>> {
    if !matches!(job.kind, JobKind::Scan | JobKind::Acquire) {
        return Ok(None);
    }
    let mut keys = BTreeSet::new();
    let pinned = match job.payload.plugin_instance_id.as_deref() {
        None => None,
        Some(raw) => {
            let Some(key) = instance_plugin_key(store, raw).await? else {
                return Ok(None);
            };
            keys.insert(key.clone());
            Some(key)
        }
    };
    for raw in &job.payload.requires {
        let Some(key) = instance_plugin_key(store, raw).await? else {
            return Ok(None);
        };
        keys.insert(key);
    }
    match job.payload.account.as_deref().filter(|a| !a.is_empty()) {
        // Resolved like the executor and the trust checks do (id or
        // label, ignoring case), so the set covers every store it touches.
        Some(account) => {
            let named =
                accounts_named_as(store, account, pinned.as_deref(), job.payload.account_match)
                    .await?;
            if named.is_empty() {
                return Ok(None);
            }
            keys.extend(named.into_iter().map(|(plugin_key, _)| plugin_key));
        }
        // Every account of the pinned plugin stays within that plugin.
        None if pinned.is_some() => {}
        // An unpinned acquire runs the plugins of the library rows it
        // matches (its items); every account of every plugin to scan
        // cannot be told.
        None if job.kind == JobKind::Acquire => {
            let items = super::trust::job_item_accounts(store, job)
                .await?
                .unwrap_or_default();
            if items.is_empty() {
                return Ok(None);
            }
            keys.extend(items.into_iter().map(|(plugin_key, _)| plugin_key));
        }
        None => return Ok(None),
    }
    Ok(Some(keys))
}

/// The plugin key of the instance `raw` names, when it exists.
async fn instance_plugin_key(store: &LibraryStore, raw: &str) -> Result<Option<String>> {
    let Ok(id) = PluginInstanceId::parse(raw) else {
        return Ok(None);
    };
    Ok(load_plugin_instance(store, &id)
        .await?
        .map(|instance| instance.plugin_key))
}

/// A claimed job and the semaphore permits it holds.
#[derive(Debug, Clone)]
pub struct RoutedJobClaim {
    /// The running job (its fence is on the record).
    pub job: JobRecord,
    /// Permits to renew with the job heartbeat and release at the end.
    pub permits: Vec<SemaphorePermit>,
    /// True when this claim resumed a suspended job, so it spent no
    /// attempt; a release at handoff restores that state.
    pub resumed: bool,
}

/// The instances a new job must find on its claiming node.
///
/// `pinned` is the instance the job was pinned to; it is kept only when it
/// is a valid instance id with at least one deployment that should run, so a
/// job pinned to an undeployed instance is claimed anywhere and fails there
/// as before rather than waiting forever. For [`JobKind::Acquire`], every
/// library instance of a plugin key in `node_bound_plugin_keys` that is
/// deployed to run somewhere is added: the acquire writes to that output, so
/// it must run where the output's disk is. A node-local instance (H-2,
/// `owner_node_id` set) is not: it adds to the outputs of its own node only,
/// which copies what it acquires to it, and requiring it would leave every
/// acquire claimable on that one node alone, or nowhere.
///
/// The required instances must share at least one node where all of them
/// are deployed to run; otherwise no node could ever claim the job, so it
/// is refused here instead of being left pending. Required instances are
/// never dropped to make a node fit: an acquire must write to every
/// deployed node-bound output.
///
/// # Errors
///
/// Returns [`LibraryError::Conflict`] when the required instances have no
/// common deployment node, or an error when a read fails.
pub async fn resolve_job_requirements(
    store: &LibraryStore,
    kind: JobKind,
    payload: &JobPayload,
    node_bound_plugin_keys: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let requires = desired_requirements(store, kind, payload, node_bound_plugin_keys).await?;
    if !requirements_routable(store, &requires).await? {
        return Err(LibraryError::Conflict(no_common_node_message(
            kind, &requires,
        )));
    }
    Ok(requires)
}

/// The requirement set [`resolve_job_requirements`] would record now,
/// without the common-node check.
pub(super) async fn desired_requirements(
    store: &LibraryStore,
    kind: JobKind,
    payload: &JobPayload,
    node_bound_plugin_keys: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let mut requires = BTreeSet::new();
    if let Some(pinned) = payload
        .plugin_instance_id
        .as_deref()
        .and_then(|id| PluginInstanceId::parse(id).ok())
    {
        if deployed_somewhere(store, &pinned).await? {
            requires.insert(pinned.as_str().to_string());
        }
    }
    if kind == JobKind::Acquire && !node_bound_plugin_keys.is_empty() {
        for instance in list_all_plugin_instances(store).await? {
            if instance.owner_node_id.is_none()
                && node_bound_plugin_keys.contains(&instance.plugin_key)
                && deployed_somewhere(store, &instance.id).await?
            {
                requires.insert(instance.id.as_str().to_string());
            }
        }
    }
    Ok(requires.into_iter().collect())
}

/// Adds the metadata providers an acquire prefers to `requires`.
///
/// An acquire's plain-audio overlay (a provider's chapters, cover and tags)
/// asks only the providers on the node that runs it, so each library
/// instance of a key in `provider_keys` is added when some node runs it,
/// with its guest up, together with everything already required. A
/// provider that fits on no such node (it is down, or deployed only where
/// the required outputs are not) is left out rather than holding the
/// acquire back; the acquire then runs without its overlay, as it would on
/// a node without providers.
///
/// The preference holds while the job waits: the requirements sweep
/// resolves node-bound outputs only, so it treats a provider as a dropped
/// requirement and removes it once the grace period ends, and claims accept
/// the extra instances (a stored set that covers the current one).
///
/// # Arguments
///
/// * `store` - The library store.
/// * `kind` - The job's kind, which decides the nodes that may claim it.
/// * `requires` - What [`resolve_job_requirements`] recorded for the job.
/// * `provider_keys` - Plugin keys of the metadata providers.
///
/// # Returns
///
/// `requires` with the fitting providers added, sorted.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn prefer_metadata_providers(
    store: &LibraryStore,
    kind: JobKind,
    requires: Vec<String>,
    provider_keys: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let mut requires: BTreeSet<String> = requires.into_iter().collect();
    if provider_keys.is_empty() {
        return Ok(requires.into_iter().collect());
    }
    for instance in list_all_plugin_instances(store).await? {
        if instance.owner_node_id.is_some()
            || !provider_keys.contains(&instance.plugin_key)
            || requires.contains(instance.id.as_str())
            || !deployed_somewhere(store, &instance.id).await?
        {
            continue;
        }
        let mut with: Vec<String> = requires.iter().cloned().collect();
        with.push(instance.id.as_str().to_string());
        with.sort();
        if runs_together_somewhere(store, kind, &with).await? {
            requires.insert(instance.id.as_str().to_string());
        }
    }
    Ok(requires.into_iter().collect())
}

/// True when some node that may claim a job of `kind` is deployed to run
/// every instance in `requires` and its last observations say every one of
/// those guests is up. An edition match runs only on a node that holds the
/// library database.
///
/// # Errors
///
/// Returns an error when a read fails.
async fn runs_together_somewhere(
    store: &LibraryStore,
    kind: JobKind,
    requires: &[String],
) -> Result<bool> {
    for node in common_deployment_nodes(store, requires).await? {
        if kind == JobKind::EditionMatch && !holds_database(store, &node).await? {
            continue;
        }
        if node_can_run_job(store, &node, requires).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when some node is deployed to run every instance in `requires`
/// (always true for zero or one instance: [`desired_requirements`] keeps
/// only deployed instances).
pub(super) async fn requirements_routable(
    store: &LibraryStore,
    requires: &[String],
) -> Result<bool> {
    Ok(requires.len() <= 1 || !common_deployment_nodes(store, requires).await?.is_empty())
}

/// Operator-facing reason for requirements no node can meet.
pub(super) fn no_common_node_message(kind: JobKind, requires: &[String]) -> String {
    format!(
        "no node runs all of the plugin instances this {} job requires ({}); \
         deploy them to a common node",
        kind.as_str(),
        requires.join(", ")
    )
}

/// Nodes where every instance in `requires` has a deployment that should run.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn common_deployment_nodes(
    store: &LibraryStore,
    requires: &[String],
) -> Result<BTreeSet<String>> {
    let mut common: Option<BTreeSet<String>> = None;
    for raw in requires {
        let Ok(instance) = PluginInstanceId::parse(raw) else {
            return Ok(BTreeSet::new());
        };
        let nodes: BTreeSet<String> = list_deployments_for_instance(store, &instance)
            .await?
            .into_iter()
            .filter(|deployment| deployment.desired.runs())
            .map(|deployment| deployment.node_id)
            .collect();
        let next = match common {
            Some(prev) => prev.intersection(&nodes).cloned().collect(),
            None => nodes,
        };
        if next.is_empty() {
            return Ok(next);
        }
        common = Some(next);
    }
    Ok(common.unwrap_or_default())
}

/// True when an instance of one of the plugins `plugin_keys` is deployed to
/// run on some node that holds the library database.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn any_deployed_on_database_node(
    store: &LibraryStore,
    plugin_keys: &BTreeSet<String>,
) -> Result<bool> {
    if plugin_keys.is_empty() {
        return Ok(false);
    }
    for instance in list_all_plugin_instances(store).await? {
        if plugin_keys.contains(&instance.plugin_key)
            && deployed_on_database_node(store, instance.id.as_str()).await?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when some node has a deployment of `instance` that should run.
async fn deployed_somewhere(store: &LibraryStore, instance: &PluginInstanceId) -> Result<bool> {
    Ok(list_deployments_for_instance(store, instance)
        .await?
        .iter()
        .any(|deployment| deployment.desired.runs()))
}

/// True when a node trusted with every job has a running deployment of
/// `instance`.
///
/// Instance-pinned jobs reach only such nodes: a shared node, or a Host
/// whose owner is privileged ([`super::trust::job_trusted`]). A deployment
/// whose node has no `nodes` row is this install's own and counts as
/// trusted. An unparsable id is deployed nowhere.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn deployed_on_trusted_node(store: &LibraryStore, instance: &str) -> Result<bool> {
    let Ok(instance) = PluginInstanceId::parse(instance) else {
        return Ok(false);
    };
    for deployment in list_deployments_for_instance(store, &instance).await? {
        if !deployment.desired.runs() {
            continue;
        }
        let trust =
            super::trust::node_trust(store, &deployment.node_id, super::trust::Claimant::Local)
                .await?;
        if trust == super::trust::NodeTrust::All {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when `node_id` holds the library database: a shared branch
/// ([`super::NodeKind::Shared`]), or a node with no `nodes` row, which is a
/// worker in this process.
async fn holds_database(store: &LibraryStore, node_id: &str) -> Result<bool> {
    Ok(
        crate::entities::nodes::Entity::find_by_id(node_id.to_owned())
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?
            .is_none_or(|node| super::NodeKind::parse(&node.kind) == super::NodeKind::Shared),
    )
}

/// True when `instance` has a deployment that should run on a node that
/// holds the library database, whether or not it is up right now.
///
/// A job that requires `instance` and runs only where the database is (a
/// store sync) can be claimed sooner or later only then: a branch with its
/// own database never claims it. An unparsable id is deployed nowhere.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn deployed_on_database_node(store: &LibraryStore, instance: &str) -> Result<bool> {
    let Ok(instance) = PluginInstanceId::parse(instance) else {
        return Ok(false);
    };
    for deployment in list_deployments_for_instance(store, &instance).await? {
        if deployment.desired.runs() && holds_database(store, &deployment.node_id).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when `node_id` can run a job that requires `requires`.
///
/// Each instance needs a deployment on the node that should run and an
/// observation from the node with the guest up. An empty list is always
/// satisfied; an unknown node or an unparsable id never is.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn node_can_run_job(
    store: &LibraryStore,
    node_id: &str,
    requires: &[String],
) -> Result<bool> {
    if requires.is_empty() {
        return Ok(true);
    }
    if node_id.trim().is_empty() {
        return Ok(false);
    }
    for raw in requires {
        let Ok(instance) = PluginInstanceId::parse(raw) else {
            return Ok(false);
        };
        let Some(deployment) = load_deployment_for_node(store, &instance, node_id).await? else {
            return Ok(false);
        };
        if !deployment.desired.runs() {
            return Ok(false);
        }
        let up = load_observation(store, &deployment.deployment_id, node_id)
            .await?
            .is_some_and(|o| {
                matches!(
                    o.status,
                    DeploymentStatus::Running | DeploymentStatus::Healthy
                )
            });
        if !up {
            return Ok(false);
        }
    }
    Ok(true)
}

/// True when some live node that holds the library database runs
/// `instance`: it has a deployment there that should run, the node's last
/// observation says the guest is up (`running` or `healthy`), and the
/// node's heartbeat is current ([`super::node_status::NodeStatus::is_live`]).
/// A node holds the database when it is a shared branch
/// ([`super::NodeKind::Shared`]) or has no `nodes` row (a worker in this
/// process); a branch with its own database does not.
///
/// A job that requires only `instance` and runs only where the database is
/// (a notification send) is then claimable, however long it has waited for
/// a worker; when this is false, nothing can claim it until the instance
/// comes up on such a node. An unparsable id is never running.
///
/// # Arguments
///
/// * `now_ms` - The caller's clock, in Unix milliseconds, for the
///   heartbeat check.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn instance_running_on_database_node(
    store: &LibraryStore,
    instance: &str,
    now_ms: i64,
) -> Result<bool> {
    let Ok(instance) = PluginInstanceId::parse(instance) else {
        return Ok(false);
    };
    for deployment in list_deployments_for_instance(store, &instance).await? {
        if !deployment.desired.runs() {
            continue;
        }
        let up = load_observation(store, &deployment.deployment_id, &deployment.node_id)
            .await?
            .is_some_and(|o| {
                matches!(
                    o.status,
                    DeploymentStatus::Running | DeploymentStatus::Healthy
                )
            });
        if !up {
            continue;
        }
        if !holds_database(store, &deployment.node_id).await? {
            continue;
        }
        if super::node_status::load_node_status(store, &deployment.node_id)
            .await?
            .is_some_and(|status| status.is_live(now_ms))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The library semaphores `job` counts against under `limits`.
///
/// Every job takes its class semaphore and one per required instance. Scan
/// and acquire also take one per store account they touch: the payload's
/// account when it names one (limited to the pinned instance's plugin when
/// pinned), otherwise every account of the pinned plugin, or every account.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn job_semaphores(
    store: &LibraryStore,
    job: &JobRecord,
    limits: JobClaimLimits,
) -> Result<Vec<SemaphoreRequest>> {
    let mut requests = vec![SemaphoreRequest::new(
        class_semaphore(job.resource_class),
        limits.class,
    )];
    for instance in &job.payload.requires {
        requests.push(SemaphoreRequest::new(
            instance_semaphore(instance),
            limits.plugin_instance,
        ));
    }
    if matches!(job.kind, JobKind::Scan | JobKind::Acquire) {
        let pinned_key = pinned_plugin_key(store, job).await?;
        // The accounts the job touches, by id or label as trust and the
        // secret handoff resolve them, so two jobs naming one account
        // differently still share its permit.
        let touched: Vec<(String, String)> = match job.payload.account.as_deref() {
            Some(account) => super::trust::accounts_named_as(
                store,
                account,
                pinned_key.as_deref(),
                job.payload.account_match,
            )
            .await?
            .into_iter()
            .collect(),
            None => {
                let mut query = accounts::Entity::find();
                if let Some(key) = pinned_key.as_deref() {
                    query = query.filter(accounts::Column::PluginKey.eq(key));
                }
                query
                    .all(store.db())
                    .await
                    .map_err(LibraryError::Orm)?
                    .into_iter()
                    .map(|row| (row.plugin_key, row.account_id))
                    .collect()
            }
        };
        for (plugin_key, account_id) in touched {
            requests.push(SemaphoreRequest::new(
                account_semaphore(&plugin_key, &account_id),
                ACCOUNT_SEMAPHORE_LIMIT,
            ));
        }
    }
    Ok(requests)
}

/// The plugin key of the instance `job` is pinned to, when it names one
/// that exists.
///
/// # Errors
///
/// Returns an error when the instance read fails.
pub(super) async fn pinned_plugin_key(
    store: &LibraryStore,
    job: &JobRecord,
) -> Result<Option<String>> {
    match job
        .payload
        .plugin_instance_id
        .as_deref()
        .and_then(|id| PluginInstanceId::parse(id).ok())
    {
        Some(id) => Ok(load_plugin_instance(store, &id)
            .await?
            .map(|instance| instance.plugin_key)),
        None => Ok(None),
    }
}

/// The holder prefix of the semaphore permits a routed claim of `job_id`
/// by `owner` takes when the claim runs at lease `generation`:
/// `<owner>/<job_id>/g<generation>/`.
///
/// Every permit of that claim's holder starts with it (a random suffix
/// follows), and the trailing `/` keeps one generation's prefix from
/// matching another's (`g1/` is not a prefix of `g10/`). A worker that has
/// to find the claim's permits again by name, such as a Host renewing
/// through another shared node, matches on this prefix, so a still-live
/// permit left over from an earlier claim of the same job is never taken
/// for the current one.
pub fn job_permit_holder_prefix(owner: &str, job_id: &str, generation: i64) -> String {
    format!("{owner}/{job_id}/g{generation}/")
}

/// What [`claim_routed_job`] knows of the requirements jobs would be given
/// now, read lazily.
#[derive(Default)]
struct CurrentRequirements {
    /// The node-bound output keys; `None` until a candidate needs them.
    node_bound_keys: Option<BTreeSet<String>>,
    /// Each job shape's requirements now, by kind and pinned instance (the
    /// only parts of a job they depend on).
    by_shape: BTreeMap<(String, Option<String>), Vec<String>>,
}

impl CurrentRequirements {
    /// True when `job`'s stored requirements cover the ones it would be
    /// given now: a node that meets the stored set (checked before this)
    /// then meets the current one too. A superset is what the requirements
    /// sweep keeps while it holds a job unsettled (old and new together),
    /// so such a job stays claimable through the grace period.
    ///
    /// # Errors
    ///
    /// Returns an error when a read fails.
    async fn matches(
        &mut self,
        store: &LibraryStore,
        node_bound: NodeBoundKey,
        job: &JobRecord,
    ) -> Result<bool> {
        let shape = (
            job.kind.as_str().to_owned(),
            job.payload.plugin_instance_id.clone(),
        );
        if !self.by_shape.contains_key(&shape) {
            if self.node_bound_keys.is_none() {
                let keys = list_all_plugin_instances(store)
                    .await?
                    .into_iter()
                    .map(|instance| instance.plugin_key)
                    .filter(|key| node_bound(key))
                    .collect();
                self.node_bound_keys = Some(keys);
            }
            let Some(keys) = self.node_bound_keys.as_ref() else {
                return Ok(false);
            };
            let now = desired_requirements(store, job.kind, &job.payload, keys).await?;
            self.by_shape.insert(shape.clone(), now);
        }
        let mut stored = job.payload.requires.clone();
        stored.sort();
        stored.dedup();
        Ok(self
            .by_shape
            .get(&shape)
            .is_some_and(|now| now.iter().all(|key| stored.binary_search(key).is_ok())))
    }
}

/// Claims the best ready job this node can run, under the library semaphores.
///
/// Pages through the ready pending jobs of the class, best first
/// ([`ROUTED_CLAIM_CANDIDATES`] per page); skips those the node is not
/// trusted with ([`super::node_trust`]), those a remote node would find no
/// title in (`remote_has_titles`), those pinned to another node
/// ([`crate::JobPayload::node_id`]), those whose requirements this node
/// does not meet, and those whose account or instance semaphore is full;
/// takes the permits of the first one left and claims it with
/// [`LibraryStore::claim_job_by_id`] at the lease generation of the record
/// it evaluated, so a job whose requirements were rewritten after this node
/// checked them is not claimed on the stale check. The permit holder is
/// [`job_permit_holder_prefix`] for the generation the claim runs at plus a
/// random suffix, so permits left over from an earlier claim of the same
/// job by the same owner never pass for this claim's. A lost claim gives
/// the permits back and moves on. It stops at the first claim, when the
/// rows run out, or when the class semaphore itself is full (no further
/// candidate could run).
///
/// # Returns
///
/// The claimed job and its permits, or `None` when nothing could be claimed.
///
/// # Errors
///
/// Returns an error when a read or write fails; permits taken for the
/// failing attempt are released on a best-effort basis.
pub async fn claim_routed_job(
    store: &LibraryStore,
    request: &JobClaimRequest<'_>,
) -> Result<Option<RoutedJobClaim>> {
    let class = class_semaphore(request.resource_class);
    let ttl = Duration::from_secs(request.lease_secs);
    let trust =
        node_trust_in_scope(store, request.node_id, request.claimant, request.scope()).await?;
    if trust == NodeTrust::Nothing {
        return Ok(None);
    }
    // Many queued jobs share one requirement set (every acquire bound to the
    // same outputs), so each set is checked against this node once per call.
    let mut runnable: BTreeMap<Vec<String>, bool> = BTreeMap::new();
    // A user's Host is checked against each named account once per call
    // too, rather than reading the accounts and links per candidate.
    let mut owned_accounts: BTreeMap<(String, AccountMatch), bool> = BTreeMap::new();
    // Whether the user whose work this node is limited to has a reading
    // limit, read once per call when a scan is reached.
    let mut limited: Option<bool> = None;
    // The node-bound keys and each job shape's current requirements, read
    // once per call and only when a candidate gets that far.
    let mut current = CurrentRequirements::default();
    let mut after: Option<JobClaimCursor> = None;
    loop {
        let page = store
            .list_job_claim_candidates(
                request.resource_class,
                after.as_ref(),
                ROUTED_CLAIM_CANDIDATES,
            )
            .await?;
        for job in page.jobs {
            if !claimant_may_run(request.claimant, &job) {
                continue;
            }
            if job
                .payload
                .node_id
                .as_deref()
                .is_some_and(|pinned| pinned != request.node_id)
            {
                continue;
            }
            // Accounts are cached by name only for unpinned jobs; a pinned
            // job's account is resolved within its plugin by `job_trusted`.
            let named = match &trust {
                NodeTrust::OwnedBy(user_id) => Some((*user_id, owned_job_account(&job))),
                NodeTrust::AllOfOwner(_) if job.payload.plugin_instance_id.is_some() => None,
                NodeTrust::AllOfOwner(user_id) => Some((*user_id, job_named_account(&job))),
                NodeTrust::All | NodeTrust::Nothing => None,
            };
            let trusted = match named {
                Some((_, None)) => false,
                Some((user_id, Some(account))) => {
                    let how = job.payload.account_match;
                    match owned_accounts.get(&(account.to_owned(), how)) {
                        Some(known) => *known,
                        None => {
                            let known = account_owned(store, user_id, account, how).await?;
                            owned_accounts.insert((account.to_owned(), how), known);
                            known
                        }
                    }
                }
                None => job_trusted(store, &trust, &job).await?,
            };
            // The same rule as `job_trusted`: a patron with a reading limit
            // scans nothing on their own branch. Skipped here, the scan does
            // not keep the node from the jobs behind it.
            if let (true, NodeTrust::OwnedBy(user_id), JobKind::Scan) = (trusted, &trust, job.kind)
            {
                let limited = match limited {
                    Some(known) => known,
                    None => *limited.insert(patron_is_limited(store, *user_id).await?),
                };
                if limited {
                    continue;
                }
            }
            if !trusted
                || (request.claimant == Claimant::Remote && !remote_has_titles(store, &job).await?)
            {
                continue;
            }
            if let Some(filter) = request.filter {
                if !filter.admits(store, &job).await? {
                    continue;
                }
            }
            let can_run = match runnable.get(&job.payload.requires) {
                Some(known) => *known,
                None => {
                    let known =
                        node_can_run_job(store, request.node_id, &job.payload.requires).await?;
                    runnable.insert(job.payload.requires.clone(), known);
                    known
                }
            };
            if !can_run {
                continue;
            }
            if let Some(node_bound) = request.node_bound {
                if !current.matches(store, node_bound, &job).await? {
                    continue;
                }
            }
            let semaphores = job_semaphores(store, &job, request.limits).await?;
            // The claim below succeeds only at the generation read here, so it
            // runs at the next one: bind the permits to that generation.
            let holder = format!(
                "{}{}",
                job_permit_holder_prefix(request.owner, &job.id, job.lease_generation + 1),
                Uuid::new_v4().simple()
            );
            let resumed = job.payload.resume_pending;
            let permits = match acquire_permits(store, &semaphores, &holder, ttl).await? {
                PermitAcquire::Granted(permits) => permits,
                PermitAcquire::Blocked(name) if name == class => return Ok(None),
                PermitAcquire::Blocked(_) => continue,
            };
            match store
                .claim_job_by_id(
                    &job.id,
                    job.lease_generation,
                    request.owner,
                    request.lease_secs,
                )
                .await
            {
                Ok(Some(job)) => {
                    return Ok(Some(RoutedJobClaim {
                        job,
                        permits,
                        resumed,
                    }))
                }
                Ok(None) => release_permits(store, &permits).await?,
                Err(err) => {
                    let _ = release_permits(store, &permits).await;
                    return Err(err);
                }
            }
        }
        match page.next {
            Some(next) => after = Some(next),
            None => return Ok(None),
        }
    }
}
