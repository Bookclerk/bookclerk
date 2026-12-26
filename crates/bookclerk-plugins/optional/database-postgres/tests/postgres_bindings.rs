//! Binding-database and staged-schema tests against a disposable PostgreSQL
//! (`BOOKCLERK_TEST_POSTGRES_URL`): binding databases are separate, opens race
//! safely, drops leave nothing behind, readiness refuses non-UTF8 databases
//! and staged restores swap in atomically.

#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;

use bookclerk_plugin_abi::PostgresConnectionBudget;
use bookclerk_plugin_database_postgres::{
    current_schema, drop_binding, drop_staged_schema, open_binding, open_binding_existing,
    open_staged_schema, postgres_url_with_database, swap_in_staged_schema, ConnectionBudget,
    DEFAULT_APPLICATION_NAME,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbErr, Statement};

/// A budget with the default settings.
fn budget() -> Arc<ConnectionBudget> {
    ConnectionBudget::new(
        PostgresConnectionBudget::default(),
        DEFAULT_APPLICATION_NAME,
    )
    .expect("default budget")
}

/// The disposable server's URL.
fn postgres_test_url() -> String {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap_or_else(|_| {
        panic!(
            "BOOKCLERK_TEST_POSTGRES_URL is required to run postgres binding tests \
             (CI sets BOOKCLERK_REQUIRE_POSTGRES_TESTS=1)"
        )
    });
    assert!(
        !url.trim().is_empty(),
        "BOOKCLERK_TEST_POSTGRES_URL must not be empty"
    );
    url
}

/// The first column of a one-row query, as text.
async fn scalar_text(db: &DatabaseConnection, sql: &str) -> Result<String, DbErr> {
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            format!(
                "SELECT ({sql_inner})::text AS v",
                sql_inner = sql_as_scalar(sql)
            ),
        ))
        .await?
        .ok_or_else(|| DbErr::Custom(format!("{sql} returned no rows")))?;
    row.try_get("", "v")
}

/// `sql` as an expression: `SHOW x` becomes `current_setting('x')`.
fn sql_as_scalar(sql: &str) -> String {
    match sql.strip_prefix("SHOW ") {
        Some(name) => format!("current_setting('{name}')"),
        None => format!("({sql})"),
    }
}

/// Whether a server or client encoding name means UTF-8.
fn is_utf8(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_uppercase().as_str(),
        "UTF8" | "UTF-8" | "UNICODE"
    )
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_binding_databases_are_physically_separate() {
    let url = postgres_test_url();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let db_a = format!("pb_test_a_{suffix}");
    let db_b = format!("pb_test_b_{suffix}");
    // Truncate to Postgres NAMEDATALEN (63) if the nanos suffix is long.
    let db_a = db_a.chars().take(63).collect::<String>();
    let db_b = db_b.chars().take(63).collect::<String>();
    let budget = budget();
    let a = open_binding(&budget, &url, &db_a).await.expect("binding A");
    let b = open_binding(&budget, &url, &db_b).await.expect("binding B");
    let a = a.lease(budget.deadline(0)).await.expect("lease A");
    let b = b.lease(budget.deadline(0)).await.expect("lease B");
    let (a, b) = (a.connection(), b.connection());
    for (db, marker) in [(a, "alpha"), (b, "beta")] {
        db.execute_raw(Statement::from_string(
            db.get_database_backend(),
            "CREATE TABLE notes (id BIGSERIAL PRIMARY KEY, body TEXT NOT NULL)".to_string(),
        ))
        .await
        .expect("create per-binding table");
        db.execute_raw(Statement::from_string(
            db.get_database_backend(),
            format!("INSERT INTO notes (body) VALUES ('{marker}')"),
        ))
        .await
        .expect("insert per-binding row");
    }
    for (db, marker) in [(a, "alpha"), (b, "beta")] {
        let rows = db
            .query_all_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT body FROM notes ORDER BY id".to_string(),
            ))
            .await
            .expect("select per-binding rows");
        assert_eq!(rows.len(), 1, "each binding database is isolated");
        let body: String = rows[0].try_get("", "body").expect("body");
        assert_eq!(body, marker);
        let host = db
            .query_all_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT to_regclass('public.books') IS NOT NULL AS present".to_string(),
            ))
            .await
            .expect("host table probe");
        let present: bool = host[0].try_get("", "present").unwrap_or(true);
        assert!(
            !present,
            "binding database must not contain the host library catalog"
        );
    }
    for name in [&db_a, &db_b] {
        drop_binding(&budget, &url, name)
            .await
            .expect("drop test database");
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_concurrent_first_open_treats_42p04_as_success() {
    let url = postgres_test_url();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let name = format!("pb_race_{suffix}");
    let name = name.chars().take(63).collect::<String>();
    let url_a = url.clone();
    let url_b = url.clone();
    let name_a = name.clone();
    let name_b = name.clone();
    let budget = budget();
    let (a, b) = tokio::join!(
        open_binding(&budget, &url_a, &name_a),
        open_binding(&budget, &url_b, &name_b)
    );
    a.expect("first concurrent open");
    b.expect("second concurrent open treats 42P04 as success");
    let admin = Database::connect(url.as_str()).await.expect("admin");
    let backend = admin.get_database_backend();
    admin
        .execute_raw(Statement::from_string(
            backend,
            format!("DROP DATABASE IF EXISTS {name}"),
        ))
        .await
        .expect("drop race database");
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_drop_binding_reopen_is_empty() {
    let url = postgres_test_url();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let name = format!("pb_drop_{suffix}");
    let name = name.chars().take(63).collect::<String>();
    let budget = budget();
    let pool = open_binding(&budget, &url, &name).await.expect("open");
    let lease = pool.lease(budget.deadline(0)).await.expect("lease");
    let db = lease.connection();
    db.execute_raw(Statement::from_string(
        db.get_database_backend(),
        "CREATE TABLE notes (id BIGSERIAL PRIMARY KEY, body TEXT NOT NULL)".to_string(),
    ))
    .await
    .expect("create");
    drop(lease);
    drop(pool);
    drop_binding(&budget, &url, &name)
        .await
        .expect("physical drop");
    let pool = open_binding(&budget, &url, &name)
        .await
        .expect("reopen after drop");
    let lease = pool.lease(budget.deadline(0)).await.expect("lease");
    let reopened = lease.connection();
    let rows = reopened
        .query_all_raw(Statement::from_string(
            reopened.get_database_backend(),
            "SELECT to_regclass('public.notes') IS NOT NULL AS present".to_string(),
        ))
        .await
        .expect("probe");
    let present: bool = rows[0].try_get("", "present").unwrap_or(true);
    assert!(!present, "reopened binding must not keep the dropped table");
    drop(lease);
    drop(pool);
    drop_binding(&budget, &url, &name).await.expect("cleanup");
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_binding_latin1_encoding_fails_readiness() {
    let url = postgres_test_url();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let name = format!("pb_latin1_{suffix}");
    let name = name.chars().take(63).collect::<String>();
    let admin = Database::connect(url.as_str()).await.expect("admin");
    let backend = admin.get_database_backend();
    admin
        .execute_raw(Statement::from_string(
            backend,
            format!(
                "CREATE DATABASE {name} ENCODING 'LATIN1' LC_COLLATE 'C' LC_CTYPE 'C' \
                 TEMPLATE template0"
            ),
        ))
        .await
        .expect("create latin1 binding database");
    drop(admin);
    let budget = budget();
    let existing = open_binding_existing(&budget, &url, &name)
        .await
        .map(|_| ())
        .expect_err("latin1 binding must fail TEXT readiness");
    assert!(
        existing.to_string().contains("UTF8") || existing.to_string().contains("encoding"),
        "open_binding_existing: {existing}"
    );
    let created = open_binding(&budget, &url, &name)
        .await
        .map(|_| ())
        .expect_err("existing latin1 binding must fail TEXT readiness");
    assert!(
        created.to_string().contains("UTF8") || created.to_string().contains("encoding"),
        "open_binding: {created}"
    );
    drop_binding(&budget, &url, &name)
        .await
        .expect("cleanup latin1");
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_binding_utf8_session_passes_readiness() {
    let url = postgres_test_url();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let name = format!("pb_utf8_{suffix}");
    let name = name.chars().take(63).collect::<String>();
    let budget = budget();
    let pool = open_binding(&budget, &url, &name)
        .await
        .expect("utf8 binding");
    let lease = pool.lease(budget.deadline(0)).await.expect("lease");
    let db = lease.connection();
    let server = scalar_text(db, "SHOW server_encoding")
        .await
        .expect("server_encoding");
    let client = scalar_text(db, "SHOW client_encoding")
        .await
        .expect("client_encoding");
    assert!(is_utf8(&server), "server_encoding={server}");
    assert!(is_utf8(&client), "client_encoding={client}");
    drop(lease);
    drop(pool);
    drop_binding(&budget, &url, &name)
        .await
        .expect("cleanup utf8");
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_staged_schema_replaces_the_live_schema_atomically() {
    let url = postgres_test_url();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let name: String = format!("pb_stage_{suffix}").chars().take(63).collect();
    let budget = budget();
    let pool = open_binding(&budget, &url, &name).await.expect("binding");
    let lease = pool.lease(budget.deadline(0)).await.expect("lease");
    let live = lease.connection();
    let unit_url = postgres_url_with_database(&url, &name);
    live.execute_unprepared("CREATE TABLE old_only (id INT); INSERT INTO old_only VALUES (1)")
        .await
        .expect("seed live");

    // A discarded staging schema leaves the live one untouched.
    let (discarded, conn) = open_staged_schema(&budget, live, &unit_url)
        .await
        .expect("stage");
    conn.connection()
        .execute_unprepared("CREATE TABLE ignored (id INT)")
        .await
        .expect("staged ddl");
    conn.close().await;
    drop_staged_schema(live, &discarded).await.expect("discard");
    assert_eq!(
        scalar_text(live, "SELECT count(*)::text FROM old_only")
            .await
            .expect("live"),
        "1"
    );

    let (staged, conn) = open_staged_schema(&budget, live, &unit_url)
        .await
        .expect("stage");
    conn.connection()
        .execute_unprepared(
            "CREATE TABLE fresh (id BIGSERIAL PRIMARY KEY, v TEXT); \
         INSERT INTO fresh (v) VALUES ('a'), ('b')",
        )
        .await
        .expect("staged rows");
    conn.close().await;
    let live_schema = current_schema(live).await.expect("schema");
    swap_in_staged_schema(live, &staged).await.expect("swap");
    assert_eq!(current_schema(live).await.expect("schema"), live_schema);
    assert_eq!(
        scalar_text(live, "SELECT count(*)::text FROM fresh")
            .await
            .expect("restored"),
        "2"
    );
    assert!(live
        .execute_unprepared("SELECT 1 FROM old_only")
        .await
        .is_err());
    assert!(drop_staged_schema(live, "public").await.is_err());
    drop(lease);
    drop(pool);
    drop_binding(&budget, &url, &name).await.expect("cleanup");
}

/// With `standard_conforming_strings` off, PostgreSQL ends the literal
/// `'a\''` later than the host's SQL gate does, so SQL hidden in what the
/// gate takes for a string would run.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_binding_reads_a_backslash_as_the_gate_does_whatever_the_server_default() {
    /// One string literal under an alias to the gate; a subquery to a
    /// server that treats a backslash as an escape.
    const HIDDEN: &str = r"SELECT 'a\'' || (SELECT current_database()) --' AS x";
    let url = postgres_test_url();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let name: String = format!("pb_scs_{suffix}").chars().take(63).collect();
    let budget = budget();
    drop(open_binding(&budget, &url, &name).await.expect("create"));
    let read = |db: DatabaseConnection| async move {
        db.query_one_raw(Statement::from_string(db.get_database_backend(), HIDDEN))
            .await
            .expect("query")
            .expect("row")
            .try_get_by_index::<String>(0)
            .expect("text")
    };

    let unit_url = postgres_url_with_database(&url, &name);
    let plain = Database::connect(&unit_url).await.expect("plain");
    plain
        .execute_unprepared(&format!(
            "ALTER DATABASE {name} SET standard_conforming_strings = off"
        ))
        .await
        .expect("turn the setting off");
    plain.close().await.expect("close");
    let plain = Database::connect(&unit_url).await.expect("plain");
    assert_eq!(
        read(plain.clone()).await,
        format!("a'{name}"),
        "the hidden subquery runs on a connection left at the default"
    );
    plain.close().await.expect("close");

    let pool = open_binding(&budget, &url, &name).await.expect("binding");
    let lease = pool.lease(budget.deadline(0)).await.expect("lease");
    let live = lease.connection();
    assert_eq!(
        read(live.clone()).await,
        r"a\' || (SELECT current_database()) --"
    );
    let (staged, conn) = open_staged_schema(&budget, live, &unit_url)
        .await
        .expect("stage");
    assert_eq!(
        scalar_text(conn.connection(), "SHOW standard_conforming_strings")
            .await
            .expect("setting"),
        "on"
    );
    assert_eq!(
        current_schema(conn.connection()).await.expect("schema"),
        staged
    );
    conn.close().await;
    drop_staged_schema(live, &staged).await.expect("discard");
    drop(lease);
    drop(pool);
    drop_binding(&budget, &url, &name).await.expect("cleanup");
}
