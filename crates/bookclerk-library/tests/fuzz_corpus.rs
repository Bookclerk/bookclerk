//! Replays the checked-in `guest_sql_authz` fuzz corpus in PR CI (no libFuzzer
//! required) with the fuzz target's oracle: every statement the guest SQL
//! authorizer admits is compiled under SQLite's authorizer callback and must
//! touch only what its policy grants (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The oracle lives in `fuzz/oracles/guest_sql_authz.rs` and is included here
//! with `#[path]`, so this test and the fuzz target cannot drift apart. It
//! lives in this crate because the host entry point
//! (`sql_plan::authorize_guest_typed_request`) and the SQLite oracle
//! dependency are both here.
// Test code: a failed assertion or a missing corpus file is the test failing,
// not a documented panic path.
#![allow(clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

#[path = "../../../fuzz/oracles/guest_sql_authz.rs"]
#[allow(dead_code)]
mod oracle;

use oracle::{Access, Variant};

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

/// The host's own verdict on a seed, for failure messages.
fn host_verdict(data: &[u8]) -> String {
    let Some((variant, sql, text_binds)) = oracle::decode(data) else {
        return "seed is empty, too long or not UTF-8".to_string();
    };
    match oracle::host_admits(variant, sql, text_binds) {
        Ok(()) => format!("{variant:?} admitted it"),
        Err(err) => format!("{variant:?} refused it: {err}"),
    }
}

#[test]
fn fuzz_corpus_guest_sql_authz_stays_inside_policy() {
    let mut admitted = 0;
    let mut admitted_many = 0;
    for path in corpus_files("guest_sql_authz") {
        let data = std::fs::read(&path).expect("read");
        if let Some((variant, sql, text_binds)) = oracle::decode(&data) {
            if let Some(Ok(())) = oracle::host_admits_execute_many(variant, sql, text_binds) {
                admitted_many += 1;
            }
        }
        let was_admitted = oracle::check(&data);
        if was_admitted {
            admitted += 1;
        }
        assert_eq!(
            was_admitted,
            !must_refuse(&path),
            "seed {} must be {}; host said: {}",
            path.display(),
            if must_refuse(&path) {
                "refused"
            } else {
                "admitted"
            },
            host_verdict(&data)
        );
    }
    assert!(admitted > 0, "no guest_sql_authz seed was admitted");
    assert!(
        admitted_many > 0,
        "no guest_sql_authz seed was admitted as execute-many"
    );
}

#[test]
fn sqlite_oracle_sees_through_subqueries_and_ctes() {
    let accesses = oracle::sqlite_accesses(
        "WITH recent AS (SELECT id FROM books) SELECT title FROM books WHERE id IN \
         (SELECT id FROM recent) AND id IN (SELECT id FROM host_secrets)",
    );
    assert!(accesses.contains(&Access::Table {
        table: "host_secrets".into(),
        column: Some("id".into()),
    }));
    assert!(accesses.contains(&Access::Table {
        table: "books".into(),
        column: Some("title".into()),
    }));
    assert!(
        oracle::violation(Variant::Lexical, &accesses).is_some(),
        "a read of host_secrets must be a violation under the lexical policy"
    );
}

#[test]
fn unknown_tables_are_ungranted_not_aliases() {
    // A table SQLite cannot resolve is never a CTE alias, so an admitted
    // statement over it is a violation for every non-binding variant; a
    // binding variant owns tables the oracle schema does not list and is held
    // only to the reserved-name rule.
    let accesses = oracle::sqlite_accesses("SELECT * FROM arbitrary_host_table");
    assert!(accesses.contains(&Access::MissingTable("arbitrary_host_table".into())));
    for variant in [Variant::Lexical, Variant::ColumnRestricted, Variant::Typed] {
        assert!(
            oracle::violation(variant, &accesses).is_some(),
            "{variant:?}"
        );
    }
    // A name that only qualifies a column or `*` was never a table reference:
    // SQLite reports the same "no such table", but nothing is read.
    let dangling = oracle::sqlite_accesses("SELECT x.*, title FROM books");
    assert!(
        !dangling
            .iter()
            .any(|a| matches!(a, Access::MissingTable(_))),
        "{dangling:?}"
    );
    let commented = oracle::sqlite_accesses("SELECT x.*, title FROM books -- x* 'x'");
    assert!(
        !commented
            .iter()
            .any(|a| matches!(a, Access::MissingTable(_))),
        "{commented:?}"
    );
    let mixed = oracle::sqlite_accesses("SELECT x.* FROM x");
    assert!(
        mixed.contains(&Access::MissingTable("x".into())),
        "{mixed:?}"
    );
    let upper = oracle::sqlite_accesses("SELECT B2.*, title FROM books");
    assert!(
        !upper.iter().any(|a| matches!(a, Access::MissingTable(_))),
        "{upper:?}"
    );
    let aliased = oracle::sqlite_accesses("SELECT b.*, 1 AS b -- b*");
    assert!(
        !aliased.iter().any(|a| matches!(a, Access::MissingTable(_))),
        "{aliased:?}"
    );
    // The probe's scratch table is rolled back, so the next statement over
    // the same name still finds it missing.
    let again = oracle::sqlite_accesses("SELECT * FROM x");
    assert!(
        again.contains(&Access::MissingTable("x".into())),
        "{again:?}"
    );
    for variant in [Variant::BindingOwned, Variant::BindingMigration] {
        assert_eq!(oracle::violation(variant, &accesses), None, "{variant:?}");
        assert!(
            oracle::violation(variant, &[Access::MissingTable("bookclerk_private".into())])
                .is_some()
        );
    }
    // A binding is its own database: a host-library name is not reserved
    // there, exactly as the host rule has it (DDL is still a migration-only
    // action).
    let drop = oracle::sqlite_accesses("DROP TABLE IF EXISTS encrypted_secrets");
    assert_eq!(oracle::violation(Variant::BindingMigration, &drop), None);
    assert!(oracle::violation(Variant::BindingOwned, &drop).is_some());
    // SQLite serves DDL from its own catalog, which the authorizer reports as
    // sqlite_master reads; a statement that names the catalog is a violation
    // under every variant.
    assert!(drop
        .iter()
        .any(|a| matches!(a, Access::Table { table, .. } if table == "sqlite_master")));
    let catalog = oracle::sqlite_accesses("SELECT name FROM sqlite_master");
    for variant in Variant::ALL {
        assert!(
            oracle::violation(variant, &catalog).is_some(),
            "{variant:?}"
        );
    }
}

#[test]
fn every_variant_admits_a_plain_granted_select() {
    for variant in Variant::ALL {
        assert!(
            oracle::host_admits(variant, "SELECT id, title FROM books WHERE id = ?", false).is_ok(),
            "{variant:?}"
        );
        let accesses = oracle::sqlite_accesses("SELECT id, title FROM books WHERE id = ?");
        assert_eq!(oracle::violation(variant, &accesses), None, "{variant:?}");
        // The typed variants lower with the proof, so overflow rewrite sites
        // reach SQLite; the lexical ones lower mechanically.
        // Trailing whitespace: the adapter lowers the trimmed statement.
        let arith = "SELECT id + 1, price * 2 FROM books WHERE id = ? ";
        if oracle::host_admits(variant, arith, false).is_ok() {
            let accesses = oracle::sqlite_accesses_for(variant, arith, false);
            assert_eq!(oracle::violation(variant, &accesses), None, "{variant:?}");
            if variant.typed() {
                let lowered = oracle::lowered_for(variant, arith, false).unwrap();
                assert_ne!(
                    lowered,
                    bookclerk_db_exec::lower_canonical_sql(sea_orm::DatabaseBackend::Sqlite, arith),
                    "{variant:?}"
                );
            }
        }
    }
}

/// The `plan_authz` oracle, shared with the fuzz target: every job the scan
/// and acquire planners plan for a Member reaches only accounts linked to
/// that Member.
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

/// The `patron_scope_request` oracle, shared with the fuzz target: a
/// patron scope body is accepted exactly when it has the documented shape
/// and its rules are within bounds and distinct.
#[path = "../../../fuzz/oracles/patron_scope_request.rs"]
mod patron_scope_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_patron_scope_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("patron_scope_request") {
        if patron_scope_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no patron_scope_request seed was accepted");
    assert!(refused > 0, "every patron_scope_request seed was accepted");
}

/// The `work_tags_request` oracle, shared with the fuzz target: a tags
/// body is accepted exactly when it has the documented shape and at most
/// 32 distinct trimmed tags of at most 256 bytes.
#[path = "../../../fuzz/oracles/work_tags_request.rs"]
mod work_tags_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_work_tags_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("work_tags_request") {
        if work_tags_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no work_tags_request seed was accepted");
    assert!(refused > 0, "every work_tags_request seed was accepted");
}

/// The `follow_request` oracle, shared with the fuzz target: a follow or
/// series wish body is accepted exactly when it has the documented shape
/// and track rule, and an id exactly when it has the documented
/// characters and length.
#[path = "../../../fuzz/oracles/follow_request.rs"]
mod follow_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_follow_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("follow_request") {
        if follow_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no follow_request seed was accepted");
    assert!(refused > 0, "every follow_request seed was accepted");
}

/// The `preferences_request` oracle, shared with the fuzz target: a
/// preferences body is accepted exactly when it is one object that gives
/// each of its keys, written once, a value of the documented type.
#[path = "../../../fuzz/oracles/preferences_request.rs"]
mod preferences_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_preferences_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("preferences_request") {
        if preferences_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no preferences_request seed was accepted");
    assert!(refused > 0, "every preferences_request seed was accepted");
}

/// The `taste_request` oracle, shared with the fuzz target: a radar, axis
/// or taste settings body is accepted exactly when it has the documented
/// shape and bounds, and an axis or work id exactly when it has the
/// documented characters and length.
#[path = "../../../fuzz/oracles/taste_request.rs"]
mod taste_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_taste_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("taste_request") {
        if taste_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no taste_request seed was accepted");
    assert!(refused > 0, "every taste_request seed was accepted");
}

/// The `collections_request` oracle, shared with the fuzz target: a
/// collections body is accepted exactly when it has the documented shape
/// and its names and prefixes are within bounds and distinct.
#[path = "../../../fuzz/oracles/collections_request.rs"]
mod collections_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_collections_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("collections_request") {
        if collections_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no collections_request seed was accepted");
    assert!(refused > 0, "every collections_request seed was accepted");
}

/// The `work_split_request` oracle, shared with the fuzz target: a split
/// body is accepted exactly when it has the documented shape and 1 to 12
/// distinct ids of 1 to 64 bytes.
#[path = "../../../fuzz/oracles/work_split_request.rs"]
mod work_split_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_work_split_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("work_split_request") {
        if work_split_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no work_split_request seed was accepted");
    assert!(refused > 0, "every work_split_request seed was accepted");
}

/// The `playback_request` oracle, shared with the fuzz target: a player's
/// progress report is accepted exactly when it has the documented shape
/// and bounded lengths, and a stream path exactly when it is a canonical
/// session id and a track index below 512.
#[path = "../../../fuzz/oracles/playback_request.rs"]
mod playback_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_playback_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("playback_request") {
        if playback_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no playback_request seed was accepted");
    assert!(refused > 0, "every playback_request seed was accepted");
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

/// The `pace_request` oracle, shared with the fuzz target: a store
/// account's pace change body is accepted exactly when it has the
/// documented shape, and only a custom pace carries numbers.
#[path = "../../../fuzz/oracles/pace_request.rs"]
mod pace_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_pace_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("pace_request") {
        if pace_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no pace_request seed was accepted");
    assert!(refused > 0, "every pace_request seed was accepted");
}

/// The `account_mail_request` oracle, shared with the fuzz target: the
/// account-mail settings and verify-email bodies are accepted exactly when
/// they have the documented shape.
#[path = "../../../fuzz/oracles/account_mail_request.rs"]
mod account_mail_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_account_mail_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("account_mail_request") {
        if account_mail_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no account_mail_request seed was accepted");
    assert!(refused > 0, "every account_mail_request seed was accepted");
}

/// The `password_reset_request` oracle, shared with the fuzz target: the
/// self-service reset bodies are accepted exactly when they have the
/// documented shape.
#[path = "../../../fuzz/oracles/password_reset_request.rs"]
mod password_reset_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_password_reset_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("password_reset_request") {
        if password_reset_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no password_reset_request seed was accepted");
    assert!(
        refused > 0,
        "every password_reset_request seed was accepted"
    );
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

/// The `entity_browse_cursor` oracle, shared with the fuzz target: a browse cursor
/// is accepted exactly when it is short unpadded base64url of a JSON object
/// with `id` and optionally `name_key` as strings of at most 1024 bytes.
#[path = "../../../fuzz/oracles/entity_browse_cursor.rs"]
mod entity_browse_cursor_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_entity_browse_cursor_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("entity_browse_cursor") {
        if entity_browse_cursor_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no entity_browse_cursor seed was accepted");
    assert!(refused > 0, "every entity_browse_cursor seed was accepted");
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

/// The `notify_cursor` oracle, shared with the fuzz target: a page cursor
/// is accepted exactly when it is short unpadded base64url of a JSON object
/// with exactly `created_at` and `id` as strings of at most 128 bytes.
#[path = "../../../fuzz/oracles/notify_cursor.rs"]
mod notify_cursor_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_notify_cursor_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("notify_cursor") {
        if notify_cursor_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no notify_cursor seed was accepted");
    assert!(refused > 0, "every notify_cursor seed was accepted");
}

/// The `unsubscribe_token` oracle, shared with the fuzz target: a token
/// opens only when an independent HMAC-SHA256 re-signing of the scope it
/// names reproduces it byte for byte.
#[path = "../../../fuzz/oracles/unsubscribe_token.rs"]
// The oracle's failed expectations are its findings.
#[allow(clippy::expect_used)]
mod unsubscribe_token_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_unsubscribe_token_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("unsubscribe_token") {
        // An `accepted_*` seed is a token the key issued; every other seed
        // (`refused_*`, and the `body_*` and `mint_*` inputs) opens none.
        let expected = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("accepted_"));
        assert_eq!(
            unsubscribe_token_oracle::check(&std::fs::read(&path).expect("read")),
            expected,
            "{}",
            path.display()
        );
        if expected {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no unsubscribe_token seed was accepted");
    assert!(refused > 0, "every unsubscribe_token seed was accepted");
}

/// The `chapter_request` oracle, shared with the fuzz target: an
/// Administrator's chapter edit is accepted exactly when it has the
/// documented shape and every chapter keeps the rules, and a pin exactly
/// when it names a known source kind and a bounded source id.
#[path = "../../../fuzz/oracles/chapter_request.rs"]
mod chapter_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_chapter_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("chapter_request") {
        if chapter_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no chapter_request seed was accepted");
    assert!(refused > 0, "every chapter_request seed was accepted");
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

/// The same conditional revision oracle the coverage-guided target runs.
#[path = "../../../fuzz/oracles/browse_revision.rs"]
mod browse_revision_oracle;

#[test]
fn fuzz_corpus_browse_revision_replays() {
    for path in corpus_files("browse_revision") {
        let data = std::fs::read(&path).expect("read conditional revision seed");
        assert_eq!(
            browse_revision_oracle::check(&data),
            !must_refuse(&path),
            "{}",
            path.display(),
        );
    }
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
/// past the cap, a wrong echo and a short reply. `UPDATE_FUZZ_SEEDS=1`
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

/// The `personal_request` oracle, shared with the fuzz target: a review
/// object or personal-sync body is accepted exactly when it has the
/// documented shape and limits.
#[path = "../../../fuzz/oracles/personal_request.rs"]
mod personal_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_personal_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("personal_request") {
        if personal_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no personal_request seed was accepted");
    assert!(refused > 0, "every personal_request seed was accepted");
}
