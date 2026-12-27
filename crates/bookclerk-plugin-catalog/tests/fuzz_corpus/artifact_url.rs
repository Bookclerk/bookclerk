//! Replays the checked-in `artifact_url` fuzz corpus in PR CI (no
//! libFuzzer required), so a package address that once got past the host's
//! check stays refused (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds; without it the test
//! fails when a generated seed no longer matches its file.

use std::path::{Path, PathBuf};

use bookclerk_plugin_catalog::{check_remote_url, ArtifactSource};

#[path = "../../../../fuzz/oracles/artifact_url.rs"]
mod oracle;

/// `fuzz/corpus/artifact_url`.
fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/artifact_url")
}

/// URL seeds: file name, text, and whether the host may fetch it.
const URLS: &[(&str, &str, bool)] = &[
    (
        "url_https",
        "https://registry.example/packages/p-1.0.0.tar.gz",
        true,
    ),
    (
        "url_https_port",
        "https://registry.example:8443/p.tar.gz?v=1#x",
        true,
    ),
    ("url_https_no_slashes", "https:registry.example/p", true),
    (
        "url_https_shouted",
        " HTTPS:\\\\Registry.Example\\p\n",
        true,
    ),
    ("url_https_empty_user", "https://@registry.example/p", true),
    ("url_loopback_v4", "http://127.0.0.1:4873/p.tar.gz", true),
    ("url_loopback_v4_short", "http://127.1/p", true),
    ("url_loopback_v6", "http://[::1]:4873/p.tar.gz", true),
    ("url_loopback_name", "http://localhost/p.tar.gz", true),
    ("url_http_remote", "http://registry.example/p", false),
    (
        "url_http_loopback_prefix",
        "http://127.0.0.1.evil.example/p",
        false,
    ),
    (
        "url_http_localhost_prefix",
        "http://localhost.evil.example/p",
        false,
    ),
    (
        "url_http_localhost_user",
        "http://localhost@evil.example/p",
        false,
    ),
    (
        "url_http_localhost_password",
        "http://localhost:80@evil.example/p",
        false,
    ),
    (
        "url_http_backslash",
        "http://evil.example\\@localhost/p",
        false,
    ),
    ("url_http_other_loopback", "http://127.0.0.2/p", false),
    ("url_http_mapped", "http://[::ffff:127.0.0.1]/p", false),
    ("url_https_user", "https://user@registry.example/p", false),
    (
        "url_https_password",
        "https://:secret@registry.example/p",
        false,
    ),
    ("url_https_no_host", "https://", false),
    ("url_ftp", "ftp://localhost/p", false),
    ("url_file", "file:///etc/passwd", false),
    ("url_path", "/etc/passwd", false),
    ("url_data", "data:application/gzip;base64,H4sI", false),
];

/// Coordinate seeds: file name, text, and who it says named the URL.
const COORDINATES: &[(&str, &str, ArtifactSource)] = &[
    ("coordinate_empty", "", ArtifactSource::LocalFiles),
    (
        "coordinate_local",
        "local:/srv/p.tar.gz",
        ArtifactSource::LocalFiles,
    ),
    (
        "coordinate_index_file",
        "registry:file:///srv/index.json#a@1.0.0",
        ArtifactSource::LocalFiles,
    ),
    (
        "coordinate_index_path",
        "registry:/srv/index.json#a@1.0.0",
        ArtifactSource::LocalFiles,
    ),
    (
        "coordinate_index_https",
        "registry:https://registry.example/index.json#a@1.0.0",
        ArtifactSource::Registry,
    ),
    (
        "coordinate_index_no_slashes",
        "registry:https:registry.example/index.json#a@1.0.0",
        ArtifactSource::Registry,
    ),
    (
        "coordinate_index_shouted_file",
        "registry:FILE:///srv/index.json#a@1.0.0",
        ArtifactSource::Registry,
    ),
    (
        "coordinate_npm",
        "npm:@pub/bookclerk-plugin-source-example@1.0.0",
        ArtifactSource::Registry,
    ),
    (
        "coordinate_cargo",
        "cargo:bookclerk-plugin-source-example@1.0.0",
        ArtifactSource::Registry,
    ),
    (
        "coordinate_pypi",
        "pypi:bookclerk-plugin-source-example==1.0.0",
        ArtifactSource::Registry,
    ),
    ("coordinate_none", "/srv/p.tar.gz", ArtifactSource::Registry),
];

/// Every generated seed: the selector byte, then the text.
fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let seed = |kind: u8, text: &str| {
        let mut bytes = vec![kind];
        bytes.extend_from_slice(text.as_bytes());
        bytes
    };
    let urls = URLS.iter().map(|(name, text, _)| (*name, seed(0, text)));
    let coordinates = COORDINATES
        .iter()
        .map(|(name, text, _)| (*name, seed(1, text)));
    urls.chain(coordinates).collect()
}

#[test]
fn generated_seeds_are_current() {
    for (name, bytes) in seeds() {
        let path = corpus_dir().join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            std::fs::write(&path, &bytes).expect("write seed");
        }
        assert_eq!(
            std::fs::read(&path).expect("read seed"),
            bytes,
            "{} is stale; rerun with UPDATE_FUZZ_SEEDS=1",
            path.display()
        );
    }
}

#[test]
fn the_seeds_are_decided_as_they_say() {
    for (name, text, fetched) in URLS {
        assert_eq!(check_remote_url(text).is_ok(), *fetched, "{name}: {text:?}");
    }
    for (name, text, source) in COORDINATES {
        assert_eq!(
            ArtifactSource::of_coordinate(text),
            *source,
            "{name}: {text:?}"
        );
    }
}

#[test]
fn fuzz_corpus_artifact_url_holds_invariants() {
    let mut replayed = 0;
    for entry in std::fs::read_dir(corpus_dir()).expect("fuzz corpus") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            oracle::check(&std::fs::read(&path).expect("read"));
            replayed += 1;
        }
    }
    assert!(replayed >= seeds().len(), "corpus files are missing");
}
