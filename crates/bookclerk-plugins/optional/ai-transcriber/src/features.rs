//! Audio samples to the encoder's input: log-mel features.
//!
//! The steps are the ones NVIDIA NeMo's feature extractor applies when a
//! Parakeet model is trained, so the encoder sees what it learned from:
//!
//! 1. scale 16-bit samples to `-1.0..1.0` and apply pre-emphasis;
//! 2. take a Hann-windowed power spectrum every `hop_samples`, with the
//!    audio padded by half an FFT on both sides;
//! 3. sum the spectrum into mel bands (Slaney scale, area-normalised
//!    triangles);
//! 4. take the logarithm, guarded by `2^-24`;
//! 5. shift and scale each band to mean 0 and deviation 1 over the audio.
//!
//! Everything is arithmetic on slices: no file and no model is read here.

use bookclerk_model_pack::FeatureSpec;

/// Sample rate of speech audio, fixed by the speech-to-text task.
pub const SAMPLE_RATE_HZ: u32 = bookclerk_plugin_sdk::AI_SPEECH_SAMPLE_RATE_HZ;

/// Added to a band's power before the logarithm (NeMo's guard), `2^-24`.
const LOG_GUARD: f64 = 1.0 / 16_777_216.0;

/// Added to a band's deviation before dividing by it (NeMo's constant).
const DEVIATION_GUARD: f64 = 1e-5;

/// Hertz per mel below the scale's knee (Slaney).
const HZ_PER_MEL: f64 = 200.0 / 3.0;

/// Frequency where the Slaney scale turns logarithmic.
const KNEE_HZ: f64 = 1000.0;

/// Natural logarithm of the factor one mel stands for above the knee:
/// `ln(6.4) / 27`.
const LOG_STEP: f64 = 0.068_751_777_420_949_12;

/// Mel value of a frequency on the Slaney scale.
pub(crate) fn hz_to_mel(hz: f64) -> f64 {
    if hz < KNEE_HZ {
        hz / HZ_PER_MEL
    } else {
        KNEE_HZ / HZ_PER_MEL + (hz / KNEE_HZ).ln() / LOG_STEP
    }
}

/// Frequency of a mel value on the Slaney scale.
pub(crate) fn mel_to_hz(mel: f64) -> f64 {
    let knee = KNEE_HZ / HZ_PER_MEL;
    if mel < knee {
        mel * HZ_PER_MEL
    } else {
        KNEE_HZ * ((mel - knee) * LOG_STEP).exp()
    }
}

/// A count as a float. Counts here are sample and band indexes, far inside
/// the integers an `f64` holds exactly.
fn float(count: usize) -> f64 {
    // Lossless for every index this module uses (below 2^32).
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The features of one piece of audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Features {
    /// Mel bands per frame.
    pub mel_bins: usize,
    /// Frames.
    pub frames: usize,
    /// The numbers, band by band: `values[band * frames + frame]`, the
    /// layout `[mel_bins, frames]` the encoder takes.
    pub values: Vec<f32>,
}

/// Turns samples into features for one model. Built once per loaded model.
#[derive(Debug, Clone)]
pub struct FeatureExtractor {
    /// FFT size in samples; a power of two.
    fft: usize,
    /// Samples between frames.
    hop: usize,
    /// Pre-emphasis coefficient.
    preemphasis: f64,
    /// The Hann window, centred in an FFT-sized buffer of zeros.
    window: Vec<f64>,
    /// Per mel band: the first spectrum bin it reads and its weights from
    /// there on.
    bands: Vec<(usize, Vec<f64>)>,
    /// Cosines and sines of the FFT's twiddle angles, `fft / 2` of each.
    twiddles: Vec<(f64, f64)>,
}

impl FeatureExtractor {
    /// Prepares the window, the mel bands and the FFT for a model.
    ///
    /// # Arguments
    ///
    /// * `spec` - The feature part of a checked model description.
    #[must_use]
    pub fn new(spec: &FeatureSpec) -> Self {
        let size = |value: u32| usize::try_from(value).unwrap_or(usize::MAX);
        let fft = size(spec.fft_samples).max(2);
        let window_samples = size(spec.window_samples).clamp(1, fft);
        let hop = size(spec.hop_samples).max(1);
        let mel_bins = size(spec.mel_bins).max(1);

        // A symmetric Hann window (NeMo passes `periodic=False`).
        let offset = (fft - window_samples) / 2;
        let mut window = vec![0.0; fft];
        let span = float(window_samples.saturating_sub(1)).max(1.0);
        for (index, slot) in window
            .iter_mut()
            .skip(offset)
            .take(window_samples)
            .enumerate()
        {
            *slot = 0.5 - 0.5 * (std::f64::consts::TAU * float(index) / span).cos();
        }

        let bins = fft / 2 + 1;
        let nyquist = f64::from(SAMPLE_RATE_HZ) / 2.0;
        let top = hz_to_mel(nyquist);
        let edges: Vec<f64> = (0..mel_bins + 2)
            .map(|index| mel_to_hz(top * float(index) / float(mel_bins + 1)))
            .collect();
        let bin_hz = f64::from(SAMPLE_RATE_HZ) / float(fft);
        let bands = edges
            .windows(3)
            .map(|edge| {
                let (low, mid, high) = (edge[0], edge[1], edge[2]);
                let area = 2.0 / (high - low);
                let weights: Vec<f64> = (0..bins)
                    .map(|bin| {
                        let hz = float(bin) * bin_hz;
                        let rising = (hz - low) / (mid - low);
                        let falling = (high - hz) / (high - mid);
                        rising.min(falling).max(0.0) * area
                    })
                    .collect();
                let first = weights.iter().position(|w| *w > 0.0).unwrap_or(0);
                let last = weights.iter().rposition(|w| *w > 0.0).unwrap_or(0);
                let kept = weights
                    .get(first..=last.max(first))
                    .unwrap_or_default()
                    .to_vec();
                (first, kept)
            })
            .collect();

        let twiddles = (0..fft / 2)
            .map(|index| {
                let angle = -std::f64::consts::TAU * float(index) / float(fft);
                (angle.cos(), angle.sin())
            })
            .collect();

        Self {
            fft,
            hop,
            preemphasis: f64::from(spec.preemphasis_milli) / 1000.0,
            window,
            bands,
            twiddles,
        }
    }

    /// Frames [`FeatureExtractor::extract`] gives for a number of samples:
    /// one per whole hop, as NeMo counts them.
    #[must_use]
    pub fn frames_for(&self, samples: usize) -> usize {
        samples / self.hop
    }

    /// The features of one piece of audio.
    ///
    /// # Arguments
    ///
    /// * `samples` - One channel of 16-bit audio at [`SAMPLE_RATE_HZ`].
    ///
    /// # Returns
    ///
    /// One frame per whole hop of audio; no frames for audio shorter than
    /// one hop.
    #[must_use]
    pub fn extract(&self, samples: &[i16]) -> Features {
        let mel_bins = self.bands.len();
        let frames = self.frames_for(samples.len());
        let mut values = vec![0f32; mel_bins.saturating_mul(frames)];
        if frames == 0 {
            return Features {
                mel_bins,
                frames,
                values,
            };
        }

        // Pre-emphasis, then half an FFT of silence on both sides so frame
        // `n` is centred on sample `n * hop`.
        let pad = self.fft / 2;
        let mut padded = vec![0.0f64; samples.len() + 2 * pad];
        let mut before = 0.0f64;
        for (slot, sample) in padded.iter_mut().skip(pad).zip(samples) {
            let now = f64::from(*sample) / 32768.0;
            *slot = now - self.preemphasis * before;
            before = now;
        }
        // The first sample has nothing before it and is kept as it is.

        let mut real = vec![0.0f64; self.fft];
        let mut imaginary = vec![0.0f64; self.fft];
        let mut power = vec![0.0f64; self.fft / 2 + 1];
        let mut logs = vec![0.0f64; mel_bins.saturating_mul(frames)];
        for frame in 0..frames {
            let start = frame * self.hop;
            let piece = padded.get(start..start + self.fft).unwrap_or_default();
            for ((slot, sample), weight) in real.iter_mut().zip(piece).zip(&self.window) {
                *slot = sample * weight;
            }
            imaginary.fill(0.0);
            self.transform(&mut real, &mut imaginary);
            for (slot, (re, im)) in power.iter_mut().zip(real.iter().zip(&imaginary)) {
                *slot = re * re + im * im;
            }
            for (band, (first, weights)) in self.bands.iter().enumerate() {
                let energy: f64 = power
                    .iter()
                    .skip(*first)
                    .zip(weights)
                    .map(|(power, weight)| power * weight)
                    .sum();
                if let Some(slot) = logs.get_mut(band * frames + frame) {
                    *slot = (energy + LOG_GUARD).ln();
                }
            }
        }

        // Each band to mean 0 and deviation 1 over this audio.
        for (band, out) in logs
            .chunks_exact(frames)
            .zip(values.chunks_exact_mut(frames))
        {
            let count = float(frames);
            let mean = band.iter().sum::<f64>() / count;
            let (shift, scale) = if frames > 1 {
                let spread = band.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1.0);
                (mean, spread.sqrt() + DEVIATION_GUARD)
            } else {
                // One frame has no deviation; NeMo leaves it as it is.
                (0.0, 1.0)
            };
            for (slot, value) in out.iter_mut().zip(band) {
                // Narrowing to the precision the encoder takes.
                #[allow(clippy::cast_possible_truncation)]
                let narrowed = ((value - shift) / scale) as f32;
                *slot = narrowed;
            }
        }
        Features {
            mel_bins,
            frames,
            values,
        }
    }

    /// An in-place FFT of `fft` complex numbers (radix 2).
    fn transform(&self, real: &mut [f64], imaginary: &mut [f64]) {
        let n = self.fft;
        // Bit-reversal permutation.
        let mut j = 0usize;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                real.swap(i, j);
                imaginary.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let (cos, sin) = self.twiddles.get(k * step).copied().unwrap_or((1.0, 0.0));
                    let (a, b) = (start + k, start + k + half);
                    let (Some(&br), Some(&bi)) = (real.get(b), imaginary.get(b)) else {
                        continue;
                    };
                    let (tr, ti) = (br * cos - bi * sin, br * sin + bi * cos);
                    let (Some(&ar), Some(&ai)) = (real.get(a), imaginary.get(a)) else {
                        continue;
                    };
                    if let (Some(r), Some(i)) = (real.get_mut(b), imaginary.get_mut(b)) {
                        *r = ar - tr;
                        *i = ai - ti;
                    }
                    if let (Some(r), Some(i)) = (real.get_mut(a), imaginary.get_mut(a)) {
                        *r = ar + tr;
                        *i = ai + ti;
                    }
                }
            }
            len *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parakeet's feature settings.
    fn spec() -> FeatureSpec {
        FeatureSpec {
            mel_bins: 128,
            fft_samples: 512,
            window_samples: 400,
            hop_samples: 160,
            preemphasis_milli: 970,
        }
    }

    /// A sine at `hz`, `samples` long, at half of full scale.
    fn sine(hz: f64, samples: usize) -> Vec<i16> {
        (0..samples)
            .map(|index| {
                let angle = std::f64::consts::TAU * hz * float(index) / f64::from(SAMPLE_RATE_HZ);
                // Within the 16-bit range by construction.
                #[allow(clippy::cast_possible_truncation)]
                let sample = (angle.sin() * 16_000.0) as i16;
                sample
            })
            .collect()
    }

    #[test]
    fn the_transform_matches_the_definition() {
        let extractor = FeatureExtractor::new(&FeatureSpec {
            fft_samples: 8,
            window_samples: 8,
            hop_samples: 4,
            mel_bins: 2,
            preemphasis_milli: 0,
        });
        let input = [1.0, -2.0, 3.5, 0.25, -1.0, 4.0, 0.0, 2.0];
        let mut real = input.to_vec();
        let mut imaginary = vec![0.0; 8];
        extractor.transform(&mut real, &mut imaginary);
        for bin in 0..8 {
            let (mut re, mut im) = (0.0, 0.0);
            for (n, x) in input.iter().enumerate() {
                let angle = -std::f64::consts::TAU * float(bin * n) / 8.0;
                re += x * angle.cos();
                im += x * angle.sin();
            }
            assert!((real[bin] - re).abs() < 1e-9, "real part of bin {bin}");
            assert!(
                (imaginary[bin] - im).abs() < 1e-9,
                "imaginary part of bin {bin}"
            );
        }
    }

    #[test]
    fn one_frame_per_whole_hop() {
        let extractor = FeatureExtractor::new(&spec());
        assert_eq!(extractor.extract(&[]).frames, 0);
        assert_eq!(extractor.extract(&[0; 159]).frames, 0);
        let one = extractor.extract(&[0; 160]);
        assert_eq!((one.mel_bins, one.frames, one.values.len()), (128, 1, 128));
        let second = extractor.extract(&vec![0; 16_000]);
        assert_eq!((second.frames, second.values.len()), (100, 12_800));
    }

    #[test]
    fn every_band_has_mean_zero_and_deviation_one() {
        let extractor = FeatureExtractor::new(&spec());
        let mut samples = sine(440.0, 8_000);
        samples.extend(sine(2_000.0, 8_000));
        let features = extractor.extract(&samples);
        for band in features.values.chunks_exact(features.frames) {
            let count = float(band.len());
            let mean = band.iter().map(|v| f64::from(*v)).sum::<f64>() / count;
            let spread = band
                .iter()
                .map(|v| (f64::from(*v) - mean).powi(2))
                .sum::<f64>()
                / (count - 1.0);
            assert!(mean.abs() < 1e-3, "mean {mean}");
            assert!(
                (spread.sqrt() - 1.0).abs() < 1e-2,
                "deviation {}",
                spread.sqrt()
            );
        }
    }

    #[test]
    fn a_tone_lights_the_band_around_its_frequency() {
        let extractor = FeatureExtractor::new(&spec());
        // Silence, then a 1 kHz tone: the band that holds 1 kHz rises the
        // most between the two halves.
        let mut samples = vec![0i16; 8_000];
        samples.extend(sine(1_000.0, 8_000));
        let features = extractor.extract(&samples);
        let rise = |band: &[f32]| {
            let (quiet, loud) = band.split_at(band.len() / 2);
            let mean = |part: &[f32]| part.iter().sum::<f32>() / part.len() as f32;
            mean(loud) - mean(quiet)
        };
        let nyquist = f64::from(SAMPLE_RATE_HZ) / 2.0;
        let expected = (hz_to_mel(1_000.0) / hz_to_mel(nyquist) * 129.0).round() - 1.0;
        let loudest = extractor
            .bands
            .iter()
            .enumerate()
            .map(|(band, (first, weights))| {
                // Energy of a pure 1 kHz line in this band: its weight at bin 32.
                let weight = 32usize
                    .checked_sub(*first)
                    .and_then(|at| weights.get(at))
                    .copied()
                    .unwrap_or(0.0);
                (band, weight)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(band, _)| band)
            .expect("bands");
        assert!((float(loudest) - expected).abs() <= 1.0, "band {loudest}");
        let rises: Vec<f32> = features
            .values
            .chunks_exact(features.frames)
            .map(rise)
            .collect();
        assert!(rises[loudest] > 1.0, "rise {}", rises[loudest]);
    }

    #[test]
    fn the_mel_scale_round_trips_and_bands_have_unit_area() {
        for hz in [0.0, 250.0, 999.0, 1000.0, 4000.0, 8000.0] {
            assert!((mel_to_hz(hz_to_mel(hz)) - hz).abs() < 1e-6);
        }
        let extractor = FeatureExtractor::new(&spec());
        assert_eq!(extractor.bands.len(), 128);
        let bin_hz = f64::from(SAMPLE_RATE_HZ) / 512.0;
        for (first, weights) in &extractor.bands {
            assert!(first + weights.len() <= 257);
            // A triangle of height 2 / width has area 1; sampled at the
            // FFT's bins the sum times the bin width is close to it for
            // bands wider than a few bins.
            if weights.len() > 8 {
                let area: f64 = weights.iter().sum::<f64>() * bin_hz;
                assert!((area - 1.0).abs() < 0.05, "area {area}");
            }
        }
    }
}
