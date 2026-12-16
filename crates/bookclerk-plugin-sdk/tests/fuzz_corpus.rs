//! Replays the checked-in `mux_peer` fuzz corpus in PR CI (no libFuzzer
//! required) with the fuzz target's oracle: every peer byte stream in the
//! corpus is fed to a server mux, which must settle, stay within its bounds
//! and leave no task behind (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The oracle lives in `fuzz/oracles/mux_peer.rs` and is included here with
//! `#[path]`, so this test and the fuzz target cannot drift apart.
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/mux_peer.rs"]
#[allow(dead_code)]
mod oracle;

/// The `download_resume` oracle, shared with its fuzz target.
#[path = "../../../fuzz/oracles/download_resume.rs"]
mod resume_oracle;

/// The `html_parse` oracle, shared with its fuzz target.
#[path = "../../../fuzz/oracles/html_parse.rs"]
mod html_oracle;

/// The `otlp_response` oracle, shared with its fuzz target.
#[path = "../../../fuzz/oracles/otlp_response.rs"]
mod otlp_oracle;

/// The `content_coding` oracle, shared with its fuzz target.
#[cfg(feature = "http")]
#[path = "../../../fuzz/oracles/content_coding.rs"]
mod content_coding_oracle;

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

/// The oracle's task-count check is process-wide, so every mux this binary
/// creates runs inside this one test.
#[test]
fn fuzz_corpus_mux_peer_settles_and_stays_bounded() {
    let mut delivered_any = false;
    for path in corpus_files("mux_peer") {
        let data = std::fs::read(&path).expect("read");
        let outcome = oracle::check(&data);
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        match stem {
            // One peer stream carrying "hello", then closed.
            "open_data_close" => {
                assert_eq!(outcome.accepted, 1, "{stem}: {outcome:?}");
                assert_eq!(outcome.received, 5, "{stem}: {outcome:?}");
            }
            // An even id is the server's own parity: the open is rejected.
            "open_wrong_parity" | "data_unknown_stream" | "empty" => {
                assert_eq!(outcome.accepted, 0, "{stem}: {outcome:?}");
                assert_eq!(outcome.received, 0, "{stem}: {outcome:?}");
            }
            _ => {}
        }
        assert!(outcome.local_write_ok, "{stem}: local open or write failed");
        delivered_any |= outcome.received > 0;
    }
    assert!(delivered_any, "no mux_peer seed delivered any payload");
}

/// Every `download_resume` seed keeps the oracle's invariants, and a seed
/// named after a step (`append-*`, `replace-*`, …) takes that step.
#[test]
fn fuzz_corpus_download_resume_keeps_every_invariant() {
    use bookclerk_plugin_sdk::resume::Step;
    for path in corpus_files("download_resume") {
        let data = std::fs::read(&path).expect("read");
        let step = resume_oracle::check(&data);
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let kind = stem.split('-').next().unwrap_or_default();
        let matches = match kind {
            "append" => matches!(step, Some(Step::Append { .. })),
            "replace" => matches!(step, Some(Step::Replace { .. })),
            "complete" => matches!(step, Some(Step::Complete)),
            "startover" => matches!(step, Some(Step::StartOver)),
            "retry" => matches!(step, Some(Step::Retry)),
            "fail" => matches!(step, Some(Step::Fail)),
            _ => true,
        };
        assert!(matches, "{stem}: {step:?}");
    }
}

/// Every `html_parse` seed (the store pages the TypeScript and Python SDKs
/// replay too) holds the reader's oracle.
#[test]
fn fuzz_corpus_html_parse_holds_the_oracle() {
    let files = corpus_files("html_parse");
    assert!(files.len() >= 10, "the html_parse corpus is present");
    for path in files {
        let data = std::fs::read(&path).expect("read");
        html_oracle::check(&data);
    }
}

/// The reader gives the trees, matches and selector errors the shared
/// vectors pin, as the TypeScript and Python SDKs do.
#[test]
fn html_reader_matches_the_shared_vectors() {
    use bookclerk_plugin_sdk::html::{parse_html, parse_selector};
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/plugin-sdk/scripts/fixtures/html-select-vectors.json");
    let text = std::fs::read_to_string(path).expect("read the vectors");
    let vectors: serde_json::Value = serde_json::from_str(&text).expect("vectors are JSON");
    let field = |v: &serde_json::Value, key: &str| v[key].as_str().expect(key).to_string();
    for v in vectors["trees"].as_array().expect("trees") {
        let html = field(v, "html");
        let doc = parse_html(&html);
        assert_eq!(
            html_oracle::outline_children(doc.root()),
            field(v, "outline"),
            "{html}"
        );
    }
    for v in vectors["selects"].as_array().expect("selects") {
        let html = field(v, "html");
        let selector = field(v, "selector");
        let doc = parse_html(&html);
        let attr = v["attr"].as_str();
        let got: Vec<serde_json::Value> = doc
            .root()
            .select(&selector)
            .expect("a supported selector")
            .into_iter()
            .map(|el| {
                let mut out = serde_json::json!({"name": el.name(), "text": el.text()});
                if let Some(attr) = attr {
                    out["value"] = el.attr(attr).map_or(serde_json::Value::Null, Into::into);
                }
                out
            })
            .collect();
        assert_eq!(
            serde_json::Value::Array(got),
            v["expected"],
            "{selector} on {html}"
        );
    }
    for s in vectors["errors"].as_array().expect("errors") {
        let s = s.as_str().expect("error selector");
        assert!(parse_selector(s).is_err(), "{s} should be refused");
    }
}

/// Every `otlp_response` seed (a receiver's answer the TypeScript and Python
/// SDKs replay too) holds the outcome restatement and its bounds.
#[test]
fn fuzz_corpus_otlp_response_holds_the_oracle() {
    let files = corpus_files("otlp_response");
    assert!(files.len() >= 30, "the otlp_response corpus is present");
    let mut kinds = std::collections::BTreeSet::new();
    for path in files {
        let data = std::fs::read(&path).expect("read");
        otlp_oracle::check(&data);
        let case = otlp_oracle::decode(&data).expect("a seed holds a whole header");
        let outcome = otlp_oracle::outcome_json(&otlp_oracle::actual(&case));
        kinds.insert(outcome["kind"].as_str().unwrap_or_default().to_string());
    }
    assert_eq!(kinds.len(), 4, "the seeds reach every outcome: {kinds:?}");
}

/// The seeds' outcomes, which the TypeScript (`test:otlp`) and Python
/// (`test_otlp_outcome.py`) SDKs replay against their own readers, are
/// current. Rewrite them with `UPDATE_FUZZ_SEEDS=1`.
#[test]
fn otlp_response_vectors_are_current() {
    let vectors: Vec<serde_json::Value> = corpus_files("otlp_response")
        .iter()
        .map(|path| {
            let data = std::fs::read(path).expect("read");
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .expect("seed name");
            let case = otlp_oracle::decode(&data).expect("a seed holds a whole header");
            otlp_oracle::vector(name, &case)
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&vectors).expect("vectors serialize");
    text.push('\n');
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/plugin-sdk/scripts/fixtures/otlp-response-vectors.json");
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::write(&path, &text).expect("write vectors");
    }
    assert!(
        std::fs::read_to_string(&path).unwrap_or_default() == text,
        "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
        path.display()
    );
}

/// Every `content_coding` seed (a compressed answer an origin sends the
/// socket-proxy client, in chunks) decodes the same however it is split and
/// agrees with the whole-buffer readers.
#[cfg(feature = "http")]
#[test]
fn fuzz_corpus_content_coding_holds_the_oracle() {
    let mut decoded = 0;
    for path in corpus_files("content_coding") {
        let data = std::fs::read(&path).expect("read");
        content_coding_oracle::check(&data);
        if let Some(case) = content_coding_oracle::decode(&data) {
            for chunk in [1, 2, 3, 64, 4096] {
                content_coding_oracle::check(
                    &[
                        &[data[0], u8::try_from(chunk.min(255)).expect("fits")][..],
                        &case.body,
                    ]
                    .concat(),
                );
            }
            if content_coding_oracle::actual(case.coding, &case.body, case.chunk)
                .is_some_and(|out| !out.is_empty())
            {
                decoded += 1;
            }
        }
    }
    assert!(decoded >= 6, "the corpus holds bodies that decode");
}
