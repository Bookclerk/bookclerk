
use super::*;
use crate::sql_plan::DbPlanStatementKind;

fn sqlite_caps() -> DbCapabilities {
    bookclerk_plugin_abi::DbCapabilities::advertised_sqlite()
}

fn guest_insert() -> ExecuteRequest {
    ExecuteRequest {
        operation_id: "guest-op".into(),
        request_hash: "a".repeat(64),
        statements: vec![TypedDbStatement {
            sql: "INSERT INTO counters (id, n) VALUES (?, ?)".into(),
            parameters: vec![DbValue::Int64(1), DbValue::Int64(1)],
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::AffectedRows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    }
}

#[test]
fn wrap_rewrites_insert_values_and_gates_writes() {
    let env = bookclerk_plugin_abi::sql_type_env_from_canonical_ddl(
        "CREATE TABLE counters (id INTEGER, n INTEGER)",
    );
    let wrapped = wrap_guest_typed_request(guest_insert(), &env).expect("wrap");
    assert!(wrapped.request.request_hash.is_empty());
    assert_eq!(wrapped.request.statements.len(), 3);
    assert!(!wrapped.guest_receipt.is_absent());
    assert!(
        wrapped.request.statements[0]
            .sql
            .starts_with("SELECT operation_id, request_hash"),
        "prior receipt select first"
    );
    assert!(
        wrapped
            .request
            .statements
            .iter()
            .all(|stmt| !stmt.sql.starts_with("DELETE")),
        "no batch prunes receipts"
    );
    let gated = &wrapped.request.statements[1];
    assert!(
        gated.sql.to_ascii_uppercase().contains("SELECT"),
        "INSERT VALUES must become INSERT SELECT: {}",
        gated.sql
    );
    assert!(
        !gated.sql.to_ascii_uppercase().contains("VALUES"),
        "{}",
        gated.sql
    );
    assert!(
        gated.sql.contains(GUEST_RECEIPT_WRITE_GATE),
        "{}",
        gated.sql
    );
    assert_eq!(gated.parameters.len(), 3);
    assert_eq!(
        wrapped.proofs.len(),
        wrapped.request.statements.len(),
        "wrap must stamp 1:1 proofs"
    );
}

#[test]
fn wrap_typecheck_failure_does_not_stamp_empty_proofs() {
    let err = match wrap_guest_typed_request(guest_insert(), &SqlTypeEnv::new()) {
        Ok(_) => panic!("wrap must fail closed when guest SQL cannot typecheck"),
        Err(err) => err,
    };
    assert!(
        err.to_string().contains("unknown table") || err.to_string().contains("counters"),
        "{err}"
    );
}

#[test]
fn wrap_does_not_predicate_idempotent_ddl() {
    let req = ExecuteRequest {
        operation_id: "guest-ddl".into(),
        request_hash: "b".repeat(64),
        statements: vec![TypedDbStatement {
            sql: "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY)".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::Discard,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    let wrapped = wrap_guest_typed_request(req, &SqlTypeEnv::new()).expect("wrap");
    let ddl = &wrapped.request.statements[1];
    assert!(
        !ddl.sql.contains("bookclerk_receipts"),
        "DDL must not grow a write predicate: {}",
        ddl.sql
    );
    assert!(ddl.sql.contains("IF NOT EXISTS"), "{}", ddl.sql);
    let stub = wrapped.request.statements.last().expect("stub");
    assert!(
        stub.sql.contains("'claimed'"),
        "D1 preclaim stub must not look committed: {}",
        stub.sql
    );
}

#[test]
fn wrap_mixed_ddl_dml_still_gates_writes() {
    let req = ExecuteRequest {
        operation_id: "guest-mixed".into(),
        request_hash: "c".repeat(64),
        statements: vec![
            TypedDbStatement {
                sql: "CREATE TABLE IF NOT EXISTS counters (id INTEGER PRIMARY KEY, n INTEGER)"
                    .into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::Discard,
                parameter_sets: Vec::new(),
            },
            TypedDbStatement {
                sql: "INSERT INTO counters (id, n) VALUES (?, ?)".into(),
                parameters: vec![DbValue::Int64(1), DbValue::Int64(1)],
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::AffectedRows,
                parameter_sets: Vec::new(),
            },
        ],
        deadline_unix_ms: 0,
    };
    let wrapped = wrap_guest_typed_request(req, &SqlTypeEnv::new()).expect("wrap");
    let ddl = &wrapped.request.statements[1];
    let dml = &wrapped.request.statements[2];
    assert!(
        !ddl.sql.contains(GUEST_RECEIPT_WRITE_GATE),
        "DDL must stay ungated: {}",
        ddl.sql
    );
    assert!(
        dml.sql.contains(GUEST_RECEIPT_WRITE_GATE),
        "DML-only and mixed wrap still gate writes; D1 claimed-owner strips: {}",
        dml.sql
    );
    assert_eq!(dml.parameters.len(), 3);
}

#[test]
fn unwrap_replays_stored_guest_reply_on_hash_match() {
    let guest = guest_insert();
    let payload = serde_json::to_string(&GuestReplayPayload {
        operation_id: guest.operation_id.clone(),
        statements: vec![bookclerk_plugin_abi::StatementResult::from_affected(1)],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    })
    .expect("encode");
    let prior = bookclerk_plugin_abi::StatementResult {
        rows: vec![bookclerk_plugin_abi::DbRow {
            values: vec![
                DbValue::Text("guest-op".into()),
                DbValue::Text("a".repeat(64)),
                DbValue::Text("ok".into()),
                DbValue::Text(payload),
                DbValue::Text("2026-01-01T00:00:00Z".into()),
            ],
        }],
        columns: vec![
            bookclerk_plugin_abi::DbColumn {
                name: "operation_id".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "request_hash".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "status".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "payload".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "created_at".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
        ],
        rows_affected: 0,
    };
    let reply = ExecuteReply {
        operation_id: "guest-op".into(),
        statements: vec![
            prior,
            bookclerk_plugin_abi::StatementResult::from_affected(0),
            bookclerk_plugin_abi::StatementResult::from_affected(0),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    };
    let replayed = unwrap_guest_typed_reply(reply, &guest, &sqlite_caps()).expect("replay");
    assert_eq!(replayed.statements.len(), 1);
    assert_eq!(replayed.statements[0].rows_affected, 1);
}

#[test]
fn unwrap_rejects_replay_payload_that_fails_guest_reply_validation() {
    let guest = guest_insert();
    let payload = serde_json::to_string(&GuestReplayPayload {
        operation_id: "other-op".into(),
        statements: vec![
            bookclerk_plugin_abi::StatementResult::from_affected(1),
            bookclerk_plugin_abi::StatementResult::from_affected(1),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    })
    .expect("encode");
    let prior = bookclerk_plugin_abi::StatementResult {
        rows: vec![bookclerk_plugin_abi::DbRow {
            values: vec![
                DbValue::Text("guest-op".into()),
                DbValue::Text("a".repeat(64)),
                DbValue::Text("ok".into()),
                DbValue::Text(payload),
                DbValue::Text("2026-01-01T00:00:00Z".into()),
            ],
        }],
        columns: vec![
            bookclerk_plugin_abi::DbColumn {
                name: "operation_id".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "request_hash".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "status".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "payload".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "created_at".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
        ],
        rows_affected: 0,
    };
    let reply = ExecuteReply {
        operation_id: "guest-op".into(),
        statements: vec![
            prior,
            bookclerk_plugin_abi::StatementResult::from_affected(0),
            bookclerk_plugin_abi::StatementResult::from_affected(0),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    };
    let err = unwrap_guest_typed_reply(reply, &guest, &sqlite_caps()).unwrap_err();
    assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Unavailable);
}

#[test]
fn unwrap_conflict_on_hash_mismatch() {
    let prior = bookclerk_plugin_abi::StatementResult {
        rows: vec![bookclerk_plugin_abi::DbRow {
            values: vec![
                DbValue::Text("guest-op".into()),
                DbValue::Text("other-hash".into()),
            ],
        }],
        columns: vec![
            bookclerk_plugin_abi::DbColumn {
                name: "operation_id".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "request_hash".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
        ],
        rows_affected: 0,
    };
    let reply = ExecuteReply {
        operation_id: "guest-op".into(),
        statements: vec![
            prior,
            bookclerk_plugin_abi::StatementResult::from_affected(0),
            bookclerk_plugin_abi::StatementResult::from_affected(0),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    };
    let mut guest = guest_insert();
    guest.request_hash = "expected-hash".into();
    let err = unwrap_guest_typed_reply(reply, &guest, &sqlite_caps()).unwrap_err();
    assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Conflict);
}

#[test]
fn unwrap_unavailable_on_ok_empty_payload() {
    let prior = bookclerk_plugin_abi::StatementResult {
        rows: vec![bookclerk_plugin_abi::DbRow {
            values: vec![
                DbValue::Text("guest-op".into()),
                DbValue::Text("a".repeat(64)),
                DbValue::Text("ok".into()),
                DbValue::Text(String::new()),
                DbValue::Text("2026-01-01T00:00:00Z".into()),
            ],
        }],
        columns: vec![
            bookclerk_plugin_abi::DbColumn {
                name: "operation_id".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "request_hash".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "status".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "payload".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "created_at".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
        ],
        rows_affected: 0,
    };
    let reply = ExecuteReply {
        operation_id: "guest-op".into(),
        statements: vec![
            prior,
            bookclerk_plugin_abi::StatementResult::from_affected(7),
            bookclerk_plugin_abi::StatementResult::from_affected(0),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    };
    let err = unwrap_guest_typed_reply(reply, &guest_insert(), &sqlite_caps()).unwrap_err();
    assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Unavailable);
}

#[test]
fn unwrap_claimed_empty_payload_uses_guest_slice() {
    let prior = bookclerk_plugin_abi::StatementResult {
        rows: vec![bookclerk_plugin_abi::DbRow {
            values: vec![
                DbValue::Text("guest-op".into()),
                DbValue::Text("a".repeat(64)),
                DbValue::Text("claimed".into()),
                DbValue::Text(String::new()),
                DbValue::Text("2026-01-01T00:00:00Z".into()),
            ],
        }],
        columns: vec![
            bookclerk_plugin_abi::DbColumn {
                name: "operation_id".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "request_hash".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "status".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "payload".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "created_at".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
        ],
        rows_affected: 0,
    };
    let reply = ExecuteReply {
        operation_id: "guest-op".into(),
        statements: vec![
            prior,
            bookclerk_plugin_abi::StatementResult::from_affected(7),
            bookclerk_plugin_abi::StatementResult::from_affected(0),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    };
    let guest =
        unwrap_guest_typed_reply(reply, &guest_insert(), &sqlite_caps()).expect("claimed resume");
    assert_eq!(guest.statements.len(), 1);
    assert_eq!(guest.statements[0].rows_affected, 7);
}

#[test]
fn unwrap_claimed_empty_payload_gated_zeros_is_unavailable() {
    let prior = bookclerk_plugin_abi::StatementResult {
        rows: vec![bookclerk_plugin_abi::DbRow {
            values: vec![
                DbValue::Text("guest-op".into()),
                DbValue::Text("a".repeat(64)),
                DbValue::Text("claimed".into()),
                DbValue::Text(String::new()),
                DbValue::Text("2026-01-01T00:00:00Z".into()),
            ],
        }],
        columns: vec![
            bookclerk_plugin_abi::DbColumn {
                name: "operation_id".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "request_hash".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "status".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "payload".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
            bookclerk_plugin_abi::DbColumn {
                name: "created_at".into(),
                db_type: bookclerk_plugin_abi::DbType::Text,
            },
        ],
        rows_affected: 0,
    };
    let reply = ExecuteReply {
        operation_id: "guest-op".into(),
        statements: vec![
            prior,
            bookclerk_plugin_abi::StatementResult::from_affected(0),
            bookclerk_plugin_abi::StatementResult::from_affected(0),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    };
    let err = unwrap_guest_typed_reply(reply, &guest_insert(), &sqlite_caps()).unwrap_err();
    assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Unavailable);
}

/// No prior receipt read and no stub inserted: another attempt claimed
/// the operation id in between (#826), so the gated zeros are not this
/// attempt's result.
#[test]
fn unwrap_unavailable_when_a_concurrent_attempt_claimed_the_receipt() {
    let reply = |stub| ExecuteReply {
        operation_id: "guest-op".into(),
        statements: vec![
            bookclerk_plugin_abi::StatementResult::from_affected(0),
            bookclerk_plugin_abi::StatementResult::from_affected(0),
            bookclerk_plugin_abi::StatementResult::from_affected(stub),
        ],
        timing: bookclerk_plugin_abi::DbTiming::default(),
    };
    let err = unwrap_guest_typed_reply(reply(0), &guest_insert(), &sqlite_caps()).unwrap_err();
    assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::Unavailable);
    assert!(
        err.message
            .contains(bookclerk_db_exec::GUEST_RECEIPT_CLAIM_LOST),
        "{err}"
    );
    let ok = unwrap_guest_typed_reply(reply(1), &guest_insert(), &sqlite_caps())
        .expect("this attempt's own claim");
    assert_eq!(ok.statements.len(), 1);
}
