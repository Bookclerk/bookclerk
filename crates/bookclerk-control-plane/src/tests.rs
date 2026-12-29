//! Control-plane identity, configuration, and secret-root tests.

use crate::EntityKind;
use std::path::Path;
use std::sync::Arc;

use bookclerk_config::EventsConfig;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait};
use tempfile::tempdir;
use uuid::Uuid;

use super::secret::align_library_root;
use super::*;
use crate::entities::configuration_documents;
use crate::master_key::{master_key_fingerprint, master_key_path, master_key_test_lock_async};
use crate::require_master_key;
use crate::store::LibraryStore;

pub(super) async fn memory_store() -> LibraryStore {
    LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    )
}

pub(super) async fn file_store(path: &Path) -> LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open_migrated(path)
        .await
        .expect("open sqlite file");
    crate::apply_host_schema(&db).await.expect("schema");
    LibraryStore::from_connection(db)
}

pub(super) fn operator() -> ConfigActor {
    ConfigActor::Operator {
        id: "operator".into(),
    }
}

fn events(retention: u64) -> EventsSettingsV1 {
    EventsSettingsV1 {
        retention_days: retention,
        dead_letter_retention_days: 30,
        concurrency: 1,
    }
}

pub(super) async fn bootstrap_pair(store: &LibraryStore, files: &Path) -> ControlPlaneSession {
    let scratch = files.join("cache");
    bootstrap_control_plane(
        store,
        files,
        &scratch,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect("bootstrap")
}

#[tokio::test]
async fn node_identity_is_stable_and_distinct() {
    let dir = tempdir().unwrap();
    let first = load_or_create_node_identity(dir.path()).unwrap();
    let again = load_or_create_node_identity(dir.path()).unwrap();
    assert_eq!(first.node_id, again.node_id);
    assert!(Uuid::parse_str(&first.node_id).is_ok());
    let hostname = std::env::var("HOSTNAME").unwrap_or_default();
    assert_ne!(first.node_id, hostname);

    let other = tempdir().unwrap();
    let second = load_or_create_node_identity(other.path()).unwrap();
    assert_ne!(first.node_id, second.node_id);

    let copied = tempdir().unwrap();
    std::fs::copy(
        node_identity_path(dir.path()),
        node_identity_path(copied.path()),
    )
    .unwrap();
    let from_copy = load_or_create_node_identity(copied.path()).unwrap();
    assert_eq!(from_copy.node_id, first.node_id);
}

#[tokio::test]
async fn restart_keeps_node_id_and_distinct_nodes_stay_distinct() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let first = bootstrap_pair(&store, dir_a.path()).await;
    let restarted = bootstrap_pair(&store, dir_a.path()).await;
    assert_eq!(first.node.node_id, restarted.node.node_id);
    assert_eq!(first.node.created_at, restarted.node.created_at);
    assert_eq!(first.library_id, restarted.library_id);

    std::fs::copy(master_key_path(dir_a.path()), master_key_path(dir_b.path())).unwrap();
    let second = bootstrap_pair(&store, dir_b.path()).await;
    assert_ne!(first.node.node_id, second.node.node_id);
    assert_eq!(first.library_id, second.library_id);
    let ids = super::identity::list_node_ids(&store).await.unwrap();
    assert_eq!(ids.len(), 2);
}

#[tokio::test]
async fn copied_identity_rejects_a_different_library() {
    let _guard = master_key_test_lock_async().await;
    let store_a = memory_store().await;
    let store_b = memory_store().await;
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let session_a = bootstrap_pair(&store_a, dir_a.path()).await;
    let session_b = bootstrap_pair(&store_b, dir_b.path()).await;
    assert_ne!(session_a.library_id, session_b.library_id);
    let fingerprint = super::secret::load_library_row(&store_b)
        .await
        .unwrap()
        .unwrap()
        .secret_fingerprint;
    std::fs::copy(
        node_identity_path(dir_a.path()),
        node_identity_path(dir_b.path()),
    )
    .unwrap();
    let scratch_b = dir_b.path().join("cache");
    let err = bootstrap_control_plane(
        &store_b,
        dir_b.path(),
        &scratch_b,
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .expect_err("copied identity must not join a different library");
    assert!(err.to_string().contains("library mismatch"), "{err}");
    let after = super::secret::load_library_row(&store_b)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.library_id, session_b.library_id);
    assert_eq!(after.secret_fingerprint, fingerprint);
    let file = load_or_create_node_identity(dir_b.path()).unwrap();
    assert_eq!(
        file.library_id.as_deref(),
        Some(session_a.library_id.as_str())
    );
}

#[tokio::test]
async fn independent_connections_share_library_events_and_isolate_nodes() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.db");
    let files_a = tempdir().unwrap();
    let files_b = tempdir().unwrap();
    let store_a = file_store(&path).await;
    let session_a = bootstrap_pair(&store_a, files_a.path()).await;
    let store_b = file_store(&path).await;
    std::fs::copy(
        master_key_path(files_a.path()),
        master_key_path(files_b.path()),
    )
    .unwrap();
    let session_b = bootstrap_pair(&store_b, files_b.path()).await;
    assert_eq!(session_a.library_id, session_b.library_id);
    assert_eq!(session_a.events.body, session_b.events.body);

    let label_a = NodeRuntimeSettingsV1 {
        label: "alpha".into(),
        ..NodeRuntimeSettingsV1::new()
    };
    let applied = replace_node_runtime(
        &store_a,
        &operator(),
        &session_a.node.node_id,
        session_a.node_runtime.revision,
        &label_a,
        "node-a-label",
    )
    .await
    .unwrap();
    let NodeRuntimeReplace::Applied(doc_a) = applied else {
        panic!("expected apply");
    };
    let seen_by_b = load_node_runtime(&store_b, &session_a.node.node_id)
        .await
        .unwrap();
    assert_eq!(seen_by_b.body.label, "alpha");
    let local_b = load_node_runtime(&store_b, &session_b.node.node_id)
        .await
        .unwrap();
    assert_ne!(local_b.body.label, doc_a.body.label);
    assert_eq!(local_b.scope_id, session_b.node.node_id);
    assert_eq!(doc_a.scope_id, session_a.node.node_id);
}

#[tokio::test]
async fn same_expected_revision_cannot_commit_twice() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    let before_audit = audit_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let before_changes = change_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let first = replace_events(
        &store,
        &operator(),
        session.events.revision,
        &events(4),
        "events-write-1",
    )
    .await
    .unwrap();
    let EventsReplace::Applied(applied) = first else {
        panic!("first write should apply: {first:?}");
    };
    assert_eq!(applied.revision, session.events.revision + 1);
    let second = replace_events(
        &store,
        &operator(),
        session.events.revision,
        &events(5),
        "events-write-2",
    )
    .await
    .unwrap();
    let EventsReplace::Conflict { current_revision } = second else {
        panic!("second write should conflict: {second:?}");
    };
    assert_eq!(current_revision, applied.revision);
    let loaded = load_events(&store).await.unwrap();
    assert_eq!(loaded.body.retention_days, 4);
    assert_eq!(
        audit_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        before_audit + 1
    );
    assert_eq!(
        change_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        before_changes + 1
    );
    let replay = replace_events(
        &store,
        &operator(),
        session.events.revision,
        &events(4),
        "events-write-1",
    )
    .await
    .unwrap();
    assert!(
        matches!(replay, EventsReplace::Applied(ref doc) if doc.revision == applied.revision)
            || matches!(replay, EventsReplace::Replayed { revision } if revision == applied.revision),
        "{replay:?}"
    );
    assert_eq!(
        load_events(&store).await.unwrap().revision,
        applied.revision
    );
}

#[tokio::test]
async fn invalid_unauthorized_and_unsupported_versions_do_not_commit() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    let revision = session.events.revision;
    let invalid = replace_events(
        &store,
        &operator(),
        revision,
        &EventsSettingsV1 {
            retention_days: 0,
            dead_letter_retention_days: 30,
            concurrency: 1,
        },
        "invalid-events",
    )
    .await
    .expect_err("zero retention");
    assert!(
        invalid.to_string().contains("invalid configuration"),
        "{invalid}"
    );

    let denied = replace_events(
        &store,
        &ConfigActor::Member {
            id: "member".into(),
        },
        revision,
        &events(3),
        "member-events",
    )
    .await
    .expect_err("member");
    assert!(
        denied
            .to_string()
            .contains("unauthorized configuration write"),
        "{denied}"
    );
    let admin = replace_events(
        &store,
        &ConfigActor::Administrator { id: "admin".into() },
        revision,
        &events(3),
        "admin-events",
    )
    .await
    .expect_err("administrator");
    assert!(admin
        .to_string()
        .contains("unauthorized configuration write"));

    let row = configuration_documents::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.namespace == EVENTS_NAMESPACE)
        .unwrap();
    let mut active: configuration_documents::ActiveModel = row.into();
    active.schema_version = Set(99);
    active.update(store.db()).await.unwrap();
    let unsupported = load_events(&store).await.expect_err("schema 99");
    assert!(
        unsupported
            .to_string()
            .contains("unsupported configuration schema"),
        "{unsupported}"
    );
    let still = configuration_documents::Entity::find()
        .all(store.db())
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.namespace == EVENTS_NAMESPACE)
        .unwrap();
    assert_eq!(still.schema_version, 99);
    assert_eq!(still.revision, revision);
}

#[tokio::test]
async fn import_is_idempotent_and_later_seeds_do_not_overwrite() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    assert_eq!(session.events.revision, 1);
    assert_eq!(session.events.body.retention_days, 7);
    let again = import_events_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &EventsConfig {
            retention_days: 2,
            dead_letter_retention_days: 3,
            concurrency: 4,
        },
        "second-import",
    )
    .await
    .unwrap();
    assert_eq!(again.revision, 1);
    assert_eq!(again.body.retention_days, 7);
    assert_eq!(again.body.concurrency, 1);

    let mut config = bookclerk_config::Config::default();
    config.events.retention_days = 11;
    overlay_events(&mut config, &again, &session.library_id);
    assert_eq!(config.events.retention_days, 7);
    assert_eq!(config.events_revision, Some(1));
    assert_eq!(
        config.events_authority.as_deref(),
        Some(session.library_id.as_str())
    );
}

#[tokio::test]
async fn replay_after_a_later_edit_returns_the_original_revision() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    let expected = session.events.revision;
    let first = replace_events(&store, &operator(), expected, &events(4), "op-a")
        .await
        .unwrap();
    let EventsReplace::Applied(applied_a) = first else {
        panic!("A should apply: {first:?}");
    };
    let second = replace_events(&store, &operator(), applied_a.revision, &events(6), "op-b")
        .await
        .unwrap();
    let EventsReplace::Applied(applied_b) = second else {
        panic!("B should apply: {second:?}");
    };
    let audits = audit_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let changes = change_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let replay = replace_events(&store, &operator(), expected, &events(4), "op-a")
        .await
        .unwrap();
    assert_eq!(
        replay,
        EventsReplace::Replayed {
            revision: applied_a.revision,
        }
    );
    let loaded = load_events(&store).await.unwrap();
    assert_eq!(loaded.revision, applied_b.revision);
    assert_eq!(loaded.body.retention_days, 6);
    assert_eq!(audit_count(&store, EVENTS_NAMESPACE).await.unwrap(), audits);
    assert_eq!(
        change_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        changes
    );

    let changed = replace_events(&store, &operator(), expected, &events(8), "op-a")
        .await
        .expect_err("different payload reuses the operation id");
    assert!(
        changed.to_string().contains("idempotency conflict"),
        "{changed}"
    );
    assert_eq!(
        load_events(&store).await.unwrap().revision,
        applied_b.revision
    );

    let denied = replace_events(
        &store,
        &ConfigActor::Member {
            id: "member".into(),
        },
        expected,
        &events(4),
        "op-a",
    )
    .await
    .expect_err("member replay");
    assert!(denied
        .to_string()
        .contains("unauthorized configuration write"));
}

#[tokio::test]
async fn expired_receipt_for_the_same_operation_still_replays() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    let applied = replace_events(
        &store,
        &operator(),
        session.events.revision,
        &events(4),
        "op-expire",
    )
    .await
    .unwrap();
    let EventsReplace::Applied(applied) = applied else {
        panic!("apply: {applied:?}");
    };
    let row = crate::entities::bookclerk_receipts::Entity::find_by_id("op-expire")
        .one(store.db())
        .await
        .unwrap()
        .unwrap();
    let mut active: crate::entities::bookclerk_receipts::ActiveModel = row.into();
    active.expires_at = Set("2000-01-01T00:00:00Z".into());
    active.update(store.db()).await.unwrap();
    let replay = replace_events(
        &store,
        &operator(),
        session.events.revision,
        &events(4),
        "op-expire",
    )
    .await
    .unwrap();
    assert_eq!(
        replay,
        EventsReplace::Replayed {
            revision: applied.revision,
        }
    );
    assert_eq!(
        load_events(&store).await.unwrap().revision,
        applied.revision
    );
}

#[tokio::test]
async fn existing_events_ignore_an_invalid_seed() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    let audits = audit_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let changes = change_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let bad = bookclerk_config::Config {
        events: EventsConfig {
            retention_days: 0,
            dead_letter_retention_days: 0,
            concurrency: 33,
        },
        ..bookclerk_config::Config::default()
    };
    let scratch = files.path().join("cache");
    let again = bootstrap_control_plane(&store, files.path(), &scratch, None, &bad)
        .await
        .expect("stored document is authoritative");
    assert_eq!(again.events.revision, session.events.revision);
    assert_eq!(again.events.body, session.events.body);
    assert_eq!(audit_count(&store, EVENTS_NAMESPACE).await.unwrap(), audits);
    assert_eq!(
        change_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        changes
    );
}

#[tokio::test]
async fn first_import_rejects_an_invalid_seed() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let scratch = files.path().join("cache");
    let err = bootstrap_control_plane(
        &store,
        files.path(),
        &scratch,
        None,
        &bookclerk_config::Config {
            events: EventsConfig {
                retention_days: 0,
                dead_letter_retention_days: 30,
                concurrency: 1,
            },
            ..bookclerk_config::Config::default()
        },
    )
    .await
    .expect_err("invalid seed");
    assert!(err.to_string().contains("retention_days"), "{err}");
    let missing = load_events(&store).await.expect_err("no document");
    assert!(
        matches!(&missing, crate::LibraryError::NotFound(m) if m.entity == EntityKind::Configuration),
        "{missing}"
    );
    assert_eq!(audit_count(&store, EVENTS_NAMESPACE).await.unwrap(), 0);
    assert_eq!(change_count(&store, EVENTS_NAMESPACE).await.unwrap(), 0);
}

#[tokio::test]
async fn initial_import_commits_document_audit_and_change_together() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.db");
    let store = file_store(&path).await;
    store
        .db()
        .execute_unprepared(
            "CREATE TRIGGER fail_config_audit BEFORE INSERT ON configuration_audit \
             BEGIN SELECT RAISE(ABORT, 'injected'); END",
        )
        .await
        .unwrap();
    let err = import_events_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &EventsConfig::default(),
        "import-fail",
    )
    .await
    .expect_err("audit insert aborts the batch");
    assert!(err.to_string().contains("injected"), "{err}");
    assert!(load_events(&store).await.is_err());
    assert_eq!(audit_count(&store, EVENTS_NAMESPACE).await.unwrap(), 0);
    assert_eq!(change_count(&store, EVENTS_NAMESPACE).await.unwrap(), 0);

    store
        .db()
        .execute_unprepared("DROP TRIGGER fail_config_audit")
        .await
        .unwrap();
    let imported = import_events_if_absent(
        &store,
        &ConfigActor::Bootstrap,
        &EventsConfig::default(),
        "import-ok",
    )
    .await
    .unwrap();
    assert_eq!(imported.revision, 1);
    assert_eq!(audit_count(&store, EVENTS_NAMESPACE).await.unwrap(), 1);
    assert_eq!(change_count(&store, EVENTS_NAMESPACE).await.unwrap(), 1);

    let other = file_store(&path).await;
    let seen = load_events(&other).await.unwrap();
    assert_eq!(seen, imported);
    assert_eq!(audit_count(&other, EVENTS_NAMESPACE).await.unwrap(), 1);
    assert_eq!(change_count(&other, EVENTS_NAMESPACE).await.unwrap(), 1);
}

#[tokio::test]
async fn retry_paused_after_empty_receipt_lookup_replays_without_writes() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.db");
    let files = tempdir().unwrap();
    let store = file_store(&path).await;
    let session = bootstrap_pair(&store, files.path()).await;
    let peer = file_store(&path).await;
    let expected = session.events.revision;
    let before_audit = audit_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let before_changes = change_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::documents::arm_empty_receipt_pause(super::documents::EmptyReceiptPause {
        operation_id: "op-retry".into(),
        arrived: arrived_tx,
        release: release_rx,
    })
    .await;
    let retry_store = file_store(&path).await;
    let retry = bookclerk_config::task::spawn(async move {
        replace_events(&retry_store, &operator(), expected, &events(4), "op-retry").await
    });
    arrived_rx
        .await
        .expect("retry reaches the empty receipt lookup");
    let applied = replace_events(&peer, &operator(), expected, &events(4), "op-retry")
        .await
        .unwrap();
    let EventsReplace::Applied(doc_a) = applied else {
        panic!("original commit should apply: {applied:?}");
    };
    let later = replace_events(&store, &operator(), doc_a.revision, &events(6), "op-later")
        .await
        .unwrap();
    let EventsReplace::Applied(doc_b) = later else {
        panic!("later edit should apply: {later:?}");
    };
    release_tx.send(()).expect("release paused retry");
    let replay = retry.await.unwrap().unwrap();
    assert_eq!(
        replay,
        EventsReplace::Replayed {
            revision: doc_a.revision,
        }
    );
    let loaded = load_events(&store).await.unwrap();
    assert_eq!(loaded.revision, doc_b.revision);
    assert_eq!(loaded.body.retention_days, 6);
    assert_eq!(
        audit_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        before_audit + 2
    );
    assert_eq!(
        change_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        before_changes + 2
    );
}

#[tokio::test]
async fn paused_retry_with_a_different_payload_is_an_idempotency_conflict() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.db");
    let files = tempdir().unwrap();
    let store = file_store(&path).await;
    let session = bootstrap_pair(&store, files.path()).await;
    let peer = file_store(&path).await;
    let expected = session.events.revision;
    let before_audit = audit_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let before_changes = change_count(&store, EVENTS_NAMESPACE).await.unwrap();
    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::documents::arm_empty_receipt_pause(super::documents::EmptyReceiptPause {
        operation_id: "op-changed".into(),
        arrived: arrived_tx,
        release: release_rx,
    })
    .await;
    let retry_store = file_store(&path).await;
    let retry = bookclerk_config::task::spawn(async move {
        replace_events(
            &retry_store,
            &operator(),
            expected,
            &events(8),
            "op-changed",
        )
        .await
    });
    arrived_rx
        .await
        .expect("changed-payload retry reaches the empty lookup");
    let applied = replace_events(&peer, &operator(), expected, &events(4), "op-changed")
        .await
        .unwrap();
    let EventsReplace::Applied(doc_a) = applied else {
        panic!("original commit should apply: {applied:?}");
    };
    release_tx.send(()).expect("release changed-payload retry");
    let err = retry.await.unwrap().expect_err("different payload");
    assert!(err.to_string().contains("idempotency conflict"), "{err}");
    let loaded = load_events(&store).await.unwrap();
    assert_eq!(loaded.revision, doc_a.revision);
    assert_eq!(loaded.body.retention_days, 4);
    assert_eq!(
        audit_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        before_audit + 1
    );
    assert_eq!(
        change_count(&store, EVENTS_NAMESPACE).await.unwrap(),
        before_changes + 1
    );
}

#[tokio::test]
async fn begin_waits_for_a_peer_sqlite_writer() {
    use sea_orm::TransactionTrait;
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.db");
    let holder = bookclerk_plugin_database_sqlite::open_migrated(&path)
        .await
        .unwrap();
    let waiter = bookclerk_plugin_database_sqlite::open_migrated(&path)
        .await
        .unwrap();
    // Native engine connections contend on the file lock the host retries on.
    #[allow(clippy::disallowed_methods)]
    let txn = holder.begin().await.expect("holder begin");
    txn.execute_unprepared("CREATE TABLE hold_lock (id INTEGER PRIMARY KEY)")
        .await
        .unwrap();
    let waiting = bookclerk_config::task::spawn(async move {
        #[allow(clippy::disallowed_methods)]
        let txn = waiter.begin().await.expect("waiter begin");
        txn.execute_unprepared("CREATE TABLE IF NOT EXISTS waiter_seen (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        txn.commit().await.unwrap();
    });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    txn.commit().await.unwrap();
    waiting.await.unwrap();
}

#[tokio::test]
async fn concurrent_imports_leave_one_document_and_one_notice() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.db");
    let store_a = file_store(&path).await;
    let store_b = file_store(&path).await;
    let left = bookclerk_config::task::spawn(async move {
        import_events_if_absent(
            &store_a,
            &ConfigActor::Bootstrap,
            &EventsConfig::default(),
            "import-left",
        )
        .await
    });
    let right = bookclerk_config::task::spawn(async move {
        import_events_if_absent(
            &store_b,
            &ConfigActor::Bootstrap,
            &EventsConfig {
                retention_days: 9,
                dead_letter_retention_days: 30,
                concurrency: 2,
            },
            "import-right",
        )
        .await
    });
    let left = left.await.unwrap().unwrap();
    let right = right.await.unwrap().unwrap();
    assert_eq!(left.revision, 1);
    assert_eq!(right.revision, 1);
    assert_eq!(left.body, right.body);
    let check = file_store(&path).await;
    assert_eq!(audit_count(&check, EVENTS_NAMESPACE).await.unwrap(), 1);
    assert_eq!(change_count(&check, EVENTS_NAMESPACE).await.unwrap(), 1);
    let rows = configuration_documents::Entity::find()
        .all(check.db())
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|row| row.namespace == EVENTS_NAMESPACE)
            .count(),
        1
    );
}

#[tokio::test]
async fn committed_revision_is_visible_to_a_later_connection() {
    let _guard = master_key_test_lock_async().await;
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.db");
    let files = tempdir().unwrap();
    let store = file_store(&path).await;
    let session = bootstrap_pair(&store, files.path()).await;
    let applied = replace_events(
        &store,
        &operator(),
        session.events.revision,
        &events(6),
        "propagate-events",
    )
    .await
    .unwrap();
    let EventsReplace::Applied(doc) = applied else {
        panic!("{applied:?}");
    };
    drop(store);
    let later = file_store(&path).await;
    let caught_up = load_events(&later).await.unwrap();
    assert_eq!(caught_up.revision, doc.revision);
    assert_eq!(caught_up.body.retention_days, 6);
    assert!(change_count(&later, EVENTS_NAMESPACE).await.unwrap() >= 1);
}

#[tokio::test]
async fn missing_and_wrong_secret_roots_do_not_replace_the_library_key() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    let fingerprint = super::secret::load_library_row(&store)
        .await
        .unwrap()
        .unwrap()
        .secret_fingerprint;
    std::fs::remove_file(master_key_path(files.path())).unwrap();
    let missing = align_library_root(&store, files.path(), None)
        .await
        .expect_err("missing key");
    assert!(
        missing.to_string().contains("secret root missing"),
        "{missing}"
    );
    assert!(!master_key_path(files.path()).exists());
    assert_eq!(
        super::secret::load_library_row(&store)
            .await
            .unwrap()
            .unwrap()
            .secret_fingerprint,
        fingerprint
    );

    let other = tempdir().unwrap();
    crate::configure_master_key(other.path()).unwrap();
    std::fs::copy(master_key_path(other.path()), master_key_path(files.path())).unwrap();
    let wrong = align_library_root(&store, files.path(), None)
        .await
        .expect_err("wrong key");
    assert!(
        wrong.to_string().contains("secret root mismatch"),
        "{wrong}"
    );
    assert_eq!(
        super::secret::load_library_row(&store)
            .await
            .unwrap()
            .unwrap()
            .library_id,
        session.library_id
    );
    assert_eq!(
        super::secret::load_library_row(&store)
            .await
            .unwrap()
            .unwrap()
            .secret_fingerprint,
        fingerprint
    );
    assert!(master_key_path(files.path()).is_file());
}

/// Before a key's fingerprint is recorded, an existing sealed row has to open
/// with it under its own identity. A row in an older format proves nothing,
/// so it refuses the key instead of being passed over.
#[tokio::test]
async fn a_key_is_recorded_only_when_a_sealed_row_vouches_for_it() {
    use crate::secrets::{
        build_sealed_record, secret_account_type, secret_kind, upsert_secret, FORMAT_SEALED_V2,
    };

    let _guard = master_key_test_lock_async().await;
    for (format, name, vouches) in [
        (FORMAT_SEALED_V2, "default", true),
        (FORMAT_SEALED_V2, "moved", false),
        ("sealed-v1", "default", false),
    ] {
        let store = memory_store().await;
        let files = tempdir().unwrap();
        crate::configure_master_key(files.path()).unwrap();
        let mut record = build_sealed_record(
            b"secret",
            secret_kind::OPERATOR_TOKEN,
            "daemon",
            secret_account_type::OPERATOR,
            "default",
            "default",
        )
        .unwrap();
        record.format = format.into();
        record.name = name.into();
        upsert_secret(store.db(), &record).await.unwrap();
        let aligned = align_library_root(&store, files.path(), None).await;
        assert_eq!(aligned.is_ok(), vouches, "{format} {name}: {aligned:?}");
        assert_eq!(
            super::secret::load_library_row(&store)
                .await
                .unwrap()
                .is_some(),
            vouches
        );
        assert!(master_key_path(files.path()).exists());
    }
}

#[tokio::test]
async fn first_and_concurrent_secret_initialization_keep_one_root() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    assert!(!master_key_path(files.path()).exists());
    let session = bootstrap_pair(&store, files.path()).await;
    let fingerprint = super::secret::load_library_row(&store)
        .await
        .unwrap()
        .unwrap()
        .secret_fingerprint;
    let again = align_library_root(&store, files.path(), None)
        .await
        .unwrap();
    assert_eq!(again.library_id, session.library_id);
    assert_eq!(again.secret_fingerprint, fingerprint);
    assert_eq!(
        master_key_fingerprint(&require_master_key(Some(files.path())).unwrap()),
        fingerprint
    );

    let fresh = memory_store().await;
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let store = Arc::new(fresh);
    let left = {
        let store = Arc::clone(&store);
        let path = dir_a.path().to_path_buf();
        bookclerk_config::task::spawn(async move { align_library_root(&store, &path, None).await })
    };
    let right = {
        let store = Arc::clone(&store);
        let path = dir_b.path().to_path_buf();
        bookclerk_config::task::spawn(async move { align_library_root(&store, &path, None).await })
    };
    let left = left
        .await
        .unwrap()
        .map(|_| ())
        .map_err(|err| err.to_string());
    let right = right
        .await
        .unwrap()
        .map(|_| ())
        .map_err(|err| err.to_string());
    let wins = u32::from(left.is_ok()) + u32::from(right.is_ok());
    assert_eq!(wins, 1, "left={left:?} right={right:?}");
    let row = super::secret::load_library_row(&store)
        .await
        .unwrap()
        .unwrap();
    let winner_dir = if left.is_ok() {
        dir_a.path()
    } else {
        dir_b.path()
    };
    let loser_dir = if left.is_ok() {
        dir_b.path()
    } else {
        dir_a.path()
    };
    assert!(master_key_path(winner_dir).is_file());
    assert!(
        !master_key_path(loser_dir).exists(),
        "losing initializer must not keep a second master.key"
    );
    let winner = align_library_root(&store, winner_dir, None).await.unwrap();
    assert_eq!(winner.secret_fingerprint, row.secret_fingerprint);
    assert_eq!(
        master_key_fingerprint(&require_master_key(Some(winner_dir)).unwrap()),
        row.secret_fingerprint
    );
}

#[tokio::test]
async fn single_node_sqlite_bootstrap_is_one_node_and_one_events_document() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store, files.path()).await;
    assert!(session.node.compatible);
    assert!(session.node.schema_state.starts_with("unreleased@base0+"));
    assert_eq!(session.events.namespace, EVENTS_NAMESPACE);
    assert_eq!(session.events.scope_type, LIBRARY_SCOPE_TYPE);
    assert_eq!(session.events.scope_id, LIBRARY_SCOPE_ID);
    assert_eq!(session.node_runtime.scope_id, session.node.node_id);
    assert_eq!(
        super::identity::list_node_ids(&store).await.unwrap().len(),
        1
    );
    assert!(master_key_path(files.path()).is_file());
    assert!(node_identity_path(files.path()).is_file());
}

pub(super) use crate::test_support::postgres::{postgres_stores, postgres_tests_enabled};

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_control_plane_two_pools_share_events_and_reject_one_cas() {
    if !postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let (store_a, store_b) = postgres_stores().await;
    let files_a = tempdir().unwrap();
    let files_b = tempdir().unwrap();
    let session = bootstrap_pair(&store_a, files_a.path()).await;
    std::fs::copy(
        master_key_path(files_a.path()),
        master_key_path(files_b.path()),
    )
    .unwrap();
    let other = bootstrap_pair(&store_b, files_b.path()).await;
    assert_eq!(session.library_id, other.library_id);
    assert_ne!(session.node.node_id, other.node.node_id);

    let expected = session.events.revision;
    let left = {
        let store = store_a.clone();
        bookclerk_config::task::spawn(async move {
            replace_events(&store, &operator(), expected, &events(8), "pg-cas-a").await
        })
    };
    let right = {
        let store = store_b.clone();
        bookclerk_config::task::spawn(async move {
            replace_events(&store, &operator(), expected, &events(9), "pg-cas-b").await
        })
    };
    let (left, right) = (left.await.unwrap().unwrap(), right.await.unwrap().unwrap());
    let applied = matches!(left, EventsReplace::Applied(_)) as u32
        + matches!(right, EventsReplace::Applied(_)) as u32;
    let conflicts = matches!(left, EventsReplace::Conflict { .. }) as u32
        + matches!(right, EventsReplace::Conflict { .. }) as u32;
    assert_eq!(applied, 1, "left={left:?} right={right:?}");
    assert_eq!(conflicts, 1, "left={left:?} right={right:?}");
    let from_b = load_events(&store_b).await.unwrap();
    let from_a = load_events(&store_a).await.unwrap();
    assert_eq!(from_a, from_b);
    assert_eq!(from_a.revision, expected + 1);
    assert!(from_a.body.retention_days == 8 || from_a.body.retention_days == 9);

    let base = from_a.revision;
    let next = replace_events(&store_a, &operator(), base, &events(11), "pg-seq-a")
        .await
        .unwrap();
    let EventsReplace::Applied(applied_a) = next else {
        panic!("sequential A should apply: {next:?}");
    };
    let later = replace_events(
        &store_b,
        &operator(),
        applied_a.revision,
        &events(12),
        "pg-seq-b",
    )
    .await
    .unwrap();
    let EventsReplace::Applied(applied_b) = later else {
        panic!("sequential B should apply: {later:?}");
    };
    let replay = replace_events(&store_a, &operator(), base, &events(11), "pg-seq-a")
        .await
        .unwrap();
    assert_eq!(
        replay,
        EventsReplace::Replayed {
            revision: applied_a.revision,
        }
    );
    let after = load_events(&store_b).await.unwrap();
    assert_eq!(after.revision, applied_b.revision);
    assert_eq!(after.body.retention_days, 12);
    let changed = replace_events(&store_b, &operator(), base, &events(13), "pg-seq-a")
        .await
        .expect_err("postgres payload mismatch");
    assert!(
        changed.to_string().contains("idempotency conflict"),
        "{changed}"
    );
    assert_eq!(load_events(&store_a).await.unwrap().body.retention_days, 12);
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_initial_import_is_atomic_across_connections() {
    if !postgres_tests_enabled() {
        return;
    }
    let (store_a, store_b) = postgres_stores().await;
    store_a
        .db()
        .execute_unprepared(
            "CREATE OR REPLACE FUNCTION bookclerk_fail_config_audit() RETURNS trigger AS $$
             BEGIN
               RAISE EXCEPTION 'injected';
             END;
             $$ LANGUAGE plpgsql",
        )
        .await
        .expect("fail function");
    store_a
        .db()
        .execute_unprepared(
            "CREATE TRIGGER fail_config_audit BEFORE INSERT ON configuration_audit
             FOR EACH ROW EXECUTE FUNCTION bookclerk_fail_config_audit()",
        )
        .await
        .expect("fail trigger");
    let err = import_events_if_absent(
        &store_a,
        &ConfigActor::Bootstrap,
        &EventsConfig::default(),
        "pg-import-fail",
    )
    .await
    .expect_err("injected audit failure");
    assert!(err.to_string().contains("injected"), "{err}");
    assert!(load_events(&store_b).await.is_err());
    assert_eq!(audit_count(&store_b, EVENTS_NAMESPACE).await.unwrap(), 0);
    assert_eq!(change_count(&store_b, EVENTS_NAMESPACE).await.unwrap(), 0);

    store_a
        .db()
        .execute_unprepared("DROP TRIGGER fail_config_audit ON configuration_audit")
        .await
        .unwrap();
    let left = {
        let store = store_a.clone();
        bookclerk_config::task::spawn(async move {
            import_events_if_absent(
                &store,
                &ConfigActor::Bootstrap,
                &EventsConfig::default(),
                "pg-import-left",
            )
            .await
        })
    };
    let right = {
        let store = store_b.clone();
        bookclerk_config::task::spawn(async move {
            import_events_if_absent(
                &store,
                &ConfigActor::Bootstrap,
                &EventsConfig {
                    retention_days: 9,
                    dead_letter_retention_days: 30,
                    concurrency: 2,
                },
                "pg-import-right",
            )
            .await
        })
    };
    left.await.unwrap().unwrap();
    right.await.unwrap().unwrap();
    assert_eq!(audit_count(&store_a, EVENTS_NAMESPACE).await.unwrap(), 1);
    assert_eq!(change_count(&store_b, EVENTS_NAMESPACE).await.unwrap(), 1);
    assert_eq!(
        load_events(&store_a).await.unwrap(),
        load_events(&store_b).await.unwrap()
    );
}

#[tokio::test]
async fn heartbeat_persists_fake_cgroup_observations() {
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    let scratch = files.path().join("cache");
    std::fs::create_dir_all(scratch.join("acquire")).unwrap();
    std::fs::write(scratch.join("acquire").join("part.bin"), vec![7u8; 32]).unwrap();
    let session = bootstrap_pair(&store, files.path()).await;

    let cgroup = tempdir().unwrap();
    std::fs::write(cgroup.path().join("cpu.max"), "100000 100000\n").unwrap();
    std::fs::write(cgroup.path().join("memory.max"), "1073741824\n").unwrap();
    std::fs::write(cgroup.path().join("memory.current"), "4096\n").unwrap();
    std::fs::write(cgroup.path().join("memory.stat"), "anon 2048\nfile 10\n").unwrap();
    let observation =
        super::identity::sample_node_observation(Some(cgroup.path()), files.path(), &scratch);
    let node = super::identity::register_and_heartbeat(
        &store,
        &session.node.node_id,
        &session.library_id,
        "incarnation-obs",
        &observation,
    )
    .await
    .unwrap();
    assert_eq!(node.cpu_max_quota_us, Some(100_000));
    assert_eq!(node.cpu_max_period_us, Some(100_000));
    assert_eq!(node.memory_max_bytes, Some(1_073_741_824));
    assert_eq!(node.memory_current_bytes, Some(4096));
    assert_eq!(node.memory_anon_bytes, Some(2048));
    assert_eq!(node.scratch_bytes, Some(32));
    // `filesystem_free_bytes` is implemented on Linux, macOS, and Windows.
    // Other platforms store None.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    assert!(node.files_dir_free_bytes.is_some());
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    assert!(node.files_dir_free_bytes.is_none());
    assert!(node.logical_cpus.is_some());
    assert_eq!(node.created_at, session.node.created_at);
    assert_eq!(node.incarnation, "incarnation-obs");
}

/// Minimal `[[settings]]` schema for the Postgres instance-document proof.
fn instance_schema() -> bookclerk_plugin_abi::SettingsSchema {
    use bookclerk_plugin_abi::{SettingKind, SettingSpec, SettingValueSpec, SettingsSchema};
    SettingsSchema::new(vec![SettingSpec {
        key: "mode".into(),
        label: String::new(),
        kind: SettingKind::Enum,
        values: ["device", "zip", "web"]
            .into_iter()
            .map(|id| SettingValueSpec {
                id: id.into(),
                label: String::new(),
            })
            .collect(),
        default: Some(serde_json::json!("web")),
        required: false,
        description: None,
        columns: Vec::new(),
        network: None,
        default_port: None,
        generated: false,
    }])
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_two_pools_observe_one_instance_document() {
    if !postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let (store_a, store_b) = postgres_stores().await;
    let files_a = tempdir().unwrap();
    let files_b = tempdir().unwrap();
    let session_a = bootstrap_pair(&store_a, files_a.path()).await;
    std::fs::copy(
        master_key_path(files_a.path()),
        master_key_path(files_b.path()),
    )
    .unwrap();
    let session_b = bootstrap_pair(&store_b, files_b.path()).await;
    assert_eq!(session_a.library_id, session_b.library_id);
    assert_ne!(session_a.node.node_id, session_b.node.node_id);

    let key = "platform:bookclerk/pg-shared-fixture";
    let schema = instance_schema();
    let bootstrap = ConfigActor::Bootstrap;
    let (left, right) = tokio::join!(
        ensure_plugin_instance(&store_a, &bootstrap, key),
        ensure_plugin_instance(&store_b, &bootstrap, key),
    );
    let instance = left.unwrap();
    assert_eq!(right.unwrap().id, instance.id);
    let seeded = import_instance_config_if_absent(
        &store_a,
        &ConfigActor::Bootstrap,
        &instance.id,
        &schema,
        &PluginInstanceConfigV1::empty(),
        "pg-seed-shared",
    )
    .await
    .unwrap();
    let same_seed = import_instance_config_if_absent(
        &store_b,
        &ConfigActor::Bootstrap,
        &instance.id,
        &schema,
        &PluginInstanceConfigV1::empty(),
        "pg-seed-shared-again",
    )
    .await
    .unwrap();
    assert_eq!(same_seed.revision, seeded.revision);

    let mut zip = PluginInstanceConfigV1::empty();
    zip.settings
        .insert("mode".into(), SettingValue::String("zip".into()));
    let mut device = PluginInstanceConfigV1::empty();
    device
        .settings
        .insert("mode".into(), SettingValue::String("device".into()));
    let expected = seeded.revision;
    let actor = operator();
    let (left, right) = tokio::join!(
        replace_instance_config(
            &store_a,
            &actor,
            &instance.id,
            &schema,
            expected,
            &zip,
            "pg-instance-cas-a",
        ),
        replace_instance_config(
            &store_b,
            &actor,
            &instance.id,
            &schema,
            expected,
            &device,
            "pg-instance-cas-b",
        ),
    );
    let (left, right) = (left.unwrap(), right.unwrap());
    let applied = matches!(left, InstanceConfigReplace::Applied(_)) as u32
        + matches!(right, InstanceConfigReplace::Applied(_)) as u32;
    let conflicts = matches!(left, InstanceConfigReplace::Conflict { .. }) as u32
        + matches!(right, InstanceConfigReplace::Conflict { .. }) as u32;
    assert_eq!(applied, 1, "left={left:?} right={right:?}");
    assert_eq!(conflicts, 1, "left={left:?} right={right:?}");
    let from_a = load_instance_config(&store_a, &instance.id).await.unwrap();
    let from_b = load_instance_config(&store_b, &instance.id).await.unwrap();
    assert_eq!(from_a.revision, from_b.revision);
    assert_eq!(from_a.revision, expected + 1);
    assert_eq!(from_a.body, from_b.body);

    let grant = InstanceBindingGrant {
        config: true,
        secrets: false,
    };
    let on_a = resolve_instance_bindings(&store_a, &instance.id, &grant, &schema)
        .await
        .unwrap();
    let on_b = resolve_instance_bindings(&store_b, &instance.id, &grant, &schema)
        .await
        .unwrap();
    assert_eq!(on_a.config, on_b.config);
    assert_eq!(on_a.config_revision, from_a.revision);
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_kv_and_node_queues_cross_two_pools() {
    if !postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let (store_a, store_b) = postgres_stores().await;
    let files_a = tempdir().unwrap();
    let files_b = tempdir().unwrap();
    let session_a = bootstrap_pair(&store_a, files_a.path()).await;
    std::fs::copy(
        master_key_path(files_a.path()),
        master_key_path(files_b.path()),
    )
    .unwrap();
    let session_b = bootstrap_pair(&store_b, files_b.path()).await;

    // KV: a cursor written through one pool reads back through the other,
    // limits and lazy expiry hold on Postgres too.
    let plugin = "path:file:///tmp/pg-kv#kv";
    let spec = |value: &[u8]| crate::KvWriteSpec {
        value: value.to_vec(),
        metadata: r#"{"page":1}"#.into(),
        expires_at: None,
        max_value_bytes: 64,
        max_keys: 2,
    };
    assert_eq!(
        store_a
            .kv_put(plugin, "sync.cursors", "acct-1", spec(b"page-1"))
            .await
            .unwrap(),
        crate::KvPutOutcome::Written
    );
    store_a
        .kv_put(plugin, "sync.cursors", "acct-1", spec(b"page-2"))
        .await
        .unwrap();
    let entry = store_b
        .kv_get(plugin, "sync.cursors", "acct-1")
        .await
        .unwrap()
        .expect("cursor follows the instance");
    assert_eq!(entry.value, b"page-2");
    assert_eq!(entry.metadata, r#"{"page":1}"#);
    store_b
        .kv_put(plugin, "sync.cursors", "acct-2", spec(b"x"))
        .await
        .unwrap();
    assert_eq!(
        store_a
            .kv_put(plugin, "sync.cursors", "acct-3", spec(b"x"))
            .await
            .unwrap(),
        crate::KvPutOutcome::KeyLimitReached { max: 2 }
    );
    let page = store_b
        .kv_list(plugin, "sync.cursors", "acct-", "", 1)
        .await
        .unwrap();
    assert_eq!(page.keys.len(), 1);
    assert!(!page.list_complete);
    let rest = store_a
        .kv_list(plugin, "sync.cursors", "acct-", &page.cursor, 10)
        .await
        .unwrap();
    assert_eq!(rest.keys[0].key, "acct-2");
    store_a
        .kv_put(
            plugin,
            "sync.cursors",
            "acct-2",
            crate::KvWriteSpec {
                expires_at: Some(chrono::Utc::now() - chrono::Duration::seconds(1)),
                ..spec(b"stale")
            },
        )
        .await
        .unwrap();
    assert!(store_b
        .kv_get(plugin, "sync.cursors", "acct-2")
        .await
        .unwrap()
        .is_none());
    assert_eq!(store_b.kv_count(plugin, "sync.cursors").await.unwrap(), 1);
    assert_eq!(store_a.kv_prune_expired().await.unwrap(), 1);

    // Node queues: a deployment written through pool A for node B lands on
    // `node.<B>`; a configuration write reaches both registered nodes.
    let instance = create_plugin_instance(
        &store_a,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        "platform:bookclerk/pg-node-queue",
        "",
    )
    .await
    .unwrap();
    let deployment = ensure_plugin_deployment(
        &store_a,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        &instance.id,
        &session_b.node.node_id,
        DesiredState::Present,
    )
    .await
    .unwrap();
    let on_b = store_b
        .list_domain_events_for_queue(&node_queue_name(&session_b.node.node_id), 10)
        .await
        .unwrap();
    assert_eq!(on_b.len(), 1);
    let message: NodeMessage = serde_json::from_str(&on_b[0].payload).unwrap();
    assert_eq!(
        message,
        NodeMessage::DeploymentChanged {
            deployment_id: deployment.deployment_id.clone(),
            plugin_instance_id: instance.id.as_str().to_string(),
            desired: DesiredState::Present.as_str().into(),
            revision: 1,
        }
    );
    let applied = replace_events(
        &store_b,
        &ConfigActor::Operator {
            id: "operator".into(),
        },
        session_a.events.revision,
        &events(11),
        "pg-node-queue-events",
    )
    .await
    .unwrap();
    assert!(matches!(applied, EventsReplace::Applied(_)), "{applied:?}");
    for (which, node) in [
        ("a", &session_a.node.node_id),
        ("b", &session_b.node.node_id),
    ] {
        let rows = store_a
            .list_domain_events_for_queue(&node_queue_name(node), 10)
            .await
            .unwrap();
        assert!(
            rows.iter()
                .any(|row| row.payload.contains("configuration.changed")),
            "node {which} was not woken"
        );
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_scheduler_lease_and_placement_cross_two_pools() {
    use super::placement_tests::{heartbeat_consumer, present_nodes};

    if !postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let (store_a, store_b) = postgres_stores().await;
    let files_a = tempdir().unwrap();
    let files_b = tempdir().unwrap();
    let session_a = bootstrap_pair(&store_a, files_a.path()).await;
    std::fs::copy(
        master_key_path(files_a.path()),
        master_key_path(files_b.path()),
    )
    .unwrap();
    let session_b = bootstrap_pair(&store_b, files_b.path()).await;
    let node_a = session_a.node.node_id.clone();
    let node_b = session_b.node.node_id.clone();
    for node in [&node_a, &node_b] {
        heartbeat_consumer(&store_a, node, std::time::Duration::ZERO).await;
    }
    set_node_labels(&store_a, &operator(), &node_b, &["nas".to_string()])
        .await
        .unwrap();
    let instance =
        create_plugin_instance(&store_a, &operator(), "path:file:///tmp/pg-placed#p", "")
            .await
            .unwrap();
    put_plugin_placement(
        &store_a,
        &operator(),
        &instance.id,
        &PlacementSpec {
            replicas: Replicas::Count(1),
            constraints: vec!["nas".into()],
        },
        None,
    )
    .await
    .unwrap();

    // Both pools race for the scheduler lease; exactly one wins.
    let (lease_a, lease_b) = tokio::join!(
        acquire_lease(&store_a, SCHEDULER_LEASE, &node_a, SCHEDULER_LEASE_TTL),
        acquire_lease(&store_b, SCHEDULER_LEASE, &node_b, SCHEDULER_LEASE_TTL),
    );
    let (lease_a, lease_b) = (lease_a.unwrap(), lease_b.unwrap());
    assert_eq!(
        u8::from(lease_a.is_some()) + u8::from(lease_b.is_some()),
        1,
        "one scheduler at a time"
    );
    let (winner, other) = if lease_a.is_some() {
        (&store_a, &store_b)
    } else {
        (&store_b, &store_a)
    };
    let lease = lease_a.as_ref().or(lease_b.as_ref()).unwrap();
    let report = schedule_placements(winner, lease).await.unwrap();
    assert_eq!(report.added, 1);
    let mut expected = std::collections::BTreeSet::new();
    expected.insert(node_b.clone());
    assert_eq!(present_nodes(other, &instance.id).await, expected);
    assert!(ensure_hand_managed(other, &instance.id).await.is_err());
    assert_eq!(load_node(other, &node_b).await.unwrap().labels, ["nas"]);

    // A real heartbeat written through one pool is the other pool's view of
    // that node: capacity, the default budget, and its availability.
    let beat = NodeSampler::new(files_a.path()).sample();
    let written = record_node_heartbeat(&store_a, &node_a, &beat)
        .await
        .unwrap();
    let read = load_node_status(&store_b, &node_a).await.unwrap().unwrap();
    assert_eq!(read, written);
    assert_eq!(
        read.cpu_budget_millicores,
        read.cpu_millicores * i64::from(DEFAULT_CPU_BUDGET_PERCENT) / 100
    );
    assert!(read.is_live(chrono::Utc::now().timestamp_millis()));
}

/// Backend pid of the session sleeping in the injected commit-time fault.
async fn sleeping_backend(store: &LibraryStore) -> Option<i32> {
    let backend = store.db().get_database_backend();
    let row = store
        .db()
        .query_one_raw(sea_orm::Statement::from_string(
            backend,
            "SELECT pid FROM pg_stat_activity \
             WHERE datname = current_database() AND wait_event = 'PgSleep'",
        ))
        .await
        .expect("pg_stat_activity")?;
    row.try_get::<i32>("", "pid").ok()
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_connection_killed_mid_commit_replays_once_after_reconnect() {
    if !postgres_tests_enabled() {
        return;
    }
    let _guard = master_key_test_lock_async().await;
    let (store_a, store_b) = postgres_stores().await;
    let files = tempdir().unwrap();
    let session = bootstrap_pair(&store_a, files.path()).await;
    let base = session.events.revision;
    let audits = audit_count(&store_b, EVENTS_NAMESPACE).await.unwrap();
    let changes = change_count(&store_b, EVENTS_NAMESPACE).await.unwrap();

    // A deferred constraint trigger runs inside COMMIT. For the faulted
    // operation id it sleeps there, so the second connection can kill the
    // backend while the commit is in progress.
    store_b
        .db()
        .execute_unprepared(
            "CREATE OR REPLACE FUNCTION bookclerk_stall_commit() RETURNS trigger AS $$
             BEGIN
               IF NEW.write_operation_id = 'pg-midcommit' THEN
                 PERFORM pg_sleep(30);
               END IF;
               RETURN NULL;
             END;
             $$ LANGUAGE plpgsql",
        )
        .await
        .expect("stall function");
    store_b
        .db()
        .execute_unprepared(
            "CREATE CONSTRAINT TRIGGER stall_commit AFTER UPDATE ON configuration_documents
             DEFERRABLE INITIALLY DEFERRED
             FOR EACH ROW EXECUTE FUNCTION bookclerk_stall_commit()",
        )
        .await
        .expect("stall trigger");

    let write = {
        let store = store_a.clone();
        bookclerk_config::task::spawn(async move {
            replace_events(&store, &operator(), base, &events(17), "pg-midcommit").await
        })
    };
    let mut pid = None;
    for _ in 0..200 {
        pid = sleeping_backend(&store_b).await;
        if pid.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let pid = pid.expect("commit reached the stall");
    let backend = store_b.db().get_database_backend();
    store_b
        .db()
        .execute_raw(sea_orm::Statement::from_string(
            backend,
            format!("SELECT pg_terminate_backend({pid})"),
        ))
        .await
        .expect("terminate");
    let outcome = write.await.unwrap();
    assert!(
        outcome.is_err(),
        "a connection killed mid-commit must surface as a failure: {outcome:?}"
    );
    store_b
        .db()
        .execute_unprepared("DROP TRIGGER stall_commit ON configuration_documents")
        .await
        .unwrap();

    // The killed commit rolled back: nothing of it is visible.
    let after_kill = load_events(&store_b).await.unwrap();
    assert_eq!(after_kill.revision, base);
    assert!(
        crate::entities::bookclerk_receipts::Entity::find_by_id("pg-midcommit")
            .one(store_b.db())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        audit_count(&store_b, EVENTS_NAMESPACE).await.unwrap(),
        audits
    );

    // The caller does not know whether it committed, so it retries the same
    // operation on the same pool, which reconnects. It applies exactly once.
    let retried = replace_events(&store_a, &operator(), base, &events(17), "pg-midcommit")
        .await
        .expect("retry after reconnect");
    let EventsReplace::Applied(applied) = retried else {
        panic!("retry should apply: {retried:?}");
    };
    assert_eq!(applied.revision, base + 1);

    // Ambiguous again (say the reply was lost after this commit): another
    // retry replays the durable receipt instead of applying twice.
    let replayed = replace_events(&store_a, &operator(), base, &events(17), "pg-midcommit")
        .await
        .unwrap();
    assert_eq!(
        replayed,
        EventsReplace::Replayed {
            revision: applied.revision
        }
    );
    let from_b = load_events(&store_b).await.unwrap();
    assert_eq!(from_b.revision, base + 1);
    assert_eq!(from_b.body.retention_days, 17);
    assert_eq!(
        audit_count(&store_b, EVENTS_NAMESPACE).await.unwrap(),
        audits + 1
    );
    assert_eq!(
        change_count(&store_b, EVENTS_NAMESPACE).await.unwrap(),
        changes + 1
    );
}

/// Enqueues one subject fetch or a child pinned to a storefront.
async fn enqueue_storefront_fetch(
    store: &LibraryStore,
    subject: &str,
    instance: Option<&str>,
    parent: Option<&str>,
) -> String {
    use crate::{EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload, StorefrontAllowance};
    let spec = EnqueueJobSpec {
        kind: JobKind::DiscoverCandidates,
        payload: JobPayload {
            subject: Some(subject.into()),
            plugin_instance_id: instance.map(str::to_owned),
            storefront_allowance: parent.map(|id| StorefrontAllowance {
                fetch_id: id.into(),
                calls: 2,
            }),
            ..Default::default()
        },
        priority: 0,
        max_attempts: 3,
        max_pending: 32,
        run_after: None,
    };
    let EnqueueOutcome::Created { id } = store.enqueue_job(spec).await.unwrap() else {
        panic!("expected fresh storefront job")
    };
    id
}

/// Completes a fresh job, then ages it past the default seven-day retention.
async fn expire_storefront_fetch(store: &LibraryStore, id: &str) {
    use crate::entities::jobs;
    use sea_orm::{sea_query::Expr, ColumnTrait, QueryFilter};
    let job = store
        .claim_job_by_id(id, 0, "local", 60)
        .await
        .unwrap()
        .unwrap();
    assert!(store
        .complete_job(&job.fence().unwrap(), None)
        .await
        .unwrap());
    let old = (chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339();
    jobs::Entity::update_many()
        .col_expr(jobs::Column::FinishedAt, Expr::value(old))
        .filter(jobs::Column::Id.eq(id))
        .exec(store.db())
        .await
        .unwrap();
}

/// An offline store inherits the parent's remaining budget after retention;
/// independent terminal work and the finished family's slots can be pruned.
async fn verify_storefront_retention(local: &LibraryStore, remote: &LibraryStore) {
    use crate::entities::{discover_call_slots, jobs};
    use sea_orm::{sea_query::Expr, ColumnTrait, PaginatorTrait, QueryFilter};

    let parent = enqueue_storefront_fetch(local, "subject", None, None).await;
    assert!(local
        .reserve_discover_call(&parent, "shop", "deals", 2)
        .await
        .unwrap());
    let child = enqueue_storefront_fetch(local, "subject", Some("shop"), Some(&parent)).await;
    let sibling = enqueue_storefront_fetch(local, "subject", Some("sibling"), Some(&parent)).await;
    expire_storefront_fetch(local, &parent).await;
    let unrelated = enqueue_storefront_fetch(local, "other", None, None).await;
    expire_storefront_fetch(local, &unrelated).await;
    enqueue_storefront_fetch(local, "legacy", Some("no-allowance"), None).await;
    let invalid = enqueue_storefront_fetch(local, "legacy", Some("bad-json"), None).await;
    jobs::Entity::update_many()
        .col_expr(jobs::Column::Payload, Expr::value("{"))
        .filter(jobs::Column::Id.eq(invalid))
        .exec(local.db())
        .await
        .unwrap();

    assert_eq!(local.prune_terminal_jobs(7).await.unwrap(), 1);
    assert!(local.get_job(&unrelated).await.unwrap().is_none());
    assert!(local.get_job(&parent).await.unwrap().is_some());
    let claimed = remote
        .claim_job_by_id(&child, 0, "remote", 60)
        .await
        .unwrap()
        .unwrap();
    let share = claimed.payload.storefront_allowance.as_ref().unwrap();
    for (request, admitted) in [("deals", false), ("price", true), ("extra", false)] {
        assert_eq!(
            remote
                .reserve_discover_call(&share.fetch_id, "shop", request, share.calls)
                .await
                .unwrap(),
            admitted
        );
    }
    let receipts = || {
        discover_call_slots::Entity::find().filter(discover_call_slots::Column::FetchId.eq(&parent))
    };
    assert_eq!(receipts().count(local.db()).await.unwrap(), 2);
    assert!(remote
        .complete_job(&claimed.fence().unwrap(), None)
        .await
        .unwrap());
    let last = remote
        .claim_job_by_id(&sibling, 0, "remote", 60)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(local.prune_terminal_jobs(7).await.unwrap(), 0);
    assert!(remote
        .complete_job(&last.fence().unwrap(), None)
        .await
        .unwrap());

    assert_eq!(local.prune_terminal_jobs(7).await.unwrap(), 1);
    assert!(local.get_job(&parent).await.unwrap().is_none());
    assert!(remote.get_job(&child).await.unwrap().is_some());
    assert_eq!(receipts().count(local.db()).await.unwrap(), 0);
}

#[tokio::test]
async fn delayed_storefront_retention_across_adapter_profiles() {
    for profile in crate::test_support::Profile::ALL {
        let store = crate::test_support::sqlite::memory(profile)
            .await
            .into_store();
        verify_storefront_retention(&store, &store).await;
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_delayed_storefront_retention_across_pools() {
    if !postgres_tests_enabled() {
        return;
    }
    let (local, remote) = postgres_stores().await;
    verify_storefront_retention(&local, &remote).await;
}

/// Pins an empty settings schema for `plugin_key` declaring the `output`
/// family, so its instances count as storage instances (drop folders and
/// destination filters require one).
pub(crate) async fn pin_storage_plugin(store: &LibraryStore, plugin_key: &str) {
    let schema = bookclerk_plugin_abi::SettingsSchema::default();
    super::pin_plugin_schema(
        store,
        &super::SchemaPin {
            plugin_key,
            manifest_id: plugin_key,
            package_version: "0.1.0",
            schema: &schema,
            families: &[super::PluginFamily::Output],
            node_id: "node-test",
        },
    )
    .await
    .expect("pin storage plugin schema");
}

#[tokio::test]
async fn observability_settings_start_absent_and_commit_under_compare_and_swap() {
    use bookclerk_observability::ObservabilitySettingsV1;
    let _guard = master_key_test_lock_async().await;
    let store = memory_store().await;
    let files = tempdir().unwrap();
    bootstrap_pair(&store, files.path()).await;
    assert!(load_observability_settings(&store).await.unwrap().is_none());
    let mut body: ObservabilitySettingsV1 =
        serde_json::from_str(r#"{"enabled":true,"logs":{"destinations":["grafana"]}}"#).unwrap();
    let created = replace_observability_settings(&store, &operator(), 0, &body, "obs-1")
        .await
        .unwrap();
    let ObservabilityReplace::Applied(created) = created else {
        panic!("first write should apply: {created:?}");
    };
    assert_eq!(created.revision, 1);
    // A second creator read the same absent document and loses.
    let raced = replace_observability_settings(&store, &operator(), 0, &body, "obs-2")
        .await
        .unwrap();
    assert_eq!(
        raced,
        ObservabilityReplace::Conflict {
            current_revision: 1
        }
    );
    body.traces.enabled = true;
    let updated = replace_observability_settings(&store, &operator(), 1, &body, "obs-3")
        .await
        .unwrap();
    assert!(matches!(updated, ObservabilityReplace::Applied(ref doc) if doc.revision == 2));
    let stale = replace_observability_settings(&store, &operator(), 1, &body, "obs-4")
        .await
        .unwrap();
    assert_eq!(
        stale,
        ObservabilityReplace::Conflict {
            current_revision: 2
        }
    );
    // The same operation sent again reports the revision it made.
    let replayed = replace_observability_settings(&store, &operator(), 1, &body, "obs-3")
        .await
        .unwrap();
    assert_eq!(replayed, ObservabilityReplace::Replayed { revision: 2 });
    body.head_sampling_rate = 2.0;
    let invalid = replace_observability_settings(&store, &operator(), 2, &body, "obs-5")
        .await
        .expect_err("rate above 1");
    assert!(
        invalid.to_string().contains("head_sampling_rate"),
        "{invalid}"
    );
    let denied = replace_observability_settings(
        &store,
        &ConfigActor::Member {
            id: "member".into(),
        },
        2,
        &ObservabilitySettingsV1::default(),
        "obs-6",
    )
    .await;
    assert!(denied.is_err());
    let loaded = load_observability_settings(&store).await.unwrap().unwrap();
    assert!(loaded.body.traces.enabled);
    assert_eq!(loaded.revision, 2);
}

/// Joining a library, a state change (revoked by the owner) and leaving
/// each change only the libraries topic, although `library_links` has no
/// change stamp and a state change keeps the row count.
#[tokio::test]
async fn joining_revoking_and_leaving_change_the_libraries_topic() {
    use crate::{
        leave_library_link, record_library_link, set_library_link_state, LibraryLinkKeys,
        NewLibraryLink, LIBRARY_LINK_REVOKED,
    };
    let _lock = crate::master_key::master_key_test_lock_async().await;
    let dir = tempfile::tempdir().unwrap();
    let db = bookclerk_plugin_database_sqlite::open_migrated(&dir.path().join("library.db"))
        .await
        .unwrap();
    crate::apply_host_schema(&db).await.unwrap();
    crate::configure_master_key(dir.path()).unwrap();
    let store = LibraryStore::from_connection(db);
    let link = NewLibraryLink {
        parent_library_id: "library-1".into(),
        owner_origin: "https://owner.example".into(),
        remote_node_id: "node-1".into(),
        spki_pin: None,
        library_key: bookclerk_node_proto::LibraryKey::of_seed(&[7; 32]),
    };
    let keys = LibraryLinkKeys::from_bytes(&[1; 32], &[2; 32]);

    let before = live_revisions(&store).await.unwrap();
    record_library_link(&store, &link, &keys).await.unwrap();
    let joined = live_revisions(&store).await.unwrap();
    assert_eq!(changed_topics(&before, &joined), vec![LiveTopic::Libraries]);

    assert!(
        set_library_link_state(&store, "library-1", LIBRARY_LINK_REVOKED, None)
            .await
            .unwrap()
    );
    let revoked = live_revisions(&store).await.unwrap();
    assert_eq!(
        changed_topics(&joined, &revoked),
        vec![LiveTopic::Libraries]
    );

    // Re-enrolling makes it active again.
    record_library_link(&store, &link, &keys).await.unwrap();
    let rejoined = live_revisions(&store).await.unwrap();
    assert_eq!(
        changed_topics(&revoked, &rejoined),
        vec![LiveTopic::Libraries]
    );

    leave_library_link(&store, "library-1", None)
        .await
        .unwrap()
        .expect("the link");
    let left = live_revisions(&store).await.unwrap();
    assert_eq!(changed_topics(&rejoined, &left), vec![LiveTopic::Libraries]);
    let again = live_revisions(&store).await.unwrap();
    assert!(changed_topics(&left, &again).is_empty());
}
