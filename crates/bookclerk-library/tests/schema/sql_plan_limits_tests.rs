
use super::{
    validate_execute_request, validate_plan, AtomicSelection, CompiledAtomic, DbCapabilities,
    DbPlanStatementKind, ExecuteRequest,
};
use bookclerk_plugin_abi::{DbResultSelection, DbValue, TypedDbStatement};

fn tiny_caps() -> DbCapabilities {
    let mut caps = DbCapabilities::advertised_sqlite();
    caps.max_statements = 2;
    caps.max_binds = 2;
    caps.max_payload_bytes = 64;
    caps
}

fn compiled(statements: Vec<TypedDbStatement>, outcome_index: u32) -> CompiledAtomic {
    CompiledAtomic {
        request: ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements,
            deadline_unix_ms: 0,
        },
        selection: AtomicSelection {
            outcome_index,
            payload_index: None,
            prior_receipt_index: None,
            receipt_select_index: None,
        },
        expected_hash: String::new(),
        locks: Vec::new(),
    }
}

fn stmt(sql: &str, parameters: Vec<DbValue>) -> TypedDbStatement {
    TypedDbStatement {
        sql: sql.into(),
        parameters,
        kind: DbPlanStatementKind::Select,
        max_rows: 0,
        result_selection: DbResultSelection::Rows,
        parameter_sets: Vec::new(),
    }
}

#[test]
fn validate_plan_rejects_too_many_statements() {
    let plan = compiled(
        vec![
            stmt("SELECT 1", vec![]),
            stmt("SELECT 2", vec![]),
            stmt("SELECT 3", vec![]),
        ],
        0,
    );
    let err = validate_plan(&plan, &tiny_caps()).unwrap_err();
    assert!(err.to_string().contains("maxStatements"), "{err}");
}

#[test]
fn validate_plan_rejects_too_many_binds() {
    let plan = compiled(
        vec![stmt(
            "SELECT ?, ?, ?",
            vec![DbValue::Int64(1), DbValue::Int64(2), DbValue::Int64(3)],
        )],
        0,
    );
    let err = validate_plan(&plan, &tiny_caps()).unwrap_err();
    assert!(err.to_string().contains("maxBinds"), "{err}");
}

#[test]
fn host_minimum_rejects_more_than_max_binds() {
    let caps = DbCapabilities::host_minimum();
    let binds = vec![DbValue::Int64(1); (caps.max_binds as usize) + 1];
    let plan = compiled(vec![stmt("SELECT 1", binds)], 0);
    let err = validate_plan(&plan, &caps).unwrap_err();
    assert!(err.to_string().contains("maxBinds"), "{err}");
}

#[test]
fn validate_execute_request_n_plus_one_pattern_columns_function_args() {
    let mut caps = DbCapabilities::host_minimum();
    let n = caps.max_pattern_bytes as usize;
    let ok = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt(
            &format!("SELECT 1 FROM t WHERE x LIKE '{}'", "a".repeat(n)),
            vec![],
        )],
        deadline_unix_ms: 0,
    };
    validate_execute_request(&ok, &caps).expect("N pattern");
    let over = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt(
            &format!("SELECT 1 FROM t WHERE x LIKE '{}'", "a".repeat(n + 1)),
            vec![],
        )],
        deadline_unix_ms: 0,
    };
    let err = validate_execute_request(&over, &caps).unwrap_err();
    assert!(err.to_string().contains("maxPatternBytes"), "{err}");

    caps.max_schema_columns = 2;
    let ok_cols = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt("CREATE TABLE t (a INTEGER, b TEXT)", vec![])],
        deadline_unix_ms: 0,
    };
    validate_execute_request(&ok_cols, &caps).expect("N columns");
    let over_cols = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt("CREATE TABLE t (a INTEGER, b TEXT, c REAL)", vec![])],
        deadline_unix_ms: 0,
    };
    let err = validate_execute_request(&over_cols, &caps).unwrap_err();
    assert!(err.to_string().contains("maxSchemaColumns"), "{err}");

    caps.max_function_args = 2;
    let ok_fn = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt("SELECT replace(a, 'x', 'y')", vec![])],
        deadline_unix_ms: 0,
    };
    let err = validate_execute_request(&ok_fn, &caps).unwrap_err();
    assert!(err.to_string().contains("maxFunctionArgs"), "{err}");
    caps.max_function_args = 3;
    validate_execute_request(&ok_fn, &caps).expect("N replace args");
    let json_obj = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt(
            "SELECT json_object('a', 1, 'b', 2, 'c', 3, 'd', 4)",
            vec![],
        )],
        deadline_unix_ms: 0,
    };
    caps.max_function_args = 2;
    let err = validate_execute_request(&json_obj, &caps).unwrap_err();
    assert!(
        err.to_string().contains("maxFunctionArgs"),
        "json_object is not adapter-chunked: {err}"
    );
    caps.max_function_args = 8;
    validate_execute_request(&json_obj, &caps).expect("4-arg json_object under cap 8");

    for mut advertised in [
        DbCapabilities::advertised_sqlite(),
        DbCapabilities::advertised_postgres(),
    ] {
        advertised.max_binds = advertised.max_binds.min(8);
        advertised.max_statements = advertised.max_statements.min(4);

        let n_binds = advertised.max_binds as usize;
        let ok_binds = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![stmt("SELECT 1", vec![DbValue::Int64(1); n_binds])],
            deadline_unix_ms: 0,
        };
        validate_execute_request(&ok_binds, &advertised).expect("N binds");
        let over_binds = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![stmt("SELECT 1", vec![DbValue::Int64(1); n_binds + 1])],
            deadline_unix_ms: 0,
        };
        let err = validate_execute_request(&over_binds, &advertised).unwrap_err();
        assert!(err.to_string().contains("maxBinds"), "{err}");

        let n_stmt = advertised.max_statements as usize;
        let ok_stmts = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![stmt("SELECT 1", vec![]); n_stmt],
            deadline_unix_ms: 0,
        };
        validate_execute_request(&ok_stmts, &advertised).expect("N statements");
        let over_stmts = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![stmt("SELECT 1", vec![]); n_stmt + 1],
            deadline_unix_ms: 0,
        };
        let err = validate_execute_request(&over_stmts, &advertised).unwrap_err();
        assert!(err.to_string().contains("maxStatements"), "{err}");

        // Shrink only for payload N/N+1 so bind/statement N does not trip
        // maxPayloadBytes (8× Int64 Cap'n cells exceed 256 bytes).
        advertised.max_payload_bytes = advertised.max_payload_bytes.min(256);
        let ok_pay = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![stmt("SELECT ?", vec![DbValue::Text("ab".into())])],
            deadline_unix_ms: 0,
        };
        validate_execute_request(&ok_pay, &advertised).expect("N payload");
        let over_pay = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![stmt("SELECT ?", vec![DbValue::Text("a".repeat(512))])],
            deadline_unix_ms: 0,
        };
        let err = validate_execute_request(&over_pay, &advertised).unwrap_err();
        assert!(err.to_string().contains("maxPayloadBytes"), "{err}");

        let nul = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![stmt("SELECT ?", vec![DbValue::Text("a\0b".into())])],
            deadline_unix_ms: 0,
        };
        let err = validate_execute_request(&nul, &advertised).unwrap_err();
        assert!(
            err.to_string().contains("U+0000") || err.to_string().contains("TEXT"),
            "{err}"
        );
    }
}

#[test]
fn validate_plan_rejects_payload_bytes() {
    let plan = compiled(
        vec![stmt("SELECT ?", vec![DbValue::Text("x".repeat(200))])],
        0,
    );
    let err = validate_plan(&plan, &tiny_caps()).unwrap_err();
    assert!(err.to_string().contains("maxPayloadBytes"), "{err}");
}

#[test]
fn validate_plan_rejects_oversized_dispatch_page() {
    use crate::sql_plan::compile_named_request;
    use crate::DbAtomicParams;
    let subs: Vec<serde_json::Value> = (0..50)
        .map(|i| serde_json::json!({ "pluginId": format!("p{i}") }))
        .collect();
    let compiled = compile_named_request(
        "oversize",
        &DbAtomicParams::DispatchEventDeliveries {
            event_id: "evt".into(),
            subscribers_json: serde_json::to_string(&subs).unwrap(),
            mark_dispatched: true,
        },
        "2024-06-01T00:00:00Z",
    )
    .unwrap();
    let mut caps = DbCapabilities::advertised_sqlite();
    caps.max_statements = 40;
    let err = validate_plan(&compiled, &caps).unwrap_err();
    assert!(err.to_string().contains("maxStatements"), "{err}");
    assert!(
        compiled.request.statements.len() > 40,
        "planner must emit inserts for every subscriber, not take(24)"
    );
}

#[test]
fn validate_execute_request_rejects_oversized_envelope() {
    let typed = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: "abc".into(),
        statements: vec![stmt(&format!("SELECT '{}'", "x".repeat(5000)), vec![])],
        deadline_unix_ms: 0,
    };
    let mut caps = DbCapabilities::advertised_sqlite();
    caps.max_payload_bytes = 1_048_576;
    caps.max_request_bytes = 4_096;
    caps.max_atomic_result_bytes = 4_096;
    caps.max_result_bytes = 4_096;
    let err = validate_execute_request(&typed, &caps).unwrap_err();
    assert!(err.to_string().contains("maxRequestBytes"), "{err}");
    let mut typed = typed;
    typed.request_hash.clear();
    let err = super::authorize_typed_request(&mut typed, &caps).unwrap_err();
    assert!(err.to_string().contains("maxRequestBytes"), "{err}");
}

#[test]
fn admit_typed_request_agrees_with_authorize_at_the_request_cap() {
    use super::{admit_typed_request, authorize_typed_request};
    let request = |sql: &str, parameters: Vec<DbValue>| ExecuteRequest {
        operation_id: "proxy-query-0".into(),
        request_hash: String::new(),
        statements: vec![stmt(sql, parameters)],
        deadline_unix_ms: 0,
    };
    let sql = "SELECT id FROM books WHERE id IN (?, ?)";
    let binds = vec![DbValue::Text("a".repeat(40)), DbValue::Text("b".into())];
    let mut sent = request(sql, binds.clone());
    authorize_typed_request(&mut sent, &DbCapabilities::advertised_sqlite()).unwrap();
    let sent_len = bookclerk_plugin_abi::encoded_execute_request_bytes(&sent)
        .unwrap()
        .len();
    // At the exact size of the request as sent, one byte under, and one
    // over, the probe answers as the real authorization does.
    for cap in [sent_len - 1, sent_len, sent_len + 1] {
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.max_request_bytes = u32::try_from(cap).unwrap();
        let real = authorize_typed_request(&mut request(sql, binds.clone()), &caps).is_ok();
        let probe = admit_typed_request(&mut request(sql, binds.clone()), &caps).is_ok();
        assert_eq!(probe, real, "cap {cap} of {sent_len}");
        assert_eq!(real, cap >= sent_len, "cap {cap} of {sent_len}");
    }
    // With no size caps, TEXT the digest cannot encode is still refused.
    let mut caps = DbCapabilities::advertised_sqlite();
    caps.max_request_bytes = 0;
    caps.max_payload_bytes = 0;
    for bad in [
        request(
            "SELECT id FROM books WHERE id = ?",
            vec![DbValue::Text("a\0b".into())],
        ),
        request("SELECT 'a\0b'", vec![]),
    ] {
        assert!(authorize_typed_request(&mut bad.clone(), &caps).is_err());
        assert!(admit_typed_request(&mut bad.clone(), &caps).is_err());
    }
}

#[test]
fn authorize_typed_request_rejects_unprovable_returning_max_rows() {
    use bookclerk_plugin_abi::{DbResultSelection, ExecuteRequest, TypedDbStatement};
    let caps = DbCapabilities::advertised_sqlite();
    let stmt = |sql: &str, max_rows: u32| TypedDbStatement {
        sql: sql.into(),
        parameters: vec![],
        kind: DbPlanStatementKind::Execute, // overwritten by authorize
        max_rows,
        result_selection: DbResultSelection::Rows,
        parameter_sets: Vec::new(),
    };
    let req_of = |sql: &str, max_rows: u32| ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt(sql, max_rows)],
        deadline_unix_ms: 0,
    };
    // Guest-asserted bound on an unbounded mutation is rejected.
    let mut update = req_of("UPDATE books SET title = 'x' RETURNING id", 1);
    let err = super::authorize_typed_request(&mut update, &caps).unwrap_err();
    assert!(err.to_string().contains("not provable"), "{err}");
    // A claim other than 1 is never provable.
    let mut many = req_of("INSERT INTO books (id) VALUES (?) RETURNING id", 2);
    let err = super::authorize_typed_request(&mut many, &caps).unwrap_err();
    assert!(err.to_string().contains("not provable"), "{err}");
    // Shape-proven single-tuple INSERT VALUES passes.
    let mut proven = req_of("INSERT INTO books (id) VALUES (?) RETURNING id", 1);
    super::authorize_typed_request(&mut proven, &caps).unwrap();
    assert_eq!(proven.statements[0].kind, DbPlanStatementKind::Returning);
    // No claim (maxRows = 0) stays allowed; bounded adapters reject it
    // themselves before execution when they need a proof.
    let mut unclaimed = req_of("UPDATE books SET title = 'x' RETURNING id", 0);
    super::authorize_typed_request(&mut unclaimed, &caps).unwrap();
}

#[test]
fn authorize_typed_request_rejects_over_max_binds_and_stamps_hash() {
    use bookclerk_plugin_abi::{
        canonical_execute_request_hash, DbResultSelection, DbValue, ExecuteRequest,
        TypedDbStatement,
    };
    let mut caps = DbCapabilities::advertised_sqlite();
    caps.max_binds = 1;
    let mut req = ExecuteRequest {
        operation_id: "guest-op".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: "SELECT ?, ?".into(),
            parameters: vec![DbValue::Int64(1), DbValue::Int64(2)],
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    let err = super::authorize_typed_request(&mut req, &caps).unwrap_err();
    assert!(err.to_string().contains("maxBinds"), "{err}");

    caps.max_binds = 32;
    req.request_hash.clear();
    super::authorize_typed_request(&mut req, &caps).unwrap();
    assert_eq!(req.statements[0].kind, DbPlanStatementKind::Select);
    let expected = canonical_execute_request_hash(&req).unwrap();
    assert_eq!(req.request_hash, expected);
    req.request_hash = "deadbeef".into();
    let err = super::authorize_typed_request(&mut req, &caps).unwrap_err();
    assert!(err.to_string().contains("requestHash"), "{err}");
}

#[test]
fn authorize_typed_request_desugars_order_by_and_div_before_hash() {
    use bookclerk_plugin_abi::{
        canonical_execute_request_hash, desugar_canonical_sql, DbResultSelection, ExecuteRequest,
        TypedDbStatement,
    };
    let caps = DbCapabilities::advertised_sqlite();
    let mut req = ExecuteRequest {
        operation_id: "guest-op".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: "SELECT 1 / n FROM t ORDER BY n".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    super::authorize_typed_request(&mut req, &caps).unwrap();
    let expected_sql = desugar_canonical_sql("SELECT 1 / n FROM t ORDER BY n");
    assert_eq!(req.statements[0].sql, expected_sql);
    assert!(expected_sql.contains("NULLIF(n, 0)"), "{expected_sql}");
    assert!(expected_sql.contains("NULLS FIRST"), "{expected_sql}");
    let expected = canonical_execute_request_hash(&req).unwrap();
    assert_eq!(req.request_hash, expected);
    // Retry with the original (un-desugared) SQL and the desugared hash.
    req.statements[0].sql = "SELECT 1 / n FROM t ORDER BY n".into();
    super::authorize_typed_request(&mut req, &caps).unwrap();
    assert_eq!(req.statements[0].sql, expected_sql);
    assert_eq!(req.request_hash, expected);
}

#[test]
fn authorize_typed_request_measures_size_after_stamping_hash() {
    use bookclerk_plugin_abi::{
        encoded_execute_request_bytes, DbResultSelection, ExecuteRequest, TypedDbStatement,
    };
    let mut req = ExecuteRequest {
        operation_id: "guest-op".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: "SELECT 1".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    let empty_len = encoded_execute_request_bytes(&req).unwrap().len();
    let mut stamped = req.clone();
    stamped.request_hash = "a".repeat(64);
    let stamped_len = encoded_execute_request_bytes(&stamped).unwrap().len();
    assert!(
        stamped_len > empty_len,
        "stamped hash must grow the Cap'n encoding ({stamped_len} vs {empty_len})"
    );
    let mut caps = DbCapabilities::advertised_sqlite();
    caps.max_payload_bytes = 1_048_576;
    caps.max_request_bytes = u32::try_from(empty_len + 1).unwrap();
    caps.max_atomic_result_bytes = 1_048_576;
    caps.max_result_bytes = 1_048_576;
    let err = super::authorize_typed_request(&mut req, &caps).unwrap_err();
    assert!(err.to_string().contains("maxRequestBytes"), "{err}");
}

#[test]
fn canonical_hash_ignores_deadline_unix_ms() {
    use bookclerk_plugin_abi::{
        canonical_execute_request_hash, DbResultSelection, ExecuteRequest, TypedDbStatement,
    };
    let mut req = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: "abc".into(),
        statements: vec![TypedDbStatement {
            sql: "SELECT 1".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    let a = canonical_execute_request_hash(&req).unwrap();
    req.deadline_unix_ms = 1;
    let b = canonical_execute_request_hash(&req).unwrap();
    req.deadline_unix_ms = 9_999_999_999;
    let c = canonical_execute_request_hash(&req).unwrap();
    assert_eq!(a, b);
    assert_eq!(a, c);
    req.operation_id = "other".into();
    req.request_hash = "ffff".into();
    assert_eq!(a, canonical_execute_request_hash(&req).unwrap());
}

#[test]
fn validate_plan_rejects_out_of_range_selector() {
    let plan = compiled(vec![stmt("SELECT 1", vec![])], 3);
    let err = validate_plan(&plan, &DbCapabilities::advertised_sqlite()).unwrap_err();
    assert!(err.to_string().contains("outcomeIndex"), "{err}");
}

#[test]
fn authorize_guest_typed_request_rejects_ddl_tables_binds_and_selection() {
    use bookclerk_plugin_abi::{DbResultSelection, DbValue, ExecuteRequest, TypedDbStatement};
    let caps = DbCapabilities::advertised_sqlite();
    let books = bookclerk_plugin_abi::GuestSqlPolicy::allow_tables(["books"]);
    let mut ddl = ExecuteRequest {
        operation_id: "g".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: "DROP TABLE books".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::AffectedRows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    let err = super::authorize_guest_typed_request(&mut ddl, &caps, &books).unwrap_err();
    assert!(err.to_string().contains("disallowed"), "{err}");

    let mut secrets = ddl.clone();
    secrets.statements[0].sql = "SELECT token FROM encrypted_secrets".into();
    secrets.statements[0].result_selection = DbResultSelection::Rows;
    let err = super::authorize_guest_typed_request(&mut secrets, &caps, &books).unwrap_err();
    assert!(err.to_string().contains("unauthorized"), "{err}");

    let mut binds = ddl.clone();
    binds.statements[0].sql = "SELECT ? FROM books WHERE id = ?".into();
    binds.statements[0].parameters = vec![DbValue::Int64(1)];
    binds.statements[0].result_selection = DbResultSelection::Rows;
    let err = super::authorize_guest_typed_request(&mut binds, &caps, &books).unwrap_err();
    assert!(err.to_string().contains("placeholder"), "{err}");

    let mut rows_on_insert = ddl.clone();
    rows_on_insert.statements[0].sql = "INSERT INTO books (id) VALUES (?)".into();
    rows_on_insert.statements[0].parameters = vec![DbValue::Int64(1)];
    rows_on_insert.statements[0].result_selection = DbResultSelection::Rows;
    rows_on_insert.statements[0].max_rows = 1;
    super::authorize_guest_typed_request(&mut rows_on_insert, &caps, &books).unwrap();

    // Execute-many runs the single-row shape once per set: a one-row
    // claim over two sets is false, and the proven bound is the set
    // count.
    let mut many_returning = ddl.clone();
    many_returning.statements[0].sql = "INSERT INTO books (id) VALUES (?) RETURNING id".into();
    many_returning.statements[0].parameter_sets =
        vec![vec![DbValue::Int64(1)], vec![DbValue::Int64(2)]];
    many_returning.statements[0].result_selection = DbResultSelection::Rows;
    many_returning.statements[0].max_rows = 1;
    let err = super::authorize_guest_typed_request(&mut many_returning.clone(), &caps, &books)
        .unwrap_err();
    assert!(err.to_string().contains("maxRows=1"), "{err}");
    many_returning.statements[0].max_rows = 2;
    super::authorize_guest_typed_request(&mut many_returning, &caps, &books).unwrap();

    let mut select = ddl.clone();
    select.statements[0].sql = "SELECT id FROM books".into();
    select.statements[0].kind = DbPlanStatementKind::Returning;
    select.statements[0].result_selection = DbResultSelection::Rows;
    super::authorize_guest_typed_request(&mut select, &caps, &books).unwrap();
    assert_eq!(select.statements[0].kind, DbPlanStatementKind::Select);
    assert!(!select.request_hash.is_empty());

    let mut jobs = select.clone();
    jobs.statements[0].sql = "SELECT id FROM jobs".into();
    let err = super::authorize_guest_typed_request(&mut jobs, &caps, &books).unwrap_err();
    assert!(err.to_string().contains("unauthorized table"), "{err}");
}

#[test]
fn canonical_hash_deadline_golden_matches_sdks() {
    use bookclerk_plugin_abi::{
        canonical_execute_request_hash, DbResultSelection, ExecuteRequest, TypedDbStatement,
    };
    let mut req = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: "abc".into(),
        statements: vec![TypedDbStatement {
            sql: "SELECT 1".into(),
            parameters: vec![],
            kind: DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    const GOLDEN: &str = "648cd28b3223c825c55ea99a7c6e52321ea733656f5965abfe4c7ed4ca21d111";
    assert_eq!(canonical_execute_request_hash(&req).unwrap(), GOLDEN);
    req.deadline_unix_ms = 9_999_999_999;
    assert_eq!(canonical_execute_request_hash(&req).unwrap(), GOLDEN);
}

#[test]
fn host_kind_marks_cte_insert_returning_not_select() {
    let sql = "WITH seed AS (SELECT 1) INSERT INTO t SELECT * FROM seed RETURNING id";
    assert_eq!(
        super::host_statement_kind(sql),
        DbPlanStatementKind::Returning
    );
    assert!(!DbPlanStatementKind::Returning.wrap_select_limit());
    assert_eq!(
        super::host_statement_kind("SELECT x FROM t"),
        DbPlanStatementKind::Select
    );
    assert_eq!(
            super::host_statement_kind(
                "WITH RECURSIVE t(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM t WHERE x < 3) SELECT x FROM t"
            ),
            DbPlanStatementKind::Select
        );
    assert_eq!(
        super::host_statement_kind("WITH seed AS (SELECT 1) INSERT INTO t SELECT * FROM seed"),
        DbPlanStatementKind::Execute
    );
    assert_eq!(
        super::host_statement_kind("WITH seed AS (SELECT 1) UPDATE t SET x = 1"),
        DbPlanStatementKind::Execute
    );
    assert_eq!(
        super::host_statement_kind("WITH seed AS (SELECT 1) DELETE FROM t"),
        DbPlanStatementKind::Execute
    );
    assert_eq!(
        super::host_statement_kind("WITH seed AS (SELECT 1) UPDATE t SET x = 1 RETURNING x"),
        DbPlanStatementKind::Returning
    );
    assert_eq!(
        super::host_statement_kind("WITH seed AS (SELECT 1) DELETE FROM t RETURNING id"),
        DbPlanStatementKind::Returning
    );
}

#[test]
fn proxy_insert_returning_identity_only_rewrites_proven_identity_inserts() {
    use bookclerk_plugin_abi::{apply_schema_sql_to_env, SqlTypeEnv};
    let mut env = SqlTypeEnv::new();
    apply_schema_sql_to_env(
        &mut env,
        "CREATE TABLE sessions (id INTEGER PRIMARY KEY AUTOINCREMENT, token TEXT NOT NULL UNIQUE)",
    );
    apply_schema_sql_to_env(
        &mut env,
        "CREATE TABLE nodes (node_id TEXT NOT NULL, plugin_id TEXT NOT NULL, \
             PRIMARY KEY (node_id, plugin_id))",
    );
    let rewrite = |sql: &str| super::proxy_insert_returning_identity(sql, &env);

    let sql = "INSERT INTO sessions (token) VALUES (?)";
    let rewritten = rewrite(sql).expect("single-tuple identity insert");
    assert_eq!(
        rewritten,
        "INSERT INTO sessions (token) VALUES (?) RETURNING id"
    );
    assert_eq!(
        super::host_statement_kind(&rewritten),
        DbPlanStatementKind::Returning
    );
    assert!(bookclerk_plugin_abi::returning_single_row_proven(
        &rewritten
    ));
    assert_eq!(
        rewrite("insert or ignore into SESSIONS(token) values (?)").as_deref(),
        Some("insert or ignore into SESSIONS(token) values (?) RETURNING id")
    );

    for unchanged in [
        // No identity column: callers use the natural key.
        "INSERT INTO nodes (node_id, plugin_id) VALUES (?, ?)",
        // Unknown table.
        "INSERT INTO missing (token) VALUES (?)",
        // Already returns rows.
        "INSERT INTO sessions (token) VALUES (?) RETURNING id",
        // Unbounded row sources: not provable.
        "INSERT INTO sessions (token) VALUES (?), (?)",
        "INSERT INTO sessions (token) SELECT token FROM sessions",
        "INSERT INTO sessions (token) VALUES (?) ON CONFLICT (token) DO NOTHING",
        // Not a plain INSERT.
        "WITH s AS (SELECT 'x' AS token) INSERT INTO sessions (token) SELECT token FROM s",
        "UPDATE sessions SET token = ? WHERE id = ?",
        "SELECT id FROM sessions",
        "INSERT INTO main.sessions (token) VALUES (?)",
    ] {
        assert_eq!(rewrite(unchanged), None, "{unchanged}");
    }
}
