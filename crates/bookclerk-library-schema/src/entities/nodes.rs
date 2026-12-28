//! SeaORM entity for durable node identity and liveness observations.

use sea_orm::entity::prelude::*;

/// Row shape for one Bookclerk node in the library.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "nodes")]
pub struct Model {
    /// Stable node identifier. Not derived from hostname.
    #[sea_orm(primary_key, auto_increment = false)]
    pub node_id: String,
    /// Library this node enrolled into.
    pub library_id: String,
    /// RFC 3339 timestamp of the first successful registration.
    pub created_at: String,
    /// Latest process incarnation observed for this node.
    pub incarnation: String,
    /// RFC 3339 timestamp of the latest heartbeat.
    pub heartbeat_at: String,
    /// Bookclerk version string reported by the latest heartbeat.
    pub software_version: String,
    /// Schema state display reported by the latest heartbeat.
    pub schema_state: String,
    /// `1` when the reporting binary accepted the library schema.
    pub compatible: i64,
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
    /// Free bytes on the filesystem that holds `$BOOKCLERK_FILES_DIR`.
    pub files_dir_free_bytes: Option<i64>,
    /// Byte size of the acquire scratch tree under the download cache.
    pub scratch_bytes: Option<i64>,
    /// Bookclerk artifact target of the reporting binary (`linux-x64-gnu`, …).
    pub target: String,
    /// JSON array of operator-assigned placement labels.
    pub labels_json: String,
    /// `owner` (shares the database and `master.key`) or `host` (its own
    /// database, enrolled to contribute).
    pub kind: String,
    /// User who owns this node and may administer it, when one is assigned.
    pub owner_user_id: Option<i64>,
    /// For a branch (branch node): "Share this branch's books with *library*"
    /// as the branch last reported it (`catalog.begin`); empty until then.
    pub share_books: Option<i64>,
    /// For a branch: "Include books from my own branches", as reported.
    pub include_branches: Option<i64>,
    /// The branch's catalog fence; `catalog.*` frames under another are
    /// lost.
    pub catalog_fence: i64,
    /// Cursor the branch's catalog sync resumes after.
    pub catalog_cursor: String,
    /// RFC 3339 start of the branch's current full catalog pass.
    pub catalog_pass_started_at: Option<String>,
    /// RFC 3339 time of the branch's last accepted catalog batch.
    pub catalog_synced_at: Option<String>,
    /// RFC 3339 end of the branch's last completed full catalog pass.
    pub catalog_full_pass_at: Option<String>,
    /// For a branch: this library's "Acquire all of this branch's members'
    /// books" (1 = on), set by its operator. While on, the branch's
    /// catalog sync also sends the books its members acquired that it lists
    /// to this library (`catalog.session.members_books`).
    pub acquire_members_books: i64,
    /// For a branch: `1` when letting it in was confirmed with a second
    /// factor or done by the operator. Without it an Owner's or
    /// Administrator's branch runs only its owner's work, as a Member's
    /// does: it joined before they had the role.
    pub owner_confirmed: i64,
}

/// Declared SeaORM relations (nodes are addressed by `node_id`).
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
