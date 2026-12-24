//! Progressive (non-fragmented) MP4 structure parsing.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::Path;

use crate::boxutil::{
    ensure_table_entries, find_child, read_box_header, read_fourcc, read_full_box_version_flags,
    read_u32, read_u64, walk_children, BoxHeader, FourCC, AAVD, CHAP, CO64, ENCA, FTYP, HDLR,
    MAX_MP4_TABLE_ENTRIES, MDAT, MDHD, MDIA, MINF, MOOV, MP4A, MVHD, STBL, STCO, STSC, STSD, STSZ,
    STTS, STZ2, TKHD, TRAK, TREF,
};
use crate::edit::find_child_in_range;
use crate::error::{Mp4Error, Result};
use crate::samples::{build_samples, ChunkMapEntry, SampleInfo};

/// Codec or encryption FourCC found in the track's sample description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleEntryKind {
    /// Audible Adrm encrypted AAC (`aavd`).
    Aavd,
    /// Clear AAC (`mp4a`).
    Mp4a,
    /// Common Encryption audio (`enca`).
    Enca,
    /// Opaque error wrapped from `anyhow`.
    Other(FourCC),
}

/// Parsed progressive (non-fragmented) MP4 relevant to remux.
#[derive(Debug)]
pub struct Mp4File {
    /// Absolute path to the MP4 file that was parsed.
    pub path: std::path::PathBuf,
    /// Total file size in bytes.
    pub file_size: u64,
    /// ISO-BMFF `ftyp` (file type) FourCC.
    pub ftyp: BoxHeader,
    /// ISO-BMFF `moov` (movie metadata) FourCC.
    pub moov: BoxHeader,
    /// ISO-BMFF `mdat` (media data) FourCC.
    pub mdat: BoxHeader,
    /// Primary brand FourCC from `ftyp` (e.g. `M4A `, `isom`).
    pub major_brand: FourCC,
    /// Compatible brand FourCCs advertised in `ftyp`.
    pub compatible_brands: Vec<FourCC>,
    /// Movie-header timescale (ticks per second).
    pub mvhd_timescale: u32,
    /// Movie-header duration in [`Self::mvhd_timescale`] ticks.
    pub mvhd_duration: u64,
    /// The first audio track in `moov`, which every single-stream reader
    /// (decode, packaging, chapter timing) works on.
    pub audio: AudioTrack,
    /// The audio tracks after [`Self::audio`], in `moov` order: another
    /// language or another quality of the same recording. A track that does
    /// not parse is left out here (a remux then drops it), and at most
    /// [`MAX_AUDIO_TRACKS`] tracks are read in all.
    pub more_audio: Vec<AudioTrack>,
    /// The chapter `text` tracks the audio tracks name
    /// ([`AudioTrack::chapter_track`]), in `moov` order. Read only for a
    /// file of several audio tracks, whose languages may each follow a
    /// timeline of their own; a remux of one track writes its chapters
    /// again from the caller's list.
    pub chapter_tracks: Vec<ChapterTrack>,
    /// Raw moov bytes (including header) — used when rewriting with patched stsd.
    pub moov_bytes: Vec<u8>,
    /// Raw `ftyp` box bytes (including header) for remux / patch.
    pub ftyp_bytes: Vec<u8>,
}

/// The most audio tracks [`parse_mp4`] reads from one file, the first
/// included; later ones are ignored. Matches the tag reader's stream cap, so a
/// remux keeps every stream the library recorded.
pub const MAX_AUDIO_TRACKS: usize = 32;

/// The most samples (chapters) [`parse_mp4`] reads from one chapter track; a
/// track with more is left out. Matches the tag reader's chapter cap.
pub const MAX_CHAPTER_SAMPLES: usize = 4096;

/// The largest chapter title sample [`parse_mp4`] takes, in bytes; a track
/// with a larger one is left out. Matches the tag reader's cap.
pub const MAX_CHAPTER_SAMPLE_BYTES: u32 = 16 * 1024;

/// A chapter `text` track: one title per sample, each lasting as long as its
/// chapter.
#[derive(Debug)]
pub struct ChapterTrack {
    /// The track's id from `tkhd`, which `tref`/`chap` names it by; never 0,
    /// and never the id of an audio track.
    pub track_id: u32,
    /// Media timescale (ticks per second) for this track; never 0.
    pub timescale: u32,
    /// Absolute file offset of the 4-byte sample-entry type inside `stsd`.
    pub sample_entry_type_offset: u64,
    /// The titles' places and times, at most [`MAX_CHAPTER_SAMPLES`] of at
    /// most [`MAX_CHAPTER_SAMPLE_BYTES`] each, all inside the file and
    /// outside its `moov`.
    pub samples: Vec<SampleInfo>,
}

/// Parsed audio track summary (timescale, samples, codec).
#[derive(Debug)]
pub struct AudioTrack {
    /// ISO-BMFF `trak` (track) FourCC.
    pub trak: BoxHeader,
    /// The track's id from `tkhd`, which other boxes and readers name it
    /// by (the tag reader's `track_ref`); `None` when the track has no
    /// readable `tkhd`.
    pub track_id: Option<u32>,
    /// Whether `tkhd` marks the track enabled, so a player that is told
    /// nothing else plays it; false when it has no readable `tkhd`.
    pub enabled: bool,
    /// The id of the chapter track this one names by `tref`/`chap`: the first
    /// named that is among [`Mp4File::chapter_tracks`].
    pub chapter_track: Option<u32>,
    /// Media timescale (ticks per second) for this track.
    pub timescale: u32,
    /// Track duration in media timescale ticks.
    pub duration: u64,
    /// Codec or encryption FourCC found in the track's sample description.
    pub sample_entry_kind: SampleEntryKind,
    /// Absolute file offset of the 4-byte sample-entry type inside stsd.
    pub sample_entry_type_offset: u64,
    /// Decoded sample table (offsets, sizes, durations) for this track.
    pub samples: Vec<SampleInfo>,
}

/// Parses top-level boxes and the primary audio track from an MP4/M4A/M4B file.
///
/// # Arguments
///
/// * `path` - Filesystem path involved in this operation.
///
/// # Returns
///
/// On success, the inner `Mp4File` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub fn parse_mp4(path: &Path) -> Result<Mp4File> {
    let path = crate::fs_path::validated(path)?;
    let mut file = File::open(&path)?;
    let file_size = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;

    let mut ftyp = None;
    let mut moov = None;
    let mut mdat = None;
    let mut pos = 0u64;
    while pos.saturating_add(8) <= file_size {
        file.seek(SeekFrom::Start(pos))?;
        let header = read_box_header(&mut file)?;
        match header.kind {
            FTYP if ftyp.is_none() => ftyp = Some(header.clone()),
            MOOV if moov.is_none() => moov = Some(header.clone()),
            MDAT if mdat.is_none() => mdat = Some(header.clone()),
            _ => {}
        }
        if header.size == 0 {
            break;
        }
        pos = header.end();
    }

    let ftyp = ftyp.ok_or_else(|| Mp4Error::container("missing ftyp box"))?;
    let moov = moov.ok_or_else(|| Mp4Error::container("missing moov box"))?;
    let mdat = mdat.ok_or_else(|| Mp4Error::container("missing mdat box"))?;

    let (major_brand, compatible_brands) = parse_ftyp(&mut file, &ftyp)?;
    let (mvhd_timescale, mvhd_duration) = parse_mvhd(&mut file, &moov)?;
    let (mut audio, mut more_audio) = parse_audio_tracks(&mut file, &moov, file_size)?;
    let chapter_tracks = if more_audio.is_empty() {
        Vec::new()
    } else {
        let mut tracks: Vec<&mut AudioTrack> = std::iter::once(&mut audio)
            .chain(more_audio.iter_mut())
            .collect();
        parse_chapter_tracks(&mut file, &moov, file_size, &mut tracks)?
    };

    let file_len = file.seek(SeekFrom::End(0))?;
    let ftyp_end = ftyp
        .start
        .checked_add(ftyp.size)
        .ok_or_else(|| Mp4Error::container("ftyp extent overflows"))?;
    let moov_end = moov
        .start
        .checked_add(moov.size)
        .ok_or_else(|| Mp4Error::container("moov extent overflows"))?;
    if ftyp_end > file_len || moov_end > file_len {
        return Err(Mp4Error::container("ftyp/moov extent exceeds file length"));
    }
    let ftyp_len = usize::try_from(ftyp.size)
        .map_err(|_| Mp4Error::container(format!("ftyp too large: {}", ftyp.size)))?;
    let moov_len = usize::try_from(moov.size)
        .map_err(|_| Mp4Error::container(format!("moov too large: {}", moov.size)))?;
    file.seek(SeekFrom::Start(ftyp.start))?;
    let ftyp_bytes = crate::boxutil::read_exact_vec(&mut file, ftyp_len)?;
    file.seek(SeekFrom::Start(moov.start))?;
    let moov_bytes = crate::boxutil::read_exact_vec(&mut file, moov_len)?;

    Ok(Mp4File {
        path: path.to_path_buf(),
        file_size,
        ftyp,
        moov,
        mdat,
        major_brand,
        compatible_brands,
        mvhd_timescale,
        mvhd_duration,
        audio,
        more_audio,
        chapter_tracks,
        moov_bytes,
        ftyp_bytes,
    })
}

/// Reads major brand and compatible-brand FourCCs from an `ftyp` box.
fn parse_ftyp(file: &mut File, ftyp: &BoxHeader) -> Result<(FourCC, Vec<FourCC>)> {
    file.seek(SeekFrom::Start(ftyp.content_start()))?;
    let major = read_fourcc(file)?;
    let _minor = read_u32(file)?;
    let mut brands = Vec::new();
    let end = ftyp.end();
    while file.stream_position()? + 4 <= end {
        brands.push(read_fourcc(file)?);
    }
    Ok((major, brands))
}

/// Reads movie timescale (ticks/s) and duration from `mvhd` (v0 32-bit or v1 64-bit).
fn parse_mvhd(file: &mut File, moov: &BoxHeader) -> Result<(u32, u64)> {
    let mvhd = find_child(file, moov.content_start(), moov.end(), MVHD)?
        .ok_or_else(|| Mp4Error::container("missing mvhd"))?;
    file.seek(SeekFrom::Start(mvhd.content_start()))?;
    let (version, _) = read_full_box_version_flags(file)?;
    let (timescale, duration) = if version == 1 {
        let _ctime = read_u64(file)?;
        let _mtime = read_u64(file)?;
        let timescale = read_u32(file)?;
        let duration = read_u64(file)?;
        (timescale, duration)
    } else {
        let _ctime = read_u32(file)?;
        let _mtime = read_u32(file)?;
        let timescale = read_u32(file)?;
        let duration = u64::from(read_u32(file)?);
        (timescale, duration)
    };
    Ok((timescale, duration))
}

/// Walks `moov` for its audio `trak`s: the first must parse, and later ones
/// that do not are skipped.
///
/// Every track's sample table shares one budget of
/// [`MAX_MP4_TABLE_ENTRIES`] samples, the most a single track may hold, so
/// 32 tracks cannot hold 32 times the memory one may. A track spends its
/// declared sample count before its tables are expanded, whether or not it
/// then parses, so tracks that fail late cannot repeat the work without
/// limit. The first track spends first; a later track that would overrun
/// what is left is skipped. So is a later track whose samples lie outside the file, or whose
/// boxes use a header form the `moov` editor does not rewrite (a 64-bit or
/// to-end size), since a remux could not write it: the first track is held
/// to neither, as before.
///
/// # Returns
///
/// The first audio track, and up to [`MAX_AUDIO_TRACKS`] − 1 more in `moov`
/// order.
///
/// # Errors
///
/// No audio track, or a first audio track that does not parse.
fn parse_audio_tracks(
    file: &mut File,
    moov: &BoxHeader,
    file_size: u64,
) -> Result<(AudioTrack, Vec<AudioTrack>)> {
    let mut first: Option<AudioTrack> = None;
    let mut more = Vec::new();
    let mut budget = MAX_MP4_TABLE_ENTRIES;
    walk_children(
        file,
        moov.content_start(),
        moov.end(),
        |file, header| -> Result<()> {
            if header.kind != TRAK || more.len() + 1 >= MAX_AUDIO_TRACKS {
                return Ok(());
            }
            if first.is_none() {
                first = try_parse_trak(file, header, *b"soun", &mut budget)?;
            } else if let Ok(Some(track)) = try_parse_trak(file, header, *b"soun", &mut budget) {
                if track.samples.iter().all(|sample| {
                    sample
                        .offset
                        .checked_add(u64::from(sample.size))
                        .is_some_and(|end| end <= file_size)
                }) && matches!(editable_trak(file, header), Ok(true))
                {
                    more.push(track);
                }
            }
            Ok(())
        },
    )?;
    let first = first.ok_or_else(|| Mp4Error::container("no audio track found in moov"))?;
    Ok((first, more))
}

/// Reads the chapter `text` tracks `audio` names, and sets each audio
/// track's [`AudioTrack::chapter_track`].
///
/// A chapter track that does not parse, is larger than a chapter list gets,
/// has a sample outside the file or inside `moov`, shares its id with an
/// earlier or an audio track, or uses a header form the `moov` editor does
/// not rewrite is left out: a remux then drops it, and never fails for it.
///
/// # Arguments
///
/// * `file` - The MP4 being read.
/// * `moov` - Its movie box.
/// * `file_size` - The file's length in bytes.
/// * `audio` - The audio tracks read, at most [`MAX_AUDIO_TRACKS`].
///
/// # Returns
///
/// The chapter tracks, in `moov` order.
///
/// # Errors
///
/// A `moov` whose children do not walk.
fn parse_chapter_tracks(
    file: &mut File,
    moov: &BoxHeader,
    file_size: u64,
    audio: &mut [&mut AudioTrack],
) -> Result<Vec<ChapterTrack>> {
    let named: Vec<Vec<u32>> = audio
        .iter()
        .map(|track| read_chapter_refs(file, &track.trak).unwrap_or_default())
        .collect();
    let taken: Vec<u32> = audio.iter().filter_map(|track| track.track_id).collect();
    let mut found: Vec<ChapterTrack> = Vec::new();
    walk_children(
        file,
        moov.content_start(),
        moov.end(),
        |file, header| -> Result<()> {
            if header.kind != TRAK {
                return Ok(());
            }
            let Ok(Some(id)) = read_track_id(file, header) else {
                return Ok(());
            };
            if id == 0
                || !named.iter().any(|ids| ids.contains(&id))
                || taken.contains(&id)
                || found.iter().any(|track| track.track_id == id)
            {
                return Ok(());
            }
            let mut budget = MAX_CHAPTER_SAMPLES;
            let Ok(Some(track)) = try_parse_trak(file, header, *b"text", &mut budget) else {
                return Ok(());
            };
            let placed = track.samples.iter().all(|sample| {
                sample.size <= MAX_CHAPTER_SAMPLE_BYTES
                    && sample
                        .offset
                        .checked_add(u64::from(sample.size))
                        .is_some_and(|end| {
                            end <= file_size && (end <= moov.start || sample.offset >= moov.end())
                        })
            });
            // An audio sample entry in a text track is no chapter list.
            let text = matches!(track.sample_entry_kind, SampleEntryKind::Other(_));
            if placed
                && text
                && track.timescale != 0
                && !track.samples.is_empty()
                && matches!(editable_trak(file, header), Ok(true))
            {
                found.push(ChapterTrack {
                    track_id: id,
                    timescale: track.timescale,
                    sample_entry_type_offset: track.sample_entry_type_offset,
                    samples: track.samples,
                });
            }
            Ok(())
        },
    )?;
    for (track, ids) in audio.iter_mut().zip(named) {
        track.chapter_track = ids
            .into_iter()
            .find(|id| found.iter().any(|chapters| chapters.track_id == *id));
    }
    Ok(found)
}

/// The track ids `trak` names as its chapters (`tref`/`chap`), the first
/// [`MAX_AUDIO_TRACKS`] of them; empty when it names none.
///
/// # Errors
///
/// An I/O error, or a box header that does not parse.
fn read_chapter_refs(file: &mut File, trak: &BoxHeader) -> Result<Vec<u32>> {
    let Some(tref) = find_child(file, trak.content_start(), trak.end(), TREF)? else {
        return Ok(Vec::new());
    };
    let Some(chap) = find_child(file, tref.content_start(), tref.end(), CHAP)? else {
        return Ok(Vec::new());
    };
    file.seek(SeekFrom::Start(chap.content_start()))?;
    let mut ids = Vec::new();
    while ids.len() < MAX_AUDIO_TRACKS && file.stream_position()?.saturating_add(4) <= chap.end() {
        ids.push(read_u32(file)?);
    }
    Ok(ids)
}

/// Whether every box of `trak` that a remux edits (the track and its
/// `mdia`, `minf` and `stbl` containers, with their children) uses the
/// plain 32-bit header the `moov` editor walks.
///
/// # Errors
///
/// A box that does not parse.
fn editable_trak(file: &mut File, trak: &BoxHeader) -> Result<bool> {
    let mut boxes = vec![trak.clone()];
    let mut containers = vec![trak.clone()];
    while let Some(container) = containers.pop() {
        walk_children(
            file,
            container.content_start(),
            container.end(),
            |_, child| -> Result<()> {
                if child.kind == MDIA || child.kind == MINF || child.kind == STBL {
                    containers.push(child.clone());
                }
                boxes.push(child.clone());
                Ok(())
            },
        )?;
    }
    // The raw size field: 0 (to the end) and 1 (64-bit) are the forms the
    // editor does not walk.
    for header in &boxes {
        file.seek(SeekFrom::Start(header.start))?;
        if header.header_len != 8 || read_u32(file)? < 8 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Parses one `trak` when its handler is `handler`; `Ok(None)` for another handler or an
/// incomplete track.
///
/// # Arguments
///
/// * `file` - The MP4 being read.
/// * `trak` - The track's box.
/// * `handler` - The `hdlr` type wanted: `soun` for audio, `text` for
///   chapters.
/// * `budget` - The samples left to expand; the track's declared count is
///   taken from it before expansion, and a larger count is refused.
///
/// # Errors
///
/// A track that does not parse, or one over `budget`.
fn try_parse_trak(
    file: &mut File,
    trak: &BoxHeader,
    handler: [u8; 4],
    budget: &mut usize,
) -> Result<Option<AudioTrack>> {
    let mdia = match find_child(file, trak.content_start(), trak.end(), MDIA)? {
        Some(b) => b,
        None => return Ok(None),
    };
    let hdlr = match find_child(file, mdia.content_start(), mdia.end(), HDLR)? {
        Some(b) => b,
        None => return Ok(None),
    };
    file.seek(SeekFrom::Start(hdlr.content_start()))?;
    let (_version, _) = read_full_box_version_flags(file)?;
    let _pre = read_u32(file)?;
    if read_fourcc(file)?.0 != handler {
        return Ok(None);
    }

    let track_id = read_track_id(file, trak)?;
    let enabled = track_id.is_some() && read_enabled(file, trak)?;
    let mdhd = find_child(file, mdia.content_start(), mdia.end(), MDHD)?
        .ok_or_else(|| Mp4Error::container("audio track missing mdhd"))?;
    file.seek(SeekFrom::Start(mdhd.content_start()))?;
    let (version, _) = read_full_box_version_flags(file)?;
    let (timescale, duration) = if version == 1 {
        let _c = read_u64(file)?;
        let _m = read_u64(file)?;
        (read_u32(file)?, read_u64(file)?)
    } else {
        let _c = read_u32(file)?;
        let _m = read_u32(file)?;
        (read_u32(file)?, u64::from(read_u32(file)?))
    };

    let minf = find_child(file, mdia.content_start(), mdia.end(), MINF)?
        .ok_or_else(|| Mp4Error::container("audio track missing minf"))?;
    let stbl = find_child(file, minf.content_start(), minf.end(), STBL)?
        .ok_or_else(|| Mp4Error::container("audio track missing stbl"))?;

    let (sample_entry_kind, sample_entry_type_offset) = parse_stsd(file, &stbl)?;
    let stts = parse_stts(file, &stbl)?;
    let stsc = parse_stsc(file, &stbl)?;
    let sample_sizes = parse_stsz(file, &stbl, budget)?;
    let chunk_offsets = parse_chunk_offsets(file, &stbl)?;

    let samples = build_samples(&stts, &stsc, &sample_sizes, &chunk_offsets)?;

    Ok(Some(AudioTrack {
        trak: trak.clone(),
        track_id,
        enabled,
        chapter_track: None,
        timescale,
        duration,
        sample_entry_kind,
        sample_entry_type_offset,
        samples,
    }))
}

/// Reads the track id from `trak`'s `tkhd`.
///
/// # Returns
///
/// `None` when the track has no `tkhd`, or one too short to hold the id.
///
/// # Errors
///
/// An I/O error, or a box header that does not parse.
fn read_track_id(file: &mut File, trak: &BoxHeader) -> Result<Option<u32>> {
    let Some(tkhd) = find_child(file, trak.content_start(), trak.end(), TKHD)? else {
        return Ok(None);
    };
    if tkhd.content_start() + 4 > tkhd.end() {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(tkhd.content_start()))?;
    let (version, _) = read_full_box_version_flags(file)?;
    // Creation and modification times come first: 64-bit in version 1.
    let times: u8 = if version == 1 { 16 } else { 8 };
    if tkhd.content_start() + 4 + u64::from(times) + 4 > tkhd.end() {
        return Ok(None);
    }
    file.seek(SeekFrom::Current(i64::from(times)))?;
    Ok(Some(read_u32(file)?))
}

/// Reads the `track_enabled` flag from `trak`'s `tkhd`; false without one.
///
/// # Errors
///
/// An I/O error, or a box header that does not parse.
fn read_enabled(file: &mut File, trak: &BoxHeader) -> Result<bool> {
    let Some(tkhd) = find_child(file, trak.content_start(), trak.end(), TKHD)? else {
        return Ok(false);
    };
    file.seek(SeekFrom::Start(tkhd.content_start()))?;
    let (_version, flags) = read_full_box_version_flags(file)?;
    Ok(flags & 0x01 != 0)
}

/// Reads the first sample-entry FourCC and its absolute type-field offset from `stsd`.
fn parse_stsd(file: &mut File, stbl: &BoxHeader) -> Result<(SampleEntryKind, u64)> {
    let stsd = find_child(file, stbl.content_start(), stbl.end(), STSD)?
        .ok_or_else(|| Mp4Error::container("missing stsd"))?;
    file.seek(SeekFrom::Start(stsd.content_start()))?;
    let (_version, _) = read_full_box_version_flags(file)?;
    let entry_count = read_u32(file)?;
    if entry_count == 0 {
        return Err(Mp4Error::container("stsd has no sample entries"));
    }
    // First sample entry header.
    let _entry_size = read_u32(file)?;
    let type_offset = file.stream_position()?;
    let entry_type = read_fourcc(file)?;
    let kind = match entry_type {
        AAVD => SampleEntryKind::Aavd,
        MP4A => SampleEntryKind::Mp4a,
        ENCA => SampleEntryKind::Enca,
        other => SampleEntryKind::Other(other),
    };
    Ok((kind, type_offset))
}

/// Reads `(sample_count, sample_delta)` runs from `stts` (media-timescale ticks).
fn parse_stts(file: &mut File, stbl: &BoxHeader) -> Result<Vec<(u32, u32)>> {
    let stts = find_child(file, stbl.content_start(), stbl.end(), STTS)?
        .ok_or_else(|| Mp4Error::container("missing stts"))?;
    file.seek(SeekFrom::Start(stts.content_start()))?;
    let (_version, _) = read_full_box_version_flags(file)?;
    let entry_count = read_u32(file)?;
    // version/flags (4) + entry_count (4) already consumed.
    let available = stts.content_len().saturating_sub(8);
    let n = ensure_table_entries(entry_count, 8, available, "stts")?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let sample_count = read_u32(file)?;
        let sample_delta = read_u32(file)?;
        out.push((sample_count, sample_delta));
    }
    Ok(out)
}

/// Reads chunk-to-sample map entries from `stsc`.
fn parse_stsc(file: &mut File, stbl: &BoxHeader) -> Result<Vec<ChunkMapEntry>> {
    let stsc = find_child(file, stbl.content_start(), stbl.end(), STSC)?
        .ok_or_else(|| Mp4Error::container("missing stsc"))?;
    file.seek(SeekFrom::Start(stsc.content_start()))?;
    let (_version, _) = read_full_box_version_flags(file)?;
    let entry_count = read_u32(file)?;
    let available = stsc.content_len().saturating_sub(8);
    let n = ensure_table_entries(entry_count, 12, available, "stsc")?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(ChunkMapEntry {
            first_chunk: read_u32(file)?,
            samples_per_chunk: read_u32(file)?,
            sample_description_index: read_u32(file)?,
        });
    }
    Ok(out)
}

/// Reads per-sample sizes from `stsz`; rejects compact `stz2`, missing
/// tables and a table of more than `budget` samples, and takes the table's
/// count from `budget` before allocating it.
fn parse_stsz(file: &mut File, stbl: &BoxHeader, budget: &mut usize) -> Result<Vec<u32>> {
    if let Some(stsz) = find_child(file, stbl.content_start(), stbl.end(), STSZ)? {
        file.seek(SeekFrom::Start(stsz.content_start()))?;
        let (_version, _) = read_full_box_version_flags(file)?;
        let sample_size = read_u32(file)?;
        let sample_count = read_u32(file)?;
        // version/flags (4) + sample_size (4) + sample_count (4).
        let available = stsz.content_len().saturating_sub(12);
        let Some(left) = usize::try_from(sample_count)
            .ok()
            .and_then(|count| budget.checked_sub(count))
        else {
            return Err(Mp4Error::container(format!(
                "stsz sample_count {sample_count} exceeds the {budget} samples left to read"
            )));
        };
        *budget = left;
        if sample_size != 0 {
            // Constant size: no per-sample table bytes; still bound the Vec length.
            let n = ensure_table_entries(sample_count, 1, MAX_MP4_TABLE_ENTRIES as u64, "stsz")?;
            return Ok(vec![sample_size; n]);
        }
        let n = ensure_table_entries(sample_count, 4, available, "stsz")?;
        let mut sizes = Vec::with_capacity(n);
        for _ in 0..n {
            sizes.push(read_u32(file)?);
        }
        return Ok(sizes);
    }
    if find_child(file, stbl.content_start(), stbl.end(), STZ2)?.is_some() {
        return Err(Mp4Error::container(
            "compact sample size (stz2) is not supported yet",
        ));
    }
    Err(Mp4Error::container("missing stsz"))
}

/// Reads 32-bit `stco` or 64-bit `co64` chunk file offsets; errors when both are missing.
fn parse_chunk_offsets(file: &mut File, stbl: &BoxHeader) -> Result<Vec<u64>> {
    if let Some(stco) = find_child(file, stbl.content_start(), stbl.end(), STCO)? {
        file.seek(SeekFrom::Start(stco.content_start()))?;
        let (_version, _) = read_full_box_version_flags(file)?;
        let entry_count = read_u32(file)?;
        let available = stco.content_len().saturating_sub(8);
        let n = ensure_table_entries(entry_count, 4, available, "stco")?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(u64::from(read_u32(file)?));
        }
        return Ok(out);
    }
    if let Some(co64) = find_child(file, stbl.content_start(), stbl.end(), CO64)? {
        file.seek(SeekFrom::Start(co64.content_start()))?;
        let (_version, _) = read_full_box_version_flags(file)?;
        let entry_count = read_u32(file)?;
        let available = co64.content_len().saturating_sub(8);
        let n = ensure_table_entries(entry_count, 8, available, "co64")?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(read_u64(file)?);
        }
        return Ok(out);
    }
    Err(Mp4Error::container("missing stco/co64"))
}

/// Absolute duration of the audio track in milliseconds.
///
/// # Arguments
///
/// * `track` - `track` input for this call.
///
/// # Returns
///
/// `u64` result.
#[must_use]
pub fn track_duration_ms(track: &AudioTrack) -> u64 {
    if track.timescale == 0 {
        return 0;
    }
    track
        .samples
        .last()
        .map(|s| ((s.start_cts + u64::from(s.duration)) * 1000) / u64::from(track.timescale))
        .unwrap_or(0)
}

/// Clear AAC (`mp4a`) decoder config extracted from a progressive MP4/M4A/M4B.
#[derive(Debug, Clone)]
pub struct Mp4aConfig {
    /// Audio sample rate in Hz from the sample entry.
    pub sample_rate: u32,
    /// Channel count from the sample entry.
    pub channels: u16,
    /// AudioSpecificConfig from `esds` DecoderSpecificInfo.
    pub asc: Vec<u8>,
}

/// The audio track's whole sample entry box (size, type and body, its
/// codec configuration box included), as `stsd` holds it, so another file
/// can describe the same samples without decoding them.
///
/// # Errors
///
/// Returns a container error when the entry does not lie inside `moov` or
/// states a size smaller than a box header.
pub fn sample_entry_bytes(mp4: &Mp4File) -> Result<Vec<u8>> {
    let start = mp4
        .audio
        .sample_entry_type_offset
        .checked_sub(4)
        .and_then(|at| at.checked_sub(mp4.moov.start))
        .and_then(|at| usize::try_from(at).ok())
        .ok_or_else(|| Mp4Error::container("sample entry lies before moov"))?;
    let size = mp4
        .moov_bytes
        .get(start..start.saturating_add(4))
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_be_bytes)
        .and_then(|size| usize::try_from(size).ok())
        .ok_or_else(|| Mp4Error::container("sample entry size lies outside moov"))?;
    if size < 8 {
        return Err(Mp4Error::container("sample entry is smaller than a box"));
    }
    mp4.moov_bytes
        .get(start..start.saturating_add(size))
        .map(<[u8]>::to_vec)
        .ok_or_else(|| Mp4Error::container("sample entry runs past moov"))
}

/// Read sample-rate / channel count / ASC from a clear `mp4a` sample entry.
///
/// # Arguments
///
/// * `mp4` - `mp4` input for this call.
///
/// # Returns
///
/// On success, the inner `Mp4aConfig` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
///
/// # Panics
///
/// Panics when an internal invariant does not hold.
pub fn extract_mp4a_config(mp4: &Mp4File) -> Result<Mp4aConfig> {
    if mp4.audio.sample_entry_kind != SampleEntryKind::Mp4a {
        return Err(Mp4Error::container(format!(
            "expected clear mp4a sample entry, found {:?}",
            mp4.audio.sample_entry_kind
        )));
    }
    let moov = &mp4.moov_bytes;
    let type_rel = usize::try_from(
        mp4.audio
            .sample_entry_type_offset
            .checked_sub(mp4.moov.start)
            .ok_or_else(|| Mp4Error::container("sample entry outside moov"))?,
    )
    .map_err(|_| Mp4Error::container("sample entry offset overflow"))?;
    if type_rel < 4 || type_rel + 4 > moov.len() {
        return Err(Mp4Error::container("mp4a type offset invalid"));
    }
    let entry_pos = type_rel - 4;
    let entry_size =
        u32::from_be_bytes(moov[entry_pos..entry_pos + 4].try_into().unwrap()) as usize;
    let entry_end = entry_pos + entry_size;
    if entry_end > moov.len() || entry_size < 36 {
        return Err(Mp4Error::container("mp4a sample entry truncated"));
    }
    // AudioSampleEntry: after size(4)+type(4)+reserved(6)+data_ref(2)+reserved(8)
    // → channelcount(2) + samplesize(2) + pre(2) + reserved(2) + samplerate(4)
    let channels = u16::from_be_bytes(
        moov[entry_pos + 16 + 8..entry_pos + 18 + 8]
            .try_into()
            .unwrap(),
    );
    let rate_fixed = u32::from_be_bytes(
        moov[entry_pos + 24 + 8..entry_pos + 28 + 8]
            .try_into()
            .unwrap(),
    );
    let entry_rate = rate_fixed >> 16;
    let sample_rate = if mp4.audio.timescale > 0 {
        mp4.audio.timescale
    } else {
        entry_rate
    };

    let children_start = entry_pos + 36;
    let esds = find_child_in_range(moov, children_start, entry_end, b"esds")?
        .ok_or_else(|| Mp4Error::container("mp4a missing esds"))?;
    let asc = parse_asc_from_esds(&moov[esds.0..esds.1])?;
    let channels = channels_from_asc(&asc).unwrap_or(channels.max(1));
    if sample_rate == 0 || channels == 0 {
        return Err(Mp4Error::container(
            "mp4a config missing sample rate or channels",
        ));
    }
    Ok(Mp4aConfig {
        sample_rate,
        channels,
        asc,
    })
}

/// Extracts AudioSpecificConfig bytes (descriptor tag `0x05`) from an `esds` box.
fn parse_asc_from_esds(esds_box: &[u8]) -> Result<Vec<u8>> {
    if esds_box.len() < 12 {
        return Err(Mp4Error::container("esds too small"));
    }
    // size(4)+type(4)+version/flags(4) + descriptors
    let mut i = 12;
    while i < esds_box.len() {
        let tag = esds_box[i];
        i += 1;
        let (len, next) = read_expandable_len(esds_box, i)?;
        i = next;
        let end = i
            .checked_add(len)
            .filter(|e| *e <= esds_box.len())
            .ok_or_else(|| Mp4Error::container("esds descriptor truncated"))?;
        if tag == 0x05 {
            return Ok(esds_box[i..end].to_vec());
        }
        if tag == 0x03 {
            // ES_Descriptor: ES_ID(2) + flags(1) [+ optional] then nested descriptors.
            if end - i < 3 {
                return Err(Mp4Error::container("ES_Descriptor truncated"));
            }
            let flags = esds_box[i + 2];
            let mut nest = i + 3;
            if flags & 0x80 != 0 {
                nest += 2; // dependsOn ES_ID
            }
            if flags & 0x40 != 0 {
                if nest >= end {
                    return Err(Mp4Error::container("ES_Descriptor URL truncated"));
                }
                let url_len = esds_box[nest] as usize;
                nest = nest
                    .checked_add(1 + url_len)
                    .ok_or_else(|| Mp4Error::container("ES_Descriptor URL overflow"))?;
            }
            if flags & 0x20 != 0 {
                nest += 2; // OCR ES_ID
            }
            // The optional fields above can claim more bytes than the
            // descriptor holds; that is a malformed file, not a panic.
            let nested = esds_box
                .get(nest..end)
                .ok_or_else(|| Mp4Error::container("ES_Descriptor optional fields truncated"))?;
            if let Some(asc) = find_desc_tag(nested, 0x05)? {
                return Ok(asc);
            }
        } else if tag == 0x04 {
            // DecoderConfigDescriptor fixed header is 13 bytes, then nested.
            if end - i >= 13 {
                if let Some(asc) = find_desc_tag(&esds_box[i + 13..end], 0x05)? {
                    return Ok(asc);
                }
            }
        }
        i = end;
    }
    Err(Mp4Error::container(
        "esds missing DecoderSpecificInfo (tag 0x05)",
    ))
}

/// Scans MPEG-4 descriptors for `want`, descending into `DecoderConfigDescriptor` (tag `0x04`).
fn find_desc_tag(buf: &[u8], want: u8) -> Result<Option<Vec<u8>>> {
    let mut i = 0usize;
    while i < buf.len() {
        let tag = buf[i];
        i += 1;
        let (len, next) = read_expandable_len(buf, i)?;
        i = next;
        let end = i
            .checked_add(len)
            .filter(|e| *e <= buf.len())
            .ok_or_else(|| Mp4Error::container("descriptor truncated"))?;
        if tag == want {
            return Ok(Some(buf[i..end].to_vec()));
        }
        if tag == 0x04 && end - i >= 13 {
            if let Some(asc) = find_desc_tag(&buf[i + 13..end], want)? {
                return Ok(Some(asc));
            }
        }
        i = end;
    }
    Ok(None)
}

/// Reads a 1–4 byte MPEG-4 expandable length; errors when truncated or longer than 4 bytes.
fn read_expandable_len(buf: &[u8], mut i: usize) -> Result<(usize, usize)> {
    let mut length = 0usize;
    for _ in 0..4 {
        if i >= buf.len() {
            return Err(Mp4Error::container("expandable length truncated"));
        }
        let b = buf[i];
        i += 1;
        length = (length << 7) | usize::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Ok((length, i));
        }
    }
    Err(Mp4Error::container("expandable length too long"))
}

/// Channel count from AudioSpecificConfig; `None` when the ASC is too short or config is `0`.
fn channels_from_asc(asc: &[u8]) -> Option<u16> {
    // Minimal ASC: AOT(5) + samplingFrequencyIndex(4) + channelConfiguration(4)
    if asc.len() < 2 {
        return None;
    }
    let freq_idx = ((asc[0] & 0x07) << 1) | (asc[1] >> 7);
    let chan = if freq_idx == 0x0f {
        // Explicit frequency: 24-bit rate follows; channel config after that.
        // AOT(5) + idx(4) + rate(24) = 33 bits → channel bits touch asc[4] and asc[5].
        if asc.len() < 6 {
            return None;
        }
        ((asc[4] >> 7) & 0x01) << 3 | ((asc[5] >> 4) & 0x07)
    } else {
        (asc[1] >> 3) & 0x0f
    };
    if chan == 0 {
        None
    } else {
        Some(u16::from(chan))
    }
}

#[cfg(test)]
mod channels_from_asc_tests {
    use super::channels_from_asc;

    #[test]
    fn explicit_freq_needs_six_bytes() {
        // AOT=2 (AAC LC), freq_idx=0x0f → would formerly panic on 5-byte ASC.
        let short = [0x17, 0x80, 0x00, 0x00, 0x00];
        assert_eq!(channels_from_asc(&short), None);
        // 6 bytes: channelConfiguration = 2 (stereo) after explicit 24-bit rate.
        let ok = [0x17, 0x80, 0x00, 0x00, 0x00, 0x20];
        assert_eq!(channels_from_asc(&ok), Some(2));
    }

    #[test]
    fn indexed_freq_stereo() {
        // AOT=2, freq_idx=3 (48 kHz), channels=2
        let asc = [0x11, 0x90];
        assert_eq!(channels_from_asc(&asc), Some(2));
    }
}

#[cfg(test)]
mod esds_tests {
    use super::parse_asc_from_esds;

    #[test]
    fn optional_fields_longer_than_the_descriptor_are_an_error() {
        // ES_Descriptor of 3 bytes whose flags claim dependsOn + OCR ES_IDs
        // (4 more bytes): used to slice past its end and panic (found by the
        // `mp4_parse` fuzz target).
        let mut esds = vec![0, 0, 0, 17, b'e', b's', b'd', b's', 0, 0, 0, 0];
        esds.extend_from_slice(&[0x03, 0x03, 0x00, 0x01, 0xA0]);
        assert!(parse_asc_from_esds(&esds).is_err());
    }
}
