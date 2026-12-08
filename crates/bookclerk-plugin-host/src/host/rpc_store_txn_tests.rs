//! Named store transactions, proxy transactions and snapshots through a
//! spawned database guest.
//!
//! These tests open the library exactly as `bookclerkd` does
//! ([`open_library_store`] over a spawned database guest), so
//! `LibraryStore::run_store_transaction` runs on [`super::database`]'s
//! adapter-handle backend, and a SeaORM `begin()` on the store connection
//! opens a transaction or snapshot handle on the adapter.

#![allow(clippy::missing_docs_in_private_items)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use bookclerk_library::store_txn::{
    StoreOperation, StoreOperationId, StoreTransaction, StoreTxnFuture,
};
use bookclerk_library::{LibraryError, LibraryStore};
use sea_orm::{TransactionTrait, Value};

use super::database::{open_library_store, DatabaseRegistry, ExternalDatabase};
use super::rpc_proxy_like::{
    approve_guest, guest_config, missing_guest, stage_first_party_guest, StagedGuest,
};

/// Spawns the staged sqlite guest and opens the host library through it.
///
/// The staged guest owns the library's files directory: keep it alive as
/// long as the store.
async fn open_sqlite_store() -> Option<(StagedGuest, LibraryStore)> {
    let Some(staged) = stage_first_party_guest("sqlite") else {
        missing_guest("bookclerk-plugin-database-sqlite");
        return None;
    };
    let config = guest_config(&staged, "sqlite", None);
    approve_guest(&config, &staged.plugin);
    let ext = ExternalDatabase::spawn(&staged.plugin, &config)
        .await
        .unwrap_or_else(|err| panic!("spawn sqlite: {err}"));
    let store = open_library_store(&config, &DatabaseRegistry::with_active(ext))
        .await
        .unwrap_or_else(|err| panic!("open library store through sqlite: {err}"));
    Some((staged, store))
}

#[derive(serde::Serialize)]
struct SlotInputs<'a> {
    key: &'a str,
    bump: i64,
}

/// Runs a store transaction that inserts slot `key`, then fails with
/// `fail` when one is given.
async fn insert_slot(
    store: &LibraryStore,
    id: &StoreOperationId,
    key: &str,
    fail: Option<&'static str>,
    runs: &Arc<AtomicUsize>,
) -> bookclerk_library::Result<bookclerk_library::store_txn::StoreOutcome<i64>> {
    let op = StoreOperation::new(
        "rpc_insert_slot",
        1,
        id.clone(),
        &SlotInputs { key, bump: 3 },
    )
    .expect("operation");
    let runs = Arc::clone(runs);
    let key = key.to_string();
    store
        .run_store_transaction(
            &op,
            move |tx: &StoreTransaction| -> StoreTxnFuture<'_, i64> {
                let runs = Arc::clone(&runs);
                let key = key.clone();
                Box::pin(async move {
                    runs.fetch_add(1, Ordering::SeqCst);
                    bookclerk_db_exec::execute_canonical(
                        tx,
                        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES (?, ?)",
                        [Value::from(key), Value::from(3_i64)],
                    )
                    .await
                    .map_err(LibraryError::Orm)?;
                    match fail {
                        Some(message) => Err(LibraryError::Invalid(message.into())),
                        None => Ok(30),
                    }
                })
            },
        )
        .await
}

/// Committed rows of slot `key`.
async fn slot_rows(store: &LibraryStore, key: &str) -> usize {
    bookclerk_db_exec::query_canonical(
        store.db(),
        "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
        [Value::from(key)],
    )
    .await
    .expect("read slots")
    .len()
}

/// Inserts slot `key` on `conn`.
async fn insert_raw(conn: &impl sea_orm::ConnectionTrait, key: &str) {
    bookclerk_db_exec::execute_canonical(
        conn,
        "INSERT INTO bookclerk_slots (slot_key, bump) VALUES (?, 1)",
        [Value::from(key)],
    )
    .await
    .unwrap_or_else(|err| panic!("insert {key}: {err}"));
}

#[tokio::test]
async fn store_transactions_commit_replay_and_roll_back_through_sqlite_guest() {
    let _live = crate::authority::test_live_lock();
    let Some((_staged, store)) = open_sqlite_store().await else {
        return;
    };
    let runs = Arc::new(AtomicUsize::new(0));

    let id = StoreOperationId::new();
    let first = insert_slot(&store, &id, "committed", None, &runs)
        .await
        .expect("store transaction commits through the adapter handle");
    assert_eq!((first.value, first.replayed), (30, false));
    let again = insert_slot(&store, &id, "committed", None, &runs)
        .await
        .expect("replay from the receipt");
    assert_eq!((again.value, again.replayed), (30, true));
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the body ran once");
    assert_eq!(slot_rows(&store, "committed").await, 1);

    let failed = insert_slot(
        &store,
        &StoreOperationId::new(),
        "failed",
        Some("no"),
        &runs,
    )
    .await
    .expect_err("a failing body is returned");
    assert!(matches!(failed, LibraryError::Invalid(_)), "{failed:?}");
    assert_eq!(
        slot_rows(&store, "failed").await,
        0,
        "the handle rolled back"
    );
}

#[tokio::test]
async fn proxy_transactions_and_snapshots_use_adapter_handles_through_sqlite_guest() {
    let _live = crate::authority::test_live_lock();
    let Some((_staged, store)) = open_sqlite_store().await else {
        return;
    };

    let txn = store.db().begin().await.expect("begin opens a handle");
    insert_raw(&txn, "proxy-commit").await;
    txn.commit().await.expect("commit the handle");
    assert_eq!(slot_rows(&store, "proxy-commit").await, 1);

    let txn = store.db().begin().await.expect("begin opens a handle");
    insert_raw(&txn, "proxy-rollback").await;
    txn.rollback().await.expect("roll the handle back");
    assert_eq!(slot_rows(&store, "proxy-rollback").await, 0);

    let snapshot = bookclerk_db_exec::begin_consistent_snapshot(store.db())
        .await
        .expect("open a snapshot handle");
    // A write from another task commits on its own handle while the
    // snapshot stays open (this task's statements go to the snapshot).
    let writer = store.db().clone();
    bookclerk_config::task::spawn(async move { insert_raw(&writer, "after-snapshot").await })
        .await
        .expect("writer task");
    let seen = bookclerk_db_exec::query_canonical(
        &snapshot,
        "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
        [Value::from("after-snapshot")],
    )
    .await
    .expect("read through the snapshot");
    assert!(seen.is_empty(), "the snapshot is fixed at open");
    snapshot.commit().await.expect("close the snapshot");
    assert_eq!(slot_rows(&store, "after-snapshot").await, 1);
}

#[tokio::test]
async fn failed_statements_and_abandoned_handles_roll_back_through_sqlite_guest() {
    let _live = crate::authority::test_live_lock();
    let Some((_staged, store)) = open_sqlite_store().await else {
        return;
    };

    // A statement the adapter refuses fails the attempt; nothing commits.
    let op = StoreOperation::new(
        "rpc_bad_statement",
        1,
        StoreOperationId::new(),
        &SlotInputs {
            key: "bad",
            bump: 1,
        },
    )
    .expect("operation");
    let err = store
        .run_store_transaction(&op, |tx: &StoreTransaction| -> StoreTxnFuture<'_, ()> {
            Box::pin(async move {
                insert_raw(tx, "bad").await;
                bookclerk_db_exec::execute_canonical(
                    tx,
                    "INSERT INTO bookclerk_no_such_table (x) VALUES (?)",
                    [Value::from(1_i64)],
                )
                .await
                .map_err(LibraryError::Orm)?;
                Ok(())
            })
        })
        .await
        .expect_err("the refused statement fails the attempt");
    assert!(
        !matches!(err, LibraryError::OutcomeUnknown { .. }),
        "{err:?}"
    );
    assert_eq!(slot_rows(&store, "bad").await, 0);

    // A caller cancelled mid-body drops its attempt, which rolls back.
    let op = StoreOperation::new(
        "rpc_cancelled",
        1,
        StoreOperationId::new(),
        &SlotInputs {
            key: "cancelled",
            bump: 1,
        },
    )
    .expect("operation");
    let cancelled = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        store.run_store_transaction(&op, |tx: &StoreTransaction| -> StoreTxnFuture<'_, ()> {
            Box::pin(async move {
                insert_raw(tx, "cancelled").await;
                std::future::pending::<()>().await;
                Ok(())
            })
        }),
    )
    .await;
    assert!(cancelled.is_err(), "the body never finishes");

    // A proxy transaction dropped without commit or rollback closes its
    // handle.
    {
        let txn = store.db().begin().await.expect("begin opens a handle");
        insert_raw(&txn, "dropped").await;
    }

    // Both abandoned handles are released: a new store transaction gets the
    // writer, and neither write committed.
    let runs = Arc::new(AtomicUsize::new(0));
    insert_slot(&store, &StoreOperationId::new(), "after", None, &runs)
        .await
        .expect("the writer is free again");
    assert_eq!(slot_rows(&store, "cancelled").await, 0);
    assert_eq!(slot_rows(&store, "dropped").await, 0);
}
