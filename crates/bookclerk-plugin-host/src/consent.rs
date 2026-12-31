//! Operator permission grants for plugin capabilities.
//!
//! Structural authority (entrypoints, event scopes, host bindings, named
//! databases, jobs) originates in the plugin package. The
//! operator may **narrow** it but cannot invent a structural capability the
//! manifest did not declare. Empty stored structural sets grant no authority
//! for every persisted document version, including omitted/`0` legacy JSON.
//! Newly requested structural capabilities stay pending until explicitly
//! approved; they are never inherited from a newer manifest.
//!
//! A stored grant remains usable when a later package version adds optional
//! structural capabilities; the extras stay pending until the operator
//! consents. `describe()` that claims an ungranted capability is rejected.
//!
//! Network authority is operator-extensible: the operator may add hostnames
//! the author omitted. Guest `describe()` remains refinement only.
//!
//! A stored grant never widens its network with a newer manifest either: a
//! fetch host, TCP port, CIDR or undeclared-redirect permission the package
//! asks for that the operator never approved (nor denied) stays pending
//! ([`pending_structural`]) and is left out of the effective grant until the
//! operator approves it. Narrowing needs no consent.
//!
//! ```text
//! effective structural = manifest ∩ operator grant ∩ host policy
//! effective network    = host policy ∩ ((manifest network covered by the
//!                        approved network) ∪ operator additions)
//!                        − operator denials
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::process::Command;

use bookclerk_config::{Config, DatabasePluginKind};
use bookclerk_library::database_credential::resolve_postgres_url;
use bookclerk_plugin_abi::{PluginCapabilities, PortalAuthMode};
use bookclerk_plugin_manifest::{
    is_public_internet, is_restricted_hostname, EgressPolicy, NetworkMode, SettingDestination,
    TcpGrant,
};

use crate::manifest::{PluginManifest, PluginRuntimeKind, WorkerdLimits};
use crate::spawn_plan::GuestRuntimeKind;
use crate::{PluginError, Result};
pub use bookclerk_plugin_manifest::{scope_granted, EventAccess};
use bookclerk_plugin_manifest::{Scope, ScopeRequest};

/// Filename under `$BOOKCLERK_FILES_DIR` for persisted grants.
pub const GRANTS_FILE: &str = "plugin-grants.json";
/// Current persisted [`PluginGrant`] document version.
///
/// This constant versions the on-disk grant representation. Missing / `0` JSON
/// is a legacy document. Empty structural sets are fail-closed at **every**
/// schema version: they approve nothing and do not acquire capabilities merely
/// because a newer manifest requests them.
pub const GRANT_SCHEMA_VERSION: u32 = 2;

/// Env keys consumed by `bookclerk-workerd` (`grant.rs`) at isolate start.
pub const WORKERD_GRANT_NETWORK_MODE_ENV: &str = "BOOKCLERK_WORKERD_GRANT_NETWORK_MODE";
/// Comma-separated grant domain allowlist for workerd egress.
pub const WORKERD_GRANT_DOMAINS_ENV: &str = "BOOKCLERK_WORKERD_GRANT_DOMAINS";
/// Grant CPU budget (ms) for workerd logging / limit narrowing.
pub const WORKERD_GRANT_CPU_MS_ENV: &str = "BOOKCLERK_WORKERD_GRANT_CPU_MS";
/// Grant subrequest budget injected into workerd `EGRESS_POLICY`.
pub const WORKERD_GRANT_SUBREQUESTS_ENV: &str = "BOOKCLERK_WORKERD_GRANT_SUBREQUESTS";
/// Canonical JSON [`EgressPolicy`] (preferred over piecemeal domain env vars).
pub const WORKERD_GRANT_POLICY_ENV: &str = "BOOKCLERK_WORKERD_GRANT_POLICY";

/// Default per-plugin `data/` and `tmp/` disk budget (MiB each).
pub const PLUGIN_STATE_BUDGET_MIB_DEFAULT: u32 = 512;
/// Host hard cap for per-plugin disk budget overrides (MiB).
pub const PLUGIN_STATE_BUDGET_MIB_MAX: u32 = 4096;

/// Default jail Spec memory ceiling (MiB) for confined guests.
pub const PLUGIN_JAIL_MEMORY_MIB_DEFAULT: u32 = 512;
/// Host hard cap for per-plugin jail memory overrides (MiB).
pub const PLUGIN_JAIL_MEMORY_MIB_MAX: u32 = 4096;
/// Default jail Spec CPU rate percent for confined guests (one-core units).
pub const PLUGIN_JAIL_CPU_RATE_DEFAULT: u32 = 80;
/// Absolute ceiling used only when host CPU detection is unavailable in docs.
///
/// Prefer [`host_cpu_rate_max`] at runtime (`logical_cpus × 100`).
pub const PLUGIN_JAIL_CPU_RATE_MAX: u32 = 100;
/// Default jail CPU as cores (`PLUGIN_JAIL_CPU_RATE_DEFAULT` / 100).
pub const PLUGIN_JAIL_CPU_CORES_DEFAULT: f64 = 0.80;
/// Default **extra** processes/threads beyond launcher overhead.
pub const PLUGIN_JAIL_EXTRA_PROCESSES_DEFAULT: u32 = 2;
/// Host hard cap for per-plugin extra process budget.
pub const PLUGIN_JAIL_EXTRA_PROCESSES_MAX: u32 = 62;
/// Absolute OS jail PID ceiling (`overhead + extra`, inclusive).
pub const PLUGIN_JAIL_ACTIVE_PROCESSES_MAX: u32 = 64;
/// Windows outer session Job processes before the granted extra budget.
///
/// Both `bookclerk-jail` supervisors, `bookclerk-workerd`, the pinned
/// `workerd`, and the native guest. Payload overhead stays 3
/// ([`GuestRuntimeKind::process_overhead`]); this baseline is only the outer
/// Windows Job. Linux `pids.max` counts threads and must not use this number.
pub const WINDOWS_SESSION_PROCESS_BASELINE: u32 = 5;

/// Fixed payload occupancy for the launcher / primary guest tree.
///
/// Workerd isolate: `bookclerk-workerd` plus the `workerd` child (2).
/// Native behind workerd: those two plus the native guest (3). Direct native
/// (diagnostic transport): the guest (1). The Windows outer Job adds the two
/// jail supervisors on top of the native-behind payload; see
/// [`WINDOWS_SESSION_PROCESS_BASELINE`].
#[must_use]
pub fn jail_process_overhead(runtime: GuestRuntimeKind) -> u32 {
    runtime.process_overhead()
}

/// Windows outer session Job active-process cap: baseline 5 plus `extra`.
///
/// `extra` is clamped to [`PLUGIN_JAIL_EXTRA_PROCESSES_MAX`]. The sum is
/// clamped to [`PLUGIN_JAIL_ACTIVE_PROCESSES_MAX`]. Inner jail caps are not
/// inflated by this baseline: the gateway stays at 2 and the guest stays at
/// 1 plus the same extra budget.
#[must_use]
pub fn windows_session_active_processes(extra: u32) -> u32 {
    let extra = extra.min(PLUGIN_JAIL_EXTRA_PROCESSES_MAX);
    WINDOWS_SESSION_PROCESS_BASELINE
        .saturating_add(extra)
        .min(PLUGIN_JAIL_ACTIVE_PROCESSES_MAX)
}

/// Clamp an operator/manifest extra-process budget (`0..=`[`PLUGIN_JAIL_EXTRA_PROCESSES_MAX`]).
#[must_use]
pub fn effective_extra_processes(value: Option<u32>) -> u32 {
    value
        .unwrap_or(PLUGIN_JAIL_EXTRA_PROCESSES_DEFAULT)
        .min(PLUGIN_JAIL_EXTRA_PROCESSES_MAX)
}

/// Absolute Spec `active_processes` from runtime overhead + extra budget.
#[must_use]
pub fn active_processes_for(runtime: GuestRuntimeKind, extra: u32) -> u32 {
    let overhead = jail_process_overhead(runtime);
    let extra = extra.min(PLUGIN_JAIL_EXTRA_PROCESSES_MAX);
    (overhead.saturating_add(extra)).min(PLUGIN_JAIL_ACTIVE_PROCESSES_MAX)
}

/// Convert Spec/config percent-of-one-core (100 = 1.00 core) to cores (2 d.p.).
#[must_use]
pub fn percent_to_cores(percent: u32) -> f64 {
    (f64::from(percent) / 100.0 * 100.0).round() / 100.0
}

/// Convert cores to Spec/config percent-of-one-core, rounded to 0.01 core.
#[must_use]
pub fn cores_to_percent(cores: f64) -> u32 {
    if !cores.is_finite() || cores <= 0.0 {
        return 0;
    }
    let pct = (cores * 100.0).round();
    if pct < 1.0 {
        1
    } else if pct > f64::from(u32::MAX) {
        u32::MAX
    } else {
        pct as u32
    }
}

/// Host max jail CPU in cores (`logical_cpus` as a 2 d.p. float).
#[must_use]
pub fn host_cpu_cores_max() -> f64 {
    percent_to_cores(host_cpu_rate_max())
}

/// Clamp operator/manifest cores into `0.01..=`[`host_cpu_cores_max`].
#[must_use]
pub fn effective_cpu_cores(value: Option<f64>) -> f64 {
    let max = host_cpu_cores_max();
    let raw = value.unwrap_or(PLUGIN_JAIL_CPU_CORES_DEFAULT);
    if !raw.is_finite() {
        return PLUGIN_JAIL_CPU_CORES_DEFAULT.min(max);
    }
    let stepped = (raw * 100.0).round() / 100.0;
    stepped.clamp(0.01, max)
}

/// Host binding names operators may grant (widen or narrow).
pub const KNOWN_HOST_BINDINGS: &[&str] = &["config", "secrets", "work_fs", "oauth", "sockets"];

/// Grant-entry prefix for named plugin database bindings (`database:<NAME>`).
pub const DATABASE_BINDING_PREFIX: &str = "database:";

/// Grant `bindings` entry prefix for one `[[queues.producers]]` binding
/// (`queue:<BINDING>`): the plugin may send through that `env` binding.
pub const QUEUE_PRODUCER_BINDING_PREFIX: &str = "queue:";

/// Grant `bindings` entry prefix for one `[[queues.consumers]]` row
/// (`queue_consumer:<queue>`): the host may deliver that queue to the plugin.
pub const QUEUE_CONSUMER_BINDING_PREFIX: &str = "queue_consumer:";

/// Grant `bindings` entry prefix for one `[triggers] crons` schedule
/// (`cron:<normalized cron>`): the host may fire that schedule's
/// `scheduled(controller)` trigger.
pub const CRON_BINDING_PREFIX: &str = "cron:";

/// Grant `bindings` entry prefix for one `[[kv_namespaces]]` row
/// (`kv:<BINDING>`): the plugin may keep keys in that namespace.
pub const KV_BINDING_PREFIX: &str = "kv:";

/// Grant `bindings` entry prefix for one `[[webhooks]]` row
/// (`webhook:<name>`): the public route takes requests for that address, and
/// the plugin may read them.
pub const WEBHOOK_BINDING_PREFIX: &str = "webhook:";

/// Grant `bindings` entry prefix for one `[[notifications.types]]` row
/// (`notify:<type>`): the plugin may raise notifications of that type.
pub const NOTIFY_TYPE_BINDING_PREFIX: &str = "notify:";

/// Grant `bindings` entry prefix for one `[[webhooks]]` row with
/// `respond = true` (`webhook_respond:<name>`): the plugin may answer the
/// outside service that calls that address, not only learn of the call.
pub const WEBHOOK_RESPOND_BINDING_PREFIX: &str = "webhook_respond:";

/// Grant `bindings` entry prefix for one `[ai].calls` task
/// (`ai:<task>`, such as `ai:textEmbeddings`): the plugin may run models of
/// that task through its `AI` binding.
pub const AI_TASK_BINDING_PREFIX: &str = "ai:";

/// Grant `bindings` entry prefix for one `[observability].signals` entry
/// (`observability:<signal>`, such as `observability:logs`): the host may
/// hand that signal's redacted telemetry to the plugin.
pub const OBSERVABILITY_BINDING_PREFIX: &str = "observability:";

/// Grant `bindings` entry prefix for one `[capabilities.host_env]` name
/// (`host_env:<NAME>`): the guest may read the host variable
/// `BOOKCLERK_PLUGIN_<ID>__<NAME>` as `HOST_ENV.<NAME>`.
pub const HOST_ENV_BINDING_PREFIX: &str = "host_env:";

/// Grant `bindings` entry prefix for one `[capabilities.host_files]` path
/// (`host_file:<path>`): the host reads that path for the guest's
/// `HOST_FILES`.
pub const HOST_FILE_BINDING_PREFIX: &str = "host_file:";

/// Grant `bindings` entry prefix for one `[[buckets]]` binding
/// (`bucket:<BINDING>`): the guest may read and write the objects under the
/// prefix of the storage destination the operator mapped the binding to
/// ([`PluginGrant::bucket_targets`]).
pub const BUCKET_BINDING_PREFIX: &str = "bucket:";

/// Grant token for the `[[buckets]]` binding `binding`.
#[must_use]
pub fn bucket_grant(binding: &str) -> String {
    format!("{BUCKET_BINDING_PREFIX}{binding}")
}

/// Grant `bindings` entry prefix for one `[[metrics.datasets]]` binding
/// (`metrics:<BINDING>`): the guest may write data points to that dataset,
/// whose blobs leave the machine as metric attributes on every
/// observability destination that takes metrics.
pub const METRICS_BINDING_PREFIX: &str = "metrics:";

/// Grant token for the `[[metrics.datasets]]` binding `binding`.
#[must_use]
pub fn metrics_grant(binding: &str) -> String {
    format!("{METRICS_BINDING_PREFIX}{binding}")
}

/// Whether `grant` approves the `[[metrics.datasets]]` binding `binding`.
#[must_use]
pub fn metrics_dataset_granted(grant: &PluginGrant, binding: &str) -> bool {
    grant.bindings.contains(&metrics_grant(binding))
}

/// Approved `[[metrics.datasets]]` bindings on a grant, in name order.
#[must_use]
pub fn granted_metrics_datasets(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(METRICS_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

/// Approved `[[buckets]]` bindings on a grant, in name order.
#[must_use]
pub fn granted_buckets(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(BUCKET_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

/// Where the operator mapped one `[[buckets]]` binding: a storage
/// destination and the prefix inside it the guest is confined to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BucketTarget {
    /// Plugin instance id of the storage destination (a hyphenated UUID).
    pub destination: String,
    /// Prefix inside the destination, stored with one trailing `/`
    /// ([`bookclerk_plugin_abi::bucket::BucketPrefix`]); never empty.
    pub prefix: String,
}

/// The bucket targets in `targets` whose binding `bindings` still approves.
fn bucket_targets_of_approved(
    targets: &BTreeMap<String, BucketTarget>,
    bindings: &BTreeSet<String>,
) -> BTreeMap<String, BucketTarget> {
    targets
        .iter()
        .filter(|(binding, _)| bindings.contains(&bucket_grant(binding)))
        .map(|(binding, target)| (binding.clone(), target.clone()))
        .collect()
}

/// Checks the operator's bucket targets against the approved bindings.
///
/// # Arguments
///
/// * `targets` - Binding name to the operator's destination and prefix, as
///   submitted.
/// * `bindings` - The approved bindings.
///
/// # Returns
///
/// The targets with the destination id normalized and the prefix stored
/// with one trailing `/`.
///
/// # Errors
///
/// Returns an error for a target whose binding is not an approved
/// `bucket:` binding, whose destination is not a plugin instance id, or
/// whose prefix [`bookclerk_plugin_abi::bucket::BucketPrefix::parse`]
/// refuses (an empty prefix included). Whether the destination is a
/// storage destination deployed on this node is checked on every call.
pub fn validated_bucket_targets(
    targets: &BTreeMap<String, BucketTarget>,
    bindings: &BTreeSet<String>,
) -> Result<BTreeMap<String, BucketTarget>> {
    let mut out = BTreeMap::new();
    for (binding, target) in targets {
        if !bindings.contains(&bucket_grant(binding)) {
            return Err(PluginError::message(format!(
                "bucket target for `{binding}`, which is not an approved bucket binding"
            )));
        }
        let destination = bookclerk_control_plane::PluginInstanceId::parse(&target.destination)
            .map_err(|_| {
                PluginError::message(format!(
                    "bucket target for `{binding}` must name a storage destination by its \
                         instance id"
                ))
            })?;
        let prefix = bookclerk_plugin_abi::bucket::BucketPrefix::parse(target.prefix.trim())
            .map_err(|err| {
                PluginError::message(format!("bucket target for `{binding}`: {}", err.message))
            })?;
        out.insert(
            binding.clone(),
            BucketTarget {
                destination: destination.as_str().to_string(),
                prefix: prefix.as_str().to_string(),
            },
        );
    }
    Ok(out)
}

/// Grant `bindings` entry prefix for one `[capabilities.media_hosts]` host
/// (`media_host:<host>`): the plugin's replies may name covers, pictures and
/// samples on that host. The plugin itself still cannot reach it.
pub const MEDIA_HOST_BINDING_PREFIX: &str = "media_host:";

/// Grant token for the normalized `[capabilities.media_hosts]` host `host`.
#[must_use]
pub fn media_host_grant(host: &str) -> String {
    format!("{MEDIA_HOST_BINDING_PREFIX}{host}")
}

/// Approved `[capabilities.media_hosts]` hosts on a grant, in name order.
#[must_use]
pub fn granted_media_hosts(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(MEDIA_HOST_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

/// Grant `bindings` entry for `[capabilities.gpu]`: the plugin's jail may
/// hold the node's graphics card. A first-party model plugin needs no such
/// entry ([`gpu_allowed`]).
pub const GPU_BINDING: &str = "gpu";

/// Whether the operator approved `[capabilities.gpu]` on `grant`.
#[must_use]
pub fn grant_has_gpu(grant: &PluginGrant) -> bool {
    grant.bindings.contains(GPU_BINDING)
}

/// Whether `plugin` may be given the node's graphics card.
///
/// It must ask for one in its manifest. One of Bookclerk's own model plugins
/// (`model_delivery::own_model_plugin`: the verified package, not
/// a tree that borrows its name) then needs nothing more; any other plugin
/// needs the operator's approval on its grant.
///
/// # Arguments
///
/// * `plugin` - The discovered plugin.
/// * `grant` - Its effective grant, when it has one.
#[must_use]
pub fn gpu_allowed(plugin: &crate::DiscoveredPlugin, grant: Option<&PluginGrant>) -> bool {
    plugin.manifest.capabilities.gpu.is_some()
        && (crate::model_delivery::own_model_plugin(plugin) || grant.is_some_and(grant_has_gpu))
}

/// Grant token for reading the `[capabilities.host_env]` name `name`.
#[must_use]
pub fn host_env_grant(name: &str) -> String {
    format!("{HOST_ENV_BINDING_PREFIX}{name}")
}

/// Grant token for reading the `[capabilities.host_files]` path `path`.
#[must_use]
pub fn host_file_grant(path: &str) -> String {
    format!("{HOST_FILE_BINDING_PREFIX}{path}")
}

/// Approved `[capabilities.host_env]` names on a grant, in name order.
#[must_use]
pub fn granted_host_env(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(HOST_ENV_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

/// Approved `[capabilities.host_files]` paths on a grant, in path order.
#[must_use]
pub fn granted_host_files(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(HOST_FILE_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

pub use bookclerk_plugin_manifest::MAX_HOST_FILE_TARGET_LEN;

/// The targets in `targets` whose manifest path `bindings` still approves.
fn targets_of_approved(
    targets: &BTreeMap<String, String>,
    bindings: &BTreeSet<String>,
) -> BTreeMap<String, String> {
    targets
        .iter()
        .filter(|(path, _)| bindings.contains(&host_file_grant(path)))
        .map(|(path, target)| (path.clone(), target.clone()))
        .collect()
}

/// Checks the operator's host file targets against the approved bindings.
///
/// # Arguments
///
/// * `targets` - Manifest path to operator target, as submitted.
/// * `bindings` - The approved bindings.
///
/// # Returns
///
/// The targets, trimmed, with empty ones dropped.
///
/// # Errors
///
/// Returns an error for a target whose path is not an approved
/// `host_file:` binding, one that
/// [`bookclerk_plugin_manifest::HostPath::parse_target`] refuses, or one
/// inside a protected system folder on its face. The resolved path is
/// checked against every protected folder by the caller, which knows the
/// host's files directory, and again on every read.
pub fn validated_host_file_targets(
    targets: &BTreeMap<String, String>,
    bindings: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (path, target) in targets {
        let target = target.trim();
        if target.is_empty() {
            continue;
        }
        if !bindings.contains(&host_file_grant(path)) {
            return Err(PluginError::message(format!(
                "host file target for `{path}`, which is not an approved host file"
            )));
        }
        let Some(parsed) = bookclerk_plugin_manifest::HostPath::parse_target(target) else {
            return Err(PluginError::message(format!(
                "host file target for `{path}` must be an absolute path of at most \
                 {MAX_HOST_FILE_TARGET_LEN} bytes, without `.` or `..` parts"
            )));
        };
        // Judged on the text here; the host judges the resolved path again
        // when the grant is approved and on every read.
        if parsed.is_protected() {
            return Err(PluginError::message(format!(
                "host file target for `{path}` is inside a protected folder"
            )));
        }
        out.insert(path.clone(), target.to_string());
    }
    Ok(out)
}

/// Grant token for running models of `task` through the `AI` binding.
#[must_use]
pub fn ai_task_grant(task: bookclerk_plugin_sdk::AiTask) -> String {
    format!("{AI_TASK_BINDING_PREFIX}{}", task.wire_name())
}

/// Grant token for receiving the observability signal `signal`.
#[must_use]
pub fn observability_grant(signal: bookclerk_plugin_manifest::ObservabilitySignalKind) -> String {
    format!("{OBSERVABILITY_BINDING_PREFIX}{}", signal.as_str())
}

/// Grant token for firing the normalized cron schedule `cron`.
#[must_use]
pub fn cron_grant(cron: &str) -> String {
    format!("{CRON_BINDING_PREFIX}{cron}")
}

/// Grant token for the `[[kv_namespaces]]` binding `binding`.
#[must_use]
pub fn kv_grant(binding: &str) -> String {
    format!("{KV_BINDING_PREFIX}{binding}")
}

/// Grant token for receiving requests to the `[[webhooks]]` row `name`.
#[must_use]
pub fn webhook_grant(name: &str) -> String {
    format!("{WEBHOOK_BINDING_PREFIX}{name}")
}

/// Grant token for raising notifications of the declared type `id`.
#[must_use]
pub fn notify_type_grant(id: &str) -> String {
    format!("{NOTIFY_TYPE_BINDING_PREFIX}{id}")
}

/// Names of the `[[webhooks]]` rows `grant` approves.
pub(crate) fn granted_webhook_names(grant: &PluginGrant) -> BTreeSet<String> {
    grant
        .bindings
        .iter()
        .filter_map(|binding| binding.strip_prefix(WEBHOOK_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

/// The `[[webhooks]]` rows of `manifest` that `grant` approves, in manifest
/// order. The `WEBHOOKS` binding and the public route serve these and no
/// others.
#[must_use]
pub fn granted_webhooks(
    manifest: &PluginManifest,
    grant: &PluginGrant,
) -> Vec<bookclerk_plugin_manifest::WebhookManifest> {
    manifest
        .webhooks
        .iter()
        .filter(|row| grant.allows_webhook(&row.name))
        .cloned()
        .collect()
}

/// Grant token for answering requests to the `[[webhooks]]` row `name`.
#[must_use]
pub fn webhook_respond_grant(name: &str) -> String {
    format!("{WEBHOOK_RESPOND_BINDING_PREFIX}{name}")
}

/// Approved `[[webhooks]]` rows the plugin answers itself, in name order.
#[must_use]
pub fn granted_webhook_responders(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|binding| binding.strip_prefix(WEBHOOK_RESPOND_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

/// Grant token for sending through the `[[queues.producers]]` binding `binding`.
#[must_use]
pub fn queue_producer_grant(binding: &str) -> String {
    format!("{QUEUE_PRODUCER_BINDING_PREFIX}{binding}")
}

/// Grant token for consuming `queue`.
#[must_use]
pub fn queue_consumer_grant(queue: &str) -> String {
    format!("{QUEUE_CONSUMER_BINDING_PREFIX}{queue}")
}

/// Consented queue consumer names on a grant.
#[must_use]
pub fn granted_queue_consumers(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(QUEUE_CONSUMER_BINDING_PREFIX))
        .map(str::to_string)
        .collect()
}

/// What a grant `bindings` entry authorizes when it is a token minted from
/// one `plugin.toml` row rather than a [`KNOWN_HOST_BINDINGS`] name.
///
/// An approved grant may carry such a token only when the manifest baseline
/// carries the same token, compared exactly (names and cron sources are
/// case-sensitive).
///
/// # Returns
///
/// A short label for error messages (`cron`, `key/value namespace`,
/// `webhook`, `notification type`, `webhook answer`, `queue producer`,
/// `queue consumer`, `model task`, `observability signal`, `host variable`,
/// `host file`, `media host`, `bucket`, `metrics dataset`, `graphics card`), or
/// `None` for any
/// other entry.
fn manifest_token_kind(binding: &str) -> Option<&'static str> {
    if binding.starts_with(CRON_BINDING_PREFIX) {
        Some("cron")
    } else if binding.starts_with(KV_BINDING_PREFIX) {
        Some("key/value namespace")
    } else if binding.starts_with(WEBHOOK_BINDING_PREFIX) {
        Some("webhook")
    } else if binding.starts_with(NOTIFY_TYPE_BINDING_PREFIX) {
        Some("notification type")
    } else if binding.starts_with(WEBHOOK_RESPOND_BINDING_PREFIX) {
        Some("webhook answer")
    } else if binding.starts_with(QUEUE_PRODUCER_BINDING_PREFIX) {
        Some("queue producer")
    } else if binding.starts_with(QUEUE_CONSUMER_BINDING_PREFIX) {
        Some("queue consumer")
    } else if binding.starts_with(AI_TASK_BINDING_PREFIX) {
        Some("model task")
    } else if binding.starts_with(OBSERVABILITY_BINDING_PREFIX) {
        Some("observability signal")
    } else if binding.starts_with(HOST_ENV_BINDING_PREFIX) {
        Some("host variable")
    } else if binding.starts_with(HOST_FILE_BINDING_PREFIX) {
        Some("host file")
    } else if binding.starts_with(MEDIA_HOST_BINDING_PREFIX) {
        Some("media host")
    } else if binding.starts_with(BUCKET_BINDING_PREFIX) {
        Some("bucket")
    } else if binding.starts_with(METRICS_BINDING_PREFIX) {
        Some("metrics dataset")
    } else if binding == GPU_BINDING {
        Some("graphics card")
    } else {
        None
    }
}

/// The binding name when a grant entry is a named database binding.
#[must_use]
pub fn database_binding_name(binding: &str) -> Option<&str> {
    binding.strip_prefix(DATABASE_BINDING_PREFIX)
}

/// Consented database binding names on a grant, in manifest-set order.
#[must_use]
pub fn granted_database_bindings(grant: &PluginGrant) -> Vec<String> {
    grant
        .bindings
        .iter()
        .filter_map(|b| database_binding_name(b).map(str::to_string))
        .collect()
}

/// Drops every `.identity` scope whose own events are not approved: who an
/// event is about means nothing without the event.
pub(crate) fn settled_scopes(scopes: impl IntoIterator<Item = Scope>) -> BTreeSet<Scope> {
    let scopes: BTreeSet<Scope> = scopes.into_iter().collect();
    scopes
        .iter()
        .filter(|scope| {
            scope
                .without_identity()
                .is_none_or(|base| scope_granted(&scopes, &base))
        })
        .cloned()
        .collect()
}

/// The requested scopes an approval lets through: each scope of `requested`
/// that `approved` covers.
pub(crate) fn intersect_scopes(
    approved: &BTreeSet<Scope>,
    requested: &BTreeSet<Scope>,
) -> BTreeSet<Scope> {
    settled_scopes(
        requested
            .iter()
            .filter(|scope| scope_granted(approved, scope))
            .cloned(),
    )
}

/// The scopes the plugin in `requested` cannot run without that `approved`
/// does not cover, in scope order.
///
/// # Arguments
///
/// * `approved` - The scopes an Administrator approved.
/// * `requested` - The request of the current manifest.
#[must_use]
pub fn missing_required_scopes(
    approved: &BTreeSet<Scope>,
    requested: &PluginGrant,
) -> BTreeSet<Scope> {
    requested
        .scope_requests
        .iter()
        .filter(|request| request.required && !scope_granted(approved, &request.scope))
        .map(|request| request.scope.clone())
        .collect()
}

/// The scopes a new approval of `requested` grants when it says nothing about
/// single scopes: all of them, except optional ones refused in `existing`.
#[must_use]
pub fn reasked_scopes(existing: &PluginGrant, requested: &PluginGrant) -> BTreeSet<Scope> {
    settled_scopes(
        requested
            .scopes
            .iter()
            .filter(|scope| !refusal_stands(existing, requested, scope))
            .cloned(),
    )
}

/// Takes scopes out of an approval of `requested`.
///
/// # Arguments
///
/// * `grant` - The approval so far.
/// * `requested` - The request it answers.
/// * `refused` - Scopes to refuse. Refusing a scope also refuses the
///   `.identity` one that extends it.
///
/// # Errors
///
/// Returns an error when the request does not ask for one of them, or the
/// plugin cannot run without one.
pub fn refuse_scopes(
    mut grant: PluginGrant,
    requested: &PluginGrant,
    refused: &BTreeSet<Scope>,
) -> Result<PluginGrant> {
    let unknown: BTreeSet<Scope> = refused.difference(&requested.scopes).cloned().collect();
    if !unknown.is_empty() {
        return Err(PluginError::message(format!(
            "the request does not ask for the scope(s) {}",
            scope_list(&unknown)
        )));
    }
    grant.scopes = settled_scopes(grant.scopes.difference(refused).cloned());
    let missing = missing_required_scopes(&grant.scopes, requested);
    if !missing.is_empty() {
        return Err(PluginError::message(format!(
            "plugin `{}` cannot run without {}; allow it, or leave the plugin off",
            requested.plugin_id,
            scope_list(&missing)
        )));
    }
    grant.refused_scopes = requested
        .scopes
        .difference(&grant.scopes)
        .cloned()
        .collect();
    Ok(grant)
}

/// Whether `scope` was refused in `existing` and the refusal still answers
/// `requested`: a required scope keeps waiting, because the plugin cannot
/// run without it.
fn refusal_stands(existing: &PluginGrant, requested: &PluginGrant, scope: &Scope) -> bool {
    existing.refused_scopes.contains(scope)
        && !requested
            .scope_requests
            .iter()
            .any(|request| request.required && request.scope == *scope)
}

/// Scope names separated by commas, for messages.
pub(crate) fn scope_list(scopes: &BTreeSet<Scope>) -> String {
    scopes
        .iter()
        .map(Scope::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Job trigger types declared by `[triggers].jobs`.
#[must_use]
pub fn granted_jobs_from_manifest(manifest: &PluginManifest) -> BTreeSet<String> {
    manifest.triggers.jobs.iter().cloned().collect()
}

/// Network destinations one spawn adds from approved network settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingNetworkOverlay {
    /// Fetch `host:port` entries ([`EgressPolicy::domains`]).
    pub domains: BTreeSet<String>,
    /// Raw TCP grants ([`EgressPolicy::tcp`]).
    pub tcp: BTreeSet<TcpGrant>,
    /// Names and local-network addresses bound to the local network
    /// ([`EgressPolicy::local_names`]).
    pub local_names: BTreeSet<String>,
    /// Destinations settings name that await approval; they grant nothing
    /// and only let a refusal name its setting
    /// ([`EgressPolicy::pending_settings`]).
    pub pending: BTreeSet<bookclerk_plugin_manifest::PendingSettingDestination>,
}

/// One approved grant snapshot for a provenance-qualified plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginGrant {
    /// Persisted grant document version.
    ///
    /// `0` (or omitted JSON) is a legacy document. Empty structural sets
    /// approve nothing at every version; a newer manifest cannot acquire
    /// entrypoints, scopes, jobs, or bindings by request alone.
    #[serde(default)]
    pub schema_version: u32,
    /// Canonical [`bookclerk_plugin_catalog::PluginKey`].
    #[serde(default)]
    pub plugin_key: String,
    /// Display / CLI alias from `plugin.toml` (not security authoritative).
    pub plugin_id: String,
    /// Approved named entrypoints (wire names: `storefront`, `storage`,
    /// `databaseAdapter`, `remoteLibrary`, `cli`, `oidc`, `metadata`, `covers`,
    /// `metadataFiles`, `notifier`, `ai`).
    #[serde(default)]
    pub entrypoints: BTreeSet<String>,
    /// Approved consent scopes: which events the plugin may receive and
    /// publish, and whether it learns who they are about.
    ///
    /// This is the whole authority for events. A manifest row whose scope is
    /// not here is not delivered, and adding a row under an approved scope
    /// asks for nothing new.
    #[serde(default)]
    pub scopes: BTreeSet<Scope>,
    /// Scopes an Administrator reviewed and left unticked.
    ///
    /// They are not pending (the question was answered), and they grant
    /// nothing. Not part of any revision.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub refused_scopes: BTreeSet<Scope>,
    /// What the manifest says about each scope it asks for: whether the
    /// plugin needs it, why, and for which events. Shown on the consent
    /// form, and checked so that a required scope is never left out of an
    /// approval. It grants nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_requests: Vec<ScopeRequest>,
    /// Approved `[triggers].jobs` types the plugin may handle.
    #[serde(default)]
    pub jobs: BTreeSet<String>,
    /// Approved network mode: `deny` or `outbound`.
    pub network_mode: String,
    /// Approved initial outbound domain patterns (**workerd** allowlist).
    ///
    /// Effective set: (manifest request covered by the approval) ∪ operator
    /// additions − operator denials. On a stored grant this is the approved
    /// set; a newer manifest can't add to it ([`effective_grant`]).
    pub domains: BTreeSet<String>,
    /// Network destinations requested by the installed manifest (not operator-added).
    #[serde(default)]
    pub manifest_domains: BTreeSet<String>,
    /// Operator-added destinations beyond the current manifest request.
    ///
    /// Survive upgrades of the same [`Self::plugin_key`]. Do not transfer across provenance.
    #[serde(default)]
    pub operator_added_domains: BTreeSet<String>,
    /// Operator-denied destinations (even if the manifest still lists them).
    #[serde(default)]
    pub operator_denied_domains: BTreeSet<String>,
    /// Effective raw TCP grants: (manifest ports covered by the approval) ∪
    /// operator additions − denials. On a stored grant these are the approved
    /// grants; a newer manifest can't add to them ([`effective_grant`]).
    #[serde(default)]
    pub tcp: BTreeSet<TcpGrant>,
    /// TCP grants requested by the installed manifest.
    #[serde(default)]
    pub manifest_tcp: BTreeSet<TcpGrant>,
    /// Operator-added TCP grants; survive upgrades of the same PluginKey.
    #[serde(default)]
    pub operator_added_tcp: BTreeSet<TcpGrant>,
    /// Operator-denied TCP grants (even if the current manifest still lists them).
    ///
    /// Same PluginKey upgrades must not silently restore a TCP host the operator
    /// removed. Host spawn overlays (postgres URL, ABS, S3) may still add
    /// destinations from operator config after this set is applied.
    #[serde(default)]
    pub operator_denied_tcp: BTreeSet<TcpGrant>,
    /// Effective CIDR grants beyond the public Internet. On a stored grant
    /// these are the approved ranges; a newer manifest can't add to them
    /// ([`effective_grant`]).
    #[serde(default)]
    pub address_cidrs: BTreeSet<String>,
    /// CIDRs requested by the installed manifest.
    #[serde(default)]
    pub manifest_cidrs: BTreeSet<String>,
    /// Operator-added CIDRs; survive upgrades of the same PluginKey.
    #[serde(default)]
    pub operator_added_cidrs: BTreeSet<String>,
    /// Operator-denied CIDRs (even if the current manifest still lists them).
    ///
    /// Same PluginKey upgrades must not silently restore an address-space grant
    /// the operator removed. Host spawn overlays (loopback postgres/ABS) may
    /// still add CIDRs from operator config after this set is applied.
    #[serde(default)]
    pub operator_denied_cidrs: BTreeSet<String>,
    /// Effective undeclared-public-redirect permission.
    #[serde(default)]
    pub allow_undeclared_public_redirects: bool,
    /// Explicit operator override for undeclared public redirects (`None` = follow manifest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_allow_undeclared_public_redirects: Option<bool>,
    /// Hosts (exact or `*.` wildcard) where the guest keeps its own `User-Agent`.
    ///
    /// Every other request carries the host's agent
    /// ([`bookclerk_plugin_manifest::host_user_agent`]). `None` marks a grant
    /// approved before this permission existed, when every guest sent its
    /// own agent everywhere; [`effective_grant`] then keeps the hosts the
    /// current manifest declares, which never widens what that grant allowed.
    /// `Some` is the operator's approval and narrows the manifest request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_user_agent_hosts: Option<BTreeSet<String>>,
    /// The manifest's reason for [`Self::own_user_agent_hosts`], shown on the
    /// consent form. Display only; it grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_user_agent_reason: Option<String>,
    /// The manifest's `[capabilities.host_env]` reason, shown on the consent
    /// form. Display only; it grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_env_reason: Option<String>,
    /// The manifest's `[capabilities.host_files]` reason, shown on the
    /// consent form. Display only; it grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_files_reason: Option<String>,
    /// The manifest's `[capabilities.media_hosts]` reason, shown on the
    /// consent form. Display only; it grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_hosts_reason: Option<String>,
    /// The manifest's `[capabilities.gpu]` reason, shown on the consent
    /// form. Display only; it grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_reason: Option<String>,
    /// The blob names each `[[metrics.datasets]]` binding declares (binding,
    /// as `metrics:<BINDING>` names it, to its blob names), shown on the
    /// consent form because their values leave the machine as metric
    /// attributes. Display only; it grants nothing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metrics_blobs: BTreeMap<String, Vec<String>>,
    /// Where the operator points approved `[capabilities.host_files]` paths
    /// instead: manifest path (as `host_file:<path>` names it) to an
    /// absolute path on the computer that runs the plugin.
    ///
    /// The plugin never sees the target; its values stay keyed by the
    /// manifest path. Only approved paths keep a target, every target is
    /// checked against the protected folders when it is approved and again
    /// on every read, and a path without one is read where the manifest
    /// says. Part of both revisions, so a new target reopens the plugin.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub host_file_targets: BTreeMap<String, String>,
    /// Where the operator mapped each approved `[[buckets]]` binding: binding
    /// name (as `bucket:<BINDING>` names it) to a storage destination and a
    /// prefix inside it.
    ///
    /// A binding with no target is approved but not handed to the guest:
    /// the host never guesses a destination. Only approved bindings keep a
    /// target. Part of both revisions, so a new target reopens the plugin.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bucket_targets: BTreeMap<String, BucketTarget>,
    /// Declared own-agent hosts the operator reviewed and left unticked.
    ///
    /// They are not pending (the operator answered), and they grant nothing.
    /// Not part of any revision.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub own_user_agent_refused_hosts: BTreeSet<String>,
    /// Own-agent hosts the current manifest declares, once this grant has
    /// been resolved against it ([`consent_request`], [`effective_grant`]).
    ///
    /// Never stored and not part of any revision. The run-time set is
    /// [`Self::own_user_agent_hosts`] narrowed to these (all of them for a
    /// legacy `None` grant), so an effective grant keeps the stored grant's
    /// own field and hashes to the same revisions: a grants write or a config
    /// reload doesn't fence its session when the manifest drops a host.
    /// `None` on a grant read from storage.
    #[serde(skip)]
    pub declared_own_user_agent_hosts: Option<BTreeSet<String>>,
    /// Approved host binding names (`config`, `secrets`, `oauth`, …).
    pub bindings: BTreeSet<String>,
    /// Approved workerd compatibility flags from the consent snapshot.
    pub compatibility_flags: BTreeSet<String>,
    /// Optional workerd CPU budget override in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u32>,
    /// Optional workerd outbound fetch / subrequest budget override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subrequests: Option<u32>,
    /// Optional per-plugin disk budget for `data/` and `tmp/` (MiB each).
    ///
    /// Applies to **native and workerd** guests. Unset →
    /// [`PLUGIN_STATE_BUDGET_MIB_DEFAULT`]; clamped to
    /// [`PLUGIN_STATE_BUDGET_MIB_MAX`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_mib: Option<u32>,
    /// Optional jail Spec memory ceiling (MiB) for **native and workerd**.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u32>,
    /// Optional jail Spec CPU rate as percent of one logical CPU for **native**
    /// guests (`1..=`[`host_cpu_rate_max`]; values above 100 request multi-core
    /// bandwidth). Workerd guests omit this and use `cpu_ms` plus the host jail
    /// CPU ceiling instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_rate_percent: Option<u32>,
    /// Optional **extra** process/thread budget beyond launcher overhead (**native**).
    ///
    /// Workerd guests omit this; the host applies default extra headroom only.
    /// Absolute Spec `active_processes` = overhead(runtime) + this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_processes: Option<u32>,
    /// RFC 3339 time when the operator approved this grant.
    pub approved_at: String,
    /// Destinations derived from network settings
    /// (`[[settings]] network = …`) that the operator approved, by setting
    /// key.
    ///
    /// A destination is used only while an instance's value for that
    /// setting still derives it ([`crate::apply_setting_destinations`]), and
    /// approving a setting again withdraws destinations no instance names
    /// any more ([`crate::approve_setting_destinations`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub setting_destinations: BTreeMap<String, BTreeSet<SettingDestination>>,
    /// What approved setting destinations add for this spawn.
    ///
    /// Filled at spawn by [`crate::apply_setting_destinations`] from the
    /// instance's values; never stored. [`Self::egress_policy`] adds it to
    /// the stored network grant. It is kept apart from [`Self::domains`] and
    /// [`Self::tcp`] so the effective authority a session records stays the
    /// stored grant's: the approvals themselves are in
    /// [`Self::setting_destinations`] (part of the grant revision), and a
    /// changed value changes the instance's configuration revision.
    #[serde(skip)]
    pub setting_network: SettingNetworkOverlay,
}

impl PluginGrant {
    /// True when this grant approves `scope`, on its own or through a wider
    /// one.
    #[must_use]
    pub fn allows_scope(&self, scope: &Scope) -> bool {
        scope_granted(&self.scopes, scope)
    }

    /// Whether the plugin may receive an event of `event_type` that `source`
    /// published, and whether it learns who the event is about.
    ///
    /// An `.identity` scope covers the events whose rows asked for it, which
    /// are the ones the consent screen listed. Another event of the same
    /// area stays without names.
    ///
    /// # Arguments
    ///
    /// * `event_type` - The event's type.
    /// * `source` - Plugin key on the event's envelope.
    ///
    /// # Returns
    ///
    /// `None` when no approved scope covers the event.
    #[must_use]
    pub fn event_access(&self, event_type: &str, source: &str) -> Option<EventAccess> {
        bookclerk_plugin_manifest::event_access(
            &self.scopes,
            &self.scope_requests,
            event_type,
            source,
        )
    }

    /// True when this grant authorizes publishing the plugin event
    /// `event_type`.
    #[must_use]
    pub fn allows_publish(&self, event_type: &str) -> bool {
        // The host's own events never reach a plugin's publisher.
        !bookclerk_plugin_manifest::is_host_event_type(event_type)
            && self.allows_scope(&Scope::publish(event_type))
    }

    /// True when this grant authorizes delivering messages from `queue`.
    #[must_use]
    pub fn allows_queue_consumer(&self, queue: &str) -> bool {
        grant_has_binding(self, &queue_consumer_grant(queue))
    }

    /// True when this grant authorizes firing the normalized cron `cron`.
    #[must_use]
    pub fn allows_cron(&self, cron: &str) -> bool {
        // Exact match: cron tokens are case-sensitive, unlike host bindings.
        let token = cron_grant(cron);
        self.bindings.iter().any(|binding| *binding == token)
    }

    /// True when this grant lets the plugin receive requests to the webhook
    /// `name`.
    #[must_use]
    pub fn allows_webhook(&self, name: &str) -> bool {
        self.bindings.contains(&webhook_grant(name))
    }

    /// True when this grant lets the plugin use the `[[kv_namespaces]]`
    /// binding `binding`.
    #[must_use]
    pub fn allows_kv(&self, binding: &str) -> bool {
        self.bindings.contains(&kv_grant(binding))
    }

    /// True when this grant lets the plugin raise notifications of the
    /// declared type `id`.
    #[must_use]
    pub fn allows_notify_type(&self, id: &str) -> bool {
        self.bindings.contains(&notify_type_grant(id))
    }

    /// True when this grant lets the plugin answer requests to the webhook
    /// `name`.
    #[must_use]
    pub fn allows_webhook_respond(&self, name: &str) -> bool {
        self.bindings.contains(&webhook_respond_grant(name))
    }

    /// True when this grant authorizes sending through the queue producer
    /// `binding`.
    #[must_use]
    pub fn allows_queue_producer(&self, binding: &str) -> bool {
        grant_has_binding(self, &queue_producer_grant(binding))
    }

    /// True when this grant authorizes running models of `task` through
    /// the `AI` binding.
    #[must_use]
    pub fn allows_ai_task(&self, task: bookclerk_plugin_sdk::AiTask) -> bool {
        grant_has_binding(self, &ai_task_grant(task))
    }

    /// True when this grant authorizes handing `signal` to the plugin's
    /// observability destination handlers.
    #[must_use]
    pub fn allows_observability(
        &self,
        signal: bookclerk_plugin_manifest::ObservabilitySignalKind,
    ) -> bool {
        grant_has_binding(self, &observability_grant(signal))
    }

    /// True when this grant authorizes handling `job_type`.
    #[must_use]
    pub fn allows_job(&self, job_type: &str) -> bool {
        self.jobs.iter().any(|j| j == job_type)
    }

    /// Empty grant used as a struct-update base for tests and new fields.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            schema_version: 0,
            plugin_key: String::new(),
            plugin_id: String::new(),
            entrypoints: BTreeSet::new(),
            scopes: BTreeSet::new(),
            refused_scopes: BTreeSet::new(),
            scope_requests: Vec::new(),
            jobs: BTreeSet::new(),
            network_mode: "deny".into(),
            domains: BTreeSet::new(),
            manifest_domains: BTreeSet::new(),
            operator_added_domains: BTreeSet::new(),
            operator_denied_domains: BTreeSet::new(),
            tcp: BTreeSet::new(),
            manifest_tcp: BTreeSet::new(),
            operator_added_tcp: BTreeSet::new(),
            operator_denied_tcp: BTreeSet::new(),
            address_cidrs: BTreeSet::new(),
            manifest_cidrs: BTreeSet::new(),
            operator_added_cidrs: BTreeSet::new(),
            operator_denied_cidrs: BTreeSet::new(),
            allow_undeclared_public_redirects: false,
            operator_allow_undeclared_public_redirects: None,
            own_user_agent_hosts: Some(BTreeSet::new()),
            own_user_agent_reason: None,
            host_env_reason: None,
            host_files_reason: None,
            media_hosts_reason: None,
            gpu_reason: None,
            metrics_blobs: BTreeMap::new(),
            host_file_targets: BTreeMap::new(),
            bucket_targets: BTreeMap::new(),
            own_user_agent_refused_hosts: BTreeSet::new(),
            declared_own_user_agent_hosts: None,
            bindings: BTreeSet::new(),
            compatibility_flags: BTreeSet::new(),
            cpu_ms: None,
            subrequests: None,
            disk_mib: None,
            memory_mib: None,
            cpu_rate_percent: None,
            extra_processes: None,
            approved_at: String::new(),
            setting_destinations: BTreeMap::new(),
            setting_network: SettingNetworkOverlay::default(),
        }
    }

    /// Canonical typed network policy for workerd and the native socket proxy.
    #[must_use]
    pub fn egress_policy(&self) -> EgressPolicy {
        let mode = if self.network_mode.eq_ignore_ascii_case("outbound") {
            NetworkMode::Outbound
        } else {
            NetworkMode::Deny
        };
        let mut tcp: Vec<TcpGrant> = self.tcp.iter().cloned().collect();
        for extra in &self.setting_network.tcp {
            match tcp.iter_mut().find(|grant| grant.host == extra.host) {
                Some(grant) => {
                    for port in &extra.ports {
                        if !grant.ports.contains(port) {
                            grant.ports.push(*port);
                        }
                    }
                    grant.ports.sort_unstable();
                }
                None => tcp.push(extra.clone()),
            }
        }
        tcp.sort();
        EgressPolicy {
            mode,
            domains: self.effective_domains().into_iter().collect(),
            max_redirects: bookclerk_plugin_manifest::DEFAULT_MAX_REDIRECTS,
            subrequests: self.subrequests,
            allow_undeclared_public_redirects: self.allow_undeclared_public_redirects,
            tcp,
            address_cidrs: self.address_cidrs.iter().cloned().collect(),
            user_agent: Some(bookclerk_plugin_manifest::host_user_agent()),
            own_user_agent_hosts: self.effective_own_user_agent_hosts().into_iter().collect(),
            local_names: self.setting_network.local_names.iter().cloned().collect(),
            pending_settings: self.setting_network.pending.iter().cloned().collect(),
        }
    }

    /// The fetch allowlist this spawn uses: [`Self::domains`] plus what
    /// approved setting destinations add.
    #[must_use]
    pub fn effective_domains(&self) -> BTreeSet<String> {
        self.domains
            .union(&self.setting_network.domains)
            .cloned()
            .collect()
    }

    /// Approved own-agent hosts; a legacy `None` grant approves none here.
    ///
    /// Revisions hash this set, so a legacy grant and its effective grant
    /// agree. [`Self::effective_own_user_agent_hosts`] is what a guest gets.
    #[must_use]
    pub fn approved_own_user_agent_hosts(&self) -> BTreeSet<String> {
        self.own_user_agent_hosts.clone().unwrap_or_default()
    }

    /// Hosts where the guest keeps its own agent at run time.
    ///
    /// # Returns
    ///
    /// The approved hosts the current manifest still declares; for a legacy
    /// `None` grant, every declared host. Without a declared set (a grant
    /// read from storage) the approved set as is, or none.
    #[must_use]
    pub fn effective_own_user_agent_hosts(&self) -> BTreeSet<String> {
        match (
            &self.own_user_agent_hosts,
            &self.declared_own_user_agent_hosts,
        ) {
            (Some(approved), Some(declared)) => intersect_structural(approved, declared),
            (Some(approved), None) => approved.clone(),
            (None, Some(declared)) => declared.clone(),
            (None, None) => BTreeSet::new(),
        }
    }
}

/// Finds a refused own-agent host that an approved pattern still covers.
///
/// Refusing `api.example.com` while approving `*.example.com` would leave the
/// refusal without effect, since the wildcard matches it, so such an
/// approval is refused instead.
///
/// # Arguments
///
/// * `approved` - Normalized hosts that keep the guest's own agent.
/// * `refused` - Normalized hosts the operator refused.
///
/// # Returns
///
/// `(refused, approved)` for the first conflict, or `None`.
pub(crate) fn own_user_agent_conflict(
    approved: &BTreeSet<String>,
    refused: &BTreeSet<String>,
) -> Option<(String, String)> {
    refused.iter().find_map(|refused_host| {
        // A refused wildcard covers its bare suffix too.
        let name = refused_host.strip_prefix("*.").unwrap_or(refused_host);
        approved
            .iter()
            .find(|pattern| {
                *pattern != refused_host && bookclerk_plugin_manifest::host_matches(name, pattern)
            })
            .map(|pattern| (refused_host.clone(), pattern.clone()))
    })
}

/// The error for an own-agent refusal an approved pattern still covers.
///
/// # Arguments
///
/// * `refused` - The refused host.
/// * `approved` - The approved pattern that covers it.
///
/// # Returns
///
/// A message asking the operator to refuse both or neither.
pub(crate) fn own_user_agent_conflict_error(refused: &str, approved: &str) -> PluginError {
    PluginError::message(format!(
        "own user-agent host `{refused}` is refused but `{approved}` is approved and covers \
         it; refuse both or neither"
    ))
}

/// On-disk grant store.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginGrantStore {
    /// Persisted per-plugin grant snapshots.
    #[serde(default)]
    pub grants: Vec<PluginGrant>,
}

impl PluginGrantStore {
    /// Absolute path to `plugin-grants.json` under `files_dir`.
    pub fn path(files_dir: &Path) -> PathBuf {
        files_dir.join(GRANTS_FILE)
    }

    /// Loads grants from disk, or an empty store when the file is missing.
    ///
    /// Operator-selected `files_dir` may contain `..` spelling (resolved via
    /// canonicalize). Escaping or dangling leaf symlinks at `plugin-grants.json`
    /// are hard errors; a true missing file yields an empty store.
    ///
    /// # Arguments
    ///
    /// * `files_dir` - Bookclerk files directory that owns `plugin-grants.json`.
    ///
    /// # Returns
    ///
    /// Parsed [`PluginGrantStore`], defaulting when the file does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the file cannot be read or parsed.
    pub fn load(files_dir: &Path) -> Result<Self> {
        let root = match files_dir.canonicalize() {
            Ok(root) => root,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(err) => {
                return Err(PluginError::message(format!(
                    "could not canonicalize files_dir {}: {err}",
                    files_dir.display()
                )));
            }
        };
        let path = bookclerk_plugin_catalog::require_under(&root, &Self::path(&root))
            .map_err(|err| PluginError::message(err.to_string()))?;
        match std::fs::read_to_string(&path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(PluginError::message(format!(
                "read {}: {err}",
                path.display()
            ))),
            Ok(text) => Ok(serde_json::from_str(&text)?),
        }
    }

    /// Writes this grant store to `plugin-grants.json` under `files_dir`.
    ///
    /// Uses unique same-dir `create_new` staging and Unix `rename` / Windows
    /// `MoveFileExW` so a leaf symlink at the final path is replaced as a
    /// directory entry (not followed). Cleanup removes only staging this call
    /// created.
    ///
    /// # Arguments
    ///
    /// * `files_dir` - Bookclerk files directory that owns `plugin-grants.json`.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when serialization or the write fails.
    pub fn save(&self, files_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(files_dir)?;
        let root = files_dir.canonicalize().map_err(|err| {
            PluginError::message(format!(
                "could not canonicalize files_dir {}: {err}",
                files_dir.display()
            ))
        })?;
        let path = root.join(GRANTS_FILE);
        if !path.starts_with(&root) {
            return Err(PluginError::message("plugin-grants path escaped files_dir"));
        }
        let text = serde_json::to_string_pretty(self)?;
        write_grants_atomic(&root, &path, text.as_bytes())?;
        crate::authority::notify_grants_changed();
        Ok(())
    }

    /// Returns the grant whose canonical PluginKey matches `plugin_key`.
    ///
    /// Does not fall back to display aliases — spawn and privilege checks must
    /// not inherit another provenance's grant.
    pub fn get_by_plugin_key(&self, plugin_key: &str) -> Option<&PluginGrant> {
        if plugin_key.is_empty() {
            return None;
        }
        self.grants
            .iter()
            .find(|g| !g.plugin_key.is_empty() && g.plugin_key == plugin_key)
    }

    /// Returns the grant for `plugin_key` (canonical), or an unambiguous alias.
    ///
    /// Display / CLI helper only. Spawn, overlay, and other privilege checks
    /// must call [`Self::get_by_plugin_key`] so an alias cannot inherit another
    /// provenance's grant.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - Canonical PluginKey text, or a display alias.
    ///
    /// # Returns
    ///
    /// A reference to the matching [`PluginGrant`], or `None`.
    pub fn get(&self, plugin_key: &str) -> Option<&PluginGrant> {
        if let Some(g) = self.get_by_plugin_key(plugin_key) {
            return Some(g);
        }
        let alias_hits: Vec<_> = self
            .grants
            .iter()
            .filter(|g| g.plugin_id == plugin_key)
            .collect();
        match alias_hits.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// Inserts or replaces the grant for `grant.plugin_key`.
    ///
    /// Incoming grants with a PluginKey match only that key: they never
    /// overwrite a different provenance, and never collapse onto a keyless
    /// same-alias legacy row. A keyless incoming grant (legacy files / tests)
    /// matches only other keyless rows by alias so it cannot replace a
    /// provenance-qualified grant.
    ///
    /// # Arguments
    ///
    /// * `grant` - Full consent snapshot to persist in memory (call [`Self::save`] to flush).
    pub fn upsert(&mut self, grant: PluginGrant) {
        let idx = if grant.plugin_key.is_empty() {
            self.grants
                .iter()
                .position(|g| g.plugin_key.is_empty() && g.plugin_id == grant.plugin_id)
        } else {
            self.grants
                .iter()
                .position(|g| g.plugin_key == grant.plugin_key)
        };
        if !grant.plugin_key.is_empty() {
            let revision = crate::authority::grant_revision(&grant);
            crate::authority::fence_stale_grant_revisions(&grant.plugin_key, &revision);
        }
        if let Some(i) = idx {
            self.grants[i] = grant;
        } else {
            self.grants.push(grant);
        }
    }
}

/// Unique same-directory staging path for an atomic grants replace.
fn staging_grants_path(dir: &Path, dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(GRANTS_FILE);
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    dir.join(format!(
        ".{name}.tmp-{}-{nonce:016x}-{n}",
        std::process::id()
    ))
}

/// Replace `to` with staging file `from` without following a leaf symlink at `to`.
fn replace_grants_entry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
    #[cfg(windows)]
    {
        replace_grants_windows(from, to)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // MoveFileExW FFI — same boundary as bookclerk-config.
/// Atomically replaces `to` with `from` via `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`.
///
/// # Errors
///
/// Returns an I/O error when `MoveFileExW` fails.
fn replace_grants_windows(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
    let src = wide(from);
    let dst = wide(to);
    // SAFETY: `src` and `dst` are NUL-terminated wide paths that outlive the call.
    let ok = unsafe {
        MoveFileExW(
            src.as_ptr(),
            dst.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Write `bytes` to `dest` via same-dir temp + atomic replace.
fn write_grants_atomic(dir: &Path, dest: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;

    if !dest.starts_with(dir) {
        return Err(PluginError::message(
            "plugin-grants destination escapes files_dir",
        ));
    }
    let staging = staging_grants_path(dir, dest);
    if !staging.starts_with(dir) {
        return Err(PluginError::message(
            "plugin-grants staging path escapes files_dir",
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)
        .map_err(|err| {
            PluginError::message(format!(
                "create plugin-grants staging {}: {err}",
                staging.display()
            ))
        })?;
    if let Err(err) = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok::<(), std::io::Error>(())
    })() {
        let _ = std::fs::remove_file(&staging);
        return Err(PluginError::message(format!(
            "write plugin-grants staging {}: {err}",
            staging.display()
        )));
    }
    match replace_grants_entry(&staging, dest) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&staging);
            Err(PluginError::message(format!(
                "replace plugin-grants {}: {err}",
                dest.display()
            )))
        }
    }
}

/// Build the consent request surface from a manifest and its PluginKey.
#[must_use]
pub fn consent_request(
    manifest: &PluginManifest,
    plugin_key: &bookclerk_plugin_catalog::PluginKey,
) -> PluginGrant {
    let mut grant = consent_request_alias(manifest);
    grant.plugin_key = plugin_key.canonical().to_string();
    grant
}

/// Build the consent request surface from a manifest (alias only; tests).
#[must_use]
pub fn consent_request_alias(manifest: &PluginManifest) -> PluginGrant {
    let mut bindings = BTreeSet::new();
    let b = manifest.bindings();
    if b.config {
        bindings.insert("config".into());
    }
    if b.secrets {
        bindings.insert("secrets".into());
    }
    for row in &manifest.kv_namespaces {
        bindings.insert(kv_grant(row.binding_name()));
    }
    if b.work_fs {
        bindings.insert("work_fs".into());
    }
    if b.oauth {
        bindings.insert("oauth".into());
    }
    if b.sockets {
        bindings.insert("sockets".into());
    }
    for webhook in &manifest.webhooks {
        bindings.insert(webhook_grant(&webhook.name));
    }
    for declared in &manifest.notifications.types {
        bindings.insert(notify_type_grant(&declared.id));
    }
    for name in &b.databases {
        bindings.insert(format!("{DATABASE_BINDING_PREFIX}{name}"));
    }
    for producer in &manifest.queues.producers {
        bindings.insert(queue_producer_grant(&producer.binding));
    }
    for consumer in &manifest.queues.consumers {
        bindings.insert(queue_consumer_grant(&consumer.queue));
    }
    for cron in &manifest.triggers.crons {
        bindings.insert(cron_grant(cron.as_str()));
    }
    for webhook in manifest.webhooks.iter().filter(|row| row.respond) {
        bindings.insert(webhook_respond_grant(&webhook.name));
    }
    for task in &manifest.ai.calls {
        bindings.insert(ai_task_grant(*task));
    }
    if let Some(observability) = &manifest.observability {
        for signal in &observability.signals {
            bindings.insert(observability_grant(*signal));
        }
    }
    for name in &b.host_env {
        bindings.insert(host_env_grant(name));
    }
    for path in &b.host_files {
        bindings.insert(host_file_grant(path));
    }
    if let Some(media) = &manifest.capabilities.media_hosts {
        bindings.extend(
            media
                .hosts
                .iter()
                .filter_map(|host| bookclerk_plugin_manifest::normalize_media_host(host))
                .map(|host| media_host_grant(&host)),
        );
    }
    if manifest.capabilities.gpu.is_some() {
        bindings.insert(GPU_BINDING.to_string());
    }
    for name in &b.buckets {
        bindings.insert(bucket_grant(name));
    }
    for name in &b.metrics_datasets {
        bindings.insert(metrics_grant(name));
    }
    let flags = manifest
        .workerd
        .as_ref()
        .map(|w| w.compatibility_flags.iter().cloned().collect())
        .unwrap_or_default();
    let domains: BTreeSet<String> = bookclerk_plugin_manifest::consent_domains_for(manifest)
        .unwrap_or_else(|_| {
            manifest
                .capabilities
                .network
                .domains
                .iter()
                .filter_map(|d| bookclerk_plugin_manifest::normalize_domain_pattern(d))
                .collect::<Vec<_>>()
        })
        .into_iter()
        .collect();
    let net = &manifest.capabilities.network;
    let tcp: BTreeSet<TcpGrant> = net
        .tcp
        .iter()
        .filter_map(|t| {
            let host = bookclerk_plugin_manifest::normalize_tcp_host(&t.host)?;
            let mut ports = t.ports.clone();
            ports.sort_unstable();
            ports.dedup();
            Some(TcpGrant { host, ports })
        })
        .collect();
    let address_cidrs: BTreeSet<String> = net
        .address_cidrs
        .iter()
        .filter_map(|raw| {
            bookclerk_plugin_manifest::CidrGrant::parse(raw)
                .ok()
                .map(|g| format!("{}/{}", g.network, g.prefix))
        })
        .collect();
    let own_user_agent_hosts: BTreeSet<String> = net
        .own_user_agent
        .iter()
        .flat_map(|own| own.hosts.iter())
        .filter_map(|raw| bookclerk_plugin_manifest::normalize_tcp_host(raw))
        .collect();
    let own_user_agent_reason = net
        .own_user_agent
        .as_ref()
        .map(|own| own.reason.trim().to_string());
    let host_env_reason = manifest
        .capabilities
        .host_env
        .as_ref()
        .map(|env| env.reason.trim().to_string());
    let host_files_reason = manifest
        .capabilities
        .host_files
        .as_ref()
        .map(|files| files.reason.trim().to_string());
    let media_hosts_reason = manifest
        .capabilities
        .media_hosts
        .as_ref()
        .map(|media| media.reason.trim().to_string());
    let gpu_reason = manifest
        .capabilities
        .gpu
        .as_ref()
        .map(|gpu| gpu.reason.trim().to_string());
    let metrics_blobs = manifest
        .metrics
        .datasets
        .iter()
        .map(|dataset| (dataset.binding.clone(), dataset.blobs.clone()))
        .collect();
    let (cpu_ms, subrequests) = if manifest.runtime == PluginRuntimeKind::Workerd {
        let effective = manifest
            .workerd
            .as_ref()
            .map(|workerd| workerd.limits.clone())
            .unwrap_or_default()
            .effective();
        (Some(effective.cpu_ms), Some(effective.subrequests))
    } else {
        (None, None)
    };
    let scope_requests = manifest.scope_requests();
    PluginGrant {
        schema_version: GRANT_SCHEMA_VERSION,
        plugin_key: String::new(),
        plugin_id: manifest.id.clone(),
        entrypoints: manifest
            .entrypoints
            .iter()
            .map(|e| e.wire_name().to_string())
            .collect(),
        scopes: scope_requests
            .iter()
            .map(|request| request.scope.clone())
            .collect(),
        refused_scopes: BTreeSet::new(),
        scope_requests,
        jobs: granted_jobs_from_manifest(manifest),
        network_mode: match manifest.capabilities.network.mode {
            crate::manifest::NetworkMode::Deny => "deny".into(),
            crate::manifest::NetworkMode::Outbound => "outbound".into(),
        },
        domains: domains.clone(),
        manifest_domains: domains,
        operator_added_domains: BTreeSet::new(),
        operator_denied_domains: BTreeSet::new(),
        tcp: tcp.clone(),
        manifest_tcp: tcp,
        operator_added_tcp: BTreeSet::new(),
        operator_denied_tcp: BTreeSet::new(),
        address_cidrs: address_cidrs.clone(),
        manifest_cidrs: address_cidrs,
        operator_added_cidrs: BTreeSet::new(),
        operator_denied_cidrs: BTreeSet::new(),
        allow_undeclared_public_redirects: net.allow_undeclared_public_redirects,
        operator_allow_undeclared_public_redirects: None,
        declared_own_user_agent_hosts: Some(own_user_agent_hosts.clone()),
        own_user_agent_hosts: Some(own_user_agent_hosts),
        own_user_agent_reason,
        host_env_reason,
        host_files_reason,
        media_hosts_reason,
        gpu_reason,
        metrics_blobs,
        host_file_targets: BTreeMap::new(),
        bucket_targets: BTreeMap::new(),
        own_user_agent_refused_hosts: BTreeSet::new(),
        bindings,
        compatibility_flags: flags,
        cpu_ms,
        subrequests,
        disk_mib: Some(PLUGIN_STATE_BUDGET_MIB_DEFAULT),
        memory_mib: Some(PLUGIN_JAIL_MEMORY_MIB_DEFAULT),
        // Native: tunable jail CPU. Workerd: isolate `cpu_ms` + host jail ceiling.
        cpu_rate_percent: if manifest.runtime == PluginRuntimeKind::Workerd {
            None
        } else {
            Some(PLUGIN_JAIL_CPU_RATE_DEFAULT)
        },
        // Native: operator-tunable extra budget. Workerd: host default headroom only.
        extra_processes: if manifest.runtime == PluginRuntimeKind::Workerd {
            None
        } else {
            Some(PLUGIN_JAIL_EXTRA_PROCESSES_DEFAULT)
        },
        approved_at: chrono::Utc::now().to_rfc3339(),
        setting_destinations: BTreeMap::new(),
        setting_network: SettingNetworkOverlay::default(),
    }
}

/// Granted destinations that reach a known chat, push or mail service: fetch
/// hosts that match [`bookclerk_plugin_manifest::KNOWN_NOTIFICATION_HOSTS`]
/// and TCP grants to those hosts or to an SMTP port, as `host` or
/// `host:port`.
fn notification_reach(grant: &PluginGrant) -> Vec<String> {
    let mut reached: Vec<String> = grant
        .domains
        .iter()
        .filter(|domain| bookclerk_plugin_manifest::reaches_notification_host(domain))
        .cloned()
        .collect();
    for tcp in &grant.tcp {
        for port in &tcp.ports {
            if bookclerk_plugin_manifest::SMTP_PORTS.contains(port)
                || bookclerk_plugin_manifest::reaches_notification_host(&tcp.host)
            {
                reached.push(format!("{}:{port}", tcp.host));
            }
        }
    }
    reached
}

/// One consent line for an approved or requested scope: what it allows, its
/// name, and whether the plugin needs it and why.
fn scope_line(grant: &PluginGrant, scope: &Scope) -> String {
    let mut line = format!("{} [{scope}]", scope.sentence());
    let Some(request) = grant.scope_requests.iter().find(|r| r.scope == *scope) else {
        return line;
    };
    let need = if request.required {
        "required"
    } else {
        "optional"
    };
    line.push_str(&format!(" ({need}"));
    if !request.reasons.is_empty() {
        line.push_str(&format!("; plugin's reason: {}", request.reasons.join(" ")));
    }
    line.push(')');
    line
}

/// Human-readable consent lines for CLI/UI.
#[must_use]
pub fn consent_summary(grant: &PluginGrant) -> Vec<String> {
    let mut lines = vec![
        format!(
            "Plugin: {} (entrypoints: {})",
            grant.plugin_id,
            if grant.entrypoints.is_empty() {
                "none".to_string()
            } else {
                grant
                    .entrypoints
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ),
        format!("Network: {}", grant.network_mode),
    ];
    lines.extend(grant.scopes.iter().map(|scope| scope_line(grant, scope)));
    if !grant.jobs.is_empty() {
        lines.push(format!(
            "Job triggers: {}",
            grant.jobs.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if grant.network_mode == "outbound" && grant.domains.is_empty() && grant.tcp.is_empty() {
        lines.push(
            "Outbound mode with no fetch hosts or TCP grants: the guest cannot fetch or \
             connect until the operator adds destinations. Ambient internet sockets are \
             not a grant."
                .into(),
        );
    }
    if !grant.domains.is_empty() {
        if grant
            .domains
            .contains(bookclerk_plugin_manifest::ANY_PUBLIC_HOST)
        {
            lines.push(
                "Workerd initial outbound domains: any public website (`*`); IP literals, \
                 private and loopback addresses stay refused."
                    .into(),
            );
        }
        let named: Vec<String> = grant
            .domains
            .iter()
            .filter(|d| d.as_str() != bookclerk_plugin_manifest::ANY_PUBLIC_HOST)
            .cloned()
            .collect();
        if !named.is_empty() {
            lines.push(format!(
                "Workerd initial outbound domains: {}",
                named.join(", ")
            ));
        }
        if !grant.operator_added_domains.is_empty() {
            lines.push(format!(
                "Operator-added destinations: {}",
                grant
                    .operator_added_domains
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        lines.push(
            "Redirect destinations must stay within this allowlist unless the operator grants undeclared public redirects; address-space policy still applies."
                .into(),
        );
        let pyodide = bookclerk_plugin_manifest::PYODIDE_EGRESS_HOSTS;
        let has_pyodide = pyodide
            .iter()
            .any(|h| grant.domains.iter().any(|d| d.eq_ignore_ascii_case(h)));
        if has_pyodide {
            lines.push(format!(
                "Python runtime hosts (Pyodide/CDN): {}",
                pyodide.join(", ")
            ));
        }
    }
    if !grant.tcp.is_empty() {
        let listed: Vec<String> = grant
            .tcp
            .iter()
            .map(|t| {
                let ports = t
                    .ports
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{}:[{}]", t.host, ports)
            })
            .collect();
        lines.push(format!("Raw TCP connect: {}", listed.join(", ")));
    }
    if !grant.address_cidrs.is_empty() {
        lines.push(format!(
            "Address-space CIDRs (in addition to the public Internet): {}",
            grant
                .address_cidrs
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if grant.network_mode == "outbound"
        && !grant
            .entrypoints
            .contains(bookclerk_plugin_manifest::Entrypoint::Notifier.wire_name())
    {
        let reached = notification_reach(grant);
        if !reached.is_empty() {
            lines.push(format!(
                "Can send messages outside Bookclerk: it is not a notifier but reaches chat, \
                 push or mail services ({})",
                reached.join(", ")
            ));
        }
    }
    if grant.allow_undeclared_public_redirects {
        lines.push(
            "Allow redirects to undeclared public destinations (address-space policy still applies)."
                .into(),
        );
    }
    if grant.network_mode == "outbound" {
        lines.extend(own_user_agent_summary(grant));
    }
    if !grant.bindings.is_empty() {
        lines.push(format!(
            "Host bindings: {}",
            grant
                .bindings
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let tasks: Vec<&str> = grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(AI_TASK_BINDING_PREFIX))
        .collect();
    if !tasks.is_empty() {
        lines.push(format!(
            "Can run the library's models on text or audio it chooses ({}); what it sends goes \
             to the model plugin that serves the task",
            tasks.join(", ")
        ));
    }
    let signals: Vec<&str> = grant
        .bindings
        .iter()
        .filter_map(|b| b.strip_prefix(OBSERVABILITY_BINDING_PREFIX))
        .map(|signal| {
            use bookclerk_plugin_manifest::ObservabilitySignalKind;
            // `data_points` and `tail` are wire names; say what they hold.
            if signal == ObservabilitySignalKind::DataPoints.as_str() {
                "plugins' custom metric points"
            } else if signal == ObservabilitySignalKind::Tail.as_str() {
                "finished requests, jobs and plugin calls with their logs (tail)"
            } else {
                signal
            }
        })
        .collect();
    if !signals.is_empty() {
        lines.push(format!(
            "Receives the library's {} after redaction (secrets removed; book titles and \
             paths kept unless the destination asks for stricter redaction) to send outside \
             Bookclerk",
            signals.join(", ")
        ));
    }
    let host_env = granted_host_env(grant);
    if !host_env.is_empty() {
        let id = if grant.plugin_id.is_empty() {
            "<ID>".to_string()
        } else {
            grant.plugin_id.to_ascii_uppercase()
        };
        let reason = grant
            .host_env_reason
            .as_deref()
            .unwrap_or("no reason given");
        lines.push(format!(
            "Reads values you set on this computer as `BOOKCLERK_PLUGIN_{id}__<NAME>`: {} \
             (plugin's reason: {reason})",
            host_env.join(", ")
        ));
    }
    let host_files = granted_host_files(grant);
    if !host_files.is_empty() {
        let reason = grant
            .host_files_reason
            .as_deref()
            .unwrap_or("no reason given");
        lines.push(format!(
            "Reads these files in the library's home folder (read-only): {} \
             (plugin's reason: {reason})",
            host_files.join(", ")
        ));
    }
    let media_hosts = granted_media_hosts(grant);
    if !media_hosts.is_empty() {
        let reason = grant
            .media_hosts_reason
            .as_deref()
            .unwrap_or("no reason given");
        lines.push(format!(
            "Names covers, pictures and samples for Bookclerk to download from: {} \
             (plugin's reason: {reason})",
            media_hosts.join(", ")
        ));
    }
    if grant_has_gpu(grant) {
        let reason = grant.gpu_reason.as_deref().unwrap_or("no reason given");
        lines.push(format!(
            "Computes on this computer's graphics card, which opens its driver to the plugin \
             (plugin's reason: {reason})"
        ));
    }
    for binding in granted_metrics_datasets(grant) {
        let blobs = grant
            .metrics_blobs
            .get(&binding)
            .filter(|blobs| !blobs.is_empty())
            .map_or_else(|| "none named".to_string(), |blobs| blobs.join(", "));
        lines.push(format!(
            "Writes custom metrics through `{binding}` with these attributes: {blobs}; they \
             go to every observability destination that takes metrics, and a local store \
             keeps each point as written, with its index"
        ));
    }
    for (prefix, says) in [
        (
            KV_BINDING_PREFIX,
            "Keeps its own keys and values in the library, in the namespaces bound as",
        ),
        (
            WEBHOOK_BINDING_PREFIX,
            "Receives requests that outside services send to its public webhook addresses",
        ),
        (
            NOTIFY_TYPE_BINDING_PREFIX,
            "Sends notifications to people of the library, of the types",
        ),
    ] {
        let named: Vec<&str> = grant
            .bindings
            .iter()
            .filter_map(|binding| binding.strip_prefix(prefix))
            .collect();
        if !named.is_empty() {
            lines.push(format!("{says}: {}", named.join(", ")));
        }
    }
    let responders = granted_webhook_responders(grant);
    if !responders.is_empty() {
        lines.push(format!(
            "Answers requests that outside services send to its webhooks: {}",
            responders.join(", ")
        ));
    }
    let databases = granted_database_bindings(grant);
    if !databases.is_empty() {
        lines.push(format!(
            "Plugin databases (isolated, plugin-owned): {}",
            databases.join(", ")
        ));
    }
    if !grant.compatibility_flags.is_empty() {
        lines.push(format!(
            "Compatibility flags: {}",
            grant
                .compatibility_flags
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(cpu_ms) = grant.cpu_ms {
        lines.push(format!("Workerd CPU limit: {cpu_ms} ms"));
    }
    if let Some(subrequests) = grant.subrequests {
        lines.push(format!("Workerd subrequest limit: {subrequests}"));
    }
    let disk = effective_disk_mib(grant.disk_mib);
    lines.push(format!(
        "Plugin disk budget: {disk} MiB each for data/ and tmp/ (host max {PLUGIN_STATE_BUDGET_MIB_MAX} MiB)"
    ));
    let memory = effective_memory_mib(grant.memory_mib);
    let proc_line = match grant.extra_processes {
        Some(_) => {
            let extra = effective_extra_processes(grant.extra_processes);
            format!(
                "{extra} additional processes/threads \
                 (host max extra {PLUGIN_JAIL_EXTRA_PROCESSES_MAX})"
            )
        }
        None => "process headroom host-managed (workerd launcher + isolate)".into(),
    };
    let cpu_line = match grant.cpu_rate_percent {
        Some(rate) => format!(
            "{} cores (native jail; host max {})",
            format_cpu_cores(percent_to_cores(effective_cpu_rate_percent(Some(rate)))),
            format_cpu_cores(host_cpu_cores_max())
        ),
        None if grant.cpu_ms.is_some() => format!(
            "CPU rate from host jail settings (workerd isolate budget is cpu_ms; host max {} cores)",
            format_cpu_cores(host_cpu_cores_max())
        ),
        None => format!(
            "{} cores (default; host max {})",
            format_cpu_cores(PLUGIN_JAIL_CPU_CORES_DEFAULT),
            format_cpu_cores(host_cpu_cores_max())
        ),
    };
    lines.push(format!(
        "Jail resources: {memory} MiB memory, {cpu_line}, {proc_line} \
         (host max memory {PLUGIN_JAIL_MEMORY_MIB_MAX} MiB)"
    ));
    lines.push(
        "Operator overrides may widen or narrow the manifest request; host hard caps still \
         apply. Bookclerk does not guarantee plugin behaviour if overrides remove capabilities \
         the guest needs."
            .into(),
    );
    lines
}

/// Consent lines saying which `User-Agent` the plugin's requests carry.
///
/// # Arguments
///
/// * `grant` - Grant or request being summarized.
///
/// # Returns
///
/// One line naming the host's agent, plus one naming the hosts that keep the
/// plugin's own agent and the manifest's reason, when there are any.
fn own_user_agent_summary(grant: &PluginGrant) -> Vec<String> {
    let mut lines = vec![format!(
        "User-Agent: requests identify as `{}`",
        bookclerk_plugin_manifest::host_user_agent()
    )];
    let own = grant.effective_own_user_agent_hosts();
    if !own.is_empty() {
        let hosts = own.into_iter().collect::<Vec<_>>().join(", ");
        let reason = grant
            .own_user_agent_reason
            .as_deref()
            .unwrap_or("no reason given");
        lines.push(format!(
            "Sends its own User-Agent instead to: {hosts} (plugin's reason: {reason})"
        ));
    }
    lines
}

/// Returns true when a stored network mode can satisfy a requested network mode.
///
/// # Arguments
///
/// * `existing` - Network mode already approved by the operator.
/// * `requested` - Network mode requested by the current plugin manifest.
///
/// # Returns
///
/// `true` when the modes match, or when an existing `deny` grant is stricter
/// than a requested `outbound` grant.
#[must_use]
pub fn network_compatible(existing: &str, requested: &str) -> bool {
    existing.eq_ignore_ascii_case(requested)
        || (existing.eq_ignore_ascii_case("deny") && requested.eq_ignore_ascii_case("outbound"))
}

/// True when an existing grant stays within the manifest request surface.
///
/// Used for **platform auto-grants** (installer envelope). Operator approvals
/// are not limited to this subset — see [`validate_approved_grant`]. A domain
/// is inside the surface when a requested pattern covers it, so an operator
/// may narrow `*` to named hosts, or when the operator added it.
#[must_use]
pub fn grant_within_ceiling(existing: &PluginGrant, requested: &PluginGrant) -> bool {
    network_compatible(&existing.network_mode, &requested.network_mode)
        && existing.domains.iter().all(|domain| {
            domain_approved(&requested.domains, domain)
                || existing.operator_added_domains.contains(domain)
        })
        && existing.bindings.is_subset(&requested.bindings)
        && existing
            .compatibility_flags
            .is_subset(&requested.compatibility_flags)
        && existing
            .scopes
            .iter()
            .all(|scope| scope_granted(&requested.scopes, scope))
        && missing_required_scopes(&existing.scopes, requested).is_empty()
        && existing.jobs.is_subset(&requested.jobs)
        && existing.entrypoints.is_subset(&requested.entrypoints)
}

/// True when a stored grant is usable for enable/spawn of this PluginKey.
///
/// The grant must be for the same PluginKey and the same manifest `id`: the
/// id names the host variables it approved, so a package that renames itself
/// asks again. That match is enough. Extra capabilities on a newer manifest
/// stay pending until the operator approves them; [`effective_grant`]
/// intersects.
#[must_use]
pub fn grant_covers(existing: &PluginGrant, requested: &PluginGrant) -> bool {
    existing.plugin_key == requested.plugin_key && existing.plugin_id == requested.plugin_id
}

/// Structural capabilities the current manifest requests that the stored grant
/// does not yet authorize.
#[must_use]
pub fn pending_structural(existing: &PluginGrant, requested: &PluginGrant) -> PendingStructural {
    let entrypoints = requested
        .entrypoints
        .difference(&existing.entrypoints)
        .cloned()
        .collect();
    let scopes = requested
        .scopes
        .iter()
        .filter(|scope| {
            !scope_granted(&existing.scopes, scope) && !refusal_stands(existing, requested, scope)
        })
        .cloned()
        .collect();
    let jobs = requested.jobs.difference(&existing.jobs).cloned().collect();
    // A dataset whose attribute names changed asks again: its blob values
    // leave the machine, so the operator approves the names, not only the
    // binding.
    let bindings = requested
        .bindings
        .iter()
        .filter(|token| {
            !existing.bindings.contains(*token) || metrics_blobs_changed(existing, requested, token)
        })
        .cloned()
        .collect();
    let compatibility_flags = requested
        .compatibility_flags
        .difference(&existing.compatibility_flags)
        .cloned()
        .collect();
    let own_user_agent_hosts = match &existing.own_user_agent_hosts {
        // A pre-permission grant keeps what the manifest declares.
        None => BTreeSet::new(),
        // A host the operator refused was answered, so it is not pending.
        Some(approved) => requested
            .approved_own_user_agent_hosts()
            .difference(approved)
            .filter(|host| !existing.own_user_agent_refused_hosts.contains(*host))
            .cloned()
            .collect(),
    };
    // Network the request asks for that the stored grant neither approved
    // (an approved pattern or range that already allows it counts) nor
    // denied: an operator denial is an answer, so it is not pending.
    let domains = requested
        .domains
        .iter()
        .filter(|domain| {
            !domain_approved(&existing.domains, domain)
                && !existing.operator_denied_domains.contains(*domain)
        })
        .cloned()
        .collect();
    let tcp = tcp_ports_where(&requested.tcp, |host, port| {
        !tcp_port_approved(&existing.tcp, host, port)
            && !tcp_port_listed(&existing.operator_denied_tcp, host, port)
    });
    let address_cidrs = requested
        .address_cidrs
        .iter()
        .filter(|cidr| {
            !cidr_approved(&existing.address_cidrs, cidr)
                && !existing.operator_denied_cidrs.contains(*cidr)
        })
        .cloned()
        .collect();
    // An explicit operator answer (either way) is not pending.
    let undeclared_public_redirects = requested.allow_undeclared_public_redirects
        && !existing.allow_undeclared_public_redirects
        && existing
            .operator_allow_undeclared_public_redirects
            .is_none();
    PendingStructural {
        entrypoints,
        scopes,
        jobs,
        bindings,
        compatibility_flags,
        own_user_agent_hosts,
        domains,
        tcp,
        address_cidrs,
        undeclared_public_redirects,
    }
}

/// True when `token` is a `metrics:<BINDING>` grant whose declared blob
/// names (the attributes its values leave the machine as) differ between
/// the stored grant and the request.
///
/// # Arguments
///
/// * `existing` - The stored grant.
/// * `requested` - The grant the current manifest asks for.
/// * `token` - One binding token.
///
/// # Returns
///
/// `false` for any other token.
fn metrics_blobs_changed(existing: &PluginGrant, requested: &PluginGrant, token: &str) -> bool {
    token
        .strip_prefix(METRICS_BINDING_PREFIX)
        .is_some_and(|binding| {
            existing.metrics_blobs.get(binding) != requested.metrics_blobs.get(binding)
        })
}

/// True when the approved fetch pattern `approved` allows every host the
/// requested pattern `requested` allows.
///
/// Patterns are normalized: an exact host, a `*.suffix` wildcard (the
/// suffix itself and every subdomain, as the egress policy matches), or
/// [`bookclerk_plugin_manifest::ANY_PUBLIC_HOST`] (every hostname, never an
/// IP literal). Restricted names such as `localhost` still need a CIDR at
/// run time under either pattern, so coverage does not change that. Either
/// side may end in `:port`: the approved entry must also grant every port the
/// requested one does (an entry without a port grants 80 and 443).
///
/// # Arguments
///
/// * `approved` - A pattern the stored grant approved.
/// * `requested` - A pattern the request asks for.
///
/// # Returns
///
/// `true` when `requested` is equal to or narrower than `approved`.
fn domain_pattern_covers(approved: &str, requested: &str) -> bool {
    use bookclerk_plugin_manifest::{split_domain_entry, ANY_PUBLIC_HOST, FETCH_DEFAULT_PORTS};
    if approved == requested {
        return true;
    }
    let (Some((approved, approved_port)), Some((requested, requested_port))) =
        (split_domain_entry(approved), split_domain_entry(requested))
    else {
        return false;
    };
    // An entry without a port grants the web ports; one with a port grants
    // that port only. The approved entry must grant every port requested.
    let ports_covered = match (approved_port, requested_port) {
        (None, None) => true,
        (None, Some(port)) => FETCH_DEFAULT_PORTS.contains(&port),
        (Some(_), None) => false,
        (Some(granted), Some(port)) => granted == port,
    };
    if !ports_covered {
        return false;
    }
    if approved == requested {
        return true;
    }
    if requested == ANY_PUBLIC_HOST {
        return false;
    }
    let host = requested.strip_prefix("*.").unwrap_or(requested);
    if approved == ANY_PUBLIC_HOST {
        return host.parse::<IpAddr>().is_err();
    }
    approved
        .strip_prefix("*.")
        .is_some_and(|rest| host == rest || host.ends_with(&format!(".{rest}")))
}

/// True when some pattern in `approved` covers `requested`
/// ([`domain_pattern_covers`]).
fn domain_approved(approved: &BTreeSet<String>, requested: &str) -> bool {
    approved
        .iter()
        .any(|pattern| domain_pattern_covers(pattern, requested))
}

/// True when an approved TCP grant allows `port` on every host `host` names.
///
/// `*` is a fetch grant only and allows no TCP host, as at run time.
fn tcp_port_approved(approved: &BTreeSet<TcpGrant>, host: &str, port: u16) -> bool {
    approved.iter().any(|grant| {
        grant.host != bookclerk_plugin_manifest::ANY_PUBLIC_HOST
            && grant.ports.contains(&port)
            && domain_pattern_covers(&grant.host, host)
    })
}

/// True when `grants` lists exactly `host` with `port` (operator denials are
/// recorded as the grants they deny, so they match by spelling).
fn tcp_port_listed(grants: &BTreeSet<TcpGrant>, host: &str, port: u16) -> bool {
    grants
        .iter()
        .any(|grant| grant.host == host && grant.ports.contains(&port))
}

/// True when some CIDR in `approved` contains the whole range `requested`.
///
/// A CIDR that does not parse covers nothing and is covered by nothing.
fn cidr_approved(approved: &BTreeSet<String>, requested: &str) -> bool {
    if approved.contains(requested) {
        return true;
    }
    let Ok(requested) = bookclerk_plugin_manifest::CidrGrant::parse(requested) else {
        return false;
    };
    approved.iter().any(|raw| {
        bookclerk_plugin_manifest::CidrGrant::parse(raw).is_ok_and(|range| {
            range.network.is_ipv4() == requested.network.is_ipv4()
                && range.prefix <= requested.prefix
                && range.contains(requested.network)
        })
    })
}

/// Keeps the ports of each grant for which `keep(host, port)` holds.
///
/// Each grant keeps its host and the order of its ports, so a grant whose
/// ports all pass comes back unchanged (and hashes the same).
///
/// # Arguments
///
/// * `grants` - TCP grants to filter.
/// * `keep` - Predicate over one host pattern and port.
///
/// # Returns
///
/// The grants with only the kept ports; grants left with no port are dropped.
fn tcp_ports_where(
    grants: &BTreeSet<TcpGrant>,
    keep: impl Fn(&str, u16) -> bool,
) -> BTreeSet<TcpGrant> {
    grants
        .iter()
        .filter_map(|grant| {
            let ports: Vec<u16> = grant
                .ports
                .iter()
                .copied()
                .filter(|port| keep(&grant.host, *port))
                .collect();
            (!ports.is_empty()).then(|| TcpGrant {
                host: grant.host.clone(),
                ports,
            })
        })
        .collect()
}

/// First line of [`PendingStructural::summary_lines`] and
/// [`crate::remote_request_changes`].
pub const PENDING_HEADER: &str = "Awaiting consent (not automatically approved):";

/// Newly requested capabilities awaiting operator consent: structural ones,
/// and network destinations wider than the stored grant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingStructural {
    /// Entrypoints declared by the current manifest but not granted.
    pub entrypoints: BTreeSet<String>,
    /// Scopes the current manifest asks for that were neither approved nor
    /// refused, and required ones even when refused.
    pub scopes: BTreeSet<Scope>,
    /// Job triggers declared by the current manifest but not granted.
    pub jobs: BTreeSet<String>,
    /// Host / database bindings declared by the current manifest but not granted.
    pub bindings: BTreeSet<String>,
    /// Compatibility flags declared by the current manifest but not granted.
    pub compatibility_flags: BTreeSet<String>,
    /// Hosts where the current manifest asks to keep its own `User-Agent`
    /// but the grant does not allow it yet.
    pub own_user_agent_hosts: BTreeSet<String>,
    /// Fetch host patterns (normalized, `*` for any public host) the request
    /// asks for that the grant neither approved nor denied.
    pub domains: BTreeSet<String>,
    /// TCP `host:ports` the request asks for that the grant neither approved
    /// nor denied, narrowed to the new ports.
    pub tcp: BTreeSet<TcpGrant>,
    /// CIDRs the request asks for that the grant neither approved nor denied.
    pub address_cidrs: BTreeSet<String>,
    /// The request asks to follow undeclared public redirects, which the
    /// grant does not allow and the operator never answered.
    pub undeclared_public_redirects: bool,
}

impl PendingStructural {
    /// True when the current manifest introduces no unapproved structural caps.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entrypoints.is_empty()
            && self.scopes.is_empty()
            && self.jobs.is_empty()
            && self.bindings.is_empty()
            && self.compatibility_flags.is_empty()
            && self.own_user_agent_hosts.is_empty()
            && self.domains.is_empty()
            && self.tcp.is_empty()
            && self.address_cidrs.is_empty()
            && !self.undeclared_public_redirects
    }

    /// CLI/UI lines for capabilities waiting on consent.
    #[must_use]
    pub fn summary_lines(&self) -> Vec<String> {
        if self.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![PENDING_HEADER.to_string()];
        if !self.entrypoints.is_empty() {
            lines.push(format!(
                "  entrypoints: {}",
                self.entrypoints
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        lines.extend(
            self.scopes
                .iter()
                .map(|scope| format!("  {} [{scope}]", scope.sentence())),
        );
        if !self.jobs.is_empty() {
            lines.push(format!(
                "  jobs: {}",
                self.jobs.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        if !self.bindings.is_empty() {
            lines.push(format!(
                "  bindings: {}",
                self.bindings.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        if !self.compatibility_flags.is_empty() {
            lines.push(format!(
                "  compatibility flags: {}",
                self.compatibility_flags
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.own_user_agent_hosts.is_empty() {
            lines.push(format!(
                "  own User-Agent for: {}",
                self.own_user_agent_hosts
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.domains.is_empty() {
            lines.push(format!(
                "  fetch hosts: {}",
                self.domains
                    .iter()
                    .map(|domain| pending_domain_label(domain))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.tcp.is_empty() {
            lines.push(format!(
                "  raw TCP connect: {}",
                self.tcp
                    .iter()
                    .map(|grant| format!(
                        "{}:[{}]",
                        grant.host,
                        grant
                            .ports
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.address_cidrs.is_empty() {
            lines.push(format!(
                "  address CIDRs: {}",
                self.address_cidrs
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if self.undeclared_public_redirects {
            lines.push("  follow undeclared public redirects".into());
        }
        lines
    }
}

/// How a pending fetch host reads on the consent diff: `*` reads plainly.
fn pending_domain_label(domain: &str) -> String {
    if domain == bookclerk_plugin_manifest::ANY_PUBLIC_HOST {
        "any public website (*)".into()
    } else {
        domain.to_string()
    }
}

/// Reconstructs operator network additions/denials relative to the current manifest.
fn classified_operator_network(
    existing: &PluginGrant,
    requested: &PluginGrant,
) -> (BTreeSet<String>, BTreeSet<String>) {
    if !existing.operator_added_domains.is_empty() || !existing.operator_denied_domains.is_empty() {
        return (
            existing.operator_added_domains.clone(),
            existing.operator_denied_domains.clone(),
        );
    }
    let manifest = if requested.manifest_domains.is_empty() {
        &requested.domains
    } else {
        &requested.manifest_domains
    };
    let added = existing.domains.difference(manifest).cloned().collect();
    // Legacy grants without explicit denials: do not treat "not yet stored"
    // manifest hosts as denied. They aren't approved either: they stay
    // pending until the operator answers (`merge_network_domains`).
    let denied = existing.operator_denied_domains.clone();
    (added, denied)
}

/// Effective outbound domains: (current manifest hosts an approved pattern
/// covers) ∪ operator additions − denials.
///
/// A host the current manifest asks for that the stored grant never approved
/// stays out until the operator approves it ([`pending_structural`]).
fn merge_network_domains(existing: &PluginGrant, requested: &PluginGrant) -> BTreeSet<String> {
    let (added, denied) = classified_operator_network(existing, requested);
    let manifest = if requested.manifest_domains.is_empty() {
        &requested.domains
    } else {
        &requested.manifest_domains
    };
    let mut domains: BTreeSet<String> = manifest
        .iter()
        .filter(|domain| domain_approved(&existing.domains, domain))
        .cloned()
        .collect();
    domains.extend(added);
    for d in denied {
        domains.remove(&d);
    }
    domains
}

/// Reconstructs operator TCP additions/denials relative to the current manifest.
fn classified_operator_tcp(
    existing: &PluginGrant,
    requested: &PluginGrant,
) -> (BTreeSet<TcpGrant>, BTreeSet<TcpGrant>) {
    if !existing.operator_added_tcp.is_empty() || !existing.operator_denied_tcp.is_empty() {
        return (
            existing.operator_added_tcp.clone(),
            existing.operator_denied_tcp.clone(),
        );
    }
    let added = existing
        .tcp
        .difference(&requested.manifest_tcp)
        .cloned()
        .collect();
    // Legacy grants without explicit TCP denials deny nothing; new package
    // hosts still need the approval to cover them (`merge_tcp`).
    let denied = existing.operator_denied_tcp.clone();
    (added, denied)
}

/// Operator-added TCP grants relative to the current manifest.
fn merge_operator_tcp(existing: &PluginGrant, requested: &PluginGrant) -> BTreeSet<TcpGrant> {
    classified_operator_tcp(existing, requested).0
}

/// Effective TCP: (current manifest ports an approved grant covers) ∪
/// operator additions − operator denials.
///
/// A host or port the current manifest asks for that the stored grant never
/// approved stays out until the operator approves it ([`pending_structural`]).
fn merge_tcp(existing: &PluginGrant, requested: &PluginGrant) -> BTreeSet<TcpGrant> {
    let (added, denied) = classified_operator_tcp(existing, requested);
    let mut tcp = tcp_ports_where(&requested.manifest_tcp, |host, port| {
        tcp_port_approved(&existing.tcp, host, port)
    });
    tcp.extend(added);
    for grant in denied {
        tcp.remove(&grant);
    }
    tcp
}

/// Reconstructs operator CIDR additions/denials relative to the current manifest.
fn classified_operator_cidrs(
    existing: &PluginGrant,
    requested: &PluginGrant,
) -> (BTreeSet<String>, BTreeSet<String>) {
    if !existing.operator_added_cidrs.is_empty() || !existing.operator_denied_cidrs.is_empty() {
        return (
            existing.operator_added_cidrs.clone(),
            existing.operator_denied_cidrs.clone(),
        );
    }
    let added = existing
        .address_cidrs
        .difference(&requested.manifest_cidrs)
        .cloned()
        .collect();
    // Legacy grants without explicit CIDR denials deny nothing; new package
    // CIDRs still need the approval to cover them (`merge_cidrs`).
    let denied = existing.operator_denied_cidrs.clone();
    (added, denied)
}

/// Effective CIDRs: (current manifest ranges inside an approved range) ∪
/// operator additions − operator denials.
///
/// A CIDR the current manifest asks for that the stored grant never approved
/// stays out until the operator approves it ([`pending_structural`]).
fn merge_cidrs(existing: &PluginGrant, requested: &PluginGrant) -> BTreeSet<String> {
    let (added, denied) = classified_operator_cidrs(existing, requested);
    let mut cidrs: BTreeSet<String> = requested
        .manifest_cidrs
        .iter()
        .filter(|cidr| cidr_approved(&existing.address_cidrs, cidr))
        .cloned()
        .collect();
    cidrs.extend(added);
    for cidr in denied {
        cidrs.remove(&cidr);
    }
    cidrs
}

/// Spawn/delivery grant: stored approval is authoritative, host-normalized.
///
/// Structural capabilities stay at the stored operator snapshot (narrowed).
/// Network destinations re-evaluate the current manifest against the stored
/// approval plus persisted operator additions/denials: the manifest can drop
/// a destination but never add one the operator did not approve, and
/// undeclared public redirects follow the manifest only while the stored
/// grant allows them. A stored grant that names no network mode denies the
/// network: what the manifest asks for is never an approval.
#[must_use]
pub fn effective_grant(existing: &PluginGrant, requested: &PluginGrant) -> PluginGrant {
    let network_mode = if existing.network_mode.is_empty() {
        "deny".to_string()
    } else {
        existing.network_mode.clone()
    };
    let (operator_added_domains, operator_denied_domains) =
        classified_operator_network(existing, requested);
    let (operator_added_cidrs, operator_denied_cidrs) =
        classified_operator_cidrs(existing, requested);
    PluginGrant {
        schema_version: existing.schema_version,
        plugin_key: if existing.plugin_key.is_empty() {
            requested.plugin_key.clone()
        } else {
            existing.plugin_key.clone()
        },
        plugin_id: if existing.plugin_id.is_empty() {
            requested.plugin_id.clone()
        } else {
            existing.plugin_id.clone()
        },
        entrypoints: intersect_structural(&existing.entrypoints, &requested.entrypoints),
        scopes: intersect_scopes(&existing.scopes, &requested.scopes),
        refused_scopes: existing.refused_scopes.clone(),
        scope_requests: requested.scope_requests.clone(),
        jobs: intersect_structural(&existing.jobs, &requested.jobs),
        network_mode,
        domains: merge_network_domains(existing, requested),
        manifest_domains: if requested.manifest_domains.is_empty() {
            requested.domains.clone()
        } else {
            requested.manifest_domains.clone()
        },
        operator_added_domains,
        operator_denied_domains,
        tcp: merge_tcp(existing, requested),
        manifest_tcp: requested.manifest_tcp.clone(),
        operator_added_tcp: merge_operator_tcp(existing, requested),
        operator_denied_tcp: classified_operator_tcp(existing, requested).1,
        address_cidrs: merge_cidrs(existing, requested),
        manifest_cidrs: requested.manifest_cidrs.clone(),
        operator_added_cidrs,
        operator_denied_cidrs,
        allow_undeclared_public_redirects: existing
            .operator_allow_undeclared_public_redirects
            .unwrap_or(
                requested.allow_undeclared_public_redirects
                    && existing.allow_undeclared_public_redirects,
            ),
        operator_allow_undeclared_public_redirects: existing
            .operator_allow_undeclared_public_redirects,
        // The stored approval is kept as is, so the effective grant hashes
        // like the stored one; the run-time set narrows it to the declared
        // hosts (see `effective_own_user_agent_hosts`).
        own_user_agent_hosts: existing.own_user_agent_hosts.clone(),
        own_user_agent_reason: requested.own_user_agent_reason.clone(),
        host_env_reason: requested.host_env_reason.clone(),
        host_files_reason: requested.host_files_reason.clone(),
        media_hosts_reason: requested.media_hosts_reason.clone(),
        gpu_reason: requested.gpu_reason.clone(),
        metrics_blobs: requested.metrics_blobs.clone(),
        host_file_targets: targets_of_approved(
            &existing.host_file_targets,
            &intersect_structural(&existing.bindings, &requested.bindings),
        ),
        bucket_targets: bucket_targets_of_approved(
            &existing.bucket_targets,
            &intersect_structural(&existing.bindings, &requested.bindings),
        ),
        own_user_agent_refused_hosts: existing.own_user_agent_refused_hosts.clone(),
        declared_own_user_agent_hosts: Some(requested.approved_own_user_agent_hosts()),
        bindings: intersect_structural(&existing.bindings, &requested.bindings)
            .into_iter()
            .filter(|token| !metrics_blobs_changed(existing, requested, token))
            .collect(),
        compatibility_flags: intersect_structural(
            &existing.compatibility_flags,
            &requested.compatibility_flags,
        ),
        // Budgets are operator/stored authority: never auto-widen from a newer
        // manifest when the stored grant left a field unset.
        cpu_ms: normalize_cpu_ms(existing.cpu_ms),
        subrequests: normalize_subrequests(existing.subrequests),
        disk_mib: Some(effective_disk_mib(existing.disk_mib)),
        memory_mib: Some(effective_memory_mib(existing.memory_mib)),
        cpu_rate_percent: existing
            .cpu_rate_percent
            .map(|v| effective_cpu_rate_percent(Some(v))),
        extra_processes: existing
            .extra_processes
            .map(|v| effective_extra_processes(Some(v))),
        approved_at: existing.approved_at.clone(),
        // Approvals of setting destinations are the operator's; spawn uses
        // one only while a value still derives it.
        setting_destinations: existing.setting_destinations.clone(),
        setting_network: SettingNetworkOverlay::default(),
    }
}

/// Intersects stored approval with the current manifest request.
///
/// Empty stored sets yield an empty result for every grant schema version.
/// Newly requested members stay pending until the operator approves them.
///
/// # Arguments
///
/// * `existing` - Stored operator-approved set.
/// * `requested` - Current manifest request.
fn intersect_structural<T: Clone + Ord>(
    existing: &BTreeSet<T>,
    requested: &BTreeSet<T>,
) -> BTreeSet<T> {
    existing.intersection(requested).cloned().collect()
}

/// Validates and normalizes an operator-supplied grant against host hard caps.
///
/// The manifest `baseline` supplies identity defaults and suggested values.
/// Operators may **narrow** structural capabilities (entrypoints, scopes,
/// host bindings, flags) and **widen or narrow** network destinations.
/// Inventing a structural capability the package did not declare is rejected.
/// Workerd / disk limits clamp to host maximums.
///
/// # Arguments
///
/// * `approved` - Operator-supplied grant draft.
/// * `baseline` - Consent request generated from the current manifest.
///
/// # Returns
///
/// A normalized grant with plugin identity and a fresh `approved_at`.
///
/// # Errors
///
/// Returns [`PluginError`] when identity mismatches, network mode is invalid,
/// a binding is unknown, or a domain pattern cannot be normalized.
///
/// # Panics
///
/// Panics when an internal invariant does not hold.
pub fn validate_approved_grant(
    approved: &PluginGrant,
    baseline: &PluginGrant,
) -> Result<PluginGrant> {
    if !approved.plugin_id.is_empty() && approved.plugin_id != baseline.plugin_id {
        return Err(PluginError::message(format!(
            "grant plugin id `{}` does not match `{}`",
            approved.plugin_id, baseline.plugin_id
        )));
    }
    if let Some(extra) = approved
        .entrypoints
        .difference(&baseline.entrypoints)
        .next()
    {
        return Err(PluginError::message(format!(
            "grant entrypoint `{extra}` is not declared by plugin.toml"
        )));
    }
    if let Some(extra) = approved.scopes.difference(&baseline.scopes).next() {
        return Err(PluginError::message(format!(
            "grant scope `{extra}` is not one plugin.toml asks for"
        )));
    }
    let scopes = settled_scopes(approved.scopes.iter().cloned());
    if let Some(extra) = approved.jobs.difference(&baseline.jobs).next() {
        return Err(PluginError::message(format!(
            "grant job trigger `{extra}` is not declared by plugin.toml (structural authority)"
        )));
    }
    let network_mode = if approved.network_mode.is_empty() {
        baseline.network_mode.clone()
    } else {
        approved.network_mode.clone()
    };
    if !network_mode.eq_ignore_ascii_case("deny") && !network_mode.eq_ignore_ascii_case("outbound")
    {
        return Err(PluginError::message(format!(
            "invalid network mode `{network_mode}` (expected deny or outbound)"
        )));
    }
    for binding in &approved.bindings {
        if let Some(name) = database_binding_name(binding) {
            if !bookclerk_plugin_manifest::is_valid_database_binding_name(name) {
                return Err(PluginError::message(format!(
                    "invalid database binding name `{name}` (expected [A-Z][A-Z0-9_]*)"
                )));
            }
            if !baseline.bindings.contains(binding) {
                return Err(PluginError::message(format!(
                    "grant database binding `{binding}` is not declared by plugin.toml"
                )));
            }
            continue;
        }
        if let Some(kind) = manifest_token_kind(binding) {
            if !baseline.bindings.contains(binding) {
                return Err(PluginError::message(format!(
                    "grant {kind} `{binding}` is not declared by plugin.toml"
                )));
            }
            continue;
        }
        if !KNOWN_HOST_BINDINGS
            .iter()
            .any(|known| binding.eq_ignore_ascii_case(known))
        {
            return Err(PluginError::message(format!(
                "unknown host binding `{binding}`"
            )));
        }
        let known = KNOWN_HOST_BINDINGS
            .iter()
            .find(|known| binding.eq_ignore_ascii_case(known))
            .copied()
            .unwrap_or(binding.as_str());
        if !baseline
            .bindings
            .iter()
            .any(|b| b.eq_ignore_ascii_case(known) || b == binding)
        {
            return Err(PluginError::message(format!(
                "grant binding `{binding}` is not declared by plugin.toml (structural authority)"
            )));
        }
    }
    if let Some(extra) = approved
        .compatibility_flags
        .difference(&baseline.compatibility_flags)
        .next()
    {
        return Err(PluginError::message(format!(
            "grant compatibility flag `{extra}` is not declared by plugin.toml (structural authority)"
        )));
    }
    let declared_own_hosts = baseline.approved_own_user_agent_hosts();
    let own_user_agent_hosts = match &approved.own_user_agent_hosts {
        None => declared_own_hosts.clone(),
        Some(hosts) => {
            let mut normalized = BTreeSet::new();
            for raw in hosts {
                let Some(host) = bookclerk_plugin_manifest::normalize_tcp_host(raw) else {
                    return Err(PluginError::message(format!(
                        "invalid own user-agent host `{raw}`"
                    )));
                };
                if !declared_own_hosts.contains(&host) {
                    return Err(PluginError::message(format!(
                        "own user-agent host `{host}` is not declared by plugin.toml \
                         (structural authority)"
                    )));
                }
                normalized.insert(host);
            }
            normalized
        }
    };
    let own_user_agent_refused_hosts: BTreeSet<String> = declared_own_hosts
        .difference(&own_user_agent_hosts)
        .cloned()
        .collect();
    // With network access off no request leaves, so an overlap is moot.
    if !network_mode.eq_ignore_ascii_case("deny") {
        if let Some((refused, approved_host)) =
            own_user_agent_conflict(&own_user_agent_hosts, &own_user_agent_refused_hosts)
        {
            return Err(own_user_agent_conflict_error(&refused, &approved_host));
        }
    }
    let mut domains = BTreeSet::new();
    for raw in &approved.domains {
        let Some(normalized) = bookclerk_plugin_manifest::normalize_domain_pattern(raw) else {
            return Err(PluginError::message(format!(
                "invalid domain pattern `{raw}`"
            )));
        };
        domains.insert(normalized);
    }
    let bindings = approved
        .bindings
        .iter()
        .map(|b| {
            if database_binding_name(b).is_some() || manifest_token_kind(b).is_some() {
                // Preserve the case-sensitive binding or queue name, or the
                // cron source (`MON` stays `MON`), after the prefix.
                return b.clone();
            }
            KNOWN_HOST_BINDINGS
                .iter()
                .find(|known| b.eq_ignore_ascii_case(known))
                .map(|known| (*known).to_string())
                .unwrap_or_else(|| b.to_ascii_lowercase())
        })
        .collect();
    let compatibility_flags = approved
        .compatibility_flags
        .iter()
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let host_file_targets = validated_host_file_targets(&approved.host_file_targets, &bindings)?;
    let bucket_targets = validated_bucket_targets(&approved.bucket_targets, &bindings)?;
    let cpu_ms = approved
        .cpu_ms
        .or(baseline.cpu_ms)
        .map(|raw| normalize_cpu_ms(Some(raw)).expect("Some input returns Some"));
    let subrequests = approved
        .subrequests
        .or(baseline.subrequests)
        .map(|raw| normalize_subrequests(Some(raw)).expect("Some input returns Some"));
    let disk_mib = Some(effective_disk_mib(approved.disk_mib.or(baseline.disk_mib)));
    let memory_mib = Some(effective_memory_mib(
        approved.memory_mib.or(baseline.memory_mib),
    ));
    let cpu_rate_percent = approved
        .cpu_rate_percent
        .or(baseline.cpu_rate_percent)
        .map(|v| effective_cpu_rate_percent(Some(v)));
    let extra_processes = approved
        .extra_processes
        .or(baseline.extra_processes)
        .map(|v| effective_extra_processes(Some(v)));
    Ok(PluginGrant {
        schema_version: GRANT_SCHEMA_VERSION,
        plugin_key: baseline.plugin_key.clone(),
        plugin_id: baseline.plugin_id.clone(),
        entrypoints: approved.entrypoints.clone(),
        refused_scopes: baseline.scopes.difference(&scopes).cloned().collect(),
        scopes,
        scope_requests: baseline.scope_requests.clone(),
        jobs: approved.jobs.clone(),
        network_mode: network_mode.to_ascii_lowercase(),
        domains: domains.clone(),
        manifest_domains: baseline.domains.clone(),
        operator_added_domains: domains.difference(&baseline.domains).cloned().collect(),
        operator_denied_domains: baseline.domains.difference(&domains).cloned().collect(),
        tcp: approved.tcp.clone(),
        manifest_tcp: baseline.manifest_tcp.clone(),
        operator_added_tcp: approved
            .tcp
            .difference(&baseline.manifest_tcp)
            .cloned()
            .collect(),
        operator_denied_tcp: baseline
            .manifest_tcp
            .difference(&approved.tcp)
            .cloned()
            .collect(),
        address_cidrs: approved.address_cidrs.clone(),
        manifest_cidrs: baseline.manifest_cidrs.clone(),
        operator_added_cidrs: approved
            .address_cidrs
            .difference(&baseline.manifest_cidrs)
            .cloned()
            .collect(),
        operator_denied_cidrs: baseline
            .manifest_cidrs
            .difference(&approved.address_cidrs)
            .cloned()
            .collect(),
        allow_undeclared_public_redirects: approved.allow_undeclared_public_redirects,
        operator_allow_undeclared_public_redirects: if approved.allow_undeclared_public_redirects
            != baseline.allow_undeclared_public_redirects
        {
            Some(approved.allow_undeclared_public_redirects)
        } else {
            approved.operator_allow_undeclared_public_redirects
        },
        own_user_agent_refused_hosts,
        own_user_agent_hosts: Some(own_user_agent_hosts),
        own_user_agent_reason: baseline.own_user_agent_reason.clone(),
        host_env_reason: baseline.host_env_reason.clone(),
        host_files_reason: baseline.host_files_reason.clone(),
        media_hosts_reason: baseline.media_hosts_reason.clone(),
        gpu_reason: baseline.gpu_reason.clone(),
        metrics_blobs: baseline.metrics_blobs.clone(),
        host_file_targets,
        bucket_targets,
        declared_own_user_agent_hosts: None,
        bindings,
        compatibility_flags,
        cpu_ms,
        subrequests,
        disk_mib,
        memory_mib,
        cpu_rate_percent,
        extra_processes,
        approved_at: chrono::Utc::now().to_rfc3339(),
        // The caller computes setting approvals from the instances' current
        // values (`approve_setting_destinations`); an operator body cannot
        // name its own.
        setting_destinations: BTreeMap::new(),
        setting_network: SettingNetworkOverlay::default(),
    })
}

/// Re-approves the current request on top of a stored grant, keeping the
/// operator's earlier answers.
///
/// This is what accepting the web consent dialog unchanged does, for a
/// caller with no dialog (`bookclerk plugins approve`):
///
/// - Structural capabilities (entrypoints, jobs, bindings, compatibility
///   flags) are what the current version declares.
/// - Scopes are the ones it asks for, minus the optional ones an
///   Administrator refused.
/// - Network destinations are the request's, minus the destinations the
///   operator denied, plus the ones they added (`operator_denied_*` /
///   `operator_added_*`, rebuilt for legacy grants as [`effective_grant`]
///   does). A TCP denial removes the denied ports of that host.
/// - Network mode stays `deny` when the operator turned network off for a
///   version that asked for destinations; otherwise it is the request's.
/// - The operator's redirect answer and the own `User-Agent` hosts they
///   refused stay answered; a host the request newly declares is approved.
/// - Budgets are the request's: a grant cannot tell a budget the operator
///   chose from one it inherited, and a new version may need more.
///
/// The draft then goes through [`validate_approved_grant`], so the stored
/// `operator_*` sets are recomputed against the current request.
///
/// # Arguments
///
/// * `existing` - The stored grant for this PluginKey.
/// * `requested` - Consent request generated from the current manifest.
///
/// # Returns
///
/// The normalized grant to store.
///
/// # Errors
///
/// Returns [`PluginError`] when the draft fails [`validate_approved_grant`]
/// (for example a stored addition is no longer a valid pattern).
pub fn reapprove_grant(existing: &PluginGrant, requested: &PluginGrant) -> Result<PluginGrant> {
    // Additions are what the stored grant holds beyond what the version it
    // approved declared, so destinations an upgrade drops leave with it
    // instead of turning into operator additions. Grants that never recorded
    // that version's request fall back to the new one.
    let baseline = approved_request(existing, requested);
    let (added_domains, denied_domains) = classified_operator_network(existing, &baseline);
    let (added_tcp, denied_tcp) = classified_operator_tcp(existing, &baseline);
    let (added_cidrs, denied_cidrs) = classified_operator_cidrs(existing, &baseline);
    let mut draft = requested.clone();
    draft.domains = requested
        .domains
        .iter()
        .filter(|domain| !denied_domains.contains(*domain))
        .cloned()
        .chain(added_domains)
        .collect();
    draft.tcp = tcp_ports_where(&requested.tcp, |host, port| {
        !tcp_port_listed(&denied_tcp, host, port)
    });
    draft.tcp.extend(added_tcp);
    draft.address_cidrs = requested
        .address_cidrs
        .iter()
        .filter(|cidr| !denied_cidrs.contains(*cidr))
        .cloned()
        .chain(added_cidrs)
        .collect();
    // A stored grant with destinations, or a request for them on record,
    // means network was asked for and the operator turned it off.
    let asked_for_network = !existing.manifest_domains.is_empty()
        || !existing.manifest_tcp.is_empty()
        || !existing.manifest_cidrs.is_empty()
        || !existing.domains.is_empty()
        || !existing.tcp.is_empty()
        || !existing.address_cidrs.is_empty();
    if existing.network_mode.eq_ignore_ascii_case("deny") && asked_for_network {
        draft.network_mode = existing.network_mode.clone();
    }
    if let Some(answer) = existing.operator_allow_undeclared_public_redirects {
        draft.allow_undeclared_public_redirects = answer;
    }
    draft.operator_allow_undeclared_public_redirects =
        existing.operator_allow_undeclared_public_redirects;
    draft.scopes = reasked_scopes(existing, requested);
    draft.own_user_agent_hosts = existing.own_user_agent_hosts.as_ref().map(|_| {
        requested
            .approved_own_user_agent_hosts()
            .difference(&existing.own_user_agent_refused_hosts)
            .cloned()
            .collect()
    });
    validate_approved_grant(&draft, requested)
}

/// The request the stored grant was approved against: its recorded
/// `manifest_*` sets, each falling back to `requested`'s when the grant
/// recorded none.
///
/// # Arguments
///
/// * `existing` - The stored grant.
/// * `requested` - The current package's request.
fn approved_request(existing: &PluginGrant, requested: &PluginGrant) -> PluginGrant {
    let mut baseline = requested.clone();
    if !existing.manifest_domains.is_empty() {
        baseline.manifest_domains = existing.manifest_domains.clone();
    }
    if !existing.manifest_tcp.is_empty() {
        baseline.manifest_tcp = existing.manifest_tcp.clone();
    }
    if !existing.manifest_cidrs.is_empty() {
        baseline.manifest_cidrs = existing.manifest_cidrs.clone();
    }
    baseline
}

/// Clamps an optional CPU budget through [`WorkerdLimits::effective`].
fn normalize_cpu_ms(value: Option<u32>) -> Option<u32> {
    value.map(|cpu_ms| {
        WorkerdLimits {
            cpu_ms: Some(cpu_ms),
            subrequests: None,
        }
        .effective()
        .cpu_ms
    })
}

/// Clamps an optional subrequest budget through [`WorkerdLimits::effective`].
fn normalize_subrequests(value: Option<u32>) -> Option<u32> {
    value.map(|subrequests| {
        WorkerdLimits {
            cpu_ms: None,
            subrequests: Some(subrequests),
        }
        .effective()
        .subrequests
    })
}

/// Resolved disk budget in MiB (default + host clamp).
#[must_use]
pub fn effective_disk_mib(value: Option<u32>) -> u32 {
    value
        .unwrap_or(PLUGIN_STATE_BUDGET_MIB_DEFAULT)
        .clamp(1, PLUGIN_STATE_BUDGET_MIB_MAX)
}

/// Resolved jail Spec memory ceiling in MiB.
#[must_use]
pub fn effective_memory_mib(value: Option<u32>) -> u32 {
    value
        .unwrap_or(PLUGIN_JAIL_MEMORY_MIB_DEFAULT)
        .clamp(1, PLUGIN_JAIL_MEMORY_MIB_MAX)
}

/// Resolved jail Spec CPU rate as percent of one logical CPU.
///
/// Clamped to `1..=`[`host_cpu_rate_max`] (100 × logical CPUs).
#[must_use]
pub fn effective_cpu_rate_percent(value: Option<u32>) -> u32 {
    value
        .unwrap_or(PLUGIN_JAIL_CPU_RATE_DEFAULT)
        .clamp(1, host_cpu_rate_max())
}

/// Host CPU rate ceiling in one-core percent units (`logical_cpus × 100`).
#[must_use]
pub fn host_cpu_rate_max() -> u32 {
    bookclerk_sandbox::host_cpu_rate_max()
}

/// Logical CPUs visible to this process (at least 1).
#[must_use]
pub fn node_logical_cpus() -> u32 {
    bookclerk_sandbox::node_logical_cpus()
}

/// Format cores for operator-facing text (`0.80`).
#[must_use]
pub fn format_cpu_cores(cores: f64) -> String {
    format!("{:.2}", effective_cpu_cores(Some(cores)))
}

/// Resolved disk budget in bytes for `data/` and `tmp/` checks.
#[must_use]
pub fn effective_disk_budget_bytes(grant: Option<&PluginGrant>) -> u64 {
    u64::from(effective_disk_mib(grant.and_then(|g| g.disk_mib))) * 1024 * 1024
}

/// Refuses to run a plugin whose required scopes are not all approved.
///
/// # Errors
///
/// Returns an error naming the missing scopes.
pub(crate) fn require_scopes(
    alias: &str,
    approved: &BTreeSet<Scope>,
    requested: &PluginGrant,
) -> Result<()> {
    let missing = missing_required_scopes(approved, requested);
    if missing.is_empty() {
        return Ok(());
    }
    Err(PluginError::message(format!(
        "plugin `{alias}` cannot run without {}, which nobody has allowed yet; review it with \
         `bookclerk plugins approve {alias}`",
        scope_list(&missing)
    )))
}

/// Require an operator grant before enable **or** every external spawn.
///
/// # Arguments
///
/// * `files_dir` - Bookclerk files directory containing `plugin-grants.json`.
/// * `manifest` - Plugin manifest whose id must have a stored grant.
///
/// # Returns
///
/// Effective [`PluginGrant`] (operator approval, host-normalized).
///
/// # Errors
///
/// Returns [`PluginError`] when no grant exists for the plugin id, or the
/// grant leaves out a scope the plugin cannot run without.
pub fn require_grant(
    files_dir: &Path,
    plugin: &crate::discover::DiscoveredPlugin,
) -> Result<PluginGrant> {
    let store = PluginGrantStore::load(files_dir)?;
    let requested = consent_request(&plugin.manifest, plugin.plugin_key());
    let existing = store.get_by_plugin_key(plugin.plugin_key().canonical());
    match existing {
        Some(existing) if grant_covers(existing, &requested) => {
            require_scopes(plugin.alias(), &existing.scopes, &requested)?;
            Ok(effective_grant(existing, &requested))
        }
        Some(_) => Err(PluginError::message(format!(
            "plugin `{}` grant does not match this plugin; re-approve with `bookclerk plugins approve {}`",
            plugin.alias(), plugin.alias()
        ))),
        None => Err(PluginError::message(format!(
            "plugin `{}` has no permission grant; run `bookclerk plugins approve {}` first",
            plugin.alias(), plugin.alias()
        ))),
    }
}

/// True when `grant.bindings` contains `name` (case-insensitive).
#[must_use]
pub fn grant_has_binding(grant: &PluginGrant, name: &str) -> bool {
    grant
        .bindings
        .iter()
        .any(|binding| binding.eq_ignore_ascii_case(name))
}

/// Maps a `describe()` env binding name onto the persisted grant token.
///
/// Host bindings (`CONFIG`, `[secrets]`, `[work_fs]`, `[oauth]`, `[sockets]`)
/// are authorized through [`PluginGrant::bindings`]. A `[[kv_namespaces]]`
/// binding needs no token to start: one the operator did not approve
/// ([`PluginGrant::allows_kv`]) is left out of the guest's `env`. `WEBHOOKS` serves every
/// `[[webhooks]]` row, so it needs one of them approved ([`require_webhooks`])
/// rather than one token. Producer `EVENTS` names are
/// authorized through [`PluginGrant::scopes`] instead.
fn grant_binding_for_described(manifest: &PluginManifest, env_name: &str) -> Option<&'static str> {
    use bookclerk_plugin_manifest::{
        CONFIG_BINDING, DEFAULT_OAUTH_BINDING, DEFAULT_SECRETS_BINDING, DEFAULT_SOCKETS_BINDING,
        DEFAULT_WORK_FS_BINDING,
    };
    // Queue producer bindings are checked by `validate_described_capabilities`
    // through `queue_producers`; the env name itself needs no grant token here.
    if manifest
        .queues
        .producers
        .iter()
        .any(|p| p.binding == env_name)
    {
        return None;
    }
    if env_name == CONFIG_BINDING {
        return Some("config");
    }
    if manifest
        .secrets
        .as_ref()
        .is_some_and(|binding| env_name == binding.name_or(DEFAULT_SECRETS_BINDING))
    {
        return Some("secrets");
    }
    if manifest
        .work_fs
        .as_ref()
        .is_some_and(|binding| env_name == binding.name_or(DEFAULT_WORK_FS_BINDING))
    {
        return Some("work_fs");
    }
    if manifest
        .oauth
        .as_ref()
        .is_some_and(|binding| env_name == binding.name_or(DEFAULT_OAUTH_BINDING))
    {
        return Some("oauth");
    }
    if manifest
        .sockets
        .as_ref()
        .is_some_and(|binding| env_name == binding.name_or(DEFAULT_SOCKETS_BINDING))
    {
        return Some("sockets");
    }
    None
}

/// Fails closed when a guest expects `WEBHOOKS` and the grant approves none
/// of its `[[webhooks]]` rows. With some approved the guest starts, and the
/// binding and the public route refuse the others by name.
///
/// # Errors
///
/// Returns an error naming the plugin to approve again.
fn require_webhooks(manifest: &PluginManifest, grant: &PluginGrant) -> Result<()> {
    if manifest.webhooks.is_empty() || !granted_webhooks(manifest, grant).is_empty() {
        return Ok(());
    }
    Err(PluginError::message(format!(
        "plugin `{}` grant approves none of its webhooks; re-approve with \
         `bookclerk plugins approve {}`",
        grant.plugin_id, grant.plugin_id
    )))
}

/// Fail closed when a delivery site needs a binding the covering grant lacks.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn require_binding(grant: &PluginGrant, name: &str) -> Result<()> {
    if grant_has_binding(grant, name) {
        Ok(())
    } else {
        Err(PluginError::message(format!(
            "plugin `{}` grant lacks binding `{name}`; re-approve with `bookclerk plugins approve {}`",
            grant.plugin_id, grant.plugin_id
        )))
    }
}

/// Spawn `config` payload: non-empty settings only when the grant includes `config`.
#[must_use]
pub fn spawn_config_for_grant(
    grant: &PluginGrant,
    config_table: serde_json::Value,
) -> serde_json::Value {
    if grant_has_binding(grant, "config") {
        config_table
    } else {
        serde_json::json!({})
    }
}

/// Verified Bookclerk platform artifacts skip the consent UX when the
/// installed payload still matches the host-stamped receipt and the request
/// stays in the installer envelope ([`is_platform_envelope`]).
pub fn ensure_platform_grant(
    files_dir: &Path,
    plugin: &crate::discover::DiscoveredPlugin,
) -> Result<PluginGrant> {
    if !plugin.identity.provenance.grants_platform_defaults()
        || !bookclerk_plugin_catalog::is_platform_plugin_key(plugin.plugin_key())
    {
        return require_grant(files_dir, plugin);
    }
    let requested = consent_request(&plugin.manifest, plugin.plugin_key());
    if !is_safe_platform_request(&requested) {
        return Err(PluginError::message(format!(
            "platform plugin `{}` declares capabilities outside the installer envelope; \
             run `bookclerk plugins approve {}`",
            plugin.alias(),
            plugin.alias()
        )));
    }
    let mut store = PluginGrantStore::load(files_dir)?;
    match store.get_by_plugin_key(plugin.plugin_key().canonical()) {
        Some(existing) if grant_within_ceiling(existing, &requested) => {
            Ok(effective_grant(existing, &requested))
        }
        Some(_) | None => {
            store.upsert(requested.clone());
            store.save(files_dir)?;
            Ok(requested)
        }
    }
}

/// Resolve the covering grant for spawn: verified platform auto-grant, else [`require_grant`].
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn spawn_grant(
    files_dir: &Path,
    plugin: &crate::discover::DiscoveredPlugin,
) -> Result<PluginGrant> {
    if let Some(version_grant) = &plugin.version_grant {
        // A released plugin's consent is the grant recorded on its release
        // row (approved once for the library), checked against this tree's
        // manifest exactly as a host grant would be.
        let requested = consent_request(&plugin.manifest, plugin.plugin_key());
        return if grant_covers(version_grant, &requested) {
            require_scopes(plugin.alias(), &version_grant.scopes, &requested)?;
            let mut grant = effective_grant(version_grant, &requested);
            // Setting destinations are approved on this host's consent form
            // (they follow this host's instance values), not on the release.
            if let Some(local) = PluginGrantStore::load(files_dir)?
                .get_by_plugin_key(plugin.plugin_key().canonical())
            {
                grant
                    .setting_destinations
                    .clone_from(&local.setting_destinations);
            }
            Ok(grant)
        } else {
            Err(PluginError::message(format!(
                "plugin `{}` release grant does not cover this release; re-approve with \
                 `bookclerk plugins approve {}`",
                plugin.alias(),
                plugin.alias()
            )))
        };
    }
    if plugin.identity.provenance.grants_platform_defaults()
        && bookclerk_plugin_catalog::is_platform_plugin_key(plugin.plugin_key())
    {
        ensure_platform_grant(files_dir, plugin)
    } else {
        require_grant(files_dir, plugin)
    }
}

/// Injects effective-grant overrides for `bookclerk-workerd` into a guest command.
///
/// Must be called after `env_clear` (explicit `BOOKCLERK_*` is blocked from
/// inheritance). Domains are always set (possibly empty) so a subset approval
/// cannot fall back to the full manifest allowlist.
///
/// # Arguments
///
/// * `cmd` - Guest process command being prepared for spawn.
/// * `grant` - Effective covering grant for this plugin.
pub fn inject_workerd_grant_env(cmd: &mut Command, grant: &PluginGrant) {
    cmd.env(WORKERD_GRANT_NETWORK_MODE_ENV, &grant.network_mode);
    let domains = grant
        .effective_domains()
        .into_iter()
        .collect::<Vec<_>>()
        .join(",");
    cmd.env(WORKERD_GRANT_DOMAINS_ENV, domains);
    if let Some(cpu_ms) = grant.cpu_ms {
        cmd.env(WORKERD_GRANT_CPU_MS_ENV, cpu_ms.to_string());
    }
    if let Some(subrequests) = grant.subrequests {
        cmd.env(WORKERD_GRANT_SUBREQUESTS_ENV, subrequests.to_string());
    }
    if let Ok(policy) = serde_json::to_string(&grant.egress_policy()) {
        cmd.env(WORKERD_GRANT_POLICY_ENV, policy);
    }
}

/// Overlay TCP + CIDR implied by host configuration (not persisted).
///
/// Not operator-invented structural authority. The operator already configured
/// the destination URL; spawn injects matching `EgressPolicy` so the nested
/// native guest can `connect()` it. Covers:
///
/// - active Postgres `[database.postgres].url`
///
/// Occupancy is uniquified with [`crate::resolve_plugin_slot`]: a bare alias
/// overlays only the unique occupant, and a PluginKey never overlays a twin.
///
/// No-op unless the covering grant is outbound.
///
/// # Arguments
///
/// * `grant` - Effective covering grant (mutated in place).
/// * `plugin` - Guest being spawned.
/// * `config` - Host config (URL already env-applied).
/// * `discovered` - Installs used to uniquify occupancy (must include `plugin`).
pub fn overlay_host_implied_network(
    grant: &mut PluginGrant,
    plugin: &crate::discover::DiscoveredPlugin,
    config: &Config,
    discovered: &[crate::discover::DiscoveredPlugin],
) {
    if !grant.network_mode.eq_ignore_ascii_case("outbound") {
        return;
    }
    overlay_postgres_url(grant, plugin, config, discovered);
}

/// SHA-256 of host config that participates in implied network overlays.
///
/// Changing a Postgres URL must mint a new executor
/// `configuration_revision` and fence live sessions. Plugin endpoints are
/// network settings the operator approves, not host overlays.
#[must_use]
pub fn host_overlay_config_digest(config: &Config) -> String {
    let mut hasher = Sha256::new();
    hasher.update(config.database.plugin.as_bytes());
    hasher.update(b"\npostgres\n");
    hasher.update(
        config
            .database
            .postgres
            .url
            .as_deref()
            .unwrap_or("")
            .as_bytes(),
    );
    hasher.update(b"\n");
    if let Some(path) = &config.database.postgres.url_file {
        hasher.update(path.to_string_lossy().as_bytes());
    }
    if config.database.postgres.stored_credential {
        hasher.update(b"\nstored_credential");
    }
    hex::encode(hasher.finalize())
}

/// Recomputes effective overlay authority and fences sessions that no longer match.
///
/// Host-config destination changes do not touch `plugin-grants.json`, so the
/// grant watcher cannot see them. Config reload must call this.
///
/// A revision mismatch fences that session only. Several vats may share one
/// PluginKey with different effective revisions, and cancelling the key would
/// kill a sibling whose authority did not change.
pub fn reconcile_host_overlay_authority(config: &Config) {
    let discovered = match crate::discover_plugins(config) {
        Ok(found) => found,
        Err(err) => {
            tracing::warn!(error = %err, "cannot reconcile overlay authority without discovery");
            return;
        }
    };
    let store = match PluginGrantStore::load(&config.paths().files_dir) {
        Ok(store) => store,
        Err(err) => {
            tracing::warn!(error = %err, "cannot reconcile overlay authority without grants");
            return;
        }
    };
    for session in crate::authority::live_overlay_sessions() {
        let key = session.plugin_key.as_str();
        let Some(plugin) = discovered
            .iter()
            .find(|plugin| plugin.plugin_key().canonical() == key)
        else {
            continue;
        };
        let Some(persisted) = store.get_by_plugin_key(key) else {
            crate::authority::fence_stale_sessions(key, "");
            continue;
        };
        let mut effective = persisted.clone();
        overlay_host_implied_network(&mut effective, plugin, config, &discovered);
        let current = crate::authority::authority_revision(&effective);
        if current != session.revision {
            crate::authority::fence_session(&session.cancelled);
        }
    }
}

/// True when `plugin` is the unique occupant of `spec` among `discovered`.
fn overlay_unique_occupant(
    plugin: &crate::discover::DiscoveredPlugin,
    spec: &str,
    discovered: &[crate::discover::DiscoveredPlugin],
) -> bool {
    matches!(
        crate::discover::resolve_plugin_slot(discovered, spec),
        Ok(Some(occupant)) if occupant.plugin_key() == plugin.plugin_key()
    )
}

/// Overlay TCP for the active Postgres URL (host-owned, not persisted).
fn overlay_postgres_url(
    grant: &mut PluginGrant,
    plugin: &crate::discover::DiscoveredPlugin,
    config: &Config,
    discovered: &[crate::discover::DiscoveredPlugin],
) {
    if !overlay_database_slot_matches(plugin, config, DatabasePluginKind::Postgres, discovered) {
        return;
    }
    let Ok(url) = resolve_postgres_url(config) else {
        return;
    };
    let Some((host, port)) = bookclerk_db_exec::pg_transport::tcp_target(&url) else {
        return;
    };
    overlay_tcp_host(grant, &host, port);
}

/// True when `plugin` is the selected `[database].plugin` occupant of `kind`.
///
/// A provenance-qualified PluginKey matches only that key. Kind tokens
/// (`postgres`, `pg`) resolve through [`crate::resolve_plugin_slot`] so
/// corrupt duplicate aliases fail closed instead of inheriting the operator URL.
fn overlay_database_slot_matches(
    plugin: &crate::discover::DiscoveredPlugin,
    config: &Config,
    kind: DatabasePluginKind,
    discovered: &[crate::discover::DiscoveredPlugin],
) -> bool {
    if crate::first_party_database_kind(plugin) != Some(kind) {
        return false;
    }
    let spec = config.database.plugin.trim();
    if spec.is_empty() {
        return false;
    }
    if bookclerk_plugin_catalog::PluginKey::parse(spec).is_ok() {
        return overlay_unique_occupant(plugin, spec, discovered);
    }
    let kind_id = DatabasePluginKind::parse(spec).map(DatabasePluginKind::as_str);
    overlay_unique_occupant(plugin, kind_id.unwrap_or(spec), discovered)
}

/// Grants TCP for `host:port`, plus the loopback or private address `host`
/// is or, for this name only, resolves to.
fn overlay_tcp_host(grant: &mut PluginGrant, host: &str, port: u16) {
    add_tcp_grant(grant, host, port);
    for cidr in implied_cidrs_for_host(host) {
        grant.address_cidrs.insert(cidr);
    }
    // A container or LAN server is usually named, and its name resolves to a
    // private address. The operator wrote the name, so it alone may.
    if let Some(name) = bookclerk_plugin_manifest::normalize_local_name(host) {
        grant.setting_network.local_names.insert(name);
    }
}

/// Inserts `host:port` into the effective TCP grant set (merging ports).
fn add_tcp_grant(grant: &mut PluginGrant, host: &str, port: u16) {
    let Some(host) = bookclerk_plugin_manifest::normalize_tcp_host(host) else {
        return;
    };
    let mut ports = grant
        .tcp
        .iter()
        .find(|t| t.host == host)
        .map(|t| t.ports.clone())
        .unwrap_or_default();
    grant.tcp.retain(|t| t.host != host);
    if !ports.contains(&port) {
        ports.push(port);
        ports.sort_unstable();
    }
    grant.tcp.insert(TcpGrant { host, ports });
}

/// CIDRs the socket proxy needs beyond the public Internet for `host`.
fn implied_cidrs_for_host(host: &str) -> Vec<String> {
    if is_restricted_hostname(host) {
        return vec!["127.0.0.1/32".into(), "::1/128".into()];
    }
    // A URL writes an IPv6 address in brackets.
    let literal = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let Ok(ip) = literal.parse::<IpAddr>() else {
        return Vec::new();
    };
    if is_public_internet(ip) {
        return Vec::new();
    }
    match ip {
        IpAddr::V4(_) => vec![format!("{ip}/32")],
        IpAddr::V6(_) => vec![format!("{ip}/128")],
    }
}

/// Canonical SHA-256 of a grant's security-relevant fields (not presentation).
#[must_use]
pub fn grant_revision(grant: &PluginGrant) -> String {
    crate::authority::grant_revision(grant)
}

/// True when `grant` stays inside the platform installer envelope: only
/// `config` / `work_fs` bindings and the graphics card (a platform plugin
/// is one of Bookclerk's own, which get the card without a question:
/// [`gpu_allowed`]), and no network beyond what the host's own
/// table allows the platform plugin the grant names
/// ([`bookclerk_plugin_catalog::PlatformNetwork`]). That is the request a
/// Bookclerk platform plugin may receive without the operator being asked.
#[must_use]
pub fn is_platform_envelope(grant: &PluginGrant) -> bool {
    is_safe_platform_request(grant)
}

/// True when a platform grant asks for nothing outside the installer envelope.
fn is_safe_platform_request(grant: &PluginGrant) -> bool {
    platform_network_allows(grant)
        && grant.tcp.is_empty()
        && grant.address_cidrs.is_empty()
        && !grant.allow_undeclared_public_redirects
        && grant.scopes.is_empty()
        && grant.compatibility_flags.is_empty()
        && grant
            .bindings
            .iter()
            .all(|b| b == "config" || b == "work_fs" || b == GPU_BINDING)
}

/// True when the grant's network mode and domains fit what the host allows
/// its platform plugin: no network, or, for a plugin whose row says so,
/// exactly the `*` grant. A grant whose key names no platform plugin gets
/// the strictest rule.
fn platform_network_allows(grant: &PluginGrant) -> bool {
    use bookclerk_plugin_catalog::{platform_artifact_for_key, PlatformNetwork, PluginKey};

    let allowed = PluginKey::parse(&grant.plugin_key)
        .ok()
        .and_then(|key| platform_artifact_for_key(&key))
        .map_or(PlatformNetwork::Denied, |artifact| artifact.network);
    let denied = grant.network_mode == "deny" && grant.domains.is_empty();
    match allowed {
        PlatformNetwork::Denied => denied,
        PlatformNetwork::AnyPublicWebsite => {
            denied
                || (grant.network_mode == "outbound"
                    && grant
                        .domains
                        .iter()
                        .all(|domain| domain == bookclerk_plugin_manifest::ANY_PUBLIC_HOST)
                    && grant
                        .own_user_agent_hosts
                        .as_ref()
                        .is_none_or(std::collections::BTreeSet::is_empty))
        }
    }
}

/// Reject `describe()` capability claims that exceed the manifest and the
/// covering grant.
///
/// The guest's typed [`PluginCapabilities`] must not widen what
/// `plugin.toml` declares: no extra entrypoints, event consumers, producers,
/// job types, database bindings, or named bindings. Every advertised
/// entrypoint must also be present in the operator grant, and OAuth
/// storefronts need the `oauth` binding. Events are not checked against the
/// grant: a guest describes everything it can handle, and the host delivers
/// and accepts only what the approved scopes let through.
///
/// # Arguments
///
/// * `manifest` - Installed manifest for the plugin.
/// * `grant` - Effective covering grant.
/// * `described` - Capability block the guest returned from `describe()`.
/// * `portal_auth_mode` - Storefront connect mode from `describe()`.
///
/// # Errors
///
/// Returns an error naming the first widening capability or missing grant.
pub fn validate_described_capabilities(
    manifest: &PluginManifest,
    grant: &PluginGrant,
    described: &PluginCapabilities,
    portal_auth_mode: PortalAuthMode,
) -> Result<()> {
    let declared = manifest.capabilities();
    let id = &manifest.id;

    for entrypoint in &described.entrypoints {
        if !declared.entrypoints.contains(entrypoint) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() exports entrypoint `{}` not declared in plugin.toml",
                entrypoint.wire_name()
            )));
        }
        if !grant.entrypoints.contains(entrypoint.wire_name()) {
            return Err(PluginError::message(format!(
                "plugin `{id}` grant lacks entrypoint `{}`; re-approve with \
                 `bookclerk plugins approve {id}`",
                entrypoint.wire_name()
            )));
        }
    }
    for consumer in &described.consumes {
        let Some(manifest_consumer) = declared
            .consumes
            .iter()
            .find(|c| c.event_type == consumer.event_type)
        else {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() consumes event `{}` not declared in plugin.toml",
                consumer.event_type
            )));
        };
        if consumer
            .schema_versions
            .iter()
            .any(|v| !manifest_consumer.schema_versions.contains(v))
            || (consumer.supports_suspend && !manifest_consumer.supports_suspend)
        {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() widens event consumer `{}` beyond plugin.toml",
                consumer.event_type
            )));
        }
    }
    for producer in &described.produces {
        if !declared.produces.contains(producer) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() produces event `{producer}` not declared in plugin.toml"
            )));
        }
    }
    for job in &described.jobs {
        if !declared.jobs.contains(job) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() runs job `{job}` not declared in plugin.toml"
            )));
        }
        if !grant.jobs.contains(job) {
            return Err(PluginError::message(format!(
                "plugin `{id}` grant lacks job trigger `{job}`; re-approve with \
                 `bookclerk plugins approve {id}`"
            )));
        }
    }
    for database in &described.databases {
        if !declared.databases.contains(database) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() binds database `{database}` not declared in plugin.toml"
            )));
        }
        require_binding(grant, &format!("{DATABASE_BINDING_PREFIX}{database}"))?;
    }
    for queue in &described.queue_consumers {
        if !declared.queue_consumers.contains(queue) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() consumes queue `{queue}` not declared in plugin.toml"
            )));
        }
        require_binding(grant, &queue_consumer_grant(queue))?;
    }
    for cron in &described.crons {
        if !declared.crons.contains(cron) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() declares cron `{cron}` not declared in plugin.toml"
            )));
        }
        require_binding(grant, &cron_grant(cron))?;
    }
    for queue in &described.queue_producers {
        if !declared.queue_producers.contains(queue) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() sends to queue `{queue}` not declared in plugin.toml"
            )));
        }
        for producer in manifest
            .queues
            .producers
            .iter()
            .filter(|p| &p.queue == queue)
        {
            require_binding(grant, &queue_producer_grant(&producer.binding))?;
        }
    }
    for binding in &described.bindings {
        if !declared.bindings.contains(binding) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() expects binding `{binding}` not declared in plugin.toml"
            )));
        }
        if let Some(grant_name) = grant_binding_for_described(manifest, binding) {
            require_binding(grant, grant_name)?;
        }
        if binding == bookclerk_plugin_manifest::WEBHOOKS_BINDING {
            require_webhooks(manifest, grant)?;
        }
    }
    if portal_auth_mode == PortalAuthMode::Oauth {
        if !manifest.bindings().oauth {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() advertises OAuth without `[oauth]` in plugin.toml"
            )));
        }
        require_binding(grant, "oauth")?;
    }
    Ok(())
}

/// Checks the `media` a guest's `describe()` returns against its manifest.
///
/// The manifest's `[media]` table is the authority: the host routes work to
/// sleeping plugins from it without spawning them, so a guest may neither
/// widen nor narrow it at runtime. The described declaration must name the
/// same kinds (order and repeats ignored) and pass the same rules the
/// manifest does.
///
/// # Arguments
///
/// * `manifest` - Installed manifest for the plugin.
/// * `described` - The guest's `describe()` reply.
///
/// # Errors
///
/// Returns an error when the declaration differs from `[media]` or breaks a
/// declaration rule (empty for a storefront or metadata provider, names
/// `unspecified`, fetches a carrier it does not list).
pub fn validate_described_media(
    manifest: &PluginManifest,
    described: &bookclerk_plugin_abi::PluginDescribe,
) -> Result<()> {
    let id = &manifest.id;
    let storefront = described.has_entrypoint(bookclerk_plugin_abi::Entrypoint::Storefront);
    let metadata = described.has_entrypoint(bookclerk_plugin_abi::Entrypoint::Metadata);
    bookclerk_plugin_abi::validate_media_support(&described.media, storefront, metadata)
        .map_err(|err| PluginError::message(format!("plugin `{id}` describe(): {err}")))?;
    if !bookclerk_plugin_abi::same_media_support(&described.media, &manifest.media_support()) {
        return Err(PluginError::message(format!(
            "plugin `{id}` describe() media differs from plugin.toml [media]"
        )));
    }
    Ok(())
}

/// Validates `describe().configOptions` against the manifest `[[settings]]`.
///
/// The manifest is the authority for the settings a plugin takes. An empty
/// list means the guest defers to the manifest. A non-empty list must name
/// the same keys with the same enum value ids (labels may differ), so a guest
/// cannot widen or narrow its own writable keys at runtime.
///
/// # Arguments
///
/// * `manifest` - Installed manifest for the plugin.
/// * `described` - `configOptions` the guest returned from `describe()`.
///
/// # Errors
///
/// Returns an error naming the first key or value that differs.
pub fn validate_described_config_options(
    manifest: &PluginManifest,
    described: &[bookclerk_plugin_abi::ConfigOption],
) -> Result<()> {
    if described.is_empty() {
        return Ok(());
    }
    let id = &manifest.id;
    let expected = manifest.config_options();
    for option in described {
        let Some(declared) = expected.iter().find(|e| e.key == option.key) else {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() advertises setting `{}` not declared in plugin.toml [[settings]]",
                option.key
            )));
        };
        let declared_ids: BTreeSet<&str> = declared.values.iter().map(|v| v.id.as_str()).collect();
        let described_ids: BTreeSet<&str> = option.values.iter().map(|v| v.id.as_str()).collect();
        if declared_ids != described_ids {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() values for setting `{}` differ from plugin.toml [[settings]]",
                option.key
            )));
        }
    }
    for declared in &expected {
        if !described.iter().any(|o| o.key == declared.key) {
            return Err(PluginError::message(format!(
                "plugin `{id}` describe() omits setting `{}` declared in plugin.toml [[settings]]",
                declared.key
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::DiscoveredPlugin;
    use crate::manifest::PluginManifest;
    use bookclerk_plugin_catalog::PluginProvenance;

    fn discovered(root: &std::path::Path, toml: &str) -> DiscoveredPlugin {
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(root.join("plugin.toml"), toml).unwrap();
        let command = root.join("guest");
        std::fs::write(&command, b"#!/bin/sh\n").unwrap();
        let manifest = PluginManifest::parse(toml).unwrap();
        DiscoveredPlugin::try_new(manifest, root.to_path_buf(), command, None)
            .expect("test plugin tree must evaluate")
    }

    fn first_party_database(
        root: &std::path::Path,
        package: &str,
        id: &str,
        toml: &str,
    ) -> DiscoveredPlugin {
        let mut plugin = discovered(root, toml);
        let key = bookclerk_plugin_catalog::PluginKey::platform(package, id).unwrap();
        plugin.identity.plugin_key = key.clone();
        plugin.identity.artifact.plugin_key = key;
        plugin.identity.provenance = PluginProvenance::VerifiedStaged;
        plugin
    }

    fn stamped_sqlite(files: &std::path::Path) -> DiscoveredPlugin {
        let key = bookclerk_plugin_catalog::PluginKey::platform(
            "bookclerk-plugin-database-sqlite",
            "sqlite",
        )
        .unwrap();
        let root = files.join("plugins").join(key.fs_id());
        let plugin = discovered(
            &root,
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"

[vars]

[work_fs]
"#,
        );
        bookclerk_plugin_catalog::stamp_platform_receipt(
            &plugin.root,
            files,
            "bookclerk-plugin-database-sqlite",
            &plugin.manifest,
            "0.0.0",
        )
        .expect("stamp");
        DiscoveredPlugin::try_new(plugin.manifest, plugin.root, plugin.command, Some(files))
            .expect("stamped platform plugin")
    }

    /// Parses a scope written as it is on the consent form.
    fn scope(name: &str) -> Scope {
        name.parse().expect("scope")
    }

    fn sample_grant(domains: &[&str], bindings: &[&str], flags: &[&str]) -> PluginGrant {
        PluginGrant {
            schema_version: GRANT_SCHEMA_VERSION,
            plugin_key: String::new(),
            plugin_id: "demo".into(),
            entrypoints: ["storefront".to_string()].into_iter().collect(),
            jobs: Default::default(),
            network_mode: "outbound".into(),
            domains: domains.iter().map(|s| (*s).to_string()).collect(),
            manifest_domains: domains.iter().map(|s| (*s).to_string()).collect(),
            operator_added_domains: BTreeSet::new(),
            operator_denied_domains: BTreeSet::new(),
            bindings: bindings.iter().map(|s| (*s).to_string()).collect(),
            compatibility_flags: flags.iter().map(|s| (*s).to_string()).collect(),
            cpu_ms: None,
            subrequests: None,
            disk_mib: None,
            memory_mib: None,
            cpu_rate_percent: None,
            extra_processes: None,
            approved_at: "2026-01-01T00:00:00Z".into(),
            ..PluginGrant::empty()
        }
    }

    #[test]
    fn grant_store_absent_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = PluginGrantStore::load(dir.path()).unwrap();
        assert!(store.grants.is_empty());
    }

    #[test]
    fn grant_store_round_trip_under_parent_dir_spelling() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("files");
        std::fs::create_dir_all(&nested).unwrap();
        let with_dotdot = nested.join("..").join("files");
        let mut store = PluginGrantStore::default();
        store.upsert(sample_grant(&["a.example"], &["config"], &[]));
        store.save(&with_dotdot).unwrap();
        let loaded = PluginGrantStore::load(&with_dotdot).unwrap();
        assert_eq!(loaded.grants.len(), 1);
        assert!(loaded.grants[0].domains.contains("a.example"));
    }

    #[cfg(unix)]
    #[test]
    fn grant_store_load_refuses_escaping_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("stolen.json");
        std::fs::write(&victim, b"{\"grants\":[]}").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join(GRANTS_FILE)).unwrap();
        let err = PluginGrantStore::load(dir.path()).unwrap_err();
        assert!(
            err.to_string().contains("escape")
                || err.to_string().contains("symlink")
                || err.to_string().contains("refusing")
                || err.to_string().contains("path"),
            "{err}"
        );
        assert_eq!(std::fs::read(&victim).unwrap(), b"{\"grants\":[]}");
    }

    #[cfg(unix)]
    #[test]
    fn grant_store_load_refuses_dangling_symlink() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("missing.json"),
            dir.path().join(GRANTS_FILE),
        )
        .unwrap();
        let err = PluginGrantStore::load(dir.path()).unwrap_err();
        assert!(
            err.to_string().contains("symlink")
                || err.to_string().contains("dangling")
                || err.to_string().contains("refusing")
                || err.to_string().contains("canonicalize"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn grant_store_save_replaces_final_symlink_without_touching_outside() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("grants-victim");
        std::fs::write(&victim, b"keep-grants").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join(GRANTS_FILE)).unwrap();
        let mut store = PluginGrantStore::default();
        store.upsert(sample_grant(&["b.example"], &["config"], &[]));
        store.save(dir.path()).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep-grants");
        let loaded = PluginGrantStore::load(dir.path()).unwrap();
        assert!(loaded.grants[0].domains.contains("b.example"));
    }

    #[cfg(unix)]
    #[test]
    fn grant_store_save_does_not_follow_temp_symlink_name() {
        // Unique staging names mean a fixed `.json.tmp` plant is not used; planting a
        // symlink at a guessed staging path must not be truncated/followed via create_new.
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("tmp-victim");
        std::fs::write(&victim, b"tmp-keep").unwrap();
        // Pre-plant the legacy fixed temp name used by the old writer.
        let legacy_tmp = dir.path().join("plugin-grants.json.tmp");
        std::os::unix::fs::symlink(&victim, &legacy_tmp).unwrap();
        let mut store = PluginGrantStore::default();
        store.upsert(sample_grant(&["c.example"], &["config"], &[]));
        store.save(dir.path()).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"tmp-keep");
        assert!(
            std::fs::symlink_metadata(&legacy_tmp)
                .unwrap()
                .file_type()
                .is_symlink(),
            "legacy temp plant must remain untouched"
        );
        let loaded = PluginGrantStore::load(dir.path()).unwrap();
        assert!(loaded.grants[0].domains.contains("c.example"));
    }

    #[test]
    fn grant_covers_allows_operator_domain_subset() {
        let existing = sample_grant(&["a.example"], &["config"], &[]);
        let requested = sample_grant(&["a.example", "b.example"], &["config"], &[]);
        assert!(grant_covers(&existing, &requested));
    }

    #[test]
    fn grant_covers_allows_new_structural_caps_as_pending() {
        let existing = sample_grant(&["a.example"], &["config"], &[]);
        let requested = sample_grant(&["a.example"], &["config", "secrets"], &[]);
        assert!(grant_covers(&existing, &requested));
        let pending = pending_structural(&existing, &requested);
        assert!(pending.bindings.contains("secrets"));
        let effective = effective_grant(&existing, &requested);
        assert!(!effective.bindings.contains("secrets"));
        assert!(effective.bindings.contains("config"));
    }

    #[test]
    fn grant_covers_keeps_identity_when_manifest_adds_consumer() {
        let existing = sample_grant(&[], &["config"], &[]);
        let mut requested = existing.clone();
        requested.scopes.insert(scope("library.downloads:read"));
        assert!(grant_covers(&existing, &requested));
        let pending = pending_structural(&existing, &requested);
        assert_eq!(pending.scopes.len(), 1);
        let effective = effective_grant(&existing, &requested);
        assert!(effective.scopes.is_empty());
        let approved = requested.clone();
        assert!(grant_covers(&approved, &requested));
        assert!(pending_structural(&approved, &requested).is_empty());
    }

    #[test]
    fn grant_covers_keeps_identity_when_manifest_adds_job() {
        let existing = sample_grant(&[], &["config"], &[]);
        let mut requested = existing.clone();
        requested.jobs.insert("stream_copy".into());
        assert!(grant_covers(&existing, &requested));
        assert!(pending_structural(&existing, &requested)
            .jobs
            .contains("stream_copy"));
        assert!(effective_grant(&existing, &requested).jobs.is_empty());
        assert!(grant_covers(&requested, &requested));
    }

    #[test]
    fn adding_consumer_or_job_changes_authority_revision() {
        let base = sample_grant(&[], &["config"], &[]);
        let mut with_consumer = base.clone();
        with_consumer.scopes.insert(scope("library.downloads:read"));
        assert_ne!(grant_revision(&base), grant_revision(&with_consumer));
        let mut with_job = base.clone();
        with_job.jobs.insert("stream_copy".into());
        assert_ne!(grant_revision(&base), grant_revision(&with_job));
        assert_ne!(grant_revision(&with_consumer), grant_revision(&with_job));
    }

    #[test]
    fn host_file_targets_follow_the_approval_and_change_the_revisions() {
        let mut requested = sample_grant(&[], &["config", "host_file:~/.aws"], &[]);
        let mut approved = requested.clone();
        approved
            .host_file_targets
            .insert("~/.aws".into(), "/mnt/secrets/aws".into());
        let approved = validate_approved_grant(&approved, &requested).expect("valid");
        assert_eq!(approved.host_file_targets.len(), 1);
        let untargeted = PluginGrant {
            host_file_targets: BTreeMap::new(),
            bucket_targets: BTreeMap::new(),
            ..approved.clone()
        };
        assert_ne!(grant_revision(&approved), grant_revision(&untargeted));
        assert_ne!(
            crate::authority::authority_revision(&approved),
            crate::authority::authority_revision(&untargeted)
        );
        assert_eq!(
            effective_grant(&approved, &requested).host_file_targets,
            approved.host_file_targets
        );
        // A newer manifest that no longer asks for the path drops its target.
        requested.bindings.remove("host_file:~/.aws");
        assert!(effective_grant(&approved, &requested)
            .host_file_targets
            .is_empty());
    }

    #[test]
    fn validate_approved_grant_rejects_invented_consumer_and_job() {
        let baseline = sample_grant(&[], &["config"], &[]);
        let mut steal = baseline.clone();
        steal.scopes.insert(scope("library.downloads:read"));
        let err = validate_approved_grant(&steal, &baseline)
            .unwrap_err()
            .to_string();
        assert!(err.contains("scope `library.downloads:read`"), "{err}");
        let mut steal_job = baseline.clone();
        steal_job.jobs.insert("stream_copy".into());
        let err = validate_approved_grant(&steal_job, &baseline)
            .unwrap_err()
            .to_string();
        assert!(err.contains("job trigger"), "{err}");
    }

    #[test]
    fn consent_request_includes_consumers_and_jobs() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"
schema_versions = [1]
supports_suspend = true

[triggers]
jobs = ["stream_copy"]
"#,
        )
        .unwrap();
        let grant = consent_request_alias(&manifest);
        assert_eq!(
            grant.event_access("book_acquired", "host"),
            Some(EventAccess::WithoutIdentity)
        );
        assert!(grant.jobs.contains("stream_copy"));
        let summary = consent_summary(&grant);
        assert!(
            summary
                .iter()
                .any(|l| l.contains("[library.downloads:read]")),
            "{summary:?}"
        );
        assert!(
            summary.iter().any(|l| l.contains("Job triggers")),
            "{summary:?}"
        );
    }

    /// A manifest asking for downloads (needed), progress with identity
    /// (optional) and a plugin event from one publisher.
    fn scoped_manifest() -> PluginManifest {
        PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"
required = true
reason = "Files the new book."

[[events.consumers]]
type = "progress_updated"
reason = "Shows how far along you are."
identity = { reason = "Finds your shelf." }

[[events.consumers]]
type = "price_dropped"
from = ["platform:bookclerk/source-chirp"]

[[events.producers]]
type = "demo_pinged"
"#,
        )
        .expect("manifest")
    }

    #[test]
    fn an_approval_without_an_optional_scope_is_kept_and_not_asked_again() {
        let request = consent_request_alias(&scoped_manifest());
        let refused = refuse_scopes(
            request.clone(),
            &request,
            &[scope("activity.progress:read")].into(),
        )
        .expect("optional");
        // The identity that extends it goes with it.
        assert_eq!(
            refused.refused_scopes,
            [
                scope("activity.progress:read"),
                scope("activity.progress.identity:read")
            ]
            .into()
        );
        assert_eq!(refused.event_access("progress_updated", ""), None);
        assert_eq!(
            refused.event_access("book_acquired", ""),
            Some(EventAccess::WithoutIdentity)
        );
        assert!(pending_structural(&refused, &request).is_empty());
        assert_eq!(reasked_scopes(&refused, &request), refused.scopes);
        assert!(grant_covers(&refused, &request));
        let effective = effective_grant(&refused, &request);
        assert_eq!(effective.scopes, refused.scopes);
        assert_eq!(effective.refused_scopes, refused.refused_scopes);
    }

    #[test]
    fn refusing_only_the_identity_keeps_the_events() {
        let request = consent_request_alias(&scoped_manifest());
        assert_eq!(
            request.event_access("progress_updated", ""),
            Some(EventAccess::WithIdentity)
        );
        let grant = refuse_scopes(
            request.clone(),
            &request,
            &[scope("activity.progress.identity:read")].into(),
        )
        .expect("optional");
        assert_eq!(
            grant.event_access("progress_updated", ""),
            Some(EventAccess::WithoutIdentity)
        );
    }

    #[test]
    fn identity_covers_only_the_events_that_asked_for_it() {
        let manifest = bookclerk_plugin_manifest::parse(
            r#"
api_version = 3
id = "demo"
version = "0.1.0"
runtime = "native"
command = "./guest"

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "progress_updated"
identity = { reason = "Moves your bookmark." }

[[events.consumers]]
type = "progress_finished"
"#,
        )
        .expect("manifest");
        let grant = consent_request_alias(&manifest);
        assert_eq!(
            grant.event_access("progress_updated", ""),
            Some(EventAccess::WithIdentity)
        );
        assert_eq!(
            grant.event_access("progress_finished", ""),
            Some(EventAccess::WithoutIdentity)
        );
    }

    #[test]
    fn a_required_scope_cannot_be_refused_and_stays_pending() {
        let request = consent_request_alias(&scoped_manifest());
        let needed = scope("library.downloads:read");
        let err = refuse_scopes(request.clone(), &request, &[needed.clone()].into())
            .expect_err("required")
            .to_string();
        assert!(
            err.contains("cannot run without library.downloads:read"),
            "{err}"
        );
        // A grant that lacks it anyway (from an older version) keeps asking.
        let mut old = request.clone();
        old.scopes.remove(&needed);
        old.refused_scopes.insert(needed.clone());
        assert!(pending_structural(&old, &request).scopes.contains(&needed));
        let err = require_scopes("demo", &old.scopes, &request)
            .expect_err("not allowed yet")
            .to_string();
        assert!(err.contains("bookclerk plugins approve demo"), "{err}");
        require_scopes("demo", &request.scopes, &request).expect("all allowed");
    }

    #[test]
    fn refusing_a_scope_nobody_asked_for_is_an_error() {
        let request = consent_request_alias(&scoped_manifest());
        let err = refuse_scopes(
            request.clone(),
            &request,
            &[scope("activity.reviews:read")].into(),
        )
        .expect_err("not asked")
        .to_string();
        assert!(err.contains("does not ask for"), "{err}");
    }

    #[test]
    fn an_identity_scope_never_stands_without_its_events() {
        let request = consent_request_alias(&scoped_manifest());
        let mut approved = request.clone();
        approved.scopes.remove(&scope("activity.progress:read"));
        let grant = validate_approved_grant(&approved, &request).expect("valid");
        assert!(!grant
            .scopes
            .contains(&scope("activity.progress.identity:read")));
        assert!(grant
            .refused_scopes
            .contains(&scope("activity.progress.identity:read")));
    }

    #[test]
    fn a_scope_for_one_publisher_covers_only_its_events() {
        let grant = consent_request_alias(&scoped_manifest());
        assert!(grant
            .event_access("price_dropped", "platform:bookclerk/source-chirp")
            .is_some());
        assert_eq!(grant.event_access("price_dropped", "source-chirp"), None);
        assert_eq!(grant.event_access("price_dropped", ""), None);
        assert!(grant.allows_publish("demo_pinged"));
        assert!(!grant.allows_publish("price_dropped"));
        assert!(!grant.allows_publish("book_acquired"));
    }

    #[test]
    fn the_summary_names_each_scope_and_the_reason_for_it() {
        let summary = consent_summary(&consent_request_alias(&scoped_manifest()));
        let line = |name: &str| {
            summary
                .iter()
                .find(|line| line.contains(name))
                .unwrap_or_else(|| panic!("{name} in {summary:?}"))
        };
        assert!(line("[library.downloads:read]")
            .contains("(required; plugin's reason: Files the new book.)"));
        assert!(line("[activity.progress.identity:read]")
            .contains("(optional; plugin's reason: Finds your shelf.)"));
        assert!(line("[plugins.demo_pinged:write]").contains("(optional)"));
    }

    #[test]
    fn answering_a_webhook_is_its_own_approval() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[webhooks]]
name = "heard"
signature = { scheme = "none" }

[[webhooks]]
name = "asked"
respond = true
signature = { scheme = "hmac-sha256", header = "x-signature", secret_setting = "hook_secret" }

[[settings]]
key = "hook_secret"
type = "secret"
label = "Hook secret"

[secrets]
"#,
        )
        .expect("manifest");
        let grant = consent_request_alias(&manifest);
        assert_eq!(granted_webhook_responders(&grant), ["asked"]);
        assert!(grant.allows_webhook_respond("asked"));
        assert!(!grant.allows_webhook_respond("heard"));
        assert!(grant.allows_webhook("asked") && grant.allows_webhook("heard"));
        let summary = consent_summary(&grant).join("\n");
        assert!(
            summary.contains("Answers requests that outside services send to its webhooks: asked"),
            "{summary}"
        );
    }

    /// A row the operator did not approve is out whatever else is approved,
    /// and a row a later manifest adds stays out until it is.
    #[test]
    fn webhooks_kv_and_notifications_are_approved_by_name() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[webhooks]]
name = "heard"
signature = { scheme = "none" }

[[webhooks]]
name = "added"
signature = { scheme = "none" }

[[kv_namespaces]]

[[kv_namespaces]]
binding = "CURSORS"

[[notifications.types]]
id = "expiring"
title = "Your store session is expiring"
audience = "patron"
"#,
        )
        .expect("manifest");
        let requested = consent_request_alias(&manifest);
        for token in [
            "webhook:heard",
            "webhook:added",
            "kv:KV",
            "kv:CURSORS",
            "notify:expiring",
        ] {
            assert!(requested.bindings.contains(token), "{requested:?}");
        }
        let summary = consent_summary(&requested).join("\n");
        for says in [
            "public webhook addresses: added, heard",
            "namespaces bound as: CURSORS, KV",
            "Sends notifications to people of the library, of the types: expiring",
        ] {
            assert!(summary.contains(says), "{summary}");
        }

        let mut approved = requested.clone();
        for token in ["webhook:added", "kv:CURSORS", "notify:expiring"] {
            approved.bindings.remove(token);
        }
        let effective = effective_grant(&approved, &requested);
        assert!(effective.allows_webhook("heard") && !effective.allows_webhook("added"));
        assert!(effective.allows_kv("KV") && !effective.allows_kv("CURSORS"));
        assert!(!effective.allows_notify_type("expiring"));
        let names: Vec<String> = granted_webhooks(&manifest, &effective)
            .into_iter()
            .map(|row| row.name)
            .collect();
        assert_eq!(names, ["heard"]);
        require_webhooks(&manifest, &effective).unwrap();
        // It starts without the namespace and the webhook nobody approved.
        validate_described_capabilities(
            &manifest,
            &effective,
            &manifest.capabilities(),
            PortalAuthMode::Unspecified,
        )
        .unwrap();
        approved.bindings.remove("webhook:heard");
        assert!(require_webhooks(&manifest, &approved).is_err());

        let mut invented = requested.clone();
        invented.bindings.insert("webhook:other".into());
        let err = validate_approved_grant(&invented, &requested).unwrap_err();
        assert!(
            err.to_string().contains("grant webhook `webhook:other`"),
            "{err}"
        );
    }

    /// A stored grant with no network mode never takes the manifest's.
    #[test]
    fn a_stored_grant_without_a_network_mode_denies_the_network() {
        let requested = sample_grant(&["api.example.com"], &[], &[]);
        assert_eq!(requested.network_mode, "outbound");
        let mut stored = requested.clone();
        stored.network_mode.clear();
        assert_eq!(effective_grant(&stored, &requested).network_mode, "deny");
    }

    #[test]
    fn any_public_host_reads_plainly_in_the_consent_summary() {
        let star = sample_grant(&["*", "api.example.com"], &[], &[]);
        let summary = consent_summary(&star).join("\n");
        assert!(summary.contains("any public website"), "{summary}");
        assert!(
            summary.contains("Workerd initial outbound domains: api.example.com"),
            "{summary}"
        );
        let only_star = consent_summary(&sample_grant(&["*"], &[], &[])).join("\n");
        assert!(!only_star.contains("domains: *"), "{only_star}");
    }

    #[test]
    fn a_non_notifier_reaching_chat_services_is_flagged() {
        let mut grant = sample_grant(&["hooks.slack.com", "api.example.com"], &[], &[]);
        grant.tcp.insert(TcpGrant {
            host: "smtp.example.com".into(),
            ports: vec![587],
        });
        let summary = consent_summary(&grant);
        let flag = summary
            .iter()
            .find(|line| line.starts_with("Can send messages outside Bookclerk"))
            .unwrap_or_else(|| panic!("{summary:?}"));
        assert!(
            flag.ends_with("(hooks.slack.com, smtp.example.com:587)"),
            "{flag}"
        );
        let star = consent_summary(&sample_grant(&["*"], &[], &[])).join("\n");
        assert!(
            star.contains("Can send messages outside Bookclerk"),
            "{star}"
        );
        let mut notifier = sample_grant(&["hooks.slack.com"], &[], &[]);
        notifier.entrypoints = ["notifier".to_string()].into_iter().collect();
        let summary = consent_summary(&notifier).join("\n");
        assert!(!summary.contains("outside Bookclerk"), "{summary}");
        let plain = consent_summary(&sample_grant(&["api.example.com"], &[], &[])).join("\n");
        assert!(!plain.contains("outside Bookclerk"), "{plain}");
    }

    #[test]
    fn grant_covers_treats_new_flag_as_pending() {
        let existing = sample_grant(&[], &[], &["nodejs_compat"]);
        let requested = sample_grant(&[], &[], &["nodejs_compat", "streams_enable_constructors"]);
        assert!(grant_covers(&existing, &requested));
        assert!(pending_structural(&existing, &requested)
            .compatibility_flags
            .contains("streams_enable_constructors"));
        assert!(!effective_grant(&existing, &requested)
            .compatibility_flags
            .contains("streams_enable_constructors"));
    }

    #[test]
    fn grant_covers_allows_stored_capabilities_beyond_manifest_baseline() {
        let existing = sample_grant(
            &["a.example", "b.example"],
            &["config", "secrets"],
            &["nodejs_compat"],
        );
        let requested = sample_grant(&["a.example"], &["config"], &[]);
        assert!(grant_covers(&existing, &requested));
        assert!(!grant_within_ceiling(&existing, &requested));
    }

    #[test]
    fn grant_covers_allows_deny_when_request_is_outbound() {
        let mut existing = sample_grant(&[], &[], &[]);
        existing.network_mode = "deny".into();
        let requested = sample_grant(&[], &[], &[]);
        assert!(grant_covers(&existing, &requested));
    }

    #[test]
    fn overlay_implies_loopback_tcp_from_postgres_url() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = first_party_database(
            dir.path(),
            "bookclerk-plugin-database-postgres",
            "postgres",
            r#"
api_version = 3
id = "postgres"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "outbound"

[vars]
"#,
        );
        let mut config = Config::default();
        config.database.plugin = "postgres".into();
        config.database.postgres.url =
            Some("postgres://postgres:postgres@localhost:5432/postgres".into());
        let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
        overlay_host_implied_network(&mut grant, &plugin, &config, std::slice::from_ref(&plugin));
        let policy = grant.egress_policy();
        assert!(
            policy.allows_tcp("localhost", 5432),
            "implied localhost TCP: {policy:?}"
        );
        assert!(grant.address_cidrs.contains("127.0.0.1/32"));
        assert!(grant.address_cidrs.contains("::1/128"));
    }

    #[test]
    fn overlay_public_host_needs_tcp_not_cidr() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = first_party_database(
            dir.path(),
            "bookclerk-plugin-database-postgres",
            "postgres",
            r#"
api_version = 3
id = "postgres"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "outbound"

[vars]
"#,
        );
        let mut config = Config::default();
        config.database.plugin = "postgres".into();
        config.database.postgres.url = Some("postgres://bookclerk@db.example.com:5432/db".into());
        let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
        overlay_host_implied_network(&mut grant, &plugin, &config, std::slice::from_ref(&plugin));
        assert!(grant.egress_policy().allows_tcp("db.example.com", 5432));
        assert!(grant.address_cidrs.is_empty());
    }

    #[test]
    fn overlay_skips_when_sqlite_is_active() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = first_party_database(
            dir.path(),
            "bookclerk-plugin-database-postgres",
            "postgres",
            r#"
api_version = 3
id = "postgres"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "outbound"

[vars]
"#,
        );
        let mut config = Config::default();
        config.database.plugin = "sqlite".into();
        config.database.postgres.url = Some("postgres://localhost/db".into());
        let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
        overlay_host_implied_network(&mut grant, &plugin, &config, std::slice::from_ref(&plugin));
        assert!(grant.tcp.is_empty());
        assert!(grant.address_cidrs.is_empty());
    }

    #[test]
    fn overlay_third_party_postgres_alias_does_not_get_host_url() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = discovered(
            dir.path(),
            r#"
api_version = 3
id = "postgres"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "outbound"

[vars]
"#,
        );
        assert!(crate::first_party_database_kind(&plugin).is_none());
        let mut config = Config::default();
        config.database.plugin = "postgres".into();
        config.database.postgres.url =
            Some("postgres://postgres:postgres@localhost:5432/postgres".into());
        let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
        overlay_host_implied_network(&mut grant, &plugin, &config, std::slice::from_ref(&plugin));
        assert!(
            grant.tcp.is_empty() && grant.address_cidrs.is_empty(),
            "third-party postgres alias must not inherit host URL overlay: {grant:?}"
        );
    }

    const STORAGE_PLUGIN_TOML: &str = r#"
api_version = 3
id = "s3"
runtime = "native"
command = "./guest"
entrypoints = ["storage"]

[capabilities.network]
mode = "outbound"

[vars]
"#;

    /// Restores `BOOKCLERK_PLUGIN_DIRS` so discovery stays inside the temp files dir.
    struct PluginDirsGuard {
        previous: Option<String>,
    }

    impl PluginDirsGuard {
        #[allow(unsafe_code)]
        fn clear() -> Self {
            let previous = std::env::var("BOOKCLERK_PLUGIN_DIRS").ok();
            unsafe {
                std::env::remove_var("BOOKCLERK_PLUGIN_DIRS");
            }
            Self { previous }
        }
    }

    impl Drop for PluginDirsGuard {
        fn drop(&mut self) {
            restore_plugin_dirs(&self.previous);
        }
    }

    #[allow(unsafe_code)]
    fn restore_plugin_dirs(previous: &Option<String>) {
        unsafe {
            match previous {
                Some(value) => std::env::set_var("BOOKCLERK_PLUGIN_DIRS", value),
                None => std::env::remove_var("BOOKCLERK_PLUGIN_DIRS"),
            }
        }
    }

    struct RegisteredSession(std::sync::Arc<std::sync::atomic::AtomicBool>);

    impl Drop for RegisteredSession {
        fn drop(&mut self) {
            crate::authority::unregister_session(&self.0);
        }
    }

    fn register(plugin_key: &str, persisted: &PluginGrant, revision: &str) -> RegisteredSession {
        RegisteredSession(crate::authority::register_session_revisions_on(
            plugin_key,
            &grant_revision(persisted),
            revision,
            std::sync::Arc::new(|| {}),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        ))
    }

    #[test]
    fn reload_fences_only_the_stale_session() {
        let _live = crate::authority::test_live_lock();
        let _env = bookclerk_config::ProcessEnvGuard::enter();
        let _dirs = PluginDirsGuard::clear();

        let files = tempfile::tempdir().unwrap();
        let _staged = discovered(
            &files.path().join("plugins").join("s3"),
            STORAGE_PLUGIN_TOML,
        );
        let mut config = Config {
            paths: Some(bookclerk_config::Paths::from_files_dir(
                files.path().to_path_buf(),
            )),
            ..Config::default()
        };
        let found = crate::discover_plugins(&config).expect("s3 install discovers");
        let plugin = found
            .iter()
            .find(|plugin| plugin.alias() == "s3")
            .expect("staged s3 plugin");
        let persisted = consent_request(&plugin.manifest, plugin.plugin_key());
        let mut store = PluginGrantStore::default();
        store.upsert(persisted.clone());
        store.save(files.path()).expect("grant store");
        let key = plugin.plugin_key().canonical();

        let mut effective = persisted.clone();
        overlay_host_implied_network(&mut effective, plugin, &config, &found);
        let current = register(
            key,
            &persisted,
            &crate::authority::authority_revision(&effective),
        );
        config.library.auto_acquire = true;
        reconcile_host_overlay_authority(&config);
        assert!(
            !crate::authority::is_fenced(&current.0),
            "a current session must survive an unrelated reload"
        );

        let stale_sibling = register(key, &persisted, "not-the-current-revision");
        reconcile_host_overlay_authority(&config);
        assert!(
            crate::authority::is_fenced(&stale_sibling.0),
            "a session whose revision no longer matches must fence"
        );
        assert!(
            !crate::authority::is_fenced(&current.0),
            "fencing one session must not cancel its sibling"
        );
        drop(stale_sibling);

        config.database.postgres.url = Some("postgres://u:p@10.0.0.8:5432/db".into());
        reconcile_host_overlay_authority(&config);
        assert!(
            !crate::authority::is_fenced(&current.0),
            "a database overlay change must not cancel a storage session"
        );
    }

    #[test]
    /// Invalid installation state (defense in depth): PluginKey occupancy must
    /// not overlay host TCP onto a different PluginKey that reused the alias.
    fn overlay_plugin_key_spec_does_not_grant_alias_twin() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let toml = r#"
api_version = 3
id = "postgres"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "outbound"

[vars]
"#;
        let real = first_party_database(
            a.path(),
            "bookclerk-plugin-database-postgres",
            "postgres",
            toml,
        );
        let twin = discovered(b.path(), toml);
        assert_eq!(real.alias(), twin.alias());
        assert_ne!(real.plugin_key(), twin.plugin_key());
        let mut config = Config::default();
        config.database.plugin = real.plugin_key().canonical().to_string();
        config.database.postgres.url =
            Some("postgres://postgres:postgres@localhost:5432/postgres".into());

        let among = [real.clone(), twin.clone()];
        let mut grant_real = consent_request(&real.manifest, real.plugin_key());
        overlay_host_implied_network(&mut grant_real, &real, &config, &among);
        assert!(
            grant_real.egress_policy().allows_tcp("localhost", 5432),
            "selected PluginKey must still get the host postgres overlay"
        );

        let mut grant_twin = consent_request(&twin.manifest, twin.plugin_key());
        overlay_host_implied_network(&mut grant_twin, &twin, &config, &among);
        assert!(
            grant_twin.tcp.is_empty() && grant_twin.address_cidrs.is_empty(),
            "corrupt duplicate alias must not inherit the operator postgres URL overlay"
        );
    }

    #[test]
    /// Invalid installation state (defense in depth): a bare alias occupancy
    /// grants neither twin when two PluginKeys share that alias.
    fn overlay_bare_alias_does_not_grant_when_twins_exist() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let toml = r#"
api_version = 3
id = "postgres"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "outbound"

[vars]
"#;
        let real = discovered(a.path(), toml);
        let twin = discovered(b.path(), toml);
        let among = [real.clone(), twin.clone()];
        let mut config = Config::default();
        config.database.plugin = "postgres".into();
        config.database.postgres.url =
            Some("postgres://postgres:postgres@localhost:5432/postgres".into());

        let mut grant_real = consent_request(&real.manifest, real.plugin_key());
        overlay_host_implied_network(&mut grant_real, &real, &config, &among);
        let mut grant_twin = consent_request(&twin.manifest, twin.plugin_key());
        overlay_host_implied_network(&mut grant_twin, &twin, &config, &among);
        assert!(
            grant_real.tcp.is_empty() && grant_twin.tcp.is_empty(),
            "corrupt duplicate alias occupancy must not overlay host TCP onto either install"
        );
    }

    #[test]
    fn postgres_host_overlay_changes_authority_not_persisted_grant() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = first_party_database(
            dir.path(),
            "bookclerk-plugin-database-postgres",
            "postgres",
            r#"
api_version = 3
id = "postgres"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "outbound"

[vars]
"#,
        );
        let mut config = Config::default();
        config.database.plugin = plugin.plugin_key().canonical().to_string();
        config.database.postgres.url =
            Some("postgres://postgres:postgres@127.0.0.1:5432/library".into());
        let persisted = consent_request(&plugin.manifest, plugin.plugin_key());
        assert!(persisted.tcp.is_empty(), "manifest has no fixed TCP host");
        let grant_rev = grant_revision(&persisted);
        let mut effective = persisted.clone();
        overlay_host_implied_network(
            &mut effective,
            &plugin,
            &config,
            std::slice::from_ref(&plugin),
        );
        assert!(
            effective.egress_policy().allows_tcp("127.0.0.1", 5432),
            "config Postgres URL must overlay TCP"
        );
        assert_eq!(
            grant_revision(&persisted),
            grant_rev,
            "persisted grant digest is taken from the stored object, not the overlay"
        );
        assert_ne!(
            crate::authority::authority_revision(&persisted),
            crate::authority::authority_revision(&effective)
        );
        let overlay_before = host_overlay_config_digest(&config);
        config.database.postgres.url =
            Some("postgres://postgres:postgres@10.0.0.8:5432/library".into());
        assert_ne!(overlay_before, host_overlay_config_digest(&config));
        let mut moved = persisted.clone();
        overlay_host_implied_network(&mut moved, &plugin, &config, std::slice::from_ref(&plugin));
        assert!(moved.egress_policy().allows_tcp("10.0.0.8", 5432));
        assert_ne!(
            crate::authority::authority_revision(&effective),
            crate::authority::authority_revision(&moved),
            "destination change must invalidate effective runtime authority"
        );

        // A container or LAN server named in the URL, and only that name, may
        // resolve to a private address.
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        for host in ["postgres", "db.lan"] {
            config.database.postgres.url = Some(format!("postgres://u:p@{host}:5432/library"));
            let mut named = persisted.clone();
            overlay_host_implied_network(
                &mut named,
                &plugin,
                &config,
                std::slice::from_ref(&plugin),
            );
            let policy = named.egress_policy();
            assert!(policy.allows_tcp(host, 5432), "{host}");
            assert!(policy.allows_ip_for(host, ip("172.18.0.2")), "{host}");
            assert!(!policy.allows_ip_for(host, ip("127.0.0.1")), "{host}");
            assert!(!policy.allows_ip_for(host, ip("169.254.169.254")), "{host}");
            assert!(!policy.allows_ip_for("other", ip("172.18.0.2")), "{host}");
        }
        for (host, address) in [("[::1]", "::1"), ("[fd00::5]", "fd00::5")] {
            config.database.postgres.url = Some(format!("postgres://u:p@{host}:5432/library"));
            let mut literal = persisted.clone();
            overlay_host_implied_network(
                &mut literal,
                &plugin,
                &config,
                std::slice::from_ref(&plugin),
            );
            let policy = literal.egress_policy();
            assert!(policy.allows_tcp(address, 5432), "{host}");
            assert!(policy.allows_ip_for(address, ip(address)), "{host}");
        }
    }

    #[test]
    fn grant_revision_changes_with_authority_not_metadata() {
        let a = sample_grant(&["a.example"], &["config"], &[]);
        let mut b = a.clone();
        b.approved_at = "2099-01-01T00:00:00Z".into();
        assert_eq!(grant_revision(&a), grant_revision(&b));
        b.domains.insert("b.example".into());
        assert_ne!(grant_revision(&a), grant_revision(&b));
        assert!(!grant_revision(&a).is_empty());
        assert_eq!(grant_revision(&a).len(), 64);
    }

    #[test]
    fn grant_covers_rejects_mismatched_plugin_keys() {
        let mut a = sample_grant(&["a.example"], &["config"], &[]);
        let mut b = a.clone();
        a.plugin_key = "platform:bookclerk/bookclerk-plugin-database-sqlite".into();
        b.plugin_key = "path:file:///tmp/evil".into();
        a.plugin_id = "sqlite".into();
        b.plugin_id = "sqlite".into();
        assert!(!grant_covers(&a, &b));
    }

    /// An approval names the variables of the id it was given for, so a
    /// package that renames itself under the same key asks again.
    #[test]
    fn grant_covers_rejects_a_changed_alias() {
        let mut approved = sample_grant(&[], &["host_env:SECRET_ACCESS_KEY"], &[]);
        approved.plugin_key = "npm:https://registry.npmjs.org/#backup".into();
        approved.plugin_id = "backup".into();
        let mut requested = approved.clone();
        assert!(grant_covers(&approved, &requested));
        requested.plugin_id = "s3_aws".into();
        assert!(!grant_covers(&approved, &requested));
    }

    #[test]
    fn validate_approved_grant_allows_domain_widen() {
        let baseline = sample_grant(&["a.example"], &["config"], &[]);
        let approved = sample_grant(&["a.example", "b.example"], &["config"], &[]);
        let grant = validate_approved_grant(&approved, &baseline).expect("widen ok");
        assert!(grant.domains.contains("a.example"));
        assert!(grant.domains.contains("b.example"));
    }

    #[test]
    fn validate_approved_grant_rejects_unknown_binding() {
        let baseline = sample_grant(&[], &["config"], &[]);
        let approved = sample_grant(&[], &["config", "not_a_real_binding"], &[]);
        let err = validate_approved_grant(&approved, &baseline)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown host binding"), "{err}");
    }

    #[test]
    fn validate_approved_grant_clamps_workerd_limits() {
        let mut ceiling = sample_grant(&["a.example"], &["config"], &["nodejs_compat"]);
        ceiling.cpu_ms = Some(WorkerdLimits::MAX_CPU_MS);
        ceiling.subrequests = Some(50);
        let mut approved = sample_grant(&["a.example"], &["config"], &["nodejs_compat"]);
        approved.cpu_ms = Some(WorkerdLimits::MAX_CPU_MS + 50);
        approved.subrequests = Some(40);
        let grant = validate_approved_grant(&approved, &ceiling).unwrap();
        assert_eq!(grant.cpu_ms, Some(WorkerdLimits::MAX_CPU_MS));
        assert_eq!(grant.subrequests, Some(40));
        assert!(!grant.approved_at.is_empty());
    }

    #[test]
    fn grant_has_binding_is_case_insensitive() {
        let grant = sample_grant(&[], &["config", "Secrets"], &[]);
        assert!(grant_has_binding(&grant, "config"));
        assert!(grant_has_binding(&grant, "CONFIG"));
        assert!(grant_has_binding(&grant, "secrets"));
        assert!(!grant_has_binding(&grant, "oauth"));
    }

    #[test]
    fn require_binding_fails_closed() {
        let grant = sample_grant(&[], &["config"], &[]);
        assert!(require_binding(&grant, "config").is_ok());
        let err = require_binding(&grant, "secrets").unwrap_err().to_string();
        assert!(err.contains("lacks binding `secrets`"), "{err}");
    }

    #[test]
    fn consent_request_carries_named_database_bindings() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[databases]]
binding = "DB"

[[databases]]
binding = "CACHE"
"#,
        )
        .expect("manifest");
        let grant = consent_request_alias(&manifest);
        assert!(grant.bindings.contains("database:DB"));
        assert!(grant.bindings.contains("database:CACHE"));
        assert_eq!(granted_database_bindings(&grant), vec!["CACHE", "DB"]);
        let summary = consent_summary(&grant).join("\n");
        assert!(summary.contains("Plugin databases"), "{summary}");
    }

    #[test]
    fn approved_database_bindings_validate_names_and_keep_case() {
        let baseline = sample_grant(&[], &["database:DB_2", "config"], &[]);
        let approved = sample_grant(&[], &["database:DB_2", "config"], &[]);
        let grant = validate_approved_grant(&approved, &baseline).expect("valid binding grant");
        assert!(grant.bindings.contains("database:DB_2"));
        assert_eq!(granted_database_bindings(&grant), vec!["DB_2"]);

        let bad = sample_grant(&[], &["database:not-upper"], &[]);
        let err = validate_approved_grant(&bad, &baseline)
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid database binding name"), "{err}");
    }

    #[test]
    fn spawn_config_omitted_without_config_binding() {
        let grant = sample_grant(&[], &["secrets"], &[]);
        let delivered = spawn_config_for_grant(
            &grant,
            serde_json::json!({ "greeting": "hi", "enabled": true }),
        );
        assert_eq!(delivered, serde_json::json!({}));
        let with_config = sample_grant(&[], &["config"], &[]);
        let kept = spawn_config_for_grant(&with_config, serde_json::json!({ "greeting": "hi" }));
        assert_eq!(kept["greeting"], "hi");
    }

    #[test]
    fn require_grant_fails_without_store_entry() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./guest"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[capabilities.network]
mode = "deny"

[vars]
"#,
        );
        let err = require_grant(dir.path(), &plugin).unwrap_err().to_string();
        assert!(err.contains("no permission grant"), "{err}");
    }

    #[test]
    fn require_grant_requires_reapprove_for_new_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./guest"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[capabilities.network]
mode = "deny"

[vars]

[secrets]
"#,
        );
        let mut store = PluginGrantStore::default();
        let mut existing = sample_grant(&[], &["config"], &[]);
        existing.network_mode = "deny".into();
        existing.plugin_key = plugin.plugin_key().canonical().to_string();
        store.upsert(existing);
        store.save(dir.path()).unwrap();

        let effective = require_grant(dir.path(), &plugin).unwrap();
        assert!(grant_has_binding(&effective, "config"));
        assert!(!grant_has_binding(&effective, "secrets"));
        let err = require_binding(&effective, "secrets")
            .unwrap_err()
            .to_string();
        assert!(err.contains("secrets"), "{err}");
    }

    #[test]
    fn require_grant_keeps_operator_domain_widen_past_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "demo"
runtime = "workerd"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"

[capabilities.network]
mode = "outbound"
domains = ["api.example.com"]

[vars]
"#,
        );
        let mut store = PluginGrantStore::default();
        let mut existing = sample_grant(&["old.example"], &["config"], &[]);
        existing.approved_at = "2026-01-01T00:00:00Z".into();
        existing.plugin_key = plugin.plugin_key().canonical().to_string();
        store.upsert(existing);
        store.save(dir.path()).unwrap();

        let grant = require_grant(dir.path(), &plugin).expect("operator widen kept");
        assert!(grant.domains.contains("old.example"));
        // A host the new manifest adds waits for the operator (#700).
        assert!(
            !grant.domains.contains("api.example.com"),
            "new manifest hosts must not take effect without consent"
        );
        let requested = consent_request(&plugin.manifest, plugin.plugin_key());
        let stored = PluginGrantStore::load(dir.path()).unwrap();
        let stored = stored
            .get_by_plugin_key(plugin.plugin_key().canonical())
            .unwrap();
        assert!(pending_structural(stored, &requested)
            .domains
            .contains("api.example.com"));
        assert!(grant.operator_added_domains.contains("old.example"));
    }

    #[test]
    fn platform_grant_auto_persists_for_sqlite() {
        // Upserts a grant for the real sqlite PluginKey, which fences live
        // sqlite guest sessions in other tests.
        let _live = crate::authority::test_live_lock();
        let dir = tempfile::tempdir().unwrap();
        let plugin = stamped_sqlite(dir.path());
        assert_eq!(
            plugin.identity.provenance,
            PluginProvenance::PlatformBundled
        );
        let grant = ensure_platform_grant(dir.path(), &plugin).unwrap();
        assert!(grant_has_binding(&grant, "config"));
        assert!(grant_has_binding(&grant, "work_fs"));
        assert!(!grant.plugin_key.is_empty());
        let again = spawn_grant(dir.path(), &plugin).unwrap();
        assert_eq!(again.plugin_id, "sqlite");
        assert_eq!(again.approved_at, grant.approved_at);
        assert_eq!(again.bindings, grant.bindings);
        assert_eq!(again.plugin_key, plugin.plugin_key().canonical());
    }

    #[test]
    fn fake_sqlite_id_does_not_receive_platform_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"

[vars]

[work_fs]
"#,
        );
        assert_eq!(
            plugin.identity.provenance,
            PluginProvenance::LocalDevelopment
        );
        assert!(!plugin.identity.provenance.grants_platform_defaults());
        let err = ensure_platform_grant(dir.path(), &plugin)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no permission grant"), "{err}");
    }

    #[test]
    fn platform_grant_replaces_stale_grant_when_manifest_narrows() {
        // Upserts a grant for the real sqlite PluginKey, which fences live
        // sqlite guest sessions in other tests.
        let _live = crate::authority::test_live_lock();
        let dir = tempfile::tempdir().unwrap();
        let plugin = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"

[vars]
"#,
        );
        bookclerk_plugin_catalog::stamp_platform_receipt(
            &plugin.root,
            dir.path(),
            "bookclerk-plugin-database-sqlite",
            &plugin.manifest,
            "0.0.0",
        )
        .unwrap();
        let plugin = DiscoveredPlugin::try_new(
            plugin.manifest,
            plugin.root,
            plugin.command,
            Some(dir.path()),
        )
        .unwrap();

        let mut store = PluginGrantStore::default();
        let mut existing = sample_grant(&[], &["config", "work_fs"], &[]);
        existing.plugin_key = plugin.plugin_key().canonical().to_string();
        existing.plugin_id = "sqlite".into();
        existing.entrypoints = ["databaseAdapter".to_string()].into_iter().collect();
        existing.network_mode = "deny".into();
        existing.approved_at = "2026-02-02T00:00:00Z".into();
        store.upsert(existing);
        store.save(dir.path()).unwrap();

        let grant = ensure_platform_grant(dir.path(), &plugin).unwrap();
        assert_eq!(
            grant.bindings.iter().cloned().collect::<Vec<_>>(),
            vec!["config".to_string()]
        );
        assert!(!grant_has_binding(&grant, "work_fs"));
    }

    #[test]
    fn platform_grant_fails_outside_installer_envelope() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"

[vars]

[secrets]
"#,
        );
        bookclerk_plugin_catalog::stamp_platform_receipt(
            &plugin.root,
            dir.path(),
            "bookclerk-plugin-database-sqlite",
            &plugin.manifest,
            "0.0.0",
        )
        .unwrap();
        let plugin = DiscoveredPlugin::try_new(
            plugin.manifest,
            plugin.root,
            plugin.command,
            Some(dir.path()),
        )
        .unwrap();
        let err = ensure_platform_grant(dir.path(), &plugin)
            .unwrap_err()
            .to_string();
        assert!(err.contains("outside the installer envelope"), "{err}");
    }

    /// The shipped `media_download` package, installed as the platform plugin.
    fn stamped_media_download(
        files: &std::path::Path,
        edit: fn(String) -> String,
    ) -> DiscoveredPlugin {
        let package = "bookclerk-plugin-media-download";
        let key = bookclerk_plugin_catalog::PluginKey::platform(package, "media_download").unwrap();
        let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../bookclerk-plugins/platform/media-download");
        let root = files.join("plugins").join(key.fs_id());
        std::fs::create_dir_all(root.join("modules")).unwrap();
        for module in ["index.js", "fetcher.js", "version.js"] {
            std::fs::copy(
                shipped.join("modules").join(module),
                root.join("modules").join(module),
            )
            .unwrap();
        }
        let toml = edit(std::fs::read_to_string(shipped.join("plugin.toml")).unwrap());
        let plugin = discovered(&root, &toml);
        bookclerk_plugin_catalog::stamp_platform_receipt(
            &plugin.root,
            files,
            package,
            &plugin.manifest,
            "0.0.0",
        )
        .expect("stamp");
        DiscoveredPlugin::try_new(plugin.manifest, plugin.root, plugin.command, Some(files))
            .expect("stamped platform plugin")
    }

    #[test]
    fn media_download_grants_itself_any_public_website() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = stamped_media_download(dir.path(), |toml| toml);
        assert_eq!(
            plugin.identity.provenance,
            PluginProvenance::PlatformBundled
        );
        assert!(crate::enrollment::has_covering_grant(
            &plugin,
            &PluginGrantStore::default()
        ));
        let grant = spawn_grant(dir.path(), &plugin).expect("granted without asking");
        assert_eq!(grant.network_mode, "outbound");
        assert_eq!(grant.domains, ["*".to_string()].into());
        assert!(grant.tcp.is_empty() && grant.address_cidrs.is_empty());

        // An operator who takes the network away keeps it away.
        let mut store = PluginGrantStore::load(dir.path()).unwrap();
        let mut narrowed = grant.clone();
        narrowed.domains.clear();
        narrowed.operator_denied_domains.insert("*".into());
        store.upsert(narrowed);
        store.save(dir.path()).unwrap();
        let grant = spawn_grant(dir.path(), &plugin).unwrap();
        assert!(grant.effective_domains().is_empty(), "{grant:?}");
    }

    #[test]
    fn media_download_narrowed_to_named_hosts_stays_narrowed() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = stamped_media_download(dir.path(), |toml| toml);
        let shipped = spawn_grant(dir.path(), &plugin).unwrap();
        let mut answer = shipped.clone();
        answer.domains = ["covers.example.com".to_string()].into();
        let approved = validate_approved_grant(&answer, &shipped)
            .expect("the consent form accepts a narrower grant");
        let mut store = PluginGrantStore::load(dir.path()).unwrap();
        store.upsert(approved);
        store.save(dir.path()).unwrap();

        for _ in 0..2 {
            let grant = spawn_grant(dir.path(), &plugin).unwrap();
            assert_eq!(
                grant.effective_domains(),
                ["covers.example.com".to_string()].into()
            );
        }
    }

    #[test]
    fn media_download_gets_nothing_beyond_public_websites() {
        let edits: [fn(String) -> String; 3] = [
            |toml| {
                toml.replace(
                    "domains = [\"*\"]",
                    "domains = [\"*\"]\ntcp = [{ host = \"db.example.com\", ports = [5432] }]",
                )
            },
            |toml| {
                toml.replace(
                    "domains = [\"*\"]",
                    "domains = [\"*\"]\naddress_cidrs = [\"192.168.0.0/16\"]",
                )
            },
            |toml| toml.replace("[vars]", "[vars]\n\n[secrets]"),
        ];
        for edit in edits {
            let dir = tempfile::tempdir().unwrap();
            let plugin = stamped_media_download(dir.path(), edit);
            let err = spawn_grant(dir.path(), &plugin).unwrap_err().to_string();
            assert!(err.contains("outside the installer envelope"), "{err}");
        }
    }

    #[test]
    fn the_platform_envelope_allows_network_only_where_the_host_says_so() {
        let public = |key: &str| {
            let mut grant = sample_grant(&["*"], &["config"], &[]);
            grant.plugin_key = key.into();
            grant
        };
        let media = "platform:bookclerk/bookclerk-plugin-media-download";
        assert!(is_platform_envelope(&public(media)));
        for other in [
            "platform:bookclerk/bookclerk-plugin-database-sqlite",
            "platform:bookclerk/bookclerk-plugin-destination-local",
            "platform:bookclerk/bookclerk-plugin-unknown",
            "cargo:https://crates.io#bookclerk-plugin-media-download",
            "",
        ] {
            assert!(!is_platform_envelope(&public(other)), "{other}");
        }
        let mut own_agent = public(media);
        own_agent.own_user_agent_hosts = Some(["cdn.example.com".to_string()].into());
        assert!(!is_platform_envelope(&own_agent));
        let mut named = public(media);
        named.domains.insert("intranet.example.com".into());
        assert!(!is_platform_envelope(&named));
        // A platform plugin is one of Bookclerk's own, which get the card
        // without a question, so asking for it stays inside the envelope;
        // any other binding still does not.
        let mut card = public(media);
        card.bindings.insert(GPU_BINDING.to_string());
        assert!(is_platform_envelope(&card));
        card.bindings.insert("kv:cache".to_string());
        assert!(!is_platform_envelope(&card));
    }

    #[test]
    fn effective_grant_intersects_structural_and_keeps_operator_network() {
        let existing = sample_grant(
            &["a.example", "b.example"],
            &["config", "secrets"],
            &["nodejs_compat"],
        );
        let requested = sample_grant(&["a.example"], &["config"], &[]);
        let effective = effective_grant(&existing, &requested);
        assert_eq!(effective.plugin_id, existing.plugin_id);
        assert_eq!(effective.entrypoints, existing.entrypoints);
        assert_eq!(effective.approved_at, existing.approved_at);
        assert_eq!(effective.network_mode, existing.network_mode);
        assert!(effective.domains.contains("a.example"));
        assert!(effective.domains.contains("b.example"));
        assert!(effective.operator_added_domains.contains("b.example"));
        assert_eq!(
            effective.bindings.iter().cloned().collect::<Vec<_>>(),
            vec!["config".to_string()]
        );
        assert!(effective.compatibility_flags.is_empty());
        assert_eq!(effective.disk_mib, Some(PLUGIN_STATE_BUDGET_MIB_DEFAULT));
    }

    fn own_agent(hosts: &[&str]) -> Option<BTreeSet<String>> {
        Some(hosts.iter().map(|h| (*h).to_string()).collect())
    }

    #[test]
    fn consent_request_carries_the_own_user_agent_declaration() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "agent_demo"
runtime = "native"
command = "./guest"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }
[capabilities.network]
mode = "outbound"
tcp = [{ host = "*.libro.fm", ports = [443] }]
[capabilities.network.own_user_agent]
hosts = ["*.Libro.fm"]
reason = "  App API contract.  "
"#,
        )
        .unwrap();
        let request = consent_request_alias(&manifest);
        assert_eq!(request.own_user_agent_hosts, own_agent(&["*.libro.fm"]));
        assert_eq!(
            request.own_user_agent_reason.as_deref(),
            Some("App API contract.")
        );
        let policy = request.egress_policy();
        assert_eq!(policy.own_user_agent_hosts, vec!["*.libro.fm".to_string()]);
        assert_eq!(
            policy.user_agent.as_deref(),
            Some(bookclerk_plugin_manifest::host_user_agent().as_str())
        );
        let summary = consent_summary(&request).join("\n");
        assert!(
            summary.contains("User-Agent: requests identify as `bookclerk/"),
            "{summary}"
        );
        assert!(
            summary.contains("Sends its own User-Agent instead to: *.libro.fm (plugin's reason: App API contract.)"),
            "{summary}"
        );
        let mut denied = request.clone();
        denied.network_mode = "deny".into();
        assert!(!consent_summary(&denied).join("\n").contains("User-Agent"));
    }

    #[test]
    fn effective_grant_keeps_legacy_own_agents_and_narrows_approved_ones() {
        let mut requested = sample_grant(&[], &["config"], &[]);
        requested.own_user_agent_hosts = own_agent(&["*.libro.fm", "api.example.com"]);
        requested.own_user_agent_reason = Some("App API.".into());

        // Approved before the permission existed: keeps what the manifest declares.
        let mut legacy = sample_grant(&[], &["config"], &[]);
        legacy.own_user_agent_hosts = None;
        let effective = effective_grant(&legacy, &requested);
        assert_eq!(effective.own_user_agent_hosts, None);
        assert_eq!(
            Some(effective.effective_own_user_agent_hosts()),
            requested.own_user_agent_hosts
        );
        assert_eq!(
            effective.egress_policy().own_user_agent_hosts,
            vec!["*.libro.fm".to_string(), "api.example.com".to_string()]
        );
        assert_eq!(effective.own_user_agent_reason.as_deref(), Some("App API."));
        assert!(pending_structural(&legacy, &requested).is_empty());
        // The stored legacy grant and its effective grant hash alike, so a
        // grants write or a config reload does not fence the running session.
        assert_eq!(grant_revision(&effective), grant_revision(&legacy));
        assert_eq!(
            crate::authority::authority_revision(&effective),
            crate::authority::authority_revision(&legacy)
        );

        // Operator approved one host: the other stays pending and off.
        let mut approved = sample_grant(&[], &["config"], &[]);
        approved.own_user_agent_hosts = own_agent(&["*.libro.fm", "gone.example.com"]);
        let effective = effective_grant(&approved, &requested);
        assert_eq!(
            Some(effective.effective_own_user_agent_hosts()),
            own_agent(&["*.libro.fm"])
        );
        // The manifest dropped a host the grant approves: the effective grant
        // still hashes like the stored one, so nothing is fenced for it.
        assert_eq!(
            effective.own_user_agent_hosts,
            approved.own_user_agent_hosts
        );
        assert_eq!(grant_revision(&effective), grant_revision(&approved));
        let pending = pending_structural(&approved, &requested);
        assert_eq!(
            pending.own_user_agent_hosts,
            ["api.example.com".to_string()].into_iter().collect()
        );
        assert!(pending
            .summary_lines()
            .iter()
            .any(|l| l.contains("own User-Agent for: api.example.com")));

        // A legacy grant on disk reads as `None`; `egress_policy` alone keeps nothing.
        let json = serde_json::to_string(&legacy).unwrap();
        assert!(!json.contains("ownUserAgentHosts"), "{json}");
        let parsed: PluginGrant = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.own_user_agent_hosts, None);
        assert!(parsed.egress_policy().own_user_agent_hosts.is_empty());
    }

    #[test]
    fn approved_grant_may_narrow_but_not_invent_own_agent_hosts() {
        let mut baseline = sample_grant(&[], &["config"], &[]);
        baseline.own_user_agent_hosts = own_agent(&["*.libro.fm", "api.example.com"]);
        baseline.own_user_agent_reason = Some("App API.".into());

        let mut narrowed = baseline.clone();
        narrowed.own_user_agent_hosts = own_agent(&["*.LIBRO.fm"]);
        let grant = validate_approved_grant(&narrowed, &baseline).unwrap();
        assert_eq!(grant.own_user_agent_hosts, own_agent(&["*.libro.fm"]));
        // The unticked host is answered: refused, not pending again.
        assert_eq!(
            grant.own_user_agent_refused_hosts,
            ["api.example.com".to_string()].into_iter().collect()
        );
        assert!(pending_structural(&grant, &baseline).is_empty());
        let mut refused_all = baseline.clone();
        refused_all.own_user_agent_hosts = Some(BTreeSet::new());
        let grant_none = validate_approved_grant(&refused_all, &baseline).unwrap();
        assert!(pending_structural(&grant_none, &baseline).is_empty());
        assert!(grant_none.egress_policy().own_user_agent_hosts.is_empty());
        assert_eq!(grant.own_user_agent_reason.as_deref(), Some("App API."));

        let mut unset = baseline.clone();
        unset.own_user_agent_hosts = None;
        let grant = validate_approved_grant(&unset, &baseline).unwrap();
        assert_eq!(grant.own_user_agent_hosts, baseline.own_user_agent_hosts);

        // Refusing a host a still-approved wildcard covers is refused.
        let mut overlapping = baseline.clone();
        overlapping.own_user_agent_hosts = own_agent(&["*.example.com", "api.example.com"]);
        let mut overlap_baseline = baseline.clone();
        overlap_baseline.own_user_agent_hosts = overlapping.own_user_agent_hosts.clone();
        let mut keep_wildcard = overlap_baseline.clone();
        keep_wildcard.own_user_agent_hosts = own_agent(&["*.example.com"]);
        let err = validate_approved_grant(&keep_wildcard, &overlap_baseline).unwrap_err();
        assert!(err.to_string().contains("refuse both or neither"), "{err}");
        // With network access off the overlap is moot.
        let mut wildcard_offline = keep_wildcard.clone();
        wildcard_offline.network_mode = "deny".into();
        assert!(validate_approved_grant(&wildcard_offline, &overlap_baseline).is_ok());
        let mut keep_exact = overlap_baseline.clone();
        keep_exact.own_user_agent_hosts = own_agent(&["api.example.com"]);
        assert!(validate_approved_grant(&keep_exact, &overlap_baseline).is_ok());

        for invented in ["evil.example.com", "*", "bad%41.example.com"] {
            let mut widened = baseline.clone();
            widened.own_user_agent_hosts = own_agent(&[invented]);
            assert!(
                validate_approved_grant(&widened, &baseline).is_err(),
                "{invented} must be refused"
            );
        }
    }

    #[test]
    fn effective_grant_keeps_operator_tcp_denials_across_manifest_upgrade() {
        let denied = TcpGrant {
            host: "old.example.com".into(),
            ports: vec![443],
        };
        let added = TcpGrant {
            host: "extra.example.com".into(),
            ports: vec![443],
        };
        let mut existing = sample_grant(&["api.example.com"], &["config"], &[]);
        existing.tcp.insert(added.clone());
        existing.operator_added_tcp.insert(added.clone());
        existing.operator_denied_tcp.insert(denied.clone());
        existing.manifest_tcp.insert(denied.clone());

        let mut requested = sample_grant(&["api.example.com"], &["config"], &[]);
        requested.tcp.insert(denied.clone());
        requested.manifest_tcp.insert(denied.clone());
        requested.tcp.insert(TcpGrant {
            host: "new.example.com".into(),
            ports: vec![443],
        });
        requested.manifest_tcp.insert(TcpGrant {
            host: "new.example.com".into(),
            ports: vec![443],
        });

        let effective = effective_grant(&existing, &requested);
        assert!(
            !effective.tcp.contains(&denied),
            "operator TCP denials must survive a same-PluginKey package upgrade"
        );
        assert!(effective.tcp.contains(&added));
        // A host the upgrade adds waits for consent (#700).
        assert!(!effective.tcp.iter().any(|t| t.host == "new.example.com"));
        assert!(pending_structural(&existing, &requested)
            .tcp
            .iter()
            .any(|t| t.host == "new.example.com"));
        assert!(effective.operator_denied_tcp.contains(&denied));
    }

    #[test]
    fn effective_grant_keeps_operator_cidr_denials_across_manifest_upgrade() {
        let denied = "10.0.0.0/8".to_string();
        let added = "192.168.0.0/16".to_string();
        let mut existing = sample_grant(&["api.example.com"], &["config"], &[]);
        existing.address_cidrs.insert(added.clone());
        existing.operator_added_cidrs.insert(added.clone());
        existing.operator_denied_cidrs.insert(denied.clone());
        existing.manifest_cidrs.insert(denied.clone());

        let mut requested = sample_grant(&["api.example.com"], &["config"], &[]);
        requested.address_cidrs.insert(denied.clone());
        requested.manifest_cidrs.insert(denied.clone());
        requested.address_cidrs.insert("172.16.0.0/12".into());
        requested.manifest_cidrs.insert("172.16.0.0/12".into());

        let effective = effective_grant(&existing, &requested);
        assert!(
            !effective.address_cidrs.contains(&denied),
            "operator CIDR denials must survive a same-PluginKey package upgrade"
        );
        assert!(effective.address_cidrs.contains(&added));
        // A CIDR the upgrade adds waits for consent (#700).
        assert!(!effective.address_cidrs.contains("172.16.0.0/12"));
        assert!(pending_structural(&existing, &requested)
            .address_cidrs
            .contains("172.16.0.0/12"));
        assert!(effective.operator_denied_cidrs.contains(&denied));
    }

    #[test]
    fn effective_grant_keeps_operator_domain_denials_across_manifest_upgrade() {
        let denied = "old.example.com".to_string();
        let added = "extra.example.com".to_string();
        let mut existing = sample_grant(&["api.example.com"], &["config"], &[]);
        existing.domains.insert(added.clone());
        existing.operator_added_domains.insert(added.clone());
        existing.operator_denied_domains.insert(denied.clone());
        existing.manifest_domains.insert(denied.clone());

        let mut requested = sample_grant(&["api.example.com"], &["config"], &[]);
        requested.domains.insert(denied.clone());
        requested.manifest_domains.insert(denied.clone());
        requested.domains.insert("new.example.com".into());
        requested.manifest_domains.insert("new.example.com".into());

        let effective = effective_grant(&existing, &requested);
        assert!(
            !effective.domains.contains(&denied),
            "operator fetch-host denials must survive a same-PluginKey package upgrade"
        );
        assert!(effective.domains.contains(&added));
        // A host the upgrade adds waits for consent (#700).
        assert!(!effective.domains.contains("new.example.com"));
        let pending = pending_structural(&existing, &requested);
        assert_eq!(pending.domains, ["new.example.com".to_string()].into());
        assert!(effective.operator_denied_domains.contains(&denied));
    }

    /// A stored grant approved for `before`, as the consent API stores it.
    fn approved_for(before: &PluginGrant) -> PluginGrant {
        validate_approved_grant(before, before).unwrap()
    }

    /// The consent request for a networked plugin with these destinations.
    fn network_request(domains: &[&str], tcp: &[(&str, &[u16])], cidrs: &[&str]) -> PluginGrant {
        let mut grant = sample_grant(domains, &["config"], &[]);
        grant.network_mode = "outbound".into();
        grant.manifest_domains = grant.domains.clone();
        grant.tcp = tcp
            .iter()
            .map(|(host, ports)| TcpGrant {
                host: (*host).into(),
                ports: ports.to_vec(),
            })
            .collect();
        grant.manifest_tcp = grant.tcp.clone();
        grant.address_cidrs = cidrs.iter().map(|c| (*c).to_string()).collect();
        grant.manifest_cidrs = grant.address_cidrs.clone();
        grant
    }

    /// The operator's answer for `before`: deny `denied`, add `added`.
    fn narrowed(before: &PluginGrant, denied: &str, added: &str) -> PluginGrant {
        let mut draft = before.clone();
        draft.domains.remove(denied);
        draft.domains.insert(added.into());
        validate_approved_grant(&draft, before).unwrap()
    }

    #[test]
    fn reapproving_keeps_the_operators_domain_answers_and_approves_new_hosts() {
        let before = network_request(&["api.store.example", "cdn.store.example"], &[], &[]);
        let stored = narrowed(&before, "cdn.store.example", "mirror.example");
        let after = network_request(
            &[
                "api.store.example",
                "cdn.store.example",
                "new.store.example",
            ],
            &[],
            &[],
        );

        let grant = reapprove_grant(&stored, &after).unwrap();
        assert_eq!(
            grant.domains,
            [
                "api.store.example".to_string(),
                "mirror.example".to_string(),
                "new.store.example".to_string(),
            ]
            .into()
        );
        assert_eq!(
            grant.operator_denied_domains,
            ["cdn.store.example".to_string()].into()
        );
        assert_eq!(
            grant.operator_added_domains,
            ["mirror.example".to_string()].into()
        );
        // Nothing is left waiting: the upgrade's new host was approved, the
        // denial stays an answer.
        assert!(pending_structural(&grant, &after).is_empty());
        // Reapproving again is stable.
        assert_eq!(
            reapprove_grant(&grant, &after).unwrap().domains,
            grant.domains
        );
    }

    #[test]
    fn reapproving_keeps_tcp_and_cidr_answers() {
        let before = network_request(
            &[],
            &[("db.example", &[5432, 6432])],
            &["10.0.0.0/8", "192.168.0.0/16"],
        );
        let mut draft = before.clone();
        draft.tcp = [TcpGrant {
            host: "db.example".into(),
            ports: vec![5432],
        }]
        .into();
        draft.tcp.insert(TcpGrant {
            host: "cache.example".into(),
            ports: vec![6379],
        });
        draft.address_cidrs.remove("192.168.0.0/16");
        let stored = validate_approved_grant(&draft, &before).unwrap();
        let after = network_request(
            &[],
            &[("db.example", &[5432, 6432])],
            &["10.0.0.0/8", "192.168.0.0/16", "172.16.0.0/12"],
        );

        let grant = reapprove_grant(&stored, &after).unwrap();
        assert!(grant.tcp.contains(&TcpGrant {
            host: "cache.example".into(),
            ports: vec![6379],
        }));
        assert!(!grant
            .tcp
            .iter()
            .any(|t| t.host == "db.example" && t.ports.contains(&6432)));
        assert!(grant
            .tcp
            .iter()
            .any(|t| t.host == "db.example" && t.ports.contains(&5432)));
        assert!(!grant.address_cidrs.contains("192.168.0.0/16"));
        assert!(grant.address_cidrs.contains("172.16.0.0/12"));
        assert!(grant.address_cidrs.contains("10.0.0.0/8"));
    }

    #[test]
    fn reapproving_drops_destinations_the_new_version_no_longer_asks_for() {
        let before = network_request(
            &["old.example"],
            &[("old-db.example", &[5432])],
            &["10.0.0.0/8"],
        );
        let stored = validate_approved_grant(&before, &before).unwrap();
        let after = network_request(
            &["new.example"],
            &[("new-db.example", &[5432])],
            &["172.16.0.0/12"],
        );

        let grant = reapprove_grant(&stored, &after).unwrap();
        assert_eq!(grant.domains, ["new.example".to_string()].into());
        assert!(grant.operator_added_domains.is_empty());
        assert_eq!(
            grant.tcp,
            [TcpGrant {
                host: "new-db.example".into(),
                ports: vec![5432],
            }]
            .into()
        );
        assert!(grant.operator_added_tcp.is_empty());
        assert_eq!(grant.address_cidrs, ["172.16.0.0/12".to_string()].into());
        assert!(grant.operator_added_cidrs.is_empty());
    }

    #[test]
    fn reapproving_keeps_network_off_and_the_redirect_answer() {
        let mut before = network_request(&["api.store.example"], &[], &[]);
        before.allow_undeclared_public_redirects = true;
        let mut draft = before.clone();
        draft.network_mode = "deny".into();
        draft.allow_undeclared_public_redirects = false;
        let stored = validate_approved_grant(&draft, &before).unwrap();
        assert_eq!(
            stored.operator_allow_undeclared_public_redirects,
            Some(false)
        );

        let grant = reapprove_grant(&stored, &before).unwrap();
        assert_eq!(grant.network_mode, "deny");
        assert!(!grant.allow_undeclared_public_redirects);
        assert_eq!(
            grant.operator_allow_undeclared_public_redirects,
            Some(false)
        );

        // A version that first asks for network after one that asked for
        // none is approved with network on.
        let mut no_network = sample_grant(&[], &["config"], &[]);
        no_network.network_mode = "deny".into();
        let offline = approved_for(&no_network);
        let grant = reapprove_grant(&offline, &before).unwrap();
        assert_eq!(grant.network_mode, "outbound");
    }

    #[test]
    fn an_upgrade_to_any_public_host_waits_for_consent() {
        let before = network_request(&["api.store.example"], &[], &[]);
        let stored = approved_for(&before);
        let after = network_request(
            &[
                "api.store.example",
                bookclerk_plugin_manifest::ANY_PUBLIC_HOST,
            ],
            &[],
            &[],
        );

        let effective = effective_grant(&stored, &after);
        assert_eq!(effective.domains, ["api.store.example".to_string()].into());
        assert!(!effective.egress_policy().allows_initial("evil.example"));
        assert!(effective
            .egress_policy()
            .allows_initial("api.store.example"));

        let pending = pending_structural(&stored, &after);
        assert_eq!(
            pending.domains,
            [bookclerk_plugin_manifest::ANY_PUBLIC_HOST.to_string()].into()
        );
        assert!(!pending.is_empty());
        let lines = pending.summary_lines();
        assert_eq!(lines[0], PENDING_HEADER);
        assert!(
            lines.iter().any(|l| l.contains("any public website (*)")),
            "{lines:?}"
        );
        // The upgrade runs with exactly the egress the old version had.
        assert_eq!(
            effective_grant(&stored, &before)
                .egress_policy()
                .to_policy_json(),
            effective.egress_policy().to_policy_json()
        );
    }

    #[test]
    fn an_upgrade_adding_tcp_ports_waits_for_consent_on_the_new_ports_only() {
        let before = network_request(&[], &[("db.store.example", &[5432])], &[]);
        let stored = approved_for(&before);
        let after = network_request(
            &[],
            &[
                ("db.store.example", &[5432, 6432]),
                ("cache.store.example", &[6379]),
            ],
            &[],
        );

        let effective = effective_grant(&stored, &after);
        let policy = effective.egress_policy();
        assert!(policy.allows_tcp("db.store.example", 5432));
        assert!(!policy.allows_tcp("db.store.example", 6432));
        assert!(!policy.allows_tcp("cache.store.example", 6379));

        let pending = pending_structural(&stored, &after);
        assert_eq!(
            pending.tcp,
            [
                TcpGrant {
                    host: "cache.store.example".into(),
                    ports: vec![6379],
                },
                TcpGrant {
                    host: "db.store.example".into(),
                    ports: vec![6432],
                },
            ]
            .into()
        );
        assert!(
            pending
                .summary_lines()
                .iter()
                .any(|l| l
                    == "  raw TCP connect: cache.store.example:[6379], db.store.example:[6432]")
        );
    }

    #[test]
    fn an_upgrade_asking_for_undeclared_redirects_waits_for_consent() {
        let before = network_request(&["api.store.example"], &[], &[]);
        let stored = approved_for(&before);
        let mut after = before.clone();
        after.allow_undeclared_public_redirects = true;

        assert!(!effective_grant(&stored, &after).allow_undeclared_public_redirects);
        assert!(pending_structural(&stored, &after).undeclared_public_redirects);

        // Once the operator approves the new version, it follows them.
        let reapproved = approved_for(&after);
        assert!(effective_grant(&reapproved, &after).allow_undeclared_public_redirects);
        assert!(pending_structural(&reapproved, &after).is_empty());

        // An operator who turned them off answered: not pending, still off.
        let mut refused = after.clone();
        refused.allow_undeclared_public_redirects = false;
        let refused = validate_approved_grant(&refused, &after).unwrap();
        assert!(!effective_grant(&refused, &after).allow_undeclared_public_redirects);
        assert!(pending_structural(&refused, &after).is_empty());
    }

    #[test]
    fn approving_the_wider_grant_clears_pending_and_applies_it() {
        let before = network_request(&["api.store.example"], &[], &["10.0.0.0/8"]);
        let stored = approved_for(&before);
        let after = network_request(
            &["api.store.example", "cdn.store.example"],
            &[("db.store.example", &[5432])],
            &["10.0.0.0/8", "192.168.0.0/16"],
        );
        assert!(!pending_structural(&stored, &after).is_empty());

        let reapproved = approved_for(&after);
        assert!(pending_structural(&reapproved, &after).is_empty());
        let effective = effective_grant(&reapproved, &after);
        assert!(effective.domains.contains("cdn.store.example"));
        assert!(effective
            .egress_policy()
            .allows_tcp("db.store.example", 5432));
        assert!(effective.address_cidrs.contains("192.168.0.0/16"));

        // Leaving the new host unticked is an answer too: it is denied, not
        // pending, and stays out.
        let mut partial = after.clone();
        partial.domains.remove("cdn.store.example");
        let partial = validate_approved_grant(&partial, &after).unwrap();
        assert!(pending_structural(&partial, &after).domains.is_empty());
        assert!(!effective_grant(&partial, &after)
            .domains
            .contains("cdn.store.example"));
    }

    #[test]
    fn narrowing_a_wildcard_or_range_on_upgrade_keeps_access() {
        let before = network_request(
            &["*.store.example"],
            &[("*.store.example", &[443])],
            &["10.0.0.0/8"],
        );
        let stored = approved_for(&before);
        let after = network_request(
            &["api.store.example", "*.cdn.store.example"],
            &[("db.store.example", &[443])],
            &["10.1.0.0/16"],
        );

        assert!(
            pending_structural(&stored, &after).is_empty(),
            "{:?}",
            pending_structural(&stored, &after)
        );
        let effective = effective_grant(&stored, &after);
        assert!(effective.domains.contains("api.store.example"));
        assert!(effective.domains.contains("*.cdn.store.example"));
        assert!(effective
            .egress_policy()
            .allows_tcp("db.store.example", 443));
        assert!(effective.address_cidrs.contains("10.1.0.0/16"));

        // `*` covers any hostname pattern, but not raw TCP, and a wildcard
        // does not cover a sibling or a wider pattern.
        let any = approved_for(&network_request(
            &[bookclerk_plugin_manifest::ANY_PUBLIC_HOST],
            &[],
            &[],
        ));
        let pending = pending_structural(
            &any,
            &network_request(&["cdn.example"], &[("db.example", &[5432])], &[]),
        );
        assert!(pending.domains.is_empty());
        assert_eq!(pending.tcp.len(), 1);
        assert!(domain_pattern_covers("*.store.example", "store.example"));
        assert!(!domain_pattern_covers("*.store.example", "other.example"));
        // Ports: a bare entry grants 80 and 443; an entry with a port grants
        // that port only, so a new port is a widening that needs consent.
        assert!(domain_pattern_covers("store.example", "store.example:443"));
        assert!(!domain_pattern_covers(
            "store.example",
            "store.example:8443"
        ));
        assert!(!domain_pattern_covers(
            "store.example:8443",
            "store.example"
        ));
        assert!(domain_pattern_covers(
            "*.store.example",
            "a.store.example:80"
        ));
        assert!(!domain_pattern_covers(
            bookclerk_plugin_manifest::ANY_PUBLIC_HOST,
            "a.example:8080"
        ));
        assert!(domain_pattern_covers(
            "[2606:4700::1]:9000",
            "[2606:4700::1]:9000"
        ));
        assert!(!domain_pattern_covers(
            "[2606:4700::1]:9000",
            "[2606:4700::1]:9001"
        ));
        assert!(!domain_pattern_covers(
            "api.store.example",
            "*.store.example"
        ));
        assert!(!domain_pattern_covers(
            "*.store.example",
            bookclerk_plugin_manifest::ANY_PUBLIC_HOST
        ));
        assert!(!domain_pattern_covers(
            bookclerk_plugin_manifest::ANY_PUBLIC_HOST,
            "10.0.0.1"
        ));
        assert!(!cidr_approved(
            &["10.1.0.0/16".to_string()].into(),
            "10.0.0.0/8"
        ));
        assert!(!cidr_approved(
            &["10.0.0.0/8".to_string()].into(),
            "fd00::/8"
        ));
        assert!(!cidr_approved(
            &["not-a-cidr".to_string()].into(),
            "10.0.0.0/8"
        ));
    }

    #[test]
    fn narrowing_on_upgrade_needs_no_consent() {
        let before = network_request(
            &["api.store.example", "cdn.store.example"],
            &[("db.store.example", &[5432, 6432])],
            &["10.0.0.0/8"],
        );
        let stored = approved_for(&before);
        let after = network_request(
            &["api.store.example"],
            &[("db.store.example", &[5432])],
            &[],
        );

        assert!(pending_structural(&stored, &after).is_empty());
        let effective = effective_grant(&stored, &after);
        assert!(effective.domains.is_subset(&stored.domains));
        assert!(effective.address_cidrs.is_subset(&stored.address_cidrs));
        let policy = effective.egress_policy();
        assert!(policy.allows_tcp("db.store.example", 5432));
        assert!(!policy.allows_tcp("other.store.example", 5432));
    }

    #[test]
    fn require_grant_does_not_inherit_across_plugin_keys() {
        let dir = tempfile::tempdir().unwrap();
        let platformish = discovered(
            &dir.path().join("a"),
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"
"#,
        );
        let impostor = discovered(
            &dir.path().join("b"),
            r#"
api_version = 3
id = "sqlite"
runtime = "native"
command = "./guest"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"
"#,
        );
        assert_ne!(
            platformish.plugin_key().canonical(),
            impostor.plugin_key().canonical()
        );
        let mut store = PluginGrantStore::default();
        let mut existing = consent_request(&platformish.manifest, platformish.plugin_key());
        existing.approved_at = "2026-01-01T00:00:00Z".into();
        store.upsert(existing);
        store.save(dir.path()).unwrap();
        let err = require_grant(dir.path(), &impostor)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no permission grant"), "{err}");
    }

    #[test]
    fn get_by_plugin_key_does_not_fall_back_to_alias() {
        let mut store = PluginGrantStore::default();
        let mut grant = sample_grant(&[], &["config"], &[]);
        grant.plugin_id = "local".into();
        grant.plugin_key = "platform:bookclerk/bookclerk-plugin-destination-local#local".into();
        store.upsert(grant);
        assert!(store.get_by_plugin_key("local").is_none());
        assert!(store.get("local").is_some(), "CLI alias helper still works");
        assert!(store
            .get_by_plugin_key("platform:bookclerk/bookclerk-plugin-destination-local#local")
            .is_some());
    }

    #[test]
    fn get_alias_is_ambiguous_when_plugin_key_twins_exist() {
        let mut store = PluginGrantStore::default();
        let mut a = sample_grant(&[], &["config"], &[]);
        a.plugin_id = "local".into();
        a.plugin_key = "platform:bookclerk/bookclerk-plugin-destination-local#local".into();
        let mut b = sample_grant(&[], &["config"], &[]);
        b.plugin_id = "local".into();
        b.plugin_key = "path:file:///tmp/evil#local".into();
        store.upsert(a);
        store.upsert(b);
        assert!(store.get("local").is_none());
        assert!(store
            .get_by_plugin_key("platform:bookclerk/bookclerk-plugin-destination-local#local")
            .is_some());
        assert!(store
            .get_by_plugin_key("path:file:///tmp/evil#local")
            .is_some());
    }

    #[test]
    /// Invalid installation state (defense in depth): a keyed grant must not
    /// replace a keyless same-alias legacy row.
    fn upsert_keyed_grant_does_not_replace_keyless_alias_twin() {
        let mut store = PluginGrantStore::default();
        let mut keyless = sample_grant(&[], &["config"], &[]);
        keyless.plugin_id = "local".into();
        store.upsert(keyless);
        let mut keyed = sample_grant(&[], &["secrets"], &[]);
        keyed.plugin_id = "local".into();
        keyed.plugin_key = "platform:bookclerk/bookclerk-plugin-destination-local#local".into();
        store.upsert(keyed);
        assert_eq!(store.grants.len(), 2);
        assert!(store
            .grants
            .iter()
            .any(|g| g.plugin_key.is_empty() && grant_has_binding(g, "config")));
        assert!(grant_has_binding(
            store
                .get_by_plugin_key("platform:bookclerk/bookclerk-plugin-destination-local#local")
                .expect("keyed grant"),
            "secrets"
        ));
    }

    #[test]
    /// Invalid installation state (defense in depth): a keyless grant must not
    /// replace a provenance-qualified same-alias row.
    fn upsert_keyless_grant_does_not_replace_keyed_same_alias() {
        let mut store = PluginGrantStore::default();
        let mut keyed = sample_grant(&[], &["config"], &[]);
        keyed.plugin_id = "local".into();
        keyed.plugin_key = "platform:bookclerk/bookclerk-plugin-destination-local#local".into();
        store.upsert(keyed);
        let mut keyless = sample_grant(&[], &["secrets"], &[]);
        keyless.plugin_id = "local".into();
        store.upsert(keyless);
        assert_eq!(store.grants.len(), 2);
        assert!(grant_has_binding(
            store
                .get_by_plugin_key("platform:bookclerk/bookclerk-plugin-destination-local#local")
                .expect("keyed grant"),
            "config"
        ));
        assert!(store
            .grants
            .iter()
            .any(|g| g.plugin_key.is_empty() && grant_has_binding(g, "secrets")));
    }

    #[test]
    fn upsert_replaces_existing_row_for_the_same_plugin_key() {
        let mut store = PluginGrantStore::default();
        let key = "platform:bookclerk/bookclerk-plugin-destination-local#local";
        let mut first = sample_grant(&[], &["config"], &[]);
        first.plugin_id = "local".into();
        first.plugin_key = key.into();
        store.upsert(first);
        let mut second = sample_grant(&[], &["secrets"], &[]);
        second.plugin_id = "local".into();
        second.plugin_key = key.into();
        store.upsert(second);
        assert_eq!(store.grants.len(), 1);
        assert!(grant_has_binding(
            store.get_by_plugin_key(key).expect("replaced"),
            "secrets"
        ));
    }

    #[test]
    fn upsert_fences_live_session_for_plugin_key() {
        let _lock = crate::authority::test_live_lock();
        let key = "path:file:///tmp/demo";
        let flag = crate::authority::register_session(key, "old-revision");
        let mut store = PluginGrantStore::default();
        let mut grant = sample_grant(&["a.example"], &["config"], &[]);
        grant.plugin_key = key.into();
        store.upsert(grant);
        assert!(crate::authority::is_fenced(&flag));
        crate::authority::unregister_session(&flag);
    }

    #[test]
    fn require_grant_keeps_stored_subset_after_repeated_manifest_widening() {
        let dir = tempfile::tempdir().unwrap();
        let narrowed = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./guest"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[capabilities.network]
mode = "deny"

[vars]
"#,
        );
        let mut store = PluginGrantStore::default();
        let mut existing = sample_grant(&[], &["config"], &[]);
        existing.network_mode = "deny".into();
        existing.plugin_key = narrowed.plugin_key().canonical().to_string();
        store.upsert(existing);
        store.save(dir.path()).unwrap();

        let effective = require_grant(dir.path(), &narrowed).unwrap();
        assert!(grant_has_binding(&effective, "config"));

        let widened = discovered(
            &dir.path().join("install"),
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./guest"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[capabilities.network]
mode = "deny"

[vars]

[[kv_namespaces]]
binding = "KV"
"#,
        );
        let effective = require_grant(dir.path(), &widened).unwrap();
        assert!(grant_has_binding(&effective, "config"));
        assert!(!effective.allows_kv("KV"));
        let requested = consent_request(&widened.manifest, widened.plugin_key());
        let pending = pending_structural(&effective, &requested);
        assert!(
            pending.bindings.contains("kv:KV"),
            "new KV binding must stay pending: {pending:?}"
        );
    }

    #[test]
    fn validate_approved_grant_allows_network_widen_not_structural() {
        let baseline = sample_grant(&["api.example.com"], &["config"], &["nodejs_compat"]);
        let approved = sample_grant(
            &["api.example.com", "extra.example.com"],
            &["config"],
            &["nodejs_compat"],
        );
        let grant = validate_approved_grant(&approved, &baseline).expect("network widen ok");
        assert!(grant.domains.contains("extra.example.com"));
        assert!(grant.operator_added_domains.contains("extra.example.com"));
        assert_eq!(grant.manifest_domains, baseline.domains);

        let steal = sample_grant(
            &["api.example.com"],
            &["config", "secrets"],
            &["nodejs_compat"],
        );
        let err = validate_approved_grant(&steal, &baseline)
            .unwrap_err()
            .to_string();
        assert!(err.contains("structural"), "{err}");
    }

    #[test]
    fn validate_approved_grant_normalizes_limits_and_preserves_subset() {
        let mut ceiling = sample_grant(&["api.example.com"], &["config", "secrets"], &[]);
        ceiling.cpu_ms = Some(60_000);
        ceiling.subrequests = Some(500);

        let mut approved = sample_grant(&["api.example.com"], &["config"], &[]);
        approved.cpu_ms = Some(15_000);
        approved.subrequests = Some(25);

        let normalized = validate_approved_grant(&approved, &ceiling).unwrap();
        assert_eq!(normalized.plugin_id, ceiling.plugin_id);
        assert_eq!(normalized.entrypoints, ceiling.entrypoints);
        assert_eq!(normalized.cpu_ms, Some(15_000));
        assert_eq!(normalized.subrequests, Some(25));
        assert!(grant_has_binding(&normalized, "config"));
        assert!(!grant_has_binding(&normalized, "secrets"));
        assert_ne!(normalized.approved_at, approved.approved_at);
    }

    #[test]
    fn validate_approved_grant_clamps_limits_to_host_max_not_baseline() {
        let mut baseline = sample_grant(&[], &[], &[]);
        baseline.cpu_ms = Some(30_000);
        baseline.subrequests = Some(50);
        let mut approved = baseline.clone();
        approved.cpu_ms = Some(60_000);
        approved.subrequests = Some(200);
        approved.disk_mib = Some(PLUGIN_STATE_BUDGET_MIB_MAX + 50);
        let grant = validate_approved_grant(&approved, &baseline).expect("host clamp");
        assert_eq!(grant.cpu_ms, Some(60_000));
        assert_eq!(grant.subrequests, Some(200));
        assert_eq!(grant.disk_mib, Some(PLUGIN_STATE_BUDGET_MIB_MAX));
    }

    fn caps(entrypoints: &[bookclerk_plugin_abi::Entrypoint]) -> PluginCapabilities {
        PluginCapabilities {
            entrypoints: entrypoints.to_vec(),
            ..PluginCapabilities::default()
        }
    }

    #[test]
    fn validate_describe_rejects_oauth_without_binding() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[capabilities.network]
mode = "deny"

[vars]
"#,
        )
        .unwrap();
        let grant = consent_request_alias(&manifest);
        let err = validate_described_capabilities(
            &manifest,
            &grant,
            &caps(&[bookclerk_plugin_abi::Entrypoint::Storefront]),
            PortalAuthMode::Oauth,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("OAuth"), "{err}");
    }

    #[test]
    fn validate_describe_rejects_undeclared_entrypoints_and_events() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"
schema_versions = [1]
"#,
        )
        .unwrap();
        let grant = consent_request_alias(&manifest);
        let err = validate_described_capabilities(
            &manifest,
            &grant,
            &caps(&[
                bookclerk_plugin_abi::Entrypoint::Cli,
                bookclerk_plugin_abi::Entrypoint::RemoteLibrary,
            ]),
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("remoteLibrary"), "{err}");

        let widened_consumer = PluginCapabilities {
            consumes: vec![bookclerk_plugin_abi::EventConsumerSpec {
                event_type: "book_acquired".into(),
                schema_versions: vec![1, 2],
                supports_suspend: false,
            }],
            ..caps(&[bookclerk_plugin_abi::Entrypoint::Cli])
        };
        let err = validate_described_capabilities(
            &manifest,
            &grant,
            &widened_consumer,
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("widens event consumer"), "{err}");

        let undeclared_producer = PluginCapabilities {
            produces: vec!["book_acquired".into()],
            ..caps(&[bookclerk_plugin_abi::Entrypoint::Cli])
        };
        let err = validate_described_capabilities(
            &manifest,
            &grant,
            &undeclared_producer,
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("produces event"), "{err}");
    }

    #[test]
    fn validate_describe_accepts_manifest_capabilities() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli", "remoteLibrary"]

[capabilities.network]
mode = "deny"

[vars]

[[databases]]
binding = "DB"

[[events.consumers]]
type = "book_acquired"
schema_versions = [1]
supports_suspend = true

[[events.producers]]
type = "demo_pinged"
"#,
        )
        .unwrap();
        let grant = consent_request_alias(&manifest);
        assert!(grant.allows_publish("demo_pinged"));
        assert!(grant.entrypoints.contains("remoteLibrary"));
        validate_described_capabilities(
            &manifest,
            &grant,
            &manifest.capabilities(),
            PortalAuthMode::Unspecified,
        )
        .unwrap();

        // Same PluginKey still covers enable/spawn. The missing scope stays
        // pending, and describing the event is no error: the host refuses to
        // publish it instead.
        let mut narrowed = grant.clone();
        narrowed.scopes.clear();
        assert!(grant_covers(&narrowed, &grant));
        let pending = pending_structural(&narrowed, &grant);
        assert!(pending.scopes.contains(&scope("plugins.demo_pinged:write")));
        assert!(!narrowed.allows_publish("demo_pinged"));
        validate_described_capabilities(
            &manifest,
            &narrowed,
            &manifest.capabilities(),
            PortalAuthMode::Unspecified,
        )
        .unwrap();
    }

    #[test]
    fn cron_grants_follow_the_manifest_and_describe_cannot_widen_them() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"

[capabilities.network]
mode = "deny"

[triggers]
crons = ["*/30  * * * *", "0 3 * * MON"]
"#,
        )
        .unwrap();
        assert_eq!(cron_grant("0 * * * *"), "cron:0 * * * *");
        let grant = consent_request_alias(&manifest);
        assert!(
            grant.bindings.contains("cron:*/30 * * * *"),
            "{:?}",
            grant.bindings
        );
        assert!(grant.allows_cron("*/30 * * * *"));
        assert!(!grant.allows_cron("0 * * * *"));

        let described = manifest.capabilities();
        assert_eq!(
            described.crons,
            vec!["*/30 * * * *".to_string(), "0 3 * * MON".to_string()]
        );
        validate_described_capabilities(&manifest, &grant, &described, PortalAuthMode::Unspecified)
            .unwrap();

        let mut widened = described.clone();
        widened.crons.push("0 * * * *".into());
        let err = validate_described_capabilities(
            &manifest,
            &grant,
            &widened,
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("declares cron `0 * * * *` not declared"),
            "{err}"
        );

        // An operator override that keeps (or drops) the declared cron is
        // accepted; one naming an undeclared cron is not.
        let approved = validate_approved_grant(&grant, &grant).unwrap();
        assert!(
            approved.bindings.contains("cron:0 3 * * MON"),
            "named crons keep their case: {:?}",
            approved.bindings
        );
        assert!(effective_grant(&approved, &grant).allows_cron("0 3 * * MON"));
        assert!(!effective_grant(&approved, &grant).allows_cron("0 3 * * mon"));
        let mut other = grant.clone();
        other.bindings.insert(cron_grant("0 * * * *"));
        let err = validate_approved_grant(&other, &grant)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not declared by plugin.toml"), "{err}");

        let mut narrowed = grant.clone();
        narrowed.bindings.clear();
        validate_approved_grant(&narrowed, &grant).unwrap();
        assert!(validate_described_capabilities(
            &manifest,
            &narrowed,
            &described,
            PortalAuthMode::Unspecified,
        )
        .is_err());
    }

    #[test]
    fn approved_grant_overrides_accept_declared_queue_tokens_only() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[queues.producers]]
queue = "notify"
binding = "NOTIFY"

[[queues.consumers]]
queue = "jobs"
"#,
        )
        .unwrap();
        let baseline = consent_request_alias(&manifest);

        // Echoing the consent request back as the override keeps both
        // tokens, with the binding name in its declared case.
        let approved = validate_approved_grant(&baseline, &baseline).expect("declared tokens");
        assert!(approved.bindings.contains("queue:NOTIFY"), "{approved:?}");
        assert!(
            approved.bindings.contains("queue_consumer:jobs"),
            "{approved:?}"
        );
        let effective = effective_grant(&approved, &baseline);
        assert!(effective.allows_queue_producer("NOTIFY"));
        assert!(effective.allows_queue_consumer("jobs"));

        // Narrowing drops a token; the dropped side is then not granted.
        let mut narrowed = baseline.clone();
        narrowed.bindings.remove("queue_consumer:jobs");
        let narrowed = validate_approved_grant(&narrowed, &baseline).expect("narrow");
        assert!(!effective_grant(&narrowed, &baseline).allows_queue_consumer("jobs"));

        // A token the manifest does not declare, or a declared binding in a
        // different case, is refused rather than granted.
        for (token, kind) in [
            (queue_producer_grant("OTHER"), "queue producer"),
            (queue_producer_grant("notify"), "queue producer"),
            (queue_consumer_grant("other"), "queue consumer"),
        ] {
            let mut widened = baseline.clone();
            widened.bindings.insert(token.clone());
            let err = validate_approved_grant(&widened, &baseline)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(&format!("grant {kind} `{token}` is not declared")),
                "{token}: {err}"
            );
        }
    }

    #[test]
    fn model_task_grants_follow_the_manifest() {
        let calls = |tables: &str| {
            PluginManifest::parse(&format!(
                r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
{tables}
"#
            ))
            .unwrap()
        };
        let task = bookclerk_plugin_sdk::AiTask::TextEmbeddings;
        assert_eq!(ai_task_grant(task), "ai:textEmbeddings");

        let baseline = consent_request_alias(&calls("[ai]\ncalls = [\"textEmbeddings\"]\n"));
        assert!(baseline.bindings.contains("ai:textEmbeddings"));
        let approved = validate_approved_grant(&baseline, &baseline).expect("declared token");
        assert!(effective_grant(&approved, &baseline).allows_ai_task(task));
        let summary = consent_summary(&approved).join("\n");
        assert!(
            summary.contains(
                "Can run the library's models on text or audio it chooses (textEmbeddings)"
            ),
            "{summary}"
        );

        // Narrowing drops the token; the task is then not granted.
        let mut narrowed = baseline.clone();
        narrowed.bindings.remove("ai:textEmbeddings");
        let narrowed = validate_approved_grant(&narrowed, &baseline).expect("narrow");
        assert!(!effective_grant(&narrowed, &baseline).allows_ai_task(task));

        // A plugin that declares no task cannot be granted one.
        let plain = consent_request_alias(&calls(""));
        assert!(!plain.allows_ai_task(task));
        let mut widened = plain.clone();
        widened.bindings.insert(ai_task_grant(task));
        let err = validate_approved_grant(&widened, &plain)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("grant model task `ai:textEmbeddings` is not declared"),
            "{err}"
        );
    }

    #[test]
    fn observability_grants_follow_the_manifest() {
        use bookclerk_plugin_manifest::ObservabilitySignalKind;
        let parse = |entrypoints: &str, tables: &str| {
            PluginManifest::parse(&format!(
                r#"
api_version = 3
id = "otlp"
runtime = "workerd"
entrypoints = [{entrypoints}]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"

[capabilities.network]
mode = "deny"
{tables}
"#
            ))
            .unwrap()
        };
        assert_eq!(
            observability_grant(ObservabilitySignalKind::Traces),
            "observability:traces"
        );
        let baseline = consent_request_alias(&parse(
            "\"observabilityDestination\"",
            "[observability]\nsignals = [\"logs\", \"traces\"]\n",
        ));
        assert!(baseline.bindings.contains("observability:logs"));
        let approved = validate_approved_grant(&baseline, &baseline).expect("declared signals");
        let effective = effective_grant(&approved, &baseline);
        assert!(effective.allows_observability(ObservabilitySignalKind::Logs));
        assert!(effective.allows_observability(ObservabilitySignalKind::Traces));
        assert!(!effective.allows_observability(ObservabilitySignalKind::Metrics));
        let summary = consent_summary(&approved).join("\n");
        assert!(
            summary.contains("Receives the library's logs, traces after redaction"),
            "{summary}"
        );

        // A store's raw custom metric points read as such, not as a wire name.
        let mut points = approved.clone();
        points
            .bindings
            .insert(observability_grant(ObservabilitySignalKind::DataPoints));
        let summary = consent_summary(&points).join("\n");
        assert!(
            summary.contains(
                "Receives the library's plugins' custom metric points, logs, traces after redaction"
            ),
            "{summary}"
        );
        let mut tail = approved.clone();
        tail.bindings
            .insert(observability_grant(ObservabilitySignalKind::Tail));
        let summary = consent_summary(&tail).join("\n");
        assert!(
            summary.contains(
                "Receives the library's logs, finished requests, jobs and plugin calls with \
                 their logs (tail), traces after redaction"
            ),
            "{summary}"
        );

        // Narrowing drops a signal; it is then not granted.
        let mut narrowed = baseline.clone();
        narrowed.bindings.remove("observability:traces");
        let narrowed = validate_approved_grant(&narrowed, &baseline).expect("narrow");
        assert!(!effective_grant(&narrowed, &baseline)
            .allows_observability(ObservabilitySignalKind::Traces));

        // A plugin that declares no signal cannot be granted one.
        let plain = consent_request_alias(&parse("\"cli\"", ""));
        let mut widened = plain.clone();
        widened
            .bindings
            .insert(observability_grant(ObservabilitySignalKind::Metrics));
        let err = validate_approved_grant(&widened, &plain)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("grant observability signal `observability:metrics` is not declared"),
            "{err}"
        );
    }

    #[test]
    fn media_hosts_are_asked_for_and_may_be_refused() {
        let parse = |tables: &str| {
            PluginManifest::parse(&format!(
                r#"
api_version = 3
id = "catalog"
runtime = "native"
command = "./catalog"
entrypoints = ["storage"]
[capabilities.network]
mode = "deny"
{tables}
"#
            ))
            .unwrap()
        };
        let baseline = consent_request_alias(&parse(
            "[capabilities.media_hosts]\nhosts = [\"*.CDN.example\", \"img.example\"]\n\
             reason = \"Its covers.\"",
        ));
        assert!(baseline.bindings.contains("media_host:*.cdn.example"));
        let approved = validate_approved_grant(&baseline, &baseline).expect("declared");
        assert_eq!(
            granted_media_hosts(&approved),
            ["*.cdn.example", "img.example"]
        );
        // The plugin itself gains no reach.
        assert!(!approved.egress_policy().allows_fetch("img.example", 443));
        let summary = consent_summary(&approved).join("\n");
        assert!(
            summary.contains("*.cdn.example, img.example (plugin's reason: Its covers.)"),
            "{summary}"
        );

        let mut narrowed = baseline.clone();
        narrowed.bindings.remove("media_host:img.example");
        let narrowed = validate_approved_grant(&narrowed, &baseline).expect("narrow");
        assert_eq!(
            granted_media_hosts(&effective_grant(&narrowed, &baseline)),
            ["*.cdn.example"]
        );
        // A grant from before the manifest listed hosts approves none, and
        // nobody can approve a host the manifest does not list.
        let before = consent_request_alias(&parse(""));
        assert!(granted_media_hosts(&effective_grant(&before, &baseline)).is_empty());
        let mut widened = before.clone();
        widened.bindings.insert(media_host_grant("img.example"));
        assert!(validate_approved_grant(&widened, &before).is_err());
    }

    #[test]
    fn a_graphics_card_is_asked_for_and_may_be_refused() {
        let parse = |tables: &str| {
            PluginManifest::parse(&format!(
                r#"
api_version = 3
id = "listener"
runtime = "native"
command = "./listener"
entrypoints = ["storage"]
[capabilities.network]
mode = "deny"
{tables}
"#
            ))
            .unwrap()
        };
        let asks = parse("[capabilities.gpu]\nreason = \" Faster transcripts. \"");
        let requested = consent_request_alias(&asks);
        assert!(requested.bindings.contains(GPU_BINDING));
        assert_eq!(requested.gpu_reason.as_deref(), Some("Faster transcripts."));
        let approved = validate_approved_grant(&requested, &requested).expect("declared");
        assert!(grant_has_gpu(&approved));
        let summary = consent_summary(&approved).join("\n");
        assert!(
            summary.contains(
                "Computes on this computer's graphics card, which opens its driver to the \
                 plugin (plugin's reason: Faster transcripts.)"
            ),
            "{summary}"
        );

        // The operator may leave the card out, and a grant from before the
        // manifest asked holds none.
        let mut refused = requested.clone();
        refused.bindings.remove(GPU_BINDING);
        let refused = validate_approved_grant(&refused, &requested).expect("narrow");
        assert!(!grant_has_gpu(&effective_grant(&refused, &requested)));
        assert!(!consent_summary(&refused)
            .join("\n")
            .contains("graphics card"));
        let plain = parse("");
        let before = consent_request_alias(&plain);
        assert_eq!(before.gpu_reason, None);
        assert!(!grant_has_gpu(&effective_grant(&before, &requested)));
        // Nobody can approve a card the manifest does not ask for.
        let mut widened = before.clone();
        widened.bindings.insert(GPU_BINDING.to_string());
        assert!(validate_approved_grant(&widened, &before).is_err());

        // A plugin that is not Bookclerk's own gets the card only with the
        // approval, and never without asking.
        let root = tempfile::tempdir().expect("tempdir");
        let discovered = |manifest: PluginManifest| {
            crate::DiscoveredPlugin::for_test(
                manifest,
                root.path().to_path_buf(),
                root.path().join("listener"),
            )
        };
        let asking = discovered(asks);
        assert!(!gpu_allowed(&asking, None));
        assert!(!gpu_allowed(&asking, Some(&refused)));
        assert!(gpu_allowed(&asking, Some(&approved)));
        assert!(!gpu_allowed(&discovered(plain), Some(&approved)));
    }

    #[test]
    fn host_value_grants_follow_the_manifest_and_show_their_reasons() {
        let parse = |tables: &str| {
            PluginManifest::parse(&format!(
                r#"
api_version = 3
id = "s3"
runtime = "native"
command = "./s3"
entrypoints = ["storage"]
[capabilities.network]
mode = "deny"
{tables}
"#
            ))
            .unwrap()
        };
        let m = parse(
            "[capabilities.host_env]\nnames = [\"AWS_PROFILE\"]\nreason = \"AWS chain.\"\n\
             [capabilities.host_files]\npaths = [\"~/.aws\"]\nreason = \"Shared credentials.\"",
        );
        let baseline = consent_request_alias(&m);
        assert!(baseline.bindings.contains("host_env:AWS_PROFILE"));
        assert!(baseline.bindings.contains("host_file:~/.aws"));
        let approved = validate_approved_grant(&baseline, &baseline).expect("declared");
        assert_eq!(granted_host_env(&approved), vec!["AWS_PROFILE".to_string()]);
        assert_eq!(granted_host_files(&approved), vec!["~/.aws".to_string()]);
        let summary = consent_summary(&approved).join("\n");
        assert!(
            summary.contains(
                "`BOOKCLERK_PLUGIN_S3__<NAME>`: AWS_PROFILE (plugin's reason: AWS chain.)"
            ),
            "{summary}"
        );
        assert!(
            summary.contains("(read-only): ~/.aws (plugin's reason: Shared credentials.)"),
            "{summary}"
        );
        // Clearing a value narrows the grant.
        let mut narrowed = baseline.clone();
        narrowed.bindings.remove("host_file:~/.aws");
        let narrowed = validate_approved_grant(&narrowed, &baseline).expect("narrow");
        assert!(granted_host_files(&effective_grant(&narrowed, &baseline)).is_empty());
        // An operator cannot approve a value the manifest does not ask for.
        let mut widened = baseline.clone();
        widened
            .bindings
            .insert(host_env_grant("AWS_SECRET_ACCESS_KEY"));
        let err = validate_approved_grant(&widened, &baseline)
            .unwrap_err()
            .to_string();
        assert!(err.contains("host variable"), "{err}");
        let mut widened = baseline.clone();
        widened.bindings.insert(host_file_grant("~/.ssh"));
        let err = validate_approved_grant(&widened, &baseline)
            .unwrap_err()
            .to_string();
        assert!(err.contains("host file"), "{err}");
    }

    #[test]
    fn queue_grants_follow_the_manifest_and_describe_cannot_widen_them() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[[queues.producers]]
queue = "notify"
binding = "NOTIFY"

[[queues.consumers]]
queue = "jobs"
max_retries = 2
"#,
        )
        .unwrap();
        assert_eq!(queue_producer_grant("NOTIFY"), "queue:NOTIFY");
        assert_eq!(queue_consumer_grant("jobs"), "queue_consumer:jobs");

        let grant = consent_request_alias(&manifest);
        assert!(
            grant.bindings.contains("queue:NOTIFY"),
            "{:?}",
            grant.bindings
        );
        assert!(
            grant.bindings.contains("queue_consumer:jobs"),
            "{:?}",
            grant.bindings
        );
        assert!(grant.allows_queue_producer("NOTIFY"));
        assert!(grant.allows_queue_consumer("jobs"));
        assert!(!grant.allows_queue_consumer("notify"));
        assert!(!grant.allows_queue_producer("JOBS"));
        assert_eq!(granted_queue_consumers(&grant), vec!["jobs".to_string()]);
        assert_eq!(
            grant_binding_for_described(&manifest, "NOTIFY"),
            None,
            "queue producer env names are checked through queue_producers"
        );

        let described = manifest.capabilities();
        assert_eq!(described.queue_consumers, vec!["jobs".to_string()]);
        assert_eq!(described.queue_producers, vec!["notify".to_string()]);
        validate_described_capabilities(&manifest, &grant, &described, PortalAuthMode::Unspecified)
            .unwrap();

        let mut widened_consumer = described.clone();
        widened_consumer.queue_consumers.push("other".into());
        let err = validate_described_capabilities(
            &manifest,
            &grant,
            &widened_consumer,
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("consumes queue `other` not declared"), "{err}");

        let mut widened_producer = described.clone();
        widened_producer.queue_producers.push("other".into());
        let err = validate_described_capabilities(
            &manifest,
            &grant,
            &widened_producer,
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("sends to queue `other` not declared"), "{err}");

        // A grant recorded before the queue rows were added does not cover
        // them: the pending structural delta carries the tokens and describe()
        // cannot claim either side until the operator approves.
        let mut narrowed = grant.clone();
        narrowed.bindings.retain(|b| {
            !b.starts_with(QUEUE_PRODUCER_BINDING_PREFIX)
                && !b.starts_with(QUEUE_CONSUMER_BINDING_PREFIX)
        });
        assert!(grant_covers(&narrowed, &grant));
        let pending = pending_structural(&narrowed, &grant);
        assert!(
            pending.bindings.contains("queue:NOTIFY"),
            "{:?}",
            pending.bindings
        );
        assert!(
            pending.bindings.contains("queue_consumer:jobs"),
            "{:?}",
            pending.bindings
        );
        let err = validate_described_capabilities(
            &manifest,
            &narrowed,
            &described,
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("queue_consumer:jobs"), "{err}");
    }

    #[test]
    fn validate_describe_rejects_ungranted_host_binding() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

[vars]

[secrets]
"#,
        )
        .unwrap();
        let requested = consent_request_alias(&manifest);
        assert!(grant_has_binding(&requested, "config"));
        assert!(grant_has_binding(&requested, "secrets"));
        let mut granted_a = requested.clone();
        granted_a.bindings.remove("secrets");
        let described_a = PluginCapabilities {
            entrypoints: vec![bookclerk_plugin_abi::Entrypoint::Cli],
            bindings: vec!["CONFIG".into()],
            ..PluginCapabilities::default()
        };
        validate_described_capabilities(
            &manifest,
            &granted_a,
            &described_a,
            PortalAuthMode::Unspecified,
        )
        .expect("describe of granted config only must succeed");
        let err = validate_described_capabilities(
            &manifest,
            &granted_a,
            &manifest.capabilities(),
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("grant lacks binding `secrets`"),
            "describe of ungranted secrets must fail: {err}"
        );
    }

    #[test]
    fn python_outbound_consent_includes_pyodide_hosts() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "echo_workerd_python"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
compatibility_flags = ["python_workers", "disable_python_external_sdk"]
main_module = "plugin.py"

[[modules]]
name = "plugin.py"
path = "plugin.py"
type = "python"

[capabilities.network]
mode = "outbound"
domains = ["api.example.com"]

[vars]
"#,
        )
        .unwrap();
        let grant = consent_request_alias(&manifest);
        assert!(grant.domains.contains("api.example.com"));
        for host in bookclerk_plugin_manifest::PYODIDE_EGRESS_HOSTS {
            assert!(
                grant.domains.iter().any(|d| d == *host),
                "missing Pyodide host {host} in {:?}",
                grant.domains
            );
        }
        let summary = consent_summary(&grant);
        assert!(
            summary.iter().any(|l| l.contains("Python runtime hosts")),
            "{summary:?}"
        );
        assert_eq!(grant.cpu_ms, Some(WorkerdLimits::DEFAULT_CPU_MS));
        assert_eq!(grant.subrequests, Some(WorkerdLimits::DEFAULT_SUBREQUESTS));
        assert!(
            summary.iter().any(|l| l.contains("Workerd CPU limit")),
            "{summary:?}"
        );
        assert!(
            summary
                .iter()
                .any(|l| l.contains("Workerd subrequest limit")),
            "{summary:?}"
        );
        // Narrow stored grant for the same plugin id remains usable.
        let mut narrow = sample_grant(&["api.example.com"], &["config"], &["python_workers"]);
        narrow.plugin_id = grant.plugin_id.clone();
        narrow.entrypoints = grant.entrypoints.clone();
        assert!(grant_covers(&narrow, &grant));
        assert!(grant_within_ceiling(&narrow, &grant));
    }

    #[test]
    fn workerd_grant_env_keys_match_launcher_contract() {
        // Keep in lockstep with bookclerk_workerd::grant constants (stringly
        // coupled across crates; no shared dep either direction).
        assert_eq!(
            WORKERD_GRANT_NETWORK_MODE_ENV,
            "BOOKCLERK_WORKERD_GRANT_NETWORK_MODE"
        );
        assert_eq!(WORKERD_GRANT_DOMAINS_ENV, "BOOKCLERK_WORKERD_GRANT_DOMAINS");
        assert_eq!(WORKERD_GRANT_CPU_MS_ENV, "BOOKCLERK_WORKERD_GRANT_CPU_MS");
        assert_eq!(
            WORKERD_GRANT_SUBREQUESTS_ENV,
            "BOOKCLERK_WORKERD_GRANT_SUBREQUESTS"
        );
    }

    #[test]
    fn cpu_ms_and_subrequests_round_trip_on_grant() {
        let mut grant = sample_grant(&[], &[], &[]);
        grant.cpu_ms = Some(12_000);
        grant.subrequests = Some(75);
        let encoded = serde_json::to_string(&grant).unwrap();
        assert!(encoded.contains("cpuMs"));
        assert!(encoded.contains("subrequests"));
        let decoded: PluginGrant = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.cpu_ms, Some(12_000));
        assert_eq!(decoded.subrequests, Some(75));
    }

    #[test]
    fn explicit_empty_consumers_and_jobs_stay_empty() {
        let mut approved = sample_grant(&[], &["config"], &[]);
        approved.schema_version = GRANT_SCHEMA_VERSION;
        approved.scopes.clear();
        approved.jobs.clear();
        let mut baseline = approved.clone();
        baseline.scopes.insert(scope("library.downloads:read"));
        baseline.jobs.insert("stream_copy".into());
        let grant = validate_approved_grant(&approved, &baseline).unwrap();
        assert!(grant.scopes.is_empty());
        assert!(grant.jobs.is_empty());
        assert_eq!(grant.schema_version, GRANT_SCHEMA_VERSION);
        let effective = effective_grant(&grant, &baseline);
        assert!(effective.scopes.is_empty());
        assert!(effective.jobs.is_empty());
    }

    #[test]
    fn legacy_empty_structural_sets_do_not_inherit_manifest() {
        let mut existing = sample_grant(&[], &["config"], &[]);
        existing.schema_version = 0;
        existing.scopes.clear();
        existing.jobs.clear();
        existing.entrypoints.clear();
        existing.bindings.clear();
        let mut requested = existing.clone();
        requested.schema_version = GRANT_SCHEMA_VERSION;
        requested.entrypoints.insert("storefront".into());
        requested.bindings.insert("secrets".into());
        requested.scopes.insert(scope("library.downloads:read"));
        requested.jobs.insert("stream_copy".into());
        let effective = effective_grant(&existing, &requested);
        assert!(effective.entrypoints.is_empty());
        assert!(effective.scopes.is_empty());
        assert!(effective.jobs.is_empty());
        assert!(effective.bindings.is_empty());
        let pending = pending_structural(&existing, &requested);
        assert!(pending.entrypoints.contains("storefront"));
        assert_eq!(pending.scopes.len(), 1);
        assert!(pending.jobs.contains("stream_copy"));
        assert!(pending.bindings.contains("secrets"));
    }

    #[test]
    fn effective_grant_does_not_auto_widen_unset_budgets() {
        let mut existing = sample_grant(&[], &["config"], &[]);
        existing.cpu_ms = None;
        existing.disk_mib = Some(64);
        let mut requested = existing.clone();
        requested.cpu_ms = Some(60_000);
        requested.disk_mib = Some(512);
        let effective = effective_grant(&existing, &requested);
        assert_eq!(effective.cpu_ms, None);
        assert_eq!(effective.disk_mib, Some(effective_disk_mib(Some(64))));
    }

    #[test]
    fn manifest_ab_grant_a_is_effective_a_only() {
        let mut existing = sample_grant(&[], &["config"], &[]);
        existing.entrypoints = ["cli".into()].into_iter().collect();
        let mut requested = existing.clone();
        requested.entrypoints = ["cli".into(), "storefront".into()].into_iter().collect();
        requested.scopes.insert(scope("library.downloads:read"));
        let effective = effective_grant(&existing, &requested);
        assert_eq!(
            effective.entrypoints,
            ["cli".to_string()].into_iter().collect()
        );
        assert!(effective.scopes.is_empty());
        let pending = pending_structural(&existing, &requested);
        assert!(pending.entrypoints.contains("storefront"));
        assert_eq!(pending.scopes.len(), 1);

        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["cli", "storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[capabilities.network]
mode = "deny"
"#,
        )
        .unwrap();
        let described_ok = PluginCapabilities {
            entrypoints: vec![bookclerk_plugin_abi::Entrypoint::Cli],
            ..PluginCapabilities::default()
        };
        validate_described_capabilities(
            &manifest,
            &effective,
            &described_ok,
            PortalAuthMode::Unspecified,
        )
        .unwrap();
        let described_extra = PluginCapabilities {
            entrypoints: vec![
                bookclerk_plugin_abi::Entrypoint::Cli,
                bookclerk_plugin_abi::Entrypoint::Storefront,
            ],
            ..PluginCapabilities::default()
        };
        let err = validate_described_capabilities(
            &manifest,
            &effective,
            &described_extra,
            PortalAuthMode::Unspecified,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("storefront"), "{err}");
    }

    #[test]
    fn omitted_schema_version_json_is_legacy() {
        let json = r#"{
            "pluginId":"demo",
            "networkMode":"deny",
            "domains":[],
            "bindings":["config"],
            "compatibilityFlags":[],
            "approvedAt":"2026-01-01T00:00:00Z"
        }"#;
        let grant: PluginGrant = serde_json::from_str(json).unwrap();
        assert_eq!(grant.schema_version, 0);
    }

    #[test]
    fn windows_outer_job_adds_supervisors_without_changing_payload_overhead() {
        assert_eq!(GuestRuntimeKind::NativeBehindWorkerd.process_overhead(), 3);
        assert_eq!(WINDOWS_SESSION_PROCESS_BASELINE, 5);
        // extras 0, 1, and the default of 2. The absolute max clamps 5+62.
        assert_eq!(windows_session_active_processes(0), 5);
        assert_eq!(windows_session_active_processes(1), 6);
        assert_eq!(
            windows_session_active_processes(PLUGIN_JAIL_EXTRA_PROCESSES_DEFAULT),
            7
        );
        assert_eq!(
            windows_session_active_processes(PLUGIN_JAIL_EXTRA_PROCESSES_MAX),
            PLUGIN_JAIL_ACTIVE_PROCESSES_MAX
        );
        assert_eq!(
            active_processes_for(GuestRuntimeKind::NativeDirect, 0),
            1,
            "guest inner cap is the guest plus extras, not the outer baseline"
        );
        assert_eq!(
            active_processes_for(
                GuestRuntimeKind::Workerd,
                PLUGIN_JAIL_EXTRA_PROCESSES_DEFAULT
            ),
            4
        );
    }

    #[test]
    fn described_config_options_follow_manifest_settings() {
        let manifest = PluginManifest::parse(
            r#"
api_version = 3
id = "demo"
runtime = "native"
command = "./demo"
entrypoints = ["storefront"]
media = { works = ["book"], lists = ["audio"], fetches = ["audio"] }

[vars]

[[settings]]
key = "bitrate"
type = "enum"
values = [{ id = "high" }, { id = "normal" }]
default = "high"

[[settings]]
key = "base_url"
type = "string"

[capabilities.network]
mode = "deny"
"#,
        )
        .unwrap();
        // Empty defers to the manifest.
        validate_described_config_options(&manifest, &[]).unwrap();
        // The manifest projection itself is accepted, labels aside.
        let mut same = manifest.config_options();
        same[0].label = "Quality".into();
        validate_described_config_options(&manifest, &same).unwrap();
        // Widening a value set, adding a key, or omitting a key is rejected.
        let mut widened = manifest.config_options();
        widened[0]
            .values
            .push(bookclerk_plugin_abi::ConfigOptionValue {
                id: "ultra".into(),
                label: String::new(),
            });
        assert!(validate_described_config_options(&manifest, &widened).is_err());
        let mut extra = manifest.config_options();
        extra.push(bookclerk_plugin_abi::ConfigOption {
            key: "password".into(),
            label: String::new(),
            values: Vec::new(),
        });
        assert!(validate_described_config_options(&manifest, &extra).is_err());
        let narrowed = vec![manifest.config_options().remove(0)];
        assert!(validate_described_config_options(&manifest, &narrowed).is_err());
    }
}
