//! Acquire pipeline: fetch (plain) → package / metadata → storage.
//!
//! DRM decrypt happens inside content-source plugins; this crate never sees keys.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bookclerk_config::{DestinationId, FileTimestampMode, OutputCopy};
use bookclerk_enrich::{
    asin_identifier, chapter_info_from_layout, MetadataProviders, ProvidedChapters,
};
use bookclerk_library::{AcquireStatus, CopyLabel, FileOwner, FileProbe, LibraryStore};
use bookclerk_media::{
    align_chapter_starts_async, bookclerk_tool_tag, encode_to_mp3, encode_to_opus, fixup_audiobook,
    package_m4b_from_mp3, ChapterAlignOptions, FixupRequest, OpusEncodeOptions, PackageM4bRequest,
};
use bookclerk_plugin_abi::MetadataChaptersParams;
use bookclerk_source::{
    ContentSource, DownloadOptions, FetchOptions, FetchedPdf, PlainFetch, ScratchBudget,
    ScratchDenied,
};
use bookclerk_storage::{ObjectMeta, StorageBackend};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chapter_claims::{record_chapter_claims, ChapterEvidence};
use crate::cue::{
    apply_start_map_to_chapter_tree, chapters_from_catalog_info_for_plain_audio,
    rebase_chapter_tree_for_plain_audio, write_cue, FlatChapter,
};
use crate::destinations::{AcquireDestination, AcquireDestinations, StoreAccess};
use crate::error::{AcquireError, Result};
use crate::library_copies::{
    fetch_library_copy, from_store, lists_catalog_record, CopyWants, LibraryCopyListing,
    LibraryCopySource, LibraryFetch,
};
use crate::naming::{
    audio_basename, sidecar_key, storage_key_with_contexts, ChapterNaming, NamingContext,
};
use crate::reconcile::StorageIndex;
use crate::record::{recording_copy_destinations, recording_destinations, AcquireRun};
use crate::scratch::{release_scratch, used_beside, ScratchLease};
use crate::split::split_audio_by_chapters;

mod convert_copy;
mod resume;
mod stored;
pub use convert_copy::convert_copy;
use stored::{
    plan_existing_destinations, record_acquired, record_outcomes, stored_outcomes,
    written_destinations, CopyWrite, CopyWrites, ExistingPlan, HeldCopy, StoredCopies,
};

/// Which of an acquired title's copies a run that only fills destinations
/// ([`AcquireRequest::filling`]) makes beside the ones never made and the
/// pending ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filling {
    /// The ones that failed for good. One whose file went missing stays so,
    /// as `output.missing_files` left it.
    Failed,
    /// Those, and the ones whose files went missing: the title was asked
    /// for by name.
    FailedAndMissing,
}

impl Filling {
    /// Whether a copy in `state` is made again.
    #[must_use]
    pub fn remakes(self, state: bookclerk_library::CopyState) -> bool {
        use bookclerk_library::CopyState;
        match state {
            CopyState::Stored => false,
            CopyState::Pending | CopyState::Failed => true,
            CopyState::Missing => self == Self::FailedAndMissing,
        }
    }
}

/// Request to acquire a single title.
#[derive(Debug, Clone)]
pub struct AcquireRequest {
    /// Download product id (Audible ASIN / Libro ISBN).
    pub asin: String,
    /// The account holding (`holdings.id`) the title is acquired for,
    /// when known: acquire state is written under it. Without one the
    /// state is written to the title `asin` names on `account_id`.
    pub holding_id: Option<String>,
    /// Which store owns this title (plugin id: `audible`, `libro`, …).
    pub source: String,
    /// Store account id that owns this title.
    pub account_id: String,
    /// Display title used for naming and metadata.
    pub title: String,
    /// Author list for naming templates and tags.
    pub authors: Option<String>,
    /// Narrator list for naming templates and tags.
    pub narrators: Option<String>,
    /// Series name for naming templates, when present.
    pub series: Option<String>,
    /// Series position string for naming templates, when present.
    pub series_index: Option<String>,
    /// Source download options (quality, chapter prefs, …).
    pub options: DownloadOptions,
    /// Bookclerk files directory root (`BOOKCLERK_FILES_DIR`).
    pub files_dir: PathBuf,
    /// Scratch directory for encrypted + decrypted temps.
    pub cache_dir: PathBuf,
    /// When true, download even if matching media already exists in storage.
    pub force: bool,
    /// When set, only write prepared audio to these destinations
    /// (`output.multi_destination = refetch_missing`).
    pub write_destinations: Option<Vec<DestinationId>>,
    /// What the destination filters know about the book. When set, the
    /// acquire writes only to the destinations whose filter takes it
    /// ([`AcquireDestinations::for_book`]) and fails before fetching when
    /// none does. `None` writes to every destination given: a host
    /// acquiring for an owner gets destinations the owner already chose.
    pub placement: Option<bookclerk_config::PlacementFacts>,
    /// Who owns this acquire's scratch reservations: the durable daemon job
    /// that runs it, or the upload of a branch's catalog offer no job runs.
    pub job_id: Option<String>,
    /// Refuse a new scratch dir when registered temps already exceed this.
    pub temp_quota_bytes: Option<u64>,
    /// Set when the job running this acquire is cancelled or loses its
    /// fence: the store fetch in flight is stopped
    /// ([`FetchOptions::cancel`]) rather than run to its end. `None` for an
    /// acquire nothing cancels.
    pub cancel: Option<Arc<AtomicBool>>,
    /// The `<call number>` to name the title by instead of its edition in
    /// `library`: a host acquiring for a shared node names the title as the
    /// owner does, since its scratch library's edition ids are its own.
    pub call_number: Option<String>,
    /// Likewise for the title's podcast parent, whose folder an episode
    /// may be saved in.
    pub parent_call_number: Option<String>,
    /// Metadata providers asked for the plain-audio catalog and chapter
    /// overlay. The default has none, so plain audio keeps its store tags.
    pub metadata: AcquireMetadata,
    /// The libraries asked for the copy they already hold of the title
    /// before it is fetched from its store. The default asks none.
    pub library_copies: LibraryCopySource,
    /// The destination this request names files for, which translates the
    /// host keys its naming templates build. The default keeps host keys;
    /// the per-destination requests set it for each destination.
    pub destination_keys: crate::keys::DestinationKeys,
    /// The writer the files this acquire writes are recorded under
    /// (`edition_files.writer`) instead of one of the run's own: the take
    /// of a branch's catalog offer records them under the offer
    /// ([`bookclerk_library::AcquireWriter::for_offer`]), so they stay
    /// known as that branch's delivery. `None` for every other acquire.
    pub record_as: Option<bookclerk_library::AcquireWriter>,
    /// Set when the title is acquired and this run only gives destinations
    /// the copies they lack ([`Filling`]). The title then stays acquired
    /// where it is recorded whatever becomes of the run, also when it is cut
    /// short, and a copy that fails is recorded nowhere: either record would
    /// have a later acquire ask the store. `None` for every other acquire.
    pub filling: Option<Filling>,
    /// The edition (`editions.id`) the title sold when the caller read it.
    /// `None` takes the one it sells when the acquire starts. The files are
    /// recorded for that edition, and the acquire fails rather than mark
    /// another one acquired when the title's listing is linked to it in the
    /// meantime.
    pub edition: Option<String>,
    /// Raised when the store asks to slow down in a way the acquire's result
    /// does not say: it refused only the companion PDF or its records of the
    /// title. The default is a signal nobody else reads.
    pub slow_down: StoreSlowDown,
}

/// Says that a store asked for fewer requests during an acquire that went on
/// without what it refused. Clones share one signal, which stays raised.
///
/// The account's recorded cool-down does not say so: one that already ends
/// later is left as it is.
#[derive(Debug, Clone, Default)]
pub struct StoreSlowDown(Arc<AtomicBool>);

impl StoreSlowDown {
    /// Records that the store asked to slow down.
    fn raise(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether the store asked to slow down since the signal was made.
    #[must_use]
    pub fn is_raised(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Turns a cover URL a metadata provider named into an image the acquire can
/// embed, without the acquire itself requesting the URL.
///
/// The daemon implements this with its cover service: a `media_download` plugin
/// downloads the image and the confined media worker re-encodes it, so what
/// reaches the tagger is a JPEG the host produced.
#[async_trait::async_trait]
pub trait CoverImages: Send + Sync {
    /// The full-size JPEG for `url`, or `None` when it cannot be fetched or
    /// is not an image.
    async fn full_cover(&self, url: &str) -> Option<Vec<u8>>;
}

/// The deployed metadata providers an acquire asks for the plain-audio
/// overlay (catalog tags, cover and chapter layout of an enriched ASIN), and
/// what turns the overlay's cover URL into an image.
#[derive(Clone)]
pub struct AcquireMetadata {
    /// Providers asked for the overlay record.
    providers: Arc<dyn MetadataProviders>,
    /// Fetches the record's cover; without one the overlay has no cover.
    covers: Option<Arc<dyn CoverImages>>,
}

impl AcquireMetadata {
    /// Wraps the providers an acquire should ask.
    ///
    /// # Arguments
    ///
    /// * `providers` - Usually the daemon's or CLI's integration registry.
    #[must_use]
    pub fn new(providers: Arc<dyn MetadataProviders>) -> Self {
        Self {
            providers,
            covers: None,
        }
    }

    /// The same providers, with `covers` fetching the overlay's cover.
    #[must_use]
    pub fn with_covers(mut self, covers: Arc<dyn CoverImages>) -> Self {
        self.covers = Some(covers);
        self
    }

    /// The wrapped providers.
    #[must_use]
    pub fn providers(&self) -> &dyn MetadataProviders {
        self.providers.as_ref()
    }
}

impl Default for AcquireMetadata {
    fn default() -> Self {
        Self::new(Arc::new(bookclerk_enrich::NoMetadataProviders))
    }
}

impl std::fmt::Debug for AcquireMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AcquireMetadata(..)")
    }
}

/// Result after a successful acquire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcquireResult {
    /// Primary product id (Audible ASIN, ISBN, …) for this job.
    pub asin: String,
    /// Object-storage key written for the primary audio artifact.
    pub storage_key: String,
    /// All object keys written during this acquire (audio + sidecars).
    #[serde(default)]
    pub written_keys: Vec<String>,
    /// True when an existing file was matched and no download ran.
    pub matched_existing: bool,
    /// True when the audio was taken from the copy a library this install
    /// joined already held, instead of fetched from the store.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_library: bool,
    /// How many times this acquire asked the store for the title, its
    /// companion PDF or its records alone (the clips a taken copy lacks):
    /// 0 for a copy matched in storage or taken from a joined library, 1 for
    /// a store download (even one a better copy from a joined library
    /// replaced afterwards), 2 when that library copy then failed packaging
    /// and the store was asked again. Download pacing
    /// counts each against the account (`bookclerk_library::pacing`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub store_fetches: u32,
    /// Each copy this acquire wrote or found on a destination, and the ones
    /// whose writes failed; recorded as the edition's copies
    /// (`edition_copies`) once the acquire returns. Empty when nothing was
    /// written or checked per destination (an edition already stored
    /// everywhere, or a companion PDF).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<CopyOutcome>,
}

/// Whether a count is zero, so serde leaves [`AcquireResult::store_fetches`]
/// out of a result that never reached the store.
#[allow(clippy::trivially_copy_pass_by_ref)] // serde's `skip_serializing_if` passes a reference
fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// What one destination ended up with of one copy in one acquire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyOutcome {
    /// The destination's id.
    pub destination: DestinationId,
    /// The output copy (`output.copies`, or the main output's); `None` when
    /// the audio is of no known one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<OutputCopy>,
    /// The language the copy was made in, when it is made once per language
    /// (normalized, `en`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Whether the destination now holds the audio.
    pub result: CopyResult,
}

impl CopyOutcome {
    /// The outcome `result` of the copy `label` on `destination`.
    fn new(destination: DestinationId, label: &CopyLabel, result: CopyResult) -> Self {
        Self {
            destination,
            copy: label.copy().cloned(),
            language: label.language().map(ToOwned::to_owned),
            result,
        }
    }

    /// The label the copy is recorded under (`edition_copies`).
    fn label(&self) -> CopyLabel {
        CopyLabel::new(self.copy.clone(), self.language.as_deref())
    }
}

/// Whether a destination holds one copy of an acquire's audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CopyResult {
    /// The destination holds the complete files.
    Stored {
        /// The copy's primary audio key there.
        key: String,
    },
    /// The destination's writes failed; the copy is retried later.
    Failed {
        /// The last write's error.
        error: String,
    },
}

/// Boxes the future `make` builds, building it in a stack frame of its own.
///
/// `Box::pin(call(..))` written inside an async function leaves room for the
/// whole unboxed future in that function's frame in a debug build, for as long
/// as it runs. An acquire nests several of its largest futures, which came to
/// nearly all of a 2 MiB thread stack. Here that room goes when this returns.
#[inline(never)]
fn boxed<F: Future>(make: impl FnOnce() -> F) -> Pin<Box<F>> {
    Box::pin(make())
}

/// Run the acquire pipeline for one book.
///
/// # Arguments
///
/// * `library` - Library store for status updates.
/// * `source` - Content-source plugin used to fetch the title.
/// * `destinations` - Output backends to write packaged audio into.
/// * `req` - Title identity, account, and download options.
///
/// # Returns
///
/// [`AcquireResult`] describing written keys and match status.
///
/// # Errors
///
/// Returns [`AcquireError`] when fetch, package, storage, or library updates fail.
pub async fn acquire_book(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: AcquireRequest,
    source: &dyn ContentSource,
) -> Result<AcquireResult> {
    boxed(|| acquire_book_indexed(library, destinations, req, None, source)).await
}

/// Acquire with an optional pre-built [`StorageIndex`] (avoids re-listing storage
/// when liberating many titles). On success, newly written keys are inserted into
/// the index so later books in the same batch can match them.
///
/// Fetch always goes through [`ContentSource::fetch_title`] (Plain only;
/// Audible decrypts Adrm/CENC inside the plugin before returning).
///
/// Every key the run writes on a destination (audio, chapter or part
/// files, sidecars, the companion PDF) is recorded for the book's edition
/// in the library's `edition_files`, with its role, just before it is
/// written, so a host upload of another edition is never granted it.
///
/// A book whose edition another book has already acquired (the same
/// edition bought on two accounts, say) is marked acquired at that book's
/// key without fetching it again.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn acquire_book_indexed(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    mut req: AcquireRequest,
    index: Option<&mut StorageIndex>,
    source: &dyn ContentSource,
) -> Result<AcquireResult> {
    let placed = placed_destinations(destinations, &req)?;
    let every = destinations;
    let destinations = placed.as_ref().unwrap_or(every);
    let owner = file_owner_of_request(library, &req).await?;
    pin_call_number(&mut req, owner.as_ref());
    if req.edition.is_some() {
        // The caller's edition: refused here before anything is fetched
        // when the listing already sells another.
        title_of_request(library, &req).await?;
    } else {
        req.edition = owner.as_ref().map(|owner| owner.id().to_owned());
    }
    req.library_copies = req.library_copies.for_one_acquire();
    // Every write of this acquire is recorded under one run, so a failed
    // write releases only this run's record and no copy writes at a key
    // another copy wrote, in this run or an earlier one.
    let plan = with_stream_safety_net(destinations, destinations.copy_plan());
    let guarded = plan.iter().map(|(copy, _, _)| copy.clone()).collect();
    let run = match req.record_as.clone() {
        Some(writer) => AcquireRun::guarding_as(writer, guarded),
        None => AcquireRun::guarding(guarded),
    };
    // A fill has nothing but the stored copies to go by, so it also reads the
    // ones on destinations whose filter no longer takes the book. They are in
    // no copy's target set, so nothing is written there.
    let with_sources = match (&owner, req.filling) {
        (Some(owner), Some(_)) => {
            let holders: Vec<String> = library
                .copies_of_editions(&[owner.id().to_owned()])
                .await?
                .into_iter()
                .filter(|copy| copy.state == bookclerk_library::CopyState::Stored)
                .map(|copy| copy.destination)
                .collect();
            Some(destinations.with_sources(every, &holders))
        }
        (_, None) | (None, _) => None,
    };
    let destinations = with_sources.as_ref().unwrap_or(destinations);
    let recorded = recording_destinations(
        library,
        destinations,
        owner.as_ref(),
        &req.source,
        req.library_copies.stored_from(),
        &run,
    );
    let copies: Vec<CopyTarget> = plan
        .into_iter()
        .map(|(copy, targets, when)| {
            let language = crate::record::CopyLanguage::default();
            CopyTarget {
                when,
                destinations: recording_copy_destinations(
                    library,
                    &targets,
                    owner.as_ref(),
                    &req.source,
                    req.library_copies.stored_from(),
                    &copy,
                    &language,
                    &run,
                ),
                copy,
                language,
                only: None,
            }
        })
        .collect();
    // The edition the copies are recorded for (its `FileOwner` id).
    let edition = owner.as_ref().map(FileOwner::id);
    let stored = match edition {
        Some(edition) => StoredCopies::read(library, edition, destinations)
            .await?
            .owing(req.filling),
        None => StoredCopies::untracked(),
    };
    // Each outcome's copies are recorded before the title is marked
    // acquired ([`record_acquired`]).
    boxed(|| acquire_book_recorded(library, &recorded, copies, req, index, source, &stored)).await
}

/// One copy of the book an acquire makes (`output.copies`) and the
/// destinations that receive it, each recording its audio as that copy's
/// ([`AcquireDestinations::copy_plan`]).
struct CopyTarget {
    /// The copy.
    copy: bookclerk_config::OutputCopy,
    /// The destinations that receive it, with options that package it.
    destinations: AcquireDestinations,
    /// When the copy is made.
    when: CopyWhen,
    /// The language its recorded audio is written in while it is made
    /// once per language ([`store_copy_per_language`]).
    language: crate::record::CopyLanguage,
    /// Where this acquire writes it, when it writes only what is owed;
    /// `None` for every destination in the write set
    /// ([`AcquireRequest::write_destinations`]).
    only: Option<Vec<CopyWrite>>,
}

impl CopyTarget {
    /// The destinations this acquire writes the copy to.
    fn written<'a>(
        &'a self,
        req: &'a AcquireRequest,
    ) -> impl Iterator<Item = &'a AcquireDestination> {
        self.destinations
            .items
            .iter()
            .filter(move |dest| match &self.only {
                Some(only) => only.iter().any(|write| write.destination == dest.id),
                None => req
                    .write_destinations
                    .as_deref()
                    .is_none_or(|only| only.is_empty() || only.contains(&dest.id)),
            })
    }

    /// Whether the copy in `language` is settled on `destination`, so this
    /// acquire leaves it as it is there.
    fn is_settled(&self, destination: &DestinationId, language: Option<&str>) -> bool {
        let Some(language) = language else {
            return false;
        };
        self.only.iter().flatten().any(|write| {
            write.destination == *destination
                && write
                    .settled
                    .iter()
                    .any(|settled| settled.eq_ignore_ascii_case(language))
        })
    }

    /// Takes the destinations whose copy is kept per language out of
    /// `written`, for a delivery whose languages are not told apart: the
    /// default stream's audio would only repeat a language they have.
    ///
    /// # Arguments
    ///
    /// * `written` - The destinations the copy is to be written to.
    /// * `unread` - Why the delivery's streams could not be read. A
    ///   destination that waits for a language is then left out too.
    ///   `None` when the delivery has no several languages: a destination
    ///   that has none of them yet gets the copy as it is.
    ///
    /// # Returns
    ///
    /// With `unread`, a failed outcome for each copy those destinations
    /// are owed, so it is retried; else nothing.
    fn leave_out_languages(
        &self,
        written: &mut Vec<DestinationId>,
        unread: Option<&str>,
    ) -> Vec<CopyOutcome> {
        let mut failed = Vec::new();
        for write in self.only.iter().flatten() {
            let waits = write.owed.iter().any(|label| label.language().is_some());
            if write.settled.is_empty() && !(waits && unread.is_some()) {
                continue;
            }
            let before = written.len();
            written.retain(|id| *id != write.destination);
            if let (Some(error), true) = (unread, written.len() < before) {
                failed.extend(write.owed.iter().map(|label| {
                    CopyOutcome::new(
                        write.destination.clone(),
                        label,
                        CopyResult::Failed {
                            error: error.to_owned(),
                        },
                    )
                }));
            }
        }
        failed
    }

    /// A failed outcome of the copy in `language` on each of `written`.
    fn failed(
        &self,
        written: &[DestinationId],
        language: Option<&str>,
        error: &str,
    ) -> Vec<CopyOutcome> {
        let label = CopyLabel::new(Some(self.copy.clone()), language);
        written
            .iter()
            .map(|id| {
                CopyOutcome::new(
                    id.clone(),
                    &label,
                    CopyResult::Failed {
                        error: error.to_owned(),
                    },
                )
            })
            .collect()
    }
}

/// When an acquire makes one of its copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyWhen {
    /// Always: a copy the library asks for (`output.copies`).
    Always,
    /// Only when a delivered audio file carries more than one audio
    /// stream: the `original` copy an acquire keeps as it was delivered
    /// when the library asks for none, because packaging keeps one stream
    /// and the others (other languages, a commentary) would be lost
    /// (`docs/adr/audio-streams.md`).
    SeveralStreams,
}

impl CopyWhen {
    /// True when a copy with this condition is made, given whether a
    /// delivered file has several audio streams.
    fn applies(self, several_streams: bool) -> bool {
        match self {
            Self::Always => true,
            Self::SeveralStreams => several_streams,
        }
    }
}

/// The `original` copy, as delivered.
fn original_copy() -> bookclerk_config::OutputCopy {
    bookclerk_config::OutputCopy {
        format: bookclerk_config::CopyFormat::Original,
        quality: bookclerk_config::CopyQuality::ORIGINAL,
    }
}

/// `plan` with the `original` copy added, to be made only when a delivered
/// file has several audio streams ([`CopyWhen::SeveralStreams`]), unless
/// the plan already keeps an `original` copy or no destination takes one.
fn with_stream_safety_net(
    destinations: &AcquireDestinations,
    plan: Vec<(bookclerk_config::OutputCopy, AcquireDestinations)>,
) -> Vec<(bookclerk_config::OutputCopy, AcquireDestinations, CopyWhen)> {
    let keeps_original = plan
        .iter()
        .any(|(copy, _)| copy.format == bookclerk_config::CopyFormat::Original);
    let mut all: Vec<_> = plan
        .into_iter()
        .map(|(copy, targets)| (copy, targets, CopyWhen::Always))
        .collect();
    if !all.is_empty() && !keeps_original {
        let original = original_copy();
        if let Some(targets) = destinations.added_copy_plan(&original) {
            all.push((original, targets, CopyWhen::SeveralStreams));
        }
    }
    all
}

/// True when any audio file of `fetch` carries more than one audio stream,
/// as the confined tag reader finds them. A file the reader cannot read
/// counts as one stream.
async fn delivered_several_streams(req: &AcquireRequest, fetch: &PlainFetch) -> bool {
    let media = req.library_copies.media();
    let paths = fetch
        .parts
        .iter()
        .map(|part| part.path.as_path())
        .chain(fetch.m4b_path.as_deref());
    for path in paths {
        let Ok(meta) = tokio::fs::metadata(path).await else {
            continue;
        };
        let Ok(record) = media
            .read_tags(meta.len(), &bookclerk_media::FileRange::new(path))
            .await
        else {
            continue;
        };
        if record.streams.len() > 1 {
            tracing::warn!(
                id = %status_key(req),
                streams = record.streams.len(),
                "a delivered file has several audio streams; keeping it as the original copy"
            );
            return true;
        }
    }
    false
}

/// The destinations a fill writes (`req.write_destinations`) that keep
/// the companion PDF, each with the options of the first copy in `copies`
/// that reaches it: the main output's where it takes that, else the extra
/// copy it was filled with.
///
/// # Arguments
///
/// * `copies` - The copy targets of the acquire, main output first.
/// * `req` - The fill's request.
/// * `outcomes` - The outcome of each copy on each destination: one whose
///   audio was not stored gets no PDF either.
///
/// # Returns
///
/// `None` for a request that writes every destination, or when none of
/// the ones it stored keeps the PDF.
fn filled_pdf_destinations(
    copies: &[CopyTarget],
    req: &AcquireRequest,
    outcomes: &[CopyOutcome],
) -> Option<AcquireDestinations> {
    let only = req
        .write_destinations
        .as_deref()
        .filter(|only| !only.is_empty())?;
    let mut items: Vec<AcquireDestination> = Vec::new();
    let mut multi_destination = None;
    for target in copies {
        multi_destination.get_or_insert(target.destinations.multi_destination);
        for dest in &target.destinations.items {
            let stored = outcomes.iter().any(|outcome| {
                outcome.destination == dest.id
                    && outcome.copy.as_ref() == Some(&target.copy)
                    && matches!(outcome.result, CopyResult::Stored { .. })
            });
            if dest.options.download_pdf
                && stored
                && only.contains(&dest.id)
                && items.iter().all(|item| item.id != dest.id)
            {
                items.push(AcquireDestination {
                    id: dest.id.clone(),
                    backend: dest.backend.clone_box(),
                    options: dest.options.clone(),
                    filter: dest.filter.clone(),
                });
            }
        }
    }
    let primary = items.first()?.id.clone();
    Some(AcquireDestinations {
        items,
        primary,
        multi_destination: multi_destination?,
        store: copies.first()?.destinations.store,
    })
}

/// The target set of `req`: the destinations whose filter takes the book
/// when the request carries its [`AcquireRequest::placement`], else `None`
/// (every destination given).
///
/// # Errors
///
/// Returns [`AcquireError::NoDestinationAccepts`] when no destination takes
/// the book.
fn placed_destinations(
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
) -> Result<Option<AcquireDestinations>> {
    req.placement
        .as_ref()
        .map(|facts| destinations.for_book(facts))
        .transpose()
}

/// Names the whole acquire with the call number of the edition `owner`
/// read once at its start, so no later naming step re-reads the edition
/// and, on a failed read, names a file differently from the others.
/// A call number the request already carries (an owner's, for a host) is
/// kept.
fn pin_call_number(req: &mut AcquireRequest, owner: Option<&FileOwner>) {
    if req.call_number.is_some() {
        return;
    }
    match owner {
        Some(FileOwner::Edition(edition)) => {
            req.call_number = bookclerk_library::call_number(edition)
        }
        None => {}
    }
}

/// [`acquire_book_indexed`] against destinations whose writes are recorded
/// for the title ([`recording_destinations`]).
///
/// # Errors
///
/// Returns an error when fetch, package, storage, or library updates fail.
async fn acquire_book_recorded(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    mut copies: Vec<CopyTarget>,
    mut req: AcquireRequest,
    mut index: Option<&mut StorageIndex>,
    source: &dyn ContentSource,
    stored: &StoredCopies,
) -> Result<AcquireResult> {
    req.options = destinations.primary_destination().options.clone();
    // The store's records come back from the one fetch every destination
    // shares: ask for each when any destination stores it. Each destination
    // still writes only what its own options ask for (store_record_sidecars).
    req.options.save_metadata_json = destinations
        .items
        .iter()
        .any(|dest| dest.options.save_metadata_json);
    req.options.download_clips_bookmarks = destinations
        .items
        .iter()
        .any(|dest| dest.options.download_clips_bookmarks);
    // Likewise the companion PDF, which each destination stores only when
    // its own options keep it (store_companion_pdf_sidecars).
    req.options.download_pdf = destinations
        .items
        .iter()
        .any(|dest| dest.options.download_pdf);
    req.destination_keys =
        crate::keys::DestinationKeys::of(destinations.primary_destination().backend.as_ref());
    tracing::info!(
        asin = %req.asin,
        source = %req.source,
        title = %req.title,
        force = req.force,
        output = ?req.options.effective_output(),
        "acquire requested"
    );

    if req.options.wants_split_by_size() {
        return Err(AcquireError::Other(anyhow::anyhow!(
            "output=split_mp3_by_size is not implemented yet (split_mp3_max_mb={}); \
             use split_mp3_by_chapter or single_mp3",
            req.options.split_mp3_max_mb
        )));
    }
    if copies.is_empty() {
        // Some destination takes the book, but every one refuses every
        // copy the library makes.
        return Err(AcquireError::NoDestinationAccepts);
    }

    // The copies the destinations already hold while the pipeline writes only
    // the ones that are owed.
    let mut already_stored: Vec<HeldCopy> = Vec::new();
    // True when the missing destinations are filled from a stored copy,
    // which may not carry the companion PDF a destination wants.
    let mut filled_from_stored = false;
    if !req.force && !req.options.overwrite_existing {
        // An edition some destination in the target set is owed a copy of is
        // checked per copy below instead, so the owed copies are written.
        let acquired_title = if stored.complete() {
            resolve_title(library, &req).await
        } else {
            None
        };
        if let Some(title) = acquired_title {
            // The edition was acquired by this title: its files are this
            // title's own. Another title's copy is checked before it is
            // shared ([`share_acquired_sibling`]).
            if title.status == AcquireStatus::Acquired && title.acquired_here() {
                let primary_key = title.storage_key.clone().unwrap_or_default();
                tracing::info!(
                    asin = %req.asin,
                    key = %primary_key,
                    "skipping download — title already acquired"
                );
                let fetched_pdf =
                    resume_missing_companion_pdf(library, destinations, &req, source).await?;
                return Ok(AcquireResult {
                    asin: req.asin,
                    storage_key: primary_key,
                    written_keys: Vec::new(),
                    matched_existing: true,
                    from_library: false,
                    store_fetches: u32::from(fetched_pdf),
                    copies: Vec::new(),
                });
            }
            let backends: Vec<(&str, &dyn StorageBackend)> = destinations
                .items
                .iter()
                .map(|item| (item.id.as_str(), item.backend.as_ref()))
                .collect();
            if let Some(primary_key) = share_acquired_sibling(library, &backends, &title).await? {
                tracing::info!(
                    asin = %req.asin,
                    key = %primary_key,
                    "skipping download — another book of this edition is already acquired"
                );
                let fetched_pdf =
                    resume_missing_companion_pdf(library, destinations, &req, source).await?;
                return Ok(AcquireResult {
                    asin: req.asin,
                    storage_key: primary_key,
                    written_keys: Vec::new(),
                    matched_existing: true,
                    from_library: false,
                    store_fetches: u32::from(fetched_pdf),
                    copies: Vec::new(),
                });
            }
        }
        // Before accepting media already at the planned name: a file there
        // may be another edition's (two editions whose short ids collide),
        // and adopting it would point this edition at that recording.
        check_edition_paths(library, destinations, &req).await?;
        // Boxed: the plan's future is large, and inlining it here overflowed
        // a test thread's stack in Windows debug builds.
        match boxed(|| {
            plan_existing_destinations(
                library,
                destinations,
                &copies,
                &req,
                index.as_deref(),
                stored,
                source.answers_store_records(),
            )
        })
        .await?
        {
            ExistingPlan::Skip {
                primary_key,
                present,
            } => {
                tracing::info!(
                    asin = %req.asin,
                    key = %primary_key,
                    "skipping download — matched existing acquired media"
                );
                let outcomes = stored_outcomes(&present);
                record_acquired(
                    library,
                    &req,
                    stored,
                    &copies,
                    &primary_key,
                    &outcomes,
                    false,
                )
                .await?;
                let fetched_pdf =
                    resume_missing_companion_pdf(library, destinations, &req, source).await?;
                return Ok(AcquireResult {
                    asin: req.asin,
                    storage_key: primary_key,
                    written_keys: Vec::new(),
                    matched_existing: true,
                    from_library: false,
                    store_fetches: u32::from(fetched_pdf),
                    copies: outcomes,
                });
            }
            ExistingPlan::SyncMissing {
                primary_key,
                source: held,
                missing,
                present,
            } => {
                tracing::info!(
                    asin = %req.asin,
                    from = ?held.destination,
                    missing = missing.len(),
                    "syncing existing media to missing destinations (no store fetch)"
                );
                // The same bytes leave out the same of the store's timeline,
                // and came from the same branch.
                let origin = library
                    .file_origin(held.destination.as_str(), &held.key)
                    .await?;
                req.library_copies.stored_from().set_recorded(origin);
                let synced = sync_missing_destinations(
                    destinations,
                    &copies,
                    &held,
                    &missing,
                    &req.files_dir.join("stage-journal"),
                )
                .await?;
                let mut written: Vec<String> = synced
                    .iter()
                    .filter_map(|outcome| match &outcome.result {
                        CopyResult::Stored { key } => Some(key.clone()),
                        CopyResult::Failed { .. } => None,
                    })
                    .collect();
                let owed = OwedRecords {
                    copies: synced.clone(),
                    catalog_record: true,
                };
                let mut outcomes = stored_outcomes(&present);
                outcomes.extend(synced);
                if let Some(idx) = index.as_mut() {
                    for key in &written {
                        idx.insert_key(key.clone());
                    }
                }
                record_acquired(
                    library,
                    &req,
                    stored,
                    &copies,
                    &primary_key,
                    &outcomes,
                    false,
                )
                .await?;
                let records = records_after_copies(library, &copies, &req, source, &owed).await;
                let asked = records.is_some();
                let records = records.unwrap_or_default();
                let slowed = records.slowed;
                for key in records.written {
                    if let Some(idx) = index.as_mut() {
                        idx.insert_key(key.clone());
                    }
                    written.push(key);
                }
                let fetched_pdf =
                    companion_pdf_after_copies(library, destinations, &req, source, slowed).await?;
                return Ok(AcquireResult {
                    asin: req.asin,
                    storage_key: primary_key,
                    written_keys: written,
                    matched_existing: true,
                    from_library: false,
                    store_fetches: u32::from(fetched_pdf) + u32::from(asked),
                    copies: outcomes,
                });
            }
            ExistingPlan::Fetch {
                writes: Some(writes),
                present,
            } => {
                tracing::info!(
                    asin = %req.asin,
                    destinations = ?written_destinations(&writes),
                    "re-fetching for the missing copies only"
                );
                write_only(&mut copies, &mut req, writes);
                already_stored = present;
            }
            ExistingPlan::FillFromStored {
                writes,
                present,
                primary_key,
                wants,
            } => {
                tracing::info!(
                    asin = %req.asin,
                    destinations = ?written_destinations(&writes),
                    "making the missing copies from a stored one"
                );
                if let Some(owner) = file_owner_of_request(library, &req).await? {
                    let holders = present
                        .iter()
                        .filter(|held| held.main)
                        .filter_map(|held| {
                            let dest = destinations.destination(&held.destination)?;
                            Some(crate::own_copies::Holder {
                                id: held.destination.as_str().to_owned(),
                                backend: dest.backend.clone_box(),
                            })
                        })
                        .collect();
                    let own = crate::own_copies::OwnCopies::new(
                        library.clone(),
                        owner.id().to_owned(),
                        primary_key,
                        holders,
                    )
                    .wanting(wants);
                    let own = match destinations.store {
                        StoreAccess::Open => own,
                        StoreAccess::NotThisRun | StoreAccess::Ended => own.or_what_there_is(),
                    };
                    req.library_copies = req.library_copies.own_first(Arc::new(own));
                }
                write_only(&mut copies, &mut req, writes);
                already_stored = present;
                filled_from_stored = true;
            }
            ExistingPlan::Fetch {
                writes: None,
                present: _,
            } => {
                // Full acquire into every destination (refetch_all, or nothing present).
            }
        }
    }

    let copies = copies.as_slice();

    // A destination still owed a safety-net copy, or a language of one made
    // per language, gets it only from the store's delivery: a library's or
    // this node's stored copy may keep fewer streams, and would settle the
    // destination without it. Once the store ended the account's access
    // there is no other delivery to wait for.
    if destinations.store != StoreAccess::Ended
        && stored.needs_the_store(copies, &req, stored.languages_vary(library).await?)
    {
        req.library_copies = req.library_copies.store_only();
    }

    if req.force || req.options.overwrite_existing {
        // The existing-media path above has already checked.
        check_edition_paths(library, destinations, &req).await?;
    }

    record_status(library, &req, AcquireStatus::Queued, None, None).await?;

    // Boxed for the same reason as the plan above: the pipeline's future is
    // the largest this function awaits.
    let result = match boxed(|| run_pipeline(library, copies, &req, source))
        .await
        .and_then(|(result, owed)| {
            // A delivery with nothing of what is owed leaves the title at a
            // copy it has; with none, nothing holds it.
            if result.storage_key.is_empty() && already_stored.is_empty() {
                return Err(AcquireError::NoDestinationAccepts);
            }
            Ok((result, owed))
        }) {
        Ok((mut result, owed)) => {
            // The title is recorded at the main output's copy: the one on
            // the primary destination, the one just written, or one stored
            // elsewhere. While no destination holds it, the title stays at
            // the copy it was recorded at, when that is still there.
            let main = copies.first().map(|target| &target.copy);
            let main_written = result.copies.iter().any(|outcome| {
                outcome.copy.as_ref() == main && matches!(outcome.result, CopyResult::Stored { .. })
            });
            let on_primary = already_stored
                .iter()
                .find(|held| held.main && held.destination == destinations.primary)
                .map(|held| held.key.clone());
            if let Some(key) = on_primary {
                result.storage_key = key;
            } else if !main_written {
                if let Some(key) = (!already_stored.is_empty())
                    .then(|| stored.title_key(&already_stored, &destinations.primary))
                    .flatten()
                {
                    result.storage_key = key;
                }
            }
            result.copies.extend(stored_outcomes(&already_stored));
            if let Some(idx) = index.as_mut() {
                idx.insert_key(result.storage_key.clone());
                for key in &result.written_keys {
                    idx.insert_key(key.clone());
                }
            }
            cleaned_up_on_error(
                library,
                &req,
                record_acquired(
                    library,
                    &req,
                    stored,
                    copies,
                    &result.storage_key,
                    &result.copies,
                    true,
                )
                .await,
            )
            .await?;
            // The title is recorded: what follows can no longer cost it.
            let mut slowed = false;
            if let Some(records) = records_after_copies(library, copies, &req, source, &owed).await
            {
                result.store_fetches = result.store_fetches.saturating_add(1);
                slowed = records.slowed;
                for key in records.written {
                    if let Some(idx) = index.as_mut() {
                        idx.insert_key(key.clone());
                    }
                    result.written_keys.push(key);
                }
            }
            // A stored copy without the companion PDF brings none: it is
            // fetched on its own, as for a title matched in storage.
            // The PDF goes to the filled destinations that keep one, each
            // named by the copy it took, so an extra copy's PDF lands in
            // that copy's folder.
            let pdf_destinations = filled_from_stored
                .then(|| filled_pdf_destinations(copies, &req, &result.copies))
                .flatten();
            if let Some(pdf) = pdf_destinations.as_ref() {
                let pdf_req = request_for_destination(&req, pdf.primary_destination());
                if companion_pdf_after_copies(library, pdf, &pdf_req, source, slowed).await? {
                    result.store_fetches = result.store_fetches.saturating_add(1);
                }
            }
            Ok(result)
        }
        // A fetch of only the owed copies failed while others are stored:
        // the title stays acquired at their key, and the failure counts as
        // an attempt on each copy it was to write.
        // A store that asked to slow down is answered as the failure it is,
        // so the job pauses the account; the title stays acquired.
        Err(err) if !already_stored.is_empty() => {
            let primary_key = stored
                .title_key(&already_stored, &destinations.primary)
                .unwrap_or_default();
            let rate_limited = matches!(
                err,
                AcquireError::Source(bookclerk_source::SourceError::RateLimited(_))
            );
            let error = err.to_string();
            let mut outcomes = stored_outcomes(&already_stored);
            for write in copies.iter().filter_map(|t| t.only.as_ref()).flatten() {
                outcomes.extend(write.owed.iter().map(|label| {
                    CopyOutcome::new(
                        write.destination.clone(),
                        label,
                        CopyResult::Failed {
                            error: error.clone(),
                        },
                    )
                }));
            }
            // As in `record_acquired`, the copies go first; a rate limit
            // records none, since the attempt is answered as a failure.
            if !rate_limited {
                cleaned_up_on_error(
                    library,
                    &req,
                    record_outcomes(library, &req, stored, copies, &outcomes, false).await,
                )
                .await?;
            }
            cleaned_up_on_error(
                library,
                &req,
                record_status(
                    library,
                    &req,
                    AcquireStatus::Acquired,
                    Some(&primary_key),
                    None,
                )
                .await
                .map_err(Into::into),
            )
            .await?;
            if rate_limited {
                return Err(err);
            }
            tracing::warn!(
                asin = %req.asin,
                %error,
                "making the missing copies failed; they are retried in the background"
            );
            Ok(AcquireResult {
                asin: req.asin.clone(),
                storage_key: primary_key,
                written_keys: Vec::new(),
                matched_existing: true,
                from_library: false,
                // The failed fetch counts once against the account's pace,
                // as a failed acquire does.
                store_fetches: 1,
                copies: outcomes,
            })
        }
        Err(err) => {
            let message = err.to_string();
            let _ = record_status(library, &req, AcquireStatus::Error, None, Some(&message)).await;
            Err(err)
        }
    };
    let work_dir = req.cache_dir.join("acquire").join(status_key(&req));
    cleanup_work_dir(library, req.job_id.as_deref(), &work_dir).await;
    if result.is_ok() {
        // The title is stored: nothing is left to resume. A failed attempt
        // keeps the folder for the next one.
        remove_resume_dir(&resume_dir_for(&req)).await;
    }
    release_resume_dir(library, &req).await;
    result
}

/// Drops the reservation of the title's resume folder at the end of an
/// attempt. A folder kept for a retry counts at its size on disk until
/// then.
async fn release_resume_dir(library: &LibraryStore, req: &AcquireRequest) {
    if let Some(job_id) = req.job_id.as_deref() {
        release_scratch(library, job_id, &resume_dir_for(req)).await;
    }
}

/// Passes `result` through, first cleaning up the attempt's scratch folder
/// ([`cleanup_work_dir`]) when it is an error, so a failed final write
/// returns through the same cleanup as any other failure. The resume
/// folder is kept for the next attempt.
async fn cleaned_up_on_error<T>(
    library: &LibraryStore,
    req: &AcquireRequest,
    result: Result<T>,
) -> Result<T> {
    if result.is_err() {
        let work_dir = req.cache_dir.join("acquire").join(status_key(req));
        cleanup_work_dir(library, req.job_id.as_deref(), &work_dir).await;
        release_resume_dir(library, req).await;
    }
    result
}

/// Folder under the download cache holding one resume folder per title
/// ([`FetchOptions::resume_dir`]).
pub(crate) const RESUME_ROOT: &str = "acquire-resume";

/// How long a title's resume folder is kept when no attempt touches it.
const RESUME_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// The folder where `req`'s fetched files are kept between attempts.
///
/// One folder per job and title: a job's retries, also after a restart,
/// resume what its earlier attempts drained, and two running acquires of
/// one title (another job, another payload) never share, so neither removes
/// or rewrites the other's files. Once its job has ended, the next acquire
/// of the title's audio takes the folder over ([`resume::take_over_ended_downloads`]).
fn resume_dir_for(req: &AcquireRequest) -> PathBuf {
    resume_dir_of(&req.cache_dir, status_key(req), req.job_id.as_deref())
}

/// The resume folder of the title with scratch key `key` ([`status_key`])
/// under `cache_dir`, for the job `job_id` if any ([`resume_dir_for`]).
fn resume_dir_of(cache_dir: &Path, key: &str, job_id: Option<&str>) -> PathBuf {
    let name = match job_id.filter(|id| !id.is_empty()) {
        Some(job) => format!("{key}-{job}"),
        None => key.to_string(),
    };
    cache_dir.join(RESUME_ROOT).join(name)
}

/// Whether `path` is a title's resume folder, kept between two attempts at
/// it, going by where it lies.
#[must_use]
pub fn is_resume_dir(path: &Path) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .is_some_and(|parent| parent == RESUME_ROOT)
}

/// The scratch folder an acquire of the account holding `holding_id` works
/// in, under the download cache `cache_dir`.
#[must_use]
pub fn acquire_work_dir(cache_dir: &Path, holding_id: &str) -> PathBuf {
    cache_dir.join("acquire").join(holding_id)
}

/// Removes everything an acquire of the account holding `holding_id` left
/// in scratch, with its reservations: for a caller that ended the acquire
/// itself (a deadline), so none of its own cleanup ran.
///
/// # Arguments
///
/// * `library` - Holds the reservations.
/// * `cache_dir` - The download cache root.
/// * `holding_id` - The holding the acquire was for.
/// * `job_id` - [`AcquireRequest::job_id`] of the acquire.
pub async fn clear_acquire_scratch(
    library: &LibraryStore,
    cache_dir: &Path,
    holding_id: &str,
    job_id: Option<&str>,
) {
    let work_dir = acquire_work_dir(cache_dir, holding_id);
    cleanup_work_dir(library, job_id, &work_dir).await;
    let resume_dir = resume_dir_of(cache_dir, holding_id, job_id);
    remove_resume_dir(&resume_dir).await;
    if let Some(job_id) = job_id {
        release_scratch(library, job_id, &resume_dir).await;
    }
}

/// Removes a title's resume folder; a missing folder is fine.
async fn remove_resume_dir(dir: &Path) {
    match tokio::fs::remove_dir_all(dir).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(path = %dir.display(), error = %err, "failed to remove a fetch resume folder");
        }
    }
}

/// When anything in a resume folder last changed: the newest modification
/// time of the folder and the files in it.
///
/// Writes into a file a drain is still filling update only that file's
/// time, so the files count too: a single file that takes longer than
/// [`RESUME_MAX_AGE`] to drain keeps its folder fresh.
async fn resume_dir_touched(dir: &Path) -> Option<std::time::SystemTime> {
    let mut newest = tokio::fs::metadata(dir).await.ok()?.modified().ok()?;
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return Some(newest);
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if let Ok(at) = entry.metadata().await.and_then(|meta| meta.modified()) {
            newest = newest.max(at);
        }
    }
    Some(newest)
}

/// Removes the resume folders under `root` that no attempt has touched for
/// `max_age`, except `keep`, so an acquire that never comes back does not
/// hold scratch for good.
///
/// A folder is as old as its newest change ([`resume_dir_touched`]): every
/// attempt rewrites its manifest, and a drain in progress keeps writing
/// its current file.
async fn prune_stale_resume_dirs(root: &Path, keep: &Path, max_age: Duration) {
    let Ok(mut entries) = tokio::fs::read_dir(root).await else {
        return;
    };
    let now = std::time::SystemTime::now();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let stale = resume_dir_touched(&path)
            .await
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > max_age);
        if stale {
            remove_resume_dir(&path).await;
        }
    }
}

/// The request's key for logs and scratch paths: its account holding when
/// known, otherwise the store product id.
fn status_key(req: &AcquireRequest) -> &str {
    req.holding_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .unwrap_or(&req.asin)
}

/// The library title `req` acquires, read again: its holding's when known,
/// otherwise the one its product id names.
///
/// # Errors
///
/// Returns [`bookclerk_library::LibraryError::NotFound`] when the title is
/// gone, [`bookclerk_library::LibraryError::Conflict`] when its listing
/// now sells another edition than the one being acquired
/// ([`AcquireRequest::edition`]), whose state this acquire's files say
/// nothing about, or the library's error when the read fails.
async fn title_of_request(
    library: &LibraryStore,
    req: &AcquireRequest,
) -> bookclerk_library::Result<bookclerk_library::AcquireTitle> {
    let title = match req.holding_id.as_deref().filter(|id| !id.is_empty()) {
        Some(holding) => library.title_of_holding(holding).await?,
        None => library.held_title(&req.asin, &req.account_id).await?,
    }
    .ok_or_else(|| {
        bookclerk_library::LibraryError::not_found(
            bookclerk_library::EntityKind::Book,
            status_key(req),
        )
    })?;
    match req.edition.as_deref() {
        Some(edition) if edition != title.edition_id => {
            Err(bookclerk_library::LibraryError::Conflict(format!(
                "the title's listing was linked to another edition while it was acquired \
                 (`{}`, no longer `{edition}`)",
                title.edition_id
            )))
        }
        _ => Ok(title),
    }
}

/// Records `req`'s acquire state on the edition being acquired, as the
/// title [`title_of_request`] reads. A request that is
/// [`AcquireRequest::filling`] destinations records no other state than
/// acquired.
///
/// # Errors
///
/// Returns the library's error when the write fails, the title is gone or
/// its listing sells another edition now.
async fn record_status(
    library: &LibraryStore,
    req: &AcquireRequest,
    status: AcquireStatus,
    storage_key: Option<&str>,
    error_message: Option<&str>,
) -> bookclerk_library::Result<()> {
    if req.filling.is_some() && status != AcquireStatus::Acquired {
        return Ok(());
    }
    let title = title_of_request(library, req).await?;
    library
        .write_title_acquire_status(&title, status, storage_key, error_message)
        .await
}

/// Records `req`'s companion PDF state, keyed as [`record_status`] keys
/// the audio state.
///
/// # Errors
///
/// Returns the library's error when the write fails or the title is gone.
async fn record_pdf_status(
    library: &LibraryStore,
    req: &AcquireRequest,
    status: AcquireStatus,
    pdf_storage_key: Option<&str>,
) -> bookclerk_library::Result<()> {
    let title = title_of_request(library, req).await?;
    library
        .write_pdf_status(
            &title.edition_id,
            &title.holding_id,
            status,
            pdf_storage_key,
        )
        .await
}

/// Initial scratch reservation held until the real directory size is known.
const INITIAL_TEMP_RESERVE_BYTES: u64 = 256 * 1024 * 1024;

/// Enforces the job temp quota, creates `work_dir`, and reserves it on the job.
///
/// Resume folders no attempt has touched for [`RESUME_MAX_AGE`] are removed
/// first, and those of ended jobs when scratch is short
/// ([`resume::free_ended_downloads`]), so abandoned downloads cannot hold
/// the quota and refuse every later acquire. This acquire's own resume
/// folder does not count here: its fetch takes those bytes back
/// ([`fetch_title_enforcing_quota`]), so a retry that holds the whole quota
/// can still continue.
async fn prepare_work_dir(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
) -> Result<()> {
    let resume_dir = resume_dir_for(req);
    prune_stale_resume_dirs(
        &req.cache_dir.join(RESUME_ROOT),
        &resume_dir,
        RESUME_MAX_AGE,
    )
    .await;
    resume::free_ended_downloads(library, req, work_dir).await?;
    let quota = req.temp_quota_bytes.unwrap_or(u64::MAX);
    if let Some(job_id) = req.job_id.as_deref() {
        // Left by an attempt that ended without cleaning up: the folder
        // counts at its size on disk until the fetch reserves it again.
        release_scratch(library, job_id, &resume_dir).await;
    }
    let own = if quota == u64::MAX {
        0
    } else {
        dir_size(&resume_dir).await
    };
    let remaining = remaining_temp_budget(library, req, work_dir).await?;
    // The title's own resume folder is left out of the used total before
    // the remainder is taken, so a retry may replace its own bytes even at
    // the quota, never more.
    let headroom = remaining_temp_budget_beside(library, req, work_dir, own).await?;
    if headroom == 0 {
        return Err(AcquireError::Other(anyhow::anyhow!(
            "acquire scratch quota exceeded (0 bytes remaining)"
        )));
    }
    if let Some(job_id) = req.job_id.as_deref() {
        // A branch's offered copy comes with its room already reserved.
        let had = reserved_for(library, job_id, work_dir).await?;
        let reserve = INITIAL_TEMP_RESERVE_BYTES.min(remaining).max(had);
        library
            .reserve_job_temp_path(job_id, &work_dir.to_string_lossy(), reserve, quota)
            .await?;
        tokio::fs::create_dir_all(work_dir).await?;
        return Ok(());
    }
    if quota != u64::MAX {
        let used = scratch_usage(&req.cache_dir).await.saturating_sub(own);
        if used >= quota {
            return Err(AcquireError::Other(anyhow::anyhow!(
                "acquire scratch quota exceeded ({used} >= {quota} bytes)"
            )));
        }
    }
    tokio::fs::create_dir_all(work_dir).await?;
    Ok(())
}

/// Bytes reserved for the folder `path` of `job_id`; 0 without a
/// reservation.
///
/// # Errors
///
/// Returns the library's error when the reservations cannot be read.
async fn reserved_for(library: &LibraryStore, job_id: &str, path: &Path) -> Result<u64> {
    let named = path.to_string_lossy();
    Ok(library
        .list_job_temp_paths(job_id)
        .await?
        .into_iter()
        .find(|row| row.path == named)
        .map_or(0, |row| row.reserved_bytes))
}

/// The share of the scratch quota that `dir`, a folder of `req`'s acquire,
/// takes as it grows; `None` for an acquire without a quota.
fn scratch_lease(library: &LibraryStore, req: &AcquireRequest, dir: &Path) -> Option<ScratchLease> {
    req.temp_quota_bytes
        .map(|quota| ScratchLease::new(library, &req.cache_dir, req.job_id.as_deref(), dir, quota))
}

/// The error of an acquire that found no scratch room for `what`; it keeps
/// `denied`, for a caller that asks why ([`AcquireError::scratch_denied`]).
fn scratch_error(what: &str, denied: &ScratchDenied) -> AcquireError {
    AcquireError::Other(anyhow::Error::new(denied.clone()).context(format!("{what}: {denied}")))
}

/// Sets the work directory's reservation to its size on disk, or fails when
/// that is over the quota.
async fn enforce_work_dir_quota(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
) -> Result<()> {
    let Some(lease) = scratch_lease(library, req, work_dir) else {
        return Ok(());
    };
    lease
        .reserve(dir_size(work_dir).await)
        .await
        .map_err(|denied| scratch_error("the acquire's work directory", &denied))
}

/// Best-effort size of `{cache}/acquire`, `{cache}/acquire-pdf` and the
/// fetch resume folders (`{cache}/acquire-resume`).
pub(crate) async fn scratch_usage(cache_dir: &Path) -> u64 {
    let mut total = 0u64;
    for name in ["acquire", "acquire-pdf", RESUME_ROOT] {
        total = total.saturating_add(dir_size(&cache_dir.join(name)).await);
    }
    total
}

/// Recursive directory size; missing paths count as zero, and resume
/// manifests ([`bookclerk_source::RESUME_MANIFEST`]) are left out.
pub(crate) async fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(mut rd) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = rd.next_entry().await {
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if !entry
                .file_name()
                .to_string_lossy()
                .starts_with(bookclerk_source::RESUME_MANIFEST)
            {
                // A resume folder's manifest is left out, as the fetch
                // drain's budget leaves it out, so both count the same bytes.
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Bytes still allowed for `work_dir` under the job or cache-wide quota.
///
/// The work directory's own bytes are left out of the used total on both
/// paths (its reservation on a job, its size on disk without one), because
/// every caller compares the remainder with `dir_size(work_dir)`: counting
/// them in both places would fail a work directory over half the quota.
/// Fetch resume folders count as used on both paths (at their size on disk
/// while no job reserves them): they hold a fetch's input until packaging is
/// done.
async fn remaining_temp_budget(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
) -> Result<u64> {
    remaining_temp_budget_beside(library, req, work_dir, 0).await
}

/// [`remaining_temp_budget`] with `own` more bytes left out of the used
/// total: the title's own resume folder, which its fetch may replace. The
/// bytes are left out before the remainder is taken, so the result is the
/// quota less what everything else uses, never more.
///
/// # Arguments
///
/// * `library` - Store holding job reservations.
/// * `req` - The acquire.
/// * `work_dir` - The acquire's work directory.
/// * `own` - Bytes of the title's own resume folder, counted in the used
///   total on disk.
///
/// # Errors
///
/// Returns a store error reading reservations.
async fn remaining_temp_budget_beside(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
    own: u64,
) -> Result<u64> {
    let Some(quota) = req.temp_quota_bytes else {
        return Ok(u64::MAX);
    };
    if let Some(job_id) = req.job_id.as_deref() {
        let others = used_beside(library, &req.cache_dir, job_id, work_dir)
            .await?
            .others()
            .saturating_sub(own);
        return Ok(quota.saturating_sub(others));
    }
    let used = scratch_usage(&req.cache_dir).await;
    let this = if counted_in_scratch(&req.cache_dir, work_dir) {
        dir_size(work_dir).await
    } else {
        0
    };
    Ok(quota.saturating_sub(used.saturating_sub(this).saturating_sub(own)))
}

/// Bytes a new file written into `work_dir` may take: the remaining budget
/// less what the work directory already holds.
///
/// [`remaining_temp_budget`] leaves the work directory out of the used total
/// because its callers measure the whole directory; a single new download
/// (a companion PDF, a library's copy) is measured alone, so it is capped
/// at what is left beside the files already there. `work_dir` may be a
/// folder inside the acquire's own ([`reserved_folder`]).
async fn remaining_for_new_file(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
) -> Result<u64> {
    let work_dir = &reserved_folder(req, work_dir);
    let budget = remaining_temp_budget(library, req, work_dir).await?;
    if budget == u64::MAX {
        return Ok(budget);
    }
    Ok(budget.saturating_sub(dir_size(work_dir).await))
}

/// The folder whose scratch reservation covers `dir`: the acquire's work
/// directory for a folder inside it (a further copy's, a library's copy),
/// which has no reservation of its own, and `dir` itself otherwise.
fn reserved_folder(req: &AcquireRequest, dir: &Path) -> PathBuf {
    let root = acquire_work_dir(&req.cache_dir, status_key(req));
    if dir.starts_with(&root) {
        root
    } else {
        dir.to_path_buf()
    }
}

/// Whether `work_dir` lies under a directory [`scratch_usage`] counts.
pub(crate) fn counted_in_scratch(cache_dir: &Path, work_dir: &Path) -> bool {
    ["acquire", "acquire-pdf", RESUME_ROOT]
        .iter()
        .any(|name| work_dir.starts_with(cache_dir.join(name)))
}

/// Fetches a title while a watchdog cancels the source if the cache exceeds
/// quota or the acquire is cancelled ([`AcquireRequest::cancel`]).
///
/// The source gets a share of the scratch quota ([`ScratchLease`]), a cancel
/// flag and the title's resume folder ([`FetchOptions`]): a plugin host
/// drains the guest's streamed files into that folder, reserving the bytes
/// before they land and stopping on the flag itself, and keeps them there
/// for a retry. What an earlier attempt left there counts as the fetch's.
/// Every byte is reserved in the ledger all acquires share, so fetches that
/// run at the same time cannot pass the quota together. The watchdog here
/// covers a source that writes into `work_dir`.
///
/// Once the fetch is done the folder's reservation becomes its size; it
/// lasts until the acquire ends.
///
/// A store that sent the audio but refused the companion PDF for asking too
/// often pauses the account here ([`pause_account`]).
///
/// # Errors
///
/// Returns the source's error, or [`AcquireError::Other`] when the scratch
/// quota is exceeded or the acquire is cancelled.
async fn fetch_title_enforcing_quota(
    library: &LibraryStore,
    req: &AcquireRequest,
    source: &dyn ContentSource,
    work_dir: &Path,
) -> Result<PlainFetch> {
    let resume_dir = resume_dir_for(req);
    prune_stale_resume_dirs(
        &req.cache_dir.join(RESUME_ROOT),
        &resume_dir,
        RESUME_MAX_AGE,
    )
    .await;
    // The fetch's share covers its own resume folder (what it holds and
    // what the drain adds; a file the guest starts over gives its bytes
    // back), so a retry with no other headroom can restart a file without
    // ever passing the quota.
    let own = if req.temp_quota_bytes.is_some() {
        dir_size(&resume_dir).await
    } else {
        0
    };
    let remaining = remaining_temp_budget_beside(library, req, work_dir, own).await?;
    if remaining == 0 {
        return Err(AcquireError::Other(anyhow::anyhow!(
            "acquire scratch quota exceeded (0 bytes remaining)"
        )));
    }
    let work = scratch_lease(library, req, work_dir);
    let drained = scratch_lease(library, req, &resume_dir);
    if let Some(work) = &work {
        // The download goes to the resume folder: give back the room held
        // for the work directory until now.
        work.settle().await;
    }
    if let Some(drained) = &drained {
        // What an earlier attempt left is on disk already: reserved at its
        // size, nothing ahead, whether or not anything more fits.
        drained.settle().await;
    }
    let cancelled = || {
        req.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
    };
    if cancelled() {
        return Err(AcquireError::Other(anyhow::anyhow!(
            "the acquire was cancelled"
        )));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let watched = work.is_some() || req.cancel.is_some();
    let opts = FetchOptions {
        download: req.options.clone(),
        cache_dir: work_dir.to_path_buf(),
        files_dir: req.files_dir.clone(),
        budget: drained
            .clone()
            .map(|lease| Arc::new(lease) as Arc<dyn ScratchBudget>),
        cancel: watched.then(|| cancel.clone()),
        resume_dir: Some(resume_dir),
    };
    let scope = bookclerk_source::source_scope(library, source);
    let fetch_fut = source.fetch_title(&scope, &req.account_id, &req.asin, &opts);
    let watchdog = async {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if cancelled() {
                return AcquireError::Other(anyhow::anyhow!(
                    "the acquire was cancelled during the fetch"
                ));
            }
            if let Err(err) = cover_work_dir(work.as_ref(), work_dir, "the fetch").await {
                return err;
            }
        }
    };
    let fetched = tokio::select! {
        result = fetch_fut => result.map_err(AcquireError::from),
        err = watchdog, if watched => Err(err),
    };
    let fetched = match fetched {
        Ok(_) if cancelled() => Err(AcquireError::Other(anyhow::anyhow!(
            "the acquire was cancelled during the fetch"
        ))),
        Ok(fetch) => cover_work_dir(work.as_ref(), work_dir, "the fetch")
            .await
            .map(|()| fetch),
        Err(err) => Err(err),
    };
    match (&drained, &fetched) {
        (Some(drained), Ok(_)) => drained.settle().await,
        (Some(drained), Err(_)) => {
            // A drain that is still stopping gets no more room, and what
            // stays for a retry counts at its size on disk.
            cancel.store(true, Ordering::SeqCst);
            drained.close().await;
        }
        (None, Ok(_)) => {}
        (None, Err(_)) => cancel.store(true, Ordering::SeqCst),
    }
    if let Ok(PlainFetch {
        companion_pdf: Some(FetchedPdf::RateLimited(wait)),
        ..
    }) = &fetched
    {
        pause_account(library, req, source, *wait).await;
    }
    fetched
}

/// Records the store's cool-down for the request's account, when the store
/// refused only the companion PDF, or its records of the title, for asking
/// too often.
///
/// The audio is kept, so the acquire goes on and may end
/// in success: the job then sees no `RateLimited` to act on, and the next
/// download on the account must still wait. A cool-down that cannot be
/// written is logged; it never costs the audio.
async fn pause_account(
    library: &LibraryStore,
    req: &AcquireRequest,
    source: &dyn ContentSource,
    wait: Option<Duration>,
) {
    req.slow_down.raise();
    let until =
        bookclerk_library::pacing::cooldown_end(&source.acquire_pace(), wait, chrono::Utc::now());
    match library
        .extend_account_cooldown(source.plugin_key(), &req.account_id, until)
        .await
    {
        Ok(()) => tracing::warn!(
            id = %status_key(req),
            account = %req.account_id,
            %until,
            "the store asked to slow down; downloads on this account pause"
        ),
        Err(err) => tracing::warn!(
            id = %status_key(req),
            account = %req.account_id,
            error = %err,
            "the store's cool-down could not be recorded"
        ),
    }
}

/// Reserves what the work directory holds now, for the step `what`.
///
/// # Errors
///
/// Returns [`AcquireError::Other`] when it does not fit the scratch quota.
async fn cover_work_dir(work: Option<&ScratchLease>, work_dir: &Path, what: &str) -> Result<()> {
    let Some(work) = work else {
        return Ok(());
    };
    work.cover(dir_size(work_dir).await)
        .await
        .map_err(|denied| scratch_error(what, &denied))
}

/// Runs a temp-producing stage and fails if `work_dir` outgrows the scratch
/// quota.
///
/// A 50 ms watchdog reserves what the directory grew by and cancels the
/// stage when nothing is left. A post-check catches a single write that
/// overshoots the quota before the next poll.
///
/// A stage runs with no room left: a fetch that filled the quota exactly
/// holds its files in the resume folder, and a stage that stores them
/// without writing scratch (an Original copy) fits. Any byte it writes into
/// `work_dir` then fails the stage, unless dropping the fetched companion
/// PDF (`pdf`) makes the room: the book goes before its PDF.
async fn run_stage_enforcing_quota<T, F>(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
    pdf: Option<&FetchedPdf>,
    fut: F,
) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    let Some(work) = scratch_lease(library, req, work_dir) else {
        return fut.await;
    };
    let watchdog = async {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Err(err) = cover_before_pdf(library, req, &work, work_dir, pdf).await {
                return err;
            }
        }
    };
    let result = tokio::select! {
        result = fut => result,
        err = watchdog => Err(err),
    };
    cover_before_pdf(library, req, &work, work_dir, pdf).await?;
    result
}

/// Reserves what the work directory holds while a stage packages the audio.
/// When that does not fit, the fetched companion PDF still in scratch is
/// removed and the reservation tried once more: the PDF is then recorded as
/// failed ([`fetched_pdf_file`]) and asked for again with the next acquire.
///
/// # Errors
///
/// Returns [`AcquireError::Other`] when it does not fit the scratch quota
/// without the PDF either.
async fn cover_before_pdf(
    library: &LibraryStore,
    req: &AcquireRequest,
    work: &ScratchLease,
    work_dir: &Path,
    pdf: Option<&FetchedPdf>,
) -> Result<()> {
    let denied = match cover_work_dir(Some(work), work_dir, "packaging").await {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    let Some(FetchedPdf::File(path)) = pdf else {
        return Err(denied);
    };
    let full = matches!(denied.scratch_denied(), Some(ScratchDenied::Full { .. }));
    if !full || tokio::fs::remove_file(path).await.is_err() {
        return Err(denied);
    }
    tracing::warn!(
        id = %status_key(req),
        "scratch is short; dropping the companion PDF to package the audio"
    );
    if let Some(drained) = scratch_lease(library, req, &resume_dir_for(req)) {
        drained.settle().await;
    }
    cover_work_dir(Some(work), work_dir, "packaging").await
}

/// Removes a scratch directory and unregisters that path after it is gone.
async fn cleanup_work_dir(library: &LibraryStore, job_id: Option<&str>, work_dir: &Path) {
    let gone = match tokio::fs::remove_dir_all(work_dir).await {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            tracing::warn!(
                path = %work_dir.display(),
                error = %err,
                "failed to clean acquire cache dir"
            );
            false
        }
    };
    if gone {
        if let Some(job_id) = job_id {
            let _ = library
                .unregister_job_temp_path(job_id, &work_dir.to_string_lossy())
                .await;
        }
    }
}

/// Limits `copies` and `req` to what `writes` names (one entry per copy, in
/// order), so the pipeline makes only the copies that are owed.
fn write_only(copies: &mut [CopyTarget], req: &mut AcquireRequest, writes: CopyWrites) {
    req.write_destinations = Some(written_destinations(&writes));
    for (target, only) in copies.iter_mut().zip(writes) {
        target.only = Some(only);
    }
}

/// True when `files` (an edition's recorded audio files) show a delivery
/// of several languages, or cannot show it was one language: a file was
/// written by a copy made once per language (`copy_language`), streams
/// are in more than one language, or nothing recorded tells (no MP3 or
/// Opus copy, which records its language when there were several, nor an
/// `original` copy, as a packaged M4B may keep only each part's first
/// stream), or an MP3 or Opus file can't show its language (never probed,
/// or its stream names none). A copy made once per language may then be missing a language,
/// and only the store's delivery can make it whole. Streams labelled
/// `und` name no language.
fn languages_vary(files: &[bookclerk_library::ProbedAudioFile]) -> bool {
    if files.is_empty() {
        return true;
    }
    // A copy recorded in a language was made from a delivery of several,
    // even when the other languages' files were never stored.
    if files.iter().any(|file| file.copy_language.is_some()) {
        return true;
    }
    let known = |stream: &bookclerk_library::AudioStream| {
        stream
            .language
            .as_deref()
            .is_some_and(|language| !language.eq_ignore_ascii_case("und"))
    };
    let holds_one_stream = |file: &&bookclerk_library::ProbedAudioFile| {
        file.copy
            .as_ref()
            .is_some_and(|copy| crate::languages::holds_one_stream(copy.format))
    };
    // An MP3 or Opus file never probed, or whose stream names no language,
    // can't show what it holds: it may be a convert of a copy that kept
    // one stream of several.
    if files
        .iter()
        .filter(holds_one_stream)
        .any(|file| !matches!(file.streams.as_slice(), [stream] if known(stream)))
    {
        return true;
    }
    let languages: std::collections::BTreeSet<String> = files
        .iter()
        .flat_map(|file| file.streams.iter())
        .filter_map(|stream| stream.language.as_deref())
        .filter(|language| !language.eq_ignore_ascii_case("und"))
        .map(str::to_ascii_lowercase)
        .collect();
    // One language is shown by a copy that records its language when a
    // delivery has several (MP3, Opus: none was recorded), or by an
    // `original` copy that holds what the delivery held. A packaged M4B
    // alone may keep only each part's first stream. An `original` part
    // with a stream of no known language beside others may hold another
    // language; a part of one stream holds one recording.
    let per_language = files.iter().any(|file| holds_one_stream(&file));
    let mut originals = files
        .iter()
        .filter(|file| {
            file.copy
                .as_ref()
                .is_some_and(|copy| copy.format == bookclerk_config::CopyFormat::Original)
        })
        .peekable();
    let original = originals.peek().is_some()
        && originals.all(|file| match file.streams.as_slice() {
            [] => false,
            [_] => true,
            streams => streams.iter().all(known),
        });
    languages.len() > 1 || !(per_language || original)
}

/// Retries per destination `put` before the acquire write is treated as failed.
const DEST_WRITE_ATTEMPTS: u32 = 3;

/// Copies the main output's one stored file from the destination that holds
/// it into every destination that is owed it, all at once.
///
/// The files are written as an acquire writes them: through the main
/// output's own destinations in `copies`, so each is recorded as that
/// copy's, in the language `source` is in, and one that would land on
/// another copy's file is refused.
///
/// Each target's transfer retries on its own; a target that still fails is
/// reported as a [`CopyResult::Failed`] outcome rather than failing the
/// acquire, since the source destination already holds the title.
///
/// # Returns
///
/// One outcome per entry of `missing`, in order; none for a destination
/// that receives no main output.
///
/// # Errors
///
/// Returns an error when a destination is not configured or the source
/// object cannot be read.
async fn sync_missing_destinations(
    destinations: &AcquireDestinations,
    copies: &[CopyTarget],
    source: &HeldCopy,
    missing: &[(DestinationId, String)],
    stage_journal: &Path,
) -> Result<Vec<CopyOutcome>> {
    let source_key = source.key.as_str();
    let source_id = &source.destination;
    let holder = destinations.destination(source_id).ok_or_else(|| {
        AcquireError::Other(anyhow::anyhow!(
            "sync source destination {:?} is not configured",
            source_id
        ))
    })?;
    let probe = holder.backend.probe(source_key).await?;
    let mut meta = probe.meta;
    if meta.content_length.is_none() {
        meta.content_length = Some(probe.size);
    }
    if meta.content_type.is_none() {
        meta.content_type = probe.content_type.or_else(|| {
            source_key
                .rsplit_once('.')
                .map(|(_, ext)| content_type_for_ext(ext).to_string())
        });
    }

    // The stored media is the main output's copy; a destination whose copy
    // rules refuse it (one that takes only an extra copy) is not given it.
    let main = destinations
        .primary_destination()
        .options
        .copies_to_make()
        .into_iter()
        .next();
    let Some(target) = copies
        .iter()
        .find(|target| main.as_ref() == Some(&target.copy))
    else {
        return Ok(Vec::new());
    };
    let mut targets = Vec::with_capacity(missing.len());
    for (id, target_key) in missing {
        if destinations.destination(id).is_none() {
            return Err(AcquireError::Other(anyhow::anyhow!(
                "sync target destination {:?} is not configured",
                id
            )));
        }
        if let Some(dest) = target.destinations.destination(id) {
            targets.push((dest, target_key));
        }
    }
    let label = CopyLabel::new(Some(target.copy.clone()), source.label.language());
    target.language.set(label.language());
    let options = bookclerk_storage::TransferOptions {
        max_attempts: DEST_WRITE_ATTEMPTS,
        stage_journal_dir: Some(stage_journal.to_path_buf()),
        ..bookclerk_storage::TransferOptions::default()
    };
    let outcomes = futures::future::join_all(targets.into_iter().map(|(dest, target_key)| {
        let meta = meta.clone();
        let options = &options;
        let label = &label;
        async move {
            let result = match bookclerk_storage::transfer_object(
                holder.backend.as_ref(),
                source_key,
                dest.backend.as_ref(),
                target_key,
                meta,
                options,
            )
            .await
            {
                Ok(_) => CopyResult::Stored {
                    key: target_key.clone(),
                },
                Err(err) => {
                    tracing::warn!(
                        destination = %dest.id,
                        key = %target_key,
                        error = %err,
                        "copy to a missing destination failed; it is retried in the background"
                    );
                    CopyResult::Failed {
                        error: err.to_string(),
                    }
                }
            };
            CopyOutcome::new(dest.id.clone(), label, result)
        }
    }))
    .await;
    target.language.set(None);
    Ok(outcomes)
}

#[derive(Debug, Clone, Copy)]
/// How prepared audio files are named when written to storage.
enum AudioKeyPlan {
    /// One packaged file using the title-level file template.
    Single,
    /// One file per chapter using the chapter-file template.
    SplitChapters,
    /// One file per source part, with part index baked into the product id.
    PlainParts,
}

#[derive(Debug, Clone)]
/// Local audio file ready to upload, with the title and extension used for naming.
struct PreparedAudioFile {
    /// Absolute path of the packaged or source audio on disk.
    path: PathBuf,
    /// Chapter or part title substituted into naming templates.
    title: String,
    /// File extension without a leading dot (`m4b`, `mp3`, …).
    ext: String,
}

#[derive(Debug, Clone)]
/// First object key written to one destination during this acquire.
struct DestinationStoredKey {
    /// Destination that received the write (`local`, `s3`, …).
    id: DestinationId,
    /// Object key of the first file written to that destination.
    key: String,
}

#[derive(Debug, Clone)]
/// A destination whose writes failed this acquire.
struct DestinationFailure {
    /// The destination that was not written.
    id: DestinationId,
    /// The last write's error, for the copy's record.
    error: String,
}

#[derive(Debug, Clone)]
/// Keys written this acquire, plus the primary destination's first key for status.
struct StoredKeys {
    /// First key on the primary destination (or the first successful write).
    primary_key: String,
    /// Per-destination first keys used for sidecar writes and result reporting.
    keys: Vec<DestinationStoredKey>,
    /// Destinations in the write set that still lack the files.
    failed: Vec<DestinationFailure>,
}

impl StoredKeys {
    /// First object key written on each destination, in destination order.
    fn all_keys(&self) -> Vec<String> {
        self.keys.iter().map(|stored| stored.key.clone()).collect()
    }

    /// Each destination's outcome, for the edition's copy records; the
    /// caller that made the copy names it ([`CopyAttempt::of`]).
    fn copies(&self) -> Vec<CopyOutcome> {
        let unnamed = CopyLabel::default();
        let stored = self.keys.iter().map(|stored| {
            CopyOutcome::new(
                stored.id.clone(),
                &unnamed,
                CopyResult::Stored {
                    key: stored.key.clone(),
                },
            )
        });
        let failed = self.failed.iter().map(|failed| {
            CopyOutcome::new(
                failed.id.clone(),
                &unnamed,
                CopyResult::Failed {
                    error: failed.error.clone(),
                },
            )
        });
        stored.chain(failed).collect()
    }
}

/// Clones the acquire request with this destination's naming and download options.
fn request_for_destination(
    req: &AcquireRequest,
    destination: &AcquireDestination,
) -> AcquireRequest {
    let mut dest_req = req.clone();
    dest_req.options = destination.options.clone();
    // The stream a copy holds is the copy's, not the destination's.
    dest_req
        .options
        .stream_language
        .clone_from(&req.options.stream_language);
    dest_req
        .options
        .audio_language
        .clone_from(&req.options.audio_language);
    dest_req.destination_keys = crate::keys::DestinationKeys::of(destination.backend.as_ref());
    dest_req
}

/// Writes prepared audio to every destination in the write set at the same
/// time, retrying each destination independently.
///
/// The acquire succeeds as soon as one destination holds the complete
/// files: a destination whose writes still fail after
/// [`DEST_WRITE_ATTEMPTS`] is reported in [`StoredKeys::failed`] and
/// retried in the background (storage destinations ADR, decision 3), while
/// the destinations that stored the files keep them.
///
/// # Errors
///
/// Returns the first destination's last error when no destination stored
/// the files, or an error when there is nothing to write.
async fn store_prepared_audio_files(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    files: &[PreparedAudioFile],
    plan: AudioKeyPlan,
) -> Result<StoredKeys> {
    if files.is_empty() {
        return Err(AcquireError::Other(anyhow::anyhow!(
            "no audio files were prepared for storage"
        )));
    }

    let targets = destinations.items.iter().filter(|dest| {
        req.write_destinations
            .as_deref()
            .is_none_or(|only| only.is_empty() || only.contains(&dest.id))
    });
    let outcomes = futures::future::join_all(
        targets.map(|dest| store_prepared_on_destination(library, dest, req, files, plan)),
    )
    .await;

    let mut primary_key = None;
    let mut keys = Vec::new();
    let mut failed = Vec::new();
    let mut first_err = None;
    for (id, outcome) in outcomes {
        match outcome {
            Ok(key) => {
                if id == destinations.primary {
                    primary_key = Some(key.clone());
                }
                keys.push(DestinationStoredKey { id, key });
            }
            Err(err) => {
                failed.push(DestinationFailure {
                    id,
                    error: err.to_string(),
                });
                first_err.get_or_insert(err);
            }
        }
    }
    if keys.is_empty() {
        return Err(first_err.unwrap_or_else(|| {
            AcquireError::Other(anyhow::anyhow!("no destination is in the write set"))
        }));
    }
    if !failed.is_empty() {
        tracing::warn!(
            asin = %req.asin,
            stored = keys.len(),
            failed = ?failed.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            "stored on some destinations; the rest are retried in the background"
        );
    }

    let primary_key = primary_key
        .or_else(|| keys.first().map(|stored| stored.key.clone()))
        .unwrap_or_default();
    Ok(StoredKeys {
        primary_key,
        keys,
        failed,
    })
}

/// Writes prepared audio to one destination, up to [`DEST_WRITE_ATTEMPTS`]
/// times.
///
/// # Returns
///
/// The destination's id with the first key written there, or with the last
/// attempt's error.
async fn store_prepared_on_destination(
    library: &LibraryStore,
    dest: &AcquireDestination,
    req: &AcquireRequest,
    files: &[PreparedAudioFile],
    plan: AudioKeyPlan,
) -> (DestinationId, Result<String>) {
    let dest_req = request_for_destination(req, dest);
    let mut last_err = None;
    for attempt in 1..=DEST_WRITE_ATTEMPTS {
        match write_prepared_files_to_destination(library, dest, &dest_req, files, plan).await {
            Ok((first_key, written_keys)) => {
                apply_storage_timestamps(dest.backend.as_ref(), library, &dest_req, &written_keys)
                    .await;
                return (dest.id.clone(), Ok(first_key));
            }
            Err(err) => {
                tracing::warn!(
                    destination = %dest.id,
                    asin = %req.asin,
                    attempt,
                    %err,
                    "destination write failed; retrying"
                );
                last_err = Some(err);
            }
        }
    }
    let err = last_err.unwrap_or_else(|| {
        AcquireError::Other(anyhow::anyhow!("destination {} was not written", dest.id))
    });
    (dest.id.clone(), Err(err))
}

/// Uploads each prepared file to one destination and returns the first key plus all keys written.
async fn write_prepared_files_to_destination(
    library: &LibraryStore,
    dest: &AcquireDestination,
    dest_req: &AcquireRequest,
    files: &[PreparedAudioFile],
    plan: AudioKeyPlan,
) -> Result<(String, Vec<String>)> {
    let mut first_key = None;
    let mut written_keys = Vec::new();
    // Resolved once for every file: each resolve reads the book, its
    // edition and up to four name probes, and a split book has hundreds
    // of files.
    let contexts = naming_contexts(library, dest_req).await;
    let keys = planned_keys_for_prepared_files(dest_req, &contexts, files, plan).await;
    for (file, key) in files.iter().zip(keys) {
        let meta = object_meta_for(
            library,
            dest_req,
            &file.title,
            content_type_for_ext(&file.ext),
            tokio::fs::metadata(&file.path).await.ok().map(|m| m.len()),
        )
        .await;
        dest.backend.put_file(&key, &file.path, meta).await?;
        if first_key.is_none() {
            first_key = Some(key.clone());
        }
        written_keys.push(key);
    }
    Ok((first_key.unwrap_or_default(), written_keys))
}

/// Storage keys for the prepared files, in order, under the single, chapter,
/// or part naming plan, from the request's folder and file naming `contexts`
/// ([`naming_contexts`]), translated by the request's destination
/// ([`AcquireRequest::destination_keys`]).
async fn planned_keys_for_prepared_files(
    req: &AcquireRequest,
    contexts: &(NamingContext, NamingContext),
    files: &[PreparedAudioFile],
    plan: AudioKeyPlan,
) -> Vec<String> {
    let mut keys = Vec::with_capacity(files.len());
    match plan {
        AudioKeyPlan::Single => {
            let templates = req.options.naming_templates();
            for file in files {
                let host_key = storage_key_with_contexts(
                    &contexts.0,
                    &contexts.1,
                    Some(templates.folder.as_str()),
                    Some(templates.file.as_str()),
                    &file.ext,
                    &req.options.replacement_characters,
                    req.options.path_limits,
                );
                keys.push(req.destination_keys.translate(host_key).await);
            }
        }
        AudioKeyPlan::SplitChapters => {
            keys = planned_chapter_storage_keys(req, contexts, files).await;
        }
        AudioKeyPlan::PlainParts => {
            for (idx, file) in files.iter().enumerate() {
                keys.push(planned_plain_part_storage_key(req, contexts, idx, file).await);
            }
        }
    }
    keys
}

/// The storage keys of a split book's `files`, from their 1-based index and
/// chapter titles, no two alike ([`ChapterNaming::keys`]).
async fn planned_chapter_storage_keys(
    req: &AcquireRequest,
    (folder_ctx, file_ctx): &(NamingContext, NamingContext),
    files: &[PreparedAudioFile],
) -> Vec<String> {
    let templates = req.options.naming_templates();
    let chapters: Vec<(&str, &str)> = files
        .iter()
        .map(|file| (file.title.as_str(), file.ext.as_str()))
        .collect();
    let host_keys = ChapterNaming {
        folder_ctx,
        file_ctx,
        folder_template: Some(templates.folder.as_str()),
        chapter_file_template: Some(templates.chapter_file.as_str()),
        replacement_rules: &req.options.replacement_characters,
        path_limits: req.options.path_limits,
    }
    .keys(&chapters);
    let mut keys = Vec::with_capacity(host_keys.len());
    for host_key in host_keys {
        keys.push(req.destination_keys.translate(host_key).await);
    }
    keys
}

/// Part-file storage key with a `-pNNN` product-id suffix so parts do not collide.
async fn planned_plain_part_storage_key(
    req: &AcquireRequest,
    (folder_ctx, file_ctx): &(NamingContext, NamingContext),
    idx: usize,
    file: &PreparedAudioFile,
) -> String {
    let mut part_ctx = file_ctx.clone();
    part_ctx.title = format!("{} — {}", req.title, file.title);
    part_ctx.asin = format!("{}-p{:03}", req.asin, idx + 1);
    // The default file templates name a title by `<call number>`, not
    // `<asin>`, so the part number goes on the id too: two parts with one
    // title must not share a name.
    part_ctx.call_number = part_ctx
        .call_number
        .map(|id| format!("{id}-p{:03}", idx + 1));
    part_ctx.chapter_number = Some(u32::try_from(idx + 1).unwrap_or(1));
    part_ctx.chapter_title = Some(file.title.clone());
    let templates = req.options.naming_templates();
    let host_key = storage_key_with_contexts(
        folder_ctx,
        &part_ctx,
        Some(templates.folder.as_str()),
        Some(templates.file.as_str()),
        &file.ext,
        &req.options.replacement_characters,
        req.options.path_limits,
    );
    req.destination_keys.translate(host_key).await
}

/// Marks the title as downloading, then fetches and stores it from the content source.
async fn run_pipeline(
    library: &LibraryStore,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    source: &dyn ContentSource,
) -> Result<(AcquireResult, OwedRecords)> {
    record_status(library, req, AcquireStatus::Downloading, None, None).await?;

    boxed(|| run_source_pipeline(library, copies, req, source)).await
}

/// Fetches the title into the acquire cache once and stores each copy the
/// library makes of it ([`store_copies`]).
///
/// # Returns
///
/// What was stored, and the copies made from a stored copy's files with
/// the store not asked, for [`records_after_copies`].
async fn run_source_pipeline(
    library: &LibraryStore,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    source: &dyn ContentSource,
) -> Result<(AcquireResult, OwedRecords)> {
    let work_dir = req.cache_dir.join("acquire").join(status_key(req));
    resume::take_over_ended_downloads(library, req).await?;
    prepare_work_dir(library, req, &work_dir).await?;

    let offer = offered_copy(library, req).await;
    let taken = match &offer {
        // The record can only come with the copy or from the store, so a
        // copy that lacks one an output keeps leaves the store asked: for
        // the record alone when the store answers that.
        Some(offer)
            if offer.same_store
                && !source.answers_store_records()
                && lacks_wanted_record(copies, req, offer) =>
        {
            tracing::info!(
                id = %status_key(req),
                "the library's copy has no catalog record, which an output keeps; using the store's download"
            );
            None
        }
        Some(offer) if offer.same_store => {
            take_library_copy(library, req, &work_dir, offer, CopyCover::Take).await
        }
        Some(_) | None => None,
    };
    let mut store_fetches = u32::from(taken.is_none());
    let copy_lacks_record = taken
        .as_ref()
        .is_some_and(|taken| taken.fetch.store_records.catalog_record.is_none());
    // This node's own stored copy is not a library's.
    let stored_here = offer.as_ref().is_some_and(|offer| offer.copy.stored_here());
    // `audio`: whether the audio is a copy's, a library's or this node's
    // own, so a packaging failure falls back to the store. `from_library`:
    // it is a library's, as the result reports. `kept`: the store's own
    // download, when a library's better copy is stored in its place.
    let (fetch, library_pdf, audio, from_library, mut kept) = match taken {
        Some(taken) => (taken.fetch, taken.pdf, AudioFrom::Copy, !stored_here, None),
        None => {
            let own = fetch_title_enforcing_quota(library, req, source, &work_dir).await?;
            // A copy from another store is compared with the download it
            // would replace, so the store is always asked first. The
            // libraries are asked again once the download is here: what
            // they offered before it may no longer be downloadable after
            // a long store download.
            let offer = match offer {
                Some(_) => offered_copy(library, req).await,
                None => None,
            };
            match offer.filter(|offer| !offer.same_store) {
                Some(offer) => {
                    match replace_with_better_copy(library, req, &work_dir, &offer, own).await {
                        Compared::Library { better, own } => {
                            (better, None, AudioFrom::Copy, true, Some(*own))
                        }
                        Compared::Own(own) => (own, None, AudioFrom::Store, false, None),
                    }
                }
                None => (own, None, AudioFrom::Store, false, None),
            }
        }
    };
    enforce_work_dir_quota(library, req, &work_dir).await?;
    // Recorded with each copy's primary audio as it is written; `None` for
    // a library's copy, which does not say what it cut.
    req.library_copies
        .stored_from()
        .set_cut(fetch.timeline_cut.map(copy_cut));

    // With the store's download kept, the library's copy is packaged inside
    // its own folder: nothing it leaves meets the download's files, and
    // dropping it is removing that folder.
    let package_dir = if kept.is_some() {
        work_dir.join(LIBRARY_COPY_DIR)
    } else {
        work_dir.clone()
    };
    let mut progress = CopiesProgress {
        store_can_stand_in: audio == AudioFrom::Copy,
        ..CopiesProgress::of(audio)
    };
    let pdf = fetch.companion_pdf.as_ref();
    let stored = run_stage_enforcing_quota(
        library,
        req,
        &work_dir,
        pdf,
        boxed(|| {
            store_copies_from(
                library,
                copies,
                req,
                &package_dir,
                &fetch,
                library_pdf.as_deref(),
                &mut progress,
            )
        }),
    )
    .await;
    let stored = match stored {
        Err(AcquireError::Media(err)) if audio == AudioFrom::Copy => {
            drop(fetch);
            tracing::warn!(
                id = %status_key(req),
                error = %err,
                stored = progress.next,
                downloaded = kept.is_some(),
                "the library's copy failed packaging; storing the rest from the store"
            );
            // The rest comes from the store: from the download the copy was
            // compared with, or from this acquire's first one.
            let own = kept.take();
            store_fetches += u32::from(own.is_none());
            store_rest_from_store(library, copies, req, source, &work_dir, &mut progress, own).await
        }
        stored => stored,
    };
    // What is stored stays, and the copies after it are retried.
    let stored = match stored {
        Err(err) if progress.keeps_what_is_stored(req, &err) => {
            progress.fail_the_rest(copies, req, &err);
            Ok(())
        }
        stored => stored,
    };
    if stored.is_ok() {
        if kept.is_some() {
            remove_scratch_dir(&work_dir, "failed to clean acquire cache dir").await;
        } else {
            remove_copies_scratch(copies, &work_dir).await;
        }
        enforce_work_dir_quota(library, req, &work_dir).await?;
    }
    stored?;
    let library_copies = progress.library_copies;
    let mut result = progress.finish(req)?;
    // True when any copy was stored from the library's audio: copies made
    // before a fallback to the store keep it.
    result.from_library = from_library && library_copies > 0;
    result.store_fetches = store_fetches;
    let owed = if store_fetches == 0 {
        OwedRecords {
            copies: result.copies.clone(),
            catalog_record: copy_lacks_record,
        }
    } else {
        OwedRecords::default()
    };
    Ok((result, owed))
}

/// Copies an acquire stored without asking the store, which may be owed the
/// store's records.
#[derive(Debug, Default)]
struct OwedRecords {
    /// The copies' outcomes; only the stored ones count.
    copies: Vec<CopyOutcome>,
    /// Whether they were stored without the store's catalog record. The
    /// account's clips are always missing: no copy carries them.
    catalog_record: bool,
}

/// How long the store may take to hand back a title's records.
///
/// The title is stored by then, and its job waits for this step, so a store
/// that never answers must not hold it. The time covers another download
/// this storefront is in the middle of, which the records wait behind.
const RECORDS_DEADLINE: Duration = Duration::from_secs(10 * 60);

/// Largest total size of a title's store records, in bytes. A record is a
/// few hundred KiB and the longest list of notes a few MiB.
const MAX_STORE_RECORDS_BYTES: u64 = 32 * 1024 * 1024;

/// What came of asking the store for its records of a title.
#[derive(Debug, Default)]
struct RecordsAsked {
    /// The storage keys written.
    written: Vec<String>,
    /// Whether the store asked to slow down, so this acquire asks it for
    /// nothing more. [`AcquireRequest::slow_down`] does not say so: a run
    /// shares it between titles, and it stays raised after the wait.
    slowed: bool,
}

/// Asks the store for its records of a title whose copies were made without
/// it (from a library's copy or this node's own), and stores them beside
/// those copies wherever a destination keeps them.
///
/// The records are what no copy brings: the account's clips and bookmarks,
/// and the catalog record when the copy had none
/// (`docs/adr/copy-sources.md`, decision 3). Only a store that hands them
/// back without the audio is asked
/// ([`ContentSource::answers_store_records`]), and only on a run that may
/// ask it. The audio is stored and recorded already, so nothing here fails
/// the acquire: a failure is logged, and a store that asks to slow down
/// pauses the account.
///
/// # Returns
///
/// What was written, or `None` when the store was not asked. A store that
/// was asked counts against the account's pace, whatever it answered.
async fn records_after_copies(
    library: &LibraryStore,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    source: &dyn ContentSource,
    owed: &OwedRecords,
) -> Option<RecordsAsked> {
    let kept = |option: fn(&DownloadOptions) -> bool| {
        copies
            .iter()
            .filter(|target| target.destinations.store == StoreAccess::Open)
            .any(|target| {
                stored_keys_of(target, &owed.copies)
                    .iter()
                    .filter_map(|stored| target.destinations.destination(&stored.id))
                    .any(|dest| option(&dest.options))
            })
    };
    let record = owed.catalog_record && kept(|options| options.save_metadata_json);
    let clips = kept(|options| options.download_clips_bookmarks);
    if !(record || clips) || !source.answers_store_records() || is_cancelled(req) {
        return None;
    }
    let work_dir = acquire_work_dir(&req.cache_dir, status_key(req));
    let asked = ask_store_records(library, req, source, &work_dir, record, clips).await;
    let mut slowed = false;
    let written = match asked {
        Ok(records) => store_records_beside(library, copies, req, &owed.copies, &records).await,
        Err(err) => {
            tracing::warn!(
                id = %status_key(req),
                error = %err,
                "the store's records could not be fetched; the title is stored without them"
            );
            if let AcquireError::Source(bookclerk_source::SourceError::RateLimited(wait)) = err {
                pause_account(library, req, source, wait).await;
                slowed = true;
            }
            Vec::new()
        }
    };
    cleanup_work_dir(library, req.job_id.as_deref(), &work_dir).await;
    Some(RecordsAsked { written, slowed })
}

/// Fetches the store's records of the request's title into `work_dir`: the
/// catalog record when `record`, the account's clips when `clips`.
///
/// # Errors
///
/// Returns the source's error, or why it was not waited for: the job was
/// cancelled, the store took longer than [`RECORDS_DEADLINE`], or no
/// scratch room is left.
async fn ask_store_records(
    library: &LibraryStore,
    req: &AcquireRequest,
    source: &dyn ContentSource,
    work_dir: &Path,
    record: bool,
    clips: bool,
) -> Result<bookclerk_source::StoreRecords> {
    prepare_work_dir(library, req, work_dir).await?;
    let room = remaining_for_new_file(library, req, work_dir)
        .await?
        .min(MAX_STORE_RECORDS_BYTES);
    let cancel = Arc::new(AtomicBool::new(false));
    let opts = FetchOptions {
        download: DownloadOptions {
            save_metadata_json: record,
            download_clips_bookmarks: clips,
            download_cover: false,
            download_pdf: false,
            ..req.options.clone()
        },
        cache_dir: work_dir.to_path_buf(),
        files_dir: req.files_dir.clone(),
        budget: Some(Arc::new(bookclerk_source::FixedScratch(room))),
        cancel: Some(cancel.clone()),
        resume_dir: None,
    };
    tracing::info!(
        id = %status_key(req),
        record,
        clips,
        "asking the store for its records of a title stored from a copy"
    );
    let scope = bookclerk_source::source_scope(library, source);
    let given_up = async {
        let deadline = tokio::time::Instant::now() + RECORDS_DEADLINE;
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if is_cancelled(req) {
                return "the acquire was cancelled";
            }
            if tokio::time::Instant::now() >= deadline {
                return "the store took too long";
            }
        }
    };
    tokio::select! {
        records = source.fetch_store_records(&scope, &req.account_id, &req.asin, &opts) => {
            Ok(records?)
        }
        why = given_up => {
            // Stops the guest's call, which runs in a task of its own.
            cancel.store(true, Ordering::SeqCst);
            Err(AcquireError::Other(anyhow::anyhow!(why)))
        }
    }
}

/// Where `outcomes` say `target`'s copy was stored, one entry per
/// destination and language.
fn stored_keys_of(target: &CopyTarget, outcomes: &[CopyOutcome]) -> Vec<DestinationStoredKey> {
    outcomes
        .iter()
        .filter(|outcome| outcome.copy.as_ref() == Some(&target.copy))
        .filter_map(|outcome| match &outcome.result {
            CopyResult::Stored { key } => Some(DestinationStoredKey {
                id: outcome.destination.clone(),
                key: key.clone(),
            }),
            CopyResult::Failed { .. } => None,
        })
        .collect()
}

/// Stores `records` beside each copy `outcomes` say is stored, where its
/// destination keeps them ([`store_record_sidecars`]).
///
/// # Returns
///
/// The keys written.
async fn store_records_beside(
    library: &LibraryStore,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    outcomes: &[CopyOutcome],
    records: &bookclerk_source::StoreRecords,
) -> Vec<String> {
    let mut written = Vec::new();
    for target in copies {
        let keys = stored_keys_of(target, outcomes);
        written.extend(
            store_record_sidecars(library, &target.destinations, req, &keys, records).await,
        );
    }
    written
}

/// True when `offer`, a copy from the title's own store, lists no catalog
/// record (`<name>.metadata.json`) though a destination this acquire writes
/// keeps one (`save_metadata_json`) and the store, which sends it with its
/// download, can be asked.
///
/// A copy that is the only delivery there is
/// ([`crate::LibraryCopy::stands_without_record`]) lacks nothing: this
/// node's own stored copy, whose plan already weighed the record, and a
/// copy a branch offered, whose take asks no store.
fn lacks_wanted_record(copies: &[CopyTarget], req: &AcquireRequest, offer: &OfferedCopy) -> bool {
    if offer.copy.stands_without_record() || lists_catalog_record(offer.copy.files()) {
        return false;
    }
    copies.iter().any(|target| {
        target.destinations.store == StoreAccess::Open
            && target
                .written(req)
                .any(|dest| dest.options.save_metadata_json)
    })
}

/// Stores the copies still to make from the title's own store download,
/// after the media worker failed on a library's copy
/// ([`AcquireError::Media`]): its tags read, so it was taken, but its audio
/// does not package or decode. A retry would ask the library again and get
/// the same copy, so the acquire fetches from the store instead.
///
/// A media failure stops a copy before any of its files reach a
/// destination, so the copy that failed and every copy after it are made
/// from the store download; copies already stored keep the library's audio,
/// which was recorded as taken before anything was stored.
///
/// A title is never downloaded from its store twice in one acquire, since
/// an account's pace is checked only before the acquire starts: `own`, the
/// download the library's copy was compared with, is used when there is
/// one. Otherwise the store is asked now, for the first time, once the
/// library's copy has left scratch.
///
/// # Errors
///
/// Returns the store fetch's failure, or the first failure storing a copy
/// from it.
#[allow(clippy::too_many_arguments)] // One fallback step of `run_source_pipeline`, sharing its state.
async fn store_rest_from_store(
    library: &LibraryStore,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    source: &dyn ContentSource,
    work_dir: &Path,
    progress: &mut CopiesProgress,
    own: Option<PlainFetch>,
) -> Result<()> {
    req.library_copies.stored_from().clear();
    progress.audio = AudioFrom::Store;
    progress.store_can_stand_in = false;
    let own = match own {
        Some(own) => {
            // The copy and everything its packaging made lie in its folder.
            remove_library_copy(&work_dir.join(LIBRARY_COPY_DIR)).await;
            own
        }
        None => {
            // The library's copy and whatever its packaging left go; the
            // store download starts in an empty work directory.
            remove_scratch_dir(work_dir, "failed to clean acquire cache dir").await;
            tokio::fs::create_dir_all(work_dir).await?;
            fetch_title_enforcing_quota(library, req, source, work_dir).await?
        }
    };
    enforce_work_dir_quota(library, req, work_dir).await?;
    // The copies stored before this got no clips from the library's copy,
    // and this download has them.
    if let Some(result) = progress.result.as_mut() {
        let keys =
            store_records_beside(library, copies, req, &result.copies, &own.store_records).await;
        for key in keys {
            if !result.written_keys.contains(&key) {
                result.written_keys.push(key);
            }
        }
    }
    req.library_copies
        .stored_from()
        .set_cut(own.timeline_cut.map(copy_cut));
    let pdf = own.companion_pdf.as_ref();
    run_stage_enforcing_quota(
        library,
        req,
        work_dir,
        pdf,
        boxed(|| store_copies_from(library, copies, req, work_dir, &own, None, progress)),
    )
    .await
}

/// What a store fetch says it cut, as the library records it with the copy.
fn copy_cut(cut: bookclerk_source::TimelineCut) -> bookclerk_library::CopyTimelineCut {
    bookclerk_library::CopyTimelineCut {
        lead_in_ms: cut.lead_in_ms,
        tail_ms: cut.tail_ms,
    }
}

/// Name of the directory, inside an acquire's scratch directory, that a
/// library's copy is downloaded into.
const LIBRARY_COPY_DIR: &str = "library-copy";

/// Whose files an acquire's copies are made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioFrom {
    /// The title's own store download, as its store made it.
    Store,
    /// A stored copy, a library's or this node's own: packaged once
    /// already, so audio in a lossy codec is not encoded again only to
    /// place chapters in it ([`store_plain_fetch`]).
    Copy,
}

/// How far an acquire got storing its copies ([`store_copies_from`]).
#[derive(Debug)]
struct CopiesProgress {
    /// The acquire's result so far: the first copy that wrote a key, with
    /// every key written ([`fold_copy_result`]).
    result: Option<AcquireResult>,
    /// Index of the next copy to store.
    next: usize,
    /// How many copies were stored from a copy's audio
    /// ([`AudioFrom::Copy`]).
    library_copies: usize,
    /// Whose audio the copies from `next` on are made from: the store's
    /// once a library's copy failed packaging ([`store_rest_from_store`]).
    audio: AudioFrom,
    /// True while the copies are made from a library's or this node's own
    /// copy and the store has not been asked: audio that does not package
    /// then stops the copies, and the rest come from the store's download.
    store_can_stand_in: bool,
    /// Whether a delivered file has several audio streams, once known.
    several_streams: bool,
    /// The first copy's failure, answered when no copy is stored.
    first_error: Option<AcquireError>,
    /// True when a copy that was owed turned out to be none this delivery
    /// makes: a language it does not have, or a safety-net copy it does not
    /// need.
    not_in_delivery: bool,
}

impl CopiesProgress {
    /// No copy stored yet, each to be made from `audio`, with no store to
    /// stand in for it.
    fn of(audio: AudioFrom) -> Self {
        Self {
            result: None,
            next: 0,
            library_copies: 0,
            audio,
            store_can_stand_in: false,
            several_streams: false,
            first_error: None,
            not_in_delivery: false,
        }
    }

    /// The acquire's result once every copy is made ([`finish_copies`]).
    ///
    /// An acquire of only what is owed may find that the delivery has none
    /// of it. It then ends with an empty storage key: nothing is left to
    /// write, and the title stays at the copy it has.
    ///
    /// # Errors
    ///
    /// As for [`finish_copies`].
    fn finish(self, req: &AcquireRequest) -> Result<AcquireResult> {
        if self.not_in_delivery && !self.any_stored() {
            return Ok(self
                .result
                .unwrap_or_else(|| no_copy_stored(req, Vec::new())));
        }
        finish_copies(self.result)
    }

    /// True when some copy is stored.
    fn any_stored(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|result| !result.storage_key.is_empty())
    }

    /// Whether an acquire that stopped with `err` keeps the copies it
    /// stored and leaves the rest to the background retry: not when it was
    /// cancelled, nor when the store asked to slow down, which the job must
    /// answer.
    fn keeps_what_is_stored(&self, req: &AcquireRequest, err: &AcquireError) -> bool {
        self.any_stored()
            && !is_cancelled(req)
            && !matches!(
                err,
                AcquireError::Source(bookclerk_source::SourceError::RateLimited(_))
            )
    }

    /// Records `err` as the outcome of every copy from [`Self::next`] on.
    fn fail_the_rest(&mut self, copies: &[CopyTarget], req: &AcquireRequest, err: &AcquireError) {
        let error = err.to_string();
        tracing::warn!(
            id = %status_key(req),
            %error,
            "the acquire stopped after its first copies; the rest are retried in the background"
        );
        for target in copies.iter().skip(self.next) {
            if target.when.applies(self.several_streams) {
                let written: Vec<DestinationId> =
                    target.written(req).map(|dest| dest.id.clone()).collect();
                let failed = target.failed(&written, None, &error);
                fold_copy_result(&mut self.result, no_copy_stored(req, failed));
            }
        }
        self.next = copies.len();
    }
}

/// Whether the acquire's job was cancelled ([`AcquireRequest::cancel`]).
fn is_cancelled(req: &AcquireRequest) -> bool {
    req.cancel
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::SeqCst))
}

/// The result of a copy that no destination stored, with its `outcomes`.
fn no_copy_stored(req: &AcquireRequest, outcomes: Vec<CopyOutcome>) -> AcquireResult {
    AcquireResult {
        asin: req.asin.clone(),
        storage_key: String::new(),
        written_keys: Vec::new(),
        matched_existing: false,
        from_library: false,
        // The caller sets the count once every copy is made.
        store_fetches: 0,
        copies: outcomes,
    }
}

/// How making one copy went.
struct CopyAttempt {
    /// What was stored, and each destination's outcome.
    result: AcquireResult,
    /// The failure, when no destination stored it.
    error: Option<AcquireError>,
}

impl CopyAttempt {
    /// The attempt at `target`'s copy in `language` on the destinations
    /// `written` that ended with `stored`, its outcomes named for the copy.
    fn of(
        target: &CopyTarget,
        written: &[DestinationId],
        language: Option<&str>,
        req: &AcquireRequest,
        stored: Result<AcquireResult>,
    ) -> Self {
        match stored {
            Ok(mut result) => {
                let label = CopyLabel::new(Some(target.copy.clone()), language);
                for outcome in &mut result.copies {
                    outcome.copy = label.copy().cloned();
                    outcome.language = label.language().map(ToOwned::to_owned);
                }
                Self {
                    result,
                    error: None,
                }
            }
            Err(err) => {
                let failed = target.failed(written, language, &err.to_string());
                Self {
                    result: no_copy_stored(req, failed),
                    error: Some(err),
                }
            }
        }
    }
}

/// Packages and stores each copy of the fetched title, in order, from the
/// one download in `work_dir` ([`store_plain_fetch`] per copy, against the
/// copy's own destinations and options).
///
/// With one copy (the default), the copy is made in `work_dir` itself, as
/// before copies existed. With several, each is made in its own
/// subdirectory, removed once stored, so the download stays for the next
/// copy. The result is the first stored copy's, with every copy's written
/// keys: its primary key is the title's.
///
/// # Errors
///
/// Returns the first copy's failure when no copy is stored.
async fn store_copies(
    library: &LibraryStore,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    work_dir: &Path,
    fetch: PlainFetch,
    library_pdf: Option<&Path>,
    audio: AudioFrom,
) -> Result<AcquireResult> {
    let mut progress = CopiesProgress::of(audio);
    store_copies_from(
        library,
        copies,
        req,
        work_dir,
        &fetch,
        library_pdf,
        &mut progress,
    )
    .await?;
    remove_copies_scratch(copies, work_dir).await;
    progress.finish(req)
}

/// Stores the copies from `progress.next` on, from `fetch`, advancing
/// `progress` past each copy (see [`store_copies`] for where each copy is
/// made).
///
/// The copies don't depend on each other: one that fails is recorded as
/// failed wherever it was to go, to be retried on its own, and the next is
/// made. Two failures stop them: a cancelled acquire, and audio of a
/// library's copy that does not package while the store can still be asked
/// for its own.
///
/// # Errors
///
/// Returns the failure that stopped the copies, with `progress` naming that
/// copy as the next, or the first copy's failure when none is stored.
async fn store_copies_from(
    library: &LibraryStore,
    copies: &[CopyTarget],
    req: &AcquireRequest,
    work_dir: &Path,
    fetch: &PlainFetch,
    library_pdf: Option<&Path>,
    progress: &mut CopiesProgress,
) -> Result<()> {
    let several_streams = copies.iter().any(|target| target.when != CopyWhen::Always)
        && delivered_several_streams(req, fetch).await;
    progress.several_streams = several_streams;
    // Only the copies this delivery makes are checked for a shared
    // folder: a safety-net copy it does not make cannot collide.
    let made: Vec<&CopyTarget> = copies
        .iter()
        .filter(|target| target.when.applies(several_streams))
        .collect();
    if progress.next == 0 {
        check_copy_folders(library, &made, req).await?;
    }
    let several = made.len() > 1;
    // What the delivered files say, read once for every copy and before a
    // language's copy extracts one stream (which drops the chapter track).
    let delivered = match resolve_title(library, req).await {
        Some(title) if !req.options.alternate_language => {
            Some(read_delivery(library, req, &title, fetch).await)
        }
        _ => None,
    };
    // The delivery as each language's single-stream copies see it, read
    // once, when the first such copy is made.
    let mut languages: Option<DeliveredLanguages> = None;
    while let Some(target) = copies.get(progress.next) {
        let at = progress.next;
        if !target.when.applies(several_streams) {
            progress.not_in_delivery |= target.only.as_ref().is_some_and(|only| !only.is_empty());
            progress.next += 1;
            continue;
        }
        // A copy none of whose destinations is written (a fill of only the
        // copies that are owed) is not made.
        let mut written: Vec<DestinationId> =
            target.written(req).map(|dest| dest.id.clone()).collect();
        if written.is_empty() {
            progress.next += 1;
            continue;
        }
        if crate::languages::holds_one_stream(target.copy.format) {
            let delivered = match &languages {
                Some(delivered) => delivered,
                None => languages.insert(language_fetches_for(req, fetch, work_dir).await),
            };
            // Without the languages apart, a destination that has some of
            // them, or waits for one, is not given the default stream's.
            let left_out = match delivered {
                DeliveredLanguages::Each(_) => Vec::new(),
                DeliveredLanguages::Whole => {
                    let settled = target.leave_out_languages(&mut written, None);
                    progress.not_in_delivery |= written.is_empty();
                    settled
                }
                DeliveredLanguages::Unread(error) => {
                    let failed = target.leave_out_languages(&mut written, Some(error));
                    if !failed.is_empty() {
                        progress
                            .first_error
                            .get_or_insert_with(|| AcquireError::Other(anyhow::anyhow!("{error}")));
                    }
                    failed
                }
            };
            if !left_out.is_empty() {
                fold_copy_result(&mut progress.result, no_copy_stored(req, left_out));
            }
            if written.is_empty() {
                progress.next += 1;
                continue;
            }
        }
        let mut copy_req = req.clone();
        copy_req.options = target.destinations.primary_destination().options.clone();
        copy_req.destination_keys = crate::keys::DestinationKeys::of(
            target.destinations.primary_destination().backend.as_ref(),
        );
        if target.only.is_some() {
            copy_req.write_destinations = Some(written.clone());
        }
        // The copy fetches the companion PDF when any of its destinations
        // keeps it, not only its primary; each destination then stores it
        // only when its own options keep it ([`put_companion_pdf`]). The
        // first copy stores and records the title's companion PDF as an
        // acquire of one copy does; a later copy's PDF goes only to the
        // destinations no earlier copy reached ([`store_extra_copy_pdf`]).
        copy_req.options.download_pdf = target
            .destinations
            .items
            .iter()
            .any(|dest| dest.options.download_pdf);
        let extra_pdf = at > 0 && copy_req.options.download_pdf;
        if extra_pdf {
            copy_req.options.download_pdf = false;
        }
        let copy_dir = if several {
            let dir = work_dir.join(format!("copy-{at}"));
            tokio::fs::create_dir_all(&dir).await?;
            dir
        } else {
            work_dir.to_path_buf()
        };
        tracing::info!(
            id = %status_key(req),
            copy = %target.copy,
            destinations = target.destinations.len(),
            "storing a copy"
        );
        let by_language = if crate::languages::holds_one_stream(target.copy.format) {
            match &languages {
                Some(DeliveredLanguages::Each(each)) => Some(each.as_slice()),
                Some(DeliveredLanguages::Whole | DeliveredLanguages::Unread(_)) | None => None,
            }
        } else {
            None
        };
        let attempt = match by_language {
            Some(by_language) => {
                store_copy_per_language(
                    library,
                    target,
                    &written,
                    &copy_req,
                    &copy_dir,
                    by_language,
                    library_pdf,
                    delivered.as_ref(),
                    progress.store_can_stand_in,
                    progress.audio,
                )
                .await
            }
            // Boxed: the packaging future is large, and an acquire already
            // runs deep in its caller's stack.
            None => {
                let fetched = FetchedFiles::of_copy(
                    at,
                    copies
                        .iter()
                        .map(|target| target.when.applies(several_streams)),
                );
                let stored = boxed(|| {
                    store_plain_fetch(
                        library,
                        &target.destinations,
                        &copy_req,
                        &copy_dir,
                        fetch.clone(),
                        library_pdf,
                        delivered.as_ref(),
                        fetched,
                        progress.audio,
                    )
                })
                .await;
                CopyAttempt::of(target, &written, None, req, stored)
            }
        };
        let CopyAttempt {
            result: mut stored,
            error,
        } = attempt;
        if let Some(err) = error {
            let stops = is_cancelled(req)
                || (progress.store_can_stand_in && matches!(err, AcquireError::Media(_)));
            if stops {
                // The languages stored before it are kept.
                stored
                    .copies
                    .retain(|outcome| matches!(outcome.result, CopyResult::Stored { .. }));
                fold_copy_result(&mut progress.result, stored);
                return Err(err);
            }
            tracing::warn!(
                id = %status_key(req),
                copy = %target.copy,
                error = %err,
                "a copy was not stored; it is retried in the background"
            );
            progress.first_error.get_or_insert(err);
            fold_copy_result(&mut progress.result, stored);
            if several {
                remove_scratch_dir(&copy_dir, "failed to clean a copy's scratch dir").await;
            }
            progress.next += 1;
            continue;
        }
        // Every language of the delivery is settled where the copy goes.
        progress.not_in_delivery |= stored.copies.is_empty() && target.only.is_some();
        if extra_pdf {
            copy_req.options.download_pdf = true;
            let served = &copies[..at];
            stored.written_keys.extend(
                store_extra_copy_pdf(
                    library,
                    &target.destinations,
                    served,
                    &copy_req,
                    CompanionPdf::of(fetch.companion_pdf.as_ref(), library_pdf),
                )
                .await,
            );
        }
        // Some packaging paths leave their scratch behind; a finished
        // copy's files are stored, so they go before the next copy is made
        // and several copies never hold the scratch quota together.
        if several {
            remove_scratch_dir(&copy_dir, "failed to clean a copy's scratch dir").await;
        }
        fold_copy_result(&mut progress.result, stored);
        match progress.audio {
            AudioFrom::Copy => progress.library_copies += 1,
            AudioFrom::Store => {}
        }
        progress.next += 1;
    }
    match progress.first_error.take() {
        Some(err) if !progress.any_stored() => Err(err),
        Some(_) | None => Ok(()),
    }
}

/// A delivery as the copies that hold a single stream see it.
enum DeliveredLanguages {
    /// Each language's own delivery: the copies are made once per language.
    Each(Vec<crate::languages::LanguageFetch>),
    /// They are made from the delivery as it is: one stream per file, or
    /// streams that cannot be told apart.
    Whole,
    /// The delivery's streams could not be read or copied out, for this
    /// reason: a media job that failed, or a stream the remux leaves out of
    /// every file. A copy is made from the default stream, and the
    /// safety-net `original` copy keeps the others.
    Unread(String),
}

/// The delivery as each language's single-stream copies see it
/// ([`crate::languages`]).
async fn language_fetches_for(
    req: &AcquireRequest,
    fetch: &PlainFetch,
    work_dir: &Path,
) -> DeliveredLanguages {
    let media = req.library_copies.media();
    let Some(files) = crate::languages::delivered_files(&media, fetch).await else {
        return DeliveredLanguages::Unread("the delivered audio streams could not be read".into());
    };
    let Some(plans) = crate::languages::plan_languages(&files, &req.options.languages) else {
        return DeliveredLanguages::Whole;
    };
    tracing::info!(
        id = %status_key(req),
        languages = ?plans.iter().map(|plan| plan.language.as_deref()).collect::<Vec<_>>(),
        "a delivery has several audio streams; single-stream copies are made per language"
    );
    let dir = work_dir.join("streams");
    match crate::languages::language_fetches(&media, fetch, &plans, &dir).await {
        Ok(by_language) => DeliveredLanguages::Each(by_language),
        Err(err) => {
            tracing::warn!(
                id = %status_key(req),
                error = %err,
                "a stream could not be copied out; single-stream copies use the default stream"
            );
            remove_scratch_dir(&dir, "failed to clean the streams scratch dir").await;
            DeliveredLanguages::Unread(err.to_string())
        }
    }
}

/// Stores one copy that holds a single stream once per language in
/// `by_language`, each from that language's delivery, named for it
/// (`<language>`) and recorded in it (`copy_language`), folding the
/// results as one copy's.
///
/// A language that fails is recorded as failed and the next is made, so
/// only it is retried. A language settled on a destination is not written
/// there again.
///
/// # Arguments
///
/// * `written` - The destinations the copy is written to.
/// * `stop_at_media` - Whether audio that does not package ends the
///   attempt, for the caller to ask the store for its own.
///
/// # Returns
///
/// The languages stored and each one's outcomes, with the first failure
/// when none was stored or when the attempt was stopped.
#[allow(clippy::too_many_arguments)] // One step of `store_copies_from`, sharing its state.
async fn store_copy_per_language(
    library: &LibraryStore,
    target: &CopyTarget,
    written: &[DestinationId],
    copy_req: &AcquireRequest,
    copy_dir: &Path,
    by_language: &[crate::languages::LanguageFetch],
    library_pdf: Option<&Path>,
    delivered: Option<&crate::file_evidence::Delivered>,
    stop_at_media: bool,
    audio: AudioFrom,
) -> CopyAttempt {
    let mut result: Option<AcquireResult> = None;
    let mut first_error = None;
    for (at, language) in by_language.iter().enumerate() {
        let spoken = language.language.as_deref();
        let written: Vec<DestinationId> = written
            .iter()
            .filter(|id| !target.is_settled(id, spoken))
            .cloned()
            .collect();
        if written.is_empty() {
            continue;
        }
        let mut one = copy_req.clone();
        one.write_destinations = Some(written.clone());
        one.options.stream_language.clone_from(&language.language);
        one.options
            .audio_language
            .clone_from(&language.audio_language);
        // The companion PDF is one file for every language, and the
        // edition's chapter claims are the first language's.
        if at > 0 {
            one.options.download_pdf = false;
            one.options.alternate_language = true;
        }
        let dir = copy_dir.join(format!("language-{at}"));
        let stored = match tokio::fs::create_dir_all(&dir).await {
            Ok(()) => {
                target.language.set(spoken);
                // Boxed: the packaging future is large, and an acquire
                // already runs deep in its caller's stack.
                let stored = boxed(|| {
                    store_plain_fetch(
                        library,
                        &target.destinations,
                        &one,
                        &dir,
                        language.fetch.clone(),
                        library_pdf,
                        delivered,
                        // Languages may share the delivered file.
                        FetchedFiles::Kept,
                        audio,
                    )
                })
                .await;
                target.language.set(None);
                stored
            }
            Err(err) => Err(err.into()),
        };
        remove_scratch_dir(&dir, "failed to clean a language's scratch dir").await;
        let attempt = CopyAttempt::of(target, &written, spoken, copy_req, stored);
        fold_copy_result(&mut result, attempt.result);
        if let Some(err) = attempt.error {
            if is_cancelled(copy_req) || (stop_at_media && matches!(err, AcquireError::Media(_))) {
                return CopyAttempt {
                    result: result.unwrap_or_else(|| no_copy_stored(copy_req, Vec::new())),
                    error: Some(err),
                };
            }
            tracing::warn!(
                id = %status_key(copy_req),
                copy = %target.copy,
                language = spoken,
                error = %err,
                "a copy in one language was not stored; it is retried in the background"
            );
            first_error.get_or_insert(err);
        }
    }
    let result = result.unwrap_or_else(|| no_copy_stored(copy_req, Vec::new()));
    CopyAttempt {
        error: first_error.filter(|_| result.storage_key.is_empty()),
        result,
    }
}

/// Removes what an acquire of several copies left in scratch: the work
/// directory with the download every copy was made from. With one copy
/// the work directory is the copy's, and the caller cleans it.
async fn remove_copies_scratch(copies: &[CopyTarget], work_dir: &Path) {
    if copies.len() > 1 {
        remove_scratch_dir(work_dir, "failed to clean acquire cache dir").await;
    }
}

/// Removes `dir`, logging `what` when it exists and cannot be removed.
async fn remove_scratch_dir(dir: &Path, what: &str) {
    if let Err(err) = tokio::fs::remove_dir_all(dir).await {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(path = %dir.display(), error = %err, "{what}");
        }
    }
}

/// The acquire's result once every copy is stored: refused when no copy
/// was stored or none wrote a key (every destination that was to be
/// written refuses every copy, as with `refetch_missing` choosing a
/// destination whose copy rules take none), so an acquire never records an
/// empty storage key.
///
/// # Errors
///
/// Returns [`AcquireError::NoDestinationAccepts`] in both cases.
fn finish_copies(result: Option<AcquireResult>) -> Result<AcquireResult> {
    result
        .filter(|result| !result.storage_key.is_empty())
        .ok_or(AcquireError::NoDestinationAccepts)
}

/// Folds one stored copy's result into the acquire's: the first copy that
/// writes a key names the acquire, and every other key it writes joins its
/// written keys. A copy whose destinations were all skipped writes no key,
/// so it never names the acquire over a copy that did.
///
/// Each copy's outcome on each destination joins the acquire's.
fn fold_copy_result(result: &mut Option<AcquireResult>, stored: AcquireResult) {
    match result.as_mut() {
        None => *result = Some(stored),
        // A copy whose destinations were all skipped writes no key; the
        // first copy that does write names the acquire instead.
        Some(first) if first.storage_key.is_empty() && !stored.storage_key.is_empty() => {
            let mut stored = stored;
            stored.written_keys.append(&mut first.written_keys);
            let earlier = std::mem::take(&mut first.copies);
            merge_copy_outcomes(&mut stored.copies, earlier);
            *first = stored;
        }
        Some(first) => {
            if !stored.storage_key.is_empty() {
                first.written_keys.push(stored.storage_key);
            }
            first.written_keys.extend(stored.written_keys);
            merge_copy_outcomes(&mut first.copies, stored.copies);
        }
    }
}

/// Adds `more` to `outcomes`, one outcome per copy and destination: a copy
/// already listed for a destination keeps its outcome there unless `more`
/// failed it.
fn merge_copy_outcomes(outcomes: &mut Vec<CopyOutcome>, more: Vec<CopyOutcome>) {
    for outcome in more {
        match outcomes.iter_mut().find(|known| {
            known.destination == outcome.destination && known.label() == outcome.label()
        }) {
            Some(known) => {
                if matches!(outcome.result, CopyResult::Failed { .. }) {
                    *known = outcome;
                }
            }
            None => outcomes.push(outcome),
        }
    }
}

/// Refuses an acquire whose copies would share a folder: two copies whose
/// planned title folders meet, on one destination or across several.
///
/// Each copy beside the main output sits under a folder named after it,
/// so this holds unless a destination's own template copies a label, or a
/// tight path limit shortens two labels alike. Two copies sharing a folder
/// would overwrite each other's files, and the library could no longer
/// tell the main copy's files from another copy's by their key, so the
/// acquire stops before anything is stored.
///
/// # Errors
///
/// Returns [`AcquireError::Other`] naming the folder and both copies.
async fn check_copy_folders(
    library: &LibraryStore,
    copies: &[&CopyTarget],
    req: &AcquireRequest,
) -> Result<()> {
    if copies.len() < 2 {
        return Ok(());
    }
    let mut owners: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (at, target) in copies.iter().enumerate() {
        for dest in &target.destinations.items {
            let copy_req = request_for_destination(req, dest);
            for folder in planned_title_folders(library, &copy_req).await {
                let owner = *owners.entry(folder.clone()).or_insert(at);
                if owner != at {
                    return Err(AcquireError::Other(anyhow::anyhow!(
                        "the copies {} and {} would share the folder `{folder}` \
                         (destination {}); give the destinations templates or path \
                         limits that keep each copy's folder apart",
                        copies[owner].copy,
                        target.copy,
                        dest.id
                    )));
                }
            }
        }
    }
    Ok(())
}

/// True when every copy the request makes keeps the files as the store
/// delivered them (`original`), so nothing is decoded or repackaged.
fn keeps_delivered(req: &AcquireRequest) -> bool {
    req.options
        .copies_to_make()
        .iter()
        .all(|copy| copy.format == bookclerk_config::CopyFormat::Original)
}

/// True when the MP3 files at `paths` are encoded again at the request's
/// quality instead of stored as they are: the request makes MP3, the
/// library keeps several copies (`output.copies`), so each copy must hold
/// the audio its quality names, and the files are not already that audio
/// ([`already_encoded`]). A library with one copy keeps a store's MP3 as
/// delivered.
async fn reencodes_mp3(req: &AcquireRequest, paths: &[&Path]) -> bool {
    if !req.options.wants_mp3() || req.options.copies.is_empty() {
        return false;
    }
    let quality = bookclerk_config::CopyQuality::of_lame(&req.options.lame);
    let wanted = Encoded {
        codec: bookclerk_tags::AudioCodec::Mp3,
        kbps: mp3_target_kbps(&req.options.lame),
        mono: quality.is_mono(),
    };
    !already_encoded(req, paths, wanted).await
}

/// True when the Opus file at `path` is encoded again at the request's
/// quality: as for MP3 ([`reencodes_mp3`]), the library keeps several
/// copies and the file is not already that audio.
async fn reencodes_opus(req: &AcquireRequest, path: &Path) -> bool {
    if req.options.copies.is_empty() {
        return false;
    }
    let wanted = Encoded {
        codec: bookclerk_tags::AudioCodec::Opus,
        kbps: Some(u32::from(req.options.opus.kbps)),
        mono: req.options.opus.mono,
    };
    !already_encoded(req, &[path], wanted).await
}

/// The lossy audio a copy holds ([`already_encoded`]).
#[derive(Debug, Clone, Copy)]
struct Encoded {
    /// The encoding.
    codec: bookclerk_tags::AudioCodec,
    /// The average bitrate the copy's quality aims at, in kbit/s; `None`
    /// when it names none.
    kbps: Option<u32>,
    /// True when the copy is mixed down to one channel.
    mono: bool,
}

/// The average bitrate in kbit/s an MP3 at `lame`'s settings comes out
/// at: the constant rate, or the usual average of a VBR level.
fn mp3_target_kbps(lame: &bookclerk_config::LameConfig) -> Option<u32> {
    if lame.constant_bitrate || lame.target.eq_ignore_ascii_case("bitrate") {
        return Some(lame.bitrate_kbps);
    }
    // LAME's documented average rates for V0 to V9.
    const VBR_KBPS: [u32; 10] = [245, 225, 190, 175, 165, 130, 115, 100, 85, 65];
    VBR_KBPS.get(usize::from(lame.vbr_quality)).copied()
}

/// How far above a copy's bitrate audio may run and still count as that
/// copy, in percent: encoders overshoot their target a little, and
/// encoding again at the same rate only loses quality.
const ENCODED_KBPS_SLACK_PERCENT: u64 = 10;

/// True when every file at `paths` already holds the audio `wanted`
/// names, so encoding it again would only cost quality: the confined tag
/// reader finds `wanted`'s codec, one channel when `wanted` is mono, a
/// sample rate within the request's ceiling, and an average bitrate (size
/// over running time) no more than [`ENCODED_KBPS_SLACK_PERCENT`] above
/// the copy's. A file the reader cannot read, or whose running time it
/// cannot tell, is encoded.
///
/// This is how a copy already packaged elsewhere (a branch's MP3 copy, a
/// file dropped in an upload folder) is stored as it is.
async fn already_encoded(req: &AcquireRequest, paths: &[&Path], wanted: Encoded) -> bool {
    if paths.is_empty() {
        return false;
    }
    let media = req.library_copies.media();
    for path in paths {
        let Ok(meta) = tokio::fs::metadata(path).await else {
            return false;
        };
        let size = meta.len();
        let Ok(record) = media
            .read_tags(size, &bookclerk_media::FileRange::new(path))
            .await
        else {
            return false;
        };
        if record.codec() != Some(wanted.codec) {
            return false;
        }
        if wanted.mono && record.format().channels != Some(1) {
            return false;
        }
        if let Some(ceiling) = req.options.max_sample_rate {
            if record
                .format()
                .sample_rate_hz
                .is_none_or(|rate| rate > ceiling)
            {
                return false;
            }
        }
        let Some(ms) = record.duration.map(|d| d.ms).filter(|ms| *ms > 0) else {
            return false;
        };
        if let Some(kbps) = wanted.kbps {
            // Bits per millisecond is kbit/s.
            let actual = size.saturating_mul(8) / ms;
            let ceiling = u64::from(kbps) * (100 + ENCODED_KBPS_SLACK_PERCENT) / 100;
            if actual > ceiling {
                return false;
            }
        }
    }
    true
}

/// Encodes each part of `plain` to MP3 at the request's quality, under
/// `work_dir`, for a request that [`reencodes_mp3`].
///
/// # Errors
///
/// Returns the encoder's error when a part does not encode.
async fn encode_plain_parts(
    req: &AcquireRequest,
    work_dir: &Path,
    mut plain: PlainFetch,
) -> Result<PlainFetch> {
    let dir = work_dir.join("encoded");
    std::fs::create_dir_all(&dir)?;
    for (index, part) in plain.parts.iter_mut().enumerate() {
        let out = dir.join(format!("part-{index:04}.mp3"));
        encode_to_mp3(
            &part.path,
            &out,
            &req.options.lame,
            req.options.max_sample_rate,
            None,
        )
        .await?;
        part.path = out;
    }
    Ok(plain)
}

/// A copy a library offered of the request's title.
struct OfferedCopy {
    /// The copy.
    copy: Box<dyn crate::LibraryCopy>,
    /// The store the library downloaded it from.
    store: String,
    /// True when that is the title's own store.
    same_store: bool,
}

/// The languages a library-copy listing asks for, from the install's
/// `output.languages`: each in the form the library records copy
/// languages in (`spa` and `es-MX` as `es`,
/// [`bookclerk_resolve::normalize_language`], else its primary
/// subtag in lower case), once each, best first.
fn listed_languages(languages: &[bookclerk_config::OutputLanguage]) -> Vec<String> {
    let mut listed: Vec<String> = Vec::new();
    for language in languages {
        let tag = language.as_str();
        let key = bookclerk_resolve::normalize_language(tag).unwrap_or_else(|| {
            tag.split(['-', '_'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
        });
        if !key.is_empty() && !listed.contains(&key) {
            listed.push(key);
        }
    }
    listed
}

/// The copy one of the libraries the request asks
/// ([`AcquireRequest::library_copies`]) offers of its title, when the
/// library knows which store the copy came from.
async fn offered_copy(library: &LibraryStore, req: &AcquireRequest) -> Option<OfferedCopy> {
    let copies = req.library_copies.copies()?;
    let title = resolve_title(library, req).await?;
    let languages = listed_languages(&req.options.languages);
    let copy = copies
        .copy_of(LibraryCopyListing {
            store: &title.source,
            plugin_key: &title.plugin_key,
            account_id: &title.account_id,
            marketplace: &title.marketplace,
            product_id: &title.product_id,
            languages: &languages,
        })
        .await?;
    let store = copy
        .source_store()
        .map(str::trim)
        .filter(|store| !store.is_empty())?
        .to_owned();
    let same_store = from_store(Some(&store), &title.source);
    Some(OfferedCopy {
        copy,
        store,
        same_store,
    })
}

/// Downloads the copy a library offered into scratch and, for a copy from
/// the title's own store, records it as taken
/// ([`crate::LibraryCopy::taken`], before anything is stored).
///
/// A copy that cannot be downloaded whole within the scratch budget, read
/// by the confined tag reader, or recorded as taken is not used, nor is a
/// same-store copy whose audio the request's output cannot decode: what the
/// attempt left in `work_dir` is removed and the caller uses the store's
/// download.
///
/// # Returns
///
/// The copy's files, or `None` to use the store's download.
async fn take_library_copy(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
    offer: &OfferedCopy,
    cover: CopyCover,
) -> Option<LibraryFetch> {
    // The files are listed with their sizes, so their room is reserved
    // before any is fetched.
    let room = scratch_lease(library, req, work_dir);
    let dir = work_dir.join(LIBRARY_COPY_DIR);
    let media = req.library_copies.media();
    let wants = CopyWants {
        // A copy from another store replaces a download that already
        // carries the store's own PDF.
        pdf: offer.same_store && req.options.download_pdf,
        skip_cover: matches!(cover, CopyCover::Skip),
        // The store's catalog record describes the title on its own store;
        // a copy from another store replaces audio only. Clips are never
        // taken from a copy.
        metadata: offer.same_store && req.options.save_metadata_json,
    };
    let taken =
        match fetch_library_copy(offer.copy.as_ref(), &dir, room.as_ref(), &media, wants).await {
            Ok(taken) => taken,
            Err(err) => {
                tracing::warn!(
                    id = %status_key(req),
                    error = %err,
                    "the library's copy could not be taken; using the store's download"
                );
                remove_library_copy(&dir).await;
                return None;
            }
        };
    if offer.same_store {
        // A copy from the title's own store is taken without a store
        // download to compare: one whose audio the output must decode but
        // the media worker cannot (a FLAC, say) would fail at packaging, so
        // the store's download is used instead ([`output_can_decode`]).
        if !output_can_decode(req, taken.codec) {
            tracing::warn!(
                id = %status_key(req),
                codec = ?taken.codec,
                "this output cannot decode the library's copy; using the store's download"
            );
            remove_library_copy(&dir).await;
            return None;
        }
        // A node's own copy whose audio came from another store keeps
        // naming that store on the rows it writes.
        if offer.copy.stored_here() {
            if let Some(theirs) = offer
                .copy
                .probe()
                .source_store
                .filter(|theirs| !from_store(Some(theirs), &offer.store))
            {
                req.library_copies.stored_from().set(&theirs);
            }
        }
        if !record_taken(req, offer, &dir).await {
            return None;
        }
        req.library_copies
            .stored_from()
            .set_supplier(offer.copy.supplier());
        return Some(taken);
    }
    // A copy from another store is recorded by the caller, once this
    // install's own probe of the file agrees that it is the better copy.
    Some(taken)
}

/// Whether an acquire downloads the cover of a library's copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyCover {
    /// The acquire has no cover of its own.
    Take,
    /// The acquire keeps its own store download's cover.
    Skip,
}

/// True when this install could store audio like `probe` under the
/// request's output options, going by what a library says of its copy.
///
/// Output that keeps the files as delivered stores anything. Every other
/// output decodes or repackages the audio in the media worker, which must
/// open that kind of file ([`bookclerk_media::capabilities`]). The encoding
/// itself is checked on the downloaded file ([`output_can_decode`]).
fn output_can_use(req: &AcquireRequest, probe: &FileProbe) -> bool {
    keeps_delivered(req) || bookclerk_media::capabilities::reads_content_type(&probe.content_type)
}

/// True when the request's output can be made from audio encoded as
/// `codec`: any audio when the files are kept as delivered, and otherwise
/// only what the media worker decodes ([`bookclerk_media::capabilities`]).
fn output_can_decode(req: &AcquireRequest, codec: Option<bookclerk_tags::AudioCodec>) -> bool {
    keeps_delivered(req) || codec.is_some_and(bookclerk_media::capabilities::decodes)
}

/// Records the offered copy as taken, before anything of it is stored: a
/// store step that fails part way can leave the library's audio on a
/// destination, and that audio must already be known as the library's.
///
/// # Returns
///
/// False when the record could not be written; the copy's files are then
/// removed from scratch (`dir`) and it is not used.
async fn record_taken(req: &AcquireRequest, offer: &OfferedCopy, dir: &Path) -> bool {
    if let Err(err) = offer.copy.taken().await {
        tracing::warn!(
            id = %status_key(req),
            error = %err,
            "the library's copy could not be recorded as taken; using the store's download"
        );
        remove_library_copy(dir).await;
        return false;
    }
    tracing::info!(
        id = %status_key(req),
        store = %offer.store,
        "taking the copy the library holds"
    );
    true
}

/// Which audio an acquire stores after comparing its own store download
/// with a library's copy from another store.
enum Compared {
    /// The store's download: it is at least as good, or the library's
    /// copy could not be used.
    Own(PlainFetch),
    /// The library's copy.
    Library {
        /// The library's audio, with the store download's companion PDF and
        /// cover (the library's cover only when the store sent none).
        better: PlainFetch,
        /// The store's download, whole in scratch until the library's audio
        /// is stored: what is stored instead when that fails packaging.
        own: Box<PlainFetch>,
    },
}

/// The audio file of a fetch whose probe stands for the whole: the
/// single file, or the first part.
fn primary_audio(fetch: &PlainFetch) -> Option<&Path> {
    fetch
        .m4b_path
        .as_deref()
        .or_else(|| fetch.parts.first().map(|part| part.path.as_path()))
}

/// Probes `path` in the confined media worker.
///
/// # Returns
///
/// The probe and the audio's encoding (`None` when the tag reader does
/// not know it), or `None` when the file cannot be read as audio.
async fn probe_scratch_audio(
    media: &bookclerk_media::MediaPool,
    path: &Path,
) -> Option<(FileProbe, Option<bookclerk_tags::AudioCodec>)> {
    let size = tokio::fs::metadata(path).await.ok()?.len();
    let record = media
        .read_tags(size, &bookclerk_media::FileRange::new(path))
        .await
        .ok()?;
    let probe = bookclerk_media::AudioProbe::from_record(size, &record);
    Some((
        FileProbe {
            content_type: probe.content_type.to_owned(),
            bitrate_kbps: probe
                .bitrate_kbps
                .map(|kbps| kbps.min(FileProbe::MAX_BITRATE_KBPS)),
            lossless: probe.lossless,
            source_store: None,
        },
        record.codec(),
    ))
}

/// Compares the title's own store download with the copy a library holds
/// from another store, once, and keeps the better of the two
/// ([`FileProbe::is_better_than`]): lossless over lossy, then the higher
/// bitrate.
///
/// The library's copy is downloaded only when the library's own probe says
/// it is better, and replaces the store download only when this install's
/// probe of the downloaded file agrees and the request's output can use
/// that kind of audio ([`output_can_use`], [`output_can_decode`]). In every other case (equal copies,
/// a download that cannot be probed, a copy that does not arrive or cannot
/// be recorded as taken) the store download is kept.
///
/// The store's download stays in scratch beside the copy that replaces it,
/// so a copy that then fails packaging costs no second download
/// ([`store_rest_from_store`]). A copy that leaves too little scratch room
/// to be packaged beside it ([`packaging_room`]) does not replace it.
async fn replace_with_better_copy(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
    offer: &OfferedCopy,
    own: PlainFetch,
) -> Compared {
    let media = req.library_copies.media();
    let Some(own_audio) = primary_audio(&own).map(Path::to_path_buf) else {
        return Compared::Own(own);
    };
    let Some((own_probe, _)) = probe_scratch_audio(&media, &own_audio).await else {
        return Compared::Own(own);
    };
    let said = offer.copy.probe();
    if !said.is_better_than(&own_probe) || !output_can_use(req, &said) {
        tracing::debug!(
            id = %status_key(req),
            copy_store = %offer.store,
            "the library's copy from another store is no better, or this output cannot use it; keeping the store's download"
        );
        return Compared::Own(own);
    }
    let cover = if own.cover_path.is_some() {
        CopyCover::Skip
    } else {
        CopyCover::Take
    };
    let Some(taken) = take_library_copy(library, req, work_dir, offer, cover).await else {
        return Compared::Own(own);
    };
    let dir = work_dir.join(LIBRARY_COPY_DIR);
    let theirs = match primary_audio(&taken.fetch) {
        Some(path) => probe_scratch_audio(&media, path).await,
        None => None,
    };
    // The encoding check covers every audio file of the copy: a copy in
    // parts whose later part the output cannot decode keeps the store's
    // download, as a copy from the title's own store would.
    if !theirs.is_some_and(|(theirs, codec)| {
        theirs.is_better_than(&own_probe)
            && output_can_use(req, &theirs)
            && output_can_decode(req, codec)
            && output_can_decode(req, taken.codec)
    }) {
        tracing::warn!(
            id = %status_key(req),
            copy_store = %offer.store,
            "the library's copy is not the better copy it was said to be; keeping the store's download"
        );
        remove_library_copy(&dir).await;
        return Compared::Own(own);
    }
    // Both downloads are in scratch now. If another job took the room
    // meanwhile, the copy goes and the store's download stays.
    if let Err(err) = enforce_work_dir_quota(library, req, work_dir).await {
        tracing::warn!(
            id = %status_key(req),
            error = %err,
            "no scratch room for the library's copy; keeping the store's download"
        );
        remove_library_copy(&dir).await;
        return Compared::Own(own);
    }
    let (needed, room) = (
        packaging_room(&dir).await,
        remaining_for_new_file(library, req, work_dir).await,
    );
    if !room.is_ok_and(|room| room >= needed) {
        tracing::warn!(
            id = %status_key(req),
            needed,
            "no scratch room to package the library's copy beside the store's download; keeping the store's download"
        );
        remove_library_copy(&dir).await;
        return Compared::Own(own);
    }
    if !record_taken(req, offer, &dir).await {
        return Compared::Own(own);
    }
    let stored_from = req.library_copies.stored_from();
    stored_from.set(&offer.store);
    stored_from.set_supplier(offer.copy.supplier());
    // Only the audio is replaced: the store's cover stays, and the
    // library's (downloaded only then) stands in when the store sent none.
    let mut better = taken.fetch;
    if own.cover_path.is_some() {
        better.cover_path.clone_from(&own.cover_path);
    }
    better.companion_pdf.clone_from(&own.companion_pdf);
    // The store's records describe the title, whichever audio is kept.
    better.store_records = own.store_records.clone();
    Compared::Library {
        better,
        own: Box::new(own),
    }
}

/// Bytes packaging the library's copy in `dir` may add to scratch: the
/// audio joined or repackaged into one file, and that file encoded or
/// tagged into a second, each about as large as the copy.
async fn packaging_room(dir: &Path) -> u64 {
    dir_size(dir).await.saturating_mul(2)
}

/// Removes what a library copy left in scratch, so the store's download
/// is packaged with only its own files.
async fn remove_library_copy(dir: &Path) {
    if let Err(err) = tokio::fs::remove_dir_all(dir).await {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %err, "could not remove the library copy from scratch");
        }
    }
}

/// What the files `fetch` delivered say ([`crate::file_evidence::read_delivered`]),
/// read before any copy rewrites them, under the source id of `title`'s
/// store product.
async fn read_delivery(
    library: &LibraryStore,
    req: &AcquireRequest,
    title: &bookclerk_library::AcquireTitle,
    fetch: &PlainFetch,
) -> crate::file_evidence::Delivered {
    let paths: Vec<&Path> = match fetch.m4b_path.as_deref() {
        Some(m4b) => vec![m4b],
        None => fetch.parts.iter().map(|part| part.path.as_path()).collect(),
    };
    let product = if title.product_id.is_empty() {
        req.asin.as_str()
    } else {
        title.product_id.as_str()
    };
    crate::file_evidence::read_delivered(
        &req.library_copies.media(),
        library,
        &paths,
        fetch.cover_path.as_deref(),
        crate::file_evidence::delivery_source_id(&title.plugin_key, product),
    )
    .await
}

/// Whether the files an acquire fetched are needed after the copy being
/// made of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchedFiles {
    /// Another copy is made from them, or was: a destination on the same
    /// disk may hold them as hard links, which a change in place would
    /// change too.
    Kept,
    /// No other copy is.
    LastUse,
}

impl FetchedFiles {
    /// What copy `at` of a plan may do with the files, where `applies` says
    /// of each copy whether it is made: one that is may read them even when
    /// it turns out to have nothing to write.
    fn of_copy(at: usize, applies: impl Iterator<Item = bool>) -> Self {
        let mut others = applies.enumerate().filter(|(other, _)| *other != at);
        if others.any(|(_, applies)| applies) {
            Self::Kept
        } else {
            Self::LastUse
        }
    }
}

/// The file to write tags into, on its way to `output` in `work_dir`:
/// `audio` itself to be copied there, or `output` when `audio` was moved.
///
/// Tags are written into a copy, so that a file whose tags cannot be
/// written is stored as it was, and a retry finds the download whole. A
/// copy needs as much room again as the audio, which a long book may not
/// have left in the scratch quota: `audio` that `may_move` (nothing else
/// reads it) is then renamed to `output` and tagged in place, along with
/// its reservation when it lies in the title's resume folder. A failed
/// write of tags is then a failure of the copy.
async fn tagging_input(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
    audio: &Path,
    output: &Path,
    may_move: bool,
) -> PathBuf {
    if !may_move || req.temp_quota_bytes.is_none() {
        return audio.to_path_buf();
    }
    let Ok(size) = tokio::fs::metadata(audio).await.map(|meta| meta.len()) else {
        return audio.to_path_buf();
    };
    // The reservation is the whole work directory's, also for a copy made in
    // a folder of its own inside it.
    let work_dir = reserved_folder(req, work_dir);
    let work_dir = work_dir.as_path();
    // Room that cannot be read is treated as room there is: the stage's own
    // check then decides.
    if remaining_for_new_file(library, req, work_dir)
        .await
        .unwrap_or(u64::MAX)
        >= size
    {
        return audio.to_path_buf();
    }
    let resume_dir = resume_dir_for(req);
    let from_resume = audio.starts_with(&resume_dir);
    // The room follows the file: taken for the work directory before the
    // file arrives there, given back by the resume folder right away.
    if let Some(job_id) = req.job_id.as_deref().filter(|_| from_resume) {
        let left = dir_size(&resume_dir).await.saturating_sub(size);
        let held = dir_size(work_dir).await.saturating_add(size);
        let moved = async {
            library
                .reserve_job_temp_path(job_id, &work_dir.to_string_lossy(), held, u64::MAX)
                .await?;
            library
                .reserve_job_temp_path(job_id, &resume_dir.to_string_lossy(), left, u64::MAX)
                .await
        };
        if let Err(err) = moved.await {
            tracing::warn!(id = %status_key(req), error = %err, "could not move a download's scratch reservation");
            return audio.to_path_buf();
        }
    }
    match tokio::fs::rename(audio, output).await {
        Ok(()) => {
            tracing::info!(
                id = %status_key(req),
                bytes = size,
                "scratch is short; writing tags into the downloaded audio itself"
            );
            output.to_path_buf()
        }
        Err(err) => {
            tracing::warn!(id = %status_key(req), error = %err, "could not move the audio to tag; copying it");
            audio.to_path_buf()
        }
    }
}

/// Packages or stores a source `PlainFetch` according to output options and chapter overlay.
///
/// `fetched` says whether the delivered files are needed again; when they
/// are not and scratch is short, their audio may be used up
/// ([`tagging_input`]). `audio` says whose files they are: a stored copy's
/// single MP3 or Opus file bound for one file of the same kind keeps its
/// audio as it is, and a chapter overlay is written into it as tags.
///
/// # Errors
///
/// Returns the failure of the packaging, of writing tags into audio that
/// was used up, or of storing the files.
#[allow(clippy::too_many_arguments)] // One copy's inputs, each read by a different step.
async fn store_plain_fetch(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    work_dir: &Path,
    plain: PlainFetch,
    library_pdf: Option<&Path>,
    delivered: Option<&crate::file_evidence::Delivered>,
    fetched: FetchedFiles,
    audio: AudioFrom,
) -> Result<AcquireResult> {
    let want_mp3 = req.options.wants_mp3();
    let want_opus = req.options.wants_opus();
    let multi = plain.parts.len() > 1;
    let audible_overlay_possible = plain_source_has_audible_asin(library, req).await;
    let title = resolve_title(library, req).await;
    // A later language's recording may run to other timings: the
    // edition's chapter claims stay the first language's.
    let edition_id = title
        .as_ref()
        .filter(|_| !req.options.alternate_language)
        .map(|t| t.edition_id.clone());
    // What the delivered files say is read before anything rewrites them;
    // it is checked against the listing only for the edition's language.
    // A caller making several copies reads the delivery once, before a
    // language's copy extracts one stream from it (which drops the
    // chapter track), and hands it in as `delivered`.
    let delivered = match (edition_id.as_deref(), title.as_ref(), delivered) {
        (Some(_), _, Some(read)) => Some(read.clone()),
        (Some(_), Some(title), None) => Some(read_delivery(library, req, title, &plain).await),
        _ => None,
    };
    let mut evidence = ChapterEvidence {
        plugin_key: title
            .as_ref()
            .map(|t| t.plugin_key.clone())
            .unwrap_or_default(),
        listing: (!plain.chapters.is_empty()).then(|| (plain.chapters.clone(), plain.chapter_kind)),
        runtime_ms: parts_runtime_ms(&plain.parts),
        delivered,
        listed_runtime_ms: title
            .as_ref()
            .and_then(|t| t.length_minutes)
            .and_then(|minutes| u64::try_from(minutes).ok())
            .filter(|minutes| *minutes > 0)
            .map(|minutes| minutes.saturating_mul(60_000)),
        listed_language: title.as_ref().and_then(|t| t.language.clone()),
        ..ChapterEvidence::default()
    };

    // No-op output: keep store-delivered bytes (no remux/transcode).
    if req.options.is_noop_output() {
        if let Some(edition_id) = edition_id.as_deref() {
            record_chapter_claims(library, edition_id, &evidence).await;
        }
        if multi {
            return store_plain_parts(library, destinations, req, work_dir, plain, library_pdf)
                .await;
        }
        let path = plain
            .m4b_path
            .clone()
            .or_else(|| plain.parts.first().map(|p| p.path.clone()))
            .ok_or_else(|| {
                AcquireError::Other(anyhow::anyhow!(
                    "source `{}` returned no audio for {}",
                    req.source,
                    req.asin
                ))
            })?;
        let path = fixup_passthrough(library, req, work_dir, path, &plain, fetched).await?;
        return store_plain_parts(
            library,
            destinations,
            req,
            work_dir,
            PlainFetch {
                parts: vec![bookclerk_source::PlainAudioPart {
                    path,
                    title: None,
                    duration_ms: None,
                }],
                m4b_path: None,
                cover_path: plain.cover_path,
                chapters: plain.chapters,
                chapter_kind: bookclerk_source::ChapterKind::Unknown,
                companion_pdf: plain.companion_pdf,
                store_records: plain.store_records,
                timeline_cut: plain.timeline_cut,
            },
            library_pdf,
        )
        .await;
    }

    // Multi-part "split by chapter" without enrichment: store parts as-is.
    // When an Audible ASIN enrichment is available, package first so we can embed /
    // split by the literary chapter tree instead of track-boundary placeholders.
    if multi && req.options.wants_split_by_chapter() && !audible_overlay_possible {
        if let Some(edition_id) = edition_id.as_deref() {
            record_chapter_claims(library, edition_id, &evidence).await;
        }
        let paths: Vec<&Path> = plain.parts.iter().map(|part| part.path.as_path()).collect();
        let plain = if reencodes_mp3(req, &paths).await {
            encode_plain_parts(req, work_dir, plain).await?
        } else {
            plain
        };
        return store_plain_parts(library, destinations, req, work_dir, plain, library_pdf).await;
    }

    // A single file bound for MP3 or Opus is packaged into M4B only when an
    // Audible chapter overlay needs one timeline. Look the overlay up first,
    // so a book with none keeps its file instead of being decoded and
    // encoded twice for nothing (#680).
    // A split by chapter cuts an M4B, so a file that will be split is
    // packaged whatever its format.
    let splits_store_chapters = req.options.wants_split_by_chapter() && plain.chapters.len() > 1;
    let single_lossy_part = plain.m4b_path.is_none()
        && plain.parts.len() == 1
        && (want_mp3 || want_opus)
        && !splits_store_chapters;
    // The overlay looked up early, with the duration it was scaled to.
    let mut early_overlay = None;
    if single_lossy_part && audible_overlay_possible {
        let plain_duration =
            audio_duration_ms(&req.library_copies.media(), &plain.parts[0].path).await;
        early_overlay = Some((
            plain_duration,
            overlay_audible_chapters_for_plain(library, req, plain_duration).await,
        ));
    }
    // A store's file is packaged so that the overlay lands on one exact
    // timeline before the only encode. A stored copy was encoded for its
    // output already: packaging it would lose another generation, so the
    // overlay goes into the file as it is. Only a split by chapter still
    // needs the M4B it cuts.
    let keeps_single_file = !audible_overlay_possible
        || match (&early_overlay, audio) {
            (Some((_, None)), _) => true,
            (_, AudioFrom::Copy) => !req.options.wants_split_by_chapter(),
            (_, AudioFrom::Store) => false,
        };

    let mut chapters = plain.chapters.clone();
    let mut replace_chapters = false;
    let mut acquired_path = if let Some(m4b) = plain.m4b_path.clone() {
        m4b
    } else if plain.parts.is_empty() {
        return Err(AcquireError::Other(anyhow::anyhow!(
            "source `{}` returned no audio for {}",
            req.source,
            req.asin
        )));
    } else if single_lossy_part && keeps_single_file {
        plain.parts[0].path.clone()
    } else {
        // Package MP3/M4A part(s) into M4B (single-file M4B target, multi→single, or
        // Audible chapter overlay that needs a contiguous timeline before chapter split).
        let titles: Vec<String> = plain
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                p.title
                    .clone()
                    .unwrap_or_else(|| format!("Chapter {}", i + 1))
            })
            .collect();
        let out = work_dir.join(format!("{}.m4b", status_key(req)));
        let packaged = package_m4b_from_mp3(PackageM4bRequest {
            parts: plain.parts.iter().map(|p| p.path.clone()).collect(),
            output: out,
            chapter_titles: titles,
            // Only an M4B output keeps the source codec; an MP3 or Opus
            // output decodes this file again, so it gets AAC it can read.
            keep_codec: req.options.keep_codec_in_m4b
                && req.options.effective_output() == bookclerk_config::OutputFormat::EnrichedM4b,
        })
        .await?;
        if chapters.is_empty() {
            if multi {
                evidence.part_names = Some(packaged.chapters.clone());
            }
            chapters = packaged.chapters;
            // One file's own chapters outlive its packaging, in place of the
            // single chapter named after the part. They are recorded as the
            // file's already.
            if let [part] = plain.parts.as_slice() {
                let own = crate::file_evidence::packaged_chapters_of(
                    &part.path,
                    packaged.track,
                    audio_duration_ms(&req.library_copies.media(), &packaged.output).await,
                )
                .await;
                if let Some(own) = own {
                    chapters = own;
                    replace_chapters = true;
                }
            }
        }
        packaged.output
    };
    let media = req.library_copies.media();
    evidence.runtime_ms = audio_duration_ms(&media, &acquired_path)
        .await
        .or(evidence.runtime_ms);

    // Store track markers (Chirp/Libro) are not literary chapters. When the row
    // has an enriched Audible ASIN, overlay Audible's chapter tree and shift
    // timestamps past Audible brand intro/outro (absent from plain audio).
    let mut catalog = PlainAudibleCatalog::default();
    let mut plain_chapter_tree: Option<Value> = None;
    if audible_overlay_possible {
        let plain_duration = audio_duration_ms(&media, &acquired_path).await;
        catalog = fetch_plain_catalog_overlay(library, req, work_dir).await;
        // The early overlay stands only when it was scaled to the duration
        // of the audio it now lands on (packaging may change it).
        let overlay = match early_overlay {
            Some((duration, found)) if duration == plain_duration => found,
            _ => overlay_audible_chapters_for_plain(library, req, plain_duration).await,
        };
        if let Some((overlaid, tree, found)) = overlay {
            evidence.provider = Some(found);
            let audible_asin = resolve_title(library, req)
                .await
                .and_then(|t| t.asin.clone());
            tracing::info!(
                id = %status_key(req),
                source = %req.source,
                audible_asin = ?audible_asin,
                chapters = overlaid.len(),
                plain_duration_ms = ?plain_duration,
                "overlaying Audible chapter tree onto plain audio"
            );
            // Local ±5s speech-band snap: cheap (decode only small windows),
            // places markers up to 2s before the spoken-title onset without
            // crossing prior vocal energy (helps with music beds too).
            let aligned = align_chapter_starts_async(
                &acquired_path,
                &overlaid,
                ChapterAlignOptions::default(),
            )
            .await;
            let mut start_map = std::collections::HashMap::new();
            for ((_, old), (_, new)) in overlaid.iter().zip(aligned.iter()) {
                start_map.insert(*old, *new);
            }
            plain_chapter_tree = Some(apply_start_map_to_chapter_tree(&tree, &start_map));
            evidence.processed.clone_from(&plain_chapter_tree);
            chapters = aligned;
            replace_chapters = true;
        }
    }

    let flat_chapters: Vec<FlatChapter> = chapters
        .iter()
        .map(|(title, start_ms)| FlatChapter {
            title: title.clone(),
            start_ms: *start_ms,
        })
        .collect();
    let will_split = req.options.wants_split_by_chapter() && flat_chapters.len() > 1;

    if want_mp3 && !will_split {
        let ext = acquired_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !ext.eq_ignore_ascii_case("mp3") || reencodes_mp3(req, &[&acquired_path]).await {
            let mut mp3_out = work_dir.join(format!("{}.mp3", status_key(req)));
            if mp3_out == acquired_path {
                mp3_out = work_dir.join(format!("{}.encoded.mp3", status_key(req)));
            }
            encode_to_mp3(
                &acquired_path,
                &mp3_out,
                &req.options.lame,
                req.options.max_sample_rate,
                None,
            )
            .await?;
            acquired_path = mp3_out;
        }
    }
    if want_opus {
        // Like MP3 (`reencodes_mp3`): a store's Opus file is kept as
        // delivered unless the library keeps several copies, which must
        // each hold the audio their quality names, and it is not already
        // that audio.
        let ext = acquired_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !ext.eq_ignore_ascii_case("opus") || reencodes_opus(req, &acquired_path).await {
            let mut opus_out = work_dir.join(format!("{}.opus", status_key(req)));
            if opus_out == acquired_path {
                opus_out = work_dir.join(format!("{}.encoded.opus", status_key(req)));
            }
            encode_to_opus(
                &acquired_path,
                &opus_out,
                OpusEncodeOptions {
                    bitrate_kbps: req.options.opus.kbps,
                    mono: req.options.opus.mono,
                },
                None,
            )
            .await?;
            acquired_path = opus_out;
        }
    }

    let ext = if will_split && want_mp3 {
        "mp3".to_string()
    } else {
        acquired_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_else(|| fallback_audio_ext(&req.options))
            .to_string()
    };

    // Prefer Audible catalog cover when enrichment matched an ASIN.
    let cover_path = catalog.cover_path.clone().or(plain.cover_path.clone());
    if writes_tags(req) && !will_split {
        let fixed = work_dir.join(format!("{}.fixed.{}", status_key(req), ext));
        // Audio this packaging made is its own to move.
        let delivered_file = plain.m4b_path.as_ref() == Some(&acquired_path)
            || plain.parts.iter().any(|part| part.path == acquired_path);
        let may_move = fetched == FetchedFiles::LastUse || !delivered_file;
        let input = tagging_input(library, req, work_dir, &acquired_path, &fixed, may_move).await;
        let used_up = input == fixed;
        match fixup_audiobook(tags_to_write(
            req,
            build_fixup_request(
                library,
                req,
                input,
                fixed,
                cover_path.clone(),
                chapters,
                None,
                replace_chapters,
                &catalog,
            )
            .await,
        ))
        .await
        {
            Ok(outcome) => acquired_path = outcome.output,
            // The audio was tagged in place: what is left of it is not
            // known to be whole.
            Err(err) if used_up => return Err(err.into()),
            Err(err) => {
                tracing::warn!(
                    id = %status_key(req),
                    error = %err,
                    "metadata fixup failed; storing pre-fixup audio"
                );
            }
        }
    }

    let stored_keys = if will_split {
        let total_ms = audio_duration_ms(&media, &acquired_path)
            .await
            .or_else(|| {
                flat_chapters
                    .last()
                    .map(|c| c.start_ms.saturating_add(600_000))
            })
            .unwrap_or(3_600_000);
        let split_dir = work_dir.join("chapters");
        let split_chapters = split_audio_by_chapters(
            &acquired_path,
            &split_dir,
            &flat_chapters,
            total_ms,
            &req.options,
        )
        .await?;
        let mut prepared = Vec::new();
        for (idx, ch) in split_chapters.into_iter().enumerate() {
            let mut chapter_path = ch.path;
            let mut chapter_ext = "m4b".to_string();
            if want_mp3 {
                let mp3_path = chapter_path.with_extension("mp3");
                encode_to_mp3(
                    &chapter_path,
                    &mp3_path,
                    &req.options.lame,
                    req.options.max_sample_rate,
                    None,
                )
                .await?;
                chapter_path = mp3_path;
                chapter_ext = "mp3".to_string();
            }
            if writes_tags(req) {
                let fixed = chapter_path.with_extension(format!("fixed.{}", ext));
                let chapter_chapters = vec![(ch.title.clone(), 0u64)];
                match fixup_audiobook(tags_to_write(
                    req,
                    build_fixup_request(
                        library,
                        req,
                        chapter_path.clone(),
                        fixed.clone(),
                        cover_path.clone(),
                        chapter_chapters,
                        Some(format!("{} — {}", req.title, ch.title)),
                        true,
                        &catalog,
                    )
                    .await,
                ))
                .await
                {
                    Ok(outcome) => chapter_path = outcome.output,
                    Err(err) => {
                        tracing::warn!(
                            id = %status_key(req),
                            chapter = idx + 1,
                            error = %err,
                            "chapter metadata fixup failed"
                        );
                    }
                }
            }
            prepared.push(PreparedAudioFile {
                path: chapter_path,
                title: ch.title,
                ext: chapter_ext,
            });
        }
        store_prepared_audio_files(
            library,
            destinations,
            req,
            &prepared,
            AudioKeyPlan::SplitChapters,
        )
        .await?
    } else {
        let prepared = [PreparedAudioFile {
            path: acquired_path.clone(),
            title: req.title.clone(),
            ext: ext.clone(),
        }];
        store_prepared_audio_files(library, destinations, req, &prepared, AudioKeyPlan::Single)
            .await?
    };

    if let Some(cover) = cover_path.as_ref() {
        for stored in &stored_keys.keys {
            if let Some(dest) = destinations.destination(&stored.id) {
                let dest_req = request_for_destination(req, dest);
                if dest_req.options.download_cover {
                    let cover_key = sidecar_key(&stored.key, "jpg");
                    let asin_str = object_asin_for(library, &dest_req).await;
                    let meta =
                        sidecar_meta(asin_str.as_str(), &dest_req.title, "image/jpeg", cover).await;
                    if let Err(err) = dest.backend.put_file(&cover_key, cover, meta).await {
                        tracing::warn!(id = %status_key(req), error = %err, "cover store failed");
                    }
                }
            }
        }
    }

    let record_keys = store_record_sidecars(
        library,
        destinations,
        req,
        &stored_keys.keys,
        &plain.store_records,
    )
    .await;

    // Flat sidecars for players/tools that ignore embedded Nero/QuickTime chapters;
    // also persist the provider's nested chapter tree (timestamp-adjusted) when available.
    for stored in &stored_keys.keys {
        if let Some(dest) = destinations.destination(&stored.id) {
            let dest_req = request_for_destination(req, dest);
            let asin_str = object_asin_for(library, &dest_req).await;
            store_flat_chapter_sidecars(
                dest.backend.as_ref(),
                &dest_req,
                &stored.key,
                work_dir,
                &flat_chapters,
                asin_str.as_str(),
            )
            .await;
            if let Some(tree) = plain_chapter_tree.as_ref() {
                let asin_str2 = object_asin_for(library, &dest_req).await;
                store_chapter_tree_sidecar(
                    dest.backend.as_ref(),
                    &dest_req,
                    &stored.key,
                    work_dir,
                    tree,
                    asin_str2.as_str(),
                )
                .await;
            }
        }
    }

    let mut written_keys = stored_keys.all_keys();
    written_keys.extend(record_keys);
    written_keys.extend(
        store_companion_pdf_sidecars(
            library,
            destinations,
            req,
            CompanionPdf::of(plain.companion_pdf.as_ref(), library_pdf),
        )
        .await,
    );

    if let Err(err) = tokio::fs::remove_dir_all(work_dir).await {
        tracing::warn!(
            path = %work_dir.display(),
            error = %err,
            "failed to clean acquire cache dir"
        );
    }

    if let Some(edition_id) = edition_id.as_deref() {
        record_chapter_claims(library, edition_id, &evidence).await;
    }

    Ok(AcquireResult {
        asin: req.asin.clone(),
        storage_key: stored_keys.primary_key.clone(),
        written_keys,
        matched_existing: false,
        from_library: false,
        store_fetches: 0,
        copies: stored_keys.copies(),
    })
}

/// Stores the store's own records of the title beside the audio on each
/// destination that asked for them: the catalog record as
/// `<name>.metadata.json` (`save_metadata_json`) and the account's clips and
/// bookmarks as `<name>.clips.json` (`download_clips_bookmarks`).
///
/// The files are stored as the guest wrote them, never parsed. A failed
/// write is logged and never fails the acquire, as for the cover.
///
/// # Arguments
///
/// * `library` - The library, for the object's ASIN.
/// * `destinations` - Where the audio went.
/// * `req` - The acquire.
/// * `stored_keys` - The audio's key on each destination.
/// * `records` - The files the guest handed back.
///
/// # Returns
///
/// The keys written, for the acquire's `written_keys`; a disabled or failed
/// write adds none.
async fn store_record_sidecars(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    stored_keys: &[DestinationStoredKey],
    records: &bookclerk_source::StoreRecords,
) -> Vec<String> {
    let mut written = Vec::new();
    if records.catalog_record.is_none() && records.annotations.is_none() {
        return written;
    }
    for stored in stored_keys {
        let Some(dest) = destinations.destination(&stored.id) else {
            continue;
        };
        let dest_req = request_for_destination(req, dest);
        let wanted = [
            (
                records.catalog_record.as_deref(),
                dest_req.options.save_metadata_json,
                "metadata.json",
            ),
            (
                records.annotations.as_deref(),
                dest_req.options.download_clips_bookmarks,
                "clips.json",
            ),
        ];
        for (path, on, suffix) in wanted {
            let Some(path) = path.filter(|_| on) else {
                continue;
            };
            let key = sidecar_key(&stored.key, suffix);
            let asin_str = object_asin_for(library, &dest_req).await;
            let meta =
                sidecar_meta(asin_str.as_str(), &dest_req.title, "application/json", path).await;
            match dest.backend.put_file(&key, path, meta).await {
                Ok(()) => written.push(key),
                Err(err) => {
                    tracing::warn!(id = %status_key(req), key, error = %err, "store record sidecar failed");
                }
            }
        }
    }
    written
}

/// The store file at `path` with the title's tags, cover and the store's
/// chapters (`plain`) embedded, in its own container and without encoding
/// it, when the request asks for it ([`DownloadOptions::fixup_passthrough`]
/// with `fixup_metadata`); otherwise, or when the fixup fails, `path` as
/// it is.
///
/// A library reads chapters only from the audio it is offered, so the
/// store's audio a branch offers carries the chapters the branch's own
/// packaging would embed. An Audible chapter overlay is left to the
/// library's acquire, which looks it up itself.
///
/// # Errors
///
/// Returns the fixup's failure when it used the store's file up
/// ([`tagging_input`]).
///
/// [`DownloadOptions::fixup_passthrough`]: bookclerk_source::DownloadOptions::fixup_passthrough
async fn fixup_passthrough(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
    path: PathBuf,
    plain: &PlainFetch,
    fetched: FetchedFiles,
) -> Result<PathBuf> {
    if !(req.options.fixup_passthrough && req.options.fixup_metadata) {
        return Ok(path);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp3")
        .to_string();
    let fixed = work_dir.join(format!("{}.delivered.{ext}", status_key(req)));
    let may_move = fetched == FetchedFiles::LastUse;
    let input = tagging_input(library, req, work_dir, &path, &fixed, may_move).await;
    let used_up = input == fixed;
    let request = build_fixup_request(
        library,
        req,
        input,
        fixed,
        plain.cover_path.clone(),
        plain.chapters.clone(),
        None,
        false,
        &PlainAudibleCatalog::default(),
    )
    .await;
    match fixup_audiobook(request).await {
        Ok(outcome) => Ok(outcome.output),
        Err(err) if used_up => Err(err.into()),
        Err(err) => {
            tracing::warn!(
                id = %status_key(req),
                error = %err,
                "metadata fixup of the store's audio failed; storing it as delivered"
            );
            Ok(path)
        }
    }
}

/// The store's audio parts with their tags fixed up and each part's
/// share of the store's chapters embedded, for the destination that keeps
/// the store's audio to offer it (`fixup_passthrough`): a library that
/// takes the parts reads their chapters from their tags only, so the
/// chapters must travel in them. Each part is tagged as
/// [`fixup_passthrough`] tags one file; a part whose fixup fails keeps
/// its delivered file. A part of one language's copy
/// ([`bookclerk_source::DownloadOptions::audio_language`]) is otherwise
/// tagged with its title and language alone, so the library tells it
/// from the copy's parts in other languages.
///
/// # Returns
///
/// One path per part (the tagged file, or the delivered one), or none
/// when the options do not ask for the fixup.
async fn fixup_passthrough_parts(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
    plain: &PlainFetch,
) -> Vec<PathBuf> {
    // A part of one language's copy says its language even where the
    // library embeds no other tag in delivered parts.
    let full = req.options.fixup_passthrough && req.options.fixup_metadata;
    if !full && req.options.audio_language.is_none() {
        return Vec::new();
    }
    // Chapters that cannot be placed leave each part's own embedded
    // chapters alone rather than replacing them.
    let slices = part_chapter_slices(&plain.parts, &plain.chapters);
    let replace_chapters = slices.is_some();
    let mut paths = Vec::with_capacity(plain.parts.len());
    for (idx, part) in plain.parts.iter().enumerate() {
        let ext = part
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp3")
            .to_string();
        let fixed = work_dir.join(format!("{}.delivered.{}.{ext}", status_key(req), idx + 1));
        let chapters = slices
            .as_ref()
            .and_then(|slices| slices.get(idx).cloned())
            .unwrap_or_default();
        let request = build_fixup_request(
            library,
            req,
            part.path.clone(),
            fixed,
            plain.cover_path.clone(),
            chapters,
            None,
            replace_chapters,
            &PlainAudibleCatalog::default(),
        )
        .await;
        let request = if full {
            request
        } else {
            title_and_language_only(request)
        };
        match fixup_audiobook(request).await {
            Ok(outcome) => paths.push(outcome.output),
            Err(err) => {
                tracing::warn!(
                    id = %status_key(req),
                    part = idx + 1,
                    error = %err,
                    "metadata fixup of a store audio part failed; storing it as delivered"
                );
                paths.push(part.path.clone());
            }
        }
    }
    paths
}

/// Each part's share of `chapters` (title, start in milliseconds on the
/// whole title's timeline), with starts made relative to the part's own
/// start. A part no chapter starts inside carries the chapter in progress
/// at its start, at 0, so its successors' chapters keep their names.
///
/// # Returns
///
/// One slice per part, or `None` when the chapters cannot be placed (none
/// known, or a part before the last has no running time): each part then
/// keeps the chapters embedded in it.
fn part_chapter_slices(
    parts: &[bookclerk_source::PlainAudioPart],
    chapters: &[(String, u64)],
) -> Option<Vec<Vec<(String, u64)>>> {
    let placeable = !chapters.is_empty()
        && parts
            .iter()
            .rev()
            .skip(1)
            .all(|part| part.duration_ms.is_some_and(|ms| ms > 0));
    if !placeable {
        return None;
    }
    let mut slices = Vec::with_capacity(parts.len());
    let mut start = 0u64;
    for (idx, part) in parts.iter().enumerate() {
        let last = idx + 1 == parts.len();
        let end = start.saturating_add(part.duration_ms.unwrap_or(0));
        let mut slice: Vec<(String, u64)> = chapters
            .iter()
            .filter(|(_, at)| *at >= start && (last || *at < end))
            .map(|(title, at)| (title.clone(), at - start))
            .collect();
        if slice.first().is_none_or(|(_, at)| *at > 0) {
            if let Some((title, _)) = chapters.iter().rev().find(|(_, at)| *at < start) {
                slice.insert(0, (title.clone(), 0));
            }
        }
        slices.push(slice);
        start = end;
    }
    Some(slices)
}

/// Stores a multi-part plain fetch as separate files and optional cover sidecars.
async fn store_plain_parts(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    work_dir: &Path,
    plain: PlainFetch,
    library_pdf: Option<&Path>,
) -> Result<AcquireResult> {
    let tagged = fixup_passthrough_parts(library, req, work_dir, &plain).await;
    let mut prepared = Vec::new();
    for (idx, part) in plain.parts.iter().enumerate() {
        let ext = part
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp3")
            .to_string();
        let title = part
            .title
            .clone()
            .unwrap_or_else(|| format!("Part {}", idx + 1));
        prepared.push(PreparedAudioFile {
            path: tagged
                .get(idx)
                .cloned()
                .unwrap_or_else(|| part.path.clone()),
            title,
            ext,
        });
    }

    let stored_keys = store_prepared_audio_files(
        library,
        destinations,
        req,
        &prepared,
        AudioKeyPlan::PlainParts,
    )
    .await?;

    if let Some(cover) = plain.cover_path.as_ref() {
        for stored in &stored_keys.keys {
            if let Some(dest) = destinations.destination(&stored.id) {
                let dest_req = request_for_destination(req, dest);
                if dest_req.options.download_cover {
                    let cover_key = sidecar_key(&stored.key, "jpg");
                    let asin_str = object_asin_for(library, &dest_req).await;
                    let meta =
                        sidecar_meta(asin_str.as_str(), &dest_req.title, "image/jpeg", cover).await;
                    if let Err(err) = dest.backend.put_file(&cover_key, cover, meta).await {
                        tracing::warn!(id = %status_key(req), error = %err, "cover store failed");
                    }
                }
            }
        }
    }

    let record_keys = store_record_sidecars(
        library,
        destinations,
        req,
        &stored_keys.keys,
        &plain.store_records,
    )
    .await;

    let mut written_keys = stored_keys.all_keys();
    written_keys.extend(record_keys);
    written_keys.extend(
        store_companion_pdf_sidecars(
            library,
            destinations,
            req,
            CompanionPdf::of(plain.companion_pdf.as_ref(), library_pdf),
        )
        .await,
    );

    Ok(AcquireResult {
        asin: req.asin.clone(),
        storage_key: stored_keys.primary_key.clone(),
        written_keys,
        matched_existing: false,
        from_library: false,
        store_fetches: 0,
        copies: stored_keys.copies(),
    })
}

/// Stores companion PDF sidecars when `output.download_pdf` is enabled.
///
/// The PDF is a file the fetch brought ([`CompanionPdf::Store`]) or one a
/// library's copy carried ([`CompanionPdf::Library`]); this runs before the
/// acquire's scratch is removed, so either is still there. The host
/// downloads nothing itself.
///
/// Soft-fails (logs + returns no keys) when the title has no PDF or the
/// store's did not arrive, so audio acquire still succeeds. One that did not
/// arrive records [`AcquireStatus::Error`] on the companion PDF, so a later
/// existing-media acquire can resume the PDF-only side effect. Skips when a
/// PDF is already marked acquired unless `req.force`.
/// Uses the planned single-book audio key per destination (not every chapter
/// file when splitting).
async fn store_companion_pdf_sidecars(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    pdf: CompanionPdf<'_>,
) -> Vec<String> {
    if !req.options.download_pdf {
        return Vec::new();
    }
    let fetched = match pdf {
        CompanionPdf::Library(path) => {
            return store_library_companion_pdf(library, destinations, req, path).await;
        }
        CompanionPdf::Store(None) => return Vec::new(),
        CompanionPdf::Store(Some(fetched)) => fetched,
    };

    // A failed reuse check is a companion PDF failure; the audio this
    // runs after is already stored and keeps its status.
    if !req.force {
        match stored_edition_pdf(library, destinations, req).await {
            Ok(Some(_)) => return Vec::new(),
            Ok(None) => {}
            Err(err) => {
                record_companion_pdf_failure(library, req, &err).await;
                return Vec::new();
            }
        }
    }
    match fetched_pdf_file(fetched) {
        Ok(path) => put_companion_pdf(library, destinations, req, path).await,
        Err(err) => {
            record_companion_pdf_failure(library, req, &err).await;
            Vec::new()
        }
    }
}

/// The file of a companion PDF the fetch brought.
///
/// # Arguments
///
/// * `pdf` - How the plugin's download came out.
///
/// # Errors
///
/// Returns [`bookclerk_source::SourceError::RateLimited`] when the store
/// asked the account to slow down, so an acquire that wanted only the PDF
/// pauses the account, or the reason the PDF did not arrive or is no longer
/// there.
fn fetched_pdf_file(pdf: &FetchedPdf) -> Result<&Path> {
    match pdf {
        FetchedPdf::File(path) if path.is_file() => Ok(path),
        // Dropped while the audio was packaged ([`cover_before_pdf`]).
        FetchedPdf::File(_) => Err(AcquireError::Other(anyhow::anyhow!(
            "the companion PDF was dropped to make room for the audio"
        ))),
        FetchedPdf::Failed(why) => Err(AcquireError::Other(anyhow::anyhow!(
            "companion PDF download failed: {why}"
        ))),
        FetchedPdf::RateLimited(wait) => Err(AcquireError::Source(
            bookclerk_source::SourceError::RateLimited(*wait),
        )),
    }
}

/// Stores the companion PDF beside a copy other than the first, on each of
/// its destinations that no earlier copy of the acquire (`served`) wrote
/// to: a destination that takes only an extra copy (an MP3-only phone)
/// gets the PDF in that copy's folder, and one that also takes an earlier
/// copy keeps the one PDF it already has.
///
/// The title's recorded PDF key stays the first copy's: nothing is
/// recorded here. A destination already holding the PDF at the copy's key
/// is skipped unless the request is forced. Failures are logged and the
/// copy's audio keeps its status.
///
/// # Returns
///
/// The keys written.
async fn store_extra_copy_pdf(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    served: &[CopyTarget],
    req: &AcquireRequest,
    pdf: CompanionPdf<'_>,
) -> Vec<String> {
    let mut wanted = Vec::new();
    for dest in &destinations.items {
        let reached = served
            .iter()
            .any(|earlier| earlier.destinations.destination(&dest.id).is_some());
        if reached {
            continue;
        }
        let dest_req = request_for_destination(req, dest);
        if !dest_req.options.download_pdf {
            continue;
        }
        let pdf_key = sidecar_key(&planned_storage_key(library, &dest_req).await, "pdf");
        if !req.force && dest.backend.exists(&pdf_key).await.unwrap_or(false) {
            continue;
        }
        wanted.push((dest, dest_req, pdf_key));
    }
    if wanted.is_empty() {
        return Vec::new();
    }
    let pdf_path = match pdf {
        CompanionPdf::Library(path) => path,
        CompanionPdf::Store(None) => return Vec::new(),
        CompanionPdf::Store(Some(fetched)) => match fetched_pdf_file(fetched) {
            Ok(path) => path,
            Err(err) => {
                tracing::warn!(id = %status_key(req), error = %err, "a copy goes without its PDF");
                return Vec::new();
            }
        },
    };
    let mut written = Vec::new();
    for (dest, dest_req, pdf_key) in wanted {
        let asin_str = object_asin_for(library, &dest_req).await;
        let meta = sidecar_meta(&asin_str, &dest_req.title, "application/pdf", pdf_path).await;
        match dest.backend.put_file(&pdf_key, pdf_path, meta).await {
            Ok(()) => written.push(pdf_key),
            Err(err) => {
                tracing::warn!(id = %status_key(req), error = %err, "copy PDF store failed");
            }
        }
    }
    written
}

/// Where an acquire's companion PDF comes from.
#[derive(Debug, Clone, Copy)]
enum CompanionPdf<'a> {
    /// What the store's fetch brought, when the title has a PDF.
    Store(Option<&'a FetchedPdf>),
    /// The file a library's copy carried, already in the acquire's
    /// scratch directory.
    Library(&'a Path),
}

impl<'a> CompanionPdf<'a> {
    /// The library's file when the acquire took one, else the store's.
    fn of(fetched: Option<&'a FetchedPdf>, library_pdf: Option<&'a Path>) -> Self {
        library_pdf.map_or(Self::Store(fetched), Self::Library)
    }
}

/// Stores the companion PDF a library's copy carried, as
/// [`store_companion_pdf_sidecars`] stores a fetched one.
///
/// Nothing is written when companion PDFs are off. When the edition
/// already stores one and the request is not forced, the file is written
/// only to the destinations that lack it and the recorded PDF key is kept
/// (a library filling another destination from that destination's own
/// copy brings the PDF it keeps). A failure is recorded on the companion
/// PDF, never on the audio stored before it.
///
/// # Returns
///
/// The keys written.
async fn store_library_companion_pdf(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    pdf_path: &Path,
) -> Vec<String> {
    if !req.options.download_pdf {
        return Vec::new();
    }
    if !req.force {
        match stored_edition_pdf(library, destinations, req).await {
            Ok(Some(_)) => {
                return put_missing_companion_pdf(library, destinations, req, pdf_path).await;
            }
            Ok(None) => {}
            Err(err) => {
                record_companion_pdf_failure(library, req, &err).await;
                return Vec::new();
            }
        }
    }
    put_companion_pdf(library, destinations, req, pdf_path).await
}

/// Writes the companion PDF at `pdf_path` beside the planned audio key of
/// each destination that does not hold it there yet, recording nothing:
/// the title's PDF key stays the one already stored. A destination that
/// cannot be checked or written is logged and skipped.
///
/// # Returns
///
/// The keys written.
async fn put_missing_companion_pdf(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    pdf_path: &Path,
) -> Vec<String> {
    let mut written = Vec::new();
    for dest in &destinations.items {
        let dest_req = request_for_destination(req, dest);
        if !dest_req.options.download_pdf {
            continue;
        }
        let pdf_key = sidecar_key(&planned_storage_key(library, &dest_req).await, "pdf");
        match dest.backend.exists(&pdf_key).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(id = %status_key(req), error = %err, "PDF presence check failed");
                continue;
            }
        }
        let asin_str = object_asin_for(library, &dest_req).await;
        let meta = sidecar_meta(&asin_str, &dest_req.title, "application/pdf", pdf_path).await;
        match dest.backend.put_file(&pdf_key, pdf_path, meta).await {
            Ok(()) => written.push(pdf_key),
            Err(err) => {
                tracing::warn!(id = %status_key(req), error = %err, "PDF store failed");
            }
        }
    }
    written
}

/// Writes the companion PDF at `pdf_path` beside the planned audio key of
/// every destination whose own options keep the PDF, and marks the PDF
/// acquired under the primary destination's key (the first written one
/// when the primary does not keep it or its write failed). A destination
/// whose write fails is logged and skipped.
///
/// # Returns
///
/// The keys written.
async fn put_companion_pdf(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    pdf_path: &Path,
) -> Vec<String> {
    let mut primary_pdf_key = None;
    let mut written = Vec::new();
    for dest in &destinations.items {
        let dest_req = request_for_destination(req, dest);
        if !dest_req.options.download_pdf {
            continue;
        }
        let audio_key = planned_storage_key(library, &dest_req).await;
        let pdf_key = sidecar_key(&audio_key, "pdf");
        let asin_str = object_asin_for(library, &dest_req).await;
        let meta = sidecar_meta(&asin_str, &dest_req.title, "application/pdf", pdf_path).await;
        match dest.backend.put_file(&pdf_key, pdf_path, meta).await {
            Ok(()) => {
                if dest.id == destinations.primary {
                    primary_pdf_key = Some(pdf_key.clone());
                }
                written.push(pdf_key);
            }
            Err(err) => {
                tracing::warn!(id = %status_key(req), error = %err, "PDF store failed");
            }
        }
    }

    if let Some(pdf_key) = primary_pdf_key.or_else(|| written.first().cloned()) {
        if let Err(err) =
            record_pdf_status(library, req, AcquireStatus::Acquired, Some(&pdf_key)).await
        {
            tracing::warn!(id = %status_key(req), error = %err, "PDF status update failed");
        }
    }

    written
}

/// Records [`AcquireStatus::Error`] for a companion PDF without failing audio acquire.
async fn record_companion_pdf_failure(
    library: &LibraryStore,
    req: &AcquireRequest,
    err: &AcquireError,
) {
    tracing::warn!(
        id = %status_key(req),
        error = %err,
        "companion PDF failed; audio acquire continues"
    );
    if let Err(status_err) = record_pdf_status(library, req, AcquireStatus::Error, None).await {
        tracing::warn!(
            id = %status_key(req),
            error = %status_err,
            "PDF error status update failed"
        );
    }
}

/// Retries a missing companion PDF after audio is already stored.
///
/// Dedicated [`acquire_pdf_only`] still fails hard when PDF is the primary job.
/// This path swallows PDF errors so an existing-media acquire cannot flip the
/// book back to [`AcquireStatus::Error`].
///
/// # Returns
///
/// Whether the PDF was fetched from the store, or a fetch was attempted
/// and failed after it may have reached the store: either counts toward
/// the account's download pace ([`AcquireResult::store_fetches`]).
///
/// # Errors
///
/// Returns the store's `RateLimited` refusal, after recording it on
/// `pdf_status`, so the job pauses the account. Any other failure (checking
/// for an already stored PDF, downloading or storing it) is only recorded
/// on `pdf_status`.
async fn resume_missing_companion_pdf(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    source: &dyn ContentSource,
) -> Result<bool> {
    if !req.options.download_pdf {
        return Ok(false);
    }
    if !req.force {
        match stored_edition_pdf(library, destinations, req).await {
            Ok(Some(_)) => return Ok(false),
            Ok(None) => {}
            Err(err) => {
                record_companion_pdf_failure(library, req, &err).await;
                return Ok(false);
            }
        }
    }
    match acquire_pdf_only_recorded(library, destinations, req, source).await {
        Ok(result) => Ok(result.store_fetches > 0),
        Err(err) => {
            record_companion_pdf_failure(library, req, &err).await;
            // The store asking the account to slow down is the job's to
            // act on (a cool-down), so it is not swallowed with the rest.
            if matches!(
                err,
                AcquireError::Source(bookclerk_source::SourceError::RateLimited(_))
            ) {
                return Err(err);
            }
            Ok(true)
        }
    }
}

/// [`resume_missing_companion_pdf`] once copies were made and recorded: a
/// store that asks to slow down pauses the account, and what the acquire
/// did, the store requests it made included, is still answered. A store
/// that already did so at the title's records (`slowed`) is not asked; a
/// later acquire fetches the PDF.
///
/// # Returns
///
/// As [`resume_missing_companion_pdf`]; `false` when the store refused or
/// was not asked.
///
/// # Errors
///
/// As [`resume_missing_companion_pdf`], but for the refusal.
async fn companion_pdf_after_copies(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    source: &dyn ContentSource,
    slowed: bool,
) -> Result<bool> {
    if slowed {
        tracing::info!(
            id = %status_key(req),
            "not asking for the companion PDF: the store asked to slow down"
        );
        return Ok(false);
    }
    match resume_missing_companion_pdf(library, destinations, req, source).await {
        Err(AcquireError::Source(bookclerk_source::SourceError::RateLimited(wait))) => {
            pause_account(library, req, source, wait).await;
            Ok(false)
        }
        fetched => fetched,
    }
}

/// The key of the companion PDF the request's edition already stores, when
/// the request's title may use it.
///
/// A PDF this title acquired is its own. One another title of the edition
/// acquired is used once it is present on the primary destination, and is
/// then recorded for this title too, as [`share_acquired_sibling`] shares
/// the audio.
///
/// # Errors
///
/// Returns an error when the primary destination cannot be checked or the
/// status write fails.
async fn stored_edition_pdf(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
) -> Result<Option<String>> {
    let Some(title) = resolve_title(library, req).await else {
        return Ok(None);
    };
    let Some(key) = title
        .pdf_storage_key
        .clone()
        .filter(|key| title.pdf_status == AcquireStatus::Acquired && !key.is_empty())
    else {
        return Ok(None);
    };
    if title.pdf_acquired_here() {
        return Ok(Some(key));
    }
    let primary = destinations.primary_destination();
    let primary = (primary.id.as_str(), primary.backend.as_ref());
    if !sibling_pdf_is_present(Some(&primary), Some(&key)).await? {
        return Ok(None);
    }
    library
        .set_holding_pdf_status(&title.holding_id, AcquireStatus::Acquired, Some(&key))
        .await?;
    Ok(Some(key))
}

/// Persist nested `chapters.tree.json` (provider layout with adjusted timestamps).
async fn store_chapter_tree_sidecar(
    storage: &dyn StorageBackend,
    req: &AcquireRequest,
    audio_key: &str,
    work_dir: &Path,
    tree: &Value,
    asin: &str,
) {
    if !req.options.chapter_json_tree() {
        return;
    }
    let json_path = work_dir.join(format!("{}.chapters.tree.json", req.asin));
    match tokio::fs::write(
        &json_path,
        serde_json::to_vec_pretty(tree).unwrap_or_default(),
    )
    .await
    {
        Ok(()) => {
            let key = sidecar_key(audio_key, "chapters.tree.json");
            let meta = sidecar_meta(asin, &req.title, "application/json", &json_path).await;
            if let Err(err) = storage.put_file(&key, &json_path, meta).await {
                tracing::warn!(
                    asin = %req.asin,
                    key = %key,
                    error = %err,
                    "tree chapter json store failed"
                );
            }
        }
        Err(err) => {
            tracing::warn!(asin = %req.asin, error = %err, "tree chapter json write failed");
        }
    }
}

/// Write flat `.cue` / `chapters.flat.json` sidecars from the embedded marker list.
async fn store_flat_chapter_sidecars(
    storage: &dyn StorageBackend,
    req: &AcquireRequest,
    audio_key: &str,
    work_dir: &Path,
    flat_chapters: &[FlatChapter],
    asin: &str,
) {
    if flat_chapters.is_empty() {
        return;
    }

    if req.options.create_cue {
        let cue_path = work_dir.join(format!("{}.cue", req.asin));
        let performer = req.authors.as_deref().unwrap_or("Unknown Author");
        match write_cue(
            &cue_path,
            &audio_basename(audio_key),
            performer,
            &req.title,
            flat_chapters,
        ) {
            Ok(()) => {
                let key = sidecar_key(audio_key, "cue");
                let meta = sidecar_meta(asin, &req.title, "application/x-cue", &cue_path).await;
                if let Err(err) = storage.put_file(&key, &cue_path, meta).await {
                    tracing::warn!(asin = %req.asin, key = %key, error = %err, "cue store failed");
                }
            }
            Err(err) => {
                tracing::warn!(asin = %req.asin, error = %err, "cue write failed");
            }
        }
    }

    if req.options.chapter_json_flat() {
        let json_path = work_dir.join(format!("{}.chapters.flat.json", req.asin));
        let payload = serde_json::json!({
            "layout": "flat",
            "chapters": flat_chapters.iter().map(|c| {
                serde_json::json!({
                    "title": c.title,
                    "startOffsetMs": c.start_ms,
                })
            }).collect::<Vec<_>>(),
        });
        match tokio::fs::write(
            &json_path,
            serde_json::to_vec_pretty(&payload).unwrap_or_default(),
        )
        .await
        {
            Ok(()) => {
                let key = sidecar_key(audio_key, "chapters.flat.json");
                let meta = sidecar_meta(asin, &req.title, "application/json", &json_path).await;
                if let Err(err) = storage.put_file(&key, &json_path, meta).await {
                    tracing::warn!(
                        asin = %req.asin,
                        key = %key,
                        error = %err,
                        "flat chapter json store failed"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(asin = %req.asin, error = %err, "flat chapter json write failed");
            }
        }
    }
}

/// Object metadata (content type, length, ASIN, timestamps) for a stored audio file.
async fn object_meta_for(
    library: &LibraryStore,
    req: &AcquireRequest,
    title: &str,
    content_type: &str,
    content_length: Option<u64>,
) -> ObjectMeta {
    let title_view = resolve_title(library, req).await;
    let created = resolve_timestamp(req.options.creation_time, title_view.as_ref());
    let modified = resolve_timestamp(req.options.last_write_time, title_view.as_ref());
    ObjectMeta {
        content_type: Some(content_type.into()),
        content_length,
        asin: Some(
            title_view
                .as_ref()
                .and_then(|t| t.asin.clone())
                .unwrap_or_else(|| req.asin.clone()),
        ),
        title: Some(title.to_string()),
        creation_time: created.map(system_time_rfc3339),
        last_write_time: modified.map(system_time_rfc3339),
        ..Default::default()
    }
}

/// Prefer enriched Audible ASIN for S3 object metadata when present; otherwise
/// the acquire product id (Audible ASIN or Libro ISBN).
async fn object_asin_for(library: &LibraryStore, req: &AcquireRequest) -> String {
    resolve_title(library, req)
        .await
        .and_then(|t| t.asin)
        .unwrap_or_else(|| req.asin.clone())
}

/// Formats a `SystemTime` as RFC 3339 UTC, using the Unix epoch when the instant is invalid.
fn system_time_rfc3339(t: SystemTime) -> String {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or(chrono::DateTime::UNIX_EPOCH)
        .to_rfc3339()
}

/// Object metadata for a cover or chapter sidecar, without creation or modified timestamps.
async fn sidecar_meta(asin: &str, title: &str, content_type: &str, path: &Path) -> ObjectMeta {
    let content_length = tokio::fs::metadata(path).await.ok().map(|m| m.len());
    ObjectMeta {
        content_type: Some(content_type.into()),
        content_length,
        asin: Some(asin.to_string()),
        title: Some(title.to_string()),
        creation_time: None,
        last_write_time: None,
        ..Default::default()
    }
}

/// MIME type for a well-known audio extension; unknown extensions become `application/octet-stream`.
fn content_type_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "mka" | "mkv" => "audio/x-matroska",
        "webm" => "audio/webm",
        "aaxc" | "aax" | "cenc" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

/// Default audio extension when the source path has none (`mp3`, `opus`, or `m4b`).
fn fallback_audio_ext(options: &DownloadOptions) -> &'static str {
    if options.wants_mp3() {
        "mp3"
    } else if options.wants_opus() {
        "opus"
    } else {
        "m4b"
    }
}

#[derive(Debug, Clone, Default)]
/// Optional provider catalog overlay applied to plain-audio metadata and tags.
struct PlainAudibleCatalog {
    /// Catalog title used for tags when the store title is empty or less specific.
    title: Option<String>,
    /// Comma-joined author names from the provider record.
    authors: Option<String>,
    /// Comma-joined narrator names from the provider record.
    narrators: Option<String>,
    /// Primary series name from the provider record.
    series: Option<String>,
    /// Series position string from the provider record (may be non-integer).
    series_index: Option<String>,
    /// Subtitle from the provider record, when present.
    subtitle: Option<String>,
    /// Publisher display name from the provider record.
    publisher: Option<String>,
    /// ISBN when the provider record carries one.
    isbn: Option<String>,
    /// Semicolon-joined genre/tag names from the provider record.
    categories: Option<String>,
    /// Four-digit publication year derived from the provider's release date.
    year: Option<String>,
    /// Long description or summary from the provider record.
    description: Option<String>,
    /// Content language from the provider record (for example `english`).
    language: Option<String>,
    /// Downloaded cover image used for tagging when the source omitted one.
    cover_path: Option<PathBuf>,
}

/// True when the library row has an enrichment Audible ASIN distinct from the store product id.
async fn plain_source_has_audible_asin(library: &LibraryStore, req: &AcquireRequest) -> bool {
    resolve_title(library, req)
        .await
        .and_then(|t| {
            let asin = t.asin.as_deref()?;
            // Audible-native titles have asin == product_id; enrichment ASINs differ.
            if asin == t.product_id.as_str() {
                None
            } else {
                Some(())
            }
        })
        .is_some()
}

/// Fetch provider catalog extras for plain acquire (chapters fetched separately).
async fn fetch_plain_catalog_overlay(
    library: &LibraryStore,
    req: &AcquireRequest,
    work_dir: &Path,
) -> PlainAudibleCatalog {
    let Some(title) = resolve_title(library, req).await else {
        return PlainAudibleCatalog::default();
    };
    let Some(audible_asin) = title.asin.clone() else {
        return PlainAudibleCatalog::default();
    };
    let region = title_region(&title);
    let Some(record) =
        bookclerk_enrich::enrichment_for_asin(req.metadata.providers(), &audible_asin, region)
            .await
    else {
        tracing::debug!(
            audible_asin = %audible_asin,
            "no metadata provider record for plain acquire overlay"
        );
        return PlainAudibleCatalog::default();
    };
    let cover_path = match (record.cover_url.as_deref(), req.metadata.covers.as_deref()) {
        (Some(url), Some(covers)) => save_overlay_cover(covers, url, &audible_asin, work_dir).await,
        _ => None,
    };
    PlainAudibleCatalog {
        title: Some(record.title),
        authors: record.authors,
        narrators: record.narrators,
        series: record.series,
        series_index: record.series_index,
        subtitle: record.subtitle,
        publisher: record.publisher,
        isbn: record.isbn,
        categories: record.categories,
        year: record.published_at.as_deref().and_then(release_year),
        description: record.description,
        language: record.language,
        cover_path,
    }
}

/// Marketplace of a title, `us` when blank.
fn title_region(title: &bookclerk_library::AcquireTitle) -> &str {
    if title.marketplace.trim().is_empty() {
        "us"
    } else {
        title.marketplace.as_str()
    }
}

/// Four-digit year at the start of a provider's release date.
fn release_year(date: &str) -> Option<String> {
    let year = date.trim().get(..4)?;
    year.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| year.to_string())
}

/// Saves the provider's cover, as the host's cover service re-encoded it,
/// into the work directory.
///
/// The URL is plugin output, so the host never requests it: `covers` has a
/// `media_download` plugin download it and the confined media worker turn it into a
/// JPEG.
///
/// # Arguments
///
/// * `covers` - The host's cover service.
/// * `url` - The provider's cover URL.
/// * `audible_asin` - ASIN naming the saved file.
/// * `work_dir` - The title's scratch directory.
///
/// # Returns
///
/// The saved path, or `None` when there is no image or it cannot be written.
async fn save_overlay_cover(
    covers: &dyn CoverImages,
    url: &str,
    audible_asin: &str,
    work_dir: &Path,
) -> Option<PathBuf> {
    let Some(jpeg) = covers.full_cover(url).await else {
        tracing::debug!(%url, "provider cover unavailable; overlay keeps the store cover");
        return None;
    };
    let path = work_dir.join(format!("{audible_asin}.provider-cover.jpg"));
    match tokio::fs::write(&path, &jpeg).await {
        Ok(()) => Some(path),
        Err(err) => {
            tracing::debug!(error = %err, "provider cover not saved");
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Builds a media fix-up request, preferring provider overlay fields over the library row.
async fn build_fixup_request(
    library: &LibraryStore,
    req: &AcquireRequest,
    input: PathBuf,
    output: PathBuf,
    cover: Option<PathBuf>,
    chapters: Vec<(String, u64)>,
    title_override: Option<String>,
    replace_chapters: bool,
    catalog: &PlainAudibleCatalog,
) -> FixupRequest {
    let book = resolve_title(library, req).await;
    let year = catalog.year.clone().or_else(|| {
        book.as_ref()
            .and_then(|b| b.published_at)
            .map(|dt| dt.format("%Y").to_string())
    });
    let asin = book.as_ref().and_then(|b| b.asin.clone());
    let isbn = catalog.isbn.clone().or_else(|| {
        book.as_ref().and_then(|b| {
            b.isbn.clone().or_else(|| {
                // product_id is the store-native id; use it as ISBN when it is not the ASIN.
                if b.asin.as_deref() != Some(b.product_id.as_str()) {
                    Some(b.product_id.clone())
                } else {
                    None
                }
            })
        })
    });
    let title = title_override
        .unwrap_or_else(|| catalog.title.clone().unwrap_or_else(|| req.title.clone()));
    FixupRequest {
        input,
        output,
        title,
        author: catalog.authors.clone().or_else(|| req.authors.clone()),
        narrator: catalog.narrators.clone().or_else(|| req.narrators.clone()),
        cover,
        chapters,
        replace_chapters,
        subtitle: catalog
            .subtitle
            .clone()
            .or_else(|| book.as_ref().and_then(|b| b.subtitle.clone())),
        publisher: catalog
            .publisher
            .clone()
            .or_else(|| book.as_ref().and_then(|b| b.publisher.clone())),
        year,
        genre: catalog
            .categories
            .clone()
            .or_else(|| book.as_ref().and_then(|b| b.categories.clone())),
        series: catalog
            .series
            .clone()
            .or_else(|| req.series.clone())
            .or_else(|| book.as_ref().and_then(|b| b.series.clone())),
        series_index: catalog
            .series_index
            .clone()
            .or_else(|| req.series_index.clone())
            .or_else(|| book.as_ref().and_then(|b| b.series_index.clone())),
        asin,
        isbn,
        description: catalog.description.clone(),
        // A copy of one language's stream says that language, so the
        // library tells it from the copy's parts when it reads it back.
        language: req
            .options
            .audio_language
            .clone()
            .or_else(|| catalog.language.clone()),
        tool: Some(bookclerk_tool_tag()),
        keep_album: false,
    }
}

/// True when a packaged file gets tags written: the library embeds them
/// (`fixup_metadata`), or the file is one language's copy of a delivery
/// in several, which must say its language for the library to tell it
/// from the copy's parts.
fn writes_tags(req: &AcquireRequest) -> bool {
    req.options.fixup_metadata || req.options.audio_language.is_some()
}

/// The tags written to a packaged file: all of `request` where the
/// library embeds tags, else only its title and language
/// ([`writes_tags`]).
fn tags_to_write(req: &AcquireRequest, request: FixupRequest) -> FixupRequest {
    if req.options.fixup_metadata {
        return request;
    }
    title_and_language_only(request)
}

/// `request` cut to the file's title, language and tool tag: what a copy
/// of one language's stream writes so the library can tell it apart,
/// leaving every other tag the file has alone.
fn title_and_language_only(request: FixupRequest) -> FixupRequest {
    let FixupRequest {
        input,
        output,
        title,
        language,
        tool,
        author: _,
        narrator: _,
        cover: _,
        chapters: _,
        replace_chapters: _,
        subtitle: _,
        publisher: _,
        year: _,
        genre: _,
        series: _,
        series_index: _,
        asin: _,
        isbn: _,
        description: _,
        keep_album: _,
    } = request;
    FixupRequest {
        input,
        output,
        title,
        author: None,
        narrator: None,
        cover: None,
        chapters: Vec::new(),
        replace_chapters: false,
        subtitle: None,
        publisher: None,
        year: None,
        genre: None,
        series: None,
        series_index: None,
        asin: None,
        isbn: None,
        description: None,
        language,
        tool,
        keep_album: true,
    }
}

/// Applies configured creation/modified times to written keys; timestamp failures are logged only.
async fn apply_storage_timestamps(
    storage: &dyn StorageBackend,
    library: &LibraryStore,
    req: &AcquireRequest,
    keys: &[String],
) {
    let title = resolve_title(library, req).await;
    let created = resolve_timestamp(req.options.creation_time, title.as_ref());
    let modified = resolve_timestamp(req.options.last_write_time, title.as_ref());
    if created.is_none() && modified.is_none() {
        return;
    }
    for key in keys {
        if let Err(err) = storage.touch_file(key, created, modified).await {
            tracing::warn!(asin = %req.asin, key = %key, error = %err, "file timestamp update failed");
        }
    }
}

/// Resolves a file-timestamp mode to a `SystemTime` (`now`, purchase time, or publication time).
fn resolve_timestamp(
    mode: FileTimestampMode,
    book: Option<&bookclerk_library::AcquireTitle>,
) -> Option<SystemTime> {
    match mode {
        FileTimestampMode::Now => Some(SystemTime::now()),
        FileTimestampMode::Purchased => book.and_then(|b| b.purchased_at).map(|dt| {
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(dt.timestamp().max(0) as u64)
        }),
        FileTimestampMode::Published => book.and_then(|b| b.published_at).map(|dt| {
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(dt.timestamp().max(0) as u64)
        }),
    }
}

/// The library model's view of the request's title: its holding when the
/// request names one (an account's, or a branch's node holding whose
/// offered copy is taken, [`LibraryStore::title_of_holding`]), else the
/// title its account holds that its id names ([`LibraryStore::held_title`]);
/// `None` when there is none.
async fn resolve_title(
    library: &LibraryStore,
    req: &AcquireRequest,
) -> Option<bookclerk_library::AcquireTitle> {
    let read = match req.holding_id.as_deref().filter(|id| !id.is_empty()) {
        Some(holding) => library.title_of_holding(holding).await,
        None => library.held_title(&req.asin, &req.account_id).await,
    };
    match read {
        Ok(title) => title,
        Err(err) => {
            tracing::warn!(asin = %req.asin, error = %err, "could not read the title from the library model");
            None
        }
    }
}

/// When liberating plain audio that was enriched with an Audible ASIN, ask the
/// metadata providers for Audible's chapter layout (the Audnexus plugin) and
/// rebase starts for missing brand intro/outro.
///
/// `plain_audio_duration_ms` is the probed duration of the plain file (no brand
/// segments). When the layout omits runtime, it reconstructs the Audible
/// timeline so outro chapters can still be trimmed.
async fn overlay_audible_chapters_for_plain(
    library: &LibraryStore,
    req: &AcquireRequest,
    plain_audio_duration_ms: Option<u64>,
) -> Option<(Vec<(String, u64)>, Value, ProvidedChapters)> {
    let title = resolve_title(library, req).await?;
    let audible_asin = title.asin.clone()?;
    let region = title_region(&title).to_string();
    let answer = req
        .metadata
        .providers()
        .chapters(&MetadataChaptersParams {
            identifiers: vec![asin_identifier(&audible_asin, &region)],
            marketplace: Some(region),
            credential: Default::default(),
        })
        .await;
    for failure in &answer.failures {
        tracing::warn!(
            audible_asin = %audible_asin,
            provider = %failure.provider,
            error = %failure.message,
            "chapter layout lookup failed for plain-audio overlay"
        );
    }
    let Some(found) = answer.found else {
        tracing::debug!(
            audible_asin = %audible_asin,
            "no provider chapter layout for plain-audio overlay"
        );
        return None;
    };
    let info = chapter_info_from_layout(&found.chapters);
    let chapters = chapters_from_catalog_info_for_plain_audio(
        &info,
        req.options.combine_nested_chapter_titles,
        req.options.merge_opening_and_end_credits,
        req.options.strip_unabridged,
        req.options.strip_audible_brand_audio,
        plain_audio_duration_ms,
    );
    if chapters.is_empty() {
        None
    } else {
        let tree = rebase_chapter_tree_for_plain_audio(&info, plain_audio_duration_ms);
        Some((chapters, tree, found))
    }
}

/// The summed length of the delivered parts in milliseconds, when the store
/// gave every part's length.
fn parts_runtime_ms(parts: &[bookclerk_source::PlainAudioPart]) -> Option<u64> {
    parts
        .iter()
        .try_fold(0u64, |sum, part| {
            Some(sum.saturating_add(part.duration_ms?))
        })
        .filter(|ms| *ms > 0)
}

/// How long the audio at `path` plays, in milliseconds, without the start an
/// edit list skips (an Opus pre-skip): what the headers of its default stream
/// say, or else those of the file. The confined media worker reads them; the
/// host never parses a file it did not make. `None` when neither states one.
///
/// # Arguments
///
/// * `media` - The pool whose worker reads the file.
/// * `path` - The audio, as a store or packaging left it.
async fn audio_duration_ms(media: &bookclerk_media::MediaPool, path: &Path) -> Option<u64> {
    let size = tokio::fs::metadata(path).await.ok()?.len();
    let record = media
        .read_tags(size, &bookclerk_media::FileRange::new(path))
        .await
        .ok()?;
    record
        .default_stream()
        .and_then(|stream| stream.duration)
        .or(record.duration)
        .map(|duration| duration.ms)
        .filter(|ms| *ms > 0)
}

/// Builds a naming context from the request, filling gaps from the library row.
async fn base_naming_ctx(library: &LibraryStore, req: &AcquireRequest) -> NamingContext {
    let book = resolve_title(library, req).await;
    let call_number = match (&req.call_number, &book) {
        (Some(id), _) => Some(id.clone()),
        (None, Some(title)) => bookclerk_library::call_number(&title.edition_id),
        (None, None) => None,
    };
    NamingContext {
        call_number,
        asin: book
            .as_ref()
            .map(|b| b.asin_or_isbn().to_string())
            .unwrap_or_else(|| req.asin.clone()),
        title: req.title.clone(),
        subtitle: book.as_ref().and_then(|b| b.subtitle.clone()),
        authors: req.authors.clone(),
        narrators: req.narrators.clone(),
        series: req
            .series
            .clone()
            .or_else(|| book.as_ref().and_then(|b| b.series.clone())),
        series_index: req
            .series_index
            .clone()
            .or_else(|| book.as_ref().and_then(|b| b.series_index.clone())),
        series_asin: book.as_ref().and_then(|b| b.series_product_id.clone()),
        year_published: book
            .as_ref()
            .and_then(|b| b.published_at)
            .map(|dt| dt.year()),
        account_id: Some(req.account_id.clone()),
        locale: book.as_ref().map(|b| b.marketplace.clone()),
        publisher: book.as_ref().and_then(|b| b.publisher.clone()),
        categories: book.as_ref().and_then(|b| b.categories.clone()),
        length_minutes: book.as_ref().and_then(|b| b.length_minutes),
        is_abridged: book.as_ref().is_some_and(|b| b.is_abridged),
        content_kind: book.as_ref().map(|b| b.content_kind.to_string()),
        // Only a copy written once per language names one; `<language>`
        // is empty otherwise.
        language: req.options.stream_language.clone(),
        ..Default::default()
    }
}

/// Folder naming context: when saving podcasts to the parent folder, evaluate
/// the folder template against the podcast parent (classic Libation behavior).
async fn base_folder_naming_ctx(
    library: &LibraryStore,
    req: &AcquireRequest,
    episode: NamingContext,
) -> NamingContext {
    if !req.options.save_podcasts_to_parent_folder {
        return episode;
    }
    let kind = episode.content_kind.as_deref().unwrap_or("");
    if !bookclerk_library::is_episode(kind) {
        return episode;
    }
    let Some(parent_asin) = episode.series_asin.as_deref() else {
        return episode;
    };
    let parent = match library
        .acquire_titles_named(Some(&req.account_id), parent_asin)
        .await
    {
        Ok(titles) => titles.into_iter().next(),
        Err(err) => {
            tracing::warn!(asin = %req.asin, error = %err, "could not read the podcast parent");
            None
        }
    };
    let Some(parent) = parent else {
        return episode;
    };
    NamingContext {
        asin: parent.asin_or_isbn().to_string(),
        title: parent.title.clone(),
        subtitle: parent.subtitle.clone(),
        authors: parent.authors.clone(),
        narrators: parent.narrators.clone(),
        series: parent.series.clone(),
        series_index: None,
        series_asin: parent.series_product_id.clone(),
        year_published: parent.published_at.map(|dt| dt.year()),
        account_id: Some(parent.account_id.clone()),
        locale: Some(parent.marketplace.clone()),
        publisher: parent.publisher.clone(),
        categories: parent.categories.clone(),
        length_minutes: parent.length_minutes,
        is_abridged: parent.is_abridged,
        content_kind: Some(parent.content_kind.to_string()),
        call_number: match &req.parent_call_number {
            Some(id) => Some(id.clone()),
            None => bookclerk_library::call_number(&parent.edition_id),
        },
        // The language is the copy's, not the parent's: a folder template
        // that names it keeps each language's files apart.
        language: episode.language,
        ..Default::default()
    }
}

/// The short Bookclerk id of the edition account holding `holding_id`
/// (`holdings.id`) sells, for `<call number>`
/// ([`bookclerk_library::call_number`]).
///
/// # Returns
///
/// `None` when no account holding has that id.
///
/// # Errors
///
/// Returns an error when the holding cannot be read.
pub async fn call_number_of(
    library: &LibraryStore,
    holding_id: &str,
) -> bookclerk_library::Result<Option<String>> {
    Ok(library
        .acquire_title_of_holding(holding_id)
        .await?
        .and_then(|title| bookclerk_library::call_number(&title.edition_id)))
}

/// The folder and file naming contexts of `req`. Both carry the edition's
/// `<call number>`, which the templates must write
/// ([`bookclerk_naming::require_call_number`]), so two editions of one work
/// never share a path.
async fn naming_contexts(
    library: &LibraryStore,
    req: &AcquireRequest,
) -> (NamingContext, NamingContext) {
    let file = base_naming_ctx(library, req).await;
    let folder = base_folder_naming_ctx(library, req, file.clone()).await;
    (folder, file)
}

/// Planned audio storage key for `ext`, honoring folder/file templates and
/// `save_podcasts_to_parent_folder`: the host key the templates build,
/// translated by the request's destination
/// ([`AcquireRequest::destination_keys`]).
pub async fn planned_storage_key_for(
    library: &LibraryStore,
    req: &AcquireRequest,
    ext: &str,
) -> String {
    let host_key =
        planned_storage_key_with_rules(library, req, ext, &req.options.replacement_characters)
            .await;
    req.destination_keys.translate(host_key).await
}

/// The host key [`planned_storage_key_for`] translates, built with an
/// explicit replacement-rule set and not translated (used by reconcile to
/// probe wildcard patterns across sanitization profiles).
pub async fn planned_storage_key_with_rules(
    library: &LibraryStore,
    req: &AcquireRequest,
    ext: &str,
    replacement_rules: &[bookclerk_config::ReplacementRule],
) -> String {
    let templates = req.options.naming_templates();
    let (folder_ctx, file_ctx) = naming_contexts(library, req).await;
    storage_key_with_contexts(
        &folder_ctx,
        &file_ctx,
        Some(templates.folder.as_str()),
        Some(templates.file.as_str()),
        ext,
        replacement_rules,
        req.options.path_limits,
    )
}

/// Compute the storage key that would be used (for dry-run / set-status).
///
/// Uses the library row (when present) so podcast episodes honor
/// `save_podcasts_to_parent_folder` the same way as a real acquire.
pub async fn planned_storage_key(library: &LibraryStore, req: &AcquireRequest) -> String {
    planned_storage_key_for(library, req, fallback_audio_ext(&req.options)).await
}

/// The folders an acquire of `req` writes the title's files under on a
/// destination with `req.options`: the folder of its planned audio key,
/// which its sidecars, chapter files and parts share. When podcast
/// episodes are saved to the parent's folder, the episode's own folder is
/// included too, since a library without the parent's row names it so. An
/// empty string is the destination's root (a template with no folder).
pub async fn planned_title_folders(library: &LibraryStore, req: &AcquireRequest) -> Vec<String> {
    /// The folder part of a storage key.
    fn folder_of(key: &str) -> String {
        key.rsplit_once('/')
            .map_or_else(String::new, |(folder, _)| folder.to_string())
    }
    let ext = fallback_audio_ext(&req.options);
    let mut folders = vec![folder_of(&planned_storage_key_for(library, req, ext).await)];
    if req.options.save_podcasts_to_parent_folder {
        let mut own = req.clone();
        own.options.save_podcasts_to_parent_folder = false;
        let folder = folder_of(&planned_storage_key_for(library, &own, ext).await);
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// Download and store companion PDF only (classic `acquire --pdf`).
///
/// Fetches via [`ContentSource::fetch_title`] and stores the PDF file it brings ([`PlainFetch::companion_pdf`]).
/// Each PDF key written is recorded for the book's edition in `edition_files`.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn acquire_pdf_only(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    source: &dyn ContentSource,
) -> Result<AcquireResult> {
    let placed = placed_destinations(destinations, req)?;
    let destinations = placed.as_ref().unwrap_or(destinations);
    let owner = file_owner_of_request(library, req).await?;
    let mut req = req.clone();
    pin_call_number(&mut req, owner.as_ref());
    let recorded = recording_destinations(
        library,
        destinations,
        owner.as_ref(),
        &req.source,
        req.library_copies.stored_from(),
        &AcquireRun::new(),
    );
    acquire_pdf_only_recorded(library, &recorded, &req, source).await
}

/// Refuses an acquire whose files could land on another edition's: every
/// destination's templates must write `<call number>`
/// ([`bookclerk_naming::require_call_number`]), and the planned audio name
/// must not already hold another edition's file (two edition ids that share
/// their short id). Nothing is fetched or overwritten when either fails.
///
/// # Errors
///
/// Returns [`AcquireError::Other`] naming the destination whose templates
/// lack the tag, or the planned key another edition holds.
async fn check_edition_paths(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
) -> Result<()> {
    let owner = owner_of_request(library, req)
        .await?
        .and_then(|(owner, _)| owner);
    for item in &destinations.items {
        let dest_req = request_for_destination(req, item);
        let templates = dest_req.options.naming_templates();
        bookclerk_naming::require_call_number(
            &templates.folder,
            &templates.file,
            &templates.chapter_file,
        )
        .map_err(|err| {
            AcquireError::Other(anyhow::anyhow!(
                "{err} (the {} destination); fix it in Settings → Files and names",
                item.id
            ))
        })?;
        let Some(owner) = &owner else {
            continue;
        };
        let (folder_ctx, file_ctx) = naming_contexts(library, &dest_req).await;
        let key = dest_req
            .destination_keys
            .translate(planned_audio_key(&dest_req, &folder_ctx, &file_ctx))
            .await;
        if name_held_elsewhere(library, &key, file_ctx.call_number.as_deref(), owner).await? {
            return Err(AcquireError::Other(anyhow::anyhow!(
                "another edition's files already use {key}; nothing was written"
            )));
        }
    }
    Ok(())
}

/// The audio key `req` plans with these naming contexts, on its fallback
/// audio extension.
fn planned_audio_key(req: &AcquireRequest, folder: &NamingContext, file: &NamingContext) -> String {
    let templates = req.options.naming_templates();
    storage_key_with_contexts(
        folder,
        file,
        Some(templates.folder.as_str()),
        Some(templates.file.as_str()),
        fallback_audio_ext(&req.options),
        &req.options.replacement_characters,
        req.options.path_limits,
    )
}

/// True when another owner's file already lives under the name of the
/// planned `key`, which `call_number` names
/// ([`LibraryStore::name_held_by_another_owner`]). The
/// written key can differ from the planned one in its extension and in a
/// part suffix, so the probe is the key without its extension.
///
/// # Errors
///
/// Returns an error when the read fails, so the acquire stops rather than
/// risk writing over another edition's files.
async fn name_held_elsewhere(
    library: &LibraryStore,
    key: &str,
    call_number: Option<&str>,
    owner: &FileOwner,
) -> Result<bool> {
    let stem = key
        .rsplit_once('.')
        .filter(|(stem, ext)| !ext.contains('/') && !stem.ends_with('/'))
        .map_or(key, |(stem, _)| stem);
    Ok(library
        .name_held_by_another_owner(stem, call_number, owner)
        .await?)
}

/// Marks `book` acquired at the files of its edition, when another book
/// of the edition acquired it (`edition_acquisitions`) and every
/// destination holds the copy, so the edition is not fetched again. The edition's companion PDF is shared too
/// when that book has one.
///
/// A destination holds the copy when the sibling's primary key there is
/// the edition's own (unrecorded, as storage matching adopts it, or
/// recorded for this edition, never another's: a listing that moved
/// editions leaves its old files with the old one) and every audio key
/// recorded for the edition there (parts, chapters) is present.
///
/// # Arguments
///
/// * `destinations` - Each destination's id and
///   backend.
/// * `book` - The book to mark acquired.
///
/// # Returns
///
/// The shared primary key; `None` when the book has no edition yet, or no
/// other book of its edition is acquired with a copy every destination
/// holds (a destination deployed since, another node's layout, or a file
/// removed since). The acquire then plans as usual and syncs or fetches
/// what is missing.
///
/// # Errors
///
/// Returns an error when a library lookup or write, or a backend probe,
/// fails.
pub async fn share_acquired_sibling(
    library: &LibraryStore,
    destinations: &[(&str, &dyn StorageBackend)],
    title: &bookclerk_library::AcquireTitle,
) -> Result<Option<String>> {
    let edition = title.edition_id.clone();
    // The edition records which holding acquired it (`edition_acquisitions`).
    let Some(acquisition) = library.edition_acquisition(&edition).await? else {
        return Ok(None);
    };
    if acquisition.status != AcquireStatus::Acquired || acquisition.holding_id == title.holding_id {
        return Ok(None);
    }
    let Some(key) = acquisition
        .storage_key
        .as_deref()
        .filter(|key| !key.is_empty())
    else {
        return Ok(None);
    };
    let owner = FileOwner::Edition(edition);
    // The primary key names the primary destination's file; another
    // destination may name the same audio differently, so it is judged by
    // the keys the edition recorded there.
    for (index, (destination, backend)) in destinations.iter().enumerate() {
        let recorded = library.audio_keys_of(destination, &owner).await?;
        if index == 0 {
            let holder = library.edition_file(destination, key).await?;
            if holder.is_some_and(|file| file.owner != owner) {
                return Ok(None);
            }
            if !backend.exists(key).await? {
                return Ok(None);
            }
        } else if recorded.is_empty() && !backend.exists(key).await? {
            return Ok(None);
        }
        for audio in recorded {
            if !backend.exists(&audio).await? {
                return Ok(None);
            }
        }
    }
    library
        .set_holding_acquire_status(&title.holding_id, AcquireStatus::Acquired, Some(key), None)
        .await?;
    // The edition's companion PDF is shared too when it is on the primary
    // destination.
    let pdf_key = acquisition
        .pdf_storage_key
        .as_deref()
        .filter(|key| acquisition.pdf_status == AcquireStatus::Acquired && !key.is_empty());
    if pdf_key.is_some() && sibling_pdf_is_present(destinations.first(), pdf_key).await? {
        library
            .set_holding_pdf_status(&title.holding_id, AcquireStatus::Acquired, pdf_key)
            .await?;
    }
    Ok(Some(key.to_string()))
}

/// True when the sibling's companion PDF `key` is present on the primary
/// destination, whose key the book row records, so the sharing title can
/// record it as acquired.
///
/// # Errors
///
/// Returns an error when the destination cannot be checked.
async fn sibling_pdf_is_present(
    primary: Option<&(&str, &dyn StorageBackend)>,
    key: Option<&str>,
) -> Result<bool> {
    let (Some((_, backend)), Some(key)) = (primary, key.filter(|key| !key.is_empty())) else {
        return Ok(false);
    };
    backend.exists(key).await.map_err(Into::into)
}

/// The owner the files of `req`'s book are recorded under: its edition.
///
/// # Returns
///
/// The book's [`FileOwner::Edition`]; `None` when the title has no library
/// row at all, so there is nothing to record the files for.
///
/// # Errors
///
/// Returns an error when the library lookup fails, and refuses a book whose
/// row has no edition yet (a listing the resolver refused or has not
/// resolved): its files would be written without an ownership record and
/// named without a call number, so it waits for a scan to resolve it.
async fn file_owner_of_request(
    library: &LibraryStore,
    req: &AcquireRequest,
) -> Result<Option<FileOwner>> {
    match owner_of_request(library, req).await? {
        None => Ok(None),
        Some((Some(owner), _)) => Ok(Some(owner)),
        Some((None, title)) => Err(AcquireError::Other(anyhow::anyhow!(
            "title {title} has no edition yet; rescan its account before acquiring it"
        ))),
    }
}

/// The edition that owns `req`'s files, found through its account holding
/// when known, otherwise through the title its product id names.
///
/// # Returns
///
/// `None` when the title is not in the library; otherwise the owner
/// (`None` when the title has no edition yet) and the id it was found by.
///
/// # Errors
///
/// Returns an error when the library lookup fails.
async fn owner_of_request(
    library: &LibraryStore,
    req: &AcquireRequest,
) -> Result<Option<(Option<FileOwner>, String)>> {
    if let Some(holding) = req.holding_id.as_deref().filter(|id| !id.is_empty()) {
        return Ok(library
            .file_owner_of_holding(holding)
            .await?
            .map(|owner| (Some(owner), holding.to_string())));
    }
    let Some(title) = library.held_title(&req.asin, &req.account_id).await? else {
        return Ok(None);
    };
    Ok(Some((
        library.file_owner_of_holding(&title.holding_id).await?,
        title.holding_id,
    )))
}

/// [`acquire_pdf_only`] against destinations whose writes are already
/// recorded for the title ([`recording_destinations`]).
///
/// # Errors
///
/// Returns an error when the fetch, the download or a write fails.
async fn acquire_pdf_only_recorded(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    req: &AcquireRequest,
    source: &dyn ContentSource,
) -> Result<AcquireResult> {
    let primary_req = request_for_destination(req, destinations.primary_destination());

    if !primary_req.force {
        if let Some(key) = stored_edition_pdf(library, destinations, &primary_req).await? {
            return Ok(AcquireResult {
                asin: primary_req.asin.clone(),
                storage_key: key,
                written_keys: Vec::new(),
                matched_existing: true,
                from_library: false,
                store_fetches: 0,
                copies: Vec::new(),
            });
        }
    }

    // The companion PDF is named by the same templates as the audio, so it
    // gets the same refusals before anything is fetched or written.
    check_edition_paths(library, destinations, req).await?;

    let work_dir = primary_req
        .cache_dir
        .join("acquire-pdf")
        .join(&primary_req.asin);
    prepare_work_dir(library, &primary_req, &work_dir).await?;
    let result =
        download_and_store_companion_pdf(library, destinations, &primary_req, source, &work_dir)
            .await;
    cleanup_work_dir(library, primary_req.job_id.as_deref(), &work_dir).await;
    // The fetch drained the audio too; only the PDF was wanted, so nothing
    // there is worth resuming.
    remove_resume_dir(&resume_dir_for(&primary_req)).await;
    release_resume_dir(library, &primary_req).await;
    result
}

/// Fetches the title for its companion PDF and stores that file.
async fn download_and_store_companion_pdf(
    library: &LibraryStore,
    destinations: &AcquireDestinations,
    primary_req: &AcquireRequest,
    source: &dyn ContentSource,
    work_dir: &Path,
) -> Result<AcquireResult> {
    // A fill writes only the destinations it fills ([`AcquireRequest::write_destinations`]):
    // one that holds the title, or that refused the copy the fill wrote,
    // gets no PDF from it either. When some target's own options keep the
    // PDF, only those get it (a secondary that keeps PDFs beside a primary
    // that does not); an explicit PDF acquire with no destination keeping
    // PDFs still writes every target.
    let mut targets: Vec<&AcquireDestination> = destinations
        .items
        .iter()
        .filter(|dest| {
            primary_req
                .write_destinations
                .as_deref()
                .is_none_or(|only| only.is_empty() || only.contains(&dest.id))
        })
        .collect();
    if targets.iter().any(|dest| dest.options.download_pdf) {
        targets.retain(|dest| dest.options.download_pdf);
    }
    if targets.is_empty() {
        return Ok(AcquireResult {
            asin: primary_req.asin.clone(),
            storage_key: String::new(),
            written_keys: Vec::new(),
            matched_existing: false,
            from_library: false,
            store_fetches: 0,
            copies: Vec::new(),
        });
    }
    let mut download_opts = primary_req.options.clone();
    download_opts.download_pdf = true;
    let mut pdf_req = primary_req.clone();
    pdf_req.options = download_opts;
    let fetch = fetch_title_enforcing_quota(library, &pdf_req, source, work_dir).await?;

    let Some(fetched) = &fetch.companion_pdf else {
        return Err(AcquireError::Other(anyhow::anyhow!(
            "no companion PDF available for {}",
            primary_req.asin
        )));
    };
    let pdf_path = fetched_pdf_file(fetched)?;

    let asin_str = object_asin_for(library, primary_req).await;
    let mut primary_pdf_key = None;
    let mut written_keys = Vec::new();
    for dest in targets {
        let dest_req = request_for_destination(primary_req, dest);
        let audio_key = planned_storage_key(library, &dest_req).await;
        let pdf_key = sidecar_key(&audio_key, "pdf");
        let meta = sidecar_meta(&asin_str, &dest_req.title, "application/pdf", pdf_path).await;
        dest.backend.put_file(&pdf_key, pdf_path, meta).await?;
        if dest.id == destinations.primary {
            primary_pdf_key = Some(pdf_key.clone());
        }
        written_keys.push(pdf_key);
    }
    let pdf_key = primary_pdf_key
        .or_else(|| written_keys.first().cloned())
        .unwrap_or_default();
    record_pdf_status(
        library,
        primary_req,
        AcquireStatus::Acquired,
        Some(&pdf_key),
    )
    .await?;

    Ok(AcquireResult {
        asin: primary_req.asin.clone(),
        storage_key: pdf_key,
        written_keys,
        matched_existing: false,
        from_library: false,
        store_fetches: 1,
        copies: Vec::new(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    mod interrupted_downloads;
    mod owed_copies;
    mod store_records;

    use super::*;
    use bookclerk_config::MultiDestinationMode;
    use bookclerk_library::CopyState;
    use bookclerk_library::{EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload};

    #[test]
    fn a_copy_listing_names_languages_as_the_library_records_them() {
        let languages: Vec<bookclerk_config::OutputLanguage> = ["spa", "es-MX", "pt_br", "EN"]
            .iter()
            .map(|tag| bookclerk_config::OutputLanguage::parse(tag).expect("a language"))
            .collect();
        assert_eq!(listed_languages(&languages), ["es", "pt", "en"]);
    }

    /// Answers every URL containing `ok` with a fixed JPEG.
    struct FixedCovers;

    #[async_trait::async_trait]
    impl CoverImages for FixedCovers {
        async fn full_cover(&self, url: &str) -> Option<Vec<u8>> {
            url.contains("ok").then(|| b"\xFF\xD8\xFFjpeg".to_vec())
        }
    }

    #[tokio::test]
    async fn overlay_covers_come_from_the_cover_service() {
        let tmp = tempfile::tempdir().unwrap();
        let path = save_overlay_cover(
            &FixedCovers,
            "https://img.example/ok.jpg",
            "B00TEST001",
            tmp.path(),
        )
        .await
        .expect("saved");
        assert_eq!(path, tmp.path().join("B00TEST001.provider-cover.jpg"));
        assert_eq!(std::fs::read(&path).unwrap(), b"\xFF\xD8\xFFjpeg");
        assert_eq!(
            save_overlay_cover(
                &FixedCovers,
                "https://img.example/no.jpg",
                "B00TEST002",
                tmp.path()
            )
            .await,
            None
        );
        // A missing work directory is a write failure, not a panic.
        assert_eq!(
            save_overlay_cover(
                &FixedCovers,
                "https://img.example/ok.jpg",
                "B00TEST003",
                &tmp.path().join("gone")
            )
            .await,
            None
        );
        let metadata = AcquireMetadata::default();
        assert!(metadata.covers.is_none());
        assert!(metadata.with_covers(Arc::new(FixedCovers)).covers.is_some());
    }

    #[test]
    fn release_years_need_four_leading_digits() {
        assert_eq!(release_year(" 2021-05-04").as_deref(), Some("2021"));
        assert_eq!(release_year("2021").as_deref(), Some("2021"));
        assert_eq!(release_year("21-05"), None);
        assert_eq!(release_year("May 2021"), None);
    }

    pub(crate) async fn test_store() -> LibraryStore {
        LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        )
    }

    pub(crate) async fn job_id(store: &LibraryStore) -> String {
        let created = store
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::Acquire,
                payload: JobPayload::default(),
                priority: 0,
                max_attempts: 3,
                max_pending: 8,
                run_after: None,
            })
            .await
            .unwrap();
        match created {
            EnqueueOutcome::Created { id } => id,
            other => panic!("expected created: {other:?}"),
        }
    }

    fn dummy_req(cache: &Path, job_id: Option<String>, quota: Option<u64>) -> AcquireRequest {
        AcquireRequest {
            asin: "B00TEST".into(),
            holding_id: None,
            source: "audible".into(),
            account_id: "user-1".into(),
            title: "Test".into(),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            options: DownloadOptions::default(),
            files_dir: cache.to_path_buf(),
            cache_dir: cache.to_path_buf(),
            force: false,
            write_destinations: None,
            placement: None,
            job_id,
            temp_quota_bytes: quota,
            cancel: None,
            call_number: None,
            parent_call_number: None,
            metadata: AcquireMetadata::default(),
            library_copies: LibraryCopySource::default(),
            destination_keys: crate::keys::DestinationKeys::default(),
            record_as: None,
            filling: None,
            slow_down: StoreSlowDown::default(),
            edition: None,
        }
    }

    #[tokio::test]
    async fn cleanup_unregisters_only_after_successful_delete() {
        let store = test_store().await;
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let work_dir = tmp.path().join("work");
        tokio::fs::write(&work_dir, b"not-a-dir").await.unwrap();
        store
            .reserve_job_temp_path(&id, &work_dir.to_string_lossy(), 8, 1024)
            .await
            .unwrap();
        cleanup_work_dir(&store, Some(&id), &work_dir).await;
        let still = store.list_job_temp_paths(&id).await.unwrap();
        assert_eq!(still.len(), 1);

        tokio::fs::remove_file(&work_dir).await.unwrap();
        cleanup_work_dir(&store, Some(&id), &work_dir).await;
        assert!(store.list_job_temp_paths(&id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn oversized_artifact_fails_quota_expand() {
        let store = test_store().await;
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let req = dummy_req(cache, Some(id.clone()), Some(16));
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        tokio::fs::write(work_dir.join("big.bin"), vec![0u8; 64])
            .await
            .unwrap();
        assert!(enforce_work_dir_quota(&store, &req, &work_dir)
            .await
            .is_err());
    }

    struct QuotaBurstSource {
        chunk: usize,
        chunks: usize,
    }

    #[async_trait::async_trait]
    impl ContentSource for QuotaBurstSource {
        fn id(&self) -> &str {
            "quota-burst"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "quota-burst",
                name: "Quota Burst",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            opts: &FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            for i in 0..self.chunks {
                tokio::fs::write(
                    opts.cache_dir.join(format!("chunk-{i}")),
                    vec![0u8; self.chunk],
                )
                .await?;
                tokio::task::yield_now().await;
            }
            Ok(PlainFetch {
                parts: Vec::new(),
                m4b_path: None,
                cover_path: None,
                chapters: Vec::new(),
                chapter_kind: bookclerk_source::ChapterKind::Unknown,
                companion_pdf: None,
                store_records: Default::default(),
                timeline_cut: Default::default(),
            })
        }
    }

    #[tokio::test]
    async fn fetch_stops_when_source_crosses_quota_mid_write() {
        let store = test_store().await;
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let req = dummy_req(cache, Some(id), Some(20));
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        let err = fetch_title_enforcing_quota(
            &store,
            &req,
            &QuotaBurstSource {
                chunk: 16,
                chunks: 4,
            },
            &work_dir,
        )
        .await
        .expect_err("quota must fail mid-fetch");
        assert!(err.to_string().contains("quota"), "unexpected error: {err}");
    }

    /// Resume folders count against a job's budget through packaging; the
    /// fetch gets its own title's held bytes back (its drain charges them),
    /// another title's not. Each job has its own folder, and only untouched
    /// folders of others are pruned.
    #[tokio::test]
    async fn resume_folders_count_against_the_fetch_and_stale_ones_go() {
        let store = test_store().await;
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let req = dummy_req(cache, Some(id.clone()), Some(40));
        let resume = resume_dir_for(&req);
        assert_eq!(
            resume,
            cache.join(RESUME_ROOT).join(format!("B00TEST-{id}"))
        );
        assert_eq!(
            resume_dir_for(&dummy_req(cache, None, None)),
            cache.join(RESUME_ROOT).join("B00TEST")
        );
        tokio::fs::create_dir_all(&resume).await.unwrap();
        tokio::fs::write(resume.join("whole"), vec![0u8; 30])
            .await
            .unwrap();
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        assert_eq!(
            remaining_temp_budget(&store, &req, &work_dir)
                .await
                .unwrap(),
            10,
            "the held input counts while it is packaged"
        );
        let source = QuotaBurstSource {
            chunk: 16,
            chunks: 1,
        };
        let err = fetch_title_enforcing_quota(&store, &req, &source, &work_dir)
            .await
            .expect_err("30 held bytes and 16 new ones pass the 40 together");
        assert!(err.to_string().contains("quota"), "unexpected error: {err}");
        assert!(
            reserved_for(&store, &id, &resume).await.unwrap() == 0,
            "a failed fetch keeps no reservation"
        );
        tokio::fs::remove_file(work_dir.join("chunk-0"))
            .await
            .unwrap();
        let small = QuotaBurstSource {
            chunk: 10,
            chunks: 1,
        };
        fetch_title_enforcing_quota(&store, &req, &small, &work_dir)
            .await
            .expect("the title's own held bytes are the fetch's to keep");
        assert_eq!(
            reserved_for(&store, &id, &resume).await.unwrap(),
            30,
            "the download is reserved until the acquire ends"
        );
        assert!(resume.join("whole").exists(), "a recent folder is kept");

        // Another acquire's resume folder counts against this job's fetch.
        remove_resume_dir(&resume).await;
        remove_resume_dir(&resume).await;
        assert!(!resume.exists());
        let other = cache.join(RESUME_ROOT).join("B00OTHER");
        tokio::fs::create_dir_all(&other).await.unwrap();
        tokio::fs::write(other.join("whole"), vec![0u8; 30])
            .await
            .unwrap();
        tokio::fs::remove_dir_all(&work_dir).await.unwrap();
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        let err = fetch_title_enforcing_quota(&store, &req, &source, &work_dir)
            .await
            .expect_err("another title's 30 held bytes leave 10 of the 40");
        assert!(err.to_string().contains("quota"), "unexpected error: {err}");
        remove_resume_dir(&other).await;

        let root = cache.join(RESUME_ROOT);
        let old = root.join("B00OLD");
        tokio::fs::create_dir_all(&old).await.unwrap();
        tokio::fs::write(old.join("part-0001"), b"x").await.unwrap();
        tokio::fs::create_dir_all(&resume).await.unwrap();
        prune_stale_resume_dirs(&root, &resume, Duration::from_secs(3600)).await;
        assert!(old.exists(), "a folder tried within the hour stays");
        tokio::time::sleep(Duration::from_millis(20)).await;
        prune_stale_resume_dirs(&root, &resume, Duration::ZERO).await;
        assert!(!old.exists(), "an untouched folder goes");
        assert!(resume.exists(), "this title's folder stays");
        prune_stale_resume_dirs(&cache.join("missing"), &resume, Duration::ZERO).await;
    }

    /// Sets a directory's modification time, which Windows only allows
    /// through a handle with attribute-write access and backup semantics.
    fn set_dir_modified(dir: &Path, when: std::time::SystemTime) {
        let mut opts = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, which
            // opening a directory requires.
            opts.access_mode(0x0100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        opts.read(true);
        opts.open(dir).unwrap().set_modified(when).unwrap();
    }

    #[tokio::test]
    async fn stale_resume_folders_never_block_a_new_acquire() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let req = dummy_req(cache, None, Some(40));
        let work_dir = cache.join("acquire").join("B00TEST");

        // An abandoned title's download holds the whole quota.
        let old = cache.join(RESUME_ROOT).join("B00OLD");
        tokio::fs::create_dir_all(&old).await.unwrap();
        tokio::fs::write(old.join("part-0001.mp3"), vec![0u8; 40])
            .await
            .unwrap();
        let fresh = prepare_work_dir(&store, &req, &work_dir).await;
        assert!(fresh.is_err(), "a folder tried within the day still counts");
        let day_ago = std::time::SystemTime::now() - RESUME_MAX_AGE - Duration::from_secs(60);
        set_dir_modified(&old, day_ago);
        // A drain still filling its file after a day keeps the folder.
        let still = prepare_work_dir(&store, &req, &work_dir).await;
        assert!(
            still.is_err(),
            "a file written within the day keeps its folder"
        );
        assert!(old.exists());
        std::fs::OpenOptions::new()
            .write(true)
            .open(old.join("part-0001.mp3"))
            .unwrap()
            .set_modified(day_ago)
            .unwrap();
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        assert!(!old.exists(), "the stale folder was removed first");

        // This title's own resume folder filling the quota leaves its retry
        // room: the fetch takes those bytes back.
        let own = resume_dir_for(&req);
        tokio::fs::create_dir_all(&own).await.unwrap();
        tokio::fs::write(own.join("part-0001.mp3"), vec![0u8; 40])
            .await
            .unwrap();
        remove_resume_dir(&work_dir).await;
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        assert!(own.exists(), "this title's folder stays");
    }

    #[tokio::test]
    async fn packaging_stage_fails_when_work_dir_crosses_quota() {
        let store = test_store().await;
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let req = dummy_req(cache, Some(id), Some(20));
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        let err = run_stage_enforcing_quota(&store, &req, &work_dir, None, async {
            tokio::fs::write(work_dir.join("packaged.m4b"), vec![0u8; 64]).await?;
            Ok(())
        })
        .await
        .expect_err("quota must fail after an oversized packaging write");
        assert!(err.to_string().contains("quota"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn a_fetch_that_fills_the_quota_exactly_still_packages() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let req = dummy_req(cache, None, Some(100));
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        let own = resume_dir_for(&req);
        tokio::fs::create_dir_all(&own).await.unwrap();
        tokio::fs::write(own.join("whole"), vec![0u8; 100])
            .await
            .unwrap();
        assert_eq!(
            remaining_temp_budget(&store, &req, &work_dir)
                .await
                .unwrap(),
            0
        );

        // A stage that writes no scratch fits at 0 bytes remaining; one
        // that writes a single byte does not.
        run_stage_enforcing_quota(&store, &req, &work_dir, None, async { Ok(()) })
            .await
            .expect("a stage writing no scratch runs at the exact quota");
        let err = run_stage_enforcing_quota(&store, &req, &work_dir, None, async {
            tokio::fs::write(work_dir.join("packaged.m4b"), [0u8]).await?;
            Ok(())
        })
        .await
        .expect_err("a scratch byte past the exact quota must fail");
        assert!(err.to_string().contains("quota"), "unexpected error: {err}");
    }

    /// The audio goes before the PDF: a stage that runs out of room takes
    /// the PDF's, once, and the PDF then counts as failed.
    #[tokio::test]
    async fn packaging_takes_the_companion_pdfs_room() {
        let store = test_store().await;
        for owned in [false, true] {
            let id = if owned {
                Some(job_id(&store).await)
            } else {
                None
            };
            let tmp = tempfile::tempdir().unwrap();
            let cache = tmp.path();
            let work_dir = cache.join("acquire").join("B00TEST");
            let req = dummy_req(cache, id, Some(100));
            prepare_work_dir(&store, &req, &work_dir).await.unwrap();
            let own = resume_dir_for(&req);
            tokio::fs::create_dir_all(&own).await.unwrap();
            tokio::fs::write(own.join("whole"), [0u8; 40])
                .await
                .unwrap();
            let path = own.join("companion-pdf.pdf");
            tokio::fs::write(&path, [0u8; 50]).await.unwrap();
            scratch_lease(&store, &req, &own).unwrap().settle().await;
            let pdf = FetchedPdf::File(path.clone());
            assert!(fetched_pdf_file(&pdf).is_ok());

            let write = |bytes: usize| {
                let file = work_dir.join("packaged.m4b");
                async move { Ok(tokio::fs::write(file, vec![0u8; bytes]).await?) }
            };
            run_stage_enforcing_quota(&store, &req, &work_dir, Some(&pdf), write(5))
                .await
                .expect("it fits beside the PDF");
            assert!(path.exists(), "a PDF that fits stays");
            run_stage_enforcing_quota(&store, &req, &work_dir, Some(&pdf), write(55))
                .await
                .expect("it fits without the PDF");
            assert!(!path.exists());
            assert!(fetched_pdf_file(&pdf).is_err());
            run_stage_enforcing_quota(&store, &req, &work_dir, Some(&pdf), write(70))
                .await
                .expect_err("the audio alone is past the quota");
        }
    }

    /// An earlier copy may be a hard link to the download, so only the one
    /// copy made from it may change it.
    #[test]
    fn only_the_sole_copy_of_a_download_may_use_it_up() {
        for (at, applies, expected) in [
            (0, vec![true], FetchedFiles::LastUse),
            (0, vec![true, true], FetchedFiles::Kept),
            (1, vec![true, true], FetchedFiles::Kept),
            (1, vec![false, true], FetchedFiles::LastUse),
        ] {
            assert_eq!(
                FetchedFiles::of_copy(at, applies.iter().copied()),
                expected,
                "copy {at} of {applies:?}"
            );
        }
    }

    #[tokio::test]
    async fn audio_is_moved_to_be_tagged_only_when_a_copy_does_not_fit() {
        let store = test_store().await;
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let copy_dir = work_dir.join("copy-1");
        tokio::fs::create_dir_all(&copy_dir).await.unwrap();
        let out = copy_dir.join("out.m4b");
        let resume = resume_dir_for(&dummy_req(cache, Some(id.clone()), None));
        tokio::fs::create_dir_all(&resume).await.unwrap();
        let audio = resume.join("audio.m4b");
        tokio::fs::write(&audio, vec![0u8; 60]).await.unwrap();
        for (path, bytes) in [(&work_dir, 0), (&resume, 60)] {
            store
                .reserve_job_temp_path(&id, &path.to_string_lossy(), bytes, 1000)
                .await
                .unwrap();
        }
        let input = |quota: Option<u64>, may_move: bool| {
            let req = dummy_req(cache, Some(id.clone()), quota);
            let (store, copy_dir, audio, out) = (&store, &copy_dir, &audio, &out);
            async move { tagging_input(store, &req, copy_dir, audio, out, may_move).await }
        };
        assert_eq!(input(Some(120), true).await, audio, "a copy fits");
        assert_eq!(input(None, true).await, audio, "nothing bounds it");
        assert_eq!(input(Some(100), false).await, audio, "it is needed again");
        assert!(audio.exists());

        assert_eq!(input(Some(100), true).await, out);
        assert!(!audio.exists() && out.exists());
        // The room moved along, to the whole work directory's reservation.
        assert_eq!(reserved_for(&store, &id, &work_dir).await.unwrap(), 60);
        assert_eq!(reserved_for(&store, &id, &resume).await.unwrap(), 0);
        assert_eq!(input(Some(100), true).await, audio, "it is gone");
    }

    #[tokio::test]
    async fn a_titles_own_resume_bytes_never_raise_the_budget_past_the_quota() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let req = dummy_req(cache, None, Some(100));
        let other = cache.join("acquire").join("B00OTHER");
        tokio::fs::create_dir_all(&other).await.unwrap();
        tokio::fs::write(other.join("fetched.mp3"), vec![0u8; 90])
            .await
            .unwrap();
        let own = resume_dir_for(&req);
        tokio::fs::create_dir_all(&own).await.unwrap();
        tokio::fs::write(own.join("whole"), vec![0u8; 30])
            .await
            .unwrap();

        // 90 bytes elsewhere of a 100-byte quota leave this title 10 bytes,
        // however much of its own it holds.
        assert_eq!(
            remaining_temp_budget(&store, &req, &work_dir)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            remaining_temp_budget_beside(&store, &req, &work_dir, 30)
                .await
                .unwrap(),
            10
        );
    }

    #[tokio::test]
    async fn a_folder_inside_the_work_dir_shares_its_reservation() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let job_id = job_id(&store).await;
        let req = dummy_req(cache, Some(job_id), Some(100));
        let work_dir = acquire_work_dir(cache, status_key(&req));
        let copy_dir = work_dir.join(LIBRARY_COPY_DIR);
        tokio::fs::create_dir_all(&copy_dir).await.unwrap();
        tokio::fs::write(work_dir.join("fetched.mp3"), vec![0u8; 30])
            .await
            .unwrap();
        tokio::fs::write(copy_dir.join("000.flac"), vec![0u8; 40])
            .await
            .unwrap();
        enforce_work_dir_quota(&store, &req, &work_dir)
            .await
            .unwrap();

        // The 70 bytes held count once, whichever folder the file goes to.
        for dir in [&work_dir, &copy_dir] {
            assert_eq!(remaining_for_new_file(&store, &req, dir).await.unwrap(), 30);
        }
    }

    #[tokio::test]
    async fn without_a_job_the_work_dir_counts_once_against_the_quota() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path();
        let work_dir = cache.join("acquire").join("B00TEST");
        let req = dummy_req(cache, None, Some(100));
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        tokio::fs::write(work_dir.join("fetched.mp3"), vec![0u8; 60])
            .await
            .unwrap();

        // 60 bytes of a 100-byte quota leave the whole directory 100 bytes,
        // and a new file 40.
        assert_eq!(
            remaining_temp_budget(&store, &req, &work_dir)
                .await
                .unwrap(),
            100
        );
        assert_eq!(
            remaining_for_new_file(&store, &req, &work_dir)
                .await
                .unwrap(),
            40
        );

        // A stage that leaves 90 bytes fits; one that leaves 110 does not.
        run_stage_enforcing_quota(&store, &req, &work_dir, None, async {
            tokio::fs::write(work_dir.join("packaged.m4b"), vec![0u8; 30]).await?;
            Ok(())
        })
        .await
        .expect("a work directory over half the quota still fits");
        let err = run_stage_enforcing_quota(&store, &req, &work_dir, None, async {
            tokio::fs::write(work_dir.join("more.m4b"), vec![0u8; 20]).await?;
            Ok(())
        })
        .await
        .expect_err("total scratch over the quota must fail");
        assert!(err.to_string().contains("quota"), "unexpected error: {err}");

        // Another acquire's scratch still counts against this one.
        let other = cache.join("acquire").join("B00OTHER");
        tokio::fs::create_dir_all(&other).await.unwrap();
        tokio::fs::write(other.join("x"), vec![0u8; 15])
            .await
            .unwrap();
        assert_eq!(
            remaining_temp_budget(&store, &req, &work_dir)
                .await
                .unwrap(),
            85
        );

        // A directory outside the counted scratch is not subtracted.
        assert!(!counted_in_scratch(cache, &cache.join("elsewhere")));
        assert!(counted_in_scratch(
            cache,
            &cache.join("acquire-pdf").join("x")
        ));
    }

    /// The companion PDF a fake store hands over with a title, as a plugin
    /// host drains it.
    #[derive(Debug, Clone)]
    pub(super) enum StorePdf {
        /// A PDF of these bytes.
        Sends(&'static [u8]),
        /// A PDF that did not arrive.
        Fails(FetchedPdf),
    }

    impl StorePdf {
        /// The PDF for one fetch, written where the host drains files;
        /// `None` when the fetch did not ask for it.
        pub(super) async fn hand_over(
            pdf: Option<&Self>,
            opts: &FetchOptions,
        ) -> std::io::Result<Option<FetchedPdf>> {
            let Some(pdf) = pdf.filter(|_| opts.download.download_pdf) else {
                return Ok(None);
            };
            match pdf {
                Self::Fails(why) => Ok(Some(why.clone())),
                Self::Sends(bytes) => {
                    let dir = opts.resume_dir.as_ref().unwrap_or(&opts.cache_dir);
                    tokio::fs::create_dir_all(dir).await?;
                    let path = dir.join("companion-pdf.pdf");
                    tokio::fs::write(&path, bytes).await?;
                    Ok(Some(FetchedPdf::File(path)))
                }
            }
        }
    }

    /// A library keeping several copies encodes an MP3 again only when it
    /// is not already the copy's audio: one at or under the copy's bitrate
    /// is stored as it is, and another encoding is always encoded.
    #[tokio::test]
    async fn audio_already_at_a_copys_quality_is_not_encoded_again() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("book.mp3");
        std::fs::write(&path, bookclerk_tags::fixtures::tagged_mp3()).unwrap();
        let mut req = dummy_req(tmp.path(), None, None);
        req.options.format = bookclerk_config::OutputFormat::SingleMp3;
        req.options.lame = bookclerk_config::LameConfig {
            target: "bitrate".into(),
            constant_bitrate: true,
            bitrate_kbps: 320,
            ..bookclerk_config::LameConfig::default()
        };
        // One copy keeps a store's MP3 as delivered whatever its rate.
        assert!(!reencodes_mp3(&req, &[&path]).await);
        req.options.copies = vec![bookclerk_config::OutputCopy::parse("mp3:320k").unwrap()];
        assert!(
            !reencodes_mp3(&req, &[&path]).await,
            "an MP3 under 320 kbit/s is already the copy's audio"
        );
        req.options.lame.mode = "mono".into();
        req.options.lame.downsample_mono = true;
        let mono = bookclerk_media::pool()
            .read_tags(
                std::fs::metadata(&path).unwrap().len(),
                &bookclerk_media::FileRange::new(&path),
            )
            .await
            .unwrap()
            .format()
            .channels
            == Some(1);
        assert_eq!(
            reencodes_mp3(&req, &[&path]).await,
            !mono,
            "a mono copy is encoded from audio with more channels"
        );
        assert!(
            reencodes_opus(&req, &path).await,
            "an MP3 is never an Opus copy's audio"
        );
        let missing = tmp.path().join("missing.mp3");
        req.options.lame.mode = "default".into();
        req.options.lame.downsample_mono = false;
        assert!(
            reencodes_mp3(&req, &[&path, &missing]).await,
            "a file the reader cannot read is encoded"
        );
    }

    #[tokio::test]
    async fn the_offered_store_audio_carries_the_stores_chapters() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("book.mp3");
        std::fs::write(&path, bookclerk_tags::fixtures::tagged_mp3()).unwrap();
        let mut req = dummy_req(tmp.path(), None, None);
        req.options.format = bookclerk_config::OutputFormat::None;
        req.options.fixup_metadata = true;
        let plain = PlainFetch {
            parts: Vec::new(),
            m4b_path: None,
            cover_path: None,
            chapters: vec![("Opening".into(), 0), ("Middle".into(), 500)],
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        // A user's `original` copy keeps the store's bytes.
        assert_eq!(
            fixup_passthrough(
                &store,
                &req,
                tmp.path(),
                path.clone(),
                &plain,
                FetchedFiles::Kept
            )
            .await
            .unwrap(),
            path
        );
        req.options.fixup_passthrough = true;
        let fixed = fixup_passthrough(
            &store,
            &req,
            tmp.path(),
            path.clone(),
            &plain,
            FetchedFiles::Kept,
        )
        .await
        .unwrap();
        assert_ne!(fixed, path);
        assert_eq!(fixed.extension().and_then(|e| e.to_str()), Some("mp3"));
        let tags = bookclerk_media::pool()
            .read_tags(
                std::fs::metadata(&fixed).unwrap().len(),
                &bookclerk_media::FileRange::new(&fixed),
            )
            .await
            .unwrap();
        assert_eq!(
            tags.chapters.first().map(|c| c.title.as_str()),
            Some("Opening"),
            "the store's chapter titles are embedded as packaging embeds them"
        );
        // A file the fixup cannot read is stored as delivered.
        let missing = tmp.path().join("missing.mp3");
        assert_eq!(
            fixup_passthrough(
                &store,
                &req,
                tmp.path(),
                missing.clone(),
                &plain,
                FetchedFiles::Kept
            )
            .await
            .unwrap(),
            missing
        );
    }

    /// Store audio in several parts, kept for an offer, carries each
    /// part's share of the store's chapters in its own tags, since the
    /// library that takes the parts reads chapters only from them.
    #[tokio::test]
    async fn offered_store_parts_carry_their_share_of_the_chapters() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let mut parts = Vec::new();
        for n in 1..=2 {
            let path = tmp.path().join(format!("part{n}.mp3"));
            std::fs::write(&path, bookclerk_tags::fixtures::tagged_mp3()).unwrap();
            parts.push(bookclerk_source::PlainAudioPart {
                path,
                title: None,
                duration_ms: Some(1_000),
            });
        }
        let mut req = dummy_req(tmp.path(), None, None);
        req.options.format = bookclerk_config::OutputFormat::None;
        req.options.fixup_metadata = true;
        let plain = PlainFetch {
            parts: parts.clone(),
            m4b_path: None,
            cover_path: None,
            chapters: vec![("Opening".into(), 0), ("Closing".into(), 1_200)],
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        assert!(
            fixup_passthrough_parts(&store, &req, tmp.path(), &plain)
                .await
                .is_empty(),
            "a user's `original` copy keeps the store's bytes"
        );
        req.options.fixup_passthrough = true;
        let tagged = fixup_passthrough_parts(&store, &req, tmp.path(), &plain).await;
        assert_eq!(tagged.len(), 2);
        let mut firsts = Vec::new();
        for (path, part) in tagged.iter().zip(&parts) {
            assert_ne!(path, &part.path);
            let tags = bookclerk_media::pool()
                .read_tags(
                    std::fs::metadata(path).unwrap().len(),
                    &bookclerk_media::FileRange::new(path),
                )
                .await
                .unwrap();
            firsts.push(tags.chapters.first().map(|c| c.title.clone()));
        }
        assert_eq!(
            firsts,
            [Some("Opening".to_string()), Some("Opening".to_string())],
            "the second part starts inside the first chapter"
        );

        // Chapters that cannot be placed (no running times) leave each
        // part's embedded chapters as they were.
        let read_first = |path: PathBuf| async move {
            bookclerk_media::pool()
                .read_tags(
                    std::fs::metadata(&path).unwrap().len(),
                    &bookclerk_media::FileRange::new(&path),
                )
                .await
                .unwrap()
                .chapters
                .first()
                .map(|c| c.title.clone())
        };
        let embedded = read_first(parts[0].path.clone()).await;
        let mut unplaced = plain.clone();
        for part in &mut unplaced.parts {
            part.duration_ms = None;
        }
        let tagged = fixup_passthrough_parts(&store, &req, tmp.path(), &unplaced).await;
        assert_eq!(read_first(tagged[0].clone()).await, embedded);
    }

    /// The parts of one language's copy say their language even where
    /// delivered parts get no other tag, and keep their own chapters.
    #[tokio::test]
    async fn parts_of_one_languages_copy_are_tagged_with_it() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let mut parts = Vec::new();
        for n in 1..=2 {
            let path = tmp.path().join(format!("part{n}.mp3"));
            std::fs::write(&path, bookclerk_tags::fixtures::tagged_mp3()).unwrap();
            parts.push(bookclerk_source::PlainAudioPart {
                path,
                title: None,
                duration_ms: Some(1_000),
            });
        }
        let mut req = dummy_req(tmp.path(), None, None);
        req.options.format = bookclerk_config::OutputFormat::SplitMp3ByChapter;
        req.options.fixup_metadata = false;
        let plain = PlainFetch {
            parts: parts.clone(),
            m4b_path: None,
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        assert!(fixup_passthrough_parts(&store, &req, tmp.path(), &plain)
            .await
            .is_empty());
        req.options.audio_language = Some("es".into());
        let tagged = fixup_passthrough_parts(&store, &req, tmp.path(), &plain).await;
        assert_eq!(tagged.len(), 2);
        for path in &tagged {
            let tags = bookclerk_media::pool()
                .read_tags(
                    std::fs::metadata(path).unwrap().len(),
                    &bookclerk_media::FileRange::new(path),
                )
                .await
                .unwrap();
            assert_eq!(tags.streams[0].language.as_deref(), Some("es"));
            assert_eq!(tags.chapters.len(), 2, "its own chapters stay");
        }
    }

    #[test]
    fn a_vbr_mp3_copy_aims_at_its_levels_average_rate() {
        let mut lame = bookclerk_config::LameConfig {
            target: "quality".into(),
            constant_bitrate: false,
            vbr_quality: 2,
            ..bookclerk_config::LameConfig::default()
        };
        assert_eq!(mp3_target_kbps(&lame), Some(190));
        lame.vbr_quality = 42;
        assert_eq!(mp3_target_kbps(&lame), None, "no level past V9");
    }

    #[tokio::test]
    async fn opus_and_sample_rate_ceilings_decide_an_encode() {
        let tmp = tempfile::tempdir().unwrap();
        let opus = tmp.path().join("book.opus");
        std::fs::write(&opus, bookclerk_tags::fixtures::tagged_ogg_opus()).unwrap();
        let mp3 = tmp.path().join("book.mp3");
        std::fs::write(&mp3, bookclerk_tags::fixtures::tagged_mp3()).unwrap();
        let mut req = dummy_req(tmp.path(), None, None);
        req.options.format = bookclerk_config::OutputFormat::SingleMp3;
        req.options.lame = bookclerk_config::LameConfig {
            target: "bitrate".into(),
            constant_bitrate: true,
            bitrate_kbps: 320,
            ..bookclerk_config::LameConfig::default()
        };
        // One copy keeps a store's Opus file as delivered.
        assert!(!reencodes_opus(&req, &opus).await);
        req.options.copies = vec![bookclerk_config::OutputCopy::parse("mp3:320k").unwrap()];
        assert!(
            reencodes_mp3(&req, &[&opus]).await,
            "an Opus file is never an MP3 copy's audio"
        );
        req.options.opus.kbps = u16::MAX;
        req.options.opus.mono = false;
        let timed = bookclerk_media::pool()
            .read_tags(
                std::fs::metadata(&opus).unwrap().len(),
                &bookclerk_media::FileRange::new(&opus),
            )
            .await
            .unwrap()
            .duration
            .is_some_and(|d| d.ms > 0);
        assert_eq!(
            reencodes_opus(&req, &opus).await,
            !timed,
            "an Opus file under the copy's rate is kept when its running time is known"
        );
        assert!(!reencodes_mp3(&req, &[&mp3]).await);
        req.options.max_sample_rate = Some(1);
        assert!(
            reencodes_mp3(&req, &[&mp3]).await,
            "audio above the sample-rate ceiling is encoded"
        );
        assert!(
            !already_encoded(
                &req,
                &[],
                Encoded {
                    codec: bookclerk_tags::AudioCodec::Mp3,
                    kbps: None,
                    mono: false,
                },
            )
            .await
        );
    }

    /// A PDF that did not arrive stores nothing, is recorded on the PDF
    /// alone, and fails an acquire that wanted only the PDF: with the
    /// store's own "slow down" when that is why.
    #[test]
    fn a_pdf_that_did_not_arrive_says_why() {
        let held = tempfile::NamedTempFile::new().unwrap();
        let file = FetchedPdf::File(held.path().to_path_buf());
        assert_eq!(fetched_pdf_file(&file).unwrap(), held.path());
        let failed = fetched_pdf_file(&FetchedPdf::Failed("HTTP 403".into())).unwrap_err();
        assert!(failed.to_string().contains("HTTP 403"), "{failed}");
        let wait = Some(Duration::from_secs(5));
        assert!(matches!(
            fetched_pdf_file(&FetchedPdf::RateLimited(wait)),
            Err(AcquireError::Source(bookclerk_source::SourceError::RateLimited(got))) if got == wait
        ));
    }

    struct CountingSource {
        fetches: Arc<std::sync::atomic::AtomicUsize>,
        companion_pdf: Option<StorePdf>,
    }

    #[async_trait::async_trait]
    impl ContentSource for CountingSource {
        fn id(&self) -> &str {
            "crash-src"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "crash-src",
                name: "Crash",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            opts: &FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            self.fetches.fetch_add(1, Ordering::SeqCst);
            let path = opts.cache_dir.join("crash.m4b");
            tokio::fs::write(&path, b"fake-m4b").await?;
            Ok(PlainFetch {
                parts: vec![bookclerk_source::PlainAudioPart {
                    path,
                    title: Some("Crash".into()),
                    duration_ms: Some(1_000),
                }],
                m4b_path: None,
                cover_path: None,
                chapters: vec![("Crash".into(), 0)],
                chapter_kind: bookclerk_source::ChapterKind::Tracks,
                companion_pdf: StorePdf::hand_over(self.companion_pdf.as_ref(), opts).await?,
                store_records: Default::default(),
                // As Audible reports a trimmed brand intro and outro.
                timeline_cut: Some(bookclerk_source::TimelineCut {
                    lead_in_ms: 4_025,
                    tail_ms: 5_000,
                }),
            })
        }
    }

    /// The copy a library offers of the request's title, downloaded and
    /// recorded as the pipeline does for a copy from the title's store.
    async fn fetch_from_library(
        store: &LibraryStore,
        req: &AcquireRequest,
        work_dir: &Path,
    ) -> Option<LibraryFetch> {
        let offer = offered_copy(store, req).await?;
        take_library_copy(store, req, work_dir, &offer, CopyCover::Take).await
    }

    /// A request for book `uuid`'s holding that asks `copies` before the
    /// store and reads what it downloads in this process.
    async fn copy_req(
        store: &LibraryStore,
        cache: &Path,
        job: String,
        product_id: &str,
        uuid: &str,
        copies: Arc<crate::library_copies::tests::OneCopy>,
    ) -> AcquireRequest {
        let mut req = edition_req(cache, job, product_id, "user-1");
        req.holding_id = Some(holding_of(store, uuid).await);
        req.library_copies =
            LibraryCopySource::new(copies).read_by(Arc::new(bookclerk_codecs::in_process_pool()));
        req
    }

    #[tokio::test]
    async fn a_title_is_taken_from_the_copy_its_library_holds_of_the_same_store() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dest = tmp.path().join("dest");
        let destinations = title_named_destinations(&dest, puts.clone());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let audio = bookclerk_tags::fixtures::tagged_m4b();

        // The library downloaded its copy from this title's store: the
        // store is not asked, and the library's bytes are what is stored.
        let uuid = edition_book(&store, "B00COPY", "user-1", "Twin", None).await;
        let copy = MemoryCopy::new(
            Some("audible"),
            vec![
                ("Twin.m4b", FileRole::Audio, audio.clone()),
                ("Twin.cue", FileRole::Sidecar, b"FILE".to_vec()),
            ],
        );
        let (copy_fetches, taken) = (copy.fetched.clone(), copy.taken.clone());
        let copies = OneCopy::of(copy);
        let req = copy_req(
            &store,
            &cache,
            job.clone(),
            "B00COPY",
            &uuid,
            copies.clone(),
        )
        .await;
        let result = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert!(result.from_library);
        assert_eq!(result.store_fetches, 0);
        assert!(!result.matched_existing);
        assert_eq!(fetches.load(Ordering::SeqCst), 0, "the store is not asked");
        assert_eq!(copy_fetches.load(Ordering::SeqCst), 1, "only the audio");
        assert_eq!(taken.load(Ordering::SeqCst), 1);
        assert_eq!(
            *copies.asked.lock().unwrap(),
            [(
                "audible".to_string(),
                "us".to_string(),
                "B00COPY".to_string()
            )]
        );
        assert_eq!(
            std::fs::read(dest.join(&result.storage_key)).unwrap(),
            audio
        );
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.status, AcquireStatus::Acquired);
        // The result says where the audio came from.
        assert_eq!(
            serde_json::to_value(&result).unwrap()["from_library"],
            serde_json::json!(true)
        );

        // A copy the library downloaded from another store, or from a
        // store it does not know, is left alone: this title's own store
        // is asked, and nothing is downloaded from the library. What a
        // library offers from another store is asked for again once the
        // store's download is here, since the first answer may have
        // lapsed by then.
        for (n, theirs) in [Some("libro"), None].into_iter().enumerate() {
            let product = format!("B00OTHER{n}");
            let uuid = edition_book(&store, &product, "user-1", "Twin", None).await;
            let copy = MemoryCopy::new(theirs, vec![("Twin.m4b", FileRole::Audio, audio.clone())]);
            let (copy_fetches, taken) = (copy.fetched.clone(), copy.taken.clone());
            let before = fetches.load(Ordering::SeqCst);
            let copies = OneCopy::of(copy);
            let req = copy_req(&store, &cache, job.clone(), &product, &uuid, copies.clone()).await;
            let result = Box::pin(acquire_book(&store, &destinations, req, &source))
                .await
                .unwrap();
            assert!(!result.from_library);
            assert_eq!(fetches.load(Ordering::SeqCst), before + 1);
            assert_eq!(
                copies.asked.lock().unwrap().len(),
                if theirs.is_some() { 2 } else { 1 }
            );
            assert_eq!(copy_fetches.load(Ordering::SeqCst), 0);
            assert_eq!(taken.load(Ordering::SeqCst), 0);
            assert!(
                serde_json::to_value(&result)
                    .unwrap()
                    .get("from_library")
                    .is_none(),
                "a store fetch serializes as it always did"
            );
        }

        // A copy that does not arrive falls back to the store, and what
        // arrived of it is gone before the store's files are packaged.
        let uuid = edition_book(&store, "B00CUT", "user-1", "Twin", None).await;
        let mut copy = MemoryCopy::new(
            Some("audible"),
            vec![("Twin.m4b", FileRole::Audio, audio.clone())],
        );
        copy.failing = Some(0);
        let first_taken = copy.taken.clone();
        let before = fetches.load(Ordering::SeqCst);
        let req = copy_req(
            &store,
            &cache,
            job.clone(),
            "B00CUT",
            &uuid,
            OneCopy::of(copy),
        )
        .await;
        let work_dir = cache.join("acquire").join(&uuid);
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        assert!(fetch_from_library(&store, &req, &work_dir).await.is_none());
        assert!(!work_dir.join(LIBRARY_COPY_DIR).exists());
        assert_eq!(first_taken.load(Ordering::SeqCst), 0);
        let mut copy = MemoryCopy::new(
            Some("audible"),
            vec![("Twin.m4b", FileRole::Audio, audio.clone())],
        );
        copy.failing = Some(0);
        let taken = copy.taken.clone();
        let req = copy_req(
            &store,
            &cache,
            job.clone(),
            "B00CUT",
            &uuid,
            OneCopy::of(copy),
        )
        .await;
        let result = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert!(!result.from_library);
        assert_eq!(result.store_fetches, 1);
        assert_eq!(fetches.load(Ordering::SeqCst), before + 1);
        assert_eq!(taken.load(Ordering::SeqCst), 0);

        // No library holds a copy: the store, as before.
        let uuid = edition_book(&store, "B00NONE", "user-1", "Twin", None).await;
        let none = Arc::new(OneCopy::default());
        let before = fetches.load(Ordering::SeqCst);
        let req = copy_req(&store, &cache, job, "B00NONE", &uuid, none.clone()).await;
        let result = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert!(!result.from_library);
        assert_eq!(result.store_fetches, 1);
        assert_eq!(fetches.load(Ordering::SeqCst), before + 1);
        assert_eq!(none.asked.lock().unwrap().len(), 1);
    }

    /// A library's copy held in numbered parts is taken whole, with the
    /// store's catalog record, and the store is not asked.
    #[tokio::test]
    async fn a_copy_held_in_parts_is_taken_whole_with_its_catalog_record() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dest = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&dest, puts);
        for item in &mut destinations.items {
            item.options.save_metadata_json = true;
            item.options.download_clips_bookmarks = true;
        }
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let uuid = edition_book(&store, "B00PARTS", "user-1", "Parts", None).await;
        let mut copy = MemoryCopy::new(
            Some("audible"),
            vec![
                (
                    "Parts 1.mp3",
                    FileRole::Audio,
                    bookclerk_tags::fixtures::tagged_mp3(),
                ),
                (
                    "Parts 3.mp3",
                    FileRole::Part,
                    bookclerk_tags::fixtures::tagged_mp3(),
                ),
                (
                    "Parts 2.mp3",
                    FileRole::Part,
                    bookclerk_tags::fixtures::tagged_mp3(),
                ),
                (
                    "Parts.metadata.json",
                    FileRole::Sidecar,
                    b"{\"asin\":1}".to_vec(),
                ),
                ("Parts.clips.json", FileRole::Sidecar, b"[]".to_vec()),
            ],
        );
        for (file, track) in copy.listed.iter_mut().zip([1, 3, 2]) {
            file.track = Some(track);
        }
        let copy_fetches = copy.fetched.clone();
        let req = copy_req(&store, &cache, job, "B00PARTS", &uuid, OneCopy::of(copy)).await;
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(result.from_library);
        assert_eq!(result.store_fetches, 0);
        assert_eq!(fetches.load(Ordering::SeqCst), 0, "the store is not asked");
        // Three parts and the catalog record; never the clips.
        assert_eq!(copy_fetches.load(Ordering::SeqCst), 4);
        // Every part is stored, numbered in playing order, beside the
        // record named after the primary audio.
        let folder = dest.join(result.storage_key.rsplit_once('/').unwrap().0);
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !name.ends_with(".bookclerk-meta.json"))
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "Twin — Part 1.metadata.json",
                "Twin — Part 1.mp3",
                "Twin — Part 2.mp3",
                "Twin — Part 3.mp3",
            ]
        );
        assert_eq!(
            std::fs::read(folder.join("Twin — Part 1.metadata.json")).unwrap(),
            b"{\"asin\":1}"
        );
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.status, AcquireStatus::Acquired);
    }

    /// A copy is recorded as the library's before anything is stored, and
    /// one that cannot be recorded is not used: the title comes from the
    /// store and nothing of the copy stays in scratch.
    #[tokio::test]
    async fn a_copy_that_cannot_be_recorded_as_taken_is_not_used() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dest = tmp.path().join("dest");
        let destinations = title_named_destinations(&dest, puts.clone());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let audio = bookclerk_tags::fixtures::tagged_m4b();
        let uuid = edition_book(&store, "B00REC", "user-1", "Twin", None).await;
        let copy_of = || {
            let mut copy = MemoryCopy::new(
                Some("audible"),
                vec![("Twin.m4b", FileRole::Audio, audio.clone())],
            );
            copy.refuses_taken = true;
            copy
        };

        // The record is asked for once the copy is in scratch and before
        // any destination is written.
        let copy = copy_of();
        let taken = copy.taken.clone();
        let req = copy_req(
            &store,
            &cache,
            job.clone(),
            "B00REC",
            &uuid,
            OneCopy::of(copy),
        )
        .await;
        let work_dir = cache.join("acquire").join(&uuid);
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        assert!(fetch_from_library(&store, &req, &work_dir).await.is_none());
        assert_eq!(taken.load(Ordering::SeqCst), 1);
        assert_eq!(puts.load(Ordering::SeqCst), 0);
        assert!(!work_dir.join(LIBRARY_COPY_DIR).exists());

        let req = copy_req(&store, &cache, job, "B00REC", &uuid, OneCopy::of(copy_of())).await;
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(!result.from_library);
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert_eq!(
            std::fs::read(dest.join(&result.storage_key)).unwrap(),
            b"fake-m4b",
            "the store's audio is what was stored"
        );
    }

    /// With companion PDFs on, a title whose audio was taken from the
    /// library gets the PDF the library holds too, and the store is not
    /// asked at all.
    #[tokio::test]
    async fn a_title_taken_from_the_library_gets_the_librarys_pdf() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dest = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&dest, puts);
        for item in &mut destinations.items {
            item.options.download_pdf = true;
            // The packaging path removes the acquire's scratch directory
            // when it is done: the PDF must be stored before that.
            item.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        }
        let job = job_id(&store).await;
        let audio = bookclerk_tags::fixtures::tagged_m4b();
        let uuid = edition_book(&store, "B00PDF", "user-1", "Twin", None).await;
        // The store would give another PDF: it must not be the one stored.
        let pdf_source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: Some(StorePdf::Sends(b"%PDF-1.4 from the store")),
        };
        let copy = MemoryCopy::new(
            Some("audible"),
            vec![
                ("Twin.m4b", FileRole::Audio, audio.clone()),
                ("Twin.pdf", FileRole::Pdf, b"%PDF-1.4 companion".to_vec()),
            ],
        );
        let mut req = copy_req(&store, &cache, job, "B00PDF", &uuid, OneCopy::of(copy)).await;
        req.options.download_pdf = true;
        let result = acquire_book(&store, &destinations, req, &pdf_source)
            .await
            .unwrap();
        assert!(result.from_library);
        let scratch: Vec<_> = std::fs::read_dir(cache.join("acquire"))
            .map(|dir| dir.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default();
        assert!(scratch.is_empty(), "scratch was cleaned: {scratch:?}");
        assert_eq!(
            fetches.load(Ordering::SeqCst),
            0,
            "the store is not asked, for the audio or for the PDF"
        );
        assert_eq!(
            std::fs::read(dest.join(&result.storage_key)).unwrap(),
            audio
        );
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.pdf_status, AcquireStatus::Acquired);
        let pdf_key = book.pdf_storage_key.expect("the PDF was stored");
        assert!(result.written_keys.contains(&pdf_key), "{result:?}");
        assert_eq!(
            std::fs::read(dest.join(pdf_key)).unwrap(),
            b"%PDF-1.4 companion"
        );
    }

    /// A library filling another destination from that destination's own
    /// copy, after the title's PDF is already stored on the first one,
    /// writes the copy's PDF to the filled destination too, and the title
    /// keeps the PDF key it had.
    #[tokio::test]
    async fn a_filled_destination_gets_its_copys_pdf_when_the_title_has_one() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let with_pdf = |root: &Path, id: &str| {
            let mut destinations = title_named_destinations(root, puts.clone());
            for item in &mut destinations.items {
                item.options.download_pdf = true;
                item.id = DestinationId::new(id).unwrap();
            }
            destinations.primary = DestinationId::new(id).unwrap();
            destinations
        };
        let first_root = tmp.path().join("first");
        let phone_root = tmp.path().join("phone");
        let uuid = edition_book(&store, "B00FILL", "user-1", "Twin", None).await;
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let copy = || {
            MemoryCopy::new(
                Some("audible"),
                vec![
                    (
                        "Twin.m4b",
                        FileRole::Audio,
                        bookclerk_tags::fixtures::tagged_m4b(),
                    ),
                    ("Twin.pdf", FileRole::Pdf, b"%PDF-1.4 companion".to_vec()),
                ],
            )
        };
        let job = job_id(&store).await;
        for (root, id) in [(&first_root, "local"), (&phone_root, "phone")] {
            let job = job.clone();
            let mut req =
                copy_req(&store, &cache, job, "B00FILL", &uuid, OneCopy::of(copy())).await;
            req.options.download_pdf = true;
            acquire_book(&store, &with_pdf(root, id), req, &source)
                .await
                .unwrap();
        }
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        let pdf_key = book.pdf_storage_key.expect("the PDF was stored");
        assert_eq!(
            std::fs::read(first_root.join(&pdf_key)).unwrap(),
            b"%PDF-1.4 companion"
        );
        assert_eq!(
            std::fs::read(phone_root.join(&pdf_key)).unwrap(),
            b"%PDF-1.4 companion",
            "the filled destination got its copy's PDF"
        );
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
    }

    /// With companion PDFs off, the library's PDF is neither downloaded
    /// nor stored.
    #[tokio::test]
    async fn a_librarys_pdf_is_left_alone_when_companion_pdfs_are_off() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dest = tmp.path().join("dest");
        let destinations = title_named_destinations(&dest, puts);
        let job = job_id(&store).await;
        let uuid = edition_book(&store, "B00NOPDF", "user-1", "Twin", None).await;
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let copy = MemoryCopy::new(
            Some("audible"),
            vec![
                (
                    "Twin.m4b",
                    FileRole::Audio,
                    bookclerk_tags::fixtures::tagged_m4b(),
                ),
                ("Twin.pdf", FileRole::Pdf, b"%PDF-1.4 companion".to_vec()),
            ],
        );
        let copy_fetches = copy.fetched.clone();
        let mut req = copy_req(&store, &cache, job, "B00NOPDF", &uuid, OneCopy::of(copy)).await;
        req.options.download_pdf = false;
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(result.from_library);
        assert_eq!(copy_fetches.load(Ordering::SeqCst), 1, "the audio alone");
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.pdf_storage_key, None);
    }

    /// A library's copy from another store is compared with the title's
    /// own store download once: the better of the two is stored, and the
    /// library's word for its copy is checked against the file it sent.
    #[tokio::test]
    async fn a_copy_from_another_store_replaces_the_download_only_when_better() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;
        use bookclerk_tags::fixtures::{tagged_flac, tagged_mp3};

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let job = job_id(&store).await;
        let uuid = edition_book(&store, "B00CMP", "user-1", "Twin", None).await;
        let work_dir = cache.join("acquire").join(&uuid);

        // The title's own download: a lossy MP3 with a cover and a PDF.
        let own = |work_dir: &Path| {
            let audio = work_dir.join("own.mp3");
            let cover = work_dir.join("own.jpg");
            std::fs::write(&audio, tagged_mp3()).unwrap();
            std::fs::write(&cover, b"jpeg").unwrap();
            PlainFetch {
                parts: vec![bookclerk_source::PlainAudioPart {
                    path: audio,
                    title: None,
                    duration_ms: None,
                }],
                m4b_path: None,
                cover_path: Some(cover),
                chapters: Vec::new(),
                chapter_kind: bookclerk_source::ChapterKind::Unknown,
                companion_pdf: Some(FetchedPdf::File(work_dir.join("own.pdf"))),
                store_records: Default::default(),
                timeline_cut: Default::default(),
            }
        };
        // What the library says of its copy, and the file it sends.
        let holding = holding_of(&store, &uuid).await;
        let compare = |claims: (Option<u32>, bool), audio: Vec<u8>, name: &'static str| {
            let mut copy = MemoryCopy::new(Some("libro"), vec![(name, FileRole::Audio, audio)]);
            copy.claims = claims;
            let (fetched, taken) = (copy.fetched.clone(), copy.taken.clone());
            let mut req = edition_req(&cache, job.clone(), "B00CMP", "user-1");
            req.holding_id = Some(holding.clone());
            req.library_copies = LibraryCopySource::new(OneCopy::of(copy))
                .read_by(Arc::new(bookclerk_codecs::in_process_pool()));
            // Files are kept as delivered, so a FLAC copy can be stored.
            req.options.format = bookclerk_config::OutputFormat::None;
            (req, fetched, taken)
        };

        // A lossless copy beats the lossy download: it is recorded as
        // taken and stored as the other store's, with the download's
        // cover and PDF, and the download stays in scratch in case the
        // copy does not package.
        let (req, fetched, taken) = compare((Some(700), true), tagged_flac(), "Twin.flac");
        prepare_work_dir(&store, &req, &work_dir).await.unwrap();
        let offer = offered_copy(&store, &req).await.unwrap();
        assert!(!offer.same_store);
        let own_fetch = own(&work_dir);
        let Compared::Library {
            better,
            own: kept_download,
        } = replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await
        else {
            panic!("the lossless copy is kept");
        };
        assert_eq!(
            better.parts[0].path,
            work_dir.join(LIBRARY_COPY_DIR).join("000.flac")
        );
        assert_eq!(kept_download.parts[0].path, work_dir.join("own.mp3"));
        assert_eq!(better.cover_path, Some(work_dir.join("own.jpg")));
        assert_eq!(
            better.companion_pdf,
            Some(FetchedPdf::File(work_dir.join("own.pdf")))
        );
        assert!(work_dir.join("own.mp3").exists());
        assert_eq!(taken.load(Ordering::SeqCst), 1);
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        assert_eq!(
            req.library_copies.stored_from().get().as_deref(),
            Some("libro")
        );
        remove_library_copy(&work_dir.join(LIBRARY_COPY_DIR)).await;

        // Only the audio is replaced: the download's cover stays when the
        // library sends one too, and the library's stands in when the
        // store sent none.
        for own_cover in [true, false] {
            let mut copy = MemoryCopy::new(
                Some("libro"),
                vec![
                    ("Twin.flac", FileRole::Audio, tagged_flac()),
                    ("cover.png", FileRole::Cover, b"png".to_vec()),
                ],
            );
            copy.claims = (Some(700), true);
            let copy_fetches = copy.fetched.clone();
            let mut req = copy_req(
                &store,
                &cache,
                job.clone(),
                "B00CMP",
                &uuid,
                OneCopy::of(copy),
            )
            .await;
            req.options.format = bookclerk_config::OutputFormat::None;
            let offer = offered_copy(&store, &req).await.unwrap();
            let mut own_fetch = own(&work_dir);
            if !own_cover {
                own_fetch.cover_path = None;
            }
            let Compared::Library { better, .. } =
                replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await
            else {
                panic!("the lossless copy is kept");
            };
            let cover = better.cover_path.unwrap();
            if own_cover {
                assert_eq!(cover, work_dir.join("own.jpg"));
                // The library's cover is not even downloaded.
                assert_eq!(copy_fetches.load(Ordering::SeqCst), 1);
            } else {
                assert_eq!(copy_fetches.load(Ordering::SeqCst), 2);
                assert!(cover.starts_with(work_dir.join(LIBRARY_COPY_DIR)));
                assert_eq!(std::fs::read(&cover).unwrap(), b"png");
            }
            remove_library_copy(&work_dir.join(LIBRARY_COPY_DIR)).await;
        }

        // A better copy in parts that an output re-encoding the audio
        // cannot take as one encoding (a FLAC primary, then an MP3 part)
        // leaves the store's download in place, though its primary alone
        // decodes.
        let mut copy = MemoryCopy::new(
            Some("libro"),
            vec![
                ("Twin 1.flac", FileRole::Audio, tagged_flac()),
                ("Twin 2.mp3", FileRole::Part, tagged_mp3()),
            ],
        );
        copy.claims = (Some(700), true);
        for (file, track) in copy.listed.iter_mut().zip([1, 2]) {
            file.track = Some(track);
        }
        let mixed_taken = copy.taken.clone();
        let req = copy_req(
            &store,
            &cache,
            job.clone(),
            "B00CMP",
            &uuid,
            OneCopy::of(copy),
        )
        .await;
        assert!(!keeps_delivered(&req), "the default output re-encodes");
        let offer = offered_copy(&store, &req).await.unwrap();
        let Compared::Own(kept) =
            replace_with_better_copy(&store, &req, &work_dir, &offer, own(&work_dir)).await
        else {
            panic!("a copy in mixed encodings does not replace the download");
        };
        assert_eq!(kept.parts[0].path, work_dir.join("own.mp3"));
        assert!(work_dir.join("own.mp3").exists());
        assert_eq!(mixed_taken.load(Ordering::SeqCst), 0);
        assert!(!work_dir.join(LIBRARY_COPY_DIR).exists());

        // A copy the library says is no better is not even downloaded.
        let (req, fetched, taken) = compare((None, false), tagged_flac(), "Twin.flac");
        let offer = offered_copy(&store, &req).await.unwrap();
        let own_fetch = own(&work_dir);
        assert!(matches!(
            replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await,
            Compared::Own(_)
        ));
        assert_eq!(fetched.load(Ordering::SeqCst), 0);
        assert_eq!(taken.load(Ordering::SeqCst), 0);
        assert!(work_dir.join("own.mp3").exists());
        assert_eq!(req.library_copies.stored_from().get(), None);

        // A copy said to be lossless that is the same lossy file: this
        // install's own probe decides, and the download is kept.
        let (req, fetched, taken) = compare((Some(900), true), tagged_mp3(), "Twin.mp3");
        let offer = offered_copy(&store, &req).await.unwrap();
        let own_fetch = own(&work_dir);
        assert!(matches!(
            replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await,
            Compared::Own(_)
        ));
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        assert_eq!(taken.load(Ordering::SeqCst), 0);
        assert!(!work_dir.join(LIBRARY_COPY_DIR).exists());
        assert!(work_dir.join("own.mp3").exists());
        assert_eq!(req.library_copies.stored_from().get(), None);

        // A better copy that does not fit in scratch beside the download
        // is not downloaded: the budget counts what the download holds.
        let flac_len = u64::try_from(tagged_flac().len()).unwrap();
        let (mut req, fetched, taken) = compare((Some(700), true), tagged_flac(), "Twin.flac");
        let own_fetch = own(&work_dir);
        req.temp_quota_bytes = Some(dir_size(&work_dir).await + flac_len - 1);
        assert!(req.job_id.is_some());
        let offer = offered_copy(&store, &req).await.unwrap();
        assert!(matches!(
            replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await,
            Compared::Own(_)
        ));
        assert_eq!(fetched.load(Ordering::SeqCst), 0);
        assert_eq!(taken.load(Ordering::SeqCst), 0);
        assert!(work_dir.join("own.mp3").exists());

        // One that fits, but leaves no room to package it beside the
        // download, is dropped before it is recorded as taken.
        let (mut req, fetched, taken) = compare((Some(700), true), tagged_flac(), "Twin.flac");
        let own_fetch = own(&work_dir);
        req.temp_quota_bytes = Some(dir_size(&work_dir).await + flac_len * 3 - 1);
        let offer = offered_copy(&store, &req).await.unwrap();
        assert!(matches!(
            replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await,
            Compared::Own(_)
        ));
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        assert_eq!(taken.load(Ordering::SeqCst), 0);
        assert!(!work_dir.join(LIBRARY_COPY_DIR).exists());
        assert!(work_dir.join("own.mp3").exists());

        // A lossless copy is used by an output that repackages the audio
        // too: the media worker decodes FLAC.
        let (mut req, fetched, _) = compare((Some(700), true), tagged_flac(), "Twin.flac");
        req.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        let offer = offered_copy(&store, &req).await.unwrap();
        let own_fetch = own(&work_dir);
        assert!(matches!(
            replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await,
            Compared::Library { .. }
        ));
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        remove_library_copy(&work_dir.join(LIBRARY_COPY_DIR)).await;

        // A lossy MP4 copy is used by an output that repackages audio
        // only when its encoding is one the media worker decodes: the
        // same file with an AC-4 sample entry is downloaded, read and
        // dropped, and the store's download is kept.
        let bigger_m4b = |entry: &[u8; 4]| {
            let mut file = bookclerk_tags::fixtures::tagged_m4b();
            let at = file.windows(4).position(|w| w == b"mp4a").unwrap();
            file[at..at + 4].copy_from_slice(entry);
            file.extend(bookclerk_tags::fixtures::mp4_box(
                b"free",
                // Enough to give the 90 s fixture a higher bitrate than
                // the download's.
                &vec![0; 2 << 20],
            ));
            file
        };
        let eac3 = bookclerk_media::capabilities::decodes(bookclerk_tags::AudioCodec::Eac3);
        for (entry, used) in [(b"mp4a", true), (b"ec-3", eac3), (b"ac-4", false)] {
            let (mut req, fetched, _) = compare((Some(900), false), bigger_m4b(entry), "Twin.m4b");
            req.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
            let offer = offered_copy(&store, &req).await.unwrap();
            let own_fetch = own(&work_dir);
            let compared =
                replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await;
            assert_eq!(
                matches!(compared, Compared::Library { .. }),
                used,
                "{entry:?}"
            );
            assert_eq!(fetched.load(Ordering::SeqCst), 1);
            assert!(work_dir.join("own.mp3").exists(), "{entry:?}");
            remove_library_copy(&work_dir.join(LIBRARY_COPY_DIR)).await;
        }

        // A better copy that cannot be recorded as taken is not used.
        let mut copy = MemoryCopy::new(
            Some("libro"),
            vec![("Twin.flac", FileRole::Audio, tagged_flac())],
        );
        copy.claims = (Some(700), true);
        copy.refuses_taken = true;
        let mut req = copy_req(
            &store,
            &cache,
            job.clone(),
            "B00CMP",
            &uuid,
            OneCopy::of(copy),
        )
        .await;
        req.options.format = bookclerk_config::OutputFormat::None;
        let offer = offered_copy(&store, &req).await.unwrap();
        let own_fetch = own(&work_dir);
        assert!(matches!(
            replace_with_better_copy(&store, &req, &work_dir, &offer, own_fetch).await,
            Compared::Own(_)
        ));
        assert!(!work_dir.join(LIBRARY_COPY_DIR).exists());
        assert_eq!(req.library_copies.stored_from().get(), None);

        // A download this install cannot probe is kept as it is.
        let (req, fetched, _) = compare((Some(700), true), tagged_flac(), "Twin.flac");
        let offer = offered_copy(&store, &req).await.unwrap();
        let mut unreadable = own(&work_dir);
        std::fs::write(&unreadable.parts[0].path, b"not audio").unwrap();
        unreadable.cover_path = None;
        assert!(matches!(
            replace_with_better_copy(&store, &req, &work_dir, &offer, unreadable).await,
            Compared::Own(_)
        ));
        assert_eq!(fetched.load(Ordering::SeqCst), 0);
    }

    struct CountingBackend {
        inner: bookclerk_storage::LocalFsBackend,
        puts: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl StorageBackend for CountingBackend {
        fn name(&self) -> &'static str {
            "counting"
        }

        fn clone_box(&self) -> Box<dyn StorageBackend> {
            Box::new(Self {
                inner: self.inner.clone(),
                puts: self.puts.clone(),
            })
        }

        async fn put(
            &self,
            key: &str,
            data: bytes::Bytes,
            meta: ObjectMeta,
        ) -> bookclerk_storage::Result<()> {
            self.puts.fetch_add(1, Ordering::SeqCst);
            self.inner.put(key, data, meta).await
        }

        async fn put_file(
            &self,
            key: &str,
            path: &Path,
            meta: ObjectMeta,
        ) -> bookclerk_storage::Result<()> {
            self.puts.fetch_add(1, Ordering::SeqCst);
            self.inner.put_file(key, path, meta).await
        }

        async fn get(&self, key: &str) -> bookclerk_storage::Result<bytes::Bytes> {
            self.inner.get(key).await
        }

        async fn exists(&self, key: &str) -> bookclerk_storage::Result<bool> {
            self.inner.exists(key).await
        }

        async fn list(
            &self,
            prefix: &str,
        ) -> bookclerk_storage::Result<Vec<bookclerk_storage::ObjectInfo>> {
            self.inner.list(prefix).await
        }

        async fn probe(
            &self,
            key: &str,
        ) -> bookclerk_storage::Result<bookclerk_storage::ObjectProbe> {
            self.inner.probe(key).await
        }

        async fn copy(&self, from: &str, to: &str) -> bookclerk_storage::Result<()> {
            self.inner.copy(from, to).await
        }

        async fn delete(&self, key: &str) -> bookclerk_storage::Result<()> {
            self.inner.delete(key).await
        }

        async fn list_page(
            &self,
            prefix: &str,
            cursor: Option<&str>,
            limit: u32,
        ) -> bookclerk_storage::Result<bookclerk_storage::ListPage> {
            self.inner.list_page(prefix, cursor, limit).await
        }

        async fn get_stream(
            &self,
            key: &str,
            range: Option<bookclerk_storage::ByteRange>,
        ) -> bookclerk_storage::Result<(
            bookclerk_storage::ObjectProbe,
            std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
        )> {
            self.inner.get_stream(key, range).await
        }

        async fn put_stream(
            &self,
            key: &str,
            body: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
            meta: ObjectMeta,
        ) -> bookclerk_storage::Result<bookclerk_storage::PutStreamResult> {
            self.puts.fetch_add(1, Ordering::SeqCst);
            self.inner.put_stream(key, body, meta).await
        }
    }

    fn counting_destinations(
        root: &Path,
        puts: Arc<std::sync::atomic::AtomicUsize>,
    ) -> AcquireDestinations {
        counting_destinations_with(root, puts, false)
    }

    fn counting_destinations_with(
        root: &Path,
        puts: Arc<std::sync::atomic::AtomicUsize>,
        download_pdf: bool,
    ) -> AcquireDestinations {
        let options = DownloadOptions {
            format: bookclerk_config::OutputFormat::None,
            fixup_metadata: false,
            download_pdf,
            ..DownloadOptions::default()
        };
        AcquireDestinations {
            items: vec![AcquireDestination {
                id: DestinationId::new("local").unwrap(),
                backend: Box::new(CountingBackend {
                    inner: bookclerk_storage::LocalFsBackend::new(root.to_path_buf()).unwrap(),
                    puts,
                }),
                options,
                filter: bookclerk_config::DestinationFilter::default(),
            }],
            primary: DestinationId::new("local").unwrap(),
            multi_destination: MultiDestinationMode::RefetchAll,
            store: crate::StoreAccess::Open,
        }
    }

    #[tokio::test]
    async fn restart_after_destination_write_does_not_repeat_put() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("library.db");
        let dest_root = tmp.path().join("dest");
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let book_uuid;
        let job_id;
        {
            let store = bookclerk_db_testkit_store::sqlite::open_store(&db_path)
                .await
                .unwrap();
            store
                .upsert_account("audible", "user-1", "us", None, true, "audible")
                .await
                .unwrap();
            let book = store
                .upsert_book(&bookclerk_library::NewBook::minimal(
                    "B00CRASH", "user-1", "us", "Crash",
                ))
                .await
                .unwrap();
            book_uuid = book.holding_id.clone();
            let created = store
                .enqueue_job(EnqueueJobSpec {
                    kind: JobKind::Acquire,
                    payload: JobPayload {
                        account: Some("user-1".into()),
                        title: Some(book.holding_id.clone()),
                        ..Default::default()
                    },
                    priority: 0,
                    max_attempts: 3,
                    max_pending: 8,
                    run_after: None,
                })
                .await
                .unwrap();
            let EnqueueOutcome::Created { id } = created else {
                panic!("expected created: {created:?}");
            };
            job_id = id.clone();
            let claimed = store
                .claim_next_job(
                    bookclerk_library::JobResourceClass::Network,
                    "worker-crash",
                    60,
                )
                .await
                .unwrap()
                .expect("claim");
            assert_eq!(claimed.id, id);

            let book_uuid_for_record = book.holding_id.clone();
            let mut req = dummy_req(&cache, Some(id.clone()), None);
            req.asin = "B00CRASH".into();
            req.holding_id = Some(holding_of(&store, &book.holding_id).await);
            req.title = "Crash".into();
            req.options.format = bookclerk_config::OutputFormat::None;
            req.options.fixup_metadata = false;
            let destinations = counting_destinations(&dest_root, puts.clone());
            let first = acquire_book(
                &store,
                &destinations,
                req,
                &CountingSource {
                    fetches: fetches.clone(),
                    companion_pdf: None,
                },
            )
            .await
            .expect("first acquire must write the destination");
            assert!(!first.matched_existing);
            assert_eq!(puts.load(Ordering::SeqCst), 1);
            // The written key is recorded for the book's edition on its
            // destination, with its role.
            let recorded = store
                .edition_file("local", &first.storage_key)
                .await
                .unwrap()
                .expect("the acquire records the key it wrote");
            let owner = store
                .file_owner_of_holding(&book_uuid_for_record)
                .await
                .unwrap()
                .expect("the upsert resolves the book to an edition");
            assert_eq!(recorded.owner, owner);
            assert!(bookclerk_library::AcquireWriter::is_acquire(
                &recorded.writer
            ));
            assert_eq!(fetches.load(Ordering::SeqCst), 1);

            // Crash window: destination succeeded and the book is acquired, but
            // `complete_job` never ran. Expire the lease so restart can reclaim.
            assert!(store
                .heartbeat_job(&claimed.fence().expect("fence"), 0, None)
                .await
                .unwrap());
        }

        let store = bookclerk_db_testkit_store::sqlite::open_store(&db_path)
            .await
            .unwrap();
        assert_eq!(store.reclaim_expired_leases().await.unwrap(), 1);
        let retry = store
            .claim_next_job(
                bookclerk_library::JobResourceClass::Network,
                "worker-retry",
                60,
            )
            .await
            .unwrap()
            .expect("retry claim");
        assert_eq!(retry.id, job_id);
        assert_eq!(retry.attempt_count, 2);

        let mut req = dummy_req(&cache, Some(job_id.clone()), None);
        req.asin = "B00CRASH".into();
        req.holding_id = Some(holding_of(&store, &book_uuid).await);
        req.title = "Crash".into();
        req.options.format = bookclerk_config::OutputFormat::None;
        req.options.fixup_metadata = false;
        let destinations = counting_destinations(&dest_root, puts.clone());
        let second = acquire_book(
            &store,
            &destinations,
            req,
            &CountingSource {
                fetches: fetches.clone(),
                companion_pdf: None,
            },
        )
        .await
        .expect("retry acquire must skip the already-written destination");
        assert!(second.matched_existing);
        assert_eq!(puts.load(Ordering::SeqCst), 1);
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert!(store
            .complete_job(&retry.fence().expect("fence"), Some("acquired=1"))
            .await
            .unwrap());
    }

    /// The account holding of book `uuid`, which acquire requests name.
    async fn holding_of(store: &LibraryStore, uuid: &str) -> String {
        store
            .acquire_title_of_holding(uuid)
            .await
            .unwrap()
            .expect("the upsert resolves the book to a holding")
            .holding_id
    }

    /// Upserts `product_id` as `title` on `account` (creating the account)
    /// and returns the book's uuid.
    pub(super) async fn edition_book(
        store: &LibraryStore,
        product_id: &str,
        account: &str,
        title: &str,
        narrators: Option<&str>,
    ) -> String {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = bookclerk_library::NewBook::minimal(product_id, account, "us", title);
        book.narrators = narrators.map(str::to_owned);
        store.upsert_book(&book).await.unwrap().holding_id
    }

    /// A request for `product_id` on `account` named by `<title>`
    /// alone, so two editions of one title plan the same key.
    pub(super) fn edition_req(
        cache: &Path,
        job: String,
        product_id: &str,
        account: &str,
    ) -> AcquireRequest {
        let mut req = dummy_req(cache, Some(job), None);
        req.asin = product_id.into();
        req.account_id = account.into();
        // No holding: written by product id and account, as a request
        // without a known holding is.
        req.title = "Twin".into();
        req
    }

    /// Destinations writing to `root` with titles named
    /// `<title> [<call number>]/<title>`.
    pub(super) fn title_named_destinations(
        root: &Path,
        puts: Arc<std::sync::atomic::AtomicUsize>,
    ) -> AcquireDestinations {
        let mut destinations = counting_destinations(root, puts);
        for item in &mut destinations.items {
            item.options.folder_template = Some("<title> [<call number>]".into());
            item.options.file_template = Some("<title>".into());
        }
        destinations
    }

    /// The `<call number>` of `uuid`'s edition.
    pub(super) async fn short_id(store: &LibraryStore, uuid: &str) -> String {
        store
            .edition_of_holding(uuid)
            .await
            .unwrap()
            .map(|edition| bookclerk_library::call_number(&edition).unwrap())
            .unwrap()
    }

    /// A store that sends real audio: an M4B the media worker decodes,
    /// with a cover and, when set, a companion PDF.
    pub(super) struct RealAudioSource {
        /// Fetches asked for.
        pub(super) fetches: Arc<std::sync::atomic::AtomicUsize>,
        /// The title's companion PDF.
        pub(super) companion_pdf: Option<StorePdf>,
        /// True when the store sends a lossy MP3 of lower bitrate than the
        /// M4B ([`real_m4b`]) instead of the M4B itself.
        pub(super) mp3: bool,
        /// Store track markers the fetch reports, `(title, start ms)`.
        pub(super) chapters: Vec<(String, u64)>,
    }

    /// Writes four seconds of real AAC audio as an M4B at `path` (about
    /// 98 kb/s by the probe's size over duration).
    fn real_m4b(path: &Path) {
        bookclerk_codecs::package_m4b_from_pcm(
            &vec![0i16; 48_000 * 2 * 4],
            48_000,
            2,
            path,
            &[("One".to_string(), 0)],
        )
        .unwrap();
    }

    /// An M4B whose tags and probe read like [`real_m4b`]'s but whose
    /// audio cannot be decoded: its chunk offsets point past the file's end.
    fn undecodable_m4b(dir: &Path) -> Vec<u8> {
        let path = dir.join("undecodable.m4b");
        real_m4b(&path);
        let mut bytes = std::fs::read(&path).unwrap();
        let stco = bytes.windows(4).position(|w| w == b"stco").unwrap();
        let count = u32::from_be_bytes(bytes[stco + 8..stco + 12].try_into().unwrap());
        for at in 0..usize::try_from(count).unwrap() {
            let offset = stco + 12 + at * 4;
            bytes[offset..offset + 4].copy_from_slice(&0x7FFF_0000u32.to_be_bytes());
        }
        bytes
    }

    #[async_trait::async_trait]
    impl ContentSource for RealAudioSource {
        fn id(&self) -> &str {
            "audible"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "audible",
                name: "Real",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            opts: &FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            self.fetches.fetch_add(1, Ordering::SeqCst);
            let m4b = opts.cache_dir.join("store.m4b");
            real_m4b(&m4b);
            let cover = opts.cache_dir.join("store.jpg");
            tokio::fs::write(&cover, b"store jpeg").await?;
            // Like a storefront, hand back the store's records only when asked.
            let mut store_records = bookclerk_source::StoreRecords::default();
            if opts.download.save_metadata_json {
                let path = opts.cache_dir.join("store.metadata.json");
                tokio::fs::write(&path, br#"{"asin":"store"}"#).await?;
                store_records.catalog_record = Some(path);
            }
            if opts.download.download_clips_bookmarks {
                let path = opts.cache_dir.join("store.clips.json");
                tokio::fs::write(&path, br#"{"records":[]}"#).await?;
                store_records.annotations = Some(path);
            }
            let (m4b_path, parts) = if self.mp3 {
                let mp3 = opts.cache_dir.join("store.mp3");
                let lame = bookclerk_config::LameConfig {
                    target: "bitrate".into(),
                    constant_bitrate: true,
                    bitrate_kbps: 32,
                    ..bookclerk_config::LameConfig::default()
                };
                encode_to_mp3(&m4b, &mp3, &lame, Some(22_050), None)
                    .await
                    .map_err(|err| bookclerk_source::SourceError::api(err.to_string()))?;
                tokio::fs::remove_file(&m4b).await?;
                let part = bookclerk_source::PlainAudioPart {
                    path: mp3,
                    title: None,
                    duration_ms: None,
                };
                (None, vec![part])
            } else {
                (Some(m4b), Vec::new())
            };
            Ok(PlainFetch {
                parts,
                m4b_path,
                cover_path: Some(cover),
                chapters: self.chapters.clone(),
                chapter_kind: bookclerk_source::ChapterKind::Unknown,
                companion_pdf: StorePdf::hand_over(self.companion_pdf.as_ref(), opts).await?,
                store_records,
                timeline_cut: Default::default(),
            })
        }
    }

    /// Runs the media worker in this process for the rest of the test
    /// binary, so real audio encodes without the confined helper.
    pub(super) fn media_in_process() {
        bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
    }

    #[tokio::test]
    async fn a_library_copy_that_does_not_package_is_stored_from_the_store() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy, QueuedCopies};
        use bookclerk_library::FileRole;

        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dest = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&dest, puts.clone());
        // The output re-encodes the audio, so a copy whose samples do not
        // decode fails in the media worker.
        for item in &mut destinations.items {
            item.options.format = bookclerk_config::OutputFormat::SingleMp3;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;

        // A copy from the title's own store whose tags read but whose
        // audio is not audio: it is taken, fails packaging, and the store
        // is asked instead.
        let uuid = edition_book(&store, "B00BAD", "user-1", "Twin", None).await;
        let mut copy = MemoryCopy::new(
            Some("audible"),
            vec![(
                "Twin.m4b",
                FileRole::Audio,
                bookclerk_tags::fixtures::tagged_m4b(),
            )],
        );
        copy.supplier = Some(den());
        let taken = copy.taken.clone();
        let mut req = copy_req(
            &store,
            &cache,
            job.clone(),
            "B00BAD",
            &uuid,
            OneCopy::of(copy),
        )
        .await;
        req.options = destinations.primary_destination().options.clone();
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .expect("the store's download is stored");
        assert_eq!(taken.load(Ordering::SeqCst), 1, "the copy was taken first");
        assert_eq!(
            fetches.load(Ordering::SeqCst),
            1,
            "then the store was asked"
        );
        assert_eq!(result.store_fetches, 1, "one store download to count");
        assert!(!result.from_library);
        assert!(result.storage_key.ends_with(".mp3"), "{result:?}");
        let probe = store
            .edition_file_probe("local", &result.storage_key)
            .await
            .unwrap()
            .expect("the stored audio was probed");
        assert_eq!(probe.content_type, "audio/mpeg");
        assert_eq!(probe.source_store.as_deref(), Some("audible"));
        let origin = store
            .file_origin("local", &result.storage_key)
            .await
            .unwrap();
        assert_eq!(origin.supplier, None, "the store's download is stored");
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.status, AcquireStatus::Acquired);

        // A copy from another store that beats the store's MP3 by its
        // probe, and so replaces it, but whose audio does not decode: the
        // download it was compared with is stored, and the store is not
        // asked a second time.
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: true,
            chapters: Vec::new(),
        };
        edition_book(&store, "B00BADOTHER", "user-1", "Twin", None).await;
        let bad = || {
            let mut copy = MemoryCopy::new(
                Some("libro"),
                vec![("Twin.m4b", FileRole::Audio, undecodable_m4b(tmp.path()))],
            );
            copy.claims = (Some(98), false);
            copy
        };
        // Asked once before the store download and once after it.
        let (first, second) = (bad(), bad());
        let taken = second.taken.clone();
        let mut req = edition_req(&cache, job, "B00BADOTHER", "user-1");
        req.library_copies = LibraryCopySource::new(QueuedCopies::of(vec![first, second]))
            .read_by(Arc::new(bookclerk_codecs::in_process_pool()));
        req.options = destinations.primary_destination().options.clone();
        let before = fetches.load(Ordering::SeqCst);
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .expect("the store's download is stored");
        assert_eq!(
            taken.load(Ordering::SeqCst),
            1,
            "the copy won and was taken"
        );
        assert_eq!(
            fetches.load(Ordering::SeqCst),
            before + 1,
            "not fetched again"
        );
        assert_eq!(result.store_fetches, 1, "one store download to count");
        assert!(!result.from_library);
        let probe = store
            .edition_file_probe("local", &result.storage_key)
            .await
            .unwrap()
            .expect("the stored audio was probed");
        assert_eq!(
            probe.source_store.as_deref(),
            Some("audible"),
            "the file is the store's, not the other store's"
        );
        let scratch: Vec<_> = std::fs::read_dir(cache.join("acquire"))
            .map(|dir| dir.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default();
        assert!(scratch.is_empty(), "scratch was cleaned: {scratch:?}");
    }

    /// The store's catalog record and the account's clips are stored beside
    /// the audio as `<name>.metadata.json` and `<name>.clips.json`, each only
    /// on a destination that asked for it, even when the primary asked for
    /// neither; their keys are among the written keys, and a destination
    /// filled later from a stored copy is fetched again to get them.
    #[tokio::test]
    async fn the_store_records_are_stored_beside_the_audio_when_asked() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        let second_root = tmp.path().join("second");
        let mut second = title_named_destinations(&second_root, Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        for item in &mut destinations.items {
            item.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
            let wants = item.id.as_str() == "second";
            item.options.save_metadata_json = wants;
            item.options.download_clips_bookmarks = wants;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        edition_book(&store, "B00REC", "user-1", "Records", None).await;
        // The second destination is unavailable at first: its root is a
        // file, so every write under it fails.
        std::fs::remove_dir_all(&second_root).unwrap();
        std::fs::write(&second_root, b"not a folder").unwrap();

        let req = edition_req(&cache, job.clone(), "B00REC", "user-1");
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        let stem = result
            .storage_key
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_owned())
            .unwrap();
        // The primary asked for neither record.
        assert!(!primary_root.join(format!("{stem}.metadata.json")).exists());
        assert!(!primary_root.join(format!("{stem}.clips.json")).exists());

        // Once the second destination is back, it is fetched again rather
        // than copied, so it gets the records a copy would not bring.
        std::fs::remove_file(&second_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        let req = edition_req(&cache, job, "B00REC", "user-1");
        let again = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "fetched again");
        let Some(CopyResult::Stored { key }) = again
            .copies
            .iter()
            .find(|copy| copy.destination.as_str() == "second")
            .map(|copy| copy.result.clone())
        else {
            panic!("{again:?}");
        };
        let stem = key.rsplit_once('.').map(|(stem, _)| stem).unwrap();
        let record = format!("{stem}.metadata.json");
        let clips = format!("{stem}.clips.json");
        assert_eq!(
            std::fs::read(second_root.join(&record)).unwrap(),
            br#"{"asin":"store"}"#
        );
        assert!(second_root.join(&clips).exists());
        assert!(again.written_keys.contains(&record), "{again:?}");
        assert!(again.written_keys.contains(&clips), "{again:?}");
    }

    /// A store that sends a book as three MP3 parts with its catalog
    /// record.
    struct PartsSource {
        /// Fetches asked for.
        fetches: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl ContentSource for PartsSource {
        fn id(&self) -> &str {
            "parts-src"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "parts-src",
                name: "Parts",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("no login"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            opts: &FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            self.fetches.fetch_add(1, Ordering::SeqCst);
            let mut parts = Vec::new();
            for n in 1..=3 {
                let path = opts.cache_dir.join(format!("part{n}.mp3"));
                let mut bytes = bookclerk_tags::fixtures::tagged_mp3();
                // Each part's bytes say which part it is.
                bytes.extend_from_slice(format!("part {n}").as_bytes());
                tokio::fs::write(&path, bytes).await?;
                parts.push(bookclerk_source::PlainAudioPart {
                    path,
                    title: None,
                    duration_ms: Some(1_000),
                });
            }
            let record = opts.cache_dir.join("record.json");
            tokio::fs::write(&record, br#"{"asin":"store"}"#).await?;
            Ok(PlainFetch {
                parts,
                m4b_path: None,
                cover_path: None,
                chapters: Vec::new(),
                chapter_kind: bookclerk_source::ChapterKind::Unknown,
                companion_pdf: None,
                store_records: bookclerk_source::StoreRecords {
                    catalog_record: Some(record),
                    annotations: None,
                },
                timeline_cut: Default::default(),
            })
        }
    }

    /// A destination that lacks an edition stored in parts is filled from
    /// another destination's stored copy through the pipeline: every part
    /// in order and the catalog record arrive, and the store is not asked.
    /// One that keeps clips is still fetched from the store.
    #[tokio::test]
    async fn a_missing_destination_is_filled_from_a_stored_copy_in_parts() {
        // Each acquire is boxed: this test runs several, and their futures
        // would not fit the test thread's stack together.
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        let second_root = tmp.path().join("second");
        let mut second = title_named_destinations(&second_root, Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        // Covers are not what this checks: none is kept, so the stored
        // copy needs none.
        for item in &mut destinations.items {
            item.options.download_cover = false;
        }
        for item in &mut destinations.items {
            item.options.save_metadata_json = true;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = PartsSource {
            fetches: fetches.clone(),
        };
        let job = job_id(&store).await;
        let uuid = edition_book(&store, "B00FILL", "user-1", "Fill", None).await;
        // The second destination is unavailable at first.
        std::fs::remove_dir_all(&second_root).unwrap();
        std::fs::write(&second_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00FILL", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);

        // Back again: filled from the first destination's copy.
        std::fs::remove_file(&second_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        let req = edition_req(&cache, job.clone(), "B00FILL", "user-1");
        let again = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "the store is not asked");
        assert_eq!(again.store_fetches, 0);
        assert!(!again.from_library, "a node's own copy is not a library's");
        let read_folder = |root: &Path| {
            let mut files: Vec<(String, Vec<u8>)> = Vec::new();
            for entry in walk(root) {
                let name = entry.strip_prefix(root).unwrap().display().to_string();
                if name.ends_with(".bookclerk-meta.json") || name.starts_with(".bookclerk") {
                    continue;
                }
                files.push((name, std::fs::read(&entry).unwrap()));
            }
            files.sort();
            files
        };
        let first = read_folder(&primary_root);
        let filled = read_folder(&second_root);
        assert_eq!(
            first.len(),
            4,
            "{:?}",
            first.iter().map(|f| &f.0).collect::<Vec<_>>()
        );
        assert_eq!(
            filled, first,
            "the same parts in the same order and the record"
        );
        // Each destination's rows say where every part plays, so nothing
        // has to read it from the names.
        let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
        for (id, root) in [("local", &primary_root), ("second", &second_root)] {
            let owner = bookclerk_library::FileOwner::Edition(edition.clone());
            let keys = store.audio_keys_of(id, &owner).await.unwrap();
            assert_eq!(keys.len(), 3, "{id}");
            for (key, n) in keys.iter().zip(1..) {
                let bytes = std::fs::read(root.join(key)).unwrap();
                assert!(bytes.ends_with(format!("part {n}").as_bytes()), "{key}");
            }
            let files = store.edition_audio_files(&edition).await.unwrap();
            assert!(bookclerk_library::order_is_recorded(
                files
                    .iter()
                    .filter(|file| file.destination == id)
                    .map(|file| file.position)
            ));
        }

        // A destination that keeps clips gets them from the store only.
        edition_book(&store, "B00CLIP", "user-1", "Clip", None).await;
        std::fs::remove_dir_all(&second_root).unwrap();
        std::fs::write(&second_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00CLIP", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 2);
        std::fs::remove_file(&second_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        destinations.items[1].options.download_clips_bookmarks = true;
        let req = edition_req(&cache, job.clone(), "B00CLIP", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 3, "fetched for its clips");

        // A destination that keeps the catalog record, filled while the
        // destination that holds the title keeps none, gets it from the
        // store: no stored copy carries it.
        destinations.items[1].options.download_clips_bookmarks = false;
        destinations.items[0].options.save_metadata_json = false;
        edition_book(&store, "B00REC", "user-1", "Rec", None).await;
        std::fs::remove_dir_all(&second_root).unwrap();
        std::fs::write(&second_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00REC", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 4);
        std::fs::remove_file(&second_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        let req = edition_req(&cache, job, "B00REC", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(
            fetches.load(Ordering::SeqCst),
            5,
            "fetched for the record no stored copy has"
        );
        assert!(read_folder(&second_root)
            .iter()
            .any(|(name, _)| name.ends_with(".metadata.json")));
    }

    /// Of the destinations that hold a title, the one that also keeps the
    /// store's catalog record is read for a missing destination that wants
    /// it, even when another holder comes first.
    #[tokio::test]
    async fn the_holder_with_the_catalog_record_fills_a_destination_that_wants_it() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        for id in ["second", "third"] {
            let mut item = title_named_destinations(&tmp.path().join(id), Arc::default())
                .items
                .remove(0);
            item.id = DestinationId::new(id).unwrap();
            destinations.items.push(item);
        }
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        // Only the second destination keeps the record at first.
        destinations.items[1].options.save_metadata_json = true;
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        edition_book(&store, "B00PICK", "user-1", "Pick", None).await;
        let third_root = tmp.path().join("third");
        std::fs::remove_dir_all(&third_root).unwrap();
        std::fs::write(&third_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00PICK", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        let records = |root: &Path| {
            walk(root)
                .iter()
                .filter(|path| path.to_string_lossy().ends_with(".metadata.json"))
                .count()
        };
        assert_eq!(records(&primary_root), 0);
        assert_eq!(records(&tmp.path().join("second")), 1);

        // The third comes back wanting the record: it is read from the
        // second destination, and the store is not asked.
        std::fs::remove_file(&third_root).unwrap();
        std::fs::create_dir_all(&third_root).unwrap();
        destinations.items[2].options.save_metadata_json = true;
        let req = edition_req(&cache, job.clone(), "B00PICK", "user-1");
        let again = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "the store is not asked");
        assert_eq!(again.store_fetches, 0);
        assert_eq!(records(&third_root), 1, "the record was filled");

        // The record is still recorded on the holders but gone from the
        // second's storage and empty on the third's: a copy without it does
        // not fill a fourth destination that wants it, so the store is
        // asked.
        for path in walk(&tmp.path().join("second")) {
            if path.to_string_lossy().ends_with(".metadata.json") {
                std::fs::remove_file(path).unwrap();
            }
        }
        for path in walk(&third_root) {
            if path.to_string_lossy().ends_with(".metadata.json") {
                std::fs::write(path, b"").unwrap();
            }
        }
        let fourth_root = tmp.path().join("fourth");
        let mut fourth = title_named_destinations(&fourth_root, Arc::default())
            .items
            .remove(0);
        fourth.id = DestinationId::new("fourth").unwrap();
        fourth.options.save_metadata_json = true;
        destinations.items.push(fourth);
        let req = edition_req(&cache, job, "B00PICK", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "the store is asked");
        assert_eq!(records(&fourth_root), 1, "the record came from the store");
    }

    /// A missing destination that receives only another copy is filled
    /// with it from the stored main copy, though the main output's copy
    /// goes to no destination being written.
    #[tokio::test]
    async fn a_destination_of_only_another_copy_is_filled_from_the_stored_copy() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        destinations.items[0].options.copies = vec![output_copy("mp3:64k")];
        destinations.items[0].filter =
            format_filter("mp3", bookclerk_config::FilterEffect::Exclude);
        let phone_root = tmp.path().join("phone");
        let mut phone = title_named_destinations(&phone_root, Arc::default())
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        phone.options.copies = vec![output_copy("mp3:64k")];
        phone.filter = format_filter("mp3", bookclerk_config::FilterEffect::Include);
        destinations.items.push(phone);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        for item in &mut destinations.items {
            item.options.download_cover = false;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        edition_book(&store, "B00PHONE", "user-1", "Phone", None).await;
        std::fs::remove_dir_all(&phone_root).unwrap();
        std::fs::write(&phone_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00PHONE", "user-1");
        let first = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);

        std::fs::remove_file(&phone_root).unwrap();
        std::fs::create_dir_all(&phone_root).unwrap();
        let req = edition_req(&cache, job, "B00PHONE", "user-1");
        let again = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "the store is not asked");
        assert_eq!(again.storage_key, first.storage_key);
        assert!(
            walk(&phone_root)
                .iter()
                .any(|path| path.extension().is_some_and(|ext| ext == "mp3")),
            "the phone holds its MP3 copy"
        );
    }

    /// A destination filled with only another copy gets the companion PDF
    /// the stored copy lacks beside that copy, in the copy's folder.
    #[tokio::test]
    async fn a_pdf_fetched_for_a_fill_of_another_copy_lands_beside_it() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        destinations.items[0].options.copies = vec![output_copy("mp3:64k")];
        destinations.items[0].filter =
            format_filter("mp3", bookclerk_config::FilterEffect::Exclude);
        let phone_root = tmp.path().join("phone");
        let mut phone = title_named_destinations(&phone_root, Arc::default())
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        phone.options.copies = vec![output_copy("mp3:64k")];
        phone.filter = format_filter("mp3", bookclerk_config::FilterEffect::Include);
        destinations.items.push(phone);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        for item in &mut destinations.items {
            item.options.download_cover = false;
            item.options.download_pdf = false;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: Some(StorePdf::Sends(b"%PDF-1.4 companion")),
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        edition_book(&store, "B00PHPDF", "user-1", "Phone", None).await;
        std::fs::remove_dir_all(&phone_root).unwrap();
        std::fs::write(&phone_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00PHPDF", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);

        // The phone comes back wanting the PDF.
        std::fs::remove_file(&phone_root).unwrap();
        std::fs::create_dir_all(&phone_root).unwrap();
        destinations.items[1].options.download_pdf = true;
        let req = edition_req(&cache, job, "B00PHPDF", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "asked for the PDF");
        let files = walk(&phone_root);
        let folder_of = |ext: &str| {
            files
                .iter()
                .find(|path| path.extension().is_some_and(|found| found == ext))
                .and_then(|path| path.parent())
                .map(Path::to_path_buf)
        };
        let mp3 = folder_of("mp3").expect("the phone holds its MP3 copy");
        assert_eq!(folder_of("pdf"), Some(mp3), "the PDF sits beside the copy");
        assert!(
            walk(&primary_root)
                .iter()
                .all(|path| path.extension().is_none_or(|ext| ext != "pdf")),
            "the holder gets no PDF"
        );
    }

    /// A missing destination filled from a stored copy that carries no
    /// companion PDF gets the PDF from the store on its own, as a title
    /// matched in storage does.
    #[tokio::test]
    async fn a_stored_fill_fetches_the_companion_pdf_the_copy_lacks() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        let second_root = tmp.path().join("second");
        let mut second = title_named_destinations(&second_root, Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        for item in &mut destinations.items {
            // The record sends the missing destination through the
            // pipeline from the stored copy.
            item.options.save_metadata_json = true;
            item.options.download_pdf = false;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: Some(StorePdf::Sends(b"%PDF-1.4 companion")),
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        edition_book(&store, "B00PDF", "user-1", "Pdf", None).await;
        // Only the second destination stores the title, without a PDF.
        std::fs::remove_dir_all(&primary_root).unwrap();
        std::fs::write(&primary_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00PDF", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        let pdfs = |root: &Path| {
            walk(root)
                .iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "pdf"))
                .count()
        };
        assert_eq!(pdfs(&second_root), 0);

        // The primary comes back wanting the PDF.
        std::fs::remove_file(&primary_root).unwrap();
        std::fs::create_dir_all(&primary_root).unwrap();
        destinations.items[0].options.download_pdf = true;
        let req = edition_req(&cache, job, "B00PDF", "user-1");
        let again = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert!(!again.from_library);
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "asked for the PDF");
        assert_eq!(again.store_fetches, 1);
        assert_eq!(pdfs(&primary_root), 1, "the PDF was stored");
        // Only the filled destination is written: the one holding the
        // title gets no PDF from the fill.
        assert_eq!(pdfs(&second_root), 0, "the holder is not written");
    }

    /// A missing destination that wants the cover, filled while no stored
    /// copy carries one, is downloaded from the store: the copy would bring
    /// it none. A holder with the cover fills it without the store.
    #[tokio::test]
    async fn a_cover_no_stored_copy_carries_is_fetched_from_the_store() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        let second_root = tmp.path().join("second");
        let mut second = title_named_destinations(&second_root, Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        for item in &mut destinations.items {
            // The record sends the missing destination through the
            // pipeline from the stored copy.
            item.options.save_metadata_json = true;
            item.options.download_cover = false;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        let covers = |root: &Path| {
            walk(root)
                .iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "jpg"))
                .count()
        };
        let unavailable = |root: &Path| {
            std::fs::remove_dir_all(root).unwrap();
            std::fs::write(root, b"not a folder").unwrap();
        };
        let back = |root: &Path| {
            std::fs::remove_file(root).unwrap();
            std::fs::create_dir_all(root).unwrap();
        };

        // Only the second destination stores the title, without a cover;
        // the primary comes back wanting one.
        edition_book(&store, "B00COV", "user-1", "Cov", None).await;
        unavailable(&primary_root);
        let req = edition_req(&cache, job.clone(), "B00COV", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert_eq!(covers(&second_root), 0);
        back(&primary_root);
        destinations.items[0].options.download_cover = true;
        // The holder now keeps covers too, yet has none: that shows nothing
        // about the store, which is asked.
        destinations.items[1].options.download_cover = true;
        let req = edition_req(&cache, job.clone(), "B00COV", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "the store is asked");
        assert_eq!(covers(&primary_root), 1, "the cover came from the store");

        // Now the primary holds the cover: a third destination that wants
        // it is filled from that copy, though the second, which has none,
        // is listed first. The store is not asked, since the primary's
        // wish for a cover shows the store's is already stored.
        destinations.items.swap(0, 1);
        let third_root = tmp.path().join("third");
        let mut third = title_named_destinations(&third_root, Arc::default())
            .items
            .remove(0);
        third.id = DestinationId::new("third").unwrap();
        third.options.download_cover = true;
        third.options.save_metadata_json = true;
        destinations.items.push(third);
        let req = edition_req(&cache, job, "B00COV", "user-1");
        let again = Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "the store is not asked");
        assert_eq!(again.store_fetches, 0);
        assert_eq!(covers(&third_root), 1, "the cover was filled");
    }

    /// A run that cannot ask the store fills a missing destination from the
    /// stored copy that has the most of what it wants beside the audio,
    /// whether the store is only left alone this run or gone for good.
    #[tokio::test]
    async fn a_run_that_cannot_ask_the_store_fills_with_the_companions_there_are() {
        media_in_process();
        for access in [StoreAccess::NotThisRun, StoreAccess::Ended] {
            let store = test_store().await;
            let tmp = tempfile::tempdir().unwrap();
            let cache = tmp.path().join("cache");
            tokio::fs::create_dir_all(&cache).await.unwrap();
            let place = |id: &str, record: bool, cover: bool| {
                let mut item = title_named_destinations(&tmp.path().join(id), Arc::default())
                    .items
                    .remove(0);
                item.id = DestinationId::new(id).unwrap();
                item.options.save_metadata_json = record;
                item.options.download_cover = cover;
                item
            };
            let mut destinations =
                title_named_destinations(&tmp.path().join("bare"), Arc::default());
            destinations.items = vec![place("bare", false, false), place("cover", false, true)];
            destinations.primary = DestinationId::new("bare").unwrap();
            destinations.multi_destination = MultiDestinationMode::SyncMissing;
            let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let source = RealAudioSource {
                fetches: fetches.clone(),
                companion_pdf: None,
                mp3: false,
                chapters: Vec::new(),
            };
            let job = job_id(&store).await;
            edition_book(&store, "B00REST", "user-1", "Rest", None).await;
            let req = edition_req(&cache, job.clone(), "B00REST", "user-1");
            Box::pin(acquire_book(&store, &destinations, req, &source))
                .await
                .unwrap();
            assert_eq!(fetches.load(Ordering::SeqCst), 1);
            let named = |id: &str, suffix: &str| {
                walk(&tmp.path().join(id))
                    .into_iter()
                    .filter(|path| path.to_string_lossy().ends_with(suffix))
                    .collect::<Vec<_>>()
            };

            // The next destination wants the record, which nobody has, and
            // the cover, which the second holder has.
            destinations.store = access;
            destinations.items.push(place("third", true, true));
            let req = edition_req(&cache, job.clone(), "B00REST", "user-1");
            let filled = Box::pin(acquire_book(&store, &destinations, req, &source))
                .await
                .unwrap();
            assert_eq!(filled.store_fetches, 0, "{access:?}");
            assert_eq!(fetches.load(Ordering::SeqCst), 1, "{access:?}");
            assert_eq!(named("third", ".m4b").len(), 1, "{access:?}");
            assert_eq!(named("third", ".jpg").len(), 1, "{access:?}");
            assert!(named("third", ".metadata.json").is_empty(), "{access:?}");

            // Recorded covers whose files are gone do not keep the audio
            // from a fourth.
            for path in named("cover", ".jpg").iter().chain(&named("third", ".jpg")) {
                std::fs::remove_file(path).unwrap();
            }
            destinations.items.push(place("fourth", false, true));
            let req = edition_req(&cache, job, "B00REST", "user-1");
            Box::pin(acquire_book(&store, &destinations, req, &source))
                .await
                .unwrap();
            assert_eq!(fetches.load(Ordering::SeqCst), 1, "{access:?}");
            assert_eq!(named("fourth", ".m4b").len(), 1, "{access:?}");
            assert!(named("fourth", ".jpg").is_empty(), "{access:?}");
        }
    }

    /// A missing destination that wants both the catalog record and the
    /// cover, while one holder keeps only the record and another only the
    /// cover, is downloaded: no single stored copy brings it both.
    #[tokio::test]
    async fn companions_split_across_holders_are_fetched_from_the_store() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        let mut add = |id: &str| {
            let mut item = title_named_destinations(&tmp.path().join(id), Arc::default())
                .items
                .remove(0);
            item.id = DestinationId::new(id).unwrap();
            destinations.items.push(item);
        };
        add("second");
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        // The primary keeps the record but no cover; the second the cover
        // but no record.
        destinations.items[0].options.save_metadata_json = true;
        destinations.items[0].options.download_cover = false;
        destinations.items[1].options.save_metadata_json = false;
        destinations.items[1].options.download_cover = true;
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        edition_book(&store, "B00SPLIT", "user-1", "Split", None).await;
        let req = edition_req(&cache, job.clone(), "B00SPLIT", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);

        // A third destination wants both.
        let third_root = tmp.path().join("third");
        let mut third = title_named_destinations(&third_root, Arc::default())
            .items
            .remove(0);
        third.id = DestinationId::new("third").unwrap();
        third.options.save_metadata_json = true;
        third.options.download_cover = true;
        destinations.items.push(third);
        let req = edition_req(&cache, job, "B00SPLIT", "user-1");
        Box::pin(acquire_book(&store, &destinations, req, &source))
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "the store is asked");
        let named = |suffix: &str| {
            walk(&third_root)
                .iter()
                .filter(|path| path.to_string_lossy().ends_with(suffix))
                .count()
        };
        assert_eq!(named(".metadata.json"), 1);
        assert_eq!(named(".jpg"), 1);
    }

    /// A node's own stored copy whose audio does not package for the
    /// missing destination's output falls back to the store, as a
    /// library's copy does, rather than failing every retry on the same
    /// copy.
    #[tokio::test]
    async fn a_stored_copy_that_does_not_package_is_filled_from_the_store() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let primary_root = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&primary_root, Arc::default());
        let second_root = tmp.path().join("second");
        let mut second = title_named_destinations(&second_root, Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        for item in &mut destinations.items {
            // The record sends the missing destination through the
            // pipeline from the stored copy.
            item.options.save_metadata_json = true;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: None,
            mp3: false,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        edition_book(&store, "B00ROT", "user-1", "Rot", None).await;
        std::fs::remove_dir_all(&second_root).unwrap();
        std::fs::write(&second_root, b"not a folder").unwrap();
        let req = edition_req(&cache, job.clone(), "B00ROT", "user-1");
        let first = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);

        // The stored audio rots: its tags still read, its samples don't.
        std::fs::write(
            primary_root.join(&first.storage_key),
            bookclerk_tags::fixtures::tagged_m4b(),
        )
        .unwrap();
        std::fs::remove_file(&second_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        // The output now re-encodes, so the copy must decode.
        for item in &mut destinations.items {
            item.options.format = bookclerk_config::OutputFormat::SingleMp3;
        }
        let mut req = edition_req(&cache, job, "B00ROT", "user-1");
        req.options = destinations.primary_destination().options.clone();
        let again = acquire_book(&store, &destinations, req, &source)
            .await
            .expect("filled from the store after the stored copy failed");
        assert_eq!(fetches.load(Ordering::SeqCst), 2, "the store was asked");
        assert_eq!(again.store_fetches, 1);
        assert!(!again.from_library);
        assert!(
            walk(&second_root)
                .iter()
                .any(|path| path.extension().is_some_and(|ext| ext == "mp3")),
            "the second destination holds the store's audio as MP3"
        );
    }

    /// A library's copy from another store that beats the store's download
    /// is stored through the whole acquire: the libraries are asked again
    /// once the download is here, the second answer is the copy taken, and
    /// the store's cover and companion PDF are kept beside its audio.
    #[tokio::test]
    async fn a_better_copy_from_another_store_is_stored_in_place_of_the_download() {
        use crate::library_copies::tests::{MemoryCopy, QueuedCopies};
        use bookclerk_library::FileRole;

        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dest = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&dest, puts);
        for item in &mut destinations.items {
            item.options.download_pdf = true;
            item.options.download_cover = true;
            item.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        }
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = RealAudioSource {
            fetches: fetches.clone(),
            companion_pdf: Some(StorePdf::Sends(b"%PDF-1.4 from the store")),
            mp3: true,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        let uuid = edition_book(&store, "B00WIN", "user-1", "Twin", None).await;

        // The first answer, before the download, is never downloaded: what
        // a library offered then may have lapsed.
        let mut first = MemoryCopy::new(
            Some("libro"),
            vec![("Old.m4b", FileRole::Audio, b"lapsed".to_vec())],
        );
        first.failing = Some(0);
        let first_fetches = first.fetched.clone();
        let m4b = tmp.path().join("library.m4b");
        real_m4b(&m4b);
        let mut second = MemoryCopy::new(
            Some("libro"),
            vec![
                ("Twin.m4b", FileRole::Audio, std::fs::read(&m4b).unwrap()),
                ("cover.png", FileRole::Cover, b"library png".to_vec()),
            ],
        );
        second.claims = (Some(98), false);
        let (second_fetches, taken) = (second.fetched.clone(), second.taken.clone());
        let copies = QueuedCopies::of(vec![first, second]);
        let mut req = edition_req(&cache, job, "B00WIN", "user-1");
        req.library_copies = LibraryCopySource::new(copies.clone())
            .read_by(Arc::new(bookclerk_codecs::in_process_pool()));
        req.options = destinations.primary_destination().options.clone();

        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(result.from_library);
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "the store is asked once");
        assert_eq!(copies.asks(), 2, "asked before and after the download");
        assert_eq!(first_fetches.load(Ordering::SeqCst), 0);
        assert_eq!(
            second_fetches.load(Ordering::SeqCst),
            1,
            "only the audio: the store sent a cover"
        );
        assert_eq!(taken.load(Ordering::SeqCst), 1);

        // The stored audio is the library's AAC, not the store's MP3, and
        // its file row names the store the library downloaded it from.
        let probe = store
            .edition_file_probe("local", &result.storage_key)
            .await
            .unwrap()
            .expect("the stored audio was probed");
        assert_eq!(probe.content_type, "audio/mp4");
        assert_eq!(probe.source_store.as_deref(), Some("libro"));

        // The store's cover and companion PDF are kept.
        let cover_key = sidecar_key(&result.storage_key, "jpg");
        assert_eq!(std::fs::read(dest.join(cover_key)).unwrap(), b"store jpeg");
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.status, AcquireStatus::Acquired);
        let pdf_key = book.pdf_storage_key.expect("the store's PDF was stored");
        assert_eq!(
            std::fs::read(dest.join(pdf_key)).unwrap(),
            b"%PDF-1.4 from the store"
        );
    }

    #[tokio::test]
    async fn a_single_mp3_with_no_chapter_overlay_is_stored_as_delivered() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("dest"), puts);
        for item in &mut destinations.items {
            item.options.format = bookclerk_config::OutputFormat::SingleMp3;
            // A re-encode probes at 96 kb/s; the store's 32 kb/s MP3 probes
            // near 64 with its tags, as the file is only four seconds long.
            item.options.lame = bookclerk_config::LameConfig {
                target: "bitrate".into(),
                constant_bitrate: true,
                bitrate_kbps: 96,
                ..bookclerk_config::LameConfig::default()
            };
        }
        let source = RealAudioSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: None,
            mp3: true,
            chapters: Vec::new(),
        };
        let job = job_id(&store).await;
        // An enriched title: its Audible ASIN is not its product id, so an
        // Audible chapter overlay is possible, but no provider has one.
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book = bookclerk_library::NewBook::minimal("9780000000680", "user-1", "us", "Twin");
        book.asin = Some("B0ENRICHED".into());
        store.upsert_book(&book).await.unwrap();
        let mut req = edition_req(&cache, job, "9780000000680", "user-1");
        req.options = destinations.primary_destination().options.clone();

        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        let probe = store
            .edition_file_probe("local", &result.storage_key)
            .await
            .unwrap()
            .expect("the stored audio was probed");
        assert_eq!(probe.content_type, "audio/mpeg");
        let kbps = probe.bitrate_kbps.unwrap();
        assert!(kbps < 90, "the MP3 was encoded again ({kbps} kb/s)");
    }

    /// Metadata providers that know one chapter layout, "Prologue" and
    /// "Chapter 1", for every edition.
    struct TwoChapters;

    #[async_trait::async_trait]
    impl MetadataProviders for TwoChapters {
        fn provider_keys(&self) -> Vec<String> {
            vec!["plugin:chapters".into()]
        }

        async fn lookup(
            &self,
            _params: &bookclerk_plugin_abi::MetadataLookupParams,
        ) -> bookclerk_enrich::MetadataAnswer {
            bookclerk_enrich::MetadataAnswer::default()
        }

        async fn search(
            &self,
            _params: &bookclerk_plugin_abi::MetadataSearchParams,
        ) -> bookclerk_enrich::MetadataAnswer {
            bookclerk_enrich::MetadataAnswer::default()
        }

        async fn chapters(
            &self,
            _params: &MetadataChaptersParams,
        ) -> bookclerk_enrich::ChaptersAnswer {
            let chapter = |title: &str, start_ms| bookclerk_plugin_abi::MetadataChapter {
                title: title.into(),
                start_ms,
                ..Default::default()
            };
            bookclerk_enrich::ChaptersAnswer {
                found: Some(ProvidedChapters {
                    provider: "plugin:chapters".into(),
                    chapters: bookclerk_plugin_abi::MetadataChapters {
                        found: true,
                        chapters: vec![chapter("Prologue", 0), chapter("Chapter 1", 2_000)],
                        runtime_ms: Some(4_000),
                        accurate: true,
                        ..Default::default()
                    },
                }),
                failures: Vec::new(),
            }
        }
    }

    /// A library's single MP3 bound for an MP3 output keeps its audio when
    /// a provider's chapters go into it: it was encoded once already. The
    /// store's own MP3 is packaged for its first and only encode.
    #[tokio::test]
    async fn a_library_copy_is_not_encoded_again_for_provider_chapters() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let dest = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&dest, Arc::default());
        for item in &mut destinations.items {
            item.options.format = bookclerk_config::OutputFormat::SingleMp3;
            item.options.fixup_metadata = true;
            item.options.lame = bookclerk_config::LameConfig {
                target: "bitrate".into(),
                constant_bitrate: true,
                bitrate_kbps: 96,
                ..bookclerk_config::LameConfig::default()
            };
        }
        let m4b = tmp.path().join("library.m4b");
        real_m4b(&m4b);
        let mp3 = tmp.path().join("library.mp3");
        let lame = bookclerk_config::LameConfig {
            bitrate_kbps: 32,
            ..destinations.items[0].options.lame.clone()
        };
        encode_to_mp3(&m4b, &mp3, &lame, Some(22_050), None)
            .await
            .unwrap();
        let sent = std::fs::read(&mp3).unwrap();
        let (kept_kbps, _) = mp3_frame_shape(&sent).unwrap();
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let job = job_id(&store).await;
        for (isbn, held) in [("9780000000697", true), ("9780000000703", false)] {
            let mut book = bookclerk_library::NewBook::minimal(isbn, "user-1", "us", isbn);
            // Its own ASIN: one shared would make both one edition.
            book.asin = Some(format!("B0{}", &isbn[5..]));
            store.upsert_book(&book).await.unwrap();
            let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let source = RealAudioSource {
                fetches: fetches.clone(),
                companion_pdf: None,
                mp3: true,
                chapters: Vec::new(),
            };
            let mut req = edition_req(&cache, job.clone(), isbn, "user-1");
            req.options = destinations.primary_destination().options.clone();
            req.metadata = AcquireMetadata::new(Arc::new(TwoChapters));
            if held {
                req.library_copies = LibraryCopySource::new(OneCopy::of(MemoryCopy::new(
                    Some("audible"),
                    vec![("Twin.mp3", FileRole::Audio, sent.clone())],
                )))
                .read_by(Arc::new(bookclerk_codecs::in_process_pool()));
            }
            let result = acquire_book(&store, &destinations, req, &source)
                .await
                .unwrap();
            assert_eq!(result.from_library, held);
            assert_eq!(fetches.load(Ordering::SeqCst), usize::from(!held));
            let stored = dest.join(&result.storage_key);
            let (kbps, _) = mp3_frame_shape(&std::fs::read(&stored).unwrap()).unwrap();
            assert_eq!(kbps, if held { kept_kbps } else { 96 });
            let tags = bookclerk_media::pool()
                .read_tags(
                    std::fs::metadata(&stored).unwrap().len(),
                    &bookclerk_media::FileRange::new(&stored),
                )
                .await
                .unwrap();
            let titles: Vec<_> = tags.chapters.iter().map(|c| c.title.as_str()).collect();
            assert_eq!(titles, ["Prologue", "Chapter 1"], "held: {held}");
        }
    }

    /// A copy from the title's own store that has no catalog record is
    /// left for the store when an output written keeps one, since nothing
    /// else could bring it; a copy that stands without one is taken, and so
    /// is any copy when no output written keeps the record.
    #[tokio::test]
    async fn a_copy_without_the_record_an_output_keeps_leaves_the_store_asked() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let dest = tmp.path().join("dest");
        let mut destinations = title_named_destinations(&dest, Arc::default());
        let mut second = title_named_destinations(&tmp.path().join("second"), Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        second.options.save_metadata_json = true;
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        for item in &mut destinations.items {
            item.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        }
        let m4b = tmp.path().join("library.m4b");
        real_m4b(&m4b);
        let audio = std::fs::read(&m4b).unwrap();
        let record = br#"{"asin":"library"}"#.to_vec();
        let job = job_id(&store).await;
        for (id, sent, alone, primary_only, taken) in [
            ("B00RNONE", None, false, false, false),
            ("B00REMPTY", Some(Vec::new()), false, false, false),
            ("B00RHELD", Some(record), false, false, true),
            ("B00RALONE", None, true, false, true),
            ("B00RPRIMARY", None, false, true, true),
        ] {
            edition_book(&store, id, "user-1", id, None).await;
            let mut files = vec![("Twin.m4b", FileRole::Audio, audio.clone())];
            if let Some(sent) = sent {
                files.push(("Twin.metadata.json", FileRole::Sidecar, sent));
            }
            let mut copy = MemoryCopy::new(Some("audible"), files);
            copy.alone = alone;
            copy.supplier = Some(den());
            let asked = copy.fetched.clone();
            let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let source = RealAudioSource {
                fetches: fetches.clone(),
                companion_pdf: None,
                mp3: false,
                chapters: Vec::new(),
            };
            let mut req = edition_req(&cache, job.clone(), id, "user-1");
            req.library_copies = LibraryCopySource::new(OneCopy::of(copy))
                .read_by(Arc::new(bookclerk_codecs::in_process_pool()));
            req.options = destinations.primary_destination().options.clone();
            if primary_only {
                req.write_destinations = Some(vec![destinations.primary_destination().id.clone()]);
            }
            let result = acquire_book(&store, &destinations, req, &source)
                .await
                .unwrap();
            assert_eq!(result.from_library, taken, "{id}");
            assert_eq!(fetches.load(Ordering::SeqCst), usize::from(!taken), "{id}");
            assert_eq!(asked.load(Ordering::SeqCst) > 0, taken, "{id}");
            // The branch's copy is recorded as sent by it; the store's
            // download is the library's own.
            let origin = store
                .file_origin("local", &result.storage_key)
                .await
                .unwrap();
            assert_eq!(origin.supplier, taken.then(den), "{id}");
            let kept = tmp
                .path()
                .join("second")
                .join(sidecar_key(&result.storage_key, "metadata.json"));
            assert_eq!(kept.exists(), !alone && !primary_only, "{id}");
        }
    }

    #[tokio::test]
    async fn a_single_mp3_split_by_chapter_is_packaged_first() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("dest"), puts);
        for item in &mut destinations.items {
            item.options.format = bookclerk_config::OutputFormat::SplitMp3ByChapter;
        }
        // Two store chapters: a split runs, and it cuts an M4B, so the
        // store's MP3 is not kept as delivered.
        let source = RealAudioSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: None,
            mp3: true,
            chapters: vec![("One".into(), 0), ("Two".into(), 2000)],
        };
        let job = job_id(&store).await;
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let mut book =
            bookclerk_library::NewBook::minimal("9780000000681", "user-1", "us", "Split");
        book.asin = Some("B0ENRICHED".into());
        store.upsert_book(&book).await.unwrap();
        let mut req = edition_req(&cache, job, "9780000000681", "user-1");
        req.options = destinations.primary_destination().options.clone();

        acquire_book(&store, &destinations, req, &source)
            .await
            .expect("the split ran on the packaged audio");
    }

    /// The start an edit list skips (an Opus pre-skip) is not played, and
    /// the track header says so; without one the media header's length
    /// counts.
    #[tokio::test]
    async fn a_skipped_start_is_not_played() {
        let media = bookclerk_codecs::in_process_pool();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.m4b");
        let fixture = bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(50);
        fixture.write(&path).unwrap();
        let samples_ms =
            bookclerk_mp4::track_duration_ms(&bookclerk_mp4::parse_mp4(&path).unwrap().audio);
        let set_track_ms = |ms: u64| {
            let mut bytes = std::fs::read(&path).unwrap();
            let at = |name: &[u8]| bytes.windows(4).position(|w| w == name).unwrap();
            let (mvhd, tkhd) = (at(b"mvhd"), at(b"tkhd"));
            // After the name: version and flags, two times, the timescale.
            let scale = u32::from_be_bytes(bytes[mvhd + 16..mvhd + 20].try_into().unwrap());
            let duration = u32::try_from(ms * u64::from(scale) / 1000).unwrap();
            // The track header has an id and a reserved word there instead.
            bytes[tkhd + 24..tkhd + 28].copy_from_slice(&duration.to_be_bytes());
            std::fs::write(&path, bytes).unwrap();
        };
        set_track_ms(samples_ms / 2);
        let played = audio_duration_ms(&media, &path).await.unwrap();
        assert!(played.abs_diff(samples_ms / 2) <= 1, "{played} ms");
        set_track_ms(0);
        let played = audio_duration_ms(&media, &path).await.unwrap();
        assert!(played.abs_diff(samples_ms) <= 1, "{played} ms");
    }

    /// What a file says of its length is read by the media worker: without
    /// one the host does not know, rather than parse the file itself.
    #[tokio::test]
    async fn the_host_does_not_parse_a_files_sample_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.m4b");
        bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(50)
            .write(&path)
            .unwrap();
        let refusing = bookclerk_media::MediaPool::new(bookclerk_media::MediaPoolConfig {
            worker_bin: Some(dir.path().join("no-such-worker")),
            ..Default::default()
        });
        assert_eq!(audio_duration_ms(&refusing, &path).await, None);
    }

    /// A single MP3 packaged into an M4B keeps the chapters embedded in it
    /// when the store lists none, not one chapter named after the part.
    #[tokio::test]
    async fn a_packaged_files_own_chapters_are_kept() {
        media_in_process();
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let m4b = tmp.path().join("store.m4b");
        real_m4b(&m4b);
        let bare = tmp.path().join("bare.mp3");
        let lame = bookclerk_config::LameConfig::default();
        encode_to_mp3(&m4b, &bare, &lame, None, None).await.unwrap();
        let part = tmp.path().join("store.mp3");
        fixup_audiobook(FixupRequest {
            chapters: vec![("Embedded one".into(), 0), ("Embedded two".into(), 2000)],
            replace_chapters: true,
            ..title_and_language_only(FixupRequest {
                input: bare,
                output: part.clone(),
                title: "Packaged".into(),
                author: None,
                narrator: None,
                cover: None,
                chapters: Vec::new(),
                replace_chapters: false,
                subtitle: None,
                publisher: None,
                year: None,
                genre: None,
                series: None,
                series_index: None,
                asin: None,
                isbn: None,
                description: None,
                language: None,
                tool: None,
                keep_album: false,
            })
        })
        .await
        .unwrap();

        for (listed, expected) in [
            (Vec::new(), vec!["Embedded one", "Embedded two"]),
            (vec![("Listed".to_string(), 0)], vec!["Listed"]),
        ] {
            let run = tempfile::tempdir().unwrap();
            // Outside the work folder, which a finished run empties.
            let dest = tempfile::tempdir().unwrap();
            let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let destinations = title_named_destinations(dest.path(), puts);
            let mut req = dummy_req(run.path(), None, None);
            req.options = destinations.primary_destination().options.clone();
            req.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
            req.options.fixup_metadata = true;
            let plain = PlainFetch {
                parts: vec![bookclerk_source::PlainAudioPart {
                    path: part.clone(),
                    title: None,
                    duration_ms: None,
                }],
                m4b_path: None,
                cover_path: None,
                chapters: listed,
                chapter_kind: bookclerk_source::ChapterKind::Unknown,
                companion_pdf: None,
                store_records: Default::default(),
                timeline_cut: Default::default(),
            };
            let result = store_plain_fetch(
                &store,
                &destinations,
                &req,
                run.path(),
                plain,
                None,
                None,
                FetchedFiles::Kept,
                AudioFrom::Store,
            )
            .await
            .unwrap();
            let stored = std::fs::read(dest.path().join(&result.storage_key)).unwrap();
            let record = bookclerk_tags::read_all(&stored).unwrap();
            assert_eq!(record.container, bookclerk_tags::Container::Mp4);
            let titles: Vec<_> = record.chapters.iter().map(|c| c.title.as_str()).collect();
            assert_eq!(titles, expected);
        }
    }

    #[tokio::test]
    async fn written_audio_is_probed_onto_its_file_row() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00PROBE", "user-1", "Probed", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = counting_destinations(&tmp.path().join("dest"), puts);
        let media = Arc::new(bookclerk_codecs::in_process_pool());
        let recorded = crate::record::recording_destinations_probed_by(
            &store,
            &destinations,
            Some(&owner),
            "audible",
            &crate::library_copies::StoredFrom::default(),
            Arc::clone(&media),
            &crate::record::AcquireRun::new(),
        );
        let backend = &recorded.primary_destination().backend;

        let audio = tmp.path().join("book.m4b");
        tokio::fs::write(&audio, bookclerk_tags::fixtures::tagged_m4b())
            .await
            .unwrap();
        backend
            .put_file("Probed/Probed.m4b", &audio, ObjectMeta::default())
            .await
            .unwrap();
        let probe = store
            .edition_file_probe("local", "Probed/Probed.m4b")
            .await
            .unwrap()
            .expect("the written audio was probed");
        assert_eq!(probe.content_type, "audio/mp4");
        assert!(probe.bitrate_kbps.is_some());
        assert!(!probe.lossless);
        assert_eq!(probe.source_store.as_deref(), Some("audible"));

        // A sidecar is recorded but never probed, and audio the reader
        // cannot parse is stored with no probe instead of failing the write.
        let cue = tmp.path().join("book.cue");
        tokio::fs::write(&cue, b"FILE").await.unwrap();
        backend
            .put_file("Probed/Probed.cue", &cue, ObjectMeta::default())
            .await
            .unwrap();
        let junk = tmp.path().join("part.mp3");
        tokio::fs::write(&junk, b"not audio").await.unwrap();
        backend
            .put_file("Probed/Probed - 02.mp3", &junk, ObjectMeta::default())
            .await
            .unwrap();
        for key in ["Probed/Probed.cue", "Probed/Probed - 02.mp3"] {
            assert!(store.edition_file("local", key).await.unwrap().is_some());
            assert_eq!(store.edition_file_probe("local", key).await.unwrap(), None);
        }

        // A plugin id that is not a plain store id leaves the source out.
        // (Each write gets its own source file: the local backend hard-links
        // what it is given.)
        let again = tmp.path().join("again.m4b");
        tokio::fs::write(&again, bookclerk_tags::fixtures::tagged_m4b())
            .await
            .unwrap();
        tokio::fs::remove_file(tmp.path().join("dest/Probed/Probed.m4b"))
            .await
            .unwrap();
        let odd = crate::record::recording_destinations_probed_by(
            &store,
            &destinations,
            Some(&owner),
            "Odd Store!",
            &crate::library_copies::StoredFrom::default(),
            Arc::clone(&media),
            &crate::record::AcquireRun::new(),
        );
        odd.primary_destination()
            .backend
            .put_file("Probed/Probed.m4b", &again, ObjectMeta::default())
            .await
            .unwrap();
        let probe = store
            .edition_file_probe("local", "Probed/Probed.m4b")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(probe.source_store, None);

        // Audio that came from a library's copy of another store names
        // that store, not the title's own.
        let stored_from = crate::library_copies::StoredFrom::default();
        let replaced = crate::record::recording_destinations_probed_by(
            &store,
            &destinations,
            Some(&owner),
            "audible",
            &stored_from,
            media,
            &crate::record::AcquireRun::new(),
        );
        stored_from.set("libro");
        replaced
            .primary_destination()
            .backend
            .put_file("Probed/Probed.m4b", &again, ObjectMeta::default())
            .await
            .unwrap();
        let probe = store
            .edition_file_probe("local", "Probed/Probed.m4b")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(probe.source_store.as_deref(), Some("libro"));

        // With no confined worker where one is required (the default pool),
        // the file is still written and recorded, just not probed.
        let unconfined = recording_destinations(
            &store,
            &destinations,
            Some(&owner),
            "audible",
            &crate::library_copies::StoredFrom::default(),
            &crate::record::AcquireRun::new(),
        );
        unconfined
            .primary_destination()
            .backend
            .put_file("Probed/Probed - 03.m4b", &again, ObjectMeta::default())
            .await
            .unwrap();
        assert!(store
            .edition_file("local", "Probed/Probed - 03.m4b")
            .await
            .unwrap()
            .is_some());
    }

    /// Audio written without a local file to probe (streamed or copied
    /// from another key) is marked complete with no probe, so the
    /// background probe walk picks it up.
    #[tokio::test]
    async fn streamed_and_copied_audio_goes_to_the_probe_walk() {
        const LATER: &str = "9999-01-01T00:00:00Z";
        let store = test_store().await;
        let uuid = edition_book(&store, "B00STREAM", "user-1", "Streamed", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = counting_destinations(&tmp.path().join("dest"), puts);
        let recorded = crate::record::recording_destinations_probed_by(
            &store,
            &destinations,
            Some(&owner),
            "audible",
            &crate::library_copies::StoredFrom::default(),
            Arc::new(bookclerk_codecs::in_process_pool()),
            &crate::record::AcquireRun::new(),
        );
        let backend = &recorded.primary_destination().backend;
        let body: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>> =
            Box::pin(std::io::Cursor::new(bookclerk_tags::fixtures::tagged_m4b()));
        backend
            .put_stream("Streamed/Streamed.m4b", body, ObjectMeta::default())
            .await
            .unwrap();
        backend
            .copy("Streamed/Streamed.m4b", "Streamed/Streamed - 02.m4b")
            .await
            .unwrap();
        let destination_ids = ["local".to_string()];
        let mut keys: Vec<String> = store
            .unprobed_audio_files(&destination_ids, LATER, None, 10)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.storage_key)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            ["Streamed/Streamed - 02.m4b", "Streamed/Streamed.m4b"],
            "both writes are complete and wait for the walk"
        );

        // A later run's replacement that fails leaves the earlier file's
        // record, complete again, so the walk still describes it.
        let later = crate::record::recording_destinations_probed_by(
            &store,
            &destinations,
            Some(&owner),
            "audible",
            &crate::library_copies::StoredFrom::default(),
            Arc::new(bookclerk_codecs::in_process_pool()),
            &crate::record::AcquireRun::new(),
        );
        later
            .primary_destination()
            .backend
            .copy("Streamed/missing.m4b", "Streamed/Streamed.m4b")
            .await
            .expect_err("the source of the copy does not exist");
        let left = store
            .unprobed_audio_files(&destination_ids, LATER, None, 10)
            .await
            .unwrap();
        assert!(
            left.iter()
                .any(|row| row.storage_key == "Streamed/Streamed.m4b"),
            "the failed replacement left the record complete"
        );
    }

    /// What the destination filters see of an Audible book held by user
    /// 3's `user-1` account.
    fn audible_placement() -> bookclerk_config::PlacementFacts {
        bookclerk_config::PlacementFacts {
            patrons: vec![3],
            storefront: "audible".into(),
            account: "user-1".into(),
            media_kind: bookclerk_config::PlacementMediaKind::Book,
        }
    }

    /// A filter of one rule on the storefront.
    fn storefront_filter(
        value: &str,
        effect: bookclerk_config::FilterEffect,
    ) -> bookclerk_config::DestinationFilter {
        bookclerk_config::DestinationFilter {
            rules: vec![bookclerk_config::FilterRule {
                field: bookclerk_config::FilterField::Storefront,
                value: value.into(),
                effect,
            }],
        }
    }

    #[tokio::test]
    async fn a_book_no_destination_takes_fails_before_it_is_fetched() {
        let store = test_store().await;
        edition_book(&store, "B00NONE", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        destinations.items[0].filter =
            storefront_filter("audible", bookclerk_config::FilterEffect::Exclude);
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: Some(StorePdf::Sends(b"%PDF-1.4 unused")),
        };
        let job = job_id(&store).await;

        let mut req = edition_req(&cache, job.clone(), "B00NONE", "user-1");
        req.placement = Some(audible_placement());
        let err = acquire_book(&store, &destinations, req.clone(), &source)
            .await
            .unwrap_err();
        assert!(matches!(err, AcquireError::NoDestinationAccepts), "{err}");
        let err = acquire_pdf_only(&store, &destinations, &req, &source)
            .await
            .unwrap_err();
        assert!(matches!(err, AcquireError::NoDestinationAccepts), "{err}");
        assert_eq!(fetches.load(Ordering::SeqCst), 0, "nothing is fetched");
        assert_eq!(puts.load(Ordering::SeqCst), 0, "nothing is written");

        // A request without placement facts writes to every destination
        // given, as a host acquiring for an owner does.
        req.placement = None;
        acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert_eq!(puts.load(Ordering::SeqCst), 1);
    }

    /// The main output's key among `present`.
    pub(super) fn main_key_of(present: &[HeldCopy]) -> Option<&str> {
        present
            .iter()
            .find(|held| held.main)
            .map(|held| held.key.as_str())
    }

    #[tokio::test]
    async fn a_book_is_written_only_to_the_destinations_that_take_it() {
        let store = test_store().await;
        edition_book(&store, "B00SOME", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let refused_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let taken_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // The primary takes only Libro.fm books; the second takes the rest.
        let mut destinations =
            title_named_destinations(&tmp.path().join("libro"), refused_puts.clone());
        destinations.items[0].filter =
            storefront_filter("libro", bookclerk_config::FilterEffect::Include);
        let mut second = title_named_destinations(&tmp.path().join("rest"), taken_puts.clone())
            .items
            .remove(0);
        second.id = DestinationId::new("rest").unwrap();
        second.filter = storefront_filter("libro", bookclerk_config::FilterEffect::Exclude);
        destinations.items.push(second);
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;

        let mut req = edition_req(&cache, job, "B00SOME", "user-1");
        req.placement = Some(audible_placement());
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert_eq!(refused_puts.load(Ordering::SeqCst), 0);
        assert_eq!(taken_puts.load(Ordering::SeqCst), 1);
        assert!(store
            .edition_file("rest", &result.storage_key)
            .await
            .unwrap()
            .is_some());
        assert!(store
            .edition_file("local", &result.storage_key)
            .await
            .unwrap()
            .is_none());
    }

    /// A copy from its `format:quality` name.
    pub(super) fn output_copy(raw: &str) -> bookclerk_config::OutputCopy {
        bookclerk_config::OutputCopy::parse(raw).unwrap()
    }

    /// A filter of one rule on a copy's format.
    pub(super) fn format_filter(
        value: &str,
        effect: bookclerk_config::FilterEffect,
    ) -> bookclerk_config::DestinationFilter {
        bookclerk_config::DestinationFilter {
            rules: vec![bookclerk_config::FilterRule {
                field: bookclerk_config::FilterField::Format,
                value: value.into(),
                effect,
            }],
        }
    }

    /// The copies an acquire to `destinations` makes, over their plain
    /// backends.
    pub(super) fn plain_targets(destinations: &AcquireDestinations) -> Vec<CopyTarget> {
        destinations
            .copy_plan()
            .into_iter()
            .map(|(copy, destinations)| CopyTarget {
                copy,
                destinations,
                when: CopyWhen::Always,
                language: crate::record::CopyLanguage::default(),
                only: None,
            })
            .collect()
    }

    /// The copies an acquire to `destinations` makes, recording the files
    /// they write as `owner`'s.
    pub(super) fn recorded_targets(
        store: &LibraryStore,
        destinations: &AcquireDestinations,
        owner: &FileOwner,
        stored_from: &crate::library_copies::StoredFrom,
        run: &Arc<crate::record::AcquireRun>,
    ) -> Vec<CopyTarget> {
        plain_targets(destinations)
            .into_iter()
            .map(|target| CopyTarget {
                destinations: recording_copy_destinations(
                    store,
                    &target.destinations,
                    Some(owner),
                    "audible",
                    stored_from,
                    &target.copy,
                    &target.language,
                    run,
                ),
                ..target
            })
            .collect()
    }

    /// The main output's copy at `key` on `destination`.
    pub(super) fn held_main(
        destinations: &AcquireDestinations,
        destination: &str,
        key: &str,
    ) -> HeldCopy {
        let main = destinations
            .primary_destination()
            .options
            .copies_to_make()
            .into_iter()
            .next();
        HeldCopy {
            destination: DestinationId::new(destination).unwrap(),
            label: CopyLabel::new(main, None),
            key: key.into(),
            main: true,
        }
    }

    #[tokio::test]
    async fn sync_skips_a_destination_that_refuses_the_main_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("local"), puts.clone());
        destinations.items[0].options.copies = vec![output_copy("mp3_chapters:64k-mono")];
        let mut phone = title_named_destinations(&tmp.path().join("phone"), puts.clone())
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        phone.filter = format_filter("mp3_chapters", bookclerk_config::FilterEffect::Include);
        destinations.items.push(phone);
        let local = held_main(&destinations, "local", "Book/Book.m4b");
        destinations.items[0]
            .backend
            .put(
                "Book/Book.m4b",
                bytes::Bytes::from_static(b"audio"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        let journal = tmp.path().join("journal");
        let missing = [(
            DestinationId::new("phone").unwrap(),
            "Book/Book.m4b".to_string(),
        )];
        let copies = plain_targets(&destinations);
        let written = sync_missing_destinations(&destinations, &copies, &local, &missing, &journal)
            .await
            .unwrap();
        assert!(written.is_empty(), "the phone takes only the MP3 copy");

        destinations.items[1].filter = bookclerk_config::DestinationFilter::default();
        let copies = plain_targets(&destinations);
        let written = sync_missing_destinations(&destinations, &copies, &local, &missing, &journal)
            .await
            .unwrap();
        assert_eq!(
            written.len(),
            1,
            "a destination taking every copy is synced"
        );
        assert_eq!(written[0].label(), local.label, "as the main output's copy");
    }

    #[test]
    fn a_fill_resumes_the_pdf_only_where_it_stored_the_audio() {
        let tmp = tempfile::tempdir().unwrap();
        let mut destinations = title_named_destinations(&tmp.path().join("local"), Arc::default());
        let mut phone = title_named_destinations(&tmp.path().join("phone"), Arc::default())
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        destinations.items.push(phone);
        for item in &mut destinations.items {
            item.options.download_pdf = true;
        }
        let ids: Vec<DestinationId> = destinations.items.iter().map(|d| d.id.clone()).collect();
        let copies = vec![CopyTarget {
            when: CopyWhen::Always,
            language: crate::record::CopyLanguage::default(),
            copy: output_copy("original:original"),
            destinations,
            only: None,
        }];
        let mut req = edition_req(tmp.path(), "job-1".into(), "B00PART", "user-1");
        req.write_destinations = Some(ids.clone());
        let label = CopyLabel::new(Some(copies[0].copy.clone()), None);
        let outcomes = vec![
            CopyOutcome::new(
                ids[0].clone(),
                &label,
                CopyResult::Stored {
                    key: "Book/Book.m4b".into(),
                },
            ),
            CopyOutcome::new(
                ids[1].clone(),
                &label,
                CopyResult::Failed {
                    error: "offline".into(),
                },
            ),
        ];
        let pdf = filled_pdf_destinations(&copies, &req, &outcomes).unwrap();
        let written: Vec<&DestinationId> = pdf.items.iter().map(|d| &d.id).collect();
        assert_eq!(written, vec![&ids[0]], "the failed destination gets no PDF");
        assert!(
            filled_pdf_destinations(&copies, &req, &outcomes[1..]).is_none(),
            "nothing stored, nothing resumed"
        );
    }

    /// Each copy keeps its own outcome on a destination, and one that
    /// failed counts as failed whatever else is said of it.
    #[test]
    fn outcomes_are_merged_per_copy() {
        let outcome = |id: &str, copy: &str, failed: bool| {
            CopyOutcome::new(
                DestinationId::new(id).unwrap(),
                &CopyLabel::new(Some(output_copy(copy)), None),
                if failed {
                    CopyResult::Failed {
                        error: "offline".into(),
                    }
                } else {
                    CopyResult::Stored {
                        key: format!("{id}/{copy}"),
                    }
                },
            )
        };
        let (main, extra) = ("m4b:original", "mp3:64k");
        let mut outcomes = vec![outcome("local", main, false), outcome("phone", main, true)];
        merge_copy_outcomes(
            &mut outcomes,
            vec![
                outcome("local", extra, true),
                outcome("phone", main, false),
                outcome("local", main, true),
                outcome("cloud", main, false),
            ],
        );
        assert_eq!(
            outcomes,
            vec![
                outcome("local", main, true),
                outcome("phone", main, true),
                outcome("local", extra, true),
                outcome("cloud", main, false)
            ]
        );
    }

    #[test]
    fn the_first_copy_that_writes_names_the_acquire() {
        let stored = |key: &str, written: &[&str]| AcquireResult {
            asin: "B00TEST".into(),
            storage_key: key.into(),
            written_keys: written.iter().map(|key| (*key).to_string()).collect(),
            matched_existing: false,
            from_library: false,
            store_fetches: 0,
            copies: Vec::new(),
        };
        let mut result = None;
        fold_copy_result(&mut result, stored("", &["skipped.json"]));
        fold_copy_result(&mut result, stored("mp3/a.mp3", &["mp3/b.mp3"]));
        fold_copy_result(&mut result, stored("m4b/a.m4b", &[]));
        let unwritten = Some(stored("", &["skipped.json"]));
        assert!(matches!(
            finish_copies(unwritten),
            Err(AcquireError::NoDestinationAccepts)
        ));
        assert!(finish_copies(None).is_err());
        let result = finish_copies(result).unwrap();
        assert_eq!(result.storage_key, "mp3/a.mp3");
        assert_eq!(
            result.written_keys,
            ["mp3/b.mp3", "skipped.json", "m4b/a.m4b"]
        );
    }

    #[tokio::test]
    async fn copies_that_would_share_a_folder_are_refused_before_storing() {
        let store = test_store().await;
        edition_book(&store, "B00SAME", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("local"), puts.clone());
        destinations.items[0].options.copies = vec![output_copy("mp3:128k")];
        let plan = destinations.copy_plan();
        // A destination template that already names the label, as the
        // main copy's folder: the extra copy's folder would be the same.
        let label = plan[1].1.items[0].options.folder_template.clone().unwrap();
        let mut copies: Vec<CopyTarget> = plan
            .into_iter()
            .map(|(copy, destinations)| CopyTarget {
                copy,
                destinations,
                when: CopyWhen::Always,
                language: crate::record::CopyLanguage::default(),
                only: None,
            })
            .collect();
        copies[0].destinations.items[0].options.folder_template = Some(label);
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00SAME", "user-1");
        req.options = destinations.primary_destination().options.clone();
        let fetch = PlainFetch {
            parts: Vec::new(),
            m4b_path: None,
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        let err = store_copies(
            &store,
            &copies,
            &req,
            tmp.path(),
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("would share the folder"), "{err}");
        assert_eq!(puts.load(Ordering::SeqCst), 0, "nothing is stored");

        copies.truncate(1);
        check_copy_folders(&store, &copies.iter().collect::<Vec<_>>(), &req)
            .await
            .unwrap();
    }

    /// The store's chapters split across its audio parts: each part gets
    /// the chapters that start inside it, relative to its own start, and a
    /// part none starts inside carries the chapter in progress. Without
    /// running times or chapters, nothing is placed.
    #[test]
    fn store_chapters_are_split_across_the_parts_that_hold_them() {
        let part = |title: Option<&str>, ms: Option<u64>| bookclerk_source::PlainAudioPart {
            path: PathBuf::from("p.mp3"),
            title: title.map(str::to_string),
            duration_ms: ms,
        };
        let named = |items: &[(&str, u64)]| -> Vec<(String, u64)> {
            items
                .iter()
                .map(|(t, at)| ((*t).to_string(), *at))
                .collect()
        };
        let chapters = named(&[("One", 0), ("Two", 600), ("Three", 2_500)]);
        let parts = [
            part(None, Some(1_000)),
            part(None, Some(1_000)),
            part(None, None),
        ];
        assert_eq!(
            part_chapter_slices(&parts, &chapters).unwrap(),
            [
                named(&[("One", 0), ("Two", 600)]),
                named(&[("Two", 0)]),
                named(&[("Two", 0), ("Three", 500)]),
            ]
        );
        let unplaced = [part(Some("Side A"), None), part(None, None)];
        assert_eq!(part_chapter_slices(&unplaced, &chapters), None);
        assert_eq!(part_chapter_slices(&parts[..1], &[]), None);
    }

    /// A copy whose primary destination does not keep companion PDFs still
    /// fetches the PDF for a secondary destination that does, and writes it
    /// only there; the title records that destination's PDF key.
    #[tokio::test]
    async fn a_secondary_that_keeps_pdfs_gets_one_beside_a_primary_that_does_not() {
        media_in_process();
        let store = test_store().await;
        let uuid = edition_book(&store, "B00PDFSEC", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let id = short_id(&store, &uuid).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("local"), puts.clone());
        let mut shelf = title_named_destinations(&tmp.path().join("shelf"), puts)
            .items
            .remove(0);
        shelf.id = DestinationId::new("shelf").unwrap();
        shelf.options.download_pdf = true;
        destinations.items.push(shelf);
        let copies: Vec<CopyTarget> = destinations
            .copy_plan()
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &crate::record::AcquireRun::new(),
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        assert_eq!(copies.len(), 1);
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00PDFSEC", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let work_dir = cache.join("acquire").join(&uuid);
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        let m4b = work_dir.join("store.m4b");
        real_m4b(&m4b);
        let pdf = work_dir.join("companion.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 companion").unwrap();
        let fetch = PlainFetch {
            parts: Vec::new(),
            m4b_path: Some(m4b),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: Some(FetchedPdf::File(pdf)),
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };

        store_copies(
            &store,
            &copies,
            &req,
            &work_dir,
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .unwrap();
        let pdf = format!("Twin [{id}]/Twin.pdf");
        assert!(
            !tmp.path().join("local").join(&pdf).exists(),
            "the primary does not keep PDFs"
        );
        assert_eq!(
            std::fs::read(tmp.path().join("shelf").join(&pdf)).unwrap(),
            b"%PDF-1.4 companion"
        );
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.pdf_storage_key.as_deref(), Some(pdf.as_str()));
    }

    /// A plan without an `original` copy gets one, made only when a
    /// delivered file carries several audio streams; a plan that keeps an
    /// `original` copy already gets none.
    #[test]
    fn the_original_copy_is_planned_only_as_a_safety_net() {
        let tmp = tempfile::tempdir().unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("local"), puts);
        destinations.items[0].options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        let plan = with_stream_safety_net(&destinations, destinations.copy_plan());
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].2, CopyWhen::Always);
        assert_eq!(plan[1].0, original_copy());
        assert_eq!(plan[1].2, CopyWhen::SeveralStreams);
        assert!(CopyWhen::Always.applies(false));
        assert!(!CopyWhen::SeveralStreams.applies(false));
        assert!(CopyWhen::SeveralStreams.applies(true));

        destinations.items[0].options.copies = vec![output_copy("original:original")];
        let plan = with_stream_safety_net(&destinations, destinations.copy_plan());
        assert!(plan.iter().all(|(_, _, when)| *when == CopyWhen::Always));
        assert!(with_stream_safety_net(&destinations, Vec::new()).is_empty());
    }

    /// Only a title recorded with streams in several languages (or with
    /// nothing recorded) owes its per-language copies to the store.
    #[test]
    fn languages_vary_only_across_recorded_languages() {
        let file = |languages: &[&str]| bookclerk_library::ProbedAudioFile {
            position: None,
            destination: "local".into(),
            storage_key: "T.m4b".into(),
            role: bookclerk_library::FileRole::Audio,
            copy: None,
            copy_language: None,
            probe: None,
            streams: languages
                .iter()
                .map(|language| bookclerk_library::AudioStream {
                    track_ref: 0,
                    language: Some((*language).to_owned()),
                    name: None,
                    role: bookclerk_tags::StreamRole::Main,
                    is_default: true,
                    alt_group: None,
                    codec: None,
                    format: bookclerk_tags::AudioFormat::default(),
                    bitrate_kbps: None,
                    duration_ms: None,
                    expression_id: None,
                })
                .collect(),
        };
        assert!(languages_vary(&[]), "nothing recorded to tell");
        // A packaged M4B alone may have kept one stream of several.
        assert!(languages_vary(&[file(&["en"])]));
        let mut original = file(&["EN", "en"]);
        original.copy = bookclerk_config::OutputCopy::parse("original:original").ok();
        assert!(original.copy.is_some());
        assert!(!languages_vary(&[file(&["en"]), original.clone()]));
        // An original with a stream of no known language may hold another.
        original.streams[1].language = Some("und".into());
        assert!(languages_vary(&[file(&["en"]), original.clone()]));
        original.streams[1].language = None;
        assert!(languages_vary(&[file(&["en"]), original.clone()]));
        // A part of one stream holds one recording, labelled or not; every
        // part must show it.
        let mut single = original.clone();
        single.streams.truncate(1);
        single.streams[0].language = None;
        assert!(!languages_vary(&[file(&["en"]), single.clone()]));
        assert!(languages_vary(&[file(&["en"]), single, original]));
        assert!(languages_vary(&[file(&["en"]), file(&["es"])]));
        assert!(languages_vary(&[file(&["en", "es"])]));
        // An MP3 of a one-language delivery records no language, whatever
        // it is named; one never probed, or whose stream names no
        // language, shows nothing.
        let mut english = file(&["en"]);
        english.storage_key = "T (en).mp3".into();
        english.copy = bookclerk_config::OutputCopy::parse("mp3:64k").ok();
        assert!(!languages_vary(&[file(&["en"]), english.clone()]));
        let mut untagged = english.clone();
        untagged.streams[0].language = Some("und".into());
        assert!(languages_vary(&[file(&["en"]), untagged.clone()]));
        untagged.streams.clear();
        assert!(languages_vary(&[file(&["en"]), untagged]));
        // Only the English MP3 of an English/Spanish delivery was stored.
        english.copy_language = Some("en".into());
        assert!(languages_vary(&[file(&["en"]), english]));
    }

    /// The confined tag reader tells a delivered file with several audio
    /// streams from one with a single stream.
    #[tokio::test]
    async fn a_delivery_with_several_audio_streams_is_noticed() {
        use bookclerk_tags::fixtures::{multitrack_m4b, FixtureTrack};
        media_in_process();
        let tmp = tempfile::tempdir().unwrap();
        let track = |id, language| FixtureTrack {
            id,
            enabled: id == 1,
            alt_group: 1,
            language,
            extended_language: None,
            name: None,
            dash_role: None,
            duration_ms: 60_000,
            btrt_bits: None,
        };
        let several = tmp.path().join("two.m4b");
        std::fs::write(
            &several,
            multitrack_m4b(&[track(1, *b"eng"), track(2, *b"spa")]),
        )
        .unwrap();
        let one = tmp.path().join("one.m4b");
        real_m4b(&one);
        let req = edition_req(tmp.path(), "job".into(), "B00STREAM", "user-1");
        let fetch = |path: &Path| PlainFetch {
            parts: Vec::new(),
            m4b_path: Some(path.to_path_buf()),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        assert!(delivered_several_streams(&req, &fetch(&several)).await);
        assert!(!delivered_several_streams(&req, &fetch(&one)).await);
        assert!(!delivered_several_streams(&req, &fetch(&tmp.path().join("gone.m4b"))).await);
    }

    /// The safety-net `original` copy is not made from a delivery with one
    /// audio stream, and the copy the library asks for is still made in the
    /// work directory itself, as an acquire of one copy is.
    #[tokio::test]
    async fn a_single_stream_delivery_makes_no_safety_net_copy() {
        media_in_process();
        let store = test_store().await;
        let uuid = edition_book(&store, "B00ONESTR", "user-1", "Solo", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("local"), puts);
        destinations.items[0].options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        let copies: Vec<CopyTarget> =
            with_stream_safety_net(&destinations, destinations.copy_plan())
                .into_iter()
                .map(|(copy, targets, when)| {
                    let language = crate::record::CopyLanguage::default();
                    CopyTarget {
                        when,
                        destinations: recording_copy_destinations(
                            &store,
                            &targets,
                            Some(&owner),
                            "audible",
                            &crate::library_copies::StoredFrom::default(),
                            &copy,
                            &language,
                            &crate::record::AcquireRun::new(),
                        ),
                        copy,
                        language,
                        only: None,
                    }
                })
                .collect();
        assert_eq!(copies.len(), 2);
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00ONESTR", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let work_dir = cache.join("acquire").join(&uuid);
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        let m4b = work_dir.join("store.m4b");
        real_m4b(&m4b);
        let fetch = PlainFetch {
            parts: Vec::new(),
            m4b_path: Some(m4b),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        store_copies(
            &store,
            &copies,
            &req,
            &work_dir,
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .unwrap();
        assert!(
            !tmp.path()
                .join("local")
                .join(original_copy().label())
                .exists(),
            "no safety-net copy of a single-stream delivery"
        );
        assert!(!work_dir.join("copy-0").exists(), "one copy, made in place");
    }

    /// A real AAC M4B with two tracks of silence, the first two seconds in
    /// English and the second half as long in Spanish.
    ///
    /// [`ProgressiveFixture`]: bookclerk_mp4::fixture::ProgressiveFixture
    fn two_language_m4b(path: &Path) {
        let one = path.with_extension("one.m4b");
        bookclerk_codecs::package_m4b_from_pcm(
            &vec![0i16; 44_100 * 2 * 2],
            44_100,
            2,
            &one,
            &[("One".to_string(), 0)],
        )
        .unwrap();
        let parsed = bookclerk_mp4::parse_mp4(&one).unwrap();
        let bytes = std::fs::read(&one).unwrap();
        let samples: Vec<Vec<u8>> = parsed
            .audio
            .samples
            .iter()
            .map(|sample| {
                let at = usize::try_from(sample.offset).unwrap();
                bytes[at..at + usize::try_from(sample.size).unwrap()].to_vec()
            })
            .collect();
        bookclerk_mp4::fixture::ProgressiveFixture {
            timescale: 44_100,
            sample_duration: 1024,
            ..bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(1)
        }
        .with_samples(samples.clone())
        .with_more_audio(samples[..samples.len() / 2].to_vec())
        .write(path)
        .unwrap();
        // The fixture's first track is "und"; make it English. Its `mdhd`
        // (version 0) holds the packed code 20 bytes into its body.
        let mut bytes = std::fs::read(path).unwrap();
        let mdhd = bytes.windows(4).position(|w| w == b"mdhd").unwrap();
        bytes[mdhd + 24..mdhd + 26].copy_from_slice(&0x15c7u16.to_be_bytes());
        std::fs::write(path, bytes).unwrap();
    }

    /// Every file under `root`, at any depth.
    fn walk_files(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    found.push(path);
                }
            }
        }
        found
    }

    /// Stores an MP3 library's copies of a two-language delivery with
    /// `languages` kept, and returns the MP3 files written, by name, each
    /// with its size in bytes, and the names of those the library records
    /// as another language's recording of the copy rather than a part.
    async fn mp3_copies_of_two_languages(
        languages: &str,
    ) -> (Vec<(String, u64, Option<String>)>, Vec<String>) {
        media_in_process();
        let store = test_store().await;
        let uuid = edition_book(&store, "B00TWOLANG", "user-1", "Duo", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("local"), puts);
        destinations.items[0].options.format = bookclerk_config::OutputFormat::SingleMp3;
        destinations.items[0].options.languages =
            bookclerk_config::parse_output_languages(languages).unwrap();
        let copies: Vec<CopyTarget> =
            with_stream_safety_net(&destinations, destinations.copy_plan())
                .into_iter()
                .map(|(copy, targets, when)| {
                    let language = crate::record::CopyLanguage::default();
                    CopyTarget {
                        when,
                        destinations: recording_copy_destinations(
                            &store,
                            &targets,
                            Some(&owner),
                            "audible",
                            &crate::library_copies::StoredFrom::default(),
                            &copy,
                            &language,
                            &crate::record::AcquireRun::new(),
                        ),
                        copy,
                        language,
                        only: None,
                    }
                })
                .collect();
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00TWOLANG", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let work_dir = cache.join("acquire").join(&uuid);
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        let m4b = work_dir.join("store.m4b");
        two_language_m4b(&m4b);
        let fetch = PlainFetch {
            parts: Vec::new(),
            m4b_path: Some(m4b),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        store_copies(
            &store,
            &copies,
            &req,
            &work_dir,
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .unwrap();
        let mut names: Vec<(String, u64, Option<String>)> = walk_files(&tmp.path().join("local"))
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "mp3"))
            .map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                let tagged = bookclerk_tags::read_all(&bytes).unwrap().streams[0]
                    .language
                    .clone();
                (
                    path.file_name().unwrap().to_string_lossy().into_owned(),
                    u64::try_from(bytes.len()).unwrap(),
                    tagged,
                )
            })
            .collect();
        names.sort();
        let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
        let mut others: Vec<String> = bookclerk_library::other_language_files(
            &store.edition_audio_files(&edition).await.unwrap(),
        )
        .into_iter()
        .map(|(_, key)| key.rsplit('/').next().unwrap().to_owned())
        .collect();
        others.sort();
        (names, others)
    }

    /// A copy in a later language leaves the edition's chapter claims to
    /// the first language's recording, which playback uses.
    #[tokio::test]
    async fn a_later_languages_copy_records_no_edition_chapters() {
        media_in_process();
        for alternate in [true, false] {
            let store = test_store().await;
            let uuid = edition_book(&store, "B00ALTLANG", "user-1", "Alt", None).await;
            let tmp = tempfile::tempdir().unwrap();
            let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let destinations = title_named_destinations(&tmp.path().join("local"), puts);
            let mut req = edition_req(tmp.path(), "job".into(), "B00ALTLANG", "user-1");
            req.options = destinations.primary_destination().options.clone();
            req.options.alternate_language = alternate;
            let work_dir = tmp.path().join("work");
            tokio::fs::create_dir_all(&work_dir).await.unwrap();
            let m4b = work_dir.join("store.m4b");
            real_m4b(&m4b);
            let fetch = PlainFetch {
                parts: Vec::new(),
                m4b_path: Some(m4b),
                cover_path: None,
                chapters: vec![("One".into(), 0), ("Two".into(), 500)],
                chapter_kind: bookclerk_source::ChapterKind::Unknown,
                companion_pdf: None,
                store_records: Default::default(),
                timeline_cut: Default::default(),
            };
            store_plain_fetch(
                &store,
                &destinations,
                &req,
                &work_dir,
                fetch,
                None,
                None,
                FetchedFiles::LastUse,
                AudioFrom::Store,
            )
            .await
            .unwrap();
            let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
            let claims = store.chapter_claims(&edition).await.unwrap();
            assert_eq!(claims.is_empty(), alternate, "{claims:?}");
        }
    }

    /// An MP3 holds one stream, so a delivery in two languages gets an MP3
    /// per language, each from its own stream and named for its language;
    /// with one language kept, the MP3 is that language's alone and its
    /// name stays as it would be for a delivery of one language.
    #[tokio::test]
    async fn each_kept_language_of_a_delivery_gets_its_own_mp3() {
        let (written, others) = mp3_copies_of_two_languages("").await;
        assert_eq!(others, ["Twin (es).mp3"], "the second language is no part");
        let names: Vec<&str> = written.iter().map(|(name, ..)| name.as_str()).collect();
        assert_eq!(names, ["Twin (en).mp3", "Twin (es).mp3"]);
        assert_eq!(written[0].2.as_deref(), Some("en"));
        assert_eq!(written[1].2.as_deref(), Some("es"));
        assert!(
            written[1].1 < written[0].1,
            "Spanish is the shorter track: {written:?}"
        );

        let (kept, others) = mp3_copies_of_two_languages("spa").await;
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].0, "Twin.mp3");
        assert_eq!(
            kept[0].2.as_deref(),
            Some("es"),
            "a lone kept language is still tagged"
        );
        // The Spanish audio, shorter than the English.
        assert!(kept[0].1 < written[0].1, "{kept:?} {written:?}");
        assert!(others.is_empty());
    }

    /// With companion PDFs on, a destination that takes only an extra copy
    /// gets the PDF beside that copy, in its folder; one that takes the main
    /// copy too keeps the one PDF beside the main copy, and the title's
    /// recorded PDF stays the main copy's.
    #[tokio::test]
    async fn a_destination_with_only_an_extra_copy_gets_the_pdf_beside_it() {
        media_in_process();
        let store = test_store().await;
        let uuid = edition_book(&store, "B00PDFCOPY", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let id = short_id(&store, &uuid).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("local"), puts.clone());
        destinations.items[0].options.copies = vec![output_copy("mp3:64k")];
        let mut phone = title_named_destinations(&tmp.path().join("phone"), puts)
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        phone.filter = format_filter("mp3", bookclerk_config::FilterEffect::Include);
        destinations.items.push(phone);
        for item in &mut destinations.items {
            item.options.download_pdf = true;
        }
        let copies: Vec<CopyTarget> = destinations
            .copy_plan()
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &crate::record::AcquireRun::new(),
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        assert_eq!(copies.len(), 2);
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00PDFCOPY", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let work_dir = cache.join("acquire").join(&uuid);
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        let m4b = work_dir.join("store.m4b");
        real_m4b(&m4b);
        let pdf = work_dir.join("companion.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 companion").unwrap();
        let fetch = PlainFetch {
            parts: Vec::new(),
            m4b_path: Some(m4b),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: Some(FetchedPdf::File(pdf)),
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };

        let result = store_copies(
            &store,
            &copies,
            &req,
            &work_dir,
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .unwrap();
        let main_pdf = format!("Twin [{id}]/Twin.pdf");
        let copy_pdf = format!("mp3 64k/Twin [{id}]/Twin.pdf");
        let local = tmp.path().join("local");
        let phone = tmp.path().join("phone");
        assert_eq!(
            std::fs::read(local.join(&main_pdf)).unwrap(),
            b"%PDF-1.4 companion"
        );
        assert!(
            !local.join(&copy_pdf).exists(),
            "a destination with the main copy keeps one PDF"
        );
        assert_eq!(
            std::fs::read(phone.join(&copy_pdf)).unwrap(),
            b"%PDF-1.4 companion",
            "the phone gets the PDF beside its copy"
        );
        assert!(!phone.join(&main_pdf).exists());
        assert!(result.written_keys.contains(&copy_pdf), "{result:?}");
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.pdf_storage_key.as_deref(), Some(main_pdf.as_str()));

        // Acquired again, both already hold their PDF: neither is written
        // again.
        let work_dir = cache.join("acquire").join(&uuid);
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        let m4b = work_dir.join("store.m4b");
        real_m4b(&m4b);
        let pdf = work_dir.join("companion.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 another").unwrap();
        let fetch = PlainFetch {
            parts: Vec::new(),
            m4b_path: Some(m4b),
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: Some(FetchedPdf::File(pdf)),
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };
        store_copies(
            &store,
            &copies,
            &req,
            &work_dir,
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .unwrap();
        for kept in [local.join(&main_pdf), phone.join(&copy_pdf)] {
            assert_eq!(std::fs::read(kept).unwrap(), b"%PDF-1.4 companion");
        }
    }

    /// A destination that holds the main output but lacks another copy it
    /// receives is fetched again, not skipped; it is skipped once that
    /// copy's file is there, at its planned key or at a key recorded for
    /// the copy.
    #[tokio::test]
    async fn a_missing_extra_copy_is_fetched_again() {
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let uuid = edition_book(&store, "B00EXTRA", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let root = tmp.path().join("local");
        let mut destinations = title_named_destinations(&root, Arc::default());
        destinations.items[0].options.copies = vec![output_copy("mp3:64k-mono")];
        let run = crate::record::AcquireRun::new();
        let copies: Vec<CopyTarget> = destinations
            .copy_plan()
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &run,
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        assert_eq!(copies.len(), 2);
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00EXTRA", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let stored = StoredCopies::read(&store, owner.id(), &destinations)
            .await
            .unwrap();
        macro_rules! plan {
            ($copies:expr) => {
                plan_existing_destinations(
                    &store,
                    &destinations,
                    $copies,
                    &req,
                    None,
                    &stored,
                    false,
                )
            };
        }

        let main_req = request_for_destination(&req, destinations.primary_destination());
        let main_key = planned_storage_key_for(&store, &main_req, "m4b").await;
        std::fs::create_dir_all(root.join(&main_key).parent().unwrap()).unwrap();
        std::fs::write(root.join(&main_key), b"main").unwrap();
        let fetched = plan!(&copies).await.unwrap();
        let ExistingPlan::Fetch {
            writes: Some(writes),
            present,
        } = fetched
        else {
            panic!("{fetched:?}");
        };
        assert!(writes[0].is_empty(), "the main output stays as it is");
        assert_eq!(writes[1].len(), 1, "only the missing copy is written");
        assert_eq!(main_key_of(&present), Some(main_key.as_str()));
        // With the main output's copy alone, the title is stored.
        assert!(matches!(
            plan!(&copies[..1]).await.unwrap(),
            ExistingPlan::Skip { .. }
        ));

        let extra_req = request_for_destination(&req, copies[1].destinations.primary_destination());
        let extra_key =
            planned_storage_key_for(&store, &extra_req, fallback_audio_ext(&extra_req.options))
                .await;
        assert_ne!(extra_key, main_key);
        std::fs::create_dir_all(root.join(&extra_key).parent().unwrap()).unwrap();
        std::fs::write(root.join(&extra_key), b"extra").unwrap();
        let skipped = plan!(&copies).await.unwrap();
        assert!(matches!(skipped, ExistingPlan::Skip { .. }), "{skipped:?}");

        // A file recorded for the copy counts wherever it lies.
        std::fs::remove_file(root.join(&extra_key)).unwrap();
        let elsewhere = format!("{extra_key}.renamed.mp3");
        std::fs::write(root.join(&elsewhere), b"extra").unwrap();
        assert!(matches!(
            plan!(&copies).await.unwrap(),
            ExistingPlan::Fetch { .. }
        ));
        store
            .record_edition_copy_file(
                "local",
                &elsewhere,
                &owner,
                FileRole::Audio,
                Some(&copies[1].copy),
            )
            .await
            .unwrap();
        let stored = StoredCopies::read(&store, owner.id(), &destinations)
            .await
            .unwrap();
        let skipped =
            plan_existing_destinations(&store, &destinations, &copies, &req, None, &stored, false)
                .await
                .unwrap();
        assert!(matches!(skipped, ExistingPlan::Skip { .. }), "{skipped:?}");
    }

    /// A destination that lacks a copy beside the main output's is filled
    /// through the pipeline from the stored copy even when the library
    /// syncs missing destinations: a sync would bring it only the main
    /// output's file.
    #[tokio::test]
    async fn a_destination_missing_an_extra_copy_is_not_synced() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00SYNC", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let local = tmp.path().join("local");
        let mut destinations = title_named_destinations(&local, Arc::default());
        destinations.items[0].options.copies = vec![output_copy("mp3:64k")];
        let mut second = title_named_destinations(&tmp.path().join("second"), Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        second.options.copies = vec![output_copy("mp3:64k")];
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        // Covers are not what this checks: none is kept, so the stored
        // copy needs none.
        for item in &mut destinations.items {
            item.options.download_cover = false;
        }
        let run = crate::record::AcquireRun::new();
        let copies: Vec<CopyTarget> = destinations
            .copy_plan()
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &run,
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00SYNC", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let stored = StoredCopies::read(&store, owner.id(), &destinations)
            .await
            .unwrap();
        // `local` holds both copies; `second` holds nothing.
        for target in &copies {
            let dest = target
                .destinations
                .destination(&destinations.primary)
                .unwrap();
            let copy_req = request_for_destination(&req, dest);
            let ext = if target.copy == copies[0].copy {
                "m4b"
            } else {
                fallback_audio_ext(&copy_req.options)
            };
            let key = planned_storage_key_for(&store, &copy_req, ext).await;
            std::fs::create_dir_all(local.join(&key).parent().unwrap()).unwrap();
            std::fs::write(local.join(&key), b"audio").unwrap();
        }
        let plan =
            plan_existing_destinations(&store, &destinations, &copies, &req, None, &stored, false)
                .await
                .unwrap();
        // The other copy is made through the pipeline from the stored one,
        // not by a copy between destinations, and not from the store.
        let ExistingPlan::FillFromStored {
            writes, present, ..
        } = plan
        else {
            panic!("{plan:?}");
        };
        assert_eq!(
            written_destinations(&writes),
            [DestinationId::new("second").unwrap()]
        );
        assert_eq!(present.len(), 2, "both copies on `local`");
    }

    /// With the primary destination missing, the stored copy to fill it
    /// from is named by a holder of the main output's copy, not by one
    /// whose copy rules let it keep only another copy; with no such holder
    /// the title is downloaded.
    #[tokio::test]
    async fn a_holder_of_only_another_copy_does_not_name_the_stored_copy() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00ONLY", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let local = tmp.path().join("local");
        let mut destinations = title_named_destinations(&local, Arc::default());
        destinations.items[0].options.copies = vec![output_copy("mp3:64k")];
        // `phone` receives only the MP3 copy, and comes before `second`.
        let mut phone = title_named_destinations(&tmp.path().join("phone"), Arc::default())
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        phone.options.copies = vec![output_copy("mp3:64k")];
        phone.filter = format_filter("mp3", bookclerk_config::FilterEffect::Include);
        destinations.items.push(phone);
        let second_root = tmp.path().join("second");
        let mut second = title_named_destinations(&second_root, Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        // `second` keeps only the main output.
        second.filter = format_filter("mp3", bookclerk_config::FilterEffect::Exclude);
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        // Covers are not what this checks: none is kept, so the stored
        // copy needs none.
        for item in &mut destinations.items {
            item.options.download_cover = false;
        }
        let run = crate::record::AcquireRun::new();
        let copies: Vec<CopyTarget> = destinations
            .copy_plan()
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &run,
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        assert_eq!(copies.len(), 2);
        let phone_id = DestinationId::new("phone").unwrap();
        assert!(copies[0].destinations.destination(&phone_id).is_none());
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00ONLY", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));

        // `phone` holds its MP3 copy, recorded as its stored copy.
        let phone_dest = copies[1].destinations.destination(&phone_id).unwrap();
        let extra_req = request_for_destination(&req, phone_dest);
        let extra_key =
            planned_storage_key_for(&store, &extra_req, fallback_audio_ext(&extra_req.options))
                .await;
        let phone_root = tmp.path().join("phone");
        std::fs::create_dir_all(phone_root.join(&extra_key).parent().unwrap()).unwrap();
        std::fs::write(phone_root.join(&extra_key), b"extra").unwrap();
        let main_req = request_for_destination(&req, destinations.primary_destination());
        let main_key = planned_storage_key_for(&store, &main_req, "m4b").await;
        assert_ne!(extra_key, main_key);
        record_status(&store, &req, AcquireStatus::Acquired, Some(&main_key), None)
            .await
            .unwrap();
        store
            .set_copy_stored(
                owner.id(),
                "phone",
                &bookclerk_library::CopyLabel::default(),
                &extra_key,
            )
            .await
            .unwrap();
        macro_rules! plan {
            () => {
                async {
                    let stored = StoredCopies::read(&store, owner.id(), &destinations)
                        .await
                        .unwrap();
                    plan_existing_destinations(
                        &store,
                        &destinations,
                        &copies,
                        &req,
                        None,
                        &stored,
                        false,
                    )
                    .await
                    .unwrap()
                }
            };
        }

        // Only `phone` holds anything: no stored copy is the main output's.
        let plan = plan!().await;
        assert!(
            matches!(
                plan,
                ExistingPlan::Fetch {
                    writes: Some(_),
                    ..
                }
            ),
            "{plan:?}"
        );

        // `second` holds the main output: its key names the stored copy.
        std::fs::create_dir_all(second_root.join(&main_key).parent().unwrap()).unwrap();
        std::fs::write(second_root.join(&main_key), b"main").unwrap();
        let plan = plan!().await;
        let ExistingPlan::FillFromStored {
            writes,
            primary_key,
            ..
        } = plan
        else {
            panic!("{plan:?}");
        };
        assert_eq!(
            written_destinations(&writes),
            [destinations.primary.clone()]
        );
        assert_eq!(primary_key, main_key);
    }

    /// A primary destination whose copy rules let it keep only another
    /// copy does not name the stored copy either: a holder of the main
    /// output's copy does.
    #[tokio::test]
    async fn a_primary_holding_only_another_copy_does_not_name_the_stored_copy() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00PRIM", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let local = tmp.path().join("local");
        let mut destinations = title_named_destinations(&local, Arc::default());
        destinations.items[0].options.copies = vec![output_copy("mp3:64k")];
        destinations.items[0].filter =
            format_filter("mp3", bookclerk_config::FilterEffect::Include);
        let mut add = |id: &str, filter: Option<bookclerk_config::DestinationFilter>| {
            let mut item = title_named_destinations(&tmp.path().join(id), Arc::default())
                .items
                .remove(0);
            item.id = DestinationId::new(id).unwrap();
            item.options.copies = vec![output_copy("mp3:64k")];
            if let Some(filter) = filter {
                item.filter = filter;
            }
            destinations.items.push(item);
        };
        // `second` keeps only the main output; `third` takes both copies.
        add(
            "second",
            Some(format_filter(
                "mp3",
                bookclerk_config::FilterEffect::Exclude,
            )),
        );
        add("third", None);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        // Covers are not what this checks: none is kept, so the stored
        // copy needs none.
        for item in &mut destinations.items {
            item.options.download_cover = false;
        }
        let run = crate::record::AcquireRun::new();
        let copies: Vec<CopyTarget> = destinations
            .copy_plan()
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &run,
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        assert_eq!(copies.len(), 2);
        assert!(copies[0]
            .destinations
            .destination(&destinations.primary)
            .is_none());
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00PRIM", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));

        // `local` holds its MP3 copy, recorded as its stored copy, and
        // `second` the main output.
        let local_dest = copies[1]
            .destinations
            .destination(&destinations.primary)
            .unwrap();
        let extra_req = request_for_destination(&req, local_dest);
        let extra_key =
            planned_storage_key_for(&store, &extra_req, fallback_audio_ext(&extra_req.options))
                .await;
        std::fs::create_dir_all(local.join(&extra_key).parent().unwrap()).unwrap();
        std::fs::write(local.join(&extra_key), b"extra").unwrap();
        let second_id = DestinationId::new("second").unwrap();
        let main_req = request_for_destination(
            &req,
            copies[0].destinations.destination(&second_id).unwrap(),
        );
        let main_key = planned_storage_key_for(&store, &main_req, "m4b").await;
        assert_ne!(extra_key, main_key);
        let second_root = tmp.path().join("second");
        std::fs::create_dir_all(second_root.join(&main_key).parent().unwrap()).unwrap();
        std::fs::write(second_root.join(&main_key), b"main").unwrap();
        record_status(&store, &req, AcquireStatus::Acquired, Some(&main_key), None)
            .await
            .unwrap();
        store
            .set_copy_stored(
                owner.id(),
                "local",
                &bookclerk_library::CopyLabel::default(),
                &extra_key,
            )
            .await
            .unwrap();
        let stored = StoredCopies::read(&store, owner.id(), &destinations)
            .await
            .unwrap();
        let plan =
            plan_existing_destinations(&store, &destinations, &copies, &req, None, &stored, false)
                .await
                .unwrap();
        let ExistingPlan::FillFromStored {
            writes,
            primary_key,
            ..
        } = plan
        else {
            panic!("{plan:?}");
        };
        assert_eq!(
            written_destinations(&writes),
            [DestinationId::new("third").unwrap()]
        );
        assert_eq!(primary_key, main_key);
    }

    /// A same-store copy whose audio the output must decode, but the
    /// media worker cannot, is not taken: the store's download is used.
    /// Kept as delivered, the same copy is taken.
    #[tokio::test]
    async fn a_same_store_copy_the_output_cannot_decode_is_not_taken() {
        use crate::library_copies::tests::{MemoryCopy, OneCopy};
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let job = job_id(&store).await;
        let uuid = edition_book(&store, "B00AC4", "user-1", "Twin", None).await;
        // AC-4 audio: no build of the media worker decodes it.
        let audio = bookclerk_tags::fixtures::tagged_m4b_with_sample_entry(b"ac-4", &[]);
        let copy = MemoryCopy::new(Some("audible"), vec![("Twin.m4b", FileRole::Audio, audio)]);
        let (fetched, taken) = (copy.fetched.clone(), copy.taken.clone());
        let mut req = copy_req(&store, &cache, job, "B00AC4", &uuid, OneCopy::of(copy)).await;
        req.options.format = bookclerk_config::OutputFormat::SingleMp3;
        let work_dir = cache.join("acquire").join("ac4");
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        let offer = offered_copy(&store, &req)
            .await
            .expect("the library offers its copy");
        assert!(offer.same_store);
        assert!(
            take_library_copy(&store, &req, &work_dir, &offer, CopyCover::Take)
                .await
                .is_none()
        );
        assert_eq!(fetched.load(Ordering::SeqCst), 1, "downloaded and read");
        assert_eq!(taken.load(Ordering::SeqCst), 0, "but not taken");
        assert!(!work_dir.join(LIBRARY_COPY_DIR).exists());

        req.options.format = bookclerk_config::OutputFormat::None;
        assert!(
            take_library_copy(&store, &req, &work_dir, &offer, CopyCover::Take)
                .await
                .is_some()
        );
        assert_eq!(taken.load(Ordering::SeqCst), 1);
    }

    /// A write that fails releases the record this run made of its key,
    /// so a later upload of the title may claim it; a record the edition
    /// already held stays, since its earlier file may still be there.
    #[tokio::test]
    async fn a_failed_write_releases_only_the_record_it_made() {
        use bookclerk_library::FileRole;

        let store = test_store().await;
        let uuid = edition_book(&store, "B00FAIL", "user-1", "Failed", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("dest");
        let destinations = counting_destinations(&root, Arc::default());
        // Every write under the destination fails: its root is a file.
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::write(&root, b"not a folder").unwrap();
        let recorded = recording_destinations(
            &store,
            &destinations,
            Some(&owner),
            "audible",
            &crate::library_copies::StoredFrom::default(),
            &crate::record::AcquireRun::new(),
        );
        let src = tmp.path().join("audio.m4b");
        std::fs::write(&src, b"audio").unwrap();
        let key = "Failed/Failed.m4b";
        let backend = &recorded.primary_destination().backend;

        assert!(backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .is_err());
        assert_eq!(store.edition_file("local", key).await.unwrap(), None);

        store
            .record_edition_file("local", key, &owner, FileRole::Audio)
            .await
            .unwrap();
        assert!(backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .is_err());
        let kept = store.edition_file("local", key).await.unwrap().unwrap();
        assert_eq!(kept.owner, owner);
        assert!(bookclerk_library::AcquireWriter::is_acquire(&kept.writer));
    }

    /// The cut a run writes its copy with is recorded before the first byte
    /// lands, and a write over a file the edition holds that fails puts back
    /// the cut of the bytes still there.
    #[tokio::test]
    async fn a_copys_cut_is_recorded_before_its_bytes_and_put_back_when_they_fail() {
        use tokio::io::AsyncWriteExt as _;

        let store = test_store().await;
        let uuid = edition_book(&store, "B00CUTKEY", "user-1", "Cut", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("dest");
        let destinations = counting_destinations(&root, Arc::default());
        let key = "Cut/Cut.m4b";
        let cut = |lead_in_ms| {
            Some(bookclerk_library::CopyTimelineCut {
                lead_in_ms,
                tail_ms: 0,
            })
        };
        let run_with = |lead_in_ms, supplier| {
            let stored_from = crate::library_copies::StoredFrom::default();
            stored_from.set_cut(cut(lead_in_ms));
            stored_from.set_supplier(supplier);
            recording_destinations(
                &store,
                &destinations,
                Some(&owner),
                "audible",
                &stored_from,
                &crate::record::AcquireRun::new(),
            )
        };

        let first = run_with(4_000, Some(den()));
        let (mut bytes, body) = tokio::io::duplex(16);
        let write = first.primary_destination().backend.put_stream(
            key,
            Box::pin(body),
            ObjectMeta::default(),
        );
        let check = async {
            while store.file_origin("local", key).await.unwrap().cut.is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            bytes.write_all(b"audio").await.unwrap();
            drop(bytes);
        };
        let (written, ()) = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            futures::future::join(write, check),
        )
        .await
        .expect("the cut is recorded while the body still waits");
        written.unwrap();
        let sent = bookclerk_library::FileOrigin {
            cut: cut(4_000),
            supplier: Some(den()),
        };
        assert_eq!(store.file_origin("local", key).await.unwrap(), sent);

        std::fs::remove_dir_all(&root).unwrap();
        std::fs::write(&root, b"not a folder").unwrap();
        let src = tmp.path().join("audio.m4b");
        std::fs::write(&src, b"audio").unwrap();
        let second = run_with(0, None);
        assert!(second
            .primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .is_err());
        assert_eq!(store.file_origin("local", key).await.unwrap(), sent);

        // Once the library's own download lands, no branch supplied it.
        std::fs::remove_file(&root).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        second
            .primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .unwrap();
        assert_eq!(
            store.file_origin("local", key).await.unwrap(),
            cut(0).into()
        );
    }

    /// A write that fails after it replaced the bytes leaves the new ones
    /// there, so the record names who sent those and not the earlier file's
    /// sender.
    #[tokio::test]
    async fn a_write_that_fails_after_its_bytes_landed_keeps_their_sender() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00LANDED", "user-1", "Landed", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("dest");
        let destinations = counting_destinations(&root, Arc::default());
        let key = "Landed/Landed.m4b";
        let meta = ObjectMeta {
            title: Some("Landed".into()),
            ..ObjectMeta::default()
        };
        let put = async |supplier, bytes: &'static [u8]| {
            let stored_from = crate::library_copies::StoredFrom::default();
            stored_from.set_supplier(supplier);
            recording_destinations(
                &store,
                &destinations,
                Some(&owner),
                "audible",
                &stored_from,
                &crate::record::AcquireRun::new(),
            )
            .primary_destination()
            .backend
            .put(key, bytes::Bytes::from_static(bytes), meta.clone())
            .await
        };
        put(None, b"ours").await.unwrap();
        // The metadata beside the audio can't be written: a folder is there.
        let beside = root.join(bookclerk_storage::bookclerk_meta_sidecar_key(key));
        std::fs::remove_file(&beside).unwrap();
        std::fs::create_dir_all(&beside).unwrap();
        assert!(put(Some(den()), b"the branch's").await.is_err());
        assert_eq!(std::fs::read(root.join(key)).unwrap(), b"the branch's");
        assert_eq!(
            store.file_origin("local", key).await.unwrap().supplier,
            Some(den())
        );
    }

    /// The branch the supplier tests name.
    fn den() -> bookclerk_library::CopySupplier {
        bookclerk_library::CopySupplier {
            node_id: "den".into(),
            user_id: Some(4),
        }
    }

    /// A file synced from one destination to another is streamed through a
    /// staging key first, which is no file of the edition: the synced file
    /// is its primary audio there and keeps the source copy's timeline cut.
    #[tokio::test]
    async fn a_synced_copy_is_the_primary_audio_and_keeps_its_cut() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00SYNCCUT", "user-1", "Synced", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let mut destinations = counting_destinations(&tmp.path().join("local"), Arc::default());
        let mut second = counting_destinations(&tmp.path().join("second"), Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        let key = "Synced/Synced.m4b";
        destinations.items[0]
            .backend
            .put(
                key,
                bytes::Bytes::from_static(b"audio"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        let cut = bookclerk_library::CopyTimelineCut {
            lead_in_ms: 4_025,
            tail_ms: 5_000,
        };
        let stored_from = crate::library_copies::StoredFrom::default();
        stored_from.set_cut(Some(cut));
        stored_from.set_supplier(Some(den()));
        let copies = recorded_targets(
            &store,
            &destinations,
            &owner,
            &stored_from,
            &crate::record::AcquireRun::new(),
        );
        let source = held_main(&destinations, "local", key);
        let synced = sync_missing_destinations(
            &destinations,
            &copies,
            &source,
            &[(DestinationId::new("second").unwrap(), key.to_string())],
            &tmp.path().join("journal"),
        )
        .await
        .unwrap();
        assert!(
            matches!(synced[0].result, CopyResult::Stored { .. }),
            "{synced:?}"
        );
        assert_eq!(
            store.audio_keys_of("second", &owner).await.unwrap().len(),
            1,
            "the staging key is not recorded"
        );
        let file = store.edition_file("second", key).await.unwrap().unwrap();
        assert_eq!(file.role, bookclerk_library::FileRole::Audio);
        store
            .set_copy_stored(&edition, "second", &synced[0].label(), key)
            .await
            .unwrap();
        let recorded = store.edition_audio_files(&edition).await.unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].destination, "second");
        assert_eq!(
            recorded[0].copy, synced[0].copy,
            "recorded as the main output's"
        );
        assert_eq!(
            store.copy_cut(&edition, "second", None).await.unwrap(),
            Some(cut)
        );
        assert_eq!(
            store.file_origin("second", key).await.unwrap().supplier,
            Some(den())
        );
    }

    /// A run that writes over a file the edition holds records its
    /// language only once the write lands: a failed write leaves the file
    /// in the language its bytes are in.
    #[tokio::test]
    async fn a_file_taken_over_keeps_its_language_until_the_write_lands() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00LANGKEY", "user-1", "Keys", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let local = counting_destinations(&tmp.path().join("local"), Arc::default());
        let copy = output_copy("mp3:64k");
        let run_in = |language: Option<&str>| {
            let cell = crate::record::CopyLanguage::default();
            cell.set(language);
            recording_copy_destinations(
                &store,
                &local,
                Some(&owner),
                "audible",
                &crate::library_copies::StoredFrom::default(),
                &copy,
                &cell,
                &crate::record::AcquireRun::new(),
            )
        };
        let recorded = || async {
            store.edition_audio_files(&edition).await.unwrap()[0]
                .copy_language
                .clone()
        };
        let src = tmp.path().join("audio.mp3");
        std::fs::write(&src, b"audio").unwrap();
        let key = "Keys/Keys.mp3";
        let put = |destinations: AcquireDestinations, from: PathBuf| async move {
            destinations
                .primary_destination()
                .backend
                .put_file(key, &from, ObjectMeta::default())
                .await
        };
        put(run_in(Some("es")), src.clone()).await.unwrap();
        assert_eq!(recorded().await.as_deref(), Some("es"));
        // A write that fails leaves the Spanish bytes, and their language.
        put(run_in(Some("fr")), tmp.path().join("missing.mp3"))
            .await
            .unwrap_err();
        assert_eq!(recorded().await.as_deref(), Some("es"));
        // One that lands records its own, none included.
        put(run_in(None), src.clone()).await.unwrap();
        assert_eq!(recorded().await, None);
        put(run_in(Some("de")), src).await.unwrap();
        assert_eq!(recorded().await.as_deref(), Some("de"));
    }

    /// Within one acquire run, a copy never writes at a key another copy
    /// of the run wrote, on the same destination or another: the library
    /// tells a copy's files apart by key. Another run may write it.
    #[tokio::test]
    async fn a_copy_never_writes_where_another_copy_of_the_run_wrote() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00KEYS", "user-1", "Keys", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let main_dest = counting_destinations(&tmp.path().join("local"), Arc::default());
        let mut phone = counting_destinations(&tmp.path().join("phone"), Arc::default());
        phone.items[0].id = DestinationId::new("phone").unwrap();
        phone.primary = DestinationId::new("phone").unwrap();
        let run = crate::record::AcquireRun::new();
        let wrap = |destinations: &AcquireDestinations, copy: &str, run| {
            recording_copy_destinations(
                &store,
                destinations,
                Some(&owner),
                "audible",
                &crate::library_copies::StoredFrom::default(),
                &output_copy(copy),
                &crate::record::CopyLanguage::default(),
                run,
            )
        };
        let main = wrap(&main_dest, "m4b:original", &run);
        let extra = wrap(&phone, "mp3:64k", &run);
        let src = tmp.path().join("audio.m4b");
        std::fs::write(&src, b"audio").unwrap();
        let key = "Keys/Keys.m4b";

        main.primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .unwrap();
        let refused = extra
            .primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .expect_err("another copy of the run wrote the key");
        assert!(refused.to_string().contains("copy's file"), "{refused}");
        assert!(!tmp.path().join("phone").join(key).exists());
        // The same copy may write the key again.
        main.primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .unwrap();

        // A later run of the library's copies is refused the main copy's
        // key too, though the main copy is not written in that run.
        let guarded = vec![output_copy("m4b:original"), output_copy("mp3:64k")];
        let later_run = crate::record::AcquireRun::guarding(guarded.clone());
        let later = wrap(&phone, "mp3:64k", &later_run);
        let refused = later
            .primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .expect_err("an earlier run recorded the key for the main copy");
        assert!(refused.to_string().contains("m4b:original"), "{refused}");
        assert!(!tmp.path().join("phone").join(key).exists());
        // The main copy itself may write it again in a later run.
        let main_run = crate::record::AcquireRun::guarding(guarded);
        wrap(&main_dest, "m4b:original", &main_run)
            .primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .unwrap();
        // Once the library no longer makes that copy, its key is free.
        let unguarded_run = crate::record::AcquireRun::guarding(vec![output_copy("mp3:64k")]);
        wrap(&phone, "mp3:64k", &unguarded_run)
            .primary_destination()
            .backend
            .put_file(key, &src, ObjectMeta::default())
            .await
            .unwrap();
    }

    /// Two chapter-split copies whose chapter keys a tight path limit cut
    /// to the same key never write over each other, on one destination.
    #[tokio::test]
    async fn chapter_files_of_two_copies_never_share_a_key() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00CHAP", "user-1", "Chapters", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let local = counting_destinations(&tmp.path().join("local"), Arc::default());
        let low = output_copy("mp3_chapters:64k-mono");
        let high = output_copy("mp3_chapters:128k");
        let run = crate::record::AcquireRun::guarding(vec![low.clone(), high.clone()]);
        let wrap = |copy: &bookclerk_config::OutputCopy, run| {
            recording_copy_destinations(
                &store,
                &local,
                Some(&owner),
                "audible",
                &crate::library_copies::StoredFrom::default(),
                copy,
                &crate::record::CopyLanguage::default(),
                run,
            )
        };
        let src = tmp.path().join("chapter.mp3");
        std::fs::write(&src, b"audio").unwrap();
        // The part a short key budget leaves of each copy's chapter names.
        let chapters = ["Chap/Chap - 001.mp3", "Chap/Chap - 002.mp3"];
        let first = wrap(&low, &run);
        for key in chapters {
            first
                .primary_destination()
                .backend
                .put_file(key, &src, ObjectMeta::default())
                .await
                .unwrap();
        }
        let second = wrap(&high, &run);
        let refused = second
            .primary_destination()
            .backend
            .put_file(chapters[1], &src, ObjectMeta::default())
            .await
            .expect_err("the other copy wrote this chapter's key");
        assert!(refused.to_string().contains("copy's file"), "{refused}");
        // A later run is refused the same key from the record alone.
        let later_run = crate::record::AcquireRun::guarding(vec![low.clone(), high.clone()]);
        let refused = wrap(&high, &later_run)
            .primary_destination()
            .backend
            .put_file(chapters[0], &src, ObjectMeta::default())
            .await
            .expect_err("an earlier run recorded the chapter for the other copy");
        assert!(refused.to_string().contains(&low.to_string()), "{refused}");
        // That refusal kept no claim on the key: the copy that holds it
        // writes it again in the same run.
        wrap(&low, &later_run)
            .primary_destination()
            .backend
            .put_file(chapters[0], &src, ObjectMeta::default())
            .await
            .unwrap();
    }

    /// A later copy that no destination stores leaves the main output
    /// stored: the acquire succeeds and the copy is pending where it was to
    /// go.
    #[tokio::test]
    async fn a_copy_no_destination_stores_is_retried_while_the_main_one_stays() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00COPY", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let local_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let phone_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // The library keeps the store's files and an MP3 copy per chapter;
        // `local` takes every copy, `phone` only the MP3 one.
        let mut destinations =
            title_named_destinations(&tmp.path().join("local"), local_puts.clone());
        destinations.items[0].options.copies = vec![output_copy("mp3_chapters:64k-mono")];
        let mut phone = title_named_destinations(&tmp.path().join("phone"), phone_puts.clone())
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        phone.filter = format_filter("mp3_chapters", bookclerk_config::FilterEffect::Include);
        destinations.items.push(phone);
        // `local` keeps only the store's files, and every write to `phone`
        // fails.
        destinations.items[0].filter =
            format_filter("original", bookclerk_config::FilterEffect::Include);
        std::fs::remove_dir_all(tmp.path().join("phone")).ok();
        std::fs::write(tmp.path().join("phone"), b"not a folder").unwrap();

        let plan = destinations.copy_plan();
        let copies: Vec<CopyTarget> = plan
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &crate::record::AcquireRun::new(),
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00COPY", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let work_dir = cache.join("acquire").join(&uuid);
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        // The MP3 copy is encoded again from the store's MP3 parts, so the
        // parts are real audio and this test runs the codec in-process.
        bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
        let source = work_dir.join("source.m4b");
        bookclerk_codecs::package_m4b_from_pcm(
            &vec![0i16; 48_000 * 2],
            48_000,
            2,
            &source,
            &[("One".to_string(), 0)],
        )
        .unwrap();
        let delivered = bookclerk_config::LameConfig {
            target: "bitrate".into(),
            constant_bitrate: true,
            bitrate_kbps: 192,
            ..bookclerk_config::LameConfig::default()
        };
        let mut parts = Vec::new();
        let mut delivered_bytes = Vec::new();
        for n in 1..=2 {
            let path = work_dir.join(format!("part{n}.mp3"));
            encode_to_mp3(&source, &path, &delivered, None, None)
                .await
                .unwrap();
            delivered_bytes.push(std::fs::read(&path).unwrap());
            parts.push(bookclerk_source::PlainAudioPart {
                path,
                title: Some(format!("Chapter {n}")),
                duration_ms: Some(1_000),
            });
        }
        let fetch = PlainFetch {
            parts,
            m4b_path: None,
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };

        let result = store_copies(
            &store,
            &copies,
            &req,
            &work_dir,
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .expect("the main output is stored");
        assert!(!result.storage_key.is_empty());
        let outcomes: Vec<(&str, bool)> = result
            .copies
            .iter()
            .map(|copy| {
                (
                    copy.destination.as_str(),
                    matches!(copy.result, CopyResult::Stored { .. }),
                )
            })
            .collect();
        assert_eq!(outcomes, [("local", true), ("phone", false)]);
    }

    #[tokio::test]
    async fn each_copy_is_stored_and_recorded_as_its_own() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00COPY", "user-1", "Twin", None).await;
        let owner = store.file_owner_of_holding(&uuid).await.unwrap().unwrap();
        let id = short_id(&store, &uuid).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let local_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let phone_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // The library keeps the store's files and an MP3 copy per chapter;
        // `local` takes every copy, `phone` only the MP3 one.
        let mut destinations =
            title_named_destinations(&tmp.path().join("local"), local_puts.clone());
        destinations.items[0].options.copies = vec![output_copy("mp3_chapters:64k-mono")];
        let mut phone = title_named_destinations(&tmp.path().join("phone"), phone_puts.clone())
            .items
            .remove(0);
        phone.id = DestinationId::new("phone").unwrap();
        phone.filter = format_filter("mp3_chapters", bookclerk_config::FilterEffect::Include);
        destinations.items.push(phone);

        let plan = destinations.copy_plan();
        let shape: Vec<(String, Vec<&str>)> = plan
            .iter()
            .map(|(copy, targets)| {
                (
                    copy.to_string(),
                    targets.items.iter().map(|dest| dest.id.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            [
                ("original:original".to_string(), vec!["local"]),
                ("mp3_chapters:64k-mono".to_string(), vec!["local", "phone"]),
            ]
        );
        let mp3 = &plan[1].1;
        assert_eq!(mp3.primary.as_str(), "local");
        assert!(mp3.items[0].options.wants_split_by_chapter());
        assert_eq!(mp3.items[0].options.lame.bitrate_kbps, 64);
        for dest in &mp3.items {
            assert_eq!(
                dest.options.folder_template.as_deref(),
                Some("mp3_chapters 64k-mono/<title> [<call number>]"),
                "a copy other than the main output gets a folder of its own"
            );
            assert_eq!(
                dest.options.copies,
                [output_copy("mp3_chapters:64k-mono")],
                "every copy request carries the library's copy list"
            );
        }
        assert_eq!(
            plan[0].1.items[0].options.folder_template.as_deref(),
            Some("<title> [<call number>]"),
            "the main output's copy keeps the plain names"
        );

        let copies: Vec<CopyTarget> = plan
            .into_iter()
            .map(|(copy, targets)| {
                let language = crate::record::CopyLanguage::default();
                CopyTarget {
                    when: CopyWhen::Always,
                    destinations: recording_copy_destinations(
                        &store,
                        &targets,
                        Some(&owner),
                        "audible",
                        &crate::library_copies::StoredFrom::default(),
                        &copy,
                        &language,
                        &crate::record::AcquireRun::new(),
                    ),
                    copy,
                    language,
                    only: None,
                }
            })
            .collect();
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00COPY", "user-1");
        req.options = destinations.primary_destination().options.clone();
        pin_call_number(&mut req, Some(&owner));
        let work_dir = cache.join("acquire").join(&uuid);
        tokio::fs::create_dir_all(&work_dir).await.unwrap();
        // The MP3 copy is encoded again from the store's MP3 parts, so the
        // parts are real audio and this test runs the codec in-process.
        bookclerk_media::replace_pool(bookclerk_codecs::in_process_pool());
        let source = work_dir.join("source.m4b");
        bookclerk_codecs::package_m4b_from_pcm(
            &vec![0i16; 48_000 * 2],
            48_000,
            2,
            &source,
            &[("One".to_string(), 0)],
        )
        .unwrap();
        let delivered = bookclerk_config::LameConfig {
            target: "bitrate".into(),
            constant_bitrate: true,
            bitrate_kbps: 192,
            ..bookclerk_config::LameConfig::default()
        };
        let mut parts = Vec::new();
        let mut delivered_bytes = Vec::new();
        for n in 1..=2 {
            let path = work_dir.join(format!("part{n}.mp3"));
            encode_to_mp3(&source, &path, &delivered, None, None)
                .await
                .unwrap();
            delivered_bytes.push(std::fs::read(&path).unwrap());
            parts.push(bookclerk_source::PlainAudioPart {
                path,
                title: Some(format!("Chapter {n}")),
                duration_ms: Some(1_000),
            });
        }
        let fetch = PlainFetch {
            parts,
            m4b_path: None,
            cover_path: None,
            chapters: Vec::new(),
            chapter_kind: bookclerk_source::ChapterKind::Unknown,
            companion_pdf: None,
            store_records: Default::default(),
            timeline_cut: Default::default(),
        };

        let result = store_copies(
            &store,
            &copies,
            &req,
            &work_dir,
            fetch,
            None,
            AudioFrom::Store,
        )
        .await
        .unwrap();
        let plain = format!("Twin [{id}]/");
        let copy_folder = format!("mp3_chapters 64k-mono/Twin [{id}]/");
        assert!(
            result.storage_key.starts_with(&plain),
            "the main copy names the title: {}",
            result.storage_key
        );
        assert_eq!(local_puts.load(Ordering::SeqCst), 4, "two parts per copy");
        assert_eq!(phone_puts.load(Ordering::SeqCst), 2, "the MP3 copy only");
        assert!(
            result
                .written_keys
                .iter()
                .any(|key| key.starts_with(&copy_folder)),
            "{:?}",
            result.written_keys
        );
        assert_eq!(
            store
                .edition_file_copy("local", &result.storage_key)
                .await
                .unwrap(),
            Some(output_copy("original:original"))
        );
        let mut local_copy_keys = 0;
        for entry in walk(&tmp.path().join("local")) {
            let key = entry
                .strip_prefix(tmp.path().join("local"))
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if key.starts_with(&copy_folder) && !key.ends_with(".json") {
                local_copy_keys += 1;
                assert_eq!(
                    store.edition_file_copy("local", &key).await.unwrap(),
                    Some(output_copy("mp3_chapters:64k-mono")),
                    "{key}"
                );
            }
        }
        assert_eq!(local_copy_keys, 2);
        let phone_keys: Vec<String> = walk(&tmp.path().join("phone"))
            .into_iter()
            .map(|path| {
                path.strip_prefix(tmp.path().join("phone"))
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .filter(|key| !key.ends_with(".json"))
            .collect();
        assert_eq!(phone_keys.len(), 2, "{phone_keys:?}");
        for key in &phone_keys {
            assert!(key.starts_with(&copy_folder), "{key}");
            let bytes = std::fs::read(tmp.path().join("phone").join(key)).unwrap();
            assert!(
                !delivered_bytes.contains(&bytes),
                "the 64k mono copy is encoded again, not the store's 192k MP3: {key}"
            );
            assert_eq!(
                mp3_frame_shape(&bytes),
                Some((64, true)),
                "the copy holds 64 kbit/s mono audio: {key}"
            );
            assert_eq!(
                store.edition_file_copy("phone", key).await.unwrap(),
                Some(output_copy("mp3_chapters:64k-mono"))
            );
        }
        assert!(!work_dir.exists(), "the scratch copies are cleaned up");
    }

    /// The bitrate in kbit/s and whether the audio is mono, read from the
    /// first MPEG audio frame header of an MP3 (after any ID3v2 tag).
    pub(super) fn mp3_frame_shape(bytes: &[u8]) -> Option<(u32, bool)> {
        let mut at = 0;
        if bytes.starts_with(b"ID3") && bytes.len() >= 10 {
            let size = bytes[6..10]
                .iter()
                .fold(0usize, |size, b| (size << 7) | usize::from(b & 0x7f));
            at = 10 + size;
        }
        while at + 4 <= bytes.len() {
            let h = &bytes[at..at + 4];
            if h[0] == 0xff && h[1] & 0xe0 == 0xe0 && h[1] & 0x06 == 0x02 {
                let mpeg1 = h[1] & 0x18 == 0x18;
                let index = usize::from(h[2] >> 4);
                let table: [u32; 15] = if mpeg1 {
                    [
                        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
                    ]
                } else {
                    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
                };
                return Some((*table.get(index)?, h[3] >> 6 == 3));
            }
            at += 1;
        }
        None
    }

    /// Every file under `root`, recursively.
    pub(super) fn walk(root: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push(path);
                }
            }
        }
        out.sort();
        out
    }

    #[tokio::test]
    async fn a_book_whose_every_copy_is_refused_fails_before_it_is_fetched() {
        let store = test_store().await;
        edition_book(&store, "B00NOCOPY", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        destinations.items[0].filter =
            format_filter("mp3", bookclerk_config::FilterEffect::Include);
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let mut req = edition_req(&cache, job, "B00NOCOPY", "user-1");
        req.placement = Some(audible_placement());
        let err = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap_err();
        assert!(matches!(err, AcquireError::NoDestinationAccepts), "{err}");
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        assert_eq!(puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_library_with_one_copy_names_it_on_the_files_it_writes() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00ONE", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        let source = CountingSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00ONE", "user-1");
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        let id = short_id(&store, &uuid).await;
        assert!(result.storage_key.starts_with(&format!("Twin [{id}]/")));
        assert_eq!(puts.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .edition_file_copy("local", &result.storage_key)
                .await
                .unwrap(),
            Some(output_copy("original:original"))
        );
        // The store's markers are recorded as the edition's chapters, as
        // track boundaries measured on the delivered part.
        let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
        let chapters = store.edition_chapters(&edition).await.unwrap().unwrap();
        assert_eq!(
            chapters.source_kind,
            bookclerk_library::ChapterSourceKind::Listing
        );
        assert_eq!(chapters.runtime_ms, Some(1_000));
        assert_eq!(chapters.list.chapters()[0].title, "Crash");
        let claims = store.chapter_claims(&edition).await.unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].quality, bookclerk_library::ClaimQuality::Tracks);
        // The delivered file was checked against the listing; a file that
        // says nothing to compare flags nothing.
        let checks = store.evidence_checks(&edition).await.unwrap();
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert!(matches!(
            checks[0].source,
            bookclerk_library::EvidenceSource::Delivery(ref id) if id.starts_with("delivery-")
        ));
        assert!(!checks[0].needs_review(), "{checks:?}");
    }

    /// The copies `store` records for `uuid`'s edition, as
    /// `(destination, state, attempts)`.
    async fn copy_states(store: &LibraryStore, uuid: &str) -> Vec<(String, CopyState, u32)> {
        let edition = store.edition_of_holding(uuid).await.unwrap().unwrap();
        store
            .copies_of_editions(&[edition])
            .await
            .unwrap()
            .into_iter()
            .map(|copy| (copy.destination, copy.state, copy.attempts))
            .collect()
    }

    #[tokio::test]
    async fn a_destination_that_fails_leaves_a_pending_copy_that_the_next_acquire_fills() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00SOME", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let local_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let second_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations =
            title_named_destinations(&tmp.path().join("local"), local_puts.clone());
        let second_root = tmp.path().join("second");
        let mut second = title_named_destinations(&second_root, second_puts.clone())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        // The second destination is unavailable: its root is a file, so
        // every write under it fails.
        std::fs::remove_dir_all(&second_root).unwrap();
        std::fs::write(&second_root, b"not a folder").unwrap();
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };

        let job = job_id(&store).await;
        let req = edition_req(&cache, job.clone(), "B00SOME", "user-1");
        let result = acquire_book(&store, &destinations, req, &source)
            .await
            .expect("the first stored copy is enough");
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        assert!(
            tokio::fs::try_exists(tmp.path().join("local").join(&result.storage_key))
                .await
                .unwrap()
        );
        assert_eq!(
            copy_states(&store, &uuid).await,
            vec![
                ("local".to_owned(), CopyState::Stored, 0),
                ("second".to_owned(), CopyState::Pending, 1),
            ]
        );

        // Once the destination is back, the next acquire copies the title
        // there from the stored copy, though the title is acquired already.
        std::fs::remove_file(&second_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        let req = edition_req(&cache, job.clone(), "B00SOME", "user-1");
        let again = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(again.matched_existing);
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "no second fetch");
        let Some(CopyResult::Stored { key }) = again
            .copies
            .iter()
            .find(|copy| copy.destination.as_str() == "second")
            .map(|copy| copy.result.clone())
        else {
            panic!("{again:?}");
        };
        assert_eq!(
            std::fs::read(second_root.join(&key)).unwrap(),
            std::fs::read(tmp.path().join("local").join(&result.storage_key)).unwrap()
        );
        assert_eq!(
            copy_states(&store, &uuid).await,
            vec![
                ("local".to_owned(), CopyState::Stored, 0),
                ("second".to_owned(), CopyState::Stored, 0),
            ]
        );

        // With every copy stored, a third acquire fetches and writes nothing.
        let req = edition_req(&cache, job, "B00SOME", "user-1");
        let puts_before = second_puts.load(Ordering::SeqCst);
        assert!(
            acquire_book(&store, &destinations, req, &source)
                .await
                .unwrap()
                .matched_existing
        );
        assert_eq!(second_puts.load(Ordering::SeqCst), puts_before);
    }

    /// A copy that failed for good waits for a forced acquire: an acquire
    /// that fills another destination's missing copy leaves it alone.
    #[tokio::test]
    async fn a_failed_copy_is_left_alone_while_another_destination_is_filled() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00SOME", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let failed_puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let local_only = title_named_destinations(&tmp.path().join("local"), Arc::default());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job.clone(), "B00SOME", "user-1");
        let first = acquire_book(&store, &local_only, req, &source)
            .await
            .unwrap();
        let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
        let now = chrono::Utc::now();
        for _ in 0..bookclerk_library::MAX_COPY_ATTEMPTS {
            store
                .set_copy_pending(
                    &edition,
                    "broken",
                    &bookclerk_library::CopyLabel::default(),
                    "offline",
                    now,
                )
                .await
                .unwrap();
        }

        let mut destinations = title_named_destinations(&tmp.path().join("local"), Arc::default());
        for (id, puts) in [("broken", failed_puts.clone()), ("fresh", Arc::default())] {
            let mut extra = title_named_destinations(&tmp.path().join(id), puts)
                .items
                .remove(0);
            extra.id = DestinationId::new(id).unwrap();
            destinations.items.push(extra);
        }
        destinations.multi_destination = MultiDestinationMode::SyncMissing;
        let req = edition_req(&cache, job, "B00SOME", "user-1");
        let again = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(again.matched_existing);
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "no second fetch");
        assert_eq!(failed_puts.load(Ordering::SeqCst), 0, "nothing written");
        let Some(CopyResult::Stored { key }) = again
            .copies
            .iter()
            .find(|copy| copy.destination.as_str() == "fresh")
            .map(|copy| copy.result.clone())
        else {
            panic!("{again:?}");
        };
        assert_eq!(
            std::fs::read(tmp.path().join("fresh").join(&key)).unwrap(),
            std::fs::read(tmp.path().join("local").join(&first.storage_key)).unwrap()
        );
        assert_eq!(
            copy_states(&store, &uuid).await,
            vec![
                (
                    "broken".to_owned(),
                    CopyState::Failed,
                    bookclerk_library::MAX_COPY_ATTEMPTS
                ),
                ("fresh".to_owned(), CopyState::Stored, 0),
                ("local".to_owned(), CopyState::Stored, 0),
            ]
        );
    }

    /// A refetch that only fills a missing destination and fails there
    /// leaves the title acquired and counts an attempt on that copy.
    #[tokio::test]
    async fn a_failed_refetch_into_a_missing_destination_counts_an_attempt() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00SOME", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let local_only = title_named_destinations(&tmp.path().join("local"), Arc::default());
        let job = job_id(&store).await;
        let req = edition_req(&cache, job.clone(), "B00SOME", "user-1");
        let first = acquire_book(&store, &local_only, req, &source)
            .await
            .unwrap();

        let mut destinations = title_named_destinations(&tmp.path().join("local"), Arc::default());
        let broken_root = tmp.path().join("broken");
        let mut broken = title_named_destinations(&broken_root, Arc::default())
            .items
            .remove(0);
        broken.id = DestinationId::new("broken").unwrap();
        destinations.items.push(broken);
        destinations.multi_destination = MultiDestinationMode::RefetchMissing;
        std::fs::remove_dir_all(&broken_root).unwrap();
        std::fs::write(&broken_root, b"not a folder").unwrap();

        let req = edition_req(&cache, job, "B00SOME", "user-1");
        let again = acquire_book(&store, &destinations, req, &source)
            .await
            .expect("the stored copy keeps the title acquired");
        assert!(again.matched_existing);
        assert_eq!(again.storage_key, first.storage_key);
        assert_eq!(
            fetches.load(Ordering::SeqCst),
            2,
            "refetched for the missing copy"
        );
        assert_eq!(
            copy_states(&store, &uuid).await,
            vec![
                ("broken".to_owned(), CopyState::Pending, 1),
                ("local".to_owned(), CopyState::Stored, 0),
            ]
        );
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.status, AcquireStatus::Acquired);
        assert_eq!(again.store_fetches, 1, "the failed refetch asked the store");
    }

    /// A refetch into a missing destination that the store refuses for
    /// downloading too much hands the refusal to the job, so the account
    /// pauses, and the title stays acquired at the copy it has.
    #[tokio::test]
    async fn a_throttled_refetch_into_a_missing_destination_reaches_the_job() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00SOME", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let source = ThrottlesAfterFirst(CountingSource {
            fetches: Arc::default(),
            companion_pdf: None,
        });
        let local_only = title_named_destinations(&tmp.path().join("local"), Arc::default());
        let job = job_id(&store).await;
        let req = edition_req(&cache, job.clone(), "B00SOME", "user-1");
        acquire_book(&store, &local_only, req, &source)
            .await
            .unwrap();

        let mut destinations = title_named_destinations(&tmp.path().join("local"), Arc::default());
        let mut second = title_named_destinations(&tmp.path().join("second"), Arc::default())
            .items
            .remove(0);
        second.id = DestinationId::new("second").unwrap();
        destinations.items.push(second);
        destinations.multi_destination = MultiDestinationMode::RefetchMissing;

        let req = edition_req(&cache, job, "B00SOME", "user-1");
        let err = acquire_book(&store, &destinations, req, &source)
            .await
            .expect_err("the throttled refetch is the job's to act on");
        assert!(
            matches!(
                err,
                AcquireError::Source(bookclerk_source::SourceError::RateLimited(_))
            ),
            "unexpected error: {err}"
        );
        let book = store
            .acquire_title_of_holding(&uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(book.status, AcquireStatus::Acquired);
    }

    #[tokio::test]
    async fn an_acquire_fails_when_no_destination_stores_the_title() {
        let store = test_store().await;
        let uuid = edition_book(&store, "B00SOME", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let root = tmp.path().join("local");
        let destinations = title_named_destinations(&root, Arc::default());
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::write(&root, b"not a folder").unwrap();
        let source = CountingSource {
            fetches: Arc::default(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00SOME", "user-1");
        assert!(acquire_book(&store, &destinations, req, &source)
            .await
            .is_err());
        assert!(copy_states(&store, &uuid).await.is_empty());
    }

    #[tokio::test]
    async fn a_book_of_an_acquired_edition_shares_its_files_without_a_fetch() {
        let store = test_store().await;
        // One edition bought on two accounts.
        let first_uuid = edition_book(&store, "B00SAME", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00SAME", "user-2", "Twin", None).await;
        let edition = store.edition_of_holding(&first_uuid).await.unwrap();
        assert!(edition.is_some());
        assert_eq!(
            store.edition_of_holding(&second_uuid).await.unwrap(),
            edition
        );
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;

        let req = edition_req(&cache, job.clone(), "B00SAME", "user-1");
        let first = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(!first.matched_existing);
        let req = edition_req(&cache, job.clone(), "B00SAME", "user-2");
        let second = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(second.matched_existing);
        assert_eq!(second.storage_key, first.storage_key);
        assert_eq!(
            fetches.load(Ordering::SeqCst),
            1,
            "the edition is fetched once"
        );
        assert_eq!(puts.load(Ordering::SeqCst), 1);
        let shared = store
            .acquire_title_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(shared.status, AcquireStatus::Acquired);
        assert_eq!(
            shared.storage_key.as_deref(),
            Some(first.storage_key.as_str())
        );
        // The edition records the copy once, under the title that fetched it.
        let edition = edition.unwrap();
        // And what the store fetch cut from the store's timeline.
        assert_eq!(
            store.copy_cut(&edition, "local", None).await.unwrap(),
            Some(bookclerk_library::CopyTimelineCut {
                lead_in_ms: 4_025,
                tail_ms: 5_000,
            })
        );
        let acquired = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(acquired.status, AcquireStatus::Acquired);
        assert_eq!(
            acquired.storage_key.as_deref(),
            Some(first.storage_key.as_str())
        );
        assert_eq!(
            Some(acquired.holding_id.clone()),
            store
                .acquire_title_of_holding(&first_uuid)
                .await
                .unwrap()
                .map(|t| t.holding_id)
        );
        // A sibling title's failure leaves the edition acquired; the title
        // that fetched it can demote it.
        store
            .set_acquire_status(
                &second_uuid,
                "user-2",
                AcquireStatus::Error,
                None,
                Some("x"),
            )
            .await
            .unwrap();
        let kept = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(kept, acquired);
        store
            .set_acquire_status(
                &first_uuid,
                "user-1",
                AcquireStatus::NotAcquired,
                None,
                None,
            )
            .await
            .unwrap();
        let demoted = store.edition_acquisition(&edition).await.unwrap().unwrap();
        assert_eq!(demoted.status, AcquireStatus::NotAcquired);
        assert_eq!(demoted.storage_key, None);
    }

    #[tokio::test]
    async fn another_edition_of_a_title_gets_its_own_folder() {
        let store = test_store().await;
        // Two editions (two products) of one title.
        let first_uuid = edition_book(&store, "B00ONE", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00TWO", "user-1", "Twin", Some("Ada")).await;
        assert_ne!(
            store.edition_of_holding(&first_uuid).await.unwrap(),
            store.edition_of_holding(&second_uuid).await.unwrap()
        );
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        let source = CountingSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        for (product, uuid) in [("B00ONE", &first_uuid), ("B00TWO", &second_uuid)] {
            let req = edition_req(&cache, job.clone(), product, "user-1");
            let acquired = acquire_book(&store, &destinations, req, &source)
                .await
                .unwrap();
            assert!(!acquired.matched_existing, "{product}");
            let short = short_id(&store, uuid).await;
            assert!(
                acquired
                    .storage_key
                    .starts_with(&format!("Twin [{short}]/Twin")),
                "{}",
                acquired.storage_key
            );
            let owner = store.file_owner_of_holding(uuid).await.unwrap().unwrap();
            let recorded = store
                .edition_file("local", &acquired.storage_key)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(recorded.owner, owner, "{product}");
            assert_eq!(recorded.role, bookclerk_library::FileRole::Audio);
        }
        assert_eq!(
            puts.load(Ordering::SeqCst),
            2,
            "no edition overwrote another"
        );
    }

    #[test]
    fn a_copy_the_worker_cannot_open_is_used_only_as_delivered() {
        let tmp = tempfile::tempdir().unwrap();
        let mut req = dummy_req(tmp.path(), None, None);
        req.options.format = bookclerk_config::OutputFormat::EnrichedM4b;
        let probe = |content_type: &str| FileProbe {
            content_type: content_type.into(),
            bitrate_kbps: Some(128),
            lossless: false,
            source_store: None,
        };
        assert!(output_can_use(&req, &probe("audio/ogg")));
        assert!(output_can_use(&req, &probe("audio/x-matroska")));
        assert!(!output_can_use(&req, &probe("video/quicktime")));
        req.options.format = bookclerk_config::OutputFormat::None;
        assert!(output_can_use(&req, &probe("video/quicktime")));
    }

    #[tokio::test]
    async fn two_parts_with_one_title_get_two_names() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let mut req = dummy_req(tmp.path(), None, None);
        req.call_number = Some("hd4j63pc".into());
        let part = |n: &str| PreparedAudioFile {
            path: tmp.path().join(n),
            title: "Introduction".into(),
            ext: "mp3".into(),
        };
        let contexts = naming_contexts(&store, &req).await;
        let first = planned_plain_part_storage_key(&req, &contexts, 0, &part("a.mp3")).await;
        let second = planned_plain_part_storage_key(&req, &contexts, 1, &part("b.mp3")).await;
        assert_ne!(first, second, "parts with one title share {first}");
        assert!(first.contains("hd4j63pc-p001"), "{first}");
        assert!(second.contains("hd4j63pc-p002"), "{second}");
    }

    #[tokio::test]
    async fn another_editions_file_at_the_planned_name_is_not_adopted() {
        let store = test_store().await;
        edition_book(&store, "B00ONE", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00TWO", "user-1", "Twin", Some("Ada")).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        // Two editions whose short ids collide plan one name.
        let mut first = edition_req(&cache, job.clone(), "B00ONE", "user-1");
        first.call_number = Some("samesame".into());
        acquire_book(&store, &destinations, first, &source)
            .await
            .unwrap();
        let mut second = edition_req(&cache, job, "B00TWO", "user-1");
        second.call_number = Some("samesame".into());
        let refused = acquire_book(&store, &destinations, second, &source).await;
        assert!(
            refused.is_err(),
            "the second edition adopted the first's file"
        );
        let book = store
            .acquire_title_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(book.status, AcquireStatus::Acquired);
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_padded_product_id_still_finds_its_edition() {
        let store = test_store().await;
        let uuid = edition_book(&store, " B00PAD ", "user-1", "Padded", None).await;
        assert!(
            store.file_owner_of_holding(&uuid).await.unwrap().is_some(),
            "the title row's raw product id finds the trimmed listing"
        );
        let edition = store.edition_of_holding(&uuid).await.unwrap().unwrap();
        assert!(
            store
                .held_titles_of_edition(&edition)
                .await
                .unwrap()
                .iter()
                .any(|title| title.holding_id == uuid),
            "the edition finds the padded row back"
        );
    }

    #[tokio::test]
    async fn a_book_without_an_edition_acquires_nothing() {
        let store = test_store().await;
        // A title over the resolver's 4 KiB text limit is refused, so no
        // edition (and no holding) exists for it.
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let long_title = "T".repeat(8 * 1024);
        let book = bookclerk_library::NewBook::minimal("B00LONG", "user-1", "us", &long_title);
        assert!(store.upsert_book(&book).await.is_err());
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00LONG", "user-1");
        let refused = acquire_book(&store, &destinations, req, &source).await;
        assert!(refused.is_err(), "an unresolved title must not acquire");
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        assert_eq!(puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn templates_without_the_call_number_acquire_nothing() {
        let store = test_store().await;
        edition_book(&store, "B00ONE", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = counting_destinations(&tmp.path().join("dest"), puts.clone());
        destinations.items[0].options.folder_template = Some("<title>".into());
        destinations.items[0].options.file_template = Some("<title>".into());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00ONE", "user-1");
        let err = acquire_book(&store, &destinations, req.clone(), &source)
            .await
            .expect_err("a template that can share a path is refused");
        assert!(err.to_string().contains("<call number>"), "{err}");
        assert!(err.to_string().contains("local"), "{err}");
        // The companion PDF alone is refused the same way.
        let err = acquire_pdf_only(&store, &destinations, &req, &source)
            .await
            .expect_err("a PDF-only acquire with such a template is refused");
        assert!(err.to_string().contains("<call number>"), "{err}");
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        assert_eq!(puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_name_another_edition_holds_is_never_overwritten() {
        let store = test_store().await;
        edition_book(&store, "B00ONE", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00TWO", "user-1", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&tmp.path().join("dest"), puts.clone());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        // Another edition's file at the first edition's planned name (two
        // edition ids that share their short id).
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00ONE", "user-1");
        let mut planned_req = req.clone();
        planned_req.options = destinations.primary_destination().options.clone();
        let planned = planned_storage_key(&store, &planned_req).await;
        let other = store
            .file_owner_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        assert!(store
            .record_edition_file(
                "local",
                &planned,
                &other,
                bookclerk_library::FileRole::Audio,
            )
            .await
            .unwrap());
        let err = acquire_book(&store, &destinations, req, &source)
            .await
            .expect_err("another edition's name is refused");
        assert!(err.to_string().contains("another edition"), "{err}");
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        assert_eq!(puts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_sibling_whose_file_is_gone_is_fetched_again() {
        let store = test_store().await;
        edition_book(&store, "B00SAME", "user-1", "Twin", None).await;
        edition_book(&store, "B00SAME", "user-2", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let dest = tmp.path().join("dest");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&dest, puts.clone());
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job.clone(), "B00SAME", "user-1");
        let first = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        tokio::fs::remove_file(dest.join(&first.storage_key))
            .await
            .unwrap();
        let req = edition_req(&cache, job, "B00SAME", "user-2");
        let second = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(!second.matched_existing, "a missing file is not shared");
        assert_eq!(fetches.load(Ordering::SeqCst), 2);
        assert!(dest.join(&second.storage_key).exists());
    }

    #[tokio::test]
    async fn a_sibling_missing_a_part_is_not_shared() {
        let store = test_store().await;
        let first_uuid = edition_book(&store, "B00SAME", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00SAME", "user-2", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let dest = tmp.path().join("dest");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&dest, puts);
        let source = CountingSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00SAME", "user-1");
        let first = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        let backends: Vec<(&str, &dyn StorageBackend)> = destinations
            .items
            .iter()
            .map(|item| (item.id.as_str(), item.backend.as_ref()))
            .collect();
        let second = store
            .acquire_title_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        // The edition also recorded a part file, since removed.
        let owner = store
            .file_owner_of_holding(&first_uuid)
            .await
            .unwrap()
            .unwrap();
        let folder = first.storage_key.rsplit_once('/').unwrap().0;
        assert!(store
            .record_edition_file(
                "local",
                &format!("{folder}/Twin — Part 2.m4b"),
                &owner,
                bookclerk_library::FileRole::Part,
            )
            .await
            .unwrap());
        assert_eq!(
            share_acquired_sibling(&store, &backends, &second)
                .await
                .unwrap(),
            None,
            "a copy missing a part is not shared"
        );
    }

    #[tokio::test]
    async fn a_sibling_named_differently_per_destination_is_shared() {
        let store = test_store().await;
        edition_book(&store, "B00SAME", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00SAME", "user-2", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let local = tmp.path().join("local");
        let archive = tmp.path().join("archive");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut destinations = title_named_destinations(&local, puts.clone());
        let mut second_destination = title_named_destinations(&archive, puts).items.remove(0);
        second_destination.id = DestinationId::new("s3").unwrap();
        second_destination.options.folder_template = Some("Archive/<title> [<call number>]".into());
        destinations.items.push(second_destination);
        let source = CountingSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00SAME", "user-1");
        let first = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        assert!(
            !archive.join(&first.storage_key).exists(),
            "the archive names the file differently"
        );
        let backends: Vec<(&str, &dyn StorageBackend)> = destinations
            .items
            .iter()
            .map(|item| (item.id.as_str(), item.backend.as_ref()))
            .collect();
        let second = store
            .acquire_title_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            share_acquired_sibling(&store, &backends, &second)
                .await
                .unwrap(),
            Some(first.storage_key),
            "each destination is judged by its own recorded keys"
        );
    }

    #[tokio::test]
    async fn a_sibling_pdf_that_is_gone_is_not_shared() {
        let store = test_store().await;
        let first_uuid = edition_book(&store, "B00SAME", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00SAME", "user-2", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let dest = tmp.path().join("dest");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&dest, puts);
        let source = CountingSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: None,
        };
        let job = job_id(&store).await;
        let req = edition_req(&cache, job, "B00SAME", "user-1");
        let first = acquire_book(&store, &destinations, req, &source)
            .await
            .unwrap();
        // The sibling's row says its PDF is stored, but the file is gone.
        store
            .set_pdf_status(
                &first_uuid,
                "user-1",
                AcquireStatus::Acquired,
                Some("Twin/gone.pdf"),
            )
            .await
            .unwrap();
        let backends: Vec<(&str, &dyn StorageBackend)> = destinations
            .items
            .iter()
            .map(|item| (item.id.as_str(), item.backend.as_ref()))
            .collect();
        let second = store
            .acquire_title_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            share_acquired_sibling(&store, &backends, &second)
                .await
                .unwrap(),
            Some(first.storage_key),
            "the audio is still shared"
        );
        let second = store
            .acquire_title_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.status, AcquireStatus::Acquired);
        // The PDF state is the edition's: the share leaves it as the first
        // title recorded it, rather than recording the missing file again
        // for the second.
        assert_eq!(
            second.pdf_acquired_by.as_deref(),
            Some(first_uuid.as_str()),
            "a missing PDF is not recorded as acquired by the sibling"
        );
    }

    #[tokio::test]
    async fn an_editions_stored_pdf_is_used_by_another_title() {
        let store = test_store().await;
        let first_uuid = edition_book(&store, "B00SAME", "user-1", "Twin", None).await;
        let second_uuid = edition_book(&store, "B00SAME", "user-2", "Twin", None).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let dest = tmp.path().join("dest");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = title_named_destinations(&dest, puts);
        let job = job_id(&store).await;
        let first_req = edition_req(&cache, job.clone(), "B00SAME", "user-1");
        let second_req = edition_req(&cache, job, "B00SAME", "user-2");

        // Nothing stored yet.
        assert_eq!(
            stored_edition_pdf(&store, &destinations, &second_req)
                .await
                .unwrap(),
            None
        );
        // The first title's PDF is recorded but missing: not used.
        store
            .set_pdf_status(
                &first_uuid,
                "user-1",
                AcquireStatus::Acquired,
                Some("Twin/twin.pdf"),
            )
            .await
            .unwrap();
        assert_eq!(
            stored_edition_pdf(&store, &destinations, &second_req)
                .await
                .unwrap(),
            None
        );
        // Its own title uses it without a probe; another title once it is
        // on the primary destination, and records it.
        assert_eq!(
            stored_edition_pdf(&store, &destinations, &first_req)
                .await
                .unwrap()
                .as_deref(),
            Some("Twin/twin.pdf")
        );
        destinations
            .primary_destination()
            .backend
            .put(
                "Twin/twin.pdf",
                bytes::Bytes::from_static(b"%PDF-1.4"),
                ObjectMeta::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            stored_edition_pdf(&store, &destinations, &second_req)
                .await
                .unwrap()
                .as_deref(),
            Some("Twin/twin.pdf")
        );
        let second = store
            .acquire_title_of_holding(&second_uuid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.pdf_status, AcquireStatus::Acquired);
        assert_eq!(second.pdf_storage_key.as_deref(), Some("Twin/twin.pdf"));
    }

    #[tokio::test]
    async fn oversized_companion_pdf_soft_fails_and_retries_on_existing_audio() {
        let store = test_store().await;
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let book = store
            .upsert_book(&bookclerk_library::NewBook::minimal(
                "B00PDFQ",
                "user-1",
                "us",
                "Pdf Quota",
            ))
            .await
            .unwrap();
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let dest_root = tmp.path().join("dest");
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let mut req = dummy_req(&cache, Some(id), Some(16));
        req.asin = "B00PDFQ".into();
        req.holding_id = Some(holding_of(&store, &book.holding_id).await);
        req.title = "Pdf Quota".into();
        let destinations = counting_destinations_with(&dest_root, puts.clone(), true);
        let source = CountingSource {
            fetches: fetches.clone(),
            companion_pdf: Some(StorePdf::Fails(FetchedPdf::Failed("too large".into()))),
        };
        let first = acquire_book(&store, &destinations, req.clone(), &source)
            .await
            .expect("audio acquire must succeed when companion PDF exceeds quota");
        assert!(!first.matched_existing);
        assert_eq!(puts.load(Ordering::SeqCst), 1);
        let after_first = store
            .held_title("B00PDFQ", "user-1")
            .await
            .unwrap()
            .expect("book after first acquire");
        assert_eq!(after_first.status, AcquireStatus::Acquired);
        assert_eq!(after_first.pdf_status, AcquireStatus::Error);

        let second = acquire_book(&store, &destinations, req, &source)
            .await
            .expect("retry must keep acquired audio and resume the companion PDF");
        assert!(second.matched_existing);
        assert_eq!(
            second.store_fetches, 1,
            "the resumed PDF went to the store, so it counts toward the pace"
        );
        assert_eq!(puts.load(Ordering::SeqCst), 1);
        assert_eq!(fetches.load(Ordering::SeqCst), 2);
        let after_retry = store
            .held_title("B00PDFQ", "user-1")
            .await
            .unwrap()
            .expect("book after retry");
        assert_eq!(after_retry.status, AcquireStatus::Acquired);
        assert_eq!(after_retry.pdf_status, AcquireStatus::Error);
    }

    /// A store that answers its first fetch as [`CountingSource`] does
    /// and asks the account to slow down on every later one.
    struct ThrottlesAfterFirst(CountingSource);

    #[async_trait::async_trait]
    impl ContentSource for ThrottlesAfterFirst {
        fn id(&self) -> &str {
            self.0.id()
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            self.0.portal_auth_mode()
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            self.0.portal_brand()
        }

        async fn login(
            &self,
            scope: &bookclerk_library::SourceScope,
            opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            self.0.login(scope, opts).await
        }

        async fn list_accounts(
            &self,
            scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            self.0.list_accounts(scope).await
        }

        async fn scan(
            &self,
            scope: &bookclerk_library::SourceScope,
            opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            self.0.scan(scope, opts).await
        }

        async fn fetch_title(
            &self,
            scope: &bookclerk_library::SourceScope,
            account_id: &str,
            title_id: &str,
            opts: &FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            if self.0.fetches.load(Ordering::SeqCst) > 0 {
                return Err(bookclerk_source::SourceError::RateLimited(None));
            }
            self.0.fetch_title(scope, account_id, title_id, opts).await
        }
    }

    /// [`CountingSource`] whose title's listing is linked to another edition
    /// while it is fetched.
    struct RelinksWhileFetching {
        store: CountingSource,
        library: LibraryStore,
        listing: String,
        edition: String,
    }

    #[async_trait::async_trait]
    impl ContentSource for RelinksWhileFetching {
        fn id(&self) -> &str {
            self.store.id()
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            self.store.portal_auth_mode()
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            self.store.portal_brand()
        }

        async fn login(
            &self,
            scope: &bookclerk_library::SourceScope,
            opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            self.store.login(scope, opts).await
        }

        async fn list_accounts(
            &self,
            scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            self.store.list_accounts(scope).await
        }

        async fn scan(
            &self,
            scope: &bookclerk_library::SourceScope,
            opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            self.store.scan(scope, opts).await
        }

        async fn fetch_title(
            &self,
            scope: &bookclerk_library::SourceScope,
            account_id: &str,
            title_id: &str,
            opts: &FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            self.library
                .pin_listing(&self.listing, &self.edition, None)
                .await
                .expect("relink");
            self.store
                .fetch_title(scope, account_id, title_id, opts)
                .await
        }
    }

    /// The files of a title whose listing was linked to another edition
    /// while it was fetched mark neither edition acquired (#1644), and a
    /// caller that read the title before the relink is refused before
    /// anything is fetched.
    #[tokio::test]
    async fn an_acquire_of_a_relinked_title_marks_neither_edition() {
        let store = test_store().await;
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let mut titles = Vec::new();
        for (asin, name) in [("B00LEFT", "Left"), ("B00RIGHT", "Right")] {
            let book = store
                .upsert_book(&bookclerk_library::NewBook::minimal(
                    asin, "user-1", "us", name,
                ))
                .await
                .unwrap();
            titles.push(
                store
                    .title_of_holding(&book.holding_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        let (left, right) = (&titles[0], &titles[1]);
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = counting_destinations_with(
            &tmp.path().join("dest"),
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            true,
        );
        let source = RelinksWhileFetching {
            store: CountingSource {
                fetches: fetches.clone(),
                companion_pdf: None,
            },
            library: store.clone(),
            listing: left.listing_id.clone(),
            edition: right.edition_id.clone(),
        };
        let mut req = dummy_req(&cache, None, None);
        req.asin = "B00LEFT".into();
        req.holding_id = Some(left.holding_id.clone());
        req.title = "Left".into();
        let relinked = |err: &AcquireError| {
            matches!(
                err,
                AcquireError::Library(bookclerk_library::LibraryError::Conflict(_))
            )
        };
        let err = acquire_book(&store, &destinations, req.clone(), &source)
            .await
            .expect_err("the title sells another edition now");
        assert!(relinked(&err), "unexpected error: {err}");
        for title in [left, right] {
            let status = store
                .edition_acquisition(&title.edition_id)
                .await
                .unwrap()
                .map_or(AcquireStatus::NotAcquired, |row| row.status);
            assert_eq!(status, AcquireStatus::NotAcquired, "{}", title.title);
        }

        req.edition = Some(left.edition_id.clone());
        let err = acquire_book(&store, &destinations, req, &source)
            .await
            .expect_err("the caller read the title before the relink");
        assert!(relinked(&err), "unexpected error: {err}");
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
    }

    /// A store that refuses the resumed companion PDF for downloading too
    /// much hands that refusal to the job, so the account pauses, while
    /// the acquired audio stays acquired.
    #[tokio::test]
    async fn a_throttled_companion_pdf_resume_reaches_the_job() {
        let store = test_store().await;
        store
            .upsert_account("audible", "user-1", "us", None, true, "audible")
            .await
            .unwrap();
        let book = store
            .upsert_book(&bookclerk_library::NewBook::minimal(
                "B00PDFT",
                "user-1",
                "us",
                "Pdf Throttle",
            ))
            .await
            .unwrap();
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let dest_root = tmp.path().join("dest");
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fetches = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let mut req = dummy_req(&cache, Some(id), Some(16));
        req.asin = "B00PDFT".into();
        req.holding_id = Some(holding_of(&store, &book.holding_id).await);
        req.title = "Pdf Throttle".into();
        let destinations = counting_destinations_with(&dest_root, puts.clone(), true);
        let source = ThrottlesAfterFirst(CountingSource {
            fetches: fetches.clone(),
            companion_pdf: Some(StorePdf::Fails(FetchedPdf::Failed("too large".into()))),
        });
        acquire_book(&store, &destinations, req.clone(), &source)
            .await
            .expect("audio acquire succeeds when the companion PDF is too large");

        let err = acquire_book(&store, &destinations, req, &source)
            .await
            .expect_err("the throttled PDF resume is the job's to act on");
        assert!(
            matches!(
                err,
                AcquireError::Source(bookclerk_source::SourceError::RateLimited(_))
            ),
            "unexpected error: {err}"
        );
        let after = store
            .held_title("B00PDFT", "user-1")
            .await
            .unwrap()
            .expect("book after retry");
        assert_eq!(after.status, AcquireStatus::Acquired);
        assert_eq!(after.pdf_status, AcquireStatus::Error);
        assert_eq!(puts.load(Ordering::SeqCst), 1);
    }

    /// A store that sends the audio but throttles the companion PDF keeps
    /// the title acquired and still pauses the account.
    #[tokio::test]
    async fn a_throttled_companion_pdf_beside_new_audio_pauses_the_account() {
        let store = test_store().await;
        // The book's account, and the same one as the fake store names it.
        for key in ["audible", "crash-src"] {
            store
                .upsert_account(key, "user-1", "us", None, true, key)
                .await
                .unwrap();
        }
        let book = store
            .upsert_book(&bookclerk_library::NewBook::minimal(
                "B00PDFP",
                "user-1",
                "us",
                "Pdf Pause",
            ))
            .await
            .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let mut req = dummy_req(&cache, None, None);
        req.asin = "B00PDFP".into();
        req.holding_id = Some(holding_of(&store, &book.holding_id).await);
        req.title = "Pdf Pause".into();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let destinations = counting_destinations_with(&tmp.path().join("dest"), puts, true);
        let wait = Duration::from_secs(1_800);
        let source = CountingSource {
            fetches: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            companion_pdf: Some(StorePdf::Fails(FetchedPdf::RateLimited(Some(wait)))),
        };
        let before = chrono::Utc::now();
        let slow_down = req.slow_down.clone();
        assert!(!slow_down.is_raised());
        acquire_book(&store, &destinations, req, &source)
            .await
            .expect("the audio is kept");
        assert!(slow_down.is_raised(), "the run ends there");
        let after = store
            .held_title("B00PDFP", "user-1")
            .await
            .unwrap()
            .expect("the book");
        assert_eq!(after.status, AcquireStatus::Acquired);
        assert_eq!(after.pdf_status, AcquireStatus::Error);
        let until = store
            .account_pace_state(source.plugin_key(), "user-1", before)
            .await
            .unwrap()
            .cooldown_until
            .expect("the account pauses");
        let paused = (until - before).num_seconds();
        assert!((1_790..=1_900).contains(&paused), "{paused}");
    }

    #[tokio::test]
    async fn acquire_pdf_only_unregisters_scratch_after_fetch_quota_failure() {
        let store = test_store().await;
        let id = job_id(&store).await;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let dest_root = tmp.path().join("dest");
        tokio::fs::create_dir_all(&cache).await.unwrap();
        let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut req = dummy_req(&cache, Some(id.clone()), Some(20));
        req.options.download_pdf = true;
        let destinations = counting_destinations(&dest_root, puts);
        let err = acquire_pdf_only(
            &store,
            &destinations,
            &req,
            &QuotaBurstSource {
                chunk: 16,
                chunks: 4,
            },
        )
        .await
        .expect_err("PDF-only fetch must fail when scratch quota is exceeded");
        assert!(err.to_string().contains("quota"), "unexpected error: {err}");
        assert!(
            store.list_job_temp_paths(&id).await.unwrap().is_empty(),
            "failed PDF job must unregister acquire-pdf scratch"
        );
        assert!(!cache.join("acquire-pdf").join("B00TEST").exists());
    }

    /// A request for `title` by "Ann Author" whose destination names
    /// files with `folder`, `<title> [<asin>]` and a chapter template
    /// carrying the title, number and chapter title.
    fn upload_naming_req(cache: &Path, asin: &str, title: &str, folder: &str) -> AcquireRequest {
        let mut req = dummy_req(cache, None, None);
        req.asin = asin.into();
        req.title = title.into();
        req.authors = Some("Ann Author".into());
        req.options.folder_template = Some(folder.into());
        req.options.file_template = Some("<title> [<asin>]".into());
        req.options.chapter_file_template = Some("<title> - <ch#> - <chapter title>".into());
        req
    }

    /// Destination double that stores each `:` of a host key as `_`, like
    /// a store whose keys cannot hold colons.
    #[derive(Clone)]
    struct ColonlessBackend {
        /// Backend the double stores into.
        inner: bookclerk_storage::LocalFsBackend,
    }

    #[async_trait::async_trait]
    impl StorageBackend for ColonlessBackend {
        fn name(&self) -> &'static str {
            "colonless"
        }

        fn clone_box(&self) -> Box<dyn StorageBackend> {
            Box::new(self.clone())
        }

        async fn put(
            &self,
            key: &str,
            data: bytes::Bytes,
            meta: ObjectMeta,
        ) -> bookclerk_storage::Result<()> {
            self.inner.put(key, data, meta).await
        }

        async fn put_file(
            &self,
            key: &str,
            path: &Path,
            meta: ObjectMeta,
        ) -> bookclerk_storage::Result<()> {
            self.inner.put_file(key, path, meta).await
        }

        async fn get(&self, key: &str) -> bookclerk_storage::Result<bytes::Bytes> {
            self.inner.get(key).await
        }

        async fn exists(&self, key: &str) -> bookclerk_storage::Result<bool> {
            self.inner.exists(key).await
        }

        async fn list(
            &self,
            prefix: &str,
        ) -> bookclerk_storage::Result<Vec<bookclerk_storage::ObjectInfo>> {
            self.inner.list(prefix).await
        }

        async fn probe(
            &self,
            key: &str,
        ) -> bookclerk_storage::Result<bookclerk_storage::ObjectProbe> {
            self.inner.probe(key).await
        }

        async fn copy(&self, from: &str, to: &str) -> bookclerk_storage::Result<()> {
            self.inner.copy(from, to).await
        }

        async fn delete(&self, key: &str) -> bookclerk_storage::Result<()> {
            self.inner.delete(key).await
        }

        async fn list_page(
            &self,
            prefix: &str,
            cursor: Option<&str>,
            limit: u32,
        ) -> bookclerk_storage::Result<bookclerk_storage::ListPage> {
            self.inner.list_page(prefix, cursor, limit).await
        }

        async fn get_stream(
            &self,
            key: &str,
            range: Option<bookclerk_storage::ByteRange>,
        ) -> bookclerk_storage::Result<(
            bookclerk_storage::ObjectProbe,
            std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
        )> {
            self.inner.get_stream(key, range).await
        }

        async fn put_stream(
            &self,
            key: &str,
            body: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
            meta: ObjectMeta,
        ) -> bookclerk_storage::Result<bookclerk_storage::PutStreamResult> {
            self.inner.put_stream(key, body, meta).await
        }

        async fn translate_keys(
            &self,
            keys: &[bookclerk_storage::key_syntax::HostKey],
        ) -> bookclerk_storage::Result<Vec<String>> {
            Ok(keys
                .iter()
                .map(|key| key.as_str().replace(':', "_"))
                .collect())
        }
    }

    /// Planned keys are in the keys the destination
    /// stores: the template renders a host key and the destination
    /// translates it.
    #[tokio::test]
    async fn planned_names_are_the_keys_the_destination_stores() {
        let store = test_store().await;
        let tmp = tempfile::tempdir().unwrap();
        let mut req = upload_naming_req(tmp.path(), "B00ONE", "Dune: Messiah", "<first author>");
        let host_key = planned_storage_key_for(&store, &req, "m4b").await;
        assert_eq!(host_key, "Ann Author/Dune: Messiah [B00ONE].m4b");
        req.destination_keys = crate::keys::DestinationKeys::of(&ColonlessBackend {
            inner: bookclerk_storage::LocalFsBackend::new(tmp.path().to_path_buf()).unwrap(),
        });
        assert_eq!(
            planned_storage_key_for(&store, &req, "m4b").await,
            "Ann Author/Dune_ Messiah [B00ONE].m4b"
        );
    }
}
