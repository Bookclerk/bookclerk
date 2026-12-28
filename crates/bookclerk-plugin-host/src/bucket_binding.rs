//! Host-served `[[buckets]]` bindings: the part of one storage destination
//! under the prefix the operator chose, shaped after Workers' R2 binding.
//!
//! The guest never chooses the destination or the prefix: both come from
//! the operator's approval ([`PluginGrant::bucket_targets`]), and a binding
//! is handed out only when the grant also carries `bucket:<BINDING>`. Every
//! key the guest sends is checked by [`bookclerk_plugin_abi::bucket`] and
//! joined to the prefix before the destination's storage backend sees it,
//! and every listed key is stripped of the prefix again, so the guest can
//! neither name nor see an object outside its prefix, nor the records a
//! local destination keeps beside its objects.
//!
//! The backend is looked up on every call, so a binding whose destination
//! is deployed after the guest (or redeployed) works without a respawn, and
//! one whose destination is gone answers `unavailable`.
//!
//! A storage session runs its storage calls one at a time, so storage
//! destinations whose buckets lead back to each other would wait for one
//! another; [`bucket_cycle`] finds such a loop before a grant is saved.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use bookclerk_plugin_abi::bucket::{list_prefix, BucketKey, BucketPrefix};
use bookclerk_plugin_abi::{
    ByteRange, CopyResult, Destination, ListOptions, ListPage, ObjectInfo, ObjectMetadata,
    PluginError, PutResult, ReadResult, WriteOptions, MAX_LIST_PAGE,
};
use bookclerk_plugin_manifest::PluginManifest;
use bookclerk_storage::{ObjectMeta, ObjectProbe, StorageBackend, StorageError};
use tokio::io::AsyncRead;

use crate::consent::{bucket_grant, PluginGrant, PluginGrantStore};

/// Most pages one `list` reads from the destination. Pages that lose half
/// their names to hidden records fill in about ten; the cap only bounds a
/// destination that lists nothing else.
const MAX_LIST_CALLS: usize = 32;

/// Plugin ABI result (the wire error the guest receives).
type Result<T> = std::result::Result<T, PluginError>;

/// Finds the storage backend of a destination deployed on this node.
#[async_trait]
pub trait BucketBackends: Send + Sync {
    /// The backend of the storage destination `destination` (a plugin
    /// instance id), or `None` when it is not deployed here as a
    /// destination.
    async fn backend(&self, destination: &str) -> Option<Arc<dyn StorageBackend>>;
}

/// The node's destination registry, held weakly.
///
/// Guests registered in the registry keep their bucket backends (in their
/// session and in the starter that wakes them on demand), so a strong
/// reference would form a cycle that keeps the registry, and every guest
/// process in it, alive after the host lets go of it. Once the registry is
/// gone every lookup answers `None` (`unavailable`).
#[async_trait]
impl BucketBackends for std::sync::Weak<tokio::sync::RwLock<crate::DestinationRegistry>> {
    async fn backend(&self, destination: &str) -> Option<Arc<dyn StorageBackend>> {
        let registry = self.upgrade()?;
        let backend = registry.read().await.destination_backend(destination);
        backend
    }
}

/// One granted and mapped bucket binding.
#[derive(Clone)]
pub struct BucketDestination {
    /// Where the backend is looked up.
    backends: Arc<dyn BucketBackends>,
    /// Plugin instance id of the storage destination.
    destination: String,
    /// The prefix the guest is confined to.
    prefix: BucketPrefix,
}

impl BucketDestination {
    /// A bucket over `destination`, confined to `prefix`.
    #[must_use]
    pub fn new(
        backends: Arc<dyn BucketBackends>,
        destination: String,
        prefix: BucketPrefix,
    ) -> Self {
        Self {
            backends,
            destination,
            prefix,
        }
    }

    /// The destination's backend, or `unavailable` when it is not deployed.
    async fn backend(&self) -> Result<Arc<dyn StorageBackend>> {
        self.backends
            .backend(&self.destination)
            .await
            .ok_or_else(|| {
                PluginError::unavailable(
                    "the storage destination behind this bucket is not deployed on this node",
                )
            })
    }

    /// One page of the objects the guest may see under `prefix`.
    ///
    /// The destination also lists names the guest can't use, such as the
    /// records a local one keeps beside its objects. They are left out, and
    /// the page is filled from what follows them. `next_cursor` is set only
    /// while another visible object follows, so a listing never ends on an
    /// empty page.
    ///
    /// At most [`MAX_LIST_CALLS`] pages are read from the destination, so a
    /// long run of hidden names can end a page early; its cursor goes on
    /// from there.
    ///
    /// # Arguments
    ///
    /// * `prefix` - The destination prefix, the operator's folder included.
    /// * `cursor` - The cursor of the page before, if any.
    /// * `limit` - Most objects to return, at least 1.
    ///
    /// # Errors
    ///
    /// Returns `unavailable` when the destination is not deployed or fails,
    /// and `invalid_cursor` when it no longer knows the cursor.
    async fn visible_page(
        &self,
        prefix: &str,
        mut cursor: Option<String>,
        limit: u32,
    ) -> Result<ListPage> {
        let backend = self.backend().await?;
        let limit = limit.max(1);
        let mut page = ListPage::default();
        for _ in 0..MAX_LIST_CALLS {
            let kept = u32::try_from(page.objects.len()).unwrap_or(u32::MAX);
            let missing = limit.saturating_sub(kept);
            if missing == 0 {
                // The page is full: look whether a visible object follows.
                // Two names step over the record of the last object.
                let Ok(ahead) = backend.list_page(prefix, cursor.as_deref(), 2).await else {
                    // This page is whole; the next call reports the failure.
                    return Ok(page);
                };
                if ahead
                    .objects
                    .iter()
                    .any(|object| self.prefix.strip(&object.key).is_some())
                {
                    return Ok(page);
                }
                cursor = ahead.next_cursor;
                page.next_cursor.clone_from(&cursor);
            } else {
                let listed = backend
                    .list_page(prefix, cursor.as_deref(), missing)
                    .await
                    .map_err(guest_error)?;
                page.objects
                    .extend(listed.objects.into_iter().filter_map(|object| {
                        Some(ObjectInfo {
                            key: self.prefix.strip(&object.key)?,
                            size: object.size,
                            etag: object.etag,
                            modified_at_ms: object.modified_at_ms,
                            version_id: object.version_id,
                            signature: object.signature,
                        })
                    }));
                cursor = listed.next_cursor;
                page.next_cursor.clone_from(&cursor);
            }
            if cursor.is_none() {
                page.next_cursor = None;
                return Ok(page);
            }
        }
        Ok(page)
    }

    /// Guest metadata for a probe of the checked guest key `key`.
    fn metadata(key: &BucketKey, probe: ObjectProbe) -> ObjectMetadata {
        ObjectMetadata {
            key: key.as_str().to_string(),
            size: probe.size,
            content_type: probe.content_type.or(probe.meta.content_type),
            etag: probe.etag,
            sha256: None,
            modified_at_ms: probe.modified_at_ms,
            version_id: probe.version_id,
            signature: probe.signature,
        }
    }
}

/// The guest-facing error for a storage failure.
///
/// The backend's own message can name the destination's root, bucket or the
/// prefixed key, so only the kind reaches the guest; the detail is logged.
fn guest_error(err: StorageError) -> PluginError {
    match err {
        StorageError::NotFound(_) => PluginError::not_found("bucket object not found"),
        StorageError::InvalidKey(_) => {
            PluginError::invalid_params("the storage destination refused the bucket key")
        }
        StorageError::PayloadTooLarge(_) => {
            PluginError::payload_too_large("the storage destination refused the object size")
        }
        StorageError::Integrity(_) => {
            PluginError::invalid_params("the object body did not match its declared length")
        }
        StorageError::Conflict(_) => PluginError::conflict("the bucket object changed"),
        StorageError::InvalidCursor(_) => {
            PluginError::invalid_cursor("list cursor is not valid; list again from the start")
        }
        other @ (StorageError::Io(_)
        | StorageError::S3(_)
        | StorageError::Remote(_)
        | StorageError::Unsupported(_)
        | StorageError::Other(_)) => {
            tracing::warn!(error = %other, "bucket binding storage call failed");
            PluginError::unavailable("the storage destination failed")
        }
    }
}

#[async_trait(?Send)]
impl Destination for BucketDestination {
    async fn head(&self, key: &str) -> Result<Option<ObjectMetadata>> {
        let key = BucketKey::parse(key)?;
        let probe = self
            .backend()
            .await?
            .head(&self.prefix.scope(&key))
            .await
            .map_err(guest_error)?;
        Ok(probe.map(|probe| Self::metadata(&key, probe)))
    }

    async fn list(&self, options: ListOptions) -> Result<ListPage> {
        let prefix = list_prefix(&options.prefix)?;
        let limit = if options.limit == 0 {
            MAX_LIST_PAGE
        } else {
            options.limit.min(MAX_LIST_PAGE)
        };
        self.visible_page(
            &self.prefix.scope_list(&prefix),
            options.cursor.filter(|cursor| !cursor.is_empty()),
            limit,
        )
        .await
    }

    async fn get(&self, key: &str, range: Option<ByteRange>) -> Result<ReadResult> {
        let key = BucketKey::parse(key)?;
        let range = range.map(|range| bookclerk_storage::ByteRange {
            offset: range.offset,
            length: range.length,
        });
        let (probe, body) = self
            .backend()
            .await?
            .get_stream(&self.prefix.scope(&key), range)
            .await
            .map_err(guest_error)?;
        Ok(ReadResult {
            meta: Self::metadata(&key, probe),
            body,
        })
    }

    async fn put(
        &self,
        key: &str,
        body: Pin<Box<dyn AsyncRead + Send>>,
        options: WriteOptions,
    ) -> Result<PutResult> {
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
        let meta = ObjectMeta {
            content_type: options.content_type,
            content_length: options.content_length,
            ..ObjectMeta::default()
        };
        let put = self
            .backend()
            .await?
            .put_stream(&self.prefix.scope(&key), body, meta)
            .await
            .map_err(guest_error)?;
        Ok(PutResult {
            key: key.as_str().to_string(),
            bytes_written: put.bytes_written,
            etag: put.etag,
            ..PutResult::default()
        })
    }

    async fn copy(&self, _from: &str, _to: &str) -> Result<CopyResult> {
        Err(PluginError::unsupported("copy in a bucket"))
    }

    async fn delete(&self, key: &str) -> Result<()> {
        let key = BucketKey::parse(key)?;
        self.backend()
            .await?
            .delete(&self.prefix.scope(&key))
            .await
            .map_err(guest_error)
    }
}

/// The bucket bindings one session hands its guest.
#[derive(Clone)]
pub struct HostBuckets {
    /// Granted and mapped bindings in manifest order.
    buckets: Vec<(String, BucketDestination)>,
}

impl HostBuckets {
    /// The bindings `manifest` declares that `grant` approves and maps, or
    /// `None` when there are none or the node offers no backends.
    ///
    /// A binding approved without a target is left out (and logged): the
    /// host never picks a destination for the operator. So is one mapped to
    /// `own_instance`, the session's own plugin instance: a storage guest
    /// calling its own bucket would wait on the session that is running it.
    #[must_use]
    pub fn granted(
        backends: Option<Arc<dyn BucketBackends>>,
        manifest: &PluginManifest,
        grant: &PluginGrant,
        own_instance: Option<&str>,
    ) -> Option<Self> {
        let backends = backends?;
        let mut buckets = Vec::new();
        for row in &manifest.buckets {
            if !grant.bindings.contains(&bucket_grant(&row.binding)) {
                continue;
            }
            let Some(target) = grant.bucket_targets.get(&row.binding) else {
                tracing::info!(
                    binding = %row.binding,
                    "bucket binding is approved but not mapped to a storage destination"
                );
                continue;
            };
            if own_instance == Some(target.destination.as_str()) {
                tracing::warn!(
                    binding = %row.binding,
                    "bucket binding is mapped to the plugin's own destination and is not handed out"
                );
                continue;
            }
            let Ok(prefix) = BucketPrefix::parse(&target.prefix) else {
                tracing::warn!(binding = %row.binding, "bucket binding has an unusable prefix");
                continue;
            };
            buckets.push((
                row.binding.clone(),
                BucketDestination::new(Arc::clone(&backends), target.destination.clone(), prefix),
            ));
        }
        (!buckets.is_empty()).then_some(Self { buckets })
    }

    /// The bindings as `open` carries them.
    #[must_use]
    pub fn bindings(&self) -> Vec<(String, Arc<dyn Destination>)> {
        self.buckets
            .iter()
            .map(|(name, bucket)| {
                (
                    name.clone(),
                    Arc::new(bucket.clone()) as Arc<dyn Destination>,
                )
            })
            .collect()
    }
}

/// A plugin instance as [`bucket_cycle`] sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BucketInstance {
    /// Plugin instance id, as [`crate::BucketTarget::destination`] names it.
    pub id: String,
    /// Canonical plugin key; the grant stored under it applies to the instance.
    pub plugin_key: String,
    /// Bucket bindings the plugin's installed manifest declares; the grant's
    /// others are left from an earlier version and are never handed out.
    /// `None` when this node has no manifest for it: every binding of the
    /// grant then counts.
    pub declared: Option<BTreeSet<String>>,
}

/// Finds a loop of bucket mappings that saving `approved` would complete.
///
/// Every instance of a plugin holds the buckets of that plugin's one grant,
/// so each declared, approved and mapped binding leads from each of its
/// instances to the binding's destination. An instance mapped to itself is not a loop:
/// [`HostBuckets::granted`] leaves that binding out.
///
/// # Arguments
///
/// * `grants` - The stored grants; the one `approved` replaces is ignored.
/// * `approved` - The grant about to be saved.
/// * `instances` - Every plugin instance of the library.
///
/// # Returns
///
/// The instance ids along a shortest loop, starting with an instance of the
/// approved plugin and without repeating it at the end, or `None` when no
/// loop passes through that plugin. A loop between other plugins only is
/// not reported, since this grant neither makes nor mends it.
#[must_use]
pub fn bucket_cycle(
    grants: &PluginGrantStore,
    approved: &PluginGrant,
    instances: &[BucketInstance],
) -> Option<Vec<String>> {
    let by_id: BTreeMap<&str, &BucketInstance> = instances
        .iter()
        .map(|instance| (instance.id.as_str(), instance))
        .collect();
    let targets = |id: &str| -> Vec<&str> {
        let Some(instance) = by_id.get(id) else {
            return Vec::new();
        };
        let grant = if instance.plugin_key == approved.plugin_key {
            Some(approved)
        } else {
            grants.get_by_plugin_key(&instance.plugin_key)
        };
        grant
            .into_iter()
            .flat_map(|grant| {
                grant.bucket_targets.iter().filter(|(binding, _)| {
                    grant.bindings.contains(&bucket_grant(binding))
                        && instance
                            .declared
                            .as_ref()
                            .is_none_or(|declared| declared.contains(*binding))
                })
            })
            .map(|(_, target)| target.destination.as_str())
            .filter(|destination| *destination != id)
            .collect()
    };
    instances
        .iter()
        .filter(|instance| instance.plugin_key == approved.plugin_key)
        .filter_map(|start| {
            let start = start.id.as_str();
            // Breadth first, remembering how each instance was reached.
            let mut reached_from: BTreeMap<&str, &str> = BTreeMap::new();
            let mut queue = VecDeque::from([start]);
            while let Some(id) = queue.pop_front() {
                for next in targets(id) {
                    if next == start {
                        let mut path = vec![id.to_string()];
                        let mut at = id;
                        while let Some(previous) = reached_from.get(at) {
                            path.push((*previous).to_string());
                            at = previous;
                        }
                        path.reverse();
                        return Some(path);
                    }
                    if !reached_from.contains_key(next) {
                        reached_from.insert(next, id);
                        queue.push_back(next);
                    }
                }
            }
            None
        })
        .min_by_key(Vec::len)
}

#[cfg(test)]
#[path = "bucket_binding_tests.rs"]
mod tests;
