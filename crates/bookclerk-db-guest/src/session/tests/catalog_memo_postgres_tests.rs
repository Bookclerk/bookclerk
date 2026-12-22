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
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    let host = bookclerk_library_schema::migrations::host_sql_type_env();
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
                parameter_sets: Vec::new(),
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

/// Without the schema revision, the Postgres snapshot key digests the
/// schema: it changes with every schema change any connection makes, and
/// with catalog or ledger rows edited without DDL, but not with ordinary
/// rows.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_the_digest_key_changes_with_the_schema_and_the_ledger() {
    let _lock = SESSION_LOCK.lock().await;
    let db = postgres_test_pool().await;
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    postgres_exec(
        &db,
        "DROP EVENT TRIGGER IF EXISTS bookclerk_schema_revision",
    )
    .await;
    let (unit, mut last) = postgres_key(&db).await;
    assert!(!last.contains("rev:"), "no revision, only digests: {last}");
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

    for (change, sql) in SCHEMA_CHANGES {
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

/// Schema changes and catalog edits, each run once from another
/// connection, in order; every one must change the snapshot key.
const SCHEMA_CHANGES: [(&str, &str); 10] = [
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
];

/// Where a superuser runs the library, the first batch installs the
/// schema revision, and the key becomes its token: it changes with every
/// schema change and catalog edit any connection commits, even from a
/// replica-mode session, stays put for ordinary rows and rolled-back DDL,
/// and never comes back once a change is undone.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_the_revision_key_changes_with_every_schema_change_and_never_returns() {
    let _lock = SESSION_LOCK.lock().await;
    let db = postgres_test_pool().await;
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    bookclerk_db_exec::postgres_install_schema_revision(&db)
        .await
        .expect("a superuser installs the revision");
    let (_, first) = postgres_key(&db).await;
    let mut last = first.clone();
    assert!(
        watched(&last),
        "physical and catalog both keyed by the token: {last}"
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
    postgres_exec(
        &other,
        "DO $$ BEGIN CREATE TABLE memo_rolled_back (id TEXT); \
         RAISE EXCEPTION 'undo'; EXCEPTION WHEN OTHERS THEN NULL; END $$",
    )
    .await;
    assert_eq!(
        postgres_key(&db).await.1,
        last,
        "rolled-back DDL leaves it alone"
    );

    for (change, sql) in SCHEMA_CHANGES {
        postgres_exec(&other, sql).await;
        let (_, now) = postgres_key(&db).await;
        assert_ne!(now, last, "{change} changes the key");
        assert!(watched(&now), "{change}: {now}");
        last = now;
    }
    postgres_exec(
        &other,
        "DO $$ BEGIN SET LOCAL session_replication_role = replica; \
         CREATE TABLE memo_replica (id TEXT); END $$",
    )
    .await;
    let (_, now) = postgres_key(&db).await;
    assert_ne!(now, last, "a replica-mode session still moves it");
    last = now;
    postgres_exec(
        &other,
        "DO $$ BEGIN CREATE TEMP TABLE pg_event_trigger (evtname name); \
         CREATE TABLE memo_shadow (id TEXT); END $$",
    )
    .await;
    let (_, now) = postgres_key(&db).await;
    assert_ne!(now, last, "a temporary table cannot stand in for a catalog");
    last = now;

    // Undoing a change moves the token again rather than restoring it.
    let ledger = |fingerprint: &str| {
        format!(
            "UPDATE bookclerk_sql_schema SET fingerprint = '{fingerprint}' \
             WHERE table_name = 'bookclerk_slots'"
        )
    };
    postgres_exec(&other, &ledger("changed")).await;
    let changed = postgres_key(&db).await.1;
    postgres_exec(&other, &ledger("not-the-ledger")).await;
    let undone = postgres_key(&db).await.1;
    assert!(changed != last && undone != changed && undone != last);
    assert_ne!(undone, first);

    // A commit trigger recreated for other events never moves the token, so
    // it hands everything back to the digests until it is put back.
    for events in ["UPDATE", "INSERT"] {
        for sql in [
            "DROP TRIGGER bookclerk_schema_revision ON bookclerk_schema_revision.pending"
                .to_owned(),
            format!(
                "CREATE CONSTRAINT TRIGGER bookclerk_schema_revision \
                 AFTER {events} ON bookclerk_schema_revision.pending \
                 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW \
                 EXECUTE FUNCTION bookclerk_schema_revision.on_commit()"
            ),
            "ALTER TABLE bookclerk_schema_revision.pending \
             ENABLE ALWAYS TRIGGER bookclerk_schema_revision"
                .to_owned(),
        ] {
            postgres_exec(&other, &sql).await;
        }
        let in_force = postgres_key(&db).await.1.contains("rev:");
        assert_eq!(in_force, events == "INSERT", "commit trigger on {events}");
    }

    // A disabled statement trigger hands the catalog back to its digests,
    // and a disabled event trigger hands everything back.
    postgres_exec(
        &other,
        "ALTER TABLE bookclerk_sql_catalog DISABLE TRIGGER bookclerk_schema_revision",
    )
    .await;
    let (_, now) = postgres_key(&db).await;
    assert!(now.starts_with("rev:") && !watched(&now), "{now}");
    postgres_exec(
        &other,
        "ALTER EVENT TRIGGER bookclerk_schema_revision DISABLE",
    )
    .await;
    assert!(!postgres_key(&db).await.1.contains("rev:"));

    // A schema change made while the revision is paused goes unrecorded, so
    // turning the trigger back on must not bring back the paused revision.
    postgres_exec(&other, "CREATE TABLE paused_change (id integer)").await;
    postgres_exec(
        &other,
        "ALTER EVENT TRIGGER bookclerk_schema_revision ENABLE ALWAYS",
    )
    .await;
    let (_, resumed) = postgres_key(&db).await;
    assert!(resumed.starts_with("rev:"), "{resumed}");
    assert_ne!(resumed, now, "a resumed revision is never a remembered one");
}

/// Inside a transaction that has changed the schema itself, the revision
/// (which only moves when that transaction commits) is not used and no
/// key is read, so the transaction loads the snapshot it sees afresh.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_transaction_that_changed_the_schema_reads_no_revision() {
    use sea_orm::TransactionTrait;
    let _lock = SESSION_LOCK.lock().await;
    let db = postgres_test_pool().await;
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    bookclerk_db_exec::postgres_install_schema_revision(&db)
        .await
        .expect("a superuser installs the revision");
    let txn = db.begin().await.unwrap();
    let before = bookclerk_db_exec::postgres_snapshot_key(&txn)
        .await
        .unwrap()
        .1;
    assert!(watched(&before), "{before}");
    txn.execute_raw(Statement::from_string(
        DbBackend::Postgres,
        "CREATE TABLE memo_in_txn (id TEXT)".to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(
        bookclerk_db_exec::postgres_snapshot_key(&txn).await,
        None,
        "no key, so the transaction loads what it sees afresh"
    );
    txn.rollback().await.unwrap();
    assert_eq!(
        postgres_key(&db).await.1,
        before,
        "the rollback took the change back"
    );
}

/// A catalog table recreated without its statement trigger (as a restore
/// into fresh tables leaves it) is keyed by its digests again, never by a
/// token that would miss its row edits, until the trigger is put back.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_recreated_catalog_table_falls_back_to_its_digests() {
    let _lock = SESSION_LOCK.lock().await;
    let db = postgres_test_pool().await;
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    bookclerk_db_exec::postgres_install_schema_revision(&db)
        .await
        .expect("a superuser installs the revision");
    postgres_exec(
        &db,
        "ALTER TABLE bookclerk_sql_schema RENAME TO memo_old_ledger",
    )
    .await;
    postgres_exec(
        &db,
        "CREATE TABLE bookclerk_sql_schema (LIKE memo_old_ledger INCLUDING ALL)",
    )
    .await;
    postgres_exec(
        &db,
        "INSERT INTO bookclerk_sql_schema SELECT * FROM memo_old_ledger",
    )
    .await;
    let (_, unwatched) = postgres_key(&db).await;
    assert!(
        unwatched.starts_with("rev:") && !watched(&unwatched),
        "{unwatched}"
    );
    postgres_exec(
        &db,
        "UPDATE bookclerk_sql_schema SET fingerprint = 'not-the-ledger' \
         WHERE table_name = 'bookclerk_slots'",
    )
    .await;
    assert_ne!(
        postgres_key(&db).await.1,
        unwatched,
        "a row edit still shows"
    );
    bookclerk_db_exec::postgres_install_schema_revision(&db)
        .await
        .expect("the trigger goes back");
    assert!(watched(&postgres_key(&db).await.1));
}

/// A library role that is not a superuser cannot install the event
/// trigger and keeps the digests; once an operator installs it, the role
/// watches its own catalog tables and gets the token, and it still cannot
/// move the token by hand.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_role_that_is_not_a_superuser_keeps_the_digests() {
    let _lock = SESSION_LOCK.lock().await;
    let admin = postgres_test_pool().await;
    let role = format!("memo_{}", uuid::Uuid::new_v4().simple());
    postgres_exec(&admin, &format!("CREATE ROLE {role} LOGIN PASSWORD 'memo'")).await;
    postgres_exec(
        &admin,
        &format!("CREATE SCHEMA {role} AUTHORIZATION {role}"),
    )
    .await;
    postgres_exec(
        &admin,
        &format!("ALTER ROLE {role} SET search_path = {role}"),
    )
    .await;
    let db = postgres_role_connection(&admin, &role).await;
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host postgres schema as the role");
    run_probe(&db).await;
    let (unit, digests) = postgres_key(&db).await;
    assert!(unit.ends_with(&format!("/{role}")), "{unit}");
    assert!(!digests.contains("rev:"), "{digests}");
    assert!(bookclerk_db_exec::postgres_install_schema_revision(&db)
        .await
        .is_err());

    // A schema of that name the role made first is refused, since the
    // functions would write to it with superuser rights.
    let database = postgres_database_name(&admin).await;
    postgres_exec(
        &admin,
        &format!("GRANT CREATE ON DATABASE {database} TO {role}"),
    )
    .await;
    postgres_exec(&db, "CREATE SCHEMA bookclerk_schema_revision").await;
    let refused = bookclerk_db_exec::postgres_install_schema_revision(&admin)
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("not a superuser"), "{refused}");
    postgres_exec(&db, "DROP SCHEMA bookclerk_schema_revision").await;

    bookclerk_db_exec::postgres_install_schema_revision(&admin)
        .await
        .expect("an operator installs the revision");
    bookclerk_db_exec::postgres_install_schema_revision(&db)
        .await
        .expect("the role watches its own catalog tables");
    assert!(watched(&postgres_key(&db).await.1));
    let bump = db
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT bookclerk_schema_revision.mark()".to_string(),
        ))
        .await;
    assert!(bump.is_err(), "only the triggers move the token");
}

/// On a pool of one connection, the first batch installs the revision and
/// later batches type from the memo after one key statement: no catalog,
/// ledger or physical load and no second connection for the snapshot.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_remembered_batch_reads_one_key_on_a_single_connection() {
    let _lock = SESSION_LOCK.lock().await;
    let admin = postgres_test_pool().await;
    let name = postgres_database_name(&admin).await;
    let mut opt = sea_orm::ConnectOptions::new(postgres_url_with_db(&postgres_test_url(), &name));
    opt.max_connections(1);
    opt.min_connections(1);
    opt.acquire_timeout(std::time::Duration::from_secs(5));
    let mut db = sea_orm::Database::connect(opt).await.unwrap();
    bookclerk_library_schema::apply_host_schema(&db)
        .await
        .expect("host postgres schema");
    // A row to read, so the batch's result has rows to type.
    postgres_exec(
        &db,
        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('memo', 0)",
    )
    .await;
    run_probe(&db).await;
    run_probe(&db).await;
    assert!(watched(&postgres_key(&db).await.1));

    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = std::sync::Arc::clone(&seen);
    db.set_metric_callback(move |info| {
        log.lock().unwrap().push(info.statement.sql.clone());
    });
    run_probe(&db).await;
    let seen = seen.lock().unwrap().clone();
    let keys = seen.iter().filter(|sql| sql.contains("AS db_unit")).count();
    assert_eq!(keys, 1, "{seen:#?}");
    for sql in &seen {
        assert!(
            !sql.contains("SELECT table_name, column_name, sql_type, ordinal")
                && !sql.contains("SELECT table_name, fingerprint, identity_column")
                && !sql.contains("AS data_type"),
            "a remembered batch loads nothing: {seen:#?}"
        );
    }
}

/// Whether a key from [`postgres_key`] (the physical part, then the
/// catalog part) is the revision token for both parts.
fn watched(key: &str) -> bool {
    let parts: Vec<&str> = key.split(':').collect();
    parts.len() == 4 && parts[0] == "rev" && parts[2] == "rev" && parts[1] == parts[3]
}

/// Runs one remembered typed read of the host bookkeeping table on `db`.
async fn run_probe(db: &sea_orm::DatabaseConnection) {
    let host = bookclerk_library_schema::migrations::host_sql_type_env();
    let caps = bookclerk_db_exec::ExecCaps::from_capabilities(&capabilities_for(db));
    let probe = stamp_req_env(
        typed_select("memo", "SELECT slot_key FROM bookclerk_slots LIMIT 1"),
        &host,
    )
    .unwrap();
    bookclerk_db_exec::execute_typed_envelope_on_connection(
        db,
        &probe,
        caps,
        library_typed_session(None),
    )
    .await
    .unwrap();
}

/// Two libraries on one server are remembered apart.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_snapshot_keys_name_their_database() {
    let _lock = SESSION_LOCK.lock().await;
    let first = postgres_test_pool().await;
    let second = postgres_test_pool().await;
    for db in [&first, &second] {
        bookclerk_library_schema::apply_host_schema(db)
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
    let name = postgres_database_name(db).await;
    sea_orm::Database::connect(postgres_url_with_db(&postgres_test_url(), &name))
        .await
        .expect("second connection")
}

/// The name of the disposable database `db` is connected to.
async fn postgres_database_name(db: &sea_orm::DatabaseConnection) -> String {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database()::text AS name".to_string(),
        ))
        .await
        .expect("read the database name")
        .expect("one row");
    row.try_get("", "name").expect("database name")
}

/// A pool on `admin`'s disposable database that signs in as `role` (with
/// the password `memo`) instead of the test URL's user.
async fn postgres_role_connection(
    admin: &sea_orm::DatabaseConnection,
    role: &str,
) -> sea_orm::DatabaseConnection {
    let name = postgres_database_name(admin).await;
    let url = postgres_url_with_db(&postgres_test_url(), &name);
    let (scheme, rest) = url.split_once("://").expect("a URL with a scheme");
    let host = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    sea_orm::Database::connect(format!("{scheme}://{role}:memo@{host}"))
        .await
        .expect("connect as the library role")
}
