//! A PostgreSQL read view that ends while a statement is still running has
//! the server cancel that statement, and its connection is usable again
//! before the view's lane frees.

use super::*;

/// A one-connection pool on a fresh database, so a connection an expired
/// view left busy would block the next caller.
async fn one_connection_pool() -> sea_orm::DatabaseConnection {
    let url = postgres_test_url();
    let db_name = format!("view_{}", uuid::Uuid::new_v4().simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect to BOOKCLERK_TEST_POSTGRES_URL");
    postgres_exec(&admin, &format!("CREATE DATABASE {db_name}")).await;
    let mut opt = sea_orm::ConnectOptions::new(postgres_url_with_db(&url, &db_name));
    opt.max_connections(1);
    opt.min_connections(1);
    opt.acquire_timeout(std::time::Duration::from_secs(60));
    sea_orm::Database::connect(opt)
        .await
        .expect("connect to the disposable database")
}

/// A statement that would run forever on a view is cancelled by the server
/// at the view's end, and the view's one connection then serves the next
/// caller at once.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_an_expired_view_frees_its_connection_mid_statement() {
    let pool = one_connection_pool().await;
    let txn_id = spawn_txn_worker(
        pool.clone(),
        TxnPermit::Own,
        IsolationReq::ConsistentSnapshot,
        Some(std::time::Duration::from_millis(1500)),
    )
    .await
    .expect("view");
    let mut request = stamp_req(typed_select(
        "endless",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
         SELECT count(*) AS c FROM n",
    ))
    .expect("stamp");
    request.isolation = IsolationReq::NestedSavepoint;
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        guest_execute_atomic_on_txn_envelope(txn_id.clone(), request),
    )
    .await
    .expect("the view's end must stop the statement");
    assert!(outcome.is_err(), "{outcome:?}");
    // The worker ends once its rollback has run, so the connection is back
    // in the pool, idle, for the next caller.
    let started = std::time::Instant::now();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        pool.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT 1 AS one".to_string(),
        )),
    )
    .await
    .expect("the view's connection must be usable again")
    .expect("query after the view");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    guest_release_view(txn_id)
        .await
        .expect("closing the expired view succeeds");
}
