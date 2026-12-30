//! Replays the checked-in fuzz corpora of the control plane's untrusted-input
//! boundaries in PR CI (no libFuzzer required), each with the oracle its fuzz
//! target runs (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Each oracle lives in `fuzz/oracles/` and is included here with `#[path]`,
//! so these tests and the fuzz targets cannot drift apart. They live in this
//! crate because the boundaries they drive are here.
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

/// Seeds whose file name says the host must refuse them; every other seed
/// must be admitted, so a regression in either direction fails the replay.
fn must_refuse(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.starts_with("regression_")
                || name.contains("denied")
                || name.contains("refused")
                || name.contains("hidden")
                || name.contains("reserved")
                || name.contains("_star")
        })
}

/// The `plan_authz` oracle, shared with the fuzz target: every job the scan,
/// acquire and fill planners plan for a Member reaches only accounts linked
/// to that Member, and a fill copies exactly the titles it names.
#[path = "../../../fuzz/oracles/plan_authz.rs"]
mod plan_authz_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_plan_authz_replays() {
    let (mut planned, mut refused) = (0, 0);
    for path in corpus_files("plan_authz") {
        let bytes = std::fs::read(&path).expect("read");
        if plan_authz_oracle::check(&bytes) > 0 {
            planned += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides: plans to check, and refusals.
    assert!(planned > 0, "no plan_authz seed planned a job");
    assert!(refused > 0, "every plan_authz seed planned a job");
}

/// The `instance_config` oracle, shared with the fuzz target: plugin
/// instance settings, table rows included, are accepted exactly when they
/// fit the declared schema.
#[path = "../../../fuzz/oracles/instance_config.rs"]
mod instance_config_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_instance_config_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("instance_config") {
        if instance_config_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no instance_config seed was accepted");
    assert!(refused > 0, "every instance_config seed was accepted");
}

/// The `job_cap_request` oracle, shared with the fuzz target: a branch's job
/// cap body is accepted exactly when it has the documented shape.
#[path = "../../../fuzz/oracles/job_cap_request.rs"]
mod job_cap_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_job_cap_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("job_cap_request") {
        if job_cap_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no job_cap_request seed was accepted");
    assert!(refused > 0, "every job_cap_request seed was accepted");
}

/// The `branch_request` oracle, shared with the fuzz target: an
/// interlibrary request body is accepted exactly when it has the
/// documented shape and well-formed ids, and a download request body
/// exactly when it is such a body with no `node_id`.
#[path = "../../../fuzz/oracles/branch_request.rs"]
mod branch_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_branch_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("branch_request") {
        if branch_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no branch_request seed was accepted");
    assert!(refused > 0, "every branch_request seed was accepted");
}

/// The `show_request` oracle, shared with the fuzz target: a show is
/// followed by a web address that no refusal repeats.
#[path = "../../../fuzz/oracles/show_request.rs"]
mod show_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_show_request_replays() {
    let (mut added, mut followed, mut refused) = (0, 0, 0);
    for path in corpus_files("show_request") {
        match show_request_oracle::check(&std::fs::read(&path).expect("read")) {
            (true, _) => added += 1,
            (_, true) => followed += 1,
            (false, false) => refused += 1,
        }
    }
    // The seeds reach every side.
    assert!(added > 0, "no show_request seed adds a show");
    assert!(followed > 0, "no show_request seed is a follow");
    assert!(refused > 0, "every show_request seed was accepted");
}

/// The `take_title_request` oracle, shared with the fuzz target: a free
/// title body is accepted exactly when it names one product of one store
/// with well-formed ids.
#[path = "../../../fuzz/oracles/take_title_request.rs"]
mod take_title_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_take_title_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("take_title_request") {
        if take_title_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no take_title_request seed was accepted");
    assert!(refused > 0, "every take_title_request seed was accepted");
}

/// The `members_books_request` oracle, shared with the fuzz target: a
/// members' books body is accepted exactly when it has the
/// documented shape and a well-formed node id.
#[path = "../../../fuzz/oracles/members_books_request.rs"]
mod members_books_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_members_books_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("members_books_request") {
        if members_books_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no members_books_request seed was accepted");
    assert!(refused > 0, "every members_books_request seed was accepted");
}

/// The `patron_sharing_request` oracle, shared with the fuzz target: a
/// sharing body is accepted exactly when it is an object with at most the
/// keys `places`, `reviews` and `stats`, each once, a boolean or `null`.
#[path = "../../../fuzz/oracles/patron_sharing_request.rs"]
mod patron_sharing_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_patron_sharing_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("patron_sharing_request") {
        if patron_sharing_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no patron_sharing_request seed was accepted");
    assert!(
        refused > 0,
        "every patron_sharing_request seed was accepted"
    );
}

/// The `member_controls_request` oracle, shared with the fuzz target: a
/// member controls body is accepted exactly when it is an object of known
/// controls with the documented values.
#[path = "../../../fuzz/oracles/member_controls_request.rs"]
mod member_controls_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_member_controls_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("member_controls_request") {
        if member_controls_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no member_controls_request seed was accepted");
    assert!(
        refused > 0,
        "every member_controls_request seed was accepted"
    );
}

/// The `upload_manifest` oracle, shared with the fuzz target: a manifest
/// is accepted exactly when it has the documented shape and admissible
/// paths, and an `Upload-Offset` exactly when it is a plain decimal that
/// fits `i64`.
#[path = "../../../fuzz/oracles/upload_manifest.rs"]
mod upload_manifest_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_upload_manifest_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("upload_manifest") {
        if upload_manifest_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no upload_manifest seed was accepted");
    assert!(refused > 0, "every upload_manifest seed was accepted");
}

/// The `sharing_request` oracle, shared with the fuzz target: a branch's
/// sharing settings body is accepted exactly when it has the documented
/// shape, and a setting it leaves out stays unset rather than `false`.
#[path = "../../../fuzz/oracles/sharing_request.rs"]
mod sharing_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_sharing_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("sharing_request") {
        if sharing_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no sharing_request seed was accepted");
    assert!(refused > 0, "every sharing_request seed was accepted");
}

/// The `connections_request` oracle, shared with the fuzz target: a
/// branch's "Add my connections" and disconnect bodies are accepted exactly
/// when they have the documented shape.
#[path = "../../../fuzz/oracles/connections_request.rs"]
mod connections_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_connections_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("connections_request") {
        if connections_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no connections_request seed was accepted");
    assert!(refused > 0, "every connections_request seed was accepted");
}

/// The linked Library page's independent search, ordering, cursor and attachment oracles.
#[path = "../../../fuzz/oracles/linked_works_page.rs"]
mod linked_works_page_oracle;

#[test]
fn fuzz_corpus_linked_works_page_replays() {
    for path in corpus_files("linked_works_page") {
        let data =
            std::fs::read(&path).expect("read linked page, search or attachment selection seed");
        assert_eq!(
            linked_works_page_oracle::check(&data),
            !must_refuse(&path),
            "{}",
            path.display(),
        );
    }
}

/// The suffix of each search seed records the expected work set. This also
/// checks positive, negative and cross-edition reference outcomes in CI.
#[test]
fn fuzz_corpus_linked_works_search_replays_named_memberships() {
    let mut checked = 0;
    for path in corpus_files("linked_works_page") {
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.starts_with("accepted-search-") {
            continue;
        }
        let (_, mask) = name.rsplit_once('-').unwrap();
        let expected = u8::from_str_radix(mask, 16).expect("hexadecimal fixture membership");
        let raw = std::fs::read(&path).expect("read linked search seed");
        let query = raw.strip_prefix(b"?").expect("search mode discriminator");
        assert_eq!(
            linked_works_page_oracle::search_membership(query),
            expected,
            "{name}"
        );
        checked += 1;
    }
    assert!(checked > 0, "linked search corpus is empty");
}
