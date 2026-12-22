//! [`GuestReadRelay`] against the inline path: for every reply, relaying
//! its frames accepts exactly what validating and unwrapping it whole
//! accepts, and hands out the same guest reply.

use bookclerk_plugin_abi::{
    encode_execute_stream, DbColumn, DbPlanStatementKind, DbResultSelection, DbRow, DbTiming,
    DbType, DbValue, ExecuteReply, ExecuteRequest, ExecuteStreamDecoder, ExecuteStreamLimits,
    PluginErrorCode, StatementResult, TypedDbStatement,
};

use super::*;

/// A guest read of `n` statements, each capped at `max_rows`.
fn guest_request(n: usize, max_rows: u32) -> ExecuteRequest {
    ExecuteRequest {
        operation_id: "op-read".into(),
        request_hash: "hash-a".into(),
        statements: (0..n)
            .map(|i| TypedDbStatement {
                sql: format!("SELECT v FROM t{i}"),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            })
            .collect(),
        deadline_unix_ms: 0,
    }
}

/// `guest` with the read-only receipt wrap's prior select in front.
fn wrapped(guest: &ExecuteRequest) -> ExecuteRequest {
    let mut wrapped = guest.clone();
    wrapped.statements.insert(
        0,
        TypedDbStatement {
            sql: "SELECT operation_id, request_hash, status, payload, created_at \
                      FROM bookclerk_receipts WHERE operation_id = ?"
                .into(),
            parameters: vec![DbValue::Text(guest.operation_id.clone())],
            kind: DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        },
    );
    wrapped.request_hash.clear();
    wrapped
}

/// A text column named `name`.
fn column(name: &str) -> DbColumn {
    DbColumn {
        name: name.into(),
        db_type: DbType::Text,
    }
}

/// The adapter's reply to `wrapped(guest)`: a prior select holding
/// `prior_hash` when given, then `rows[i]` text rows per statement.
fn adapter_reply(prior_hash: Option<&str>, rows: &[Vec<String>]) -> ExecuteReply {
    let prior_rows = prior_hash
        .map(|hash| {
            vec![DbRow {
                values: vec![
                    DbValue::Text("op-read".into()),
                    DbValue::Text(hash.into()),
                    DbValue::Text("ok".into()),
                    DbValue::Text(String::new()),
                    DbValue::Text(String::new()),
                ],
            }]
        })
        .unwrap_or_default();
    let mut statements = vec![StatementResult {
        columns: [
            "operation_id",
            "request_hash",
            "status",
            "payload",
            "created_at",
        ]
        .into_iter()
        .map(column)
        .collect(),
        rows: prior_rows,
        rows_affected: 0,
    }];
    statements.extend(rows.iter().map(|texts| {
        StatementResult {
            columns: vec![column("v")],
            rows: texts
                .iter()
                .map(|text| DbRow {
                    values: vec![DbValue::Text(text.clone())],
                })
                .collect(),
            rows_affected: 0,
        }
    }));
    ExecuteReply {
        operation_id: "op-read".into(),
        statements,
        timing: DbTiming::default(),
    }
}

/// Caps with a small cell cap and no row cap of their own.
fn caps() -> DbCapabilities {
    let mut caps = DbCapabilities::advertised_sqlite()
        .streamed()
        .unwrap_or_else(DbCapabilities::advertised_sqlite);
    caps.max_cell_bytes = 64;
    caps.max_result_rows = 0;
    caps
}

/// What the inline path makes of `reply`.
fn inline(
    guest: &ExecuteRequest,
    reply: &ExecuteReply,
    caps: &DbCapabilities,
) -> Result<ExecuteReply, PluginError> {
    check_guest_read_reply(&wrapped(guest), guest, reply.clone(), caps)
}

/// What relaying `reply`'s frames makes of it, reassembled.
fn relayed(
    guest: &ExecuteRequest,
    reply: &ExecuteReply,
    caps: &DbCapabilities,
) -> Result<ExecuteReply, PluginError> {
    let bytes = encode_execute_stream(reply).expect("encode");
    let limits = ExecuteStreamLimits::from_capabilities(caps);
    let mut decoder = ExecuteStreamDecoder::streaming(limits);
    let mut frames = Vec::new();
    decoder.push_frames(&bytes, &mut frames).expect("decode");
    let mut relay = GuestReadRelay::new(wrapped(guest), guest.request_hash.clone(), caps.clone());
    let mut out = ExecuteReply {
        operation_id: String::new(),
        statements: Vec::new(),
        timing: DbTiming::default(),
    };
    for frame in frames {
        for relayed in relay.push(frame)? {
            match relayed {
                RelayedFrame::Head { operation_id, .. } => out.operation_id = operation_id,
                RelayedFrame::Statement {
                    index,
                    columns,
                    rows_affected,
                } => {
                    assert_eq!(usize::try_from(index).ok(), Some(out.statements.len()));
                    out.statements.push(StatementResult {
                        columns,
                        rows: Vec::new(),
                        rows_affected,
                    });
                }
                RelayedFrame::Rows(rows) => out
                    .statements
                    .last_mut()
                    .expect("rows inside a statement")
                    .rows
                    .extend(rows),
                RelayedFrame::End(timing) => out.timing = timing,
            }
        }
    }
    assert!(relay.is_finished(), "the relay saw the end");
    Ok(out)
}

/// Both paths agree on `reply`: the same guest reply, or errors of the
/// same code.
fn assert_agree(guest: &ExecuteRequest, reply: &ExecuteReply) -> Option<PluginErrorCode> {
    assert_agree_under(guest, reply, &caps())
}

/// [`assert_agree`] under `caps`.
fn assert_agree_under(
    guest: &ExecuteRequest,
    reply: &ExecuteReply,
    caps: &DbCapabilities,
) -> Option<PluginErrorCode> {
    match (inline(guest, reply, caps), relayed(guest, reply, caps)) {
        (Ok(a), Ok(b)) => {
            assert_eq!(a, b, "the relay hands out the inline reply");
            None
        }
        (Err(a), Err(b)) => {
            // The relay checks the prior receipt before the guest rows
            // arrive, so a conflicting (or malformed: `internal`)
            // receipt is reported first; the inline path finds a cap
            // overrun first. Both refuse.
            assert!(
                a.code == b.code
                    || matches!(
                        b.code,
                        PluginErrorCode::Conflict | PluginErrorCode::Internal
                    ),
                "inline: {a}; relayed: {b}"
            );
            Some(b.code)
        }
        (a, b) => panic!("inline {a:?} and relayed {b:?} disagree"),
    }
}

fn texts(n: usize, len: usize) -> Vec<String> {
    (0..n).map(|i| format!("{i:0len$}")).collect()
}

#[test]
fn a_read_relays_the_guest_statements_without_the_wrapper() {
    let guest = guest_request(2, 0);
    let reply = adapter_reply(None, &[texts(3, 4), texts(5, 4)]);
    assert_eq!(assert_agree(&guest, &reply), None);
    let out = relayed(&guest, &reply, &caps()).expect("relayed");
    assert_eq!(out.statements.len(), 2);
    assert_eq!(out.statements[1].rows.len(), 5);
}

#[test]
fn a_prior_receipt_for_the_same_request_is_ignored() {
    let guest = guest_request(1, 0);
    let reply = adapter_reply(Some("hash-a"), &[texts(2, 4)]);
    assert_eq!(assert_agree(&guest, &reply), None);
}

#[test]
fn two_prior_receipt_rows_are_refused() {
    let guest = guest_request(1, 0);
    let mut reply = adapter_reply(Some("hash-a"), &[texts(1, 4)]);
    let again = reply.statements[0].rows[0].clone();
    reply.statements[0].rows.push(again);
    assert!(assert_agree(&guest, &reply).is_some(), "both paths refuse");
}

#[test]
fn a_prior_receipt_under_another_hash_is_a_conflict() {
    let guest = guest_request(1, 0);
    let reply = adapter_reply(Some("hash-b"), &[texts(2, 4)]);
    assert_eq!(
        assert_agree(&guest, &reply),
        Some(PluginErrorCode::Conflict)
    );
}

#[test]
fn rows_past_the_statement_cap_are_refused() {
    let guest = guest_request(1, 3);
    let reply = adapter_reply(None, &[texts(4, 4)]);
    assert_eq!(
        assert_agree(&guest, &reply),
        Some(PluginErrorCode::LimitExceeded)
    );
}

#[test]
fn rows_past_the_streamed_byte_budget_are_refused() {
    // Five 64-byte cells pass a 320-byte budget on their payload alone,
    // inside the frame decoder's framing slack.
    let guest = guest_request(1, 0);
    let reply = adapter_reply(None, &[texts(5, 64)]);
    let mut tight = caps();
    tight.max_result_bytes = 320;
    tight.max_atomic_result_bytes = 0;
    let refused = relayed(&guest, &reply, &tight).expect_err("refused");
    assert_eq!(refused.code, PluginErrorCode::LimitExceeded, "{refused:?}");
    assert!(
        refused.message.contains("maxStreamedResultBytes"),
        "{refused:?}"
    );
    let inline = inline(&guest, &reply, &tight).expect_err("refused inline too");
    assert_eq!(inline.code, PluginErrorCode::LimitExceeded);
    // A result within the budget still relays.
    let small = adapter_reply(None, &[texts(1, 8)]);
    relayed(&guest, &small, &tight).expect("a small result relays");
}

/// The relay draws the byte budgets where the inline path does, to the
/// byte: framing and column names count, for one statement and for the
/// whole reply (its receipt select, operation id and timing included).
#[test]
fn the_byte_budgets_bind_exactly_where_the_inline_path_draws_them() {
    let guest = guest_request(2, 0);
    let mut reply = adapter_reply(Some("hash-a"), &[texts(9, 3), texts(4, 5)]);
    reply.statements[1].columns[0].name = "a_column_name_longer_than_its_cells".into();
    reply.timing.db_timing_source = "engine".into();
    let len = |bytes: Result<Vec<u8>, PluginError>| {
        u32::try_from(bytes.expect("encode").len()).expect("small")
    };
    let widest = reply
        .statements
        .iter()
        .map(|stmt| len(bookclerk_plugin_abi::encoded_statement_result_bytes(stmt)))
        .max()
        .expect("statements");
    let whole = len(bookclerk_plugin_abi::encoded_execute_reply_bytes(&reply));
    for (statement_cap, reply_cap, accepted) in [
        (widest, 0, true),
        (widest - 1, 0, false),
        (0, whole, true),
        (0, whole - 1, false),
    ] {
        let mut tight = caps();
        tight.max_result_bytes = statement_cap;
        tight.max_atomic_result_bytes = reply_cap;
        assert_eq!(
            assert_agree_under(&guest, &reply, &tight),
            (!accepted).then_some(PluginErrorCode::LimitExceeded),
            "statement cap {statement_cap}, reply cap {reply_cap}"
        );
    }
}

#[test]
fn a_cell_past_the_cell_cap_is_refused() {
    let guest = guest_request(1, 0);
    let reply = adapter_reply(None, &[texts(1, 65)]);
    assert_eq!(
        assert_agree(&guest, &reply),
        Some(PluginErrorCode::LimitExceeded)
    );
}

#[test]
fn a_wrong_echo_or_statement_count_is_unavailable() {
    let guest = guest_request(2, 0);
    let mut reply = adapter_reply(None, &[texts(1, 4), texts(1, 4)]);
    reply.operation_id = "op-other".into();
    assert_eq!(
        assert_agree(&guest, &reply),
        Some(PluginErrorCode::Unavailable)
    );
    let short = adapter_reply(None, &[texts(1, 4)]);
    assert_eq!(
        assert_agree(&guest, &short),
        Some(PluginErrorCode::Unavailable)
    );
}

#[test]
fn frames_out_of_order_or_after_the_end_are_refused() {
    let guest = guest_request(1, 0);
    let mut relay = GuestReadRelay::new(wrapped(&guest), "hash-a".into(), caps());
    let err = relay
        .push(ExecuteStreamFrame::Rows(Vec::new()))
        .expect_err("rows before the head");
    assert_eq!(err.code, PluginErrorCode::Unavailable);

    let mut relay = GuestReadRelay::new(wrapped(&guest), "hash-a".into(), caps());
    relay
        .push(ExecuteStreamFrame::Head {
            operation_id: "op-read".into(),
            statement_count: 2,
        })
        .expect("head");
    let err = relay
        .push(ExecuteStreamFrame::End(DbTiming::default()))
        .expect_err("end before the prior select");
    assert_eq!(err.code, PluginErrorCode::Unavailable);
    let err = relay
        .push(ExecuteStreamFrame::End(DbTiming::default()))
        .expect_err("nothing after a failure");
    assert_eq!(err.code, PluginErrorCode::Unavailable);
}

#[test]
fn an_adapter_error_frame_passes_through() {
    let guest = guest_request(1, 0);
    let mut relay = GuestReadRelay::new(wrapped(&guest), "hash-a".into(), caps());
    let err = relay
        .push(ExecuteStreamFrame::Err(PluginError::deadline_exceeded(
            "slow",
        )))
        .expect_err("the adapter's error");
    assert_eq!(err.code, PluginErrorCode::DeadlineExceeded);
}

/// Seeded variations of statement counts, row counts, cell sizes, caps
/// and receipts: both paths agree on every one.
#[tokio::test]
async fn a_reader_that_stops_reading_is_held_to_the_deadline() {
    let guest = guest_request(1, 0);
    let caps = caps();
    let limits = ExecuteStreamLimits::from_capabilities(&caps);
    let (adapter, upstream) = bookclerk_plugin_abi::execute_stream_channel();
    let relay = GuestReadRelay::new(wrapped(&guest), guest.request_hash.clone(), caps.clone());
    // The guest holds its reader and never reads it.
    let (writer, _held) = bookclerk_plugin_abi::execute_stream_channel();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(200);
    let task =
        bookclerk_config::task::spawn(relay_read(upstream.frames(limits), relay, writer, deadline));
    let prior: Vec<DbColumn> = [
        "operation_id",
        "request_hash",
        "status",
        "payload",
        "created_at",
    ]
    .into_iter()
    .map(column)
    .collect();
    let row = [DbRow {
        values: vec![DbValue::Text("x".into())],
    }];
    let pumped = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        adapter.head("op-read", 2).await?;
        adapter.statement(0, &prior, 0).await?;
        adapter.statement(1, &[column("v")], 0).await?;
        loop {
            adapter.rows(&row).await?;
        }
        #[allow(unreachable_code)]
        Ok::<(), PluginError>(())
    })
    .await;
    assert!(
        matches!(pumped, Ok(Err(_))),
        "past the deadline the relay drops the adapter's stream, so its sends fail"
    );
    tokio::time::timeout(std::time::Duration::from_secs(10), task)
        .await
        .expect("the relay task ends at its deadline")
        .expect("the relay task does not panic");
}

#[test]
fn the_relay_agrees_with_the_inline_path_on_generated_replies() {
    let mut seed: u64 = 0x5eed_1711;
    let mut next = |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % bound).unwrap_or(0)
    };
    for _ in 0..400 {
        let n = 1 + next(3);
        let cap = u32::try_from(next(6)).unwrap_or(0);
        let guest = guest_request(n, cap);
        let prior = match next(3) {
            0 => None,
            1 => Some("hash-a"),
            _ => Some("hash-z"),
        };
        let replied = match next(5) {
            0 => n.saturating_sub(1),
            1 => n + 1,
            _ => n,
        };
        let rows: Vec<Vec<String>> = (0..replied).map(|_| texts(next(7), 1 + next(70))).collect();
        let mut reply = adapter_reply(prior, &rows);
        if next(9) == 0 {
            reply.operation_id = "op-elsewhere".into();
        }
        let mut caps = caps();
        caps.max_result_bytes = u32::try_from(200 + next(900)).unwrap_or(0);
        caps.max_atomic_result_bytes = u32::try_from(500 + next(2_000)).unwrap_or(0);
        let _ = assert_agree_under(&guest, &reply, &caps);
    }
}
