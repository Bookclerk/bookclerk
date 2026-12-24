//! Tests for [`super`]: formats, track choice, seeking and damaged files.

// Test code: a fixture that does not decode is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::decode::{decode_pcm_bytes, OutChannels, PcmFormat, Primed};
use crate::fixtures;

/// All of `bytes` decoded to `out`.
fn decode(bytes: &[u8], out: OutChannels) -> (PcmFormat, Vec<i16>) {
    let mut all = Vec::new();
    let format = decode_pcm_bytes(bytes.to_vec(), out, |_, pcm| {
        all.extend_from_slice(pcm);
        Ok(())
    })
    .expect("decode");
    (format, all)
}

/// The pitch of `pcm` in Hz, from how often it rises through zero.
fn pitch(pcm: &[i16], rate: u32) -> f64 {
    let rises = pcm.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    rises as f64 * f64::from(rate) / pcm.len() as f64
}

/// Decodes `bytes` in mono from `ms` on.
///
/// # Returns
///
/// Where the reader said it landed, in samples, and the audio from there.
fn decode_from(bytes: &[u8], ms: u64) -> (i64, Vec<i16>) {
    let mut opened = open_audio(Box::new(Cursor::new(bytes.to_vec())), true).unwrap();
    let to = SeekTo::Time {
        time: Time::from_millis_u64(ms),
        track_id: Some(opened.track_id),
    };
    let seeked = opened.format.seek(SeekMode::Accurate, to).expect("seek");
    assert_eq!(seeked.track_id, opened.track_id);
    opened.decoder.reset();
    opened.primed = Primed::default();
    let mut all = Vec::new();
    opened
        .decode_each(OutChannels::Mono, |pcm| {
            all.extend_from_slice(pcm);
            Ok(())
        })
        .expect("decode");
    (seeked.actual_ts.get(), all)
}

/// How many samples later than `at` in `whole` the start of `part` is.
fn drift(whole: &[i16], at: usize, part: &[i16]) -> i64 {
    let window = &part[..2_000.min(part.len())];
    (-3_000i64..=3_000)
        .filter_map(|shift| {
            let from = usize::try_from(i64::try_from(at).unwrap() + shift).ok()?;
            let there = whole.get(from..from + window.len())?;
            let error: i64 = window
                .iter()
                .zip(there)
                .map(|(a, b)| (i64::from(*a) - i64::from(*b)).pow(2))
                .sum();
            Some((error, shift))
        })
        .min()
        .expect("audio there")
        .1
}

#[test]
fn every_format_decodes_through_the_decode_front() {
    let amr_nb = fixtures::amr_nb();
    let amr_wb = fixtures::amr_wb();
    for (name, bytes, rate, channels) in [
        ("wmav2", fixtures::WMAV2, 44_100, 2),
        ("wmav1", fixtures::WMAV1, 44_100, 1),
        ("ac3", fixtures::AC3, 48_000, 2),
        ("eac3", fixtures::EAC3, 48_000, 2),
        // From the packets of Symphonia's MP4 reader.
        ("eac3 in mp4", fixtures::EAC3_MP4, 48_000, 2),
        ("amr-nb", &amr_nb[..], 8_000, 1),
        ("amr-wb", &amr_wb[..], 16_000, 1),
        // A track Symphonia's MP4 reader cannot name.
        ("amr-wb in 3gp", fixtures::AMR_WB_3GP, 16_000, 1),
    ] {
        let (format, pcm) = decode(bytes, OutChannels::SourceUpToStereo);
        let want = PcmFormat {
            sample_rate: rate,
            channels,
        };
        assert_eq!(format, want, "{name}");
        let frames = pcm.len() / usize::from(channels);
        let seconds = frames as f64 / f64::from(rate);
        assert!((0.4..0.7).contains(&seconds), "{name}: {seconds} s");
        let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak > 1_600, "{name}: peak {peak}");
    }
}

#[test]
fn a_wma_file_converts_to_mp3() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("book.wma");
    std::fs::write(&input, fixtures::WMAV2).unwrap();
    let output = dir.path().join("book.mp3");
    let lame = bookclerk_config::LameConfig::default();
    crate::mp3::encode_to_mp3_native(&input, &output, &lame, None, None).expect("encode");
    assert!(std::fs::metadata(&output).unwrap().len() > 1_000);
}

#[test]
fn surround_sound_folds_to_its_own_sides() {
    let (format, pcm) = decode(fixtures::AC3_SURROUND, OutChannels::SourceUpToStereo);
    assert_eq!(format.channels, 2);
    let side = |at: usize| -> Vec<i16> {
        // Past the encoder's fade-in.
        pcm.as_chunks::<2>()
            .0
            .iter()
            .skip(2_000)
            .take(9_600)
            .map(|f| f[at])
            .collect()
    };
    assert!((pitch(&side(0), 48_000) - 500.0).abs() < 20.0);
    assert!((pitch(&side(1), 48_000) - 1_500.0).abs() < 20.0);
}

/// karbon-audio alone would read the first track.
#[test]
fn the_default_track_is_the_one_decoded() {
    let (_, pcm) = decode(fixtures::AC3_TWO_TRACKS, OutChannels::Mono);
    let heard = pitch(&pcm[4_000..16_000], 48_000);
    assert!((heard - 1_760.0).abs() < 40.0, "{heard} Hz");
}

#[test]
fn a_seek_lands_on_the_moment_asked_for() {
    for (name, bytes, rate) in [
        ("wma", fixtures::WMA_SWEEP, 22_050),
        ("eac3 in mp4", fixtures::EAC3_SWEEP_MP4, 48_000),
    ] {
        let (_, whole) = decode(bytes, OutChannels::Mono);
        for ms in [0, 200, 1_000, 2_345, 4_000, 5_500] {
            let (at, part) = decode_from(bytes, ms);
            let at = usize::try_from(at).unwrap();
            assert_eq!(at, usize::try_from(ms * rate / 1000).unwrap(), "{name}");
            let off = drift(&whole, at, &part);
            // ASF times its packets in whole milliseconds.
            let millisecond = i64::try_from(rate / 1000).unwrap() + 1;
            assert!(
                off.abs() <= millisecond,
                "{name} at {ms} ms: {off} samples off"
            );
        }
    }
}

/// The first audio after a seek is already right, not the decoder warming up.
#[test]
fn a_seek_starts_with_settled_audio() {
    for (name, bytes, rate) in [
        ("wma", fixtures::WMA_SWEEP, 22_050usize),
        ("eac3 in mp4", fixtures::EAC3_SWEEP_MP4, 48_000),
    ] {
        let (_, whole) = decode(bytes, OutChannels::Mono);
        let (at, part) = decode_from(bytes, 3_000);
        let at = usize::try_from(at).unwrap();
        let from = usize::try_from(i64::try_from(at).unwrap() + drift(&whole, at, &part)).unwrap();
        let worst = part[..rate / 10]
            .iter()
            .zip(&whole[from..])
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst < 200, "{name}: off by up to {worst}");
    }
}

/// Past the end there is nothing to play, and no error or endless loop.
#[test]
fn a_seek_past_the_end_ends() {
    for bytes in [fixtures::WMA_SWEEP, fixtures::EAC3_SWEEP_MP4, fixtures::AC3] {
        let mut opened = open_audio(Box::new(Cursor::new(bytes.to_vec())), true).unwrap();
        let to = SeekTo::Time {
            time: Time::from_millis_u64(3_600_000),
            track_id: Some(opened.track_id),
        };
        if opened.format.seek(SeekMode::Accurate, to).is_ok() {
            assert!(matches!(opened.format.next_packet(), Ok(None) | Err(_)));
        }
    }
}

/// Every cut and many flipped bytes end in audio or an error, never a panic.
#[test]
fn damaged_files_fail_cleanly() {
    let amr = fixtures::amr_nb();
    for whole in [
        fixtures::WMAV2,
        fixtures::WMAV1,
        fixtures::AC3,
        fixtures::EAC3_MP4,
        fixtures::AMR_WB_3GP,
        &amr[..],
    ] {
        for step in 0..40 {
            let at = whole.len() * step / 40;
            let mut flipped = whole.to_vec();
            flipped[at] ^= 0xff;
            for bytes in [whole[..at].to_vec(), flipped] {
                let _ = decode_pcm_bytes(bytes, OutChannels::Mono, |_, _| Ok(()));
            }
        }
    }
}

#[test]
fn bytes_that_are_no_audio_are_refused() {
    let mut asf = HEADER_OBJECT.to_vec();
    asf.extend_from_slice(&[0xff; 200]);
    for bytes in [asf, b"#!AMR\n".to_vec(), b"\x0b\x77".to_vec(), vec![0; 64]] {
        assert!(decode_pcm_bytes(bytes, OutChannels::Mono, |_, _| Ok(())).is_err());
    }
}

/// Every channel count the decoder can report has one speaker per channel.
#[test]
fn layouts_name_as_many_channels_as_there_are() {
    for count in 1..=16u16 {
        assert_eq!(layout(count).count(), usize::from(count));
    }
}
