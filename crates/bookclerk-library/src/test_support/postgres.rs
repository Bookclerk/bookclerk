//! Two-pool PostgreSQL stores for tests that race two connections, on the
//! disposable server `BOOKCLERK_TEST_POSTGRES_URL` names.

#![allow(clippy::expect_used)]

use sea_orm::ConnectionTrait;
use uuid::Uuid;

use crate::LibraryStore;

/// True when Postgres tests should run (`BOOKCLERK_TEST_POSTGRES_URL` set).
///
/// # Panics
///
/// When `BOOKCLERK_REQUIRE_POSTGRES_TESTS=1` and no URL is set, so CI cannot
/// skip them.
pub fn postgres_tests_enabled() -> bool {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|value| !value.trim().is_empty());
    if url.is_some() {
        return true;
    }
    assert!(
        std::env::var("BOOKCLERK_REQUIRE_POSTGRES_TESTS")
            .ok()
            .as_deref()
            != Some("1"),
        "BOOKCLERK_TEST_POSTGRES_URL is required when BOOKCLERK_REQUIRE_POSTGRES_TESTS=1"
    );
    false
}

/// `url` with its database path replaced by `db_name`, query kept.
fn postgres_url_with_db(url: &str, db_name: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let trimmed = base.trim_end_matches('/');
    let slash = trimmed
        .rfind('/')
        .expect("BOOKCLERK_TEST_POSTGRES_URL must include a database path");
    let head = &trimmed[..slash];
    match query {
        Some(q) => format!("{head}/{db_name}?{q}"),
        None => format!("{head}/{db_name}"),
    }
}

/// Two independent pools on a fresh database of the test server, schema
/// applied, leftover SQL lowered in process.
///
/// # Panics
///
/// When the server cannot be reached or the database cannot be created.
pub async fn postgres_stores() -> (LibraryStore, LibraryStore) {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").expect("postgres url");
    let db_name = format!("cp_{}", Uuid::new_v4().as_simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect admin");
    let backend = admin.get_database_backend();
    admin
        .execute_raw(sea_orm::Statement::from_string(
            backend,
            format!("CREATE DATABASE {db_name}"),
        ))
        .await
        .expect("create database");
    let target = postgres_url_with_db(&url, &db_name);
    let mut first = sea_orm::ConnectOptions::new(target.clone());
    first.max_connections(4).min_connections(1);
    let mut second = sea_orm::ConnectOptions::new(target);
    second.max_connections(4).min_connections(1);
    let db_a = sea_orm::Database::connect(first).await.expect("pool a");
    crate::apply_host_schema(&db_a).await.expect("schema");
    let db_b = sea_orm::Database::connect(second).await.expect("pool b");
    (
        LibraryStore::from_connection(db_a).with_in_process_sql(),
        LibraryStore::from_connection(db_b).with_in_process_sql(),
    )
}
