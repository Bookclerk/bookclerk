//! Same-origin cover images: `GET /api/covers/{token}/{size}`.
//!
//! Storefront and metadata responses name covers by remote URL. Next to each,
//! the API hands out a same-origin path so a client need not load the remote
//! URL, and this module turns a request for that path into a JPEG.
//!
//! - **Tokens.** A cover path carries the remote URL and an HMAC of it under a
//!   key that never leaves this node, so the route only ever fetches URLs the
//!   server itself put in a response. A forged or edited token is a 404.
//! - **Fetching.** The first plugin that exports the `mediaDownload` entrypoint
//!   downloads the image (public HTTPS hosts only, size-capped); the host
//!   makes no request of its own.
//! - **Processing.** The media pool's confined cover worker checks the file
//!   signature, decodes under limits and re-encodes it, so the bytes served
//!   are never the bytes downloaded. A download makes the full image and the
//!   [`CoverSize`] that was asked for; another size is made from the full
//!   image on its first request, so a size nobody draws is never made.
//! - **Cache.** The JPEGs land in `cache/covers/<sha256(url)>/`, written
//!   to a temporary directory and renamed into place. The cache's journal
//!   index (see `index`) records when each entry was fetched, until when
//!   it is fresh, upstream's validators and when it was last served. One
//!   request per URL does the work while the others wait for it, and a URL
//!   that failed is not retried for `FAILURE_TTL`.
//! - **Retention.** The [`Limits`] come from the library's `core.cache`
//!   document and this node's override, re-read at every heartbeat. The
//!   heartbeat asks [`CoverService::maintain`] whether a sweep is due and
//!   queues a `cache_sweep` job pinned to this node when it is (see
//!   `crate::cache_jobs`); the job runs [`CoverService::sweep`]. A sweep is
//!   due when the limits changed, a write took the cache past its budget or
//!   found the disk low, or `SWEEP_INTERVAL` has passed. Least recently
//!   served entries are evicted once the cache passes its budget, and
//!   entries unviewed for longer than the limit are evicted. When the disk
//!   holding the cache has less free space than `free_floor`, the cache
//!   shrinks to half its budget and new images are served without being
//!   kept. An evicted entry is first renamed into `.trash`, so a
//!   half-deleted entry is never served.
//! - **Freshness.** Upstream's caching headers decide how long an image is
//!   fresh (see [`upstream_policy`]); an image sent with `no-store` is
//!   served but not kept. A cover path always names the same image, so a
//!   cached cover is never refreshed. Any other image (a profile picture, a
//!   store icon) is served from the cache while fresh; once stale, the
//!   cached copy is still served while a background request revalidates it
//!   with upstream's validators. A `304` extends its lifetime, a new image
//!   replaces it, and a failure keeps the old copy.

mod index;

use bookclerk_config::task::JoinSetExt as _;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use bookclerk_cover::http_cache::{
    upstream_policy, Storage, UpstreamHeaders, UpstreamPolicy, Validators,
};
use bookclerk_cover::token::{self, gravatar_url, is_coverable, TokenKey};
use bookclerk_media::{CoverSet, CoverSize, CoverSizes, Rendition};
use index::{Entry, Index, Stamp};
use sha2::{Digest, Sha256};

/// Where the API mounts cover paths.
pub(crate) const ROUTE_PREFIX: &str = "/api/covers";

/// Where the API mounts signed images that are not covers (profile
/// pictures, remote logos): the same tokens, served as a 128 px JPEG with a
/// daily browser cache header instead of `immutable`.
pub(crate) const IMAGE_PREFIX: &str = "/api/images";

/// Longest time between two sweeps of a cache that is under budget, so
/// entries unviewed for longer than the limit go within the hour.
pub(crate) const SWEEP_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Largest free-disk floor: the cache stops growing when its disk has less
/// than 5% of its size free, or less than this on a disk over 40 GiB.
const MAX_FREE_FLOOR_BYTES: u64 = 2 << 30;

/// Reads the free and total space of the disk holding a directory, or
/// `None` when the platform cannot tell.
type DiskSpace = fn(&Path) -> Option<bookclerk_sandbox::FilesystemSpace>;

/// What one eviction sweep did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub struct SweepReport {
    /// Entries that left the cache.
    pub evicted: usize,
    /// Indexed bytes before the sweep.
    pub before: u64,
    /// Indexed bytes after it.
    pub after: u64,
    /// Whether the disk was below [`free_floor`], so the cache was shrunk
    /// to half its budget.
    pub low_disk: bool,
}

/// Retention limits a cache enforces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub struct Limits {
    /// Bytes the cache may hold before the least recently served entries
    /// are evicted.
    pub budget: u64,
    /// How long an entry may go unserved before it is evicted.
    pub unviewed: Duration,
}

impl Limits {
    /// The limits a node applies: its own budget override, else the
    /// library's budget, and the library's unviewed age.
    ///
    /// # Arguments
    ///
    /// * `library` - The library's `core.cache` document, or its defaults.
    /// * `node` - This node's runtime document, or its defaults.
    pub fn from_settings(
        library: &bookclerk_control_plane::CacheSettingsV1,
        node: &bookclerk_control_plane::NodeRuntimeSettingsV1,
    ) -> Self {
        Self {
            budget: library.budget_for(node),
            unviewed: Duration::from_secs(u64::from(library.unviewed_days) * 24 * 60 * 60),
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::from_settings(
            &bookclerk_control_plane::CacheSettingsV1::default(),
            &bookclerk_control_plane::NodeRuntimeSettingsV1::new(),
        )
    }
}

/// How long a URL that could not be fetched or decoded is answered from
/// memory with the same failure instead of being fetched again.
pub(crate) const FAILURE_TTL: Duration = Duration::from_secs(10 * 60);

/// Most covers one search response warms in the background.
pub(crate) const PREFETCH_LIMIT: usize = 24;

/// Background prefetch batches downloading at once; a search while both are
/// busy prefetches nothing and its covers load on request.
const PREFETCH_BATCHES: usize = 2;

/// Downloads at once for images whose address the caller picks (a
/// Gravatar hash), so a burst of new addresses can't queue unbounded
/// fetches; a request over the limit is answered `503` and the web app
/// shows its fallback.
const OPEN_FETCHES: usize = 4;

/// Background revalidations of stale images running at once; a stale image
/// served while all are busy is checked on a later request instead.
const REVALIDATIONS: usize = 4;

/// Most cached covers one backfill pass fingerprints
/// ([`backfill_fingerprints`]), so the node's housekeeping job stays short.
pub(crate) const BACKFILL_PER_PASS: usize = 32;

/// Failures remembered at once; older ones are dropped first when full.
const MAX_FAILURES: usize = 4096;

/// File holding this node's token key inside the cache directory.
const KEY_FILE: &str = "token.key";

/// Directory, inside the cache, where entries are assembled before they are
/// renamed into place.
const STAGING_DIR: &str = ".staging";

/// Directory, inside the cache, where evicted entries are renamed before
/// they are deleted.
const TRASH_DIR: &str = ".trash";

/// Why a cover could not be served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoverFailure {
    /// The token is malformed or was not issued by this node.
    UnknownToken,
    /// Nothing on this node can fetch or process covers right now (no
    /// `media_download` plugin, isolation unavailable, or no cache directory).
    Unavailable(String),
    /// The image host answered that the image does not exist (HTTP `404`
    /// or `410`), such as a Gravatar for an address that has none: an
    /// expected miss, answered `404` rather than a gateway failure.
    Missing(String),
    /// The download failed or the image was refused.
    Refused(String),
}

/// One image to download, with what to revalidate a cached copy with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FetchRequest {
    /// The remote image.
    pub(crate) url: String,
    /// Upstream's validators from the cached copy; empty for a plain fetch.
    pub(crate) validators: Validators,
}

impl FetchRequest {
    /// A plain fetch of `url`, for an image with no cached copy.
    fn plain(url: String) -> Self {
        Self {
            url,
            validators: Validators::default(),
        }
    }
}

/// What came back for one [`FetchRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Download {
    /// The image, still to be processed, and what upstream's headers say
    /// about keeping it.
    Body {
        /// The downloaded bytes, untrusted.
        bytes: Vec<u8>,
        /// Upstream's caching policy for them.
        policy: UpstreamPolicy,
    },
    /// Upstream answered `304 Not Modified` to the request's validators.
    NotModified {
        /// Upstream's caching policy for the cached copy from now on.
        policy: UpstreamPolicy,
    },
    /// The image host answered that the image does not exist (HTTP `404`
    /// or `410`), and the plugin's reason.
    Missing(String),
    /// The download failed, and why.
    Failed(String),
}

/// What the cover service needs from the rest of the daemon: a way to
/// download images and a way to process one.
pub(crate) trait CoverBackend: Send + Sync + 'static {
    /// Downloads each request's image, returning one outcome per request in
    /// order. A request with validators may come back
    /// [`Download::NotModified`]; one without never does.
    ///
    /// # Errors
    ///
    /// [`CoverFailure::Unavailable`] when nothing can fetch covers at all.
    fn fetch(
        &self,
        requests: Vec<FetchRequest>,
    ) -> impl Future<Output = Result<Vec<Download>, CoverFailure>> + Send;

    /// Turns downloaded bytes, or a cached full image, into the JPEG
    /// `sizes` to serve.
    ///
    /// # Errors
    ///
    /// [`CoverFailure::Refused`] for an image that is not one, and
    /// [`CoverFailure::Unavailable`] when no confined worker can run.
    fn process(
        &self,
        bytes: Vec<u8>,
        sizes: CoverSizes,
    ) -> impl Future<Output = Result<CoverSet, CoverFailure>> + Send;
}

/// The production backend: the integration registry's `media_download` plugins and
/// the media pool's cover worker.
pub(crate) struct LiveBackend {
    /// Loaded integration guests, read when a cover is fetched.
    pub(crate) integrations: Arc<tokio::sync::RwLock<bookclerk_integrations::IntegrationRegistry>>,
}

impl CoverBackend for LiveBackend {
    async fn fetch(&self, requests: Vec<FetchRequest>) -> Result<Vec<Download>, CoverFailure> {
        let fetcher = self
            .integrations
            .read()
            .await
            .media_downloaders()
            .into_iter()
            .next()
            .ok_or_else(|| CoverFailure::Unavailable("no deployed plugin fetches covers".into()))?;
        let max_bytes = u32::try_from(bookclerk_cover::MAX_INPUT_BYTES).unwrap_or(u32::MAX);
        let conditional: Vec<bool> = requests
            .iter()
            .map(|request| !request.validators.is_empty())
            .collect();
        let conditions = if conditional.contains(&true) {
            requests
                .iter()
                .map(|request| bookclerk_plugin_abi::DownloadCondition {
                    if_none_match: request.validators.if_none_match().map(str::to_owned),
                    if_modified_since: request.validators.if_modified_since(),
                })
                .collect()
        } else {
            Vec::new()
        };
        let params = bookclerk_plugin_abi::MediaDownloadParams {
            urls: requests.into_iter().map(|request| request.url).collect(),
            max_bytes,
            conditions,
            media: bookclerk_plugin_abi::RemoteMedia::Image,
            ..bookclerk_plugin_abi::MediaDownloadParams::default()
        };
        let fetched = fetcher
            .download_media(params)
            .await
            .map_err(|err| CoverFailure::Unavailable(format!("cover fetch failed: {err}")))?;
        let received = SystemTime::now();
        let mut fetched = fetched.into_iter();
        Ok(conditional
            .into_iter()
            .map(|conditional| match fetched.next() {
                Some(cover) => download(cover, conditional, received),
                None => Download::Failed("no answer for this URL".into()),
            })
            .collect())
    }

    async fn process(&self, bytes: Vec<u8>, sizes: CoverSizes) -> Result<CoverSet, CoverFailure> {
        bookclerk_media::pool()
            .process_cover(bytes, sizes)
            .await
            .map_err(|err| {
                use bookclerk_media::MediaError;
                match err {
                    MediaError::Cover(message) => CoverFailure::Refused(message),
                    MediaError::Worker { .. }
                    | MediaError::NotIsolated { .. }
                    | MediaError::InputMissing(_)
                    | MediaError::OutputMissing(_)
                    | MediaError::Mp4(_)
                    | MediaError::Native(_)
                    | MediaError::Tags(_)
                    | MediaError::Archive(_)
                    | MediaError::Io(_)
                    | MediaError::Other(_) => CoverFailure::Unavailable(err.to_string()),
                }
            })
    }
}

/// One plugin answer as a [`Download`].
///
/// # Arguments
///
/// * `cover` - The plugin's answer.
/// * `conditional` - Whether the request carried validators; a
///   `304 Not Modified` to a plain request is refused.
/// * `received` - When the answer arrived, for upstream's freshness.
fn download(
    cover: bookclerk_integrations::FetchedMedia,
    conditional: bool,
    received: SystemTime,
) -> Download {
    let headers = &cover.headers;
    let policy = upstream_policy(
        &UpstreamHeaders {
            cache_control: headers.cache_control.as_deref().map(str::as_bytes),
            expires: headers.expires.as_deref().map(str::as_bytes),
            date: headers.date.as_deref().map(str::as_bytes),
            age: headers.age.as_deref().map(str::as_bytes),
            etag: headers.etag.as_deref().map(str::as_bytes),
            last_modified: headers.last_modified.as_deref().map(str::as_bytes),
        },
        received,
    );
    match (cover.body, cover.not_modified, cover.error) {
        (Some(bytes), _, _) => Download::Body { bytes, policy },
        (None, true, _) if conditional => Download::NotModified { policy },
        (None, true, _) => Download::Failed("not modified, but nothing was asked".into()),
        (None, false, Some(error)) if cover.missing => Download::Missing(error),
        (None, false, Some(error)) => Download::Failed(error),
        (None, false, None) => Download::Failed("no body".into()),
    }
}

/// The image a plain (unconditional) fetch downloaded, or why there is none.
///
/// # Arguments
///
/// * `download` - The backend's answer for one URL fetched without
///   validators.
///
/// # Returns
///
/// The bytes and upstream's caching policy for them.
///
/// # Errors
///
/// [`CoverFailure::Missing`] when the image host said the image does not
/// exist, and [`CoverFailure::Refused`] for any other failure, including a
/// `304` that a plain request cannot get.
fn plain_image(download: Download) -> Result<(Vec<u8>, UpstreamPolicy), CoverFailure> {
    match download {
        Download::Body { bytes, policy } => Ok((bytes, policy)),
        Download::Missing(error) => Err(CoverFailure::Missing(error)),
        Download::Failed(error) => Err(CoverFailure::Refused(error)),
        Download::NotModified { .. } => Err(CoverFailure::Refused(
            "not modified, but nothing was asked".into(),
        )),
    }
}

/// Whether a cached image is checked with its source once it is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refresh {
    /// A cover: the address always names the same image, so the cached copy
    /// is served for as long as it is kept.
    Never,
    /// An image that can change at its address (a profile picture, a store
    /// icon): once stale, the cached copy is served while a background
    /// request revalidates it.
    WhenStale,
}

impl Refresh {
    /// The browser's `Cache-Control` for an image refreshed this way.
    fn cache_control(self) -> &'static str {
        match self {
            Self::Never => IMMUTABLE,
            Self::WhenStale => CHANGEABLE,
        }
    }
}

/// Signs cover URLs into same-origin paths and serves the processed images.
#[doc(hidden)]
pub struct CoverService {
    /// `cache/covers`, or `None` for a service that only signs (tests).
    dir: Option<PathBuf>,
    /// Key for the token HMAC.
    key: TokenKey,
    /// The cache's journal index: freshness, validators, last served and
    /// size of every entry.
    index: Arc<Mutex<Index>>,
    /// Whether an eviction sweep is running.
    sweeping: Arc<AtomicBool>,
    /// Whether a sweep is wanted before the next [`SWEEP_INTERVAL`]: a
    /// write took the cache past its budget or found the disk low, or a
    /// sweep was asked for while one was running. The next
    /// [`CoverService::maintain`] reports it due, so neither is lost.
    sweep_pending: Arc<AtomicBool>,
    /// Whether the last check found the disk below [`free_floor`]; new
    /// images are then served without being kept.
    low_disk: Arc<AtomicBool>,
    /// The retention limits in force.
    limits: Mutex<Limits>,
    /// When the last sweep started, for [`SWEEP_INTERVAL`].
    last_sweep: Mutex<Option<Instant>>,
    /// When the last sweep finished, for the node's heartbeat.
    swept_at: Arc<Mutex<Option<SystemTime>>>,
    /// Since when a queued `cache_sweep` job has been waiting for a worker,
    /// cleared when any sweep starts; the heartbeat sweeps without the job
    /// once it has waited too long.
    queued_since: Mutex<Option<Instant>>,
    /// Reads the free and total space of the disk holding a directory:
    /// [`bookclerk_sandbox::filesystem_space`] outside tests.
    disk: DiskSpace,
    /// One lock per URL being processed, by cache key.
    flights: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Recent failures by cache key: when, and why.
    failures: Mutex<HashMap<String, (Instant, CoverFailure)>>,
    /// Cache keys a background batch is downloading, so overlapping
    /// searches do not download them again.
    prefetching: Mutex<HashSet<String>>,
    /// One permit per background batch, at most [`PREFETCH_BATCHES`].
    batches: Arc<tokio::sync::Semaphore>,
    /// One permit per download of an image whose address the caller picks,
    /// at most [`OPEN_FETCHES`].
    open_fetches: Arc<tokio::sync::Semaphore>,
    /// One permit per background revalidation, at most [`REVALIDATIONS`].
    revalidations: Arc<tokio::sync::Semaphore>,
    /// Where each processed cover's fingerprint is recorded, once the
    /// library is open ([`CoverService::record_fingerprints_in`]).
    fingerprints: std::sync::OnceLock<Arc<tokio::sync::RwLock<bookclerk_library::LibraryStore>>>,
    /// Cache keys whose cached image the backfill could not fingerprint,
    /// so later passes move on to others; forgotten at restart.
    unprintable: Mutex<HashSet<String>>,
}

impl std::fmt::Debug for CoverService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoverService")
            .field("dir", &self.dir)
            .field("limits", &*lock(&self.limits))
            .finish_non_exhaustive()
    }
}

impl CoverService {
    /// A service caching under `dir`, creating it and its token key when
    /// missing.
    ///
    /// # Errors
    ///
    /// The I/O error when the directory or the key cannot be created or read.
    pub fn open(dir: PathBuf, limits: Limits) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let key = load_or_create_key(&dir.join(KEY_FILE))?;
        // Leftovers of an interrupted write or sweep.
        let _ = std::fs::remove_dir_all(dir.join(STAGING_DIR));
        let _ = std::fs::remove_dir_all(dir.join(TRASH_DIR));
        let index = Index::open(&dir);
        Ok(Self::with(Some(dir), key, limits, index))
    }

    /// A service that signs paths but has nowhere to cache, so every image
    /// request is [`CoverFailure::Unavailable`]. Used when the cache directory
    /// cannot be created, and by tests that do not serve covers.
    pub fn detached() -> Self {
        Self::with(None, random_key(), Limits::default(), Index::detached())
    }

    /// The service from its parts.
    fn with(dir: Option<PathBuf>, key: TokenKey, limits: Limits, index: Index) -> Self {
        Self {
            dir,
            key,
            index: Arc::new(Mutex::new(index)),
            sweeping: Arc::new(AtomicBool::new(false)),
            sweep_pending: Arc::new(AtomicBool::new(false)),
            low_disk: Arc::new(AtomicBool::new(false)),
            limits: Mutex::new(limits),
            last_sweep: Mutex::new(None),
            swept_at: Arc::new(Mutex::new(None)),
            queued_since: Mutex::new(None),
            disk: bookclerk_sandbox::filesystem_space,
            flights: Mutex::default(),
            failures: Mutex::default(),
            prefetching: Mutex::default(),
            batches: Arc::new(tokio::sync::Semaphore::new(PREFETCH_BATCHES)),
            open_fetches: Arc::new(tokio::sync::Semaphore::new(OPEN_FETCHES)),
            revalidations: Arc::new(tokio::sync::Semaphore::new(REVALIDATIONS)),
            fingerprints: std::sync::OnceLock::new(),
            unprintable: Mutex::default(),
        }
    }

    /// Records the fingerprint of every cover processed from now on in
    /// the library `library` holds at the time (`cover_fingerprints`, and
    /// `cover_sources` for its address). A second call keeps the first.
    pub fn record_fingerprints_in(
        &self,
        library: Arc<tokio::sync::RwLock<bookclerk_library::LibraryStore>>,
    ) {
        let _ = self.fingerprints.set(library);
    }

    /// Records `set`'s fingerprint for the image whose SHA-256 is
    /// `image_sha256`, served by the address whose cache key is `key`, in
    /// the background. A failed write is logged; the cover is still served.
    fn remember_fingerprint(&self, key: &str, image_sha256: String, set: &CoverSet) {
        let Some(library) = self.fingerprints.get().cloned() else {
            return;
        };
        let print = bookclerk_library::CoverPrint {
            fingerprint: set.fingerprint.bits(),
            width: set.source_width,
            height: set.source_height,
        };
        let key = key.to_owned();
        bookclerk_config::task::spawn(async move {
            let store = library.read().await.clone();
            if let Err(err) = store
                .record_cover_fingerprint(&image_sha256, print, Some(&key))
                .await
            {
                tracing::warn!(error = %err, "could not record a cover fingerprint");
            }
        });
    }

    /// Fingerprints up to `limit` covers that were cached before their
    /// fingerprints were recorded (`docs/adr/cover-fingerprints.md`).
    ///
    /// Each one's cached full-size JPEG goes through `backend`'s confined
    /// worker; the fingerprint is recorded under that JPEG's SHA-256 and the
    /// entry's address. The JPEG is the downloaded image re-encoded and at
    /// most [`bookclerk_cover::FULL_MAX_EDGE`] on its longer side, so its
    /// hash lands within a few bits of the original's; the next download of
    /// the address records the original and moves the address to it.
    ///
    /// # Arguments
    ///
    /// * `backend` - Processes each cached image.
    /// * `limit` - Most images to fingerprint in this pass.
    /// * `cancelled` - Asked before each image; `true` ends the pass.
    ///
    /// # Returns
    ///
    /// How many fingerprints were recorded; zero without a cache directory,
    /// before [`CoverService::record_fingerprints_in`], or on a low disk.
    pub(crate) async fn backfill_with<B, C, F>(
        &self,
        backend: &B,
        limit: usize,
        cancelled: C,
    ) -> usize
    where
        B: CoverBackend,
        C: Fn() -> F,
        F: std::future::Future<Output = bool>,
    {
        let (Some(dir), Some(library)) = (self.dir.as_deref(), self.fingerprints.get().cloned())
        else {
            return 0;
        };
        if self.low_disk.load(Ordering::Acquire) {
            return 0;
        }
        let keys: Vec<String> = {
            let skipped = lock(&self.unprintable);
            lock(&self.index)
                .keys()
                .into_iter()
                .filter(|key| !skipped.contains(key))
                .collect()
        };
        let store = library.read().await.clone();
        let lookup = usize::try_from(bookclerk_library::MAX_COVER_CANDIDATES).unwrap_or(1);
        let mut recorded = 0;
        for part in keys.chunks(lookup.max(1)) {
            let known = match store.recorded_cover_urls(part).await {
                Ok(known) => known,
                Err(err) => {
                    tracing::warn!(error = %err, "could not read recorded cover fingerprints");
                    return recorded;
                }
            };
            for key in part.iter().filter(|key| !known.contains(*key)) {
                if recorded >= limit || cancelled().await {
                    return recorded;
                }
                let Some(bytes) = read_cached(dir, key, CoverSize::Full).await else {
                    // Evicted since the keys were read.
                    continue;
                };
                let image_sha256 = hex::encode(Sha256::digest(&bytes));
                let set = match backend.process(bytes, CoverSizes::NONE).await {
                    Ok(set) => set,
                    Err(CoverFailure::Unavailable(reason)) => {
                        tracing::debug!(%reason, "no cover worker; fingerprint backfill stops");
                        return recorded;
                    }
                    Err(failure) => {
                        tracing::debug!(?failure, "a cached cover could not be fingerprinted");
                        lock(&self.unprintable).insert(key.clone());
                        continue;
                    }
                };
                let print = bookclerk_library::CoverPrint {
                    fingerprint: set.fingerprint.bits(),
                    width: set.source_width,
                    height: set.source_height,
                };
                match store
                    .record_cover_fingerprint_if_unlinked(&image_sha256, print, key)
                    .await
                {
                    Ok(()) => recorded += 1,
                    Err(err) => {
                        tracing::warn!(error = %err, "could not record a cover fingerprint");
                        return recorded;
                    }
                }
            }
        }
        recorded
    }

    /// The same-origin path for a remote cover URL, without a size: append
    /// `/128`, `/360` or `/full`.
    ///
    /// # Returns
    ///
    /// `None` for anything but an absolute `https` URL with a host, or one
    /// over 2048 bytes.
    pub fn path_for(&self, url: &str) -> Option<String> {
        let url = url.trim();
        if !is_coverable(url) {
            return None;
        }
        let token = token::sign(&self.key, url)?;
        Some(format!("{ROUTE_PREFIX}/{token}"))
    }

    /// Fills `path` from `url` for one response item.
    pub fn decorate(&self, url: Option<&str>, path: &mut Option<String>) {
        *path = url.and_then(|url| self.path_for(url));
    }

    /// The same-origin 128 px source for a remote image that is not a cover
    /// (a store icon, a sign-in provider's profile picture), so the web app
    /// can show it under an `img-src 'self'` policy. It is served by
    /// [`get_image`], which the browser asks for again daily, unlike a cover
    /// path.
    ///
    /// # Returns
    ///
    /// `None` for anything but an absolute `https` URL with a host, or one
    /// over 2048 bytes.
    pub fn thumb_src(&self, url: &str) -> Option<String> {
        let url = url.trim();
        if !is_coverable(url) {
            return None;
        }
        let token = token::sign(&self.key, url)?;
        Some(format!("{IMAGE_PREFIX}/{token}"))
    }

    /// An image source the web app may load under `img-src 'self'`: a
    /// same-origin path as is, a remote `https` URL as its
    /// [`Self::thumb_src`].
    ///
    /// # Returns
    ///
    /// `None` for anything else (a protocol-relative URL, plain `http`).
    pub fn same_origin_src(&self, src: &str) -> Option<String> {
        let src = src.trim();
        // A tab or newline inside the path would be dropped by the browser's
        // URL parser, turning `/\t/host` into `//host`.
        if src.chars().any(|c| c.is_ascii_control()) {
            return None;
        }
        if src.starts_with('/') && !src.starts_with("//") && !src.starts_with("/\\") {
            Some(src.to_owned())
        } else {
            self.thumb_src(src)
        }
    }

    /// The remote URL a token names, when this node issued it.
    pub(crate) fn open_token(&self, token: &str) -> Option<String> {
        token::open(&self.key, token)
    }

    /// The JPEG for `size` of the cover a token names, fetching and processing
    /// it on first use.
    ///
    /// # Errors
    ///
    /// [`CoverFailure::UnknownToken`] for a token this node did not issue,
    /// and the cached or fresh failure otherwise.
    #[cfg(test)]
    pub(crate) async fn image<B: CoverBackend>(
        self: &Arc<Self>,
        backend: &Arc<B>,
        token: &str,
        size: CoverSize,
    ) -> Result<Vec<u8>, CoverFailure> {
        let url = self.open_token(token).ok_or(CoverFailure::UnknownToken)?;
        self.image_for_url(backend, url, size, Refresh::Never).await
    }

    /// [`Self::image_detached`] for an image whose address the caller picks:
    /// a cached image is served as usual, but a download needs one of
    /// [`OPEN_FETCHES`] permits, held until it finishes.
    ///
    /// # Errors
    ///
    /// [`CoverFailure::Unavailable`] when every permit is taken, otherwise as
    /// [`Self::image_for_url`].
    pub(crate) async fn image_admitted<B: CoverBackend>(
        self: &Arc<Self>,
        backend: Arc<B>,
        url: String,
        size: CoverSize,
        refresh: Refresh,
    ) -> Result<Vec<u8>, CoverFailure> {
        if let Some(dir) = &self.dir {
            let key = cache_key(&url);
            if let Some(bytes) = self.cached(&backend, dir, &key, &url, size, refresh).await {
                return Ok(bytes);
            }
        }
        let permit = Arc::clone(&self.open_fetches)
            .try_acquire_owned()
            .map_err(|_| CoverFailure::Unavailable("too many image downloads at once".into()))?;
        let service = Arc::clone(self);
        bookclerk_config::task::spawn(async move {
            let outcome = service.image_for_url(&backend, url, size, refresh).await;
            drop(permit);
            outcome
        })
        .await
        .unwrap_or_else(|err| {
            Err(CoverFailure::Unavailable(format!(
                "cover task failed: {err}"
            )))
        })
    }

    /// [`Self::image_for_url`] in its own task, so a caller that is dropped
    /// (a request past its deadline, a cancelled acquire) never abandons a
    /// flight: the cover is still fetched, cached and its flight released,
    /// and the next request is served from disk.
    ///
    /// # Errors
    ///
    /// As [`Self::image_for_url`].
    pub(crate) async fn image_detached<B: CoverBackend>(
        self: &Arc<Self>,
        backend: Arc<B>,
        url: String,
        size: CoverSize,
        refresh: Refresh,
    ) -> Result<Vec<u8>, CoverFailure> {
        let service = Arc::clone(self);
        bookclerk_config::task::spawn(async move {
            service.image_for_url(&backend, url, size, refresh).await
        })
        .await
        .unwrap_or_else(|err| {
            Err(CoverFailure::Unavailable(format!(
                "cover task failed: {err}"
            )))
        })
    }

    /// The JPEG for `size` of the image at `url`, fetching and processing it
    /// on first use. With [`Refresh::WhenStale`], a stale cached copy is
    /// served while it is revalidated in the background.
    ///
    /// # Errors
    ///
    /// The cached or fresh failure.
    pub(crate) async fn image_for_url<B: CoverBackend>(
        self: &Arc<Self>,
        backend: &Arc<B>,
        url: String,
        size: CoverSize,
        refresh: Refresh,
    ) -> Result<Vec<u8>, CoverFailure> {
        if !is_coverable(&url) {
            return Err(CoverFailure::Refused("not an https URL".into()));
        }
        let dir = self
            .dir
            .clone()
            .ok_or_else(|| CoverFailure::Unavailable("no cover cache".into()))?;
        let key = cache_key(&url);
        if let Some(bytes) = self.cached(backend, &dir, &key, &url, size, refresh).await {
            return Ok(bytes);
        }

        let started = std::time::Instant::now();
        let flight = self.flight(&key);
        let guard = flight.lock().await;
        let waited = started.elapsed();
        // Whoever held the lock may have just written it.
        if let Some(bytes) = read_cached(&dir, &key, size).await {
            drop(guard);
            self.land(&key, &flight);
            tracing::debug!(
                wait_ms = millis(waited),
                "cover served after another request fetched it"
            );
            return Ok(bytes);
        }
        if let Some(bytes) = self.sized(&**backend, &dir, &key, size).await {
            drop(guard);
            self.land(&key, &flight);
            // The image a size is made from can be stale too.
            self.served_from_cache(backend, &key, &url, refresh);
            return Ok(bytes);
        }
        let outcome = match self.recent_failure(&key) {
            Err(failure) => Err(failure),
            Ok(()) => {
                let fetch_started = std::time::Instant::now();
                let fetched = backend
                    .fetch(vec![FetchRequest::plain(url)])
                    .await
                    .and_then(|mut downloads| match downloads.pop() {
                        Some(download) => plain_image(download),
                        None => Err(CoverFailure::Refused("no answer".into())),
                    });
                let fetch_time = fetch_started.elapsed();
                match fetched {
                    Ok((bytes, policy)) => {
                        let input_bytes = bytes.len();
                        let image_sha256 = hex::encode(Sha256::digest(&bytes));
                        let process_started = std::time::Instant::now();
                        let sizes = CoverSizes::only(CoverSize::Full).with(size);
                        let processed = backend.process(bytes, sizes).await;
                        let process_time = process_started.elapsed();
                        let write_started = std::time::Instant::now();
                        let stored = match processed {
                            Ok(set) => Ok(self.keep(&dir, &key, set, policy, image_sha256).await),
                            Err(failure) => Err(failure),
                        };
                        // The split a slow cover response can't show: time
                        // waiting for another request's fetch of the same
                        // cover, the download, the media worker (including
                        // its queue), and the cache write.
                        tracing::debug!(
                            wait_ms = millis(waited),
                            fetch_ms = millis(fetch_time),
                            process_ms = millis(process_time),
                            write_ms = millis(write_started.elapsed()),
                            input_bytes,
                            ok = stored.is_ok(),
                            "cover fetched and processed"
                        );
                        stored
                    }
                    Err(failure) => Err(failure),
                }
            }
        };
        // Recorded before the flight is released, so a request waiting on it
        // sees the failure instead of fetching again.
        if let Err(failure) = &outcome {
            self.note_failure(&key, failure);
        }
        drop(guard);
        self.land(&key, &flight);
        outcome.and_then(|set| {
            set.get(size)
                .or_else(|| set.get(CoverSize::Full))
                .map(<[u8]>::to_vec)
                .ok_or_else(|| CoverFailure::Unavailable("the worker made no image".into()))
        })
    }

    /// One size of the cached entry for `key`, noting that it was served
    /// and, for [`Refresh::WhenStale`], revalidating it in the background
    /// when it is stale.
    ///
    /// # Returns
    ///
    /// `None` when the entry is not on disk.
    async fn cached<B: CoverBackend>(
        self: &Arc<Self>,
        backend: &Arc<B>,
        dir: &Path,
        key: &str,
        url: &str,
        size: CoverSize,
        refresh: Refresh,
    ) -> Option<Vec<u8>> {
        let bytes = read_cached(dir, key, size).await?;
        self.served_from_cache(backend, key, url, refresh);
        Some(bytes)
    }

    /// Notes that the cached entry for `key` was served and, for
    /// [`Refresh::WhenStale`], revalidates it in the background when it is
    /// stale. The caller must not hold the entry's flight, which the
    /// revalidation takes.
    fn served_from_cache<B: CoverBackend>(
        self: &Arc<Self>,
        backend: &Arc<B>,
        key: &str,
        url: &str,
        refresh: Refresh,
    ) {
        let now = Stamp::now();
        // An entry on disk the index has no record of (a sweep racing a
        // write) is stale: nothing says how long it stays fresh, and a
        // revalidation writes and indexes it again.
        let stale = lock(&self.index)
            .get(key)
            .is_none_or(|entry| entry.is_stale(now));
        self.note_served(key, now);
        if stale && refresh == Refresh::WhenStale {
            self.revalidate(Arc::clone(backend), url.to_owned(), key.to_owned());
        }
    }

    /// Makes `size` of the cached entry for `key` from its full image and
    /// keeps it beside the others, so it is made once and only when
    /// somebody asks for it. The caller holds the entry's flight.
    ///
    /// # Returns
    ///
    /// The JPEG, or the full image while no worker can make a smaller one.
    /// `None` when there is no entry, or its full image cannot be read back,
    /// so the cover has to be downloaded again.
    async fn sized(
        &self,
        backend: &impl CoverBackend,
        dir: &Path,
        key: &str,
        size: CoverSize,
    ) -> Option<Vec<u8>> {
        let full = read_cached(dir, key, CoverSize::Full).await?;
        let started = Instant::now();
        let shown = match backend.process(full.clone(), CoverSizes::only(size)).await {
            Ok(set) => match set.own(size) {
                Rendition::Jpeg(jpeg) => {
                    self.keep_size(dir, key, size, jpeg.clone()).await;
                    jpeg.clone()
                }
                Rendition::AsFull => {
                    self.keep_size(dir, key, size, Vec::new()).await;
                    full
                }
                Rendition::NotMade => full,
            },
            Err(CoverFailure::Unavailable(reason)) => {
                tracing::debug!(%reason, "no cover worker; the full image is served");
                full
            }
            Err(failure) => {
                tracing::debug!(
                    ?failure,
                    "a cached cover cannot be read; downloading it again"
                );
                return None;
            }
        };
        tracing::debug!(
            size = size.as_str(),
            process_ms = millis(started.elapsed()),
            "cover size made from the cached image"
        );
        Some(shown)
    }

    /// Writes one more size of the entry for `key` and counts it in the
    /// index, unless the disk is low. A failed write is only logged: the
    /// request has its image, and the next one makes the size again.
    ///
    /// # Arguments
    ///
    /// * `dir` - Cover cache directory.
    /// * `key` - Cache key of the cover's URL.
    /// * `size` - The size.
    /// * `jpeg` - Its JPEG; empty when the full image stands for it.
    async fn keep_size(&self, dir: &Path, key: &str, size: CoverSize, jpeg: Vec<u8>) {
        let dir = dir.to_path_buf();
        let key = key.to_owned();
        let index = Arc::clone(&self.index);
        let disk = self.disk;
        let written = bookclerk_config::task::spawn_blocking(move || {
            if below_floor(disk, &dir) {
                return Ok(());
            }
            let bytes = write_size(&dir, &key, size, &jpeg)?;
            let mut index = lock(&index);
            if let Some(entry) = index.get(&key).cloned() {
                let bytes = entry.bytes.saturating_add(bytes);
                index.put(&key, Entry { bytes, ..entry });
            }
            Ok::<_, std::io::Error>(())
        })
        .await
        .map_err(|err| err.to_string())
        .and_then(|result| result.map_err(|err| err.to_string()));
        match written {
            Ok(()) => self.sweep_if_over_budget(),
            Err(err) => tracing::debug!(error = %err, "could not keep a cover size"),
        }
    }

    /// Asks for a sweep when the cache holds more than its budget.
    fn sweep_if_over_budget(&self) {
        if lock(&self.index).total() > lock(&self.limits).budget {
            self.sweep_pending.store(true, Ordering::Release);
        }
    }

    /// Records in the background that the entry for `key` was served at
    /// `now`, which the sweep reads to tell which covers are still viewed.
    fn note_served(&self, key: &str, now: Stamp) {
        let index = Arc::clone(&self.index);
        let served = key.to_owned();
        bookclerk_config::task::spawn_blocking(move || lock(&index).served(&served, now));
    }

    /// Revalidates the stale entry for `key` in the background, unless it
    /// failed recently, a request or another revalidation holds its flight,
    /// or [`REVALIDATIONS`] are already running.
    fn revalidate<B: CoverBackend>(self: &Arc<Self>, backend: Arc<B>, url: String, key: String) {
        if self.recent_failure(&key).is_err() {
            return;
        }
        let Ok(permit) = Arc::clone(&self.revalidations).try_acquire_owned() else {
            return;
        };
        let flight = self.flight(&key);
        let Ok(guard) = Arc::clone(&flight).try_lock_owned() else {
            return;
        };
        let service = Arc::clone(self);
        bookclerk_config::task::spawn(async move {
            service.refresh_entry(&*backend, url, &key).await;
            drop(guard);
            drop(permit);
            service.land(&key, &flight);
        });
    }

    /// Asks upstream about the cached entry for `key` with its validators:
    /// a `304` extends its lifetime, a new image replaces it, and a failure
    /// keeps the old copy and is remembered for [`FAILURE_TTL`], whatever
    /// its kind, so a broken plugin or media worker is not asked again on
    /// every view of a stale image.
    async fn refresh_entry(&self, backend: &impl CoverBackend, url: String, key: &str) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let validators = lock(&self.index)
            .get(key)
            .map(Entry::validators)
            .unwrap_or_default();
        let downloaded = backend
            .fetch(vec![FetchRequest { url, validators }])
            .await
            .map(|mut downloads| downloads.pop());
        let outcome = match downloaded {
            Ok(Some(Download::NotModified { policy })) => {
                self.revalidated(&dir, key, policy).await;
                Ok(())
            }
            Ok(Some(Download::Body { bytes, policy })) => self
                .store(backend, &dir, key, bytes, policy)
                .await
                .map(drop),
            Ok(Some(Download::Missing(error))) => Err(CoverFailure::Missing(error)),
            Ok(Some(Download::Failed(error))) => Err(CoverFailure::Refused(error)),
            Ok(None) => Err(CoverFailure::Refused("no answer".into())),
            Err(failure) => Err(failure),
        };
        if let Err(failure) = outcome {
            tracing::debug!(
                ?failure,
                "image revalidation failed; keeping the cached copy"
            );
            // Unlike a request's failure, an unavailable fetcher is
            // remembered too: the cached copy is served meanwhile.
            self.remember_failure(key, &failure);
            return;
        }
        // Whatever kept it from landing (a replacement that could not be
        // written, files that could not be deleted), a copy still on disk
        // and still stale is not checked again for the failure TTL either.
        let renewed = lock(&self.index)
            .get(key)
            .is_some_and(|entry| !entry.is_stale(Stamp::now()));
        let on_disk = tokio::fs::try_exists(dir.join(key)).await.unwrap_or(false);
        if !renewed && on_disk {
            self.remember_failure(
                key,
                &CoverFailure::Unavailable("the revalidated image could not be kept".into()),
            );
        }
    }

    /// Applies a `304 Not Modified` to the entry for `key`: a new lifetime
    /// and any validators upstream sent, or, when upstream now says
    /// `no-store`, deletes the entry.
    async fn revalidated(&self, dir: &Path, key: &str, policy: UpstreamPolicy) {
        let fresh_for = match policy.storage {
            Storage::DoNotStore => {
                self.forget(dir, key).await;
                return;
            }
            Storage::Store { fresh_for } => fresh_for,
        };
        let index = Arc::clone(&self.index);
        let key = key.to_owned();
        let _ = bookclerk_config::task::spawn_blocking(move || {
            let mut index = lock(&index);
            let Some(old) = index.get(&key).cloned() else {
                return;
            };
            let now = Stamp::now();
            let validators = &policy.validators;
            let entry = Entry {
                fetched: now,
                fresh_until: now.after(fresh_for),
                // A 304 need not repeat the validators.
                etag: validators.if_none_match().map(str::to_owned).or(old.etag),
                last_modified: validators
                    .last_modified()
                    .map(Stamp::from_time)
                    .or(old.last_modified),
                ..old
            };
            index.put(&key, entry);
        })
        .await;
    }

    /// Deletes the entry for `key` from the index and the disk. When its
    /// files cannot be deleted (a file held open on Windows), it is indexed
    /// again as stale, so it still counts toward the budget and the next
    /// request for a changeable image tries again.
    async fn forget(&self, dir: &Path, key: &str) {
        let index = Arc::clone(&self.index);
        let path = dir.join(key);
        let key = key.to_owned();
        let _ = bookclerk_config::task::spawn_blocking(move || {
            let removed = lock(&index).remove(&key);
            if let Err(err) = std::fs::remove_dir_all(&path) {
                if let (true, Some(entry)) = (path.exists(), removed) {
                    tracing::debug!(error = %err, "could not delete a cached image; kept as stale");
                    lock(&index).restore(
                        &key,
                        Entry {
                            fresh_until: entry.fetched.min(Stamp::now()),
                            ..entry
                        },
                    );
                }
            }
        })
        .await;
    }

    /// Warms the cache for up to [`PREFETCH_LIMIT`] of `urls` in the
    /// background, in one download batch.
    ///
    /// Skips covers already cached, recently failed, being processed by a
    /// request or downloading in another batch, and does nothing while
    /// [`PREFETCH_BATCHES`] batches are already running.
    pub(crate) fn prefetch<B: CoverBackend>(
        self: &Arc<Self>,
        backend: Arc<B>,
        urls: impl IntoIterator<Item = String>,
    ) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let mut seen = HashSet::new();
        let wanted: Vec<String> = urls
            .into_iter()
            .map(|url| url.trim().to_owned())
            .filter(|url| is_coverable(url) && seen.insert(url.clone()))
            .take(PREFETCH_LIMIT)
            .collect();
        if wanted.is_empty() {
            return;
        }
        let Ok(permit) = Arc::clone(&self.batches).try_acquire_owned() else {
            return;
        };
        let service = Arc::clone(self);
        bookclerk_config::task::spawn(async move {
            let _permit = permit;
            let mut todo = Vec::new();
            for url in wanted {
                let key = cache_key(&url);
                let cached = tokio::fs::try_exists(dir.join(&key)).await.unwrap_or(false);
                if !cached && service.recent_failure(&key).is_ok() {
                    todo.push((url, key));
                }
            }
            // Claim the keys no other batch is downloading.
            let reserved = Reserved::claim(&service, &mut todo);
            if todo.is_empty() {
                return;
            }
            // No flight is held while the batch downloads, so a request for
            // one of these covers never waits on the slowest of the others;
            // at worst it downloads the same image once more.
            let requests = todo
                .iter()
                .map(|(url, _)| FetchRequest::plain(url.clone()))
                .collect();
            let started = std::time::Instant::now();
            let asked = todo.len();
            let outcomes: Vec<Result<(Vec<u8>, UpstreamPolicy), CoverFailure>> =
                match backend.fetch(requests).await {
                    Ok(downloads) => downloads.into_iter().map(plain_image).collect(),
                    Err(failure) => vec![Err(failure); todo.len()],
                };
            let fetch_ms = millis(started.elapsed());
            let downloaded = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
            let mut work = tokio::task::JoinSet::new();
            for ((_, key), fetched) in todo.into_iter().zip(outcomes) {
                let service = Arc::clone(&service);
                let backend = Arc::clone(&backend);
                let dir = dir.clone();
                work.spawn_traced(async move {
                    let flight = service.flight(&key);
                    // A request is processing it now.
                    let Ok(guard) = Arc::clone(&flight).try_lock_owned() else {
                        return;
                    };
                    let cached = tokio::fs::try_exists(dir.join(&key)).await.unwrap_or(false);
                    if !cached {
                        let outcome = match fetched {
                            Ok((bytes, policy)) => {
                                service.store(&*backend, &dir, &key, bytes, policy).await
                            }
                            Err(failure) => Err(failure),
                        };
                        if let Err(failure) = &outcome {
                            service.note_failure(&key, failure);
                        }
                    }
                    drop(guard);
                    service.land(&key, &flight);
                });
            }
            while work.join_next().await.is_some() {}
            drop(reserved);
            tracing::debug!(
                asked,
                downloaded,
                fetch_ms,
                total_ms = millis(started.elapsed()),
                "cover prefetch batch done"
            );
        });
    }

    /// Makes the full image of downloaded bytes and, unless upstream said `no-store`,
    /// writes them as the entry for `key`, replacing any older copy, and
    /// indexes it. With `no-store`, any older copy is deleted instead.
    ///
    /// # Returns
    ///
    /// The processed images, also when they could not be written.
    ///
    /// # Errors
    ///
    /// The processing failure.
    async fn store(
        &self,
        backend: &impl CoverBackend,
        dir: &Path,
        key: &str,
        bytes: Vec<u8>,
        policy: UpstreamPolicy,
    ) -> Result<CoverSet, CoverFailure> {
        let image_sha256 = hex::encode(Sha256::digest(&bytes));
        let set = backend
            .process(bytes, CoverSizes::only(CoverSize::Full))
            .await?;
        Ok(self.keep(dir, key, set, policy, image_sha256).await)
    }

    /// Writes processed images as the entry for `key`, unless upstream said
    /// `no-store`, replacing any older copy, and indexes it. With
    /// `no-store`, any older copy is deleted instead. A failed write is
    /// logged and not returned, so the request still gets its image.
    ///
    /// # Arguments
    ///
    /// * `dir` - Cover cache directory.
    /// * `key` - Cache key of the cover's URL.
    /// * `set` - The processed images.
    /// * `policy` - Upstream's caching headers for this download.
    /// * `image_sha256` - Lowercase hex SHA-256 of the downloaded bytes, the
    ///   image the fingerprint is recorded under, also with `no-store`.
    ///
    /// # Returns
    ///
    /// `set`, whether or not it was written.
    async fn keep(
        &self,
        dir: &Path,
        key: &str,
        set: CoverSet,
        policy: UpstreamPolicy,
        image_sha256: String,
    ) -> CoverSet {
        self.remember_fingerprint(key, image_sha256, &set);
        let fresh_for = match policy.storage {
            Storage::DoNotStore => {
                self.forget(dir, key).await;
                return set;
            }
            Storage::Store { fresh_for } => fresh_for,
        };
        let written = {
            let dir = dir.to_path_buf();
            let key = key.to_owned();
            let set = set.clone();
            let index = Arc::clone(&self.index);
            let low_disk = Arc::clone(&self.low_disk);
            let disk = self.disk;
            bookclerk_config::task::spawn_blocking(move || {
                if below_floor(disk, &dir) {
                    low_disk.store(true, Ordering::Release);
                    return Ok(false);
                }
                let bytes = write_entry(&dir, &key, &set)?;
                let now = Stamp::now();
                let entry = Entry {
                    fetched: now,
                    fresh_until: now.after(fresh_for),
                    etag: policy.validators.if_none_match().map(str::to_owned),
                    last_modified: policy.validators.last_modified().map(Stamp::from_time),
                    served: now,
                    bytes,
                };
                lock(&index).put(&key, entry);
                Ok::<_, std::io::Error>(true)
            })
            .await
            .map_err(|err| err.to_string())
            .and_then(|result| result.map_err(|err| err.to_string()))
        };
        match written {
            Ok(true) => self.sweep_if_over_budget(),
            Ok(false) => {
                tracing::debug!("disk below the free-space floor; image served without caching");
                self.sweep_pending.store(true, Ordering::Release);
            }
            // Still serve this request; the next one tries the write again.
            Err(err) => tracing::warn!(error = %err, "could not cache a cover"),
        }
        set
    }

    /// The retention limits in force on this node.
    ///
    /// # Returns
    ///
    /// The limits the last [`CoverService::maintain`] applied, or the ones
    /// the service was opened with.
    pub fn limits(&self) -> Limits {
        *lock(&self.limits)
    }

    /// What the caches hold now, for the node's heartbeat.
    ///
    /// # Returns
    ///
    /// The indexed bytes, the budget in force and when the last sweep
    /// finished.
    pub fn usage(&self) -> bookclerk_control_plane::CacheUsage {
        let fit = |bytes: u64| i64::try_from(bytes).unwrap_or(i64::MAX);
        bookclerk_control_plane::CacheUsage {
            bytes: fit(lock(&self.index).total()),
            budget_bytes: fit(lock(&self.limits).budget),
            swept_ms: lock(&self.swept_at).and_then(|at| {
                let since = at.duration_since(SystemTime::UNIX_EPOCH).ok()?;
                i64::try_from(since.as_millis()).ok()
            }),
        }
    }

    /// Applies new retention limits and says whether a sweep is due. Called
    /// at every heartbeat, which queues the sweep, so a disk that another
    /// workload fills shrinks the cache within one heartbeat even when no
    /// image is being written.
    ///
    /// A sweep is due when the limits changed, a write asked for one, the
    /// cache is over its budget, [`SWEEP_INTERVAL`] has passed since the
    /// last sweep, or the disk is below [`free_floor`] while the cache holds
    /// more than the half of its budget a low disk shrinks it to.
    ///
    /// # Arguments
    ///
    /// * `limits` - The limits now in force on this node.
    ///
    /// # Returns
    ///
    /// `true` when a sweep is due; always `false` for a service without a
    /// cache directory.
    pub async fn maintain(&self, limits: Limits) -> bool {
        let changed = {
            let mut current = lock(&self.limits);
            std::mem::replace(&mut *current, limits) != limits
        };
        let Some(dir) = self.dir.as_deref() else {
            return false;
        };
        let low_now = {
            let dir = dir.to_path_buf();
            let disk = self.disk;
            bookclerk_config::task::spawn_blocking(move || below_floor(disk, &dir))
                .await
                .unwrap_or(false)
        };
        let due = lock(&self.last_sweep).is_none_or(|at| at.elapsed() >= SWEEP_INTERVAL);
        let pending = self.sweep_pending.swap(false, Ordering::AcqRel);
        let total = lock(&self.index).total();
        changed || due || pending || total > limits.budget || (low_now && total > limits.budget / 2)
    }

    /// Notes that a sweep waits in the job queue, unless one already does.
    pub fn note_queued(&self) {
        lock(&self.queued_since).get_or_insert_with(Instant::now);
    }

    /// Whether a queued sweep has waited at least `patience` without any
    /// sweep starting.
    ///
    /// # Arguments
    ///
    /// * `patience` - How long a queued sweep may wait.
    pub fn queued_longer_than(&self, patience: Duration) -> bool {
        lock(&self.queued_since).is_some_and(|at| at.elapsed() >= patience)
    }

    /// Asks for a sweep at the next [`CoverService::maintain`], for a
    /// request that the running sweep, started under older limits, does
    /// not cover.
    pub fn request_sweep(&self) {
        self.sweep_pending.store(true, Ordering::Release);
    }

    /// Runs an eviction sweep to the end, unless one is running: entries
    /// unviewed for longer than the limit go, then the least recently
    /// served until the cache is at 90% of its budget when over it, or at
    /// half of it when the disk is below [`free_floor`]. The `cache_sweep`
    /// job calls it.
    ///
    /// # Returns
    ///
    /// What the sweep did, or `None` when the service has no cache
    /// directory or a sweep was already running (the next
    /// [`CoverService::maintain`] then reports another one due).
    pub async fn sweep(&self) -> Option<SweepReport> {
        let task = self.start_sweep()?;
        task.await.ok()
    }

    /// Starts an eviction sweep in the background, unless one is running:
    /// the fallback the heartbeat uses when it cannot queue the job.
    pub fn sweep_in_background(&self) {
        drop(self.start_sweep());
    }

    /// Starts a sweep on a blocking thread, unless one is running.
    ///
    /// # Returns
    ///
    /// The sweep's task, or `None` when there is no cache directory or a
    /// sweep is already running (which is remembered as wanted).
    fn start_sweep(&self) -> Option<tokio::task::JoinHandle<SweepReport>> {
        let dir = self.dir.clone()?;
        if self.sweeping.swap(true, Ordering::AcqRel) {
            self.sweep_pending.store(true, Ordering::Release);
            return None;
        }
        *lock(&self.last_sweep) = Some(Instant::now());
        *lock(&self.queued_since) = None;
        let limits = *lock(&self.limits);
        let sweeping = Arc::clone(&self.sweeping);
        let low_disk = Arc::clone(&self.low_disk);
        let index = Arc::clone(&self.index);
        let swept_at = Arc::clone(&self.swept_at);
        let disk = self.disk;
        Some(bookclerk_config::task::spawn_blocking(move || {
            let low = below_floor(disk, &dir);
            low_disk.store(low, Ordering::Release);
            let before = lock(&index).total();
            let target = if low {
                limits.budget / 2
            } else if before > limits.budget {
                limits.budget / 10 * 9
            } else {
                limits.budget
            };
            let evicted = sweep(&dir, &index, target, Stamp::now().before(limits.unviewed));
            *lock(&swept_at) = Some(SystemTime::now());
            sweeping.store(false, Ordering::Release);
            SweepReport {
                evicted,
                before,
                after: lock(&index).total(),
                low_disk: low,
            }
        }))
    }

    /// The cached failure for `key`, when one is still fresh.
    fn recent_failure(&self, key: &str) -> Result<(), CoverFailure> {
        let failures = lock(&self.failures);
        match failures.get(key) {
            Some((at, failure)) if at.elapsed() < FAILURE_TTL => Err(failure.clone()),
            _ => Ok(()),
        }
    }

    /// Remembers that `key` failed, for [`FAILURE_TTL`], unless the failure
    /// is [`CoverFailure::Unavailable`].
    fn note_failure(&self, key: &str, failure: &CoverFailure) {
        // Nothing can fetch or process at all: not this URL's fault, and a
        // plugin deployed a minute from now should not wait out the TTL.
        if !matches!(failure, CoverFailure::Unavailable(_)) {
            self.remember_failure(key, failure);
        }
    }

    /// Remembers that `key` failed, for [`FAILURE_TTL`].
    fn remember_failure(&self, key: &str, failure: &CoverFailure) {
        let mut failures = lock(&self.failures);
        if failures.len() >= MAX_FAILURES {
            failures.retain(|_, (at, _)| at.elapsed() < FAILURE_TTL);
            if failures.len() >= MAX_FAILURES {
                failures.clear();
            }
        }
        failures.insert(key.to_owned(), (Instant::now(), failure.clone()));
    }

    /// The lock for `key`'s single flight.
    fn flight(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(lock(&self.flights).entry(key.to_owned()).or_default())
    }

    /// Forgets `key`'s flight lock once nobody else holds it.
    fn land(&self, key: &str, flight: &Arc<tokio::sync::Mutex<()>>) {
        let mut flights = lock(&self.flights);
        if flights
            .get(key)
            .is_some_and(|held| Arc::ptr_eq(held, flight) && Arc::strong_count(held) <= 2)
        {
            flights.remove(key);
        }
    }
}

/// Locks a map, recovering it after a panic elsewhere.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Cache keys one prefetch batch claimed; released when it is dropped.
struct Reserved {
    /// The service whose `prefetching` set holds the keys.
    service: Arc<CoverService>,
    /// The claimed keys.
    keys: Vec<String>,
}

impl Reserved {
    /// Keeps in `todo` only the covers no other batch is downloading, and
    /// claims them.
    fn claim(service: &Arc<CoverService>, todo: &mut Vec<(String, String)>) -> Self {
        let mut prefetching = lock(&service.prefetching);
        todo.retain(|(_, key)| prefetching.insert(key.clone()));
        Self {
            service: Arc::clone(service),
            keys: todo.iter().map(|(_, key)| key.clone()).collect(),
        }
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let mut prefetching = lock(&self.service.prefetching);
        for key in &self.keys {
            prefetching.remove(key);
        }
    }
}

/// The cache directory name for `url`: lowercase hex SHA-256.
fn cache_key(url: &str) -> String {
    hex::encode(Sha256::digest(url.as_bytes()))
}

/// File name of one size inside an entry.
fn file_name(size: CoverSize) -> String {
    format!("{}.jpg", size.as_str())
}

/// Reads one size of a cached entry: its own file, or the full image when
/// that file is empty ([`Rendition::AsFull`]).
///
/// # Returns
///
/// `None` when the entry is not on disk, or this size of it was not made
/// yet.
async fn read_cached(dir: &Path, key: &str, size: CoverSize) -> Option<Vec<u8>> {
    let read = |size| tokio::fs::read(dir.join(key).join(file_name(size)));
    let own = read(size).await.ok()?;
    if own.is_empty() && size != CoverSize::Full {
        return read(CoverSize::Full).await.ok();
    }
    Some(own)
}

/// Writes one more size into the entry `key`: assembled in the staging
/// directory and renamed into place, so it is never read half-written.
///
/// # Returns
///
/// Bytes written.
///
/// # Errors
///
/// The I/O error when it cannot be written, also when the entry has left the
/// cache since.
fn write_size(dir: &Path, key: &str, size: CoverSize, jpeg: &[u8]) -> std::io::Result<u64> {
    let staging = dir.join(STAGING_DIR);
    std::fs::create_dir_all(&staging)?;
    let temp = staging.join(format!("{key}-{}-{}", random_suffix(), size.as_str()));
    let moved = std::fs::write(&temp, jpeg)
        .and_then(|()| std::fs::rename(&temp, dir.join(key).join(file_name(size))));
    if let Err(err) = moved {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    Ok(u64::try_from(jpeg.len()).unwrap_or(u64::MAX))
}

/// Eight random bytes in hex, so two writers never share a staging name.
fn random_suffix() -> String {
    let mut nonce = [0u8; 8];
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        &mut nonce,
    );
    hex::encode(nonce)
}

/// Writes the sizes made in `set` as entry `key`, replacing any older
/// entry: the new one is assembled in the staging directory, the old one
/// moved aside, the new one renamed into place and the old one deleted.
///
/// # Returns
///
/// Bytes written.
///
/// # Errors
///
/// The I/O error when the entry cannot be written.
fn write_entry(dir: &Path, key: &str, set: &CoverSet) -> std::io::Result<u64> {
    let target = dir.join(key);
    let staging = dir.join(STAGING_DIR);
    std::fs::create_dir_all(&staging)?;
    let nonce = random_suffix();
    let temp = staging.join(format!("{key}-{nonce}"));
    let old = staging.join(format!("{key}-{nonce}-old"));
    std::fs::create_dir(&temp)?;
    let mut total = 0u64;
    let result = (|| {
        for size in CoverSize::ALL {
            let bytes: &[u8] = match set.own(size) {
                Rendition::NotMade => continue,
                Rendition::AsFull => &[],
                Rendition::Jpeg(jpeg) => jpeg,
            };
            std::fs::write(temp.join(file_name(size)), bytes)?;
            total = total.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        }
        match std::fs::rename(&target, &old) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        std::fs::rename(&temp, &target)
    })();
    let _ = std::fs::remove_dir_all(&old);
    if let Err(err) = result {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(err);
    }
    Ok(total)
}

/// Evicts every entry last served before `unviewed_before`, then the least
/// recently served until the cache holds at most `target` bytes.
///
/// Each entry is renamed into `.trash` and the trash emptied afterwards, so
/// a request never reads a half-deleted entry. An entry that cannot be
/// moved (a file held open on Windows) is indexed again, so it still
/// counts toward the budget and goes on a later sweep. An entry written
/// again between being picked and being moved is lost from disk while
/// still indexed; its next request downloads it again.
///
/// # Returns
///
/// How many entries left the cache.
fn sweep(dir: &Path, index: &Mutex<Index>, target: u64, unviewed_before: Stamp) -> usize {
    let evicted = lock(index).evict(target, unviewed_before);
    let mut gone = 0;
    let trash = dir.join(TRASH_DIR);
    if !evicted.is_empty() {
        if let Err(err) = std::fs::create_dir_all(&trash) {
            tracing::debug!(error = %err, "could not create the cache trash");
        }
    }
    for (key, entry) in evicted {
        let mut nonce = [0u8; 8];
        rand::Rng::fill_bytes(
            &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
            &mut nonce,
        );
        let moved = trash.join(format!("{key}-{}", hex::encode(nonce)));
        let path = dir.join(&key);
        match std::fs::rename(&path, &moved) {
            Ok(()) => gone += 1,
            // Already gone counts as evicted.
            Err(_) if !path.exists() => gone += 1,
            Err(err) => {
                tracing::debug!(error = %err, "could not evict a cached image; kept for a later sweep");
                lock(index).restore(&key, entry);
            }
        }
    }
    empty_trash(&trash);
    gone
}

/// Deletes everything in the trash; what cannot be deleted now is tried
/// again on the next sweep or start.
fn empty_trash(trash: &Path) {
    let Ok(entries) = std::fs::read_dir(trash) else {
        return;
    };
    for entry in entries.flatten() {
        if let Err(err) = std::fs::remove_dir_all(entry.path()) {
            tracing::debug!(error = %err, "could not empty the cache trash; retried later");
        }
    }
}

/// Free space the disk holding a cache keeps: 5% of the disk, at most
/// 2 GiB.
///
/// # Arguments
///
/// * `total` - The disk's size in bytes.
pub(crate) fn free_floor(total: u64) -> u64 {
    (total / 20).min(MAX_FREE_FLOOR_BYTES)
}

/// True when the disk holding `dir` has less free space than
/// [`free_floor`]. A disk whose space cannot be read is not low.
///
/// # Arguments
///
/// * `disk` - Reads the disk's space.
/// * `dir` - The cache directory.
fn below_floor(disk: DiskSpace, dir: &Path) -> bool {
    disk(dir).is_some_and(|space| space.available < free_floor(space.total))
}

/// A fresh token key from the thread-local CSPRNG (ChaCha seeded from the OS).
pub(crate) fn random_key() -> TokenKey {
    TokenKey::from_bytes(rand::random())
}

/// Reads the token key, or creates it (owner-only on Unix).
pub(crate) fn load_or_create_key(path: &Path) -> std::io::Result<TokenKey> {
    match std::fs::read(path) {
        Ok(bytes) => {
            if let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice()) {
                return Ok(TokenKey::from_bytes(key));
            }
            // A truncated or foreign file: replace it.
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        // Unreadable now does not mean lost: keep it, and the paths it signed.
        Err(err) => return Err(err),
    }
    let key = random_key();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    std::io::Write::write_all(&mut file, key.as_bytes())?;
    Ok(key)
}

/// Serves one size of a cover the API linked to.
///
/// The path comes from a `cover_path` field in a Discover or catalog
/// response; append `/128`, `/240`, `/360`, `/540`, `/720`, `/1080` or
/// `/full`, the smallest that covers the pixels it is drawn on. The first request fetches the
/// image through the `media_download` plugin and re-encodes it in the confined media
/// worker; the first request for another size makes that one from the cached
/// image, and later ones are served from the node's cover cache. Responses are
/// immutable, since a path always names the same image, and carry an `ETag`
/// so a client revalidating anyway gets `304 Not Modified`.
#[utoipa::path(
    get,
    path = "/api/covers/{token}/{size}",
    params(
        ("token" = String, Path, description = "Signed cover token from a `cover_path` field."),
        ("size" = String, Path, description = "Longest side in pixels: `128`, `240`, `360`, `540`, `720`, `1080` or `full`. A cover is never enlarged."),
    ),
    responses(
        (status = 200, description = "The cover as a JPEG.", content_type = "image/jpeg"),
        (status = 304, description = "`If-None-Match` names the current `ETag`; no body."),
        (status = 404, description = "The token was not issued by this node, the size is unknown, or the image host says the image does not exist."),
        (status = 502, description = "The image could not be downloaded or is not a supported image."),
        (status = 503, description = "This node cannot fetch or process covers right now."),
    ),
)]
pub(crate) async fn get_cover(
    axum::extract::State(state): axum::extract::State<Arc<crate::api::AppState>>,
    axum::extract::Path((token, size)): axum::extract::Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let Some(size) = CoverSize::parse(&size) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let url = state.covers.open_token(&token);
    serve(
        &state,
        &headers,
        url,
        size,
        Refresh::Never,
        Admission::Signed,
    )
    .await
}

/// Whole milliseconds in `elapsed`, for log fields.
fn millis(elapsed: std::time::Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

/// `Cache-Control` for a cover path, which always names the same image.
const IMMUTABLE: &str = "private, max-age=31536000, immutable";

/// `Cache-Control` for an image whose remote copy can change under the same
/// address (a Gravatar, a store icon): the browser uses its copy for an
/// hour, then shows it while asking Bookclerk again in the background for up
/// to a day. The `ETag` makes that check a `304` when nothing changed.
/// Bookclerk answers from its disk cache and revalidates its own copy with
/// the image host once upstream's freshness lifetime runs out.
const CHANGEABLE: &str = "private, max-age=3600, stale-while-revalidate=86400";

/// How [`serve`] admits a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admission {
    /// The address was signed or chosen by this node, so the set of
    /// addresses is bounded: download without a limit.
    Signed,
    /// The caller picks the address (a Gravatar hash): download only within
    /// [`OPEN_FETCHES`].
    Open,
}

/// Serves one size of the image at `url` through the cover service.
///
/// # Arguments
///
/// * `state` - Daemon state holding the cover service and the plugins that
///   fetch for it.
/// * `request` - The request's headers, for `If-None-Match`.
/// * `url` - The remote image; `None` is a 404.
/// * `size` - The size to serve.
/// * `refresh` - Whether a stale cached copy is revalidated, which also
///   picks the browser's `Cache-Control`.
/// * `admission` - Whether a download is limited by [`OPEN_FETCHES`].
async fn serve(
    state: &crate::api::AppState,
    request: &axum::http::HeaderMap,
    url: Option<String>,
    size: CoverSize,
    refresh: Refresh,
    admission: Admission,
) -> axum::response::Response {
    let backend = Arc::new(LiveBackend {
        integrations: Arc::clone(&state.integrations),
    });
    let outcome = match url {
        Some(url) => match admission {
            Admission::Signed => {
                state
                    .covers
                    .image_detached(backend, url, size, refresh)
                    .await
            }
            Admission::Open => {
                state
                    .covers
                    .image_admitted(backend, url, size, refresh)
                    .await
            }
        },
        None => Err(CoverFailure::UnknownToken),
    };
    image_outcome_response(request, outcome, refresh)
}

/// The HTTP answer for one image request's outcome.
///
/// # Arguments
///
/// * `request` - The request's headers, for `If-None-Match`.
/// * `outcome` - The JPEG, or why there is none.
/// * `refresh` - Picks the browser's `Cache-Control` for a served image.
///
/// # Returns
///
/// `200`/`304` with the image, `404` for a token this node did not issue or
/// an image its host says does not exist, `502` for any other refused
/// download or image, and `503` when nothing can fetch or process images.
fn image_outcome_response(
    request: &axum::http::HeaderMap,
    outcome: Result<Vec<u8>, CoverFailure>,
    refresh: Refresh,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    match outcome {
        Ok(bytes) => crate::cache_policy::image_response(
            request,
            bytes,
            "image/jpeg",
            refresh.cache_control(),
        ),
        Err(CoverFailure::UnknownToken) => StatusCode::NOT_FOUND.into_response(),
        Err(CoverFailure::Missing(reason)) => {
            tracing::debug!(reason = %reason, "image does not exist upstream");
            failure_response(StatusCode::NOT_FOUND)
        }
        Err(CoverFailure::Refused(reason)) => {
            tracing::debug!(reason = %reason, "cover refused");
            failure_response(StatusCode::BAD_GATEWAY)
        }
        Err(CoverFailure::Unavailable(reason)) => {
            tracing::warn!(reason = %reason, "cover unavailable");
            failure_response(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

/// Serves a signed image that is not a cover as a 128 px JPEG.
///
/// The path comes from a `picture_path` or `logo` field: a sign-in
/// provider's profile picture or a plugin's remote logo. It is fetched and
/// processed like a cover, but answers with an hour-long browser cache
/// header instead of `immutable`, because the remote image can change at the
/// same address. Once upstream's freshness lifetime (one hour to seven
/// days) runs out, Bookclerk serves its cached copy while it checks with the
/// image host in the background.
#[utoipa::path(
    get,
    path = "/api/images/{token}",
    params(
        ("token" = String, Path, description = "Signed token from a `picture_path` or `logo` field."),
    ),
    responses(
        (status = 200, description = "The image as a JPEG.", content_type = "image/jpeg"),
        (status = 304, description = "`If-None-Match` names the current `ETag`; no body."),
        (status = 404, description = "The token was not issued by this node, or the image host says the image does not exist."),
        (status = 502, description = "The image could not be downloaded or is not a supported image."),
        (status = 503, description = "This node cannot fetch or process images right now."),
    ),
)]
pub(crate) async fn get_image(
    axum::extract::State(state): axum::extract::State<Arc<crate::api::AppState>>,
    axum::extract::Path(token): axum::extract::Path<String>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    let url = state.covers.open_token(&token);
    serve(
        &state,
        &headers,
        url,
        CoverSize::Thumb,
        Refresh::WhenStale,
        Admission::Signed,
    )
    .await
}

/// Serves a user's Gravatar as a 128 px JPEG through the cover service.
///
/// The `gravatar_hash` of a user (from `/api/auth/me` or `/api/users`) names
/// the picture. Bookclerk downloads it through the `media_download` plugin, so the
/// browser never contacts Gravatar.
#[utoipa::path(
    get,
    path = "/api/avatars/gravatar/{hash}",
    params(
        ("hash" = String, Path, description = "A user's `gravatar_hash`: SHA-256 of the email, 64 lowercase hex digits."),
    ),
    responses(
        (status = 200, description = "The picture as a JPEG.", content_type = "image/jpeg"),
        (status = 304, description = "`If-None-Match` names the current `ETag`; no body."),
        (status = 404, description = "The hash is not 64 lowercase hex digits, or the email has no Gravatar."),
        (status = 502, description = "Gravatar could not be reached, or the image is not a supported image."),
        (status = 503, description = "This node cannot fetch or process images right now, or too many Gravatars are downloading at once."),
    ),
)]
pub(crate) async fn get_gravatar(
    axum::extract::State(state): axum::extract::State<Arc<crate::api::AppState>>,
    axum::extract::Path(hash): axum::extract::Path<String>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    serve(
        &state,
        &headers,
        gravatar_url(&hash),
        CoverSize::Thumb,
        Refresh::WhenStale,
        Admission::Open,
    )
    .await
}

/// Serves a storefront's or integration's icon as a 128 px JPEG through the
/// cover service.
///
/// The icon is the one the plugin names for its sign-in button. A plugin
/// that is not deployed on this node, or names no icon, is a 404.
#[utoipa::path(
    get,
    path = "/api/stores/{id}/icon",
    params(
        ("id" = String, Path, description = "Storefront or integration id (`audible`, `libro`, `audiobookshelf`, …)."),
    ),
    responses(
        (status = 200, description = "The icon as a JPEG.", content_type = "image/jpeg"),
        (status = 304, description = "`If-None-Match` names the current `ETag`; no body."),
        (status = 404, description = "No deployed storefront or integration has this id, it names no icon, or the image host says the icon does not exist."),
        (status = 502, description = "The icon could not be downloaded or is not a supported image."),
        (status = 503, description = "This node cannot fetch or process images right now."),
    ),
)]
pub(crate) async fn get_store_icon(
    axum::extract::State(state): axum::extract::State<Arc<crate::api::AppState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    let url = store_icon_url(&state, &id).await;
    serve(
        &state,
        &headers,
        url,
        CoverSize::Thumb,
        Refresh::WhenStale,
        Admission::Signed,
    )
    .await
}

/// The icon a deployed storefront, or failing that an integration, names
/// for `id`.
async fn store_icon_url(state: &crate::api::AppState, id: &str) -> Option<String> {
    let source = state.sources.read().await.get(id);
    let href = match source {
        Some(source) => source.portal_brand().logo_href().to_owned(),
        None => {
            let integration = state.integrations.read().await.get(id);
            integration
                .and_then(|integration| integration.portal_brand())?
                .logo_href()
                .to_owned()
        }
    };
    let href = href.trim();
    (!href.is_empty()).then(|| href.to_owned())
}

/// A failed cover answer the browser may retry after a while, not cache.
fn failure_response(status: axum::http::StatusCode) -> axum::response::Response {
    use axum::response::IntoResponse;
    (status, [(axum::http::header::CACHE_CONTROL, "no-store")]).into_response()
}

/// The acquire overlay's covers: the provider's cover URL through this
/// node's cover service, so the acquire never requests it itself.
pub(crate) struct AcquireCovers {
    /// The node's cover service.
    pub(crate) service: Arc<CoverService>,
    /// Fetches and processes for it.
    pub(crate) backend: Arc<LiveBackend>,
}

#[async_trait::async_trait]
impl bookclerk_acquire::CoverImages for AcquireCovers {
    async fn full_cover(&self, url: &str) -> Option<Vec<u8>> {
        match self
            .service
            .image_detached(
                Arc::clone(&self.backend),
                url.trim().to_owned(),
                CoverSize::Full,
                Refresh::Never,
            )
            .await
        {
            Ok(jpeg) => Some(jpeg),
            Err(failure) => {
                tracing::debug!(?failure, "overlay cover unavailable");
                None
            }
        }
    }
}

/// The acquire metadata a node's acquires use: its deployed metadata
/// providers, with covers through its cover service.
#[doc(hidden)]
pub async fn acquire_metadata(state: &crate::api::AppState) -> bookclerk_acquire::AcquireMetadata {
    bookclerk_acquire::AcquireMetadata::new(Arc::new(state.integrations.read().await.clone()))
        .with_covers(Arc::new(AcquireCovers {
            service: Arc::clone(&state.covers),
            backend: Arc::new(LiveBackend {
                integrations: Arc::clone(&state.integrations),
            }),
        }))
}

/// Fingerprints up to 32 covers (`BACKFILL_PER_PASS`) this node cached before
/// their fingerprints were recorded; the `cache_sweep` job calls it after
/// the eviction sweep.
///
/// # Arguments
///
/// * `state` - The daemon's state.
/// * `ctx` - The running job, checked for cancellation before each image.
///
/// # Returns
///
/// How many fingerprints were recorded.
pub async fn backfill_fingerprints(
    state: &crate::api::AppState,
    ctx: Option<&crate::job_handler::JobExecCtx>,
) -> usize {
    let backend = LiveBackend {
        integrations: Arc::clone(&state.integrations),
    };
    let library = state.library_snapshot().await;
    state
        .covers
        .backfill_with(&backend, BACKFILL_PER_PASS, || {
            crate::jobs::job_cancelled(ctx, &library)
        })
        .await
}

/// Warms the cache for the covers a response is about to link to.
#[doc(hidden)]
pub fn prefetch(state: &crate::api::AppState, urls: impl IntoIterator<Item = String>) {
    let backend = Arc::new(LiveBackend {
        integrations: Arc::clone(&state.integrations),
    });
    state.covers.prefetch(backend, urls);
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use std::sync::atomic::AtomicUsize;

    /// A 1×1 opaque PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    /// A 2×1 opaque PNG, a different image from [`PNG`].
    fn wide_png() -> Vec<u8> {
        png_of(2, 1)
    }

    /// A `width × height` PNG of one color.
    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([200, 10, 10]));
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .expect("png");
        out
    }

    /// What [`Fake`] answers to a request with validators.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    enum Revalidation {
        /// `304 Not Modified`.
        #[default]
        NotModified,
        /// A different image.
        Changed,
        /// An error.
        Fails,
        /// The image host says the image no longer exists.
        Gone,
    }

    /// Serves a 500 px image for every URL containing `big` and [`PNG`] for
    /// any other containing `ok`, says a URL containing
    /// `gone` does not exist, fails any other, and
    /// processes in this process. A URL containing `nostore` comes with
    /// `no-store`; any other with an `ETag`.
    #[derive(Default)]
    struct Fake {
        /// URLs asked for, across calls.
        fetched: AtomicUsize,
        /// Calls to `fetch`.
        calls: AtomicUsize,
        /// When set, `fetch` reports that nothing can fetch.
        unavailable: bool,
        /// The answer to a request with validators.
        revalidation: Revalidation,
        /// When set, no worker can process an image.
        worker_down: bool,
        /// The sizes each image was processed in.
        processed: Mutex<Vec<CoverSizes>>,
        /// Validators seen, in order.
        conditions: Mutex<Vec<Validators>>,
    }

    /// The policy upstream's headers give: kept for an hour with `etag`, or
    /// not kept.
    fn policy(store: bool, etag: &str) -> UpstreamPolicy {
        upstream_policy(
            &UpstreamHeaders {
                cache_control: Some(if store {
                    &b"max-age=3600"[..]
                } else {
                    b"no-store"
                }),
                etag: Some(etag.as_bytes()),
                ..UpstreamHeaders::default()
            },
            SystemTime::now(),
        )
    }

    impl CoverBackend for Fake {
        async fn fetch(&self, requests: Vec<FetchRequest>) -> Result<Vec<Download>, CoverFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.unavailable {
                return Err(CoverFailure::Unavailable("no fetcher".into()));
            }
            self.fetched.fetch_add(requests.len(), Ordering::SeqCst);
            // Let concurrent callers pile up behind the flight lock.
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok(requests
                .into_iter()
                .map(|FetchRequest { url, validators }| {
                    let store = !url.contains("nostore");
                    if !validators.is_empty() {
                        lock(&self.conditions).push(validators);
                        return match self.revalidation {
                            Revalidation::NotModified => Download::NotModified {
                                policy: policy(store, "\"v1\""),
                            },
                            Revalidation::Changed => Download::Body {
                                bytes: wide_png(),
                                policy: policy(store, "\"v2\""),
                            },
                            Revalidation::Fails => Download::Failed("HTTP 500".into()),
                            Revalidation::Gone => Download::Missing("HTTP 404".into()),
                        };
                    }
                    if url.contains("big") {
                        Download::Body {
                            bytes: png_of(500, 500),
                            policy: policy(store, "\"v1\""),
                        }
                    } else if url.contains("ok") {
                        Download::Body {
                            bytes: PNG.to_vec(),
                            policy: policy(store, "\"v1\""),
                        }
                    } else if url.contains("html") {
                        Download::Body {
                            bytes: b"<html>".to_vec(),
                            policy: policy(store, "\"v1\""),
                        }
                    } else if url.contains("gone") {
                        Download::Missing("HTTP 404".into())
                    } else {
                        Download::Failed("HTTP 403".into())
                    }
                })
                .collect())
        }

        async fn process(
            &self,
            bytes: Vec<u8>,
            sizes: CoverSizes,
        ) -> Result<CoverSet, CoverFailure> {
            if self.worker_down {
                return Err(CoverFailure::Unavailable("no worker".into()));
            }
            lock(&self.processed).push(sizes);
            bookclerk_cover::process(&bytes, sizes)
                .map_err(|err| CoverFailure::Refused(err.to_string()))
        }
    }

    /// A disk with a terabyte free, so the host's own free space never
    /// decides a test.
    fn roomy(_: &Path) -> Option<bookclerk_sandbox::FilesystemSpace> {
        Some(bookclerk_sandbox::FilesystemSpace {
            available: 1 << 40,
            total: 1 << 40,
        })
    }

    /// Opens a service on `dir` that sees a [`roomy`] disk.
    fn open_roomy(dir: PathBuf, limits: Limits) -> CoverService {
        let mut service = CoverService::open(dir, limits).expect("open");
        service.disk = roomy;
        service
    }

    fn service(dir: &Path) -> Arc<CoverService> {
        Arc::new(open_roomy(dir.join("covers"), Limits::default()))
    }

    fn token_for(service: &CoverService, url: &str) -> String {
        service
            .path_for(url)
            .expect("path")
            .strip_prefix(&format!("{ROUTE_PREFIX}/"))
            .expect("prefix")
            .to_owned()
    }

    #[test]
    fn tokens_round_trip_and_refuse_tampering() {
        let service = CoverService::detached();
        let url = "https://img.example/a.jpg?x=1";
        let token = token_for(&service, url);
        assert_eq!(service.open_token(&token).as_deref(), Some(url));

        // Another node's key, an edited URL, a cut tag, junk.
        assert_eq!(CoverService::detached().open_token(&token), None);
        let (encoded, mac) = token.split_once('.').expect("dot");
        let other =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("https://evil.example/");
        assert_eq!(service.open_token(&format!("{other}.{mac}")), None);
        assert_eq!(
            service.open_token(&format!("{encoded}.{}", &mac[..4])),
            None
        );
        assert_eq!(service.open_token(encoded), None);
        assert_eq!(service.open_token("..."), None);

        for refused in [
            "http://img.example/a.jpg",
            "data:image/png;base64,AA",
            "/local.jpg",
            "",
        ] {
            assert_eq!(service.path_for(refused), None, "{refused}");
        }
        assert_eq!(
            service.path_for(&format!(
                "https://a.example/{}",
                "x".repeat(token::MAX_URL_BYTES)
            )),
            None
        );

        let mut path = Some("stale".to_owned());
        service.decorate(None, &mut path);
        assert_eq!(path, None);
        service.decorate(Some(url), &mut path);
        assert!(path.is_some_and(|path| path.starts_with("/api/covers/")));
    }

    #[test]
    fn image_sources_stay_on_this_origin() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let url = "https://avatars.example/u/7.png";

        let thumb = service.thumb_src(url).expect("signed");
        let token = thumb
            .strip_prefix("/api/images/")
            .expect("an image path, not an immutable cover path");
        assert_eq!(service.open_token(token).as_deref(), Some(url));
        assert_eq!(service.thumb_src("http://avatars.example/u/7.png"), None);

        assert_eq!(service.same_origin_src(url), Some(thumb));
        assert_eq!(
            service
                .same_origin_src(" /api/plugins/source/libro/logo ")
                .as_deref(),
            Some("/api/plugins/source/libro/logo")
        );
        for refused in [
            "//evil.example/x.png",
            "/\\evil.example/x.png",
            "data:image/png,x",
            "/\t/evil.example/x.png",
            "/\n/evil.example/x.png",
            "/api/images/a\rb",
            "",
        ] {
            assert_eq!(service.same_origin_src(refused), None, "{refused:?}");
        }
    }

    #[tokio::test]
    async fn open_downloads_are_limited_but_cached_images_are_not() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let cached = "https://img.example/ok-cached.png".to_owned();
        service
            .image_admitted(
                Arc::clone(&backend),
                cached.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("first download");

        // Every permit taken: a new address is refused without a download,
        // and the refusal isn't remembered as the address's own failure.
        let held: Vec<_> = (0..OPEN_FETCHES)
            .map(|_| {
                Arc::clone(&service.open_fetches)
                    .try_acquire_owned()
                    .expect("permit")
            })
            .collect();
        let fresh = "https://img.example/ok-fresh.png".to_owned();
        let refused = service
            .image_admitted(
                Arc::clone(&backend),
                fresh.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await;
        assert!(matches!(refused, Err(CoverFailure::Unavailable(_))));
        assert_eq!(backend.fetched.load(Ordering::SeqCst), 1);
        let bytes = service
            .image_admitted(
                Arc::clone(&backend),
                cached,
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("served from disk while full");
        assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));

        drop(held);
        service
            .image_admitted(
                Arc::clone(&backend),
                fresh,
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("downloaded once a permit is free");
        assert_eq!(backend.fetched.load(Ordering::SeqCst), 2);
        assert_eq!(service.open_fetches.available_permits(), OPEN_FETCHES);
    }

    #[test]
    fn only_a_sha256_names_a_gravatar() {
        let hash = "0123456789abcdef".repeat(4);
        assert_eq!(
            gravatar_url(&hash).as_deref(),
            Some(format!("https://www.gravatar.com/avatar/{hash}?d=404&s=360").as_str())
        );
        for refused in [
            String::new(),
            hash.to_uppercase(),
            hash[1..].to_owned(),
            format!("{hash}0"),
            format!("{}/../x", &hash[..60]),
            format!("{}?s=1", &hash[..60]),
        ] {
            assert_eq!(gravatar_url(&refused), None, "{refused}");
        }
    }

    #[test]
    fn the_token_key_survives_a_restart() {
        let temp = tempfile::tempdir().expect("tempdir");
        let url = "https://img.example/a.jpg";
        let first = token_for(&service(temp.path()), url);
        assert_eq!(
            service(temp.path()).open_token(&first).as_deref(),
            Some(url)
        );
    }

    #[test]
    fn an_unreadable_key_is_kept_and_a_short_one_replaced() {
        let temp = tempfile::tempdir().expect("tempdir");
        // A directory where the key should be cannot be read as one.
        let blocked = temp.path().join("blocked");
        std::fs::create_dir_all(blocked.join(KEY_FILE)).expect("dir");
        assert!(load_or_create_key(&blocked.join(KEY_FILE)).is_err());
        assert!(blocked.join(KEY_FILE).is_dir());
        let short = temp.path().join("short");
        std::fs::write(&short, b"too short").expect("write");
        let key = load_or_create_key(&short).expect("replaced");
        assert_eq!(std::fs::read(&short).expect("read"), *key.as_bytes());
        assert_eq!(format!("{key:?}"), "TokenKey(..)");
    }

    #[tokio::test]
    async fn a_dropped_caller_still_caches_the_cover_and_releases_its_flight() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let url = "https://img.example/ok-dropped.png".to_owned();
        // The caller gives up while the download is still sleeping.
        let gave_up = tokio::time::timeout(
            Duration::from_millis(1),
            service.image_detached(
                Arc::clone(&backend),
                url.clone(),
                CoverSize::Card,
                Refresh::Never,
            ),
        )
        .await;
        assert!(gave_up.is_err());
        let entry = temp.path().join("covers").join(cache_key(&url));
        for _ in 0..200 {
            if entry.join("full.jpg").is_file() && lock(&service.flights).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(entry.join("full.jpg").is_file());
        assert!(lock(&service.flights).is_empty());
        let bytes = service
            .image_detached(Arc::clone(&backend), url, CoverSize::Full, Refresh::Never)
            .await
            .expect("cached");
        assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert_eq!(backend.fetched.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_cover_is_fetched_once_and_then_served_from_disk() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let token = token_for(&service, "https://img.example/ok.png");

        let mut tasks = Vec::new();
        for size in [
            CoverSize::Thumb,
            CoverSize::Card,
            CoverSize::Full,
            CoverSize::Thumb,
        ] {
            let service = Arc::clone(&service);
            let backend = Arc::clone(&backend);
            let token = token.clone();
            tasks.push(bookclerk_config::task::spawn(async move {
                service.image(&backend, &token, size).await
            }));
        }
        for task in tasks {
            let bytes = task.await.expect("join").expect("image");
            assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
        }
        assert_eq!(backend.fetched.load(Ordering::SeqCst), 1);
        service
            .image(&backend, &token, CoverSize::Full)
            .await
            .expect("cached");
        assert_eq!(backend.fetched.load(Ordering::SeqCst), 1);
        let entry = temp
            .path()
            .join("covers")
            .join(cache_key("https://img.example/ok.png"));
        for size in CoverSize::ALL {
            assert!(entry.join(file_name(size)).is_file(), "{size:?}");
        }
        assert!(lock(&service.flights).is_empty());
    }

    /// When the index says the entry for `key` was last served.
    fn served(service: &CoverService, key: &str) -> Option<Stamp> {
        lock(&service.index).get(key).map(|entry| entry.served)
    }

    /// Writes and indexes an entry for `url` that holds only the full image
    /// `full`, last served a day ago.
    fn full_only(service: &CoverService, url: &str, full: &[u8]) -> (PathBuf, Stamp) {
        let dir = service.dir.clone().expect("dir");
        let key = cache_key(url);
        let set = bookclerk_cover::process(PNG, CoverSizes::NONE).expect("set");
        write_entry(&dir, &key, &set).expect("write");
        let entry = dir.join(&key);
        for size in CoverSize::ALL {
            let _ = std::fs::remove_file(entry.join(file_name(size)));
        }
        std::fs::write(entry.join("full.jpg"), full).expect("full");
        let long_ago = Stamp::now().before(Duration::from_secs(24 * 3600));
        lock(&service.index).put(
            &key,
            Entry {
                fetched: long_ago,
                fresh_until: long_ago,
                etag: None,
                last_modified: None,
                served: long_ago,
                bytes: u64::try_from(full.len()).expect("size"),
            },
        );
        (entry, long_ago)
    }

    /// The full JPEG of a 500 px cover.
    fn full_jpeg() -> Vec<u8> {
        bookclerk_cover::process(&png_of(500, 500), CoverSizes::only(CoverSize::Full))
            .expect("set")
            .get(CoverSize::Full)
            .expect("full")
            .to_vec()
    }

    /// The width of a JPEG.
    fn width_of(jpeg: &[u8]) -> u32 {
        image::load_from_memory(jpeg).expect("jpeg").width()
    }

    #[tokio::test]
    async fn a_size_is_made_from_the_cached_image_when_first_asked_for() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let full = full_jpeg();
        // Its host no longer has the image, and nothing asks for it.
        let url = "https://img.example/gone.png";
        let (entry, long_ago) = full_only(&service, url, &full);
        let backend = Arc::new(Fake::default());
        let token = token_for(&service, url);
        let mut kept = full.len();
        for (size, width) in [(CoverSize::Card, 360), (CoverSize::Large, 500)] {
            for _ in 0..2 {
                let bytes = service.image(&backend, &token, size).await.expect("image");
                assert_eq!(width_of(&bytes), width, "{size:?}");
            }
            kept += std::fs::read(entry.join(file_name(size)))
                .expect("kept")
                .len();
        }
        assert_eq!(backend.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            *lock(&backend.processed),
            [CoverSize::Card, CoverSize::Large].map(CoverSizes::only),
            "each size is made once"
        );
        assert!(!entry.join(file_name(CoverSize::Small)).exists());
        let indexed = lock(&service.index)
            .get(&cache_key(url))
            .expect("indexed")
            .bytes;
        assert_eq!(indexed, u64::try_from(kept).expect("size"));
        settle(&service).await;
        for _ in 0..200 {
            if served(&service, &cache_key(url)) != Some(long_ago) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(served(&service, &cache_key(url)) > Some(long_ago));
    }

    #[tokio::test]
    async fn a_download_makes_only_the_full_image_and_the_size_asked_for() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let url = "https://img.example/ok-big.png";
        let token = token_for(&service, url);
        let bytes = service
            .image(&backend, &token, CoverSize::Card)
            .await
            .expect("image");
        assert_eq!(width_of(&bytes), 360);
        let entry = temp.path().join("covers").join(cache_key(url));
        let made: Vec<CoverSize> = CoverSize::ALL
            .into_iter()
            .filter(|&size| {
                std::fs::metadata(entry.join(file_name(size))).is_ok_and(|m| m.len() > 0)
            })
            .collect();
        assert_eq!(made, [CoverSize::Card, CoverSize::Full]);
    }

    /// Without a worker the full image does; a cached image that cannot be
    /// read back is downloaded again, and never served.
    #[tokio::test]
    async fn a_size_that_cannot_be_made_is_the_full_image_or_a_new_download() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let full = full_jpeg();
        let url = "https://img.example/whole.png";
        full_only(&service, url, &full);
        let down = Arc::new(Fake {
            worker_down: true,
            ..Fake::default()
        });
        let bytes = service
            .image(&down, &token_for(&service, url), CoverSize::Card)
            .await
            .expect("image");
        assert_eq!(bytes, full);

        for (url, served) in [
            ("https://img.example/ok-broken.png", true),
            ("https://img.example/bad.png", false),
        ] {
            full_only(&service, url, &full[..40]);
            let backend = Arc::new(Fake::default());
            let shown = service
                .image(&backend, &token_for(&service, url), CoverSize::Card)
                .await;
            assert_eq!(shown.is_ok(), served, "{url}");
            assert_eq!(backend.fetched.load(Ordering::SeqCst), 1, "{url}");
        }
    }

    #[tokio::test]
    async fn an_image_its_host_says_is_gone_is_a_remembered_miss() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let url = "https://www.gravatar.com/avatar/gone?d=404&s=360";
        for _ in 0..2 {
            let err = service
                .image_for_url(&backend, url.into(), CoverSize::Thumb, Refresh::WhenStale)
                .await
                .expect_err("missing");
            assert_eq!(err, CoverFailure::Missing("HTTP 404".into()));
        }
        // The second answer came from the failure memory.
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        // A prefetch learns the same miss.
        service.prefetch(
            Arc::clone(&backend),
            ["https://img.example/gone-2.png".to_owned()],
        );
        let key = cache_key("https://img.example/gone-2.png");
        for _ in 0..100 {
            if service.recent_failure(&key).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            service.recent_failure(&key),
            Err(CoverFailure::Missing("HTTP 404".into()))
        );
    }

    #[test]
    fn a_plain_fetch_keeps_only_a_body() {
        let policy = policy(true, "\"v1\"");
        assert_eq!(
            plain_image(Download::Body {
                bytes: vec![1],
                policy: policy.clone(),
            })
            .map(|(bytes, _)| bytes),
            Ok(vec![1])
        );
        assert_eq!(
            plain_image(Download::Missing("HTTP 410".into())).map(drop),
            Err(CoverFailure::Missing("HTTP 410".into()))
        );
        assert_eq!(
            plain_image(Download::Failed("HTTP 500".into())).map(drop),
            Err(CoverFailure::Refused("HTTP 500".into()))
        );
        assert!(matches!(
            plain_image(Download::NotModified { policy }),
            Err(CoverFailure::Refused(_))
        ));
    }

    #[test]
    fn each_image_outcome_has_its_status() {
        use axum::http::StatusCode;
        let headers = axum::http::HeaderMap::new();
        let cases = [
            (Err(CoverFailure::UnknownToken), StatusCode::NOT_FOUND),
            (
                Err(CoverFailure::Missing("HTTP 404".into())),
                StatusCode::NOT_FOUND,
            ),
            (
                Err(CoverFailure::Refused("HTTP 500".into())),
                StatusCode::BAD_GATEWAY,
            ),
            (
                Err(CoverFailure::Unavailable("no fetcher".into())),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (Ok(vec![0xFF, 0xD8]), StatusCode::OK),
        ];
        for (outcome, status) in cases {
            let label = format!("{outcome:?}");
            let response = image_outcome_response(&headers, outcome, Refresh::WhenStale);
            assert_eq!(response.status(), status, "{label}");
        }
    }

    #[tokio::test]
    async fn failures_are_remembered_and_unknown_tokens_refused() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        for url in [
            "https://img.example/missing.png",
            "https://img.example/html",
        ] {
            let token = token_for(&service, url);
            for _ in 0..2 {
                let err = service
                    .image(&backend, &token, CoverSize::Thumb)
                    .await
                    .expect_err("refused");
                assert!(matches!(err, CoverFailure::Refused(_)), "{err:?}");
            }
        }
        assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            service.image(&backend, "nope.nope", CoverSize::Thumb).await,
            Err(CoverFailure::UnknownToken)
        );

        let detached = Arc::new(CoverService::detached());
        let token = token_for(&detached, "https://img.example/ok.png");
        assert!(matches!(
            detached.image(&backend, &token, CoverSize::Thumb).await,
            Err(CoverFailure::Unavailable(_))
        ));
        let unavailable = Arc::new(Fake {
            unavailable: true,
            ..Fake::default()
        });
        let token = token_for(&service, "https://img.example/ok-2.png");
        assert!(matches!(
            service.image(&unavailable, &token, CoverSize::Thumb).await,
            Err(CoverFailure::Unavailable(_))
        ));
        // Not remembered: once something can fetch, the cover is served.
        service
            .image(&backend, &token, CoverSize::Thumb)
            .await
            .expect("fetched once a fetcher is there");
    }

    #[tokio::test]
    async fn prefetch_warms_new_covers_in_one_batch() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let urls = [
            "https://img.example/ok-1.png",
            "https://img.example/ok-2.png",
            "https://img.example/ok-1.png",
            "https://img.example/gone.png",
            "http://plain.example/ok.png",
        ];
        service.prefetch(
            Arc::clone(&backend),
            urls.iter().map(|url| (*url).to_owned()),
        );
        let dir = temp.path().join("covers");
        for _ in 0..200 {
            if dir.join(cache_key(urls[1])).is_dir() && dir.join(cache_key(urls[0])).is_dir() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.fetched.load(Ordering::SeqCst), 3);
        let token = token_for(&service, urls[0]);
        service
            .image(&backend, &token, CoverSize::Card)
            .await
            .expect("warm");
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        // Already cached: nothing to fetch.
        service.prefetch(Arc::clone(&backend), [urls[0].to_owned()]);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn overlapping_prefetches_download_each_cover_once_and_are_bounded() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let page = |n: usize| (0..3).map(move |i| format!("https://img.example/ok-{n}-{i}.png"));
        // The first batch is still downloading when the second search asks
        // for the same covers, and two batches are already running when the
        // third arrives.
        service.prefetch(Arc::clone(&backend), page(1));
        tokio::task::yield_now().await;
        service.prefetch(Arc::clone(&backend), page(1).chain(page(2)));
        service.prefetch(Arc::clone(&backend), page(3));
        let dir = temp.path().join("covers");
        for _ in 0..200 {
            if page(1)
                .chain(page(2))
                .all(|url| dir.join(cache_key(&url)).is_dir())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(backend.fetched.load(Ordering::SeqCst), 6);
        assert!(lock(&service.prefetching).is_empty());
        assert!(page(3).all(|url| !dir.join(cache_key(&url)).exists()));
    }

    #[tokio::test]
    async fn the_sweep_evicts_least_recently_served_entries() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("covers");
        let one = {
            let set = bookclerk_cover::process(PNG, CoverSizes::all()).expect("set");
            u64::try_from(set.get(CoverSize::Full).expect("full").len()).expect("size")
        };
        // Room for two entries and a half: a sweep after the fourth write
        // evicts down to 90%, so the two served longest ago go.
        let service = Arc::new(open_roomy(
            dir.clone(),
            Limits {
                budget: one * 2 + one / 2 + one / 10,
                ..Limits::default()
            },
        ));
        let backend = Arc::new(Fake::default());
        let urls: Vec<String> = (0..4)
            .map(|n| format!("https://img.example/ok-{n}.png"))
            .collect();
        for (n, url) in urls.iter().enumerate().take(3) {
            service
                .image(&backend, &token_for(&service, url), CoverSize::Thumb)
                .await
                .expect("cover");
            let mut index = lock(&service.index);
            let mut entry = index.get(&cache_key(url)).expect("indexed").clone();
            entry.served = Stamp::from_time(
                SystemTime::now() - Duration::from_secs(3600 * (10 - u64::try_from(n).expect("n"))),
            );
            index.put(&cache_key(url), entry);
        }
        service
            .image(&backend, &token_for(&service, &urls[3]), CoverSize::Thumb)
            .await
            .expect("cover");
        // Writing past the budget asks for a sweep; the heartbeat queues it.
        assert!(service.sweep_pending.load(Ordering::Acquire));
        assert!(service.maintain(service.limits()).await);
        let report = service.sweep().await.expect("swept");
        assert_eq!(report.evicted, 2);
        assert_eq!(report.after, one * 2);
        assert!(!dir.join(cache_key(&urls[0])).exists());
        assert!(!dir.join(cache_key(&urls[1])).exists());
        assert!(dir.join(cache_key(&urls[2])).exists());
        assert!(dir.join(cache_key(&urls[3])).exists());
        assert_eq!(lock(&service.index).total(), one * 2);
        assert!(!dir
            .join(STAGING_DIR)
            .read_dir()
            .expect("staging")
            .any(|_| true));
        // The journal remembers it after a restart.
        drop(service);
        let reopened = open_roomy(dir, Limits::default());
        let index = lock(&reopened.index);
        assert_eq!(index.total(), one * 2);
        assert_eq!(
            index
                .get(&cache_key(&urls[3]))
                .expect("kept")
                .etag
                .as_deref(),
            Some("\"v1\"")
        );
    }

    /// Waits until no flight is held, so background work has finished.
    async fn settle(service: &CoverService) {
        for _ in 0..200 {
            if lock(&service.flights).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(lock(&service.flights).is_empty());
    }

    /// Waits for the fingerprint of `url` to be recorded in `store`.
    async fn recorded_print(
        store: &bookclerk_library::LibraryStore,
        url: &str,
    ) -> Option<(String, bookclerk_library::CoverPrint)> {
        for _ in 0..200 {
            let found = store
                .cover_fingerprint_for_url(&cache_key(url))
                .await
                .expect("read");
            if found.is_some() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        None
    }

    #[tokio::test]
    async fn processed_covers_are_fingerprinted_and_older_ones_backfilled() {
        let temp = tempfile::tempdir().expect("tempdir");
        let files = tempfile::tempdir().expect("tempdir");
        let (state, store) = crate::test_support::test_state(&files).await;
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());

        // Cached before fingerprints were recorded.
        let older = "https://img.example/ok.png";
        let token = token_for(&service, older);
        service
            .image(&backend, &token, CoverSize::Full)
            .await
            .expect("image");
        assert_eq!(
            service
                .backfill_with(backend.as_ref(), 8, || std::future::ready(false))
                .await,
            0
        );

        service.record_fingerprints_in(Arc::clone(&state.library));
        let newer = "https://img.example/ok.png?v=2";
        let token = token_for(&service, newer);
        service
            .image(&backend, &token, CoverSize::Full)
            .await
            .expect("image");
        let (image, print) = recorded_print(&store, newer).await.expect("recorded");
        let original = hex::encode(Sha256::digest(PNG));
        assert_eq!(image, original, "the downloaded bytes name the image");
        assert!(print.width > 0 && print.height > 0);
        assert_eq!(
            store
                .cover_fingerprint_for_url(&cache_key(older))
                .await
                .expect("read"),
            None
        );

        // A cancelled pass records nothing.
        assert_eq!(
            service
                .backfill_with(backend.as_ref(), 8, || std::future::ready(true))
                .await,
            0
        );
        // The backfill reads the older entry's cached JPEG, once.
        assert_eq!(
            service
                .backfill_with(backend.as_ref(), 8, || std::future::ready(false))
                .await,
            1
        );
        let (cached, backfilled) = recorded_print(&store, older).await.expect("backfilled");
        assert_ne!(cached, original, "recorded under the cached JPEG");
        assert!(
            bookclerk_cover::CoverFingerprint::from_bits(backfilled.fingerprint).distance(
                bookclerk_cover::CoverFingerprint::from_bits(print.fingerprint)
            ) <= 8,
            "the re-encoded copy hashes like the original"
        );
        assert_eq!(
            service
                .backfill_with(backend.as_ref(), 8, || std::future::ready(false))
                .await,
            0
        );
    }

    #[tokio::test]
    async fn a_stale_image_is_served_and_then_revalidated() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let url = "https://img.example/ok-avatar.png".to_owned();
        let key = cache_key(&url);
        let first = Arc::new(Fake::default());
        let original = service
            .image_detached(
                Arc::clone(&first),
                url.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("downloaded");
        let fresh_until = lock(&service.index).get(&key).expect("indexed").fresh_until;
        assert!(fresh_until > Stamp::now(), "fresh for upstream's hour");

        // Fresh: served from disk, nothing asked.
        service
            .image_detached(
                Arc::clone(&first),
                url.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("cached");
        assert_eq!(first.calls.load(Ordering::SeqCst), 1);

        // Stale and unchanged: the copy is served, then a 304 renews it.
        lock(&service.index).expire(&key);
        let unchanged = Arc::new(Fake::default());
        let served = service
            .image_detached(
                Arc::clone(&unchanged),
                url.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("stale copy");
        assert_eq!(served, original);
        settle(&service).await;
        assert_eq!(unchanged.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            lock(&unchanged.conditions)[0].if_none_match(),
            Some("\"v1\"")
        );
        let entry = lock(&service.index).get(&key).expect("kept").clone();
        assert!(!entry.is_stale(Stamp::now()));
        assert_eq!(entry.etag.as_deref(), Some("\"v1\""));

        // A size not made yet comes from the stale copy, which is renewed
        // just the same.
        lock(&service.index).expire(&key);
        let resized = Arc::new(Fake::default());
        service
            .image_detached(
                Arc::clone(&resized),
                url.clone(),
                CoverSize::Card,
                Refresh::WhenStale,
            )
            .await
            .expect("another size");
        settle(&service).await;
        assert_eq!(resized.calls.load(Ordering::SeqCst), 1);
        assert_eq!(lock(&resized.conditions)[0].if_none_match(), Some("\"v1\""));
        let entry = lock(&service.index).get(&key).expect("kept").clone();
        assert!(!entry.is_stale(Stamp::now()));

        // A cover path never revalidates, however stale.
        lock(&service.index).expire(&key);
        let cover = Arc::new(Fake::default());
        service
            .image_detached(
                Arc::clone(&cover),
                url.clone(),
                CoverSize::Thumb,
                Refresh::Never,
            )
            .await
            .expect("cover");
        settle(&service).await;
        assert_eq!(cover.calls.load(Ordering::SeqCst), 0);

        // Stale and changed: the new image replaces the old.
        let changed = Arc::new(Fake {
            revalidation: Revalidation::Changed,
            ..Fake::default()
        });
        service
            .image_detached(
                Arc::clone(&changed),
                url.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("stale copy");
        settle(&service).await;
        let replaced = service
            .image_detached(
                Arc::clone(&changed),
                url.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("new copy");
        assert_ne!(replaced, original);
        assert_eq!(changed.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            lock(&service.index)
                .get(&key)
                .expect("kept")
                .etag
                .as_deref(),
            Some("\"v2\"")
        );

        // Stale and failing: the copy stays, and the failure isn't retried
        // on every view.
        lock(&service.index).expire(&key);
        let failing = Arc::new(Fake {
            revalidation: Revalidation::Fails,
            ..Fake::default()
        });
        for _ in 0..2 {
            let kept = service
                .image_detached(
                    Arc::clone(&failing),
                    url.clone(),
                    CoverSize::Thumb,
                    Refresh::WhenStale,
                )
                .await
                .expect("old copy kept");
            assert_eq!(kept, replaced);
            settle(&service).await;
        }
        assert_eq!(failing.calls.load(Ordering::SeqCst), 1);
        assert!(lock(&service.index).get(&key).is_some());

        // Stale and gone upstream: the copy stays too, with the same backoff.
        lock(&service.failures).clear();
        let gone = Arc::new(Fake {
            revalidation: Revalidation::Gone,
            ..Fake::default()
        });
        for _ in 0..2 {
            let kept = service
                .image_detached(
                    Arc::clone(&gone),
                    url.clone(),
                    CoverSize::Thumb,
                    Refresh::WhenStale,
                )
                .await
                .expect("old copy kept");
            assert_eq!(kept, replaced);
            settle(&service).await;
        }
        assert_eq!(gone.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            service.recent_failure(&key),
            Err(CoverFailure::Missing("HTTP 404".into()))
        );

        // A new image that can't be written: the old copy stays and the
        // same backoff applies.
        lock(&service.failures).clear();
        let dir = service.dir.clone().expect("dir");
        let _ = std::fs::remove_dir_all(dir.join(STAGING_DIR));
        std::fs::write(dir.join(STAGING_DIR), b"blocked").expect("block staging");
        let unwritable = Arc::new(Fake {
            revalidation: Revalidation::Changed,
            ..Fake::default()
        });
        for _ in 0..2 {
            let kept = service
                .image_detached(
                    Arc::clone(&unwritable),
                    url.clone(),
                    CoverSize::Thumb,
                    Refresh::WhenStale,
                )
                .await
                .expect("old copy kept");
            assert_eq!(kept, replaced);
            settle(&service).await;
        }
        assert_eq!(unwritable.calls.load(Ordering::SeqCst), 1);
        std::fs::remove_file(dir.join(STAGING_DIR)).expect("unblock");

        // Nothing can fetch at all: the same backoff applies.
        lock(&service.failures).clear();
        let unavailable = Arc::new(Fake {
            unavailable: true,
            ..Fake::default()
        });
        for _ in 0..2 {
            service
                .image_detached(
                    Arc::clone(&unavailable),
                    url.clone(),
                    CoverSize::Thumb,
                    Refresh::WhenStale,
                )
                .await
                .expect("old copy kept");
            settle(&service).await;
        }
        assert_eq!(unavailable.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn no_store_images_are_served_but_not_kept() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let backend = Arc::new(Fake::default());
        let url = "https://img.example/ok-nostore.png".to_owned();
        for _ in 0..2 {
            let bytes = service
                .image_detached(
                    Arc::clone(&backend),
                    url.clone(),
                    CoverSize::Thumb,
                    Refresh::WhenStale,
                )
                .await
                .expect("served");
            assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
        }
        assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
        assert!(!temp.path().join("covers").join(cache_key(&url)).exists());
        assert!(lock(&service.index).get(&cache_key(&url)).is_none());

        // A kept image whose host now says no-store, on a 304 or with a new
        // image, is deleted.
        for revalidation in [Revalidation::NotModified, Revalidation::Changed] {
            let kept = "https://img.example/ok-kept.png".to_owned();
            let key = cache_key(&kept);
            service
                .image_detached(
                    Arc::new(Fake::default()),
                    kept.clone(),
                    CoverSize::Thumb,
                    Refresh::WhenStale,
                )
                .await
                .expect("kept");
            assert!(lock(&service.index).get(&key).is_some());
            lock(&service.index).expire(&key);
            // The same entry, now answered with no-store.
            let entry = service.dir.clone().expect("dir").join(&key);
            let renamed = cache_key("https://img.example/ok-kept-nostore.png");
            let moved = service.dir.clone().expect("dir").join(&renamed);
            std::fs::rename(&entry, &moved).expect("rename");
            let old = lock(&service.index).remove(&key).expect("entry");
            lock(&service.index).put(&renamed, old);
            lock(&service.index).expire(&renamed);
            let refusing = Arc::new(Fake {
                revalidation,
                ..Fake::default()
            });
            service
                .image_detached(
                    Arc::clone(&refusing),
                    "https://img.example/ok-kept-nostore.png".into(),
                    CoverSize::Thumb,
                    Refresh::WhenStale,
                )
                .await
                .expect("stale copy");
            settle(&service).await;
            assert_eq!(refusing.calls.load(Ordering::SeqCst), 1, "{revalidation:?}");
            assert!(!moved.exists(), "{revalidation:?}");
            assert!(lock(&service.index).get(&renamed).is_none());
        }
    }

    /// A `media_download` plugin that records each call's params and answers with
    /// `answers`, in order.
    struct Plugin {
        /// Params of each call.
        calls: Mutex<Vec<bookclerk_plugin_abi::MediaDownloadParams>>,
        /// What every call answers.
        answers: Vec<bookclerk_integrations::FetchedMedia>,
    }

    #[async_trait::async_trait]
    impl bookclerk_integrations::Integration for Plugin {
        fn id(&self) -> &str {
            "media_download"
        }

        async fn start(
            &self,
            _ctx: bookclerk_integrations::IntegrationContext,
        ) -> bookclerk_integrations::Result<()> {
            Ok(())
        }

        async fn health(
            &self,
        ) -> bookclerk_integrations::Result<bookclerk_integrations::IntegrationHealth> {
            Ok(bookclerk_integrations::IntegrationHealth {
                id: "media_download".into(),
                enabled: true,
                ok: true,
                detail: None,
            })
        }

        async fn deliver_domain_event(
            &self,
            _event: bookclerk_integrations::DomainEvent,
        ) -> bookclerk_integrations::Result<bookclerk_integrations::EventResult> {
            Ok(bookclerk_integrations::EventResult::Ack)
        }

        fn supports_media_download(&self) -> bool {
            true
        }

        async fn download_media(
            &self,
            params: bookclerk_plugin_abi::MediaDownloadParams,
        ) -> bookclerk_integrations::Result<Vec<bookclerk_integrations::FetchedMedia>> {
            lock(&self.calls).push(params);
            Ok(self.answers.clone())
        }
    }

    #[tokio::test]
    async fn the_live_backend_sends_conditions_only_when_it_has_them() {
        use bookclerk_integrations::{FetchedMedia, IntegrationRegistry};
        let empty = LiveBackend {
            integrations: Arc::new(tokio::sync::RwLock::new(IntegrationRegistry::new())),
        };
        assert!(matches!(
            empty
                .fetch(vec![FetchRequest::plain("https://a".into())])
                .await,
            Err(CoverFailure::Unavailable(_))
        ));

        let plugin = Arc::new(Plugin {
            calls: Mutex::default(),
            answers: vec![
                FetchedMedia {
                    not_modified: true,
                    ..FetchedMedia::default()
                },
                FetchedMedia {
                    not_modified: true,
                    ..FetchedMedia::default()
                },
            ],
        });
        let mut registry = IntegrationRegistry::new();
        registry.register(Arc::clone(&plugin) as Arc<dyn bookclerk_integrations::Integration>);
        let live = LiveBackend {
            integrations: Arc::new(tokio::sync::RwLock::new(registry)),
        };

        // Plain fetches send no conditions; a 304 to one is refused, and a
        // URL the plugin left unanswered fails.
        let plain = live
            .fetch(vec![
                FetchRequest::plain("https://a".into()),
                FetchRequest::plain("https://b".into()),
                FetchRequest::plain("https://c".into()),
            ])
            .await
            .expect("fetched");
        assert!(lock(&plugin.calls)[0].conditions.is_empty());
        assert!(matches!(plain[0], Download::Failed(_)));
        assert_eq!(plain[2], Download::Failed("no answer for this URL".into()));

        // One revalidation among plain fetches: one condition per URL, the
        // plain one empty.
        let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let revalidated = live
            .fetch(vec![
                FetchRequest {
                    url: "https://a".into(),
                    validators: Validators::new(Some("\"v1\""), Some(modified)),
                },
                FetchRequest::plain("https://b".into()),
            ])
            .await
            .expect("fetched");
        let conditions = lock(&plugin.calls)[1].conditions.clone();
        assert_eq!(conditions.len(), 2);
        assert_eq!(conditions[0].if_none_match.as_deref(), Some("\"v1\""));
        assert_eq!(
            conditions[0].if_modified_since.as_deref(),
            Some("Tue, 14 Nov 2023 22:13:20 GMT")
        );
        assert_eq!(
            conditions[1],
            bookclerk_plugin_abi::DownloadCondition::default()
        );
        assert!(matches!(revalidated[0], Download::NotModified { .. }));
        assert!(matches!(revalidated[1], Download::Failed(_)));
        assert!(lock(&plugin.calls).iter().all(|call| call.max_bytes > 0));
    }

    #[test]
    fn plugin_answers_become_downloads() {
        use bookclerk_integrations::{CoverHeaders, FetchedMedia};
        let received = SystemTime::now();
        let headers = CoverHeaders {
            etag: Some("\"a\"".into()),
            cache_control: Some("max-age=86400".into()),
            ..CoverHeaders::default()
        };
        let body = FetchedMedia {
            url: "https://a".into(),
            body: Some(vec![1]),
            headers: headers.clone(),
            ..FetchedMedia::default()
        };
        let Download::Body { bytes, policy } = download(body, false, received) else {
            panic!("a body");
        };
        assert_eq!(bytes, vec![1]);
        assert_eq!(policy.validators.if_none_match(), Some("\"a\""));
        assert_eq!(
            policy.storage,
            Storage::Store {
                fresh_for: Duration::from_secs(86400)
            }
        );
        let unchanged = FetchedMedia {
            not_modified: true,
            headers,
            ..FetchedMedia::default()
        };
        assert!(matches!(
            download(unchanged.clone(), true, received),
            Download::NotModified { .. }
        ));
        assert!(matches!(
            download(unchanged, false, received),
            Download::Failed(_)
        ));
        let failed = FetchedMedia {
            error: Some("HTTP 500".into()),
            ..FetchedMedia::default()
        };
        assert_eq!(
            download(failed, false, received),
            Download::Failed("HTTP 500".into())
        );
        let missing = FetchedMedia {
            error: Some("HTTP 404".into()),
            missing: true,
            ..FetchedMedia::default()
        };
        assert_eq!(
            download(missing, false, received),
            Download::Missing("HTTP 404".into())
        );
        assert_eq!(
            download(FetchedMedia::default(), false, received),
            Download::Failed("no body".into())
        );
        assert_eq!(Refresh::Never.cache_control(), IMMUTABLE);
        assert_eq!(Refresh::WhenStale.cache_control(), CHANGEABLE);
    }

    #[tokio::test]
    async fn a_sweep_asked_for_while_one_runs_is_reported_due_next() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        assert!(service.maintain(Limits::default()).await, "first sweep");
        service.sweep().await.expect("swept");
        assert!(!service.maintain(Limits::default()).await);
        // Another sweep holds the cache.
        service.sweeping.store(true, Ordering::Release);
        assert!(service.sweep().await.is_none());
        service.sweep_in_background();
        service.sweeping.store(false, Ordering::Release);
        assert!(
            service.maintain(Limits::default()).await,
            "asked for meanwhile"
        );
        assert!(!service.maintain(Limits::default()).await, "asked for once");
        // Without a cache directory there is nothing to sweep.
        let signing = CoverService::detached();
        assert!(!signing.maintain(Limits::default()).await);
        assert!(signing.sweep().await.is_none());
    }

    #[test]
    fn the_free_floor_is_five_percent_up_to_two_gibibytes() {
        assert_eq!(free_floor(0), 0);
        assert_eq!(free_floor(20 << 30), 1 << 30);
        assert_eq!(free_floor(40 << 30), 2 << 30);
        assert_eq!(free_floor(4 << 40), 2 << 30);
        let low: DiskSpace = |_| {
            Some(bookclerk_sandbox::FilesystemSpace {
                available: 1,
                total: 1 << 30,
            })
        };
        let plenty: DiskSpace = |_| {
            Some(bookclerk_sandbox::FilesystemSpace {
                available: 1 << 30,
                total: 1 << 30,
            })
        };
        let unknown: DiskSpace = |_| None;
        assert!(below_floor(low, Path::new(".")));
        assert!(!below_floor(plenty, Path::new(".")));
        assert!(!below_floor(unknown, Path::new(".")));
    }

    #[test]
    fn limits_come_from_the_library_and_the_node_override() {
        let library = bookclerk_control_plane::CacheSettingsV1 {
            budget_bytes: 64 << 20,
            unviewed_days: 2,
        };
        let mut node = bookclerk_control_plane::NodeRuntimeSettingsV1::new();
        let limits = Limits::from_settings(&library, &node);
        assert_eq!(limits.budget, 64 << 20);
        assert_eq!(limits.unviewed, Duration::from_secs(2 * 24 * 3600));
        node.cache_budget_bytes = Some(32 << 20);
        assert_eq!(Limits::from_settings(&library, &node).budget, 32 << 20);
        assert_eq!(Limits::default().budget, 1 << 30);
    }

    #[tokio::test]
    async fn maintenance_evicts_images_unviewed_past_the_limit() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let dir = service.dir.clone().expect("dir");
        let backend = Arc::new(Fake::default());
        let old = "https://img.example/ok-old.png".to_owned();
        let recent = "https://img.example/ok-recent.png".to_owned();
        for url in [&old, &recent] {
            service
                .image(&backend, &token_for(&service, url), CoverSize::Thumb)
                .await
                .expect("cover");
        }
        {
            let mut index = lock(&service.index);
            let mut entry = index.get(&cache_key(&old)).expect("indexed").clone();
            entry.served = Stamp::now().before(Duration::from_secs(91 * 24 * 3600));
            index.put(&cache_key(&old), entry);
        }
        // Nothing has swept yet, so the first maintenance is due at once.
        assert!(service.maintain(Limits::default()).await);
        assert_eq!(service.usage().swept_ms, None);
        let report = service.sweep().await.expect("swept");
        assert_eq!(report.evicted, 1);
        assert!(service.usage().swept_ms.is_some());
        assert!(!dir.join(cache_key(&old)).exists());
        assert!(dir.join(cache_key(&recent)).exists());
        assert!(lock(&service.index).get(&cache_key(&old)).is_none());
        assert!(!dir.join(TRASH_DIR).read_dir().expect("trash").any(|_| true));
        // Within the interval and under budget, no sweep is due.
        assert!(!service.maintain(Limits::default()).await);
        // A changed limit makes one due at once.
        let shrunk = Limits {
            budget: 1,
            ..Limits::default()
        };
        assert!(service.maintain(shrunk).await);
        service.sweep().await.expect("swept");
        assert_eq!(lock(&service.index).total(), 0);
        assert_eq!(*lock(&service.limits), shrunk);
        assert_eq!(service.usage().budget_bytes, 1);
    }

    #[tokio::test]
    async fn a_disk_filled_by_something_else_shrinks_the_cache_at_the_next_heartbeat() {
        static FULL: AtomicBool = AtomicBool::new(false);
        let temp = tempfile::tempdir().expect("tempdir");
        let mut service =
            CoverService::open(temp.path().join("covers"), Limits::default()).expect("open");
        service.disk = |_| {
            Some(bookclerk_sandbox::FilesystemSpace {
                available: if FULL.load(Ordering::Acquire) {
                    0
                } else {
                    1 << 40
                },
                total: 1 << 40,
            })
        };
        let service = Arc::new(service);
        let backend = Arc::new(Fake::default());
        let url = "https://img.example/ok-full.png".to_owned();
        service
            .image(&backend, &token_for(&service, &url), CoverSize::Thumb)
            .await
            .expect("cover");
        let bytes = lock(&service.index).total();
        let limits = Limits {
            budget: bytes + bytes / 2,
            ..Limits::default()
        };
        assert!(service.maintain(limits).await, "the first sweep is due");
        service.sweep().await.expect("swept");
        assert_eq!(lock(&service.index).total(), bytes, "under budget, kept");
        assert!(!service.low_disk.load(Ordering::Acquire));
        assert!(!service.maintain(limits).await, "nothing changed");

        // Within the sweep interval, unchanged limits, no writes: only the
        // disk changed.
        FULL.store(true, Ordering::Release);
        assert!(service.maintain(limits).await);
        service.sweep().await.expect("swept");
        assert_eq!(lock(&service.index).total(), 0, "shrunk to half the budget");
        assert!(service.low_disk.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn a_low_disk_serves_without_caching_and_halves_the_cache() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut service =
            CoverService::open(temp.path().join("covers"), Limits::default()).expect("open");
        service.disk = |_| {
            Some(bookclerk_sandbox::FilesystemSpace {
                available: 0,
                total: 1 << 40,
            })
        };
        let service = Arc::new(service);
        let dir = service.dir.clone().expect("dir");
        // An entry cached before the disk filled up.
        let kept = "https://img.example/ok-before.png".to_owned();
        let set = bookclerk_cover::process(PNG, CoverSizes::all()).expect("set");
        let bytes = write_entry(&dir, &cache_key(&kept), &set).expect("write");
        lock(&service.index).put(
            &cache_key(&kept),
            Entry {
                fetched: Stamp::now(),
                fresh_until: Stamp::now(),
                etag: None,
                last_modified: None,
                served: Stamp::now(),
                bytes,
            },
        );
        *lock(&service.limits) = Limits {
            budget: bytes + bytes / 2,
            ..Limits::default()
        };

        let backend = Arc::new(Fake::default());
        let url = "https://img.example/ok-low.png".to_owned();
        let image = service
            .image(&backend, &token_for(&service, &url), CoverSize::Thumb)
            .await
            .expect("served anyway");
        assert!(!image.is_empty());
        assert!(!dir.join(cache_key(&url)).exists(), "not kept");
        assert!(service.low_disk.load(Ordering::Acquire));
        let limits = service.limits();
        assert!(
            service.maintain(limits).await,
            "the write asked for a sweep"
        );
        let report = service.sweep().await.expect("swept");
        assert!(report.low_disk);
        // Half the budget is less than the one entry, so it went too.
        assert!(!dir.join(cache_key(&kept)).exists());
        assert_eq!(lock(&service.index).total(), 0);
        // With the cache at half its budget, a low disk alone queues no
        // further sweeps.
        assert!(!service.maintain(limits).await);
    }

    #[test]
    fn an_entry_that_cannot_be_deleted_stays_indexed() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path();
        let mut index = Index::detached();
        let stuck = cache_key("https://img.example/stuck.png");
        let gone = cache_key("https://img.example/gone.png");
        // With a file where the trash should be, nothing can be moved there.
        std::fs::create_dir(dir.join(&stuck)).expect("entry");
        std::fs::write(dir.join(TRASH_DIR), b"x").expect("file");
        let entry = |served: u64| Entry {
            fetched: Stamp::from_time(SystemTime::UNIX_EPOCH),
            fresh_until: Stamp::from_time(SystemTime::UNIX_EPOCH),
            etag: None,
            last_modified: None,
            served: Stamp::from_time(SystemTime::UNIX_EPOCH + Duration::from_secs(served)),
            bytes: 10,
        };
        index.put(&stuck, entry(1));
        index.put(&gone, entry(2));
        let index = Mutex::new(index);
        sweep(dir, &index, 0, Stamp::from_time(SystemTime::UNIX_EPOCH));
        let index = lock(&index);
        assert!(index.get(&stuck).is_some());
        assert!(
            index.get(&gone).is_none(),
            "already absent counts as deleted"
        );
        assert_eq!(index.total(), 10);
    }

    #[tokio::test]
    async fn an_undeletable_or_unindexed_image_is_stale() {
        let temp = tempfile::tempdir().expect("tempdir");
        let service = service(temp.path());
        let dir = service.dir.clone().expect("dir");
        let url = "https://img.example/ok-locked.png".to_owned();
        let key = cache_key(&url);
        service
            .image_detached(
                Arc::new(Fake::default()),
                url.clone(),
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("kept");

        // Forgetting an entry whose files can't be deleted keeps it
        // indexed, stale. A file where the directory should be can't be
        // removed as one.
        let elsewhere = temp.path().join("aside");
        std::fs::rename(dir.join(&key), &elsewhere).expect("aside");
        std::fs::write(dir.join(&key), b"x").expect("file");
        service.forget(&dir, &key).await;
        let entry = lock(&service.index).get(&key).cloned().expect("restored");
        assert!(entry.is_stale(Stamp::now()));
        std::fs::remove_file(dir.join(&key)).expect("unblock");
        std::fs::rename(&elsewhere, dir.join(&key)).expect("back");

        // An entry on disk the index has no record of is revalidated with
        // a plain fetch, which indexes it again.
        lock(&service.index).remove(&key);
        let backend = Arc::new(Fake::default());
        service
            .image_detached(
                Arc::clone(&backend),
                url,
                CoverSize::Thumb,
                Refresh::WhenStale,
            )
            .await
            .expect("served");
        settle(&service).await;
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        assert!(
            lock(&backend.conditions).is_empty(),
            "nothing to revalidate with"
        );
        assert!(!lock(&service.index)
            .get(&key)
            .expect("indexed again")
            .is_stale(Stamp::now()));
    }

    #[test]
    fn writing_an_entry_replaces_the_old_one() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path();
        let key = cache_key("https://img.example/ok.png");
        let first = bookclerk_cover::process(PNG, CoverSizes::all()).expect("set");
        let second = bookclerk_cover::process(&wide_png(), CoverSizes::all()).expect("set");
        let full = second.get(CoverSize::Full).expect("full");
        assert!(write_entry(dir, &key, &first).expect("write") > 0);
        let written = write_entry(dir, &key, &second).expect("replace");
        assert_eq!(
            std::fs::read(dir.join(&key).join("full.jpg")).expect("read"),
            full
        );
        assert_eq!(written, u64::try_from(full.len()).expect("size"));
        assert!(!dir
            .join(STAGING_DIR)
            .read_dir()
            .expect("staging")
            .any(|_| true));
    }
}
