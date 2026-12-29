//! Native subscriptions against a disposable PostgreSQL
//! (`BOOKCLERK_TEST_POSTGRES_URL`), through the shipped guest binary over
//! the Cap'n Proto boundary the host speaks.
//!
//! Each guest is its own process, so two guests stand in for two nodes: a
//! commit on one wakes the other's subscription and not its own; a write
//! that changes nothing, or a transaction that rolls back, publishes
//! nothing; a lost listener connection reports `resynced` and keeps
//! listening; and a budget without a listener connection offers no
//! subscriptions.

// Test code: unwrap/expect are fine here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::missing_panics_doc)]

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use bookclerk_db_exec::stamp_adapter_execute;
use bookclerk_db_testkit::adapter::NativeAdapter;
use bookclerk_plugin_abi::db::{binding_values_from_params, DbConnectParams};
use bookclerk_plugin_abi::{
    sql_type_env_from_canonical_statements, AdapterDatabaseSession, DbCommitNotice,
    DbNotifications, DbPlanStatementKind, DbResultSelection, DbSubscriptionId, DbValue,
    ExecuteRequest, PluginErrorCode, PostgresConnectionBudget, SubscriptionChannel,
    TypedDbStatement,
};
use bookclerk_plugin_database_postgres::postgres_url_with_database;
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};

/// The tables the tests write, as canonical DDL (the stamp catalog). On
/// the server `strict` refuses ids below 1, so a batch can fail after its
/// first statement ran.
const CATALOG_DDL: [&str; 2] = [
    "CREATE TABLE jobs (id INTEGER, state TEXT)",
    "CREATE TABLE strict (id INTEGER)",
];

/// The disposable server's admin URL.
fn postgres_test_url() -> String {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .expect("BOOKCLERK_TEST_POSTGRES_URL is required to run the postgres notify tests");
    assert!(
        !url.trim().is_empty(),
        "BOOKCLERK_TEST_POSTGRES_URL must not be empty"
    );
    url
}

/// A database of its own for one test, with the `jobs` and `strict` tables.
struct Library {
    /// The admin URL the database was created through.
    admin_url: String,
    /// The database's name.
    name: String,
    /// A connection to the database (the test's own "other process").
    conn: DatabaseConnection,
}

impl Library {
    /// Creates a fresh database named after `prefix` with its tables.
    async fn create(prefix: &str) -> Self {
        let admin_url = postgres_test_url();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after 1970")
            .subsec_nanos();
        let name = format!("bookclerk_{prefix}_{}_{nanos}", std::process::id());
        let admin = Database::connect(admin_url.as_str()).await.expect("admin");
        admin
            .execute_unprepared(&format!("CREATE DATABASE \"{name}\""))
            .await
            .expect("create database");
        admin.close().await.expect("close admin");
        let conn = Database::connect(postgres_url_with_database(&admin_url, &name))
            .await
            .expect("library connection");
        conn.execute_unprepared(
            "CREATE TABLE jobs (id INTEGER, state TEXT); \
             CREATE TABLE strict (id INTEGER CHECK (id > 0))",
        )
        .await
        .expect("tables");
        Self {
            admin_url,
            name,
            conn,
        }
    }

    /// The library open params for a guest, with `connections`.
    fn values(
        &self,
        data_dir: &Path,
        connections: PostgresConnectionBudget,
    ) -> bookclerk_plugin_abi::BindingValues {
        binding_values_from_params(&DbConnectParams::Postgres {
            plugin_data_dir: data_dir.to_string_lossy().into_owned(),
            url: postgres_url_with_database(&self.admin_url, &self.name),
            binding: None,
            database: None,
            provision: false,
            connections,
        })
        .expect("library values")
    }

    /// Publishes `channel` as another process would (a payload no guest
    /// uses as its origin).
    async fn notify_from_elsewhere(&self, channel: &str) {
        self.conn
            .execute_unprepared(&format!(
                "SELECT pg_notify('bookclerk_{channel}', 'another-node')"
            ))
            .await
            .expect("notify");
    }

    /// Ends every listener connection on this database, as a network
    /// failure or a server restart would.
    async fn kill_listeners(&self) -> i64 {
        let row = self
            .conn
            .query_one_raw(Statement::from_string(
                self.conn.get_database_backend(),
                format!(
                    "SELECT count(pg_terminate_backend(pid))::bigint AS n FROM pg_stat_activity \
                     WHERE datname = '{}' AND pid <> pg_backend_pid() \
                     AND query ILIKE 'LISTEN%'",
                    self.name
                ),
            ))
            .await
            .expect("terminate")
            .expect("one row");
        row.try_get("", "n").expect("n")
    }

    /// Drops the database.
    async fn drop(self) {
        self.conn.close().await.expect("close library");
        let admin = Database::connect(self.admin_url.as_str())
            .await
            .expect("admin");
        admin
            .execute_unprepared(&format!(
                "DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)",
                self.name
            ))
            .await
            .expect("drop database");
    }
}

/// Spawns the shipped guest on `values`.
async fn spawn_guest(
    data_dir: &Path,
    values: bookclerk_plugin_abi::BindingValues,
) -> NativeAdapter {
    NativeAdapter::spawn(
        Path::new(env!("CARGO_BIN_EXE_bookclerk-plugin-database-postgres")),
        &[
            ("HOME", data_dir.as_os_str()),
            ("TMPDIR", data_dir.as_os_str()),
        ],
        values,
    )
    .await
    .expect("spawn the postgres guest")
}

/// The portable channel `name`.
fn channel(name: &str) -> SubscriptionChannel {
    SubscriptionChannel::parse(name).expect("valid channel")
}

/// A write statement reporting rows affected.
fn exec(sql: &str, parameters: Vec<DbValue>) -> TypedDbStatement {
    TypedDbStatement {
        sql: sql.into(),
        parameters,
        kind: DbPlanStatementKind::Execute,
        max_rows: 0,
        result_selection: DbResultSelection::AffectedRows,
        parameter_sets: Vec::new(),
    }
}

/// Runs `statements` as one batch on `session`, publishing `jobs` when
/// statement 0 changed a row.
async fn write_jobs(
    session: &dyn AdapterDatabaseSession,
    statements: Vec<TypedDbStatement>,
) -> bookclerk_plugin_abi::Result<bookclerk_plugin_abi::ExecuteReply> {
    let request = ExecuteRequest {
        operation_id: String::new(),
        request_hash: String::new(),
        statements,
        deadline_unix_ms: 0,
    };
    let envelope = stamp_adapter_execute(
        request,
        &sql_type_env_from_canonical_statements(CATALOG_DDL),
    )
    .expect("stamp")
    .with_commit_notices(vec![DbCommitNotice {
        channel: channel("jobs"),
        statements: vec![0],
    }]);
    session.execute(envelope).await
}

/// One wait of up to `ms` on `subscription`.
async fn wait(
    session: &dyn AdapterDatabaseSession,
    subscription: &DbSubscriptionId,
    ms: u32,
) -> DbNotifications {
    session
        .await_notifications(subscription, ms)
        .await
        .expect("await notifications")
}

/// Waits on `subscription` until an answer names `jobs`, for up to
/// `within`; returns whether one did and whether any answer said
/// `resynced` on the way.
async fn hear_jobs(
    session: &dyn AdapterDatabaseSession,
    subscription: &DbSubscriptionId,
    within: Duration,
) -> (bool, bool) {
    let deadline = Instant::now() + within;
    let mut resynced = false;
    while Instant::now() < deadline {
        let answer = wait(session, subscription, 500).await;
        resynced |= answer.resynced;
        if answer.channels.contains(&channel("jobs")) {
            return (true, resynced);
        }
    }
    (false, resynced)
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_notify_a_commit_on_one_guest_wakes_another() {
    let library = Library::create("notify_wake").await;
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let a = spawn_guest(tmp.path(), library.values(tmp.path(), Default::default())).await;
            let b = spawn_guest(tmp.path(), library.values(tmp.path(), Default::default())).await;
            let node_a = a.database().open_session().await.expect("session a");
            let node_b = b.database().open_session().await.expect("session b");
            assert!(
                node_a
                    .capabilities()
                    .await
                    .expect("caps")
                    .native_subscriptions,
                "a library with a listener connection offers subscriptions"
            );
            let channels = [channel("jobs"), channel("events")];
            let on_a = node_a.subscribe(&channels).await.expect("subscribe a");
            let on_b = node_b.subscribe(&channels).await.expect("subscribe b");

            // A job queued on B wakes A, and only for its topic.
            write_jobs(
                node_b.as_ref(),
                vec![exec(
                    "INSERT INTO jobs (id, state) VALUES (?, ?)",
                    vec![DbValue::Int64(1), DbValue::Text("queued".into())],
                )],
            )
            .await
            .expect("queue a job on b");
            let heard = wait(node_a.as_ref(), &on_a, 10_000).await;
            assert_eq!(heard.channels, vec![channel("jobs")]);
            assert!(!heard.resynced);
            // B's own commit already woke B's workers: no echo.
            let echo = wait(node_b.as_ref(), &on_b, 500).await;
            assert!(echo.channels.is_empty(), "no echo of b's own commit");

            // A write that changes nothing publishes nothing.
            write_jobs(
                node_b.as_ref(),
                vec![exec(
                    "UPDATE jobs SET state = ? WHERE id = ?",
                    vec![DbValue::Text("done".into()), DbValue::Int64(999)],
                )],
            )
            .await
            .expect("update nothing");
            assert!(wait(node_a.as_ref(), &on_a, 500).await.channels.is_empty());

            // A transaction that rolls back publishes nothing.
            let failed = write_jobs(
                node_b.as_ref(),
                vec![
                    exec(
                        "INSERT INTO jobs (id, state) VALUES (?, ?)",
                        vec![DbValue::Int64(2), DbValue::Text("queued".into())],
                    ),
                    exec(
                        "INSERT INTO strict (id) VALUES (?)",
                        vec![DbValue::Int64(0)],
                    ),
                ],
            )
            .await;
            assert!(failed.is_err(), "the batch rolls back");
            assert!(wait(node_a.as_ref(), &on_a, 500).await.channels.is_empty());

            // Commits from any other process are heard too, folded into one
            // entry per channel in each answer. The three arrive one by one,
            // so a wait may answer between the two for `jobs`.
            library.notify_from_elsewhere("jobs").await;
            library.notify_from_elsewhere("jobs").await;
            library.notify_from_elsewhere("events").await;
            let both = BTreeSet::from([channel("events"), channel("jobs")]);
            let mut heard = BTreeSet::new();
            let deadline = Instant::now() + Duration::from_secs(10);
            while heard != both && Instant::now() < deadline {
                let answer = wait(node_a.as_ref(), &on_a, 500).await.channels;
                let named = answer.len();
                let distinct = BTreeSet::from_iter(answer);
                assert_eq!(distinct.len(), named, "an answer names a channel once");
                heard.extend(distinct);
            }
            assert_eq!(heard, both);

            node_a.unsubscribe(&on_a).await.expect("unsubscribe");
            assert_eq!(
                node_a
                    .await_notifications(&on_a, 100)
                    .await
                    .expect_err("gone")
                    .code,
                PluginErrorCode::NotFound
            );
            node_b.unsubscribe(&on_b).await.expect("unsubscribe");
            a.shutdown().await;
            b.shutdown().await;
        })
        .await;
    library.drop().await;
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_notify_a_lost_listener_resyncs_and_hears_again() {
    let library = Library::create("notify_lost").await;
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let guest =
                spawn_guest(tmp.path(), library.values(tmp.path(), Default::default())).await;
            let session = guest.database().open_session().await.expect("session");
            let subscription = session
                .subscribe(&[channel("jobs")])
                .await
                .expect("subscribe");
            library.notify_from_elsewhere("jobs").await;
            let (heard, _) =
                hear_jobs(session.as_ref(), &subscription, Duration::from_secs(10)).await;
            assert!(heard, "heard before the loss");

            assert_eq!(library.kill_listeners().await, 1, "one listener connection");
            // A hint published while the listener is down is lost; the
            // answer says so with `resynced`, and the host re-reads.
            library.notify_from_elsewhere("jobs").await;
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut resynced = false;
            while !resynced && Instant::now() < deadline {
                resynced = wait(session.as_ref(), &subscription, 500).await.resynced;
            }
            assert!(resynced, "a lost listener reports resynced");

            // Listening again: a later commit is heard.
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut heard = false;
            while !heard && Instant::now() < deadline {
                library.notify_from_elsewhere("jobs").await;
                heard = hear_jobs(session.as_ref(), &subscription, Duration::from_secs(1))
                    .await
                    .0;
            }
            assert!(heard, "heard again after the reconnect");
            guest.shutdown().await;
        })
        .await;
    library.drop().await;
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_notify_without_a_listener_connection_offers_no_subscriptions() {
    let library = Library::create("notify_none").await;
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let connections = PostgresConnectionBudget {
                listener: 0,
                ..PostgresConnectionBudget::default()
            };
            let guest = spawn_guest(tmp.path(), library.values(tmp.path(), connections)).await;
            let session = guest.database().open_session().await.expect("session");
            assert!(
                !session
                    .capabilities()
                    .await
                    .expect("caps")
                    .native_subscriptions
            );
            assert_eq!(
                session
                    .subscribe(&[channel("jobs")])
                    .await
                    .expect_err("no listener")
                    .code,
                PluginErrorCode::Unsupported
            );
            guest.shutdown().await;
        })
        .await;
    library.drop().await;
}
