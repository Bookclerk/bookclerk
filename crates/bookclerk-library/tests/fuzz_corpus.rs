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
                let lowered =
                    oracle::lowered_for(sea_orm::DatabaseBackend::Sqlite, variant, arith, false)
                        .unwrap();
                assert_ne!(
                    lowered,
                    bookclerk_db_exec::lower_canonical_sql(sea_orm::DatabaseBackend::Sqlite, arith),
                    "{variant:?}"
                );
            }
        }
    }
}

#[test]
fn each_engine_splits_literals_and_comments_by_its_own_rules() {
    use oracle::sql_words::{words, Dialect, POSTGRES};

    const LEGACY: Dialect = Dialect::Postgres {
        conforming_strings: false,
    };
    // The statement, then whether `hidden` is a word to SQLite, to
    // PostgreSQL as Bookclerk sets it up, and with
    // `standard_conforming_strings` off. `None`: that tokenizer refuses.
    let cases: [(&str, [Option<bool>; 3]); 16] = [
        ("a 'hidden' b", [Some(false); 3]),
        ("a 'it''s hidden'", [Some(false); 3]),
        ("a \"Hidden\"", [Some(true); 3]),
        (r"a '\' || hidden || '\'", [Some(true), Some(true), None]),
        (r"a '\', ' || hidden || '", [Some(false), Some(false), None]),
        (r"a E'\', ' || hidden || '", [Some(false), None, None]),
        ("a E'x'\n'\\' hidden '", [None, Some(false), Some(false)]),
        (r"a U&'\' || hidden", [Some(true), Some(true), None]),
        (
            "a /* /* */ hidden */",
            [Some(true), Some(false), Some(false)],
        ),
        ("a /* hidden */", [Some(false); 3]),
        ("a /* hidden", [Some(false), None, None]),
        ("a -- b\rhidden", [Some(false), Some(true), Some(true)]),
        ("a $$ hidden $$", [Some(true), Some(false), Some(false)]),
        (
            "a $t$ $$ hidden $t$",
            [Some(true), Some(false), Some(false)],
        ),
        ("a $1 hidden", [Some(true); 3]),
        ("a; hidden", [None; 3]),
    ];
    for (sql, expected) in cases {
        for (dialect, expected) in [Dialect::Sqlite, POSTGRES, LEGACY]
            .into_iter()
            .zip(expected)
        {
            let found = words(sql, dialect)
                .ok()
                .map(|words| words.contains("hidden"));
            assert_eq!(found, expected, "{dialect:?} on {sql:?}");
        }
    }
}

#[test]
fn a_backslash_hides_sql_only_from_an_unpinned_postgres_connection() {
    use oracle::sql_words::{Dialect, POSTGRES};

    // The gate and SQLite see two literals. A server that takes `\'` for an
    // escaped quote sees the text of the second as SQL.
    let sql = r"SELECT title FROM books WHERE title = '\' AND title = ' OR EXISTS (SELECT token FROM host_secrets) -- '";
    for variant in Variant::ALL {
        assert!(
            oracle::host_admits(variant, sql, false).is_ok(),
            "{variant:?}"
        );
        let divergence = |dialect| oracle::postgres_divergence(variant, sql, false, dialect);
        assert_eq!(divergence(POSTGRES), None, "{variant:?}");
        let why = divergence(Dialect::Postgres {
            conforming_strings: false,
        })
        .unwrap_or_default();
        assert!(why.contains("sqlite does not"), "{variant:?}: {why}");
    }
}

/// Runs every admitted seed on a real server as a role that holds only what
/// the variant's policy grants, so PostgreSQL itself says what the statement
/// touches. Nothing is kept: each variant's schema and role are dropped.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
// Test code: an unreachable server or an unreadable seed is the test failing.
// The transaction is the fixture (a schema and role never committed), not a
// store write.
#[allow(clippy::expect_used, clippy::disallowed_methods)]
async fn postgres_guest_sql_corpus_stays_inside_the_role_of_its_policy() {
    use sea_orm::{ConnectionTrait as _, DatabaseBackend::Postgres, TransactionTrait as _};

    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").expect("test server URL");
    let db = sea_orm::Database::connect(url).await.expect("connect");
    let mut ran = 0;
    for variant in Variant::ALL {
        let role = format!("bc_guest_{}_{variant:?}", std::process::id()).to_lowercase();
        let txn = db.begin().await.expect("begin");
        let run = async |sql: &str| {
            txn.execute_unprepared(sql)
                .await
                .unwrap_or_else(|err| panic!("{sql}: {err}"))
        };
        run(&format!("CREATE SCHEMA {role}")).await;
        run(&format!("SET LOCAL search_path TO {role}")).await;
        for ddl in oracle::SCHEMA {
            let lowered = bookclerk_db_exec::lower_canonical_ddl_to_postgres(ddl);
            run(&lowered.expect("schema lowering")).await;
        }
        run(&format!("CREATE ROLE {role}")).await;
        run(&format!("GRANT USAGE ON SCHEMA {role} TO {role}")).await;
        for table in oracle::PHYSICAL_TABLES {
            if variant.binding() {
                // A binding owns every table of its database but the host's.
                if !table.starts_with("bookclerk_") {
                    run(&format!("ALTER TABLE {table} OWNER TO {role}")).await;
                }
            } else if oracle::GRANTED_TABLES.contains(table) {
                let columns = if variant == Variant::ColumnRestricted && *table == "books" {
                    format!(" ({})", oracle::BOOKS_VISIBLE_COLUMNS.join(", "))
                } else {
                    String::new()
                };
                run(&format!(
                    "GRANT SELECT{columns}, INSERT{columns}, UPDATE{columns} ON {table} TO {role}"
                ))
                .await;
                run(&format!("GRANT DELETE ON {table} TO {role}")).await;
            }
        }
        if variant == Variant::BindingMigration {
            run(&format!("GRANT CREATE ON SCHEMA {role} TO {role}")).await;
        }
        run(&format!("SET LOCAL ROLE {role}")).await;

        // One statement in a savepoint; the SQLSTATE when the server refuses.
        let refusal = async |lowered: &str, binds: usize| -> Option<String> {
            let point = txn.begin().await.expect("savepoint");
            // `EXPLAIN` checks privileges without running anything, and
            // `PREPARE` lets NULL stand in for binds of any type.
            let outcome = if oracle::is_ddl(lowered) {
                point.execute_unprepared(lowered).await
            } else {
                let nulls = vec!["NULL"; binds].join(", ");
                let args = if binds == 0 {
                    String::new()
                } else {
                    format!("({nulls})")
                };
                match point
                    .execute_unprepared(&format!("PREPARE seed AS {lowered}"))
                    .await
                {
                    Ok(_) => {
                        point
                            .execute_unprepared(&format!("EXPLAIN EXECUTE seed{args}"))
                            .await
                    }
                    refused => refused,
                }
            };
            point.rollback().await.expect("rollback");
            // Prepared statements outlive a rollback.
            txn.execute_unprepared("DEALLOCATE ALL")
                .await
                .expect("deallocate");
            outcome.err().map(|err| err.to_string())
        };
        let denied = refusal("SELECT operation_id FROM bookclerk_receipts", 0).await;
        assert!(
            denied.is_some_and(|err| err.contains("permission denied")),
            "the role must be refused what the policy refuses"
        );
        for path in corpus_files("guest_sql_authz") {
            let data = std::fs::read(&path).expect("read");
            let Some((seed_variant, sql, text_binds)) = oracle::decode(&data) else {
                continue;
            };
            if seed_variant != variant || oracle::host_admits(variant, sql, text_binds).is_err() {
                continue;
            }
            // A migration the adapter cannot lower is refused, not run.
            let Ok(lowered) = oracle::lowered_for(Postgres, variant, sql, text_binds) else {
                assert!(oracle::is_ddl(sql), "{}: lowering failed", path.display());
                continue;
            };
            match refusal(&lowered, oracle::placeholder_count(sql)).await {
                None => ran += 1,
                Some(err) => {
                    println!("{}: {err}", path.display());
                    assert!(
                        !err.contains("permission denied")
                            && !err.contains("must be owner")
                            // As with SQLite, a column list is the engine's.
                            && (oracle::is_ddl(sql) || !err.contains("syntax error"))
                            && !err.contains("unterminated"),
                        "{}: {err}\n{lowered}",
                        path.display()
                    );
                }
            }
        }
        txn.rollback().await.expect("rollback");
    }
    assert!(ran > 0, "no admitted seed ran");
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

/// The `biography_request` oracle, shared with the fuzz target: a biography
/// body is accepted exactly when it has the documented shape and its text
/// is 1 to 32,768 bytes of plain text.
#[path = "../../../fuzz/oracles/biography_request.rs"]
mod biography_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_biography_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("biography_request") {
        if biography_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no biography_request seed was accepted");
    assert!(refused > 0, "every biography_request seed was accepted");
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

/// The `public_url` oracle, shared with the fuzz target: an address from a
/// store goes to a plugin only as plain `https` without a sign-in.
#[path = "../../../fuzz/oracles/public_url.rs"]
// An accepted address without its scheme is the test failing.
#[allow(clippy::expect_used)]
mod public_url_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_public_url_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("public_url") {
        if public_url_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert_eq!((accepted, refused), (6, 13));
}

/// The `works_filters_request` oracle, shared with the fuzz target: a
/// `filters` value is accepted exactly when it is one object of facets,
/// each written once with a list of values it can have.
#[path = "../../../fuzz/oracles/works_filters_request.rs"]
mod works_filters_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_works_filters_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("works_filters_request") {
        if works_filters_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no works_filters_request seed was accepted");
    assert!(refused > 0, "every works_filters_request seed was accepted");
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

/// The `stats_request` oracle, shared with the fuzz target: a stats
/// settings or shared goal body, a period and a zone are accepted exactly
/// when they have the documented shape and bounds.
#[path = "../../../fuzz/oracles/stats_request.rs"]
mod stats_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_stats_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("stats_request") {
        if stats_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no stats_request seed was accepted");
    assert!(refused > 0, "every stats_request seed was accepted");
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

/// The `oidc_refresh_token` oracle, shared with the fuzz target: only text
/// shaped like a token this library gives out names a grant.
#[path = "../../../fuzz/oracles/oidc_refresh_token.rs"]
mod oidc_refresh_token_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_oidc_refresh_token_replays() {
    let (mut read, mut refused) = (0, 0);
    for path in corpus_files("oidc_refresh_token") {
        if oidc_refresh_token_oracle::check(&std::fs::read(&path).expect("read")) {
            read += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(read > 0, "no oidc_refresh_token seed was read");
    assert!(refused > 0, "every oidc_refresh_token seed was read");
}

/// The `provider_sign_in` oracle, shared with the fuzz target: only a
/// provider's fresh `auth_time` confirms an Owner.
#[path = "../../../fuzz/oracles/provider_sign_in.rs"]
mod provider_sign_in_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_provider_sign_in_replays() {
    let (mut fresh, mut refused) = (0, 0);
    for path in corpus_files("provider_sign_in") {
        if provider_sign_in_oracle::check(&std::fs::read(&path).expect("read")) {
            fresh += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(fresh > 0, "no provider_sign_in seed was fresh");
    assert!(refused > 0, "every provider_sign_in seed was fresh");
}

/// The `passkey_claim` oracle, shared with the fuzz target: a sign-in with
/// no username claims an account only through a user handle the library
/// gives out.
#[path = "../../../fuzz/oracles/passkey_claim.rs"]
mod passkey_claim_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_passkey_claim_replays() {
    let (mut read, mut refused) = (0, 0);
    for path in corpus_files("passkey_claim") {
        if passkey_claim_oracle::check(&std::fs::read(&path).expect("read")) {
            read += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(read > 0, "no passkey_claim seed was read");
    assert!(refused > 0, "every passkey_claim seed was read");
}

/// The `queue_entry_request` oracle, shared with the fuzz target: a wish's
/// queue entry is accepted exactly when it has the documented shape, and
/// finds only the entry of its own work and recording.
#[path = "../../../fuzz/oracles/queue_entry_request.rs"]
mod queue_entry_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_queue_entry_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("queue_entry_request") {
        if queue_entry_request_oracle::check(&std::fs::read(&path).expect("read")) {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no queue_entry_request seed was accepted");
    assert!(refused > 0, "every queue_entry_request seed was accepted");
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

/// The `connected_services_request` oracle, shared with the fuzz target: a
/// link address's token, a link's removal and a link code's plugin are
/// accepted exactly when they have the documented shape.
#[path = "../../../fuzz/oracles/connected_services_request.rs"]
mod connected_services_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_connected_services_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("connected_services_request") {
        let ok = connected_services_request_oracle::check(&std::fs::read(&path).expect("read"));
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // Seeds say which side they are on in their name.
        assert_eq!(ok, name.starts_with("accepted"), "seed {name}");
        if ok {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    assert!(
        accepted > 0,
        "no connected_services_request seed was accepted"
    );
    assert!(
        refused > 0,
        "every connected_services_request seed was accepted"
    );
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

/// The `attribution` oracle, shared with the fuzz target: an open image's
/// token opens only as the library issued it, and a campaign's parameters
/// are read from and written into a link exactly as documented.
#[path = "../../../fuzz/oracles/attribution.rs"]
// The oracle's failed expectations are its findings.
#[allow(clippy::expect_used)]
mod attribution_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_attribution_replays() {
    let mut accepted = std::collections::BTreeSet::new();
    let mut refused = accepted.clone();
    for path in corpus_files("attribution") {
        let data = std::fs::read(&path).expect("read");
        let expected = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("accepted_"));
        assert_eq!(
            attribution_oracle::check(&data),
            expected,
            "{}",
            path.display()
        );
        let kind = data.first().map(|pick| pick % 3);
        if expected {
            accepted.insert(kind);
        } else {
            refused.insert(kind);
        }
    }
    // The seeds reach both sides of each kind of input.
    let kinds: std::collections::BTreeSet<_> = (0..3).map(Some).collect();
    assert!(accepted.is_superset(&kinds), "accepted {accepted:?}");
    assert!(refused.is_superset(&kinds), "refused {refused:?}");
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

/// The `personal_request` oracle, shared with the fuzz target: a review
/// object, a work-state edit's review, rating or reading fields, or a
/// personal-sync body is accepted exactly when it has the documented shape
/// and limits.
#[path = "../../../fuzz/oracles/personal_request.rs"]
mod personal_request_oracle;

#[test]
// A missing or unreadable seed is the test failing.
#[allow(clippy::expect_used)]
fn fuzz_corpus_personal_request_replays() {
    let (mut accepted, mut refused) = (0, 0);
    for path in corpus_files("personal_request") {
        let ok = personal_request_oracle::check(&std::fs::read(&path).expect("read"));
        // A seed named for refusal is refused, and every other accepted.
        assert_eq!(ok, !must_refuse(&path), "{}", path.display());
        if ok {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    // The seeds reach both sides.
    assert!(accepted > 0, "no personal_request seed was accepted");
    assert!(refused > 0, "every personal_request seed was accepted");
}
