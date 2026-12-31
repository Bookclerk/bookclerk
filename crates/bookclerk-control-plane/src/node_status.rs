//! Node heartbeats: capacity, budget, accounting, and availability.
//!
//! Nodes never talk to each other; each daemon writes its own row here every
//! [`NODE_HEARTBEAT_INTERVAL`] and the scheduler reads every row from the
//! shared database. A row carries:
//!
//! - **capacity** the node detects now: CPU cores and memory, the tighter of
//!   the machine and the daemon's cgroup;
//! - **budget**: the share of that capacity an operator lets the scheduler
//!   commit (`node.runtime`: `cpu_budget_percent`, `memory_budget_percent`,
//!   `schedulable`);
//! - **reservations**: the sum of the CPU and memory ceilings of the guests
//!   running on the node, the same numbers the jail enforces, so the budget is
//!   accounted against what the node has promised, not a guess;
//! - **measured use**: CPU busy and memory available on the machine (or the
//!   CPU-limited cgroup), so a desktop busy with other work reads as busy;
//! - **availability**: a decaying online fraction in parts per million (about
//!   a day's memory), so a
//!   desktop that is often off ranks below an always-on VPS with the same
//!   free capacity.
//!
//! A node is live while its last heartbeat is younger than three intervals.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::deployments::{
    list_deployments_for_instance, list_deployments_for_node, DeploymentStatus,
};
use super::instances::PluginInstanceId;
use crate::entities::{node_status, plugin_deployment_observations};
use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;
use crate::LiveTopic;

/// How often a daemon heartbeats.
///
/// Thirty seconds, so a node is seen as gone 90 s
/// ([`NODE_LIVE_INTERVALS`] intervals) after its last beat. Each beat is a
/// handful of database requests on every node, so the interval is a large
/// share of what an idle install asks of its database.
pub const NODE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

/// A node whose last heartbeat is older than this many intervals is not live.
pub const NODE_LIVE_INTERVALS: i64 = 3;

/// Time constant of the availability average (about a day).
pub const AVAILABILITY_TAU: Duration = Duration::from_secs(24 * 3600);

/// Memory a guest is assumed to need when no ceiling is known (the grant
/// default).
pub const DEFAULT_GUEST_MEMORY_BYTES: i64 = 512 * 1024 * 1024;

/// CPU a guest is assumed to need when no ceiling is known (the grant
/// default, 80% of a core).
pub const DEFAULT_GUEST_CPU_MILLICORES: i64 = 800;

/// CPU and memory one guest may use at most: its grant's ceilings after the
/// node's `[plugins.jail]` limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, utoipa::ToSchema)]
pub struct GuestReservation {
    /// Memory ceiling in bytes.
    #[schema(example = 1_073_741_824)]
    pub memory_bytes: i64,
    /// CPU ceiling in millicores.
    #[schema(example = 1600)]
    pub cpu_millicores: i64,
}

impl GuestReservation {
    /// The grant defaults, used when nothing better is known.
    #[must_use]
    pub fn default_guest() -> Self {
        Self {
            memory_bytes: DEFAULT_GUEST_MEMORY_BYTES,
            cpu_millicores: DEFAULT_GUEST_CPU_MILLICORES,
        }
    }

    /// Component-wise sum.
    #[must_use]
    pub fn plus(self, other: Self) -> Self {
        Self {
            memory_bytes: self.memory_bytes.saturating_add(other.memory_bytes),
            cpu_millicores: self.cpu_millicores.saturating_add(other.cpu_millicores),
        }
    }

    /// Component-wise maximum.
    #[must_use]
    pub fn max(self, other: Self) -> Self {
        Self {
            memory_bytes: self.memory_bytes.max(other.memory_bytes),
            cpu_millicores: self.cpu_millicores.max(other.cpu_millicores),
        }
    }
}

/// What a node's image caches hold, as its daemon reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheUsage {
    /// Bytes the caches hold now.
    pub bytes: i64,
    /// Bytes they may hold: the library's `cache.budget_bytes` or the
    /// node's override.
    pub budget_bytes: i64,
    /// When the last eviction sweep finished, in Unix milliseconds; `None`
    /// before the first since the daemon started.
    pub swept_ms: Option<i64>,
}

/// The part of a branch's own budget it gives one library: the branch's
/// `node.runtime` budget, cut to that library's share of its machine.
///
/// A library's budget for the node is applied to the physical share the
/// branch reports, so without this a library whose percentage is higher
/// than the branch's own would plan more than the branch budgeted.
/// [`record_node_heartbeat`] records the smaller of the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetShare {
    /// CPU, in millicores.
    pub cpu_millicores: i64,
    /// Memory, in bytes; `None` when the branch could not measure memory.
    pub memory_bytes: Option<i64>,
}

/// One heartbeat's measurements, before budget and accounting are applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeHeartbeat {
    /// Daemon process incarnation.
    pub incarnation: String,
    /// RFC 3339 time the daemon started.
    pub started_at: String,
    /// Promised heartbeat interval.
    pub interval: Duration,
    /// Detected CPU capacity in millicores.
    pub cpu_millicores: i64,
    /// Detected memory in bytes.
    pub memory_bytes: Option<i64>,
    /// Measured CPU in use, in millicores.
    pub cpu_used_millicores: Option<i64>,
    /// Measured memory available to new work.
    pub memory_available_bytes: Option<i64>,
    /// Free bytes on the files directory's filesystem.
    pub files_dir_free_bytes: Option<i64>,
    /// The image caches' use; `None` from a node that keeps none (a
    /// branch).
    pub cache: Option<CacheUsage>,
    /// The address other installs reach the node at, as a branch reports it
    /// (already parsed into a [`bookclerk_node_proto::BranchOrigin`] by the
    /// node API); `None` for a branch without one (a local branch) and for
    /// a shared node, which reports none.
    pub public_origin: Option<String>,
    /// The budget a branch gives this library ([`BudgetShare`]); `None`
    /// from the library's own nodes and from a branch that reports none,
    /// whose budget is then the library's alone.
    pub budget_share: Option<BudgetShare>,
    /// The graphics cards the host found for plugin jails, by name; `None`
    /// from a node with none it could give a plugin, and from a branch.
    pub gpu_model: Option<String>,
}

/// A node's latest heartbeat with budget, accounting, and availability.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct NodeStatus {
    /// Reporting node.
    #[schema(example = "node-7f3a9c")]
    pub node_id: String,
    /// Daemon process incarnation.
    #[schema(example = "01J9Q0Z5C7M8N3P4R6S8T9V0W1")]
    pub incarnation: String,
    /// RFC 3339 daemon start.
    #[schema(example = "2026-10-28T06:00:00Z")]
    pub started_at: String,
    /// RFC 3339 heartbeat time.
    #[schema(example = "2026-10-28T19:07:00Z")]
    pub heartbeat_at: String,
    /// Heartbeat time in Unix milliseconds.
    #[schema(example = 1_793_214_420_000_i64)]
    pub heartbeat_ms: i64,
    /// Promised interval in milliseconds.
    #[schema(example = 15_000)]
    pub interval_ms: i64,
    /// Detected CPU capacity in millicores.
    #[schema(example = 8000)]
    pub cpu_millicores: i64,
    /// Detected memory in bytes.
    #[schema(example = 16_777_216_000_i64)]
    pub memory_bytes: Option<i64>,
    /// CPU the scheduler may commit, in millicores.
    #[schema(example = 6400)]
    pub cpu_budget_millicores: i64,
    /// Memory the scheduler may commit, in bytes.
    #[schema(example = 12_582_912_000_i64)]
    pub memory_budget_bytes: Option<i64>,
    /// False when an operator drained the node.
    #[schema(example = true)]
    pub schedulable: bool,
    /// Measured CPU in use, in millicores.
    #[schema(example = 350)]
    pub cpu_used_millicores: Option<i64>,
    /// Measured memory available, in bytes.
    #[schema(example = 9_663_676_416_i64)]
    pub memory_available_bytes: Option<i64>,
    /// Free bytes on the files directory's filesystem.
    #[schema(example = 214_748_364_800_i64)]
    pub files_dir_free_bytes: Option<i64>,
    /// Ceilings of the guests running here.
    pub reserved: GuestReservation,
    /// Guests running here.
    #[schema(example = 2)]
    pub running_guests: i64,
    /// Recent online fraction in parts per million.
    #[schema(example = 998_500)]
    pub availability_ppm: i64,
    /// Unix milliseconds the current online stretch began.
    #[schema(example = 1_793_167_200_000_i64)]
    pub online_since_ms: i64,
    /// Bytes the node's image caches hold; `None` from a node that keeps
    /// none.
    #[schema(example = 734_003_200_i64)]
    pub cache_bytes: Option<i64>,
    /// Bytes the node's image caches may hold.
    #[schema(example = 1_073_741_824_i64)]
    pub cache_budget_bytes: Option<i64>,
    /// When the node's last cache sweep finished, in Unix milliseconds.
    #[schema(example = 1_793_212_800_000_i64)]
    pub cache_swept_ms: Option<i64>,
    /// The address other installs reach this branch at, as it last
    /// reported it; `null` for a local branch and for a shared node. A
    /// branch with one is a remote branch of this library.
    #[schema(example = "https://branch.example")]
    pub public_origin: Option<String>,
    /// The graphics cards the node found for plugin jails, by name; `null`
    /// when it has none it could give a plugin, and always for a branch
    /// of another library, which reports no card to the library it joined
    /// even when it has one.
    #[schema(example = "NVIDIA GeForce RTX 4060")]
    pub gpu_model: Option<String>,
    /// True when the node has such a card and its `gpu` switch is on, so a
    /// plugin that is allowed a card gets it there.
    #[schema(example = true)]
    pub gpu_offered: bool,
}

impl NodeStatus {
    /// True while the last heartbeat is younger than
    /// [`NODE_LIVE_INTERVALS`] intervals.
    #[must_use]
    pub fn is_live(&self, now_ms: i64) -> bool {
        let window = self
            .interval_ms
            .max(1_000)
            .saturating_mul(NODE_LIVE_INTERVALS);
        now_ms.saturating_sub(self.heartbeat_ms) <= window
    }

    /// CPU still uncommitted under the budget, in millicores. Measured use
    /// counts when it is higher than the reservations (work outside
    /// Bookclerk on a shared machine).
    #[must_use]
    pub fn cpu_headroom_millicores(&self) -> i64 {
        let committed = self
            .reserved
            .cpu_millicores
            .max(self.cpu_used_millicores.unwrap_or(0));
        self.cpu_budget_millicores.saturating_sub(committed)
    }

    /// Memory still uncommitted under the budget and actually available on
    /// the machine; empty when the node could not detect its memory.
    #[must_use]
    pub fn memory_headroom_bytes(&self) -> Option<i64> {
        let budget = self.memory_budget_bytes?;
        let accounted = budget.saturating_sub(self.reserved.memory_bytes);
        Some(match self.memory_available_bytes {
            Some(available) => accounted.min(available),
            None => accounted,
        })
    }
}

/// Samples capacity and measured use for heartbeats. Keeps the previous CPU
/// counters so each sample reports utilization since the last one.
#[derive(Debug)]
pub struct NodeSampler {
    /// Directory whose filesystem free space is reported.
    files_dir: PathBuf,
    /// The daemon's cgroup, when it runs in one.
    cgroup_dir: Option<PathBuf>,
    /// Previous CPU counters and when they were read.
    last_cpu: Option<(bookclerk_sandbox::CpuTimes, Instant)>,
    /// Daemon incarnation.
    incarnation: String,
    /// RFC 3339 daemon start.
    started_at: String,
}

impl NodeSampler {
    /// A sampler for this process.
    #[must_use]
    pub fn new(files_dir: &Path) -> Self {
        Self::with_cgroup(files_dir, bookclerk_sandbox::process_cgroup_dir())
    }

    /// A sampler reading cgroup files from `cgroup_dir` (tests point it at
    /// fake controller files).
    #[must_use]
    pub fn with_cgroup(files_dir: &Path, cgroup_dir: Option<PathBuf>) -> Self {
        Self {
            files_dir: files_dir.to_path_buf(),
            cgroup_dir,
            last_cpu: None,
            incarnation: super::current_process_incarnation().to_string(),
            started_at: Utc::now().to_rfc3339(),
        }
    }

    /// Reads capacity and use now. The first sample has no CPU use yet.
    /// Blocking: small `/proc`, cgroup, and `statvfs` reads.
    pub fn sample(&mut self) -> NodeHeartbeat {
        let cgroup = self
            .cgroup_dir
            .as_deref()
            .map(bookclerk_sandbox::read_cgroup_sample)
            .unwrap_or_default();
        let system = bookclerk_sandbox::read_system_memory();
        let logical = bookclerk_sandbox::logical_cpu_count().unwrap_or(1).max(1);
        let mut cpu_millicores = logical.saturating_mul(1000);
        if let (Some(quota), Some(period)) = (cgroup.cpu_max_quota_us, cgroup.cpu_max_period_us) {
            if let Some(quota_millis) = quota.saturating_mul(1000).checked_div(period) {
                let quota_millis = i64::try_from(quota_millis).unwrap_or(i64::MAX);
                cpu_millicores = cpu_millicores.min(quota_millis.max(1));
            }
        }
        let fit = |v: u64| i64::try_from(v).ok();
        let memory_bytes = match (system.total_bytes, cgroup.memory_max_bytes) {
            (Some(total), Some(max)) => fit(total.min(max)),
            (Some(total), None) => fit(total),
            (None, Some(max)) => fit(max),
            (None, None) => None,
        };
        let cgroup_available = cgroup
            .memory_max_bytes
            .zip(cgroup.memory_current_bytes)
            .map(|(max, current)| max.saturating_sub(current));
        let memory_available_bytes = match (system.available_bytes, cgroup_available) {
            (Some(system), Some(cgroup)) => fit(system.min(cgroup)),
            (Some(system), None) => fit(system),
            (None, Some(cgroup)) => fit(cgroup),
            (None, None) => None,
        };
        let now = Instant::now();
        let times = bookclerk_sandbox::read_cpu_times(self.cgroup_dir.as_deref(), &cgroup);
        let cpu_used_millicores = match (self.last_cpu, times) {
            (Some((before, at)), Some(after)) => bookclerk_sandbox::cpu_used_millicores(
                before,
                after,
                u64::try_from(logical.saturating_mul(1000)).unwrap_or(0),
                now.saturating_duration_since(at),
            )
            .and_then(fit)
            .map(|used| used.min(cpu_millicores)),
            _ => None,
        };
        if let Some(times) = times {
            self.last_cpu = Some((times, now));
        }
        NodeHeartbeat {
            incarnation: self.incarnation.clone(),
            started_at: self.started_at.clone(),
            interval: NODE_HEARTBEAT_INTERVAL,
            cpu_millicores,
            memory_bytes,
            cpu_used_millicores,
            memory_available_bytes,
            files_dir_free_bytes: bookclerk_sandbox::filesystem_free_bytes(&self.files_dir)
                .and_then(fit),
            cache: None,
            public_origin: None,
            budget_share: None,
            gpu_model: None,
        }
    }
}

/// Full availability in parts per million.
pub const AVAILABILITY_FULL_PPM: i64 = 1_000_000;

/// Next availability average (parts per million) after `gap_ms` since the
/// previous heartbeat.
///
/// The node counts as online for the whole gap when it is within the live
/// window, else for one interval (it stopped right after the last
/// heartbeat). The average decays with [`AVAILABILITY_TAU`].
#[must_use]
pub fn next_availability(previous_ppm: i64, gap_ms: i64, interval_ms: i64) -> i64 {
    if gap_ms <= 0 {
        return previous_ppm.clamp(0, AVAILABILITY_FULL_PPM);
    }
    let live_window = interval_ms.max(1_000).saturating_mul(NODE_LIVE_INTERVALS);
    let online_ms = if gap_ms <= live_window {
        gap_ms
    } else {
        interval_ms.min(gap_ms)
    };
    #[allow(clippy::cast_precision_loss)]
    let weight = (-(gap_ms as f64) / AVAILABILITY_TAU.as_millis() as f64).exp();
    #[allow(clippy::cast_precision_loss)]
    let online_fraction = online_ms as f64 / gap_ms as f64;
    #[allow(clippy::cast_precision_loss)]
    let next = previous_ppm as f64 * weight
        + AVAILABILITY_FULL_PPM as f64 * online_fraction * (1.0 - weight);
    #[allow(clippy::cast_possible_truncation)]
    let rounded = next.round() as i64;
    rounded.clamp(0, AVAILABILITY_FULL_PPM)
}

/// Records this node's heartbeat: its measurements, its budget from
/// `node.runtime`, the reservations of its running guests, and the updated
/// availability.
///
/// # Errors
///
/// Returns an error when a read or the upsert fails.
pub async fn record_node_heartbeat(
    store: &LibraryStore,
    node_id: &str,
    heartbeat: &NodeHeartbeat,
) -> Result<NodeStatus> {
    let now = Utc::now();
    let now_ms = now.timestamp_millis();
    let interval_ms = i64::try_from(heartbeat.interval.as_millis()).unwrap_or(i64::MAX);
    let runtime = match super::load_node_runtime_cached(store, node_id).await {
        Ok(document) => document.body,
        Err(LibraryError::NotFound(_)) => super::NodeRuntimeSettingsV1::new(),
        Err(err) => return Err(err),
    };
    let (reserved, running_guests) = node_reservations(store, node_id).await?;
    let previous = load_node_status(store, node_id).await?;
    let (availability_ppm, online_since_ms) = match &previous {
        Some(prev) => {
            let gap = now_ms.saturating_sub(prev.heartbeat_ms);
            let continuous = prev.is_live(now_ms);
            (
                next_availability(prev.availability_ppm, gap, prev.interval_ms),
                if continuous {
                    prev.online_since_ms
                } else {
                    now_ms
                },
            )
        }
        None => (AVAILABILITY_FULL_PPM, now_ms),
    };
    let budget = |value: i64, percent: u8| value.saturating_mul(i64::from(percent)) / 100;
    // A branch's own budget for this library bounds the library's.
    let capped = |value: i64, cap: Option<i64>| cap.map_or(value, |cap| value.min(cap.max(0)));
    let status = NodeStatus {
        node_id: node_id.to_string(),
        incarnation: heartbeat.incarnation.clone(),
        started_at: heartbeat.started_at.clone(),
        heartbeat_at: now.to_rfc3339(),
        heartbeat_ms: now_ms,
        interval_ms,
        cpu_millicores: heartbeat.cpu_millicores,
        memory_bytes: heartbeat.memory_bytes,
        cpu_budget_millicores: capped(
            budget(heartbeat.cpu_millicores, runtime.cpu_budget_percent),
            heartbeat.budget_share.map(|share| share.cpu_millicores),
        ),
        memory_budget_bytes: heartbeat.memory_bytes.map(|bytes| {
            capped(
                budget(bytes, runtime.memory_budget_percent),
                heartbeat.budget_share.and_then(|share| share.memory_bytes),
            )
        }),
        schedulable: runtime.schedulable,
        cpu_used_millicores: heartbeat.cpu_used_millicores,
        memory_available_bytes: heartbeat.memory_available_bytes,
        files_dir_free_bytes: heartbeat.files_dir_free_bytes,
        reserved,
        running_guests,
        availability_ppm,
        online_since_ms,
        cache_bytes: heartbeat.cache.map(|cache| cache.bytes),
        cache_budget_bytes: heartbeat.cache.map(|cache| cache.budget_bytes),
        cache_swept_ms: heartbeat.cache.and_then(|cache| cache.swept_ms),
        public_origin: heartbeat.public_origin.clone(),
        gpu_model: heartbeat.gpu_model.clone(),
        gpu_offered: runtime.gpu && heartbeat.gpu_model.is_some(),
    };
    upsert_node_status(store, &status).await?;
    Ok(status)
}

/// Writes `status` as the node's row (insert or replace), while the node is
/// registered in this library.
///
/// One atomic batch: it first takes the node's `nodes` row lock (a no-op
/// update), then upserts the status row only while that `nodes` row
/// exists. Removing a shared node ([`super::remove_shared_node`]) takes the
/// same row lock before it decides, so on every engine (`READ COMMITTED`
/// PostgreSQL included) a removal and a node's first heartbeat run one
/// after the other: either the heartbeat lands first and the removal sees
/// a live node, or the removal lands first and the heartbeat writes
/// nothing.
///
/// # Errors
///
/// Returns [`LibraryError::NotFound`] when the node has no `nodes` row
/// (it was removed, or never registered), or the write error.
pub(crate) async fn upsert_node_status(store: &LibraryStore, status: &NodeStatus) -> Result<()> {
    use super::batch::{exec, int, int_opt, request, text, text_opt};
    let columns: [(&str, bookclerk_plugin_abi::DbValue); 25] = [
        ("node_id", text(&status.node_id)),
        ("incarnation", text(&status.incarnation)),
        ("started_at", text(&status.started_at)),
        ("heartbeat_at", text(&status.heartbeat_at)),
        ("heartbeat_ms", int(status.heartbeat_ms)),
        ("interval_ms", int(status.interval_ms)),
        ("cpu_millicores", int(status.cpu_millicores)),
        ("memory_bytes", int_opt(status.memory_bytes)),
        ("cpu_budget_millicores", int(status.cpu_budget_millicores)),
        ("memory_budget_bytes", int_opt(status.memory_budget_bytes)),
        ("schedulable", int(i64::from(status.schedulable))),
        ("cpu_used_millicores", int_opt(status.cpu_used_millicores)),
        (
            "memory_available_bytes",
            int_opt(status.memory_available_bytes),
        ),
        ("files_dir_free_bytes", int_opt(status.files_dir_free_bytes)),
        (
            "reserved_cpu_millicores",
            int(status.reserved.cpu_millicores),
        ),
        ("reserved_memory_bytes", int(status.reserved.memory_bytes)),
        ("running_guests", int(status.running_guests)),
        ("availability_ppm", int(status.availability_ppm)),
        ("online_since_ms", int(status.online_since_ms)),
        ("cache_bytes", int_opt(status.cache_bytes)),
        ("cache_budget_bytes", int_opt(status.cache_budget_bytes)),
        ("cache_swept_ms", int_opt(status.cache_swept_ms)),
        ("public_origin", text_opt(status.public_origin.as_deref())),
        ("gpu_model", text_opt(status.gpu_model.as_deref())),
        ("gpu_offered", int(i64::from(status.gpu_offered))),
    ];
    let names: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
    let placeholders = vec!["?"; names.len()].join(", ");
    let updates = names
        .iter()
        .skip(1)
        .map(|name| format!("{name} = excluded.{name}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut binds: Vec<_> = columns.into_iter().map(|(_, value)| value).collect();
    binds.push(text(&status.node_id));
    let statements = vec![
        // The lock a removal takes too, so the two order themselves on
        // the node's row instead of deciding on two snapshots.
        exec(
            "UPDATE nodes SET heartbeat_at = heartbeat_at WHERE node_id = ?",
            vec![text(&status.node_id)],
        ),
        exec(
            &format!(
                "INSERT INTO node_status ({}) SELECT {placeholders} \
                 WHERE EXISTS (SELECT 1 FROM nodes WHERE node_id = ?) \
                 ON CONFLICT (node_id) DO UPDATE SET {updates}",
                names.join(", ")
            ),
            binds,
        ),
        super::bump(LiveTopic::Nodes),
    ];
    let operation_id = format!("node-status-{}", uuid::Uuid::new_v4());
    let reply = store
        .execute_host_batch(request(&operation_id, statements))
        .await?;
    if super::batch::rows_affected(&reply, 1) == 0 {
        return Err(LibraryError::not_found(
            crate::EntityKind::Node,
            status.node_id.as_str(),
        ));
    }
    Ok(())
}

/// Maps a stored row.
fn status_from_model(row: node_status::Model) -> NodeStatus {
    NodeStatus {
        node_id: row.node_id,
        incarnation: row.incarnation,
        started_at: row.started_at,
        heartbeat_at: row.heartbeat_at,
        heartbeat_ms: row.heartbeat_ms,
        interval_ms: row.interval_ms,
        cpu_millicores: row.cpu_millicores,
        memory_bytes: row.memory_bytes,
        cpu_budget_millicores: row.cpu_budget_millicores,
        memory_budget_bytes: row.memory_budget_bytes,
        schedulable: row.schedulable != 0,
        cpu_used_millicores: row.cpu_used_millicores,
        memory_available_bytes: row.memory_available_bytes,
        files_dir_free_bytes: row.files_dir_free_bytes,
        reserved: GuestReservation {
            memory_bytes: row.reserved_memory_bytes,
            cpu_millicores: row.reserved_cpu_millicores,
        },
        running_guests: row.running_guests,
        availability_ppm: row.availability_ppm,
        online_since_ms: row.online_since_ms,
        cache_bytes: row.cache_bytes,
        cache_budget_bytes: row.cache_budget_bytes,
        cache_swept_ms: row.cache_swept_ms,
        public_origin: row.public_origin,
        gpu_model: row.gpu_model,
        gpu_offered: row.gpu_offered != 0,
    }
}

/// One node's latest heartbeat, if its daemon ever ran.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn load_node_status(store: &LibraryStore, node_id: &str) -> Result<Option<NodeStatus>> {
    Ok(node_status::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .map(status_from_model))
}

/// Every node's latest heartbeat, by node id.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn list_node_statuses(store: &LibraryStore) -> Result<Vec<NodeStatus>> {
    Ok(node_status::Entity::find()
        .order_by_asc(node_status::Column::NodeId)
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .into_iter()
        .map(status_from_model)
        .collect())
}

/// Records the ceilings of the guest a node just started for a deployment.
///
/// # Errors
///
/// Returns an error when the update fails.
pub async fn record_deployment_reservation(
    store: &LibraryStore,
    deployment_id: &str,
    node_id: &str,
    reservation: GuestReservation,
) -> Result<()> {
    plugin_deployment_observations::Entity::update_many()
        .col_expr(
            plugin_deployment_observations::Column::ReservedMemoryBytes,
            sea_orm::sea_query::Expr::value(Some(reservation.memory_bytes)),
        )
        .col_expr(
            plugin_deployment_observations::Column::ReservedCpuMillicores,
            sea_orm::sea_query::Expr::value(Some(reservation.cpu_millicores)),
        )
        .filter(plugin_deployment_observations::Column::DeploymentId.eq(deployment_id))
        .filter(plugin_deployment_observations::Column::NodeId.eq(node_id))
        .exec(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    Ok(())
}

/// True for an observation of a guest that is up.
fn guest_is_up(status: &str) -> bool {
    status == DeploymentStatus::Running.as_str() || status == DeploymentStatus::Healthy.as_str()
}

/// The reservation recorded on one observation row, if any.
fn row_reservation(row: &plugin_deployment_observations::Model) -> Option<GuestReservation> {
    Some(GuestReservation {
        memory_bytes: row.reserved_memory_bytes?,
        cpu_millicores: row.reserved_cpu_millicores?,
    })
}

/// Sum of the ceilings of the guests running on `node_id`, and how many run.
/// A running guest with no recorded ceiling counts as the grant defaults.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn node_reservations(
    store: &LibraryStore,
    node_id: &str,
) -> Result<(GuestReservation, i64)> {
    let running: std::collections::BTreeSet<String> = list_deployments_for_node(store, node_id)
        .await?
        .into_iter()
        .filter(|d| d.desired.runs())
        .map(|d| d.deployment_id)
        .collect();
    let rows = plugin_deployment_observations::Entity::find()
        .filter(plugin_deployment_observations::Column::NodeId.eq(node_id))
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?;
    let mut total = GuestReservation::default();
    let mut count = 0;
    for row in rows {
        if !running.contains(&row.deployment_id) || !guest_is_up(&row.status) {
            continue;
        }
        total = total.plus(row_reservation(&row).unwrap_or_else(GuestReservation::default_guest));
        count += 1;
    }
    Ok((total, count))
}

/// What one more guest of `instance_id` is expected to need: the largest
/// ceiling any node recorded for it, or `None` when no node ran it yet.
///
/// # Errors
///
/// Returns an error when a read fails.
pub async fn instance_demand(
    store: &LibraryStore,
    instance_id: &PluginInstanceId,
) -> Result<Option<GuestReservation>> {
    let mut demand: Option<GuestReservation> = None;
    for deployment in list_deployments_for_instance(store, instance_id).await? {
        let rows = plugin_deployment_observations::Entity::find()
            .filter(
                plugin_deployment_observations::Column::DeploymentId.eq(&deployment.deployment_id),
            )
            .all(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        for reservation in rows.iter().filter_map(row_reservation) {
            demand = Some(demand.map_or(reservation, |d| d.max(reservation)));
        }
    }
    Ok(demand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_rises_while_online_and_decays_while_off() {
        let full = AVAILABILITY_FULL_PPM;
        // Continuous heartbeats keep a fully available node full.
        assert_eq!(next_availability(full, 15_000, 15_000), full);
        // Ten hours off costs about a third of a day-long average.
        let after_gap = next_availability(full, 10 * 3600 * 1000, 15_000);
        assert!((600_000..700_000).contains(&after_gap), "{after_gap}");
        // A node that keeps coming back climbs again.
        let mut a = after_gap;
        for _ in 0..(4 * 60 * 6) {
            a = next_availability(a, 15_000, 15_000);
        }
        assert!(a > after_gap, "{a} > {after_gap}");
        assert!(a < full);
        assert_eq!(next_availability(500_000, 0, 15_000), 500_000);
    }

    #[test]
    fn headroom_counts_reservations_measured_use_and_available_memory() {
        let status = NodeStatus {
            node_id: "h".into(),
            incarnation: String::new(),
            started_at: String::new(),
            heartbeat_at: String::new(),
            heartbeat_ms: 100_000,
            interval_ms: 15_000,
            cpu_millicores: 4000,
            memory_bytes: Some(8 << 30),
            cpu_budget_millicores: 3200,
            memory_budget_bytes: Some(6 << 30),
            schedulable: true,
            cpu_used_millicores: Some(2500),
            memory_available_bytes: Some(1 << 30),
            files_dir_free_bytes: None,
            reserved: GuestReservation {
                memory_bytes: 2 << 30,
                cpu_millicores: 1600,
            },
            running_guests: 2,
            availability_ppm: 900_000,
            online_since_ms: 0,
            cache_bytes: None,
            cache_budget_bytes: None,
            cache_swept_ms: None,
            public_origin: None,
            gpu_model: None,
            gpu_offered: false,
        };
        // Measured use (2.5 cores) is above the reservations (1.6).
        assert_eq!(status.cpu_headroom_millicores(), 700);
        // 4 GiB of budget is left, but only 1 GiB is free on the machine.
        assert_eq!(status.memory_headroom_bytes(), Some(1 << 30));
        assert!(status.is_live(100_000 + 45_000));
        assert!(!status.is_live(100_000 + 45_001));
    }
}
