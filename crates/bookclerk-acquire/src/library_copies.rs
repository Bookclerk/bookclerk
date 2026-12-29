//! Taking the copy a library already holds instead of fetching from the
//! store.
//!
//! An install that joined a library (a branch through its link, a clerk
//! through its library card) acquires its person's books into its own
//! storage. When the library already acquired the same edition from the
//! same store, the install takes the library's files and runs them through
//! its own acquire pipeline, so the copy is converted, named, tagged and
//! recorded here exactly as a store download would be.
//!
//! A copy the library acquired from another store is not taken on sight:
//! the install downloads its own first, and the pipeline keeps the better
//! of the two by probe, once.
//!
//! The acquire asks through [`LibraryCopies`], which each kind of install
//! implements over its own connection to the library. This module decides
//! which of the copy's files are taken ([`plan_files`]), downloads them
//! into the acquire's scratch directory and reads the audio's chapters in
//! the confined media worker ([`fetch_library_copy`]), giving the pipeline
//! the same [`PlainFetch`] a store fetch gives.
//!
//! The whole edition is taken: its audio as one file or as parts in the
//! playing order the library states ([`LibraryCopyFile::track`]), its
//! cover, the companion PDF when this install keeps one, and the store's
//! catalog record (`.metadata.json`) when this install keeps those. The
//! store's clips and bookmarks are never taken: they belong to the store
//! account that downloaded them. Other sidecars are written again by this
//! install's own pipeline from its own options.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bookclerk_library::{CopySupplier, CopyTimelineCut, FileOrigin, FileRole};
use bookclerk_media::{FileRange, MediaPool};
use bookclerk_source::{PlainAudioPart, PlainFetch};

use crate::scratch::ScratchLease;

/// Why a library's copy could not be asked for, downloaded or used. The
/// acquire logs it and fetches from the store instead.
pub type LibraryCopyError = Box<dyn std::error::Error + Send + Sync>;

/// The title an acquire wants, as its store lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LibraryCopyListing<'a> {
    /// Store id as this install's books name it (the store's alias, such
    /// as `audible`).
    pub store: &'a str,
    /// Key of the plugin the title belongs to on this install.
    pub plugin_key: &'a str,
    /// Store account on this install that owns the title.
    pub account_id: &'a str,
    /// Lowercase marketplace; empty for a store without marketplaces.
    pub marketplace: &'a str,
    /// The store's product id.
    pub product_id: &'a str,
    /// The languages this install keeps, best first (`output.languages`);
    /// empty keeps every language. A library that wrote its copy once per
    /// language offers the first of them it holds.
    pub languages: &'a [String],
}

/// One file of a library's copy, as the library listed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryCopyFile {
    /// The file's path below the title's folder on the library. Only its
    /// extension is read, to tell what kind of file it is; nothing is ever
    /// written to this path.
    pub name: String,
    /// What the file is.
    pub role: FileRole,
    /// Exact size in bytes.
    pub size: u64,
    /// Where the file plays in the copy, from 1, as the library numbered
    /// its primary audio and parts; `None` on every other file and on a
    /// copy of one audio file that states none.
    pub track: Option<u32>,
}

/// A copy of one edition a library offered this install.
#[async_trait::async_trait]
pub trait LibraryCopy: Send + Sync {
    /// The store the library downloaded the copy from, when it knows.
    fn source_store(&self) -> Option<&str>;

    /// What the library's probe found in the copy's primary audio: its
    /// media type, average bitrate and whether it is lossless. The acquire
    /// compares it with its own store download when the copy came from
    /// another store ([`bookclerk_library::FileProbe::is_better_than`]),
    /// and probes the copy itself before it believes the answer.
    fn probe(&self) -> bookclerk_library::FileProbe;

    /// The copy's files, the primary audio first; a file's place is its
    /// download index.
    fn files(&self) -> &[LibraryCopyFile];

    /// True when the copy is one this install already stores (another of
    /// its own destinations), not a library's: an acquire that takes it
    /// is not "from a library". `false` unless an implementation says so.
    fn stored_here(&self) -> bool {
        false
    }

    /// How much of its store's timeline the copy's audio leaves out, when
    /// that is recorded. `None` (unknown) unless an implementation says so.
    fn timeline_cut(&self) -> Option<CopyTimelineCut> {
        None
    }

    /// The branch of this library that sent the copy, or the stored copy it
    /// was made from; the acquire records it with what it stores. `None`
    /// unless an implementation says so.
    fn supplier(&self) -> Option<CopySupplier> {
        None
    }

    /// True when the copy is taken even though it lists no catalog record
    /// and an output keeps one (`save_metadata_json`): the store cannot
    /// send it, or whoever offers the copy already weighed that. `false`
    /// unless an implementation says so, which leaves such a title to its
    /// store.
    fn stands_without_record(&self) -> bool {
        false
    }

    /// The chapters the copy's store listed for its audio, as (title,
    /// start in milliseconds on the whole copy's timeline), when its holder
    /// sends them beside the files. Used only for audio that embeds no
    /// chapters of its own. None unless an implementation says so.
    fn store_chapters(&self) -> &[(String, u64)] {
        &[]
    }

    /// Downloads file `index` to `dest`, which must end up holding exactly
    /// the file's listed size. `dest` is a path nothing else writes to, so
    /// an implementation may resume what it already holds.
    ///
    /// # Errors
    ///
    /// Returns an error when the library refuses or the transfer fails.
    async fn fetch_file(&self, index: usize, dest: &Path) -> Result<(), LibraryCopyError>;

    /// Told which files (by index) the acquire is about to download, before
    /// the first: it asks for no other. A copy whose files wait in this
    /// install's scratch deletes the rest here, so they hold no room
    /// nothing accounts for. Does nothing unless an implementation says so.
    ///
    /// # Errors
    ///
    /// Returns an error when the rest cannot be let go; the acquire then
    /// does not use the copy.
    async fn only_wanted(&self, _indexes: &[usize]) -> Result<(), LibraryCopyError> {
        Ok(())
    }

    /// Called once the acquire holds the copy's files and before it stores
    /// any of them, so the implementation can record where the book comes
    /// from (a branch never shares a book back to the library it took it
    /// from). Recording first means audio a failed store step leaves on a
    /// destination is already known as the library's. It may run again for
    /// the same title, so it must be safe to repeat.
    ///
    /// # Errors
    ///
    /// Returns an error when the record cannot be written; the acquire
    /// then does not use the copy.
    async fn taken(&self) -> Result<(), LibraryCopyError>;
}

/// Where an acquire asks for the copy a library holds of a title.
#[async_trait::async_trait]
pub trait LibraryCopies: Send + Sync {
    /// The copy a library this install joined offers of `listing`; `None`
    /// when no library holds one this install's person may take, when
    /// this install does not keep copies, or when no library answers.
    ///
    /// A copy from the listing's own store ([`from_store`]) is taken
    /// instead of the store download; a copy from another store only
    /// replaces the store download when it is the better one. An
    /// implementation that asks several libraries therefore keeps asking
    /// past a copy from another store and returns it only when no library
    /// has one from the listing's own, and never returns a copy whose
    /// store the library does not know.
    async fn copy_of(&self, listing: LibraryCopyListing<'_>) -> Option<Box<dyn LibraryCopy>>;
}

/// The libraries an acquire asks for a copy before it fetches from the
/// store. The default asks none, so every title comes from its store.
#[derive(Clone, Default)]
pub struct LibraryCopySource {
    /// Who is asked; `None` asks no one.
    copies: Option<Arc<dyn LibraryCopies>>,
    /// The pool that reads a downloaded file's tags; `None` uses the
    /// process pool ([`bookclerk_media::pool`]).
    media: Option<Arc<MediaPool>>,
    /// Where the audio the acquire stores came from, when not the title's
    /// own store.
    stored_from: StoredFrom,
}

/// A recorded copy's cut, as a fetch reports the cut of what it delivers.
fn fetched_cut(cut: CopyTimelineCut) -> bookclerk_source::TimelineCut {
    bookclerk_source::TimelineCut {
        lead_in_ms: cut.lead_in_ms,
        tail_ms: cut.tail_ms,
    }
}

/// Where the audio an acquire stores came from: read when a written file is
/// recorded. Clones share the one value, so the request and the recording
/// destinations of one acquire agree.
#[derive(Clone, Debug, Default)]
pub(crate) struct StoredFrom(Arc<std::sync::Mutex<AudioOrigin>>);

/// What [`StoredFrom`] says of the audio being stored.
#[derive(Clone, Debug, Default)]
struct AudioOrigin {
    /// The store it was downloaded from, when that is not the title's own:
    /// set when a library's copy from another store replaced the title's
    /// own download.
    store: Option<String>,
    /// What its row records of it: how much of the store's timeline it
    /// leaves out, and the branch that sent it.
    recorded: FileOrigin,
}

impl StoredFrom {
    /// The origin, locked. A poisoned lock still holds a whole value.
    fn origin(&self) -> std::sync::MutexGuard<'_, AudioOrigin> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Names the store the stored audio came from.
    pub(crate) fn set(&self, store: &str) {
        self.origin().store = Some(store.to_owned());
    }

    /// Forgets the store and the branch named: the audio stored from now on
    /// is the title's own store download.
    pub(crate) fn clear(&self) {
        let mut origin = self.origin();
        origin.store = None;
        origin.recorded.supplier = None;
    }

    /// The store named, if any.
    pub(crate) fn get(&self) -> Option<String> {
        self.origin().store.clone()
    }

    /// Records what the audio stored from now on leaves out of the store's
    /// timeline; `None` when nothing says.
    pub(crate) fn set_cut(&self, cut: Option<CopyTimelineCut>) {
        self.origin().recorded.cut = cut;
    }

    /// Names the branch that sent the audio stored from now on, or the copy
    /// it is made from; `None` when none did.
    pub(crate) fn set_supplier(&self, supplier: Option<CopySupplier>) {
        self.origin().recorded.supplier = supplier;
    }

    /// Records the origin of the stored copy that the audio stored from now
    /// on is made from: it leaves out the same, and the same branch sent it.
    pub(crate) fn set_recorded(&self, recorded: FileOrigin) {
        self.origin().recorded = recorded;
    }

    /// What the row of the audio being stored records of where it came
    /// from.
    pub(crate) fn recorded(&self) -> FileOrigin {
        self.origin().recorded.clone()
    }
}

impl LibraryCopySource {
    /// Asks `copies` for each title before its store.
    #[must_use]
    pub fn new(copies: Arc<dyn LibraryCopies>) -> Self {
        Self {
            copies: Some(copies),
            media: None,
            stored_from: StoredFrom::default(),
        }
    }

    /// The same source, asking `own` (this node's own stored copy) before
    /// anyone else.
    #[must_use]
    pub(crate) fn own_first(mut self, own: Arc<dyn LibraryCopies>) -> Self {
        self.copies = Some(Arc::new(crate::own_copies::OwnFirst {
            own,
            then: self.copies.take(),
        }));
        self
    }

    /// The same source, reading downloaded files with `media` instead of
    /// the process pool.
    #[must_use]
    pub fn read_by(mut self, media: Arc<MediaPool>) -> Self {
        self.media = Some(media);
        self
    }

    /// The same source asking no one: the acquire takes only the store's
    /// own delivery.
    #[must_use]
    pub(crate) fn store_only(mut self) -> Self {
        self.copies = None;
        self
    }

    /// Who is asked, if anyone.
    pub(crate) fn copies(&self) -> Option<&dyn LibraryCopies> {
        self.copies.as_deref()
    }

    /// The pool that reads downloaded files.
    pub(crate) fn media(&self) -> Arc<MediaPool> {
        self.media.clone().unwrap_or_else(bookclerk_media::pool)
    }

    /// The same source for one acquire: one job's titles share a source,
    /// and each must name where its own stored audio came from.
    #[must_use]
    pub(crate) fn for_one_acquire(mut self) -> Self {
        self.stored_from = StoredFrom::default();
        self
    }

    /// Where this acquire's stored audio came from, when not the title's
    /// own store.
    pub(crate) fn stored_from(&self) -> &StoredFrom {
        &self.stored_from
    }
}

impl std::fmt::Debug for LibraryCopySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.copies.is_some() {
            "LibraryCopySource(asked)"
        } else {
            "LibraryCopySource(none)"
        })
    }
}

/// True when the library downloaded its copy from `store`, the store this
/// install's title belongs to. A copy whose store the library does not
/// know is never taken, and one from another store only replaces the
/// install's own download when it is the better copy.
///
/// An implementation of [`LibraryCopies`] that asks several libraries uses
/// this to pass over a copy from another store and ask the next library.
#[must_use]
pub fn from_store(copy_store: Option<&str>, store: &str) -> bool {
    let store = store.trim();
    !store.is_empty() && copy_store.is_some_and(|theirs| theirs.trim().eq_ignore_ascii_case(store))
}

/// What a taken file is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taken {
    /// Audio in an MP4 container (`.m4b`, `.m4a`, `.mp4`).
    Mp4Audio,
    /// Audio in another container the tag reader understands.
    OtherAudio,
    /// One part of audio held as several files, in playing order.
    Part,
    /// The cover image.
    Cover,
    /// The companion PDF.
    Pdf,
    /// The store's catalog record of the title (`.metadata.json`).
    Metadata,
}

/// One file of a copy the acquire downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TakenFile {
    /// The file's download index.
    pub index: usize,
    /// What it is used for.
    pub kind: Taken,
    /// The extension of its scratch file, from a fixed list.
    pub ext: &'static str,
    /// Its listed size in bytes.
    pub size: u64,
}

/// The extension of `name` when it is one of `known`, compared without
/// case; the returned text is the list's own, never the library's.
fn known_ext(name: &str, known: &[&'static str]) -> Option<&'static str> {
    let ext = Path::new(name).extension()?.to_str()?;
    known
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(ext))
}

/// Audio containers a copy's audio may be in: the ones the tag reader
/// understands.
const AUDIO_EXTS: [&str; 11] = [
    "m4b", "m4a", "mp4", "mp3", "flac", "opus", "ogg", "oga", "mka", "mkv", "webm",
];

/// Image types a copy's cover may be.
const COVER_EXTS: [&str; 3] = ["jpg", "jpeg", "png"];

/// The one file type a copy's companion PDF may be.
const PDF_EXTS: [&str; 1] = ["pdf"];

/// The suffix of the store's catalog record beside the audio, compared
/// without case.
const METADATA_SUFFIX: &str = ".metadata.json";

/// True when `name` is the store's catalog record (`<name>.metadata.json`).
pub(crate) fn is_catalog_record(name: &str) -> bool {
    let name = name.rsplit('/').next().unwrap_or(name);
    name.len() > METADATA_SUFFIX.len()
        && name
            .get(name.len() - METADATA_SUFFIX.len()..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(METADATA_SUFFIX))
}

/// True when `files` list a catalog record an acquire can take: an empty
/// one is none.
pub(crate) fn lists_catalog_record(files: &[LibraryCopyFile]) -> bool {
    files.iter().any(|file| {
        file.size > 0 && file.role == FileRole::Sidecar && is_catalog_record(&file.name)
    })
}

/// The audio files of a copy in playing order, with what each is taken
/// as; `None` when the copy cannot be taken (see [`plan_files`]).
fn plan_audio(files: &[LibraryCopyFile]) -> Option<Vec<TakenFile>> {
    let first = files.first()?;
    if first.role != FileRole::Audio {
        return None;
    }
    let mut audio = Vec::new();
    for (index, file) in files.iter().enumerate() {
        match file.role {
            FileRole::Audio | FileRole::Part => audio.push((index, file)),
            // Chapter files beside a primary audio file repeat it.
            FileRole::Chapter => return None,
            FileRole::Pdf
            | FileRole::Cover
            | FileRole::Sidecar
            | FileRole::Transcript
            | FileRole::Epub => {}
        }
    }
    if let [(index, file)] = audio.as_slice() {
        let ext = known_ext(&file.name, &AUDIO_EXTS)?;
        let kind = if matches!(ext, "m4b" | "m4a" | "mp4") {
            Taken::Mp4Audio
        } else {
            Taken::OtherAudio
        };
        return Some(vec![TakenFile {
            index: *index,
            kind,
            ext,
            size: file.size,
        }]);
    }
    // Parts are laid end to end in the order the library numbered them,
    // never by name; a copy that does not number every part 1 to n, the
    // primary audio first, is not taken.
    let mut ordered = Vec::with_capacity(audio.len());
    for (index, file) in audio {
        let track = file.track?;
        ordered.push((track, index, file));
    }
    ordered.sort_by_key(|(track, _, _)| *track);
    let numbered = ordered
        .iter()
        .zip(1u32..)
        .all(|((track, _, _), want)| *track == want);
    if !numbered || ordered.first().is_none_or(|(_, index, _)| *index != 0) {
        return None;
    }
    ordered
        .into_iter()
        .map(|(_, index, file)| {
            Some(TakenFile {
                index,
                kind: Taken::Part,
                ext: known_ext(&file.name, &AUDIO_EXTS)?,
                size: file.size,
            })
        })
        .collect()
}

/// The files of a copy an acquire downloads, in download order: the
/// audio in playing order, then the first cover (unless
/// [`CopyWants::skip_cover`]), then the first companion PDF (when
/// [`CopyWants::pdf`]), then the store's catalog record (when
/// [`CopyWants::metadata`]).
///
/// Audio held as one file is taken as it is. Audio held as several files
/// is taken only when the library numbered every one of them
/// ([`LibraryCopyFile::track`]) 1 to n with the primary audio first: the
/// files are listed by storage key, and names say nothing reliable about
/// order.
///
/// # Returns
///
/// `None` when the copy cannot be taken: it lists no audio, its first
/// file is not the primary audio, it lists chapter files, its parts are
/// not numbered 1 to n, an audio file is of a kind the tag reader does
/// not understand.
#[must_use]
pub(crate) fn plan_files(files: &[LibraryCopyFile], wants: CopyWants) -> Option<Vec<TakenFile>> {
    let mut taken = plan_audio(files)?;
    let mut cover = None;
    let mut pdf = None;
    let mut metadata = None;
    for (index, file) in files.iter().enumerate() {
        if file.size == 0 {
            continue;
        }
        let pick = |kind: Taken, ext: Option<&'static str>| {
            ext.map(|ext| TakenFile {
                index,
                kind,
                ext,
                size: file.size,
            })
        };
        match file.role {
            FileRole::Cover if !wants.skip_cover && cover.is_none() => {
                cover = pick(Taken::Cover, known_ext(&file.name, &COVER_EXTS));
            }
            FileRole::Pdf if wants.pdf && pdf.is_none() => {
                pdf = pick(Taken::Pdf, known_ext(&file.name, &PDF_EXTS));
            }
            FileRole::Sidecar if wants.metadata && metadata.is_none() => {
                metadata = pick(
                    Taken::Metadata,
                    is_catalog_record(&file.name).then_some("json"),
                );
            }
            FileRole::Audio
            | FileRole::Part
            | FileRole::Chapter
            | FileRole::Cover
            | FileRole::Pdf
            | FileRole::Sidecar
            | FileRole::Transcript
            | FileRole::Epub => {}
        }
    }
    taken.extend(cover);
    taken.extend(pdf);
    taken.extend(metadata);
    Some(taken)
}

/// What an acquire's own output options ask of a library's copy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CopyWants {
    /// The acquire keeps companion PDFs, so the copy's PDF is taken.
    pub pdf: bool,
    /// The acquire already has a cover (its own store download's), so
    /// the copy's cover is not taken.
    pub skip_cover: bool,
    /// The acquire keeps the store's catalog record (`save_metadata_json`)
    /// and the copy is from the title's own store, so the copy's
    /// `.metadata.json` is taken.
    pub metadata: bool,
}

/// A library's copy downloaded into scratch.
#[derive(Debug)]
pub(crate) struct LibraryFetch {
    /// The audio and cover, described as a store fetch describes them.
    pub fetch: PlainFetch,
    /// The companion PDF the library holds for the edition, when the
    /// acquire wants one and the copy lists one.
    pub pdf: Option<PathBuf>,
    /// The audio encoding the confined tag reader found in the copy's
    /// audio; `None` when it does not know it, or when the parts of a copy
    /// held in parts are not all in one encoding.
    pub codec: Option<bookclerk_tags::AudioCodec>,
}

/// Downloads the files of `copy` an acquire uses into `dir` and describes
/// them as a store fetch would.
///
/// One audio file keeps the chapters the confined tag reader finds in it;
/// parts keep the running time it finds in each, as a store's parts do.
/// Audio without chapters takes the ones its holder says its store listed
/// ([`LibraryCopy::store_chapters`]).
/// The companion PDF and the catalog record are downloaded as they are:
/// they are the files the store gives for the edition, and they are
/// stored, never opened.
///
/// # Arguments
///
/// * `copy` - The copy the library offered.
/// * `dir` - A scratch directory of this acquire alone; files are written
///   as `<index>.<ext>`, never under a name the library gave.
/// * `room` - The share of the scratch quota the work directory around `dir`
///   grows in, when bounded; the files' listed sizes are reserved in it
///   before the first is downloaded.
/// * `media` - Reads the downloaded audio file's tags.
/// * `wants` - What the acquire's output options ask of the copy.
///
/// # Errors
///
/// Returns an error when the copy has no usable audio (see
/// [`plan_files`]), does not fit the scratch
/// quota, a download fails or leaves a
/// file of another size than listed, or the tag reader cannot read the
/// audio. `dir` may then hold partial files; the caller removes it.
pub(crate) async fn fetch_library_copy(
    copy: &dyn LibraryCopy,
    dir: &Path,
    room: Option<&ScratchLease>,
    media: &MediaPool,
    wants: CopyWants,
) -> Result<LibraryFetch, LibraryCopyError> {
    let taken = plan_files(copy.files(), wants)
        .ok_or("the copy's audio is not in a form this install can use")?;
    let total = taken
        .iter()
        .fold(0u64, |sum, file| sum.saturating_add(file.size));
    if let Some(room) = room {
        room.cover_more(total).await?;
    }
    let wanted: Vec<usize> = taken.iter().map(|file| file.index).collect();
    copy.only_wanted(&wanted).await?;
    tokio::fs::create_dir_all(dir).await?;

    let mut fetch = PlainFetch {
        parts: Vec::new(),
        m4b_path: None,
        cover_path: None,
        chapters: Vec::new(),
        chapter_kind: bookclerk_source::ChapterKind::Unknown,
        companion_pdf: None,
        store_records: Default::default(),
        // Known for this node's own stored copy; no library says it of its.
        timeline_cut: copy.timeline_cut().map(fetched_cut),
    };
    let mut pdf = None;
    let mut codecs = Vec::new();
    // Each numbered part's own chapters and running time, in playing order.
    let mut part_chapters = Vec::new();
    for file in &taken {
        let path = dir.join(format!("{:03}.{}", file.index, file.ext));
        copy.fetch_file(file.index, &path).await?;
        let on_disk = tokio::fs::metadata(&path).await?.len();
        if on_disk != file.size {
            return Err(format!(
                "file {} of the copy is {on_disk} bytes, not the {} listed",
                file.index, file.size
            )
            .into());
        }
        match file.kind {
            Taken::Cover => fetch.cover_path = Some(path),
            Taken::Pdf => pdf = Some(path),
            Taken::Metadata => fetch.store_records.catalog_record = Some(path),
            Taken::Part => {
                let tags = media.read_tags(file.size, &FileRange::new(&path)).await?;
                codecs.push(tags.codec());
                part_chapters.push(PartChapters {
                    chapters: tags
                        .chapters
                        .iter()
                        .map(|chapter| (chapter.title.clone(), chapter.start_ms))
                        .collect(),
                    duration_ms: tags.duration.map(|duration| duration.ms),
                });
                fetch.parts.push(audio_part(path, &tags));
            }
            Taken::Mp4Audio | Taken::OtherAudio => {
                let tags = media.read_tags(file.size, &FileRange::new(&path)).await?;
                codecs.push(tags.codec());
                fetch.chapters = tags
                    .chapters
                    .iter()
                    .map(|chapter| (chapter.title.clone(), chapter.start_ms))
                    .collect();
                if file.kind == Taken::Mp4Audio {
                    fetch.m4b_path = Some(path);
                } else {
                    fetch.parts.push(audio_part(path, &tags));
                }
            }
        }
    }
    if !part_chapters.is_empty() {
        fetch.chapters = chapters_across_parts(&part_chapters);
    }
    // Audio kept as its store sent it may embed no chapters, though the
    // store listed them: its holder says them then.
    if fetch.chapters.is_empty() {
        fetch.chapters = copy.store_chapters().to_vec();
    }
    // Parts in several encodings are not one encoding the output can be
    // said to decode.
    let codec = codecs
        .first()
        .copied()
        .flatten()
        .filter(|first| codecs.iter().all(|codec| *codec == Some(*first)));
    Ok(LibraryFetch { fetch, pdf, codec })
}

/// One numbered part's embedded chapters and running time, as its tags
/// read.
struct PartChapters {
    /// The part's chapters as (title, start in milliseconds from the
    /// part's own start), in its order.
    chapters: Vec<(String, u64)>,
    /// The part's running time in milliseconds, when the tags carry one.
    duration_ms: Option<u64>,
}

/// The chapters of an edition held in numbered parts, on one timeline.
///
/// Each part's own chapters move to the part's start, the running time of
/// the parts before it; a part with none is one chapter, `Chapter <n>`, at
/// its start. Packaging then keeps the chapters inside each part, as a
/// copy held as one file keeps them.
///
/// # Returns
///
/// The chapters, or none when no part has chapters of its own or a part
/// before the last has no known running time (its successors' starts
/// cannot be placed). Packaging then makes one chapter per part.
fn chapters_across_parts(parts: &[PartChapters]) -> Vec<(String, u64)> {
    if parts.iter().all(|part| part.chapters.is_empty()) {
        return Vec::new();
    }
    let mut chapters = Vec::new();
    let mut offset = 0u64;
    for (index, part) in parts.iter().enumerate() {
        if part.chapters.is_empty() {
            chapters.push((format!("Chapter {}", index + 1), offset));
        } else {
            chapters.extend(
                part.chapters
                    .iter()
                    .map(|(title, start)| (title.clone(), offset.saturating_add(*start))),
            );
        }
        if index + 1 < parts.len() {
            match part.duration_ms.filter(|ms| *ms > 0) {
                Some(ms) => offset = offset.saturating_add(ms),
                None => return Vec::new(),
            }
        }
    }
    chapters
}

/// A downloaded audio file as a part, with the running time the tag
/// reader found. It has no title of its own: one file's chapters are
/// carried by the fetch, and parts are named by number.
fn audio_part(path: PathBuf, tags: &bookclerk_media::TagRecord) -> PlainAudioPart {
    PlainAudioPart {
        path,
        title: None,
        duration_ms: tags
            .duration
            .map(|duration| duration.ms)
            .filter(|ms| *ms > 0),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use bookclerk_tags::fixtures::{tagged_m4b, tagged_mp3};

    use super::*;

    /// A copy held in memory, counting what was asked of it.
    pub(crate) struct MemoryCopy {
        /// The store the copy says it came from.
        pub store: Option<String>,
        /// The listed files.
        pub listed: Vec<LibraryCopyFile>,
        /// Each file's bytes, by index.
        pub bytes: Vec<Vec<u8>>,
        /// Downloads asked for.
        pub fetched: Arc<AtomicUsize>,
        /// Times [`LibraryCopy::taken`] ran.
        pub taken: Arc<AtomicUsize>,
        /// An index whose download fails.
        pub failing: Option<usize>,
        /// True when [`LibraryCopy::taken`] fails (after counting).
        pub refuses_taken: bool,
        /// What the library says its probe found: `(bitrate, lossless)`.
        pub claims: (Option<u32>, bool),
        /// The chapters the library says its store listed.
        pub chapters: Vec<(String, u64)>,
        /// True when the copy is taken without a catalog record.
        pub alone: bool,
        /// The branch that sent the copy.
        pub supplier: Option<CopySupplier>,
    }

    impl MemoryCopy {
        /// A copy from `store` of `files`: `(name, role, bytes)`.
        pub(crate) fn new(store: Option<&str>, files: Vec<(&str, FileRole, Vec<u8>)>) -> Self {
            Self {
                store: store.map(str::to_string),
                listed: files
                    .iter()
                    .map(|(name, role, bytes)| LibraryCopyFile {
                        name: (*name).to_string(),
                        role: *role,
                        size: u64::try_from(bytes.len()).unwrap(),
                        track: None,
                    })
                    .collect(),
                bytes: files.into_iter().map(|(_, _, bytes)| bytes).collect(),
                fetched: Arc::new(AtomicUsize::new(0)),
                taken: Arc::new(AtomicUsize::new(0)),
                failing: None,
                refuses_taken: false,
                claims: (None, false),
                chapters: Vec::new(),
                alone: false,
                supplier: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl LibraryCopy for MemoryCopy {
        fn probe(&self) -> bookclerk_library::FileProbe {
            // The media type follows the first file's extension, as a
            // library's probe would name the file it read.
            let ext = self
                .listed
                .first()
                .and_then(|f| f.name.rsplit_once('.'))
                .map(|(_, ext)| ext.to_ascii_lowercase());
            let content_type = match ext.as_deref() {
                Some("flac") => "audio/flac",
                Some("mp3") => "audio/mpeg",
                Some("ogg" | "oga" | "opus") => "audio/ogg",
                Some("mka" | "mkv") => "audio/x-matroska",
                Some("webm") => "audio/webm",
                _ => "audio/mp4",
            };
            bookclerk_library::FileProbe {
                content_type: content_type.into(),
                bitrate_kbps: self.claims.0,
                lossless: self.claims.1,
                source_store: self.store.clone(),
            }
        }

        fn source_store(&self) -> Option<&str> {
            self.store.as_deref()
        }

        fn files(&self) -> &[LibraryCopyFile] {
            &self.listed
        }

        fn stands_without_record(&self) -> bool {
            self.alone
        }

        fn supplier(&self) -> Option<CopySupplier> {
            self.supplier.clone()
        }

        fn store_chapters(&self) -> &[(String, u64)] {
            &self.chapters
        }

        async fn fetch_file(&self, index: usize, dest: &Path) -> Result<(), LibraryCopyError> {
            self.fetched.fetch_add(1, Ordering::SeqCst);
            if self.failing == Some(index) {
                // A cut transfer leaves part of the file behind.
                tokio::fs::write(dest, &self.bytes[index][..1]).await?;
                return Err("the transfer was cut".into());
            }
            tokio::fs::write(dest, &self.bytes[index]).await?;
            Ok(())
        }

        async fn taken(&self) -> Result<(), LibraryCopyError> {
            self.taken.fetch_add(1, Ordering::SeqCst);
            if self.refuses_taken {
                return Err("the record could not be written".into());
            }
            Ok(())
        }
    }

    /// Hands out one prepared copy, once, and remembers what was asked.
    #[derive(Default)]
    pub(crate) struct OneCopy {
        /// The copy to hand out.
        pub copy: Mutex<Option<Box<dyn LibraryCopy>>>,
        /// Every listing asked for: `(store, marketplace, product id)`.
        pub asked: Mutex<Vec<(String, String, String)>>,
    }

    impl OneCopy {
        /// Hands out `copy` to the first ask.
        pub(crate) fn of(copy: MemoryCopy) -> Arc<Self> {
            Arc::new(Self {
                copy: Mutex::new(Some(Box::new(copy))),
                asked: Mutex::default(),
            })
        }
    }

    #[async_trait::async_trait]
    impl LibraryCopies for OneCopy {
        async fn copy_of(&self, listing: LibraryCopyListing<'_>) -> Option<Box<dyn LibraryCopy>> {
            self.asked.lock().unwrap().push((
                listing.store.to_string(),
                listing.marketplace.to_string(),
                listing.product_id.to_string(),
            ));
            self.copy.lock().unwrap().take()
        }
    }

    /// Hands out prepared copies, one per ask in order, then none.
    pub(crate) struct QueuedCopies {
        /// The copies still to hand out, the next first.
        copies: Mutex<std::collections::VecDeque<MemoryCopy>>,
        /// How many times a copy was asked for.
        asked: AtomicUsize,
    }

    impl QueuedCopies {
        /// Hands out `copies`, the first to the first ask.
        pub(crate) fn of(copies: Vec<MemoryCopy>) -> Arc<Self> {
            Arc::new(Self {
                copies: Mutex::new(copies.into()),
                asked: AtomicUsize::new(0),
            })
        }

        /// How many times a copy was asked for.
        pub(crate) fn asks(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl LibraryCopies for QueuedCopies {
        async fn copy_of(&self, _listing: LibraryCopyListing<'_>) -> Option<Box<dyn LibraryCopy>> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let next = self.copies.lock().unwrap().pop_front()?;
            Some(Box::new(next))
        }
    }

    /// An acquire that keeps companion PDFs.
    const PDF: CopyWants = CopyWants {
        pdf: true,
        skip_cover: false,
        metadata: false,
    };

    /// A listed file of `size` bytes.
    fn listed(name: &str, role: FileRole, size: u64) -> LibraryCopyFile {
        LibraryCopyFile {
            name: name.into(),
            role,
            size,
            track: None,
        }
    }

    #[test]
    fn a_copy_is_taken_only_from_the_titles_own_store() {
        assert!(from_store(Some("audible"), "audible"));
        assert!(from_store(Some(" Audible "), "audible"));
        assert!(!from_store(Some("libro"), "audible"));
        // A library that does not know where its copy came from, and a
        // title with no store, never match.
        assert!(!from_store(None, "audible"));
        assert!(!from_store(Some(""), ""));
    }

    #[test]
    fn the_audio_the_first_cover_and_a_wanted_pdf_are_taken() {
        let files = [
            listed("Book.M4B", FileRole::Audio, 10),
            listed("Book.cue", FileRole::Sidecar, 3),
            listed("empty.pdf", FileRole::Pdf, 0),
            listed("Book.pdf.exe", FileRole::Pdf, 2),
            listed("Book.PDF", FileRole::Pdf, 4),
            listed("Other.pdf", FileRole::Pdf, 4),
            listed("empty.jpg", FileRole::Cover, 0),
            listed("cover.webp", FileRole::Cover, 5),
            listed("cover.JPG", FileRole::Cover, 6),
            listed("Book.txt", FileRole::Transcript, 7),
            listed("Book.epub", FileRole::Epub, 8),
        ];
        // The first cover that has bytes and is of a type the pipeline
        // embeds is the one taken, and the first PDF that has bytes.
        let audio = TakenFile {
            index: 0,
            kind: Taken::Mp4Audio,
            ext: "m4b",
            size: 10,
        };
        let cover = TakenFile {
            index: 8,
            kind: Taken::Cover,
            ext: "jpg",
            size: 6,
        };
        let pdf = TakenFile {
            index: 4,
            kind: Taken::Pdf,
            ext: "pdf",
            size: 4,
        };
        assert_eq!(plan_files(&files, PDF).unwrap(), [audio, cover, pdf]);
        // An acquire that keeps no companion PDFs does not download one.
        assert_eq!(
            plan_files(&files, CopyWants::default()).unwrap(),
            [audio, cover]
        );

        let mp3 = [
            listed("art/cover.png", FileRole::Cover, 9),
            listed("Book.mp3", FileRole::Audio, 1),
        ];
        assert_eq!(plan_files(&mp3, PDF), None, "the audio is listed first");
        let mp3 = [
            listed("Book.mp3", FileRole::Audio, 1),
            listed("art/cover.png", FileRole::Cover, 9),
        ];
        assert_eq!(
            plan_files(&mp3, PDF)
                .unwrap()
                .iter()
                .map(|f| (f.index, f.kind, f.ext))
                .collect::<Vec<_>>(),
            [(0, Taken::OtherAudio, "mp3"), (1, Taken::Cover, "png")]
        );
        // An acquire that keeps its own cover takes the audio alone.
        let own_cover = CopyWants {
            skip_cover: true,
            ..PDF
        };
        assert_eq!(
            plan_files(&mp3, own_cover)
                .unwrap()
                .iter()
                .map(|f| (f.index, f.kind))
                .collect::<Vec<_>>(),
            [(0, Taken::OtherAudio)]
        );
    }
    #[test]
    fn one_audio_file_in_any_known_container_is_taken() {
        // An acquire that splits by chapter packages one MP3 or FLAC into
        // an M4B before it cuts it, as it does a store's file.
        for name in ["Book.mp3", "Book.flac", "Book.m4b"] {
            let files = [listed(name, FileRole::Audio, 1)];
            assert!(plan_files(&files, CopyWants::default()).is_some(), "{name}");
        }
    }

    /// A listed file at `track`.
    fn track(name: &str, role: FileRole, size: u64, track: u32) -> LibraryCopyFile {
        LibraryCopyFile {
            track: Some(track),
            ..listed(name, role, size)
        }
    }

    #[test]
    fn parts_are_taken_in_the_order_the_library_numbered_them() {
        // Listed by key, which is not playing order here.
        let files = [
            track("Book 1.mp3", FileRole::Audio, 10, 1),
            track("Book 10.mp3", FileRole::Part, 11, 3),
            track("Book 2.mp3", FileRole::Part, 12, 2),
            listed("cover.jpg", FileRole::Cover, 5),
        ];
        let plan = plan_files(&files, PDF).unwrap();
        assert_eq!(
            plan.iter()
                .map(|f| (f.index, f.kind, f.ext))
                .collect::<Vec<_>>(),
            [
                (0, Taken::Part, "mp3"),
                (2, Taken::Part, "mp3"),
                (1, Taken::Part, "mp3"),
                (3, Taken::Cover, "jpg"),
            ]
        );
        assert_eq!(plan_files(&files, PDF), Some(plan));

        // A part without a number, a gap, a repeat, a primary audio that
        // does not play first, or a part of a kind the reader does not know.
        for change in [
            (|f: &mut [LibraryCopyFile]| f[1].track = None) as fn(&mut [LibraryCopyFile]),
            |f| f[1].track = Some(4),
            |f| f[1].track = Some(2),
            |f| {
                f[0].track = Some(2);
                f[2].track = Some(1);
            },
            |f| f[2].name = "Book 2.wav".into(),
        ] {
            let mut files = files.clone();
            change(&mut files);
            assert_eq!(plan_files(&files, PDF), None, "{files:?}");
        }
    }

    #[test]
    fn chapters_inside_numbered_parts_move_to_each_parts_start() {
        let part = |chapters: &[(&str, u64)], duration_ms| PartChapters {
            chapters: chapters
                .iter()
                .map(|(title, start)| ((*title).to_string(), *start))
                .collect(),
            duration_ms,
        };
        let parts = [
            part(&[("Opening", 0), ("Storm", 4_000)], Some(10_000)),
            part(&[], Some(5_000)),
            part(&[("Harbour", 0), ("Home", 2_500)], None),
        ];
        assert_eq!(
            chapters_across_parts(&parts),
            [
                ("Opening".to_string(), 0),
                ("Storm".to_string(), 4_000),
                ("Chapter 2".to_string(), 10_000),
                ("Harbour".to_string(), 15_000),
                ("Home".to_string(), 17_500),
            ]
        );
        // Parts with no chapters of their own, or a part whose running
        // time is unknown before the last, leave packaging to name parts.
        assert!(chapters_across_parts(&[part(&[], Some(1)), part(&[], None)]).is_empty());
        assert!(chapters_across_parts(&[part(&[("A", 0)], None), part(&[], Some(1))]).is_empty());
        assert!(chapters_across_parts(&[part(&[("A", 0)], Some(0)), part(&[], None)]).is_empty());
    }

    #[test]
    fn the_stores_catalog_record_is_taken_when_wanted() {
        let files = [
            listed("Book.m4b", FileRole::Audio, 10),
            listed("Book.clips.json", FileRole::Sidecar, 3),
            listed("Book.chapters.json", FileRole::Sidecar, 3),
            listed("empty.metadata.json", FileRole::Sidecar, 0),
            listed("Book.METADATA.json", FileRole::Sidecar, 4),
            listed("Other.metadata.json", FileRole::Sidecar, 4),
        ];
        let wants = CopyWants {
            metadata: true,
            ..PDF
        };
        assert_eq!(
            plan_files(&files, wants)
                .unwrap()
                .iter()
                .map(|f| (f.index, f.kind, f.ext))
                .collect::<Vec<_>>(),
            [(0, Taken::Mp4Audio, "m4b"), (4, Taken::Metadata, "json")]
        );
        // Clips and bookmarks are never taken, and the record only when
        // the acquire keeps one.
        assert_eq!(plan_files(&files, PDF).unwrap().len(), 1);
        assert!(!is_catalog_record(".metadata.json"));
        assert!(!is_catalog_record("dir.metadata.json/Book"));
    }

    #[test]
    fn a_book_held_as_several_unnumbered_audio_files_is_not_taken() {
        // Parts listed by storage key with no playing order, and chapter
        // files beside a whole-book file: such a book comes from the store.
        for role in [FileRole::Part, FileRole::Chapter, FileRole::Audio] {
            assert_eq!(
                plan_files(
                    &[
                        listed("Book.m4b", FileRole::Audio, 1),
                        listed("cover.jpg", FileRole::Cover, 1),
                        listed("Book - Epilogue.m4b", role, 2),
                    ],
                    PDF
                ),
                None,
                "{role:?}"
            );
        }
    }

    #[test]
    fn a_copy_without_readable_primary_audio_is_not_taken() {
        assert_eq!(plan_files(&[], PDF), None);
        // The primary audio is always listed first.
        assert_eq!(
            plan_files(&[listed("cover.jpg", FileRole::Cover, 1)], PDF),
            None
        );
        assert_eq!(plan_files(&[listed("a.mp3", FileRole::Part, 1)], PDF), None);
        // Audio of a kind the tag reader does not know, or with no
        // extension at all.
        for name in ["Book.wav", "Book", "Book.mp3.exe", ".m4b/Book"] {
            assert_eq!(
                plan_files(&[listed(name, FileRole::Audio, 1)], PDF),
                None,
                "{name}"
            );
        }
    }

    /// Audio without chapters of its own takes the ones its library says
    /// the store listed; audio with chapters keeps its own.
    #[tokio::test]
    async fn audio_without_chapters_takes_the_ones_its_store_listed() {
        let media = bookclerk_codecs::in_process_pool();
        let tmp = tempfile::tempdir().unwrap();
        // The same MP3 with its chapter frames renamed to ones no reader
        // knows.
        let mut bare = tagged_mp3();
        for frame in [b"CHAP", b"CTOC"] {
            while let Some(at) = bare.windows(4).position(|w| w == frame) {
                bare[at] = b'X';
            }
        }
        let listed = vec![("From the store".to_string(), 0)];
        for (name, bytes, says, takes) in [
            ("bare", bare.clone(), listed.clone(), true),
            ("bare-unlisted", bare, Vec::new(), false),
            ("own", tagged_mp3(), listed.clone(), false),
        ] {
            let mut copy =
                MemoryCopy::new(Some("libro"), vec![("Book.mp3", FileRole::Audio, bytes)]);
            copy.chapters = says;
            let fetch = fetch_library_copy(&copy, &tmp.path().join(name), None, &media, PDF)
                .await
                .unwrap()
                .fetch;
            assert_eq!(fetch.chapters == listed, takes, "{name}");
            assert_eq!(fetch.chapters.is_empty(), name == "bare-unlisted", "{name}");
        }
    }

    #[test]
    fn an_empty_or_other_sidecar_is_no_catalog_record() {
        let of = |name: &str, role, size| lists_catalog_record(&[listed(name, role, size)]);
        assert!(of("Book.metadata.json", FileRole::Sidecar, 2));
        assert!(!of("Book.metadata.json", FileRole::Sidecar, 0));
        assert!(!of("Book.clips.json", FileRole::Sidecar, 2));
        assert!(!of("Book.metadata.json", FileRole::Audio, 2));
    }

    #[tokio::test]
    async fn the_one_audio_file_keeps_its_chapters() {
        let media = bookclerk_codecs::in_process_pool();
        let tmp = tempfile::tempdir().unwrap();

        // The library's names are never paths here: files land as
        // `<index>.<ext>` in the scratch directory.
        let copy = MemoryCopy::new(
            Some("audible"),
            vec![
                ("../../escape/Book.m4b", FileRole::Audio, tagged_m4b()),
                ("Book.cue", FileRole::Sidecar, b"FILE".to_vec()),
                ("cover.jpg", FileRole::Cover, b"jpeg".to_vec()),
                ("../Book.pdf", FileRole::Pdf, b"%PDF-1.4".to_vec()),
            ],
        );
        let dir = tmp.path().join("one");
        let taken = fetch_library_copy(&copy, &dir, None, &media, PDF)
            .await
            .unwrap();
        let fetch = taken.fetch;
        assert_eq!(
            fetch.m4b_path.as_deref(),
            Some(dir.join("000.m4b").as_path())
        );
        assert!(fetch.parts.is_empty());
        assert!(
            !fetch.chapters.is_empty(),
            "the file's chapters are carried"
        );
        assert_eq!(
            fetch.cover_path.as_deref(),
            Some(dir.join("002.jpg").as_path())
        );
        assert_eq!(fetch.companion_pdf, None);
        assert_eq!(taken.pdf.as_deref(), Some(dir.join("003.pdf").as_path()));
        // The sidecar was not asked for.
        assert_eq!(copy.fetched.load(Ordering::SeqCst), 3);
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["000.m4b", "002.jpg", "003.pdf"]);

        // An acquire that keeps no PDFs leaves the library's where it is.
        let dir = tmp.path().join("no-pdf");
        let taken = fetch_library_copy(&copy, &dir, None, &media, CopyWants::default())
            .await
            .unwrap();
        assert_eq!(taken.pdf, None);
        assert!(!dir.join("003.pdf").exists());

        // One MP3 is a single part, with the chapters it carries.
        let copy = MemoryCopy::new(
            Some("libro"),
            vec![("Book.mp3", FileRole::Audio, tagged_mp3())],
        );
        let dir = tmp.path().join("mp3");
        let fetch = fetch_library_copy(&copy, &dir, None, &media, PDF)
            .await
            .unwrap()
            .fetch;
        assert_eq!(fetch.m4b_path, None);
        assert_eq!(fetch.parts.len(), 1);
        assert_eq!(fetch.parts[0].path, dir.join("000.mp3"));

        // Numbered parts are downloaded in playing order, each with its
        // running time, beside the store's catalog record.
        let mut copy = MemoryCopy::new(
            Some("libro"),
            vec![
                ("Book 1.mp3", FileRole::Audio, tagged_mp3()),
                ("Book 3.mp3", FileRole::Part, tagged_mp3()),
                ("Book 2.mp3", FileRole::Part, tagged_mp3()),
                ("Book.metadata.json", FileRole::Sidecar, b"{}".to_vec()),
            ],
        );
        for (file, track) in copy.listed.iter_mut().zip([1, 3, 2]) {
            file.track = Some(track);
        }
        copy.listed[3].track = None;
        let dir = tmp.path().join("numbered");
        let wants = CopyWants {
            metadata: true,
            ..PDF
        };
        let taken = fetch_library_copy(&copy, &dir, None, &media, wants)
            .await
            .unwrap();
        assert_eq!(taken.fetch.m4b_path, None);
        assert_eq!(
            taken
                .fetch
                .parts
                .iter()
                .map(|part| part.path.clone())
                .collect::<Vec<_>>(),
            [
                dir.join("000.mp3"),
                dir.join("002.mp3"),
                dir.join("001.mp3")
            ]
        );
        assert!(taken.fetch.parts.iter().all(|part| part.title.is_none()));
        assert_eq!(
            taken.fetch.store_records.catalog_record.as_deref(),
            Some(dir.join("003.json").as_path())
        );
        assert_eq!(taken.fetch.store_records.annotations, None);
        assert_eq!(taken.codec, Some(bookclerk_tags::AudioCodec::Mp3));

        // Parts in two encodings name no one encoding.
        let mut copy = MemoryCopy::new(
            Some("libro"),
            vec![
                ("Book 1.mp3", FileRole::Audio, tagged_mp3()),
                ("Book 2.m4b", FileRole::Part, tagged_m4b()),
            ],
        );
        copy.listed[0].track = Some(1);
        copy.listed[1].track = Some(2);
        let taken = fetch_library_copy(&copy, &tmp.path().join("mixed"), None, &media, PDF)
            .await
            .unwrap();
        assert_eq!(taken.fetch.parts.len(), 2);
        assert_eq!(taken.codec, None);

        // Unnumbered parts are not taken, and nothing is asked for.
        let copy = MemoryCopy::new(
            Some("libro"),
            vec![
                ("Book-p001.mp3", FileRole::Audio, tagged_mp3()),
                ("Book-p002.m4b", FileRole::Part, tagged_m4b()),
            ],
        );
        let dir = tmp.path().join("parts");
        let err = fetch_library_copy(&copy, &dir, None, &media, PDF)
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("not in a form this install can use"),
            "{err}"
        );
        assert_eq!(copy.fetched.load(Ordering::SeqCst), 0);
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn a_copy_that_does_not_arrive_as_listed_is_refused() {
        let media = bookclerk_codecs::in_process_pool();
        let tmp = tempfile::tempdir().unwrap();

        // Larger than the scratch budget: nothing is asked for.
        let copy = MemoryCopy::new(Some("a"), vec![("Book.m4b", FileRole::Audio, tagged_m4b())]);
        let library = crate::pipeline::tests::test_store().await;
        let room = ScratchLease::new(
            &library,
            tmp.path(),
            None,
            &tmp.path().join("acquire").join("title"),
            copy.listed[0].size - 1,
        );
        let err = fetch_library_copy(&copy, &tmp.path().join("big"), Some(&room), &media, PDF)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("scratch quota"), "{err}");
        assert_eq!(copy.fetched.load(Ordering::SeqCst), 0);
        assert!(!tmp.path().join("big").exists());

        // A cut transfer.
        let mut copy =
            MemoryCopy::new(Some("a"), vec![("Book.m4b", FileRole::Audio, tagged_m4b())]);
        copy.failing = Some(0);
        let err = fetch_library_copy(&copy, &tmp.path().join("cut"), None, &media, PDF)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("cut"), "{err}");

        // A file of another size than listed.
        let mut copy =
            MemoryCopy::new(Some("a"), vec![("Book.m4b", FileRole::Audio, tagged_m4b())]);
        copy.listed[0].size += 1;
        let err = fetch_library_copy(&copy, &tmp.path().join("size"), None, &media, PDF)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not the"), "{err}");

        // Audio the confined reader cannot read.
        let copy = MemoryCopy::new(
            Some("a"),
            vec![("Book.m4b", FileRole::Audio, b"not audio".to_vec())],
        );
        assert!(
            fetch_library_copy(&copy, &tmp.path().join("bad"), None, &media, PDF)
                .await
                .is_err()
        );

        // No audio at all.
        let copy = MemoryCopy::new(Some("a"), vec![("cover.jpg", FileRole::Cover, vec![1])]);
        let err = fetch_library_copy(&copy, &tmp.path().join("none"), None, &media, PDF)
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("not in a form this install can use"),
            "{err}"
        );
    }

    #[test]
    fn the_source_says_whether_anyone_is_asked() {
        let none = LibraryCopySource::default();
        assert!(none.copies().is_none());
        assert_eq!(format!("{none:?}"), "LibraryCopySource(none)");
        let asked = LibraryCopySource::new(OneCopy::of(MemoryCopy::new(None, Vec::new())))
            .read_by(Arc::new(bookclerk_codecs::in_process_pool()));
        assert!(asked.copies().is_some());
        assert_eq!(format!("{asked:?}"), "LibraryCopySource(asked)");
    }
}
