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
    let (_dir, backend, bucket) = bucket("p");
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
    for options in [
        WriteOptions {
            if_match: Some("e1".to_string()),
            ..WriteOptions::default()
        },
        WriteOptions {
            if_none_match: true,
            ..WriteOptions::default()
        },
    ] {
        let conditional = bucket
            .put("k", body(b"x"), options)
            .await
            .map(drop)
            .expect_err("conditional");
        assert_eq!(conditional.code, PluginErrorCode::Unsupported);
    }
    assert!(backend.list("").await.expect("list").is_empty());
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

#[tokio::test]
async fn the_node_registry_is_held_weakly() {
    let registry = Arc::new(tokio::sync::RwLock::new(
        crate::DestinationRegistry::default(),
    ));
    let backends = Arc::downgrade(&registry);
    assert!(
        backends.backend(DEST).await.is_none(),
        "nothing is deployed under the id"
    );
    // A binding must not keep the registry (and the guests in it) alive.
    drop(registry);
    assert_eq!(backends.strong_count(), 0);
    let bucket = BucketDestination::new(
        Arc::new(backends),
        DEST.to_string(),
        BucketPrefix::parse("p").expect("prefix"),
    );
    let err = bucket.head("k").await.map(drop).expect_err("registry gone");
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
    let granted = HostBuckets::granted(Some(Arc::clone(&backends)), &manifest, &grant, None)
        .expect("one binding");
    let names: Vec<String> = granted
        .bindings()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["FILES"]);
    assert!(HostBuckets::granted(None, &manifest, &grant, None).is_none());
    // Mapped to the session's own instance: never handed out, since the
    // guest would wait on the session that runs it.
    assert!(
        HostBuckets::granted(Some(Arc::clone(&backends)), &manifest, &grant, Some(DEST)).is_none()
    );
    grant.bindings.clear();
    assert!(HostBuckets::granted(Some(backends), &manifest, &grant, None).is_none());
}

#[test]
fn storage_errors_reach_the_guest_as_kinds_only() {
    use bookclerk_storage::StorageError;
    let cases = [
        (
            StorageError::NotFound("/srv/root/k".into()),
            PluginErrorCode::NotFound,
        ),
        (
            StorageError::InvalidKey("k".into()),
            PluginErrorCode::InvalidParams,
        ),
        (
            StorageError::PayloadTooLarge("k".into()),
            PluginErrorCode::PayloadTooLarge,
        ),
        (
            StorageError::Integrity("k".into()),
            PluginErrorCode::InvalidParams,
        ),
        (
            StorageError::Conflict("k".into()),
            PluginErrorCode::Conflict,
        ),
        (
            StorageError::InvalidCursor("c".into()),
            PluginErrorCode::InvalidCursor,
        ),
        (
            StorageError::Io(std::io::Error::other("/srv/root")),
            PluginErrorCode::Unavailable,
        ),
        (
            StorageError::S3("bucket".into()),
            PluginErrorCode::Unavailable,
        ),
        (
            StorageError::Remote("r".into()),
            PluginErrorCode::Unavailable,
        ),
        (
            StorageError::Other(anyhow::anyhow!("/srv")),
            PluginErrorCode::Unavailable,
        ),
    ];
    for (err, code) in cases {
        let mapped = super::guest_error(err);
        assert_eq!(mapped.code, code);
        assert!(!mapped.message.contains("/srv"), "{}", mapped.message);
    }
}

/// A manifest with the given bucket bindings and no network.
fn bucket_manifest(bindings: &[&str]) -> PluginManifest {
    let rows: String = bindings
        .iter()
        .map(|b| format!("[[buckets]]\nbinding = \"{b}\"\n\n"))
        .collect();
    PluginManifest::parse(&format!(
        "api_version = 3\nid = \"bucket_probe\"\nversion = \"0.1.0\"\nruntime = \"workerd\"\n\
         entrypoints = [\"cli\"]\n\n[workerd]\ncompatibility_date = \"2026-08-01\"\n\
         main_module = \"index.js\"\n\n{rows}[capabilities.network]\nmode = \"deny\"\n"
    ))
    .expect("manifest")
}

#[test]
fn an_unusable_stored_prefix_is_not_handed_out() {
    let manifest = bucket_manifest(&["FILES"]);
    let mut grant = crate::consent::consent_request_alias(&manifest);
    grant.bucket_targets = BTreeMap::from([(
        "FILES".to_string(),
        BucketTarget {
            destination: DEST.into(),
            prefix: "../escape/".into(),
        },
    )]);
    let backends: Arc<dyn BucketBackends> = Arc::new(OneBackend(None));
    let granted = HostBuckets::granted(Some(backends), &manifest, &grant, None);
    assert!(granted.is_none_or(|g| g.bindings().is_empty()));
}

#[test]
fn bucket_targets_are_checked_and_normalized_on_approval() {
    use crate::consent::{granted_buckets, validated_bucket_targets};
    let manifest = bucket_manifest(&["FILES", "CACHE"]);
    let grant = crate::consent::consent_request_alias(&manifest);
    assert_eq!(granted_buckets(&grant), ["CACHE", "FILES"]);
    let target = |destination: &str, prefix: &str| BucketTarget {
        destination: destination.into(),
        prefix: prefix.into(),
    };
    let ok = validated_bucket_targets(
        &BTreeMap::from([("FILES".to_string(), target(DEST, " obs/logs "))]),
        &grant.bindings,
    )
    .expect("valid target");
    assert_eq!(ok["FILES"], target(DEST, "obs/logs/"));
    for (binding, bad) in [
        ("OTHER", target(DEST, "obs")),
        ("FILES", target("not-an-id", "obs")),
        ("FILES", target(DEST, "")),
        ("FILES", target(DEST, "a/../b")),
    ] {
        assert!(
            validated_bucket_targets(
                &BTreeMap::from([(binding.to_string(), bad)]),
                &grant.bindings
            )
            .is_err(),
            "{binding}"
        );
    }
}

#[test]
fn a_changed_mapping_changes_the_grant_and_drops_with_its_binding() {
    let manifest = bucket_manifest(&["FILES"]);
    let request = crate::consent::consent_request_alias(&manifest);
    let mut stored = request.clone();
    stored.bucket_targets = BTreeMap::from([(
        "FILES".to_string(),
        BucketTarget {
            destination: DEST.into(),
            prefix: "obs/".into(),
        },
    )]);
    let before = crate::authority::grant_revision(&request);
    let mapped = crate::authority::grant_revision(&stored);
    assert_ne!(
        before, mapped,
        "mapping a bucket changes the grant revision"
    );
    let mut moved = stored.clone();
    if let Some(target) = moved.bucket_targets.get_mut("FILES") {
        target.prefix = "elsewhere/".into();
    }
    assert_ne!(mapped, crate::authority::grant_revision(&moved));
    assert_ne!(
        crate::authority::authority_revision(&stored),
        crate::authority::authority_revision(&moved)
    );
    // The effective grant keeps the mapping while the binding is requested
    // and approved, and drops it once a new version stops asking for it.
    let kept = crate::consent::effective_grant(&stored, &request);
    assert_eq!(kept.bucket_targets, stored.bucket_targets);
    let newer = crate::consent::consent_request_alias(&bucket_manifest(&[]));
    assert!(crate::consent::effective_grant(&stored, &newer)
        .bucket_targets
        .is_empty());
}
