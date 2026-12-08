//! Tests for the `[[buckets]]` host binding over a local storage backend.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_plugin_abi::bucket::BucketPrefix;
use bookclerk_plugin_abi::{
    ByteRange, Destination, ListOptions, PluginErrorCode, WriteOptions, MAX_LIST_PAGE,
};
use bookclerk_plugin_manifest::PluginManifest;
use bookclerk_storage::{LocalFsBackend, StorageBackend};
use tokio::io::AsyncReadExt;

use super::{BucketBackends, BucketDestination, HostBuckets};
use crate::consent::BucketTarget;

/// The destination id every test maps its bucket to.
const DEST: &str = "6f1c2c43-6e43-4a43-9a43-4b1c2c436e43";

/// Backends that know one destination, or none.
struct OneBackend(Option<Arc<dyn StorageBackend>>);

#[async_trait]
impl BucketBackends for OneBackend {
    async fn backend(&self, destination: &str) -> Option<Arc<dyn StorageBackend>> {
        (destination == DEST).then(|| self.0.clone()).flatten()
    }
}

/// A local backend in a temp dir, plus a bucket over `prefix` inside it.
fn bucket(
    prefix: &str,
) -> (
    tempfile::TempDir,
    Arc<dyn StorageBackend>,
    BucketDestination,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let backend: Arc<dyn StorageBackend> =
        Arc::new(LocalFsBackend::new(dir.path().to_path_buf()).expect("local backend"));
    let backends: Arc<dyn BucketBackends> = Arc::new(OneBackend(Some(Arc::clone(&backend))));
    let bucket = BucketDestination::new(
        backends,
        DEST.to_string(),
        BucketPrefix::parse(prefix).expect("prefix"),
    );
    (dir, backend, bucket)
}

fn body(bytes: &'static [u8]) -> std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>> {
    Box::pin(bytes)
}

#[tokio::test]
async fn objects_land_under_the_prefix_and_read_back() {
    let (_dir, backend, bucket) = bucket("plugins/store");
    let put = bucket
        .put("logs/a.parquet", body(b"columns"), WriteOptions::default())
        .await
        .expect("put");
    assert_eq!(put.key, "logs/a.parquet");
    assert_eq!(put.bytes_written, 7);
    assert!(backend
        .exists("plugins/store/logs/a.parquet")
        .await
        .expect("exists"));

    let head = bucket
        .head("logs/a.parquet")
        .await
        .expect("head")
        .expect("present");
    assert_eq!((head.key.as_str(), head.size), ("logs/a.parquet", 7));
    assert!(bucket.head("logs/missing").await.expect("head").is_none());

    let mut read = bucket
        .get(
            "logs/a.parquet",
            Some(ByteRange {
                offset: 2,
                length: Some(3),
            }),
        )
        .await
        .expect("ranged get");
    let mut bytes = Vec::new();
    read.body.read_to_end(&mut bytes).await.expect("read");
    assert_eq!(bytes, b"lum");
    assert_eq!(read.meta.key, "logs/a.parquet");

    bucket.delete("logs/a.parquet").await.expect("delete");
    bucket.delete("logs/a.parquet").await.expect("delete again");
    let missing = bucket
        .get("logs/a.parquet", None)
        .await
        .map(drop)
        .expect_err("gone");
    assert_eq!(missing.code, PluginErrorCode::NotFound);
}

#[tokio::test]
async fn listing_strips_the_prefix_and_hides_neighbours() {
    let (_dir, backend, bucket) = bucket("p");
    for key in ["p/logs/1", "p/logs/2", "p/traces/1", "pq/logs/9", "other/x"] {
        backend
            .put(key, bytes::Bytes::from_static(b"x"), Default::default())
            .await
            .expect("seed");
    }
    let page = bucket
        .list(ListOptions {
            prefix: "logs/".into(),
            ..ListOptions::default()
        })
        .await
        .expect("list");
    let keys: Vec<&str> = page.objects.iter().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, ["logs/1", "logs/2"]);
    let all = bucket
        .list(ListOptions {
            limit: MAX_LIST_PAGE + 10,
            ..ListOptions::default()
        })
        .await
        .expect("list all");
    let mut keys: Vec<&str> = all.objects.iter().map(|o| o.key.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["logs/1", "logs/2", "traces/1"]);
}

#[tokio::test]
async fn keys_that_leave_the_prefix_are_refused_before_storage() {
    let (_dir, backend, bucket) = bucket("p");
    for key in ["../escape", "/abs", "a//b", "a/./b", "", "a\\b"] {
        let err = bucket
            .put(key, body(b"x"), WriteOptions::default())
            .await
            .map(drop)
            .expect_err("refused");
        assert_eq!(err.code, PluginErrorCode::InvalidParams, "{key:?}");
        let err = bucket.head(key).await.map(drop).expect_err("refused");
        assert_eq!(err.code, PluginErrorCode::InvalidParams, "{key:?}");
    }
    let err = bucket
        .list(ListOptions {
            prefix: "../".into(),
            ..ListOptions::default()
        })
        .await
        .map(drop)
        .expect_err("refused");
    assert_eq!(err.code, PluginErrorCode::InvalidParams);
    assert!(backend.list("").await.expect("list").is_empty());
}

#[tokio::test]
async fn staged_checked_and_copied_writes_are_unsupported() {
    let (_dir, _backend, bucket) = bucket("p");
    let staged = bucket
        .put(
            "k",
            body(b"x"),
            WriteOptions {
                stage_only: true,
                ..WriteOptions::default()
            },
        )
        .await
        .map(drop)
        .expect_err("staged");
    assert_eq!(staged.code, PluginErrorCode::Unsupported);
    let checked = bucket
        .put(
            "k",
            body(b"x"),
            WriteOptions {
                sha256: Some(vec![0; 32]),
                ..WriteOptions::default()
            },
        )
        .await
        .map(drop)
        .expect_err("checked");
    assert_eq!(checked.code, PluginErrorCode::Unsupported);
    let copy = bucket.copy("a", "b").await.map(drop).expect_err("copy");
    assert_eq!(copy.code, PluginErrorCode::Unsupported);
}

#[tokio::test]
async fn a_destination_that_is_not_deployed_is_unavailable() {
    let bucket = BucketDestination::new(
        Arc::new(OneBackend(None)),
        DEST.to_string(),
        BucketPrefix::parse("p").expect("prefix"),
    );
    let err = bucket.head("k").await.map(drop).expect_err("no backend");
    assert_eq!(err.code, PluginErrorCode::Unavailable);
}

#[test]
fn only_approved_and_mapped_bindings_are_handed_out() {
    let manifest = PluginManifest::parse(
        r#"api_version = 3
id = "bucket_probe"
version = "0.1.0"
runtime = "workerd"
entrypoints = ["cli"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"

[[buckets]]
binding = "FILES"

[[buckets]]
binding = "CACHE"

[[buckets]]
binding = "UNMAPPED"

[capabilities.network]
mode = "deny"
"#,
    )
    .expect("manifest");
    let mut grant = crate::consent::consent_request_alias(&manifest);
    grant.bindings.remove("bucket:CACHE");
    grant.bucket_targets = BTreeMap::from([
        (
            "FILES".to_string(),
            BucketTarget {
                destination: DEST.into(),
                prefix: "store/".into(),
            },
        ),
        (
            // Mapped but not approved: never handed out.
            "CACHE".to_string(),
            BucketTarget {
                destination: DEST.into(),
                prefix: "cache/".into(),
            },
        ),
    ]);
    let backends: Arc<dyn BucketBackends> = Arc::new(OneBackend(None));
    let granted =
        HostBuckets::granted(Some(Arc::clone(&backends)), &manifest, &grant).expect("one binding");
    let names: Vec<String> = granted
        .bindings()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["FILES"]);
    assert!(HostBuckets::granted(None, &manifest, &grant).is_none());
    grant.bindings.clear();
    assert!(HostBuckets::granted(Some(backends), &manifest, &grant).is_none());
}
