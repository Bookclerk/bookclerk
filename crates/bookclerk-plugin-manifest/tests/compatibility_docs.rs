//! Keeps `docs/plugins/compatibility.md` in step with the manifest.
//!
//! The page tells plugin authors what each manifest key and entrypoint does on
//! the pinned `workerd`, and names the test behind each row. This fails when a
//! key or entrypoint is missing from the page, or when a test it names is gone.

// Test code: expect and panics on a broken tree are the failure report.
#![allow(clippy::expect_used, clippy::panic, clippy::missing_panics_doc)]

use std::path::{Path, PathBuf};

use bookclerk_plugin_manifest::{PluginManifest, ALL_ENTRYPOINTS};

/// The documentation page, relative to the repository root.
const PAGE: &str = "docs/plugins/compatibility.md";

/// Repository root, two levels above this crate.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The page's text.
///
/// # Panics
///
/// When the page cannot be read.
fn page() -> String {
    std::fs::read_to_string(repo_root().join(PAGE)).expect("read the compatibility page")
}

/// Text of one `## heading` section, up to the next one.
///
/// # Panics
///
/// When the page has no such section.
fn section<'a>(page: &'a str, heading: &str) -> &'a str {
    let start = page
        .find(&format!("\n## {heading}\n"))
        .unwrap_or_else(|| panic!("{PAGE} has no `{heading}` section"));
    let body = &page[start + 1..];
    body.find("\n## ").map_or(body, |end| &body[..end])
}

/// Top-level `plugin.toml` keys, as the parser names them when it refuses an
/// unknown one.
///
/// # Panics
///
/// When an unknown key is accepted, or the error no longer lists the keys.
fn top_level_keys() -> Vec<String> {
    let error = PluginManifest::parse("not_a_manifest_key = 1\n")
        .expect_err("unknown keys are refused")
        .to_string();
    let (_, expected) = error
        .split_once("expected one of ")
        .expect("the error lists the known keys");
    let keys: Vec<String> = expected
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect();
    assert!(keys.contains(&"api_version".to_string()), "{error}");
    keys
}

#[test]
fn every_manifest_key_has_a_row() {
    let page = page();
    let keys = section(&page, "Manifest keys");
    let missing: Vec<String> = top_level_keys()
        .into_iter()
        .filter(|key| !keys.contains(&format!("`{key}`")))
        .collect();
    assert!(missing.is_empty(), "{PAGE} lists no row for {missing:?}");
}

#[test]
fn every_entrypoint_has_a_row() {
    let page = page();
    let entrypoints = section(&page, "Entrypoints");
    for entrypoint in ALL_ENTRYPOINTS {
        let name = entrypoint.wire_name();
        assert!(
            entrypoints.contains(&format!("`{name}`")),
            "{PAGE} lists no row for the `{name}` entrypoint"
        );
    }
}

#[test]
fn every_named_test_exists() {
    let page = page();
    let mut checked = 0;
    for link in page.split("[`").skip(1) {
        let Some((name, rest)) = link.split_once("`](../../") else {
            continue;
        };
        let (path, _) = rest.split_once(')').expect("a closed link");
        let source = std::fs::read_to_string(repo_root().join(path))
            .unwrap_or_else(|err| panic!("{PAGE} links `{path}`: {err}"));
        let found = path.ends_with(name)
            || source.contains(&format!("fn {name}("))
            || source.contains(&format!("def {name}("));
        assert!(found, "{PAGE} names `{name}`, which `{path}` does not have");
        checked += 1;
    }
    assert!(checked > 0, "{PAGE} links no tests");
}
