//! Database calls overlap end to end: host vat, workerd's native
//! forwarding, the PostgreSQL guest and its pool.
//!
//! A batch that waits inside PostgreSQL (on a table another client locked)
//! must not hold up independent calls on the same session: a streamed
//! read, a write, and a backup read view's reads. Correctness is the test,
//! not timing: before end-to-end multiplexing the second call queued behind
//! the first in the host's vat loop and the guest's process-wide gate, and
//! never finished while the lock was held.

#![allow(clippy::missing_docs_in_private_items)]

use std::time::Duration;

use sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait, Value};

use super::database::ExternalDatabase;
use super::rpc_proxy_like::{
    approve_guest, create_disposable_postgres_url, guest_config, postgres_plugin_tests_enabled,
    stage_first_party_guest,
};

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and bookclerk-plugin-database-postgres"]
async fn independent_calls_overlap_through_postgres_guest() {
    if !postgres_plugin_tests_enabled() {
        return;
    }
    let _live = crate::authority::test_live_lock();
    let staged = stage_first_party_guest("postgres").unwrap_or_else(|| {
        panic!("postgres plugin binary missing; cargo build -p bookclerk-plugin-database-postgres")
    });
    let url = create_disposable_postgres_url().await;
    let config = guest_config(&staged, "postgres", Some(url.clone()));
    approve_guest(&config, &staged.plugin);
    let ext = ExternalDatabase::spawn(&staged.plugin, &config)
        .await
        .unwrap_or_else(|err| panic!("spawn postgres: {err}"));
    let (db, caps) = ext
        .connect(&config)
        .await
        .unwrap_or_else(|err| panic!("connect postgres: {err}"));

    // Another client holds `accounts`, so a read of it waits inside
    // PostgreSQL until the lock goes.
    let outsider = sea_orm::Database::connect(url.as_str())
        .await
        .expect("outside connection");
    let held = outsider.begin().await.expect("outside begin");
    held.execute_raw(Statement::from_string(
        DbBackend::Postgres,
        "LOCK TABLE accounts IN ACCESS EXCLUSIVE MODE".to_string(),
    ))
    .await
    .expect("lock accounts");

    let blocked = db.query_all_raw(bookclerk_db_exec::canonical_statement(
        "SELECT account_id FROM accounts",
        [],
    ));
    tokio::pin!(blocked);
    tokio::select! {
        out = &mut blocked => panic!("the locked read must wait: {out:?}"),
        () = tokio::time::sleep(Duration::from_millis(500)) => {}
    }

    let handles = ext.library_unit_handles(caps);
    let others = async {
        let view = handles.open_read_view().await.expect("open a read view");
        // PostgreSQL fixes a REPEATABLE READ snapshot at its first read.
        let before = view
            .conn
            .query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
                [Value::from("overlap")],
            ))
            .await
            .expect("the read view reads beside the waiting read");
        assert!(before.is_empty());
        db.execute_raw(bookclerk_db_exec::canonical_statement(
            "INSERT INTO bookclerk_slots (slot_key, bump) VALUES (?, ?)",
            [Value::from("overlap"), Value::from(3_i64)],
        ))
        .await
        .expect("a write runs beside the waiting read");
        let rows = db
            .query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
                [Value::from("overlap")],
            ))
            .await
            .expect("a read runs beside the waiting read");
        assert_eq!(rows.len(), 1, "the write committed");
        let seen = view
            .conn
            .query_all_raw(bookclerk_db_exec::canonical_statement(
                "SELECT bump FROM bookclerk_slots WHERE slot_key = ?",
                [Value::from("overlap")],
            ))
            .await
            .expect("the read view reads beside the waiting read");
        assert!(
            seen.is_empty(),
            "the view keeps the snapshot from before the write"
        );
        view.control.close().await.expect("close the read view");
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::select! {
            biased;
            () = others => {}
            out = &mut blocked => panic!("the locked read ended early: {out:?}"),
        }
    })
    .await
    .expect("independent calls must not queue behind a waiting one");

    held.rollback().await.expect("release the lock");
    tokio::time::timeout(Duration::from_secs(20), blocked)
        .await
        .expect("the locked read finishes once the lock goes")
        .expect("locked read");
}
