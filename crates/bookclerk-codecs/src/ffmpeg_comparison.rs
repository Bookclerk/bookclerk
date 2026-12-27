//! Compares what karbon-audio decodes with what FFmpeg does, on the crate's
//! sample files. FFmpeg (`bookclerk-libav`) is only a test dependency.

// Test code: a fixture that does not decode is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor;

use bookclerk_libav::{Decoder, Demuxer};
use symphonia::core::codecs::CodecParameters;

use crate::fixtures;

/// A file decoded to interleaved floats at full scale 1.0.
struct Decoded {
    /// Channels per frame.
    channels: usize,
    /// The samples.
    samples: Vec<f32>,
}

/// `bytes` decoded by FFmpeg.
fn ffmpeg(bytes: &[u8]) -> Decoded {
    let mut demuxer = Demuxer::open(Box::new(Cursor::new(bytes.to_vec()))).expect("open");
    let mut decoder = Decoder::new(&demuxer.track().config.clone()).expect("decoder");
    let mut decoded = Decoded {
        channels: 0,
        samples: Vec::new(),
    };
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        decoder
            .decode(packet.data, |frame| {
                decoded.channels = frame.channels;
                decoded.samples.extend_from_slice(frame.samples);
            })
            .expect("decode");
    }
    decoder
        .drain(|frame| decoded.samples.extend_from_slice(frame.samples))
        .expect("drain");
    decoded
}

/// `bytes` decoded by this crate's reader, before any downmix.
fn ours(bytes: &[u8]) -> Decoded {
    let source = Box::new(Cursor::new(bytes.to_vec()));
    let mut format = crate::karbon::open_audio(source, false)
        .expect("open")
        .format;
    let Some(CodecParameters::Audio(params)) = &format.tracks()[0].codec_params else {
        panic!("an audio track");
    };
    let channels = params.channels.as_ref().expect("channels").count();
    // Opening reads the first packet to learn the layout.
    let start = symphonia::core::formats::SeekTo::Timestamp {
        ts: 0.into(),
        track_id: format.tracks()[0].id,
    };
    format
        .seek(symphonia::core::formats::SeekMode::Accurate, start)
        .expect("rewind");
    let mut samples = Vec::new();
    while let Some(packet) = format.next_packet().expect("packet") {
        let (whole, rest) = packet.data.as_chunks::<4>();
        assert!(rest.is_empty());
        samples.extend(whole.iter().map(|bytes| f32::from_le_bytes(*bytes)));
    }
    Decoded { channels, samples }
}

/// How far `other` is from `reference`, as a signal-to-noise ratio in
/// decibels, at the offset in frames where they fit best.
fn snr_db(reference: &Decoded, other: &Decoded) -> f64 {
    let channels = reference.channels;
    let frames = |decoded: &Decoded| decoded.samples.len() / channels;
    // Noise over the frames both have, skipping 1,024 at the start where a
    // decoder may still be settling.
    let ratio = |shift: usize, ahead: bool, step: usize| {
        let (from, other_from) = if ahead { (0, shift) } else { (shift, 0) };
        let len = (frames(reference) - from).min(frames(other) - other_from);
        let (mut signal, mut noise) = (0.0, 0.0);
        for frame in (1_024..len.saturating_sub(1_024)).step_by(step) {
            for channel in 0..channels {
                let a = f64::from(reference.samples[(from + frame) * channels + channel]);
                let b = f64::from(other.samples[(other_from + frame) * channels + channel]);
                signal += a * a;
                noise += (a - b) * (a - b);
            }
        }
        10.0 * (signal / noise.max(1e-30)).log10()
    };
    let widest = (frames(reference).min(frames(other)) / 4).min(4_096);
    let (_, shift, ahead) = (0..widest)
        .flat_map(|shift| [(shift, false), (shift, true)])
        .map(|(shift, ahead)| (ratio(shift, ahead, 37), shift, ahead))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap();
    ratio(shift, ahead, 1)
}

#[test]
fn the_rust_decoders_match_ffmpeg() {
    let amr_nb = fixtures::amr_nb();
    let amr_wb = fixtures::amr_wb();
    // The AMR decoder is the standard's fixed-point one and FFmpeg's is in
    // floating point, so those differ in rounding, most of all on the
    // samples' random bits. AC-3 fills bands without bits with a decoder's
    // own quiet noise.
    for (name, bytes, floor_db) in [
        ("wmav1", fixtures::WMAV1, 90.0),
        ("wmav2", fixtures::WMAV2, 90.0),
        ("wmav2 sweep", fixtures::WMA_SWEEP, 90.0),
        ("ac3", fixtures::AC3, 60.0),
        ("ac3 5.1", fixtures::AC3_SURROUND, 60.0),
        ("eac3", fixtures::EAC3, 60.0),
        ("eac3 in mp4", fixtures::EAC3_MP4, 60.0),
        ("amr-nb", &amr_nb[..], 10.0),
        ("amr-wb", &amr_wb[..], 10.0),
        ("amr-wb in 3gp", fixtures::AMR_WB_3GP, 10.0),
    ] {
        let (reference, decoded) = (ffmpeg(bytes), ours(bytes));
        assert_eq!(reference.channels, decoded.channels, "{name}");
        let snr = snr_db(&reference, &decoded);
        eprintln!("{name}: {snr:.1} dB");
        assert!(snr > floor_db, "{name}: {snr:.1} dB");
    }
}
