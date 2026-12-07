//! A PostgreSQL read view that ends while a statement is still running has
//! the server cancel that statement, and its connection is usable again
//! before the view's lane frees.

use super::*;

/// A one-connection pool on a fresh database, so a connection an expired
/// view left busy would block the next caller.
async fn one_connection_pool() -> sea_orm::DatabaseConnection {
    one_connection_pool_with_admin().await.0
}

/// [`one_connection_pool`], with an admin connection and the database's
/// name so a test can watch the pool's backend in `pg_stat_activity`.
async fn one_connection_pool_with_admin() -> (
    sea_orm::DatabaseConnection,
    sea_orm::DatabaseConnection,
    String,
) {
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
    let pool = sea_orm::Database::connect(opt)
        .await
        .expect("connect to the disposable database");
    (pool, admin, db_name)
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

/// Whether the pool's backend on `db_name` is still inside a transaction
/// (or running a statement), as the server sees it.
async fn backend_busy(admin: &sea_orm::DatabaseConnection, db_name: &str) -> bool {
    let row = admin
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT count(*)::bigint AS busy FROM pg_stat_activity \
             WHERE datname = $1 AND state <> 'idle'",
            [db_name.into()],
        ))
        .await
        .expect("pg_stat_activity")
        .expect("one row");
    row.try_get::<i64>("", "busy").expect("busy") > 0
}

/// A close whose rollback is still running when a lane-held view expires
/// frees the lane only once that rollback has finished: whoever takes the
/// lane next finds the view's connection out of its transaction.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_rollback_crossing_expiry_frees_the_lane_after_it_ends() {
    let (pool, admin, db_name) = one_connection_pool_with_admin().await;
    let lanes = Arc::new(Semaphore::new(1));
    let lane = LanePermit {
        _lane: Some(Arc::clone(&lanes).acquire_owned().await.expect("lane")),
    };
    let txn_id = spawn_txn_worker(
        pool.clone(),
        TxnPermit::Lane(lane),
        IsolationReq::ConsistentSnapshot,
        Some(std::time::Duration::from_millis(400)),
    )
    .await
    .expect("view");
    // The close starts 100 ms before expiry and its rollback is held for
    // 600 ms, so the view expires while the rollback is under way.
    PAUSED_ROLLBACKS
        .lock()
        .expect("paused rollbacks")
        .insert(txn_id.clone(), std::time::Duration::from_millis(600));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let closing = std::time::Instant::now();
    let watcher = {
        let lanes = Arc::clone(&lanes);
        let admin = admin.clone();
        let db_name = db_name.clone();
        tokio::spawn(async move {
            let _next = lanes.acquire().await.expect("lane");
            (closing.elapsed(), backend_busy(&admin, &db_name).await)
        })
    };
    guest_release_view(txn_id)
        .await
        .expect("closing a view at its expiry succeeds");
    let (freed_after, busy_when_freed) =
        tokio::time::timeout(std::time::Duration::from_secs(10), watcher)
            .await
            .expect("the view's lane frees")
            .expect("watcher");
    assert!(
        freed_after >= std::time::Duration::from_millis(550),
        "the lane freed {freed_after:?} into a 600 ms rollback"
    );
    assert!(
        !busy_when_freed,
        "the lane freed before the view's rollback finished"
    );
}
