//! Named, deadline-bound store transactions (BookclerkSQL v2).
//!
//! A store operation that needs more than one atomic batch runs its
//! statements inside one adapter transaction through
//! [`LibraryStore::run_store_transaction`]. The wrapper owns the rules of
//! the v2 contract (`docs/plugins/sql-contract/v2.md`, "Receipts and retries"):
//!
//! - every attempt is one serializable transaction with a deadline (2
//!   seconds by default, 10 at most) that the adapter enforces;
//! - one logical deadline covers every attempt and the backoff between
//!   them;
//! - the receipt row in `bookclerk_receipts` is claimed as the first write
//!   of each attempt and holds the committed result, so a retry, a
//!   concurrent duplicate or a resume after an unknown outcome is answered
//!   from it instead of running the body again;
//! - only a confirmed abort the engine marks retryable (serialization
//!   failure, deadlock, SQLite busy) is retried, read from typed codes;
//! - a commit whose outcome is unknown is resolved from the receipt in a
//!   fresh read, and otherwise surfaces as
//!   [`LibraryError::OutcomeUnknown`] carrying the operation id, which the
//!   caller resumes with the same [`StoreOperation`].
//!
//! The body gets a [`StoreTransaction`], a SeaORM connection bound to the
//! transaction, and must touch nothing but it: no clock, network, file,
//! spawn or event outside the database (values a retry must see unchanged
//! are computed before and passed in), and no side effect before the commit
//! is confirmed. `scripts/check-db-plugin-isolation.py` flags the common
//! breaks of that rule inside the closures handed to the wrapper.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sea_orm::{DatabaseConnection, EntityTrait, Value};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::entities::bookclerk_receipts;
use crate::{LibraryError, LibraryStore, Result};

/// Default lifetime of one attempt, in milliseconds.
pub const STORE_TXN_DEFAULT_MILLIS: u32 = bookclerk_plugin_abi::DEFAULT_TRANSACTION_MILLIS;

/// Longest lifetime an attempt may ask for, in milliseconds.
pub const STORE_TXN_MAX_MILLIS: u32 = bookclerk_plugin_abi::HOST_MAX_TRANSACTION_MILLIS;

/// Attempts one operation gets before a retryable abort is returned.
pub const STORE_TXN_MAX_ATTEMPTS: u32 = 4;

/// Default logical deadline of one operation: every attempt and backoff.
pub const STORE_TXN_DEFAULT_DEADLINE: Duration = Duration::from_secs(10);

/// How long a committed store receipt answers replays (the v2 replay
/// horizon).
pub const STORE_RECEIPT_HORIZON_HOURS: i64 = 24;

/// `bookclerk_receipts.status` of a committed store operation.
const RECEIPT_STATUS_OK: &str = "ok";

/// Longest operation id, in bytes.
const MAX_OPERATION_ID_BYTES: usize = 128;

/// The stable identity of one logical store request.
///
/// Every attempt, retry and resume of the request reuses it; reusing it for
/// other inputs is refused.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StoreOperationId(String);

impl StoreOperationId {
    /// A fresh random id (UUID v4).
    #[must_use]
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    /// Parses an id the caller kept, for example from an earlier
    /// [`LibraryError::OutcomeUnknown`].
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] unless `id` is 1 to 128 bytes of ASCII
    /// letters, digits, `-`, `_`, `.` or `:`.
    pub fn parse(id: &str) -> Result<Self> {
        let valid = !id.is_empty()
            && id.len() <= MAX_OPERATION_ID_BYTES
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
        if !valid {
            return Err(LibraryError::Invalid(
                "a store operation id is 1 to 128 ASCII letters, digits, '-', '_', '.' or ':'"
                    .into(),
            ));
        }
        Ok(Self(id.to_string()))
    }

    /// The id as stored in `bookclerk_receipts.operation_id`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for StoreOperationId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for StoreOperationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One named store operation: what the receipt binds and the deadlines it
/// runs under.
#[derive(Clone, Debug)]
pub struct StoreOperation {
    /// Operation name (`snake_case`), stable across releases.
    name: &'static str,
    /// Operation version; bump it when the inputs or the result change
    /// meaning.
    version: u32,
    /// The logical request.
    id: StoreOperationId,
    /// SHA-256 hex of the name, version and canonical JSON inputs.
    fingerprint: String,
    /// Lifetime of each attempt, in milliseconds (1 to
    /// [`STORE_TXN_MAX_MILLIS`]).
    lifetime_ms: u32,
    /// Logical deadline over every attempt and backoff.
    deadline: Duration,
    /// When the request started, as written into its receipt.
    started_at: chrono::DateTime<chrono::Utc>,
}

impl StoreOperation {
    /// Describes one request of the operation `name`.
    ///
    /// # Arguments
    ///
    /// * `name` - Operation name, stable across releases.
    /// * `version` - Operation version.
    /// * `id` - The logical request; reuse it to retry or resume.
    /// * `inputs` - Every input the body reads besides the database,
    ///   computed once before the first attempt (ids, timestamps, tokens).
    ///
    /// # Errors
    ///
    /// [`LibraryError::Other`] when `inputs` cannot be serialized.
    pub fn new(
        name: &'static str,
        version: u32,
        id: StoreOperationId,
        inputs: &impl Serialize,
    ) -> Result<Self> {
        let value = serde_json::to_value(inputs)
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("store operation inputs: {err}")))?;
        let canonical = serde_json::to_vec(&canonical_json(value))
            .map_err(|err| LibraryError::Other(anyhow::anyhow!("store operation inputs: {err}")))?;
        let mut hasher = Sha256::new();
        hasher.update(b"bookclerk-store-operation-v1\0");
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(version.to_be_bytes());
        hasher.update(&canonical);
        Ok(Self {
            name,
            version,
            id,
            fingerprint: hex::encode(hasher.finalize()),
            lifetime_ms: STORE_TXN_DEFAULT_MILLIS,
            deadline: STORE_TXN_DEFAULT_DEADLINE,
            started_at: chrono::Utc::now(),
        })
    }

    /// Sets each attempt's lifetime, clamped to 1 ms ..
    /// [`STORE_TXN_MAX_MILLIS`] (the adapter may clamp it further).
    #[must_use]
    pub fn with_lifetime(mut self, lifetime: Duration) -> Self {
        let ms = u32::try_from(lifetime.as_millis()).unwrap_or(u32::MAX);
        self.lifetime_ms = ms.clamp(1, STORE_TXN_MAX_MILLIS);
        self
    }

    /// Sets the logical deadline over every attempt and the backoff between
    /// them.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// The logical request.
    #[must_use]
    pub fn id(&self) -> &StoreOperationId {
        &self.id
    }

    /// `bookclerk_receipts.operation_kind` of this operation.
    fn kind(&self) -> String {
        format!("store:{}:v{}", self.name, self.version)
    }
}

pub use bookclerk_db_exec::StoreTransaction;

/// How a commit ended.
#[derive(Debug)]
pub enum StoreCommit {
    /// Confirmed by the engine.
    Committed,
    /// Confirmed rolled back.
    Aborted {
        /// Whether the engine marked the abort retryable (serialization
        /// failure, deadlock, SQLite busy).
        retryable: bool,
        /// Why it rolled back.
        error: LibraryError,
    },
    /// Commit was sent and no confirmation came back.
    Unknown(String),
}

/// One attempt of a store transaction, open on the adapter.
#[async_trait]
pub trait StoreTxnAttempt: Send + Sync {
    /// The connection the body runs on.
    fn transaction(&self) -> &StoreTransaction;

    /// Whether `err`, returned by a statement of this attempt, is a
    /// confirmed abort the engine marks retryable. Reads typed codes only:
    /// on a native connection that is the driver code of a
    /// [`LibraryError::Orm`], so a body propagates statement errors with
    /// `.map_err(LibraryError::Orm)` rather than `LibraryError::from_db_err`
    /// (which keeps only the message); an adapter attempt reads the code the
    /// adapter answered on the wire instead.
    fn is_retryable_abort(&self, err: &LibraryError) -> bool;

    /// Commits the attempt.
    async fn commit(self: Box<Self>) -> StoreCommit;

    /// Rolls the attempt back; an attempt the adapter already ended is
    /// left as it is.
    async fn rollback(self: Box<Self>);
}

/// Opens store transaction attempts on the database plugin.
#[async_trait]
pub trait StoreTxnBackend: Send + Sync {
    /// Begins one serializable attempt.
    ///
    /// # Arguments
    ///
    /// * `label` - The operation name, for the adapter's logs.
    /// * `lifetime_ms` - The attempt's lifetime; the adapter rolls it back
    ///   when it passes before commit is sent.
    ///
    /// # Errors
    ///
    /// Returns when the adapter cannot open a transaction in time.
    async fn begin(&self, label: &str, lifetime_ms: u32) -> Result<Box<dyn StoreTxnAttempt>>;
}

/// [`StoreTxnBackend`] over a native SeaORM connection: the in-process
/// engine executor and tests. Hosts attach the database plugin's backend
/// with [`LibraryStore::with_store_txn`]; on a host this connection is the
/// plugin proxy, whose `begin()` also opens an adapter transaction.
struct NativeStoreTxn {
    /// The store connection.
    db: DatabaseConnection,
}

/// One native attempt.
struct NativeAttempt {
    /// The open transaction.
    txn: StoreTransaction,
}

impl NativeStoreTxn {
    /// Begins one native serializable transaction.
    ///
    /// # Errors
    ///
    /// Returns when `BEGIN` or the isolation level fails.
    async fn open(&self) -> Result<NativeAttempt> {
        // The in-process engine executor's one allowed `begin()`: a native
        // connection has no adapter to hold a deadline, and on a host this
        // connection is the plugin proxy, which opens a transaction handle.
        #[allow(clippy::disallowed_methods)]
        let txn = sea_orm::TransactionTrait::begin(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        // The in-process SQLite proxy's `begin` hook cannot fail, so a
        // `BEGIN` it could not run is a fault of this task. Take it here,
        // before any receipt SQL, so it neither fails this attempt's
        // statements nor outlives the attempt.
        if let Some(fault) = bookclerk_db_exec::take_txn_fault() {
            let _ = txn.rollback().await;
            let _ = bookclerk_db_exec::take_txn_fault();
            return Err(LibraryError::Unavailable(fault));
        }
        bookclerk_db_exec::apply_serializable(&txn)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(NativeAttempt {
            txn: StoreTransaction::Native(txn),
        })
    }
}

#[async_trait]
impl StoreTxnBackend for NativeStoreTxn {
    async fn begin(&self, _label: &str, _lifetime_ms: u32) -> Result<Box<dyn StoreTxnAttempt>> {
        Ok(Box::new(self.open().await?))
    }
}

#[async_trait]
impl StoreTxnAttempt for NativeAttempt {
    fn transaction(&self) -> &StoreTransaction {
        &self.txn
    }

    fn is_retryable_abort(&self, err: &LibraryError) -> bool {
        matches!(err, LibraryError::Orm(db) if bookclerk_db_exec::is_retryable_abort(db))
    }

    async fn commit(self: Box<Self>) -> StoreCommit {
        let txn = match self.txn {
            StoreTransaction::Native(txn) => txn,
            StoreTransaction::Adapter(_) => {
                return StoreCommit::Aborted {
                    retryable: false,
                    error: LibraryError::Other(anyhow::anyhow!(
                        "a native attempt holds a native transaction"
                    )),
                }
            }
        };
        match txn.commit().await {
            // SeaORM's proxy commit cannot fail, so the first-party SQLite
            // proxy records a failed `COMMIT` as a fault of this task.
            Ok(()) => match bookclerk_db_exec::take_txn_fault() {
                None => StoreCommit::Committed,
                Some(fault)
                    if bookclerk_db_exec::commit_rolled_back_code(&fault)
                        .is_some_and(bookclerk_db_exec::is_retryable_abort_code) =>
                {
                    StoreCommit::Aborted {
                        retryable: true,
                        error: LibraryError::Unavailable(fault),
                    }
                }
                Some(fault) => StoreCommit::Unknown(fault),
            },
            Err(err) if bookclerk_db_exec::is_retryable_abort(&err) => StoreCommit::Aborted {
                retryable: true,
                error: LibraryError::Orm(err),
            },
            // The engine answered the commit with a code that proves the
            // rollback (a constraint failed at commit).
            Err(err) if bookclerk_db_exec::is_confirmed_commit_rollback(&err) => {
                StoreCommit::Aborted {
                    retryable: false,
                    error: LibraryError::Orm(err),
                }
            }
            // A transport, pool or protocol failure (sea-orm reports most as
            // `DbErr::Query`), or an engine code that does not settle the
            // outcome (`08007`, `40003`): the commit may have landed.
            Err(err) => StoreCommit::Unknown(err.to_string()),
        }
    }

    async fn rollback(self: Box<Self>) {
        if let StoreTransaction::Native(txn) = self.txn {
            let _ = txn.rollback().await;
        }
    }
}

/// The body of a store operation: statements on the transaction only.
pub type StoreTxnFuture<'t, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 't>>;

/// What [`LibraryStore::run_store_transaction`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreOutcome<T> {
    /// The operation's committed result.
    pub value: T,
    /// True when the result came from an earlier commit of the same
    /// operation id (a retry, a duplicate or a resume), not this call's.
    pub replayed: bool,
}

impl LibraryStore {
    /// Attach the database plugin's store transaction backend.
    ///
    /// Hosts attach it for every database plugin. A store opened without
    /// one runs store transactions as native SeaORM transactions on its
    /// connection (local tools and tests).
    #[must_use]
    pub fn with_store_txn(mut self, backend: Arc<dyn StoreTxnBackend>) -> Self {
        self.store_txn = Some(backend);
        self
    }

    /// Runs the named store operation `op` as one deadline-bound
    /// serializable transaction, with its receipt.
    ///
    /// Only store modules in this crate call it; daemon, route and plugin
    /// host code reach it through a named store operation.
    ///
    /// # Arguments
    ///
    /// * `op` - The operation and its request id; pass the same value
    ///   again to resume after [`LibraryError::OutcomeUnknown`].
    /// * `body` - The operation's statements, run on the transaction it is
    ///   given; it may run once per attempt.
    ///
    /// # Returns
    ///
    /// The committed result, which a replay reads back from the receipt.
    ///
    /// # Errors
    ///
    /// - [`LibraryError::OutcomeUnknown`] when a commit was sent and its
    ///   outcome could not be confirmed;
    /// - [`LibraryError::Conflict`] when the operation id was already used
    ///   for other inputs;
    /// - [`LibraryError::Unavailable`] when the logical deadline passes;
    /// - the body's error, or the engine's for a confirmed abort that is
    ///   not retryable or still failing after [`STORE_TXN_MAX_ATTEMPTS`].
    pub async fn run_store_transaction<T, F>(
        &self,
        op: &StoreOperation,
        mut body: F,
    ) -> Result<StoreOutcome<T>>
    where
        T: Serialize + DeserializeOwned + Send,
        F: for<'t> FnMut(&'t StoreTransaction) -> StoreTxnFuture<'t, T> + Send,
    {
        let native;
        let backend: &dyn StoreTxnBackend = match &self.store_txn {
            Some(backend) => backend.as_ref(),
            None => {
                native = NativeStoreTxn {
                    db: self.db().clone(),
                };
                &native
            }
        };
        let deadline = tokio::time::Instant::now() + op.deadline;
        let mut last: Option<LibraryError> = None;
        for attempt in 0..STORE_TXN_MAX_ATTEMPTS {
            if attempt > 0 {
                backoff(attempt, deadline).await;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let lifetime = u32::try_from(left.as_millis())
                .unwrap_or(u32::MAX)
                .clamp(1, op.lifetime_ms);
            // The deadline bounds the wait for the handle (the adapter's
            // lifetime only starts once the begin reaches it) and the work
            // before the commit; the commit itself is never cut off, so its
            // outcome stays known or is resolved from the receipt.
            let txn =
                match tokio::time::timeout_at(deadline, backend.begin(op.name, lifetime)).await {
                    Ok(begun) => begun?,
                    Err(_) => break,
                };
            match claim_receipt(txn.transaction(), op).await {
                Ok(true) => {}
                Ok(false) => {
                    // Another attempt of this id committed: answer from it.
                    txn.rollback().await;
                    match self.read_receipt(op).await? {
                        Some(value) => {
                            return Ok(StoreOutcome {
                                value,
                                replayed: true,
                            })
                        }
                        None => continue,
                    }
                }
                Err(err) => {
                    // A confirmed serialization abort on the claim may mean
                    // another caller of this id is committing it: after the
                    // rollback, a fresh read answers from its receipt (or
                    // refuses other inputs) before any further attempt.
                    last = Some(abandon(txn, err).await?);
                    if let Some(value) = self.read_receipt(op).await? {
                        return Ok(StoreOutcome {
                            value,
                            replayed: true,
                        });
                    }
                    continue;
                }
            }
            let value = match tokio::time::timeout_at(deadline, body(txn.transaction())).await {
                Ok(Ok(value)) => value,
                Ok(Err(err)) => {
                    last = Some(abandon(txn, err).await?);
                    continue;
                }
                Err(_) => {
                    txn.rollback().await;
                    break;
                }
            };
            if let Err(err) = record_result(txn.transaction(), op, &value).await {
                last = Some(abandon(txn, err).await?);
                continue;
            }
            if tokio::time::Instant::now() >= deadline {
                txn.rollback().await;
                break;
            }
            match txn.commit().await {
                StoreCommit::Committed => {
                    return Ok(StoreOutcome {
                        value,
                        replayed: false,
                    })
                }
                StoreCommit::Aborted {
                    retryable: true,
                    error,
                } => last = Some(error),
                StoreCommit::Aborted {
                    retryable: false,
                    error,
                } => return Err(error),
                StoreCommit::Unknown(message) => {
                    // Answer with what the receipt holds, not this attempt's
                    // value: if this attempt rolled back, a concurrent
                    // duplicate of the id may be the one that committed.
                    return match self.read_receipt::<T>(op).await {
                        Ok(Some(committed)) => Ok(StoreOutcome {
                            value: committed,
                            replayed: false,
                        }),
                        Ok(None) | Err(_) => Err(LibraryError::OutcomeUnknown {
                            operation_id: op.id.as_str().to_string(),
                            message,
                        }),
                    };
                }
            }
        }
        Err(last.unwrap_or_else(|| {
            LibraryError::Unavailable(format!(
                "deadline_exceeded: store operation `{}` ran out of time",
                op.name
            ))
        }))
    }

    /// The committed result of `op`, read in a fresh autocommit read.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Conflict`] when the id belongs to another operation
    /// or other inputs; the read's error otherwise.
    async fn read_receipt<T: DeserializeOwned>(&self, op: &StoreOperation) -> Result<Option<T>> {
        let Some(row) = bookclerk_receipts::Entity::find_by_id(op.id.as_str().to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        if receipt_expired(&row.expires_at, chrono::Utc::now()) {
            // Past its replay horizon the receipt answers nothing; the
            // claim reclaims the id.
            return Ok(None);
        }
        if row.operation_kind != op.kind()
            || row.request_hash != op.fingerprint
            || row.status != RECEIPT_STATUS_OK
        {
            return Err(LibraryError::Conflict(format!(
                "store operation id {} was already used for other inputs",
                op.id
            )));
        }
        let payload = row.payload.as_deref().unwrap_or("null");
        serde_json::from_str(payload).map(Some).map_err(|err| {
            LibraryError::Other(anyhow::anyhow!(
                "invalid receipt for store operation {}: {err}",
                op.id
            ))
        })
    }
}

/// Rolls `txn` back after `err` and says whether the operation may try
/// again.
///
/// # Returns
///
/// `err` back when it is a retryable confirmed abort (the caller keeps it
/// as the last error and tries again).
///
/// # Errors
///
/// `err` itself when it is not retryable.
async fn abandon(txn: Box<dyn StoreTxnAttempt>, err: LibraryError) -> Result<LibraryError> {
    let retryable = txn.is_retryable_abort(&err);
    txn.rollback().await;
    if retryable {
        Ok(err)
    } else {
        Err(err)
    }
}

/// Waits before attempt `attempt` (1-based retry count): 10 ms doubled per
/// retry with jitter, never past `deadline`.
async fn backoff(attempt: u32, deadline: tokio::time::Instant) {
    let base = 10u64.saturating_mul(1u64 << attempt.min(6));
    let jitter = u64::from(uuid::Uuid::new_v4().as_bytes()[0]) % base.max(1);
    let wait = tokio::time::Instant::now() + Duration::from_millis(base + jitter);
    tokio::time::sleep_until(wait.min(deadline)).await;
}

/// Claims `op`'s receipt as the attempt's first write.
///
/// # Returns
///
/// `true` when this attempt holds the claim; `false` when a receipt for the
/// id already committed (a replay outcome).
async fn claim_receipt(txn: &StoreTransaction, op: &StoreOperation) -> Result<bool> {
    let created = op.started_at.to_rfc3339();
    // The replay horizon counts from the attempt that writes the receipt,
    // which commits within one attempt lifetime, not from when the request
    // was described (a resumed request may be described long before).
    let now = chrono::Utc::now();
    let expires = (now + chrono::Duration::hours(STORE_RECEIPT_HORIZON_HOURS)).to_rfc3339();
    let claimed = bookclerk_db_exec::execute_canonical(
        txn,
        "INSERT OR IGNORE INTO bookclerk_receipts (
            operation_id, operation_kind, request_hash, status, payload,
            created_at, expires_at, consume_key
         ) VALUES (?, ?, ?, ?, NULL, ?, ?, NULL)",
        [
            Value::from(op.id.as_str()),
            Value::from(op.kind()),
            Value::from(op.fingerprint.as_str()),
            Value::from(RECEIPT_STATUS_OK),
            Value::from(created),
            Value::from(expires.clone()),
        ],
    )
    .await
    .map_err(LibraryError::Orm)?;
    if claimed.rows_affected() == 1 {
        return Ok(true);
    }
    // A receipt past its replay horizon no longer protects the id: take it
    // over inside this attempt, so its first write is still the claim.
    let Some(row) = bookclerk_receipts::Entity::find_by_id(op.id.as_str().to_string())
        .one(txn)
        .await
        .map_err(LibraryError::Orm)?
    else {
        return Ok(false);
    };
    if !receipt_expired(&row.expires_at, now) {
        return Ok(false);
    }
    let reclaimed = bookclerk_db_exec::execute_canonical(
        txn,
        "UPDATE bookclerk_receipts
            SET operation_kind = ?, request_hash = ?, status = ?, payload = NULL,
                created_at = ?, expires_at = ?, consume_key = NULL
          WHERE operation_id = ? AND expires_at = ?",
        [
            Value::from(op.kind()),
            Value::from(op.fingerprint.as_str()),
            Value::from(RECEIPT_STATUS_OK),
            Value::from(op.started_at.to_rfc3339()),
            Value::from(expires),
            Value::from(op.id.as_str()),
            Value::from(row.expires_at),
        ],
    )
    .await
    .map_err(LibraryError::Orm)?;
    Ok(reclaimed.rows_affected() == 1)
}

/// `value` with every object's keys in sorted order, recursively, so a
/// fingerprint does not depend on a map's iteration order (a `HashMap` in
/// the inputs serializes in an order that can change between runs).
fn canonical_json(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<(String, serde_json::Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            serde_json::Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, canonical_json(value)))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(canonical_json).collect())
        }
        other => other,
    }
}

/// Whether a receipt whose `expires_at` is `expires_at` is past its replay
/// horizon at `now`. An unreadable stamp counts as live, so it keeps
/// protecting its id.
fn receipt_expired(expires_at: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(expires_at).is_ok_and(|at| at <= now)
}

/// Writes the committed result into the attempt's claimed receipt.
async fn record_result<T: Serialize>(
    txn: &StoreTransaction,
    op: &StoreOperation,
    value: &T,
) -> Result<()> {
    let payload = serde_json::to_string(value)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("store operation result: {err}")))?;
    let updated = bookclerk_db_exec::execute_canonical(
        txn,
        "UPDATE bookclerk_receipts SET payload = ? WHERE operation_id = ?",
        [Value::from(payload), Value::from(op.id.as_str())],
    )
    .await
    .map_err(LibraryError::Orm)?;
    if updated.rows_affected() != 1 {
        return Err(LibraryError::Other(anyhow::anyhow!(
            "store operation {} lost its receipt claim",
            op.id
        )));
    }
    Ok(())
}

#[cfg(test)]
#[path = "store_txn_tests.rs"]
mod tests;
