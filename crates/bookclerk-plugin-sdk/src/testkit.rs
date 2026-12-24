//! In-memory stand-ins for host bindings, for a plugin's own tests.
//!
//! [`TestBucket`] is a `[[buckets]]` binding held in memory. It checks keys
//! with [`bookclerk_plugin_abi::bucket`], the rules the host runs, and
//! refuses what the host refuses (staged, checked and conditional writes,
//! `copy`, a byte range past the object, a body that is not its declared
//! length), so code that passes against it does not first meet those errors
//! on a deployed host. The TypeScript testkit's `createTestBucket` and the
//! Python testkit's `TestBucket` behave the same way; all three are held to
//! one set of cases with the host's own binding.
//!
//! ```
//! use bookclerk_plugin_sdk::testkit::test_buckets;
//! use bookclerk_plugin_sdk::{BindingValues, Bindings};
//!
//! # let plugin_toml = r#"
//! # api_version = 3
//! # id = "example"
//! # version = "0.1.0"
//! # runtime = "native"
//! # command = "./guest"
//! # entrypoints = ["cli"]
//! # [[buckets]]
//! # binding = "FILES"
//! # [capabilities.network]
//! # mode = "deny"
//! # "#;
//! // In a plugin: `test_buckets(include_str!("../plugin.toml"))`.
//! let buckets = test_buckets(plugin_toml)?;
//! let mut bindings = Bindings::from_values(BindingValues::default());
//! bindings.buckets = buckets.iter().map(|(name, b)| b.binding(name)).collect();
//! // Hand `bindings` to the plugin's `open`, then look at what it stored.
//! assert!(buckets["FILES"].snapshot().is_empty());
//! # Ok::<(), bookclerk_plugin_sdk::PluginError>(())
//! ```
//!
//! A database binding is served by the separate `bookclerk-db-testkit`
//! crate, since it runs the real adapter's SQL checks.

use std::collections::{BTreeMap, HashMap};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use bookclerk_plugin_abi::bucket::{list_prefix, BucketKey};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::{
    ByteRange, CopyResult, Destination, ListOptions, ListPage, NamedBucketBinding, ObjectInfo,
    ObjectMetadata, PluginError, PutResult, ReadResult, WriteOptions, MAX_LIST_PAGE,
};

/// Result a guest sees from a binding.
type Result<T> = std::result::Result<T, PluginError>;

/// Where a [`TestBucket`] reads the time, in UTC unix milliseconds.
type Clock = dyn Fn() -> u64 + Send + Sync;

/// Bucket operations a test can make fail once with
/// [`TestBucket::fail_next`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TestBucketOperation {
    /// [`Destination::head`].
    Head,
    /// [`Destination::list`].
    List,
    /// [`Destination::get`].
    Get,
    /// [`Destination::put`].
    Put,
    /// [`Destination::delete`].
    Delete,
}

/// One stored object.
#[derive(Clone)]
struct StoredObject {
    /// The object's bytes.
    bytes: Vec<u8>,
    /// MIME type it was written with.
    content_type: Option<String>,
    /// When it was written, UTC unix milliseconds.
    modified_at_ms: u64,
}

impl StoredObject {
    /// Size in bytes.
    fn size(&self) -> u64 {
        u64::try_from(self.bytes.len()).unwrap_or(u64::MAX)
    }

    /// Entity tag: equal exactly when the bytes are.
    fn etag(&self) -> String {
        digest(&self.bytes)
    }

    /// Metadata under `key`.
    fn metadata(&self, key: &BucketKey) -> ObjectMetadata {
        ObjectMetadata {
            key: key.as_str().to_string(),
            size: self.size(),
            content_type: self.content_type.clone(),
            etag: Some(self.etag()),
            modified_at_ms: Some(self.modified_at_ms),
            ..ObjectMetadata::default()
        }
    }
}

/// What every handle on one bucket shares.
#[derive(Default)]
struct State {
    /// Objects by key, in the UTF-8 byte order a listing uses.
    objects: BTreeMap<String, StoredObject>,
    /// Errors queued by [`TestBucket::fail_next`].
    failures: HashMap<TestBucketOperation, PluginError>,
}

/// A bucket binding held in memory, with test controls.
///
/// A clone is another handle on the same objects, so a test keeps one and
/// hands the plugin another ([`Self::binding`]). An error the host answers
/// for a failing destination (`unavailable`, `payload_too_large`) never
/// happens on its own here; bring it about with [`Self::fail_next`].
#[derive(Clone)]
pub struct TestBucket {
    /// Objects and queued failures.
    state: Arc<Mutex<State>>,
    /// Time source for `modified_at_ms`.
    clock: Arc<Clock>,
}

impl Default for TestBucket {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for TestBucket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestBucket")
            .field("keys", &self.state().objects.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl TestBucket {
    /// An empty bucket on the system clock.
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|since| u64::try_from(since.as_millis()).ok())
                .unwrap_or_default()
        })
    }

    /// An empty bucket that stamps objects with `clock`.
    ///
    /// # Arguments
    ///
    /// * `clock` - Returns the time in UTC unix milliseconds.
    #[must_use]
    pub fn with_clock(clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        Self {
            state: Arc::default(),
            clock: Arc::new(clock),
        }
    }

    /// This bucket as the host hands it over, for
    /// [`Bindings::buckets`](crate::Bindings::buckets).
    ///
    /// # Arguments
    ///
    /// * `name` - The `[[buckets]]` row's `binding`.
    #[must_use]
    pub fn binding(&self, name: &str) -> NamedBucketBinding {
        NamedBucketBinding {
            name: name.to_string(),
            bucket: Box::new(self.clone()),
        }
    }

    /// Makes the next call of `op` fail with `error` instead of running.
    pub fn fail_next(&self, op: TestBucketOperation, error: PluginError) {
        self.state().failures.insert(op, error);
    }

    /// Every object's bytes by key, in key order, for assertions.
    #[must_use]
    pub fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        self.state()
            .objects
            .iter()
            .map(|(key, object)| (key.clone(), object.bytes.clone()))
            .collect()
    }

    /// The shared state. A test that panicked while holding it leaves it
    /// usable, since every change is one insert or remove.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the failure queued for `op`, when there is one.
    ///
    /// # Errors
    ///
    /// Returns that failure.
    fn failure(&self, op: TestBucketOperation) -> Result<()> {
        match self.state().failures.remove(&op) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// Lowercase hex SHA-256 of `bytes`.
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The bytes `range` selects from an object.
///
/// # Errors
///
/// Returns `invalid_params` for an empty window, one that starts or ends
/// past the object, or one that overflows, as the host does.
fn window(bytes: &[u8], range: Option<ByteRange>) -> Result<Vec<u8>> {
    let Some(range) = range else {
        return Ok(bytes.to_vec());
    };
    let selected = if range.length == Some(0) {
        None
    } else {
        usize::try_from(range.offset).ok().and_then(|start| {
            let end = match range.length {
                None => bytes.len(),
                Some(length) => start.checked_add(usize::try_from(length).ok()?)?,
            };
            bytes.get(start..end)
        })
    };
    selected.map(<[u8]>::to_vec).ok_or_else(|| {
        PluginError::invalid_params(format!(
            "bucket range (offset {}, length {:?}) is empty or past the object's {} bytes",
            range.offset,
            range.length,
            bytes.len()
        ))
    })
}

#[async_trait::async_trait(?Send)]
impl Destination for TestBucket {
    async fn head(&self, key: &str) -> Result<Option<ObjectMetadata>> {
        self.failure(TestBucketOperation::Head)?;
        let key = BucketKey::parse(key)?;
        Ok(self
            .state()
            .objects
            .get(key.as_str())
            .map(|object| object.metadata(&key)))
    }

    /// Lists as the host does. The cursor is opaque and stands for the last
    /// key of its page: once that key is deleted the cursor answers
    /// `invalid_cursor`, as on a local-disk destination, so a plugin that
    /// deletes while it lists has to start over.
    async fn list(&self, options: ListOptions) -> Result<ListPage> {
        self.failure(TestBucketOperation::List)?;
        let prefix = list_prefix(&options.prefix)?;
        let limit = match options.limit {
            0 => MAX_LIST_PAGE,
            limit => limit.min(MAX_LIST_PAGE),
        };
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let state = self.state();
        let after = match options.cursor.filter(|cursor| !cursor.is_empty()) {
            None => None,
            Some(cursor) => Some(
                state
                    .objects
                    .keys()
                    .find(|key| digest(key.as_bytes()) == cursor)
                    .ok_or_else(|| {
                        PluginError::invalid_cursor(
                            "list cursor is not valid; list again from the start",
                        )
                    })?,
            ),
        };
        let mut rest = state
            .objects
            .iter()
            .filter(|(key, _)| key.starts_with(prefix.as_str()) && Some(*key) > after);
        let objects: Vec<ObjectInfo> = rest
            .by_ref()
            .take(limit)
            .map(|(key, object)| ObjectInfo {
                key: key.clone(),
                size: object.size(),
                etag: Some(object.etag()),
                modified_at_ms: Some(object.modified_at_ms),
                ..ObjectInfo::default()
            })
            .collect();
        let next_cursor = rest
            .next()
            .and(objects.last())
            .map(|last| digest(last.key.as_bytes()));
        Ok(ListPage {
            objects,
            next_cursor,
            ..ListPage::default()
        })
    }

    async fn get(&self, key: &str, range: Option<ByteRange>) -> Result<ReadResult> {
        self.failure(TestBucketOperation::Get)?;
        let key = BucketKey::parse(key)?;
        let state = self.state();
        let object = state
            .objects
            .get(key.as_str())
            .ok_or_else(|| PluginError::not_found("bucket object not found"))?;
        Ok(ReadResult {
            meta: object.metadata(&key),
            body: Box::pin(std::io::Cursor::new(window(&object.bytes, range)?)),
        })
    }

    async fn put(
        &self,
        key: &str,
        mut body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> Result<PutResult> {
        self.failure(TestBucketOperation::Put)?;
        let key = BucketKey::parse(key)?;
        if options.stage_only || options.commit_token.is_some() {
            return Err(PluginError::unsupported("staged writes to a bucket"));
        }
        if options.sha256.is_some() {
            return Err(PluginError::unsupported(
                "a SHA-256 check on a bucket write",
            ));
        }
        if options.if_match.is_some() || options.if_none_match {
            return Err(PluginError::unsupported("a conditional bucket write"));
        }
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes).await.map_err(|err| {
            PluginError::unavailable(format!("the bucket object's body failed: {err}"))
        })?;
        let object = StoredObject {
            bytes,
            content_type: options.content_type,
            modified_at_ms: (self.clock)(),
        };
        if options
            .content_length
            .is_some_and(|declared| declared != object.size())
        {
            return Err(PluginError::invalid_params(
                "the object body did not match its declared length",
            ));
        }
        let put = PutResult {
            key: key.as_str().to_string(),
            bytes_written: object.size(),
            etag: Some(object.etag()),
            ..PutResult::default()
        };
        self.state()
            .objects
            .insert(key.as_str().to_string(), object);
        Ok(put)
    }

    async fn copy(&self, _from: &str, _to: &str) -> Result<CopyResult> {
        Err(PluginError::unsupported("copy in a bucket"))
    }

    async fn delete(&self, key: &str) -> Result<()> {
        self.failure(TestBucketOperation::Delete)?;
        let key = BucketKey::parse(key)?;
        self.state().objects.remove(key.as_str());
        Ok(())
    }
}

/// An empty [`TestBucket`] for each `[[buckets]]` row of a manifest.
///
/// # Arguments
///
/// * `plugin_toml` - The text of the plugin's `plugin.toml`.
///
/// # Returns
///
/// The buckets by binding name; none when the manifest declares none.
///
/// # Errors
///
/// Returns `invalid_params` when the host would refuse the manifest.
pub fn test_buckets(plugin_toml: &str) -> Result<BTreeMap<String, TestBucket>> {
    let manifest = bookclerk_plugin_manifest::PluginManifest::parse(plugin_toml)
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    Ok(manifest
        .buckets
        .iter()
        .map(|row| (row.binding.clone(), TestBucket::new()))
        .collect())
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::{BindingValues, Bindings, PluginErrorCode};

    /// A body over `bytes`.
    fn body(bytes: &'static [u8]) -> Pin<Box<dyn AsyncRead + Send>> {
        Box::pin(bytes)
    }

    #[tokio::test]
    async fn writes_a_bucket_cannot_make_are_unsupported() {
        let bucket = TestBucket::new();
        for options in [
            WriteOptions {
                stage_only: true,
                ..WriteOptions::default()
            },
            WriteOptions {
                commit_token: Some("t".into()),
                ..WriteOptions::default()
            },
            WriteOptions {
                sha256: Some(vec![0; 32]),
                ..WriteOptions::default()
            },
            WriteOptions {
                if_match: Some("e".into()),
                ..WriteOptions::default()
            },
            WriteOptions {
                if_none_match: true,
                ..WriteOptions::default()
            },
        ] {
            let err = bucket.put("k", body(b"x"), options).await.unwrap_err();
            assert_eq!(err.code, PluginErrorCode::Unsupported);
        }
        let err = bucket.copy("a", "b").await.map(drop).unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Unsupported);
        assert!(bucket.snapshot().is_empty());
    }

    #[tokio::test]
    async fn a_failure_is_answered_once_and_a_broken_body_changes_nothing() {
        let bucket = TestBucket::with_clock(|| 42);
        let put = bucket
            .put("k", body(b"kept"), WriteOptions::default())
            .await
            .unwrap();
        let head = bucket.head("k").await.unwrap().unwrap();
        assert_eq!((head.etag, head.modified_at_ms), (put.etag, Some(42)));

        for op in [
            TestBucketOperation::Head,
            TestBucketOperation::List,
            TestBucketOperation::Get,
            TestBucketOperation::Put,
            TestBucketOperation::Delete,
        ] {
            bucket.fail_next(op, PluginError::unavailable("down"));
            let run = || async {
                match op {
                    TestBucketOperation::Head => bucket.head("k").await.map(drop),
                    TestBucketOperation::List => {
                        bucket.list(ListOptions::default()).await.map(drop)
                    }
                    TestBucketOperation::Get => bucket.get("k", None).await.map(drop),
                    TestBucketOperation::Put => bucket
                        .put("other", body(b"x"), WriteOptions::default())
                        .await
                        .map(drop),
                    TestBucketOperation::Delete => bucket.delete("other").await,
                }
            };
            assert_eq!(run().await.unwrap_err().code, PluginErrorCode::Unavailable);
            run().await.unwrap();
        }

        let broken = broken_body();
        let err = bucket
            .put("k", broken, WriteOptions::default())
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Unavailable);
        assert_eq!(bucket.snapshot()["k"], b"kept");
        assert_eq!(format!("{bucket:?}"), r#"TestBucket { keys: ["k"], .. }"#);
    }

    /// A body whose first read fails.
    fn broken_body() -> Pin<Box<dyn AsyncRead + Send>> {
        /// Reader that always fails.
        struct Broken;
        impl AsyncRead for Broken {
            fn poll_read(
                self: Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
                _buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Err(std::io::Error::other("cut")))
            }
        }
        Box::pin(Broken)
    }

    #[tokio::test]
    async fn a_page_past_the_most_is_the_most_as_on_the_host() {
        let bucket = TestBucket::default();
        let count = MAX_LIST_PAGE + 1;
        for i in 0..count {
            bucket
                .put(&format!("k{i:06}"), body(b""), WriteOptions::default())
                .await
                .unwrap();
        }
        for limit in [0, MAX_LIST_PAGE + 5] {
            let page = bucket
                .list(ListOptions {
                    limit,
                    ..ListOptions::default()
                })
                .await
                .unwrap();
            assert_eq!(u32::try_from(page.objects.len()), Ok(MAX_LIST_PAGE));
            assert!(page.next_cursor.is_some());
        }
    }

    #[tokio::test]
    async fn a_manifest_names_the_buckets_a_plugin_takes() {
        let manifest = |rows: &str| {
            format!(
                "api_version = 3\nid = \"bucket_probe\"\nversion = \"0.1.0\"\nruntime = \"native\"\n\
                 command = \"./guest\"\nentrypoints = [\"cli\"]\n{rows}\n\
                 [capabilities.network]\nmode = \"deny\"\n"
            )
        };
        let buckets = test_buckets(&manifest(
            "[[buckets]]\nbinding = \"FILES\"\n[[buckets]]\nbinding = \"CACHE\"",
        ))
        .unwrap();
        assert_eq!(buckets.keys().collect::<Vec<_>>(), ["CACHE", "FILES"]);
        let mut bindings = Bindings {
            buckets: buckets.iter().map(|(name, b)| b.binding(name)).collect(),
            ..Bindings::from_values(BindingValues::default())
        };
        let files = bindings.take_named_bucket("FILES").unwrap();
        files
            .bucket
            .put("k", body(b"x"), WriteOptions::default())
            .await
            .unwrap();
        assert_eq!(buckets["FILES"].snapshot().len(), 1);
        assert!(buckets["CACHE"].snapshot().is_empty());

        assert!(test_buckets(&manifest("")).unwrap().is_empty());
        let err = test_buckets(&manifest("[[buckets]]\nbinding = \"files\"")).unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
    }
}
