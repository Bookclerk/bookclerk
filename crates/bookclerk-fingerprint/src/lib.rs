//! Acoustic fingerprints of audiobook audio
//! (`docs/adr/audio-fingerprints.md`).
//!
//! A fingerprint is the [Chromaprint](https://acoustid.org/chromaprint)
//! of one audio stream: a 32-bit hash of the sound about every 124 ms.
//! Two encodings of one recording (another bitrate, another codec, a
//! per-buyer watermark) give hashes that differ in a few bits, while two
//! recordings give unrelated ones, so a fingerprint identifies a recording
//! where a digest of the file's bytes cannot.
//!
//! This crate reads decoded samples only. The host feeds a [`Recorder`]
//! the PCM that the confined media worker decoded, so no file parser runs
//! here; what comes out is a [`Print`]. A print is stored as
//! [`segment`]s of at most [`segment::MAX_HASHES`] hashes, each in
//! Chromaprint's own compressed encoding.

pub mod segment;
pub mod window;

use rusty_chromaprint::{Configuration, Fingerprinter};
use sha2::{Digest, Sha256};

/// Name of the algorithm and settings every print here is made with:
/// Chromaprint's default (`TEST2`) at 11,025 Hz mono. A print made with
/// other settings cannot be compared with these, so the name is stored
/// with each print.
pub const ALGORITHM: &str = "chromaprint-1";

/// Chromaprint's own number for [`ALGORITHM`], the first byte of every
/// encoded segment.
pub const ALGORITHM_ID: u8 = 1;

/// Microseconds of audio between one hash and the next: 1,365 samples at
/// 11,025 Hz.
pub const HASH_STEP_MICROS: u64 = 123_810;

/// Most hashes one print holds: what the segment encoding's 24-bit count
/// could state, about 577 hours of audio.
pub const MAX_PRINT_HASHES: usize = (1 << 24) - 1;

/// Why a [`Recorder`] could not be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RecorderError {
    /// The stream states a sample rate or channel count Chromaprint cannot
    /// resample from (zero, or more than it supports).
    #[error("cannot fingerprint {channels} channel(s) at {sample_rate} Hz")]
    Unsupported {
        /// The stream's sample rate in hertz.
        sample_rate: u32,
        /// The stream's channel count.
        channels: u8,
    },
}

/// The settings behind [`ALGORITHM`].
fn configuration() -> Configuration {
    Configuration::preset_test2()
}

/// Computes the fingerprint of one audio stream from its decoded samples.
pub struct Recorder {
    /// Chromaprint's pipeline: resampler, spectrum, chroma, classifiers.
    inner: Fingerprinter,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder")
            .field("hashes", &self.inner.fingerprint().len())
            .finish()
    }
}

impl Recorder {
    /// Starts a fingerprint of a stream of interleaved signed 16-bit
    /// samples.
    ///
    /// # Arguments
    ///
    /// * `sample_rate` - The stream's sample rate in hertz.
    /// * `channels` - Its channel count; samples are interleaved by frame.
    ///
    /// # Errors
    ///
    /// [`RecorderError::Unsupported`] for a rate or channel count
    /// Chromaprint cannot read.
    pub fn new(sample_rate: u32, channels: u8) -> Result<Self, RecorderError> {
        let unsupported = RecorderError::Unsupported {
            sample_rate,
            channels,
        };
        if sample_rate == 0 || channels == 0 {
            return Err(unsupported);
        }
        let mut inner = Fingerprinter::new(&configuration());
        inner
            .start(sample_rate, u32::from(channels))
            .map_err(|_| unsupported)?;
        Ok(Self { inner })
    }

    /// Adds the next samples, whole frames at a time.
    pub fn push(&mut self, samples: &[i16]) {
        self.inner.consume(samples);
    }

    /// Hashes computed so far.
    #[must_use]
    pub fn hashes(&self) -> usize {
        self.inner.fingerprint().len()
    }

    /// Ends the stream and returns its print: the hashes of everything
    /// pushed, cut to [`MAX_PRINT_HASHES`].
    #[must_use]
    pub fn finish(mut self) -> Print {
        self.inner.finish();
        let hashes = self.inner.fingerprint();
        Print {
            hashes: hashes
                .get(..hashes.len().min(MAX_PRINT_HASHES))
                .unwrap_or_default()
                .to_vec(),
        }
    }
}

/// The fingerprint of one audio stream: its hashes in time order, one
/// every [`HASH_STEP_MICROS`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Print {
    /// The hashes, first to last; at most [`MAX_PRINT_HASHES`].
    hashes: Vec<u32>,
}

impl Print {
    /// A print of `hashes`, cut to [`MAX_PRINT_HASHES`].
    #[must_use]
    pub fn from_hashes(mut hashes: Vec<u32>) -> Self {
        hashes.truncate(MAX_PRINT_HASHES);
        Self { hashes }
    }

    /// The hashes, in time order.
    #[must_use]
    pub fn hashes(&self) -> &[u32] {
        &self.hashes
    }

    /// The SHA-256 that names this print: of [`ALGORITHM_ID`] and then
    /// every hash, big-endian. Two files with the same decoded sound have
    /// the same digest whatever their container or tags; it is the key a
    /// copy's derived data (a transcript, a contributed print) hangs on.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        let mut sha = Sha256::new();
        sha.update([ALGORITHM_ID]);
        for hash in &self.hashes {
            sha.update(hash.to_be_bytes());
        }
        sha.finalize().into()
    }

    /// The print as encoded segments of at most [`segment::MAX_HASHES`]
    /// hashes, in order; none for an empty print.
    #[must_use]
    pub fn segments(&self) -> Vec<Vec<u8>> {
        self.hashes
            .chunks(segment::MAX_HASHES)
            .map(segment::encode)
            .collect()
    }

    /// Reads a print back from its encoded segments, in order.
    ///
    /// # Errors
    ///
    /// The [`segment::SegmentError`] of the first segment that does not
    /// decode, or [`segment::SegmentError::TooManyHashes`] when together
    /// they hold more than [`MAX_PRINT_HASHES`].
    pub fn from_segments<'a>(
        segments: impl IntoIterator<Item = &'a [u8]>,
    ) -> Result<Self, segment::SegmentError> {
        let mut hashes = Vec::new();
        for bytes in segments {
            let part = segment::decode(bytes)?;
            if hashes.len() + part.len() > MAX_PRINT_HASHES {
                return Err(segment::SegmentError::TooManyHashes);
            }
            hashes.extend(part);
        }
        Ok(Self { hashes })
    }
}

/// The share of bits two equally long runs of hashes differ in, 0 to 1:
/// about 0.03 to 0.10 for two encodings of the same sound, about 0.5 for
/// unrelated sound. `None` when the runs are empty or differ in length.
#[must_use]
pub fn bit_error_rate(a: &[u32], b: &[u32]) -> Option<f64> {
    if a.is_empty() || a.len() != b.len() {
        return None;
    }
    let differing: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from((x ^ y).count_ones()))
        .sum();
    let bits = u64::try_from(a.len()).ok()?.checked_mul(32)?;
    // Both counts are far below 2^53, so the division is exact enough.
    #[allow(clippy::cast_precision_loss)]
    Some(differing as f64 / bits as f64)
}

#[cfg(test)]
// Test code: a failed assertion is the test failing.
#[allow(clippy::unwrap_used, clippy::cast_possible_truncation)]
mod tests {
    use super::*;

    /// `seconds` of a tone that glides between pitches, so successive
    /// hashes differ.
    fn glide(rate: u32, channels: u8, seconds: u32, shift: f64) -> Vec<i16> {
        let frames = rate * seconds;
        let mut out = Vec::new();
        let mut phase = 0.0f64;
        for frame in 0..frames {
            let t = f64::from(frame) / f64::from(rate);
            let hz = 220.0 + shift + 180.0 * (t * 0.9).sin() + 90.0 * (t * 2.3).cos();
            phase += hz * std::f64::consts::TAU / f64::from(rate);
            let sample = (phase.sin() * 9000.0 + (phase * 3.0).sin() * 3000.0) as i16;
            for _ in 0..channels {
                out.push(sample);
            }
        }
        out
    }

    /// The print of `samples`.
    fn print_of(rate: u32, channels: u8, samples: &[i16]) -> Print {
        let mut recorder = Recorder::new(rate, channels).unwrap();
        for chunk in samples.chunks(4096 * usize::from(channels)) {
            recorder.push(chunk);
        }
        recorder.finish()
    }

    #[test]
    fn the_preset_is_the_algorithm_named() {
        assert_eq!(configuration().id(), ALGORITHM_ID);
        let step = f64::from(configuration().item_duration_in_seconds()) * 1e6;
        assert!((step - HASH_STEP_MICROS as f64).abs() < 1.0, "{step}");
    }

    #[test]
    fn a_stream_gives_about_eight_hashes_a_second() {
        let print = print_of(22_050, 1, &glide(22_050, 1, 30, 0.0));
        let hashes = print.hashes().len();
        assert!((215..=243).contains(&hashes), "{hashes}");
    }

    #[test]
    fn the_same_sound_at_another_rate_and_layout_stays_close() {
        let mono = print_of(22_050, 1, &glide(22_050, 1, 30, 0.0));
        let stereo = print_of(44_100, 2, &glide(44_100, 2, 30, 0.0));
        let other = print_of(22_050, 1, &glide(22_050, 1, 30, 140.0));
        let n = mono.hashes().len().min(stereo.hashes().len());
        let same = bit_error_rate(&mono.hashes()[..n], &stereo.hashes()[..n]).unwrap();
        let n = mono.hashes().len().min(other.hashes().len());
        let different = bit_error_rate(&mono.hashes()[..n], &other.hashes()[..n]).unwrap();
        assert!(same < 0.1, "{same}");
        assert!(different > same + 0.1, "{different} vs {same}");
        assert_ne!(mono.digest(), other.digest());
    }

    #[test]
    fn chunking_does_not_change_the_print() {
        let samples = glide(16_000, 2, 12, 0.0);
        let whole = print_of(16_000, 2, &samples);
        let mut recorder = Recorder::new(16_000, 2).unwrap();
        for chunk in samples.chunks(2 * 333) {
            recorder.push(chunk);
        }
        assert!(recorder.hashes() > 0);
        let pieces = recorder.finish();
        assert_eq!(whole, pieces);
        assert_eq!(whole.digest(), pieces.digest());
    }

    #[test]
    fn a_print_survives_its_segments() {
        let hashes: Vec<u32> = (0..5_000u32)
            .map(|i| i.wrapping_mul(2_654_435_761))
            .collect();
        let print = Print::from_hashes(hashes);
        let segments = print.segments();
        assert_eq!(segments.len(), 3);
        let back = Print::from_segments(segments.iter().map(Vec::as_slice)).unwrap();
        assert_eq!(back, print);
        assert!(Print::default().segments().is_empty());
        assert_eq!(Print::from_segments([]).unwrap(), Print::default());
    }

    #[test]
    fn a_bad_segment_fails_the_whole_print() {
        let good = segment::encode(&[1, 2, 3]);
        let err = Print::from_segments([good.as_slice(), &[9, 9][..]]).unwrap_err();
        assert_eq!(err, segment::SegmentError::Truncated);
    }

    #[test]
    fn a_print_is_cut_at_its_cap() {
        let print = Print::from_hashes(vec![7; MAX_PRINT_HASHES + 5]);
        assert_eq!(print.hashes().len(), MAX_PRINT_HASHES);
    }

    #[test]
    fn a_stream_with_no_rate_or_channels_is_refused() {
        assert!(matches!(
            Recorder::new(0, 2),
            Err(RecorderError::Unsupported { .. })
        ));
        let err = Recorder::new(44_100, 0).unwrap_err();
        assert!(err.to_string().contains("0 channel"), "{err}");
        assert!(format!("{:?}", Recorder::new(8_000, 1).unwrap()).contains("hashes"));
    }

    #[test]
    fn bit_error_rate_needs_equal_runs() {
        assert_eq!(bit_error_rate(&[], &[]), None);
        assert_eq!(bit_error_rate(&[1], &[1, 2]), None);
        assert_eq!(bit_error_rate(&[0, 0], &[0, u32::MAX]), Some(0.5));
    }
}
