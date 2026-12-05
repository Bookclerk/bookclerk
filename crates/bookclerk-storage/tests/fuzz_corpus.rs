//! Replays the checked-in `cloudflare_api` fuzz corpus in PR CI (no
//! libFuzzer required), so a Cloudflare API reply that once broke a parser
//! stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

/// Regular files directly under `fuzz/corpus/<target>/`, canonicalized and
/// confined to that directory.
fn corpus_files(target: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus")
        .join(target)
        .canonicalize()
        .expect("canonicalize corpus");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| path.starts_with(&dir) && path.is_file())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus for {target}");
    files
}

#[path = "../../../fuzz/oracles/cloudflare_api.rs"]
mod cloudflare_api_oracle;

#[test]
fn fuzz_corpus_cloudflare_api_holds_the_oracle() {
    for path in corpus_files("cloudflare_api") {
        let data = std::fs::read(&path).expect("read");
        cloudflare_api_oracle::check(&data);
    }
}

/// Whether the reader byte 0 picks accepts one `cloudflare_api` seed.
fn cloudflare_seed_reads(name: &str) -> bool {
    use bookclerk_storage::cloudflare_api as api;
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/cloudflare_api")
        .join(name);
    let data = std::fs::read(&path).expect("read seed");
    let (&selector, rest) = data.split_first().expect("non-empty seed");
    match selector % 12 {
        0 => api::parse_envelope(rest).is_ok(),
        1 => api::parse_accounts(rest).is_ok(),
        2 => api::parse_bucket_created(rest).is_ok(),
        3 => api::find_permission_group(rest, api::BUCKET_ITEM_WRITE).is_ok_and(|g| g.is_some()),
        4 => api::parse_minted_token(rest).is_ok(),
        6 => api::find_d1_database(rest, "books").is_ok_and(|d| d.is_some()),
        7 => api::parse_d1_created(rest).is_ok(),
        8 => api::check_d1_database_name(std::str::from_utf8(rest).expect("utf-8")).is_ok(),
        9 => api::find_permission_group(rest, api::D1_WRITE).is_ok_and(|g| g.is_some()),
        10 => api::parse_d1_export(rest).is_ok(),
        11 => api::parse_d1_jurisdiction(rest).is_ok(),
        _ => api::check_bucket_name(std::str::from_utf8(rest).expect("utf-8")).is_ok(),
    }
}

#[test]
fn cloudflare_api_seeds_mean_what_they_say() {
    for name in [
        "envelope_ok",
        "accounts_one",
        "accounts_two",
        "bucket_created",
        "bucket_owned",
        "groups_found",
        "token_minted",
        "bucket_name_ok",
        "d1_list_found",
        "d1_created",
        "d1_name_ok",
        "d1_group_found",
        "d1_export_complete",
        "d1_export_active",
        "d1_export_error",
        "d1_info_eu",
        "d1_info_none",
    ] {
        assert!(cloudflare_seed_reads(name), "{name} reads");
    }
    for name in [
        "envelope_refused",
        "envelope_array",
        "envelope_long_message",
        "accounts_bad_id",
        "bucket_forbidden",
        "groups_missing",
        "groups_bad_id",
        "token_bad_value",
        "token_no_id",
        "bucket_name_upper",
        "bucket_name_hyphen_end",
        "bucket_name_short",
        "d1_list_missing",
        "d1_list_bad_uuid",
        "d1_created_no_uuid",
        "d1_create_limit",
        "d1_name_upper",
        "d1_name_underscore_start",
        "d1_export_foreign_host",
        "d1_export_userinfo",
        "d1_export_no_bookmark",
        "d1_info_bad_jurisdiction",
    ] {
        assert!(!cloudflare_seed_reads(name), "{name} is refused");
    }
}
