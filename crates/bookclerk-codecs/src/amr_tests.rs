//! Tests for [`super`]: the same sound as the whole file at once, and reading
//! no more of the file than is heard.

// Test code: a file that does not decode is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;

/// `count` frames of sound of every size, pseudo-random inside. Each repeats
/// for a while: random bits without end keep a decoder from ever settling.
fn file(magic: &[u8], sizes: &[usize; 16], count: usize) -> Vec<u8> {
    let mut bytes = magic.to_vec();
    for n in 0..count {
        let run = n / 40;
        let kind = run % 8;
        let mut state = u32::try_from(run % 24).unwrap().wrapping_mul(0x9E37_79B9) | 1;
        bytes.push(u8::try_from(kind << 3 | 4).unwrap());
        bytes.extend((0..sizes[kind]).map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state.to_be_bytes()[0]
        }));
    }
    bytes
}

/// Everything `decoder` has left.
fn rest(decoder: &mut dyn AudioDecoder) -> Vec<i32> {
    let mut all = Vec::new();
    while let Some(block) = decoder.next_block().expect("decode") {
        let AudioPlanes::Int([samples, ..]) = block.planes else {
            panic!("whole numbers");
        };
        all.extend_from_slice(&samples[..block.frames]);
    }
    all
}

/// How far `part` is from `whole` at `from`, as a signal-to-noise ratio.
fn snr_db(whole: &[i32], from: usize, part: &[i32]) -> f64 {
    let (mut signal, mut noise) = (0.0, 0.0);
    for (a, b) in whole[from..].iter().zip(part) {
        signal += f64::from(*a).powi(2);
        noise += f64::from(a - b).powi(2);
    }
    10.0 * (signal / noise.max(1e-9)).log10()
}

/// Counts the bytes read from it.
struct Counted(Cursor<Vec<u8>>, Arc<AtomicU64>);

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.0.read(buf)?;
        self.1.fetch_add(len as u64, Ordering::Relaxed);
        Ok(len)
    }
}

impl Seek for Counted {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

#[test]
fn stretches_join_without_a_seam() {
    for (magic, sizes, frame) in [(NARROW, &NARROW_BYTES, 160usize), (WIDE, &WIDE_BYTES, 320)] {
        let count = 2 * STRETCH + 700;
        let bytes = file(magic, sizes, count);
        let whole = Box::new(Cursor::new(bytes.clone()));
        let mut whole = open_audio_decoder_from(whole, DecoderOptions::default()).unwrap();
        let whole = rest(whole.as_mut());
        // karbon-audio reads the same frames, so the sizes are the same.
        assert_eq!(whole.len(), count * frame);
        let mut reader = AmrReader::open(Cursor::new(bytes)).expect("open");
        let guess = reader.estimated_total_frames().unwrap() as f64;
        assert!((guess / whole.len() as f64 - 1.0).abs() < 0.1, "{guess}");
        let ours = rest(&mut reader);
        assert_eq!(ours.len(), whole.len());
        assert_eq!(
            ours[..STRETCH * frame],
            whole[..STRETCH * frame],
            "the first stretch"
        );
        for joint in [STRETCH, 2 * STRETCH] {
            let from = joint * frame;
            let snr = snr_db(&whole, from, &ours[from..from + 50 * frame]);
            assert!(snr > 25.0, "{frame}: {snr:.1} dB after {joint}");
        }
    }
}

#[test]
fn a_seek_starts_where_asked_for() {
    let frame = 160;
    let count = STRETCH + 900;
    let bytes = file(NARROW, &NARROW_BYTES, count);
    let mut reader = AmrReader::open(Cursor::new(bytes)).expect("open");
    let whole = rest(&mut reader);
    // Forward past what was read, back, and into a frame.
    for at in [
        0,
        77,
        50 * frame,
        3_500 * frame + 12,
        700 * frame,
        2 * frame,
    ] {
        assert_eq!(reader.seek(at as u64).expect("seek"), at as u64);
        let part = rest(&mut reader);
        assert_eq!(part.len(), whole.len() - at, "{at}");
        let snr = snr_db(&whole, at, &part[..50 * frame]);
        assert!(snr > 25.0, "{at}: {snr:.1} dB");
    }
    for at in [count * frame, usize::MAX / 2] {
        let end = whole.len() as u64;
        assert_eq!(reader.seek(at as u64).expect("seek"), end);
        assert!(rest(&mut reader).is_empty());
    }
}

/// A long file on a remote destination is not downloaded to hear its start.
#[test]
fn only_the_audio_heard_is_read() {
    let bytes = file(WIDE, &WIDE_BYTES, 20 * STRETCH);
    let (len, read) = (bytes.len() as u64, Arc::new(AtomicU64::new(0)));
    let source = Counted(Cursor::new(bytes), Arc::clone(&read));
    let mut reader = AmrReader::open(source).expect("open");
    assert!(reader.next_block().unwrap().is_some());
    let read = read.load(Ordering::Relaxed);
    assert!(read < len / 10, "{read} of {len} bytes");
}

#[test]
fn a_cut_frame_ends_the_file_and_no_frame_is_refused() {
    let whole = file(NARROW, &NARROW_BYTES, 10);
    let mut reader = AmrReader::open(Cursor::new(whole[..whole.len() - 1].to_vec())).unwrap();
    assert_eq!(rest(&mut reader).len(), 9 * 160);
    for bytes in [
        &b""[..],
        b"#!AM",
        NARROW,
        WIDE,
        b"#!AMR\n\x04",
        b"#!AMR_MC1.0\n",
    ] {
        assert!(AmrReader::open(Cursor::new(bytes.to_vec())).is_err());
    }
}
