//! Tests for [`DescribeRecord`](super::DescribeRecord).

use std::path::Path;

use super::*;

/// A record at `path` with the stamp `stamp`.
fn record(dir: &Path, stamp: &str) -> DescribeRecord {
    DescribeRecord {
        path: dir.join(RECORD_DIR).join("one.json"),
        stamp: stamp.to_string(),
    }
}

/// A describe answer that names `name`.
fn describe(name: &str) -> PluginDescribe {
    PluginDescribe {
        id: "shop".into(),
        display_name: Some(name.into()),
        ..PluginDescribe::default()
    }
}

/// A minimal `plugin.toml`.
const MANIFEST: &str = r#"
api_version = 3
id = "shop"
runtime = "native"
command = "./shop"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
"#;

/// [`MANIFEST`], parsed.
fn manifest() -> crate::PluginManifest {
    crate::PluginManifest::parse(MANIFEST).unwrap()
}

/// The stamp part of the install at `root`, as discovery finds it now.
fn install(root: &Path) -> String {
    let plugin = DiscoveredPlugin::new(manifest(), root.into(), root.join("dist/main.js"));
    let mut hasher = Sha256::new();
    hash_install(&mut hasher, &plugin).unwrap();
    hex::encode(hasher.finalize())
}

#[tokio::test]
async fn a_record_answers_only_under_its_own_stamp() {
    let dir = tempfile::tempdir().unwrap();
    let kept = record(dir.path(), "a");
    assert_eq!(kept.read().await, None);
    kept.keep(&describe("Shop")).await;
    assert_eq!(kept.read().await, Some(describe("Shop")));
    // Another install, build, configuration or grant.
    assert_eq!(record(dir.path(), "b").read().await, None);

    kept.keep(&describe("New shop")).await;
    assert_eq!(kept.read().await, Some(describe("New shop")));
    assert_eq!(
        std::fs::read_dir(dir.path().join(RECORD_DIR))
            .unwrap()
            .count(),
        1,
        "no staged file stays behind"
    );

    kept.forget().await;
    assert_eq!(kept.read().await, None);
    kept.forget().await;
}

#[tokio::test]
async fn a_damaged_record_is_a_miss_and_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let kept = record(dir.path(), "a");
    kept.keep(&describe("Shop")).await;
    std::fs::write(&kept.path, b"{\"stamp\":\"a\"").unwrap();
    assert_eq!(kept.read().await, None);
    kept.keep(&describe("Shop")).await;
    assert_eq!(kept.read().await, Some(describe("Shop")));
}

/// A build that keeps every path, size and time is still told apart from
/// the one it replaced in the same folder.
#[test]
fn the_stamp_follows_what_the_files_hold() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::File::options()
            .append(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
    };
    write("plugin.toml", "id = \"shop\"");
    std::fs::create_dir(root.join("dist")).unwrap();
    write("dist/main.js", "one");
    let first = install(root);
    assert_eq!(first, install(root));

    write("dist/main.js", "two");
    let rebuilt = install(root);
    assert_ne!(first, rebuilt);

    write("dist/extra.js", "");
    assert_ne!(rebuilt, install(root));
}

#[test]
fn an_install_that_was_not_hashed_is_not_stamped() {
    let dir = tempfile::tempdir().unwrap();
    let plugin = DiscoveredPlugin::for_test(manifest(), dir.path().into(), dir.path().into());
    assert_eq!(hash_install(&mut Sha256::new(), &plugin), None);
}

/// Unpacking an image or archive rounds a file's time to the second, and the
/// records shipped beside the binary still count.
#[test]
fn the_host_stamp_survives_a_packed_modification_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host");
    std::fs::write(&path, "binary").unwrap();
    let stamp = |nanos: u64| {
        std::fs::File::options()
            .append(true)
            .open(&path)
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_nanos(nanos))
            .unwrap();
        let mut hasher = Sha256::new();
        hash_binary(&mut hasher, &std::fs::metadata(&path).unwrap()).unwrap();
        hex::encode(hasher.finalize())
    };
    let built = stamp(5_300_000_000);
    assert_eq!(built, stamp(5_000_000_000));
    assert_ne!(built, stamp(6_000_000_000));
}
