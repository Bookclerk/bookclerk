//! Round-trip a synthetic progressive MP4 through the remuxer.
//!
//! These cover what both callers depend on: payloads come out in order and
//! unchanged, a transform sees each payload exactly once and can rewrite it, a
//! trim keeps the right window, and per-sample state a caller holds can be
//! lined up with the samples that survived the trim.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::expect_used
)]

use std::path::Path;

use bookclerk_mp4::fixture::ProgressiveFixture;
use bookclerk_mp4::{
    parse_mp4, read_moov, remux_progressive, strip_trailing_free, track_duration_ms,
    write_moov_in_place, CopySamples, Mp4Error, RemuxOptions, SampleEntryKind, SampleTransform,
    TrimRange, RESERVED_MOOV_SLACK,
};

/// Read every sample payload of the first audio track back out of a
/// progressive file.
fn payloads(path: &Path) -> Vec<Vec<u8>> {
    track_payloads(path, 0)
}

/// Read every sample payload of audio track `track` (0 for the first) back
/// out of a progressive file.
fn track_payloads(path: &Path, track: usize) -> Vec<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mp4 = parse_mp4(path).expect("parse remuxed file");
    let mut file = std::fs::File::open(path).expect("open remuxed file");
    let audio = if track == 0 {
        &mp4.audio
    } else {
        &mp4.more_audio[track - 1]
    };
    audio
        .samples
        .iter()
        .map(|sample| {
            let mut buf = vec![0u8; sample.size as usize];
            file.seek(SeekFrom::Start(sample.offset)).expect("seek");
            file.read_exact(&mut buf).expect("read sample");
            buf
        })
        .collect()
}

/// Tags, a cover and a chapter track all arrive after the media is written, and
/// all of them live in `moov`. The remuxer leaves them room, so adding them
/// later is a header-sized write rather than a rewrite of the book.
#[test]
fn an_edit_that_fits_the_reserved_slack_leaves_the_media_where_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let output = dir.path().join("out.m4b");
    ProgressiveFixture::default()
        .with_samples((0..64).map(|i| vec![i as u8; 128]).collect())
        .write(&input)
        .unwrap();
    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();

    let before = payloads(&output);
    let size_before = std::fs::metadata(&output).unwrap().len();

    let (at, mut moov) = read_moov(&output).unwrap();
    assert!(
        !at.is_last,
        "a faststart file puts moov in front of the media"
    );
    assert!(
        strip_trailing_free(&mut moov).unwrap(),
        "the remuxer must reserve slack"
    );
    assert!(
        at.len as usize - moov.len() >= RESERVED_MOOV_SLACK,
        "reserved {} bytes, wanted at least {RESERVED_MOOV_SLACK}",
        at.len as usize - moov.len()
    );

    // Stand in for a tag set with a cover: big enough to be worth reserving for.
    let cover = vec![0xAB; 256 * 1024];
    moov.extend_from_slice(&((cover.len() + 8) as u32).to_be_bytes());
    moov.extend_from_slice(b"udta");
    moov.extend_from_slice(&cover);
    let grown = moov.len() as u32;
    moov[0..4].copy_from_slice(&grown.to_be_bytes());

    write_moov_in_place(&output, at, &moov).unwrap();

    assert_eq!(
        std::fs::metadata(&output).unwrap().len(),
        size_before,
        "the file must be exactly as long as it was"
    );
    assert_eq!(payloads(&output), before, "the media must not have moved");
}

#[test]
fn a_copied_remux_preserves_every_payload_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let output = dir.path().join("out.m4b");

    // More than one sample per chunk, so the rebuilt one-per-chunk table has to
    // recompute offsets rather than copy them.
    let fixture = ProgressiveFixture {
        samples_per_chunk: 4,
        ..ProgressiveFixture::with_generated_samples(40)
    };
    fixture.write(&input).unwrap();

    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();

    assert_eq!(payloads(&output), fixture.samples);

    let out = parse_mp4(&output).unwrap();
    assert_eq!(out.major_brand.as_str(), "M4B ");
    assert_eq!(out.audio.timescale, fixture.timescale);
    assert_eq!(track_duration_ms(&out.audio), fixture.duration_ms());
}

/// Audible's downloads carry a chapter `text` track after the audio track.
/// The audio track's tables are the ones rebuilt, and the chapter track,
/// whose sample the output `mdat` does not carry, is left out along with the
/// audio track's reference to it.
#[test]
fn a_chapter_track_after_the_audio_is_left_out_and_the_audio_kept_whole() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.aax");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture {
        samples_per_chunk: 4,
        ..ProgressiveFixture::with_generated_samples(40)
    }
    .with_chapter_track();
    fixture.write(&input).unwrap();
    assert_eq!(payloads(&input), fixture.samples, "the fixture reads back");

    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();

    assert_eq!(payloads(&output), fixture.samples);
    let out = parse_mp4(&output).unwrap();
    assert_eq!(track_duration_ms(&out.audio), fixture.duration_ms());
    let (_, moov) = read_moov(&output).unwrap();
    let count = |fourcc: &[u8; 4]| moov.windows(4).filter(|w| w == fourcc).count();
    assert_eq!(count(b"trak"), 1, "only the audio track is left");
    assert_eq!(count(b"tref"), 0, "no reference to a track that is gone");
}

/// A file with a second language keeps it: both audio tracks come out, each
/// one's samples in one run of `mdat` after the track before it, while the
/// chapter track and the reference to it go.
/// A later track whose samples run past the end of the file is left out
/// when the file is read, so a remux keeps the first track and never starts
/// an output it would have to abandon halfway.
#[test]
fn a_later_track_reaching_past_the_file_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture::with_generated_samples(6)
        .with_more_audio((0..6).map(|i| vec![0xC0 | i as u8; 20]).collect());
    fixture.write(&input).unwrap();
    assert_eq!(parse_mp4(&input).unwrap().more_audio.len(), 1);
    // The second track's samples come last in `mdat`; cut its final byte.
    let len = std::fs::metadata(&input).unwrap().len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&input)
        .unwrap()
        .set_len(len - 1)
        .unwrap();
    assert!(parse_mp4(&input).unwrap().more_audio.is_empty());

    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();
    assert_eq!(payloads(&output), fixture.samples);
    assert!(parse_mp4(&output).unwrap().more_audio.is_empty());
}

/// A later track holding a box in the 64-bit header form, which the `moov`
/// editor does not walk, is left out rather than failing the remux.
#[test]
fn a_later_track_with_a_64_bit_box_header_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture::with_generated_samples(6)
        .with_more_audio((0..6).map(|i| vec![0xC0 | i as u8; 20]).collect());
    fixture.write(&input).unwrap();
    // Rewrite the second track's 16-byte `smhd` as a 64-bit-size box of the
    // same length, so nothing else moves.
    let mut bytes = std::fs::read(&input).unwrap();
    let at = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"smhd")
        .map(|(at, _)| at - 4)
        .nth(1)
        .expect("the second track has an smhd");
    assert_eq!(&bytes[at..at + 4], &16u32.to_be_bytes());
    bytes[at..at + 4].copy_from_slice(&1u32.to_be_bytes());
    bytes[at + 8..at + 16].copy_from_slice(&16u64.to_be_bytes());
    std::fs::write(&input, &bytes).unwrap();
    assert!(parse_mp4(&input).unwrap().more_audio.is_empty());

    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();
    assert_eq!(payloads(&output), fixture.samples);
}

/// The same for a later track holding a box whose size runs to the end:
/// with `moov` last in the file, the second track's `mdia` (its last box)
/// says size 0, which the parser reads but the `moov` editor does not.
#[test]
fn a_later_track_with_a_to_end_box_header_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture::with_generated_samples(6)
        .with_more_audio((0..6).map(|i| vec![0xC0 | i as u8; 20]).collect());
    fixture.write(&input).unwrap();
    let bytes = std::fs::read(&input).unwrap();
    let size_at = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    // ftyp, moov, mdat → ftyp, mdat, moov: every chunk moves back by moov.
    let ftyp_len = size_at(0);
    let moov_len = size_at(ftyp_len);
    assert_eq!(&bytes[ftyp_len + 4..ftyp_len + 8], b"moov");
    let mut moov = bytes[ftyp_len..ftyp_len + moov_len].to_vec();
    let stcos: Vec<usize> = moov
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"stco")
        .map(|(at, _)| at - 4)
        .collect();
    for at in stcos {
        let count = u32::from_be_bytes(moov[at + 12..at + 16].try_into().unwrap()) as usize;
        for entry in 0..count {
            let field = at + 16 + entry * 4;
            let offset = u32::from_be_bytes(moov[field..field + 4].try_into().unwrap());
            let moved = offset - u32::try_from(moov_len).unwrap();
            moov[field..field + 4].copy_from_slice(&moved.to_be_bytes());
        }
    }
    let mdia = moov.windows(4).rposition(|w| w == b"mdia").unwrap() - 4;
    assert_eq!(
        mdia + u32::from_be_bytes(moov[mdia..mdia + 4].try_into().unwrap()) as usize,
        moov.len(),
        "the second track's mdia ends moov"
    );
    moov[mdia..mdia + 4].copy_from_slice(&0u32.to_be_bytes());
    let rearranged = [
        &bytes[..ftyp_len],
        &bytes[ftyp_len + moov_len..],
        moov.as_slice(),
    ]
    .concat();
    std::fs::write(&input, &rearranged).unwrap();

    let parsed = parse_mp4(&input).unwrap();
    assert!(parsed.more_audio.is_empty(), "the to-end track is left out");
    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();
    assert_eq!(payloads(&output), fixture.samples);
}

#[test]
fn every_audio_track_is_kept_each_in_one_run() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture {
        samples_per_chunk: 2,
        ..ProgressiveFixture::with_generated_samples(10)
    }
    .with_more_audio((0..10).map(|i| vec![0xC0 | i as u8; 20 + i]).collect())
    .with_chapter_track();
    fixture.write(&input).unwrap();
    assert_eq!(parse_mp4(&input).unwrap().more_audio.len(), 1);

    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();

    assert_eq!(payloads(&output), fixture.samples);
    assert_eq!(track_payloads(&output, 1), fixture.more_audio[0]);
    let out = parse_mp4(&output).unwrap();
    let first_end = out
        .audio
        .samples
        .last()
        .map(|s| s.offset + u64::from(s.size));
    assert_eq!(
        out.more_audio[0].samples.first().map(|s| s.offset),
        first_end,
        "the second track starts where the first ends"
    );
    for pair in out.more_audio[0].samples.windows(2) {
        assert_eq!(pair[0].offset + u64::from(pair[0].size), pair[1].offset);
    }
    assert_eq!(track_duration_ms(&out.more_audio[0]), fixture.duration_ms());

    let (_, moov) = read_moov(&output).unwrap();
    let count = |fourcc: &[u8]| moov.windows(fourcc.len()).filter(|w| w == &fourcc).count();
    assert_eq!(count(b"trak"), 2, "both audio tracks, no chapter track");
    assert_eq!(count(b"tref"), 0);
    // `mdhd` language "spa", packed, survives on the second track.
    assert_eq!(count(&[0x4e, 0x01, 0, 0]), 1);
}

/// Asking for one track by its `tkhd` id writes a file of that stream
/// alone, enabled, and refuses an id the file does not hold.
#[test]
fn one_track_named_by_its_id_is_kept_alone() {
    #[derive(Default)]
    struct Tracks(Vec<usize>);
    impl SampleTransform for Tracks {
        fn sample(
            &mut self,
            track: usize,
            _index: usize,
            _payload: &mut [u8],
        ) -> bookclerk_mp4::Result<()> {
            self.0.push(track);
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture::with_generated_samples(4)
        .with_more_audio(vec![vec![9; 8]; 3])
        .with_chapter_track();
    fixture.write(&input).unwrap();
    let parsed = parse_mp4(&input).unwrap();
    assert_eq!(parsed.audio.track_id, Some(1));
    assert_eq!(parsed.more_audio[0].track_id, Some(2));

    let mut seen = Tracks::default();
    let only = |track| RemuxOptions {
        trim: None,
        track: Some(track),
    };
    remux_progressive(&input, &output, &only(2), &mut seen).unwrap();

    assert_eq!(seen.0, vec![1; 3], "the transform is told the source track");
    assert_eq!(payloads(&output), fixture.more_audio[0]);
    let out = parse_mp4(&output).unwrap();
    assert!(out.more_audio.is_empty());
    assert_eq!(out.audio.track_id, Some(2));
    let (_, moov) = read_moov(&output).unwrap();
    let count = |fourcc: &[u8]| moov.windows(fourcc.len()).filter(|w| w == &fourcc).count();
    assert_eq!(count(b"trak"), 1);
    let tkhd = moov.windows(4).position(|w| w == b"tkhd").unwrap();
    assert_eq!(moov[tkhd + 7] & 1, 1, "the lone track is enabled");

    let err = remux_progressive(&input, &output, &only(7), &mut CopySamples).unwrap_err();
    assert!(matches!(err, Mp4Error::Container(_)), "{err}");

    // Two tracks with one id: which to keep is ambiguous, so none is.
    let mut bytes = std::fs::read(&input).unwrap();
    let second = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"tkhd")
        .nth(1)
        .map(|(at, _)| at)
        .unwrap();
    // Version 0: the id follows the version/flags and two 32-bit times.
    bytes[second + 16..second + 20].copy_from_slice(&1u32.to_be_bytes());
    std::fs::write(&input, &bytes).unwrap();
    let parsed = parse_mp4(&input).unwrap();
    assert_eq!(parsed.more_audio[0].track_id, Some(1));
    let err = remux_progressive(&input, &output, &only(1), &mut CopySamples).unwrap_err();
    assert!(matches!(err, Mp4Error::Container(_)), "{err}");
    assert!(err.to_string().contains("ambiguous"), "{err}");
}

/// A `tkhd` too short to hold even its version names no track id; the
/// file still parses.
#[test]
fn a_short_track_header_names_no_id() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    ProgressiveFixture::with_generated_samples(4)
        .write(&input)
        .unwrap();
    let mut bytes = std::fs::read(&input).unwrap();
    let tkhd = bytes.windows(4).position(|w| w == b"tkhd").unwrap() - 4;
    let size = u32::from_be_bytes(bytes[tkhd..tkhd + 4].try_into().unwrap());
    // The `tkhd` keeps only its 8-byte header; a `free` box fills the rest.
    bytes[tkhd..tkhd + 4].copy_from_slice(&8u32.to_be_bytes());
    bytes[tkhd + 8..tkhd + 12].copy_from_slice(&(size - 8).to_be_bytes());
    bytes[tkhd + 12..tkhd + 16].copy_from_slice(b"free");
    std::fs::write(&input, &bytes).unwrap();
    let parsed = parse_mp4(&input).unwrap();
    assert_eq!(parsed.audio.track_id, None);
}

/// Two languages in no alternate group would both play at once; the output
/// groups them and leaves only the first enabled.
#[test]
fn kept_tracks_share_an_alternate_group_with_one_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    ProgressiveFixture::with_generated_samples(4)
        .with_more_audio(vec![vec![1; 8]; 4])
        .write(&input)
        .unwrap();

    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();

    let (_, moov) = read_moov(&output).unwrap();
    let headers: Vec<(u8, u16)> = moov
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"tkhd")
        .map(|(at, _)| {
            // `at` is the type; version 0 layout from there.
            let flags = moov[at + 7];
            let group_at = at + 4 + 4 + 4 + 4 + 4 + 4 + 4 + 8 + 2;
            let group = u16::from_be_bytes([moov[group_at], moov[group_at + 1]]);
            (flags & 1, group)
        })
        .collect();
    assert_eq!(headers, vec![(1, 1), (0, 1)]);
}

/// The trim cuts every track at the same moment, and the transform is told
/// which track each sample belongs to, so per-track state lines up.
#[test]
fn a_trim_and_a_transform_apply_to_every_track() {
    #[derive(Default)]
    struct Record {
        retained: Vec<(usize, Vec<usize>)>,
        seen: Vec<(usize, usize)>,
    }
    impl SampleTransform for Record {
        fn retain(&mut self, track: usize, kept: &[usize]) -> bookclerk_mp4::Result<()> {
            self.retained.push((track, kept.to_vec()));
            Ok(())
        }
        fn sample(
            &mut self,
            track: usize,
            index: usize,
            payload: &mut [u8],
        ) -> bookclerk_mp4::Result<()> {
            self.seen.push((track, index));
            for byte in payload.iter_mut() {
                *byte ^= 0xFF;
            }
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        ..ProgressiveFixture::with_generated_samples(10)
    }
    .with_more_audio((0..10).map(|i| vec![i as u8; 12]).collect());
    fixture.write(&input).unwrap();

    let mut record = Record::default();
    remux_progressive(
        &input,
        &output,
        &RemuxOptions {
            trim: Some(TrimRange {
                start_ms: 200,
                end_ms: Some(500),
            }),
            track: None,
        },
        &mut record,
    )
    .unwrap();

    assert_eq!(
        record.retained,
        vec![(0, vec![2, 3, 4]), (1, vec![2, 3, 4])]
    );
    assert_eq!(
        record.seen,
        vec![(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)]
    );
    let flipped = |samples: &[Vec<u8>]| -> Vec<Vec<u8>> {
        samples
            .iter()
            .map(|s| s.iter().map(|b| b ^ 0xFF).collect())
            .collect()
    };
    assert_eq!(payloads(&output), flipped(&fixture.samples[2..5]));
    assert_eq!(
        track_payloads(&output, 1),
        flipped(&fixture.more_audio[0][2..5])
    );
}

/// A later track the trim leaves empty is dropped rather than failing the
/// copy of the first.
#[test]
fn a_later_track_the_trim_empties_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        ..ProgressiveFixture::with_generated_samples(10)
    }
    // Two samples: 200 ms, all of it before the window.
    .with_more_audio(vec![vec![7; 9]; 2]);
    fixture.write(&input).unwrap();

    remux_progressive(
        &input,
        &output,
        &RemuxOptions {
            trim: Some(TrimRange {
                start_ms: 300,
                end_ms: None,
            }),
            track: None,
        },
        &mut CopySamples,
    )
    .unwrap();

    let out = parse_mp4(&output).unwrap();
    assert!(out.more_audio.is_empty());
    assert_eq!(payloads(&output), fixture.samples[3..]);
}

#[test]
fn a_trim_keeps_only_the_requested_window() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let output = dir.path().join("out.m4b");

    // 1000 ticks per second and 100 ticks per sample → one sample per 100 ms.
    let fixture = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        ..ProgressiveFixture::with_generated_samples(20)
    };
    fixture.write(&input).unwrap();

    remux_progressive(
        &input,
        &output,
        &RemuxOptions {
            trim: Some(TrimRange {
                start_ms: 500,
                end_ms: Some(1500),
            }),
            track: None,
        },
        &mut CopySamples,
    )
    .unwrap();

    assert_eq!(payloads(&output), fixture.samples[5..15]);

    // Durations follow the kept samples, not the original track.
    let out = parse_mp4(&output).unwrap();
    assert_eq!(track_duration_ms(&out.audio), 1000);
}

#[test]
fn a_trim_that_keeps_nothing_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let fixture = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        ..ProgressiveFixture::with_generated_samples(10)
    };
    fixture.write(&input).unwrap();

    let err = remux_progressive(
        &input,
        &dir.path().join("out.m4b"),
        &RemuxOptions {
            trim: Some(TrimRange {
                start_ms: 5_000,
                end_ms: None,
            }),
            track: None,
        },
        &mut CopySamples,
    )
    .unwrap_err();
    assert!(
        matches!(&err, Mp4Error::Container(detail) if detail.contains("no samples remain")),
        "{err}"
    );
}

#[test]
fn a_trim_of_a_file_larger_than_the_read_buffer_still_copies_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let output = dir.path().join("out.m4b");

    // Payloads well past the remuxer's read buffer, so the copy has to refill it
    // repeatedly, and a trim start that lands beyond it, so the first read has to
    // seek rather than skip forward through buffered bytes.
    let fixture = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 10,
        samples_per_chunk: 8,
        ..ProgressiveFixture::default()
    }
    .with_samples((0..4_000).map(|i| vec![(i % 251) as u8; 400]).collect());
    assert!(
        fixture.samples.iter().map(Vec::len).sum::<usize>() > 1 << 20,
        "fixture must be bigger than the read buffer to be worth testing"
    );
    fixture.write(&input).unwrap();

    remux_progressive(
        &input,
        &output,
        &RemuxOptions {
            trim: Some(TrimRange {
                start_ms: 5_000,
                end_ms: Some(35_000),
            }),
            track: None,
        },
        &mut CopySamples,
    )
    .unwrap();

    assert_eq!(payloads(&output), fixture.samples[500..3_500]);
}

/// Stands in for a decrypting plugin: one keystream byte per original sample,
/// XORed over the payload. Trivial, but it exercises the same contract — state
/// indexed by original sample, narrowed to the kept window, applied in place.
struct XorBySample {
    keys: Vec<u8>,
    applied: Vec<usize>,
}

impl SampleTransform for XorBySample {
    fn retain(&mut self, _track: usize, kept: &[usize]) -> bookclerk_mp4::Result<()> {
        self.keys = kept.iter().map(|&i| self.keys[i]).collect();
        Ok(())
    }

    fn sample(
        &mut self,
        _track: usize,
        index: usize,
        payload: &mut [u8],
    ) -> bookclerk_mp4::Result<()> {
        let key = *self
            .keys
            .get(index)
            .ok_or_else(|| Mp4Error::transform(format!("no key for sample {index}")))?;
        for byte in payload.iter_mut() {
            *byte ^= key;
        }
        self.applied.push(index);
        Ok(())
    }
}

#[test]
fn a_transform_rewrites_each_kept_sample_once_with_its_own_state() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    let output = dir.path().join("out.m4b");

    let fixture = ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        samples_per_chunk: 2,
        // An `aavd` entry stands in for protected content; the remuxer must
        // publish the result as clear `mp4a`.
        ..ProgressiveFixture::with_generated_samples(20).with_sample_entry(b"aavd")
    };
    fixture.write(&input).unwrap();
    assert_eq!(
        parse_mp4(&input).unwrap().audio.sample_entry_kind,
        SampleEntryKind::Aavd
    );

    let keys: Vec<u8> = (0..fixture.samples.len())
        .map(|i| 0x5a ^ (i as u8))
        .collect();
    let mut transform = XorBySample {
        keys: keys.clone(),
        applied: Vec::new(),
    };

    remux_progressive(
        &input,
        &output,
        &RemuxOptions {
            trim: Some(TrimRange {
                start_ms: 400,
                end_ms: Some(1_000),
            }),
            track: None,
        },
        &mut transform,
    )
    .unwrap();

    // Every kept sample was handed over exactly once, in output order.
    assert_eq!(transform.applied, (0..6).collect::<Vec<_>>());

    // Each payload was rewritten with the key belonging to its *original*
    // sample, which is what a per-sample IV table needs from `retain`.
    let expected: Vec<Vec<u8>> = (4..10)
        .map(|i| {
            fixture.samples[i]
                .iter()
                .map(|byte| byte ^ keys[i])
                .collect()
        })
        .collect();
    assert_eq!(payloads(&output), expected);

    assert_eq!(
        parse_mp4(&output).unwrap().audio.sample_entry_kind,
        SampleEntryKind::Mp4a,
        "a remuxed file must not still claim to be protected"
    );
}

#[test]
fn a_transform_failure_stops_the_remux() {
    struct Refuse;
    impl SampleTransform for Refuse {
        fn sample(
            &mut self,
            _track: usize,
            index: usize,
            _payload: &mut [u8],
        ) -> bookclerk_mp4::Result<()> {
            Err(Mp4Error::transform(format!("refusing sample {index}")))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    ProgressiveFixture::with_generated_samples(4)
        .write(&input)
        .unwrap();

    let err = remux_progressive(
        &input,
        &dir.path().join("out.m4b"),
        &RemuxOptions::default(),
        &mut Refuse,
    )
    .unwrap_err();
    assert!(
        matches!(&err, Mp4Error::Transform(detail) if detail.contains("refusing sample 0")),
        "{err}"
    );
}

#[test]
fn a_clear_sample_entry_yields_a_readable_decoder_config() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4a");
    ProgressiveFixture::with_generated_samples(4)
        .write(&input)
        .unwrap();

    let mp4 = parse_mp4(&input).unwrap();
    let config = bookclerk_mp4::extract_mp4a_config(&mp4).unwrap();
    assert_eq!(config.sample_rate, 44_100);
    assert_eq!(config.channels, 2);
    assert_eq!(config.asc, vec![0x12, 0x10]);
}

/// A chapter track of a file: its id, and each title with its start and
/// length in the track's ticks.
type ListedChapters = (u32, Vec<(String, u64, u32)>);

/// Each chapter track of `path`: its id, and its titles with their start and
/// length in milliseconds.
fn chapter_lists(path: &Path) -> Vec<ListedChapters> {
    let bytes = std::fs::read(path).expect("read");
    parse_mp4(path)
        .expect("parse")
        .chapter_tracks
        .iter()
        .map(|track| {
            assert_eq!(track.timescale, 1000);
            let titles = track
                .samples
                .iter()
                .map(|sample| {
                    let at = sample.offset as usize;
                    let body = &bytes[at + 2..at + sample.size as usize];
                    let title = String::from_utf8(body.to_vec()).expect("a title");
                    (title, sample.start_cts, sample.duration)
                })
                .collect();
            (track.track_id, titles)
        })
        .collect()
}

/// The chapter track each audio track of `path` names.
fn chapter_links(path: &Path) -> Vec<Option<u32>> {
    let mp4 = parse_mp4(path).expect("parse");
    std::iter::once(&mp4.audio)
        .chain(&mp4.more_audio)
        .map(|track| track.chapter_track)
        .collect()
}

/// Two streams of 1000 ms, each with a chapter track of its own.
fn two_timelines() -> ProgressiveFixture {
    ProgressiveFixture {
        timescale: 1000,
        sample_duration: 100,
        ..ProgressiveFixture::with_generated_samples(10)
    }
    .with_more_audio((0..10).map(|i| vec![i as u8; 12]).collect())
    .with_own_chapters(&[0], &[("Opening", 500), ("One", 500)])
    .with_own_chapters(&[1], &[("Anfang", 300), ("Eins", 700)])
}

/// The main stream's chapters are written again by the caller; a dub's own
/// timeline has nobody else to keep it, so it comes out beside its stream.
#[test]
fn another_streams_own_chapter_track_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let fixture = two_timelines();
    fixture.write(&input).unwrap();
    assert_eq!(chapter_links(&input), vec![Some(1001), Some(1002)]);

    // A transform is never handed a title.
    struct Audio(usize);
    impl SampleTransform for Audio {
        fn sample(&mut self, track: usize, _: usize, _: &mut [u8]) -> bookclerk_mp4::Result<()> {
            assert!(track < 2);
            self.0 += 1;
            Ok(())
        }
    }
    let mut seen = Audio(0);
    remux_progressive(&input, &output, &RemuxOptions::default(), &mut seen).unwrap();
    assert_eq!(seen.0, 20);

    let german = |start: [u64; 2], length: [u32; 2]| {
        vec![(
            1002,
            vec![
                ("Anfang".to_owned(), start[0], length[0]),
                ("Eins".to_owned(), start[1], length[1]),
            ],
        )]
    };
    assert_eq!(chapter_lists(&output), german([0, 300], [300, 700]));
    assert_eq!(chapter_links(&output), vec![None, Some(1002)]);
    assert_eq!(payloads(&output), fixture.samples);
    assert_eq!(track_payloads(&output, 1), fixture.more_audio[0]);

    // A trim cuts and rebases the list with the audio.
    let trim = RemuxOptions {
        trim: Some(TrimRange {
            start_ms: 200,
            end_ms: Some(600),
        }),
        track: None,
    };
    remux_progressive(&input, &output, &trim, &mut CopySamples).unwrap();
    assert_eq!(chapter_lists(&output), german([0, 100], [100, 300]));

    // Whole samples are kept, so this window keeps 200 to 700 ms, and the
    // list stays beside the words it names.
    let between = RemuxOptions {
        trim: Some(TrimRange {
            start_ms: 250,
            end_ms: Some(650),
        }),
        track: None,
    };
    remux_progressive(&input, &output, &between, &mut CopySamples).unwrap();
    assert_eq!(chapter_lists(&output), german([0, 100], [100, 400]));

    // One stream alone gets its chapters from the caller, as before.
    let one = RemuxOptions {
        trim: None,
        track: Some(2),
    };
    remux_progressive(&input, &output, &one, &mut CopySamples).unwrap();
    assert_eq!(chapter_links(&output), vec![None]);
    let (_, moov) = read_moov(&output).unwrap();
    assert!(!moov.windows(4).any(|w| w == b"text" || w == b"tref"));
}

/// A track whose `tkhd` comes last keeps its list: the reference goes into
/// the track, not after it.
#[test]
fn a_reference_goes_into_a_track_that_ends_with_its_header() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    two_timelines().write(&input).unwrap();
    let mut bytes = std::fs::read(&input).unwrap();
    let size_at = |bytes: &[u8], at: usize| {
        usize::try_from(u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())).unwrap()
    };
    // The second audio track: its header moves behind its other boxes.
    let trak = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"trak")
        .nth(1)
        .unwrap()
        .0
        - 4;
    let end = trak + size_at(&bytes, trak);
    assert_eq!(&bytes[trak + 12..trak + 16], b"tkhd");
    let header = size_at(&bytes, trak + 8);
    bytes[trak + 8..end].rotate_left(header);
    std::fs::write(&input, &bytes).unwrap();
    assert_eq!(chapter_links(&input), vec![Some(1001), Some(1002)]);

    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();
    assert_eq!(chapter_links(&output), vec![None, Some(1002)]);
    assert_eq!(parse_mp4(&output).unwrap().more_audio.len(), 1);
}

/// The `mp4_parse` seed whose remux keeps a chapter track is the file
/// [`two_timelines`] writes; `UPDATE_FUZZ_SEEDS=1` rewrites it.
#[test]
fn the_two_timelines_seed_is_current() {
    let seed = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/corpus/mp4_parse/mp4a_two_timelines.m4b");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in.m4b");
    two_timelines().write(&file).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
        std::fs::write(&seed, &bytes).unwrap();
    }
    assert_eq!(std::fs::read(&seed).unwrap(), bytes);
}

/// Streams that share the main stream's chapter track lose it together, and
/// a broken chapter track is dropped without failing the remux.
#[test]
fn a_shared_or_broken_chapter_track_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.m4b");
    let output = dir.path().join("out.m4b");
    let shared = ProgressiveFixture {
        own_chapters: Vec::new(),
        ..two_timelines()
    }
    .with_own_chapters(&[0, 1], &[("Opening", 1000)]);
    shared.write(&input).unwrap();
    assert_eq!(chapter_links(&input), vec![Some(1001), Some(1001)]);
    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();
    assert_eq!(chapter_links(&output), vec![None, None]);

    two_timelines().write(&input).unwrap();
    let mut bytes = std::fs::read(&input).unwrap();
    // The last `stco` is the second list's: point it past the end.
    let stco = bytes.windows(4).rposition(|w| w == b"stco").unwrap();
    bytes[stco + 12..stco + 16].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(&input, &bytes).unwrap();
    assert_eq!(chapter_links(&input), vec![Some(1001), None]);
    remux_progressive(&input, &output, &RemuxOptions::default(), &mut CopySamples).unwrap();
    assert_eq!(chapter_links(&output), vec![None, None]);
    assert_eq!(parse_mp4(&output).unwrap().more_audio.len(), 1);
}
