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
//!   after another in track order.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use bookclerk_mp4::{parse_mp4, remux_progressive, AudioTrack, CopySamples, RemuxOptions};

/// Every sample payload of `track` in `file`, or `None` when one lies
/// outside it.
fn payloads(file: &mut File, track: &AudioTrack) -> Option<Vec<Vec<u8>>> {
    let mut out = Vec::with_capacity(track.samples.len());
    for sample in &track.samples {
        let mut buf = vec![0u8; usize::try_from(sample.size).ok()?];
        file.seek(SeekFrom::Start(sample.offset)).ok()?;
        file.read_exact(&mut buf).ok()?;
        out.push(buf);
    }
    Some(out)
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
    if remux_progressive(input, output, &RemuxOptions::default(), &mut CopySamples).is_err() {
        return;
    }
    let written = parse_mp4(output).expect("a remuxed file parses");
    let expected: Vec<&AudioTrack> = std::iter::once(&source.audio)
        .chain(&source.more_audio)
        .filter(|track| !track.samples.is_empty())
        .collect();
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
        let Some(source_bytes) = payloads(&mut from, want) else {
            panic!("a remux that read the input found every sample in it");
        };
        assert_eq!(
            payloads(&mut to, have).expect("output samples lie inside the output"),
            source_bytes,
            "payloads are copied unchanged"
        );
    }
}
