//! Shared oracle for the `package_registry` fuzz target and the
//! `bookclerk-plugin-catalog` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Before a plugin is installed, a registry anyone can publish to says what
//! the package is, which versions it has, and where its archive is and what
//! it hashes to. The host reads those answers itself. The first byte picks
//! the registry and the answer; the next line is the version asked for, and
//! the rest the answer. A `.crate` is given as its `Cargo.toml` (packed
//! here) or as the tar inside its gzip.
//!
//! - A manifest that may be installed is of the schema this host knows, not
//!   yanked, recorded as the package asked for, and names at least one
//!   archive, each with an address, a program and a whole SHA-256.
//! - It is the one the registry holds for exactly the version asked for.
//! - The manifest address a PyPI project names is `https`, or `http` to
//!   this host, and carries no password.
//! - A version offered as an update is one the registry lists and is newer.

use std::io::Write as _;

use bookclerk_plugin_catalog::{
    check_remote_url, newest_newer_than, parse_static_index, BookclerkPackageManifest,
    CargoAdapter, CatalogHit, NpmAdapter, PackageCoordinate, PypiAdapter, RegistryAdapter as _,
    RegistrySource, SearchQuery, StaticAdapter, Version,
};
use serde_json::Value;

/// Largest input worth checking, in bytes.
pub const MAX_INPUT_BYTES: usize = 32 * 1024;

/// The package asked for.
const NAME: &str = "bookclerk-plugin-source-example";

/// The coordinate of version `version` of [`NAME`] in `source`.
fn coordinate(source: RegistrySource, version: &str) -> PackageCoordinate {
    PackageCoordinate {
        source,
        name: NAME.to_owned(),
        version: version.to_owned(),
    }
}

/// Checks a manifest that may be installed, asked for as `asked`.
fn check_manifest(manifest: &BookclerkPackageManifest, asked: &PackageCoordinate) {
    assert_eq!(
        manifest.coordinate.as_ref(),
        Some(asked),
        "what was asked for"
    );
    let said = serde_json::to_value(manifest).expect("a manifest is JSON");
    assert_eq!(said["schema_version"], 1);
    assert_ne!(said["yanked"], true, "a yanked version is not installed");
    let artifacts = said["artifacts"].as_array().expect("a list");
    assert!(!artifacts.is_empty(), "something to install");
    for artifact in artifacts {
        let text = |key: &str| artifact[key].as_str().unwrap_or_default();
        assert!(!text("url").trim().is_empty(), "an address");
        assert!(!text("executable").trim().is_empty(), "a program");
        let digest = text("archive_sha256");
        assert_eq!(digest.len(), 64, "a whole digest");
        assert!(digest.bytes().all(|b| b"0123456789abcdef".contains(&b)));
    }
}

/// Checks that `manifest` is what `held` says, but for its coordinate.
fn check_held(manifest: &BookclerkPackageManifest, held: Option<&Value>) {
    let held: BookclerkPackageManifest =
        serde_json::from_value(held.expect("the version is there").clone()).expect("a manifest");
    let mut manifest = manifest.clone();
    manifest.coordinate.clone_from(&held.coordinate);
    assert_eq!(manifest, held, "the manifest of the version asked for");
}

/// Checks search hits: each names the package and version it shows.
fn check_hits(hits: &[CatalogHit], kind: &str) {
    for hit in hits {
        assert_eq!(hit.source_kind, kind);
        if let Some(coordinate) = &hit.coordinate {
            assert_eq!(coordinate.name, hit.package_name);
            assert_eq!(coordinate.version, hit.version);
        }
    }
}

/// Checks which of `versions` is offered to someone who has `have`.
fn check_update(have: &str, versions: &[String]) {
    let Some(newest) = newest_newer_than(have, versions.iter().map(String::as_str)) else {
        return;
    };
    assert!(versions.iter().any(|version| version == newest));
    if let (Some(have), Some(newest)) = (Version::parse(have), Version::parse(newest)) {
        assert!(newest > have, "{newest:?} is newer than {have:?}");
    }
}

/// `data`, gzipped.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    out.write_all(data).expect("write to memory");
    out.finish().expect("write to memory")
}

/// A tar of one file, `package/Cargo.toml`, holding `text`.
fn tar(text: &[u8]) -> Vec<u8> {
    let mut head = [0u8; 512];
    let mut put = |at: usize, field: &[u8]| head[at..at + field.len()].copy_from_slice(field);
    put(0, b"package/Cargo.toml");
    put(100, b"0000644\0");
    put(124, format!("{:011o}\0", text.len()).as_bytes());
    put(136, b"00000000000\0");
    put(148, b"        ");
    put(156, b"0");
    put(257, b"ustar\x0000");
    let sum: u32 = head.iter().map(|byte| u32::from(*byte)).sum();
    head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let padding = text.len().next_multiple_of(512) - text.len();
    [&head[..], text, &vec![0; padding + 1024]].concat()
}

/// Checks a `.crate`; `toml` is its `Cargo.toml` when that is known.
fn check_crate(version: &str, bytes: &[u8], toml: Option<&[u8]>) -> bool {
    let adapter = CargoAdapter::default();
    let asked = coordinate(
        RegistrySource::Cargo {
            registry_url: adapter.registry_url.clone(),
        },
        version,
    );
    let Ok(manifest) = adapter.parse_manifest(&asked, bytes) else {
        return false;
    };
    check_manifest(&manifest, &asked);
    if let Some(toml) = toml.and_then(|toml| std::str::from_utf8(toml).ok()) {
        assert!(toml.contains("bookclerk"), "the package's own metadata");
    }
    true
}

/// Checks npm's answers.
fn check_npm(version: &str, answer: &[u8]) -> bool {
    let adapter = NpmAdapter::default();
    if let Ok(hits) = adapter.parse_search(answer) {
        check_hits(&hits, "npm");
    }
    if let Ok(versions) = adapter.parse_versions(answer) {
        check_update(version, &versions);
    }
    let asked = coordinate(
        RegistrySource::Npm {
            registry_url: adapter.registry_url.clone(),
        },
        version,
    );
    let Ok(manifest) = adapter.parse_manifest(&asked, answer) else {
        return false;
    };
    check_manifest(&manifest, &asked);
    let said: Value = serde_json::from_slice(answer).expect("JSON");
    let held = said["versions"]
        .as_object()
        .and_then(|versions| versions.get(version))
        .and_then(|held| held.get("bookclerk"));
    check_held(&manifest, held);
    true
}

/// Checks PyPI's answers: a project's details, and the manifest they name.
fn check_pypi(version: &str, answer: &[u8]) -> bool {
    let adapter = PypiAdapter::default();
    if let Ok(hits) = adapter.parse_lookup(NAME, answer) {
        assert_eq!(hits.len(), 1);
        check_hits(&hits, "pypi");
    }
    if let Ok(versions) = adapter.parse_versions(answer) {
        check_update(version, &versions);
    }
    let named = adapter.parse_manifest_url(answer);
    if let Ok(url) = &named {
        let local = ["127.0.0.1", "[::1]", "localhost"].contains(&url.host_str().unwrap_or(""));
        assert!(
            url.scheme() == "https" || (url.scheme() == "http" && local),
            "{url}"
        );
        assert!(
            url.password().is_none() && url.username().is_empty(),
            "{url}"
        );
        assert!(check_remote_url(url.as_str()).is_ok(), "{url}");
    }
    let asked = coordinate(
        RegistrySource::Pypi {
            simple_url: adapter.base_url.clone(),
        },
        version,
    );
    let Ok(manifest) = adapter.parse_manifest(&asked, answer) else {
        return named.is_ok();
    };
    check_manifest(&manifest, &asked);
    check_held(
        &manifest,
        serde_json::from_slice::<Value>(answer).ok().as_ref(),
    );
    true
}

/// Checks a static index.
fn check_index(version: &str, document: &[u8]) -> bool {
    let Ok(index) = parse_static_index(document) else {
        return false;
    };
    let url = "https://registry.example/index.json";
    let adapter = StaticAdapter::from_index(url, index);
    let hits = adapter
        .search(&SearchQuery {
            text: None,
            limit: 100,
        })
        .expect("a parsed index is searched");
    check_hits(&hits, "registry");
    if let Ok(versions) = adapter.list_versions(NAME) {
        check_update(version, &versions);
    }
    let asked = coordinate(
        RegistrySource::Static {
            index_url: url.to_owned(),
        },
        version,
    );
    let Ok(manifest) = adapter.fetch_manifest(&asked) else {
        return false;
    };
    check_manifest(&manifest, &asked);
    let said: Value = serde_json::from_slice(document).expect("JSON");
    let package = said["packages"]
        .as_array()
        .and_then(|all| all.iter().find(|package| package["name"] == NAME));
    check_held(&manifest, package.and_then(|p| p["versions"].get(version)));
    true
}

/// Checks one input; returns whether the host took the answer: a manifest
/// it may install, or an address it may fetch one from.
///
/// # Panics
///
/// When an invariant above does not hold.
#[must_use]
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Some((mode, rest)) = data.split_first() else {
        return false;
    };
    let end = rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
    let version = String::from_utf8_lossy(&rest[..end]);
    let answer = rest.get(end + 1..).unwrap_or_default();
    match mode % 6 {
        0 => check_crate(&version, &gzip(&tar(answer)), Some(answer)),
        1 => check_crate(&version, &gzip(answer), None),
        2 => {
            let adapter = CargoAdapter::default();
            if let Ok(hits) = adapter.parse_search(answer) {
                for hit in &hits {
                    assert!(hit.package_name.starts_with("bookclerk-plugin-"));
                    assert!(hit.runtime.is_some(), "a kind and an id");
                }
                check_hits(&hits, "cargo");
            }
            if let Ok(versions) = adapter.parse_versions(answer) {
                check_update(&version, &versions);
            }
            false
        }
        3 => check_npm(&version, answer),
        4 => check_pypi(&version, answer),
        _ => check_index(&version, answer),
    }
}
