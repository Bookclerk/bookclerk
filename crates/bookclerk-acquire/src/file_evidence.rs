//! What a book's own files say, checked against what the acquire expected
//! (`docs/adr/audio-streams.md`, decision 5).
//!
//! A delivered or uploaded file carries its own running time, chapters,
//! stream languages and cover. Each is compared with what the store
//! listing and the metadata providers said about the edition; the checks
//! together give one [`Findings`]. A mismatch never fails anything:
//! the store is the authority on what it sold, so a mismatch only flags
//! the edition for an Administrator's review.
//!
//! Everything here is a pure function over values the caller already
//! read, so the thresholds are tested without files.

use bookclerk_library::{
    ChapterCheck, ChapterClaimWrite, ChapterInput, ChapterLanguage, ChapterList, ChapterSource,
    EvidenceVerdict as Verdict, MismatchReason,
};
use bookclerk_media::TagRecord;

/// Running times further apart than this many milliseconds, and further
/// than [`RUNTIME_TOLERANCE_PERCENT`] of the expected one, disagree.
pub const RUNTIME_TOLERANCE_MS: u64 = 60_000;

/// Running times further apart than this share of the expected one, in
/// percent, and further than [`RUNTIME_TOLERANCE_MS`], disagree.
pub const RUNTIME_TOLERANCE_PERCENT: u64 = 2;

/// A chapter start within this many milliseconds of one in the other list
/// lands on it.
pub const START_TOLERANCE_MS: u64 = 2_000;

/// Chapter counts further apart than this disagree when the starts do.
pub const COUNT_TOLERANCE: usize = 2;

/// Cover fingerprints more than this many bits apart show different
/// pictures (`bookclerk_cover::Likeness::Different` starts one above).
pub const COVER_DIFFERENT_ABOVE: u32 = 20;

/// One audio file of a book, in play order.
#[derive(Debug, Clone, Copy)]
pub struct FilePart<'a> {
    /// The file's path or name; a file without chapters of its own names
    /// its one chapter after it.
    pub path: &'a str,
    /// What the tag reader found; `None` when the file could not be read.
    pub tags: Option<&'a TagRecord>,
}

/// The book's chapters from its files, and the running time they were
/// measured on.
///
/// Each file's chapters are shifted by the running time of the files
/// before it. A file with no chapters of its own starts one chapter named
/// after the file, so the list still covers the whole book once any file
/// carries chapters.
///
/// # Returns
///
/// `None` when no file carries chapters, when a file other than the last
/// states no running time (so the files after it cannot be placed), or
/// when the list does not pass the chapter checks even leniently. The
/// running time is `None` when the last file states none.
#[must_use]
pub fn file_chapters(parts: &[FilePart<'_>]) -> Option<(ChapterList, Option<u64>)> {
    if !parts
        .iter()
        .any(|part| part.tags.is_some_and(|tags| !tags.chapters.is_empty()))
    {
        return None;
    }
    let mut chapters = Vec::new();
    let mut offset: Option<u64> = Some(0);
    for part in parts {
        let start = offset?;
        let own = part
            .tags
            .map(|tags| tags.chapters.as_slice())
            .unwrap_or_default();
        if own.is_empty() {
            chapters.push(ChapterInput {
                title: file_title(part.path),
                start_ms: start,
                depth: 0,
            });
        } else {
            chapters.extend(own.iter().map(|chapter| ChapterInput {
                title: chapter.title.clone(),
                start_ms: start.saturating_add(chapter.start_ms),
                depth: 0,
            }));
        }
        offset = part
            .tags
            .and_then(|tags| tags.duration)
            .map(|duration| start.saturating_add(duration.ms));
    }
    let list = ChapterList::new(chapters, ChapterCheck::Lenient).ok()?;
    Some((list, offset))
}

/// The name a file without chapters gives its one chapter: its file name
/// without the folder or the extension.
fn file_title(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    if stem.is_empty() {
        name.to_string()
    } else {
        stem.to_string()
    }
}

/// One chapter as the checks compare it: its title and its start on the
/// book's timeline, in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The chapter's title as its source wrote it.
    pub title: String,
    /// Its start, in milliseconds from the start of the book.
    pub start_ms: u64,
}

impl Mark {
    /// A mark from a `(title, start)` pair.
    #[must_use]
    pub fn new(title: impl Into<String>, start_ms: u64) -> Self {
        Self {
            title: title.into(),
            start_ms,
        }
    }
}

/// What the book's files say about themselves.
#[derive(Debug, Clone, Default)]
pub struct FileFacts {
    /// The default stream's running time, in milliseconds.
    pub runtime_ms: Option<u64>,
    /// The chapters the files carry, on the book's timeline.
    pub chapters: Vec<Mark>,
    /// Each stream's language as the files spell it; `None` for a stream
    /// that states none.
    pub languages: Vec<Option<String>>,
}

/// What the acquire expected, from the store listing and the providers.
#[derive(Debug, Clone, Default)]
pub struct Expected {
    /// Running times the listing and the providers state, in
    /// milliseconds.
    pub runtimes_ms: Vec<u64>,
    /// Chapter lists the listing and the providers state, each on its own
    /// source's timeline.
    pub chapter_lists: Vec<Vec<Mark>>,
    /// The edition's language, as its expression records it.
    pub language: Option<String>,
    /// Bits the files' embedded cover differs from the listing's cover;
    /// `None` when either has none or was not fingerprinted.
    pub cover_distance: Option<u32>,
}

/// The verdict and the reasons for a mismatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Findings {
    /// The verdict.
    pub verdict: Verdict,
    /// Every check that disagreed, in [`MismatchReason::ALL`] order; empty
    /// unless the verdict is [`Verdict::Mismatch`].
    pub reasons: Vec<MismatchReason>,
}

/// The outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// Nothing to compare.
    Skipped,
    /// Compared, and it agrees.
    Agrees,
    /// Compared, and it disagrees.
    Disagrees,
}

impl Check {
    /// Agrees when any comparison agrees, disagrees when every one ran and
    /// disagreed, skipped when none ran.
    fn any_agrees(checks: impl IntoIterator<Item = Self>) -> Self {
        let mut seen = Self::Skipped;
        for check in checks {
            match check {
                Self::Agrees => return Self::Agrees,
                Self::Disagrees => seen = Self::Disagrees,
                Self::Skipped => {}
            }
        }
        seen
    }
}

/// Compares the files with what was expected.
///
/// Each check compares the files with every expected source and agrees
/// when any one source agrees, since the listing and a provider can
/// disagree with each other:
///
/// - running time: off by more than [`RUNTIME_TOLERANCE_PERCENT`] and
///   more than [`RUNTIME_TOLERANCE_MS`] from every expected one;
/// - chapter layout: fewer than half the files' starts within
///   [`START_TOLERANCE_MS`] of a start in the list, and the counts more
///   than [`COUNT_TOLERANCE`] apart, for every list (lists of one chapter
///   are not compared);
/// - chapter titles: under half match in order, for every list where both
///   lists have real titles (not "Chapter 1" and the like; lists of one
///   chapter are not compared);
/// - language: no stream is in the edition's language while at least one
///   stream states a language;
/// - cover: the embedded and listing covers are more than
///   [`COVER_DIFFERENT_ABOVE`] bits apart.
#[must_use]
pub fn check_evidence(files: &FileFacts, expected: &Expected) -> Findings {
    let runtime = files.runtime_ms.map_or(Check::Skipped, |runtime| {
        Check::any_agrees(expected.runtimes_ms.iter().map(|&wanted| {
            if runtime_agrees(runtime, wanted) {
                Check::Agrees
            } else {
                Check::Disagrees
            }
        }))
    });
    let layout = Check::any_agrees(
        expected
            .chapter_lists
            .iter()
            .map(|list| layout_check(&files.chapters, list)),
    );
    let titles = Check::any_agrees(
        expected
            .chapter_lists
            .iter()
            .map(|list| titles_check(&files.chapters, list)),
    );
    let language = language_check(&files.languages, expected.language.as_deref());
    let cover = expected.cover_distance.map_or(Check::Skipped, |distance| {
        if distance > COVER_DIFFERENT_ABOVE {
            Check::Disagrees
        } else {
            Check::Agrees
        }
    });
    let checks = [
        (MismatchReason::Runtime, runtime),
        (MismatchReason::ChapterLayout, layout),
        (MismatchReason::ChapterTitles, titles),
        (MismatchReason::Language, language),
        (MismatchReason::Cover, cover),
    ];
    let reasons: Vec<MismatchReason> = checks
        .iter()
        .filter(|(_, check)| *check == Check::Disagrees)
        .map(|(reason, _)| *reason)
        .collect();
    let verdict = if !reasons.is_empty() {
        Verdict::Mismatch
    } else if checks.iter().any(|(_, check)| *check == Check::Agrees) {
        Verdict::Consistent
    } else {
        Verdict::Inconclusive
    };
    Findings { verdict, reasons }
}

/// Whether `runtime` is within the tolerance of `wanted`.
fn runtime_agrees(runtime: u64, wanted: u64) -> bool {
    let off = runtime.abs_diff(wanted);
    off <= RUNTIME_TOLERANCE_MS
        || off.saturating_mul(100) <= wanted.saturating_mul(RUNTIME_TOLERANCE_PERCENT)
}

/// The layout check against one list.
fn layout_check(files: &[Mark], list: &[Mark]) -> Check {
    if files.len() < 2 || list.len() < 2 {
        return Check::Skipped;
    }
    let landed = files
        .iter()
        .filter(|mark| {
            list.iter()
                .any(|other| other.start_ms.abs_diff(mark.start_ms) <= START_TOLERANCE_MS)
        })
        .count();
    let starts_disagree = landed.saturating_mul(2) < files.len();
    let counts_disagree = files.len().abs_diff(list.len()) > COUNT_TOLERANCE;
    if starts_disagree && counts_disagree {
        Check::Disagrees
    } else {
        Check::Agrees
    }
}

/// The titles check against one list.
fn titles_check(files: &[Mark], list: &[Mark]) -> Check {
    if files.len() < 2 || list.len() < 2 || !has_real_titles(files) || !has_real_titles(list) {
        return Check::Skipped;
    }
    let compared = files.len().min(list.len());
    let matched = files
        .iter()
        .zip(list)
        .filter(|(a, b)| normalized_title(&a.title) == normalized_title(&b.title))
        .count();
    if matched.saturating_mul(2) < compared {
        Check::Disagrees
    } else {
        Check::Agrees
    }
}

/// The language check. A language the normalizer cannot reduce to a
/// two-letter code is not judged, so a rare language spelt two ways never
/// reads as another language.
fn language_check(streams: &[Option<String>], edition: Option<&str>) -> Check {
    let Some(edition) = edition.and_then(two_letter_language) else {
        return Check::Skipped;
    };
    let stated: Vec<Option<String>> = streams
        .iter()
        .flatten()
        .filter(|language| {
            let language = language.trim();
            !language.is_empty() && !language.eq_ignore_ascii_case("und")
        })
        .map(|language| two_letter_language(language))
        .collect();
    if stated.is_empty() {
        Check::Skipped
    } else if stated
        .iter()
        .any(|language| language.as_deref() == Some(edition.as_str()))
    {
        Check::Agrees
    } else if stated.iter().all(Option::is_some) {
        Check::Disagrees
    } else {
        Check::Skipped
    }
}

/// A language as its two-letter code (`eng`, `en-US`, `English` are all
/// `en`); `None` when the normalizer does not know it as one.
fn two_letter_language(raw: &str) -> Option<String> {
    bookclerk_resolve::normalize_language(raw).filter(|code| code.len() == 2)
}

/// A title as the titles check compares it: lowercase letters and digits,
/// words separated by one space.
fn normalized_title(title: &str) -> String {
    title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Words that, with only a number beside them, make a title that says
/// nothing but its position.
const GENERIC_WORDS: [&str; 14] = [
    "chapter",
    "chap",
    "ch",
    "part",
    "track",
    "section",
    "disc",
    "cd",
    "kapitel",
    "chapitre",
    "capitulo",
    "capítulo",
    "hoofdstuk",
    "teil",
];

/// Whether `title` names only a position ("Chapter 12", "03", "Part IV").
fn is_generic(title: &str) -> bool {
    let normal = normalized_title(title);
    normal.split(' ').all(|word| {
        word.is_empty()
            || word.chars().all(|c| c.is_ascii_digit())
            || is_roman(word)
            || GENERIC_WORDS.contains(&word)
    })
}

/// Whether `word` is a Roman numeral, loosely (only its letters).
fn is_roman(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c'))
}

/// Whether more than half of a list's titles say more than a position.
fn has_real_titles(list: &[Mark]) -> bool {
    let real = list.iter().filter(|mark| !is_generic(&mark.title)).count();
    !list.is_empty() && real.saturating_mul(2) > list.len()
}

/// What the files one source delivered say, read before anything rewrites
/// them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Delivered {
    /// The source the files are checked and claimed under
    /// ([`delivery_source_id`]).
    pub source_id: String,
    /// What the checks compare.
    pub facts: FileFacts,
    /// The files' chapters as one list, and the running time it was
    /// measured on; `None` when no file carries chapters.
    pub chapters: Option<(ChapterList, Option<u64>)>,
    /// The embedded cover: its SHA-256 and fingerprint.
    pub cover: Option<(String, u64)>,
    /// The fingerprint of the cover the store sent beside the audio.
    pub store_cover: Option<u64>,
    /// The chapters of each language's reading that carries a list of its
    /// own, from a delivery of one file (a book in parts has one timeline
    /// per part, so only one file's streams can be placed).
    pub stream_chapters: Vec<StreamChapters>,
    /// The language of the delivered file's default stream (else its
    /// first), as the file spells it: the timeline the edition's own
    /// chapters follow when the listing states no language.
    pub default_language: Option<String>,
}

/// One stream's own chapters, from a delivered file.
#[derive(Debug, Clone)]
pub struct StreamChapters {
    /// The stream's language as the file spells it; `None` when it
    /// states none.
    pub language: Option<String>,
    /// Its chapters.
    pub list: ChapterList,
    /// The stream's running time, in milliseconds, when the file states it.
    pub runtime_ms: Option<u64>,
}

/// The chapters of each language's reading in `tags`, as playback picks
/// it (`ProbedAudioFile::stream_in`): per language, the default stream
/// when it reads in that language, else the first reading in it.
/// Commentary and description tracks are left out, and so is a picked
/// stream with no list (its own, or the file-wide one it is marked as
/// playing), or one that fails the lenient checks.
#[must_use]
pub fn stream_chapters(tags: &TagRecord) -> Vec<StreamChapters> {
    let language = |stream: &bookclerk_tags::AudioStream| {
        stream
            .language
            .as_deref()
            .map(bookclerk_resolve::listing::canonical_language)
    };
    let mut picked: Vec<&bookclerk_tags::AudioStream> = Vec::new();
    let readings = tags
        .streams
        .iter()
        .filter(|stream| stream.role.is_reading());
    // The default first, so it wins its language.
    for stream in readings
        .clone()
        .filter(|stream| stream.is_default)
        .chain(readings.filter(|stream| !stream.is_default))
    {
        if !picked.iter().any(|kept| language(kept) == language(stream)) {
            picked.push(stream);
        }
    }
    picked
        .into_iter()
        .filter_map(|stream| {
            // A stream marked as playing the file-wide list has it as its own.
            let own = if stream.plays_file_chapters {
                &tags.chapters
            } else {
                &stream.chapters
            };
            if own.is_empty() {
                return None;
            }
            let input = own
                .iter()
                .map(|chapter| ChapterInput {
                    title: chapter.title.clone(),
                    start_ms: chapter.start_ms,
                    depth: 0,
                })
                .collect();
            Some(StreamChapters {
                language: stream.language.clone(),
                list: ChapterList::new(input, ChapterCheck::Lenient).ok()?,
                runtime_ms: stream.duration.map(|duration| duration.ms),
            })
        })
        .collect()
}

/// The chapters an M4B packaged from `tags`' file keeps, as `(title, start
/// ms)`: those of the one stream packaging read, made to fit the M4B.
///
/// A file of several streams gives that stream's own list, or the file-wide
/// one when the stream is marked as playing it or when no stream says whose
/// it is. Where the file-wide list belongs to another stream's timeline
/// there is nothing to keep.
///
/// An output split by chapter is cut at these starts, so they cover the
/// audio: the first chapter begins at 0, no two begin together (the first
/// named wins) and none begins at or past the end.
///
/// # Arguments
///
/// * `tags` - The delivered file's tags.
/// * `track` - The stream packaging read ([`bookclerk_media::PackagedM4b`]);
///   only a file of several needs it.
/// * `runtime_ms` - The M4B's running time; `None` when unknown.
///
/// # Returns
///
/// `None` when that stream has no chapters, it is not known which of
/// several was read, or the list fails the lenient checks.
#[must_use]
pub(crate) fn packaged_chapters(
    tags: &TagRecord,
    track: Option<u32>,
    runtime_ms: Option<u64>,
) -> Option<Vec<(String, u64)>> {
    let own = if tags.streams.len() > 1 {
        let read = tags
            .streams
            .iter()
            .find(|stream| Some(stream.track_ref) == track.map(u64::from))?;
        if !read.chapters.is_empty() {
            &read.chapters
        } else if read.plays_file_chapters
            || !tags.streams.iter().any(|other| other.plays_file_chapters)
        {
            &tags.chapters
        } else {
            return None;
        }
    } else {
        &tags.chapters
    };
    let input = own
        .iter()
        .map(|chapter| ChapterInput {
            title: chapter.title.clone(),
            start_ms: chapter.start_ms,
            depth: 0,
        })
        .collect();
    let list = ChapterList::new(input, ChapterCheck::Lenient).ok()?;
    let mut chapters: Vec<_> = list
        .chapters()
        .iter()
        .filter(|chapter| runtime_ms.is_none_or(|end| chapter.start_ms < end))
        .map(|chapter| (chapter.title.clone(), chapter.start_ms))
        .collect();
    chapters.dedup_by_key(|(_, start_ms)| *start_ms);
    chapters.first_mut()?.1 = 0;
    Some(chapters)
}

/// [`packaged_chapters`] of the file at `path`; `None` too when its tags
/// cannot be read, as packaging does not depend on them.
pub(crate) async fn packaged_chapters_of(
    path: &std::path::Path,
    track: Option<u32>,
    runtime_ms: Option<u64>,
) -> Option<Vec<(String, u64)>> {
    let size = tokio::fs::metadata(path).await.ok()?.len();
    let tags = bookclerk_media::pool()
        .read_tags(size, &bookclerk_media::FileRange::new(path))
        .await
        .ok()?;
    packaged_chapters(&tags, track, runtime_ms)
}

/// The language of `tags`' default stream, else its first, as the file
/// spells it.
#[must_use]
pub fn default_language(tags: &TagRecord) -> Option<String> {
    tags.default_stream()
        .or_else(|| tags.streams.first())
        .and_then(|stream| stream.language.clone())
}

/// The file chapter claims one delivered copy makes, under `copy` (its
/// source id).
///
/// A file whose streams carry lists of their own claims each list on the
/// timeline of its stream's language: the one in the edition's language
/// (the listing's, else the default stream's) is the edition's own, every
/// other is that language's. Without per-stream lists, the file-wide
/// list (`wide`) is the edition's own.
///
/// # Arguments
///
/// * `copy` - The copy's source id.
/// * `wide` - The files' chapters as one list, and their running time.
/// * `streams` - The streams' own lists ([`stream_chapters`]).
/// * `listed_language` - The edition's language, when known.
/// * `default_language` - The file's default stream's language.
#[must_use]
pub fn file_chapter_claims(
    copy: &str,
    wide: Option<&(ChapterList, Option<u64>)>,
    streams: &[StreamChapters],
    listed_language: Option<&str>,
    default_language: Option<&str>,
) -> Vec<ChapterClaimWrite> {
    let edition_language = listed_language.or(default_language);
    let claim = |list: &ChapterList, runtime_ms: Option<u64>, language| ChapterClaimWrite {
        source: ChapterSource::File {
            copy: copy.to_owned(),
        },
        list: list.clone(),
        runtime_ms,
        language,
    };
    if streams.is_empty() {
        return wide
            .map(|(list, runtime_ms)| claim(list, *runtime_ms, ChapterLanguage::Edition))
            .into_iter()
            .collect();
    }
    let mut claims: Vec<ChapterClaimWrite> = Vec::new();
    // One list per timeline: the first stream in a language wins it. With
    // the edition's language known, a stream that names its language goes
    // before one that names none, as playback picks the reading tagged in
    // the language it plays. With it unknown every list is the edition's,
    // and the default reading (first in `streams`) is the one that plays.
    let ordered: Vec<&StreamChapters> = if edition_language.is_some() {
        let tagged = streams.iter().filter(|stream| stream.language.is_some());
        let untagged = streams.iter().filter(|stream| stream.language.is_none());
        tagged.chain(untagged).collect()
    } else {
        streams.iter().collect()
    };
    for stream in ordered {
        let language = ChapterLanguage::of_stream(stream.language.as_deref(), edition_language);
        if claims.iter().all(|kept| kept.language != language) {
            claims.push(claim(&stream.list, stream.runtime_ms, language));
        }
    }
    claims
}

impl Delivered {
    /// Bits the embedded cover differs from the store's; `None` unless
    /// both were fingerprinted.
    #[must_use]
    pub(crate) fn cover_distance(&self) -> Option<u32> {
        let (_, embedded) = self.cover.as_ref()?;
        Some((embedded ^ self.store_cover?).count_ones())
    }
}

/// The source id a store delivery is checked and claimed under:
/// `delivery-` and the first 32 hex digits of the SHA-256 of the store's
/// PluginKey and its product id, so the id has a fixed length.
#[must_use]
pub fn delivery_source_id(plugin_key: &str, product_id: &str) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    hasher.update(plugin_key.as_bytes());
    hasher.update([0u8]);
    hasher.update(product_id.as_bytes());
    let hex = hex::encode(hasher.finalize());
    format!(
        "{}{}",
        bookclerk_library::DELIVERY_SOURCE_PREFIX,
        hex.get(..32).unwrap_or(&hex)
    )
}

/// The running time a file's default stream states, else the file's.
fn default_runtime(tags: &TagRecord) -> Option<u64> {
    tags.streams
        .iter()
        .find(|stream| stream.is_default)
        .and_then(|stream| stream.duration)
        .or(tags.duration)
        .map(|duration| duration.ms)
}

/// What `parts` say, as the checks compare it.
///
/// # Arguments
///
/// * `parts` - The book's files in play order, with their tags.
///
/// # Returns
///
/// The facts and the files' chapter list.
#[must_use]
pub fn facts_of(parts: &[FilePart<'_>]) -> (FileFacts, Option<(ChapterList, Option<u64>)>) {
    let chapters = file_chapters(parts);
    let runtime_ms = parts
        .iter()
        .map(|part| part.tags.and_then(default_runtime))
        .try_fold(0u64, |total, runtime| Some(total.saturating_add(runtime?)))
        .filter(|_| !parts.is_empty());
    let languages = parts
        .iter()
        .filter_map(|part| part.tags)
        .flat_map(|tags| tags.streams.iter().map(|stream| stream.language.clone()))
        .collect();
    let facts = FileFacts {
        runtime_ms,
        chapters: chapters
            .as_ref()
            .map(|(list, _)| {
                list.chapters()
                    .iter()
                    .map(|chapter| Mark::new(chapter.title.clone(), chapter.start_ms))
                    .collect()
            })
            .unwrap_or_default(),
        languages,
    };
    (facts, chapters)
}

/// Fingerprints one image in the confined cover worker and records it.
///
/// # Returns
///
/// The image's SHA-256 and fingerprint; `None` when the worker refused it
/// or could not run. A failed record is logged and the fingerprint still
/// returned.
async fn fingerprint_image(
    media: &bookclerk_media::MediaPool,
    library: &bookclerk_library::LibraryStore,
    bytes: Vec<u8>,
) -> Option<(String, u64)> {
    use sha2::Digest as _;
    if bytes.is_empty() || bytes.len() > bookclerk_cover::MAX_INPUT_BYTES {
        return None;
    }
    let sha = hex::encode(sha2::Sha256::digest(&bytes));
    let set = match media
        .process_cover(bytes, bookclerk_cover::CoverSizes::NONE)
        .await
    {
        Ok(set) => set,
        Err(err) => {
            tracing::debug!(error = %err, "a delivered cover could not be fingerprinted");
            return None;
        }
    };
    let print = bookclerk_library::CoverPrint {
        fingerprint: set.fingerprint.bits(),
        width: set.source_width,
        height: set.source_height,
    };
    if let Err(err) = library.record_cover_fingerprint(&sha, print, None).await {
        tracing::warn!(error = %err, "could not record a cover fingerprint");
    }
    Some((sha, print.fingerprint))
}

/// The bytes of the embedded cover of `record`, read from `path` at its
/// span, when the cover worker could read it; `None` when there is none,
/// it is too large, it lies inside an unsynchronised ID3 tag, or its bytes
/// no longer match.
async fn embedded_cover_bytes(
    path: &std::path::Path,
    record: Option<&TagRecord>,
) -> Option<Vec<u8>> {
    use bookclerk_media::RangeSource as _;
    use sha2::Digest as _;
    let cover = record.and_then(|record| record.cover.as_ref())?;
    let readable = matches!(
        cover.format,
        bookclerk_tags::PictureFormat::Jpeg
            | bookclerk_tags::PictureFormat::Png
            | bookclerk_tags::PictureFormat::Webp
    );
    let small = usize::try_from(cover.len).is_ok_and(|len| len <= bookclerk_cover::MAX_INPUT_BYTES);
    let (Some(span), true, true) = (cover.span, readable, small) else {
        return None;
    };
    let bytes = bookclerk_media::FileRange::new(path)
        .read_range(span)
        .await
        .ok()?;
    (sha2::Sha256::digest(&bytes).as_slice() == cover.sha256.0.as_slice()).then_some(bytes)
}

/// The bytes of an image file the cover worker could read: `None` when it
/// cannot be read or is over [`bookclerk_cover::MAX_INPUT_BYTES`], which is
/// checked before anything is read.
async fn cover_file_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt as _;
    let limit = u64::try_from(bookclerk_cover::MAX_INPUT_BYTES).ok()?;
    let file = tokio::fs::File::open(path).await.ok()?;
    if file.metadata().await.ok()?.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    // Bounded even if the file grows after the size check.
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    (bytes.len() <= bookclerk_cover::MAX_INPUT_BYTES).then_some(bytes)
}

/// Fingerprints the first embedded cover among `records` the confined
/// cover worker can decode, and records the fingerprint. A cover that
/// cannot be read or decoded is passed over for the next file's.
///
/// # Arguments
///
/// * `media` - The media pool the cover worker runs in.
/// * `library` - Where the fingerprint is recorded.
/// * `paths` - The files `records` were read from, in the same order.
/// * `records` - What the tag reader found in each file.
///
/// # Returns
///
/// The picture's SHA-256 and fingerprint; `None` when no file carries a
/// cover the worker can read.
pub async fn embedded_cover_print(
    media: &bookclerk_media::MediaPool,
    library: &bookclerk_library::LibraryStore,
    paths: &[&std::path::Path],
    records: &[Option<TagRecord>],
) -> Option<(String, u64)> {
    for (path, record) in paths.iter().zip(records) {
        let Some(bytes) = embedded_cover_bytes(path, record.as_ref()).await else {
            continue;
        };
        if let Some(print) = fingerprint_image(media, library, bytes).await {
            return Some(print);
        }
    }
    None
}

/// Reads what a store's delivered files say: their tags, chapters,
/// stream languages and embedded cover, and the fingerprint of the cover
/// the store sent beside them. Covers are fingerprinted in the confined
/// cover worker and recorded. Best effort: a file the tag reader cannot
/// read says nothing.
///
/// # Arguments
///
/// * `media` - The media pool the tag reader and cover worker run in.
/// * `library` - Where cover fingerprints are recorded.
/// * `paths` - The delivered audio files, in play order.
/// * `store_cover` - The cover image file the store sent, if any.
/// * `source_id` - The delivery's source id ([`delivery_source_id`]).
pub(crate) async fn read_delivered(
    media: &bookclerk_media::MediaPool,
    library: &bookclerk_library::LibraryStore,
    paths: &[&std::path::Path],
    store_cover: Option<&std::path::Path>,
    source_id: String,
) -> Delivered {
    let mut records = Vec::with_capacity(paths.len());
    for path in paths {
        let record = match tokio::fs::metadata(path).await {
            Ok(meta) => media
                .read_tags(meta.len(), &bookclerk_media::FileRange::new(path))
                .await
                .ok(),
            Err(_) => None,
        };
        records.push(record);
    }
    let names: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let parts: Vec<FilePart<'_>> = names
        .iter()
        .zip(&records)
        .map(|(path, tags)| FilePart {
            path,
            tags: tags.as_ref(),
        })
        .collect();
    let (facts, chapters) = facts_of(&parts);
    let cover = embedded_cover_print(media, library, paths, &records).await;
    let store_cover = match store_cover {
        Some(path) => match cover_file_bytes(path).await {
            Some(bytes) => fingerprint_image(media, library, bytes)
                .await
                .map(|(_, print)| print),
            None => None,
        },
        None => None,
    };
    let (stream_chapters, default_language) = match records.as_slice() {
        [Some(only)] => (stream_chapters(only), default_language(only)),
        _ => (Vec::new(), None),
    };
    Delivered {
        source_id,
        facts,
        chapters,
        cover,
        store_cover,
        stream_chapters,
        default_language,
    }
}

#[cfg(test)]
mod tests {
    use bookclerk_tags::fixtures::{tagged_m4b, tagged_mp3};
    use bookclerk_tags::read_all;

    use super::*;

    /// The tags of `bytes` as the reader finds them.
    fn tags(bytes: &[u8]) -> TagRecord {
        read_all(bytes).expect("a fixture reads")
    }

    /// Marks titled `titles`, ten minutes apart.
    fn marks(titles: &[&str]) -> Vec<Mark> {
        titles
            .iter()
            .zip(0u64..)
            .map(|(title, n)| Mark::new(*title, n * 600_000))
            .collect()
    }

    #[test]
    fn a_reading_tagged_in_the_editions_language_wins_over_an_untagged_one() {
        let stream = |language: Option<&str>, title: &str| StreamChapters {
            language: language.map(str::to_owned),
            list: ChapterList::new(
                vec![ChapterInput {
                    title: title.to_owned(),
                    start_ms: 0,
                    depth: 0,
                }],
                ChapterCheck::Lenient,
            )
            .expect("a list"),
            runtime_ms: None,
        };
        // The untagged default comes first, as `stream_chapters` lists it.
        let streams = [
            stream(None, "Untagged"),
            stream(Some("eng"), "English"),
            stream(Some("deu"), "German"),
        ];
        let claims = file_chapter_claims("delivery-1", None, &streams, Some("en"), None);
        assert_eq!(claims.len(), 2);
        let edition = claims
            .iter()
            .find(|claim| claim.language == ChapterLanguage::Edition)
            .expect("the edition's own");
        assert_eq!(edition.list.chapters()[0].title, "English");
        // With no English reading tagged, the untagged one is the edition's.
        let claims = file_chapter_claims("delivery-1", None, &streams[..1], Some("en"), None);
        assert_eq!(claims[0].list.chapters()[0].title, "Untagged");
        // With the edition's language unknown every list is the edition's,
        // and the untagged default (the reading that plays) keeps it.
        let claims = file_chapter_claims(
            "delivery-1",
            None,
            &[stream(None, "Untagged"), stream(Some("deu"), "German")],
            None,
            None,
        );
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].language, ChapterLanguage::Edition);
        assert_eq!(claims[0].list.chapters()[0].title, "Untagged");
    }

    #[test]
    fn packaging_keeps_the_chapters_of_the_stream_it_reads() {
        use bookclerk_tags::fixtures::{
            multitrack_m4b_sharing_chapters, multitrack_m4b_with_chapters, FixtureTrack,
        };
        let titles = |tags: &TagRecord, track| {
            packaged_chapters(tags, track, None)
                .map(|list| list.into_iter().map(|(title, _)| title).collect::<Vec<_>>())
        };
        let record = tags(&tagged_mp3());
        let kept = packaged_chapters(&record, None, None).expect("the fixture has chapters");
        assert_eq!(kept.len(), record.chapters.len());
        assert_eq!(kept[0].1, record.chapters[0].start_ms);
        let mut bare = record;
        bare.chapters.clear();
        assert_eq!(titles(&bare, None), None);

        let track = |id, enabled| FixtureTrack {
            id,
            enabled,
            alt_group: 0,
            language: *b"eng",
            extended_language: None,
            name: None,
            dash_role: None,
            duration_ms: 1_000,
            btrt_bits: None,
        };
        let tracks = [track(1, false), track(2, true)];
        let both = tags(&multitrack_m4b_with_chapters(
            &tracks,
            &[(1, &[("First", 0)]), (2, &[("Second", 0)])],
        ));
        assert_eq!(titles(&both, Some(1)), Some(vec!["First".to_string()]));
        assert_eq!(titles(&both, Some(2)), Some(vec!["Second".to_string()]));
        assert_eq!(titles(&both, None), None, "which was read is not known");
        let shared = tags(&multitrack_m4b_sharing_chapters(&tracks, &[("Both", 0)]));
        assert_eq!(titles(&shared, Some(1)), Some(vec!["Both".to_string()]));
        // Only the other stream has a list: it is not this one's timeline.
        let other = tags(&multitrack_m4b_with_chapters(
            &tracks,
            &[(2, &[("Second", 0)])],
        ));
        assert_eq!(titles(&other, Some(1)), None);
    }

    /// A split cuts at these starts, so they must cover the audio and name
    /// no cut without any.
    #[test]
    fn packaged_chapters_cover_the_audio() {
        let mut record = tags(&tagged_mp3());
        let list = |starts: &[u64]| {
            starts
                .iter()
                .map(|&start_ms| bookclerk_tags::Chapter {
                    title: format!("At {start_ms}"),
                    start_ms,
                })
                .collect::<Vec<_>>()
        };
        let kept = |record: &TagRecord| {
            packaged_chapters(record, None, Some(9_000)).map(|chapters| {
                chapters
                    .into_iter()
                    .map(|(title, start)| format!("{title}={start}"))
                    .collect::<Vec<_>>()
            })
        };
        record.chapters = list(&[3_000, 6_000, 6_000, 9_000, 12_000]);
        assert_eq!(
            kept(&record).unwrap(),
            ["At 3000=0", "At 6000=6000"],
            "the opening belongs to the first chapter"
        );
        record.chapters = list(&[9_000]);
        assert_eq!(kept(&record), None, "none begins inside the audio");
    }

    #[test]
    fn a_single_file_gives_its_own_chapters_and_running_time() {
        let record = tags(&tagged_m4b());
        assert!(!record.chapters.is_empty(), "the fixture has chapters");
        let (list, runtime) = file_chapters(&[FilePart {
            path: "Book/Book.m4b",
            tags: Some(&record),
        }])
        .expect("a list");
        assert_eq!(list.chapters().len(), record.chapters.len());
        assert_eq!(list.chapters()[0].title, record.chapters[0].title);
        assert_eq!(runtime, record.duration.map(|d| d.ms));
    }

    #[test]
    fn later_files_are_shifted_and_a_file_without_chapters_is_named() {
        let with = tags(&tagged_m4b());
        let mut without = tags(&tagged_mp3());
        without.chapters.clear();
        let first_ms = with.duration.expect("the fixture states a duration").ms;
        let (list, _) = file_chapters(&[
            FilePart {
                path: "Book/01 Opening.m4b",
                tags: Some(&with),
            },
            FilePart {
                path: "Book/02 Ending.mp3",
                tags: Some(&without),
            },
        ])
        .expect("a list");
        let last = list.chapters().last().expect("chapters");
        assert_eq!(last.title, "02 Ending");
        assert_eq!(last.start_ms, first_ms);
    }

    #[test]
    fn no_chapters_anywhere_or_an_unplaceable_file_gives_no_list() {
        let mut bare = tags(&tagged_mp3());
        bare.chapters.clear();
        let part = FilePart {
            path: "a.mp3",
            tags: Some(&bare),
        };
        assert!(file_chapters(&[part, part]).is_none());
        assert!(file_chapters(&[]).is_none());
        let with = tags(&tagged_m4b());
        let mut timeless = tags(&tagged_m4b());
        timeless.duration = None;
        let unplaceable = [
            FilePart {
                path: "a.m4b",
                tags: Some(&timeless),
            },
            FilePart {
                path: "b.m4b",
                tags: Some(&with),
            },
        ];
        assert!(file_chapters(&unplaceable).is_none());
        let unread = [
            FilePart {
                path: "a.m4b",
                tags: Some(&with),
            },
            FilePart {
                path: "b.mp3",
                tags: None,
            },
        ];
        let (list, runtime) = file_chapters(&unread).expect("the last file needs no length");
        assert_eq!(list.chapters().last().map(|c| c.title.as_str()), Some("b"));
        assert_eq!(runtime, None);
    }

    #[test]
    fn a_file_title_drops_the_folder_and_extension() {
        assert_eq!(file_title("A/B/03 Part.mp3"), "03 Part");
        assert_eq!(file_title("plain"), "plain");
        assert_eq!(file_title(".hidden"), ".hidden");
    }

    #[tokio::test]
    async fn delivered_files_give_their_chapters_cover_and_languages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.m4b");
        std::fs::write(&path, tagged_m4b()).unwrap();
        let library = bookclerk_library::LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let media = bookclerk_codecs::in_process_pool();
        let source = delivery_source_id("plugin:libro", "123");
        let delivered =
            read_delivered(&media, &library, &[path.as_path()], None, source.clone()).await;
        assert_eq!(delivered.source_id, source);
        assert!(source.starts_with("delivery-") && source.len() == 41);
        let record = tags(&tagged_m4b());
        let (list, runtime) = delivered
            .chapters
            .clone()
            .expect("the fixture has chapters");
        assert_eq!(list.chapters().len(), record.chapters.len());
        assert_eq!(runtime, record.duration.map(|d| d.ms));
        assert_eq!(delivered.facts.runtime_ms, default_runtime(&record));
        assert_eq!(delivered.facts.languages.len(), record.streams.len());
        assert_eq!(delivered.store_cover, None);
        assert_eq!(delivered.cover_distance(), None);
    }

    #[test]
    fn nothing_to_compare_is_inconclusive() {
        let verdict = check_evidence(&FileFacts::default(), &Expected::default());
        assert_eq!(verdict.verdict, Verdict::Inconclusive);
        assert!(verdict.reasons.is_empty());
    }

    #[test]
    fn a_running_time_disagrees_only_past_both_tolerances() {
        let hour = 3_600_000;
        let expected = Expected {
            runtimes_ms: vec![10 * hour],
            ..Expected::default()
        };
        let at = |runtime_ms| {
            check_evidence(
                &FileFacts {
                    runtime_ms: Some(runtime_ms),
                    ..FileFacts::default()
                },
                &expected,
            )
            .verdict
        };
        // 2% of ten hours is twelve minutes.
        assert_eq!(at(10 * hour + 11 * 60_000), Verdict::Consistent);
        assert_eq!(at(10 * hour + 13 * 60_000), Verdict::Mismatch);
        // A short book: 90 s off is more than 2% but within a minute is not.
        let short = Expected {
            runtimes_ms: vec![600_000],
            ..Expected::default()
        };
        let facts = |runtime_ms| FileFacts {
            runtime_ms: Some(runtime_ms),
            ..FileFacts::default()
        };
        assert_eq!(
            check_evidence(&facts(650_000), &short).verdict,
            Verdict::Consistent
        );
        assert_eq!(
            check_evidence(&facts(700_000), &short).reasons,
            vec![MismatchReason::Runtime]
        );
        // Agreeing with either source is enough.
        let two = Expected {
            runtimes_ms: vec![600_000, 10 * hour],
            ..Expected::default()
        };
        assert_eq!(
            check_evidence(&facts(10 * hour), &two).verdict,
            Verdict::Consistent
        );
    }

    #[test]
    fn a_layout_disagrees_when_starts_and_counts_both_do() {
        let files = marks(&["a", "b", "c", "d", "e", "f"]);
        let shifted: Vec<Mark> = files
            .iter()
            .map(|mark| Mark::new(mark.title.clone(), mark.start_ms + 5_000))
            .collect();
        let facts = FileFacts {
            chapters: files.clone(),
            ..FileFacts::default()
        };
        let against = |list: Vec<Mark>| {
            check_evidence(
                &facts,
                &Expected {
                    chapter_lists: vec![list],
                    ..Expected::default()
                },
            )
        };
        // Starts off but the count matches: the titles still agree.
        assert_eq!(against(shifted.clone()).verdict, Verdict::Consistent);
        // Starts off and three chapters fewer.
        let fewer: Vec<Mark> = shifted.into_iter().take(3).collect();
        assert!(against(fewer)
            .reasons
            .contains(&MismatchReason::ChapterLayout));
        // A one-chapter list is not compared.
        assert_eq!(
            against(marks(&["Whole book"])).verdict,
            Verdict::Inconclusive
        );
    }

    #[test]
    fn titles_are_compared_only_when_both_lists_have_real_ones() {
        let real = marks(&["The Boy Who Lived", "The Vanishing Glass", "Letters"]);
        let other = marks(&["Arrival", "Departure", "Return"]);
        let numbered = marks(&["Chapter 1", "Chapter 2", "Chapter 3"]);
        let facts = FileFacts {
            chapters: real.clone(),
            ..FileFacts::default()
        };
        let against = |list: Vec<Mark>| {
            check_evidence(
                &facts,
                &Expected {
                    chapter_lists: vec![list],
                    ..Expected::default()
                },
            )
        };
        assert_eq!(against(other).reasons, vec![MismatchReason::ChapterTitles]);
        // Same layout, generic titles: only the layout compared.
        assert_eq!(against(numbered).verdict, Verdict::Consistent);
        let punctuated = marks(&["the boy who lived!", "The Vanishing Glass", "LETTERS"]);
        assert_eq!(against(punctuated).verdict, Verdict::Consistent);
        assert!(is_generic("Part IV"));
        assert!(is_generic("03"));
        assert!(!is_generic("Chapter 1: The Boy Who Lived"));
    }

    #[test]
    fn a_language_disagrees_only_when_streams_state_another() {
        let expected = Expected {
            language: Some("en".into()),
            ..Expected::default()
        };
        let with = |languages: Vec<Option<&str>>| {
            check_evidence(
                &FileFacts {
                    languages: languages
                        .into_iter()
                        .map(|language| language.map(str::to_owned))
                        .collect(),
                    ..FileFacts::default()
                },
                &expected,
            )
        };
        assert_eq!(with(vec![Some("eng")]).verdict, Verdict::Consistent);
        assert_eq!(with(vec![Some("en-GB")]).verdict, Verdict::Consistent);
        assert_eq!(
            with(vec![Some("ger"), Some("eng")]).verdict,
            Verdict::Consistent
        );
        assert_eq!(
            with(vec![Some("deu")]).reasons,
            vec![MismatchReason::Language]
        );
        assert_eq!(with(vec![None, Some("und")]).verdict, Verdict::Inconclusive);
        // A code the normalizer keeps as three letters is not judged.
        assert_eq!(with(vec![Some("ces")]).verdict, Verdict::Inconclusive);
    }

    #[test]
    fn a_cover_disagrees_past_the_different_threshold() {
        let with = |distance| {
            check_evidence(
                &FileFacts::default(),
                &Expected {
                    cover_distance: Some(distance),
                    ..Expected::default()
                },
            )
        };
        assert_eq!(with(20).verdict, Verdict::Consistent);
        assert_eq!(with(21).reasons, vec![MismatchReason::Cover]);
    }

    #[test]
    fn every_reason_and_verdict_has_a_stored_spelling() {
        let spelled: std::collections::HashSet<&str> = MismatchReason::ALL
            .iter()
            .map(|reason| reason.as_str())
            .collect();
        assert_eq!(spelled.len(), MismatchReason::ALL.len());
        assert_eq!(Verdict::Mismatch.as_str(), "mismatch");
    }
}
