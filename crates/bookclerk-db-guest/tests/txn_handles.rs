//! Transaction and snapshot handles on the SQLite library (BookclerkSQL v2).
//!
//! One file-backed library per test binary: the guest's library connection
//! is process-wide, so every scenario runs in order inside one test.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::time::Duration;

use bookclerk_db_guest::{
    guest_begin_transaction, guest_close_handle, guest_commit_transaction, guest_execute_on_handle,
    guest_execute_request, guest_open_snapshot, guest_rollback_transaction,
    inject_commit_outcome_unknown, set_connection, HandleConnection, SessionScope,
};
use bookclerk_plugin_abi::{
    AdapterExecuteRequest, DbPlanStatementKind, DbResultSelection, DbUnitHandle, DbValue,
    ExecuteRequest, PluginErrorCode, SnapshotOptions, TransactionOptions, TypedDbStatement,
};

/// Stamps a typed request with the host schema's type proofs.
fn stamp(req: ExecuteRequest) -> AdapterExecuteRequest {
    bookclerk_db_exec::stamp_adapter_execute(
        req,
        &bookclerk_library_schema::migrations::host_sql_type_env(),
    )
    .expect("stamp host proofs")
}

/// A one-statement request.
fn one(op: &str, sql: &str, kind: DbPlanStatementKind) -> AdapterExecuteRequest {
    let (max_rows, result_selection) = match kind {
        DbPlanStatementKind::Select => (10, DbResultSelection::Rows),
        _ => (0, DbResultSelection::AffectedRows),
    };
    stamp(ExecuteRequest {
        operation_id: op.into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: vec![],
            kind,
            max_rows,
            result_selection,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    })
}

/// Inserts the slot `key` with `bump`.
fn insert(key: &str, bump: i64) -> AdapterExecuteRequest {
    one(
        &format!("insert-{key}"),
        &format!("INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('{key}', {bump})"),
        DbPlanStatementKind::Execute,
    )
}

/// Reads the slot `key`'s bump.
fn read(key: &str) -> AdapterExecuteRequest {
    one(
        &format!("read-{key}"),
        &format!("SELECT bump FROM bookclerk_slots WHERE slot_key = '{key}'"),
        DbPlanStatementKind::Select,
    )
}

/// The bump of slot `key` in an autocommit read, if the row exists.
async fn committed_bump(key: &str) -> Option<i64> {
    let reply = guest_execute_request(read(key)).await.expect("read");
    reply.statements[0]
        .rows
        .first()
        .map(|row| match row.values.first() {
            Some(DbValue::Int64(n)) => *n,
            other => panic!("bump is an integer: {other:?}"),
        })
}

/// The number of rows a handle read of slot `key` sees.
async fn rows_on(scope: &SessionScope, handle: &DbUnitHandle, key: &str) -> usize {
    guest_execute_on_handle(scope, &handle.id, read(key))
        .await
        .expect("read on handle")
        .statements[0]
        .rows
        .len()
}

/// A transaction of `ms` milliseconds on the library.
async fn begin(scope: &SessionScope, ms: u32) -> DbUnitHandle {
    guest_begin_transaction(
        scope,
        HandleConnection::Library,
        TransactionOptions {
            lifetime_ms: ms,
            label: "test".into(),
        },
    )
    .await
    .expect("begin transaction")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transaction_and_snapshot_handles_on_the_sqlite_library() {
    let dir = std::env::temp_dir().join(format!("bookclerk-txn-{}", uuid::Uuid::new_v4()));
    let db = bookclerk_plugin_database_sqlite::open(&dir.join("library.db"))
        .await
        .expect("open library");
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host schema");
    set_connection(db.clone()).await;

    two_handles_in_one_session_are_independent().await;
    rollback_and_close_discard_the_writes().await;
    another_sessions_handles_are_not_found().await;
    a_snapshot_refuses_writes().await;
    an_expired_snapshot_answers_deadline_exceeded().await;
    an_expired_transaction_is_rolled_back().await;
    a_lost_commit_reply_is_outcome_unknown().await;
    dropping_a_session_rolls_back_its_handles().await;

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A snapshot and a transaction in one session: the transaction's writes
/// are invisible to the snapshot before and after its commit.
async fn two_handles_in_one_session_are_independent() {
    let scope = SessionScope::new();
    let snapshot = guest_open_snapshot(
        &scope,
        HandleConnection::Library,
        SnapshotOptions { lifetime_ms: 0 },
    )
    .await
    .expect("open snapshot");
    let txn = begin(&scope, 0).await;
    assert_ne!(snapshot.id, txn.id);
    guest_execute_on_handle(&scope, &txn.id, insert("pair", 1))
        .await
        .expect("write in the transaction");
    assert_eq!(rows_on(&scope, &txn, "pair").await, 1, "own write visible");
    assert_eq!(rows_on(&scope, &snapshot, "pair").await, 0);
    guest_commit_transaction(&scope, &txn.id)
        .await
        .expect("commit");
    assert_eq!(committed_bump("pair").await, Some(1));
    assert_eq!(
        rows_on(&scope, &snapshot, "pair").await,
        0,
        "the snapshot keeps the point in time it opened at"
    );
    guest_close_handle(&scope, &snapshot.id)
        .await
        .expect("close snapshot");
    let gone = guest_execute_on_handle(&scope, &txn.id, read("pair"))
        .await
        .expect_err("a committed handle is closed");
    assert_eq!(gone.code, PluginErrorCode::NotFound);
}

/// Rolling back, or closing, a transaction discards its writes; both are
/// idempotent.
async fn rollback_and_close_discard_the_writes() {
    let scope = SessionScope::new();
    let txn = begin(&scope, 0).await;
    guest_execute_on_handle(&scope, &txn.id, insert("rolled", 1))
        .await
        .expect("write");
    guest_rollback_transaction(&scope, &txn.id)
        .await
        .expect("rollback");
    guest_rollback_transaction(&scope, &txn.id)
        .await
        .expect("a second rollback is success");
    let closed = begin(&scope, 0).await;
    guest_execute_on_handle(&scope, &closed.id, insert("closed", 1))
        .await
        .expect("write");
    guest_close_handle(&scope, &closed.id)
        .await
        .expect("close rolls back");
    assert_eq!(committed_bump("rolled").await, None);
    assert_eq!(committed_bump("closed").await, None);
}

/// A handle id from another session is refused exactly like an id that was
/// never issued.
async fn another_sessions_handles_are_not_found() {
    let owner = SessionScope::new();
    let other = SessionScope::new();
    let txn = begin(&owner, 0).await;
    let forged = guest_execute_on_handle(&other, &txn.id, read("x"))
        .await
        .expect_err("cross-session execute");
    let never = guest_execute_on_handle(&other, "never-issued", read("x"))
        .await
        .expect_err("unknown id");
    assert_eq!(forged.code, PluginErrorCode::NotFound);
    assert_eq!(
        forged.message.replace(&txn.id, "<id>"),
        never.message.replace("never-issued", "<id>"),
        "no oracle for live ids"
    );
    let commit = guest_commit_transaction(&other, &txn.id)
        .await
        .expect_err("cross-session commit");
    assert_eq!(commit.code, PluginErrorCode::NotFound);
    guest_rollback_transaction(&other, &txn.id)
        .await
        .expect("an id this session does not hold rolls back nothing");
    guest_execute_on_handle(&owner, &txn.id, insert("owned", 1))
        .await
        .expect("the owner's handle still works");
    guest_commit_transaction(&owner, &txn.id)
        .await
        .expect("commit");
    assert_eq!(committed_bump("owned").await, Some(1));
}

/// A snapshot runs `SELECT` only.
async fn a_snapshot_refuses_writes() {
    let scope = SessionScope::new();
    let snapshot = guest_open_snapshot(
        &scope,
        HandleConnection::Library,
        SnapshotOptions { lifetime_ms: 0 },
    )
    .await
    .expect("open snapshot");
    let err = guest_execute_on_handle(&scope, &snapshot.id, insert("snap-write", 1))
        .await
        .expect_err("a snapshot never writes");
    assert_eq!(err.code, PluginErrorCode::InvalidParams);
    // A `SELECT` that discards its rows would run as an execute: refused
    // before it reaches the engine, the same on every engine.
    let discard = stamp(ExecuteRequest {
        operation_id: "snap-discard".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: "SELECT bump FROM bookclerk_slots".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Select,
            max_rows: 0,
            result_selection: DbResultSelection::Discard,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    });
    let err = guest_execute_on_handle(&scope, &snapshot.id, discard)
        .await
        .expect_err("a snapshot returns rows");
    assert_eq!(err.code, PluginErrorCode::InvalidParams);
    assert!(err.message.contains("selects rows"), "{}", err.message);
    let commit = guest_commit_transaction(&scope, &snapshot.id)
        .await
        .expect_err("a snapshot does not commit");
    assert_eq!(commit.code, PluginErrorCode::InvalidParams);
    guest_close_handle(&scope, &snapshot.id)
        .await
        .expect("close");
}

/// Past its lifetime a snapshot answers `deadline_exceeded`, not `internal`.
async fn an_expired_snapshot_answers_deadline_exceeded() {
    let scope = SessionScope::new();
    let snapshot = guest_open_snapshot(
        &scope,
        HandleConnection::Library,
        SnapshotOptions { lifetime_ms: 150 },
    )
    .await
    .expect("open snapshot");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let late = guest_execute_on_handle(&scope, &snapshot.id, read("snap-expired"))
        .await
        .expect_err("refused after expiry");
    assert_eq!(late.code, PluginErrorCode::DeadlineExceeded, "{late:?}");
}

/// Past its lifetime a transaction is rolled back and refuses statements
/// and commit.
async fn an_expired_transaction_is_rolled_back() {
    let scope = SessionScope::new();
    let txn = begin(&scope, 150).await;
    guest_execute_on_handle(&scope, &txn.id, insert("expired", 1))
        .await
        .expect("write before expiry");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let late = guest_execute_on_handle(&scope, &txn.id, read("expired"))
        .await
        .expect_err("refused after expiry");
    assert_eq!(late.code, PluginErrorCode::DeadlineExceeded, "{late:?}");
    let commit = guest_commit_transaction(&scope, &txn.id)
        .await
        .expect_err("no commit after expiry");
    assert_ne!(commit.code, PluginErrorCode::OutcomeUnknown, "{commit:?}");
    assert_eq!(committed_bump("expired").await, None);
    // Commit as the first call after expiry answers the expiry too.
    let txn = begin(&scope, 150).await;
    guest_execute_on_handle(&scope, &txn.id, insert("expired-commit", 1))
        .await
        .expect("write before expiry");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let commit = guest_commit_transaction(&scope, &txn.id)
        .await
        .expect_err("no commit after expiry");
    assert_eq!(commit.code, PluginErrorCode::DeadlineExceeded, "{commit:?}");
    assert_eq!(committed_bump("expired-commit").await, None);
    // The writer is free again.
    let next = begin(&scope, 0).await;
    guest_rollback_transaction(&scope, &next.id)
        .await
        .expect("rollback");
}

/// A commit whose reply is lost answers `outcome_unknown`, never an abort,
/// and the write it carried is durable.
async fn a_lost_commit_reply_is_outcome_unknown() {
    let scope = SessionScope::new();
    let txn = begin(&scope, 0).await;
    guest_execute_on_handle(&scope, &txn.id, insert("lost-reply", 7))
        .await
        .expect("write");
    inject_commit_outcome_unknown(1);
    let err = guest_commit_transaction(&scope, &txn.id)
        .await
        .expect_err("the reply is lost");
    assert_eq!(err.code, PluginErrorCode::OutcomeUnknown, "{err:?}");
    assert_eq!(
        committed_bump("lost-reply").await,
        Some(7),
        "the commit landed; only a receipt read can tell"
    );
}

/// When the host's session goes away, the adapter rolls back every handle
/// still open and frees its connection.
async fn dropping_a_session_rolls_back_its_handles() {
    let scope = SessionScope::new();
    let txn = begin(&scope, 5_000).await;
    guest_execute_on_handle(&scope, &txn.id, insert("abandoned", 1))
        .await
        .expect("write");
    drop(scope);
    let fresh = SessionScope::new();
    // The rollback runs in the background; the next writer gets in well
    // before the abandoned transaction's lifetime would end it.
    let next = tokio::time::timeout(Duration::from_secs(3), async { begin(&fresh, 0).await })
        .await
        .expect("the abandoned transaction released the writer");
    guest_rollback_transaction(&fresh, &next.id)
        .await
        .expect("rollback");
    assert_eq!(committed_bump("abandoned").await, None);
}
