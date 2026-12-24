//! Remux a progressive MP4 into a faststart M4B, one sample at a time.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::boxutil::FourCC;
use crate::edit::{find_child_in_range, find_direct_child, splice_replace};
use crate::error::{Mp4Error, Result};
use crate::in_place;
use crate::parser::{parse_mp4, AudioTrack, ChapterTrack, Mp4File};
use crate::patch::{pad_moov_to, RESERVED_MOOV_SLACK};
use crate::read::{SampleReader, IO_BUFFER_BYTES};
use crate::samples::select_samples_by_ms;

/// Optional media-time trim window in milliseconds (absolute, pre-rebase).
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct TrimRange {
    /// Trim start offset in milliseconds from the beginning of the audio.
    pub start_ms: u64,
    /// Exclusive end; `None` means "through end of media".
    pub end_ms: Option<u64>,
}

/// Options controlling sample-copy remux (trim window, etc.).
#[derive(Debug, Clone, Default)]
pub struct RemuxOptions {
    /// Optional start/end trim window applied during remux.
    pub trim: Option<TrimRange>,
    /// Keep only the audio track whose `tkhd` id this is (the tag reader's
    /// `track_ref`), so the output holds that one stream; `None` keeps
    /// every audio track.
    pub track: Option<u32>,
}

/// Rewrites sample payloads as they stream from input to output.
///
/// The remuxer moves bytes and rebuilds tables; it never inspects a payload.
/// A caller that has to turn its own ciphertext into plaintext keeps the key and
/// the cipher on its side of this trait, which is how store plugins decrypt
/// their downloads without any of that living here. [`CopySamples`] is the only
/// implementation in this crate.
///
/// Every audio track of the input is kept, so each call names its track: the
/// track's position among the input's audio tracks, `0` for
/// [`crate::Mp4File::audio`] and `n` for `more_audio[n - 1]`.
pub trait SampleTransform {
    /// The original sample indices of `track` kept by the trim, in output order.
    ///
    /// Called once per kept track before any payload, so a transform holding
    /// per-sample state (a table of initialization vectors, say) can narrow it
    /// to the same selection and then index it by output position. A track
    /// the trim leaves empty is dropped without a call.
    ///
    /// # Arguments
    ///
    /// * `track` - The track's position among the input's audio tracks.
    /// * `kept` - The track's original sample indices that are written.
    ///
    /// # Errors
    ///
    /// A transform that cannot handle `track` (no key for it, say) refuses
    /// here, before any byte is written.
    fn retain(&mut self, track: usize, kept: &[usize]) -> Result<()> {
        let _ = (track, kept);
        Ok(())
    }

    /// Rewrite output sample `index` of `track` in place. The length must not
    /// change. Each sample is handed over exactly once, in output order by
    /// [`remux_progressive`] and in any order by
    /// [`remux_progressive_in_place`].
    ///
    /// # Arguments
    ///
    /// * `track` - The track's position among the input's audio tracks.
    /// * `index` - The sample's position in the track's output.
    /// * `payload` - The sample's bytes.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation fails.
    fn sample(&mut self, track: usize, index: usize, payload: &mut [u8]) -> Result<()>;
}

/// Copies every sample through untouched.
#[derive(Debug, Clone, Copy, Default)]
pub struct CopySamples;

impl SampleTransform for CopySamples {
    fn sample(&mut self, _track: usize, _index: usize, _payload: &mut [u8]) -> Result<()> {
        Ok(())
    }
}

/// Inputs for writing a progressive faststart M4B (ftyp + moov + mdat) in one pass.
pub struct ProgressiveWriteInput<'a> {
    /// Raw `moov` bytes used while rewriting sample tables.
    pub moov_bytes: &'a [u8],
    /// File offset where the `moov` box begins.
    pub moov_file_start: u64,
    /// File offset of the sample-entry FourCC inside `stsd`.
    pub sample_entry_type_offset: u64,
    /// Audio track media timescale (ticks per second).
    pub audio_timescale: u32,
    /// Movie-header timescale (ticks per second).
    pub mvhd_timescale: u32,
    /// Per-sample byte sizes copied into the output.
    pub sample_sizes: &'a [u32],
    /// Per-sample durations in media timescale ticks.
    pub durations: &'a [u32],
}

/// What a kept track is, and what it needs beyond its samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackKind {
    /// An audio track.
    Audio {
        /// The track's position among the input's audio tracks.
        source: usize,
        /// The id of the kept chapter track it names by `tref`/`chap`;
        /// `None` leaves it naming none.
        chapters: Option<u32>,
    },
    /// The chapter `text` track of a kept audio track. Its samples are
    /// titles in the clear, so no transform sees them.
    Chapters {
        /// Whether a trim cut it: its edit list then describes a timeline
        /// that is gone, and is dropped.
        trimmed: bool,
    },
}

impl TrackKind {
    /// The one audio track of a caller that hands its own sample plan.
    const ONLY: Self = Self::Audio {
        source: 0,
        chapters: None,
    };

    /// Whether this is an audio track.
    fn is_audio(self) -> bool {
        match self {
            Self::Audio { .. } => true,
            Self::Chapters { .. } => false,
        }
    }
}

/// One track a write keeps: where its sample entry is and the samples it
/// gets.
struct TrackPlan<'a> {
    /// Whether it is audio or an audio track's chapters.
    kind: TrackKind,
    /// File offset of the track's sample-entry FourCC inside `stsd`.
    sample_entry_type_offset: u64,
    /// The track's media timescale (ticks per second).
    timescale: u32,
    /// Byte size of each sample written for the track, in order.
    sample_sizes: &'a [u32],
    /// Duration of each of those samples, in the track's timescale.
    durations: &'a [u32],
    /// The `stsd` entry (1-based) each of those samples uses; `None` when
    /// every sample uses the first.
    descriptions: Option<&'a [u32]>,
}

/// The samples of one kept track of a [`remux_progressive`] input.
struct KeptTrack {
    /// Whether it is audio or an audio track's chapters.
    kind: TrackKind,
    /// File offset of the track's sample-entry FourCC inside `stsd`.
    sample_entry_type_offset: u64,
    /// The track's media timescale (ticks per second).
    timescale: u32,
    /// Input file offset of each kept sample, in output order.
    offsets: Vec<u64>,
    /// Byte size of each kept sample.
    sample_sizes: Vec<u32>,
    /// Duration of each kept sample, in the track's timescale.
    durations: Vec<u32>,
    /// The `stsd` entry (1-based) each kept sample uses.
    descriptions: Vec<u32>,
}

/// Copy (and optionally trim) a progressive MP4 into a faststart M4B, passing
/// every payload through `transform`.
///
/// Every audio track is kept (another language, another quality), each one's
/// samples written contiguously in `mdat` after the track before it, so a
/// reader that wants one stream reads one run of bytes. The trim applies to
/// every track in milliseconds, and a later track it leaves empty is dropped.
///
/// Tracks of any other kind are dropped, the chapter `text` track of the
/// main stream (the enabled audio track, else the first) with them: its
/// chapters are written again after the media, from the caller's list. When
/// several audio tracks are kept, another stream that names a chapter track
/// of its own keeps it, cut and rebased by the same trim, since no caller
/// has that stream's list to write again; those titles follow the audio in
/// `mdat`.
///
/// Sample *payloads* are streamed one buffer at a time. Only the retained sizes,
/// durations, and read offsets are held in memory; the parsed sample table is
/// never cloned.
///
/// # Arguments
///
/// * `input` - The progressive MP4 to read.
/// * `output` - Where the M4B is written.
/// * `opts` - The trim window, if any.
/// * `transform` - Rewrites each payload on its way through.
///
/// # Errors
///
/// An input that does not parse, a trim that leaves the first track empty,
/// a transform that refuses, or an I/O failure.
pub fn remux_progressive(
    input: &Path,
    output: &Path,
    opts: &RemuxOptions,
    transform: &mut dyn SampleTransform,
) -> Result<()> {
    let input = crate::fs_path::validated(input)?;
    let output = crate::fs_path::validated(output)?;
    let mp4 = parse_mp4(&input)?;
    let kept_tracks = keep_tracks(&mp4, opts, transform)?;
    let plans = plans_of(&kept_tracks);

    let mut src = SampleReader::open(&input)?;
    write_tracks(
        &output,
        mp4.moov_bytes.as_slice(),
        mp4.moov.start,
        mp4.mvhd_timescale,
        &plans,
        |track, i, buf| {
            let kept = &kept_tracks[track];
            let size = usize::try_from(kept.sample_sizes[i])
                .map_err(|_| Mp4Error::container("sample size overflow"))?;
            src.read_sample(kept.offsets[i], size, buf)?;
            transform_sample(transform, kept.kind, i, buf)
        },
    )
}

/// [`remux_progressive`] that uses the input up, so the title is never on
/// disk twice: the input's own file becomes the output.
///
/// The payloads are moved to their places inside the input a few MiB at a
/// time and the new `ftyp` and `moov` written in front of them, so the disk
/// holds the larger of the two files and no more. That needs the kept
/// samples to lie in the file in the order they are written, which one
/// audio track's always do; an input whose tracks interleave is remuxed
/// into a second file instead, and the input deleted after it.
///
/// # Arguments
///
/// * `input` - The progressive MP4; gone once this returns `Ok`.
/// * `output` - Where the M4B ends up, on the input's file system.
/// * `opts` - The trim window, if any.
/// * `transform` - Rewrites each payload on its way through. Samples may
///   reach it in any order, each exactly once.
///
/// # Errors
///
/// As [`remux_progressive`]. An input that is refused before a byte of it
/// is moved is left as it was; one whose move fails is deleted, since what
/// is left of it is neither file.
pub fn remux_progressive_in_place(
    input: &Path,
    output: &Path,
    opts: &RemuxOptions,
    transform: &mut dyn SampleTransform,
) -> Result<()> {
    let input = crate::fs_path::validated(input)?;
    let output = crate::fs_path::validated(output)?;
    let mp4 = parse_mp4(&input)?;
    let kept_tracks = keep_tracks(&mp4, opts, transform)?;
    let plans = plans_of(&kept_tracks);
    let offsets: Vec<&[u64]> = kept_tracks.iter().map(|t| t.offsets.as_slice()).collect();
    rewrite_tracks(
        &input,
        &output,
        (mp4.moov_bytes.as_slice(), mp4.moov.start),
        mp4.mvhd_timescale,
        &plans,
        &offsets,
        |track, i, payload| transform_sample(transform, kept_tracks[track].kind, i, payload),
    )
}

/// Hands an audio sample to `transform`; a chapter title passes unchanged.
///
/// # Errors
///
/// What the transform returns.
fn transform_sample(
    transform: &mut dyn SampleTransform,
    kind: TrackKind,
    index: usize,
    payload: &mut [u8],
) -> Result<()> {
    match kind {
        TrackKind::Audio { source, .. } => transform.sample(source, index, payload),
        TrackKind::Chapters { .. } => Ok(()),
    }
}

/// Chooses the audio tracks a remux keeps and the samples of each, telling
/// `transform` which samples of every kept track are written, and after them
/// the chapter tracks that go with them ([`keep_chapter_tracks`]).
///
/// # Errors
///
/// A wanted track that is missing or ambiguous, a trim that leaves the
/// first track empty, or a transform that refuses a track.
fn keep_tracks(
    mp4: &Mp4File,
    opts: &RemuxOptions,
    transform: &mut dyn SampleTransform,
) -> Result<Vec<KeptTrack>> {
    if let Some(wanted) = opts.track {
        let matching = std::iter::once(&mp4.audio)
            .chain(&mp4.more_audio)
            .filter(|track| track.track_id == Some(wanted))
            .count();
        match matching {
            0 => {
                return Err(Mp4Error::container(format!(
                    "no audio track with id {wanted} to keep"
                )))
            }
            1 => {}
            _ => {
                return Err(Mp4Error::container(format!(
                    "{matching} audio tracks share id {wanted}; which to keep is ambiguous"
                )))
            }
        }
    }

    let mut kept_tracks = Vec::with_capacity(1 + mp4.more_audio.len());
    for (source, track) in std::iter::once(&mp4.audio)
        .chain(&mp4.more_audio)
        .enumerate()
    {
        if opts
            .track
            .is_some_and(|wanted| track.track_id != Some(wanted))
        {
            continue;
        }
        let samples = &track.samples;
        let kept = match opts.trim {
            Some(trim) => {
                select_samples_by_ms(samples, track.timescale, trim.start_ms, trim.end_ms)
            }
            None => (0..samples.len()).collect(),
        };
        if kept.is_empty() {
            if source == 0 || opts.track.is_some() {
                return Err(Mp4Error::container(
                    "no samples remain after trim; check brand intro/outro durations",
                ));
            }
            continue;
        }
        transform.retain(source, &kept)?;
        let mut plan = KeptTrack {
            kind: TrackKind::Audio {
                source,
                chapters: None,
            },
            sample_entry_type_offset: track.sample_entry_type_offset,
            timescale: track.timescale,
            offsets: Vec::with_capacity(kept.len()),
            sample_sizes: Vec::with_capacity(kept.len()),
            durations: Vec::with_capacity(kept.len()),
            descriptions: Vec::with_capacity(kept.len()),
        };
        for &index in &kept {
            let sample = &samples[index];
            plan.offsets.push(sample.offset);
            plan.sample_sizes.push(sample.size);
            plan.durations.push(sample.duration);
            plan.descriptions.push(sample.description_index);
        }
        kept_tracks.push(plan);
    }
    keep_chapter_tracks(mp4, opts, &mut kept_tracks);
    Ok(kept_tracks)
}

/// Adds the chapter tracks a remux keeps to `kept`, after the audio, and
/// points the audio tracks that name them at them.
///
/// The main stream's list (the enabled audio track's, else the first's) is
/// left out, for every track that shares it: the caller writes it again. A
/// list the trim leaves empty is left out too.
///
/// # Arguments
///
/// * `mp4` - The input.
/// * `opts` - The trim window, if any.
/// * `kept` - The kept audio tracks.
fn keep_chapter_tracks(mp4: &Mp4File, opts: &RemuxOptions, kept: &mut Vec<KeptTrack>) {
    if kept.len() < 2 {
        return;
    }
    let audio: Vec<&AudioTrack> = std::iter::once(&mp4.audio).chain(&mp4.more_audio).collect();
    let track_of = |kind: TrackKind| match kind {
        TrackKind::Audio { source, .. } => audio.get(source).copied(),
        TrackKind::Chapters { .. } => None,
    };
    let main = kept
        .iter()
        .filter_map(|track| track_of(track.kind))
        .find(|track| track.enabled)
        .or_else(|| kept.first().and_then(|track| track_of(track.kind)));
    let replaced = main.and_then(|track| track.chapter_track);
    let mut lists: Vec<(u32, KeptTrack)> = Vec::new();
    for track in kept.iter_mut() {
        let Some(source) = track_of(track.kind) else {
            continue;
        };
        let Some(id) = source.chapter_track.filter(|id| Some(*id) != replaced) else {
            continue;
        };
        if !lists.iter().any(|(listed, _)| *listed == id) {
            let Some(list) = mp4
                .chapter_tracks
                .iter()
                .find(|chapters| chapters.track_id == id)
                .and_then(|chapters| cut_chapters(chapters, source, opts.trim))
            else {
                continue;
            };
            lists.push((id, list));
        }
        if let TrackKind::Audio { chapters, .. } = &mut track.kind {
            *chapters = Some(id);
        }
    }
    kept.extend(lists.into_iter().map(|(_, list)| list));
}

/// A chapter track's samples as the trim leaves them: a chapter that runs
/// into or out of the audio kept keeps the part inside it, so the first one
/// starts at 0.
///
/// A trim keeps whole audio samples, so the audio may start a little before
/// the window and end a little after it; the chapters follow the audio.
///
/// # Arguments
///
/// * `chapters` - The chapter track.
/// * `audio` - The audio track whose timeline it is on.
/// * `trim` - The trim window, if any.
///
/// # Returns
///
/// `None` when no chapter is left.
fn cut_chapters(
    chapters: &ChapterTrack,
    audio: &AudioTrack,
    trim: Option<TrimRange>,
) -> Option<KeptTrack> {
    // An audio time on the chapter track's clock, to the nearest tick.
    let ticks = |time: u64| {
        let scale = u128::from(audio.timescale.max(1));
        let scaled = (u128::from(time) * u128::from(chapters.timescale) + scale / 2) / scale;
        u64::try_from(scaled).unwrap_or(u64::MAX)
    };
    let window = match trim {
        None => None,
        Some(trim) => {
            let kept =
                select_samples_by_ms(&audio.samples, audio.timescale, trim.start_ms, trim.end_ms);
            let first = audio.samples.get(*kept.first()?)?;
            let last = audio.samples.get(*kept.last()?)?;
            let end = last.start_cts.saturating_add(u64::from(last.duration));
            Some((ticks(first.start_cts), ticks(end)))
        }
    };
    let mut list = KeptTrack {
        kind: TrackKind::Chapters {
            trimmed: trim.is_some(),
        },
        sample_entry_type_offset: chapters.sample_entry_type_offset,
        timescale: chapters.timescale,
        offsets: Vec::new(),
        sample_sizes: Vec::new(),
        durations: Vec::new(),
        descriptions: Vec::new(),
    };
    for sample in &chapters.samples {
        let duration = match window {
            None => sample.duration,
            Some((from, to)) => {
                let end = sample
                    .start_cts
                    .saturating_add(u64::from(sample.duration))
                    .min(to);
                let inside = end.saturating_sub(sample.start_cts.max(from));
                // At most the sample's own duration, so it always fits.
                match u32::try_from(inside) {
                    Ok(0) | Err(_) => continue,
                    Ok(inside) => inside,
                }
            }
        };
        list.offsets.push(sample.offset);
        list.sample_sizes.push(sample.size);
        list.durations.push(duration);
        list.descriptions.push(sample.description_index);
    }
    (!list.offsets.is_empty()).then_some(list)
}

/// What [`write_tracks`] needs of each kept track.
fn plans_of(kept_tracks: &[KeptTrack]) -> Vec<TrackPlan<'_>> {
    kept_tracks
        .iter()
        .map(|track| TrackPlan {
            kind: track.kind,
            sample_entry_type_offset: track.sample_entry_type_offset,
            timescale: track.timescale,
            sample_sizes: &track.sample_sizes,
            durations: &track.durations,
            descriptions: Some(&track.descriptions),
        })
        .collect()
}

/// Write a progressive faststart M4B by streaming one sample at a time.
///
/// Layout is written as `ftyp` + `moov` + `mdat` in a single pass (no full-file
/// rewrite), and `ftyp` always declares M4B brands. `fill_sample(i, buf)` must
/// populate `buf` with the payload for sample `i` (length must match
/// `sample_sizes[i]`). Only one sample buffer is live at a time. The output
/// holds the one audio track named by `sample_entry_type_offset`.
///
/// Callers that assemble their own sample plan — from fragments, say, rather
/// than from one progressive `mdat` — use this directly.
///
/// # Arguments
///
/// * `output` - Where the M4B is written.
/// * `input` - The source `moov`, the track and its samples.
/// * `fill_sample` - Fills the buffer with one sample's payload.
///
/// # Errors
///
/// No samples, mismatched tables, a payload of the wrong size, or an I/O
/// failure.
pub fn write_progressive_m4b<F>(
    output: &Path,
    input: ProgressiveWriteInput<'_>,
    mut fill_sample: F,
) -> Result<()>
where
    F: FnMut(usize, &mut Vec<u8>) -> Result<()>,
{
    write_tracks(
        output,
        input.moov_bytes,
        input.moov_file_start,
        input.mvhd_timescale,
        &[TrackPlan {
            kind: TrackKind::ONLY,
            sample_entry_type_offset: input.sample_entry_type_offset,
            timescale: input.audio_timescale,
            sample_sizes: input.sample_sizes,
            durations: input.durations,
            descriptions: None,
        }],
        |_, i, buf| fill_sample(i, buf),
    )
}

/// [`write_progressive_m4b`] that uses `source` up, as
/// [`remux_progressive_in_place`] does: the samples are moved to their
/// places inside `source` and the file is renamed to `output`.
///
/// # Arguments
///
/// * `source` - The file the samples are in; gone once this returns `Ok`.
/// * `output` - Where the M4B ends up, on `source`'s file system.
/// * `input` - The source `moov`, the track and its samples.
/// * `offsets` - Where in `source` each sample's payload starts.
/// * `transform` - Rewrites sample `i`'s payload (`transform(i, payload)`);
///   samples may reach it in any order, each exactly once.
///
/// # Errors
///
/// No samples, mismatched tables, a sample past the end of `source`, a
/// transform that refuses, or an I/O failure. A `source` refused before a
/// byte of it is moved is left as it was; one whose move fails is deleted.
pub fn write_progressive_m4b_in_place<F>(
    source: &Path,
    output: &Path,
    input: ProgressiveWriteInput<'_>,
    offsets: &[u64],
    mut transform: F,
) -> Result<()>
where
    F: FnMut(usize, &mut [u8]) -> Result<()>,
{
    let source = crate::fs_path::validated(source)?;
    let output = crate::fs_path::validated(output)?;
    rewrite_tracks(
        &source,
        &output,
        (input.moov_bytes, input.moov_file_start),
        input.mvhd_timescale,
        &[TrackPlan {
            kind: TrackKind::ONLY,
            sample_entry_type_offset: input.sample_entry_type_offset,
            timescale: input.audio_timescale,
            sample_sizes: input.sample_sizes,
            durations: input.durations,
            descriptions: None,
        }],
        &[offsets],
        |_, i, payload| transform(i, payload),
    )
}

/// Turns `source` into a faststart M4B holding `tracks` without a second
/// copy of its payloads, and renames it to `output`; when the samples do
/// not lie in the order they are written, writes `output` beside it and
/// deletes `source`.
///
/// # Arguments
///
/// * `source` - The file the samples are in.
/// * `output` - Where the M4B ends up.
/// * `moov` - The source `moov`, header included, and the source file
///   offset its bytes came from.
/// * `mvhd_timescale` - The movie timescale.
/// * `tracks` - The tracks kept, in the order their samples are written:
///   audio first, in `moov` order.
/// * `offsets` - Per track, where in `source` each sample starts.
/// * `transform` - Rewrites sample `i` of track `t` in place.
///
/// # Errors
///
/// As [`write_progressive_m4b_in_place`].
fn rewrite_tracks<F>(
    source: &Path,
    output: &Path,
    moov: (&[u8], u64),
    mvhd_timescale: u32,
    tracks: &[TrackPlan<'_>],
    offsets: &[&[u64]],
    mut transform: F,
) -> Result<()>
where
    F: FnMut(usize, usize, &mut [u8]) -> Result<()>,
{
    let (moov_bytes, moov_file_start) = moov;
    if tracks.len() != offsets.len()
        || tracks
            .iter()
            .zip(offsets)
            .any(|(track, offsets)| track.sample_sizes.len() != offsets.len())
    {
        return Err(Mp4Error::container("payload/offset count mismatch"));
    }
    let header = layout_tracks(moov_bytes, moov_file_start, mvhd_timescale, tracks)?;
    let slots: Vec<in_place::Slots<'_>> = tracks
        .iter()
        .zip(offsets)
        .map(|(track, offsets)| in_place::Slots {
            offsets,
            sizes: track.sample_sizes,
        })
        .collect();
    if in_place::in_file_order(&slots, std::fs::metadata(source)?.len())? {
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        return in_place::rewrite(source, output, &header, &slots, &mut transform);
    }
    let mut src = SampleReader::open(source)?;
    let written = write_tracks(
        output,
        moov_bytes,
        moov_file_start,
        mvhd_timescale,
        tracks,
        |t, i, buf| {
            let size = usize::try_from(tracks[t].sample_sizes[i])
                .map_err(|_| Mp4Error::container("sample size overflow"))?;
            src.read_sample(offsets[t][i], size, buf)?;
            transform(t, i, buf)
        },
    );
    drop(src);
    written?;
    std::fs::remove_file(source)?;
    Ok(())
}

/// Write a faststart M4B holding `tracks`, each track's samples in one run
/// of `mdat`, in the order given.
///
/// # Arguments
///
/// * `output` - Where the M4B is written.
/// * `moov_bytes` - The source `moov`, header included.
/// * `moov_file_start` - The source file offset `moov_bytes` came from.
/// * `mvhd_timescale` - The movie timescale.
/// * `tracks` - The tracks kept, in the order their samples are written:
///   audio first, in `moov` order.
/// * `fill_sample` - Fills the buffer with sample `i` of track `t`
///   (`fill_sample(t, i, buf)`, `t` indexing `tracks`).
///
/// # Errors
///
/// No samples, mismatched tables, a payload of the wrong size, or an I/O
/// failure.
fn write_tracks<F>(
    output: &Path,
    moov_bytes: &[u8],
    moov_file_start: u64,
    mvhd_timescale: u32,
    tracks: &[TrackPlan<'_>],
    mut fill_sample: F,
) -> Result<()>
where
    F: FnMut(usize, usize, &mut Vec<u8>) -> Result<()>,
{
    let header = layout_tracks(moov_bytes, moov_file_start, mvhd_timescale, tracks)?;
    let output = crate::fs_path::validated(output)?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut out = BufWriter::with_capacity(IO_BUFFER_BYTES, File::create(&output)?);
    out.write_all(&header)?;

    let mut sample_buf = Vec::new();
    for (t, track) in tracks.iter().enumerate() {
        for (i, &expected) in track.sample_sizes.iter().enumerate() {
            fill_sample(t, i, &mut sample_buf)?;
            if sample_buf.len() as u64 != u64::from(expected) {
                return Err(Mp4Error::container(format!(
                    "track {t} sample {i} size {} != expected {expected}",
                    sample_buf.len()
                )));
            }
            out.write_all(&sample_buf)?;
        }
    }
    out.into_inner()
        .map_err(std::io::IntoInnerError::into_error)?
        .sync_all()?;
    Ok(())
}

/// The bytes in front of the payloads of a faststart M4B holding `tracks`:
/// `ftyp`, the rebuilt `moov` with its reserved slack, and the `mdat`
/// header. The payloads follow it, track after track, with nothing between
/// them.
///
/// # Arguments
///
/// * `moov_bytes` - The source `moov`, header included.
/// * `moov_file_start` - The source file offset `moov_bytes` came from.
/// * `mvhd_timescale` - The movie timescale.
/// * `tracks` - The tracks kept, in the order their samples are written:
///   audio first, in `moov` order.
///
/// # Errors
///
/// No samples, mismatched tables, or a `moov` that cannot be rebuilt.
fn layout_tracks(
    moov_bytes: &[u8],
    moov_file_start: u64,
    mvhd_timescale: u32,
    tracks: &[TrackPlan<'_>],
) -> Result<Vec<u8>> {
    let Some(first) = tracks.first() else {
        return Err(Mp4Error::container("no track to write"));
    };
    if first.sample_sizes.is_empty() {
        return Err(Mp4Error::container("no samples to write"));
    }
    for track in tracks {
        if track
            .descriptions
            .is_some_and(|descriptions| descriptions.len() != track.sample_sizes.len())
        {
            return Err(Mp4Error::container("payload/description count mismatch"));
        }
        if track.sample_sizes.len() != track.durations.len() {
            return Err(Mp4Error::container(format!(
                "payload/duration count mismatch: {} vs {}",
                track.sample_sizes.len(),
                track.durations.len()
            )));
        }
    }

    let payload_total: u64 = tracks
        .iter()
        .flat_map(|t| t.sample_sizes)
        .map(|s| u64::from(*s))
        .sum();

    let ftyp_bytes = build_m4b_ftyp();
    let ftyp_len = ftyp_bytes.len() as u64;
    const MDAT_HEADER_LEN: u64 = 16; // 64-bit size form

    // Resolve moov length ↔ chunk offsets (usually converges in one extra pass).
    let mut moov_len = 0u64;
    let moov = loop {
        let mut offset = ftyp_len + moov_len + MDAT_HEADER_LEN;
        let mut chunk_offsets = Vec::with_capacity(tracks.len());
        for track in tracks {
            let mut offsets = Vec::with_capacity(track.sample_sizes.len());
            for &size in track.sample_sizes {
                offsets.push(offset);
                offset = offset.saturating_add(u64::from(size));
            }
            chunk_offsets.push(offsets);
        }
        let tables: Vec<TrackTables<'_>> = tracks
            .iter()
            .zip(&chunk_offsets)
            .map(|(track, offsets)| TrackTables {
                kind: track.kind,
                sample_entry_type_offset: track.sample_entry_type_offset,
                timescale: track.timescale,
                sample_sizes: track.sample_sizes,
                durations: track.durations,
                descriptions: track.descriptions,
                chunk_offsets: offsets,
            })
            .collect();
        let mut built = rebuild_moov(moov_bytes, moov_file_start, mvhd_timescale, &tables)?;
        // Tags, a cover and a chapter track all arrive after the media is on
        // disk, and all of them live in `moov`. Reserving room for them here is
        // what lets them be written later without moving a byte of audio.
        let reserved = built.len() + RESERVED_MOOV_SLACK;
        pad_moov_to(&mut built, reserved)?;
        let built_len = built.len() as u64;
        if built_len == moov_len {
            break built;
        }
        moov_len = built_len;
    };

    let mut header = ftyp_bytes;
    header.extend_from_slice(&moov);
    header.extend_from_slice(&1u32.to_be_bytes()); // size=1 → 64-bit
    header.extend_from_slice(b"mdat");
    header.extend_from_slice(&(MDAT_HEADER_LEN + payload_total).to_be_bytes());
    Ok(header)
}

/// Encodes an `ftyp` box with major brand `M4B ` and compatible `mp42`/`isom`/`iso2`.
fn build_m4b_ftyp() -> Vec<u8> {
    // major=M4B , minor=0, brands: M4B , mp42, isom, iso2
    let brands: &[&[u8; 4]] = &[b"M4B ", b"mp42", b"isom", b"iso2"];
    let size = 8 + 8 + brands.len() * 4;
    let mut buf = Vec::with_capacity(size);
    buf.extend_from_slice(&(size as u32).to_be_bytes());
    buf.extend_from_slice(b"ftyp");
    buf.extend_from_slice(b"M4B ");
    buf.extend_from_slice(&0u32.to_be_bytes());
    for b in brands {
        buf.extend_from_slice(*b);
    }
    buf
}

/// The rebuilt tables of one kept track.
struct TrackTables<'a> {
    /// Whether it is audio or an audio track's chapters.
    kind: TrackKind,
    /// File offset of the track's sample-entry FourCC inside `stsd`.
    sample_entry_type_offset: u64,
    /// The track's media timescale (ticks per second).
    timescale: u32,
    /// Byte size of each sample.
    sample_sizes: &'a [u32],
    /// Duration of each sample, in the track's timescale.
    durations: &'a [u32],
    /// The `stsd` entry (1-based) each sample uses; `None` when every
    /// sample uses the first.
    descriptions: Option<&'a [u32]>,
    /// Output file offset of each sample (one sample per chunk).
    chunk_offsets: &'a [u64],
}

/// `moov` for the output: only the kept tracks, each with its sample
/// tables, sample entry and durations rewritten, and the movie duration the
/// longest audio track's.
///
/// # Errors
///
/// A `moov` that does not parse, a sample entry outside it, or a track
/// missing a table.
fn rebuild_moov(
    moov_bytes: &[u8],
    moov_file_start: u64,
    mvhd_timescale: u32,
    tracks: &[TrackTables<'_>],
) -> Result<Vec<u8>> {
    if moov_bytes.len() < 8 {
        return Err(Mp4Error::container("moov too small"));
    }

    let mut type_rels = Vec::with_capacity(tracks.len());
    for track in tracks {
        let type_rel = track
            .sample_entry_type_offset
            .checked_sub(moov_file_start)
            .ok_or_else(|| Mp4Error::container("sample entry offset outside moov"))?;
        type_rels.push(
            usize::try_from(type_rel)
                .map_err(|_| Mp4Error::container("sample entry offset overflow"))?,
        );
    }
    // The tracks by their place in `moov`, which is not the order their
    // samples are written in when a chapter track comes before an audio one.
    let mut by_place: Vec<(usize, &TrackTables<'_>)> = type_rels.into_iter().zip(tracks).collect();
    by_place.sort_by_key(|(type_rel, _)| *type_rel);
    if by_place.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(Mp4Error::container("two kept tracks share a sample entry"));
    }
    let type_rels: Vec<usize> = by_place.iter().map(|(type_rel, _)| *type_rel).collect();
    let links: Vec<Option<u32>> = by_place
        .iter()
        .map(|(_, track)| match track.kind {
            TrackKind::Audio { chapters, .. } => chapters,
            TrackKind::Chapters { .. } => None,
        })
        .collect();

    // Every track left is one the output's `mdat` holds samples for; the
    // main stream's chapter `text` track (Audible ships one) is dropped, and
    // written again after the media from the store's own chapter list.
    let (mut body, type_rels) = keep_tracks_of_moov(moov_bytes, &type_rels, &links)?;

    // Rewrite the last track first: an edit inside a track moves only what
    // follows it, so the offsets of the tracks before it stay right.
    let mut movie_duration = 0u64;
    for ((_, track), &type_rel) in by_place.iter().zip(&type_rels).rev() {
        let media_duration: u64 = track.durations.iter().map(|d| u64::from(*d)).sum();
        let track_movie_duration = if mvhd_timescale == 0 || track.timescale == 0 {
            media_duration
        } else {
            // Widen so a forged duration or timescale cannot overflow the product.
            let scaled = u128::from(media_duration) * u128::from(mvhd_timescale)
                / u128::from(track.timescale);
            u64::try_from(scaled).map_err(|_| {
                Mp4Error::container(format!("movie duration {scaled} does not fit in 64 bits"))
            })?
        };
        if track.kind.is_audio() {
            movie_duration = movie_duration.max(track_movie_duration);
        }
        body = rebuild_track(&body, type_rel, track, media_duration, track_movie_duration)?;
    }

    // One track left (a trim may have dropped the enabled one) is enabled
    // and keeps its group; several share one group with one enabled.
    let audio_tracks = tracks.iter().filter(|track| track.kind.is_audio()).count();
    one_enabled_track_in_one_group(&mut body, audio_tracks > 1)?;

    let (mvhd_start, mvhd_end) = find_direct_child(&body, 0, body.len(), b"mvhd")?
        .ok_or_else(|| Mp4Error::container("moov missing mvhd"))?;
    patch_duration(&mut body, mvhd_start, mvhd_end, movie_duration);

    // Fix outer moov size.
    let size =
        u32::try_from(body.len()).map_err(|_| Mp4Error::container("rebuilt moov exceeds 4 GiB"))?;
    body[0..4].copy_from_slice(&size.to_be_bytes());
    Ok(body)
}

/// Rewrites one kept track of `moov`: its sample entry made clear, its
/// sample tables replaced, its CENC auxiliary boxes dropped and its `tkhd`
/// and `mdhd` durations set.
///
/// # Arguments
///
/// * `moov` - The `moov` being rebuilt.
/// * `type_rel` - Offset of the track's sample entry type within `moov`.
/// * `track` - The track's new tables.
/// * `media_duration` - The track's length in its own timescale.
/// * `movie_duration` - The track's length in the movie timescale.
///
/// # Errors
///
/// A track missing `mdia`, `minf`, `stbl` or one of the tables.
fn rebuild_track(
    moov: &[u8],
    type_rel: usize,
    track: &TrackTables<'_>,
    media_duration: u64,
    movie_duration: u64,
) -> Result<Vec<u8>> {
    let trak_start = trak_holding(moov, type_rel)?;
    // Clear progressive encryption sample-entry markup before rewriting tables.
    let mut body = clear_protection_markup(moov, type_rel)?;

    let stts = encode_stts(track.durations);
    let stsc = encode_stsc_one_per_chunk(track.descriptions);
    let stsz = encode_stsz(track.sample_sizes);
    let stco = match track
        .chunk_offsets
        .iter()
        .map(|&o| u32::try_from(o))
        .collect::<std::result::Result<Vec<u32>, _>>()
    {
        Ok(offsets) => encode_stco(&offsets),
        Err(_) => encode_co64(track.chunk_offsets),
    };

    for (name, replacement) in [
        (b"stts", stts.as_slice()),
        (b"stsc", stsc.as_slice()),
        (b"stsz", stsz.as_slice()),
    ] {
        let (stbl_start, stbl_end) = stbl_of(&body, trak_start)?;
        let child = find_direct_child(&body, stbl_start, stbl_end, name)?
            .ok_or_else(|| Mp4Error::container(format!("stbl missing {}", FourCC(*name))))?;
        body = splice_replace(&body, child.0, child.1, replacement)?;
    }
    let (stbl_start, stbl_end) = stbl_of(&body, trak_start)?;
    let offsets_box = match find_direct_child(&body, stbl_start, stbl_end, b"stco")? {
        Some(found) => found,
        None => find_direct_child(&body, stbl_start, stbl_end, b"co64")?
            .ok_or_else(|| Mp4Error::container("stbl missing stco/co64"))?,
    };
    body = splice_replace(&body, offsets_box.0, offsets_box.1, &stco)?;

    // Drop CENC sample-aux boxes if present (their IVs no longer describe the
    // payloads once a transform has rewritten them).
    loop {
        let (stbl_start, stbl_end) = stbl_of(&body, trak_start)?;
        let aux = match find_direct_child(&body, stbl_start, stbl_end, b"saiz")? {
            Some(found) => Some(found),
            None => find_direct_child(&body, stbl_start, stbl_end, b"saio")?,
        };
        let Some((start, end)) = aux else {
            break;
        };
        body = splice_replace(&body, start, end, &[])?;
    }

    let trak_end = box_end(&body, trak_start)?;
    if let Some((start, end)) = find_direct_child(&body, trak_start, trak_end, b"tkhd")? {
        patch_duration(&mut body, start, end, movie_duration);
    }
    let (mdia_start, mdia_end) = find_direct_child(&body, trak_start, trak_end, b"mdia")?
        .ok_or_else(|| Mp4Error::container("audio track missing mdia"))?;
    if let Some((start, end)) = find_direct_child(&body, mdia_start, mdia_end, b"mdhd")? {
        patch_duration(&mut body, start, end, media_duration);
    }
    if track.kind == (TrackKind::Chapters { trimmed: true }) {
        if let Some((start, end)) = find_direct_child(&body, trak_start, trak_end, b"edts")? {
            body = splice_replace(&body, start, end, &[])?;
        }
    }
    Ok(body)
}

/// The start of the top-level `trak` of `moov` that holds `at`.
///
/// # Errors
///
/// A `moov` that does not parse, or no `trak` holding `at`.
fn trak_holding(moov: &[u8], at: usize) -> Result<usize> {
    let mut pos = 8usize;
    while pos + 8 <= moov.len() {
        let end = sibling_end(moov, pos)?;
        if &moov[pos + 4..pos + 8] == b"trak" && (pos..end).contains(&at) {
            return Ok(pos);
        }
        pos = end;
    }
    Err(Mp4Error::container(
        "the audio sample entry is in no trak of the moov",
    ))
}

/// The end of the box starting at `start`, in any header form (32-bit,
/// 64-bit or to-end size), for stepping over a box rather than editing
/// inside it: the editor walks and resizes only boxes with the 32-bit form,
/// which [`box_end`] demands.
///
/// # Errors
///
/// A header that is cut short or a size outside the buffer.
pub(crate) fn sibling_end(buf: &[u8], start: usize) -> Result<usize> {
    let field = |at: usize, len: usize| {
        buf.get(at..at.saturating_add(len))
            .ok_or_else(|| Mp4Error::container("box header truncated"))
    };
    let size32 = field(start, 4)?;
    let (size, header) = match u32::from_be_bytes([size32[0], size32[1], size32[2], size32[3]]) {
        0 => (buf.len().saturating_sub(start), 8),
        1 => {
            let large = field(start + 8, 8)?;
            let mut wide = [0u8; 8];
            wide.copy_from_slice(large);
            let size = usize::try_from(u64::from_be_bytes(wide))
                .map_err(|_| Mp4Error::container("box size overflow"))?;
            (size, 16)
        }
        n => (
            usize::try_from(n).map_err(|_| Mp4Error::container("box size overflow"))?,
            8,
        ),
    };
    start
        .checked_add(size)
        .filter(|end| size >= header && *end <= buf.len())
        .ok_or_else(|| Mp4Error::container("box size out of range"))
}

/// The end of the box starting at `start`, checked against the buffer.
/// Only the 32-bit size form, the one the editor can resize, is accepted.
///
/// # Errors
///
/// A header that is cut short, in another form, or a size outside the
/// buffer.
fn box_end(buf: &[u8], start: usize) -> Result<usize> {
    let header: [u8; 4] = buf
        .get(start..start + 4)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| Mp4Error::container("box header truncated"))?;
    let size = usize::try_from(u32::from_be_bytes(header))
        .map_err(|_| Mp4Error::container("box size overflow"))?;
    start
        .checked_add(size)
        .filter(|end| size >= 8 && *end <= buf.len())
        .ok_or_else(|| Mp4Error::container("box size out of range"))
}

/// The `stbl` range of the `trak` starting at `trak_start`
/// (`trak/mdia/minf/stbl`).
///
/// # Errors
///
/// A track missing one of those boxes.
fn stbl_of(moov: &[u8], trak_start: usize) -> Result<(usize, usize)> {
    let trak_end = box_end(moov, trak_start)?;
    let mdia = find_direct_child(moov, trak_start, trak_end, b"mdia")?
        .ok_or_else(|| Mp4Error::container("audio track missing mdia"))?;
    let minf = find_direct_child(moov, mdia.0, mdia.1, b"minf")?
        .ok_or_else(|| Mp4Error::container("audio track missing minf"))?;
    find_direct_child(moov, minf.0, minf.1, b"stbl")?
        .ok_or_else(|| Mp4Error::container("audio track missing stbl"))
}

/// `moov` with every `trak` but those holding the kept sample entries
/// removed. Each kept track's `tref` goes with them, since it names tracks
/// that are gone, and is written again for one that names a kept chapter
/// track.
///
/// # Arguments
///
/// * `moov` - The source `moov` box, header included.
/// * `type_rels` - Offset of each kept sample entry's type within `moov`, in
///   ascending order.
/// * `links` - For each of them, the id of the kept chapter track its track
///   names.
///
/// # Returns
///
/// The reduced `moov` and each sample entry type's offset within it.
///
/// # Errors
///
/// A `moov` that does not parse, or an offset no `trak` holds.
fn keep_tracks_of_moov(
    moov: &[u8],
    type_rels: &[usize],
    links: &[Option<u32>],
) -> Result<(Vec<u8>, Vec<usize>)> {
    if moov.len() < 8 {
        return Err(Mp4Error::container("moov too small"));
    }
    let mut body = moov.to_vec();
    let mut type_rels = type_rels.to_vec();
    let mut held = vec![false; type_rels.len()];
    // Move every offset past a removed span back by its length.
    let shift = |type_rels: &mut [usize], start: usize, end: usize| {
        for at in type_rels.iter_mut() {
            if *at >= end {
                *at -= end - start;
            }
        }
    };
    let mut pos = 8usize;
    while pos + 8 <= body.len() {
        // Any header form is stepped over or removed whole; a kept track
        // must have the plain form, since it is edited inside.
        let end = sibling_end(&body, pos)?;
        if &body[pos + 4..pos + 8] != b"trak" {
            pos = end;
            continue;
        }
        let holds: Vec<usize> = type_rels
            .iter()
            .enumerate()
            .filter(|(_, at)| (pos..end).contains(*at))
            .map(|(index, _)| index)
            .collect();
        if holds.is_empty() {
            shift(&mut type_rels, pos, end);
            body = splice_replace(&body, pos, end, &[])?;
            continue;
        }
        if box_end(&body, pos)? != end {
            return Err(Mp4Error::container("a kept track has a 64-bit header"));
        }
        let mut link = None;
        for index in holds {
            held[index] = true;
            link = link.or(links.get(index).copied().flatten());
        }
        let mut trak_end = end;
        if let Some((tref_start, tref_end)) = find_direct_child(&body, pos, end, b"tref")? {
            shift(&mut type_rels, tref_start, tref_end);
            body = splice_replace(&body, tref_start, tref_end, &[])?;
            trak_end = end - (tref_end - tref_start);
        }
        if let Some(id) = link {
            // After `tkhd`, the order QuickTime writes; every linked track
            // has one, since its chapter track was found by its id.
            let (tkhd, at) =
                find_direct_child(&body, pos, trak_end, b"tkhd")?.unwrap_or((pos + 8, pos + 8));
            let tref = chapter_reference(id);
            // `tkhd` is replaced with itself and the reference: an insertion
            // at its end is outside the track when it is the last child.
            let with_tref = [&body[tkhd..at], &tref].concat();
            body = splice_replace(&body, tkhd, at, &with_tref)?;
            for type_rel in type_rels.iter_mut().filter(|type_rel| **type_rel >= at) {
                *type_rel += tref.len();
            }
            trak_end += tref.len();
        }
        pos = trak_end;
    }
    if held.contains(&false) {
        return Err(Mp4Error::container(
            "the audio sample entry is in no trak of the moov",
        ));
    }
    Ok((body, type_rels))
}

/// A `tref` box whose one `chap` entry names chapter track `id`.
fn chapter_reference(id: u32) -> Vec<u8> {
    let mut tref = Vec::with_capacity(20);
    tref.extend_from_slice(&20u32.to_be_bytes());
    tref.extend_from_slice(b"tref");
    tref.extend_from_slice(&12u32.to_be_bytes());
    tref.extend_from_slice(b"chap");
    tref.extend_from_slice(&id.to_be_bytes());
    tref
}

/// Whether the `trak` at `start..end` of `moov` is a chapter `text` track. A
/// track whose handler cannot be read is not.
fn is_text_trak(moov: &[u8], start: usize, end: usize) -> bool {
    let child = |start, end, name| find_direct_child(moov, start, end, name).ok().flatten();
    child(start, end, b"mdia")
        .and_then(|(start, end)| child(start, end, b"hdlr"))
        .and_then(|(start, end)| moov.get(start..end))
        .is_some_and(|hdlr| hdlr.get(16..20) == Some(b"text".as_slice()))
}

/// Leaves `moov` with one audio track enabled and, when `group` is set,
/// every audio track in one alternate group, so a player plays one stream at a
/// time rather than every language at once.
///
/// The group is the first one a track already names (1 when none does).
/// The first enabled track keeps its flag (the first track, when none is
/// enabled); every other track is disabled, which a player still lets a
/// listener switch to. A chapter `text` track is left as it is. A `tkhd` too
/// short for its flags is left alone, and one too short for
/// `alternate_group` still has its flag set or cleared.
///
/// # Errors
///
/// A `moov` that does not parse.
pub(crate) fn one_enabled_track_in_one_group(moov: &mut [u8], group: bool) -> Result<()> {
    /// The `tkhd` fields this needs: where they are.
    struct Header {
        /// Offset of the flags byte holding `track_enabled` (bit 0).
        flags_at: usize,
        /// Offset of the 16-bit `alternate_group`, when the box holds it.
        group_at: Option<usize>,
    }
    let mut headers = Vec::new();
    let mut pos = 8usize;
    while pos + 8 <= moov.len() {
        let end = sibling_end(moov, pos)?;
        if &moov[pos + 4..pos + 8] == b"trak" && !is_text_trak(moov, pos, end) {
            if let Some((body, tkhd_end)) =
                child_body(moov, pos, end, b"tkhd")?.filter(|(body, end)| body + 4 <= *end)
            {
                // Version 1 and flags 3, then times, id, reserved and
                // duration (32 or 64-bit), reserved 8 and layer 2.
                let group_at = if moov[body] == 1 {
                    body + 4 + 8 + 8 + 4 + 4 + 8 + 8 + 2
                } else {
                    body + 4 + 4 + 4 + 4 + 4 + 4 + 8 + 2
                };
                headers.push(Header {
                    flags_at: body + 3,
                    group_at: Some(group_at).filter(|at| at + 2 <= tkhd_end),
                });
            }
        }
        pos = end;
    }
    if group {
        let group_of = |at: usize| u16::from_be_bytes([moov[at], moov[at + 1]]);
        // Every kept track joins the group the first grouped track is in, or 1.
        let shared = headers
            .iter()
            .filter_map(|header| header.group_at)
            .map(group_of)
            .find(|&group| group != 0)
            .unwrap_or(1);
        for at in headers.iter().filter_map(|header| header.group_at) {
            moov[at..at + 2].copy_from_slice(&shared.to_be_bytes());
        }
    }
    let keep = headers
        .iter()
        .position(|header| moov[header.flags_at] & 0x01 != 0)
        .unwrap_or(0);
    for (index, header) in headers.iter().enumerate() {
        if index == keep {
            moov[header.flags_at] |= 0x01;
        } else {
            moov[header.flags_at] &= !0x01;
        }
    }
    Ok(())
}

/// The body of the first `fourcc` child of the box at `parent..parent_end`
/// and the child's end, reading every header form (a 64-bit size included)
/// for the parent and its children alike.
///
/// # Errors
///
/// A parent header that runs past the buffer.
fn child_body(
    buf: &[u8],
    parent: usize,
    parent_end: usize,
    fourcc: &[u8; 4],
) -> Result<Option<(usize, usize)>> {
    let header = |at: usize| -> Result<usize> {
        let size = buf
            .get(at..at + 4)
            .ok_or_else(|| Mp4Error::container("box header truncated"))?;
        Ok(if size == [0, 0, 0, 1] { 16 } else { 8 })
    };
    let mut pos = parent + header(parent)?;
    while pos + 8 <= parent_end {
        let Ok(end) = sibling_end(buf, pos) else {
            break;
        };
        if end > parent_end {
            break;
        }
        if &buf[pos + 4..pos + 8] == fourcc {
            return Ok(Some((pos + header(pos)?, end)));
        }
        pos = end;
    }
    Ok(None)
}

/// Rewrite a protected sample entry as the clear format it wraps.
///
/// `aavd` becomes `mp4a`; `enca` becomes whatever its `sinf`/`frma` names, and
/// the `sinf` describing the protection is removed. Anything else is left alone.
fn clear_protection_markup(moov: &[u8], type_rel: usize) -> Result<Vec<u8>> {
    let mut body = moov.to_vec();
    if type_rel + 4 > body.len() {
        return Ok(body);
    }
    let entry_type = &body[type_rel..type_rel + 4];
    if entry_type == b"aavd" {
        body[type_rel..type_rel + 4].copy_from_slice(b"mp4a");
        return Ok(body);
    }
    if entry_type != b"enca" {
        return Ok(body);
    }

    // Sample entry box starts 4 bytes before the type field.
    let entry_pos = type_rel.saturating_sub(4);
    if entry_pos + 8 > body.len() {
        return Err(Mp4Error::container("enca sample entry truncated"));
    }
    let entry_size =
        u32::from_be_bytes(body[entry_pos..entry_pos + 4].try_into().unwrap()) as usize;
    let entry_end = entry_pos + entry_size;
    if entry_end > body.len() || entry_size < 36 {
        return Err(Mp4Error::container("invalid enca sample entry"));
    }

    let children_start = entry_pos + 36;
    let sinf = find_child_in_range(&body, children_start, entry_end, b"sinf")?
        .ok_or_else(|| Mp4Error::container("enca missing sinf"))?;
    let frma = find_child_in_range(&body, sinf.0 + 8, sinf.1, b"frma")?
        .ok_or_else(|| Mp4Error::container("sinf missing frma"))?;
    if frma.0 + 12 > frma.1 {
        return Err(Mp4Error::container("frma truncated"));
    }
    let format = body[frma.0 + 8..frma.0 + 12].to_vec();
    body[type_rel..type_rel + 4].copy_from_slice(&format);
    body = splice_replace(&body, sinf.0, sinf.1, &[])?;
    Ok(body)
}

/// Run-length encodes sample durations into an `stts` box (timescale units).
fn encode_stts(durations: &[u32]) -> Vec<u8> {
    // Run-length encode.
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in durations {
        if let Some(last) = runs.last_mut() {
            if last.1 == d {
                last.0 += 1;
                continue;
            }
        }
        runs.push((1, d));
    }
    let mut buf = Vec::new();
    let size = 8 + 4 + 4 + runs.len() * 8;
    buf.extend_from_slice(&(size as u32).to_be_bytes());
    buf.extend_from_slice(b"stts");
    buf.extend_from_slice(&0u32.to_be_bytes()); // version+flags
    buf.extend_from_slice(&(runs.len() as u32).to_be_bytes());
    for (count, delta) in runs {
        buf.extend_from_slice(&count.to_be_bytes());
        buf.extend_from_slice(&delta.to_be_bytes());
    }
    buf
}

/// Encodes an `stsc` with one sample per chunk, each chunk naming its
/// sample's description (every one the first when `descriptions` is `None`).
fn encode_stsc_one_per_chunk(descriptions: Option<&[u32]>) -> Vec<u8> {
    // One sample per chunk; a new run starts wherever the sample description
    // changes, so a track whose samples use one description has one run.
    let mut runs: Vec<(u32, u32)> = Vec::new();
    match descriptions {
        None => runs.push((1, 1)),
        Some(descriptions) => {
            for (chunk, &description) in (1u32..).zip(descriptions) {
                if runs.last().map(|&(_, last)| last) != Some(description) {
                    runs.push((chunk, description));
                }
            }
            if runs.is_empty() {
                runs.push((1, 1));
            }
        }
    }
    let size = 8 + 4 + 4 + 12 * runs.len();
    let mut buf = Vec::with_capacity(size);
    buf.extend_from_slice(&(size as u32).to_be_bytes());
    buf.extend_from_slice(b"stsc");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&(runs.len() as u32).to_be_bytes());
    for (first_chunk, description) in runs {
        buf.extend_from_slice(&first_chunk.to_be_bytes());
        buf.extend_from_slice(&1u32.to_be_bytes()); // samples_per_chunk
        buf.extend_from_slice(&description.to_be_bytes());
    }
    buf
}

/// Encodes an `stsz` with `sample_size=0` and a per-sample size table (bytes).
fn encode_stsz(sizes: &[u32]) -> Vec<u8> {
    let size = 8 + 4 + 4 + 4 + sizes.len() * 4;
    let mut buf = Vec::with_capacity(size);
    buf.extend_from_slice(&(size as u32).to_be_bytes());
    buf.extend_from_slice(b"stsz");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&0u32.to_be_bytes()); // sample_size=0 → table follows
    buf.extend_from_slice(&(sizes.len() as u32).to_be_bytes());
    for s in sizes {
        buf.extend_from_slice(&s.to_be_bytes());
    }
    buf
}

/// Encodes 32-bit chunk offsets into an `stco` box (file offsets in bytes).
fn encode_stco(offsets: &[u32]) -> Vec<u8> {
    let size = 8 + 4 + 4 + offsets.len() * 4;
    let mut buf = Vec::with_capacity(size);
    buf.extend_from_slice(&(size as u32).to_be_bytes());
    buf.extend_from_slice(b"stco");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for o in offsets {
        buf.extend_from_slice(&o.to_be_bytes());
    }
    buf
}

/// Encodes 64-bit chunk offsets into a `co64` box when any offset exceeds `u32::MAX`.
fn encode_co64(offsets: &[u64]) -> Vec<u8> {
    let size = 8 + 4 + 4 + offsets.len() * 8;
    let mut buf = Vec::with_capacity(size);
    buf.extend_from_slice(&(size as u32).to_be_bytes());
    buf.extend_from_slice(b"co64");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for o in offsets {
        buf.extend_from_slice(&o.to_be_bytes());
    }
    buf
}

/// Writes `duration` into the `mvhd`, `tkhd` or `mdhd` box at
/// `start..end`, honoring its version-0 (32-bit) or version-1 (64-bit) layout
/// and its 8-byte or 16-byte (64-bit size) header. A version-0 box gets the
/// duration capped at `u32::MAX`; a box too short to hold the field is left
/// alone.
pub(crate) fn patch_duration(moov: &mut [u8], start: usize, end: usize, duration: u64) {
    let end = end.min(moov.len());
    let Some(head) = moov.get(start..start.saturating_add(8)) else {
        return;
    };
    // A size of 1 means a 64-bit size follows the type.
    let body = start + if head[..4] == [0, 0, 0, 1] { 16 } else { 8 };
    let is_tkhd = &head[4..8] == b"tkhd";
    if body + 4 > end {
        return;
    }
    let version = moov[body];
    // Version and flags 4, then two times; `tkhd` has its track id and a
    // reserved word before the duration, the others their timescale.
    let times = if version == 1 { 16 } else { 8 };
    let off = body + 4 + times + if is_tkhd { 8 } else { 4 };
    if version == 1 {
        if off + 8 <= end {
            moov[off..off + 8].copy_from_slice(&duration.to_be_bytes());
        }
    } else if off + 4 <= end {
        let short = u32::try_from(duration).unwrap_or(u32::MAX);
        moov[off..off + 4].copy_from_slice(&short.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_whose_tkhd_has_a_64_bit_size_is_enabled() {
        // A version-0 `tkhd` (84-byte body) behind a 16-byte header, flags
        // clear: the only track, so it must come out enabled.
        let mut tkhd = vec![0, 0, 0, 1];
        tkhd.extend_from_slice(b"tkhd");
        tkhd.extend_from_slice(&(16u64 + 84).to_be_bytes());
        let mut body = vec![0u8; 84];
        body[34..36].copy_from_slice(&0u16.to_be_bytes());
        tkhd.extend_from_slice(&body);
        let trak = boxed(b"trak", &tkhd);
        let mut moov = boxed(b"moov", &trak);
        one_enabled_track_in_one_group(&mut moov, true).unwrap();
        // moov 8, trak 8, tkhd header 16: version at 32, flags end at 35,
        // alternate group at 32 + 34.
        assert_eq!(moov[35] & 0x01, 0x01, "enabled");
        assert_eq!(&moov[66..68], &1u16.to_be_bytes(), "grouped");
    }

    #[test]
    fn a_duration_lands_after_a_64_bit_size_header() {
        // A version-0 `mvhd` behind a 16-byte header: size 1, type, largesize.
        let mut mvhd = vec![0, 0, 0, 1];
        mvhd.extend_from_slice(b"mvhd");
        mvhd.extend_from_slice(&(16u64 + 100).to_be_bytes());
        mvhd.extend_from_slice(&[0; 100]);
        let end = mvhd.len();
        patch_duration(&mut mvhd, 0, end, 7_000);
        // Version and flags 4, two times 8, timescale 4: duration at +16.
        assert_eq!(&mvhd[16 + 16..16 + 20], &7_000u32.to_be_bytes());
        // The two times are untouched.
        assert!(mvhd[16 + 4..16 + 12].iter().all(|&b| b == 0));
        // A short box is left alone.
        let mut short = mvhd[..20].to_vec();
        patch_duration(&mut short, 0, 20, 7_000);
        assert_eq!(short, mvhd[..20]);
    }

    /// A box of `kind` around `body`.
    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(8 + body.len())
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    /// A version-0 `tkhd` with `flags` and `group`, cut to its first `len`
    /// body bytes.
    fn tkhd(flags: u8, group: u16, len: usize) -> Vec<u8> {
        let mut body = vec![0u8; 84];
        body[3] = flags;
        body[34..36].copy_from_slice(&group.to_be_bytes());
        body.truncate(len);
        boxed(b"tkhd", &body)
    }

    /// Each track's enabled bit and alternate group, read back.
    fn headers(moov: &[u8]) -> Vec<(u8, u16)> {
        moov.windows(4)
            .enumerate()
            .filter(|(_, w)| w == b"tkhd")
            .filter(|(at, _)| at + 4 + 36 <= moov.len())
            .map(|(at, _)| {
                let group_at = at + 4 + 34;
                (
                    moov[at + 7] & 1,
                    u16::from_be_bytes([moov[group_at], moov[group_at + 1]]),
                )
            })
            .collect()
    }

    #[test]
    fn tracks_in_different_groups_end_in_one_with_one_enabled() {
        let traks = [
            boxed(b"trak", &tkhd(1, 2, 84)),
            boxed(b"trak", &tkhd(1, 5, 84)),
        ]
        .concat();
        let mut moov = boxed(b"moov", &traks);
        one_enabled_track_in_one_group(&mut moov, true).unwrap();
        assert_eq!(headers(&moov), vec![(1, 2), (0, 2)]);
    }

    #[test]
    fn a_header_only_tkhd_at_the_end_of_moov_is_left_alone() {
        let traks = [
            boxed(b"trak", &tkhd(1, 0, 84)),
            boxed(b"trak", &tkhd(1, 0, 0)),
        ]
        .concat();
        let mut moov = boxed(b"moov", &traks);
        one_enabled_track_in_one_group(&mut moov, true).unwrap();
        assert_eq!(headers(&moov), vec![(1, 1)]);
    }

    #[test]
    fn a_short_tkhd_holding_the_enabled_bit_is_still_disabled() {
        // The second header ends after its flags, before `alternate_group`.
        let traks = [
            boxed(b"trak", &tkhd(1, 0, 84)),
            boxed(b"trak", &tkhd(1, 0, 4)),
        ]
        .concat();
        let mut moov = boxed(b"moov", &traks);
        one_enabled_track_in_one_group(&mut moov, true).unwrap();
        let second = moov.windows(4).rposition(|w| w == b"tkhd").unwrap();
        assert_eq!(moov[second + 7] & 1, 0);
        assert_eq!(headers(&moov), vec![(1, 1)]);
    }

    #[test]
    fn a_sole_disabled_track_is_enabled_and_keeps_its_group() {
        let mut moov = boxed(b"moov", &boxed(b"trak", &tkhd(0, 0, 84)));
        one_enabled_track_in_one_group(&mut moov, false).unwrap();
        assert_eq!(headers(&moov), vec![(1, 0)]);
    }

    #[test]
    fn a_run_starts_wherever_the_description_changes() {
        let stsc = encode_stsc_one_per_chunk(Some(&[1, 1, 2, 2, 1]));
        let runs: Vec<[u32; 3]> = stsc[16..]
            .chunks(12)
            .map(|run| [0, 4, 8].map(|at| u32::from_be_bytes(run[at..at + 4].try_into().unwrap())))
            .collect();
        assert_eq!(runs, vec![[1, 1, 1], [3, 1, 2], [5, 1, 1]]);
        assert_eq!(encode_stsc_one_per_chunk(None).len(), 28);
        assert_eq!(encode_stsc_one_per_chunk(Some(&[1, 1, 1])).len(), 28);
    }

    #[test]
    fn a_dropped_track_with_a_64_bit_header_is_removed_whole() {
        let kept = boxed(b"trak", b"KEEP");
        // `trak` in the 64-bit form: size 1, then the real size after the type.
        let mut dropped = 1u32.to_be_bytes().to_vec();
        dropped.extend_from_slice(b"trak");
        dropped.extend_from_slice(&20u64.to_be_bytes());
        dropped.extend_from_slice(b"GONE");
        let moov = boxed(b"moov", &[kept.clone(), dropped].concat());
        let at = moov.windows(4).position(|w| w == b"KEEP").unwrap();
        let (body, type_rels) = keep_tracks_of_moov(&moov, &[at], &[None]).unwrap();
        assert_eq!(body, boxed(b"moov", &kept));
        assert_eq!(&body[type_rels[0]..type_rels[0] + 4], b"KEEP");
    }

    #[test]
    fn a_kept_track_with_a_64_bit_header_is_refused() {
        let mut kept = 1u32.to_be_bytes().to_vec();
        kept.extend_from_slice(b"trak");
        kept.extend_from_slice(&20u64.to_be_bytes());
        kept.extend_from_slice(b"KEEP");
        let moov = boxed(b"moov", &kept);
        let at = moov.windows(4).position(|w| w == b"KEEP").unwrap();
        assert!(keep_tracks_of_moov(&moov, &[at], &[None]).is_err());
    }

    #[test]
    fn sibling_end_reads_every_header_form() {
        let plain = boxed(b"free", &[0; 4]);
        assert_eq!(sibling_end(&plain, 0).unwrap(), 12);
        let mut large = 1u32.to_be_bytes().to_vec();
        large.extend_from_slice(b"free");
        large.extend_from_slice(&16u64.to_be_bytes());
        assert_eq!(sibling_end(&large, 0).unwrap(), 16);
        let mut to_end = 0u32.to_be_bytes().to_vec();
        to_end.extend_from_slice(b"free");
        to_end.extend_from_slice(&[0; 5]);
        assert_eq!(sibling_end(&to_end, 0).unwrap(), 13);
        assert!(box_end(&large, 0).is_err());
        large[15] = 40;
        assert!(sibling_end(&large, 0).is_err());
    }
}
