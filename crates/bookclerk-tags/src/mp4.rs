//! MP4 files: `ilst` items, the QuickTime chapter track and Nero `chpl`,
//! read from `moov` without touching the audio samples.
//!
//! The walk reads box headers, the small boxes it needs (`mvhd`, `tkhd`,
//! `tref`, `mdhd`, `hdlr`), the whole `udta` and `meta` boxes, and the
//! sample tables of the chapter text track only. Of the audio track it reads
//! the sample description (`stsd`), for the encoding; its sample tables,
//! which are megabytes long in a long book, are skipped by size.

use std::cell::Cell;

use crate::cache::{Miss, Source, Step};
use crate::text::{latin1, usable_language, utf16be, utf8, RecordBuilder};
use crate::{
    AacProfile, AudioCodec, AudioFormat, AudioStream, ByteSpan, ChapterSource, Container, Duration,
    DurationPrecision, StreamRole, TagError, TagField, TagRecord, MAX_CHAPTERS,
};

/// The role scheme of `kind` boxes this reader understands (ISO/IEC
/// 23009-1, the MPEG-DASH role scheme).
const DASH_ROLE_SCHEME: &[u8] = b"urn:mpeg:dash:role:2011";

/// Container name in errors.
const NAME: &str = "MP4";

/// Most boxes one file's walk visits.
const MAX_BOXES: u32 = 16_384;

/// Largest chapter title sample read, in bytes.
const MAX_SAMPLE_BYTES: u64 = 16 * 1024;

/// Largest small box (`mvhd`, `tkhd`, `mdhd`, `hdlr`, `tref`) read whole.
const MAX_SMALL_BOX: u64 = 64 * 1024;

/// Largest chapter-track sample table read, in bytes.
const MAX_TEXT_STBL: u64 = 4 * 1024 * 1024;

/// A malformed-MP4 failure.
fn malformed(detail: &'static str) -> Miss {
    Miss::Fail(TagError::Malformed {
        container: NAME,
        detail,
    })
}

/// A box's position and type.
#[derive(Debug, Clone, Copy)]
struct BoxHeader {
    /// The four-character type.
    kind: [u8; 4],
    /// Offset of the box's first byte.
    offset: u64,
    /// Header length (8, or 16 with a 64-bit size).
    header_len: u64,
    /// Whole box length, header included.
    size: u64,
}

impl BoxHeader {
    /// Offset of the body.
    fn body(&self) -> u64 {
        self.offset + self.header_len
    }

    /// Length of the body.
    fn body_len(&self) -> u64 {
        self.size - self.header_len
    }

    /// The whole box as a span.
    fn span(&self) -> ByteSpan {
        ByteSpan {
            offset: self.offset,
            len: self.size,
        }
    }
}

/// Walks boxes and counts them against [`MAX_BOXES`].
struct Walker<'s, 'a> {
    /// The bytes.
    src: &'s Source<'a>,
    /// Boxes visited so far.
    visited: Cell<u32>,
}

impl<'a> Walker<'_, 'a> {
    /// The header of the box at `offset`, which must end by `end`.
    fn header(&self, offset: u64, end: u64) -> Step<BoxHeader> {
        let count = self.visited.get() + 1;
        if count > MAX_BOXES {
            return Err(malformed("too many boxes"));
        }
        self.visited.set(count);
        let head = self.src.bytes(offset, 8, NAME)?;
        let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let kind = [head[4], head[5], head[6], head[7]];
        let (header_len, size) = match size32 {
            0 => (8, end - offset),
            1 => {
                let large = self.src.bytes(offset + 8, 8, NAME)?;
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(large);
                (16, u64::from_be_bytes(bytes))
            }
            n => (8, u64::from(n)),
        };
        if size < header_len || offset.checked_add(size).is_none_or(|box_end| box_end > end) {
            return Err(malformed("box runs past its parent"));
        }
        Ok(BoxHeader {
            kind,
            offset,
            header_len,
            size,
        })
    }

    /// The headers of the boxes in `[start, end)`. A tail too short for a
    /// header is ignored.
    fn children(&self, start: u64, end: u64) -> Step<Vec<BoxHeader>> {
        let mut out = Vec::new();
        let mut at = start;
        while end.saturating_sub(at) >= 8 {
            let header = self.header(at, end)?;
            at = header.offset + header.size;
            out.push(header);
        }
        Ok(out)
    }

    /// The body of a box, read whole.
    fn body(&self, header: &BoxHeader, cap: u64) -> Step<&'a [u8]> {
        if header.body_len() > cap {
            return Err(malformed("box is too large"));
        }
        self.src.bytes(header.body(), header.body_len(), NAME)
    }
}

/// What a `trak` holds that the reader needs.
#[derive(Debug, Default)]
struct Track {
    /// `tkhd` track id.
    id: u32,
    /// `tkhd` flag `track_enabled`.
    enabled: bool,
    /// `tkhd` alternate group; 0 for none.
    alt_group: u16,
    /// `tkhd` duration, in the movie's timescale, after edits; `None` when
    /// the header says it is unknown.
    movie_duration: Option<u64>,
    /// `hdlr` handler type.
    handler: [u8; 4],
    /// `mdhd` timescale.
    timescale: u32,
    /// `mdhd` duration, in [`Self::timescale`] units; `None` when unknown.
    media_duration: Option<u64>,
    /// `mdhd` ISO 639-2/T language, unpacked.
    language: Option<String>,
    /// `elng` extended (BCP 47) language, which wins over the `mdhd` one.
    extended_language: Option<String>,
    /// The track's name, from `udta/name`.
    name: Option<String>,
    /// The role `udta/kind` names in the MPEG-DASH role scheme.
    role: Option<StreamRole>,
    /// Track ids named by `tref/chap`.
    chapter_refs: Vec<u32>,
    /// Whether optional metadata (`udta`, `elng`) was too large to read
    /// and was skipped.
    skipped: bool,
    /// The `stbl` box, read only for text tracks.
    stbl: Option<BoxHeader>,
}

/// Reads an MP4 file.
pub(crate) fn read(src: &Source<'_>) -> Step<TagRecord> {
    let walker = Walker {
        src,
        visited: Cell::new(0),
    };
    let mut at = 0;
    while src.size.saturating_sub(at) >= 8 {
        let header = walker.header(at, src.size)?;
        if &header.kind == b"moov" {
            return read_moov(&walker, &header);
        }
        at = header.offset + header.size;
    }
    Err(malformed("no moov box"))
}

/// Reads everything the record needs from `moov`.
fn read_moov(walker: &Walker<'_, '_>, moov: &BoxHeader) -> Step<TagRecord> {
    let src = walker.src;
    let mut builder = RecordBuilder::new(Container::Mp4);
    let mut tracks = Vec::new();
    let mut nero = Vec::new();
    let mut movie_timescale = 0;
    for child in walker.children(moov.body(), moov.offset + moov.size)? {
        match &child.kind {
            b"mvhd" => {
                let body = walker.body(&child, MAX_SMALL_BOX)?;
                builder.duration = mvhd_duration(body);
                movie_timescale = mvhd_timescale(body).unwrap_or_default();
            }
            b"trak" => tracks.push(read_trak(walker, &child)?),
            b"udta" => {
                let body = src.bytes(child.body(), child.body_len(), NAME)?;
                builder.region(child.span());
                for (kind, at, item) in slice_children(body) {
                    match &kind {
                        b"chpl" => nero = nero_chapters(item),
                        b"meta" => read_meta(item, offset(child.body(), at), &mut builder),
                        _ => {}
                    }
                }
            }
            b"meta" => {
                let body = src.bytes(child.body(), child.body_len(), NAME)?;
                builder.region(child.span());
                read_meta(body, child.body(), &mut builder);
            }
            _ => {}
        }
    }

    for (index, track) in tracks
        .iter()
        .filter(|track| &track.handler == b"soun")
        .enumerate()
    {
        // The first audio track's tables are walked to `stsd`; another's
        // `stsd` is read only where it belongs, first, so many tracks
        // cannot spend the read budget on padding.
        let description = match track.stbl.as_ref() {
            Some(stbl) => sample_description(walker, stbl, index > 0)?,
            None => Description::default(),
        };
        if track.skipped {
            builder.mark_truncated();
        }
        builder.stream(audio_stream(track, description, movie_timescale));
    }
    read_chapter_track(walker, &tracks, moov, &mut builder)?;
    if !builder.has_chapters() {
        for (start_ms, title) in &nero {
            builder.chapter(*start_ms, title);
        }
        builder.chapter_source(ChapterSource::Mp4Nero);
    }
    builder.finish(src)
}

/// Reads the parts of a `trak` that say what it is.
fn read_trak(walker: &Walker<'_, '_>, trak: &BoxHeader) -> Step<Track> {
    let mut track = Track::default();
    for child in walker.children(trak.body(), trak.offset + trak.size)? {
        match &child.kind {
            b"tkhd" => {
                let body = walker.body(&child, MAX_SMALL_BOX)?;
                read_tkhd(body, &mut track);
            }
            b"udta" => {
                // Optional: too large to read is skipped, not a broken file.
                if child.body_len() > MAX_SMALL_BOX {
                    track.skipped = true;
                } else {
                    let body = walker.body(&child, MAX_SMALL_BOX)?;
                    read_track_udta(body, &mut track);
                }
            }
            b"tref" => {
                let body = walker.body(&child, MAX_SMALL_BOX)?;
                for (kind, _, refs) in slice_children(body) {
                    if &kind == b"chap" {
                        track
                            .chapter_refs
                            .extend(refs.as_chunks::<4>().0.iter().filter_map(|id| be32(id, 0)));
                    }
                }
            }
            b"mdia" => {
                for part in walker.children(child.body(), child.offset + child.size)? {
                    match &part.kind {
                        b"mdhd" => {
                            let body = walker.body(&part, MAX_SMALL_BOX)?;
                            read_mdhd(body, &mut track);
                        }
                        b"elng" if part.body_len() > MAX_SMALL_BOX => track.skipped = true,
                        b"elng" => {
                            // Version and flags, then a NUL-terminated tag.
                            let body = walker.body(&part, MAX_SMALL_BOX)?;
                            track.extended_language = body
                                .get(4..)
                                .map(|tag| tag.split(|&b| b == 0).next().unwrap_or_default())
                                .map(latin1)
                                .filter(|tag| !tag.is_empty());
                        }
                        b"hdlr" => {
                            let body = walker.body(&part, MAX_SMALL_BOX)?;
                            if let Some(handler) = body.get(8..12) {
                                track.handler.copy_from_slice(handler);
                            }
                        }
                        b"minf" => {
                            for minf in walker.children(part.body(), part.offset + part.size)? {
                                if &minf.kind == b"stbl" {
                                    track.stbl = Some(minf);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(track)
}

/// What a track's sample description states: the encoding, the format
/// and the average bitrate.
#[derive(Debug, Default)]
struct Description {
    /// The encoding of the first sample entry, when the reader knows it.
    codec: Option<AudioCodec>,
    /// Channels, sample rate and AAC profile.
    format: AudioFormat,
    /// The average bitrate in bits per second the entry states (`esds` or
    /// `btrt`); `None` when it states none or zero.
    avg_bitrate: Option<u32>,
}

/// The [`AudioStream`] of the audio track `track`, whose sample
/// description says `description`, in a movie of timescale
/// `movie_timescale`.
fn audio_stream(track: &Track, description: Description, movie_timescale: u32) -> AudioStream {
    // The track header's duration is in the movie's timescale and after
    // edits, so it is what a player plays; the media duration is the
    // fallback.
    // A candidate out of range (zero, or past what the record allows)
    // gives way to the other.
    let usable = |ms: &u64| (1..=crate::MAX_DURATION_MS).contains(ms);
    let duration = track
        .movie_duration
        .and_then(|units| ticks_ms(units, movie_timescale))
        .filter(usable)
        .or_else(|| {
            track
                .media_duration
                .and_then(|units| ticks_ms(units, track.timescale))
                .filter(usable)
        })
        .map(|ms| Duration {
            ms,
            precision: DurationPrecision::Exact,
        });
    AudioStream {
        track_ref: u64::from(track.id),
        // An unusable extended tag gives way to the packed code.
        language: track
            .extended_language
            .clone()
            .filter(|tag| usable_language(tag))
            .or_else(|| track.language.clone()),
        name: track.name.clone(),
        role: track.role.unwrap_or(StreamRole::Main),
        is_default: track.enabled,
        alt_group: Some(track.alt_group),
        codec: description.codec,
        format: description.format,
        bitrate_kbps: description.avg_bitrate.map(|bits| bits.div_ceil(1000)),
        duration,
        chapters: Vec::new(),
        plays_file_chapters: false,
    }
}

/// `units` ticks of a `timescale` clock in milliseconds; `None` for a zero
/// timescale or a value too large to be real.
fn ticks_ms(units: u64, timescale: u32) -> Option<u64> {
    if timescale == 0 {
        return None;
    }
    u64::try_from(u128::from(units) * 1000 / u128::from(timescale)).ok()
}

/// Reads the id, enabled flag, alternate group and duration from a `tkhd`
/// body (version 0 or 1).
fn read_tkhd(body: &[u8], track: &mut Track) {
    let wide = body.first() == Some(&1);
    track.enabled = body.get(3).is_some_and(|flags| flags & 0x01 != 0);
    let (id_at, duration, group_at) = if wide {
        (20, be64(body, 28).filter(|&d| d != u64::MAX), 46)
    } else {
        (
            12,
            be32(body, 20).filter(|&d| d != u32::MAX).map(u64::from),
            34,
        )
    };
    track.id = be32(body, id_at).unwrap_or_default();
    track.movie_duration = duration;
    track.alt_group = body
        .get(group_at..group_at + 2)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .map(u16::from_be_bytes)
        .unwrap_or_default();
}

/// Reads the timescale, duration and language from an `mdhd` body
/// (version 0 or 1).
fn read_mdhd(body: &[u8], track: &mut Track) {
    let wide = body.first() == Some(&1);
    let (timescale_at, duration, language_at) = if wide {
        (20, be64(body, 24).filter(|&d| d != u64::MAX), 32)
    } else {
        (
            12,
            be32(body, 16).filter(|&d| d != u32::MAX).map(u64::from),
            20,
        )
    };
    track.timescale = be32(body, timescale_at).unwrap_or_default();
    track.media_duration = duration;
    track.language = body
        .get(language_at..language_at + 2)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .and_then(|packed| packed_language(u16::from_be_bytes(packed)));
}

/// The ISO 639-2/T code packed in an `mdhd` language field: three
/// five-bit letters, each offset by 0x60. `None` for a field that is not
/// three lowercase letters (QuickTime's older numeric codes included).
fn packed_language(packed: u16) -> Option<String> {
    let letters = [10u16, 5, 0].map(|shift| ((packed >> shift) & 0x1F) + 0x60);
    letters
        .iter()
        .all(|&letter| (u16::from(b'a')..=u16::from(b'z')).contains(&letter))
        .then(|| {
            letters
                .iter()
                .filter_map(|&letter| char::from_u32(u32::from(letter)))
                .collect()
        })
}

/// Reads a track's `udta`: its `name` and its MPEG-DASH `kind`.
fn read_track_udta(body: &[u8], track: &mut Track) {
    for (kind, _, item) in slice_children(body) {
        match &kind {
            b"name" => {
                let text = utf8(item.split(|&b| b == 0).next().unwrap_or_default());
                track.name = Some(text).filter(|name| !name.trim().is_empty());
            }
            b"kind" => {
                // Version and flags, then the scheme URI and its value,
                // each NUL-terminated.
                let mut fields = item.get(4..).unwrap_or_default().split(|&b| b == 0);
                if fields.next() == Some(DASH_ROLE_SCHEME) {
                    track.role = fields.next().map(dash_role);
                }
            }
            _ => {}
        }
    }
}

/// The [`StreamRole`] an MPEG-DASH role value names. `main` and
/// `alternate` are readings; a value this reader does not know is
/// [`StreamRole::Other`].
fn dash_role(value: &[u8]) -> StreamRole {
    match value {
        b"main" | b"alternate" => StreamRole::Main,
        b"dub" => StreamRole::Dub,
        b"commentary" => StreamRole::Commentary,
        b"description" => StreamRole::Description,
        _ => StreamRole::Other,
    }
}

/// The encoding, format and bitrate of a track's first sample entry, from
/// the `stsd` in its `stbl`.
///
/// # Returns
///
/// No codec when the `stsd` is missing, empty or larger than a sample
/// description can honestly be, or the entry is of a type the reader does
/// not know; the format and bitrate are then unknown too.
fn sample_description(
    walker: &Walker<'_, '_>,
    stbl: &BoxHeader,
    first_only: bool,
) -> Step<Description> {
    // Walked one header at a time and stopped at `stsd`, which comes first:
    // the tables after it are megabytes apart in a long book, and reading
    // their headers would cost a fetch each.
    let end = stbl.offset + stbl.size;
    let mut at = stbl.body();
    while end.saturating_sub(at) >= 8 {
        let child = walker.header(at, end)?;
        if &child.kind != b"stsd" {
            if first_only {
                return Ok(Description::default());
            }
            at = child.offset + child.size;
            continue;
        }
        if child.body_len() > MAX_SMALL_BOX {
            return Ok(Description::default());
        }
        // Version and flags, the entry count, then the first entry: its
        // size and its four-character type.
        let body = walker.body(&child, MAX_SMALL_BOX)?;
        let entries = be32(body, 4).unwrap_or_default();
        let codec = body
            .get(12..16)
            .and_then(|kind| <[u8; 4]>::try_from(kind).ok())
            .filter(|_| entries > 0)
            .and_then(AudioCodec::from_sample_entry);
        let Some(codec) = codec else {
            return Ok(Description::default());
        };
        let entry_len = be32(body, 8)
            .and_then(|len| usize::try_from(len).ok())
            .unwrap_or_default();
        let entry = body
            .get(8..)
            .map(|rest| rest.get(..entry_len).unwrap_or(rest))
            .unwrap_or_default();
        return Ok(Description {
            codec: Some(codec),
            format: sample_entry_format(codec, entry),
            avg_bitrate: sample_entry_bitrate(entry),
        });
    }
    Ok(Description::default())
}

/// What an audio sample entry (header included) states about its stream.
///
/// The entry carries a channel count and a 16.16 sample rate of its own;
/// for AAC the `esds` child's `AudioSpecificConfig` is better (it names the
/// profile, and the rate after spectral band replication), so its values
/// win where it states them.
fn sample_entry_format(codec: AudioCodec, entry: &[u8]) -> AudioFormat {
    // Sound entry version 0 ends its fixed fields at 36 bytes; QuickTime's
    // version 1 adds 16 more. Version 2 keeps constants where the channel
    // count and rate were, so nothing is read from it.
    let children_at = match entry.get(16..18) {
        Some([0, 0]) => 36,
        Some([0, 1]) => 52,
        _ => return AudioFormat::default(),
    };
    let channels = entry
        .get(24..26)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .map(u16::from_be_bytes)
        .and_then(|channels| u8::try_from(channels).ok())
        .filter(|&channels| channels > 0);
    let sample_rate_hz = be32(entry, 32)
        .map(|rate| rate >> 16)
        .filter(|&rate| rate > 0);
    let mut format = AudioFormat {
        channels,
        sample_rate_hz,
        aac_profile: None,
    };
    let child = |kind: &[u8; 4]| {
        entry.get(children_at..).and_then(|children| {
            slice_children(children)
                .into_iter()
                .find(|(found, _, _)| found == kind)
                .map(|(_, _, body)| body)
        })
    };
    match codec {
        AudioCodec::Aac => {}
        AudioCodec::Flac => {
            // The legacy field cannot hold rates above 65,535 Hz (a 96 kHz
            // stream states 48,000 there), so `dfLa`'s STREAMINFO wins:
            // version and flags, a block header, then the block.
            let streaminfo = child(b"dfLa")
                .and_then(|dfla| dfla.get(8..))
                .map(crate::flac::streaminfo_format)
                .unwrap_or_default();
            format.channels = streaminfo.channels.or(format.channels);
            format.sample_rate_hz = streaminfo.sample_rate_hz.or(format.sample_rate_hz);
            return format;
        }
        AudioCodec::Alac
        | AudioCodec::Mp3
        | AudioCodec::Opus
        | AudioCodec::Vorbis
        | AudioCodec::Eac3
        | AudioCodec::Ac4 => return format,
    }
    let Some(config) = child(b"esds")
        .and_then(|esds| esds.get(4..))
        .and_then(decoder_specific_info)
        .and_then(AudioSpecificConfig::parse)
    else {
        return format;
    };
    format.aac_profile = AacProfile::from_object_type(config.object_type);
    // The configuration wins where it states a value.
    format.sample_rate_hz = config.sample_rate_hz.or(format.sample_rate_hz);
    format.channels = config.channels.or(format.channels);
    // Parametric stereo plays a mono core as stereo.
    if format.aac_profile == Some(AacProfile::HeV2) {
        format.channels = format.channels.map(|channels| channels.max(2));
    }
    format
}

/// The decoder-specific info (for AAC, the `AudioSpecificConfig`) inside
/// an `esds` box's `ES_Descriptor`, the box's version and flags stripped.
fn decoder_specific_info(es: &[u8]) -> Option<&[u8]> {
    // Object type, stream type, buffer size and two bit rates, then the
    // nested descriptors.
    let mut nested = decoder_config(es)?.get(13..)?;
    while !nested.is_empty() {
        let (tag, info, after) = descriptor(nested)?;
        if tag == 0x05 {
            return Some(info);
        }
        nested = after;
    }
    None
}

/// The body of the `DecoderConfigDescriptor` inside an `esds` box's
/// `ES_Descriptor`, the box's version and flags stripped.
fn decoder_config(es: &[u8]) -> Option<&[u8]> {
    let (tag, body, _) = descriptor(es)?;
    if tag != 0x03 {
        return None;
    }
    // ES_ID, then flags naming the optional fields that follow.
    let flags = *body.get(2)?;
    let mut at = 3usize;
    if flags & 0x80 != 0 {
        at += 2;
    }
    if flags & 0x40 != 0 {
        at += 1 + usize::from(*body.get(at)?);
    }
    if flags & 0x20 != 0 {
        at += 2;
    }
    let mut rest = body.get(at..)?;
    while !rest.is_empty() {
        let (tag, inner, after) = descriptor(rest)?;
        if tag == 0x04 {
            return Some(inner);
        }
        rest = after;
    }
    None
}

/// The average bitrate in bits per second an audio sample entry (header
/// included) states: its `btrt` box, else its `esds` decoder
/// configuration. `None` when neither states a non-zero one.
fn sample_entry_bitrate(entry: &[u8]) -> Option<u32> {
    let children_at = match entry.get(16..18) {
        Some([0, 0]) => 36,
        Some([0, 1]) => 52,
        _ => return None,
    };
    let children = slice_children(entry.get(children_at..)?);
    let child = |kind: &[u8; 4]| {
        children
            .iter()
            .find(|(found, _, _)| found == kind)
            .map(|(_, _, body)| *body)
    };
    // `btrt`: buffer size, maximum rate, average rate.
    let from_btrt = child(b"btrt").and_then(|btrt| be32(btrt, 8));
    // The decoder configuration: object type, stream type, a 24-bit buffer
    // size, the maximum rate, then the average.
    let from_esds = || {
        child(b"esds")
            .and_then(|esds| esds.get(4..))
            .and_then(decoder_config)
            .and_then(|config| be32(config, 9))
    };
    // A rate out of range (zero, or past what the record keeps) gives way
    // to the other.
    let usable = |bits: &u32| (1..=crate::MAX_STREAM_BITRATE_KBPS).contains(&bits.div_ceil(1000));
    from_btrt
        .filter(usable)
        .or_else(|| from_esds().filter(usable))
}

/// One MPEG-4 descriptor at the start of `bytes`: its tag, its body, and
/// what follows it. The length takes one to four bytes of seven bits each.
fn descriptor(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, mut rest) = bytes.split_first()?;
    let mut len = 0usize;
    for _ in 0..4 {
        let (&byte, after) = rest.split_first()?;
        rest = after;
        len = (len << 7) | usize::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            let (body, after) = rest.split_at_checked(len)?;
            return Some((tag, body, after));
        }
    }
    None
}

/// `format` with what an MPEG-4 `AudioSpecificConfig` states applied: the
/// AAC profile, and the rate and channels where it names them. A config
/// that does not parse leaves `format` as it is.
pub(crate) fn aac_format(asc: &[u8], mut format: AudioFormat) -> AudioFormat {
    let Some(config) = AudioSpecificConfig::parse(asc) else {
        return format;
    };
    format.aac_profile = AacProfile::from_object_type(config.object_type);
    format.sample_rate_hz = config.sample_rate_hz.or(format.sample_rate_hz);
    format.channels = config.channels.or(format.channels);
    // Parametric stereo plays a mono core as stereo.
    if format.aac_profile == Some(AacProfile::HeV2) {
        format.channels = format.channels.map(|channels| channels.max(2));
    }
    format
}

/// The fields of an MPEG-4 `AudioSpecificConfig` a library cares about.
struct AudioSpecificConfig {
    /// The audio object type; for explicitly signalled HE-AAC, 5 or 29.
    object_type: u8,
    /// The output sample rate in hertz: for HE-AAC, the extension rate.
    sample_rate_hz: Option<u32>,
    /// Channels from the channel configuration, when it names a layout.
    channels: Option<u8>,
}

impl AudioSpecificConfig {
    /// Parses the start of an `AudioSpecificConfig` (ISO/IEC 14496-3
    /// 1.6.2.1): object type, rate, channel configuration and, for
    /// explicit HE-AAC, the extension rate.
    fn parse(bytes: &[u8]) -> Option<Self> {
        let mut bits = Bits::new(bytes);
        let mut object_type = bits.object_type()?;
        let mut sample_rate_hz = bits.sampling_frequency()?;
        let channel_config = bits.take(4)?;
        let channels = match channel_config {
            config @ 1..=6 => u8::try_from(config).ok(),
            7 => Some(8),
            _ => None,
        };
        if matches!(object_type, 5 | 29) {
            sample_rate_hz = bits.sampling_frequency()?.or(sample_rate_hz);
        } else if let Some((extended, rate)) =
            Self::sync_extension(&mut bits, object_type, channel_config)
        {
            // Backward-compatible HE-AAC signalling after an LC config.
            object_type = extended;
            sample_rate_hz = rate.or(sample_rate_hz);
        }
        Some(Self {
            object_type,
            sample_rate_hz,
            channels,
        })
    }

    /// HE-AAC signalled after a plain AAC config (ISO/IEC 14496-3
    /// 1.6.2.1, the `0x2b7` sync extension), with `bits` just past the
    /// channel configuration.
    ///
    /// # Returns
    ///
    /// The object type the stream decodes as (5 with band replication, 29
    /// with parametric stereo too) and the output rate, or `None` when the
    /// config carries no such extension or its `GASpecificConfig` is one
    /// this reader does not step over (anything but AAC Main, LC, SSR and
    /// LTP with a channel configuration and no extension flag).
    fn sync_extension(
        bits: &mut Bits<'_>,
        object_type: u8,
        channel_config: u32,
    ) -> Option<(u8, Option<u32>)> {
        if !matches!(object_type, 1..=4) || channel_config == 0 {
            return None;
        }
        // frameLengthFlag, dependsOnCoreCoder (and its delay), extensionFlag.
        bits.take(1)?;
        if bits.take(1)? == 1 {
            bits.take(14)?;
        }
        if bits.take(1)? != 0 {
            return None;
        }
        if bits.remaining() < 16 || bits.take(11)? != 0x2B7 {
            return None;
        }
        if bits.object_type()? != 5 || bits.take(1)? != 1 {
            return None;
        }
        let rate = bits.sampling_frequency()?;
        let mut extended = 5;
        if bits.remaining() >= 12 && bits.take(11)? == 0x548 && bits.take(1)? == 1 {
            extended = 29;
        }
        Some((extended, rate))
    }
}

/// Reads big-endian bit fields from a byte slice.
struct Bits<'a> {
    /// The bytes being read.
    bytes: &'a [u8],
    /// Bits consumed so far.
    at: usize,
}

impl<'a> Bits<'a> {
    /// A reader at the first bit of `bytes`.
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    /// Bits left to read.
    fn remaining(&self) -> usize {
        (self.bytes.len() * 8).saturating_sub(self.at)
    }

    /// The next `count` bits (at most 32), or `None` past the end.
    fn take(&mut self, count: usize) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = *self.bytes.get(self.at / 8)?;
            let bit = (byte >> (7 - self.at % 8)) & 1;
            value = (value << 1) | u32::from(bit);
            self.at += 1;
        }
        Some(value)
    }

    /// An audio object type: five bits, with 31 escaping to six more.
    fn object_type(&mut self) -> Option<u8> {
        let short = self.take(5)?;
        let object_type = if short == 31 {
            32 + self.take(6)?
        } else {
            short
        };
        u8::try_from(object_type).ok()
    }

    /// A sampling frequency: a four-bit index into the standard table, or
    /// 15 followed by the rate in 24 bits. The outer `None` is the end of
    /// the bytes; the inner one a reserved index.
    fn sampling_frequency(&mut self) -> Option<Option<u32>> {
        const RATES: [u32; 13] = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000, 7_350,
        ];
        let index = self.take(4)?;
        if index == 15 {
            return Some(Some(self.take(24)?).filter(|&rate| rate > 0));
        }
        Some(
            usize::try_from(index)
                .ok()
                .and_then(|index| RATES.get(index).copied()),
        )
    }
}

/// Reads the chapter titles from the text track the audio tracks'
/// `tref/chap` names: the first one named is the file-wide list. In a
/// file of several audio tracks, each one that names a text track also
/// gets that track's list as its own ([`AudioStream::chapters`]), the
/// file-wide one included, so a reader can tell which stream's timeline
/// the file-wide list was measured on.
///
/// A track whose samples point into `moov` itself is broken (its media was
/// cut off when `moov` was rewritten), so it is ignored and the Nero list,
/// if any, is used instead.
fn read_chapter_track(
    walker: &Walker<'_, '_>,
    tracks: &[Track],
    moov: &BoxHeader,
    builder: &mut RecordBuilder,
) -> Step<()> {
    let text_track = |id: &u32| {
        tracks
            .iter()
            .find(|track| track.id == *id && track.id != 0 && &track.handler == b"text")
    };
    let Some(wide) = tracks
        .iter()
        .flat_map(|track| track.chapter_refs.iter())
        .find_map(text_track)
    else {
        return Ok(());
    };
    let wide_chapters = text_chapters(walker, wide, moov, builder)?;
    if let Some(chapters) = &wide_chapters {
        for (start_ms, title) in chapters {
            builder.chapter(*start_ms, title);
        }
        builder.chapter_source(ChapterSource::Mp4Track);
    }
    let audio: Vec<&Track> = tracks
        .iter()
        .filter(|track| &track.handler == b"soun")
        .collect();
    if audio.len() < 2 {
        return Ok(());
    }
    // Each text track is read once, however many streams name it.
    let mut read: Vec<(u32, Option<TextChapters>)> = vec![(wide.id, wide_chapters)];
    // The audio track ids already given chapters: a later track repeating
    // one was dropped by the record (the first stands), like one past the
    // cap, and neither has its text track read.
    let mut admitted: Vec<u32> = Vec::new();
    for stream in audio {
        if admitted.contains(&stream.id) || !builder.holds_stream(u64::from(stream.id)) {
            continue;
        }
        admitted.push(stream.id);
        let Some(own) = stream.chapter_refs.iter().find_map(text_track) else {
            continue;
        };
        if own.id == wide.id {
            // The file-wide list is this stream's: it is marked, not copied.
            if read[0]
                .1
                .as_ref()
                .is_some_and(|chapters| !chapters.is_empty())
            {
                builder.stream_plays_file_chapters(u64::from(stream.id));
            }
            continue;
        }
        if !read.iter().any(|(id, _)| *id == own.id) {
            let chapters = text_chapters(walker, own, moov, builder)?;
            read.push((own.id, chapters));
        }
        let Some((_, Some(chapters))) = read.iter().find(|(id, _)| *id == own.id) else {
            continue;
        };
        for (start_ms, title) in chapters {
            builder.stream_chapter(u64::from(stream.id), *start_ms, title);
        }
    }
    Ok(())
}

/// A chapter text track's chapters: `(start ms, title)` in sample order.
type TextChapters = Vec<(u64, String)>;

/// The chapters a chapter text track holds: `(start ms, title)` in sample
/// order, or `None` when the track has no usable tables or is broken.
///
/// # Errors
///
/// A sample that runs past the end of the file is malformed; a span not
/// yet read is a cache miss.
fn text_chapters(
    walker: &Walker<'_, '_>,
    text: &Track,
    moov: &BoxHeader,
    builder: &mut RecordBuilder,
) -> Step<Option<TextChapters>> {
    let src = walker.src;
    let Some(stbl) = text.stbl else {
        return Ok(None);
    };
    if text.timescale == 0 {
        return Ok(None);
    }
    let tables = walker.body(&stbl, MAX_TEXT_STBL)?;
    let Some(samples) = SampleTable::parse(tables) else {
        builder.mark_truncated();
        return Ok(None);
    };
    let spans: Vec<ByteSpan> = samples
        .samples
        .iter()
        .map(|&(offset, len, _)| ByteSpan { offset, len })
        .collect();
    if spans
        .iter()
        .any(|span| span.end().is_none_or(|end| end > src.size))
    {
        return Err(malformed("chapter sample runs past the end"));
    }
    let moov_end = moov.offset + moov.size;
    if spans
        .iter()
        .any(|span| span.offset < moov_end && span.end().is_some_and(|end| end > moov.offset))
    {
        return Ok(None);
    }
    let bodies = src.many(&spans, NAME)?;
    builder.region(stbl.span());
    let mut chapters = Vec::with_capacity(spans.len());
    for ((span, body), &(_, _, start)) in spans.iter().zip(&bodies).zip(&samples.samples) {
        builder.region(*span);
        let start_ms = u128::from(start) * 1000 / u128::from(text.timescale);
        let start_ms = u64::try_from(start_ms).unwrap_or(u64::MAX);
        chapters.push((start_ms, sample_text(body)));
    }
    if samples.truncated {
        builder.mark_truncated();
    }
    Ok(Some(chapters))
}

/// A chapter track's samples: `(file offset, length, start in track ticks)`.
struct SampleTable {
    /// The samples, at most [`MAX_CHAPTERS`].
    samples: Vec<(u64, u64, u64)>,
    /// Whether samples past [`MAX_CHAPTERS`] were dropped.
    truncated: bool,
}

impl SampleTable {
    /// Joins `stts`, `stsz`, `stsc` and `stco`/`co64` from an `stbl` body.
    ///
    /// # Returns
    ///
    /// `None` when a table is missing or inconsistent, or a sample is
    /// larger than a title can be.
    fn parse(stbl: &[u8]) -> Option<Self> {
        let mut stts = None;
        let mut stsz = None;
        let mut stsc = None;
        let mut chunks: Option<Vec<u64>> = None;
        for (kind, _, body) in slice_children(stbl) {
            match &kind {
                b"stts" => stts = Some(body),
                b"stsz" => stsz = Some(body),
                b"stsc" => stsc = Some(body),
                b"stco" => {
                    let count = usize::try_from(be32(body, 4)?).ok()?;
                    let table = body.get(8..8 + count.checked_mul(4)?)?;
                    chunks = Some(
                        table
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .filter_map(|c| be32(c, 0).map(u64::from))
                            .collect(),
                    );
                }
                b"co64" => {
                    let count = usize::try_from(be32(body, 4)?).ok()?;
                    let table = body.get(8..8 + count.checked_mul(8)?)?;
                    chunks = Some(
                        table
                            .as_chunks::<8>()
                            .0
                            .iter()
                            .filter_map(|c| be64(c, 0))
                            .collect(),
                    );
                }
                _ => {}
            }
        }
        let (stts, stsz, stsc, chunks) = (stts?, stsz?, stsc?, chunks?);

        let uniform = be32(stsz, 4)?;
        let total = usize::try_from(be32(stsz, 8)?).ok()?;
        let truncated = total > MAX_CHAPTERS;
        let count = total.min(MAX_CHAPTERS);
        let sizes: Vec<u64> = if uniform == 0 {
            let table = stsz.get(12..12 + count.checked_mul(4)?)?;
            table
                .as_chunks::<4>()
                .0
                .iter()
                .filter_map(|s| be32(s, 0).map(u64::from))
                .collect()
        } else {
            vec![u64::from(uniform); count]
        };
        if sizes.iter().any(|&size| size > MAX_SAMPLE_BYTES) {
            return None;
        }

        // stsc: runs of (first chunk, samples per chunk), 1-based chunks.
        let runs_len = usize::try_from(be32(stsc, 4)?).ok()?;
        let runs: Vec<(u64, u64)> = stsc
            .get(8..8 + runs_len.checked_mul(12)?)?
            .as_chunks::<12>()
            .0
            .iter()
            .filter_map(|r| Some((u64::from(be32(r, 0)?), u64::from(be32(r, 4)?))))
            .collect();
        // Runs must start at chunk 1 and rise, as the format requires; that
        // keeps this walk linear in chunks plus runs.
        if runs.first().is_some_and(|(first, _)| *first != 1)
            || runs.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        {
            return None;
        }
        let mut offsets = Vec::with_capacity(count);
        let mut run = 0usize;
        'chunks: for (index, &chunk_offset) in chunks.iter().enumerate() {
            if offsets.len() == count {
                break;
            }
            let chunk = u64::try_from(index).ok()? + 1;
            while runs.get(run + 1).is_some_and(|(first, _)| *first <= chunk) {
                run += 1;
            }
            let per_chunk = runs.get(run)?.1;
            let mut at = chunk_offset;
            for _ in 0..per_chunk {
                if offsets.len() == count {
                    break 'chunks;
                }
                let size = *sizes.get(offsets.len())?;
                offsets.push((at, size));
                at = at.checked_add(size)?;
            }
        }
        if offsets.len() < count {
            return None;
        }

        // stts: runs of (sample count, delta).
        let entries = usize::try_from(be32(stts, 4)?).ok()?;
        let mut starts = Vec::with_capacity(count);
        let mut tick = 0u64;
        for run in stts
            .get(8..8 + entries.checked_mul(8)?)?
            .as_chunks::<8>()
            .0
            .iter()
        {
            let (run_count, delta) = (be32(run, 0)?, u64::from(be32(run, 4)?));
            for _ in 0..run_count {
                if starts.len() == count {
                    break;
                }
                starts.push(tick);
                tick = tick.saturating_add(delta);
            }
        }
        if starts.len() < count {
            return None;
        }
        Some(Self {
            samples: offsets
                .into_iter()
                .zip(starts)
                .map(|((offset, len), start)| (offset, len, start))
                .collect(),
            truncated,
        })
    }
}

/// A QuickTime text sample's string: a `u16` length, then UTF-8, or UTF-16
/// with a byte order mark.
fn sample_text(sample: &[u8]) -> String {
    let Some(len) = sample
        .get(..2)
        .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
    else {
        return String::new();
    };
    let text = sample
        .get(2..2 + len)
        .unwrap_or_else(|| sample.get(2..).unwrap_or_default());
    match text {
        [0xFE, 0xFF, rest @ ..] => utf16be(rest),
        [0xFF, 0xFE, rest @ ..] => {
            let swapped: Vec<u8> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| [p[1], p[0]])
                .collect();
            utf16be(&swapped)
        }
        _ => utf8(text),
    }
}

/// The movie's running time from an `mvhd` body.
fn mvhd_duration(body: &[u8]) -> Option<Duration> {
    let (timescale, duration) = if body.first() == Some(&1) {
        (be32(body, 20)?, be64(body, 24)?)
    } else {
        let duration = be32(body, 16)?;
        if duration == u32::MAX {
            return None;
        }
        (be32(body, 12)?, u64::from(duration))
    };
    if timescale == 0 || duration == u64::MAX {
        return None;
    }
    let ms = u128::from(duration) * 1000 / u128::from(timescale);
    Some(Duration {
        ms: u64::try_from(ms).ok()?,
        precision: DurationPrecision::Exact,
    })
}

/// The movie's timescale from an `mvhd` body; `None` when it is zero.
fn mvhd_timescale(body: &[u8]) -> Option<u32> {
    let at = if body.first() == Some(&1) { 20 } else { 12 };
    be32(body, at).filter(|&timescale| timescale > 0)
}

/// Nero `chpl` chapters: `(start ms, title)`.
fn nero_chapters(body: &[u8]) -> Vec<(u64, String)> {
    // Version 1 adds four reserved bytes before the count.
    let count_at = if body.first() == Some(&1) { 8 } else { 4 };
    let Some(&count) = body.get(count_at) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut at = count_at + 1;
    for _ in 0..count {
        let Some(start) = be64(body, at) else { break };
        let Some(&len) = body.get(at + 8) else { break };
        let from = at + 9;
        let Some(title) = body.get(from..from + usize::from(len)) else {
            break;
        };
        // 100 ns units.
        out.push((start / 10_000, utf8(title)));
        at = from + usize::from(len);
    }
    out
}

/// Reads the `ilst` items of a `meta` body that starts at file offset `at`.
fn read_meta(meta: &[u8], at: u64, builder: &mut RecordBuilder) {
    // ISO `meta` is a full box (four bytes of version and flags); QuickTime
    // `meta` is not. A child type at bytes 4..8 means no version.
    let skip = if meta.get(4..8).is_some_and(|kind| kind == b"hdlr") {
        0
    } else {
        4
    };
    let Some(children) = meta.get(skip..) else {
        return;
    };
    for (kind, child_at, ilst) in slice_children(children) {
        if &kind != b"ilst" {
            continue;
        }
        let ilst_at = offset(at, skip + child_at);
        for (item, item_at, body) in slice_children(ilst) {
            read_item(item, body, offset(ilst_at, item_at), builder);
        }
    }
}

/// Reads one `ilst` item whose body starts at file offset `at`.
fn read_item(kind: [u8; 4], body: &[u8], at: u64, builder: &mut RecordBuilder) {
    let mut mean = None;
    let mut name = None;
    for (part, part_at, value) in slice_children(body) {
        match &part {
            // `mean` and `name` are full boxes: four bytes of version and flags.
            b"mean" => mean = value.get(4..).map(utf8),
            b"name" => name = value.get(4..).map(utf8),
            b"data" => {
                let Some(type_code) = be32(value, 0) else {
                    continue;
                };
                let Some(payload) = value.get(8..) else {
                    continue;
                };
                let payload_at = offset(at, part_at + 8);
                if &kind == b"covr" {
                    let len = u64::try_from(payload.len()).unwrap_or(u64::MAX);
                    builder.cover(
                        payload,
                        Some(ByteSpan {
                            offset: payload_at,
                            len,
                        }),
                    );
                    continue;
                }
                let field = match &kind {
                    b"----" => match &name {
                        Some(name) => TagField::Freeform {
                            namespace: mean.clone(),
                            name: name.clone(),
                        },
                        None => continue,
                    },
                    other => item_field(other),
                };
                if let Some(text) = data_text(&kind, type_code & 0x00FF_FFFF, payload) {
                    builder.entry(field, &text);
                }
            }
            _ => {}
        }
    }
}

/// The text of a `data` payload of well-known type `type_code`.
fn data_text(kind: &[u8; 4], type_code: u32, payload: &[u8]) -> Option<String> {
    match type_code {
        1 => Some(utf8(payload)),
        2 => Some(utf16be(payload)),
        21 | 22 => integer(payload, type_code == 21).map(|n| n.to_string()),
        0 if kind == b"trkn" || kind == b"disk" => {
            let number = u16::from_be_bytes(payload.get(2..4)?.try_into().ok()?);
            let total = payload
                .get(4..6)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .unwrap_or_default();
            Some(if total > 0 {
                format!("{number}/{total}")
            } else {
                number.to_string()
            })
        }
        0 if kind == b"gnre" => {
            Some(u16::from_be_bytes(payload.get(..2)?.try_into().ok()?).to_string())
        }
        _ => None,
    }
}

/// A big-endian integer of 1, 2, 3, 4 or 8 bytes.
fn integer(bytes: &[u8], signed: bool) -> Option<i128> {
    if !matches!(bytes.len(), 1..=4 | 8) {
        return None;
    }
    let mut value: u64 = 0;
    for &b in bytes {
        value = (value << 8) | u64::from(b);
    }
    let bits = u32::try_from(bytes.len()).ok()? * 8;
    if signed && bits < 64 && value >> (bits - 1) == 1 {
        Some(i128::from(value) - (1i128 << bits))
    } else if signed && bits == 64 {
        Some(i128::from(i64::from_be_bytes(bytes.try_into().ok()?)))
    } else {
        Some(i128::from(value))
    }
}

/// The field an `ilst` item fills.
fn item_field(kind: &[u8; 4]) -> TagField {
    match kind {
        b"\xA9nam" => TagField::Title,
        b"\xA9alb" => TagField::Album,
        b"\xA9ART" => TagField::Artist,
        b"aART" => TagField::AlbumArtist,
        b"\xA9wrt" => TagField::Composer,
        b"\xA9gen" => TagField::Genre,
        b"\xA9day" => TagField::Date,
        b"\xA9cmt" => TagField::Comment,
        b"desc" => TagField::Description,
        b"ldes" => TagField::LongDescription,
        b"\xA9pub" => TagField::Publisher,
        b"cprt" => TagField::Copyright,
        b"\xA9grp" => TagField::Grouping,
        b"trkn" => TagField::Track,
        b"disk" => TagField::Disc,
        other => TagField::Native { id: latin1(other) },
    }
}

/// The boxes in an in-memory buffer: `(type, body offset in buf, body)`.
/// Stops at the first malformed header.
fn slice_children(buf: &[u8]) -> Vec<([u8; 4], usize, &[u8])> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while buf.len().saturating_sub(at) >= 8 {
        let Some(size32) = be32(buf, at) else { break };
        let mut kind = [0u8; 4];
        kind.copy_from_slice(&buf[at + 4..at + 8]);
        let (header, size) = match size32 {
            0 => (8, buf.len() - at),
            1 => match be64(buf, at + 8).and_then(|s| usize::try_from(s).ok()) {
                Some(size) => (16, size),
                None => break,
            },
            n => match usize::try_from(n) {
                Ok(size) => (8, size),
                Err(_) => break,
            },
        };
        let Some(end) = at
            .checked_add(size)
            .filter(|&end| end <= buf.len() && size >= header)
        else {
            break;
        };
        out.push((kind, at + header, &buf[at + header..end]));
        at = end;
    }
    out
}

/// `base` plus an in-buffer position, saturating.
fn offset(base: u64, at: usize) -> u64 {
    base.saturating_add(u64::try_from(at).unwrap_or(u64::MAX))
}

/// A big-endian `u32` at `at`.
fn be32(buf: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        buf.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// A big-endian `u64` at `at`.
fn be64(buf: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        buf.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fixtures::{mp4_box, tagged_m4b};
    use crate::reader::tests::drive;
    use crate::{read_all, PictureFormat};

    /// A track of [`crate::fixtures::multitrack_m4b`] with plain values.
    fn track(id: u32, language: [u8; 3]) -> crate::fixtures::FixtureTrack {
        crate::fixtures::FixtureTrack {
            id,
            enabled: false,
            alt_group: 0,
            language,
            extended_language: None,
            name: None,
            dash_role: None,
            duration_ms: 60_000,
            btrt_bits: None,
        }
    }

    #[test]
    fn every_audio_track_is_a_stream_with_its_language_and_role() {
        use crate::fixtures::FixtureTrack;
        let file = crate::fixtures::multitrack_m4b(&[
            FixtureTrack {
                alt_group: 1,
                name: Some("English"),
                btrt_bits: Some(63_500),
                ..track(1, *b"eng")
            },
            FixtureTrack {
                enabled: true,
                alt_group: 1,
                extended_language: Some("de-AT"),
                dash_role: Some("dub"),
                duration_ms: 72_500,
                ..track(2, *b"deu")
            },
            FixtureTrack {
                dash_role: Some("commentary"),
                ..track(3, *b"und")
            },
        ]);
        let record = read_all(&file).expect("record");
        record
            .validate(u64::try_from(file.len()).expect("len"))
            .expect("valid");
        assert_eq!(drive(&file).expect("driven"), record);
        let [en, de, extra] = [&record.streams[0], &record.streams[1], &record.streams[2]];
        // The enabled track is the default.
        assert!(!en.is_default && de.is_default && !extra.is_default);
        assert_eq!(record.default_stream(), Some(de));
        assert_eq!(
            (en.track_ref, en.language.as_deref(), en.name.as_deref()),
            (1, Some("eng"), Some("English"))
        );
        // `elng` wins over the packed code; `und` says nothing.
        assert_eq!(de.language.as_deref(), Some("de-AT"));
        assert_eq!(extra.language, None);
        assert_eq!(
            [en.role, de.role, extra.role],
            [StreamRole::Main, StreamRole::Dub, StreamRole::Commentary]
        );
        assert_eq!([en.alt_group, extra.alt_group], [Some(1), None]);
        assert_eq!(en.bitrate_kbps, Some(64));
        assert_eq!(de.duration.map(|d| d.ms), Some(72_500));
        assert_eq!(en.codec, Some(AudioCodec::Aac));
        assert_eq!(en.format.aac_profile, Some(AacProfile::Lc));
        assert_eq!(record.duration.map(|d| d.ms), Some(72_500));
    }

    #[test]
    fn an_unusable_extended_language_or_long_name_keeps_what_is_usable() {
        let long: &'static str = Box::leak(
            "n".repeat(crate::MAX_STREAM_NAME_BYTES + 1)
                .into_boxed_str(),
        );
        let file = crate::fixtures::multitrack_m4b(&[
            crate::fixtures::FixtureTrack {
                extended_language: Some("en US"),
                ..track(1, *b"eng")
            },
            crate::fixtures::FixtureTrack {
                name: Some(long),
                ..track(2, *b"deu")
            },
        ]);
        let record = read_all(&file).expect("record");
        assert_eq!(record.streams[0].language.as_deref(), Some("eng"));
        assert_eq!(
            record.streams[1].name.as_deref().map(str::len),
            Some(crate::MAX_STREAM_NAME_BYTES)
        );
        assert!(record.truncated, "a cut name marks the record");
    }

    #[test]
    fn a_file_whose_tracks_are_all_disabled_defaults_to_the_first() {
        let file = crate::fixtures::multitrack_m4b(&[track(4, *b"eng"), track(5, *b"fra")]);
        let record = read_all(&file).expect("record");
        assert_eq!(record.default_stream().map(|s| s.track_ref), Some(4));
    }

    #[test]
    fn a_track_with_a_chapter_track_of_its_own_keeps_its_chapters() {
        let english: &[(&str, u32)] = &[("Opening", 0), ("One", 30_000)];
        let german: &[(&str, u32)] = &[("Anfang", 0), ("Eins", 32_500), ("Zwei", 50_000)];
        let file = crate::fixtures::multitrack_m4b_with_chapters(
            &[track(1, *b"eng"), track(2, *b"deu"), track(3, *b"fra")],
            &[(1, english), (2, german)],
        );
        let record = read_all(&file).expect("record");
        record
            .validate(u64::try_from(file.len()).expect("len"))
            .expect("valid");
        let titles = |list: &[crate::Chapter]| {
            list.iter()
                .map(|c| (c.title.clone(), c.start_ms))
                .collect::<Vec<_>>()
        };
        // The first list named is the file's own, and the English track is
        // marked as playing it (not given a copy); the German track keeps
        // its own; the French track names none.
        assert_eq!(
            titles(&record.chapters),
            vec![("Opening".to_string(), 0), ("One".to_string(), 30_000)]
        );
        assert_eq!(record.chapter_source, Some(ChapterSource::Mp4Track));
        assert!(record.streams[0].chapters.is_empty());
        assert!(record.streams[0].plays_file_chapters);
        assert!(!record.streams[1].plays_file_chapters);
        assert_eq!(
            titles(&record.streams[1].chapters),
            vec![
                ("Anfang".to_string(), 0),
                ("Eins".to_string(), 32_500),
                ("Zwei".to_string(), 50_000)
            ]
        );
        assert!(record.streams[2].chapters.is_empty());
        assert!(!record.streams[2].plays_file_chapters);

        // German first: the file-wide list is German's, and English keeps
        // its own.
        let file = crate::fixtures::multitrack_m4b_with_chapters(
            &[track(1, *b"deu"), track(2, *b"eng")],
            &[(1, german), (2, english)],
        );
        let record = read_all(&file).expect("record");
        assert_eq!(titles(&record.chapters)[0].0, "Anfang");
        assert!(record.streams[0].plays_file_chapters);
        assert_eq!(titles(&record.streams[1].chapters)[0].0, "Opening");
        // One audio track: the file-wide list alone, nothing duplicated.
        let file =
            crate::fixtures::multitrack_m4b_with_chapters(&[track(1, *b"eng")], &[(1, english)]);
        let record = read_all(&file).expect("record");
        assert_eq!(record.chapters.len(), 2);
        assert!(record.streams.iter().all(|s| s.chapters.is_empty()));
        assert!(record.streams.iter().all(|s| !s.plays_file_chapters));
    }

    #[test]
    fn tracks_naming_one_chapter_track_all_play_the_file_wide_list() {
        let list: &[(&str, u32)] = &[("Opening", 0), ("One", 30_000)];
        let file = crate::fixtures::multitrack_m4b_sharing_chapters(
            &[track(1, *b"eng"), track(2, *b"deu")],
            list,
        );
        let record = read_all(&file).expect("record");
        record
            .validate(u64::try_from(file.len()).expect("len"))
            .expect("valid");
        assert_eq!(record.chapters.len(), 2);
        assert!(record
            .streams
            .iter()
            .all(|s| s.plays_file_chapters && s.chapters.is_empty()));
    }

    #[test]
    fn two_long_timelines_both_fit_when_the_file_wide_one_is_not_copied() {
        // 1500 chapters each: 3000 in all, under the 4096 limit, so long
        // as the file-wide list counts once.
        let names: Vec<String> = (0..1500).map(|n| format!("C{n}")).collect();
        let list: Vec<(&str, u32)> = names
            .iter()
            .zip(0u32..)
            .map(|(name, n)| (name.as_str(), n * 10))
            .collect();
        let file = crate::fixtures::multitrack_m4b_with_chapters(
            &[track(1, *b"eng"), track(2, *b"deu")],
            &[(1, &list), (2, &list)],
        );
        let record = read_all(&file).expect("record");
        record
            .validate(u64::try_from(file.len()).expect("len"))
            .expect("valid");
        assert_eq!(record.chapters.len(), 1500);
        assert!(record.streams[0].plays_file_chapters);
        assert_eq!(record.streams[1].chapters.len(), 1500);
        assert!(!record.truncated);
    }

    #[test]
    fn a_stream_past_the_cap_has_its_chapter_track_left_unread() {
        // One more audio track than a record holds; the last one's chapter
        // track points past the end of the file, which would fail the read
        // if it were read at all.
        let tracks: Vec<_> = (1..=u32::try_from(crate::MAX_STREAMS + 1).expect("few"))
            .map(|id| track(id, *b"eng"))
            .collect();
        let last = tracks.last().expect("tracks").id;
        let list: &[(&str, u32)] = &[("One", 0), ("Two", 500)];
        let mut file = crate::fixtures::multitrack_m4b_with_chapters(
            &tracks,
            &[(1, list), (last, &[("Lost", 0)])],
        );
        let stco: Vec<usize> = file
            .windows(4)
            .enumerate()
            .filter(|(_, name)| *name == b"stco")
            .map(|(at, _)| at)
            .collect();
        // Audio tracks carry no `stco`: the second is text track 1002's.
        let offset = stco[1] + 4 + 4 + 4;
        file[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        let record = read_all(&file).expect("the dropped stream's chapters are not read");
        assert_eq!(record.streams.len(), crate::MAX_STREAMS);
        assert!(record.truncated, "a stream was dropped");
        assert_eq!(record.chapters.len(), 2);
        assert!(record.streams.iter().all(|s| s.chapters.is_empty()));
    }

    #[test]
    fn a_track_repeating_an_audio_id_has_its_chapter_track_left_unread() {
        // Two audio tracks claim id 1; the record keeps the first, and the
        // second's chapter track (pointing past the end of the file) is
        // not read, nor are its chapters given to the first.
        let list: &[(&str, u32)] = &[("One", 0), ("Two", 500)];
        let mut file = crate::fixtures::multitrack_m4b_with_chapters(
            &[track(1, *b"eng"), track(2, *b"deu"), track(1, *b"fra")],
            &[(1, list), (2, list), (1, &[("Lost", 0)])],
        );
        let stco: Vec<usize> = file
            .windows(4)
            .enumerate()
            .filter(|(_, name)| *name == b"stco")
            .map(|(at, _)| at)
            .collect();
        // Audio tracks carry no `stco`: the third is text track 1003's.
        let offset = stco[2] + 4 + 4 + 4;
        file[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        // The fixture points both id-1 tracks at the first text track; the
        // repeat's `tref/chap` is pointed at its own, 1003.
        let chap = file
            .windows(4)
            .enumerate()
            .filter(|(_, name)| *name == b"chap")
            .map(|(at, _)| at)
            .nth(2)
            .expect("three chapter references");
        file[chap + 4..chap + 8].copy_from_slice(&1003u32.to_be_bytes());
        let record = read_all(&file).expect("the dropped track's chapters are not read");
        assert_eq!(record.streams.len(), 2);
        assert_eq!(record.chapters.len(), 2);
        assert!(record.streams[0].plays_file_chapters);
        assert!(record.streams[0].chapters.is_empty());
    }

    #[test]
    fn stream_chapters_count_against_the_record_limits() {
        let file = crate::fixtures::multitrack_m4b(&[track(1, *b"eng"), track(2, *b"deu")]);
        let size = u64::try_from(file.len()).expect("len");
        let mut record = read_all(&file).expect("record");
        let chapter = |start_ms| crate::Chapter {
            start_ms,
            title: "x".into(),
        };
        record.streams[1].chapters = vec![chapter(5), chapter(1)];
        assert!(matches!(
            record.validate(size),
            Err(crate::RecordError::ChapterOrder)
        ));
        record.streams[1].chapters = vec![chapter(crate::MAX_DURATION_MS + 1)];
        assert!(matches!(
            record.validate(size),
            Err(crate::RecordError::Duration)
        ));
        record.streams[1].chapters = vec![chapter(0); crate::MAX_CHAPTERS + 1];
        assert!(matches!(
            record.validate(size),
            Err(crate::RecordError::TooMany("chapters"))
        ));
    }

    #[test]
    fn a_forged_stream_list_is_refused() {
        let file = crate::fixtures::multitrack_m4b(&[track(1, *b"eng"), track(2, *b"deu")]);
        let size = u64::try_from(file.len()).expect("len");
        let record = read_all(&file).expect("record");
        let refused = |edit: &dyn Fn(&mut TagRecord)| {
            let mut forged = record.clone();
            edit(&mut forged);
            forged.validate(size)
        };
        assert!(matches!(
            refused(&|r| r.streams[1].is_default = true),
            Err(crate::RecordError::Streams(_))
        ));
        assert!(matches!(
            refused(&|r| r.streams[1].track_ref = 1),
            Err(crate::RecordError::Streams(_))
        ));
        assert!(matches!(
            refused(&|r| r.streams[1].track_ref = u64::from(u32::MAX) + 1),
            Err(crate::RecordError::Streams(_))
        ));
        assert!(matches!(
            refused(&|r| r.streams[1].language = Some("en glish".into())),
            Err(crate::RecordError::Streams(_))
        ));
        // The fixture has no file-wide chapters to play.
        assert!(matches!(
            refused(&|r| r.streams[1].plays_file_chapters = true),
            Err(crate::RecordError::Streams(_))
        ));
        assert_eq!(
            refused(&|r| r.streams[1].bitrate_kbps = Some(0)),
            Err(crate::RecordError::Format)
        );
        assert_eq!(
            refused(&|r| r.streams = vec![r.streams[0].clone(); 33]),
            Err(crate::RecordError::TooMany("streams"))
        );
        assert_eq!(
            refused(&|r| r.streams[1].name = Some(String::new())),
            Err(crate::RecordError::BadText("stream name"))
        );
    }

    #[test]
    fn reads_items_chapter_track_and_cover() {
        let file = tagged_m4b();
        let record = drive(&file).expect("read");
        assert_eq!(record, read_all(&file).expect("read all"));
        assert_eq!(record.container, Container::Mp4);
        assert_eq!(record.entries[0].field, TagField::Title);
        assert_eq!(record.entries[0].value, "The Book");
        assert!(record
            .entries
            .iter()
            .any(|e| e.field == TagField::Track && e.value == "3/9"));
        assert!(record.entries.iter().any(|e| e.field
            == TagField::Freeform {
                namespace: Some("com.pilabor.tone".into()),
                name: "AUDIBLE_ASIN".into()
            }
            && e.value == "B000000001"));
        assert!(record
            .entries
            .iter()
            .any(|e| e.field == TagField::Native { id: "tmpo".into() } && e.value == "-2"));
        assert_eq!(record.chapter_source, Some(ChapterSource::Mp4Track));
        assert_eq!(
            record
                .chapters
                .iter()
                .map(|c| (c.start_ms, c.title.as_str()))
                .collect::<Vec<_>>(),
            [(0, "Opening"), (60_000, "Chapter One")]
        );
        assert_eq!(record.duration.map(|d| d.ms), Some(90_000));
        assert_eq!(record.codec(), Some(AudioCodec::Aac));
        let cover = record.cover.expect("cover");
        assert_eq!(cover.format, PictureFormat::Jpeg);
        let at = usize::try_from(cover.span.expect("span").offset).expect("offset");
        assert!(file[at..].starts_with(&[0xFF, 0xD8, 0xFF, 0xDB]));
    }

    #[test]
    fn names_the_audio_tracks_encoding() {
        // The fixture's sample entry is `mp4a`; swapping its type swaps the
        // codec, and a type the reader does not know reads as none.
        let file = tagged_m4b();
        let at = file.windows(4).position(|w| w == b"mp4a").expect("mp4a");
        for (kind, codec) in [
            (*b"alac", Some(AudioCodec::Alac)),
            (*b"fLaC", Some(AudioCodec::Flac)),
            (*b"Opus", Some(AudioCodec::Opus)),
            (*b"ec-3", Some(AudioCodec::Eac3)),
            (*b"zzzz", None),
        ] {
            let mut other = file.clone();
            other[at..at + 4].copy_from_slice(&kind);
            let record = crate::read_all(&other).expect("record");
            assert_eq!(record.codec(), codec);
            assert_eq!(
                codec.map(AudioCodec::is_lossless),
                codec.map(|c| matches!(c, AudioCodec::Alac | AudioCodec::Flac))
            );
            record
                .validate(u64::try_from(other.len()).expect("len"))
                .expect("valid");
        }
        // No entries: the type bytes that follow are not a sample entry.
        let mut empty = file.clone();
        empty[at - 8..at - 4].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(crate::read_all(&empty).expect("record").codec(), None);
    }

    #[test]
    fn reads_the_aac_profile_rate_and_channels() {
        use crate::fixtures::tagged_m4b_with_audio_config;
        use crate::{AacProfile, AudioFormat};
        let format = |asc: &[u8]| {
            let file = tagged_m4b_with_audio_config(asc);
            let record = crate::read_all(&file).expect("record");
            record
                .validate(u64::try_from(file.len()).expect("len"))
                .expect("valid");
            record.format()
        };
        let expect = |channels, rate, profile| AudioFormat {
            channels: Some(channels),
            sample_rate_hz: Some(rate),
            aac_profile: profile,
        };
        // LC, 44.1 kHz, stereo: the plain fixture.
        assert_eq!(
            crate::read_all(&tagged_m4b()).expect("record").format(),
            expect(2, 44_100, Some(AacProfile::Lc))
        );
        // HE-AAC: 22.05 kHz core, 44.1 kHz after SBR, mono; the
        // configuration's channels win over the entry's two.
        assert_eq!(
            format(&[0x2B, 0x8A, 0x08]),
            expect(1, 44_100, Some(AacProfile::He))
        );
        // HE-AAC signalled by a sync extension after an LC config: 24 kHz
        // core, 48 kHz out.
        assert_eq!(
            format(&[0x13, 0x08, 0x56, 0xE5, 0x98]),
            expect(1, 48_000, Some(AacProfile::He))
        );
        // HE-AAC v2 with a mono core plays as stereo at 48 kHz.
        assert_eq!(
            format(&[0xEB, 0x09, 0x88]),
            expect(2, 48_000, Some(AacProfile::HeV2))
        );
        // xHE-AAC through the escaped object type, 48 kHz.
        assert_eq!(
            format(&[0xF9, 0x46, 0x40]),
            expect(2, 48_000, Some(AacProfile::Xhe))
        );
        // An explicit 24-bit rate.
        assert_eq!(
            format(&[0x17, 0x80, 0x2E, 0xE0, 0x10]),
            expect(2, 24_000, Some(AacProfile::Lc))
        );
        // An object type the record does not name, and a config cut
        // short: the entry's own values stand.
        assert_eq!(format(&[0x0A, 0x10]), expect(2, 44_100, None));
        assert_eq!(format(&[0x12]), expect(2, 44_100, None));
    }

    #[test]
    fn reads_flac_from_dfla_and_skips_version_2_entries() {
        use crate::fixtures::tagged_m4b_with_sample_entry;
        // A 96 kHz, 6-channel STREAMINFO; the entry itself says 44.1 kHz
        // stereo, as the legacy field cannot hold 96,000.
        let mut streaminfo = vec![0u8; 34];
        let packed: u64 = (96_000u64 << 44) | (5u64 << 41) | (23u64 << 36) | 96_000;
        streaminfo[10..18].copy_from_slice(&packed.to_be_bytes());
        let mut dfla = vec![0u8, 0, 0, 0, 0x80, 0, 0, 34];
        dfla.extend_from_slice(&streaminfo);
        let file = tagged_m4b_with_sample_entry(b"fLaC", &mp4_box(b"dfLa", &dfla));
        let record = crate::read_all(&file).expect("record");
        assert_eq!(record.codec(), Some(AudioCodec::Flac));
        assert_eq!(record.format().sample_rate_hz, Some(96_000));
        assert_eq!(record.format().channels, Some(6));
        // Without dfLa the entry's own values stand.
        let bare = tagged_m4b_with_sample_entry(b"fLaC", &[]);
        let record = crate::read_all(&bare).expect("record");
        assert_eq!(record.format().sample_rate_hz, Some(44_100));
        // A version 2 entry keeps constants where the values were.
        let mut v2 = tagged_m4b();
        let at = v2.windows(4).position(|w| w == b"mp4a").expect("mp4a");
        v2[at + 12..at + 14].copy_from_slice(&2u16.to_be_bytes());
        let record = crate::read_all(&v2).expect("record");
        assert_eq!(record.codec(), Some(AudioCodec::Aac));
        assert!(record.format().is_unknown());
    }

    #[test]
    fn a_record_with_an_impossible_format_is_refused() {
        let file = tagged_m4b();
        let size = u64::try_from(file.len()).expect("len");
        let record = crate::read_all(&file).expect("record");
        let refused = |edit: &dyn Fn(&mut TagRecord)| {
            let mut forged = record.clone();
            edit(&mut forged);
            forged.validate(size)
        };
        let format_error = Err(crate::RecordError::Format);
        assert_eq!(
            refused(&|r| r.streams[0].format.channels = Some(0)),
            format_error
        );
        assert_eq!(
            refused(&|r| r.streams[0].format.channels = Some(33)),
            format_error
        );
        assert_eq!(
            refused(&|r| r.streams[0].format.sample_rate_hz = Some(0)),
            format_error
        );
        assert_eq!(
            refused(&|r| r.streams[0].format.sample_rate_hz = Some(768_001)),
            format_error
        );
        // A profile on audio that is not AAC.
        assert_eq!(
            refused(&|r| r.streams[0].codec = Some(AudioCodec::Alac)),
            format_error
        );
        assert_eq!(
            refused(&|r| r.streams[0].format.channels = Some(crate::MAX_CHANNELS)),
            Ok(())
        );
    }

    #[test]
    fn a_record_whose_codec_the_container_cannot_hold_is_refused() {
        let size = |file: &[u8]| u64::try_from(file.len()).expect("len");
        for file in [
            crate::fixtures::tagged_mp3(),
            crate::fixtures::tagged_flac(),
            crate::fixtures::tagged_ogg_opus(),
        ] {
            let record = crate::read_all(&file).expect("record");
            let own = match record.container {
                Container::Mp3 => AudioCodec::Mp3,
                Container::Flac => AudioCodec::Flac,
                Container::Ogg => AudioCodec::Opus,
                Container::Mp4 | Container::Matroska | Container::Webm => {
                    unreachable!("not an MP4 fixture")
                }
            };
            assert_eq!(record.codec(), Some(own));
            assert!(!record.container.content_type().is_empty());
            record.validate(size(&file)).expect("valid");
            for wrong in [None, Some(AudioCodec::Aac)] {
                let mut forged = record.clone();
                forged.streams[0].codec = wrong;
                assert_eq!(forged.validate(size(&file)), Err(crate::RecordError::Codec));
            }
        }
    }

    #[test]
    fn skips_audio_sample_tables() {
        let file = tagged_m4b();
        let mut reader = crate::TagReader::new(u64::try_from(file.len()).expect("len"));
        let mut fetched = 0u64;
        loop {
            match reader.poll() {
                crate::Poll::Done(result) => {
                    result.expect("read");
                    break;
                }
                crate::Poll::Need(spans) => {
                    for span in spans {
                        fetched += span.len;
                        let from = usize::try_from(span.offset).expect("offset");
                        let to = usize::try_from(span.offset + span.len).expect("end");
                        reader
                            .supply(span.offset, file[from..to].to_vec())
                            .expect("supply");
                    }
                }
            }
        }
        // The 200 KB audio stbl is never fetched.
        assert!(fetched < 150_000, "fetched {fetched} bytes");
    }

    #[test]
    fn a_track_pointing_into_moov_falls_back_to_nero() {
        let mut file = tagged_m4b();
        // Point the chapter track's only chunk at the moov box itself.
        let moov_at = file.windows(4).position(|w| w == b"moov").expect("moov") - 4;
        let stco = file.windows(4).position(|w| w == b"stco").expect("stco");
        let at = stco + 4 + 4 + 4;
        file[at..at + 4].copy_from_slice(&u32::try_from(moov_at + 8).expect("fits").to_be_bytes());
        let record = drive(&file).expect("read");
        assert_eq!(record.chapter_source, Some(ChapterSource::Mp4Nero));
        assert_eq!(record.chapters[0].title, "Nero");
    }

    #[test]
    fn nero_chapters_are_the_fallback() {
        let body = {
            let mut b = vec![0, 0, 0, 0, 2];
            for (start, title) in [(0u64, "A"), (50_000_000, "B")] {
                b.extend_from_slice(&start.to_be_bytes());
                b.push(1);
                b.extend_from_slice(title.as_bytes());
            }
            b
        };
        assert_eq!(
            nero_chapters(&body),
            [(0, "A".to_string()), (5_000, "B".to_string())]
        );
    }

    #[test]
    fn integers_decode_by_width() {
        assert_eq!(integer(&[0xFF], true), Some(-1));
        assert_eq!(integer(&[0xFF], false), Some(255));
        assert_eq!(
            integer(&[0x80, 0, 0, 0, 0, 0, 0, 0], true),
            Some(i128::from(i64::MIN))
        );
        assert_eq!(integer(&[0; 5], false), None);
    }

    #[test]
    fn no_moov_is_malformed() {
        let file = mp4_box(b"ftyp", b"M4B \0\0\0\0");
        assert!(matches!(drive(&file), Err(TagError::Malformed { .. })));
    }
}
