//! Tests for the named store transaction wrapper: receipts, replays,
//! typed retries and unknown commit outcomes.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sea_orm::Value;

use super::{
    NativeAttempt, NativeStoreTxn, StoreCommit, StoreOperation, StoreOperationId, StoreTransaction,
    StoreTxnAttempt, StoreTxnBackend, StoreTxnFuture,
};
use crate::{LibraryError, LibraryStore, Result};

/// What the scripted backend does to one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Nothing: the attempt runs and commits normally.
    None,
    /// The engine rolls the commit back for a retryable reason.
    AbortAtCommit,
    /// Every failed statement of the attempt is a retryable abort.
    AbortInBody,
    /// The commit lands, and its reply is lost.
    UnknownAfterCommit,
    /// The commit never lands, and its reply is lost.
    UnknownWithoutCommit,
}

/// Native attempts with scripted faults, one per `begin`.
struct Scripted {
    /// The native backend the attempts run on.
    native: NativeStoreTxn,
    /// Faults for the next attempts, in order (then [`Fault::None`]).
    script: Mutex<VecDeque<Fault>>,
    /// Attempts begun.
    begun: AtomicUsize,
}

/// One scripted attempt.
struct ScriptedAttempt {
    /// The native attempt underneath.
    inner: Box<NativeAttempt>,
    /// What to do to it.
    fault: Fault,
}

impl Scripted {
    /// A backend on `store` whose next attempts suffer `script`, in order.
    fn new(store: &LibraryStore, script: &[Fault]) -> Arc<Self> {
        Arc::new(Self {
            native: NativeStoreTxn {
                db: store.db().clone(),
            },
            script: Mutex::new(script.iter().copied().collect()),
            begun: AtomicUsize::new(0),
        })
    }

    /// How many attempts have begun so far.
    fn begun(&self) -> usize {
        self.begun.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl StoreTxnBackend for Scripted {
    async fn begin(&self, _label: &str, _lifetime_ms: u32) -> Result<Box<dyn StoreTxnAttempt>> {
        self.begun.fetch_add(1, Ordering::SeqCst);
        let fault = self
            .script
            .lock()
            .expect("script")
            .pop_front()
            .unwrap_or(Fault::None);
        let inner = Box::new(self.native.open().await?);
        Ok(Box::new(ScriptedAttempt { inner, fault }))
    }
}

#[async_trait]
impl StoreTxnAttempt for ScriptedAttempt {
    fn transaction(&self) -> &StoreTransaction {
        self.inner.transaction()
    }

    fn is_retryable_abort(&self, err: &LibraryError) -> bool {
        self.fault == Fault::AbortInBody || self.inner.is_retryable_abort(err)
    }

    async fn commit(self: Box<Self>) -> StoreCommit {
        match self.fault {
            Fault::None | Fault::AbortInBody => self.inner.commit().await,
            Fault::AbortAtCommit => {
                self.inner.rollback().await;
                StoreCommit::Aborted {
                    retryable: true,
                    error: LibraryError::Unavailable("serialization failure (scripted)".into()),
                }
            }
            Fault::UnknownAfterCommit => match self.inner.commit().await {
                StoreCommit::Committed => StoreCommit::Unknown("reply lost (scripted)".into()),
                other => other,
            },
            Fault::UnknownWithoutCommit => {
                self.inner.rollback().await;
                StoreCommit::Unknown("reply lost (scripted)".into())
            }
        }
    }

    async fn rollback(self: Box<Self>) {
        self.inner.rollback().await;
    }
}

/// Inputs of the test operation.
#[derive(serde::Serialize)]
struct SlotInputs<'a> {
    /// Slot to insert.
    key: &'a str,
    /// Its bump.
    bump: i64,
}

/// The test operation: insert slot `key` with `bump` under `id`.
fn op(id: &StoreOperationId, key: &str, bump: i64) -> StoreOperation {
    StoreOperation::new("insert_slot", 1, id.clone(), &SlotInputs { key, bump }).expect("operation")
}

/// Runs [`op`] on `store`, counting body runs in `runs`.
async fn insert_slot(
    store: &LibraryStore,
    op: &StoreOperation,
    key: &str,
    bump: i64,
    runs: &Arc<AtomicUsize>,
) -> Result<super::StoreOutcome<i64>> {
    let runs = Arc::clone(runs);
    let key = key.to_string();
    store
        .run_store_transaction(
            op,
            move |tx: &StoreTransaction| -> StoreTxnFuture<'_, i64> {
                let runs = Arc::clone(&runs);
                let key = key.clone();
                Box::pin(async move {
                    runs.fetch_add(1, Ordering::SeqCst);
                    bookclerk_db_exec::execute_canonical(
                        tx,
                        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES (?, ?)",
                        [Value::from(key), Value::from(bump)],
                    )
                    .await
                    .map_err(LibraryError::Orm)?;
                    Ok(bump * 10)
                })
            },
        )
        .await
}

/// Committed rows of slot `key`.
async fn slot_rows(store: &LibraryStore, key: &str) -> usize {
    bookclerk_db_exec::query_canonical(
        store.db(),
        "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
        [Value::from(key)],
    )
    .await
    .expect("read slots")
    .len()
}

/// Whether a receipt for `id` committed.
async fn has_receipt(store: &LibraryStore, id: &StoreOperationId) -> bool {
    !bookclerk_db_exec::query_canonical(
        store.db(),
        "SELECT operation_id FROM bookclerk_receipts WHERE operation_id = ?",
        [Value::from(id.as_str())],
    )
    .await
    .expect("read receipts")
    .is_empty()
}

/// An in-process store on in-memory SQLite.
async fn store() -> LibraryStore {
    LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("in-memory library"),
    )
}

/// A scripted store.
async fn scripted(script: &[Fault]) -> (LibraryStore, Arc<Scripted>) {
    let base = store().await;
    let backend = Scripted::new(&base, script);
    (base.with_store_txn(backend.clone()), backend)
}

/// A second run of a committed id answers from its receipt, body unrun.
#[tokio::test]
async fn a_committed_operation_replays_from_its_receipt() {
    let store = store().await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let first = insert_slot(&store, &op(&id, "once", 4), "once", 4, &runs)
        .await
        .expect("first run");
    assert_eq!((first.value, first.replayed), (40, false));
    let again = insert_slot(&store, &op(&id, "once", 4), "once", 4, &runs)
        .await
        .expect("replay");
    assert_eq!((again.value, again.replayed), (40, true));
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the body ran once");
    assert_eq!(slot_rows(&store, "once").await, 1);
}

/// An id reused with other inputs is a conflict, not a replay.
#[tokio::test]
async fn an_operation_id_reused_for_other_inputs_is_refused() {
    let store = store().await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    insert_slot(&store, &op(&id, "first", 1), "first", 1, &runs)
        .await
        .expect("first run");
    let err = insert_slot(&store, &op(&id, "second", 2), "second", 2, &runs)
        .await
        .expect_err("same id, other inputs");
    assert!(matches!(err, LibraryError::Conflict(_)), "{err:?}");
    assert_eq!(slot_rows(&store, "second").await, 0);
}

/// A `BEGIN` the SQLite proxy could not run is answered at once, and its
/// fault does not outlive the attempt.
#[tokio::test]
async fn a_failed_begin_is_answered_and_leaves_the_task_clean() {
    let store = store().await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    crate::inject_begin_failures(1);
    let err = insert_slot(&store, &op(&id, "begin", 3), "begin", 3, &runs)
        .await
        .expect_err("the begin failed");
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
    assert_eq!(runs.load(Ordering::SeqCst), 0, "the body never ran");
    assert!(!has_receipt(&store, &id).await);
    let out = insert_slot(&store, &op(&id, "begin", 3), "begin", 3, &runs)
        .await
        .expect("the next call runs");
    assert!(!out.replayed);
    assert_eq!(slot_rows(&store, "begin").await, 1);
}

/// A retryable abort at commit runs the body again in a fresh attempt.
#[tokio::test]
async fn a_serialization_failure_at_commit_is_retried() {
    let (store, backend) = scripted(&[Fault::AbortAtCommit]).await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let out = insert_slot(
        &store,
        &op(&id, "retry-commit", 2),
        "retry-commit",
        2,
        &runs,
    )
    .await
    .expect("second attempt commits");
    assert!(!out.replayed);
    assert_eq!(backend.begun(), 2);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert_eq!(slot_rows(&store, "retry-commit").await, 1);
}

/// A retryable statement failure inside the body is retried the same way.
#[tokio::test]
async fn a_retryable_abort_in_the_body_is_retried() {
    let (store, backend) = scripted(&[Fault::AbortInBody]).await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&runs);
    let out = store
        .run_store_transaction(
            &op(&id, "retry-body", 3),
            move |tx: &StoreTransaction| -> StoreTxnFuture<'_, i64> {
                let counter = Arc::clone(&counter);
                Box::pin(async move {
                    if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                        // The script types this attempt's failures as a
                        // confirmed retryable abort.
                        return Err(LibraryError::Other(anyhow::anyhow!("aborted (scripted)")));
                    }
                    bookclerk_db_exec::execute_canonical(
                        tx,
                        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('retry-body', 3)",
                        [],
                    )
                    .await
                    .map_err(LibraryError::Orm)?;
                    Ok(3)
                })
            },
        )
        .await
        .expect("the second attempt commits");
    assert_eq!(out.value, 3);
    assert_eq!(backend.begun(), 2);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert_eq!(slot_rows(&store, "retry-body").await, 1);
}

/// A lost commit reply that did commit is answered from the receipt.
#[tokio::test]
async fn an_unknown_outcome_that_committed_resolves_from_the_receipt() {
    let (store, backend) = scripted(&[Fault::UnknownAfterCommit]).await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let out = insert_slot(&store, &op(&id, "landed", 5), "landed", 5, &runs)
        .await
        .expect("the receipt shows the commit landed");
    assert_eq!((out.value, out.replayed), (50, false));
    assert_eq!(
        backend.begun(),
        1,
        "an unknown outcome is never retried blind"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(slot_rows(&store, "landed").await, 1);
}

/// A lost commit reply that never committed is reported, then resumes.
#[tokio::test]
async fn an_unknown_outcome_without_a_commit_is_reported_then_resumed() {
    let (store, backend) = scripted(&[Fault::UnknownWithoutCommit]).await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let err = insert_slot(&store, &op(&id, "lost", 6), "lost", 6, &runs)
        .await
        .expect_err("nothing confirms the commit");
    match &err {
        LibraryError::OutcomeUnknown { operation_id, .. } => {
            assert_eq!(operation_id, id.as_str());
        }
        other => panic!("expected an unknown outcome, got {other:?}"),
    }
    assert_eq!(backend.begun(), 1, "no blind retry");
    assert!(!has_receipt(&store, &id).await);
    // Resume with the same operation id: the claim protocol runs it once.
    let resumed = StoreOperationId::parse(id.as_str()).expect("kept id");
    let out = insert_slot(&store, &op(&resumed, "lost", 6), "lost", 6, &runs)
        .await
        .expect("resume commits");
    assert_eq!(out.value, 60);
    assert_eq!(slot_rows(&store, "lost").await, 1);
    assert!(has_receipt(&store, &id).await);
}

/// A failure that is not retryable ends the operation on the first try.
#[tokio::test]
async fn a_failure_that_is_not_retryable_is_returned_at_once() {
    let (store, backend) = scripted(&[]).await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    bookclerk_db_exec::execute_canonical(
        store.db(),
        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('taken', 0)",
        [],
    )
    .await
    .expect("seed");
    let err = insert_slot(&store, &op(&id, "taken", 1), "taken", 1, &runs)
        .await
        .expect_err("a constraint error is not retried");
    assert!(matches!(err, LibraryError::Orm(_)), "{err:?}");
    assert_eq!(backend.begun(), 1);
    assert!(!has_receipt(&store, &id).await, "the claim rolled back");
}

/// Retries end at the attempt limit, and earlier at the deadline.
#[tokio::test]
async fn retries_stop_at_the_attempt_limit_and_the_deadline() {
    let (store, backend) = scripted(&[Fault::AbortAtCommit; 10]).await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let err = insert_slot(&store, &op(&id, "never", 1), "never", 1, &runs)
        .await
        .expect_err("every attempt aborts");
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
    assert_eq!(backend.begun(), super::STORE_TXN_MAX_ATTEMPTS as usize);

    let (store, backend) = scripted(&[Fault::AbortAtCommit; 10]).await;
    let short = op(&StoreOperationId::new(), "short", 1).with_deadline(Duration::from_millis(15));
    let err = insert_slot(&store, &short, "short", 1, &runs)
        .await
        .expect_err("the deadline ends the retries");
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
    assert!(
        backend.begun() < super::STORE_TXN_MAX_ATTEMPTS as usize,
        "{}",
        backend.begun()
    );
}

/// Ids are checked on parse, and fingerprints change with every input.
#[test]
fn operation_ids_are_validated_and_fingerprints_bind_the_inputs() {
    assert!(StoreOperationId::parse("op-1:a_b.c").is_ok());
    for bad in ["", "has space", "slash/", &"x".repeat(129)] {
        assert!(StoreOperationId::parse(bad).is_err(), "{bad:?}");
    }
    let id = StoreOperationId::new();
    assert_eq!(op(&id, "k", 1).fingerprint, op(&id, "k", 1).fingerprint);
    assert_ne!(op(&id, "k", 1).fingerprint, op(&id, "k", 2).fingerprint);
    let other = StoreOperation::new(
        "insert_slot",
        2,
        id.clone(),
        &SlotInputs { key: "k", bump: 1 },
    )
    .expect("v2");
    assert_ne!(
        other.fingerprint,
        op(&id, "k", 1).fingerprint,
        "the version is bound"
    );
    assert_eq!(op(&id, "k", 1).kind(), "store:insert_slot:v1");
    let long = op(&id, "k", 1).with_lifetime(Duration::from_secs(60));
    assert_eq!(long.lifetime_ms, super::STORE_TXN_MAX_MILLIS);
}

/// A receipt past its replay horizon frees its id for a new request.
#[tokio::test]
async fn a_receipt_past_its_horizon_is_reclaimed() {
    let store = store().await;
    let id = StoreOperationId::new();
    let runs = Arc::new(AtomicUsize::new(0));
    insert_slot(&store, &op(&id, "old", 1), "old", 1, &runs)
        .await
        .expect("first run");
    // Age the receipt past its replay horizon.
    bookclerk_db_exec::execute_canonical(
        store.db(),
        "UPDATE bookclerk_receipts SET expires_at = ? WHERE operation_id = ?",
        [
            Value::from("2000-01-01T00:00:00+00:00"),
            Value::from(id.as_str()),
        ],
    )
    .await
    .expect("age the receipt");
    let fresh = insert_slot(&store, &op(&id, "new", 2), "new", 2, &runs)
        .await
        .expect("an expired id runs again");
    assert_eq!((fresh.value, fresh.replayed), (20, false));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert_eq!(slot_rows(&store, "new").await, 1);
    let replay = insert_slot(&store, &op(&id, "new", 2), "new", 2, &runs)
        .await
        .expect("the new receipt answers");
    assert!(replay.replayed);
}

/// A receipt whose payload cannot be read fails rather than replaying.
#[tokio::test]
async fn an_unreadable_receipt_is_an_error_not_a_replay() {
    let store = store().await;
    let id = StoreOperationId::default();
    let operation = op(&id, "garbled", 2);
    assert_eq!(operation.id(), &id);
    let runs = Arc::new(AtomicUsize::new(0));
    insert_slot(&store, &operation, "garbled", 2, &runs)
        .await
        .expect("first run");
    bookclerk_db_exec::execute_canonical(
        store.db(),
        "UPDATE bookclerk_receipts SET payload = ? WHERE operation_id = ?",
        [Value::from("not json"), Value::from(id.as_str())],
    )
    .await
    .expect("garble the receipt");
    let err = insert_slot(&store, &operation, "garbled", 2, &runs)
        .await
        .expect_err("garbled receipt");
    assert!(matches!(err, LibraryError::Other(_)), "{err:?}");
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the body did not run again");
}

/// Inputs that differ only in map order fingerprint the same.
#[test]
fn fingerprints_ignore_map_order() {
    let id = StoreOperationId::new();
    let mut forward = std::collections::HashMap::new();
    let mut backward = std::collections::HashMap::new();
    for n in 0..32 {
        forward.insert(format!("k{n}"), n);
    }
    for n in (0..32).rev() {
        backward.insert(format!("k{n}"), n);
    }
    let a = StoreOperation::new("maps", 1, id.clone(), &forward).expect("a");
    let b = StoreOperation::new("maps", 1, id.clone(), &backward).expect("b");
    assert_eq!(a.fingerprint, b.fingerprint);
    assert_eq!(
        super::canonical_json(serde_json::json!({"b": [{"d": 1, "c": 2}], "a": null})).to_string(),
        r#"{"a":null,"b":[{"c":2,"d":1}]}"#
    );
}

/// A body still running at the deadline is rolled back, never committed.
#[tokio::test]
async fn a_body_still_running_at_the_deadline_is_rolled_back() {
    let store = store().await;
    let operation =
        op(&StoreOperationId::new(), "slow", 1).with_deadline(Duration::from_millis(50));
    let started = std::time::Instant::now();
    let err = store
        .run_store_transaction(
            &operation,
            |tx: &StoreTransaction| -> StoreTxnFuture<'_, i64> {
                Box::pin(async move {
                    bookclerk_db_exec::execute_canonical(
                        tx,
                        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES (?, ?)",
                        [Value::from("slow"), Value::from(1_i64)],
                    )
                    .await
                    .map_err(LibraryError::Orm)?;
                    std::future::pending::<()>().await;
                    Ok(1)
                })
            },
        )
        .await
        .expect_err("the deadline passes");
    assert!(matches!(err, LibraryError::Unavailable(_)), "{err:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cut off at the deadline"
    );
    assert_eq!(slot_rows(&store, "slow").await, 0);
}
