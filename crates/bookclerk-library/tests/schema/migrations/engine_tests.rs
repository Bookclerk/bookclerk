
use super::*;
use crate::apply_binding_bootstrap;

fn notes_plan(namespace: &str, reversible: bool) -> MigrationPlan {
    let down = reversible.then(|| vec![PlanOp::Schema("DROP TABLE IF EXISTS notes".to_string())]);
    MigrationPlan::try_new(
        namespace,
        vec![MigrationStep {
            version: 1,
            up: vec![PlanOp::Schema(
                "CREATE TABLE IF NOT EXISTS notes (\
                        id INTEGER PRIMARY KEY, \
                        body TEXT NOT NULL\
                    )"
                .into(),
            )],
            down,
            introduced_in: "0.1.0".into(),
        }],
    )
    .expect("notes plan")
}

fn two_step_plan(namespace: &str) -> MigrationPlan {
    MigrationPlan::try_new(
        namespace,
        vec![
            MigrationStep {
                version: 1,
                up: vec![PlanOp::Schema(
                    "CREATE TABLE IF NOT EXISTS notes (\
                            id INTEGER PRIMARY KEY, \
                            body TEXT NOT NULL\
                        )"
                    .into(),
                )],
                down: Some(vec![PlanOp::Schema("DROP TABLE IF EXISTS notes".into())]),
                introduced_in: "0.1.0".into(),
            },
            MigrationStep {
                version: 2,
                up: vec![PlanOp::Schema(
                    "CREATE TABLE IF NOT EXISTS tags (\
                            id INTEGER PRIMARY KEY, \
                            label TEXT NOT NULL\
                        )"
                    .into(),
                )],
                down: Some(vec![PlanOp::Schema("DROP TABLE IF EXISTS tags".into())]),
                introduced_in: "0.2.0".into(),
            },
        ],
    )
    .expect("two-step plan")
}

async fn binding_with_bootstrap() -> DatabaseConnection {
    let db = bookclerk_plugin_database_sqlite::open_memory_unmigrated()
        .await
        .unwrap();
    apply_binding_bootstrap(&db).await.unwrap();
    db
}

#[test]
fn postgres_expanded_binding_bootstrap_is_ddl_or_marker() {
    let planned = crate::binding_bootstrap_plan(&SchemaState::Uninitialized)
        .unwrap()
        .expect("uninitialized bootstrap");
    let expanded =
        bookclerk_db_exec::expand_host_schema_batch(sea_orm::DatabaseBackend::Postgres, &planned)
            .expect("lower")
            .unwrap_or(planned);
    for (i, sql) in expanded.iter().enumerate() {
        let ddl = bookclerk_plugin_abi::statement_is_ddl(sql);
        let marker = bookclerk_db_exec::is_host_schema_version_marker(sql);
        assert!(
            ddl || marker,
            "bootstrap statement {i} is not ddl/marker: {sql}"
        );
    }
}

#[test]
fn schema_slot_lock_sql_is_insert_values() {
    let stmts = slot_lock_sql("echo_sql");
    assert!(stmts[0].contains("VALUES"), "{}", stmts[0]);
    assert!(
        !stmts[0].to_ascii_uppercase().contains("SELECT"),
        "{}",
        stmts[0]
    );
    let lowered =
        bookclerk_db_exec::lower_canonical_ddl_to_postgres(&stmts[0]).expect("slot lock ddl");
    assert!(
        !lowered.contains("SELECT *"),
        "postgres lowering must not wrap slot insert as SELECT *: {lowered}"
    );
}

#[test]
fn empty_plan_means_no_frozen_versions() {
    let plan = MigrationPlan::try_new("echo_sql", Vec::new()).unwrap();
    assert_eq!(plan.max_version(), 0);
    assert_eq!(plan.min_version(), None);
    assert!(forward_steps(&plan, &SchemaState::Uninitialized)
        .unwrap()
        .is_empty());
}

#[test]
fn newer_frozen_than_empty_plan_fails_closed() {
    let plan = MigrationPlan::try_new("echo_sql", Vec::new()).unwrap();
    let err = forward_steps(
        &plan,
        &SchemaState::Frozen {
            version: 1,
            checksum: "abc".into(),
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("no frozen steps"), "{err}");
}

#[test]
fn checksum_mismatch_fails_closed() {
    let plan = notes_plan("echo_sql", true);
    let err = forward_steps(
        &plan,
        &SchemaState::Frozen {
            version: 1,
            checksum: "deadbeef".repeat(8),
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("does not match"), "{err}");
}

#[test]
fn irreversible_downgrade_fails_closed() {
    let plan = notes_plan("echo_sql", false);
    let checksum = plan.steps[0].checksum();
    let err = reverse_steps(
        &plan,
        &SchemaState::Frozen {
            version: 1,
            checksum,
        },
        0,
    )
    .unwrap_err();
    assert!(err.to_string().contains("no validated down"), "{err}");
    assert!(err.to_string().contains("recovery point"), "{err}");
}

fn skipped_version_plan() -> MigrationPlan {
    MigrationPlan::try_new(
        "echo_sql",
        vec![
            MigrationStep {
                version: 1,
                up: vec![PlanOp::Schema(
                    "CREATE TABLE IF NOT EXISTS notes (\
                            id INTEGER PRIMARY KEY, \
                            body TEXT NOT NULL\
                        )"
                    .into(),
                )],
                down: Some(vec![PlanOp::Schema("DROP TABLE IF EXISTS notes".into())]),
                introduced_in: "0.1.0".into(),
            },
            MigrationStep {
                version: 3,
                up: vec![PlanOp::Schema(
                    "CREATE TABLE IF NOT EXISTS tags (\
                            id INTEGER PRIMARY KEY, \
                            label TEXT NOT NULL\
                        )"
                    .into(),
                )],
                down: Some(vec![PlanOp::Schema("DROP TABLE IF EXISTS tags".into())]),
                introduced_in: "0.3.0".into(),
            },
        ],
    )
    .expect("skipped-version plan")
}

#[test]
fn reverse_walks_nonconsecutive_versions() {
    let plan = skipped_version_plan();
    let checksum = plan.step(3).expect("v3").checksum();
    let to_zero = reverse_steps(
        &plan,
        &SchemaState::Frozen {
            version: 3,
            checksum: checksum.clone(),
        },
        0,
    )
    .unwrap();
    assert_eq!(
        to_zero.iter().map(|s| s.version).collect::<Vec<_>>(),
        vec![3, 1]
    );
    let to_one = reverse_steps(
        &plan,
        &SchemaState::Frozen {
            version: 3,
            checksum,
        },
        1,
    )
    .unwrap();
    assert_eq!(
        to_one.iter().map(|s| s.version).collect::<Vec<_>>(),
        vec![3]
    );
}

#[test]
fn session_mismatch_fails_closed() {
    let err = schema_session_matches(
        &SchemaState::Frozen {
            version: 1,
            checksum: "aaa".into(),
        },
        &SchemaState::Frozen {
            version: 2,
            checksum: "bbb".into(),
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("schema advanced"), "{err}");
}

#[tokio::test]
async fn apply_is_idempotent_on_sqlite() {
    let db = binding_with_bootstrap().await;
    let plan = notes_plan("echo_sql", true);
    let first = apply_migration_plan(&db, &plan).await.unwrap();
    let second = apply_migration_plan(&db, &plan).await.unwrap();
    assert_eq!(first, second);
    match first {
        SchemaState::Frozen { version, checksum } => {
            assert_eq!(version, 1);
            assert_eq!(checksum, plan.steps[0].checksum());
        }
        other => panic!("expected frozen, got {other}"),
    }
}

#[tokio::test]
async fn two_nodes_racing_upgrade_converge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("race.db");
    let a = bookclerk_plugin_database_sqlite::open(&path).await.unwrap();
    apply_binding_bootstrap(&a).await.unwrap();
    let b = bookclerk_plugin_database_sqlite::open(&path).await.unwrap();
    let plan_a = notes_plan("echo_sql", true);
    let plan_b = notes_plan("echo_sql", true);
    let (ra, rb) = tokio::join!(
        apply_migration_plan(&a, &plan_a),
        apply_migration_plan(&b, &plan_b)
    );
    let sa = ra.expect("node a");
    let sb = rb.expect("node b");
    assert_eq!(sa, sb);
    assert_eq!(sa.frozen_version(), Some(1));
}

#[tokio::test]
async fn lost_completion_retries_same_step() {
    let db = binding_with_bootstrap().await;
    let plan = notes_plan("echo_sql", true);
    let batch = remaining_upgrade_batches(&plan, &SchemaState::Uninitialized)
        .unwrap()
        .into_iter()
        .next()
        .expect("one frozen step");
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
    let err = apply_migration_plan(&db, &plan)
        .await
        .expect_err("interrupt before marker");
    assert!(err.to_string().to_lowercase().contains("cancel"), "{err}");
    let before = current_schema_state_in(&db, "echo_sql").await.unwrap();
    assert_eq!(before, SchemaState::Uninitialized);
    let state = apply_migration_plan(&db, &plan).await.unwrap();
    assert_eq!(state.frozen_version(), Some(1));
}

#[tokio::test]
async fn newer_schema_older_plan_fails_closed() {
    let db = binding_with_bootstrap().await;
    let v2 = two_step_plan("echo_sql");
    apply_migration_plan(&db, &v2).await.unwrap();
    let v1 = notes_plan("echo_sql", true);
    let err = apply_migration_plan(&db, &v1).await.unwrap_err();
    assert!(
        err.to_string().contains("newer than the installed plan"),
        "{err}"
    );
}

#[tokio::test]
async fn reversible_downgrade_drops_tables() {
    let db = binding_with_bootstrap().await;
    let plan = two_step_plan("echo_sql");
    apply_migration_plan(&db, &plan).await.unwrap();
    let after = downgrade_migration_plan(&db, &plan, 1).await.unwrap();
    assert_eq!(after.frozen_version(), Some(1));
    let tags = sea_orm::ConnectionTrait::query_all_raw(
        &db,
        sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'tags'",
        ),
    )
    .await
    .unwrap();
    assert!(tags.is_empty(), "tags should be dropped");
}

#[tokio::test]
async fn bookclerk_bootstrap_and_plugin_plan_are_separate_namespaces() {
    let db = binding_with_bootstrap().await;
    let boot = current_schema_state_in(&db, crate::BOOKCLERK_SCHEMA_NAMESPACE)
        .await
        .unwrap();
    match boot {
        SchemaState::Unreleased { base_version, .. } => assert_eq!(base_version, 0),
        other => panic!("expected bookclerk unreleased, got {other}"),
    }
    let plan = notes_plan("echo_sql", true);
    apply_migration_plan(&db, &plan).await.unwrap();
    let plugin = current_schema_state_in(&db, "echo_sql").await.unwrap();
    assert_eq!(plugin.frozen_version(), Some(1));
    let boot_after = current_schema_state_in(&db, crate::BOOKCLERK_SCHEMA_NAMESPACE)
        .await
        .unwrap();
    assert_eq!(boot, boot_after);
}

#[tokio::test]
async fn stale_session_fails_closed_after_peer_upgrade() {
    let db = binding_with_bootstrap().await;
    let v1 = notes_plan("echo_sql", true);
    let expected = apply_migration_plan(&db, &v1).await.unwrap();
    let v2 = two_step_plan("echo_sql");
    apply_migration_plan(&db, &v2).await.unwrap();
    let observed = current_schema_state_in(&db, "echo_sql").await.unwrap();
    let err = schema_session_matches(&expected, &observed).unwrap_err();
    assert!(err.to_string().contains("schema advanced"), "{err}");
}

#[tokio::test]
async fn restore_does_not_walk_then_open_forwards() {
    let src = binding_with_bootstrap().await;
    let v1 = notes_plan("echo_sql", true);
    apply_migration_plan(&src, &v1).await.unwrap();
    let restored = binding_with_bootstrap().await;
    // Simulate restore of captured ledger + table without running the plan.
    sea_orm::ConnectionTrait::execute_raw(
        &restored,
        sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            format!(
                "INSERT INTO bookclerk_schema_migrations \
                     (namespace, version, state, checksum, app_version, applied_at) \
                     VALUES ('echo_sql', 1, 'frozen', {}, 'test', 't')",
                crate::migrations::sql_string_literal(&v1.steps[0].checksum())
            ),
        ),
    )
    .await
    .unwrap();
    sea_orm::ConnectionTrait::execute_raw(
        &restored,
        sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)",
        ),
    )
    .await
    .unwrap();
    let before = current_schema_state_in(&restored, "echo_sql")
        .await
        .unwrap();
    assert_eq!(before.frozen_version(), Some(1));
    let v2 = two_step_plan("echo_sql");
    let after = apply_migration_plan(&restored, &v2).await.unwrap();
    assert_eq!(after.frozen_version(), Some(2));
    let tags = sea_orm::ConnectionTrait::query_all_raw(
        &restored,
        sea_orm::Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'tags'",
        ),
    )
    .await
    .unwrap();
    assert_eq!(tags.len(), 1);
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_apply_migration_plan_is_idempotent() {
    if std::env::var("BOOKCLERK_TEST_POSTGRES_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .is_none()
    {
        return;
    }
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").unwrap();
    let db_name = format!("plmig_{}", uuid::Uuid::new_v4().as_simple());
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
    let plan = notes_plan("echo_sql", true);
    let first = apply_migration_plan(&db, &plan).await.unwrap();
    let second = apply_migration_plan(&db, &plan).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(first.frozen_version(), Some(1));
}
