
use super::*;
use crate::migrations::unreleased_checksum;
use bookclerk_plugin_abi::DbCapabilities;

#[test]
fn schema_marker_visibility_race_matches_fail_closed_wording() {
    assert!(is_schema_marker_visibility_race(&LibraryError::Schema(
        "host tables exist without a schema state marker; recreate (`cargo reset --yes`)".into()
    )));
    assert!(is_schema_marker_visibility_race(&LibraryError::Schema(
        "database has host tables but no readable bookclerk_schema_migrations state; \
             recreate the database (`cargo reset --yes`)"
            .into()
    )));
    assert!(!is_schema_marker_visibility_race(&LibraryError::Schema(
        "unreleased schema checksum abc does not match this binary (def)".into()
    )));
}

#[test]
fn current_canonical_schema_is_unreleased_while_plan_empty() {
    use crate::migrations::{
        current_canonical_schema, current_canonical_statements, host_migration_plan,
        unreleased_sql, unreleased_statements,
    };
    assert!(host_migration_plan().is_empty());
    assert_eq!(current_canonical_statements(), unreleased_statements());
    assert_eq!(current_canonical_schema(), unreleased_sql());
    assert!(current_canonical_schema().contains("plugin_databases"));
    assert!(current_canonical_schema().contains("adapter_plugin_key"));
    assert!(!current_canonical_schema().contains("domain_events_v27"));
}

#[test]
fn require_schema_migrations_reads_flags_not_identity() {
    require_schema_migrations(&DbCapabilities::advertised_sqlite()).unwrap();
    require_schema_migrations(&DbCapabilities::advertised_postgres()).unwrap();

    let mut none = DbCapabilities::advertised_sqlite();
    none.schema_migrations = false;
    assert!(require_schema_migrations(&none).is_err());
}

#[test]
fn verify_frozen_checksums_rejects_missing_and_tampered_rows() {
    const V1: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY)";
    const V1_OPS: &[MigrationOp] = &[MigrationOp::Schema(V1)];
    let plan = [HostMigrationStep {
        version: 1,
        steps: V1_OPS,
        down: None,
        introduced_in: "0.0.0",
    }];
    let mut found = HashMap::new();
    found.insert(1, plan[0].checksum());
    verify_frozen_checksums(&plan, &found, 1).expect("matching frozen row");
    found.insert(1, "deadbeef".repeat(8));
    let err = verify_frozen_checksums(&plan, &found, 1).expect_err("tampered");
    assert!(err.to_string().contains("checksum mismatch"), "{err}");
    found.clear();
    let err = verify_frozen_checksums(&plan, &found, 1).expect_err("missing");
    assert!(err.to_string().contains("missing"), "{err}");
    verify_frozen_checksums(&plan, &HashMap::new(), 0).expect("pre-v1");
}

#[tokio::test]
async fn fresh_init_synthetic_v1_empty_unreleased_is_frozen() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("sqlite");
    const V1: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)";
    const V1_OPS: &[MigrationOp] = &[MigrationOp::Schema(V1)];
    let plan = [HostMigrationStep {
        version: 1,
        steps: V1_OPS,
        down: None,
        introduced_in: "0.0.0",
    }];
    let exec = db.clone();
    let mut run_batch = move |stmts: Vec<String>| {
        let exec = exec.clone();
        async move { run_atomic_ddl(&exec, "schema-apply", stmts).await }
    };
    apply_fresh_schema(&db, &mut run_batch, &plan, &[], 1)
        .await
        .expect("fresh frozen");
    let state = current_schema_state(&db).await.expect("state");
    match state {
        SchemaState::Frozen { version, checksum } => {
            assert_eq!(version, 1);
            assert_eq!(checksum, plan[0].checksum());
        }
        other => panic!("expected Frozen@1, got {other}"),
    }
}

#[tokio::test]
async fn fresh_init_synthetic_v1_then_unreleased_records_frozen_history() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("sqlite");
    const V1: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)";
    const EXTRA: &str = "CREATE TABLE extra_dev (id INTEGER PRIMARY KEY)";
    const V1_OPS: &[MigrationOp] = &[MigrationOp::Schema(V1)];
    const EXTRA_OPS: &[MigrationOp] = &[MigrationOp::Schema(EXTRA)];
    let plan = [HostMigrationStep {
        version: 1,
        steps: V1_OPS,
        down: None,
        introduced_in: "0.0.0",
    }];
    let exec = db.clone();
    let mut run_batch = move |stmts: Vec<String>| {
        let exec = exec.clone();
        async move { run_atomic_ddl(&exec, "schema-apply", stmts).await }
    };
    apply_fresh_schema(&db, &mut run_batch, &plan, EXTRA_OPS, 1)
        .await
        .expect("fresh unreleased");
    let state = current_schema_state(&db).await.expect("state");
    match state {
        SchemaState::Unreleased {
            base_version,
            checksum,
        } => {
            assert_eq!(base_version, 1);
            assert_eq!(
                checksum,
                crate::migrations::migration_ops_checksum(EXTRA_OPS, None)
            );
        }
        other => panic!("expected Unreleased@base1, got {other}"),
    }
    let rows = db
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT version, state, checksum FROM bookclerk_schema_migrations ORDER BY state, version",
            ))
            .await
            .expect("rows");
    assert_eq!(rows.len(), 2, "frozen@1 plus unreleased marker");
    let mut saw_frozen = false;
    for row in &rows {
        let state: String = row.try_get("", "state").unwrap();
        let version: i64 = row.try_get("", "version").unwrap();
        let checksum: String = row.try_get("", "checksum").unwrap();
        if state == SCHEMA_STATE_FROZEN {
            saw_frozen = true;
            assert_eq!(version, 1);
            assert_eq!(checksum, plan[0].checksum());
        }
    }
    assert!(saw_frozen);
}

#[tokio::test]
async fn schema_migrations_on_sqlite_uses_canonical_sql_not_postgres_pack() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    apply_host_schema(&db)
        .await
        .expect("canonical sqlite pack on sqlite backend");
    let cols = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA table_info(accounts)",
        ))
        .await
        .expect("table_info");
    assert!(
        !cols.is_empty(),
        "canonical unreleased host schema must create accounts"
    );
}

#[tokio::test]
async fn atomic_batch_marker_applies_canonical_plan() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    let db_batch = db.clone();
    apply_host_schema_with_batch(&db, move |stmts| {
        let db_batch = db_batch.clone();
        async move { run_atomic_ddl(&db_batch, "atomic-batch", stmts).await }
    })
    .await
    .expect("atomic batch schema");
    let state = current_schema_state(&db).await.unwrap();
    assert!(matches!(state, SchemaState::Unreleased { .. }), "{state}");
    let cols = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA table_info(domain_events)",
        ))
        .await
        .unwrap();
    let names: Vec<String> = cols
        .iter()
        .filter_map(|row| row.try_get::<String>("", "name").ok())
        .collect();
    assert!(
        names.iter().any(|n| n == "dispatch_snapshot_json"),
        "dispatch snapshot column missing: {names:?}"
    );
    db.query_all_raw(Statement::from_string(
        DbBackend::Sqlite,
        "SELECT slot_key FROM bookclerk_slots LIMIT 1",
    ))
    .await
    .expect("serialization slots table");
}

#[tokio::test]
async fn sqlite_crash_before_version_marker_rolls_back_and_retries() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    let ddl = crate::migrations::current_canonical_statements().len() as u32;
    crate::inject_atomic_interrupt_after(
        crate::AtomicInterruptPhase::BetweenStatements,
        crate::AtomicInterruptKind::Cancel,
        ddl,
    );
    let err = apply_host_schema(&db)
        .await
        .expect_err("interrupt before version marker");
    assert!(err.to_string().to_lowercase().contains("cancel"), "{err}");
    assert_eq!(
        current_schema_state(&db).await.unwrap(),
        SchemaState::Uninitialized
    );
    apply_host_schema(&db).await.expect("retry after crash");
    assert!(matches!(
        current_schema_state(&db).await.unwrap(),
        SchemaState::Unreleased { .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sqlite_concurrent_apply_host_schema_both_ok() {
    // Repeat: CI caught a TOCTOU where the loser saw host tables before the
    // winner's unreleased marker became visible on the same connection.
    for round in 0..8 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        let db1 = bookclerk_plugin_database_sqlite::open(&path)
            .await
            .expect("open 1");
        let db2 = bookclerk_plugin_database_sqlite::open(&path)
            .await
            .expect("open 2");
        let (a, b) = tokio::join!(apply_host_schema(&db1), apply_host_schema(&db2),);
        a.unwrap_or_else(|err| panic!("round {round} first apply: {err}"));
        b.unwrap_or_else(|err| panic!("round {round} second apply: {err}"));
        assert!(
            matches!(
                current_schema_state(&db1).await.unwrap(),
                SchemaState::Unreleased { .. }
            ),
            "round {round}"
        );
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_crash_before_version_marker_rolls_back_and_retries() {
    if std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .is_none()
    {
        return;
    }
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap();
    let db_name = format!("mig_{}", uuid::Uuid::new_v4().as_simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("admin");
    let backend = sea_orm::ConnectionTrait::get_database_backend(&admin);
    sea_orm::ConnectionTrait::execute_raw(
        &admin,
        sea_orm::Statement::from_string(backend, format!("CREATE DATABASE {db_name}")),
    )
    .await
    .expect("create db");
    let (base, query) = match url.split_once('?') {
        Some((base, q)) => (base, Some(q)),
        None => (url.as_str(), None),
    };
    let trimmed = base.trim_end_matches('/');
    let slash = trimmed.rfind('/').expect("url path");
    let db_url = match query {
        Some(q) => format!("{}/{db_name}?{q}", &trimmed[..slash]),
        None => format!("{}/{db_name}", &trimmed[..slash]),
    };
    let db = sea_orm::Database::connect(&db_url).await.expect("connect");
    let mut batch: Vec<String> = crate::migrations::current_canonical_statements().to_vec();
    batch.push(unreleased_marker_sql(
        &unreleased_checksum(),
        SCHEMA_VERSION,
    ));
    let ddl = bookclerk_db_exec::expand_host_schema_batch(DbBackend::Postgres, &batch)
        .expect("lower")
        .expect("postgres schema batch")
        .len()
        .saturating_sub(1) as u32;
    crate::inject_atomic_interrupt_after(
        crate::AtomicInterruptPhase::BetweenStatements,
        crate::AtomicInterruptKind::Cancel,
        ddl,
    );
    let err = apply_host_schema(&db).await.expect_err("interrupt");
    assert!(err.to_string().to_lowercase().contains("cancel"), "{err}");
    apply_host_schema(&db).await.expect("retry");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_concurrent_apply_host_schema_has_one_migrator() {
    if std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .is_none()
    {
        return;
    }
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap();
    let db_name = format!("migc_{}", uuid::Uuid::new_v4().as_simple());
    let admin = sea_orm::Database::connect(url.as_str())
        .await
        .expect("admin");
    let backend = sea_orm::ConnectionTrait::get_database_backend(&admin);
    sea_orm::ConnectionTrait::execute_raw(
        &admin,
        sea_orm::Statement::from_string(backend, format!("CREATE DATABASE {db_name}")),
    )
    .await
    .expect("create db");
    let (base, query) = match url.split_once('?') {
        Some((base, q)) => (base, Some(q)),
        None => (url.as_str(), None),
    };
    let trimmed = base.trim_end_matches('/');
    let slash = trimmed.rfind('/').expect("url path");
    let db_url = match query {
        Some(q) => format!("{}/{db_name}?{q}", &trimmed[..slash]),
        None => format!("{}/{db_name}", &trimmed[..slash]),
    };
    let db1 = sea_orm::Database::connect(&db_url).await.expect("c1");
    let db2 = sea_orm::Database::connect(&db_url).await.expect("c2");
    let packs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (a, b) = tokio::join!(
        counted_apply(&db1, packs.clone()),
        counted_apply(&db2, packs.clone()),
    );
    a.expect("first apply");
    b.expect("second apply");
    // The migration lease admits exactly one migrator; the other waits.
    assert_eq!(packs.load(std::sync::atomic::Ordering::SeqCst), 1);
    let lease = load_lease_on(&db1, MIGRATION_LEASE).await.unwrap().unwrap();
    assert_eq!(lease.expires_at_ms, 0, "released: {lease:?}");
}

#[tokio::test]
async fn uninitialized_applies_unreleased_and_second_start_is_noop() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    assert_eq!(
        current_schema_state(&db).await.unwrap(),
        SchemaState::Uninitialized
    );
    apply_host_schema(&db).await.expect("apply unreleased");
    let first = current_schema_state(&db).await.unwrap();
    assert!(matches!(first, SchemaState::Unreleased { .. }), "{first}");
    assert_eq!(
        first.display(),
        format!("unreleased@base0+{}", unreleased_checksum())
    );
    assert_eq!(first.unreleased_base_version(), Some(0));
    assert_eq!(first.frozen_version(), None);
    apply_host_schema(&db).await.expect("idempotent");
    let second = current_schema_state(&db).await.unwrap();
    assert_eq!(first, second);
}

#[tokio::test]
async fn unreleased_checksum_mismatch_fails_closed_with_reset() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    apply_host_schema(&db).await.expect("apply");
    exec_sql(
        &db,
        DbBackend::Sqlite,
        "UPDATE bookclerk_schema_migrations SET checksum = 'deadbeef' WHERE state = 'unreleased'",
    )
    .await
    .expect("tamper");
    let err = apply_host_schema(&db).await.expect_err("checksum");
    assert!(
        err.to_string().contains("does not match this binary"),
        "{err}"
    );
    assert!(err.to_string().contains("cargo reset --yes"), "{err}");
}

#[tokio::test]
async fn frozen_newer_than_empty_plan_fails_closed() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    apply_host_schema(&db).await.expect("apply");
    exec_sql(
        &db,
        DbBackend::Sqlite,
        "DELETE FROM bookclerk_schema_migrations WHERE state = 'unreleased'",
    )
    .await
    .expect("drop unreleased");
    exec_sql(
            &db,
            DbBackend::Sqlite,
            "INSERT INTO bookclerk_schema_migrations (namespace, version, state, checksum, app_version, applied_at) \
             VALUES ('bookclerk', 99, 'frozen', 'abc', 'test', 't')",
        )
        .await
        .expect("fake frozen");
    let err = apply_host_schema(&db).await.expect_err("newer frozen");
    assert!(err.to_string().contains("newer than this binary"), "{err}");
    assert!(err.to_string().contains("frozen@99"), "{err}");
}

#[tokio::test]
async fn unreleased_base_must_match_frozen_history() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    apply_host_schema(&db).await.expect("apply");
    exec_sql(
        &db,
        DbBackend::Sqlite,
        "UPDATE bookclerk_schema_migrations SET version = 1 WHERE state = 'unreleased'",
    )
    .await
    .expect("bump base");
    let err = current_schema_state(&db)
        .await
        .expect_err("base without frozen");
    assert!(err.to_string().contains("no frozen base row"), "{err}");

    exec_sql(
            &db,
            DbBackend::Sqlite,
            "INSERT INTO bookclerk_schema_migrations (namespace, version, state, checksum, app_version, applied_at) \
             VALUES ('bookclerk', 1, 'frozen', 'f1', 'test', 't')",
        )
        .await
        .expect("frozen v1");
    let state = current_schema_state(&db).await.unwrap();
    assert_eq!(
        state,
        SchemaState::Unreleased {
            base_version: 1,
            checksum: unreleased_checksum(),
        }
    );

    exec_sql(
        &db,
        DbBackend::Sqlite,
        "UPDATE bookclerk_schema_migrations SET version = 0 WHERE state = 'unreleased'",
    )
    .await
    .expect("reset base 0");
    let err = current_schema_state(&db)
        .await
        .expect_err("base 0 with frozen v1");
    assert!(err.to_string().contains("does not match frozen@1"), "{err}");
}

#[test]
fn foreign_key_is_not_schema_apply_retryable() {
    let err = LibraryError::from_db_err(sea_orm::DbErr::Custom(
        "SQLITE_CONSTRAINT_FOREIGNKEY (787)".into(),
    ));
    assert!(!err.is_schema_apply_retryable(), "{err}");
    let unique = LibraryError::from_db_err(sea_orm::DbErr::Custom(
        "SQLITE_CONSTRAINT_UNIQUE (2067)".into(),
    ));
    assert!(unique.is_schema_apply_retryable(), "{unique}");
    let check = LibraryError::from_db_err(sea_orm::DbErr::Custom(
        "SQLITE_CONSTRAINT_CHECK (275)".into(),
    ));
    assert!(!check.is_schema_apply_retryable(), "{check}");
    let notnull = LibraryError::from_db_err(sea_orm::DbErr::Custom(
        "SQLITE_CONSTRAINT_NOTNULL (1299)".into(),
    ));
    assert!(!notnull.is_schema_apply_retryable(), "{notnull}");
}

#[tokio::test]
async fn contradictory_and_malformed_markers_fail_closed() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    apply_host_schema(&db).await.expect("apply");

    exec_sql(
        &db,
        DbBackend::Sqlite,
        "UPDATE bookclerk_schema_migrations SET checksum = '' WHERE state = 'unreleased'",
    )
    .await
    .expect("empty checksum");
    let err = current_schema_state(&db).await.expect_err("empty checksum");
    assert!(err.to_string().contains("missing a checksum"), "{err}");

    exec_sql(
        &db,
        DbBackend::Sqlite,
        &format!(
            "UPDATE bookclerk_schema_migrations SET checksum = '{}' WHERE state = 'unreleased'",
            unreleased_checksum()
        ),
    )
    .await
    .expect("restore checksum");
    exec_sql(
            &db,
            DbBackend::Sqlite,
            "INSERT INTO bookclerk_schema_migrations (namespace, version, state, checksum, app_version, applied_at) \
             VALUES ('bookclerk', 1, 'unreleased', 'other', 'test', 't')",
        )
        .await
        .expect("second unreleased");
    let err = current_schema_state(&db)
        .await
        .expect_err("multiple unreleased");
    assert!(err.to_string().contains("multiple unreleased"), "{err}");

    exec_sql(
        &db,
        DbBackend::Sqlite,
        "DELETE FROM bookclerk_schema_migrations WHERE checksum = 'other'",
    )
    .await
    .expect("drop extra");
    exec_sql(
        &db,
        DbBackend::Sqlite,
        "UPDATE bookclerk_schema_migrations SET state = 'weird' WHERE state = 'unreleased'",
    )
    .await
    .expect("unknown state");
    let err = current_schema_state(&db).await.expect_err("unknown state");
    assert!(err.to_string().contains("unrecognized"), "{err}");
}

#[tokio::test]
async fn leftover_pragma_does_not_block_schema_migrations_apply() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    exec_sql(&db, DbBackend::Sqlite, "PRAGMA user_version = 99")
        .await
        .expect("bump");
    apply_host_schema(&db)
        .await
        .expect("pragma is adapter-private");
    assert!(matches!(
        current_schema_state(&db).await.expect("state"),
        SchemaState::Unreleased { .. } | SchemaState::Frozen { .. }
    ));
}

#[tokio::test]
async fn host_tables_without_marker_fail_closed() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    apply_host_schema(&db).await.expect("apply");
    exec_sql(
        &db,
        DbBackend::Sqlite,
        "DELETE FROM bookclerk_schema_migrations",
    )
    .await
    .expect("drop marker");
    let err = apply_host_schema(&db).await.expect_err("malformed");
    assert!(
        err.to_string().contains("without a schema state marker")
            || err.to_string().contains("recreate"),
        "{err}"
    );
}

#[tokio::test]
async fn foreign_keys_are_enforced_after_unreleased_apply() {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .expect("unmigrated sqlite");
    apply_host_schema(&db).await.expect("apply");
    let err = exec_sql(
        &db,
        DbBackend::Sqlite,
        "INSERT INTO account_scan_state (plugin_key, account_id, updated_at) \
             VALUES ('audible', 'missing', 't')",
    )
    .await
    .expect_err("fk");
    let s = err.to_string().to_lowercase();
    assert!(
        s.contains("foreign") || s.contains("constraint") || s.contains("787"),
        "{err}"
    );
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_sqlx_unique_violation_is_conflict() {
    if std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .is_none()
    {
        return;
    }
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap();
    let db = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect");
    let backend = sea_orm::ConnectionTrait::get_database_backend(&db);
    let table = format!("uniq_{}", uuid::Uuid::new_v4().as_simple());
    sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(
            backend,
            format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"),
        ),
    )
    .await
    .expect("create table");
    sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(backend, format!("INSERT INTO {table} (id) VALUES (1)")),
    )
    .await
    .expect("insert");
    let err = sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(backend, format!("INSERT INTO {table} (id) VALUES (1)")),
    )
    .await
    .expect_err("duplicate key");
    let _ = sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(backend, format!("DROP TABLE IF EXISTS {table}")),
    )
    .await;
    assert_eq!(
        bookclerk_db_exec::classify_db_err(&err),
        bookclerk_db_exec::DbErrorClass::Conflict,
        "display={err} debug={err:?}"
    );
    assert!(
        matches!(LibraryError::from_db_err(err), LibraryError::Conflict(_)),
        "typed 23505 must map to Conflict even when Display omits the SQLSTATE"
    );
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_sqlx_fk_is_not_schema_apply_retryable() {
    if std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .is_none()
    {
        return;
    }
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap();
    let db = sea_orm::Database::connect(url.as_str())
        .await
        .expect("connect");
    let backend = sea_orm::ConnectionTrait::get_database_backend(&db);
    let suffix = uuid::Uuid::new_v4().as_simple().to_string();
    let parent = format!("fk_p_{suffix}");
    let child = format!("fk_c_{suffix}");
    sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(
            backend,
            format!("CREATE TABLE {parent} (id INTEGER PRIMARY KEY)"),
        ),
    )
    .await
    .expect("parent");
    sea_orm::ConnectionTrait::execute_raw(
            &db,
            sea_orm::Statement::from_string(
                backend,
                format!(
                    "CREATE TABLE {child} (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES {parent}(id))"
                ),
            ),
        )
        .await
        .expect("child");
    let err = sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(
            backend,
            format!("INSERT INTO {child} (id, parent_id) VALUES (1, 99)"),
        ),
    )
    .await
    .expect_err("fk");
    let _ = sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(backend, format!("DROP TABLE IF EXISTS {child}")),
    )
    .await;
    let _ = sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(backend, format!("DROP TABLE IF EXISTS {parent}")),
    )
    .await;
    assert_eq!(
        bookclerk_db_exec::classify_db_err(&err),
        bookclerk_db_exec::DbErrorClass::Other,
        "display={err} debug={err:?}"
    );
    assert!(!LibraryError::from_db_err(err).is_schema_apply_retryable());
}

/// Applies the host schema on `db`, counting full-pack batches in `packs`.
async fn counted_apply(
    db: &DatabaseConnection,
    packs: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> Result<()> {
    let exec = db.clone();
    apply_host_schema_with_batch(db, move |stmts| {
        let exec = exec.clone();
        let packs = packs.clone();
        async move {
            if stmts.len() > 1 {
                packs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            run_atomic_ddl(&exec, "schema-apply", stmts).await
        }
    })
    .await
}

async fn two_file_connections(dir: &std::path::Path) -> (DatabaseConnection, DatabaseConnection) {
    let path = dir.join("library.db");
    let a = bookclerk_plugin_database_sqlite::open(&path).await.unwrap();
    let b = bookclerk_plugin_database_sqlite::open(&path).await.unwrap();
    (a, b)
}

#[tokio::test]
async fn concurrent_starters_produce_exactly_one_migrator() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = two_file_connections(dir.path()).await;
    let packs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (left, right) = tokio::join!(
        counted_apply(&a, packs.clone()),
        counted_apply(&b, packs.clone())
    );
    left.expect("starter a");
    right.expect("starter b");
    assert_eq!(packs.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(matches!(
        current_schema_state(&b).await.unwrap(),
        SchemaState::Unreleased { .. }
    ));
    // The migrator released its lease; the row records who it was.
    let lease = load_lease_on(&a, MIGRATION_LEASE).await.unwrap().unwrap();
    assert!(lease.holder.starts_with("pid"), "{lease:?}");
    assert_eq!(lease.expires_at_ms, 0);
    // A matching database is only checked: no lease, no batch.
    counted_apply(&a, packs.clone()).await.unwrap();
    assert_eq!(packs.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        load_lease_on(&a, MIGRATION_LEASE).await.unwrap().unwrap(),
        lease
    );
}

#[tokio::test]
async fn a_waiting_starter_takes_over_a_dead_migrators_lease() {
    // The dead holder's lease lapses after 200 ms (below); the starter
    // that takes over holds its own for 5 s, so a loaded test runner
    // stalling past a short TTL mid-migration cannot cost it the lease.
    MIGRATION_LEASE_TIMING.with(|t| {
        t.set(Some((Duration::from_secs(5), Duration::from_secs(10))));
    });
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = two_file_connections(dir.path()).await;
    ensure_schema_migrations(&a).await.unwrap();
    run_atomic_ddl(&a, "lease-table", vec![LIBRARY_LEASES_DDL.to_string()])
        .await
        .unwrap();
    // A starter took the lease, then died before applying anything.
    acquire_lease_on(&a, MIGRATION_LEASE, "dead", Duration::from_millis(200))
        .await
        .unwrap()
        .unwrap();
    let packs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    counted_apply(&b, packs.clone()).await.expect("takeover");
    assert_eq!(packs.load(std::sync::atomic::Ordering::SeqCst), 1);
    let lease = load_lease_on(&a, MIGRATION_LEASE).await.unwrap().unwrap();
    assert_eq!(lease.token, 2, "{lease:?}");
    assert_ne!(lease.holder, "dead");
    MIGRATION_LEASE_TIMING.with(|t| t.set(None));
}

#[tokio::test]
async fn a_starter_fails_closed_while_another_holds_the_migration_lease() {
    MIGRATION_LEASE_TIMING.with(|t| {
        t.set(Some((Duration::from_secs(60), Duration::from_millis(300))));
    });
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = two_file_connections(dir.path()).await;
    ensure_schema_migrations(&a).await.unwrap();
    run_atomic_ddl(&a, "lease-table", vec![LIBRARY_LEASES_DDL.to_string()])
        .await
        .unwrap();
    acquire_lease_on(&a, MIGRATION_LEASE, "busy", Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let packs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let err = counted_apply(&b, packs.clone())
        .await
        .expect_err("bounded wait");
    assert!(
        err.to_string().contains("another starter is migrating"),
        "{err}"
    );
    assert!(err.to_string().contains("busy"), "{err}");
    assert_eq!(packs.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        current_schema_state(&b).await.unwrap(),
        SchemaState::Uninitialized
    );
    MIGRATION_LEASE_TIMING.with(|t| t.set(None));
}

#[tokio::test]
async fn a_migrator_that_lost_its_lease_runs_no_ddl() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = two_file_connections(dir.path()).await;
    ensure_schema_migrations(&a).await.unwrap();
    run_atomic_ddl(&a, "lease-table", vec![LIBRARY_LEASES_DDL.to_string()])
        .await
        .unwrap();
    let stale = acquire_lease_on(&a, MIGRATION_LEASE, "stale", Duration::from_millis(50))
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    acquire_lease_on(&b, MIGRATION_LEASE, "new", Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let packs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = packs.clone();
    let exec = a.clone();
    let mut run = move |stmts: Vec<String>| {
        let counter = counter.clone();
        let exec = exec.clone();
        async move {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            run_atomic_ddl(&exec, "schema-apply", stmts).await
        }
    };
    let opts = SchemaApplyOptions::default();
    let err = migrate_under_lease(&a, &mut run, &stale, LeasedMigration::Reconcile(&opts))
        .await
        .expect_err("fenced");
    assert!(
        err.to_string().contains("lost the schema migration lease"),
        "{err}"
    );
    assert_eq!(packs.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        current_schema_state(&a).await.unwrap(),
        SchemaState::Uninitialized
    );
}

#[tokio::test]
async fn db_migrate_runs_under_the_migration_lease() {
    static PLAN: &[HostMigrationStep] = &[HostMigrationStep {
        version: 1,
        steps: &[MigrationOp::Schema(
            "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)",
        )],
        down: None,
        introduced_in: "0.0.0",
    }];
    let _plan = crate::migrations::override_host_migration_plan(PLAN);
    MIGRATION_LEASE_TIMING.with(|t| {
        t.set(Some((Duration::from_secs(60), Duration::from_millis(300))));
    });
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = two_file_connections(dir.path()).await;
    ensure_schema_migrations(&a).await.unwrap();
    run_atomic_ddl(&a, "lease-table", vec![LIBRARY_LEASES_DDL.to_string()])
        .await
        .unwrap();
    let busy = acquire_lease_on(&a, MIGRATION_LEASE, "busy", Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let batches = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let run = |db: &DatabaseConnection| {
        let counter = batches.clone();
        let exec = db.clone();
        move |stmts: Vec<String>| {
            let counter = counter.clone();
            let exec = exec.clone();
            async move {
                // `CREATE TABLE IF NOT EXISTS library_leases` runs before
                // the lease; count only the walk's own batches.
                if stmts != [LIBRARY_LEASES_DDL] {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                run_atomic_ddl(&exec, "schema-migrate", stmts).await
            }
        }
    };
    // Another migrator holds the lease: the walk waits, then fails closed
    // without a batch.
    let err = migrate_host_schema_to_with_batch(&b, 1, SchemaApplyOptions::default(), run(&b))
        .await
        .expect_err("lease held elsewhere");
    assert!(
        err.to_string().contains("another starter is migrating"),
        "{err}"
    );
    assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        current_schema_state(&b).await.unwrap(),
        SchemaState::Uninitialized
    );
    // Once it is free, the walk takes the lease, applies, and releases it.
    release_lease_on(&a, &busy).await.unwrap();
    let walk = migrate_host_schema_to_with_batch(&b, 1, SchemaApplyOptions::default(), run(&b))
        .await
        .expect("walk");
    assert_eq!(walk.stopped_at, 1);
    assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(matches!(
        current_schema_state(&a).await.unwrap(),
        SchemaState::Frozen { version: 1, .. }
    ));
    let lease = load_lease_on(&a, MIGRATION_LEASE).await.unwrap().unwrap();
    assert!(lease.holder.starts_with("pid"), "{lease:?}");
    assert_eq!((lease.token, lease.expires_at_ms), (2, 0));
    MIGRATION_LEASE_TIMING.with(|t| t.set(None));
}

#[tokio::test]
async fn the_lease_renewer_retries_errors_and_stops_only_once_the_lease_is_lost() {
    let ttl = Duration::from_millis(300);
    let lease = LibraryLease {
        name: MIGRATION_LEASE.into(),
        holder: "h".into(),
        token: 1,
        expires_at_ms: i64::MAX,
    };
    let transient = || Err(LibraryError::Other(anyhow::anyhow!("database busy")));
    // Transient errors are retried; a renewal that finds the lease taken
    // stops the renewer.
    let mut script = vec![Ok(None), Ok(Some(lease.clone())), transient(), transient()];
    let calls = std::cell::Cell::new(0_usize);
    let lost = AtomicBool::new(false);
    keep_migration_lease(
        || {
            calls.set(calls.get() + 1);
            std::future::ready(script.pop().expect("renewed after the lease was lost"))
        },
        ttl,
        &lost,
    )
    .await;
    assert_eq!(calls.get(), 4);
    assert!(lost.load(Ordering::SeqCst));
    // Renewals that keep failing for a full TTL count as lost.
    let calls = std::cell::Cell::new(0_usize);
    let lost = AtomicBool::new(false);
    keep_migration_lease(
        || {
            calls.set(calls.get() + 1);
            std::future::ready(transient())
        },
        ttl,
        &lost,
    )
    .await;
    assert!(lost.load(Ordering::SeqCst));
    assert!((2..=4).contains(&calls.get()), "{}", calls.get());
}
