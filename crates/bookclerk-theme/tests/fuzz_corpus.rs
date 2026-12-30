//! Replays the checked-in `theme_package` fuzz corpus in PR CI (no libFuzzer
//! required), so a theme file that once broke the reader stays fixed
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.
// Test code: a failed assertion or a missing file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use bookclerk_theme::Theme;

#[path = "../../../fuzz/oracles/theme_package.rs"]
mod oracle;

/// The repository's root.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A selector byte and a file.
fn input(selector: u8, file: &[u8]) -> Vec<u8> {
    let mut out = vec![selector];
    out.extend_from_slice(file);
    out
}

/// The generated seeds: each reader once with a file it accepts, and once
/// with one it refuses.
fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let example = |path: &str| std::fs::read(repository().join("examples").join(path)).unwrap();
    let room = example("plugins-theme-reading-room/theme.json");
    let harbor = example("plugins-theme-harbor/theme.json");
    let logo = example("plugins-theme-reading-room/assets/logo.png");
    let mut broken_sum = logo.clone();
    broken_sum[30] ^= 1;
    let mut trailing = logo.clone();
    trailing.extend_from_slice(b"<script>");
    vec![
        ("document_empty", input(0, br#"{"schemaVersion":1}"#)),
        ("document_logos", input(0, &room)),
        ("document_email", input(0, &harbor)),
        (
            "document_css_in_color",
            input(
                0,
                br##"{"schemaVersion":1,"light":{"accent":"#fff;}body{background:url(//x)"}}"##,
            ),
        ),
        (
            "document_css_in_font",
            input(
                0,
                br#"{"schemaVersion":1,"typography":{"body":["x';}@import '//x","serif"]}}"#,
            ),
        ),
        (
            "document_logo_outside",
            input(
                0,
                br#"{"schemaVersion":1,"logos":{"light":"../../master.key","alt":"x"}}"#,
            ),
        ),
        ("logo", input(1, &logo)),
        ("logo_trailing_bytes", input(1, &trailing)),
        ("logo_checksum_corrected", input(2, &broken_sum)),
        (
            "frozen_classic",
            input(3, Theme::classic().to_json().as_bytes()),
        ),
        (
            "frozen_spaced",
            input(3, format!(" {}", Theme::classic().to_json()).as_bytes()),
        ),
    ]
}

#[test]
fn the_corpus_replays_clean() {
    let corpus = repository().join("fuzz/corpus/theme_package");
    for (name, bytes) in seeds() {
        let path = corpus.join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::create_dir_all(&corpus).unwrap();
            std::fs::write(&path, &bytes).unwrap();
        }
        assert!(
            std::fs::read(&path).unwrap() == bytes,
            "{name} is stale; run UPDATE_FUZZ_SEEDS=1 cargo test -p bookclerk-theme"
        );
    }
    let mut files = 0;
    for entry in std::fs::read_dir(&corpus).unwrap() {
        oracle::check(&std::fs::read(entry.unwrap().path()).unwrap());
        files += 1;
    }
    assert!(files >= seeds().len());
}

/// The oracle must reach its deeper checks, or it proves nothing.
#[test]
fn the_good_seeds_are_accepted() {
    use bookclerk_theme::{Logo, ThemeSource};
    for (name, bytes) in seeds() {
        let file = &bytes[1..];
        let accepted = match name {
            "document_empty" | "document_logos" | "document_email" => {
                ThemeSource::parse(file).is_ok()
            }
            "logo" => Logo::new(file.to_vec()).is_ok(),
            "logo_checksum_corrected" | "logo_trailing_bytes" => Logo::new(file.to_vec()).is_err(),
            "document_css_in_color" | "document_css_in_font" | "document_logo_outside" => {
                ThemeSource::parse(file).is_err()
            }
            _ => true,
        };
        assert!(accepted, "{name}");
    }
}
