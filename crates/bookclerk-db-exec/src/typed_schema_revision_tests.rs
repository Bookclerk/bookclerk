//! The Postgres schema revision's installer and the in-transaction key read,
//! driven against a scripted stand-in for a Postgres server: which
//! statements run, in which transaction, and what a failure leaves behind.
//! The live behavior is covered by the Postgres tests in `bookclerk-db-guest`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use sea_orm::{ProxyDatabaseTrait, ProxyExecResult, ProxyRow};

use super::*;

/// What the stand-in saw: statements (`query:` / `execute:` and the SQL)
/// and transaction hooks, in order.
type Log = Arc<Mutex<Vec<String>>>;

/// A scripted Postgres server.
#[derive(Debug)]
struct FakePostgres {
    /// Everything it was asked, in order.
    log: Log,
    /// The key row's `revision` cell (empty for `NULL`).
    revision: &'static str,
    /// The key row's `watched` cell.
    watched: bool,
    /// Whether the event trigger exists, whatever the `revision` cell says.
    installed: bool,
    /// Whether the role is a superuser.
    superuser: bool,
    /// Whether a key read fails, as it does on a library with no catalog.
    key_fails: bool,
    /// A statement fragment whose execution fails.
    failing: Option<&'static str>,
    /// The database unit the key row names.
    unit: String,
}

impl FakePostgres {
    /// A server for a fresh unit with no revision installed, a superuser
    /// role and readable keys.
    fn new() -> Self {
        Self {
            log: Log::default(),
            revision: "",
            watched: false,
            installed: false,
            superuser: true,
            key_fails: false,
            failing: None,
            unit: format!("postgres:fake:/{}/public", uuid_like()),
        }
    }

    /// A connection to this server, and the log it fills.
    async fn connect(self) -> (DatabaseConnection, Log) {
        let log = Arc::clone(&self.log);
        let conn = sea_orm::Database::connect_proxy(
            sea_orm::DatabaseBackend::Postgres,
            Arc::new(Box::new(self)),
        )
        .await
        .expect("a proxy connection");
        (conn, log)
    }

    /// The key row this server answers.
    fn key_row(&self) -> ProxyRow {
        let text = |value: &str| {
            if value.is_empty() {
                sea_orm::Value::String(None)
            } else {
                sea_orm::Value::String(Some(value.to_string()))
            }
        };
        let digests = self.revision.is_empty() || !self.watched;
        ProxyRow {
            values: BTreeMap::from([
                ("db_unit".to_string(), text(&self.unit)),
                ("revision".to_string(), text(self.revision)),
                (
                    "watched".to_string(),
                    sea_orm::Value::Bool(Some(self.watched)),
                ),
                (
                    "installed".to_string(),
                    sea_orm::Value::Bool(Some(self.installed || !self.revision.is_empty())),
                ),
                ("changed".to_string(), sea_orm::Value::Bool(Some(false))),
                (
                    "physical_digest".to_string(),
                    text(if self.revision.is_empty() { "p" } else { "" }),
                ),
                (
                    "catalog_digest".to_string(),
                    text(if digests { "c" } else { "" }),
                ),
                (
                    "ledger_digest".to_string(),
                    text(if digests { "l" } else { "" }),
                ),
            ]),
        }
    }
}

/// A short name no other test shares, so the process-wide memo and retry
/// map keep each test apart.
fn uuid_like() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("db{}x{n}", std::process::id())
}

#[async_trait]
impl ProxyDatabaseTrait for FakePostgres {
    async fn query(&self, statement: Statement) -> Result<Vec<ProxyRow>, DbErr> {
        self.log
            .lock()
            .unwrap()
            .push(format!("query: {}", statement.sql));
        if statement.sql.contains("AS db_unit") {
            if self.key_fails {
                return Err(DbErr::Custom("relation does not exist".into()));
            }
            return Ok(vec![self.key_row()]);
        }
        if statement.sql.trim_start().starts_with("SELECT EXISTS") {
            let installed = self.installed || !self.revision.is_empty();
            return Ok(vec![ProxyRow {
                values: BTreeMap::from([(
                    "installed".to_string(),
                    sea_orm::Value::Bool(Some(installed)),
                )]),
            }]);
        }
        if statement.sql.contains("is_superuser") {
            return Ok(vec![ProxyRow {
                values: BTreeMap::from([(
                    "superuser".to_string(),
                    sea_orm::Value::Bool(Some(self.superuser)),
                )]),
            }]);
        }
        Ok(Vec::new())
    }

    async fn execute(&self, statement: Statement) -> Result<ProxyExecResult, DbErr> {
        self.log
            .lock()
            .unwrap()
            .push(format!("execute: {}", statement.sql));
        if self
            .failing
            .is_some_and(|part| statement.sql.contains(part))
        {
            return Err(DbErr::Custom("permission denied".into()));
        }
        Ok(ProxyExecResult::default())
    }

    async fn begin(&self) {
        self.log.lock().unwrap().push("begin".into());
    }

    async fn commit(&self) {
        self.log.lock().unwrap().push("commit".into());
    }

    async fn rollback(&self) {
        self.log.lock().unwrap().push("rollback".into());
    }
}

/// The entries of `log` that start with `prefix`.
fn entries(log: &Log, prefix: &str) -> Vec<String> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|entry| entry.starts_with(prefix))
        .cloned()
        .collect()
}

/// The key `conn` reads now (physical part included).
async fn read_key(conn: &DatabaseConnection) -> SnapshotKey {
    postgres_key(conn, true)
        .await
        .expect("the fake answers a key")
}

#[tokio::test]
async fn a_superuser_installs_the_revision_and_the_watch_once_a_minute() {
    let (conn, log) = FakePostgres::new().connect().await;
    let key = read_key(&conn).await;
    assert_eq!(key.revision, RevisionState::Absent);
    ensure_schema_revision(&conn, &key).await;
    let executed = entries(&log, "execute:");
    assert_eq!(
        executed.len(),
        2 * 2 + SCHEMA_REVISION_INSTALL_SQL.len() + SCHEMA_REVISION_WATCH_SQL.len(),
        "each transaction bounds its lock and statement waits first"
    );
    assert!(executed[0].contains("SET LOCAL lock_timeout"));
    assert!(executed[3].contains("CREATE SCHEMA IF NOT EXISTS bookclerk_schema_revision"));
    assert!(executed.last().unwrap().contains("ENABLE ALWAYS TRIGGER"));
    assert_eq!(entries(&log, "begin").len(), 2, "one transaction per list");
    assert_eq!(entries(&log, "commit").len(), 2);

    ensure_schema_revision(&conn, &key).await;
    assert_eq!(
        entries(&log, "execute:").len(),
        executed.len(),
        "a second try within the minute does nothing"
    );
}

#[tokio::test]
async fn a_role_that_is_not_a_superuser_installs_nothing() {
    let mut server = FakePostgres::new();
    server.superuser = false;
    let (conn, log) = server.connect().await;
    let key = read_key(&conn).await;
    ensure_schema_revision(&conn, &key).await;
    assert!(entries(&log, "execute:").is_empty());
    let err = postgres_install_schema_revision(&conn).await.unwrap_err();
    assert!(err.to_string().contains("superuser"), "{err}");
}

#[tokio::test]
async fn an_installed_revision_only_needs_the_watch() {
    let mut server = FakePostgres::new();
    server.superuser = false;
    server.revision = "t1";
    let (conn, log) = server.connect().await;
    let key = read_key(&conn).await;
    assert_eq!(key.revision, RevisionState::InForce);
    assert_eq!(key.physical, Some(PartKey::Revision("t1".into())));
    assert_eq!(
        key.catalog,
        PartKey::Content("c:l".into()),
        "unwatched catalog tables keep digests"
    );
    postgres_install_schema_revision(&conn).await.unwrap();
    let executed = entries(&log, "execute:");
    assert_eq!(
        executed.len(),
        2 + SCHEMA_REVISION_WATCH_SQL.len(),
        "{executed:?}"
    );
    assert!(executed[2].contains("bookclerk_schema_revision.on_write()"));
}

#[tokio::test]
async fn a_watched_catalog_needs_nothing() {
    let mut server = FakePostgres::new();
    server.revision = "t1";
    server.watched = true;
    let (conn, log) = server.connect().await;
    let key = read_key(&conn).await;
    assert_eq!(key.catalog, PartKey::Revision("t1".into()));
    ensure_schema_revision(&conn, &key).await;
    assert!(entries(&log, "execute:").is_empty());
    assert!(entries(&log, "query: SELECT current_setting('is_superuser')").is_empty());
}

#[tokio::test]
async fn a_failed_install_rolls_back_and_stops() {
    let mut server = FakePostgres::new();
    server.failing = Some("CREATE EVENT TRIGGER");
    let (conn, log) = server.connect().await;
    let err = postgres_install_schema_revision(&conn).await.unwrap_err();
    assert!(err.to_string().contains("permission denied"), "{err}");
    assert_eq!(entries(&log, "rollback").len(), 1);
    assert!(entries(&log, "commit").is_empty());
    assert!(
        !entries(&log, "execute:")
            .iter()
            .any(|sql| sql.contains("on_write() TO PUBLIC")
                && sql.contains("CREATE OR REPLACE TRIGGER")),
        "the watch never runs after a failed install"
    );
}

#[tokio::test]
async fn a_key_read_in_a_transaction_runs_under_a_savepoint() {
    let mut server = FakePostgres::new();
    server.revision = "t1";
    server.watched = true;
    let (conn, log) = server.connect().await;
    let key = transaction_snapshot_key(&conn, true).await.unwrap();
    assert_eq!(key.physical, Some(PartKey::Revision("t1".into())));
    let executed = entries(&log, "execute:");
    assert_eq!(
        executed,
        [
            "execute: SAVEPOINT bookclerk_sql_snapshot_key",
            "execute: RELEASE SAVEPOINT bookclerk_sql_snapshot_key",
        ]
    );
}

#[tokio::test]
async fn a_failed_key_read_in_a_transaction_rolls_back_to_its_savepoint() {
    let mut server = FakePostgres::new();
    server.key_fails = true;
    let (conn, log) = server.connect().await;
    assert!(transaction_snapshot_key(&conn, false).await.is_none());
    assert_eq!(
        entries(&log, "execute:"),
        [
            "execute: SAVEPOINT bookclerk_sql_snapshot_key",
            "execute: ROLLBACK TO SAVEPOINT bookclerk_sql_snapshot_key",
            "execute: RELEASE SAVEPOINT bookclerk_sql_snapshot_key",
        ]
    );
}

#[tokio::test]
async fn a_binding_batch_reads_the_catalog_key_alone() {
    let (conn, log) = FakePostgres::new().connect().await;
    let key = postgres_key(&conn, false).await.unwrap();
    assert_eq!(key.physical, None);
    let queries = entries(&log, "query:");
    assert_eq!(queries.len(), 1);
    assert!(!queries[0].contains("physical_digest"), "{}", queries[0]);
}

#[tokio::test]
async fn a_remembered_snapshot_is_reused_without_a_load() {
    let mut server = FakePostgres::new();
    server.revision = "t1";
    server.watched = true;
    let (conn, log) = server.connect().await;
    let key = read_key(&conn).await;
    let mut catalog = SqlTypeEnv::new();
    catalog.insert_column("memo", "id", SqlType::Text);
    let mut tables = SqlTypeEnv::new();
    tables.insert_column("memo_physical", "id", SqlType::Text);
    memo_store(&key, &(Arc::new(catalog), Some(Arc::new(tables))));
    log.lock().unwrap().clear();

    let host = AtomicSession::from_deadline(None)
        .with_type_env(bookclerk_plugin_abi::sql_host_bookkeeping_type_env());
    let env = catalog_env_remembered(&conn, &host).await.unwrap();
    assert!(env.table_columns("memo").is_some() && env.table_columns("memo_physical").is_some());
    let binding = AtomicSession::from_deadline(None);
    let env = catalog_env_remembered(&conn, &binding).await.unwrap();
    assert!(env.table_columns("memo").is_some());
    assert!(env.table_columns("memo_physical").is_none());
    let env = catalog_env_for_typed(&conn, &host).await.unwrap();
    assert!(env.table_columns("memo_physical").is_some());

    let log = log.lock().unwrap().clone();
    assert!(
        log.iter()
            .filter(|entry| entry.starts_with("query:"))
            .all(|entry| entry.contains("AS db_unit")),
        "only key reads: {log:#?}"
    );
}

#[test]
fn the_operator_script_in_the_docs_is_the_installer() {
    let docs = include_str!("../../../docs/server/database.md");
    let script: String = SCHEMA_REVISION_INSTALL_SQL
        .iter()
        .map(|statement| format!("{statement};\n"))
        .collect();
    assert!(
        docs.contains(&format!("```sql\nBEGIN;\n{script}COMMIT;\n```")),
        "docs/server/database.md must carry SCHEMA_REVISION_INSTALL_SQL verbatim"
    );
}

#[tokio::test]
async fn an_event_trigger_out_of_force_is_left_alone() {
    let mut server = FakePostgres::new();
    server.installed = true;
    let (conn, log) = server.connect().await;
    let key = read_key(&conn).await;
    assert_eq!(key.revision, RevisionState::Idle);
    assert_eq!(key.physical, Some(PartKey::Content("p".into())));
    ensure_schema_revision(&conn, &key).await;
    assert!(
        entries(&log, "execute:").is_empty(),
        "a disabled trigger stays disabled"
    );
}
