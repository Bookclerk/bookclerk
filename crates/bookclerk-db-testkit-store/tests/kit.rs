//! The kit behaves like an external database adapter: it refuses `begin()`,
//! enforces the profile on every batch and surfaces injected faults.

// Test code: unwrap/expect are fine here.
#![allow(clippy::unwrap_used)]

use bookclerk_db_testkit_store::{
    fixtures, uncapped, Profile, TestDatabase, INTERACTIVE_TRANSACTIONS_REFUSED,
};
use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, DbValue, ExecuteRequest, PluginErrorCode,
    TypedDbStatement, HOST_MIN_STATEMENTS,
};
use sea_orm::{ConnectionTrait, Statement, TransactionTrait};

/// An execute statement with `parameters`.
fn exec(sql: &str, parameters: Vec<DbValue>) -> TypedDbStatement {
    TypedDbStatement {
        sql: sql.to_string(),
        parameters,
        kind: DbPlanStatementKind::Execute,
        max_rows: 0,
        result_selection: DbResultSelection::AffectedRows,
        parameter_sets: Vec::new(),
    }
}

/// A row-returning statement capped at `max_rows`.
fn query(sql: &str, parameters: Vec<DbValue>, max_rows: u32) -> TypedDbStatement {
    TypedDbStatement {
        sql: sql.to_string(),
        parameters,
        kind: DbPlanStatementKind::Select,
        max_rows,
        result_selection: DbResultSelection::Rows,
        parameter_sets: Vec::new(),
    }
}

/// A batch with an empty hash; the kit stamps it.
fn request(operation_id: &str, statements: Vec<TypedDbStatement>) -> ExecuteRequest {
    ExecuteRequest {
        operation_id: operation_id.to_string(),
        request_hash: String::new(),
        statements,
        deadline_unix_ms: 0,
    }
}

/// Inserts one stored Discover feed row keyed `key` carrying `json` (a
/// host table with a unique text key, a wide text cell and no foreign key).
fn insert_candidate(key: &str, json: &str) -> TypedDbStatement {
    exec(
        "INSERT INTO discover_feeds (subject_key, feed_json, seed_scope, computed_at) \
         VALUES (?, ?, ?, ?)",
        vec![
            DbValue::Text(key.into()),
            DbValue::Text(json.into()),
            DbValue::Text("own".into()),
            DbValue::Text("2026-01-01T00:00:00Z".into()),
        ],
    )
}

/// Feed keys present, through the connection (the test's own look, past
/// the profile's result caps).
async fn candidate_keys(db: &TestDatabase) -> Vec<String> {
    let rows = uncapped(db.connection().query_all_raw(Statement::from_string(
        sea_orm::DbBackend::Sqlite,
        "SELECT subject_key FROM discover_feeds ORDER BY subject_key",
    )))
    .await
    .unwrap();
    rows.iter()
        .map(|row| row.try_get::<String>("", "subject_key").unwrap())
        .collect()
}

#[tokio::test]
async fn every_profile_opens_and_meets_the_host_minimums() {
    for db in TestDatabase::open_all().await.unwrap() {
        let caps = db.capabilities();
        assert!(
            caps.meets_host_minimums(),
            "{}: {}",
            db.profile().name(),
            caps.capability_failure_reason()
        );
        assert_eq!(Profile::parse(db.profile().name()), Some(db.profile()));
        assert_eq!(db.refused_begins(), 0);
        assert!(db.batch_sizes().is_empty());
    }
    assert_eq!(Profile::parse("sqlite"), None);
}

#[tokio::test]
async fn begin_is_refused_and_the_connection_recovers() {
    let db = TestDatabase::open(Profile::FirstParty).await.unwrap();
    let probe = || Statement::from_string(sea_orm::DbBackend::Sqlite, "SELECT 1 AS one");
    let txn = db.store().db().begin().await.unwrap();
    let err = txn
        .query_one_raw(probe())
        .await
        .expect_err("statements inside a refused transaction fail");
    assert!(
        err.to_string().contains(INTERACTIVE_TRANSACTIONS_REFUSED),
        "{err}"
    );
    txn.rollback().await.unwrap();
    assert_eq!(db.refused_begins(), 1);
    // The refusal is not sticky: the connection keeps working.
    db.connection().query_one_raw(probe()).await.unwrap();
    // A dropped transaction clears the fault too.
    let dropped = db.connection().begin().await.unwrap();
    drop(dropped);
    db.connection().query_one_raw(probe()).await.unwrap();
    assert_eq!(db.refused_begins(), 2);
}

#[tokio::test]
async fn batches_run_as_one_transaction_without_an_interactive_begin() {
    for db in TestDatabase::open_all().await.unwrap() {
        let reply = db
            .execute_batch(request(
                "insert-two",
                vec![
                    insert_candidate("a", "{}"),
                    insert_candidate("b", "{}"),
                    query(
                        "SELECT subject_key FROM discover_feeds WHERE seed_scope = ? \
                         ORDER BY subject_key",
                        vec![DbValue::Text("own".into())],
                        1,
                    ),
                ],
            ))
            .await;
        // Two rows do not fit a one-row statement; the whole batch is refused.
        let err = reply.unwrap_err();
        assert_eq!(
            err.code,
            PluginErrorCode::LimitExceeded,
            "{}: {err}",
            db.profile().name()
        );
        assert_eq!(
            err.limit().unwrap().limit,
            "maxResultRows",
            "{}: {err}",
            db.profile().name()
        );
        assert!(
            candidate_keys(&db).await.is_empty(),
            "{}: a refused batch left rows behind",
            db.profile().name()
        );
        let reply = db
            .execute_batch(request(
                "insert-two",
                vec![insert_candidate("a", "{}"), insert_candidate("b", "{}")],
            ))
            .await
            .unwrap();
        assert_eq!(reply.statements.len(), 2);
        assert_eq!(candidate_keys(&db).await, vec!["a", "b"]);
        assert_eq!(db.refused_begins(), 0, "{}", db.profile().name());
        assert_eq!(db.batch_sizes(), vec![3, 2]);
    }
}

#[tokio::test]
async fn the_minimum_profile_refuses_a_long_batch_and_a_wide_cell() {
    let db = TestDatabase::open(Profile::Minimum).await.unwrap();
    let caps = db.capabilities().clone();
    let count = usize::try_from(HOST_MIN_STATEMENTS).unwrap() + 1;
    let statements: Vec<TypedDbStatement> = (0..count)
        .map(|i| insert_candidate(&format!("k{i}"), "{}"))
        .collect();
    let err = db
        .execute_batch(request("too-long", statements))
        .await
        .unwrap_err();
    assert_eq!(err.limit().unwrap().limit, "maxStatements", "{err}");

    // A bind over the statement payload cap is refused before anything
    // reaches the engine.
    let over_payload = "x".repeat(usize::try_from(caps.max_payload_bytes).unwrap() + 1);
    let err = db
        .execute_batch(request(
            "wide-payload",
            vec![insert_candidate("wide", &over_payload)],
        ))
        .await
        .unwrap_err();
    assert_eq!(err.limit().unwrap().limit, "maxPayloadBytes", "{err}");
    assert!(candidate_keys(&db).await.is_empty());

    // A cell over the cell cap fits the payload and is written, but no
    // result may carry it back: the read fails closed.
    let wide = fixtures::description_over_cell_cap(&caps);
    db.execute_batch(request("wide-cell", vec![insert_candidate("wide", &wide)]))
        .await
        .unwrap();
    let err = db
        .execute_batch(request(
            "read-wide",
            vec![query(
                "SELECT feed_json FROM discover_feeds WHERE subject_key = ?",
                vec![DbValue::Text("wide".into())],
                1,
            )],
        ))
        .await
        .unwrap_err();
    assert_eq!(err.limit().unwrap().limit, "maxCellBytes", "{err}");

    // A description that leaves room for the SQL and the other binds fits.
    let fits = fixtures::description_near_cell_cap(&caps, 512);
    db.execute_batch(request("fits", vec![insert_candidate("fits", &fits)]))
        .await
        .unwrap();
    assert_eq!(candidate_keys(&db).await, vec!["fits", "wide"]);

    // Eight rows that each fit a cell do not fit one result together;
    // one row reads back alone.
    let rows: Vec<TypedDbStatement> = fixtures::rows_over_result_cap(&caps, "r", 8)
        .into_iter()
        .map(|(key, json)| insert_candidate(&key, &json))
        .collect();
    assert_eq!(rows.len(), 8);
    for row in rows {
        db.execute_batch(request("one", vec![row])).await.unwrap();
    }
    let read = |max_rows: u32, prefix: &str| {
        request(
            "read",
            vec![query(
                "SELECT feed_json FROM discover_feeds \
                 WHERE subject_key LIKE ? ORDER BY subject_key",
                vec![DbValue::Text(format!("{prefix}%"))],
                max_rows,
            )],
        )
    };
    let err = db.execute_batch(read(8, "r")).await.unwrap_err();
    assert_eq!(err.limit().unwrap().limit, "maxResultBytes", "{err}");
    let one = db.execute_batch(read(1, "fits")).await.unwrap();
    assert_eq!(one.statements[0].rows.len(), 1);
}

#[tokio::test]
async fn a_lost_reply_leaves_the_batch_applied() {
    let db = TestDatabase::open(Profile::Minimum).await.unwrap();
    db.lose_next_replies(1);
    let err = db
        .execute_batch(request("lost", vec![insert_candidate("a", "{}")]))
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");
    assert_eq!(candidate_keys(&db).await, vec!["a"]);
    // The next batch answers normally.
    db.execute_batch(request("next", vec![insert_candidate("b", "{}")]))
        .await
        .unwrap();
    assert_eq!(candidate_keys(&db).await, vec!["a", "b"]);
}

#[tokio::test]
async fn lock_contention_refuses_the_batch_before_it_is_applied() {
    let db = TestDatabase::open(Profile::FirstParty).await.unwrap();
    db.lock_next_requests(2);
    for _ in 0..2 {
        let err = db
            .execute_batch(request("locked", vec![insert_candidate("a", "{}")]))
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");
        assert!(err.message.contains("SQLITE_BUSY"), "{err}");
    }
    assert!(candidate_keys(&db).await.is_empty());
    db.execute_batch(request("locked", vec![insert_candidate("a", "{}")]))
        .await
        .unwrap();
    assert_eq!(candidate_keys(&db).await, vec!["a"]);
    assert_eq!(db.batch_sizes(), vec![1, 1, 1]);
}

#[tokio::test]
async fn a_result_over_the_byte_cap_is_a_typed_limit_error() {
    let db = TestDatabase::open(Profile::FirstParty).await.unwrap();
    let caps = db.capabilities().clone();
    for (key, json) in fixtures::rows_over_result_cap(&caps, "r", 8) {
        db.execute_batch(request("one", vec![insert_candidate(&key, &json)]))
            .await
            .unwrap();
    }
    let err = db
        .execute_batch(request(
            "read",
            vec![query(
                "SELECT feed_json FROM discover_feeds ORDER BY subject_key",
                vec![],
                8,
            )],
        ))
        .await
        .unwrap_err();
    let limit = err.limit().unwrap();
    assert_eq!(limit.limit, "maxResultBytes", "{err}");
    assert_eq!(limit.cap, u64::from(caps.max_result_bytes));
    assert_eq!(candidate_keys(&db).await.len(), 8);
}

/// Rows of control characters whose JSON escaping (six bytes each) passes
/// `maxResultBytes` while their encoded result fits it are returned, not
/// refused: the adapter counts the bytes the result carries.
#[tokio::test]
async fn control_characters_count_their_own_bytes_toward_the_result_cap() {
    let db = TestDatabase::open(Profile::FirstParty).await.unwrap();
    let caps = db.capabilities().clone();
    let cap = usize::try_from(caps.max_result_bytes).unwrap();
    let width = (cap / 8).min(usize::try_from(caps.max_cell_bytes).unwrap());
    let rows = (cap / 3).div_ceil(width);
    let body = "\u{1}".repeat(width);
    assert!(rows * width * 6 > cap, "the JSON form must pass the cap");
    for i in 0..rows {
        db.execute_batch(request(
            "one",
            vec![insert_candidate(&format!("c{i:03}"), &body)],
        ))
        .await
        .unwrap();
    }
    let reply = db
        .execute_batch(request(
            "read",
            vec![query(
                "SELECT feed_json FROM discover_feeds ORDER BY subject_key",
                vec![],
                u32::try_from(rows + 1).unwrap(),
            )],
        ))
        .await
        .unwrap();
    assert_eq!(reply.statements[0].rows.len(), rows);
}

#[tokio::test]
async fn an_empty_batch_is_refused_before_it_reaches_the_engine() {
    let db = TestDatabase::open(Profile::Minimum).await.unwrap();
    let err = db
        .execute_batch(request("empty", Vec::new()))
        .await
        .expect_err("an empty batch is invalid");
    assert_eq!(err.code, PluginErrorCode::InvalidParams, "{err}");
    assert_eq!(db.batch_sizes(), [0]);
}

#[tokio::test]
async fn a_batch_past_its_deadline_is_refused_and_nothing_is_applied() {
    let db = TestDatabase::open(Profile::FirstParty).await.unwrap();
    let mut expired = request("late", vec![insert_candidate("k1", "{}")]);
    expired.deadline_unix_ms = 1;
    let err = db
        .execute_batch(expired)
        .await
        .expect_err("the deadline elapsed before the batch ran");
    assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
    assert!(candidate_keys(&db).await.is_empty(), "nothing was applied");
    let mut open = request("in-time", vec![insert_candidate("k1", "{}")]);
    open.deadline_unix_ms = u64::MAX;
    db.execute_batch(open).await.unwrap();
    assert_eq!(candidate_keys(&db).await, ["k1"]);
}

#[tokio::test]
async fn a_duplicate_row_in_one_batch_is_a_conflict_and_nothing_is_applied() {
    let db = TestDatabase::open(Profile::FirstParty).await.unwrap();
    let err = db
        .execute_batch(request(
            "dup",
            vec![insert_candidate("k1", "{}"), insert_candidate("k1", "{}")],
        ))
        .await
        .expect_err("the second insert violates the key");
    assert_eq!(err.code, PluginErrorCode::Conflict, "{err}");
    assert!(
        candidate_keys(&db).await.is_empty(),
        "the batch rolled back"
    );
}
