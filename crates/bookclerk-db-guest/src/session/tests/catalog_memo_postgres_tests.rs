//! The typed executor remembers a Postgres library's catalog snapshot
//! between batches under a key the server computes; a schema change made by
//! any connection must still be seen by the next batch.

use super::*;

/// The Postgres snapshot key `db` reads now.
async fn postgres_key(db: &sea_orm::DatabaseConnection) -> (String, String) {
    bookclerk_db_exec::postgres_snapshot_key(db)
        .await
        .expect("a Postgres library has a snapshot key")
}

/// The typed executor remembers a Postgres library's catalog snapshot
/// between batches; a table another connection creates is still seen by
/// the next batch.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_table_created_by_another_connection_is_seen_by_the_next_batch() {
    let _lock = SESSION_LOCK.lock().await;
    let db = postgres_test_pool().await;
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    let host = bookclerk_library::migrations::host_sql_type_env();
    let caps = bookclerk_db_exec::ExecCaps::from_capabilities(&capabilities_for(&db));
    let probe = stamp_req_env(
        typed_select("memo", "SELECT slot_key FROM bookclerk_slots LIMIT 1"),
        &host,
    )
    .unwrap();
    // Remembers the snapshot of the library as it is.
    bookclerk_db_exec::execute_typed_envelope_on_connection(
        &db,
        &probe,
        caps,
        library_typed_session(None),
    )
    .await
    .unwrap();
    let before = postgres_key(&db).await;

    let ddl = "CREATE TABLE memo_probe (id TEXT NOT NULL PRIMARY KEY, label TEXT NOT NULL)";
    let other = postgres_second_connection(&db).await;
    postgres_exec(&other, ddl).await;
    postgres_exec(
        &other,
        "INSERT INTO memo_probe (id, label) VALUES ('a', 'first')",
    )
    .await;
    assert_ne!(
        postgres_key(&db).await,
        before,
        "the new table changes the key"
    );

    let mut env = host.clone();
    env.merge(&bookclerk_plugin_abi::sql_type_env_from_canonical_ddl(ddl));
    let read = stamp_req_env(
        typed_select("memo", "SELECT label FROM memo_probe WHERE id = 'a'"),
        &env,
    )
    .unwrap();
    let reply = bookclerk_db_exec::execute_typed_envelope_on_connection(
        &db,
        &read,
        caps,
        library_typed_session(None),
    )
    .await
    .unwrap();
    assert_eq!(reply.statements[0].rows.len(), 1, "{reply:?}");

    // The proofs above carry their own types, so the row alone would come
    // back from a stale snapshot too. An index key is typed from the loaded
    // snapshot: only a snapshot that holds memo_probe's TEXT column builds
    // it with COLLATE "C" (a stale one fails the batch).
    let index = stamp_req_env(
        ExecuteRequest {
            operation_id: "memo-index".into(),
            request_hash: String::new(),
            statements: vec![bookclerk_plugin_abi::TypedDbStatement {
                sql: "CREATE INDEX memo_probe_label ON memo_probe (label COLLATE NOCASE, id)"
                    .into(),
                parameters: vec![],
                kind: bookclerk_plugin_abi::DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: bookclerk_plugin_abi::DbResultSelection::Rows,
            }],
            deadline_unix_ms: 0,
        },
        &env,
    )
    .unwrap();
    bookclerk_db_exec::execute_typed_envelope_on_connection(
        &db,
        &index,
        caps,
        library_typed_session(None),
    )
    .await
    .unwrap();
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT indexdef FROM pg_indexes WHERE indexname = 'memo_probe_label'".to_string(),
        ))
        .await
        .unwrap()
        .expect("the index exists");
    let indexdef: String = row.try_get("", "indexdef").unwrap();
    assert!(indexdef.contains("COLLATE \"C\""), "{indexdef}");
}

/// The Postgres snapshot key changes with every schema change any
/// connection makes, and with catalog or ledger rows edited without
/// DDL, but not with ordinary rows.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_the_snapshot_key_changes_with_the_schema_and_the_ledger() {
    let _lock = SESSION_LOCK.lock().await;
    let db = postgres_test_pool().await;
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    let (unit, mut last) = postgres_key(&db).await;
    assert!(unit.starts_with("postgres:"), "{unit}");
    assert!(
        unit.contains("/page_"),
        "the unit names the database: {unit}"
    );
    assert_eq!(
        postgres_key(&db).await,
        (unit.clone(), last.clone()),
        "an unchanged library keeps its key"
    );

    let other = postgres_second_connection(&db).await;
    postgres_exec(
        &other,
        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('memo', 0)",
    )
    .await;
    assert_eq!(
        postgres_key(&db).await.1,
        last,
        "ordinary rows leave it alone"
    );

    for (change, sql) in [
        (
            "a new table",
            "CREATE TABLE memo_probe (id TEXT NOT NULL PRIMARY KEY)",
        ),
        (
            "a new column",
            "ALTER TABLE memo_probe ADD COLUMN label TEXT",
        ),
        (
            "a column type",
            "ALTER TABLE memo_probe ALTER COLUMN label TYPE BIGINT USING 0",
        ),
        (
            "a column rename",
            "ALTER TABLE memo_probe RENAME COLUMN label TO tag",
        ),
        ("a dropped column", "ALTER TABLE memo_probe DROP COLUMN tag"),
        (
            "a table rename",
            "ALTER TABLE memo_probe RENAME TO memo_probe_2",
        ),
        ("a dropped table", "DROP TABLE memo_probe_2"),
        (
            "a ledger edit",
            "UPDATE bookclerk_sql_schema SET fingerprint = 'not-the-ledger' \
             WHERE table_name = 'bookclerk_slots'",
        ),
        (
            "a catalog type edit",
            "UPDATE bookclerk_sql_catalog SET sql_type = 'blob' \
             WHERE table_name = 'bookclerk_slots' AND column_name = 'slot_key'",
        ),
        (
            "a removed catalog row",
            "DELETE FROM bookclerk_sql_catalog \
             WHERE table_name = 'bookclerk_slots' AND column_name = 'bump'",
        ),
    ] {
        postgres_exec(&other, sql).await;
        let (now_unit, now) = postgres_key(&db).await;
        assert_eq!(now_unit, unit);
        assert_ne!(now, last, "{change} changes the key");
        last = now;
    }

    // A change that is undone brings the earlier key back (the digests
    // cover content), which is why a miss reads the key and the snapshot in
    // one transaction before remembering them.
    let ledger = |fingerprint: &str| {
        format!(
            "UPDATE bookclerk_sql_schema SET fingerprint = '{fingerprint}' \
             WHERE table_name = 'bookclerk_slots'"
        )
    };
    postgres_exec(&other, &ledger("changed")).await;
    assert_ne!(postgres_key(&db).await.1, last);
    postgres_exec(&other, &ledger("not-the-ledger")).await;
    assert_eq!(
        postgres_key(&db).await.1,
        last,
        "an undone change restores the key"
    );
}

/// Two libraries on one server are remembered apart.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_snapshot_keys_name_their_database() {
    let _lock = SESSION_LOCK.lock().await;
    let first = postgres_test_pool().await;
    let second = postgres_test_pool().await;
    for db in [&first, &second] {
        bookclerk_library::apply_host_schema(db)
            .await
            .expect("host postgres schema");
    }
    assert_ne!(postgres_key(&first).await.0, postgres_key(&second).await.0);
    // A library with no catalog yet is never remembered.
    let empty = postgres_test_pool().await;
    assert_eq!(bookclerk_db_exec::postgres_snapshot_key(&empty).await, None);
}

/// A second pool on the same disposable database as `db`.
async fn postgres_second_connection(
    db: &sea_orm::DatabaseConnection,
) -> sea_orm::DatabaseConnection {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database()::text AS name".to_string(),
        ))
        .await
        .expect("read the database name")
        .expect("one row");
    let name: String = row.try_get("", "name").expect("database name");
    sea_orm::Database::connect(postgres_url_with_db(&postgres_test_url(), &name))
        .await
        .expect("second connection")
}
