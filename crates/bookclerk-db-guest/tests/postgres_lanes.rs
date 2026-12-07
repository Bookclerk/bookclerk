//! PostgreSQL library work runs in lanes, not behind one process-wide gate.
//!
//! These tests need a disposable PostgreSQL server
//! (`BOOKCLERK_TEST_POSTGRES_URL`); CI runs them in the `postgres` job. Each
//! creates its own database, so they never touch another test's data.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bookclerk_db_guest::{
    guest_close_handle, guest_execute_on_handle, guest_execute_request, guest_execute_request_on,
    guest_open_read_view, guest_open_read_view_in_lanes, host_session_in_lanes, set_connection,
    ConnectionLanes,
};
use bookclerk_plugin_abi::{
    AdapterExecuteRequest, DbPlanStatementKind, DbResultSelection, ExecuteReply, ExecuteRequest,
    HostAdapterDatabaseSession, PluginError, PluginErrorCode, TypedDbStatement,
};
use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

/// Answers the server URL the test databases are created on.
///
/// # Panics
///
/// Panics when `BOOKCLERK_TEST_POSTGRES_URL` is unset or empty.
fn postgres_test_url() -> String {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .expect("BOOKCLERK_TEST_POSTGRES_URL is required to run postgres lane tests");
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

/// Runs one statement on `conn`, panicking on failure.
async fn exec(conn: &impl ConnectionTrait, sql: &str) {
    conn.execute_raw(Statement::from_string(DbBackend::Postgres, sql.to_owned()))
        .await
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
}

/// Stamps a typed request with the host schema's type proofs.
fn stamp(req: ExecuteRequest) -> AdapterExecuteRequest {
    bookclerk_db_exec::stamp_adapter_execute(
        req,
        &bookclerk_library::migrations::host_sql_type_env(),
    )
    .expect("stamp host proofs")
}

/// Runs a typed request as one library batch.
async fn run(req: ExecuteRequest) -> Result<ExecuteReply, PluginError> {
    guest_execute_request(stamp(req)).await
}

/// Builds a one-statement read request returning at most ten rows.
fn select(op: &str, sql: &str) -> ExecuteRequest {
    ExecuteRequest {
        operation_id: op.into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Select,
            max_rows: 10,
            result_selection: DbResultSelection::Rows,
        }],
        deadline_unix_ms: 0,
    }
}

/// Builds a one-statement write request.
fn write(op: &str, sql: &str) -> ExecuteRequest {
    ExecuteRequest {
        operation_id: op.into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::AffectedRows,
        }],
        deadline_unix_ms: 0,
    }
}

/// Answers the Unix time in milliseconds `ms` from now.
fn unix_ms_after(ms: u64) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_millis();
    u64::try_from(now).expect("milliseconds fit u64") + ms
}

/// Library batches overlap on PostgreSQL, a read view holds one lane rather
/// than the library, and a batch that waits for a lane past its deadline
/// fails before it reaches the database.
///
/// The pool has four connections, so the guest runs two lanes. Before the
/// lanes, the guest's process-wide gate held every batch behind the one
/// waiting on a lock, and a read view held the gate until it closed.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_library_work_overlaps_in_lanes() {
    let url = postgres_test_url();
    let db_name = format!("lanes_{}", uuid::Uuid::new_v4().simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect to BOOKCLERK_TEST_POSTGRES_URL");
    exec(&admin, &format!("CREATE DATABASE {db_name}")).await;
    let db_url = postgres_url_with_db(&url, &db_name);
    let mut opt = sea_orm::ConnectOptions::new(db_url.clone());
    opt.max_connections(4);
    let db = sea_orm::Database::connect(opt)
        .await
        .expect("connect to the test database");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("host schema");
    set_connection(db).await;
    let outsider = sea_orm::Database::connect(db_url.as_str())
        .await
        .expect("second client");

    // 1. A batch waiting on a lock another client holds does not hold up a
    //    write and a read on another table.
    let held = outsider.begin().await.expect("outsider begin");
    exec(&held, "LOCK TABLE accounts IN ACCESS EXCLUSIVE MODE").await;
    let blocked = run(select("blocked", "SELECT account_id FROM accounts"));
    tokio::pin!(blocked);
    tokio::select! {
        out = &mut blocked => panic!("the locked read must wait: {out:?}"),
        () = tokio::time::sleep(Duration::from_millis(300)) => {}
    }
    let others = async {
        run(write(
            "free-write",
            "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('lanes', 1)",
        ))
        .await
        .expect("a write on another table runs beside the waiting read");
        let read = run(select(
            "free-read",
            "SELECT bump FROM bookclerk_slots WHERE slot_key = 'lanes'",
        ))
        .await
        .expect("a read on another table runs beside the waiting read");
        assert_eq!(read.statements[0].rows.len(), 1, "{read:?}");
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::select! {
            biased;
            () = others => {}
            out = &mut blocked => panic!("the locked read ended early: {out:?}"),
        }
    })
    .await
    .expect("batches on other tables must not queue behind the waiting one");
    held.rollback().await.expect("release the lock");
    blocked
        .await
        .expect("the locked read finishes once the lock goes");

    // 2. A read view holds one lane: a write commits beside it, and the view
    //    keeps its own snapshot. PostgreSQL fixes a REPEATABLE READ snapshot
    //    at its first read, so the view reads once before the write.
    let view = guest_open_read_view(None).await.expect("read view");
    let view_sql = "SELECT bump FROM bookclerk_slots WHERE slot_key = 'view'";
    let first = guest_execute_on_handle(&view.id, stamp(select("view-1", view_sql)))
        .await
        .expect("first read on the view");
    assert!(first.statements[0].rows.is_empty(), "{first:?}");
    tokio::time::timeout(
        Duration::from_secs(10),
        run(write(
            "beside-view",
            "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('view', 7)",
        )),
    )
    .await
    .expect("a write must not wait for an open read view")
    .expect("write");
    let seen = guest_execute_on_handle(&view.id, stamp(select("view-2", view_sql)))
        .await
        .expect("second read on the view");
    assert!(
        seen.statements[0].rows.is_empty(),
        "the view reads its snapshot from before the write: {seen:?}"
    );

    // 3. With both lanes held by read views, a batch whose deadline passes
    //    while it waits fails with deadline_exceeded and never runs.
    let second = guest_open_read_view(None).await.expect("second read view");
    let mut late = write(
        "late",
        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('late', 1)",
    );
    late.deadline_unix_ms = unix_ms_after(300);
    let err = run(late)
        .await
        .expect_err("no lane frees up before the deadline");
    assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
    // A third view waits for a lane (bounded) and opens once one frees up.
    let third = guest_open_read_view(None);
    tokio::pin!(third);
    tokio::select! {
        out = &mut third => panic!("a third view must wait for a lane: {out:?}"),
        () = tokio::time::sleep(Duration::from_millis(300)) => {}
    }
    guest_close_handle(&view.id).await.expect("close view");
    let third = tokio::time::timeout(Duration::from_secs(10), third)
        .await
        .expect("the third view opens once a lane frees up")
        .expect("third view");
    guest_close_handle(&second.id).await.expect("close view");
    guest_close_handle(&third.id).await.expect("close view");
    let after = run(select(
        "after",
        "SELECT bump FROM bookclerk_slots WHERE slot_key = 'late'",
    ))
    .await
    .expect("read once lanes are free");
    assert!(
        after.statements[0].rows.is_empty(),
        "the expired batch never ran: {after:?}"
    );
}

/// A binding's dedicated connection gets lanes sized to its own pool, and a
/// read view on it holds one: with two pooled connections there is one
/// lane, so a batch through the binding's host session that waits for it
/// past its deadline fails before it runs, a second view waits for it, and
/// both run once the view closes.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_binding_batches_share_the_binding_lanes() {
    let url = postgres_test_url();
    let db_name = format!("binding_lanes_{}", uuid::Uuid::new_v4().simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect to BOOKCLERK_TEST_POSTGRES_URL");
    exec(&admin, &format!("CREATE DATABASE {db_name}")).await;
    let mut opt = sea_orm::ConnectOptions::new(postgres_url_with_db(&url, &db_name));
    opt.max_connections(2);
    let binding = sea_orm::Database::connect(opt)
        .await
        .expect("connect to the binding database");
    bookclerk_library::apply_host_schema(&binding)
        .await
        .expect("host schema");
    let lanes = ConnectionLanes::for_connection(&binding);

    let host = host_session_in_lanes(binding.clone(), lanes.clone());
    let view = guest_open_read_view_in_lanes(binding.clone(), &lanes)
        .await
        .expect("read view on the binding");
    let mut late = write(
        "binding-late",
        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('late', 1)",
    );
    late.deadline_unix_ms = unix_ms_after(300);
    let err = host
        .execute(stamp(late.clone()))
        .await
        .expect_err("the view holds the binding's only lane");
    assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");

    // A second view waits for the lane and opens once the first closes.
    let second = guest_open_read_view_in_lanes(binding.clone(), &lanes);
    tokio::pin!(second);
    tokio::select! {
        out = &mut second => panic!("a second view must wait for the lane: {out:?}"),
        () = tokio::time::sleep(Duration::from_millis(300)) => {}
    }
    guest_close_handle(&view.id).await.expect("close view");
    let second = tokio::time::timeout(Duration::from_secs(10), second)
        .await
        .expect("the second view opens once the lane frees up")
        .expect("second view");
    guest_close_handle(&second.id).await.expect("close view");

    late.deadline_unix_ms = unix_ms_after(10_000);
    host.execute(stamp(late))
        .await
        .expect("the batch runs through the session once the lane is free");
    let rows = guest_execute_request_on(
        &binding,
        stamp(select(
            "binding-after",
            "SELECT bump FROM bookclerk_slots WHERE slot_key = 'late'",
        )),
    )
    .await
    .expect("read on the binding");
    assert_eq!(rows.statements[0].rows.len(), 1, "{rows:?}");
}
