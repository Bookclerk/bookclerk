//! On a branch: sharing this library's books with the library it joined
//! (branches of branches).
//!
//! One [`CatalogSync`] runs beside each link's client. On every welcomed
//! connection, every [`SYNC_INTERVAL`], and when Settings → Branches changes
//! a setting ([`notify_sharing_changed`]), it:
//!
//! 1. sends `catalog.begin` with the link's two settings ("Share this
//!    branch's books with *library*", "Include books from my own
//!    branches"); the library answers a fresh fence, where to resume, its
//!    ancestry (recorded on the link, so `info` and the join cycle check
//!    stay current), its destination ids, and titles whose files it still
//!    wants;
//! 2. with sharing on, sends the titles after the cursor in fenced
//!    `catalog.sync` batches, in a stable order (last change, then id): the
//!    branch owner's own books acquired on this install (held by a store
//!    account connected here to its Owner, and not imported from that
//!    library, [`OwnerShareFilter`]) and, with the second setting
//!    on, the titles this install's own branches shared with it and whose
//!    files arrived here. A title carries store, product id, metadata and
//!    its file manifest only ([`bookclerk_node_proto::CatalogTitle`]): no
//!    store account, user, or downstream branch is named;
//! 3. offers the copy of every wanted title that this install's primary
//!    destination holds (`catalog.offer`: each recorded file with its
//!    role, playing order, size, digest and probe), streams its files to
//!    the library's upload endpoint (one `PUT` per file) and commits; the
//!    library keeps them aside and takes them through its own acquire,
//!    which names and stores every destination's copy itself
//!    (`docs/adr/copy-sources.md`).
//!
//! The library keeps the cursor and the undelivered titles, so a sync cut
//! by a disconnect resumes where it stopped. Nothing of the library's work
//! is sent onward: this module only reads this install's own library.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::Context as _;
use bookclerk_control_plane::{
    forwardable_branch_title, forwardable_branch_title_keys_page, load_library_link,
    set_library_link_ancestry, ForwardableBranchKey, ForwardableBranchTitle, OwnerShareFilter,
    FORWARDABLE_KEYS_MAX_PAGE,
};
use bookclerk_library::{
    AcquireStatus, AcquireTitle, AcquiredTitleKey, LibraryStore, ACQUIRED_KEYS_MAX_PAGE,
};
use bookclerk_node_client::{
    CatalogSession, HostClientHandle, OfferCommit, OwnerCallError, UploadSource,
};
use bookclerk_node_proto::{
    is_storage_key, CatalogFile, CatalogMetadata, CatalogRef, CatalogTitle, OfferedFile,
    UploadProbe, MAX_CATALOG_BATCH_TITLES, MAX_UPLOAD_FILES,
};
use bookclerk_storage::StorageBackend;
use chrono::{DateTime, Utc};
use sha2::Digest as _;
use tokio::io::AsyncReadExt as _;
use tokio::sync::watch;

use crate::api::AppState;

/// Between catalog passes while connected.
pub const SYNC_INTERVAL: Duration = Duration::from_secs(300);

/// Identity rows per keyset read while listing a pass's titles: the
/// readers' maximum, or two under test so every walk crosses pages.
const ENTRY_PAGE: u64 = if cfg!(any(test, feature = "test-support")) {
    2
} else {
    ACQUIRED_KEYS_MAX_PAGE
};

/// Identity rows per keyset read of branch titles, as [`ENTRY_PAGE`].
const BRANCH_ENTRY_PAGE: u64 = if cfg!(any(test, feature = "test-support")) {
    2
} else {
    FORWARDABLE_KEYS_MAX_PAGE
};

/// How long one title's files may keep failing to list before the title is
/// skipped like one not shareable as it stands, provided other titles
/// listed meanwhile ([`CatalogSync::listing_failed`]). Until then the pass
/// keeps its cursor before the title and does not end, so a destination
/// that is unreachable withdraws nothing however long it stays down;
/// after it, a title that can never be listed (a prefix without
/// permission, a folder this install cannot read) no longer stops every
/// pass from ending.
const UNLISTED_GRACE: Duration = Duration::from_secs(3600);

/// How long a branch waits between commits of an offered title while the
/// library's acquire of it runs.
const OFFER_POLL: Duration = Duration::from_secs(2);

/// Largest serialized `catalog.sync` batch (well under a frame).
const MAX_BATCH_BYTES: usize = 768 * 1024;

/// Bumped when a sharing setting changes; every catalog sync in this
/// process watches it (a watch, so a change made mid-pass is not missed).
static SHARING_CHANGED: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

/// Tells every running catalog sync to start a pass now.
pub fn notify_sharing_changed() {
    SHARING_CHANGED.send_modify(|generation| *generation = generation.wrapping_add(1));
}

/// This install's primary output destination: what a title's files are
/// recorded under and read from.
pub struct PrimaryShelf {
    /// The destination id its copies are recorded under, which need not
    /// be its backend's name.
    pub id: String,
    /// Its storage.
    pub backend: Box<dyn StorageBackend>,
}

/// Where this install's own files are.
pub trait BranchShelf: Send + Sync + 'static {
    /// This install's primary output destination, when one is deployed.
    fn primary(&self) -> impl Future<Output = Option<PrimaryShelf>> + Send;
}

/// The daemon's [`BranchShelf`]: its deployed destinations.
pub struct DaemonShelf {
    /// Daemon state.
    pub state: Arc<AppState>,
}

impl BranchShelf for DaemonShelf {
    async fn primary(&self) -> Option<PrimaryShelf> {
        let cfg = self.state.config.read().await.clone();
        let destinations = bookclerk_plugin_host::build_acquire_destinations(
            &cfg,
            &*self.state.destinations.read().await,
            // Only the primary backend is read; no acquire is placed.
            &std::collections::BTreeMap::new(),
        )
        .ok()?;
        let primary = destinations.primary;
        destinations
            .items
            .into_iter()
            .find(|item| item.id == primary)
            .map(|item| PrimaryShelf {
                id: item.id.as_str().to_string(),
                backend: item.backend,
            })
    }
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Sharing was on.
    pub shared: bool,
    /// Titles sent.
    pub sent: u64,
    /// Titles the library recorded.
    pub upserted: u64,
    /// Titles the library already held.
    pub skipped: u64,
    /// Titles whose files were delivered.
    pub delivered: u64,
}

/// One title this install may share, by identity only: its full row is
/// read when the title is sent or delivered ([`CatalogSync::load`]), so a
/// pass never holds every title's metadata at once.
#[derive(Debug, Clone)]
#[doc(hidden)]
pub enum Source {
    /// A store account's title of an edition acquired on this install.
    Own(AcquiredTitleKey),
    /// A title one of this install's branches shared, files delivered.
    Branch(ForwardableBranchKey),
}

/// The full row behind a [`Source`], read just before it is used.
#[derive(Debug, Clone)]
#[doc(hidden)]
pub enum Loaded {
    /// A store account's title of an edition acquired on this install.
    Own(Box<AcquireTitle>),
    /// A title one of this install's branches shared, files delivered.
    Branch {
        /// The title as the branch shared it.
        row: Box<ForwardableBranchTitle>,
        /// The node holding as an acquire title here, whose edition
        /// acquisition names the files this install's acquire stored for
        /// it; `None` when it cannot be read as one.
        here: Option<Box<AcquireTitle>>,
    },
}

impl Loaded {
    /// The edition the title's files are recorded under on this install.
    fn edition_id(&self) -> Option<&str> {
        match self {
            Self::Own(book) => Some(book.edition_id.as_str()),
            Self::Branch { here, .. } => here.as_deref().map(|title| title.edition_id.as_str()),
        }
    }
}

/// A shareable title and its place in the sync order.
#[derive(Debug, Clone)]
#[doc(hidden)]
pub struct Entry {
    /// Sort key and cursor: last change, kind, id.
    pub order: String,
    /// Store, product id and marketplace.
    pub reference: CatalogRef,
    /// Where it comes from.
    pub source: Source,
}

/// The failed listings a [`CatalogSync`] remembers.
#[derive(Debug, Default)]
struct Unlisted {
    /// Titles whose files could not be listed, each with its first failure
    /// since it last listed.
    failing: BTreeMap<CatalogRef, std::time::Instant>,
    /// When a title's files last listed: the destination works.
    last_listed: Option<std::time::Instant>,
}

/// The catalog sync of one link.
pub struct CatalogSync<S> {
    /// This install's library.
    library: LibraryStore,
    /// The library this install is a branch of.
    library_id: String,
    /// The link's client.
    handle: HostClientHandle,
    /// This install's files.
    pub shelf: S,
    /// What this sync knows of failed listings
    /// ([`CatalogSync::listing_failed`]). Kept for the process's life only:
    /// a restart gives each title its grace again.
    unlisted: std::sync::Mutex<Unlisted>,
    /// How long a title may keep failing to list (`UNLISTED_GRACE`; a
    /// test shortens it).
    pub unlisted_grace: Duration,
    /// Titles whose files changed after a pass listed them (a delivery
    /// found a file's size moved): the next pass sends each again, though
    /// the cursor is past it, so the library records the manifest the
    /// files now have before it asks for them. Kept for the process's
    /// life only: a restart's first pass is one from the start.
    pub relist: std::sync::Mutex<BTreeSet<CatalogRef>>,
}

/// The title a wanted reference names.
///
/// An exact match wins. A reference with no marketplace (a library from
/// before references carried one) names the one title with its store and
/// product id, when exactly one exists; with two marketplace copies it
/// names neither, and the library asks again by the full reference.
///
/// # Arguments
///
/// * `by_ref` - this pass's titles by reference.
/// * `reference` - the reference the library asked for.
#[doc(hidden)]
pub fn wanted_entry<'e>(
    by_ref: &BTreeMap<CatalogRef, &'e Entry>,
    reference: &CatalogRef,
) -> Option<&'e Entry> {
    if let Some(entry) = by_ref.get(reference) {
        return Some(*entry);
    }
    if !reference.marketplace.is_empty() {
        return None;
    }
    let mut same = by_ref.iter().filter(|(candidate, _)| {
        candidate.store == reference.store && candidate.product_id == reference.product_id
    });
    let (_, entry) = same.next()?;
    same.next().is_none().then_some(*entry)
}

/// Text for a store id: the book's plugin alias, lowercased.
#[doc(hidden)]
pub fn store_id(source: &str) -> String {
    source.trim().to_ascii_lowercase()
}

/// A MIME type from a key's extension.
fn content_type(key: &str) -> Option<String> {
    let ext = key.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(
        match ext.as_str() {
            "m4b" | "m4a" | "mp4" => "audio/mp4",
            "mp3" => "audio/mpeg",
            "pdf" => "application/pdf",
            "jpg" | "jpeg" => "image/jpeg",
            "png" => "image/png",
            "json" => "application/json",
            "cue" | "txt" => "text/plain",
            _ => return None,
        }
        .to_string(),
    )
}

/// The marketplace a shared title names for an own book: its own,
/// lower-cased, or none when it is not a plain marketplace code.
fn own_marketplace(marketplace: &str) -> String {
    let market = marketplace.trim().to_ascii_lowercase();
    if bookclerk_node_proto::is_marketplace(&market) {
        market
    } else {
        String::new()
    }
}

/// Metadata of an own book.
fn own_metadata(book: &AcquireTitle) -> CatalogMetadata {
    CatalogMetadata {
        title: book.title.clone(),
        subtitle: book.subtitle.clone(),
        authors: book.authors.clone(),
        narrators: book.narrators.clone(),
        series: book.series.clone(),
        series_index: book.series_index.clone(),
        asin: book.asin.clone(),
        isbn: book.isbn.clone(),
        publisher: book.publisher.clone(),
        length_minutes: book.length_minutes,
        content_kind: Some(book.content_kind.to_string()),
        language: book.language.clone(),
        published_at: book.published_at.map(|at| at.to_rfc3339()),
    }
}

/// True when `rest` (a name in the primary's directory) is a file beside
/// the primary with its stem: `stem.<anything>`, so `b10.m4b` is not a
/// sibling of `b1.m4b`.
#[doc(hidden)]
pub fn is_sibling(rest: &str, stem: &str) -> bool {
    !rest.contains('/')
        && rest
            .strip_prefix(stem)
            .is_some_and(|after| after.starts_with('.'))
}

/// A destination listing that failed: the title it was for may be fine,
/// so a pass does not treat it as gone ([`CatalogSync::sync_once`]).
#[derive(Debug)]
struct ListingFailed(String);

/// A delivery error: a file of the title changed size since the pass
/// listed it, so the title is sent again on the next pass
/// ([`CatalogSync::relist`]).
#[derive(Debug)]
struct FilesChanged(String);

impl std::fmt::Display for FilesChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} changed since the title was listed; it is listed again on the next pass",
            self.0
        )
    }
}

impl std::error::Error for FilesChanged {}

impl std::fmt::Display for ListingFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "listing {:?}", self.0)
    }
}

/// The files of an own book on `shelf`: the primary file, the PDF, and
/// every file beside the primary named `<its stem>.*` (cover,
/// cue, chapter sidecars). Temp files and metadata sidecars are skipped.
async fn own_files(
    shelf: &dyn StorageBackend,
    primary: &str,
    pdf: Option<&str>,
) -> anyhow::Result<Vec<CatalogFile>> {
    let (dir, name) = primary.rsplit_once('/').unwrap_or(("", primary));
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let listed = shelf
        .list(&prefix)
        .await
        .with_context(|| ListingFailed(prefix.clone()))?;
    let mut files = BTreeMap::new();
    for object in listed {
        let Some(rest) = object.key.strip_prefix(&prefix) else {
            continue;
        };
        let wanted =
            object.key == primary || Some(object.key.as_str()) == pdf || is_sibling(rest, stem);
        let skipped = rest.ends_with(".bookclerk-meta.json") || rest.contains(".bookclerk-tmp-");
        if wanted && !skipped && is_storage_key(&object.key) {
            files.insert(
                object.key.clone(),
                CatalogFile {
                    content_type: content_type(&object.key),
                    version: file_version(&object),
                    key: object.key,
                    size: object.size,
                },
            );
        }
    }
    anyhow::ensure!(
        files.contains_key(primary),
        "the primary file {primary:?} is not on this install's destination"
    );
    Ok(files.into_values().take(MAX_UPLOAD_FILES).collect())
}

/// A marker that changes with `object`'s content, for
/// [`CatalogFile::version`]: the storage change signature, else the entity
/// tag, else the modification time, so a file replaced in place under the
/// same key and size changes the title's manifest digest. A marker longer
/// than [`bookclerk_node_proto::MAX_CATALOG_FILE_VERSION_BYTES`] is sent as
/// its SHA-256; `None` when the storage reports none of them.
fn file_version(object: &bookclerk_storage::ObjectInfo) -> Option<String> {
    use sha2::Digest as _;
    let marker = object
        .signature
        .clone()
        .or_else(|| object.etag.clone())
        .or_else(|| object.modified_at_ms.map(|ms| format!("mtime:{ms}")))?;
    if marker.len() <= bookclerk_node_proto::MAX_CATALOG_FILE_VERSION_BYTES
        && !marker.chars().any(char::is_control)
    {
        return Some(marker);
    }
    Some(
        sha2::Sha256::digest(marker.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// One file on a branch's shelf as an upload source, read from any
/// offset so an interrupted file resends only what the library lacks.
struct ShelfFile<'a> {
    /// The shelf the file is on.
    shelf: &'a dyn StorageBackend,
    /// The file's key on the shelf.
    key: &'a str,
}

impl UploadSource for ShelfFile<'_> {
    async fn open_at(
        &self,
        offset: u64,
    ) -> std::io::Result<std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>> {
        let range = (offset > 0).then_some(bookclerk_storage::ByteRange {
            offset,
            length: None,
        });
        let (_, body) = self
            .shelf
            .get_stream(self.key, range)
            .await
            .map_err(std::io::Error::other)?;
        Ok(body)
    }
}

impl<S: BranchShelf> CatalogSync<S> {
    /// The catalog sync of the link to `library_id`, sharing from `shelf`.
    ///
    /// # Arguments
    ///
    /// * `library` - This install's library.
    /// * `library_id` - The library this install is a branch of.
    /// * `handle` - The link's client.
    /// * `shelf` - Where this install's files are.
    pub fn new(
        library: LibraryStore,
        library_id: String,
        handle: HostClientHandle,
        shelf: S,
    ) -> Self {
        Self {
            library,
            library_id,
            handle,
            shelf,
            unlisted: std::sync::Mutex::new(Unlisted::default()),
            unlisted_grace: UNLISTED_GRACE,
            relist: std::sync::Mutex::default(),
        }
    }

    /// Records that `reference`'s files could not be listed.
    ///
    /// # Returns
    ///
    /// `true` while the title is kept, so the pass keeps its cursor before
    /// it; `false` once it has failed for [`UNLISTED_GRACE`] while another
    /// title listed after its first failure, so the destination works and
    /// the title is skipped. A destination that lists nothing (it is down)
    /// never makes a title run out of grace.
    fn listing_failed(&self, reference: &CatalogRef) -> bool {
        let now = std::time::Instant::now();
        let mut unlisted = self
            .unlisted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let since = *unlisted.failing.entry(reference.clone()).or_insert(now);
        let destination_works = unlisted.last_listed.is_some_and(|at| at > since);
        !(destination_works && now.duration_since(since) >= self.unlisted_grace)
    }

    /// Records that `reference`'s files listed: its failures are forgotten,
    /// and the destination counts as working.
    fn listing_worked(&self, reference: &CatalogRef) {
        let mut unlisted = self
            .unlisted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        unlisted.failing.remove(reference);
        unlisted.last_listed = Some(std::time::Instant::now());
    }

    /// Takes `references` off [`Self::relist`] once the library accepted
    /// the batch that sent them again.
    fn relisted(&self, references: Vec<CatalogRef>) {
        let mut relist = self
            .relist
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for reference in references {
            relist.remove(&reference);
        }
    }

    /// Forgets the failures of titles a pass no longer lists.
    fn forget_unlisted_except(&self, current: &BTreeMap<CatalogRef, &Entry>) {
        self.unlisted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .failing
            .retain(|reference, _| current.contains_key(reference));
    }

    /// Runs passes until `shutdown` turns true: on each welcomed
    /// connection, every [`SYNC_INTERVAL`], and on
    /// [`notify_sharing_changed`].
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut connections = self.handle.connections();
        let mut sharing = SHARING_CHANGED.subscribe();
        loop {
            if *shutdown.borrow() {
                return;
            }
            if self.handle.is_connected() {
                match self.sync_once().await {
                    Ok(report) if report.shared => tracing::info!(
                        library_id = %self.library_id,
                        sent = report.sent,
                        upserted = report.upserted,
                        skipped = report.skipped,
                        delivered = report.delivered,
                        "shared this branch's books with the library"
                    ),
                    Ok(_) => {}
                    Err(err) => tracing::warn!(
                        library_id = %self.library_id,
                        error = %err,
                        "the catalog sync stopped; it resumes on the next pass"
                    ),
                }
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                changed = connections.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                _ = sharing.changed() => {}
                () = tokio::time::sleep(SYNC_INTERVAL) => {}
            }
        }
    }

    /// Every title this install may share now, in sync order, one per
    /// store, product id and marketplace (an own book wins over a
    /// branch's).
    ///
    /// Reads identity columns only, in keyset pages, so the pass's memory
    /// and every read stay small however large the library is.
    ///
    /// # Errors
    ///
    /// Returns the store error when a page of titles cannot be read.
    pub async fn entries(
        &self,
        include_branches: bool,
        members_books: bool,
    ) -> anyhow::Result<Vec<Entry>> {
        let mut seen = BTreeSet::new();
        // Where each own title's entry sits in `out`, and its change time.
        let mut own: BTreeMap<CatalogRef, (usize, DateTime<Utc>)> = BTreeMap::new();
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        // The branch owner's own books go up (and, when the library
        // acquires all of this branch's members' books, every book this
        // branch lists to it), never one the library acquired itself and
        // this install imported.
        let owners = OwnerShareFilter::load(&self.library, &self.library_id, members_books).await?;
        loop {
            let page = self
                .library
                .acquired_title_keys_page(after.as_deref(), ENTRY_PAGE)
                .await?;
            for key in owners.admit_editions(page.keys) {
                let reference = CatalogRef {
                    store: store_id(&key.source),
                    product_id: key.product_id.clone(),
                    marketplace: own_marketplace(&key.marketplace),
                };
                // A requested book counts as changed when it was last
                // asked for, so one already past the cursor still goes up.
                let changed = owners
                    .requested_at(&key)
                    .map_or(key.updated_at, |asked| asked.max(key.updated_at));
                if push_own(&mut out, &mut own, reference.clone(), key, changed) {
                    seen.insert(reference);
                }
            }
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        if include_branches {
            let mut after: Option<String> = None;
            loop {
                let page = forwardable_branch_title_keys_page(
                    &self.library,
                    after.as_deref(),
                    BRANCH_ENTRY_PAGE,
                )
                .await?;
                let full = u64::try_from(page.len()).unwrap_or(u64::MAX) >= BRANCH_ENTRY_PAGE;
                after = page.last().map(|key| key.id.clone());
                for key in page.into_iter().filter(|key| key.delivered) {
                    let reference = key.reference.clone();
                    if !seen.insert(reference.clone()) {
                        continue;
                    }
                    out.push(Entry {
                        order: format!("{}|branch|{}", key.updated_at, key.id),
                        reference,
                        source: Source::Branch(key),
                    });
                }
                if !full {
                    break;
                }
            }
        }
        out.sort_by(|a, b| a.order.cmp(&b.order));
        Ok(out)
    }

    /// The full row behind `entry`, or `None` when it is no longer
    /// shareable (removed, no longer acquired, detached, or its files no
    /// longer delivered) since [`Self::entries`] listed it.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn load(&self, entry: &Entry) -> anyhow::Result<Option<Loaded>> {
        Ok(match &entry.source {
            Source::Own(key) => self
                .library
                .acquire_title_of_holding(&key.holding_id)
                .await?
                .filter(|title| {
                    title.status == AcquireStatus::Acquired && title.storage_key.is_some()
                })
                .map(|title| Loaded::Own(Box::new(title))),
            Source::Branch(key) => match forwardable_branch_title(&self.library, &key.id).await? {
                Some(row) => {
                    let here = self.library.title_of_holding(&key.id).await?;
                    Some(Loaded::Branch {
                        row: Box::new(row),
                        here: here.map(Box::new),
                    })
                }
                None => None,
            },
        })
    }

    /// The [`CatalogTitle`] of `entry` (its row read as `loaded`), its
    /// files listed on `shelf`.
    ///
    /// # Errors
    ///
    /// Returns the error when the title's files cannot be listed on `shelf`.
    pub async fn title(
        &self,
        shelf: &dyn StorageBackend,
        entry: &Entry,
        loaded: &Loaded,
    ) -> anyhow::Result<CatalogTitle> {
        match loaded {
            Loaded::Own(book) => {
                let primary = book.storage_key.as_deref().unwrap_or_default();
                let pdf = (book.pdf_status == AcquireStatus::Acquired)
                    .then_some(book.pdf_storage_key.as_deref())
                    .flatten();
                let files = own_files(shelf, primary, pdf).await?;
                let pdf_key = pdf
                    .filter(|pdf| files.iter().any(|file| file.key == *pdf))
                    .map(str::to_string);
                Ok(CatalogTitle {
                    store: entry.reference.store.clone(),
                    product_id: entry.reference.product_id.clone(),
                    marketplace: entry.reference.marketplace.clone(),
                    metadata: own_metadata(book),
                    primary_key: primary.to_string(),
                    pdf_key,
                    files,
                })
            }
            // Its files were taken through this install's acquire, which
            // named them itself: they are listed from what it recorded,
            // with the title's store, product and metadata as the branch
            // shared them. A title delivered before offers (its files kept
            // the branch's names) is passed on as the branch shared it.
            Loaded::Branch { row, here } => {
                let Some(primary) = here
                    .as_deref()
                    .filter(|title| title.status == AcquireStatus::Acquired)
                    .and_then(|title| title.storage_key.as_deref())
                else {
                    return Ok(row.title.clone());
                };
                let pdf = here
                    .as_deref()
                    .filter(|title| title.pdf_status == AcquireStatus::Acquired)
                    .and_then(|title| title.pdf_storage_key.as_deref());
                let files = own_files(shelf, primary, pdf).await?;
                let pdf_key = pdf
                    .filter(|pdf| files.iter().any(|file| file.key == *pdf))
                    .map(str::to_string);
                Ok(CatalogTitle {
                    primary_key: primary.to_string(),
                    pdf_key,
                    files,
                    ..row.title.clone()
                })
            }
        }
    }

    /// One pass: open the session, send the titles after its cursor, and
    /// deliver the files the library wants.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be reached or refuses, or a
    /// local read fails; the next pass resumes after what was accepted.
    pub async fn sync_once(&self) -> anyhow::Result<SyncReport> {
        let Some(link) = load_library_link(&self.library, &self.library_id).await? else {
            return Ok(SyncReport::default());
        };
        if !link.is_active() {
            return Ok(SyncReport::default());
        }
        let session = self
            .handle
            .catalog_begin(link.share_books, link.include_branches)
            .await
            .map_err(|err| call_error("catalog.begin", &err))?;
        if let Err(err) =
            set_library_link_ancestry(&self.library, &self.library_id, &session.ancestry).await
        {
            tracing::warn!(library_id = %self.library_id, error = %err, "could not record the library's ancestry");
        }
        let mut report = SyncReport {
            shared: link.share_books,
            ..SyncReport::default()
        };
        if !link.share_books {
            return Ok(report);
        }
        let Some(PrimaryShelf {
            id: shelf_id,
            backend: shelf,
        }) = self.shelf.primary().await
        else {
            // Nothing to share files from (and no pass, so a destination
            // that is only briefly missing withdraws nothing).
            tracing::debug!(library_id = %self.library_id, "no output destination here; nothing to share");
            return Ok(report);
        };
        let entries = self
            .entries(link.include_branches, session.members_books)
            .await?;
        let by_ref: BTreeMap<CatalogRef, &Entry> = entries
            .iter()
            .map(|entry| (entry.reference.clone(), entry))
            .collect();
        self.forget_unlisted_except(&by_ref);
        // Resume: files recorded earlier that never arrived.
        let mut wanted: Vec<CatalogRef> = session.wanted.clone();
        let from_start = session.cursor.is_empty();
        // Titles whose files changed after an earlier pass listed them go
        // again, though the cursor is past them; the cursor never moves
        // back for them.
        let relist = self
            .relist
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let pending: Vec<&Entry> = entries
            .iter()
            .filter(|entry| {
                from_start || entry.order > session.cursor || relist.contains(&entry.reference)
            })
            .collect();
        let mut batch = Vec::new();
        // The relisted titles in `batch`: each leaves `relist` only once
        // the library accepted its batch, so a batch that fails is relisted
        // again on the next pass.
        let mut batch_relisted: Vec<CatalogRef> = Vec::new();
        let mut batch_bytes = 0usize;
        let mut batch_no = 0u64;
        let mut cursor = session.cursor.clone();
        // Set once a title's files could not be listed: the cursor stays
        // before it (the titles after it are still sent) and the pass does
        // not end, so the library withdraws nothing it did not see and the
        // next pass tries that title again, until it has failed for
        // `UNLISTED_GRACE` while other titles listed. A title that is not
        // shareable as it stands, or out of grace, is skipped for good,
        // and withdrawn if shared before.
        let mut unlisted = false;
        for entry in pending {
            // A read failure ends the pass (the next one resumes after what
            // was accepted); a title gone since it was listed is skipped.
            let Some(loaded) = self.load(entry).await? else {
                tracing::debug!(
                    product_id = %entry.reference.product_id,
                    "a title is no longer shareable; skipped"
                );
                if !unlisted && entry.order > cursor {
                    cursor.clone_from(&entry.order);
                }
                continue;
            };
            let title = self.title(shelf.as_ref(), entry, &loaded).await;
            if title.is_ok() {
                self.listing_worked(&entry.reference);
            }
            match title {
                Ok(title) if title.problem().is_none() => {
                    let size = serde_json::to_string(&title).map_or(0, |text| text.len());
                    if !batch.is_empty()
                        && (batch.len() >= MAX_CATALOG_BATCH_TITLES
                            || batch_bytes + size > MAX_BATCH_BYTES)
                    {
                        batch_no += 1;
                        let sent = std::mem::take(&mut batch);
                        report.sent += sent.len() as u64;
                        let accepted = self
                            .handle
                            .catalog_sync(session.fence, batch_no, &cursor, false, sent)
                            .await
                            .map_err(|err| call_error("catalog.sync", &err))?;
                        self.relisted(std::mem::take(&mut batch_relisted));
                        report.upserted += accepted.upserted;
                        report.skipped += accepted.skipped;
                        wanted.extend(accepted.wanted);
                        batch_bytes = 0;
                    }
                    batch_bytes += size;
                    batch.push(title);
                    if relist.contains(&entry.reference) {
                        batch_relisted.push(entry.reference.clone());
                    }
                }
                Ok(title) => tracing::warn!(
                    product_id = %title.product_id,
                    problem = title.problem().unwrap_or_default(),
                    "a title is not shareable as it stands; skipped"
                ),
                Err(err)
                    if err.downcast_ref::<ListingFailed>().is_some()
                        && self.listing_failed(&entry.reference) =>
                {
                    tracing::warn!(
                        product_id = %entry.reference.product_id,
                        error = %err,
                        "a title's files could not be listed; the next pass tries it again"
                    );
                    unlisted = true;
                }
                Err(err) => tracing::warn!(
                    product_id = %entry.reference.product_id,
                    error = %err,
                    "a title is not shareable as it stands, or its files have not \
                     listed for an hour while others did; skipped"
                ),
            }
            if !unlisted && entry.order > cursor {
                cursor.clone_from(&entry.order);
            }
        }
        // Every pass ends with a last batch (even an empty one) marked
        // done, carrying the advanced cursor: a pass from the start that
        // was cut off and resumed then still ends, and the library
        // withdraws what it did not name. On a pass that is not one from
        // the start, `done` changes nothing more on the library. A pass
        // that could not list a title is not done: it resumes before it.
        batch_no += 1;
        report.sent += batch.len() as u64;
        let accepted = self
            .handle
            .catalog_sync(session.fence, batch_no, &cursor, !unlisted, batch)
            .await
            .map_err(|err| call_error("catalog.sync", &err))?;
        self.relisted(batch_relisted);
        report.upserted += accepted.upserted;
        report.skipped += accepted.skipped;
        wanted.extend(accepted.wanted);
        let mut delivered = BTreeSet::new();
        for reference in wanted {
            if !delivered.insert(reference.clone()) {
                continue;
            }
            let Some(entry) = wanted_entry(&by_ref, &reference) else {
                continue;
            };
            // One title that cannot be read (its files gone, its row
            // malformed) does not hold up the others.
            // A read failure ends the pass like one in the send loop; the
            // next pass asks for the title again.
            let Some(loaded) = self.load(entry).await? else {
                tracing::debug!(
                    product_id = %reference.product_id,
                    "a wanted title is no longer shareable; not delivered"
                );
                continue;
            };
            let title = self.title(shelf.as_ref(), entry, &loaded).await;
            let title = match title {
                Ok(title) => title,
                Err(err) => {
                    tracing::warn!(
                        library_id = %self.library_id,
                        product_id = %reference.product_id,
                        error = %err,
                        "a shared title's files could not be read; not delivered"
                    );
                    continue;
                }
            };
            match self
                .deliver(
                    shelf.as_ref(),
                    &shelf_id,
                    &session,
                    &title,
                    loaded.edition_id(),
                )
                .await
            {
                Ok(()) => report.delivered += 1,
                // The fence moved on or the link dropped: the next pass
                // resumes.
                Err(err) if !self.handle.is_connected() => return Err(err),
                // A file changed since the title was listed: the next pass
                // lists it again, then offers the files as they are.
                Err(err) if err.downcast_ref::<FilesChanged>().is_some() => {
                    tracing::info!(
                        library_id = %self.library_id,
                        product_id = %reference.product_id,
                        error = %err,
                        "a shared title's files changed; it is listed again on the next pass"
                    );
                    self.relist
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(reference.clone());
                }
                // One title refused (a key in use, a file changed): the
                // others still go.
                Err(err) => tracing::warn!(
                    library_id = %self.library_id,
                    product_id = %reference.product_id,
                    error = %err,
                    "a shared title's files were not delivered"
                ),
            }
        }
        Ok(report)
    }

    /// Offers one title's copy to the library: lists the files this
    /// install recorded for its edition on the shelf, hashes each, opens
    /// the offer, streams each file, and commits, waiting while the
    /// library takes the copy through its own acquire.
    ///
    /// # Arguments
    ///
    /// * `shelf` - This install's primary destination.
    /// * `shelf_id` - The destination id its copies are recorded under.
    /// * `session` - The catalog session.
    /// * `title` - The title as this pass shares it.
    /// * `edition_id` - The edition its files are recorded under here.
    ///
    /// # Errors
    ///
    /// Returns an error when no copy is recorded, a file cannot be read or
    /// changed while it was read, or the library refuses or loses the
    /// offer.
    async fn deliver(
        &self,
        shelf: &dyn StorageBackend,
        shelf_id: &str,
        session: &CatalogSession,
        title: &CatalogTitle,
        edition_id: Option<&str>,
    ) -> anyhow::Result<()> {
        if session.destinations.is_empty() {
            return Ok(());
        }
        let edition_id = edition_id.context("the title's edition is not recorded here")?;
        let stored = bookclerk_control_plane::stored_copy_files(
            &self.library,
            edition_id,
            shelf_id,
            &title.primary_key,
        )
        .await?
        .context("no copy of the title is recorded on this install's destination")?;
        let mut files = Vec::with_capacity(stored.len());
        let mut keys = Vec::with_capacity(stored.len());
        for file in stored {
            let (_, mut body) = shelf
                .get_stream(&file.key, None)
                .await
                .with_context(|| format!("reading {:?}", file.key))?;
            let mut hasher = sha2::Sha256::new();
            let mut seen = 0u64;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = body.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                seen = seen.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
                hasher.update(&buf[..n]);
            }
            // The bytes must still be the ones the title was listed with:
            // the offer carries that listing's digest, so a file whose size
            // moved since is refused here and the next pass lists the
            // title again ([`FilesChanged`]).
            if let Some(listed) = title.files.iter().find(|listed| listed.key == file.key) {
                if listed.size != seen {
                    return Err(FilesChanged(file.key.clone()).into());
                }
            }
            let probe = (file.bitrate_kbps.is_some()
                || file.lossless
                || file.source_store.is_some()
                || !file.streams.is_empty())
            .then(|| UploadProbe {
                bitrate_kbps: file.bitrate_kbps,
                lossless: file.lossless,
                source_store: file.source_store.clone(),
                streams: file.streams.clone(),
            });
            files.push(OfferedFile {
                name: file.name,
                role: super::host_jobs::copy_role(file.role),
                size: seen,
                sha256: hasher
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
                content_type: file.content_type,
                probe,
                track: file.track,
                chapters: Vec::new(),
            });
            keys.push(file.key);
        }
        super::offered_chapters::ListedChapters::read(&self.library, edition_id)
            .await?
            .put_on(&mut files);
        let reference = title.reference();
        if let Some(problem) = bookclerk_node_proto::catalog_offer_problem(&reference, &files) {
            anyhow::bail!("the title's copy cannot be offered: {problem}");
        }
        let upload = match self
            .handle
            .catalog_offer(
                session.fence,
                &reference,
                &title.manifest_digest(),
                files.clone(),
            )
            .await
        {
            Ok(upload) => upload,
            Err(OwnerCallError::Refused(reason))
                if reason == bookclerk_node_client::UNSUPPORTED =>
            {
                anyhow::bail!("the library does not take catalog offers; update it to the same version as this branch");
            }
            Err(err) => return Err(call_error("catalog.offer", &err)),
        };
        for (index, (file, key)) in files.iter().zip(&keys).enumerate() {
            let source = ShelfFile { shelf, key };
            self.handle
                .upload_catalog_file(&upload, index, file.size, &source)
                .await
                .map_err(|err| call_error("a catalog file", &err))?;
        }
        loop {
            match self.handle.commit_catalog_offer(&upload).await {
                Ok(OfferCommit::Taking) => tokio::time::sleep(OFFER_POLL).await,
                Ok(OfferCommit::Taken) => break,
                Err(err) => return Err(call_error("the catalog commit", &err)),
            }
        }
        tracing::info!(
            library_id = %self.library_id,
            product_id = %reference.product_id,
            files = files.len(),
            "the library took a shared title's copy"
        );
        Ok(())
    }
}

/// An owner-call failure as an error.
fn call_error(what: &str, err: &OwnerCallError) -> anyhow::Error {
    match err {
        OwnerCallError::Lost => anyhow::anyhow!("{what}: the catalog fence moved on"),
        OwnerCallError::Refused(reason) => anyhow::anyhow!("the library refused {what}: {reason}"),
        OwnerCallError::Unavailable => anyhow::anyhow!("the library was unavailable for {what}"),
    }
}

/// Adds own title `key`, changed at `changed`, to the pass's entries, one
/// entry per store, product id and marketplace.
///
/// The first key of a title represents it; a later sibling holding of the
/// same title (another account's) only moves the entry's change time
/// forward, so a sibling's newer change or
/// request still sends the title past the cursor.
///
/// # Arguments
///
/// * `out` - The pass's entries so far.
/// * `own` - Where each own title's entry sits in `out`, and its change
///   time.
/// * `reference` - The title's catalog reference.
/// * `key` - The account holding to add.
/// * `changed` - When `key` last changed or was last asked for.
///
/// # Returns
///
/// `true` when `key` started a new entry.
#[doc(hidden)]
pub fn push_own(
    out: &mut Vec<Entry>,
    own: &mut BTreeMap<CatalogRef, (usize, DateTime<Utc>)>,
    reference: CatalogRef,
    key: AcquiredTitleKey,
    changed: DateTime<Utc>,
) -> bool {
    if let Some(&(at, earlier)) = own.get(&reference) {
        if changed > earlier {
            if let Some(entry) = out.get_mut(at) {
                if let Source::Own(first) = &entry.source {
                    entry.order = own_order(changed, &first.holding_id);
                }
            }
            own.insert(reference, (at, changed));
        }
        return false;
    }
    own.insert(reference.clone(), (out.len(), changed));
    out.push(Entry {
        order: own_order(changed, &key.holding_id),
        reference,
        source: Source::Own(key),
    });
    true
}

/// The sync order of an own title that changed at `changed`, represented
/// by holding `holding_id`: change time first, so a pass resumes past the
/// cursor, then the holding to break ties.
#[doc(hidden)]
pub fn own_order(changed: DateTime<Utc>, holding_id: &str) -> String {
    format!(
        "{}|own|{holding_id}",
        changed.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
    )
}
