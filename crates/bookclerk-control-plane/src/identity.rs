//! Stable node identity file and database registration.
//!
//! The identity file is bootstrap material. Hostname text is never an input.
//! A process incarnation is memory-only and is written as a heartbeat observation.

use crate::EntityKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bookclerk_sandbox::{
    filesystem_free_bytes, logical_cpu_count, process_cgroup_dir, read_cgroup_sample,
};
use chrono::Utc;
use sea_orm::EntityTrait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::batch::{self, exec, int, int_opt, request, text};
use crate::entities::nodes;
use crate::error::{LibraryError, Result};
use crate::host_schema::current_schema_state;
use crate::migrations::{unreleased_checksum, SCHEMA_VERSION};
use crate::schema_state::SchemaState;
use crate::store::LibraryStore;

/// Bootstrap file under `$BOOKCLERK_FILES_DIR` that stores the stable node id.
pub const NODE_IDENTITY_FILE: &str = "node-identity.json";

/// Identity file schema. Unknown versions fail closed.
const IDENTITY_FILE_VERSION: u32 = 1;

/// Process-local incarnation. A restart mints a new value; the node id does not.
fn process_incarnation() -> &'static str {
    static INCARNATION: OnceLock<String> = OnceLock::new();
    INCARNATION
        .get_or_init(|| Uuid::new_v4().to_string())
        .as_str()
}

/// On-disk bootstrap identity. `library_id` is filled after enrollment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct IdentityFile {
    /// File schema version.
    v: u32,
    /// Stable node id (UUID).
    node_id: String,
    /// Library this file has enrolled into, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    library_id: Option<String>,
}

/// Bootstrap identity loaded from [`NODE_IDENTITY_FILE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeIdentity {
    /// Stable node id.
    pub node_id: String,
    /// Library binding, once enrollment has succeeded.
    pub library_id: Option<String>,
}

/// Durable node row plus the latest observation columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRecord {
    /// Stable node id.
    pub node_id: String,
    /// Library id stored with the node.
    pub library_id: String,
    /// RFC 3339 creation time. Heartbeats do not change it.
    pub created_at: String,
    /// Process incarnation from the latest heartbeat.
    pub incarnation: String,
    /// RFC 3339 heartbeat time.
    pub heartbeat_at: String,
    /// Software version from the latest heartbeat.
    pub software_version: String,
    /// Schema state display from the latest heartbeat.
    pub schema_state: String,
    /// True when the reporting binary accepted the library schema.
    pub compatible: bool,
    /// `available_parallelism`, empty when the probe failed.
    pub logical_cpus: Option<i64>,
    /// Process cgroup `cpu.max` quota in microseconds. Empty when unlimited or missing.
    pub cpu_max_quota_us: Option<i64>,
    /// Process cgroup `cpu.max` period in microseconds. Empty when unlimited or missing.
    pub cpu_max_period_us: Option<i64>,
    /// Process cgroup `memory.max` in bytes. Empty when unlimited or missing.
    pub memory_max_bytes: Option<i64>,
    /// Process cgroup `memory.current` in bytes.
    pub memory_current_bytes: Option<i64>,
    /// Process cgroup `memory.stat` field `anon`.
    pub memory_anon_bytes: Option<i64>,
    /// Free bytes on the filesystem that holds the files directory.
    pub files_dir_free_bytes: Option<i64>,
    /// Byte size of the acquire scratch tree under the download cache.
    pub scratch_bytes: Option<i64>,
    /// Bookclerk artifact target of the reporting binary; empty on a row
    /// written before targets were recorded.
    pub target: String,
    /// Operator-assigned placement labels, sorted.
    pub labels: Vec<String>,
    /// How the node joined the library.
    pub kind: NodeKind,
    /// User who owns this node and may administer it, when one is assigned.
    pub owner_user_id: Option<i64>,
    /// For a branch: "Share this branch's books" as it last reported it;
    /// empty until it does.
    pub share_books: Option<bool>,
    /// For a branch: "Include books from my own branches", as reported.
    pub include_branches: Option<bool>,
    /// For a branch: this library's "Acquire all of this branch's members'
    /// books" ([`super::set_branch_members_books`]).
    pub acquire_members_books: bool,
    /// For a branch: letting it in was confirmed for an owner who is an
    /// Owner or Administrator ([`super::confirm_branch`]).
    pub owner_confirmed: bool,
}

/// How a node joined the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(example = "shared")]
pub enum NodeKind {
    /// Shares the library database and `master.key`. Every node is one today.
    Shared,
    /// Keeps its own database and operator, and enrolled to contribute work.
    Branch,
}

impl NodeKind {
    /// Stored text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Branch => "branch",
        }
    }

    /// Parses stored text; anything unknown reads as [`Self::Shared`].
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "branch" => Self::Branch,
            _ => Self::Shared,
        }
    }
}

/// How a node relates to the library, as people are told: a shared branch
/// serves the library from its database, and a branch with its own
/// database is a remote branch when it reports a public address (it is a
/// core branch other installs can reach) and a local branch when it does
/// not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(example = "remote_branch")]
pub enum BranchRelationship {
    /// Shares the library's database and keys ([`NodeKind::Shared`]).
    SharedBranch,
    /// Its own install, reachable at the public address it reports.
    RemoteBranch,
    /// Its own install with no public address; it dials the library and is
    /// never dialed.
    LocalBranch,
}

impl BranchRelationship {
    /// The relationship of a node of `kind` whose latest heartbeat reported
    /// `public_origin`. A branch counts as local until a heartbeat reports
    /// an address.
    ///
    /// # Arguments
    ///
    /// * `kind` - How the node joined.
    /// * `public_origin` - The address its latest heartbeat reported, if any.
    ///
    /// # Returns
    ///
    /// [`Self::SharedBranch`] for a shared node, whatever it reports;
    /// otherwise [`Self::RemoteBranch`] with an address and
    /// [`Self::LocalBranch`] without.
    #[must_use]
    pub fn of(kind: NodeKind, public_origin: Option<&str>) -> Self {
        match (kind, public_origin) {
            (NodeKind::Shared, _) => Self::SharedBranch,
            (NodeKind::Branch, Some(_)) => Self::RemoteBranch,
            (NodeKind::Branch, None) => Self::LocalBranch,
        }
    }

    /// Wire text (`shared_branch`, `remote_branch`, `local_branch`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SharedBranch => "shared_branch",
            Self::RemoteBranch => "remote_branch",
            Self::LocalBranch => "local_branch",
        }
    }
}

/// Bookclerk artifact target this binary runs as (`linux-x64-gnu`,
/// `macos-arm64`, …). Matches `bookclerk_plugin_catalog::host_bookclerk_target`
/// (a plugin-host test pins the two together).
#[must_use]
pub fn node_target() -> &'static str {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x64-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-arm64-gnu"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "macos-x64"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-arm64"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "windows-arm64"
    } else {
        "unknown"
    }
}

/// Capacity sample written on heartbeat. Not desired state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeObservation {
    /// `available_parallelism`, empty when the probe failed.
    pub logical_cpus: Option<i64>,
    /// `cpu.max` quota. Empty when the value is `max` or the file is missing.
    pub cpu_max_quota_us: Option<i64>,
    /// `cpu.max` period. Empty when the value is `max` or the file is missing.
    pub cpu_max_period_us: Option<i64>,
    /// `memory.max`. Empty when the value is `max` or the file is missing.
    pub memory_max_bytes: Option<i64>,
    /// `memory.current`.
    pub memory_current_bytes: Option<i64>,
    /// `memory.stat` `anon`.
    pub memory_anon_bytes: Option<i64>,
    /// `statvfs` free bytes on `files_dir`.
    pub files_dir_free_bytes: Option<i64>,
    /// Bytes under `{scratch}/acquire` and `{scratch}/acquire-pdf`.
    pub scratch_bytes: Option<i64>,
}

/// Path of the node identity file.
#[must_use]
pub fn node_identity_path(files_dir: &Path) -> PathBuf {
    files_dir.join(NODE_IDENTITY_FILE)
}

/// Reads the identity file, creating nothing.
///
/// # Errors
///
/// Returns an error when the file is missing, unreadable or has an unknown
/// version.
pub fn node_identity(files_dir: &Path) -> Result<NodeIdentity> {
    read_identity(&node_identity_path(files_dir)).map(public_identity)
}

/// Loads the identity file or creates a new node id.
///
/// Concurrent creators of the same path share the winner's node id.
/// Copying the file copies the node id. A new file is a distinct node.
///
/// # Errors
///
/// Returns an error when the file is unreadable, has an unknown version, or
/// cannot be created.
pub fn load_or_create_node_identity(files_dir: &Path) -> Result<NodeIdentity> {
    let path = node_identity_path(files_dir);
    if path.is_file() {
        return read_identity(&path).map(public_identity);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let fresh = IdentityFile {
        v: IDENTITY_FILE_VERSION,
        node_id: Uuid::new_v4().to_string(),
        library_id: None,
    };
    match write_identity_create_new(&path, &fresh) {
        Ok(()) => Ok(public_identity(fresh)),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            read_identity(&path).map(public_identity)
        }
        Err(err) => Err(err.into()),
    }
}

/// Records `library_id` on the identity file.
///
/// A file that already names a different library is left unchanged and the
/// call fails. That is the copied-runtime / wrong-database case.
///
/// # Errors
///
/// Returns an error on a library mismatch or when the file cannot be replaced.
pub fn bind_library_id(files_dir: &Path, library_id: &str) -> Result<NodeIdentity> {
    let path = node_identity_path(files_dir);
    let mut identity = read_identity(&path)?;
    match identity.library_id.as_deref() {
        Some(existing) if existing == library_id => Ok(public_identity(identity)),
        Some(existing) => Err(LibraryError::Conflict(format!(
            "library mismatch: node identity is bound to {existing}, database library is {library_id}"
        ))),
        None => {
            identity.library_id = Some(library_id.to_string());
            write_identity_atomic(&path, &identity)?;
            Ok(public_identity(identity))
        }
    }
}

/// Writes the identity file for a node id the library already recorded,
/// bound to `library_id`, replacing any file there atomically. A shared branch
/// joining a library takes the node id the library minted for it at
/// redeem, so its first heartbeat lands on that `nodes` row.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a node id that is not a UUID or an
/// empty library id, and the write error.
pub fn install_node_identity(
    files_dir: &Path,
    node_id: &str,
    library_id: &str,
) -> Result<NodeIdentity> {
    let identity = shared_branch_identity_file(node_id, library_id)?;
    std::fs::create_dir_all(files_dir)?;
    write_identity_atomic(&node_identity_path(files_dir), &identity)?;
    Ok(public_identity(identity))
}

/// The [`NODE_IDENTITY_FILE`] contents [`install_node_identity`] writes, for
/// a caller that stages the file itself (a shared branch applying its bootstrap as
/// one recoverable step) with mode `0600`.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a node id that is not a UUID or an
/// empty library id, and the encode error.
pub fn encode_node_identity_file(node_id: &str, library_id: &str) -> Result<Vec<u8>> {
    let identity = shared_branch_identity_file(node_id, library_id)?;
    serde_json::to_vec_pretty(&identity)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("node identity encode: {err}")))
}

/// The identity file for a node id the library recorded, bound to
/// `library_id`.
fn shared_branch_identity_file(node_id: &str, library_id: &str) -> Result<IdentityFile> {
    if Uuid::parse_str(node_id).is_err() || library_id.trim().is_empty() {
        return Err(LibraryError::Invalid(
            "a node identity needs a UUID node id and a library id".into(),
        ));
    }
    Ok(IdentityFile {
        v: IDENTITY_FILE_VERSION,
        node_id: node_id.to_string(),
        library_id: Some(library_id.to_string()),
    })
}

/// Preferred library id from the identity file, when the file already has one.
///
/// # Errors
///
/// Returns an error when the identity file cannot be read.
pub fn preferred_library_id(files_dir: &Path) -> Result<Option<String>> {
    let path = node_identity_path(files_dir);
    if !path.is_file() {
        return Ok(None);
    }
    Ok(read_identity(&path)?.library_id)
}

/// Inserts the node when absent and refreshes observation columns.
///
/// `created_at` and `library_id` stay at their first values. A heartbeat for a
/// node id already enrolled in another library fails and does not rewrite that
/// row.
///
/// # Errors
///
/// Returns an error when the schema is incompatible or the write fails.
pub async fn register_and_heartbeat(
    store: &LibraryStore,
    node_id: &str,
    library_id: &str,
    incarnation: &str,
    observation: &NodeObservation,
) -> Result<NodeRecord> {
    if !super::node_queue::is_valid_node_id(node_id) {
        return Err(LibraryError::Invalid(format!(
            "invalid node id `{node_id}`: it must be a lowercase queue-name suffix \
             (a UUID, or `[a-z0-9][a-z0-9._-]*`) short enough for `node.<id>`"
        )));
    }
    let now = Utc::now().to_rfc3339();
    let state = current_schema_state(store.db()).await?;
    let compatible = schema_compatible(&state);
    if !compatible {
        return Err(LibraryError::Schema(format!(
            "host schema {} is not compatible with this binary ({})",
            state.display(),
            expected_schema_label()
        )));
    }
    let schema_state = state.display();
    let version = env!("CARGO_PKG_VERSION");
    let operation_id = format!("node-heartbeat-{node_id}-{incarnation}");
    let reply = batch::execute_host_batch(
        store,
        request(
            &operation_id,
            vec![
                exec(
                    "INSERT OR IGNORE INTO nodes (
                        node_id, library_id, created_at, incarnation, heartbeat_at,
                        software_version, schema_state, compatible,
                        logical_cpus, cpu_max_quota_us, cpu_max_period_us,
                        memory_max_bytes, memory_current_bytes, memory_anon_bytes,
                        files_dir_free_bytes, scratch_bytes, target
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    vec![
                        text(node_id),
                        text(library_id),
                        text(&now),
                        text(incarnation),
                        text(&now),
                        text(version),
                        text(&schema_state),
                        int(1),
                        int_opt(observation.logical_cpus),
                        int_opt(observation.cpu_max_quota_us),
                        int_opt(observation.cpu_max_period_us),
                        int_opt(observation.memory_max_bytes),
                        int_opt(observation.memory_current_bytes),
                        int_opt(observation.memory_anon_bytes),
                        int_opt(observation.files_dir_free_bytes),
                        int_opt(observation.scratch_bytes),
                        text(node_target()),
                    ],
                ),
                exec(
                    "UPDATE nodes SET
                        incarnation = ?, heartbeat_at = ?, software_version = ?,
                        schema_state = ?, compatible = ?,
                        logical_cpus = ?, cpu_max_quota_us = ?, cpu_max_period_us = ?,
                        memory_max_bytes = ?, memory_current_bytes = ?, memory_anon_bytes = ?,
                        files_dir_free_bytes = ?, scratch_bytes = ?, target = ?
                     WHERE node_id = ? AND library_id = ?",
                    vec![
                        text(incarnation),
                        text(&now),
                        text(version),
                        text(&schema_state),
                        int(1),
                        int_opt(observation.logical_cpus),
                        int_opt(observation.cpu_max_quota_us),
                        int_opt(observation.cpu_max_period_us),
                        int_opt(observation.memory_max_bytes),
                        int_opt(observation.memory_current_bytes),
                        int_opt(observation.memory_anon_bytes),
                        int_opt(observation.files_dir_free_bytes),
                        int_opt(observation.scratch_bytes),
                        text(node_target()),
                        text(node_id),
                        text(library_id),
                    ],
                ),
            ],
        ),
    )
    .await?;
    if batch::rows_affected(&reply, 1) == 0 {
        let existing = nodes::Entity::find_by_id(node_id.to_string())
            .one(store.db())
            .await
            .map_err(LibraryError::Orm)?;
        let bound = existing
            .as_ref()
            .map(|row| row.library_id.as_str())
            .unwrap_or("missing");
        return Err(LibraryError::Conflict(format!(
            "library mismatch: node {node_id} is registered in library {bound}, not {library_id}"
        )));
    }
    load_node(store, node_id).await
}

/// Heartbeats using this process's incarnation.
///
/// # Errors
///
/// Returns an error when registration fails.
pub async fn heartbeat_process(
    store: &LibraryStore,
    node_id: &str,
    library_id: &str,
    files_dir: &Path,
    scratch_dir: &Path,
) -> Result<NodeRecord> {
    let cgroup = process_cgroup_dir();
    let files = files_dir.to_path_buf();
    let scratch = scratch_dir.to_path_buf();
    let observation = bookclerk_config::task::spawn_blocking(move || {
        sample_node_observation(cgroup.as_deref(), &files, &scratch)
    })
    .await
    .map_err(|err| LibraryError::Other(anyhow::anyhow!("heartbeat sample panicked: {err}")))?;
    register_and_heartbeat(
        store,
        node_id,
        library_id,
        process_incarnation(),
        &observation,
    )
    .await
}

/// Reads capacity for a heartbeat.
///
/// `cgroup_dir` overrides the process cgroup so tests can point at fake
/// controller files. `None` records empty cgroup columns.
pub(crate) fn sample_node_observation(
    cgroup_dir: Option<&Path>,
    files_dir: &Path,
    scratch_dir: &Path,
) -> NodeObservation {
    let cgroup = cgroup_dir.map(read_cgroup_sample).unwrap_or_default();
    NodeObservation {
        logical_cpus: logical_cpu_count(),
        cpu_max_quota_us: fit_i64(cgroup.cpu_max_quota_us),
        cpu_max_period_us: fit_i64(cgroup.cpu_max_period_us),
        memory_max_bytes: fit_i64(cgroup.memory_max_bytes),
        memory_current_bytes: fit_i64(cgroup.memory_current_bytes),
        memory_anon_bytes: fit_i64(cgroup.memory_anon_bytes),
        files_dir_free_bytes: filesystem_free_bytes(files_dir)
            .and_then(|bytes| fit_i64(Some(bytes))),
        scratch_bytes: fit_i64(Some(scratch_tree_bytes(scratch_dir))),
    }
}

/// Saturates a byte count into the signed column, or empty when absent.
fn fit_i64(value: Option<u64>) -> Option<i64> {
    value.and_then(|value| i64::try_from(value).ok())
}

/// Bytes in `{scratch}/acquire` and `{scratch}/acquire-pdf`.
///
/// Same trees `scratch_usage` walks. A missing directory counts as zero.
fn scratch_tree_bytes(scratch_dir: &Path) -> u64 {
    dir_bytes(&scratch_dir.join("acquire"))
        .saturating_add(dir_bytes(&scratch_dir.join("acquire-pdf")))
}

/// Directory entries visited by one scratch walk before it returns what it has.
const SCRATCH_WALK_ENTRY_CAP: u64 = 100_000;

/// Recursive file size. Missing paths and unreadable entries count as zero.
///
/// The walk stops after 100_000 entries and returns the bytes counted so far.
fn dir_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut seen = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if seen >= SCRATCH_WALK_ENTRY_CAP {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > SCRATCH_WALK_ENTRY_CAP {
                break;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Loads one node row.
///
/// # Errors
///
/// Returns an error when the row is missing or the read fails.
pub async fn load_node(store: &LibraryStore, node_id: &str) -> Result<NodeRecord> {
    let row = nodes::Entity::find_by_id(node_id.to_string())
        .one(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .ok_or_else(|| LibraryError::not_found(EntityKind::Node, node_id))?;
    Ok(record_from_model(row))
}

pub use bookclerk_library::store_support::node_queue::list_node_ids;

/// Every node row, sorted by id.
///
/// # Errors
///
/// Returns an error when the read fails.
pub async fn list_nodes(store: &LibraryStore) -> Result<Vec<NodeRecord>> {
    let mut rows: Vec<NodeRecord> = nodes::Entity::find()
        .all(store.db())
        .await
        .map_err(LibraryError::Orm)?
        .into_iter()
        .map(record_from_model)
        .collect();
    rows.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    Ok(rows)
}

/// This process's incarnation. Stable until the process exits.
#[must_use]
pub fn current_process_incarnation() -> &'static str {
    process_incarnation()
}

/// Projects the on-disk file onto the public identity.
fn public_identity(identity: IdentityFile) -> NodeIdentity {
    NodeIdentity {
        node_id: identity.node_id,
        library_id: identity.library_id,
    }
}

/// Maps a node row onto the public record.
fn record_from_model(row: nodes::Model) -> NodeRecord {
    NodeRecord {
        node_id: row.node_id,
        library_id: row.library_id,
        created_at: row.created_at,
        incarnation: row.incarnation,
        heartbeat_at: row.heartbeat_at,
        software_version: row.software_version,
        schema_state: row.schema_state,
        compatible: row.compatible != 0,
        logical_cpus: row.logical_cpus,
        cpu_max_quota_us: row.cpu_max_quota_us,
        cpu_max_period_us: row.cpu_max_period_us,
        memory_max_bytes: row.memory_max_bytes,
        memory_current_bytes: row.memory_current_bytes,
        memory_anon_bytes: row.memory_anon_bytes,
        files_dir_free_bytes: row.files_dir_free_bytes,
        scratch_bytes: row.scratch_bytes,
        target: row.target,
        labels: parse_labels(&row.labels_json),
        kind: NodeKind::parse(&row.kind),
        owner_user_id: row.owner_user_id,
        share_books: row.share_books.map(|on| on != 0),
        include_branches: row.include_branches.map(|on| on != 0),
        acquire_members_books: row.acquire_members_books != 0,
        owner_confirmed: row.owner_confirmed == 1,
    }
}

/// Stored label JSON as a sorted list; malformed JSON reads as no labels.
pub(super) fn parse_labels(raw: &str) -> Vec<String> {
    let mut labels: Vec<String> = serde_json::from_str(raw).unwrap_or_default();
    labels.sort();
    labels.dedup();
    labels
}

/// True when `state` is the unreleased pack this binary applies.
fn schema_compatible(state: &SchemaState) -> bool {
    match state {
        SchemaState::Unreleased {
            base_version,
            checksum,
        } => *base_version == SCHEMA_VERSION && checksum == &unreleased_checksum(),
        SchemaState::Frozen { .. } | SchemaState::Uninitialized => false,
    }
}

/// Schema display this binary accepts on heartbeat.
fn expected_schema_label() -> String {
    format!("unreleased@base{SCHEMA_VERSION}+{}", unreleased_checksum())
}

/// Reads and validates an identity file.
fn read_identity(path: &Path) -> Result<IdentityFile> {
    let raw = std::fs::read_to_string(path)?;
    let parsed: IdentityFile = serde_json::from_str(&raw).map_err(|err| {
        LibraryError::Other(anyhow::anyhow!(
            "node identity file {} is not valid JSON: {err}",
            path.display()
        ))
    })?;
    if parsed.v != IDENTITY_FILE_VERSION {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "unsupported node identity file version {} in {}",
            parsed.v,
            path.display()
        )));
    }
    if Uuid::parse_str(&parsed.node_id).is_err() {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "node identity file {} has a non-UUID node_id",
            path.display()
        )));
    }
    Ok(parsed)
}

/// Creates the identity file, failing if it already exists.
fn write_identity_create_new(path: &Path, identity: &IdentityFile) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(identity)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    write_create_new(path, &bytes)
}

/// Replaces the identity file via a same-directory
/// [`bookclerk_config::replace_file`], which overwrites an existing file on
/// Windows too; the `0600` temp file keeps its mode.
fn write_identity_atomic(path: &Path, identity: &IdentityFile) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(identity)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("node identity encode: {err}")))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        ".{}.tmp-{}-{}",
        NODE_IDENTITY_FILE,
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    write_create_new(&tmp, &bytes)?;
    bookclerk_config::replace_file(&tmp, path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        LibraryError::Io(err)
    })?;
    Ok(())
}

/// Exclusive create with mode `0600` on Unix.
fn write_create_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

#[cfg(test)]
mod relationship_tests {
    use super::{BranchRelationship, NodeKind};

    #[test]
    fn a_branch_is_remote_only_while_it_reports_an_address() {
        let origin = Some("https://branch.example");
        assert_eq!(
            BranchRelationship::of(NodeKind::Branch, origin),
            BranchRelationship::RemoteBranch
        );
        assert_eq!(
            BranchRelationship::of(NodeKind::Branch, None),
            BranchRelationship::LocalBranch
        );
        for reported in [origin, None] {
            assert_eq!(
                BranchRelationship::of(NodeKind::Shared, reported),
                BranchRelationship::SharedBranch
            );
        }
    }

    #[test]
    fn wire_text_matches_serde() {
        for relationship in [
            BranchRelationship::SharedBranch,
            BranchRelationship::RemoteBranch,
            BranchRelationship::LocalBranch,
        ] {
            assert_eq!(
                serde_json::to_value(relationship).expect("serializes"),
                serde_json::Value::String(relationship.as_str().into())
            );
        }
    }
}
