//! Replays the checked-in fuzz corpora of the boundaries this crate owns
//! in PR CI (no libFuzzer required), with each fuzz target's oracle
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The oracles live in `fuzz/oracles/` and are included here with `#[path]`,
//! so a test and its fuzz target cannot drift apart: the local wake body
//! (`commit_signal::parse_wake_request`) and the guest read relay
//! (`sql_plan::GuestReadRelay`).
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

/// Regular files directly under `fuzz/corpus/<target>/`, canonicalized and
/// confined to that directory.
// Test helper: a missing corpus is a failed test, not a handled error.
#[allow(clippy::expect_used)]
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        // Inline canonicalize → starts_with at each sink (CodeQL two-state barrier).
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus for {target}");
    files
}

/// The `local_wake_request` oracle, shared with the fuzz target: a wake
/// body is accepted exactly when it is a short JSON object whose only key
/// is `topics`, an array of known topic names.
#[path = "../../../fuzz/oracles/local_wake_request.rs"]
mod local_wake_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_local_wake_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("local_wake_request") {
        if local_wake_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no local_wake_request seed was accepted");
    assert!(refused > 0, "every local_wake_request seed was accepted");
}

#[path = "../../../fuzz/oracles/guest_read_relay.rs"]
#[allow(dead_code)]
mod guest_read_relay_oracle;

/// Replays the `guest_read_relay` corpus: a binding read relayed frame by
/// frame agrees with the inline validation of the same reply.
#[test]
fn fuzz_corpus_guest_read_relay_agrees_with_the_inline_path() {
    for path in corpus_files("guest_read_relay") {
        let data = std::fs::read(&path).expect("read");
        guest_read_relay_oracle::check(&data);
    }
}

/// Builds the `guest_read_relay` seeds from the encoder: accepted reads,
/// a matching, a conflicting, a malformed and a doubled prior receipt, a
/// row past the cap, a cell
/// past the cap, a statement and a reply past their byte budgets, a wrong
/// echo and a short reply. `UPDATE_FUZZ_SEEDS=1`
/// rewrites them; otherwise they must be current.
#[test]
fn guest_read_relay_seeds_are_current() {
    use bookclerk_plugin_abi::{
        encode_execute_stream, DbColumn, DbRow, DbTiming, DbType, DbValue, ExecuteReply,
        StatementResult,
    };
    let text = |name: &str| DbColumn {
        name: name.into(),
        db_type: DbType::Text,
    };
    let reply = |prior: Option<&str>, rows: &[&[&str]], op: &str| {
        let mut statements = vec![StatementResult {
            columns: [
                "operation_id",
                "request_hash",
                "status",
                "payload",
                "created_at",
            ]
            .into_iter()
            .map(text)
            .collect(),
            rows: prior
                .map(|hash| {
                    vec![DbRow {
                        values: [op, hash, "ok", "", ""]
                            .into_iter()
                            .map(|v| DbValue::Text(v.into()))
                            .collect(),
                    }]
                })
                .unwrap_or_default(),
            rows_affected: 0,
        }];
        statements.extend(rows.iter().map(|cells| {
            StatementResult {
                columns: vec![text("v")],
                rows: cells
                    .iter()
                    .map(|cell| DbRow {
                        values: vec![DbValue::Text((*cell).into())],
                    })
                    .collect(),
                rows_affected: 0,
            }
        }));
        ExecuteReply {
            operation_id: op.into(),
            statements,
            timing: DbTiming::default(),
        }
    };
    let long = "x".repeat(65);
    // A malformed prior receipt (NULL hash) ahead of two guest rows: the
    // relay refuses the receipt first, the inline path the row cap.
    let mut prior_null = reply(Some("hash-a"), &[&["a", "b"]], "op-read");
    prior_null.statements[0].rows[0].values[1] = DbValue::Null(DbType::Text);
    // Two prior-receipt rows, past the receipt select's one-row cap.
    let mut prior_two = reply(Some("hash-a"), &[&["a"]], "op-read");
    let again = prior_two.statements[0].rows[0].clone();
    prior_two.statements[0].rows.push(again);
    // (name, request selector, reply): selector 0 = one statement, no cap;
    // 1 = two statements; 3 = one statement capped at one row.
    let seeds: Vec<(&str, u8, ExecuteReply)> = vec![
        ("regression_prior_null_hash", 3, prior_null),
        ("prior_two_rows", 0, prior_two),
        ("read_one", 0, reply(None, &[&["a", "b"]], "op-read")),
        (
            "read_two",
            1,
            reply(None, &[&["a"], &["b", "c"]], "op-read"),
        ),
        ("prior_same", 0, reply(Some("hash-a"), &[&["a"]], "op-read")),
        (
            "prior_conflict",
            0,
            reply(Some("hash-z"), &[&["a"]], "op-read"),
        ),
        ("row_cap", 3, reply(None, &[&["a", "b"]], "op-read")),
        ("cell_cap", 0, reply(None, &[&[long.as_str()]], "op-read")),
        // Past the statement's byte budget, inside the frame decoder's.
        (
            "byte_budget",
            0,
            reply(None, &[["xxxxxxxxxxxxxxxx"; 40].as_slice()], "op-read"),
        ),
        // Each statement within its budget, the reply past its own.
        (
            "reply_budget",
            2,
            reply(
                None,
                &[
                    ["xxxxxxxx"; 13].as_slice(),
                    ["xxxxxxxx"; 13].as_slice(),
                    ["xxxxxxxx"; 13].as_slice(),
                ],
                "op-read",
            ),
        ),
        ("wrong_echo", 0, reply(None, &[&["a"]], "op-other")),
        ("short", 1, reply(None, &[&["a"]], "op-read")),
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/guest_read_relay");
    let update = std::env::var_os("UPDATE_FUZZ_SEEDS").is_some();
    for (name, selector, reply) in seeds {
        let mut bytes = vec![selector, 31];
        bytes.extend(encode_execute_stream(&reply).expect("encode"));
        let path = dir.join(format!("{name}.bin"));
        if update {
            std::fs::create_dir_all(&dir).expect("corpus dir");
            std::fs::write(&path, &bytes).expect("write seed");
        } else {
            assert_eq!(
                std::fs::read(&path).expect("seed exists"),
                bytes,
                "{} is stale: rerun with UPDATE_FUZZ_SEEDS=1",
                path.display()
            );
        }
        guest_read_relay_oracle::check(&bytes);
    }
}
