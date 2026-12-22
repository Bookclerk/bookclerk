//! Postgres race tests for the guest receipt wrapper (#826), run by the
//! Postgres CI job against `BOOKCLERK_TEST_POSTGRES_URL`.

use super::slots_env;
use super::*;
use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, ExecuteRequest, TypedDbStatement,
};

/// Postgres: a concurrent attempt for the same operation id commits its
/// receipt claim while this attempt's batch runs (#826). This attempt
/// read no receipt, so its gated guest insert ran; its stub then waits
/// on the other claim and inserts nothing. The batch fails with the
/// claim-lost error and rolls back, so the guest insert is not kept.
#[tokio::test]
#[ignore = "needs BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_receipt_claimed_meanwhile_rolls_the_batch_back() {
    use sea_orm::{ConnectionTrait as _, Statement, TransactionTrait as _};
    let store = crate::store::tests::postgres_test_store().await;
    let db = store.db().clone();
    let hash = "a".repeat(64);
    let op = "guest-claim-race";
    // The other attempt claims the receipt in an open transaction.
    #[allow(clippy::disallowed_methods)]
    let other = db.begin().await.expect("begin");
    other
        .execute_unprepared(&format!(
            "INSERT INTO bookclerk_receipts (operation_id, operation_kind, request_hash, \
             status, payload, created_at, expires_at) VALUES ('{op}', 'guestTyped', \
             '{hash}', 'claimed', '', '2026-01-01T00:00:00Z', '2999-01-01T00:00:00Z')"
        ))
        .await
        .expect("claim");
    let req = ExecuteRequest {
        operation_id: op.into(),
        request_hash: hash.clone(),
        statements: vec![TypedDbStatement {
            sql: "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('mine', 1)".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::AffectedRows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    let wrapped = wrap_guest_typed_request(req, &slots_env()).expect("wrap");
    let attempt = {
        let db = db.clone();
        bookclerk_config::task::spawn(async move {
            let caps = bookclerk_plugin_abi::DbCapabilities::advertised_postgres();
            bookclerk_db_exec::execute_typed_envelope(
                bookclerk_db_exec::PhysicalEngine::postgres(),
                &db,
                &wrapped,
                "postgres_txn",
                bookclerk_db_exec::ExecCaps::from_capabilities(&caps),
                bookclerk_db_exec::AtomicSession::from_deadline(None)
                    .with_type_env(crate::migrations::host_sql_type_env()),
            )
            .await
        })
    };
    // Wait until this attempt's stub waits on the other claim.
    crate::store::event_outbox::guard_tests::wait_for_a_lock_waiter(&other).await;
    other.commit().await.expect("commit claim");
    let err = attempt.await.expect("join").unwrap_err();
    assert!(
        err.to_string()
            .contains(bookclerk_db_exec::GUEST_RECEIPT_CLAIM_LOST),
        "{err}"
    );
    let kept = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*)::bigint AS n FROM bookclerk_slots WHERE slot_key = 'mine'",
        ))
        .await
        .expect("count")
        .expect("row")
        .try_get::<i64>("", "n")
        .expect("n");
    assert_eq!(kept, 0, "the lost attempt's guest insert rolled back");
}

/// Postgres: a plugin's execute-many insert goes as multi-row chunks behind
/// its receipt gate, whose bind is not sent with them, and a retry of the
/// same operation applies nothing again.
#[tokio::test]
#[ignore = "needs BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_a_gated_bulk_insert_goes_as_chunks_and_applies_once() {
    use sea_orm::{ConnectionTrait as _, Statement};
    let store = crate::store::tests::postgres_test_store().await;
    let mut db = store.db().clone();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = std::sync::Arc::clone(&seen);
    db.set_metric_callback(move |info| {
        if info
            .statement
            .sql
            .starts_with("INSERT INTO bookclerk_slots")
        {
            log.lock().unwrap().push(info.statement.sql.clone());
        }
    });
    let caps = bookclerk_plugin_abi::DbCapabilities::advertised_postgres();
    let run = || async {
        let req = ExecuteRequest {
            operation_id: "guest-bulk".into(),
            request_hash: "b".repeat(64),
            statements: vec![TypedDbStatement {
                sql: "INSERT OR IGNORE INTO bookclerk_slots (slot_key, bump) VALUES (?, ?)".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::AffectedRows,
                parameter_sets: (0..1200)
                    .map(|i| vec![DbValue::Text(format!("bulk-{i}")), DbValue::Int64(i)])
                    .collect(),
            }],
            deadline_unix_ms: 0,
        };
        let wrapped = wrap_guest_typed_request(req, &slots_env()).expect("wrap");
        bookclerk_db_exec::execute_typed_envelope(
            bookclerk_db_exec::PhysicalEngine::postgres(),
            &db,
            &wrapped,
            "postgres_txn",
            bookclerk_db_exec::ExecCaps::from_capabilities(&caps),
            bookclerk_db_exec::AtomicSession::from_deadline(None)
                .with_type_env(crate::migrations::host_sql_type_env()),
        )
        .await
        .expect("bulk insert")
    };
    run().await;
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3, "chunks of 500, 500 and 200: {seen:?}");
        assert!(seen.iter().all(|sql| !sql.contains("bookclerk_receipts")));
    }
    run().await;
    assert_eq!(seen.lock().unwrap().len(), 3, "a retry sends no rows");
    let kept = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT count(*)::bigint AS n FROM bookclerk_slots WHERE slot_key LIKE 'bulk-%'",
        ))
        .await
        .expect("count")
        .expect("row")
        .try_get::<i64>("", "n")
        .expect("n");
    assert_eq!(kept, 1200);
}
