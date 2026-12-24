//! Tests for the `[[buckets]]` host binding over a local storage backend.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_plugin_abi::bucket::BucketPrefix;
use bookclerk_plugin_abi::{
    ByteRange, Destination, ListOptions, ListPage, PluginError, PluginErrorCode, WriteOptions,
    MAX_LIST_PAGE,
};
use bookclerk_plugin_manifest::PluginManifest;
use bookclerk_storage::{LocalFsBackend, StorageBackend};
use tokio::io::AsyncReadExt;

use super::{bucket_cycle, BucketBackends, BucketDestination, BucketInstance, HostBuckets};
use crate::consent::{bucket_grant, BucketTarget, PluginGrant, PluginGrantStore};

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

/// A grant for `plugin` that approves each binding and maps it to an instance.
fn mapped_grant(plugin: &str, targets: &[(&str, &str)]) -> PluginGrant {
    let manifest = PluginManifest::parse(
        r#"
api_version = 3
id = "cycle"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["storage"]

[capabilities.network]
mode = "deny"
"#,
    )
    .expect("manifest");
    let mut grant = crate::consent::consent_request_alias(&manifest);
    grant.plugin_key = plugin.into();
    for (binding, destination) in targets {
        grant.bindings.insert(bucket_grant(binding));
        grant.bucket_targets.insert(
            (*binding).to_string(),
            BucketTarget {
                destination: (*destination).to_string(),
                prefix: "store/".into(),
            },
        );
    }
    grant
}

/// Instances from `(id, plugin key)` pairs.
fn instances(rows: &[(&str, &str)]) -> Vec<BucketInstance> {
    rows.iter()
        .map(|(id, plugin_key)| BucketInstance {
            id: (*id).to_string(),
            plugin_key: (*plugin_key).to_string(),
            declared: None,
        })
        .collect()
}

#[test]
fn buckets_that_lead_back_to_the_plugin_are_a_cycle() {
    let rows = instances(&[("a1", "a"), ("b1", "b"), ("c1", "c"), ("d1", "d")]);
    let grants = PluginGrantStore {
        grants: vec![
            mapped_grant("b", &[("FILES", "c1")]),
            mapped_grant("c", &[("FILES", "a1")]),
        ],
    };
    assert_eq!(
        bucket_cycle(&grants, &mapped_grant("a", &[("FILES", "b1")]), &rows),
        Some(vec!["a1".into(), "b1".into(), "c1".into()])
    );
    // The shortest loop is named when there are two.
    assert_eq!(
        bucket_cycle(
            &grants,
            &mapped_grant("a", &[("FILES", "b1"), ("MORE", "c1")]),
            &rows
        ),
        Some(vec!["a1".into(), "c1".into()])
    );
    // An independent destination, an unknown one and the plugin's own
    // instance are not loops.
    for destination in ["d1", "gone", "a1"] {
        assert_eq!(
            bucket_cycle(
                &grants,
                &mapped_grant("a", &[("FILES", destination)]),
                &rows
            ),
            None,
            "{destination}"
        );
    }
}

#[test]
fn a_bucket_cycle_counts_only_approved_bindings_and_the_new_grant() {
    let rows = instances(&[("a1", "a"), ("b1", "b"), ("c1", "c")]);
    let approved = mapped_grant("a", &[("FILES", "b1")]);
    let mut unapproved = mapped_grant("b", &[("FILES", "a1")]);
    unapproved.bindings.clear();
    let mut grants = PluginGrantStore {
        grants: vec![unapproved],
    };
    assert_eq!(bucket_cycle(&grants, &approved, &rows), None);

    // The stored grant the approval replaces no longer counts, so a loop
    // can be taken apart.
    grants.grants = vec![
        mapped_grant("a", &[("FILES", "b1")]),
        mapped_grant("b", &[("FILES", "a1")]),
    ];
    assert_eq!(bucket_cycle(&grants, &mapped_grant("a", &[]), &rows), None);
    // Nor does a binding the installed version of a plugin on the way no
    // longer declares, though its stored grant still maps it.
    let mut upgraded = rows.clone();
    upgraded[1].declared = Some(["OTHER".to_string()].into());
    assert_eq!(bucket_cycle(&grants, &approved, &upgraded), None);
    upgraded[1].declared = Some(["FILES".to_string()].into());
    assert!(bucket_cycle(&grants, &approved, &upgraded).is_some());
    // A loop between other plugins does not block this one, even when its
    // bucket leads into that loop.
    assert_eq!(
        bucket_cycle(&grants, &mapped_grant("c", &[("FILES", "a1")]), &rows),
        None
    );
}

#[test]
fn two_instances_of_one_plugin_can_form_a_bucket_cycle() {
    let rows = instances(&[("a1", "a"), ("a2", "a")]);
    let grants = PluginGrantStore::default();
    // One bucket on one of them: the other instance leads there, and the
    // instance itself leaves the binding out.
    assert_eq!(
        bucket_cycle(&grants, &mapped_grant("a", &[("FILES", "a1")]), &rows),
        None
    );
    assert_eq!(
        bucket_cycle(
            &grants,
            &mapped_grant("a", &[("FILES", "a1"), ("MORE", "a2")]),
            &rows
        ),
        Some(vec!["a1".into(), "a2".into()])
    );
}

/// Text of a shared case: written out, or `repeat` said `times` over and
/// then `then`.
fn case_text(value: &serde_json::Value) -> String {
    match value.as_str() {
        Some(text) => text.to_string(),
        None => {
            let times = usize::try_from(value["times"].as_u64().expect("times")).expect("fits");
            let then = value["then"].as_str().unwrap_or_default();
            value["repeat"].as_str().expect("repeat").repeat(times) + then
        }
    }
}

/// The wire spelling of an error code, as the shared cases name it.
fn code_name(code: PluginErrorCode) -> String {
    let value = serde_json::to_value(code).expect("code");
    value.as_str().expect("text").to_string()
}

/// Asserts that the key rules let `text` through. The longest key they allow
/// can still be a longer path than the disk under a local destination takes
/// (1,024 bytes on macOS), which answers `unavailable`.
fn assert_key_accepted(answer: Result<(), PluginError>, name: &str, text: &str) {
    if let Err(err) = answer {
        let too_long_a_path = name == "host" && text.len() > 1000;
        assert!(
            too_long_a_path && err.code == PluginErrorCode::Unavailable,
            "{name}: {text:?}: {err}"
        );
    }
}

/// Runs the cases the SDK testkits' bucket fakes share on `bucket`, which
/// starts empty.
async fn run_shared_cases(name: &str, bucket: &dyn Destination) {
    let cases: serde_json::Value = serde_json::from_str(include_str!(
        "../../bookclerk-plugin-abi/fixtures/bucket/cases.json"
    ))
    .expect("cases");
    let rows = |group: &str, kind: &str| -> Vec<String> {
        let rows = cases[group][kind].as_array().expect("rows");
        rows.iter().map(case_text).collect()
    };
    for key in rows("keys", "accepted") {
        assert_key_accepted(bucket.head(&key).await.map(drop), name, &key);
    }
    for key in rows("keys", "refused") {
        let put = bucket.put(&key, body(b"x"), WriteOptions::default()).await;
        for err in [
            bucket.head(&key).await.err(),
            bucket.get(&key, None).await.err(),
            bucket.delete(&key).await.err(),
            put.err(),
        ] {
            let code = err.map(|err| err.code);
            assert_eq!(
                code,
                Some(PluginErrorCode::InvalidParams),
                "{name}: {key:?}"
            );
        }
    }
    let listing = |prefix: String| ListOptions {
        prefix,
        ..ListOptions::default()
    };
    for prefix in rows("listPrefixes", "accepted") {
        let page = bucket.list(listing(prefix.clone())).await;
        assert_key_accepted(page.map(drop), name, &prefix);
    }
    for prefix in rows("listPrefixes", "refused") {
        let code = bucket.list(listing(prefix.clone())).await.err();
        let code = code.map(|err| err.code);
        assert_eq!(
            code,
            Some(PluginErrorCode::InvalidParams),
            "{name}: {prefix:?}"
        );
    }

    let mut cursor = None;
    for (index, step) in cases["steps"].as_array().expect("steps").iter().enumerate() {
        let at = format!("{name}: step {index} {step}");
        let key = step["key"].as_str().unwrap_or_default();
        let content_type = step["contentType"].as_str();
        let failed = match step["op"].as_str().expect("op") {
            "head" => match bucket.head(key).await {
                Ok(None) => {
                    assert_eq!(step["missing"], true, "{at}");
                    None
                }
                Ok(Some(meta)) => {
                    assert_eq!(
                        (meta.key.as_str(), Some(meta.size)),
                        (key, step["size"].as_u64()),
                        "{at}"
                    );
                    assert_eq!(meta.content_type.as_deref(), content_type, "{at}");
                    assert!(meta.etag.is_some() && meta.modified_at_ms.is_some(), "{at}");
                    None
                }
                Err(err) => Some(err),
            },
            "get" => {
                let range = step.get("range").map(|range| ByteRange {
                    offset: range["offset"].as_u64().expect("offset"),
                    length: range["length"].as_u64(),
                });
                match bucket.get(key, range).await {
                    Ok(mut read) => {
                        let mut text = String::new();
                        read.body.read_to_string(&mut text).await.expect("body");
                        assert_eq!(Some(text.as_str()), step["body"].as_str(), "{at}");
                        assert_eq!(Some(read.meta.size), step["size"].as_u64(), "{at}");
                        if content_type.is_some() {
                            assert_eq!(read.meta.content_type.as_deref(), content_type, "{at}");
                        }
                        None
                    }
                    Err(err) => Some(err),
                }
            }
            "put" => {
                let bytes = step["body"].as_str().expect("body").as_bytes().to_vec();
                let size = bytes.len();
                let options = WriteOptions {
                    content_type: content_type.map(str::to_string),
                    content_length: step["contentLength"].as_u64(),
                    ..WriteOptions::default()
                };
                match bucket
                    .put(key, Box::pin(std::io::Cursor::new(bytes)), options)
                    .await
                {
                    Ok(put) => {
                        assert_eq!(put.key, key, "{at}");
                        assert_eq!(usize::try_from(put.bytes_written), Ok(size), "{at}");
                        None
                    }
                    Err(err) => Some(err),
                }
            }
            "delete" => bucket.delete(key).await.err(),
            "list" => {
                let options = ListOptions {
                    prefix: step["prefix"].as_str().unwrap_or_default().to_string(),
                    limit: u32::try_from(step["limit"].as_u64().unwrap_or(0)).expect("limit"),
                    cursor: cursor.take().filter(|_| step["cursor"] == true),
                    ..ListOptions::default()
                };
                match bucket.list(options).await {
                    Ok(page) => {
                        let keys: Vec<&str> = page.objects.iter().map(|o| o.key.as_str()).collect();
                        assert_eq!(serde_json::json!(keys), step["keys"], "{at}");
                        assert_eq!(page.next_cursor.is_some(), step["more"] == true, "{at}");
                        cursor = page.next_cursor;
                        None
                    }
                    Err(err) => Some(err),
                }
            }
            other => panic!("unknown op {other}"),
        };
        let failed = failed.map(|err| code_name(err.code));
        assert_eq!(failed.as_deref(), step["error"].as_str(), "{at}");
    }
}

/// Keys of a page, in the order listed.
fn page_keys(page: &ListPage) -> Vec<&str> {
    page.objects.iter().map(|o| o.key.as_str()).collect()
}

/// The host and the storage backend agree on the name of a record.
#[test]
fn the_reserved_ending_is_the_storage_backends() {
    assert_eq!(
        bookclerk_storage::bookclerk_meta_sidecar_key("a"),
        format!("a{}", bookclerk_plugin_abi::bucket::RESERVED_KEY_SUFFIX)
    );
}

#[tokio::test]
async fn a_local_destinations_records_are_neither_listed_nor_reachable() {
    let (_dir, backend, bucket) = bucket("p");
    for key in ["a", "b", "c"] {
        bucket
            .put(key, body(b"x"), WriteOptions::default())
            .await
            .expect("put");
    }
    let record = "p/a.bookclerk-meta.json";
    assert!(backend.exists(record).await.expect("exists"));

    // Every page is full, and the last one says it is the last.
    let mut options = ListOptions {
        limit: 2,
        ..ListOptions::default()
    };
    let first = bucket.list(options.clone()).await.expect("first page");
    assert_eq!(page_keys(&first), ["a", "b"]);
    options.cursor = first.next_cursor;
    assert!(options.cursor.is_some());
    let last = bucket.list(options).await.expect("last page");
    assert_eq!(page_keys(&last), ["c"]);
    assert_eq!(last.next_cursor, None);

    let hidden = bucket
        .list(ListOptions {
            prefix: "a.bookclerk".into(),
            ..ListOptions::default()
        })
        .await
        .expect("list a record's name");
    assert!(hidden.objects.is_empty() && hidden.next_cursor.is_none());

    for key in ["a.bookclerk-meta.json", "a.BOOKCLERK-META.JSON"] {
        let failures = [
            bucket.head(key).await.map(drop),
            bucket.get(key, None).await.map(drop),
            bucket
                .put(key, body(b"forged"), WriteOptions::default())
                .await
                .map(drop),
            bucket.delete(key).await,
        ];
        for failure in failures {
            assert_eq!(
                failure.expect_err("reserved").code,
                PluginErrorCode::InvalidParams
            );
        }
    }
    assert!(backend.exists(record).await.expect("record kept"));
}

/// Records whose objects are gone fill whole pages of the destination: a
/// `list` reads on past them, but not without end.
#[tokio::test]
async fn a_long_run_of_records_ends_a_page_early_and_the_listing_goes_on() {
    let (_dir, backend, bucket) = bucket("p");
    for n in 0..50 {
        backend
            .put(
                &format!("p/m{n:02}.bookclerk-meta.json"),
                bytes::Bytes::from_static(b"{}"),
                Default::default(),
            )
            .await
            .expect("seed record");
    }
    backend
        .put("p/z", bytes::Bytes::from_static(b"x"), Default::default())
        .await
        .expect("seed object");
    let mut options = ListOptions {
        limit: 1,
        ..ListOptions::default()
    };
    let early = bucket.list(options.clone()).await.expect("early page");
    assert!(early.objects.is_empty());
    options.cursor = early.next_cursor;
    assert!(options.cursor.is_some());
    let last = bucket.list(options).await.expect("last page");
    assert_eq!(page_keys(&last), ["z"]);
    assert_eq!(last.next_cursor, None);
}

/// A full page looks ahead past records too, and its cursor keeps the
/// distance covered when the look ahead stops at the cap.
#[tokio::test]
async fn the_look_ahead_over_records_is_not_repeated() {
    let (_dir, backend, bucket) = bucket("p");
    let records = (0..70).map(|n| format!("p/m{n:02}.bookclerk-meta.json"));
    for key in records.chain(["p/a".into(), "p/z".into()]) {
        backend
            .put(&key, bytes::Bytes::from_static(b"x"), Default::default())
            .await
            .expect("seed");
    }
    let mut options = ListOptions {
        limit: 1,
        ..ListOptions::default()
    };
    let first = bucket.list(options.clone()).await.expect("first page");
    assert_eq!(page_keys(&first), ["a"]);
    options.cursor = first.next_cursor;
    let last = bucket.list(options).await.expect("last page");
    assert_eq!(page_keys(&last), ["z"]);
    assert_eq!(last.next_cursor, None);
}

/// The testkit's bucket is held to the answers the host's binding gives, so
/// a plugin tested against the fake meets no surprise on a host. The
/// TypeScript and Python testkits run the same cases.
#[tokio::test]
async fn the_sdk_testkit_bucket_answers_as_the_host_does() {
    let (_dir, _backend, host) = bucket("plugins/store");
    run_shared_cases("host", &host).await;
    run_shared_cases("testkit", &bookclerk_plugin_sdk::testkit::TestBucket::new()).await;
}
