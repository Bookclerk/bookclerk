
use super::*;
use crate::apply_binding_bootstrap;
use bookclerk_plugin_abi::{GuestSqlPolicy, MAX_PLUGIN_MIGRATION_OPS};

fn schema(sql: &str) -> PluginMigrationOp {
    PluginMigrationOp::Schema(sql.to_string())
}

fn data(sql: &str) -> PluginMigrationOp {
    PluginMigrationOp::Data(sql.to_string())
}

fn mig(id: &str, operations: Vec<PluginMigrationOp>) -> PluginMigration {
    PluginMigration {
        id: id.into(),
        operations,
    }
}

fn notes_create() -> PluginMigrationOp {
    schema(
        "CREATE TABLE IF NOT EXISTS notes (\
                id INTEGER PRIMARY KEY, \
                body TEXT NOT NULL\
            )",
    )
}

fn seq(migrations: Vec<PluginMigration>) -> PluginMigrationSequence {
    prove_plugin_migration_sequence(migrations).expect("prove")
}

#[test]
fn prove_rejects_count_plus_one_before_semantic_sql() {
    let migrations: Vec<_> = (0..MAX_LIST_PAGE as usize + 1)
        .map(|i| mig(&format!("m{i:03}"), vec![schema("x")]))
        .collect();
    let err = prove_plugin_migration_sequence(migrations).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("payload_too_large") || msg.contains("maxListPage"),
        "{err}"
    );
}

#[test]
fn prove_runs_at_ops_limit() {
    let extra = MAX_PLUGIN_MIGRATION_OPS as usize - 1;
    let mut ops = vec![notes_create()];
    for i in 0..extra {
        ops.push(data(&format!(
            "INSERT INTO notes (id, body) VALUES ({i}, 'x')"
        )));
    }
    seq(vec![mig("bulk", ops)]);
}

#[test]
fn each_apply_batch_is_slot_ops_journal() {
    let registered = seq(vec![mig("create-notes", vec![notes_create()])]);
    let batches =
        remaining_plugin_suffix_batches(&PluginMigrationHistory::default(), &registered).unwrap();
    assert_eq!(batches.len(), 1);
    let batch = &batches[0];
    assert!(batch.len() >= 4, "{batch:?}");
    assert!(
        batch[0].contains("bookclerk_slots") && batch[0].contains("INSERT OR IGNORE"),
        "{}",
        batch[0]
    );
    assert!(
        batch[1].contains("bookclerk_slots") && batch[1].contains("UPDATE"),
        "{}",
        batch[1]
    );
    assert!(batch[2].to_ascii_uppercase().contains("CREATE TABLE"));
    assert!(
        batch.last().unwrap().contains(PLUGIN_MIGRATIONS_TABLE),
        "{}",
        batch.last().unwrap()
    );
}

async fn binding_db() -> DatabaseConnection {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .unwrap();
    apply_binding_bootstrap(&db).await.unwrap();
    db
}

#[test]
fn opaque_ids_need_no_numeric_meaning() {
    let registered = seq(vec![
        mig("create-notes", vec![notes_create()]),
        mig(
            "20240101T000000Z",
            vec![schema(
                "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
            )],
        ),
        mig(
            "550e8400-e29b-41d4-a716-446655440000",
            vec![data("INSERT INTO notes (id, body) VALUES (1, 'seed')")],
        ),
    ]);
    assert_eq!(registered.migrations.len(), 3);
    assert_eq!(registered.migrations[0].id, "create-notes");
}

#[test]
fn evolving_env_second_migration_indexes_first_table() {
    seq(vec![
        mig("a", vec![notes_create()]),
        mig(
            "b",
            vec![schema(
                "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
            )],
        ),
    ]);
}

#[test]
fn plugin_binding_type_env_keeps_bootstrap_and_prefix_schema() {
    let registered = seq(vec![
        mig("a", vec![notes_create()]),
        mig(
            "b",
            vec![data("INSERT INTO notes (id, body) VALUES (1, 'seed')")],
        ),
    ]);
    let before = plugin_binding_type_env(&registered, 0);
    assert!(before.has_table(PLUGIN_MIGRATIONS_TABLE));
    assert!(!before.has_table("notes"));
    let after_create = plugin_binding_type_env(&registered, 1);
    assert!(after_create.has_table("notes"));
    assert_eq!(
        after_create.column_type("notes", "body"),
        Some(bookclerk_plugin_abi::SqlType::Text)
    );
}

#[test]
fn three_dependent_migrations_prove() {
    seq(vec![
        mig("a", vec![notes_create()]),
        mig(
            "b",
            vec![schema(
                "CREATE TABLE IF NOT EXISTS tags (\
                    id INTEGER PRIMARY KEY, \
                    note_id INTEGER NOT NULL\
                )",
            )],
        ),
        mig(
            "c",
            vec![data("INSERT INTO tags (id, note_id) VALUES (1, 1)")],
        ),
    ]);
}

#[test]
fn invalid_sql_fails_before_use() {
    let err = prove_plugin_migration_sequence(vec![mig(
        "bad",
        vec![schema(
            "CREATE TABLE IF NOT EXISTS nope (id INTEGER PRIMARY KEY, x DATETIME)",
        )],
    )])
    .unwrap_err();
    assert!(
        err.to_string().contains("typecheck")
            || err.to_string().contains("DATETIME")
            || err.to_string().to_lowercase().contains("not allowed")
            || err.to_string().to_lowercase().contains("type"),
        "{err}"
    );
}

#[test]
fn registration_cannot_name_journal() {
    let err = prove_plugin_migration_sequence(vec![mig(
        "evil",
        vec![schema(
            "CREATE TABLE IF NOT EXISTS bookclerk_plugin_migrations (\
                    ordinal INTEGER PRIMARY KEY NOT NULL, \
                    migration_id TEXT NOT NULL, \
                    checksum TEXT NOT NULL, \
                    applied_at TEXT NOT NULL\
                )",
        )],
    )])
    .unwrap_err();
    assert!(
        err.to_string().contains("bookclerk_plugin_migrations")
            || err.to_string().to_lowercase().contains("reserved"),
        "{err}"
    );
}

#[test]
fn noncontiguous_numeric_looking_ids_are_opaque() {
    seq(vec![
        mig("10", vec![notes_create()]),
        mig(
            "3",
            vec![schema(
                "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
            )],
        ),
    ]);
}

fn n_table_migs(n: usize) -> Vec<PluginMigration> {
    (0..n)
        .map(|i| {
            mig(
                &format!("m{i:03}"),
                vec![schema(&format!(
                    "CREATE TABLE IF NOT EXISTS t{i} (id INTEGER PRIMARY KEY NOT NULL)"
                ))],
            )
        })
        .collect()
}

#[test]
fn next_pending_indexes_registration_after_prefix() {
    let registered = seq(n_table_migs(3));
    let empty = PluginMigrationHistory::default();
    let (ordinal, migration) = next_pending_plugin_migration(&empty, &registered)
        .unwrap()
        .expect("first");
    assert_eq!(ordinal, 0);
    assert_eq!(migration.id, "m000");
    let history = PluginMigrationHistory {
        entries: vec![PluginJournalEntry {
            ordinal: 0,
            migration_id: registered.migrations[0].id.clone(),
            checksum: registered.migrations[0].checksum.clone(),
        }],
    };
    let (ordinal, migration) = next_pending_plugin_migration(&history, &registered)
        .unwrap()
        .expect("second");
    assert_eq!(ordinal, 1);
    assert_eq!(migration.id, "m001");
    let done = PluginMigrationHistory {
        entries: registered
            .migrations
            .iter()
            .enumerate()
            .map(|(i, m)| PluginJournalEntry {
                ordinal: i64::try_from(i).unwrap(),
                migration_id: m.id.clone(),
                checksum: m.checksum.clone(),
            })
            .collect(),
    };
    assert!(next_pending_plugin_migration(&done, &registered)
        .unwrap()
        .is_none());
}

#[test]
fn second_migration_without_prior_table_fails() {
    let err = prove_plugin_migration_sequence(vec![mig(
        "idx-only",
        vec![schema(
            "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
        )],
    )])
    .unwrap_err();
    assert!(
        err.to_string().contains("typecheck") || err.to_string().contains("notes"),
        "{err}"
    );
}

#[tokio::test]
async fn reregister_identical_history_is_noop() {
    let db = binding_db().await;
    let registered = seq(vec![mig("create-notes", vec![notes_create()])]);
    let first = apply_plugin_migrations(&db, &registered, 0).await.unwrap();
    let second = apply_plugin_migrations(&db, &registered, 0).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(first.len(), 1);
    assert_eq!(first.entries[0].migration_id, "create-notes");
    assert_eq!(first.digest(), second.digest());
}

#[tokio::test]
async fn sixteen_migrations_apply_from_empty_beyond_retry_cap() {
    let db = binding_db().await;
    let n = MAX_PLUGIN_MIGRATION_APPLY_ATTEMPTS * 2;
    assert!(n > MAX_PLUGIN_MIGRATION_APPLY_ATTEMPTS);
    let registered = seq(n_table_migs(n));
    let history = apply_plugin_migrations(&db, &registered, 0).await.unwrap();
    assert_eq!(history.len(), n);
    for (i, entry) in history.entries.iter().enumerate() {
        assert_eq!(entry.ordinal, i64::try_from(i).unwrap());
        assert_eq!(entry.migration_id, registered.migrations[i].id);
        assert_eq!(entry.checksum, registered.migrations[i].checksum);
    }
}

#[tokio::test]
async fn append_runs_only_suffix() {
    let db = binding_db().await;
    let v1 = seq(vec![mig("create-notes", vec![notes_create()])]);
    apply_plugin_migrations(&db, &v1, 0).await.unwrap();
    sea_orm::ConnectionTrait::execute_raw(
        &db,
        sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "INSERT INTO notes (id, body) VALUES (1, 'kept')",
        ),
    )
    .await
    .unwrap();
    let v2 = seq(vec![
        mig("create-notes", vec![notes_create()]),
        mig(
            "idx",
            vec![schema(
                "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
            )],
        ),
    ]);
    let after = apply_plugin_migrations(&db, &v2, 0).await.unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(after.entries[1].migration_id, "idx");
    let rows = sea_orm::ConnectionTrait::query_all_raw(
        &db,
        sea_orm::Statement::from_string(sea_orm::DbBackend::Sqlite, "SELECT body FROM notes"),
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
}

#[tokio::test]
async fn edit_applied_sql_fails() {
    let db = binding_db().await;
    let original = seq(vec![mig("create-notes", vec![notes_create()])]);
    apply_plugin_migrations(&db, &original, 0).await.unwrap();
    let edited = seq(vec![mig(
        "create-notes",
        vec![schema(
            "CREATE TABLE IF NOT EXISTS notes (\
                    id INTEGER PRIMARY KEY, \
                    body TEXT NOT NULL, \
                    extra INTEGER\
                )",
        )],
    )]);
    let err = apply_plugin_migrations(&db, &edited, 0).await.unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");
}

#[tokio::test]
async fn rename_applied_id_fails() {
    let db = binding_db().await;
    let original = seq(vec![mig("create-notes", vec![notes_create()])]);
    apply_plugin_migrations(&db, &original, 0).await.unwrap();
    let renamed = seq(vec![mig("notes-v1", vec![notes_create()])]);
    let err = apply_plugin_migrations(&db, &renamed, 0).await.unwrap_err();
    assert!(
        err.to_string().contains("does not match") || err.to_string().contains("renamed"),
        "{err}"
    );
}

#[tokio::test]
async fn reorder_applied_fails() {
    let db = binding_db().await;
    let original = seq(vec![
        mig("a", vec![notes_create()]),
        mig(
            "b",
            vec![schema(
                "CREATE TABLE IF NOT EXISTS tags (id INTEGER PRIMARY KEY, label TEXT NOT NULL)",
            )],
        ),
    ]);
    apply_plugin_migrations(&db, &original, 0).await.unwrap();
    let reordered = seq(vec![
        mig(
            "b",
            vec![schema(
                "CREATE TABLE IF NOT EXISTS tags (id INTEGER PRIMARY KEY, label TEXT NOT NULL)",
            )],
        ),
        mig("a", vec![notes_create()]),
    ]);
    let err = apply_plugin_migrations(&db, &reordered, 0)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("does not match") || err.to_string().contains("reordered"),
        "{err}"
    );
}

#[tokio::test]
async fn remove_applied_fails() {
    let db = binding_db().await;
    let original = seq(vec![
        mig("a", vec![notes_create()]),
        mig(
            "b",
            vec![schema(
                "CREATE TABLE IF NOT EXISTS tags (id INTEGER PRIMARY KEY, label TEXT NOT NULL)",
            )],
        ),
    ]);
    apply_plugin_migrations(&db, &original, 0).await.unwrap();
    let removed = seq(vec![mig("a", vec![notes_create()])]);
    let err = apply_plugin_migrations(&db, &removed, 0).await.unwrap_err();
    assert!(err.to_string().contains("longer than"), "{err}");
}

#[tokio::test]
async fn two_nodes_racing_suffix_converge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("race.db");
    let a = bookclerk_plugin_database_sqlite::open(&path).await.unwrap();
    apply_binding_bootstrap(&a).await.unwrap();
    let b = bookclerk_plugin_database_sqlite::open(&path).await.unwrap();
    let registered = seq(vec![mig("create-notes", vec![notes_create()])]);
    let (ra, rb) = tokio::join!(
        apply_plugin_migrations(&a, &registered, 0),
        apply_plugin_migrations(&b, &registered, 0)
    );
    let ha = ra.expect("node a");
    let hb = rb.expect("node b");
    assert_eq!(ha.digest(), hb.digest());
    assert_eq!(ha.len(), 1);
}

#[tokio::test]
async fn lost_completion_retries_when_journal_absent() {
    let db = binding_db().await;
    let registered = seq(vec![mig("create-notes", vec![notes_create()])]);
    let batch = remaining_plugin_suffix_batches(&PluginMigrationHistory::default(), &registered)
        .unwrap()
        .into_iter()
        .next()
        .expect("one suffix");
    let expanded =
        bookclerk_db_exec::expand_host_schema_batch(sea_orm::DatabaseBackend::Sqlite, &batch)
            .expect("lower")
            .unwrap_or(batch);
    let skip = u32::try_from(expanded.len().saturating_sub(1)).unwrap_or(0);
    crate::inject_atomic_interrupt_after(
        crate::AtomicInterruptPhase::BetweenStatements,
        crate::AtomicInterruptKind::Cancel,
        skip,
    );
    let err = apply_plugin_migrations(&db, &registered, 0)
        .await
        .expect_err("interrupt before journal");
    assert!(err.to_string().to_lowercase().contains("cancel"), "{err}");
    let before = load_plugin_migration_history(&db).await.unwrap();
    assert!(before.is_empty());
    let after = apply_plugin_migrations(&db, &registered, 0).await.unwrap();
    assert_eq!(after.len(), 1);
}

#[tokio::test]
async fn ambiguous_completion_reread_recognizes_commit() {
    let db = binding_db().await;
    let registered = seq(vec![mig("create-notes", vec![notes_create()])]);
    let batch = remaining_plugin_suffix_batches(&PluginMigrationHistory::default(), &registered)
        .unwrap()
        .into_iter()
        .next()
        .expect("one suffix");
    run_plugin_atomic(
        &db,
        "lost-reply",
        batch,
        &plugin_binding_type_env(&registered, 0),
    )
    .await
    .expect("durable apply whose reply the caller never saw");
    let after = apply_plugin_migrations(&db, &registered, 0).await.unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after.entries[0].migration_id, "create-notes");
}

#[tokio::test]
async fn stale_session_fails_after_peer_advances() {
    let db = binding_db().await;
    let v1 = seq(vec![mig("create-notes", vec![notes_create()])]);
    let expected = apply_plugin_migrations(&db, &v1, 0).await.unwrap();
    let v2 = seq(vec![
        mig("create-notes", vec![notes_create()]),
        mig(
            "idx",
            vec![schema(
                "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
            )],
        ),
    ]);
    apply_plugin_migrations(&db, &v2, 0).await.unwrap();
    let observed = load_plugin_migration_history(&db).await.unwrap();
    let err = plugin_history_session_matches(&expected.digest(), &observed).unwrap_err();
    assert!(err.to_string().contains("history advanced"), "{err}");
}

#[tokio::test]
async fn restore_older_history_then_suffix_applies() {
    use crate::backup::capture::capture_plugin_unit;
    use crate::backup::repository::BackupRepository;
    use crate::backup::restore::restore_backup_unit;
    use crate::backup::{CanonicalExportOpts, CanonicalRestoreKind, CanonicalRestoreOpts};

    let src = binding_db().await;
    let v1 = seq(vec![mig("create-notes", vec![notes_create()])]);
    let src_history = apply_plugin_migrations(&src, &v1, 0).await.unwrap();
    let files = tempfile::tempdir().unwrap();
    let repo = BackupRepository::open(files.path()).unwrap();
    let unit = capture_plugin_unit(
        &src,
        &repo,
        &CanonicalExportOpts::default(),
        "echo_sql",
        "notes",
        "sqlite",
    )
    .await
    .unwrap();
    assert_eq!(unit.plugin_schema_namespace.as_deref(), Some("echo_sql"));
    assert_eq!(
        unit.plugin_schema_checksum.as_deref(),
        Some(src_history.digest().as_str())
    );
    assert_eq!(
        unit.plugin_schema_state.as_deref(),
        Some(src_history.display().as_str())
    );
    let restored = binding_db().await;
    restore_backup_unit(
        &restored,
        &repo,
        &unit,
        CanonicalRestoreKind::PluginBinding,
        &CanonicalRestoreOpts::default(),
        false,
    )
    .await
    .unwrap();
    let history = load_plugin_migration_history(&restored).await.unwrap();
    assert_eq!(history.len(), 1);
    let v2 = seq(vec![
        mig("create-notes", vec![notes_create()]),
        mig(
            "idx",
            vec![schema(
                "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
            )],
        ),
    ]);
    let after = apply_plugin_migrations(&restored, &v2, 0).await.unwrap();
    assert_eq!(after.len(), 2);
}

#[tokio::test]
async fn restore_history_newer_than_plugin_fails() {
    let db = binding_db().await;
    let v2 = seq(vec![
        mig("create-notes", vec![notes_create()]),
        mig(
            "idx",
            vec![schema(
                "CREATE INDEX IF NOT EXISTS notes_body ON notes(body)",
            )],
        ),
    ]);
    apply_plugin_migrations(&db, &v2, 0).await.unwrap();
    let v1 = seq(vec![mig("create-notes", vec![notes_create()])]);
    let err = apply_plugin_migrations(&db, &v1, 0).await.unwrap_err();
    assert!(err.to_string().contains("longer than"), "{err}");
}

#[tokio::test]
async fn binding_owned_rejects_schema_and_journal() {
    let db = binding_db().await;
    let caps = bookclerk_plugin_abi::DbCapabilities::advertised_sqlite();
    let env = bookclerk_db_exec::load_sql_type_env(&db)
        .await
        .expect("binding catalog");
    let policy = GuestSqlPolicy::binding_owned().with_sql_types(env);
    let ddl = ExecuteRequest {
        operation_id: "ddl".into(),
        request_hash: String::new(),
        deadline_unix_ms: 0,
        statements: vec![TypedDbStatement {
            sql: "CREATE TABLE IF NOT EXISTS t (id INTEGER PRIMARY KEY)".into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::AffectedRows,
            parameter_sets: Vec::new(),
        }],
    };
    let err = crate::execute_guest_atomic_with(ddl, &caps, &policy, |_| async {
        Err(bookclerk_plugin_abi::PluginError::internal(
            "binding_owned must reject schema DDL before dispatch",
        ))
    })
    .await
    .unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("schema")
            || err.to_string().to_lowercase().contains("ddl")
            || err.to_string().to_lowercase().contains("create"),
        "{err}"
    );

    let journal = ExecuteRequest {
        operation_id: "j".into(),
        request_hash: String::new(),
        deadline_unix_ms: 0,
        statements: vec![TypedDbStatement {
            sql: format!("SELECT ordinal FROM {PLUGIN_MIGRATIONS_TABLE}"),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Select,
            max_rows: 8,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
    };
    let err = crate::execute_guest_atomic_with(journal, &caps, &policy, |_| async {
        Err(bookclerk_plugin_abi::PluginError::internal(
            "binding_owned must reject journal SQL before dispatch",
        ))
    })
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("bookclerk_plugin_migrations")
            || err.to_string().to_lowercase().contains("reserved")
            || err.to_string().to_lowercase().contains("unauthorized"),
        "{err}"
    );
}

#[test]
fn bookclerk_namespace_unused_for_plugin_history_display() {
    let history = PluginMigrationHistory::default();
    assert!(history.display().starts_with("history@0+"));
    assert!(!history.display().contains("bookclerk"));
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_apply_plugin_migrations_is_idempotent() {
    if std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .is_none()
    {
        return;
    }
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap();
    let db_name = format!("plreg_{}", uuid::Uuid::new_v4().as_simple());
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
    apply_binding_bootstrap(&db).await.unwrap();
    let registered = seq(vec![mig("create-notes", vec![notes_create()])]);
    let first = apply_plugin_migrations(&db, &registered, 0).await.unwrap();
    let second = apply_plugin_migrations(&db, &registered, 0).await.unwrap();
    assert_eq!(first.digest(), second.digest());
    assert_eq!(first.len(), 1);
}
