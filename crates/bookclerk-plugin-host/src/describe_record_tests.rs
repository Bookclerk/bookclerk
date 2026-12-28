//! Tests for [`DescribeRecord`](super::DescribeRecord).

use super::*;

/// A record at `path` with the stamp `stamp`.
fn record(dir: &Path, stamp: &str) -> DescribeRecord {
    DescribeRecord {
        path: dir.join(RECORD_DIR).join("one.json"),
        stamp: stamp.to_string(),
        settled: true,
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

/// The stamp part of the install at `root`.
fn install(root: &Path) -> String {
    let mut hasher = Sha256::new();
    hash_install(&mut hasher, root).unwrap().unwrap();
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

#[tokio::test]
async fn an_install_changed_this_second_is_not_recorded() {
    let now = UNIX_EPOCH + std::time::Duration::from_millis(90_500);
    assert!(settled(89, now));
    assert!(!settled(90, now), "a rebuild could still look the same");
    assert!(!settled(91, now));

    let dir = tempfile::tempdir().unwrap();
    let mut fresh = record(dir.path(), "a");
    fresh.settled = false;
    fresh.keep(&describe("Shop")).await;
    assert_eq!(fresh.read().await, None);
}

#[test]
fn the_stamp_tells_two_folders_apart() {
    let dir = tempfile::tempdir().unwrap();
    let stamp_of = |digest: &str| {
        let root = dir.path().join(digest);
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("plugin.toml"), "id = \"shop\"").unwrap();
        std::fs::File::options()
            .write(true)
            .open(root.join("plugin.toml"))
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        install(&root)
    };
    assert_ne!(stamp_of("aa"), stamp_of("bb"));
}

#[test]
fn the_stamp_follows_every_file_of_the_install() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("plugin.toml"), "id = \"shop\"").unwrap();
    std::fs::create_dir(root.join("dist")).unwrap();
    std::fs::write(root.join("dist/main.js"), "one").unwrap();
    let first = install(root);
    assert_eq!(first, install(root));

    // The same length, so only the manifest's text differs.
    std::fs::write(root.join("plugin.toml"), "id = \"ship\"").unwrap();
    let renamed = install(root);
    assert_ne!(first, renamed);

    std::fs::write(root.join("dist/main.js"), "longer").unwrap();
    let rebuilt = install(root);
    assert_ne!(renamed, rebuilt);

    std::fs::write(root.join("dist/extra.js"), "").unwrap();
    let grown = install(root);
    assert_ne!(rebuilt, grown);

    std::fs::File::options()
        .write(true)
        .open(root.join("dist/main.js"))
        .unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1))
        .unwrap();
    assert_ne!(grown, install(root));
}
