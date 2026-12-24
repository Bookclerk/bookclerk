//! Shared oracle for the `mp4_parse` fuzz target and the `bookclerk-mp4`
//! corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A remux keeps every audio track of a store download. When the remux of
//! an input succeeds, the oracle reads the output back with the same
//! parser and checks, against the input's own sample tables:
//!
//! - every input audio track with samples comes out, in order, and no other;
//! - each output track has the input track's sample sizes and payload bytes;
//! - each output track's samples sit in one run of `mdat`, the runs one
//!   after another in track order;
//! - of the chapter tracks, exactly the other streams' own lists come out,
//!   with their titles and times, when several audio tracks do: the main
//!   stream's list (the enabled track's, else the first's) is left out for
//!   every track that names it.
//!
//! A remux asked for one track by its `tkhd` id (a copy of one language)
//! succeeds only when exactly one input track has that id, and is held to
//! the same checks against that track.
//!
//! A remux inside the input's own file (`remux_progressive_in_place`) is held
//! to the remux into a second file: same refusal or same bytes, whole and
//! trimmed.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use bookclerk_mp4::{
    parse_mp4, remux_progressive, remux_progressive_in_place, AudioTrack, CopySamples, Mp4File,
    RemuxOptions, TrimRange,
};

/// Reads one sample's payload from `file` into `buf`, or `None` when it
/// lies outside the file.
fn read_sample(file: &mut File, offset: u64, size: u32, buf: &mut Vec<u8>) -> Option<()> {
    buf.resize(usize::try_from(size).ok()?, 0);
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(buf).ok()
}

/// Remuxes `input` to `output` untrimmed and, when that succeeds, checks the
/// output against the input.
///
/// # Panics
///
/// When the output breaks one of the invariants above.
pub fn check(input: &Path, output: &Path) {
    let Ok(source) = parse_mp4(input) else {
        return;
    };
    let whole = RemuxOptions::default();
    let cut = RemuxOptions {
        trim: Some(TrimRange {
            start_ms: 10,
            end_ms: Some(5_000),
        }),
        track: None,
    };
    for opts in [&whole, &cut] {
        check_in_place(input, output, opts);
    }
    let tracks = || std::iter::once(&source.audio).chain(&source.more_audio);
    if remux_progressive(input, output, &RemuxOptions::default(), &mut CopySamples).is_ok() {
        let expected: Vec<&AudioTrack> =
            tracks().filter(|track| !track.samples.is_empty()).collect();
        compare(input, output, &expected);
        compare_chapters(input, output, &source, &expected);
    }
    // The last track alone, named by its id, as a copy of one language is.
    let Some(wanted) = tracks().last().and_then(|track| track.track_id) else {
        return;
    };
    let one = RemuxOptions {
        trim: None,
        track: Some(wanted),
    };
    let named = tracks()
        .filter(|track| track.track_id == Some(wanted))
        .count();
    if remux_progressive(input, output, &one, &mut CopySamples).is_ok() {
        // An id two tracks share is refused, so a kept track is the one.
        assert_eq!(named, 1, "a track id two tracks share is refused");
        let expected: Vec<&AudioTrack> = tracks()
            .filter(|track| track.track_id == Some(wanted) && !track.samples.is_empty())
            .collect();
        assert!(expected.len() <= 1, "one named track at most");
        compare(input, output, &expected);
    }
}

/// Remuxes `input` to `output` and a copy of `input` inside itself, and
/// checks that both are refused or both write the same bytes.
///
/// # Panics
///
/// When the two differ, or the in-place remux leaves its input behind.
fn check_in_place(input: &Path, output: &Path, opts: &RemuxOptions) {
    let source = output.with_extension("source");
    let moved = output.with_extension("moved");
    std::fs::copy(input, &source).expect("copy the input");
    let two_files = remux_progressive(input, output, opts, &mut CopySamples);
    let one_file = remux_progressive_in_place(&source, &moved, opts, &mut CopySamples);
    assert_eq!(
        two_files.is_ok(),
        one_file.is_ok(),
        "both remuxes accept the same inputs: {two_files:?} and {one_file:?}"
    );
    if one_file.is_ok() {
        assert!(!source.exists(), "an in-place remux uses its input up");
        assert!(
            std::fs::read(output).expect("read") == std::fs::read(&moved).expect("read"),
            "both remuxes write the same file"
        );
    }
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_file(&moved);
}

/// Checks the chapter tracks of the remuxed `output` against those of
/// `source`, the parsed `input`, whose `expected` audio tracks were kept.
///
/// # Panics
///
/// When a list is lost, changed, or kept for the main stream.
fn compare_chapters(input: &Path, output: &Path, source: &Mp4File, expected: &[&AudioTrack]) {
    let written = parse_mp4(output).expect("a remuxed file parses");
    let main = expected
        .iter()
        .find(|track| track.enabled)
        .or(expected.first())
        .and_then(|track| track.chapter_track);
    let got = std::iter::once(&written.audio).chain(&written.more_audio);
    let (mut from, mut to) = (
        File::open(input).expect("open input"),
        File::open(output).expect("open output"),
    );
    let (mut source_buf, mut copy_buf) = (Vec::new(), Vec::new());
    for (want, have) in expected.iter().zip(got) {
        let list = |file: &Mp4File, id: Option<u32>| {
            file.chapter_tracks
                .iter()
                .position(|track| Some(track.track_id) == id)
        };
        let own = want
            .chapter_track
            .filter(|_| expected.len() > 1 && want.chapter_track != main)
            .and_then(|id| list(source, Some(id)))
            .map(|at| &source.chapter_tracks[at])
            .filter(|track| !track.samples.is_empty());
        let Some(own) = own else {
            assert_eq!(have.chapter_track, None, "no other list is kept");
            continue;
        };
        assert_eq!(have.chapter_track, Some(own.track_id), "a list is kept");
        let copy = &written.chapter_tracks[list(&written, have.chapter_track).expect("listed")];
        assert_eq!(copy.timescale, own.timescale);
        assert_eq!(copy.samples.len(), own.samples.len(), "every title is kept");
        for (before, after) in own.samples.iter().zip(&copy.samples) {
            assert_eq!(after.duration, before.duration, "a chapter's length");
            assert_eq!(after.size, before.size, "a title's size");
            read_sample(&mut from, before.offset, before.size, &mut source_buf).expect("title");
            read_sample(&mut to, after.offset, after.size, &mut copy_buf).expect("title");
            assert_eq!(copy_buf, source_buf, "a title is copied unchanged");
        }
    }
}

/// Checks the remuxed `output` against the `expected` tracks of `input`.
///
/// # Panics
///
/// When the output breaks one of the invariants above.
fn compare(input: &Path, output: &Path, expected: &[&AudioTrack]) {
    let written = parse_mp4(output).expect("a remuxed file parses");
    let got: Vec<&AudioTrack> = std::iter::once(&written.audio)
        .chain(&written.more_audio)
        .collect();
    assert_eq!(
        got.len(),
        expected.len(),
        "every audio track with samples is kept"
    );

    let mut from = File::open(input).expect("open input");
    let mut to = File::open(output).expect("open output");
    let mut next = got[0].samples.first().map(|s| s.offset);
    let (mut source_buf, mut copy_buf) = (Vec::new(), Vec::new());
    for (want, have) in expected.iter().zip(&got) {
        let sizes = |t: &AudioTrack| t.samples.iter().map(|s| s.size).collect::<Vec<_>>();
        assert_eq!(sizes(have), sizes(want), "sample sizes are kept");
        for sample in &have.samples {
            assert_eq!(
                Some(sample.offset),
                next,
                "each track is one run after the last"
            );
            next = sample.offset.checked_add(u64::from(sample.size));
        }
        // One sample pair at a time, so memory follows the largest sample
        // rather than the expanded track.
        for (index, (source, copy)) in want.samples.iter().zip(&have.samples).enumerate() {
            assert!(
                read_sample(&mut from, source.offset, source.size, &mut source_buf).is_some(),
                "a remux that read the input found every sample in it"
            );
            assert!(
                read_sample(&mut to, copy.offset, copy.size, &mut copy_buf).is_some(),
                "output samples lie inside the output"
            );
            assert_eq!(
                copy_buf, source_buf,
                "sample {index}'s payload is copied unchanged"
            );
        }
    }
}
