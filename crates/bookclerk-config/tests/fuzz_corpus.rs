//! Replays the checked-in `bookclerk-config` fuzz corpora (`cache_settings`,
//! `traceparent`, `client_address`,
//! `destination_id`, `diagnostics_submit_reply`, `diagnostics_lookup_reply`,
//! `intake_settings`, `output_languages`, `relayed_log_line` and others) through their shared
//! oracles, so ordinary CI checks every seed
//! (`docs/adr/untrusted-input-fuzzing.md`).

use std::path::PathBuf;

/// The `cache_settings` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/cache_settings.rs"]
mod cache_settings_oracle;

/// The `client_address` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/client_address.rs"]
mod client_address_oracle;

/// The `traceparent` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/traceparent.rs"]
mod traceparent_oracle;

/// The `destination_filter` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/destination_filter.rs"]
mod destination_filter_oracle;

/// The `intake_settings` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/intake_settings.rs"]
mod intake_settings_oracle;

/// The `folder_rules` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/folder_rules.rs"]
mod folder_rules_oracle;

/// The `destination_id` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/destination_id.rs"]
mod destination_id_oracle;

/// The `cookie_write` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/cookie_write.rs"]
mod cookie_write_oracle;

/// The `output_copies` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/output_copies.rs"]
mod output_copies_oracle;

/// The `output_languages` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/output_languages.rs"]
mod output_languages_oracle;

/// The `diagnostics_submit_reply` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/diagnostics_submit_reply.rs"]
mod diagnostics_submit_reply_oracle;

/// The `relayed_log_line` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/relayed_log_line.rs"]
mod relayed_log_line_oracle;

/// The `diagnostics_lookup_reply` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/diagnostics_lookup_reply.rs"]
mod diagnostics_lookup_reply_oracle;

/// Every file in `fuzz/corpus/<target>/`, sorted.
// Test code: an unreadable corpus directory is the test failing.
#[allow(clippy::expect_used)]
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("corpus directory")
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    files
}

/// Mirrors `fuzz/fuzz_targets/cache_settings.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_cache_settings_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("cache_settings") {
        cache_settings_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no cache_settings seed");
}

/// Mirrors `fuzz/fuzz_targets/traceparent.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_traceparent_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("traceparent") {
        traceparent_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no traceparent seed");
}

/// Mirrors `fuzz/fuzz_targets/folder_rules.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_folder_rules_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("folder_rules") {
        folder_rules_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no folder_rules seed");
}

/// Mirrors `fuzz/fuzz_targets/destination_id.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_destination_id_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("destination_id") {
        destination_id_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no destination_id seed");
}

/// Mirrors `fuzz/fuzz_targets/diagnostics_submit_reply.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_diagnostics_submit_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("diagnostics_submit_reply") {
        diagnostics_submit_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no diagnostics_submit_reply seed");
}

/// Mirrors `fuzz/fuzz_targets/diagnostics_lookup_reply.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_diagnostics_lookup_reply_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("diagnostics_lookup_reply") {
        diagnostics_lookup_reply_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no diagnostics_lookup_reply seed");
}

/// Mirrors `fuzz/fuzz_targets/destination_filter.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_destination_filter_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("destination_filter") {
        destination_filter_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no destination_filter seed");
}

/// Mirrors `fuzz/fuzz_targets/cookie_write.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_cookie_write_replays() {
    let (mut allowed, mut refused) = (0, 0);
    for path in corpus_files("cookie_write") {
        if cookie_write_oracle::check(&std::fs::read(&path).expect("read")) {
            allowed += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(allowed > 0, "no cookie_write seed was allowed");
    assert!(refused > 0, "every cookie_write seed was allowed");
}

/// Mirrors `fuzz/fuzz_targets/output_copies.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_output_copies_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("output_copies") {
        output_copies_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no output_copies seed");
}

/// Mirrors `fuzz/fuzz_targets/output_languages.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_output_languages_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("output_languages") {
        output_languages_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no output_languages seed");
}

/// Mirrors `fuzz/fuzz_targets/intake_settings.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_intake_settings_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("intake_settings") {
        intake_settings_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no intake_settings seed");
}

/// Mirrors `fuzz/fuzz_targets/relayed_log_line.rs` with the shared oracle.
// Test code: a missing corpus file is the test failing.
#[allow(clippy::expect_used)]
#[test]
fn fuzz_corpus_relayed_log_line_holds_invariants() {
    let mut checked = 0;
    for path in corpus_files("relayed_log_line") {
        relayed_log_line_oracle::check(&std::fs::read(&path).expect("read"));
        checked += 1;
    }
    assert!(checked > 0, "no relayed_log_line seed");
}

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_client_address_holds_invariants() {
    let mut named = 0;
    for path in corpus_files("client_address") {
        let ok = client_address_oracle::check(&std::fs::read(&path).expect("read"));
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // Seeds whose headers name the client say so in their name.
        assert_eq!(ok, name.starts_with("accepted"), "seed {name}");
        named += usize::from(ok);
    }
    assert!(named > 0, "no client_address seed names a client");
}
