//! Connection budget tests against a disposable PostgreSQL
//! (`BOOKCLERK_TEST_POSTGRES_URL`): constrained budgets make progress without
//! deadlock or acquire timeouts, and never open more server connections than
//! they allow.

#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bookclerk_plugin_abi::PostgresConnectionBudget;
use bookclerk_plugin_database_postgres::{
    drop_binding, open, open_binding, BindingPool, ConnectionBudget,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbErr, Statement};

/// The disposable server's URL.
fn postgres_test_url() -> String {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap_or_else(|_| {
        panic!(
            "BOOKCLERK_TEST_POSTGRES_URL is required to run postgres budget tests \
             (CI sets BOOKCLERK_REQUIRE_POSTGRES_TESTS=1)"
        )
    });
    assert!(
        !url.trim().is_empty(),
        "BOOKCLERK_TEST_POSTGRES_URL is empty"
    );
    url
}

/// A name no other run uses (database names and `application_name`).
fn unique(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    format!("{prefix}_{}_{nanos}", std::process::id())
        .chars()
        .take(60)
        .collect()
}

/// A budget whose connections report `app` as their `application_name`.
fn budget(app: &str, settings: PostgresConnectionBudget) -> Arc<ConnectionBudget> {
    ConnectionBudget::new(settings, app).expect("valid budget")
}

/// Server connections that report one of `apps` right now.
async fn open_connections(admin: &DatabaseConnection, apps: &[&str]) -> i64 {
    let list = apps
        .iter()
        .map(|a| format!("'{a}'"))
        .collect::<Vec<_>>()
        .join(",");
    let row = admin
        .query_one_raw(Statement::from_string(
            admin.get_database_backend(),
            format!(
                "SELECT count(*)::bigint AS n FROM pg_stat_activity \
                 WHERE application_name IN ({list})"
            ),
        ))
        .await
        .expect("count connections")
        .expect("one row");
    row.try_get("", "n").expect("n")
}

/// Samples [`open_connections`] until `stop`, keeping the highest count.
fn watch_peak(
    admin: DatabaseConnection,
    apps: Vec<String>,
    stop: Arc<AtomicBool>,
) -> (Arc<AtomicI64>, tokio::task::JoinHandle<()>) {
    let peak = Arc::new(AtomicI64::new(0));
    let seen = Arc::clone(&peak);
    let task = tokio::spawn(async move {
        let apps: Vec<&str> = apps.iter().map(String::as_str).collect();
        while !stop.load(Ordering::Relaxed) {
            let n = open_connections(&admin, &apps).await;
            seen.fetch_max(n, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    (peak, task)
}

/// Runs one query through a lease on `pool`.
async fn query_binding(budget: &ConnectionBudget, pool: &BindingPool) -> Result<i32, DbErr> {
    let lease = pool.lease(budget.deadline(0)).await?;
    let conn = lease.connection();
    let row = conn
        .query_one_raw(Statement::from_string(
            conn.get_database_backend(),
            "SELECT 1::int AS one, pg_sleep(0.01)::text AS _slept",
        ))
        .await?
        .expect("one row");
    row.try_get("", "one")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_budget_a_one_connection_budget_serves_the_library_and_refuses_bindings_at_once() {
    let url = postgres_test_url();
    let app = unique("bc_one");
    let b = budget(
        &app,
        PostgresConnectionBudget {
            max: 1,
            library: 1,
            maintenance: 0,
            listener: 0,
            ..PostgresConnectionBudget::default()
        },
    );
    let library = open(&b, &url).await.expect("library on one connection");
    let admin = Database::connect(url.as_str()).await.expect("admin");
    let stop = Arc::new(AtomicBool::new(false));
    let (peak, watcher) = watch_peak(admin.clone(), vec![app.clone()], Arc::clone(&stop));
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let library = library.clone();
        tasks.push(tokio::spawn(async move {
            library
                .query_one_raw(Statement::from_string(
                    library.get_database_backend(),
                    "SELECT pg_sleep(0.005)::text AS slept",
                ))
                .await
        }));
    }
    for task in tasks {
        task.await
            .unwrap()
            .expect("library query on a one-connection pool");
    }
    stop.store(true, Ordering::Relaxed);
    watcher.await.unwrap();
    assert!(peak.load(Ordering::Relaxed) <= 1, "peak {peak:?}");

    let started = std::time::Instant::now();
    let err = open_binding(&b, &url, &unique("pb_one"))
        .await
        .map(|_| ())
        .expect_err("no room for maintenance or bindings");
    assert!(
        err.to_string().contains("[database.postgres.connections]"),
        "{err}"
    );
    assert!(started.elapsed() < Duration::from_secs(1), "fails at once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_budget_many_bindings_share_a_small_budget_without_timeouts() {
    let url = postgres_test_url();
    let app = unique("bc_many");
    let settings = PostgresConnectionBudget {
        max: 4,
        library: 1,
        per_binding: 2,
        maintenance: 1,
        listener: 0,
        idle_timeout_secs: 1,
        acquire_timeout_secs: 20,
    };
    let b = budget(&app, settings);
    let _library = open(&b, &url).await.expect("library");
    let names: Vec<String> = (0..6).map(|i| unique(&format!("pb_many{i}"))).collect();
    let mut pools = Vec::new();
    for name in &names {
        pools.push(open_binding(&b, &url, name).await.expect("open binding"));
    }
    let admin = Database::connect(url.as_str()).await.expect("admin");
    let stop = Arc::new(AtomicBool::new(false));
    let (peak, watcher) = watch_peak(admin.clone(), vec![app.clone()], Arc::clone(&stop));
    let mut tasks = Vec::new();
    for pool in &pools {
        for _ in 0..2 {
            let (b, pool) = (Arc::clone(&b), pool.clone());
            tasks.push(tokio::spawn(async move {
                for _ in 0..5 {
                    assert_eq!(query_binding(&b, &pool).await?, 1);
                }
                Ok::<_, DbErr>(())
            }));
        }
    }
    for task in tasks {
        task.await.unwrap().expect("every binding makes progress");
    }
    stop.store(true, Ordering::Relaxed);
    watcher.await.unwrap();
    let peak = peak.load(Ordering::Relaxed);
    assert!(
        peak <= i64::from(settings.max),
        "peak {peak} over the budget"
    );
    drop(pools);
    for name in &names {
        drop_binding(&b, &url, name).await.expect("cleanup");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_budget_a_busy_binding_pool_is_never_closed_for_another() {
    let url = postgres_test_url();
    let app = unique("bc_busy");
    let b = budget(
        &app,
        PostgresConnectionBudget {
            max: 2,
            library: 1,
            per_binding: 1,
            maintenance: 0,
            listener: 0,
            idle_timeout_secs: 300,
            acquire_timeout_secs: 1,
        },
    );
    let _library = open(&b, &url).await.expect("library");
    let (name_a, name_b) = (unique("pb_busy_a"), unique("pb_busy_b"));
    let a = open_binding(&b, &url, &name_a).await.expect("binding a");
    let bb = open_binding(&b, &url, &name_b).await.expect("binding b");

    // A transaction on `a` keeps one of its connections checked out after
    // the lease ends, so `a` is in use and `b` cannot take its room.
    let lease = a.lease(b.deadline(0)).await.expect("lease a");
    let txn = sea_orm::TransactionTrait::begin(lease.connection())
        .await
        .expect("begin on a");
    drop(lease);
    let err = query_binding(&b, &bb)
        .await
        .expect_err("no room while a is busy");
    assert!(matches!(err, DbErr::ConnectionAcquire(_)), "{err}");

    // Once the transaction ends, `a` is idle and gives its room to `b`.
    txn.commit().await.expect("commit");
    assert_eq!(query_binding(&b, &bb).await.expect("b after a idles"), 1);
    assert_eq!(query_binding(&b, &a).await.expect("a reopens"), 1);
    drop((a, bb));
    for name in [&name_a, &name_b] {
        let cleanup = budget(
            &unique("bc_busy_cleanup"),
            PostgresConnectionBudget::default(),
        );
        drop_binding(&cleanup, &url, name).await.expect("cleanup");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_budget_two_nodes_stay_within_the_sum_of_their_budgets() {
    let url = postgres_test_url();
    let settings = PostgresConnectionBudget {
        max: 3,
        library: 1,
        per_binding: 1,
        maintenance: 1,
        listener: 0,
        idle_timeout_secs: 1,
        acquire_timeout_secs: 20,
    };
    let apps = [unique("bc_node1"), unique("bc_node2")];
    let nodes: Vec<_> = apps.iter().map(|app| budget(app, settings)).collect();
    let names: Vec<String> = (0..3).map(|i| unique(&format!("pb_nodes{i}"))).collect();
    let mut work = Vec::new();
    for node in &nodes {
        let library = open(node, &url).await.expect("library");
        let mut pools = Vec::new();
        for name in &names {
            pools.push(open_binding(node, &url, name).await.expect("binding"));
        }
        work.push((Arc::clone(node), library, pools));
    }
    let admin = Database::connect(url.as_str()).await.expect("admin");
    let stop = Arc::new(AtomicBool::new(false));
    let (peak, watcher) = watch_peak(admin.clone(), apps.to_vec(), Arc::clone(&stop));
    let mut tasks = Vec::new();
    for (node, library, pools) in &work {
        for pool in pools {
            let (node, pool, library) = (Arc::clone(node), pool.clone(), library.clone());
            tasks.push(tokio::spawn(async move {
                for _ in 0..4 {
                    assert_eq!(query_binding(&node, &pool).await?, 1);
                    library.execute_unprepared("SELECT 1").await?;
                }
                Ok::<_, DbErr>(())
            }));
        }
    }
    for task in tasks {
        task.await.unwrap().expect("both nodes make progress");
    }
    stop.store(true, Ordering::Relaxed);
    watcher.await.unwrap();
    let peak = peak.load(Ordering::Relaxed);
    assert!(peak <= 2 * i64::from(settings.max), "peak {peak}");
    drop(work);
    for name in &names {
        drop_binding(&nodes[0], &url, name).await.expect("cleanup");
    }
}
