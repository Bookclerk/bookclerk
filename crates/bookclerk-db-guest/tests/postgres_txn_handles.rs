//! Transaction and snapshot handles on the PostgreSQL library (BookclerkSQL
//! v2): independent handles overlap, a serialization failure is a typed
//! retryable abort, and a lost commit reply is an unknown outcome.
//!
//! These tests need a disposable PostgreSQL server
//! (`BOOKCLERK_TEST_POSTGRES_URL`); CI runs them in the `postgres` job. The
//! test creates its own database, so it never touches another test's data.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::time::Duration;

use bookclerk_db_guest::{
    guest_begin_transaction, guest_close_handle, guest_commit_transaction, guest_execute_on_handle,
    guest_execute_request, guest_open_snapshot, guest_rollback_transaction,
    inject_commit_outcome_unknown, set_connection, HandleConnection, SessionScope,
};
use bookclerk_plugin_abi::{
    AdapterExecuteRequest, DbPlanStatementKind, DbResultSelection, DbUnitHandle, ExecuteRequest,
    PluginErrorCode, SnapshotOptions, TransactionOptions, TypedDbStatement,
};
use sea_orm::{ConnectionTrait, DbBackend, Statement};

/// Answers the server URL the test database is created on.
///
/// # Panics
///
/// Panics when `BOOKCLERK_TEST_POSTGRES_URL` is unset or empty.
fn postgres_test_url() -> String {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .expect("BOOKCLERK_TEST_POSTGRES_URL is required to run postgres handle tests");
    assert!(
        !url.trim().is_empty(),
        "BOOKCLERK_TEST_POSTGRES_URL is empty"
    );
    url
}

/// Answers `url` with its database path replaced by `db_name`, keeping any
/// query string.
fn postgres_url_with_db(url: &str, db_name: &str) -> String {
    let trimmed = url.trim();
    let (base, query) = match trimmed.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (trimmed, None),
    };
    let slash = base.rfind('/').expect("the URL names a database");
    let head = &base[..slash];
    match query {
        Some(q) => format!("{head}/{db_name}?{q}"),
        None => format!("{head}/{db_name}"),
    }
}

/// A one-statement request stamped with the host schema's type proofs.
fn one(op: &str, sql: &str, kind: DbPlanStatementKind) -> AdapterExecuteRequest {
    let (max_rows, result_selection) = match kind {
        DbPlanStatementKind::Select => (10, DbResultSelection::Rows),
        _ => (0, DbResultSelection::AffectedRows),
    };
    bookclerk_db_exec::stamp_adapter_execute(
        ExecuteRequest {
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
        },
        &bookclerk_library_schema::migrations::host_sql_type_env(),
    )
    .expect("stamp host proofs")
}

/// Inserts slot `key` with `bump`.
fn insert(key: &str, bump: i64) -> AdapterExecuteRequest {
    one(
        &format!("insert-{key}"),
        &format!("INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('{key}', {bump})"),
        DbPlanStatementKind::Execute,
    )
}

/// Reads slot `key`.
fn read(key: &str) -> AdapterExecuteRequest {
    one(
        &format!("read-{key}"),
        &format!("SELECT bump FROM bookclerk_slots WHERE slot_key = '{key}'"),
        DbPlanStatementKind::Select,
    )
}

/// Rows of slot `key` in an autocommit read.
async fn committed_rows(key: &str) -> usize {
    guest_execute_request(read(key))
        .await
        .expect("read")
        .statements[0]
        .rows
        .len()
}

/// A serializable transaction on the library.
async fn begin(scope: &SessionScope, ms: u32) -> DbUnitHandle {
    guest_begin_transaction(
        scope,
        HandleConnection::Library,
        TransactionOptions {
            lifetime_ms: ms,
            label: "pg-test".into(),
        },
    )
    .await
    .expect("begin transaction")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_transaction_and_snapshot_handles() {
    let url = postgres_test_url();
    let db_name = format!("handles_{}", uuid::Uuid::new_v4().simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect to BOOKCLERK_TEST_POSTGRES_URL");
    admin
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("CREATE DATABASE {db_name}"),
        ))
        .await
        .expect("create the test database");
    let mut opt = sea_orm::ConnectOptions::new(postgres_url_with_db(&url, &db_name));
    opt.max_connections(4)
        .acquire_timeout(Duration::from_secs(5));
    let db = sea_orm::Database::connect(opt)
        .await
        .expect("connect to the test database");
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host schema");
    set_connection(db).await;

    independent_handles_overlap().await;
    write_skew_aborts_with_a_typed_retryable_error().await;
    a_snapshot_is_fixed_when_it_opens().await;
    a_lost_commit_reply_is_outcome_unknown().await;
}

/// Two transactions of one session run at once on separate connections:
/// one holding a row lock does not hold up the other's commit.
async fn independent_handles_overlap() {
    let scope = SessionScope::new();
    guest_execute_request(insert("held", 1))
        .await
        .expect("seed");
    let first = begin(&scope, 5_000).await;
    guest_execute_on_handle(
        &scope,
        &first.id,
        one(
            "lock-held",
            "UPDATE bookclerk_slots SET bump = 2 WHERE slot_key = 'held'",
            DbPlanStatementKind::Execute,
        ),
    )
    .await
    .expect("the first transaction locks its row");
    let second = begin(&scope, 5_000).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        guest_execute_on_handle(&scope, &second.id, insert("beside", 1))
            .await
            .expect("an unrelated write");
        guest_commit_transaction(&scope, &second.id)
            .await
            .expect("commit beside the open transaction");
    })
    .await
    .expect("independent handles must not serialize");
    assert_eq!(committed_rows("beside").await, 1);
    guest_commit_transaction(&scope, &first.id)
        .await
        .expect("commit the first");
}

/// Classic write skew under `SERIALIZABLE`: both transactions read both
/// rows and each updates one. PostgreSQL aborts one of them, at its write
/// or at commit, and the adapter answers `transaction_aborted` (retryable),
/// never a plain failure or an unknown outcome.
async fn write_skew_aborts_with_a_typed_retryable_error() {
    let scope = SessionScope::new();
    guest_execute_request(insert("skew-a", 1))
        .await
        .expect("seed a");
    guest_execute_request(insert("skew-b", 1))
        .await
        .expect("seed b");
    let both = || {
        one(
            "read-both",
            "SELECT bump FROM bookclerk_slots WHERE slot_key IN ('skew-a', 'skew-b')",
            DbPlanStatementKind::Select,
        )
    };
    let t1 = begin(&scope, 5_000).await;
    let t2 = begin(&scope, 5_000).await;
    for t in [&t1, &t2] {
        guest_execute_on_handle(&scope, &t.id, both())
            .await
            .expect("read both rows");
    }
    let update = |key: &str| {
        one(
            &format!("update-{key}"),
            &format!("UPDATE bookclerk_slots SET bump = 0 WHERE slot_key = '{key}'"),
            DbPlanStatementKind::Execute,
        )
    };
    guest_execute_on_handle(&scope, &t1.id, update("skew-a"))
        .await
        .expect("t1 writes a");
    let t2_write = guest_execute_on_handle(&scope, &t2.id, update("skew-b")).await;
    guest_commit_transaction(&scope, &t1.id)
        .await
        .expect("the first committer wins");
    let aborted = match t2_write {
        Err(err) => err,
        Ok(_) => guest_commit_transaction(&scope, &t2.id)
            .await
            .expect_err("the second must not commit"),
    };
    assert_eq!(
        aborted.code,
        PluginErrorCode::TransactionAborted,
        "{aborted:?}"
    );
    // The handle is gone; rolling it back again is still success.
    guest_rollback_transaction(&scope, &t2.id)
        .await
        .expect("rollback after abort");
}

/// A snapshot sees the database as it was when `openSnapshot` returned,
/// even before its first read.
async fn a_snapshot_is_fixed_when_it_opens() {
    let scope = SessionScope::new();
    let snapshot = guest_open_snapshot(
        &scope,
        HandleConnection::Library,
        SnapshotOptions { lifetime_ms: 0 },
    )
    .await
    .expect("open snapshot");
    guest_execute_request(insert("after-snapshot", 1))
        .await
        .expect("commit outside the snapshot");
    let seen = guest_execute_on_handle(&scope, &snapshot.id, read("after-snapshot"))
        .await
        .expect("read on the snapshot");
    assert!(seen.statements[0].rows.is_empty(), "{seen:?}");
    guest_close_handle(&scope, &snapshot.id)
        .await
        .expect("close");
}

/// A commit whose reply is lost answers `outcome_unknown`, and the write
/// is durable.
async fn a_lost_commit_reply_is_outcome_unknown() {
    let scope = SessionScope::new();
    let txn = begin(&scope, 0).await;
    guest_execute_on_handle(&scope, &txn.id, insert("lost", 1))
        .await
        .expect("write");
    inject_commit_outcome_unknown(1);
    let err = guest_commit_transaction(&scope, &txn.id)
        .await
        .expect_err("reply lost");
    assert_eq!(err.code, PluginErrorCode::OutcomeUnknown, "{err:?}");
    assert_eq!(committed_rows("lost").await, 1);
}
