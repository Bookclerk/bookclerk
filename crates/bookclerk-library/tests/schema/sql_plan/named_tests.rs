use super::*;
use rusqlite::Connection;
use serde_json::json;

struct NamedReq {
    operation_id: String,
    operation: DbAtomicParams,
}

fn test_req(op: DbAtomicParams, id: &str) -> NamedReq {
    NamedReq {
        operation_id: id.into(),
        operation: op,
    }
}

fn plan_req(req: &NamedReq, now: &str) -> std::result::Result<AtomicPlan, sea_orm::DbErr> {
    plan_atomic(&req.operation_id, &req.operation, now)
}

fn assert_host_plan_typechecks(compiled: &CompiledAtomic) {
    let env = crate::migrations::host_sql_type_env();
    for (i, stmt) in compiled.request.statements.iter().enumerate() {
        let req = ExecuteRequest {
            operation_id: compiled.request.operation_id.clone(),
            request_hash: compiled.request.request_hash.clone(),
            deadline_unix_ms: compiled.request.deadline_unix_ms,
            statements: vec![stmt.clone()],
        };
        bookclerk_plugin_abi::typecheck_execute_request_proofs(&req, &env)
            .unwrap_or_else(|err| panic!("stmt {i}: {err}\n{}", stmt.sql));
    }
}

fn migrate(conn: &Connection) {
    conn.execute_batch(crate::migrations::latest_schema_sqlite())
        .unwrap();
}

#[test]
fn wrapped_password_writes_require_absent_receipt() {
    let compiled = super::compile_named_request(
        "pw-op",
        &DbAtomicParams::SetUserPasswordHash {
            user_id: 1,
            password_hash: Some("h".into()),
        },
        "2024-06-01T00:00:00Z",
    )
    .unwrap();
    let update = compiled
        .request
        .statements
        .iter()
        .find(|s| s.sql.contains("SET password_hash"))
        .expect("password update");
    assert!(
        update
            .sql
            .contains("NOT EXISTS (SELECT 1 FROM bookclerk_receipts"),
        "post-outcome write must skip when a receipt already exists: {}",
        update.sql
    );
    assert!(
        !update
            .sql
            .contains("FROM bookclerk_receipts WHERE operation_id = ? AND status = 'ok'"),
        "must not treat a prior ok receipt as this transaction's claim: {}",
        update.sql
    );
    assert!(
        update.sql.contains("o.status"),
        "post-outcome write must require this attempt's outcome ok: {}",
        update.sql
    );
    let insert_idx = compiled
        .request
        .statements
        .iter()
        .position(|s| s.sql.contains("INSERT INTO bookclerk_receipts"))
        .unwrap();
    let update_idx = compiled
        .request
        .statements
        .iter()
        .position(|s| s.sql.contains("SET password_hash"))
        .unwrap();
    assert!(
        update_idx < insert_idx,
        "receipt insert must follow domain writes"
    );
    assert_host_plan_typechecks(&compiled);
}

#[test]
fn wrapped_delete_user_snapshots_outcome_before_row_delete() {
    let compiled = super::compile_named_request(
        "del-op",
        &DbAtomicParams::DeleteUser { user_id: 1 },
        "2024-06-01T00:00:00Z",
    )
    .unwrap();
    let snapshot_idx = compiled
        .request
        .statements
        .iter()
        .position(|s| s.sql.contains("UPDATE bookclerk_slots SET bump"))
        .expect("outcome snapshot");
    let delete_idx = compiled
        .request
        .statements
        .iter()
        .position(|s| s.sql.contains("DELETE FROM users WHERE id"))
        .expect("user delete");
    let insert_idx = compiled
        .request
        .statements
        .iter()
        .position(|s| s.sql.contains("INSERT INTO bookclerk_receipts"))
        .unwrap();
    assert!(
        snapshot_idx < delete_idx,
        "outcome must be snapshotted before DELETE FROM users"
    );
    assert!(
        delete_idx < insert_idx,
        "receipt insert must follow domain writes"
    );
    assert!(
        compiled.request.statements[insert_idx]
            .sql
            .contains("FROM bookclerk_slots"),
        "receipt must use the pre-write snapshot: {}",
        compiled.request.statements[insert_idx].sql
    );
    assert_host_plan_typechecks(&compiled);
}

#[test]
fn wrapped_redeem_claim_typechecks_against_host_schema() {
    let compiled = super::compile_named_request(
        "redeem-op",
        &DbAtomicParams::RedeemClaimTicket {
            token_hash: "aa".repeat(32),
            session_hash: "bb".repeat(32),
            expires_at: "2024-06-02T00:00:00Z".into(),
            user_agent: None,
            device_type: None,
            client_label: None,
            new_password_hash: None,
            password_fingerprint: None,
        },
        "2024-06-01T00:00:00Z",
    )
    .unwrap();
    assert_host_plan_typechecks(&compiled);
}

#[test]
fn write_gate_lands_before_top_level_returning() {
    let sql = "INSERT INTO t (id) SELECT ? WHERE EXISTS (SELECT 1 FROM u WHERE id = ?) \
             RETURNING id";
    let gated = apply_write_predicate(
        sql,
        DbPlanStatementKind::Returning,
        "NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?)",
    );
    let returning = gated.to_ascii_uppercase().rfind("RETURNING").unwrap();
    let gate = gated
        .find("NOT EXISTS (SELECT 1 FROM bookclerk_receipts")
        .unwrap();
    assert!(
        gate < returning,
        "receipt gate must not become a RETURNING expression: {gated}"
    );
    assert_eq!(
        authored_kind(&gated),
        DbPlanStatementKind::Returning,
        "{gated}"
    );
}

#[test]
fn write_gate_lands_before_order_by_limit() {
    let sql = "INSERT INTO t (id) SELECT ? AS id ORDER BY id LIMIT 1 RETURNING id";
    let gated = apply_write_predicate(
        sql,
        DbPlanStatementKind::Returning,
        "NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?)",
    );
    let order = gated.to_ascii_uppercase().find("ORDER BY").unwrap();
    let gate = gated
        .find("NOT EXISTS (SELECT 1 FROM bookclerk_receipts")
        .unwrap();
    assert!(
        gate < order,
        "receipt gate must precede ORDER BY/LIMIT: {gated}"
    );
}

#[test]
fn wrapped_dispatch_insert_gates_before_returning() {
    let compiled = super::compile_named_request(
        "disp-op",
        &DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-1".into(),
            subscribers_json: r#"[{"pluginId":"a"}]"#.into(),
            mark_dispatched: true,
        },
        "2024-06-01T00:00:00Z",
    )
    .unwrap();
    let insert = compiled
        .request
        .statements
        .iter()
        .find(|s| s.sql.contains("INSERT") && s.sql.to_ascii_uppercase().contains("RETURNING"))
        .expect("dispatch insert returning");
    assert_eq!(insert.kind, DbPlanStatementKind::Returning);
    assert_eq!(
        insert.max_rows, 1,
        "host Returning must carry a 1-row proof"
    );
    let returning = insert.sql.to_ascii_uppercase().rfind("RETURNING").unwrap();
    let gate = insert
        .sql
        .find("NOT EXISTS (SELECT 1 FROM bookclerk_receipts")
        .expect("receipt gate");
    assert!(
        gate < returning,
        "hash-conflict retry must not insert behind RETURNING: {}",
        insert.sql
    );
}

#[test]
fn proven_max_rows_for_limit_one_select_and_returning() {
    assert_eq!(
        super::proven_max_rows(
            DbPlanStatementKind::Returning,
            "INSERT INTO t (id) VALUES (1) RETURNING id"
        ),
        1
    );
    assert_eq!(
        super::proven_max_rows(
            DbPlanStatementKind::Select,
            "SELECT id FROM t ORDER BY id LIMIT 1"
        ),
        1
    );
    assert_eq!(
        super::proven_max_rows(DbPlanStatementKind::Select, "SELECT id FROM t LIMIT 2"),
        0
    );
    assert_eq!(
        super::proven_max_rows(
            DbPlanStatementKind::Execute,
            "INSERT INTO t (id) VALUES (1)"
        ),
        0
    );
}

#[test]
fn dispatch_hash_conflict_does_not_insert_new_subscriber() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    let publish = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-hash".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:hash".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-hash-pub",
    );
    assert_eq!(
        run_plan(&conn, &plan_req(&publish, now).unwrap()).status,
        atomic_status::OK
    );
    let first = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-hash".into(),
            subscribers_json: r#"[{"pluginId":"a"}]"#.into(),
            mark_dispatched: true,
        },
        "disp-same-op",
    );
    let a = run_plan(&conn, &plan_req(&first, now).unwrap());
    assert_eq!(a.status, atomic_status::OK);
    let second = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-hash".into(),
            subscribers_json: r#"[{"pluginId":"b"}]"#.into(),
            mark_dispatched: true,
        },
        "disp-same-op",
    );
    let conflict = run_plan(&conn, &plan_req(&second, now).unwrap());
    assert_eq!(conflict.status, atomic_status::IDEMPOTENCY_CONFLICT);
    let plugins: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT plugin_id FROM event_deliveries \
                     WHERE event_id = 'evt-hash' ORDER BY plugin_id",
            )
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(plugins, vec!["a".to_string()]);
    assert!(
        !plugins.iter().any(|p| p == "b"),
        "mismatched-hash dispatch must not insert subscriber b: {plugins:?}"
    );
}

fn db_value_to_rusqlite(v: &DbValue) -> rusqlite::types::Value {
    match v {
        DbValue::Null(_) => rusqlite::types::Value::Null,
        DbValue::Boolean(b) => rusqlite::types::Value::Integer(i64::from(*b)),
        DbValue::Int64(n) => rusqlite::types::Value::Integer(*n),
        DbValue::Float64(n) => rusqlite::types::Value::Real(*n),
        DbValue::Text(s) => rusqlite::types::Value::Text(s.clone()),
        DbValue::Bytes(b) => rusqlite::types::Value::Blob(b.clone()),
    }
}

fn run_plan(conn: &Connection, plan: &AtomicPlan) -> DbAtomicResult {
    let txn = conn.unchecked_transaction().unwrap();
    let mut results = Vec::new();
    for stmt in &plan.statements {
        let binds: Vec<rusqlite::types::Value> =
            stmt.binds.iter().map(db_value_to_rusqlite).collect();
        let mut prepared = txn.prepare(&stmt.sql).unwrap();
        let col_count = prepared.column_count();
        let names: Vec<String> = prepared.column_names().map(str::to_string).collect();
        let mut rows_out = Vec::new();
        if col_count == 0 {
            prepared
                .execute(rusqlite::params_from_iter(binds.iter()))
                .unwrap();
        } else {
            let mut rows = prepared
                .query(rusqlite::params_from_iter(binds.iter()))
                .unwrap();
            while let Some(row) = rows.next().unwrap() {
                let mut obj = serde_json::Map::new();
                for (i, name) in names.iter().enumerate() {
                    let val = row.get_ref(i).unwrap();
                    let json = match val {
                        rusqlite::types::ValueRef::Null => JsonValue::Null,
                        rusqlite::types::ValueRef::Integer(n) => JsonValue::from(n),
                        rusqlite::types::ValueRef::Real(n) => JsonValue::from(n),
                        rusqlite::types::ValueRef::Text(t) => {
                            JsonValue::String(String::from_utf8_lossy(t).into_owned())
                        }
                        rusqlite::types::ValueRef::Blob(_) => JsonValue::Null,
                    };
                    obj.insert(name.clone(), json);
                }
                rows_out.push(JsonValue::Object(obj));
            }
        }
        results.push(BatchStmtResult { rows: rows_out });
    }
    txn.commit().unwrap();
    interpret_atomic(plan, &results)
}

fn seed_user(conn: &Connection, role: &str, status: &str, name: &str) -> i64 {
    conn.execute(
        "INSERT INTO users (role, status, display_name, security_version, created_at, updated_at) \
             VALUES (?, ?, ?, 0, '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z')",
        rusqlite::params![role, status, name],
    )
    .unwrap();
    conn.last_insert_rowid()
}

#[test]
fn last_owner_delete_is_refused_and_keeps_the_row() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let owner = seed_user(&conn, "owner", "active", "Only");
    let plan = plan_delete_user(owner);
    let result = run_plan(&conn, &plan);
    assert_eq!(result.status, atomic_status::LAST_OWNER);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM users WHERE id = ?", [owner], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn last_owner_disable_and_demote_are_refused() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let owner = seed_user(&conn, "owner", "active", "Only");
    let now = "2024-01-01T00:00:00Z";
    let disable = run_plan(&conn, &plan_set_user_status(owner, "disabled", now));
    assert_eq!(disable.status, atomic_status::LAST_OWNER);
    let demote = run_plan(&conn, &plan_set_user_role(owner, "member", now));
    assert_eq!(demote.status, atomic_status::LAST_OWNER);
    let status: String = conn
        .query_row(
            "SELECT status || ',' || role FROM users WHERE id = ?",
            [owner],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "active,owner");
}

#[test]
fn second_owner_can_be_removed() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let a = seed_user(&conn, "owner", "active", "A");
    let b = seed_user(&conn, "owner", "active", "B");
    let result = run_plan(&conn, &plan_delete_user(b));
    assert_eq!(result.status, atomic_status::OK);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
    let remaining: i64 = conn
        .query_row("SELECT id FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, a);
}

fn seed_claim(conn: &Connection, password: Option<&str>) -> (i64, i64, String) {
    let user = seed_user(conn, "member", "active", "Invitee");
    if let Some(hash) = password {
        conn.execute(
            "UPDATE users SET password_hash = ? WHERE id = ?",
            rusqlite::params![hash, user],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO portal_identities (provider, external_user_id, label, user_id, created_at) \
             VALUES ('local', 'invitee', 'Invitee', ?, '2020-01-01T00:00:00Z')",
        [user],
    )
    .unwrap();
    let identity = conn.last_insert_rowid();
    let token = "ticket-hash";
    conn.execute(
        "INSERT INTO claim_tickets (token_hash, identity_id, expires_at, created_by, created_at) \
             VALUES (?, ?, '2099-01-01T00:00:00Z', 'test', '2020-01-01T00:00:00Z')",
        rusqlite::params![token, identity],
    )
    .unwrap();
    (user, identity, token.to_string())
}

#[test]
fn redeem_winner_consumes_ticket_loser_is_a_no_op() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let (user, identity, token) = seed_claim(&conn, None);
    let now = "2024-06-01T12:00:00.000000000Z";
    let winner = plan_redeem_claim(
        &token,
        "session-a",
        "2099-01-01T00:00:00Z",
        None,
        None,
        None,
        Some("argon2-hash"),
        now,
    );
    let result = run_plan(&conn, &winner);
    assert_eq!(result.status, atomic_status::OK);
    assert_eq!(result.payload.as_ref().unwrap()["id"], identity);
    let hash: String = conn
        .query_row(
            "SELECT password_hash FROM users WHERE id = ?",
            [user],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hash, "argon2-hash");

    let loser = plan_redeem_claim(
        &token,
        "session-b",
        "2099-01-01T00:00:00Z",
        None,
        None,
        None,
        Some("other-hash"),
        "2024-06-01T12:00:00.000000001Z",
    );
    let lost = run_plan(&conn, &loser);
    assert_eq!(lost.status, atomic_status::CLAIM_INVALID);
    let sessions: i64 = conn
        .query_row("SELECT COUNT(*) FROM portal_sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, 1);
    let hash2: String = conn
        .query_row(
            "SELECT password_hash FROM users WHERE id = ?",
            [user],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hash2, "argon2-hash");
    let sessions_b: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM portal_sessions WHERE token_hash = 'session-b'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sessions_b, 0);
}

#[test]
fn redeem_without_required_password_does_not_consume() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let (user, identity, token) = seed_claim(&conn, None);
    let plan = plan_redeem_claim(
        &token,
        "session-x",
        "2099-01-01T00:00:00Z",
        None,
        None,
        None,
        None,
        "2024-06-01T12:00:00Z",
    );
    let result = run_plan(&conn, &plan);
    assert_eq!(result.status, atomic_status::PASSWORD_REQUIRED);
    let redeemed: Option<String> = conn
        .query_row(
            "SELECT redeemed_at FROM claim_tickets WHERE token_hash = ?",
            rusqlite::params![token],
            |r| r.get(0),
        )
        .unwrap();
    assert!(redeemed.is_none());
    let sessions: i64 = conn
        .query_row("SELECT COUNT(*) FROM portal_sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, 0);
    let hash: Option<String> = conn
        .query_row(
            "SELECT password_hash FROM users WHERE id = ?",
            [user],
            |r| r.get(0),
        )
        .unwrap();
    assert!(hash.is_none());
    let _ = identity;
}

fn seed_oidc_rp_state(conn: &Connection, state_hash: &str, expires_at: &str, user_id: Option<i64>) {
    let nonce = ["n", "once", "-", "1"].concat();
    conn.execute(
            "INSERT INTO oidc_rp_states \
             (state_hash, provider_id, pkce_verifier, nonce, purpose, user_id, expires_at, created_at) \
             VALUES (?, 'corp', 'verifier', ?, 'login', ?, ?, '2020-01-01T00:00:00Z')",
            rusqlite::params![state_hash, nonce, user_id, expires_at],
        )
        .unwrap();
}

fn seed_webauthn_challenge(conn: &Connection, challenge_id: &str, kind: &str, expires_at: &str) {
    conn.execute(
        "INSERT INTO webauthn_challenges \
             (challenge_id, user_id, kind, state_json, expires_at, created_at) \
             VALUES (?, 9, ?, '{\"x\":1}', ?, '2020-01-01T00:00:00Z')",
        rusqlite::params![challenge_id, kind, expires_at],
    )
    .unwrap();
}

#[test]
fn take_oidc_rp_state_returns_payload_and_deletes() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    seed_oidc_rp_state(&conn, "abc", "2099-01-01T00:00:00Z", Some(42));
    let now = "2024-06-01T00:00:00Z";
    let result = run_plan(&conn, &plan_take_oidc_rp_state("abc", now));
    assert_eq!(result.status, atomic_status::OK);
    let payload = result.payload.as_ref().unwrap();
    assert_eq!(payload["provider_id"], "corp");
    assert_eq!(payload["pkce_verifier"], "verifier");
    assert_eq!(payload["nonce"], ["n", "once", "-", "1"].concat());
    assert_eq!(payload["purpose"], "login");
    assert_eq!(payload["user_id"], 42);
    assert_eq!(payload["created_at"], "2020-01-01T00:00:00Z");
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM oidc_rp_states", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn take_oidc_rp_state_second_take_is_empty() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    seed_oidc_rp_state(&conn, "abc", "2099-01-01T00:00:00Z", None);
    let now = "2024-06-01T00:00:00Z";
    let first = run_plan(&conn, &plan_take_oidc_rp_state("abc", now));
    assert_eq!(first.status, atomic_status::OK);
    let second = run_plan(&conn, &plan_take_oidc_rp_state("abc", now));
    assert_eq!(second.status, atomic_status::EMPTY);
    assert!(second.payload.is_none());
}

#[test]
fn take_oidc_rp_state_expired_deletes_and_returns_empty() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    seed_oidc_rp_state(&conn, "abc", "2020-01-01T00:00:00Z", Some(1));
    let result = run_plan(
        &conn,
        &plan_take_oidc_rp_state("abc", "2024-06-01T00:00:00Z"),
    );
    assert_eq!(result.status, atomic_status::EMPTY);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM oidc_rp_states", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn take_webauthn_challenge_returns_payload_and_deletes() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    seed_webauthn_challenge(&conn, "chal-1", "login", "2099-01-01T00:00:00Z");
    let result = run_plan(
        &conn,
        &plan_take_webauthn_challenge("chal-1", "login", "2024-06-01T00:00:00Z"),
    );
    assert_eq!(result.status, atomic_status::OK);
    let payload = result.payload.as_ref().unwrap();
    assert_eq!(payload["user_id"], 9);
    assert_eq!(payload["state_json"], "{\"x\":1}");
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM webauthn_challenges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn take_webauthn_challenge_wrong_kind_does_not_delete() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    seed_webauthn_challenge(&conn, "chal-1", "login", "2099-01-01T00:00:00Z");
    let result = run_plan(
        &conn,
        &plan_take_webauthn_challenge("chal-1", "register", "2024-06-01T00:00:00Z"),
    );
    assert_eq!(result.status, atomic_status::EMPTY);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM webauthn_challenges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn take_webauthn_challenge_expired_deletes_and_returns_empty() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    seed_webauthn_challenge(&conn, "chal-1", "login", "2020-01-01T00:00:00Z");
    let result = run_plan(
        &conn,
        &plan_take_webauthn_challenge("chal-1", "login", "2024-06-01T00:00:00Z"),
    );
    assert_eq!(result.status, atomic_status::EMPTY);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM webauthn_challenges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn delete_user_removes_webauthn_and_oidc_rows() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let keep = seed_user(&conn, "owner", "active", "Keep");
    let doomed = seed_user(&conn, "owner", "active", "Go");
    conn.execute(
        "INSERT INTO webauthn_credentials (user_id, credential_id, passkey_json, created_at) \
             VALUES (?, 'cred-reuse', '{}', '2020-01-01T00:00:00Z')",
        [doomed],
    )
    .unwrap();
    conn.execute(
            "INSERT INTO webauthn_challenges (challenge_id, user_id, kind, state_json, expires_at, created_at) \
             VALUES ('chal-del', ?, 'login', '{}', '2099-01-01T00:00:00Z', '2020-01-01T00:00:00Z')",
            [doomed],
        )
        .unwrap();
    let nonce = ["n", "once"].concat();
    conn.execute(
            "INSERT INTO oidc_rp_states \
             (state_hash, provider_id, pkce_verifier, nonce, purpose, user_id, expires_at, created_at) \
             VALUES ('state-del', 'corp', 'v', ?, 'elevate', ?, '2099-01-01T00:00:00Z', '2020-01-01T00:00:00Z')",
            rusqlite::params![nonce, doomed],
        )
        .unwrap();
    let result = run_plan(&conn, &plan_delete_user(doomed));
    assert_eq!(result.status, atomic_status::OK);
    let creds: i64 = conn
        .query_row("SELECT COUNT(*) FROM webauthn_credentials", [], |r| {
            r.get(0)
        })
        .unwrap();
    let chals: i64 = conn
        .query_row("SELECT COUNT(*) FROM webauthn_challenges", [], |r| r.get(0))
        .unwrap();
    let states: i64 = conn
        .query_row("SELECT COUNT(*) FROM oidc_rp_states", [], |r| r.get(0))
        .unwrap();
    assert_eq!((creds, chals, states), (0, 0, 0));
    let _ = keep;
}

#[test]
fn delete_user_plan_atomic_ok_replay_then_not_found() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let _keep = seed_user(&conn, "owner", "active", "Keep");
    let doomed = seed_user(&conn, "owner", "active", "Go");
    let now = "2024-06-01T00:00:00Z";
    let req = test_req(DbAtomicParams::DeleteUser { user_id: doomed }, "del-1");
    let plan = plan_req(&req, now).unwrap();
    let first = run_plan(&conn, &plan);
    assert_eq!(first.status, atomic_status::OK);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM users WHERE id = ?", [doomed], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(n, 0);

    let second = run_plan(&conn, &plan);
    assert_eq!(second.status, atomic_status::OK);
    assert!(second.replayed);

    let again = plan_req(
        &test_req(DbAtomicParams::DeleteUser { user_id: doomed }, "del-2"),
        now,
    )
    .unwrap();
    let third = run_plan(&conn, &again);
    assert_eq!(third.status, atomic_status::NOT_FOUND);
}

#[test]
fn last_owner_delete_plan_atomic_keeps_the_row() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let owner = seed_user(&conn, "owner", "active", "Only");
    let now = "2024-06-01T00:00:00Z";
    let plan = plan_req(
        &test_req(DbAtomicParams::DeleteUser { user_id: owner }, "del-owner"),
        now,
    )
    .unwrap();
    let result = run_plan(&conn, &plan);
    assert_eq!(result.status, atomic_status::LAST_OWNER);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM users WHERE id = ?", [owner], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn redeem_plan_atomic_replays_identity_after_lost_response() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let (_user, identity, token) = seed_claim(&conn, Some("already-set"));
    let now = "2024-06-01T12:00:00Z";
    let req = test_req(
        DbAtomicParams::RedeemClaimTicket {
            token_hash: token,
            session_hash: "session-a".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            user_agent: None,
            device_type: None,
            client_label: None,
            new_password_hash: None,
            password_fingerprint: None,
        },
        "redeem-1",
    );
    let plan = plan_req(&req, now).unwrap();
    let first = run_plan(&conn, &plan);
    assert_eq!(first.status, atomic_status::OK);
    assert_eq!(first.payload.as_ref().unwrap()["id"], identity);
    let second = run_plan(&conn, &plan);
    assert_eq!(second.status, atomic_status::OK);
    assert!(second.replayed);
    assert_eq!(second.payload, first.payload);
    let sessions: i64 = conn
        .query_row("SELECT COUNT(*) FROM portal_sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, 1);
}

#[test]
fn take_oidc_receipt_replays_after_commit() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    seed_oidc_rp_state(&conn, "abc", "2099-01-01T00:00:00Z", Some(42));
    let now = "2024-06-01T00:00:00Z";
    let req = test_req(
        DbAtomicParams::TakeOidcRpState {
            state_hash: "abc".into(),
        },
        "op-take-1",
    );
    let plan = plan_req(&req, now).unwrap();
    let first = run_plan(&conn, &plan);
    assert_eq!(first.status, atomic_status::OK);
    assert!(!first.replayed);
    assert_eq!(first.payload.as_ref().unwrap()["pkce_verifier"], "verifier");
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM oidc_rp_states", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);

    let second = run_plan(&conn, &plan);
    assert_eq!(second.status, atomic_status::OK);
    assert!(second.replayed);
    assert_eq!(second.payload, first.payload);

    let conflict = plan_req(
        &test_req(
            DbAtomicParams::TakeOidcRpState {
                state_hash: "other".into(),
            },
            "op-take-1",
        ),
        now,
    )
    .unwrap();
    let lost = run_plan(&conn, &conflict);
    assert_eq!(lost.status, atomic_status::IDEMPOTENCY_CONFLICT);
}

/// Statement results for `plan` whose final receipt select returns
/// `final_row`.
fn results_for_plan(plan: &AtomicPlan, final_row: JsonValue) -> Vec<BatchStmtResult> {
    (0..plan.statements.len())
        .map(|i| BatchStmtResult {
            rows: if Some(i) == plan.receipt_select_index {
                vec![final_row.clone()]
            } else {
                Vec::new()
            },
        })
        .collect()
}

#[test]
fn valid_different_request_hash_is_idempotency_conflict() {
    let req = test_req(
        DbAtomicParams::TakeOidcRpState {
            state_hash: "abc".into(),
        },
        "op-conflict",
    );
    let plan = plan_req(&req, "2024-06-01T00:00:00Z").unwrap();
    let parsed = results_for_plan(
        &plan,
        json!({
            "operation_id": "op-conflict",
            "request_hash": "different-hash",
            "status": "ok",
            "created_at": "2024-06-01T00:00:00Z"
        }),
    );
    let result = interpret_atomic(&plan, &parsed);
    assert_eq!(result.status, atomic_status::IDEMPOTENCY_CONFLICT);
}

/// `JobKind::ALL` names every variant, so the claim plan's kind list
/// (derived from it) cannot miss one and fail its pending jobs as
/// `invalid_job`.
#[test]
fn job_kind_all_lists_every_variant() {
    use crate::models::JobKind;
    // Exhaustive on purpose: a new variant stops this from compiling
    // until it is added here, and the assertion fails until `ALL` has it.
    fn every(kind: JobKind) -> [JobKind; 30] {
        match kind {
            JobKind::Scan
            | JobKind::Acquire
            | JobKind::ListenSync
            | JobKind::IntegrationScan
            | JobKind::PluginCopy
            | JobKind::PluginScheduled
            | JobKind::DiscoverCandidates
            | JobKind::DiscoverFeed
            | JobKind::DiscoverRequestQueue
            | JobKind::IntakeDrain
            | JobKind::CatalogFill
            | JobKind::FollowCheck
            | JobKind::DiscoverEmbed
            | JobKind::CacheSweep
            | JobKind::SearchIndexRebuild
            | JobKind::LibraryIndexRebuild
            | JobKind::BranchRequest
            | JobKind::IngestBatch
            | JobKind::NotifySend
            | JobKind::ChapterAlign
            | JobKind::FileProbe
            | JobKind::FileFingerprint
            | JobKind::Transcribe
            | JobKind::EditionLookup
            | JobKind::PassageLookup
            | JobKind::PersonLookup
            | JobKind::PersonalSync
            | JobKind::ShowRefresh
            | JobKind::EditionMatch
            | JobKind::Invalid => [
                JobKind::Scan,
                JobKind::Acquire,
                JobKind::ListenSync,
                JobKind::IntegrationScan,
                JobKind::PluginCopy,
                JobKind::PluginScheduled,
                JobKind::DiscoverCandidates,
                JobKind::DiscoverFeed,
                JobKind::DiscoverRequestQueue,
                JobKind::IntakeDrain,
                JobKind::CatalogFill,
                JobKind::FollowCheck,
                JobKind::DiscoverEmbed,
                JobKind::CacheSweep,
                JobKind::SearchIndexRebuild,
                JobKind::LibraryIndexRebuild,
                JobKind::BranchRequest,
                JobKind::IngestBatch,
                JobKind::NotifySend,
                JobKind::ChapterAlign,
                JobKind::FileProbe,
                JobKind::FileFingerprint,
                JobKind::Transcribe,
                JobKind::EditionLookup,
                JobKind::PassageLookup,
                JobKind::PersonLookup,
                JobKind::PersonalSync,
                JobKind::ShowRefresh,
                JobKind::EditionMatch,
                JobKind::Invalid,
            ],
        }
    }
    for kind in every(JobKind::Scan) {
        assert!(
            JobKind::ALL.contains(&kind),
            "{kind:?} is missing from JobKind::ALL"
        );
        assert_eq!(JobKind::parse(kind.as_str()), Some(kind));
    }
}

#[test]
fn enqueue_keeps_forced_integration_scan_distinct() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    let normal = run_plan(
        &conn,
        &plan_enqueue_job(
            "integration_scan",
            r#"{"v":1,"integration_id":"echo"}"#,
            0,
            3,
            8,
            None,
            now,
        ),
    );
    assert_eq!(normal.status, atomic_status::OK);
    let forced = run_plan(
        &conn,
        &plan_enqueue_job(
            "integration_scan",
            r#"{"v":1,"integration_id":"echo","force":true}"#,
            0,
            3,
            8,
            None,
            "2024-06-01T00:00:01Z",
        ),
    );
    assert_eq!(forced.status, atomic_status::OK);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 2);
    let again = run_plan(
        &conn,
        &plan_enqueue_job(
            "integration_scan",
            r#"{"v":1,"integration_id":"echo","force":true}"#,
            0,
            3,
            8,
            None,
            "2024-06-01T00:00:02Z",
        ),
    );
    assert_eq!(again.status, atomic_status::DUPLICATE);
}

/// Every kind dedups under the ORM's `JobKind::dedup_key`, so two
/// Discover subjects (or two plugin schedules) get one job each instead of
/// folding into one shared `:unknown` key.
#[test]
fn enqueue_dedups_every_kind_by_its_own_payload() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let cases = [
        ("discover_candidates", r#"{"v":1,"subject":"operator"}"#),
        ("discover_candidates", r#"{"v":1,"subject":"user:2"}"#),
        ("discover_feed", r#"{"v":1,"subject":"operator"}"#),
        ("discover_feed", r#"{"v":1,"subject":"user:2"}"#),
        (
            "plugin_scheduled",
            r#"{"v":1,"plugin_instance_id":"a","cron":"0 * * * *"}"#,
        ),
        (
            "plugin_scheduled",
            r#"{"v":1,"plugin_instance_id":"b","cron":"0 * * * *"}"#,
        ),
        (
            "plugin_copy",
            r#"{"v":1,"plugin_id":"local","source_key":"x","dest_key":"y"}"#,
        ),
        ("listen_sync", r#"{"v":1}"#),
        ("integration_scan", r#"{"v":1,"integration_id":"echo"}"#),
        (
            "scan",
            r#"{"v":1,"account":"a1","plugin_instance_id":"i1"}"#,
        ),
    ];
    for (i, (kind, payload)) in cases.iter().enumerate() {
        let now = format!("2024-06-01T00:01:{:02}Z", 2 * i);
        let first = run_plan(
            &conn,
            &plan_enqueue_job(kind, payload, 0, 3, 32, None, &now),
        );
        assert_eq!(first.status, atomic_status::OK, "{kind} {payload}");
        let later = format!("2024-06-01T00:01:{:02}Z", 2 * i + 1);
        let again = run_plan(
            &conn,
            &plan_enqueue_job(kind, payload, 0, 3, 32, None, &later),
        );
        assert_eq!(again.status, atomic_status::DUPLICATE, "{kind} {payload}");
        let parsed: crate::models::JobPayload = serde_json::from_str(payload).unwrap();
        let job_kind = crate::models::JobKind::parse(kind).unwrap();
        let stored: String = conn
            .query_row(
                "SELECT dedup_key FROM jobs WHERE payload = ?1 AND kind = ?2",
                [payload, kind],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, job_kind.dedup_key(&parsed), "{kind} {payload}");
    }
    let unknown = run_plan(
        &conn,
        &plan_enqueue_job(
            "not_a_kind",
            r#"{"v":1}"#,
            0,
            3,
            32,
            None,
            "2024-06-01T00:02:00Z",
        ),
    );
    assert_eq!(unknown.status, atomic_status::OK);
    let key: String = conn
        .query_row(
            "SELECT dedup_key FROM jobs WHERE kind = 'not_a_kind'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(key, "not_a_kind:unknown");
}

/// The SQL dedup key of an acquire matches `JobKind::dedup_key`: a
/// forced or PDF-only acquire is not absorbed by a plain one, and each
/// payload's plan key is the ORM's.
#[test]
fn enqueue_keeps_forced_and_pdf_acquires_distinct() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let payloads = [
        r#"{"v":1,"account":"a1","title":"B0X"}"#,
        r#"{"v":1,"account":"a1","title":"B0X","force":true}"#,
        r#"{"v":1,"account":"a1","title":"B0X","pdf_only":true}"#,
        r#"{"v":1,"account":"a1","title":"B0X","force":true,"pdf_only":true}"#,
    ];
    for (i, payload) in payloads.iter().enumerate() {
        let now = format!("2024-06-01T00:00:{:02}Z", 2 * i);
        let first = run_plan(
            &conn,
            &plan_enqueue_job("acquire", payload, 0, 3, 8, None, &now),
        );
        assert_eq!(first.status, atomic_status::OK, "{payload}");
        let later = format!("2024-06-01T00:00:{:02}Z", 2 * i + 1);
        let again = run_plan(
            &conn,
            &plan_enqueue_job("acquire", payload, 0, 3, 8, None, &later),
        );
        assert_eq!(again.status, atomic_status::DUPLICATE, "{payload}");
        let parsed: crate::models::JobPayload = serde_json::from_str(payload).unwrap();
        let stored: String = conn
            .query_row(
                "SELECT dedup_key FROM jobs WHERE payload = ?1",
                [payload],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stored,
            crate::models::JobKind::Acquire.dedup_key(&parsed),
            "{payload}"
        );
    }
}

fn confirm_totp_params(user_id: i64) -> DbAtomicParams {
    DbAtomicParams::ConfirmTotpEnrollment {
        user_id,
        format: "sealed-v2".into(),
        ciphertext: "b64:AA==".into(),
        cipher_algorithm: Some("xchacha20poly1305".into()),
        cipher_nonce: Some("b64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
        kdf_algorithm: None,
        kdf_salt: None,
        kdf_m_cost: None,
        kdf_t_cost: None,
        kdf_p_cost: None,
        created_at: "2024-06-01T00:00:00Z".into(),
    }
}

#[test]
fn totp_optional_blob_and_int_binds_are_typed_nulls() {
    let req = test_req(confirm_totp_params(7), "totp-typed-null");
    let compiled =
        compile_named_request(&req.operation_id, &req.operation, "2024-06-01T00:00:00Z").unwrap();
    let insert = compiled
        .request
        .statements
        .iter()
        .find(|s| s.sql.contains("INSERT INTO encrypted_secrets"))
        .expect("totp plan inserts encrypted_secrets");
    assert_eq!(insert.parameters[4], DbValue::Null(DbType::Bytes));
    assert_eq!(insert.parameters[5], DbValue::Null(DbType::Int64));
    assert_eq!(insert.parameters[6], DbValue::Null(DbType::Int64));
    assert_eq!(insert.parameters[7], DbValue::Null(DbType::Int64));
    assert!(matches!(&insert.parameters[2], DbValue::Bytes(_)));
    assert!(matches!(&insert.parameters[9], DbValue::Bytes(_)));
    assert!(
        insert.sql.contains('?') && !insert.sql.contains('$'),
        "host compiler must emit canonical SQL, not $n:\n{}",
        insert.sql
    );
    assert_host_plan_typechecks(&compiled);
}

#[test]
fn text_binds_keep_decodable_b64_prefix_as_text() {
    let req = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-b64-text".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "b64:YWJj".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-b64-text",
    );
    let compiled =
        compile_named_request(&req.operation_id, &req.operation, "2024-06-01T00:00:00Z").unwrap();
    let insert = compiled
        .request
        .statements
        .iter()
        .find(|s| s.sql.contains("INSERT INTO domain_events"))
        .expect("publish plan inserts domain_events");
    assert!(
        insert
            .parameters
            .iter()
            .any(|p| *p == DbValue::Text("b64:YWJj".into())),
        "TEXT dedup_key must stay text even with a decodable b64: prefix: {:?}",
        insert.parameters
    );
    assert!(
        !insert
            .parameters
            .iter()
            .any(|p| matches!(p, DbValue::Bytes(b) if b == b"abc")),
        "TEXT dedup_key must not be inferred as bytes: {:?}",
        insert.parameters
    );
    assert_host_plan_typechecks(&compiled);
}

fn seed_totp_secret(conn: &Connection, user_id: i64, name: &str) {
    conn.execute(
        "INSERT INTO encrypted_secrets (\
                kind, provider, account_type, account_id, name, format, ciphertext, \
                created_at, updated_at\
             ) VALUES ('totp', 'local', 'user', ?, ?, 'sealed-v2', x'00', \
                '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z')",
        rusqlite::params![user_id.to_string(), name],
    )
    .unwrap();
}

fn totp_names(conn: &Connection, user_id: i64) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM encrypted_secrets \
                 WHERE kind = 'totp' AND account_id = ? ORDER BY name",
        )
        .unwrap();
    stmt.query_map([user_id.to_string()], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn totp_enabled(conn: &Connection, user_id: i64) -> i64 {
    conn.query_row(
        "SELECT totp_enabled FROM users WHERE id = ?",
        [user_id],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn confirm_totp_missing_user_skips_secret_writes() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let other = seed_user(&conn, "member", "active", "Keep");
    seed_totp_secret(&conn, other, "pending");
    seed_totp_secret(&conn, 999, "pending");
    let req = test_req(confirm_totp_params(999), "totp-missing");
    let result = run_plan(&conn, &plan_req(&req, "2024-06-01T00:00:00Z").unwrap());
    assert_eq!(result.status, atomic_status::NOT_FOUND);
    assert_eq!(totp_names(&conn, 999), vec!["pending".to_string()]);
    assert_eq!(totp_names(&conn, other), vec!["pending".to_string()]);
}

#[test]
fn confirm_totp_then_disable_round_trip_and_replay() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let user = seed_user(&conn, "member", "active", "Totp");
    seed_totp_secret(&conn, user, "pending");
    let now = "2024-06-01T00:00:00Z";
    let req = test_req(confirm_totp_params(user), "totp-confirm");
    let plan = plan_req(&req, now).unwrap();
    let first = run_plan(&conn, &plan);
    assert_eq!(first.status, atomic_status::OK);
    assert_eq!(totp_names(&conn, user), vec!["primary".to_string()]);
    assert_eq!(totp_enabled(&conn, user), 1);

    let replay = run_plan(&conn, &plan);
    assert_eq!(replay.status, atomic_status::OK);
    assert!(replay.replayed);
    assert_eq!(totp_names(&conn, user), vec!["primary".to_string()]);
    assert_eq!(totp_enabled(&conn, user), 1);

    let disable_req = test_req(
        DbAtomicParams::DisableUserTotp { user_id: user },
        "totp-disable",
    );
    let disable_plan = plan_req(&disable_req, now).unwrap();
    let disabled = run_plan(&conn, &disable_plan);
    assert_eq!(disabled.status, atomic_status::OK);
    assert!(totp_names(&conn, user).is_empty());
    assert_eq!(totp_enabled(&conn, user), 0);

    let disable_replay = run_plan(&conn, &disable_plan);
    assert_eq!(disable_replay.status, atomic_status::OK);
    assert!(disable_replay.replayed);
    assert!(totp_names(&conn, user).is_empty());
    assert_eq!(totp_enabled(&conn, user), 0);
}

#[test]
fn disable_totp_missing_user_skips_writes() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let other = seed_user(&conn, "member", "active", "Keep");
    seed_totp_secret(&conn, other, "primary");
    conn.execute("UPDATE users SET totp_enabled = 1 WHERE id = ?", [other])
        .unwrap();
    let req = test_req(
        DbAtomicParams::DisableUserTotp { user_id: 999 },
        "totp-disable-missing",
    );
    let result = run_plan(&conn, &plan_req(&req, "2024-06-01T00:00:00Z").unwrap());
    assert_eq!(result.status, atomic_status::NOT_FOUND);
    assert_eq!(totp_names(&conn, other), vec!["primary".to_string()]);
    assert_eq!(totp_enabled(&conn, other), 1);
}

#[test]
fn publish_dispatch_claim_event_delivery_round_trip() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    let publish = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-1".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct".into(),
            source: "audible".into(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:u1".into(),
            payload: r#"{"editionId":"u1"}"#.into(),
            ordering_key: "u1".into(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-pub",
    );
    let created = run_plan(&conn, &plan_req(&publish, now).unwrap());
    assert_eq!(created.status, atomic_status::OK);
    let ordering: String = conn
        .query_row(
            "SELECT ordering_key FROM domain_events WHERE id = 'evt-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ordering, "u1");
    let source: String = conn
        .query_row(
            "SELECT source FROM domain_events WHERE id = 'evt-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(source, "audible");
    let wake_pending: i64 = conn
        .query_row(
            "SELECT wake_pending FROM domain_events WHERE id = 'evt-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(wake_pending, 1);
    let dup = run_plan(&conn, &plan_req(&publish, now).unwrap());
    assert_eq!(dup.status, atomic_status::OK);
    assert!(dup.replayed);

    let dispatch = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-1".into(),
            subscribers_json: r#"[{"pluginId":"echo"}]"#.into(),
            mark_dispatched: true,
        },
        "evt-disp",
    );
    let dispatched = run_plan(&conn, &plan_req(&dispatch, now).unwrap());
    assert_eq!(dispatched.status, atomic_status::OK);

    let claim = test_req(
        DbAtomicParams::ClaimNextEventDelivery {
            owner: "worker-1".into(),
            lease_secs: 60,
            plugin_ids_json: r#"["echo"]"#.into(),
            max_in_flight: 1,
        },
        "evt-claim",
    );
    let claimed = run_plan(&conn, &plan_req(&claim, now).unwrap());
    assert_eq!(claimed.status, atomic_status::OK);
    let payload = claimed.payload.expect("claim payload");
    assert_eq!(
        payload,
        serde_json::json!({
            "delivery_id": "evt-1:echo",
            "owner": "worker-1",
            "generation": 1,
        }),
        "the receipt carries the fence only"
    );

    let empty = test_req(
        DbAtomicParams::ClaimNextEventDelivery {
            owner: "worker-empty".into(),
            lease_secs: 60,
            plugin_ids_json: "[]".into(),
            max_in_flight: 1,
        },
        "evt-claim-empty",
    );
    let skipped = run_plan(&conn, &plan_req(&empty, now).unwrap());
    assert_eq!(skipped.status, atomic_status::EMPTY);
}

#[test]
fn publish_domain_event_namespaces_dedup_by_account_and_source() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    let a = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-ns-a".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct-a".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:ns".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-ns-a",
    );
    assert_eq!(
        run_plan(&conn, &plan_req(&a, now).unwrap()).status,
        atomic_status::OK
    );
    let b = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-ns-b".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct-b".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:ns".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-ns-b",
    );
    assert_eq!(
        run_plan(&conn, &plan_req(&b, now).unwrap()).status,
        atomic_status::OK
    );
    let c = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-ns-src".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct-a".into(),
            source: "audible".into(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:ns".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-ns-src",
    );
    assert_eq!(
        run_plan(&conn, &plan_req(&c, now).unwrap()).status,
        atomic_status::OK
    );
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM domain_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 3);
    let dup = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-ns-dup".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct-a".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:ns".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-ns-dup",
    );
    assert_eq!(
        run_plan(&conn, &plan_req(&dup, now).unwrap()).status,
        atomic_status::DUPLICATE
    );
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM domain_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn dispatch_late_join_second_plugin_does_not_idempotency_conflict() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    let publish = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: "evt-late".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:late".into(),
            payload: r#"{"editionId":"late"}"#.into(),
            ordering_key: "late".into(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-late-pub",
    );
    assert_eq!(
        run_plan(&conn, &plan_req(&publish, now).unwrap()).status,
        atomic_status::OK
    );

    let first = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-late".into(),
            subscribers_json: r#"[{"pluginId":"echo"}]"#.into(),
            mark_dispatched: false,
        },
        "reconcile-evt-late-echo",
    );
    let a = run_plan(&conn, &plan_req(&first, now).unwrap());
    assert_eq!(a.status, atomic_status::OK);
    assert_ne!(a.status, atomic_status::IDEMPOTENCY_CONFLICT);

    let second = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-late".into(),
            subscribers_json: r#"[{"pluginId":"audiobookshelf"}]"#.into(),
            mark_dispatched: true,
        },
        "reconcile-evt-late-audiobookshelf",
    );
    let ab = run_plan(&conn, &plan_req(&second, now).unwrap());
    assert_eq!(ab.status, atomic_status::OK);
    assert_ne!(ab.status, atomic_status::IDEMPOTENCY_CONFLICT);
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM event_deliveries WHERE event_id = 'evt-late'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
    let plugins: Vec<String> = {
        let mut stmt = conn
                .prepare("SELECT plugin_id FROM event_deliveries WHERE event_id = 'evt-late' ORDER BY plugin_id")
                .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(
        plugins,
        vec!["audiobookshelf".to_string(), "echo".to_string()]
    );
}

#[test]
fn claim_respects_per_plugin_in_flight_cap() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    for (id, key) in [("evt-cap-a", "ka"), ("evt-cap-b", "kb")] {
        let publish = test_req(
            DbAtomicParams::PublishDomainEvent {
                id: id.into(),
                event_type: "book_acquired".into(),
                schema_version: 1,
                account_id: "acct".into(),
                source: String::new(),
                correlation_id: String::new(),
                causation_id: String::new(),
                dedup_key: format!("book_acquired:{key}"),
                payload: "{}".into(),
                ordering_key: key.into(),
                queue_name: String::new(),
                content_type: String::new(),
                deliver_after: String::new(),
            },
            &format!("{id}-pub"),
        );
        assert_eq!(
            run_plan(&conn, &plan_req(&publish, now).unwrap()).status,
            atomic_status::OK
        );
        let dispatch = test_req(
            DbAtomicParams::DispatchEventDeliveries {
                event_id: id.into(),
                subscribers_json: r#"[{"pluginId":"echo"}]"#.into(),
                mark_dispatched: true,
            },
            &format!("dispatch-{id}-echo"),
        );
        assert_eq!(
            run_plan(&conn, &plan_req(&dispatch, now).unwrap()).status,
            atomic_status::OK
        );
    }
    let first = test_req(
        DbAtomicParams::ClaimNextEventDelivery {
            owner: "cap-w1".into(),
            lease_secs: 60,
            plugin_ids_json: r#"["echo"]"#.into(),
            max_in_flight: 1,
        },
        "evt-cap-claim-1",
    );
    let claimed = run_plan(&conn, &plan_req(&first, now).unwrap());
    assert_eq!(claimed.status, atomic_status::OK);
    let second = test_req(
        DbAtomicParams::ClaimNextEventDelivery {
            owner: "cap-w2".into(),
            lease_secs: 60,
            plugin_ids_json: r#"["echo"]"#.into(),
            max_in_flight: 1,
        },
        "evt-cap-claim-2",
    );
    let blocked = run_plan(&conn, &plan_req(&second, now).unwrap());
    assert_eq!(blocked.status, atomic_status::EMPTY);
}

/// One `SetAcquireStatus` request of edition `ed1` by holding
/// `h-{book}`; `step` keeps each request's operation id distinct.
fn edition_status_req(step: u32, book: &str, status: &str, key: Option<&str>) -> NamedReq {
    test_req(
        DbAtomicParams::SetAcquireStatus {
            holding_id: format!("h-{book}"),
            edition_id: "ed1".into(),
            status: status.into(),
            storage_key: key.map(str::to_string),
            error_message: None,
            event_id: String::new(),
            event_type: String::new(),
            schema_version: 1,
            event_account_id: String::new(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: String::new(),
            payload: String::new(),
            ordering_key: String::new(),
            deliver_after: String::new(),
            guard: AcquireWriteGuard::Plain,
        },
        &format!("acq-{step}"),
    )
}

/// The `(status, storage_key, holding_id)` of edition `ed1`.
fn edition_row(conn: &Connection) -> (String, Option<String>, String) {
    conn.query_row(
        "SELECT status, storage_key, holding_id FROM edition_acquisitions WHERE edition_id = 'ed1'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .unwrap()
}

#[test]
fn set_acquire_status_keeps_an_edition_another_title_acquired() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    for sql in [
            "INSERT INTO accounts (plugin_key, account_id, marketplace, source, created_at, updated_at) \
             VALUES ('audible', 'user-1', 'us', 'audible', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO works (id, kind, title, created_at, updated_at) \
             VALUES ('w1', 'book', 'T', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO expressions (id, work_id, kind, abridgement, created_at, updated_at) \
             VALUES ('x1', 'w1', 'narration', 'unknown', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO editions (id, expression_id, media_kind, title, created_at, updated_at) \
             VALUES ('ed1', 'x1', 'audio', 'T', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO store_listings (id, plugin_key, marketplace, product_id, edition_id, title, observed_at, created_at, updated_at) \
             VALUES ('l1', 'audible', 'us', 'B00X', 'ed1', 'T', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO store_listings (id, plugin_key, marketplace, product_id, edition_id, title, observed_at, created_at, updated_at) \
             VALUES ('l2', 'audible', 'uk', 'B00Y', 'ed1', 'T', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO holdings (id, listing_id, holder, holder_kind, plugin_key, account_id, entitlement, created_at, updated_at) \
             VALUES ('h-b1', 'l1', 'audible/user-1', 'account', 'audible', 'user-1', 'purchase', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO holdings (id, listing_id, holder, holder_kind, plugin_key, account_id, entitlement, created_at, updated_at) \
             VALUES ('h-b2', 'l2', 'audible/user-1', 'account', 'audible', 'user-1', 'purchase', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
        ] {
            conn.execute(sql, []).unwrap();
        }
    let step = std::cell::Cell::new(0u32);
    let run_as = |book: &str, status: &str, key: Option<&str>, outcome: &str| {
        step.set(step.get() + 1);
        let req = edition_status_req(step.get(), book, status, key);
        assert_eq!(
            run_plan(&conn, &plan_req(&req, now).unwrap()).status,
            outcome
        );
    };
    let run = |book: &str, status: &str, key: Option<&str>| {
        run_as(book, status, key, atomic_status::OK);
    };

    run("b1", "acquired", Some("a.m4b"));
    assert_eq!(
        edition_row(&conn),
        ("acquired".into(), Some("a.m4b".into()), "h-b1".into())
    );
    // A sibling title's writes never change the acquired edition, not
    // even when it shares the copy.
    run("b2", "error", None);
    run("b2", "queued", None);
    run("b2", "acquired", Some("a.m4b"));
    assert_eq!(
        edition_row(&conn),
        ("acquired".into(), Some("a.m4b".into()), "h-b1".into())
    );
    // The title that acquired it can.
    run("b1", "not_acquired", None);
    assert_eq!(
        edition_row(&conn),
        ("not_acquired".into(), None, "h-b1".into())
    );
    run("b2", "acquired", Some("b.m4b"));
    assert_eq!(
        edition_row(&conn),
        ("acquired".into(), Some("b.m4b".into()), "h-b2".into())
    );
    // Once that holding is gone, a sibling's write applies.
    conn.execute("DELETE FROM holdings WHERE id = 'h-b2'", [])
        .unwrap();
    run("b1", "queued", None);
    assert_eq!(edition_row(&conn), ("queued".into(), None, "h-b1".into()));
    // A write naming a holding that no longer exists (read before a
    // revoke or rescan removed it) changes nothing and is not found.
    conn.execute("DELETE FROM holdings WHERE id = 'h-b1'", [])
        .unwrap();
    run_as("b1", "acquired", Some("c.m4b"), atomic_status::NOT_FOUND);
    assert_eq!(edition_row(&conn), ("queued".into(), None, "h-b1".into()));
    conn.execute("DELETE FROM edition_acquisitions", [])
        .unwrap();
    run_as("b1", "acquired", Some("c.m4b"), atomic_status::NOT_FOUND);
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM edition_acquisitions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn set_acquire_status_publishes_outbox_in_same_batch() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    for sql in [
            "INSERT INTO accounts (plugin_key, account_id, marketplace, source, created_at, updated_at) \
             VALUES ('audible', 'user-1', 'us', 'audible', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO works (id, kind, title, created_at, updated_at) \
             VALUES ('w1', 'book', 'T', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO expressions (id, work_id, kind, abridgement, created_at, updated_at) \
             VALUES ('x1', 'w1', 'narration', 'unknown', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO editions (id, expression_id, media_kind, title, created_at, updated_at) \
             VALUES ('ed1', 'x1', 'audio', 'T', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO store_listings (id, plugin_key, marketplace, product_id, edition_id, title, observed_at, created_at, updated_at) \
             VALUES ('l1', 'audible', 'us', 'B00X', 'ed1', 'T', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
            "INSERT INTO holdings (id, listing_id, holder, holder_kind, plugin_key, account_id, entitlement, created_at, updated_at) \
             VALUES ('h1', 'l1', 'audible/user-1', 'account', 'audible', 'user-1', 'purchase', '2024-06-01T00:00:00Z', '2024-06-01T00:00:00Z')",
        ] {
            conn.execute(sql, []).unwrap();
        }
    let acquire = |holding: &str, event_id: &str, step: &str| {
        test_req(
            DbAtomicParams::SetAcquireStatus {
                holding_id: holding.into(),
                edition_id: "ed1".into(),
                status: "acquired".into(),
                storage_key: Some("Author/T/book.m4b".into()),
                error_message: None,
                event_id: event_id.into(),
                event_type: "book_acquired".into(),
                schema_version: 1,
                event_account_id: "user-1".into(),
                source: "audible".into(),
                correlation_id: holding.into(),
                causation_id: String::new(),
                dedup_key: format!("book_acquired:{holding}"),
                payload: format!(r#"{{"editionId":"{holding}"}}"#),
                ordering_key: holding.into(),
                deliver_after: String::new(),
                guard: AcquireWriteGuard::Plain,
            },
            step,
        )
    };
    let result = run_plan(
        &conn,
        &plan_req(&acquire("h1", "evt-acq", "acq-1"), now).unwrap(),
    );
    assert_eq!(result.status, atomic_status::OK);
    // The edition and the event, in one batch.
    assert_eq!(
        edition_row(&conn),
        (
            "acquired".into(),
            Some("Author/T/book.m4b".into()),
            "h1".into()
        )
    );
    let ordering: String = conn
        .query_row(
            "SELECT ordering_key FROM domain_events WHERE id = 'evt-acq'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ordering, "h1");

    // A holding that does not hold the edition writes nothing.
    let not_found = run_plan(
        &conn,
        &plan_req(&acquire("missing", "evt-missing", "acq-missing"), now).unwrap(),
    );
    assert_eq!(not_found.status, atomic_status::NOT_FOUND);
    let events: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM domain_events WHERE id = 'evt-missing'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 0);
}

#[test]
fn publish_domain_event_mints_empty_id_and_rejects_oversized_payload() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    let publish = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: String::new(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:mint".into(),
            payload: r#"{"editionId":"mint"}"#.into(),
            ordering_key: "mint".into(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-mint",
    );
    let created = run_plan(&conn, &plan_req(&publish, now).unwrap());
    assert_eq!(created.status, atomic_status::OK);
    let id: String = conn
        .query_row("SELECT id FROM domain_events", [], |r| r.get(0))
        .unwrap();
    assert!(!id.is_empty(), "empty event id must be minted");
    let payload_id = created
        .payload
        .as_ref()
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    assert_eq!(payload_id, id);

    let huge = test_req(
        DbAtomicParams::PublishDomainEvent {
            id: String::new(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "book_acquired:huge".into(),
            payload: "x".repeat(65_537),
            ordering_key: "huge".into(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        "evt-huge",
    );
    let err = match plan_req(&huge, now) {
        Ok(_) => panic!("oversized payload must fail"),
        Err(err) => err,
    };
    assert!(
        err.to_string().contains("exceeds"),
        "unexpected error: {err}"
    );
}

fn seed_domain_event(conn: &Connection, id: &str, now: &str) {
    conn.execute(
        "INSERT INTO domain_events (\
                id, event_type, schema_version, occurred_at, account_id, source, correlation_id, \
                causation_id, dedup_key, payload, ordering_key, dispatch_state, created_at, \
                wake_pending\
             ) VALUES (?, 'book_acquired', 1, ?, 'acct', '', '', '', ?, '{}', ?, 'pending', ?, 0)",
        rusqlite::params![id, now, format!("book_acquired:{id}"), id, now],
    )
    .unwrap();
}

fn seed_pending_delivery(conn: &Connection, event_id: &str, plugin_id: &str, now: &str) {
    let id = format!("{event_id}:{plugin_id}");
    conn.execute(
        "INSERT INTO event_deliveries (\
                id, event_id, plugin_id, idempotency_key, state, attempt_count, max_attempts, \
                lease_owner, lease_expires_at, lease_generation, run_after, invocation_sequence, \
                resume_pending, checkpoint_json, checkpoint_schema_version, ordering_key, \
                outcome, error_message, created_at, updated_at, cancel_requested, resource_class, \
                wake_event_type, wake_filter_json, wake_grants_json\
             ) VALUES (?, ?, ?, ?, 'pending', 0, 8, NULL, NULL, 0, ?, 0, 0, NULL, 0, '', \
                NULL, NULL, ?, ?, 0, 'network', '', '', '')",
        rusqlite::params![id, event_id, plugin_id, id, now, now, now],
    )
    .unwrap();
}

fn run_compiled(conn: &Connection, compiled: &crate::sql_plan::CompiledAtomic) -> DbAtomicResult {
    let plan = AtomicPlan {
        locks: Vec::new(),
        statements: compiled
            .request
            .statements
            .iter()
            .map(|s| SqlStmt {
                sql: s.sql.clone(),
                binds: s.parameters.clone(),
                kind: s.kind,
                max_rows: s.max_rows,
            })
            .collect(),
        outcome_index: compiled.selection.outcome_index as usize,
        payload_index: compiled.selection.payload_index.map(|i| i as usize),
        consume_once: None,
        receipt_select_index: compiled.selection.receipt_select_index.map(|i| i as usize),
        prior_receipt_index: compiled.selection.prior_receipt_index.map(|i| i as usize),
        expected_hash: Some(compiled.expected_hash.clone()),
    };
    run_plan(conn, &plan)
}

#[test]
fn claim_cas_same_owner_already_running_is_empty() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    seed_domain_event(&conn, "evt-cas", now);
    let id = "evt-cas:echo";
    conn.execute(
        "INSERT INTO event_deliveries (\
                id, event_id, plugin_id, idempotency_key, state, attempt_count, max_attempts, \
                lease_owner, lease_expires_at, lease_generation, run_after, invocation_sequence, \
                resume_pending, checkpoint_json, checkpoint_schema_version, ordering_key, \
                outcome, error_message, created_at, updated_at, cancel_requested, resource_class, \
                wake_event_type, wake_filter_json, wake_grants_json\
             ) VALUES (?, 'evt-cas', 'echo', ?, 'running', 1, 8, 'same-owner', ?, 1, ?, 0, 0, \
                NULL, 0, '', NULL, NULL, ?, '2024-05-01T00:00:00Z', 0, 'network', '', '', '')",
        rusqlite::params![id, id, "2099-01-01T00:00:00Z", now, now],
    )
    .unwrap();
    let compiled = compile_claim_event_delivery(
        "cas-fresh-op",
        id,
        "same-owner",
        60,
        "echo",
        "network",
        1,
        now,
    )
    .unwrap();
    let result = run_compiled(&conn, &compiled);
    assert_eq!(result.status, atomic_status::EMPTY);
}

#[test]
fn claim_hash_includes_lease_and_conflicts_on_change() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    seed_domain_event(&conn, "evt-hash", now);
    seed_pending_delivery(&conn, "evt-hash", "echo", now);
    let id = "evt-hash:echo";
    let first = compile_claim_event_delivery(
        "claim-lease-op",
        id,
        "owner-h",
        60,
        "echo",
        "network",
        1,
        now,
    )
    .unwrap();
    let claimed = run_compiled(&conn, &first);
    assert_eq!(claimed.status, atomic_status::OK);
    let replay_changed = compile_claim_event_delivery(
        "claim-lease-op",
        id,
        "owner-h",
        120,
        "echo",
        "network",
        1,
        now,
    )
    .unwrap();
    let conflict = run_compiled(&conn, &replay_changed);
    assert_eq!(conflict.status, atomic_status::IDEMPOTENCY_CONFLICT);
}

#[test]
fn dispatch_created_is_per_plan_delta() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    seed_domain_event(&conn, "evt-delta", now);
    let two_first = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-two".into(),
            subscribers_json: r#"[{"pluginId":"echo"},{"pluginId":"audiobookshelf"}]"#.into(),
            mark_dispatched: true,
        },
        "disp-two-first",
    );
    seed_domain_event(&conn, "evt-two", now);
    let both_first = run_plan(&conn, &plan_req(&two_first, now).unwrap());
    assert_eq!(both_first.status, atomic_status::OK);
    assert_eq!(both_first.payload.as_ref().unwrap()["created"], 2);

    let one = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-delta".into(),
            subscribers_json: r#"[{"pluginId":"echo"}]"#.into(),
            mark_dispatched: false,
        },
        "disp-one",
    );
    let first = run_plan(&conn, &plan_req(&one, now).unwrap());
    assert_eq!(first.status, atomic_status::OK);
    assert_eq!(first.payload.as_ref().unwrap()["created"], 1);

    let replay_same = run_plan(&conn, &plan_req(&one, now).unwrap());
    assert!(replay_same.replayed);
    assert_eq!(replay_same.payload.as_ref().unwrap()["created"], 1);

    let later = "2024-06-01T00:00:01Z";
    let one_again = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-delta".into(),
            subscribers_json: r#"[{"pluginId":"echo"}]"#.into(),
            mark_dispatched: false,
        },
        "disp-one-replay",
    );
    let second = run_plan(&conn, &plan_req(&one_again, later).unwrap());
    assert_eq!(second.status, atomic_status::OK);
    assert!(!second.replayed);
    assert_eq!(
        second.payload.as_ref().unwrap()["created"],
        0,
        "INSERT OR IGNORE of an existing subscriber is a zero delta"
    );

    let two = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-delta".into(),
            subscribers_json: r#"[{"pluginId":"echo"},{"pluginId":"audiobookshelf"}]"#.into(),
            mark_dispatched: true,
        },
        "disp-two",
    );
    let both = run_plan(&conn, &plan_req(&two, later).unwrap());
    assert_eq!(both.status, atomic_status::OK);
    assert_eq!(
        both.payload.as_ref().unwrap()["created"],
        1,
        "only the new subscriber counts on this page"
    );
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM event_deliveries WHERE event_id = 'evt-delta'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
    let state: String = conn
        .query_row(
            "SELECT dispatch_state FROM domain_events WHERE id = 'evt-delta'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "dispatched");
}

#[test]
fn dispatch_intermediate_page_leaves_parent_pending() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    seed_domain_event(&conn, "evt-page", now);
    let first_page = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-page".into(),
            subscribers_json: r#"[{"pluginId":"echo"}]"#.into(),
            mark_dispatched: false,
        },
        "page-0",
    );
    let a = run_plan(&conn, &plan_req(&first_page, now).unwrap());
    assert_eq!(a.status, atomic_status::OK);
    let state: String = conn
        .query_row(
            "SELECT dispatch_state FROM domain_events WHERE id = 'evt-page'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "pending");
    let last_page = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-page".into(),
            subscribers_json: r#"[{"pluginId":"audiobookshelf"}]"#.into(),
            mark_dispatched: true,
        },
        "page-1",
    );
    let b = run_plan(&conn, &plan_req(&last_page, now).unwrap());
    assert_eq!(b.status, atomic_status::OK);
    assert_eq!(b.payload.as_ref().unwrap()["created"], 1);
    let state: String = conn
        .query_row(
            "SELECT dispatch_state FROM domain_events WHERE id = 'evt-page'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "dispatched");
}

#[test]
fn dispatch_twenty_five_subscribers_inserts_every_row() {
    let conn = Connection::open_in_memory().unwrap();
    migrate(&conn);
    let now = "2024-06-01T00:00:00Z";
    seed_domain_event(&conn, "evt-25", now);
    let subs: Vec<serde_json::Value> = (0..25)
        .map(|i| json!({ "pluginId": format!("plugin-{i:02}") }))
        .collect();
    let req = test_req(
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-25".into(),
            subscribers_json: serde_json::to_string(&subs).unwrap(),
            mark_dispatched: true,
        },
        "disp-25",
    );
    let result = run_plan(&conn, &plan_req(&req, now).unwrap());
    assert_eq!(result.status, atomic_status::OK);
    assert_eq!(result.payload.as_ref().unwrap()["created"], 25);
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM event_deliveries WHERE event_id = 'evt-25'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 25);
    let state: String = conn
        .query_row(
            "SELECT dispatch_state FROM domain_events WHERE id = 'evt-25'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "dispatched");
}

/// One sample per [`DbAtomicParams`] variant (distinct `operationKind`s).
fn every_named_op() -> Vec<DbAtomicParams> {
    let samples = vec![
        DbAtomicParams::DeleteUser { user_id: 1 },
        DbAtomicParams::SetUserStatus {
            user_id: 1,
            status: "disabled".into(),
        },
        DbAtomicParams::SetUserPasswordHash {
            user_id: 1,
            password_hash: Some("h".into()),
        },
        DbAtomicParams::SetUserRole {
            user_id: 1,
            role: "member".into(),
        },
        DbAtomicParams::RedeemClaimTicket {
            token_hash: "tok".into(),
            session_hash: "sess".into(),
            expires_at: "2024-06-02T00:00:00Z".into(),
            user_agent: Some("ua".into()),
            device_type: None,
            client_label: None,
            new_password_hash: Some("argon2".into()),
            password_fingerprint: Some("fp".into()),
        },
        DbAtomicParams::TakeOidcRpState {
            state_hash: "state".into(),
        },
        DbAtomicParams::TakeWebauthnChallenge {
            challenge_id: "chal".into(),
            kind: "authentication".into(),
        },
        DbAtomicParams::EnqueueJob {
            kind: "scan".into(),
            payload_json: r#"{"v":1,"account":"a"}"#.into(),
            priority: 0,
            max_attempts: 3,
            max_pending: 10,
            run_after: None,
        },
        DbAtomicParams::ReserveJobTemp {
            job_id: "job-1".into(),
            path: "/tmp/job-1".into(),
            reserved_bytes: 1,
            quota_bytes: 10,
        },
        confirm_totp_params(1),
        DbAtomicParams::DisableUserTotp { user_id: 1 },
        DbAtomicParams::PublishDomainEvent {
            id: "evt-1".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            account_id: "acct".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "dedup".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            queue_name: String::new(),
            content_type: String::new(),
            deliver_after: String::new(),
        },
        DbAtomicParams::SetAcquireStatus {
            holding_id: "holding-1".into(),
            edition_id: "edition-1".into(),
            status: "done".into(),
            storage_key: Some("key".into()),
            error_message: None,
            event_id: "evt-2".into(),
            event_type: "book_acquired".into(),
            schema_version: 1,
            event_account_id: "acct".into(),
            source: String::new(),
            correlation_id: String::new(),
            causation_id: String::new(),
            dedup_key: "dedup-2".into(),
            payload: "{}".into(),
            ordering_key: String::new(),
            deliver_after: String::new(),
            guard: AcquireWriteGuard::Plain,
        },
        DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt-1".into(),
            subscribers_json: r#"[{"pluginId":"echo"}]"#.into(),
            mark_dispatched: true,
        },
        DbAtomicParams::ClaimNextEventDelivery {
            owner: "worker-1".into(),
            lease_secs: 60,
            plugin_ids_json: r#"["echo"]"#.into(),
            max_in_flight: 1,
        },
    ];
    let kinds: std::collections::BTreeSet<_> = samples.iter().map(operation_kind).collect();
    assert_eq!(kinds.len(), samples.len(), "one sample per named op");
    samples
}

/// The plugin host's `RpcAtomicBackend::send_compiled` runs every compiled
/// plan through [`crate::sql_plan::authorize_typed_request`], which treats a
/// non-empty wire `requestHash` as a retry token that must equal the
/// canonical Cap'n digest. The domain receipt hash belongs in the receipt
/// SQL and [`CompiledAtomic::expected_hash`], never on the wire.
#[test]
fn host_authorize_accepts_every_compiled_named_plan() {
    let caps = bookclerk_plugin_abi::DbCapabilities::advertised_sqlite();
    let mut plans: Vec<(String, CompiledAtomic)> = every_named_op()
        .iter()
        .map(|op| {
            let id = format!("authz-{}", operation_kind(op));
            let compiled = compile_named_request(&id, op, "2024-06-01T00:00:00Z")
                .unwrap_or_else(|err| panic!("{id}: {err}"));
            (id, compiled)
        })
        .collect();
    plans.push((
        "authz-claimEventDelivery".into(),
        compile_claim_event_delivery(
            "authz-claimEventDelivery",
            "evt-1:echo",
            "worker-1",
            60,
            "echo",
            "network",
            1,
            "2024-06-01T00:00:00Z",
        )
        .unwrap(),
    ));
    // A dispatch page without network subscribers emits no delivery
    // INSERT, so it isolates the wire-hash check for this op.
    plans.push((
        "authz-dispatchEventDeliveries-empty".into(),
        compile_named_request(
            "authz-dispatchEventDeliveries-empty",
            &DbAtomicParams::DispatchEventDeliveries {
                event_id: "evt-1".into(),
                subscribers_json: "[]".into(),
                mark_dispatched: true,
            },
            "2024-06-01T00:00:00Z",
        )
        .unwrap(),
    ));
    for (id, compiled) in plans {
        assert!(!compiled.expected_hash.is_empty(), "{id}: receipt hash");
        crate::sql_plan::validate_plan(&compiled, &caps)
            .unwrap_or_else(|err| panic!("{id}: {err}"));
        let mut typed = compiled.clone().into_typed_request(id.clone());
        typed.deadline_unix_ms = 1_717_200_120_000;
        crate::sql_plan::authorize_typed_request(&mut typed, &caps)
            .unwrap_or_else(|err| panic!("{id}: host-compiled plan rejected: {err}"));
        assert_eq!(
            typed.request_hash,
            bookclerk_plugin_abi::canonical_execute_request_hash(&typed).unwrap(),
            "{id}: authorize stamps the canonical wire hash"
        );
    }
}
