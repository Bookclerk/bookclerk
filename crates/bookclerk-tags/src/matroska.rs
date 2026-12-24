//! Matroska and WebM files (`.mka`, `.mkv`, `.webm`): the segment's
//! `Info`, `Tracks`, `Chapters`, `Attachments` and `Tags`.
//!
//! A Matroska file is a tree of EBML elements, each an id, a size and a
//! body. The reader walks the segment's top-level elements up to the first
//! `Cluster` (where the audio starts) and follows the `SeekHead` index to
//! the ones a muxer wrote after the audio, usually `Tags` and `Cues`. It
//! reads each wanted element whole, within a cap, and never the clusters.
//!
//! Every audio `TrackEntry` is a stream: Matroska marks no alternative
//! groups, so the tracks' flags (`FlagDefault`, `FlagOriginal`,
//! `FlagCommentary`, `FlagVisualImpaired`) and languages tell them apart.
//! The stream id is the track's `TrackNumber`, the id a demuxer (and
//! Symphonia) gives the track. Chapters come from the default ordinary
//! edition; a chapter tied to tracks (`ChapterTrack`) applies to those
//! alone, and a chapter titled in several languages gives each stream the
//! title in its own language.

use crate::cache::{Miss, Source, Step};
use crate::text::{usable_language, utf8, RecordBuilder};
use crate::{
    AudioCodec, AudioFormat, AudioStream, ByteSpan, ChapterSource, Container, Duration,
    DurationPrecision, StreamRole, TagError, TagField, TagRecord, MAX_DURATION_MS,
    MAX_SAMPLE_RATE_HZ, MAX_STREAMS,
};

/// Container name in errors.
const NAME: &str = "Matroska";

/// Most top-level elements walked before the first cluster.
const MAX_TOP_LEVEL: usize = 256;

/// Most `SeekHead` elements read (a muxer writes one at the start and may
/// write a second at the end).
const MAX_SEEK_HEADS: usize = 4;
/// Most distinct languages kept from one track or chapter title.
const MAX_LANGUAGES_NAMED: usize = 8;
/// Most titles kept from one chapter, one per language as a rule.
const MAX_DISPLAYS: usize = 16;
/// Most top-level `Tags` elements read; a segment may hold several (an
/// encoder's statistics, then the book's tags), and more are left out.
const MAX_TAGS_ELEMENTS: usize = 4;

/// Largest EBML header body read.
const MAX_EBML_HEADER: u64 = 4 * 1024;

/// Largest `SeekHead` body read.
const MAX_SEEK_HEAD: u64 = 64 * 1024;

/// Largest `Info` body read.
const MAX_INFO: u64 = 64 * 1024;

/// Largest `Tracks` body read.
const MAX_TRACKS: u64 = 1024 * 1024;

/// Largest `Chapters` or `Tags` body read.
const MAX_CHAPTERS_OR_TAGS: u64 = 4 * 1024 * 1024;

/// Largest `Attachments` body read, for the cover inside it.
const MAX_ATTACHMENTS: u64 = 8 * 1024 * 1024;

/// Deepest chapter nesting walked.
const MAX_CHAPTER_DEPTH: usize = 4;

/// Bytes enough for any element header: a four-byte id and an eight-byte
/// size.
const HEADER_BYTES: u64 = 12;

/// The EBML header.
const EBML: u32 = 0x1A45_DFA3;
/// `DocType` in the EBML header.
const DOC_TYPE: u32 = 0x4282;
/// The segment, holding everything else.
const SEGMENT: u32 = 0x1853_8067;
/// An index of top-level element positions.
const SEEK_HEAD: u32 = 0x114D_9B74;
/// One index entry.
const SEEK: u32 = 0x4DBB;
/// The id an index entry points at.
const SEEK_ID: u32 = 0x53AB;
/// Its position, from the start of the segment's body.
const SEEK_POSITION: u32 = 0x53AC;
/// Segment information.
const INFO: u32 = 0x1549_A966;
/// Nanoseconds per timestamp unit.
const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
/// Segment duration, in timestamp units, as a float.
const INFO_DURATION: u32 = 0x4489;
/// Segment title.
const INFO_TITLE: u32 = 0x7BA9;
/// The track list.
const TRACKS: u32 = 0x1654_AE6B;
/// One track.
const TRACK_ENTRY: u32 = 0xAE;
/// The track's number, as blocks name it.
const TRACK_NUMBER: u32 = 0xD7;
/// The track's unique id, as chapters and tags name it.
const TRACK_UID: u32 = 0x73C5;
/// The track's kind (2 for audio).
const TRACK_TYPE: u32 = 0x83;
/// Whether the track may play (default 1).
const FLAG_ENABLED: u32 = 0xB9;
/// Whether a player picks it by default (default 1).
const FLAG_DEFAULT: u32 = 0x88;
/// An audio description for visually impaired listeners.
const FLAG_VISUAL_IMPAIRED: u32 = 0x55AC;
/// The original language of the content.
const FLAG_ORIGINAL: u32 = 0x55AE;
/// Commentary.
const FLAG_COMMENTARY: u32 = 0x55AF;
/// The track's name.
const TRACK_NAME: u32 = 0x536E;
/// ISO 639-2 language (default `eng`).
const LANGUAGE: u32 = 0x22_B59C;
/// BCP 47 language, which wins over [`LANGUAGE`].
const LANGUAGE_BCP47: u32 = 0x22_B59D;
/// The codec id (`A_AAC`, `A_OPUS`, ...).
const CODEC_ID: u32 = 0x86;
/// The codec's private data.
const CODEC_PRIVATE: u32 = 0x63A2;
/// Audio settings.
const AUDIO: u32 = 0xE1;
/// Sampling frequency, as a float.
const SAMPLING_FREQUENCY: u32 = 0xB5;
/// Output sampling frequency (HE-AAC's doubled rate), as a float.
const OUTPUT_SAMPLING_FREQUENCY: u32 = 0x78B5;
/// Channels.
const CHANNELS: u32 = 0x9F;
/// A block group of audio: the walk stops here.
const CLUSTER: u32 = 0x1F43_B675;
/// The chapter list.
const CHAPTERS: u32 = 0x1043_A770;
/// One edition of the chapters.
const EDITION_ENTRY: u32 = 0x45B9;
/// The edition is hidden.
const EDITION_FLAG_HIDDEN: u32 = 0x45BD;
/// The edition plays by default.
const EDITION_FLAG_DEFAULT: u32 = 0x45DB;
/// The edition reorders the timeline (ordered chapters).
const EDITION_FLAG_ORDERED: u32 = 0x45DD;
/// One chapter.
const CHAPTER_ATOM: u32 = 0xB6;
/// Its start, in nanoseconds.
const CHAPTER_TIME_START: u32 = 0x91;
/// The chapter is hidden.
const CHAPTER_FLAG_HIDDEN: u32 = 0x98;
/// The chapter is enabled (default 1).
const CHAPTER_FLAG_ENABLED: u32 = 0x4598;
/// The tracks a chapter applies to.
const CHAPTER_TRACK: u32 = 0x8F;
/// One of them, by `TrackUID`.
const CHAPTER_TRACK_UID: u32 = 0x89;
/// One title of the chapter.
const CHAPTER_DISPLAY: u32 = 0x80;
/// The title.
const CHAP_STRING: u32 = 0x85;
/// An ISO 639-2 language of the title (default `eng`).
const CHAP_LANGUAGE: u32 = 0x437C;
/// A BCP 47 language of the title, which wins over [`CHAP_LANGUAGE`].
const CHAP_LANGUAGE_BCP47: u32 = 0x437D;
/// Attached files.
const ATTACHMENTS: u32 = 0x1941_A469;
/// One attached file.
const ATTACHED_FILE: u32 = 0x61A7;
/// Its name.
const FILE_NAME: u32 = 0x466E;
/// Its media type.
const FILE_MEDIA_TYPE: u32 = 0x4660;
/// Its bytes.
const FILE_DATA: u32 = 0x465C;
/// The tag list.
const TAGS: u32 = 0x1254_C367;
/// One tag: targets and simple tags.
const TAG: u32 = 0x7373;
/// What a tag describes.
const TARGETS: u32 = 0x63C0;
/// The level it describes (50, the album or book, by default).
const TARGET_TYPE_VALUE: u32 = 0x68CA;
/// A track it describes, by `TrackUID`.
const TAG_TRACK_UID: u32 = 0x63C5;
/// An edition it describes.
const TAG_EDITION_UID: u32 = 0x63C9;
/// A chapter it describes.
const TAG_CHAPTER_UID: u32 = 0x63C4;
/// An attachment it describes.
const TAG_ATTACHMENT_UID: u32 = 0x63C6;
/// One name and value.
const SIMPLE_TAG: u32 = 0x67C8;
/// The name.
const TAG_NAME: u32 = 0x45A3;
/// The value, as text.
const TAG_STRING: u32 = 0x4487;

/// `TrackType` of an audio track.
const AUDIO_TRACK: u64 = 2;

/// The book (album) level of a tag's target.
const ALBUM_LEVEL: u64 = 50;

/// A malformed-Matroska failure.
fn malformed(detail: &'static str) -> Miss {
    Miss::Fail(TagError::Malformed {
        container: NAME,
        detail,
    })
}

/// An element header: its id, the size of its body (`None` when the
/// muxer left it unknown) and the header's own length.
#[derive(Debug, Clone, Copy)]
struct Header {
    /// The element id, marker bits included as the specification writes
    /// ids.
    id: u32,
    /// The body's size in bytes; `None` for an unknown size.
    size: Option<u64>,
    /// Bytes of id and size.
    len: u64,
}

/// The length of the variable-size integer whose first byte is `first`,
/// at most `max` bytes.
fn vint_len(first: u8, max: u32) -> Option<usize> {
    let len = first.leading_zeros() + 1;
    (len <= max).then(|| usize::try_from(len).ok()).flatten()
}

/// Reads the element header at the start of `bytes`.
///
/// # Returns
///
/// `None` when the bytes do not start with a well-formed header (an id of
/// one to four bytes, a size of one to eight).
fn header(bytes: &[u8]) -> Option<Header> {
    let id_len = vint_len(*bytes.first()?, 4)?;
    let id = bytes
        .get(..id_len)?
        .iter()
        .fold(0u32, |id, &byte| (id << 8) | u32::from(byte));
    let size_bytes = bytes.get(id_len..)?;
    let size_len = vint_len(*size_bytes.first()?, 8)?;
    let raw = size_bytes.get(..size_len)?;
    // The first byte's highest set bit marks the length; the bits below
    // it start the value (none for an eight-byte size).
    let mask = if size_len >= 8 { 0 } else { 0xFFu8 >> size_len };
    let value = raw[1..]
        .iter()
        .fold(u64::from(raw[0] & mask), |value, &byte| {
            (value << 8) | u64::from(byte)
        });
    let bits = u32::try_from(size_len * 7).ok()?;
    let unknown = value == (1u64 << bits) - 1;
    Some(Header {
        id,
        size: (!unknown).then_some(value),
        len: u64::try_from(id_len + size_len).ok()?,
    })
}

/// A child element: its id, its body and where the body starts within
/// the parent's body.
type Located<'a> = (u32, &'a [u8], usize);

/// The children of a master element's body, as (id, body, offset of the
/// body within `body`) triples.
///
/// # Errors
///
/// A malformed failure when a child's header is broken, its size is
/// unknown, or its body runs past the parent's.
fn children_at(body: &[u8]) -> Step<Vec<Located<'_>>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < body.len() {
        let rest = &body[at..];
        let Some(head) = header(rest) else {
            return Err(malformed("broken element header"));
        };
        let size = head
            .size
            .ok_or_else(|| malformed("unknown size inside an element"))?;
        let start = usize::try_from(head.len).map_err(|_| malformed("element header"))?;
        let end = usize::try_from(size)
            .ok()
            .and_then(|size| start.checked_add(size))
            .filter(|&end| end <= rest.len())
            .ok_or_else(|| malformed("element runs past its parent"))?;
        out.push((head.id, &rest[start..end], at + start));
        at += end;
    }
    Ok(out)
}

/// The children of a master element's body, as (id, body) pairs.
///
/// # Errors
///
/// As [`children_at`].
fn children(body: &[u8]) -> Step<Vec<(u32, &[u8])>> {
    Ok(children_at(body)?
        .into_iter()
        .map(|(id, body, _)| (id, body))
        .collect())
}

/// The first child of `body` with id `id`.
fn child<'a>(kids: &[(u32, &'a [u8])], id: u32) -> Option<&'a [u8]> {
    kids.iter()
        .find(|(kid, _)| *kid == id)
        .map(|(_, body)| *body)
}

/// An unsigned integer body (zero to eight big-endian bytes).
fn uint(body: &[u8]) -> Option<u64> {
    (body.len() <= 8).then(|| {
        body.iter()
            .fold(0u64, |value, &byte| (value << 8) | u64::from(byte))
    })
}

/// A float body (zero, four or eight big-endian bytes).
fn float(body: &[u8]) -> Option<f64> {
    match body.len() {
        0 => Some(0.0),
        4 => Some(f64::from(f32::from_be_bytes(body.try_into().ok()?))),
        8 => Some(f64::from_be_bytes(body.try_into().ok()?)),
        _ => None,
    }
}

/// A string body: UTF-8 (ASCII for `string` elements), ending at the
/// first NUL.
fn text(body: &[u8]) -> String {
    let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
    utf8(&body[..end])
}

/// The unsigned integer child `id` of `kids`, or `default`.
fn uint_or(kids: &[(u32, &[u8])], id: u32, default: u64) -> u64 {
    child(kids, id).and_then(uint).unwrap_or(default)
}

/// `value` rounded to a whole number when it is finite and in
/// `0..=max`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    // The range is checked before the cast, so nothing is cut or wraps.
)]
fn whole(value: f64, max: u64) -> Option<u64> {
    #[allow(clippy::cast_precision_loss)]
    let max_f = max as f64;
    (value.is_finite() && (0.0..=max_f).contains(&value)).then(|| value.round() as u64)
}

/// The ISO 639-2/T code for an ISO 639-2/B code (`ger` -> `deu`), which
/// is what MP4 files and the library use; other codes unchanged.
fn terminology_code(code: &str) -> String {
    const PAIRS: [(&str, &str); 20] = [
        ("alb", "sqi"),
        ("arm", "hye"),
        ("baq", "eus"),
        ("bur", "mya"),
        ("chi", "zho"),
        ("cze", "ces"),
        ("dut", "nld"),
        ("fre", "fra"),
        ("geo", "kat"),
        ("ger", "deu"),
        ("gre", "ell"),
        ("ice", "isl"),
        ("mac", "mkd"),
        ("mao", "mri"),
        ("may", "msa"),
        ("per", "fas"),
        ("rum", "ron"),
        ("slo", "slk"),
        ("tib", "bod"),
        ("wel", "cym"),
    ];
    let lower = code.to_ascii_lowercase();
    PAIRS
        .iter()
        .find(|(bibliographic, _)| *bibliographic == lower)
        .map_or(lower, |(_, terminology)| (*terminology).to_owned())
}

/// The language an element's children name. A BCP 47 element, when
/// there is one, takes precedence over the ISO 639-2 one, as the
/// specification says: its first usable tag, or none when it names no
/// determined language (`und`). Without one, the ISO 639-2 code (`eng`
/// when absent, the specification's default).
fn language_of(kids: &[(u32, &[u8])], legacy: u32, bcp47: u32) -> Option<String> {
    if kids.iter().any(|(id, _)| *id == bcp47) {
        return kids
            .iter()
            .filter(|(id, _)| *id == bcp47)
            .map(|(_, body)| text(body))
            .find(|tag| usable_language(tag));
    }
    let code = terminology_code(&child(kids, legacy).map_or_else(|| "eng".to_owned(), text));
    usable_language(&code).then_some(code)
}

/// Every language an element's children name, to match a track against a
/// chapter title: each usable BCP 47 tag it states, or, when it states
/// none, each ISO 639-2 code (the specification has BCP 47 elements
/// replace the legacy ones), as its primary language in one form
/// ([`language_key`]), so a track and a title naming the language in
/// different forms still match.
/// The specification's `eng` default applies only to an element that
/// names its language in neither form, so a title stated only in BCP 47
/// as Spanish never also reads as English. At most
/// [`MAX_LANGUAGES_NAMED`] distinct languages are kept, so matching stays
/// bounded however many an element repeats.
fn languages_named(kids: &[(u32, &[u8])], legacy: u32, bcp47: u32) -> Vec<String> {
    // BCP 47 elements, when present, replace the legacy ones.
    let modern = kids.iter().any(|(id, _)| *id == bcp47);
    let stated = kids
        .iter()
        .filter(|(id, _)| *id == if modern { bcp47 } else { legacy })
        .map(|(_, body)| {
            if modern {
                text(body)
            } else {
                terminology_code(&text(body))
            }
        })
        .filter(|tag| usable_language(tag));
    let mut named: Vec<String> = Vec::new();
    for key in stated.map(|tag| language_key(&tag)) {
        if named.len() >= MAX_LANGUAGES_NAMED {
            break;
        }
        if !named.contains(&key) {
            named.push(key);
        }
    }
    if !kids.iter().any(|(id, _)| *id == bcp47 || *id == legacy) {
        named.push(language_key("eng"));
    }
    named
}

/// A language tag's primary language in one form, so tags naming the same
/// language compare equal whatever their form (`en-US` and `en`, `es-MX`
/// and the ISO 639-2 `spa`): the host's normalization, else the primary
/// subtag in lower case.
fn language_key(tag: &str) -> String {
    bookclerk_resolve::language::normalize_language(tag).unwrap_or_else(|| {
        tag.split('-')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    })
}

/// Where the segment's wanted top-level elements lie: each body's span.
#[derive(Debug, Default)]
struct Found {
    /// `Info`.
    info: Option<ByteSpan>,
    /// `Tracks`.
    tracks: Option<ByteSpan>,
    /// `Chapters`.
    chapters: Option<ByteSpan>,
    /// `Attachments`.
    attachments: Option<ByteSpan>,
    /// Each `Tags` element, at most [`MAX_TAGS_ELEMENTS`].
    tags: Vec<ByteSpan>,
    /// Whether a further distinct `Tags` element was left out.
    tags_left_out: bool,
}

impl Found {
    /// The slot for a unique top-level element `id`, if it is one the
    /// reader wants.
    fn slot(&mut self, id: u32) -> Option<&mut Option<ByteSpan>> {
        match id {
            INFO => Some(&mut self.info),
            TRACKS => Some(&mut self.tracks),
            CHAPTERS => Some(&mut self.chapters),
            ATTACHMENTS => Some(&mut self.attachments),
            _ => None,
        }
    }

    /// Whether a kept `Tags` element starts at `offset`: its body begins
    /// within one header's length after it.
    fn holds_tags_at(&self, offset: u64) -> bool {
        self.tags.iter().any(|span| {
            span.offset
                .checked_sub(offset)
                .is_some_and(|gap| gap > 0 && gap <= HEADER_BYTES)
        })
    }

    /// Whether an index entry for top-level element `id` is worth
    /// following: a unique element not found yet, or any `Tags` (whether
    /// it is one already kept shows only at its header, and one past the
    /// limit marks the record truncated).
    fn wants(&mut self, id: u32) -> bool {
        id == TAGS || self.slot(id).is_some_and(|slot| slot.is_none())
    }

    /// Keeps the top-level element `id` at `body` when the reader wants it:
    /// the first of a unique element, each distinct `Tags` up to the limit
    /// (one past it is noted as left out).
    fn keep(&mut self, id: u32, body: ByteSpan) {
        if id == TAGS {
            if self.tags.contains(&body) {
                return;
            }
            if self.tags.len() < MAX_TAGS_ELEMENTS {
                self.tags.push(body);
            } else {
                self.tags_left_out = true;
            }
        } else if let Some(slot) = self.slot(id) {
            slot.get_or_insert(body);
        }
    }
}

/// Reads the header of the element at `at`.
///
/// # Errors
///
/// [`Miss::Need`] for the bytes, or a malformed failure when they hold no
/// header.
fn header_at(src: &Source<'_>, at: u64) -> Step<Header> {
    let bytes = src.up_to(at, HEADER_BYTES, NAME)?;
    header(bytes).ok_or_else(|| malformed("broken element header"))
}

/// One audio track's facts, as `Tracks` and `Tags` state them.
#[derive(Debug)]
struct Track {
    /// `TrackNumber`, the stream's id.
    number: u64,
    /// `TrackUID`, as chapters and tags name the track.
    uid: Option<u64>,
    /// The stream as the record will hold it.
    stream: AudioStream,
    /// `FlagOriginal`, when stated.
    original: Option<bool>,
    /// Every language the track names (BCP 47 and ISO 639-2), as language
    /// keys, to match chapter titles in either form.
    languages: Vec<String>,
}

/// Reads a Matroska or WebM file. One whose tracks hold no audio reads as a
/// record without streams, as an MP4 does.
///
/// # Errors
///
/// [`TagError::Unsupported`] when the EBML document is not Matroska or
/// WebM, or has no track list; a malformed failure when its structure
/// is broken; [`Miss::Need`] for bytes not supplied yet.
pub(crate) fn read(src: &Source<'_>) -> Step<TagRecord> {
    let ebml = header_at(src, 0)?;
    if ebml.id != EBML {
        return Err(Miss::Fail(TagError::Unsupported));
    }
    let ebml_size = ebml
        .size
        .filter(|&size| size <= MAX_EBML_HEADER)
        .ok_or_else(|| malformed("EBML header size"))?;
    let doc_type = child(&children(src.bytes(ebml.len, ebml_size, NAME)?)?, DOC_TYPE)
        .map(text)
        .unwrap_or_default();
    let container = match doc_type.as_str() {
        "matroska" => Container::Matroska,
        "webm" => Container::Webm,
        _ => return Err(Miss::Fail(TagError::Unsupported)),
    };
    let segment_at = ebml.len + ebml_size;
    let segment = header_at(src, segment_at)?;
    if segment.id != SEGMENT {
        return Err(malformed("no segment after the EBML header"));
    }
    let data_start = segment_at + segment.len;
    // A download cut short still reads up to where it stops.
    let data_end = segment
        .size
        .and_then(|size| data_start.checked_add(size))
        .map_or(src.size, |end| end.min(src.size));

    let mut builder = RecordBuilder::new(container);
    let found = locate(src, data_start, data_end, &mut builder)?;
    let tracks_span = found.tracks.ok_or(Miss::Fail(TagError::Unsupported))?;
    if found.tags_left_out {
        builder.mark_truncated();
    }

    // Every wanted body at once, so they come in one round.
    let capped = |span: Option<ByteSpan>, cap: u64, builder: &mut RecordBuilder| {
        span.filter(|span| {
            let fits = span.len <= cap;
            if !fits {
                builder.mark_truncated();
            }
            fits
        })
    };
    let info_span = capped(found.info, MAX_INFO, &mut builder);
    let chapters_span = capped(found.chapters, MAX_CHAPTERS_OR_TAGS, &mut builder);
    let tags_spans: Vec<ByteSpan> = found
        .tags
        .iter()
        .filter_map(|&span| capped(Some(span), MAX_CHAPTERS_OR_TAGS, &mut builder))
        .collect();
    let attachments_span = capped(found.attachments, MAX_ATTACHMENTS, &mut builder);
    if tracks_span.len > MAX_TRACKS {
        return Err(Miss::Fail(TagError::TooLarge));
    }
    let wanted: Vec<ByteSpan> = [
        Some(tracks_span),
        info_span,
        chapters_span,
        attachments_span,
    ]
    .into_iter()
    .flatten()
    .chain(tags_spans.iter().copied())
    .collect();
    let bodies = src.many(&wanted, NAME)?;
    let body_of = |span: Option<ByteSpan>| {
        span.and_then(|span| wanted.iter().position(|known| *known == span))
            .map(|at| bodies[at])
    };

    let (duration, title) = match body_of(info_span) {
        Some(body) => info(body)?,
        None => (None, None),
    };
    let (mut tracks, more) = audio_tracks(bodies[0], duration)?;
    if more {
        builder.mark_truncated();
    }
    builder.duration = duration;

    // Each `Tags` element in file order: a book-level value the first
    // states stands, and statistics a later one states replace earlier.
    for &span in &tags_spans {
        if let Some(body) = body_of(Some(span)) {
            builder.region(span);
            tags(body, &mut tracks, &mut builder)?;
        }
    }
    if let Some(title) = title.filter(|_| builder.first_value(&TagField::Title).is_none()) {
        // The title is metadata, so its element counts in the digest.
        if let Some(span) = info_span {
            builder.region(span);
        }
        builder.entry(TagField::Title, &title);
    }
    mark_dubs(&mut tracks);
    for track in &tracks {
        builder.stream(track.stream.clone());
    }
    if let (Some(span), Some(body)) = (chapters_span, body_of(chapters_span)) {
        builder.region(span);
        chapters(body, &tracks, &mut builder)?;
    }
    if let (Some(span), Some(body)) = (attachments_span, body_of(attachments_span)) {
        cover(body, span.offset, &mut builder)?;
    }
    builder.finish(src)
}

/// Walks the segment's top-level elements from `data_start` to the first
/// cluster, then follows the `SeekHead` index to the wanted elements not
/// met on the way.
///
/// # Errors
///
/// [`Miss::Need`] for headers not supplied yet; a malformed failure for a
/// broken header or index.
fn locate(
    src: &Source<'_>,
    data_start: u64,
    data_end: u64,
    builder: &mut RecordBuilder,
) -> Step<Found> {
    let mut found = Found::default();
    let mut seek_heads: Vec<ByteSpan> = Vec::new();
    let mut at = data_start;
    for _ in 0..MAX_TOP_LEVEL {
        if at >= data_end {
            break;
        }
        let head = header_at(src, at)?;
        if head.id == CLUSTER {
            break;
        }
        // An element of unknown size other than a cluster ends the walk:
        // nothing says where the next one starts.
        let Some(size) = head.size else { break };
        let body = ByteSpan {
            offset: at + head.len,
            len: size,
        };
        if head.id == SEEK_HEAD {
            seek_heads.push(body);
        } else {
            found.keep(head.id, body);
        }
        at = body
            .end()
            .ok_or_else(|| malformed("element size overflows"))?;
    }

    // Follow the index, a second index it names included, a bounded
    // number of times.
    let mut read_heads = 0;
    while let Some(index) = seek_heads.pop() {
        read_heads += 1;
        if read_heads > MAX_SEEK_HEADS {
            builder.mark_truncated();
            break;
        }
        if index.len > MAX_SEEK_HEAD {
            builder.mark_truncated();
            continue;
        }
        let mut targets: Vec<(u32, u64)> = Vec::new();
        for (id, seek) in children(src.bytes(index.offset, index.len, NAME)?)? {
            if id != SEEK {
                continue;
            }
            let kids = children(seek)?;
            let target = child(&kids, SEEK_ID)
                .and_then(uint)
                .and_then(|id| u32::try_from(id).ok());
            let position = child(&kids, SEEK_POSITION).and_then(uint);
            if let (Some(target), Some(position)) = (target, position) {
                let wanted = target == SEEK_HEAD || found.wants(target);
                // One entry per element, and a bounded number of further
                // indexes, keep each round a handful of spans however
                // many entries the index holds.
                let named = targets.iter().filter(|(id, _)| *id == target).count();
                let room = match target {
                    SEEK_HEAD => named < MAX_SEEK_HEADS,
                    // One past the limit, so a further distinct element
                    // is noted as left out; an entry naming one already
                    // kept or queued takes no slot.
                    TAGS => {
                        !found.tags_left_out
                            && named <= MAX_TAGS_ELEMENTS
                            && data_start.checked_add(position).is_some_and(|offset| {
                                !found.holds_tags_at(offset) && !targets.contains(&(TAGS, offset))
                            })
                    }
                    _ => named == 0,
                };
                if let Some(offset) = data_start.checked_add(position).filter(|_| wanted && room) {
                    if offset < data_end && offset != index.offset {
                        targets.push((target, offset));
                    }
                }
            }
        }
        // The targets' headers in one round.
        let spans: Vec<ByteSpan> = targets
            .iter()
            .map(|&(_, offset)| ByteSpan {
                offset,
                len: HEADER_BYTES.min(src.size - offset),
            })
            .collect();
        let headers = src.many(&spans, NAME)?;
        for ((target, offset), bytes) in targets.into_iter().zip(headers) {
            let Some(head) = header(bytes).filter(|head| head.id == target) else {
                // An index pointing at something else is ignored, as a
                // player would.
                continue;
            };
            let Some(size) = head.size else { continue };
            let body = ByteSpan {
                offset: offset + head.len,
                len: size,
            };
            if target == SEEK_HEAD {
                if !seek_heads.contains(&body) {
                    seek_heads.push(body);
                }
            } else {
                found.keep(target, body);
            }
        }
    }
    found.tags.sort_by_key(|span| span.offset);
    Ok(found)
}

/// The duration and title in an `Info` body.
///
/// # Errors
///
/// A malformed failure for a broken child.
fn info(body: &[u8]) -> Step<(Option<Duration>, Option<String>)> {
    let kids = children(body)?;
    let scale = uint_or(&kids, TIMESTAMP_SCALE, 1_000_000).max(1);
    let duration = child(&kids, INFO_DURATION)
        .and_then(float)
        .and_then(|units| {
            #[allow(clippy::cast_precision_loss)]
            let ns_per_unit = scale as f64;
            whole(units * ns_per_unit / 1_000_000.0, MAX_DURATION_MS)
        })
        .map(|ms| Duration {
            ms,
            precision: DurationPrecision::Exact,
        });
    let title = child(&kids, INFO_TITLE).map(text);
    Ok((duration, title))
}

/// The audio tracks in a `Tracks` body, in file order: at most
/// [`MAX_STREAMS`], the record's limit, so the work on each track's tags
/// and chapters stays bounded; the flag says whether more were left out.
///
/// # Errors
///
/// A malformed failure for a broken child.
fn audio_tracks(body: &[u8], duration: Option<Duration>) -> Step<(Vec<Track>, bool)> {
    let mut tracks = Vec::new();
    for (id, entry) in children(body)? {
        if id != TRACK_ENTRY {
            continue;
        }
        let kids = children(entry)?;
        if uint_or(&kids, TRACK_TYPE, 0) != AUDIO_TRACK {
            continue;
        }
        let number = uint_or(&kids, TRACK_NUMBER, 0);
        if number == 0 || u32::try_from(number).is_err() {
            // Not a track any block can name.
            continue;
        }
        if tracks.iter().any(|track: &Track| track.number == number) {
            // A second entry claiming a number: blocks name the first,
            // which the record keeps, so this one's flags and chapters
            // never stand in for it.
            continue;
        }
        let flag = |id: u32| child(&kids, id).and_then(uint).map(|value| value != 0);
        let codec_id = child(&kids, CODEC_ID).map(text).unwrap_or_default();
        let codec = codec(&codec_id);
        let private = child(&kids, CODEC_PRIVATE).unwrap_or_default();
        let role = if flag(FLAG_COMMENTARY) == Some(true) {
            StreamRole::Commentary
        } else if flag(FLAG_VISUAL_IMPAIRED) == Some(true) {
            StreamRole::Description
        } else {
            StreamRole::Main
        };
        if tracks.len() >= MAX_STREAMS {
            return Ok((tracks, true));
        }
        let languages = languages_named(&kids, LANGUAGE, LANGUAGE_BCP47);
        tracks.push(Track {
            number,
            languages,
            uid: child(&kids, TRACK_UID)
                .and_then(uint)
                .filter(|&uid| uid != 0),
            original: flag(FLAG_ORIGINAL),
            stream: AudioStream {
                track_ref: number,
                language: language_of(&kids, LANGUAGE, LANGUAGE_BCP47),
                name: child(&kids, TRACK_NAME)
                    .map(text)
                    .filter(|name| !name.is_empty()),
                role,
                is_default: flag(FLAG_DEFAULT).unwrap_or(true)
                    && flag(FLAG_ENABLED).unwrap_or(true),
                alt_group: None,
                codec,
                format: format(&kids, codec, &codec_id, private)?,
                bitrate_kbps: None,
                duration,
                chapters: Vec::new(),
                plays_file_chapters: false,
            },
        });
    }
    Ok((tracks, false))
}

/// The codec a Matroska `CodecID` names, when the reader knows it.
fn codec(codec_id: &str) -> Option<AudioCodec> {
    match codec_id {
        id if id.starts_with("A_AAC") => Some(AudioCodec::Aac),
        "A_ALAC" => Some(AudioCodec::Alac),
        "A_FLAC" => Some(AudioCodec::Flac),
        "A_MPEG/L3" | "A_MPEG/L2" | "A_MPEG/L1" => Some(AudioCodec::Mp3),
        "A_OPUS" => Some(AudioCodec::Opus),
        "A_VORBIS" => Some(AudioCodec::Vorbis),
        "A_EAC3" => Some(AudioCodec::Eac3),
        "A_AC4" => Some(AudioCodec::Ac4),
        _ => None,
    }
}

/// Channels, rate and AAC profile from a track's `Audio` settings and
/// codec private data.
///
/// # Errors
///
/// A malformed failure for a broken `Audio` element.
fn format(
    kids: &[(u32, &[u8])],
    codec: Option<AudioCodec>,
    codec_id: &str,
    private: &[u8],
) -> Step<AudioFormat> {
    let mut format = AudioFormat::default();
    if let Some(audio) = child(kids, AUDIO) {
        let audio = children(audio)?;
        let rate = |id: u32| {
            child(&audio, id)
                .and_then(float)
                .and_then(|hz| whole(hz, u64::from(MAX_SAMPLE_RATE_HZ)))
                .and_then(|hz| u32::try_from(hz).ok())
                .filter(|&hz| hz > 0)
        };
        format.sample_rate_hz =
            rate(OUTPUT_SAMPLING_FREQUENCY).or_else(|| rate(SAMPLING_FREQUENCY));
        format.channels = child(&audio, CHANNELS)
            .and_then(uint)
            .and_then(|channels| u8::try_from(channels).ok())
            .filter(|&channels| channels > 0)
            .or(Some(1));
    }
    match codec {
        Some(AudioCodec::Aac) => {
            let mut aac = crate::mp4::aac_format(private, format);
            if aac.aac_profile.is_none() {
                aac.aac_profile = match codec_id {
                    "A_AAC/MPEG4/LC" | "A_AAC/MPEG2/LC" => Some(crate::AacProfile::Lc),
                    "A_AAC/MPEG4/LC/SBR" | "A_AAC/MPEG2/LC/SBR" => Some(crate::AacProfile::He),
                    _ => None,
                };
            }
            format = aac;
        }
        Some(AudioCodec::Flac) => {
            // `fLaC`, a block header, then STREAMINFO.
            if let Some(streaminfo) = private.strip_prefix(b"fLaC").and_then(|rest| rest.get(4..)) {
                let stated = crate::flac::streaminfo_format(streaminfo);
                format.channels = stated.channels.or(format.channels);
                format.sample_rate_hz = stated.sample_rate_hz.or(format.sample_rate_hz);
            }
        }
        Some(AudioCodec::Opus) => {
            // The Opus identification header, as in Ogg: its input rate
            // is the record's rate, as an Ogg Opus file's is; the track's
            // (always 48 kHz, the decoding rate) stands in without one.
            let stated = crate::ogg::head_format(private);
            format.channels = stated.channels.or(format.channels);
            format.sample_rate_hz = stated.sample_rate_hz.or(format.sample_rate_hz);
        }
        Some(
            AudioCodec::Alac
            | AudioCodec::Mp3
            | AudioCodec::Vorbis
            | AudioCodec::Eac3
            | AudioCodec::Ac4,
        )
        | None => {}
    }
    Ok(format)
}

/// Marks a main track as a dub when another track is flagged as the
/// original language and it is flagged as not.
fn mark_dubs(tracks: &mut [Track]) {
    if !tracks.iter().any(|track| track.original == Some(true)) {
        return;
    }
    for track in tracks {
        if track.original == Some(false) && track.stream.role == StreamRole::Main {
            track.stream.role = StreamRole::Dub;
        }
    }
}

/// What a `Tag`'s `Targets` name.
struct Targets {
    /// `TargetTypeValue` (50 when absent).
    level: u64,
    /// The tracks, by `TrackUID`.
    tracks: Vec<u64>,
    /// Whether it names an edition, chapter or attachment.
    other: bool,
}

/// Reads a `Tags` body: book-level tags into entries, and each track's
/// statistics (`BPS`, `DURATION`) into its stream.
///
/// # Errors
///
/// A malformed failure for a broken child.
fn tags(body: &[u8], tracks: &mut [Track], builder: &mut RecordBuilder) -> Step<()> {
    for (id, tag) in children(body)? {
        if id != TAG {
            continue;
        }
        let kids = children(tag)?;
        let targets = match child(&kids, TARGETS) {
            Some(targets) => {
                let targets = children(targets)?;
                Targets {
                    level: uint_or(&targets, TARGET_TYPE_VALUE, ALBUM_LEVEL),
                    tracks: targets
                        .iter()
                        .filter(|(id, _)| *id == TAG_TRACK_UID)
                        .filter_map(|(_, body)| uint(body))
                        .collect(),
                    other: targets.iter().any(|(id, _)| {
                        matches!(*id, TAG_EDITION_UID | TAG_CHAPTER_UID | TAG_ATTACHMENT_UID)
                    }),
                }
            }
            None => Targets {
                level: ALBUM_LEVEL,
                tracks: Vec::new(),
                other: false,
            },
        };
        if targets.other {
            continue;
        }
        // The tracks the tag names, once per tag (UID 0 names every
        // track), however many simple tags it holds.
        let named: Vec<bool> = tracks
            .iter()
            .map(|track| {
                targets
                    .tracks
                    .iter()
                    .any(|&uid| uid == 0 || Some(uid) == track.uid)
            })
            .collect();
        for (id, simple) in kids {
            if id != SIMPLE_TAG {
                continue;
            }
            let simple = children(simple)?;
            let name = child(&simple, TAG_NAME).map(text).unwrap_or_default();
            let Some(value) = child(&simple, TAG_STRING).map(text) else {
                continue;
            };
            let upper = name.to_ascii_uppercase();
            if targets.tracks.is_empty() {
                if let Some(field) = field(&upper, &name, targets.level) {
                    builder.entry(field, &value);
                }
                continue;
            }
            for (track, _) in tracks.iter_mut().zip(&named).filter(|(_, named)| **named) {
                match upper.as_str() {
                    "BPS" => {
                        track.stream.bitrate_kbps = value
                            .trim()
                            .parse::<u64>()
                            .ok()
                            .and_then(|bps| u32::try_from(bps / 1000).ok())
                            .filter(|&kbps| kbps > 0);
                    }
                    "DURATION" => {
                        if let Some(ms) = crate::flac::parse_timestamp(&value) {
                            track.stream.duration = Some(Duration {
                                ms,
                                precision: DurationPrecision::Exact,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// The field a book-level simple tag fills, or `None` for one the record
/// does not keep (a tag about a single part, below the book level).
fn field(upper: &str, name: &str, level: u64) -> Option<TagField> {
    if name.is_empty() {
        return None;
    }
    // Above the book (a collection, a series): only its title is kept, as
    // the grouping.
    if level > ALBUM_LEVEL {
        return (upper == "TITLE").then_some(TagField::Grouping);
    }
    if level < ALBUM_LEVEL {
        return None;
    }
    Some(match upper {
        "TITLE" => TagField::Title,
        "SUBTITLE" => TagField::Subtitle,
        "ARTIST" | "LEAD_PERFORMER" => TagField::Artist,
        "COMPOSER" => TagField::Composer,
        "GENRE" => TagField::Genre,
        "DATE_RELEASED" | "DATE_RECORDED" => TagField::Date,
        "COMMENT" => TagField::Comment,
        "DESCRIPTION" | "SUMMARY" | "SYNOPSIS" => TagField::Description,
        "PUBLISHER" | "LABEL" => TagField::Publisher,
        "COPYRIGHT" => TagField::Copyright,
        "PART_NUMBER" => TagField::Track,
        _ => TagField::Freeform {
            namespace: None,
            name: name.to_owned(),
        },
    })
}

/// One chapter of the chosen edition.
struct Atom {
    /// Start in milliseconds.
    start_ms: u64,
    /// The tracks it applies to, by `TrackUID`; empty for every track.
    tracks: Vec<u64>,
    /// Its titles, each with the languages it is in.
    displays: Vec<(String, Vec<String>)>,
}

impl Atom {
    /// Whether the chapter applies to `track`.
    fn applies_to(&self, track: &Track) -> bool {
        self.tracks.is_empty() || track.uid.is_some_and(|uid| self.tracks.contains(&uid))
    }

    /// The title in one of `languages` (language keys, as
    /// [`languages_named`] gives them), else the first title, else none.
    fn title(&self, languages: &[String]) -> &str {
        self.displays
            .iter()
            .find(|(_, titled)| titled.iter().any(|known| languages.contains(known)))
            .or_else(|| self.displays.first())
            .map_or("", |(title, _)| title.as_str())
    }
}

/// Reads a `Chapters` body: the default ordinary edition's chapters as
/// the default stream hears them, and each other stream's own list where
/// it hears different chapters or titles.
///
/// # Errors
///
/// A malformed failure for a broken child.
fn chapters(body: &[u8], tracks: &[Track], builder: &mut RecordBuilder) -> Step<()> {
    let mut editions = Vec::new();
    for (id, edition) in children(body)? {
        if id != EDITION_ENTRY {
            continue;
        }
        let kids = children(edition)?;
        let flag = |id: u32| uint_or(&kids, id, 0) != 0;
        // An ordered edition plays the segment in another order, so its
        // starts are not this file's timeline.
        if flag(EDITION_FLAG_HIDDEN) || flag(EDITION_FLAG_ORDERED) {
            continue;
        }
        editions.push((flag(EDITION_FLAG_DEFAULT), kids));
    }
    let Some(at) = editions
        .iter()
        .position(|(default, _)| *default)
        .or_else(|| (!editions.is_empty()).then_some(0))
    else {
        return Ok(());
    };
    let mut atoms = Vec::new();
    collect_atoms(&editions[at].1, 0, &mut atoms)?;
    if atoms.is_empty() {
        return Ok(());
    }
    // The default as the record has it: the first held track marked
    // default, else the first held.
    let held = || {
        tracks
            .iter()
            .filter(|track| builder.holds_stream(track.number))
    };
    let default = held()
        .find(|track| track.stream.is_default)
        .or_else(|| held().next());
    let heard = |track: Option<&Track>| -> Vec<(u64, String)> {
        atoms
            .iter()
            .filter(|atom| track.is_none_or(|track| atom.applies_to(track)))
            .map(|atom| {
                let languages = track.map_or(&[][..], |track| track.languages.as_slice());
                (atom.start_ms, atom.title(languages).to_owned())
            })
            .collect()
    };
    let file_wide = heard(default);
    for (start_ms, title) in &file_wide {
        builder.chapter(*start_ms, title);
    }
    builder.chapter_source(ChapterSource::Matroska);
    for track in tracks {
        if !builder.holds_stream(track.number) {
            continue;
        }
        let own = heard(Some(track));
        if own == file_wide && !file_wide.is_empty() {
            builder.stream_plays_file_chapters(track.number);
        } else {
            for (start_ms, title) in &own {
                builder.stream_chapter(track.number, *start_ms, title);
            }
        }
    }
    Ok(())
}

/// Adds the enabled, shown chapters of an edition (or atom) body's
/// `ChapterAtom` children to `atoms`. When the edition holds one chapter
/// with chapters inside it (a book wrapping its chapters), those are read
/// instead.
///
/// # Errors
///
/// A malformed failure for a broken child.
fn collect_atoms(kids: &[(u32, &[u8])], depth: usize, atoms: &mut Vec<Atom>) -> Step<()> {
    let bodies: Vec<&[u8]> = kids
        .iter()
        .filter(|(id, _)| *id == CHAPTER_ATOM)
        .map(|(_, body)| *body)
        .collect();
    if let [only] = bodies.as_slice() {
        let inner = children(only)?;
        // A hidden or disabled chapter hides every chapter inside it.
        if uint_or(&inner, CHAPTER_FLAG_HIDDEN, 0) != 0
            || uint_or(&inner, CHAPTER_FLAG_ENABLED, 1) == 0
        {
            return Ok(());
        }
        if depth < MAX_CHAPTER_DEPTH && inner.iter().any(|(id, _)| *id == CHAPTER_ATOM) {
            return collect_atoms(&inner, depth + 1, atoms);
        }
    }
    for body in bodies {
        let kids = children(body)?;
        if uint_or(&kids, CHAPTER_FLAG_HIDDEN, 0) != 0
            || uint_or(&kids, CHAPTER_FLAG_ENABLED, 1) == 0
        {
            continue;
        }
        let tracks = match child(&kids, CHAPTER_TRACK) {
            Some(track) => children(track)?
                .iter()
                .filter(|(id, _)| *id == CHAPTER_TRACK_UID)
                .filter_map(|(_, body)| uint(body))
                .collect(),
            None => Vec::new(),
        };
        let mut displays = Vec::new();
        for (id, display) in &kids {
            if *id != CHAPTER_DISPLAY {
                continue;
            }
            if displays.len() >= MAX_DISPLAYS {
                break;
            }
            let display = children(display)?;
            let title = child(&display, CHAP_STRING).map(text).unwrap_or_default();
            let languages = languages_named(&display, CHAP_LANGUAGE, CHAP_LANGUAGE_BCP47);
            displays.push((title, languages));
        }
        atoms.push(Atom {
            start_ms: uint_or(&kids, CHAPTER_TIME_START, 0) / 1_000_000,
            tracks,
            displays,
        });
    }
    Ok(())
}

/// Reads the cover from an `Attachments` body whose first byte is at
/// `body_at`: the attachment named `cover.*` (the Matroska convention),
/// else the first picture.
///
/// # Errors
///
/// A malformed failure for a broken child.
fn cover(body: &[u8], body_at: u64, builder: &mut RecordBuilder) -> Step<()> {
    let offset = |at: usize| -> Step<u64> {
        u64::try_from(at)
            .ok()
            .and_then(|at| body_at.checked_add(at))
            .ok_or_else(|| malformed("offset overflows"))
    };
    // (named `cover`, data, data offset in the file, file element span)
    let mut best: Option<(bool, &[u8], u64, ByteSpan)> = None;
    for (id, file, file_at) in children_at(body)? {
        if id != ATTACHED_FILE {
            continue;
        }
        let kids = children_at(file)?;
        let field = |want: u32| kids.iter().find(|(id, ..)| *id == want);
        let media_type = field(FILE_MEDIA_TYPE)
            .map(|(_, body, _)| text(body))
            .unwrap_or_default();
        let name = field(FILE_NAME)
            .map(|(_, body, _)| text(body))
            .unwrap_or_default();
        let Some((_, data, data_at)) = field(FILE_DATA) else {
            continue;
        };
        if !media_type.starts_with("image/") || data.is_empty() {
            continue;
        }
        let named = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem)
            .eq_ignore_ascii_case("cover");
        if best
            .as_ref()
            .is_none_or(|(was_named, ..)| named && !was_named)
        {
            // The element's header sits just before its body; the region
            // takes the body, which holds every field of the file.
            let element = ByteSpan {
                offset: offset(file_at)?,
                len: u64::try_from(file.len()).map_err(|_| malformed("offset overflows"))?,
            };
            best = Some((named, data, offset(file_at + data_at)?, element));
        }
    }
    if let Some((_, data, at, element)) = best {
        builder.region(element);
        let len = u64::try_from(data.len()).map_err(|_| malformed("offset overflows"))?;
        builder.cover(data, Some(ByteSpan { offset: at, len }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{
        ebml, ebml_uint, matroska_audio, two_language_matroska, MkaChapter, MkaFile, MkaTrack,
    };
    use crate::reader::tests::drive;
    use crate::{read_all, PictureFormat};

    /// A one-track file with no chapters, tags or cover.
    fn plain(doc_type: &'static str, tail_metadata: bool) -> MkaFile {
        MkaFile {
            doc_type,
            title: None,
            duration_ms: 1_000.0,
            tracks: vec![MkaTrack::opus(1, "eng")],
            chapters: Vec::new(),
            tags: Vec::new(),
            cover: None,
            tail_metadata,
            split_tags: false,
            extra_tags: 0,
        }
    }

    #[test]
    fn every_audio_track_is_a_stream_with_its_language_role_and_statistics() {
        let file = two_language_matroska();
        let record = drive(&file).expect("reads");
        assert_eq!(record, read_all(&file).expect("reads whole"));
        assert_eq!(record.container, Container::Matroska);
        record
            .validate(u64::try_from(file.len()).expect("fits"))
            .expect("valid");
        let [en, es] = record.streams.as_slice() else {
            panic!("two streams: {:?}", record.streams);
        };
        assert_eq!(
            (en.track_ref, en.language.as_deref(), en.name.as_deref()),
            (1, Some("eng"), Some("English"))
        );
        assert_eq!((es.track_ref, es.language.as_deref()), (2, Some("es-MX")));
        assert!(en.is_default && !es.is_default);
        assert_eq!((en.role, es.role), (StreamRole::Main, StreamRole::Dub));
        assert_eq!(en.codec, Some(AudioCodec::Opus));
        assert_eq!(
            (en.format.channels, en.format.sample_rate_hz),
            (Some(2), Some(48_000))
        );
        assert_eq!((en.bitrate_kbps, es.bitrate_kbps), (Some(64), Some(48)));
        assert_eq!(en.duration.map(|d| d.ms), Some(600_000));
        assert_eq!(es.duration.map(|d| d.ms), Some(660_000));
        assert_eq!(record.duration.map(|d| d.ms), Some(660_000));
    }

    #[test]
    fn a_file_another_muxer_wrote_reads() {
        // ffmpeg's remux of two Ogg Opus tones, a `media_decode` seed: mono
        // English as the default track, stereo Spanish beside it.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/corpus/media_decode/tone_two_tracks.mka");
        let file = std::fs::read(path).expect("seed");
        let record = drive(&file).expect("reads");
        assert_eq!(record, read_all(&file).expect("reads whole"));
        record
            .validate(u64::try_from(file.len()).expect("fits"))
            .expect("valid");
        let [en, es] = record.streams.as_slice() else {
            panic!("two streams: {:?}", record.streams);
        };
        assert_eq!(
            (en.language.as_deref(), es.language.as_deref()),
            (Some("eng"), Some("spa"))
        );
        assert!(en.is_default && !es.is_default);
        assert_eq!(
            (en.codec, es.codec),
            (Some(AudioCodec::Opus), Some(AudioCodec::Opus))
        );
        assert_eq!((en.format.channels, es.format.channels), (Some(1), Some(2)));
        let ms = record.duration.map(|d| d.ms).expect("duration");
        assert!((200..=300).contains(&ms), "{ms} ms");
    }

    #[test]
    fn chapters_are_heard_per_stream_in_its_language() {
        let record = read_all(&two_language_matroska()).expect("reads");
        assert_eq!(record.chapter_source, Some(ChapterSource::Matroska));
        let titles = |chapters: &[crate::Chapter]| {
            chapters
                .iter()
                .map(|c| (c.start_ms, c.title.clone()))
                .collect::<Vec<_>>()
        };
        // The default (English) stream hears the untied chapters in
        // English, and plays the file's list.
        assert_eq!(
            titles(&record.chapters),
            vec![(0, "Opening".into()), (300_000, "Middle".into())]
        );
        assert!(record.streams[0].plays_file_chapters);
        assert!(record.streams[0].chapters.is_empty());
        // The Spanish stream (`es-MX`, and `spa`) hears them in Spanish,
        // plus its own epilogue.
        let es = &record.streams[1];
        assert!(!es.plays_file_chapters);
        assert_eq!(
            titles(&es.chapters),
            vec![
                (0, "Apertura".into()),
                (300_000, "Medio".into()),
                (600_000, "Epílogo".into())
            ]
        );
    }

    #[test]
    fn a_spanish_stream_hears_spanish_titles() {
        let mut en = MkaTrack::opus(1, "eng");
        en.default = Some(true);
        let mut es = MkaTrack::opus(2, "spa");
        es.default = Some(false);
        let file = matroska_audio(&MkaFile {
            chapters: vec![MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("One", "eng"), ("Uno", "spa")],
            }],
            tracks: vec![en, es],
            ..plain("matroska", false)
        });
        let record = read_all(&file).expect("reads");
        assert_eq!(record.chapters[0].title, "One");
        assert_eq!(record.streams[1].chapters[0].title, "Uno");

        // A track naming its language only in BCP 47 still hears the
        // title its ISO 639-2 code names.
        let mut en = MkaTrack::opus(1, "eng");
        en.default = Some(true);
        let mut es = MkaTrack::opus(2, "spa");
        es.language = None;
        es.bcp47 = Some("es-MX");
        es.default = Some(false);
        let record = read_all(&matroska_audio(&MkaFile {
            chapters: vec![MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("One", "eng"), ("Uno", "spa")],
            }],
            tracks: vec![en, es],
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert_eq!(record.streams[1].chapters[0].title, "Uno");
    }

    #[test]
    fn book_tags_title_and_cover_are_read_from_after_the_audio() {
        let file = two_language_matroska();
        let record = drive(&file).expect("reads");
        let value = |field: TagField| {
            record
                .entries
                .iter()
                .find(|entry| entry.field == field)
                .map(|entry| entry.value.clone())
        };
        // The tag's title wins over the segment's.
        assert_eq!(value(TagField::Title).as_deref(), Some("The Book"));
        assert_eq!(value(TagField::Artist).as_deref(), Some("An Author"));
        assert_eq!(
            value(TagField::Freeform {
                namespace: None,
                name: "NARRATED_BY".into()
            })
            .as_deref(),
            Some("A Reader")
        );
        let cover = record.cover.expect("cover");
        assert_eq!((cover.format, cover.len), (PictureFormat::Jpeg, 8));
        let span = cover.span.expect("stored as is");
        let at = usize::try_from(span.offset).expect("fits");
        assert_eq!(&file[at..at + 4], &[0xFF, 0xD8, 0xFF, 0xE0]);
        assert!(record.region.len > 0);
    }

    #[test]
    fn tags_elements_past_the_limit_are_noted_and_repeats_are_not() {
        let mut found = Found::default();
        let span = |offset: u64| ByteSpan { offset, len: 8 };
        for offset in 0..4 {
            found.keep(TAGS, span(offset));
            found.keep(TAGS, span(offset));
        }
        assert_eq!(found.tags.len(), MAX_TAGS_ELEMENTS);
        assert!(!found.tags_left_out, "a repeat is no new element");
        found.keep(TAGS, span(0));
        assert!(!found.tags_left_out);
        found.keep(TAGS, span(9));
        assert!(found.tags_left_out);
    }

    #[test]
    fn every_tags_element_is_read() {
        // The book's tags and the tracks' statistics in two `Tags`
        // elements, before the audio and after it.
        for tail in [false, true] {
            let mut track = MkaTrack::opus(1, "eng");
            track.stats = Some(("64000", "00:00:01.000000000"));
            let record = read_all(&matroska_audio(&MkaFile {
                tags: vec![("TITLE", "Split Book")],
                tracks: vec![track],
                split_tags: true,
                ..plain("matroska", tail)
            }))
            .expect("reads");
            assert_eq!(record.entries[0].value, "Split Book", "tail {tail}");
            assert_eq!(record.streams[0].bitrate_kbps, Some(64), "tail {tail}");
        }
    }

    #[test]
    fn a_tags_element_past_the_limit_marks_the_record_truncated() {
        // Before the audio the walk finds them; after it, only the index
        // names them.
        for tail in [false, true] {
            let read = |extra_tags: usize| {
                read_all(&matroska_audio(&MkaFile {
                    tags: vec![("TITLE", "Many Tags")],
                    extra_tags,
                    ..plain("matroska", tail)
                }))
                .expect("reads")
            };
            let full = read(MAX_TAGS_ELEMENTS - 1);
            assert!(!full.truncated, "tail {tail}");
            assert_eq!(full.entries[0].value, "Many Tags");
            assert!(read(MAX_TAGS_ELEMENTS).truncated, "tail {tail}");
        }
    }

    #[test]
    fn bcp47_languages_take_precedence_over_the_english_default() {
        // A stream naming only `und` in BCP 47 has no language, not `eng`.
        let mut unknown = MkaTrack::opus(1, "eng");
        unknown.language = None;
        unknown.bcp47 = Some("und");
        let record = read_all(&matroska_audio(&MkaFile {
            tracks: vec![unknown],
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert_eq!(record.streams[0].language, None);

        // Titles stated only in BCP 47: the Spanish one never also reads
        // as English, so the English stream hears the English title.
        let mut en = MkaTrack::opus(1, "eng");
        en.language = None;
        en.bcp47 = Some("en");
        en.default = Some(false);
        let mut es = MkaTrack::opus(2, "spa");
        es.language = None;
        es.bcp47 = Some("es");
        es.default = Some(true);
        let record = read_all(&matroska_audio(&MkaFile {
            chapters: vec![MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("Uno", "es"), ("One", "en")],
            }],
            tracks: vec![en, es],
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert_eq!(record.chapters[0].title, "Uno", "the default stream's");
        assert_eq!(record.streams[0].chapters[0].title, "One");

        // A BCP 47 `es` replaces a conflicting legacy `eng`, so the stream
        // hears the Spanish title, not the English one listed first.
        let mut both = MkaTrack::opus(1, "eng");
        both.bcp47 = Some("es");
        let record = read_all(&matroska_audio(&MkaFile {
            chapters: vec![MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("One", "eng"), ("Uno", "es")],
            }],
            tracks: vec![both],
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert_eq!(record.chapters[0].title, "Uno");

        // The same holds for a chapter display stating both.
        let display = [
            (CHAP_LANGUAGE, &b"eng"[..]),
            (CHAP_LANGUAGE_BCP47, &b"es-MX"[..]),
        ];
        assert_eq!(
            languages_named(&display, CHAP_LANGUAGE, CHAP_LANGUAGE_BCP47),
            vec![language_key("es")]
        );
    }

    #[test]
    fn a_second_track_claiming_a_number_never_picks_the_chapters() {
        let mut kept = MkaTrack::opus(1, "eng");
        kept.default = Some(false);
        let mut repeat = MkaTrack::opus(1, "spa");
        repeat.default = Some(true);
        let record = read_all(&matroska_audio(&MkaFile {
            chapters: vec![MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("Uno", "spa"), ("One", "eng")],
            }],
            tracks: vec![kept, repeat],
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert_eq!(record.streams.len(), 1);
        assert_eq!(record.streams[0].language.as_deref(), Some("eng"));
        assert_eq!(record.chapters[0].title, "One", "the kept track's");
    }

    #[test]
    fn a_disabled_wrapping_chapter_hides_the_chapters_inside_it() {
        let inner = |start_ms: u64| {
            ebml(
                CHAPTER_ATOM,
                &ebml_uint(CHAPTER_TIME_START, start_ms * 1_000_000),
            )
        };
        let wrapper = |enabled: u64| {
            let body = [
                ebml_uint(CHAPTER_FLAG_ENABLED, enabled),
                inner(0),
                inner(1_000),
            ]
            .concat();
            ebml(CHAPTER_ATOM, &body)
        };
        for (enabled, held) in [(1, 2), (0, 0)] {
            let edition = wrapper(enabled);
            let kids = children(&edition).expect("parses");
            let mut atoms = Vec::new();
            collect_atoms(&kids, 0, &mut atoms).expect("reads");
            assert_eq!(atoms.len(), held, "enabled {enabled}");
        }
    }

    #[test]
    fn a_stream_with_no_chapters_of_its_own_validates() {
        // Every chapter is tied to the second track: the default stream
        // hears none, and the record stays valid.
        let mut first = MkaTrack::opus(1, "eng");
        first.default = Some(true);
        let mut second = MkaTrack::opus(2, "spa");
        second.default = Some(false);
        let record = read_all(&matroska_audio(&MkaFile {
            chapters: vec![MkaChapter {
                start_ms: 0,
                tracks: vec![2000],
                titles: vec![("Uno", "spa")],
            }],
            tracks: vec![first, second],
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert!(record.chapters.is_empty());
        assert!(!record.streams[0].plays_file_chapters);
        assert_eq!(record.streams[1].chapters[0].title, "Uno");
    }

    #[test]
    fn tracks_past_the_stream_limit_are_left_out_and_marked() {
        // 33 tracks, only the last marked default: it is left out, and the
        // chapters follow the default the record keeps.
        let tracks: Vec<MkaTrack> = (1..=33)
            .map(|number| {
                let mut track = MkaTrack::opus(number, if number == 1 { "eng" } else { "spa" });
                track.default = Some(number == 33);
                track
            })
            .collect();
        let record = read_all(&matroska_audio(&MkaFile {
            chapters: vec![MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("One", "eng"), ("Uno", "spa")],
            }],
            tracks,
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert!(record.truncated);
        assert_eq!(record.streams.len(), MAX_STREAMS);
        assert!(record.streams[0].is_default);
        assert_eq!(record.chapters[0].title, "One", "the kept default's");
    }

    #[test]
    fn an_opus_track_reports_its_input_rate() {
        let mut track = MkaTrack::opus(1, "eng");
        track.private[12..16].copy_from_slice(&44_100u32.to_le_bytes());
        let record = read_all(&matroska_audio(&MkaFile {
            tracks: vec![track],
            ..plain("matroska", false)
        }))
        .expect("reads");
        assert_eq!(record.streams[0].format.sample_rate_hz, Some(44_100));
    }

    #[test]
    fn the_segment_title_stands_in_for_a_missing_tag_and_webm_reads() {
        for tail in [false, true] {
            let file = matroska_audio(&MkaFile {
                title: Some("Only Title"),
                ..plain("webm", tail)
            });
            let record = drive(&file).expect("reads");
            assert_eq!(record.container, Container::Webm);
            assert_eq!(record.entries[0].value, "Only Title");
            assert!(record.region.len > 0, "the title counts in the digest");
            assert_eq!(record.streams.len(), 1);
            assert_eq!(record.streams[0].language.as_deref(), Some("eng"));
        }
    }

    #[test]
    fn bibliographic_codes_become_terminology_codes_and_flags_set_roles() {
        let mut de = MkaTrack::opus(1, "ger");
        de.commentary = false;
        let mut talk = MkaTrack::opus(2, "und");
        talk.commentary = true;
        talk.default = Some(false);
        let mut absent = MkaTrack::opus(3, "eng");
        absent.language = None;
        absent.default = Some(false);
        let file = matroska_audio(&MkaFile {
            tracks: vec![de, talk, absent],
            ..plain("matroska", false)
        });
        let record = read_all(&file).expect("reads");
        assert_eq!(record.streams[0].language.as_deref(), Some("deu"));
        assert_eq!(record.streams[1].language, None);
        assert_eq!(record.streams[1].role, StreamRole::Commentary);
        // No `Language` element means English.
        assert_eq!(record.streams[2].language.as_deref(), Some("eng"));
    }

    #[test]
    fn other_documents_are_unsupported() {
        let file = matroska_audio(&plain("ebmlish", false));
        assert_eq!(read_all(&file), Err(TagError::Unsupported));
    }

    #[test]
    fn a_file_with_no_audio_track_has_no_streams() {
        assert!(read_all(&two_language_matroska()).unwrap().has_audio());
        for doc_type in ["matroska", "webm"] {
            let file = matroska_audio(&MkaFile {
                tracks: Vec::new(),
                ..plain(doc_type, false)
            });
            let record = read_all(&file).expect("reads");
            assert!(!record.has_audio());
            assert_eq!(record.codec(), None);
            assert_eq!(record.validate(file.len() as u64), Ok(()));
        }
    }

    #[test]
    fn broken_structures_are_malformed_not_panics() {
        let file = two_language_matroska();
        // A file cut short anywhere gives an answer, the same however
        // its bytes arrive.
        for cut in [5, 40, 60, 120, 400, file.len() - 3] {
            assert_eq!(drive(&file[..cut]), read_all(&file[..cut]), "{cut}");
        }
        // A child that runs past its parent.
        let broken = [
            fixtures_header(),
            ebml(0x1853_8067, &ebml(0x1654_AE6B, &[0xAE, 0x85, 0xD7, 0x81])),
        ]
        .concat();
        assert!(matches!(read_all(&broken), Err(TagError::Malformed { .. })));
    }

    /// The EBML header of a `matroska` document.
    fn fixtures_header() -> Vec<u8> {
        let file = matroska_audio(&plain("matroska", false));
        let head = header(&file).expect("header");
        let len = usize::try_from(head.len + head.size.expect("sized")).expect("fits");
        file[..len].to_vec()
    }

    #[test]
    fn headers_read_every_size_width_and_unknown_sizes() {
        assert_eq!(
            header(&[0x81, 0x85]).map(|h| (h.id, h.size, h.len)),
            Some((0x81, Some(5), 2))
        );
        assert_eq!(
            header(&[0x1A, 0x45, 0xDF, 0xA3, 0x40, 0x02]).map(|h| (h.id, h.size, h.len)),
            Some((0x1A45_DFA3, Some(2), 6))
        );
        // All value bits set: unknown.
        assert_eq!(header(&[0x81, 0xFF]).and_then(|h| h.size), None);
        assert_eq!(
            header(&[0x81, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]).and_then(|h| h.size),
            None
        );
        assert_eq!(header(&[0x00]).map(|h| h.id), None);
        assert_eq!(header(&[0x81, 0x00]).map(|h| h.id), None);
        assert_eq!(uint(&ebml_uint(0x81, 7)[9..]), Some(7));
    }

    #[test]
    fn an_aac_track_reads_its_profile_from_its_config() {
        let mut aac = MkaTrack::opus(1, "eng");
        aac.codec_id = "A_AAC";
        // AAC-LC, 44.1 kHz, stereo.
        aac.private = vec![0x12, 0x10];
        aac.rate_hz = 44_100.0;
        let mut sbr = MkaTrack::opus(2, "eng");
        sbr.codec_id = "A_AAC/MPEG4/LC/SBR";
        sbr.private = Vec::new();
        sbr.default = Some(false);
        let file = matroska_audio(&MkaFile {
            tracks: vec![aac, sbr],
            ..plain("matroska", false)
        });
        let record = read_all(&file).expect("reads");
        assert_eq!(
            record.streams[0].format.aac_profile,
            Some(crate::AacProfile::Lc)
        );
        assert_eq!(record.streams[0].format.sample_rate_hz, Some(44_100));
        assert_eq!(
            record.streams[1].format.aac_profile,
            Some(crate::AacProfile::He)
        );
    }
}
