//! Replays the checked-in `event_consent` fuzz corpus in PR CI (no libFuzzer
//! required), with the same oracle as the target, so an input that once let
//! an event or a name past the approved scopes stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a missing corpus file is the test failing.
#![allow(clippy::expect_used, clippy::missing_panics_doc)]

use std::path::Path;

/// The `event_consent` oracle, shared with the fuzz target.
#[path = "../../../fuzz/oracles/event_consent.rs"]
mod event_consent_oracle;

#[test]
fn replay_event_consent_corpus() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/event_consent")
        .canonicalize()
        .expect("canonicalize fuzz corpus");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&dir).expect("fuzz corpus") {
        let path = entry
            .expect("entry")
            .path()
            .canonicalize()
            .expect("canonicalize seed");
        // Confined to the corpus directory (CodeQL two-state barrier).
        if !path.starts_with(&dir) || !path.is_file() {
            continue;
        }
        event_consent_oracle::check(&std::fs::read(&path).expect("read seed"));
        replayed += 1;
    }
    assert!(replayed > 0, "empty corpus");
}
