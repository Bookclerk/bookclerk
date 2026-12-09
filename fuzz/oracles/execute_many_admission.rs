//! Shared oracle for the `execute_many_admission` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A guest may send one statement with many bind sets
//! (`DbStatement.parameterSets`). The input builds such a statement: the
//! first byte picks the SQL from a fixed list and flags (a `SELECT` kind
//! forced, plain `parameters` beside the sets, a cap on the set count), the
//! second the set count, and the rest the sets' values, one tag byte and
//! one payload byte each, with a per-set width perturbation. The
//! invariants, against rules restated here independently of
//! `bookclerk_plugin_abi::db_execute_many`:
//!
//! - `validate_execute_many_shape` and `bind_type_template` admit exactly
//!   the statements whose sets are all the same width, carry no
//!   `parameters` beside them, are not a `SELECT`, and bind at most one
//!   type per position (an unspecified NULL fits any); an admitted
//!   template holds that type at each position;
//! - `admit_parameter_sets` refuses exactly the statements with more sets
//!   than the cap, naming `maxParameterSets`;
//! - the full guest gate (`validate_guest_execute_request_for_policy`)
//!   never admits a statement the shape rules refuse, nor one whose set
//!   width differs from the SQL's placeholder count.

use bookclerk_plugin_abi::{
    bind_type_template, guest_statement_kind, validate_execute_many_shape,
    validate_guest_execute_request_for_policy, DbCapabilities, DbPlanStatementKind,
    DbResultSelection, DbType, DbValue, ExecuteRequest, GuestSqlPolicy, TypedDbStatement,
};

/// Most sets one input builds; enough to cross every rule without slow runs.
pub const MAX_SETS: usize = 64;

/// The SQL the first input byte picks, with its placeholder count.
const SQL: [(&str, usize); 6] = [
    ("INSERT INTO notes (id, body) VALUES (?, ?)", 2),
    ("UPDATE notes SET body = ? WHERE id = ?", 2),
    ("DELETE FROM notes WHERE id = ?", 1),
    ("SELECT body FROM notes WHERE id = ?", 1),
    ("INSERT INTO notes (id, body) VALUES (?, ?) RETURNING id", 2),
    ("CREATE TABLE IF NOT EXISTS notes_extra (id INTEGER)", 0),
];

/// The type a bind contributes, or `None` for a NULL of unspecified type.
fn class(value: &DbValue) -> Option<u8> {
    match value {
        DbValue::Int64(_) | DbValue::Null(DbType::Int64) => Some(1),
        DbValue::Float64(_) | DbValue::Null(DbType::Float64) => Some(2),
        DbValue::Text(_) | DbValue::Null(DbType::Text) => Some(3),
        DbValue::Bytes(_) | DbValue::Null(DbType::Bytes) => Some(4),
        DbValue::Boolean(_) | DbValue::Null(DbType::Bool) => Some(5),
        DbValue::Null(DbType::Unspecified) => None,
    }
}

/// One value from a tag and a payload byte (portable text only).
fn value(tag: u8, payload: u8) -> DbValue {
    match tag % 11 {
        0 => DbValue::Int64(i64::from(payload)),
        1 => DbValue::Float64(f64::from(payload) / 2.0),
        2 => DbValue::Text(format!("t{}", payload % 26)),
        3 => DbValue::Bytes(vec![payload]),
        4 => DbValue::Boolean(payload.is_multiple_of(2)),
        5 => DbValue::Null(DbType::Unspecified),
        6 => DbValue::Null(DbType::Int64),
        7 => DbValue::Null(DbType::Text),
        8 => DbValue::Null(DbType::Float64),
        9 => DbValue::Null(DbType::Bytes),
        _ => DbValue::Null(DbType::Bool),
    }
}

/// The statement and set cap an input describes.
fn build(data: &[u8]) -> Option<(TypedDbStatement, u32, usize)> {
    let (&head, rest) = data.split_first()?;
    let (&count, rest) = rest.split_first()?;
    let (sql, placeholders) = SQL[usize::from(head % 6)];
    let force_select = head & 0x08 != 0;
    let with_parameters = head & 0x10 != 0;
    let cap = if head & 0x20 != 0 {
        u32::from(count % 8)
    } else {
        10_000
    };
    let sets_wanted = usize::from(count) % (MAX_SETS + 1);
    let mut bytes = rest.iter().copied();
    let mut sets = Vec::with_capacity(sets_wanted);
    for _ in 0..sets_wanted {
        let Some(shape) = bytes.next() else { break };
        // Mostly the SQL's width; sometimes one fewer or one more.
        let width = match shape % 8 {
            0 => placeholders.saturating_sub(1),
            1 => placeholders + 1,
            _ => placeholders,
        };
        let mut set = Vec::with_capacity(width);
        for _ in 0..width {
            let tag = bytes.next().unwrap_or(0);
            let payload = bytes.next().unwrap_or(0);
            set.push(value(tag, payload));
        }
        sets.push(set);
    }
    let kind = if force_select {
        DbPlanStatementKind::Select
    } else {
        guest_statement_kind(sql)
    };
    let stmt = TypedDbStatement {
        sql: sql.into(),
        parameters: if with_parameters {
            vec![DbValue::Int64(1); placeholders]
        } else {
            Vec::new()
        },
        kind,
        max_rows: if matches!(kind, DbPlanStatementKind::Execute) {
            0
        } else {
            10
        },
        result_selection: if matches!(kind, DbPlanStatementKind::Execute) {
            DbResultSelection::AffectedRows
        } else {
            DbResultSelection::Rows
        },
        parameter_sets: sets,
    };
    Some((stmt, cap, placeholders))
}

/// The per-position types the shape rules agree on, or `None` when they
/// refuse the statement.
fn expected_template(stmt: &TypedDbStatement) -> Option<Vec<Option<u8>>> {
    let width = stmt.parameter_sets.first()?.len();
    if !stmt.parameters.is_empty()
        || matches!(stmt.kind, DbPlanStatementKind::Select)
        || stmt.parameter_sets.iter().any(|set| set.len() != width)
    {
        return None;
    }
    let mut agreed = vec![None; width];
    for set in &stmt.parameter_sets {
        for (slot, v) in agreed.iter_mut().zip(set) {
            match (*slot, class(v)) {
                (None, c) => *slot = c,
                (Some(a), Some(b)) if a != b => return None,
                _ => {}
            }
        }
    }
    Some(agreed)
}

/// Checks one input against the invariants above.
///
/// # Panics
///
/// Panics when an invariant fails.
pub fn check(data: &[u8]) {
    let Some((stmt, cap, placeholders)) = build(data) else {
        return;
    };
    let many = !stmt.parameter_sets.is_empty();
    let shape = validate_execute_many_shape(0, &stmt);
    let template = bind_type_template(0, &stmt);
    if many {
        let expected = expected_template(&stmt);
        assert_eq!(
            shape.is_ok(),
            expected.is_some(),
            "shape admission differs from the oracle: {stmt:?} -> {shape:?}"
        );
        if let Some(agreed) = &expected {
            assert!(
                template.is_ok(),
                "an admitted shape has a template: {stmt:?}"
            );
            if let Ok(template) = &template {
                assert_eq!(template.len(), agreed.len());
                for (got, want) in template.iter().zip(agreed) {
                    assert_eq!(class(got), *want, "template type differs: {stmt:?}");
                }
            }
        }
    } else {
        assert!(shape.is_ok());
        assert_eq!(template.ok(), Some(stmt.parameters.clone()));
    }

    let caps = DbCapabilities {
        max_parameter_sets: cap,
        ..DbCapabilities::advertised_sqlite()
    };
    let admitted = caps.admit_parameter_sets(&stmt);
    let over = many && stmt.parameter_sets.len() > usize::try_from(cap).unwrap_or(usize::MAX);
    assert_eq!(admitted.is_err(), over, "set cap differs: {stmt:?}");
    if let Err(err) = admitted {
        assert_eq!(
            err.limit().map(|l| l.limit),
            Some("maxParameterSets".into())
        );
    }

    let request = ExecuteRequest {
        operation_id: "op".into(),
        request_hash: String::new(),
        statements: vec![stmt.clone()],
        deadline_unix_ms: 0,
    };
    for policy in [
        GuestSqlPolicy::binding_owned(),
        GuestSqlPolicy::allow_tables(["notes"]),
    ] {
        if validate_guest_execute_request_for_policy(&request, &policy).is_ok() && many {
            assert!(
                shape.is_ok(),
                "the guest gate admitted a statement the shape rules refuse: {stmt:?}"
            );
            assert!(
                stmt.parameter_sets
                    .iter()
                    .all(|set| set.len() == placeholders),
                "the guest gate admitted a set whose width is not the placeholder count: {stmt:?}"
            );
        }
    }
}
