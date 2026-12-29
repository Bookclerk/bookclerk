//! Audio samples to a Whisper encoder's input.
//!
//! Every Whisper model hears a window of 30 seconds as 3,000 frames of
//! log-mel features, and shorter audio as the same window with silence
//! after it. The steps are the ones of OpenAI's own program:
//!
//! 1. scale 16-bit samples to `-1.0..1.0`, with 200 samples mirrored
//!    before the window and after it;
//! 2. take a Hann-windowed power spectrum of 400 samples every 160;
//! 3. sum the spectrum into mel bands (Slaney scale, area-normalised
//!    triangles up to 8 kHz);
//! 4. take the base-10 logarithm, guarded by `1e-10`;
//! 5. raise everything to within 8 of the loudest value, then map `v` to
//!    `(v + 4) / 4`.
//!
//! A spectrum of 400 samples is not a power of two, so the transform here
//! halves the problem while its size is even and sums directly below that
//! (sixteen sums over 25 samples each).

use crate::features::{hz_to_mel, mel_to_hz, SAMPLE_RATE_HZ};

/// Frames of features in one window.
pub const WINDOW_FRAMES: usize = 3000;

/// Samples the spectrum of one frame covers.
const FFT_SAMPLES: usize = 400;

/// Samples between the starts of two frames.
const HOP_SAMPLES: usize = 160;

/// Samples in one window: 30 seconds.
pub const WINDOW_SAMPLES: usize = WINDOW_FRAMES * HOP_SAMPLES;

/// Guard under a band's power before the logarithm.
const LOG_GUARD: f32 = 1e-10;

/// How far below the loudest value a value may stay.
const RANGE: f32 = 8.0;

/// A complex number as `(real, imaginary)`.
type Complex = (f32, f32);

/// The product of two complex numbers.
fn times(a: Complex, b: Complex) -> Complex {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// A count as a float; every count here is far below `2^32`.
fn float(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The discrete Fourier transform of every `stride`-th of `count` numbers.
///
/// # Arguments
///
/// * `input` - The numbers; `input[i * stride]` for `i` below `count` are
///   read.
/// * `stride` - Step between the numbers read.
/// * `out` - Takes the `count` results.
/// * `turns` - `turns[m]` is `e^(-2πi m / n)` for the whole transform's
///   size `n`, which `count * stride` equals.
fn transform(input: &[f32], stride: usize, out: &mut [Complex], turns: &[Complex]) {
    let count = out.len();
    if count == 0 {
        return;
    }
    if !count.is_multiple_of(2) {
        for (k, slot) in out.iter_mut().enumerate() {
            let mut sum = (0f32, 0f32);
            for (j, value) in input.iter().step_by(stride).take(count).enumerate() {
                let turn = turns
                    .get((j * k % count) * stride)
                    .copied()
                    .unwrap_or((1.0, 0.0));
                sum.0 += value * turn.0;
                sum.1 += value * turn.1;
            }
            *slot = sum;
        }
        return;
    }
    let half = count / 2;
    let (even, odd) = out.split_at_mut(half);
    transform(input, stride * 2, even, turns);
    transform(
        input.get(stride..).unwrap_or_default(),
        stride * 2,
        odd,
        turns,
    );
    for (k, (a, b)) in even.iter_mut().zip(odd.iter_mut()).enumerate() {
        let turned = times(*b, turns.get(k * stride).copied().unwrap_or((1.0, 0.0)));
        let sum = (a.0 + turned.0, a.1 + turned.1);
        *b = (a.0 - turned.0, a.1 - turned.1);
        *a = sum;
    }
}

/// Turns samples into a Whisper encoder's input. Built once per loaded
/// model.
#[derive(Debug, Clone)]
pub struct WhisperMel {
    /// Per mel band: the first spectrum bin it reads and its weights from
    /// there on.
    bands: Vec<(usize, Vec<f32>)>,
    /// The periodic Hann window.
    window: Vec<f32>,
    /// `e^(-2πi m / 400)` for every `m` below 400.
    turns: Vec<Complex>,
}

impl WhisperMel {
    /// Prepares the window, the mel bands and the transform.
    ///
    /// # Arguments
    ///
    /// * `mel_bins` - Mel bands the model takes (80 or 128).
    #[must_use]
    pub fn new(mel_bins: usize) -> Self {
        let mel_bins = mel_bins.max(1);
        let nyquist = f64::from(SAMPLE_RATE_HZ) / 2.0;
        let top = hz_to_mel(nyquist);
        let edges: Vec<f64> = (0..mel_bins + 2)
            .map(|index| mel_to_hz(top * float(index) / float(mel_bins + 1)))
            .collect();
        let bin_hz = f64::from(SAMPLE_RATE_HZ) / float(FFT_SAMPLES);
        let bands = edges
            .windows(3)
            .map(|edge| {
                let (low, mid, high) = (edge[0], edge[1], edge[2]);
                let area = 2.0 / (high - low);
                let weights: Vec<f32> = (0..=FFT_SAMPLES / 2)
                    .map(|bin| {
                        let hz = float(bin) * bin_hz;
                        let rising = (hz - low) / (mid - low);
                        let falling = (high - hz) / (high - mid);
                        // Narrowing to the precision the encoder takes.
                        #[allow(clippy::cast_possible_truncation)]
                        let weight = (rising.min(falling).max(0.0) * area) as f32;
                        weight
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
        // Sines and cosines are narrowed to the precision of the samples.
        #[allow(clippy::cast_possible_truncation)]
        let narrow = |value: f64| value as f32;
        let window = (0..FFT_SAMPLES)
            .map(|index| {
                let angle = std::f64::consts::TAU * float(index) / float(FFT_SAMPLES);
                narrow(0.5 - 0.5 * angle.cos())
            })
            .collect();
        let turns = (0..FFT_SAMPLES)
            .map(|index| {
                let angle = -std::f64::consts::TAU * float(index) / float(FFT_SAMPLES);
                (narrow(angle.cos()), narrow(angle.sin()))
            })
            .collect();
        Self {
            bands,
            window,
            turns,
        }
    }

    /// Mel bands per frame.
    #[must_use]
    pub fn mel_bins(&self) -> usize {
        self.bands.len()
    }

    /// The features of one window of audio.
    ///
    /// # Arguments
    ///
    /// * `samples` - One channel of 16-bit audio at 16 kHz. What is past
    ///   30 seconds is not heard.
    ///
    /// # Returns
    ///
    /// `mel_bins * 3000` numbers, band by band: the layout
    /// `[mel_bins, 3000]` the encoder takes.
    #[must_use]
    pub fn extract(&self, samples: &[i16]) -> Vec<f32> {
        let half = FFT_SAMPLES / 2;
        let heard = samples.len().min(WINDOW_SAMPLES);
        let mut padded = vec![0f32; WINDOW_SAMPLES + FFT_SAMPLES];
        for (slot, sample) in padded.iter_mut().skip(half).zip(samples) {
            *slot = f32::from(*sample) / 32768.0;
        }
        // Mirrored at both ends, as the window is in training. After
        // audio shorter than the window the mirror is of silence.
        for index in 0..half {
            padded[half - 1 - index] = padded[half + 1 + index];
            if heard == WINDOW_SAMPLES {
                padded[half + WINDOW_SAMPLES + index] = padded[half + WINDOW_SAMPLES - 2 - index];
            }
        }

        let bins = self.bands.len();
        let mut values = vec![0f32; bins * WINDOW_FRAMES];
        let mut windowed = vec![0f32; FFT_SAMPLES];
        let mut spectrum = vec![(0f32, 0f32); FFT_SAMPLES];
        let mut power = vec![0f32; half + 1];
        // Frames wholly inside the silence after the audio are all alike.
        let silent_from = (heard + FFT_SAMPLES)
            .div_ceil(HOP_SAMPLES)
            .min(WINDOW_FRAMES);
        for frame in 0..silent_from {
            let start = frame * HOP_SAMPLES;
            let piece = padded.get(start..start + FFT_SAMPLES).unwrap_or_default();
            for ((slot, sample), weight) in windowed.iter_mut().zip(piece).zip(&self.window) {
                *slot = sample * weight;
            }
            transform(&windowed, 1, &mut spectrum, &self.turns);
            for (slot, (re, im)) in power.iter_mut().zip(&spectrum) {
                *slot = re * re + im * im;
            }
            for (band, (first, weights)) in self.bands.iter().enumerate() {
                let energy: f32 = power
                    .iter()
                    .skip(*first)
                    .zip(weights)
                    .map(|(power, weight)| power * weight)
                    .sum();
                values[band * WINDOW_FRAMES + frame] = energy.max(LOG_GUARD).log10();
            }
        }
        let silence = LOG_GUARD.log10();
        for band in values.as_chunks_mut::<WINDOW_FRAMES>().0 {
            for slot in band.iter_mut().skip(silent_from) {
                *slot = silence;
            }
        }
        let floor = values.iter().copied().fold(f32::MIN, f32::max) - RANGE;
        for value in &mut values {
            *value = (value.max(floor) + 4.0) / 4.0;
        }
        values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The transform by its definition, in double precision.
    fn direct(input: &[f32]) -> Vec<(f64, f64)> {
        let n = input.len();
        (0..n)
            .map(|k| {
                let mut sum = (0f64, 0f64);
                for (j, value) in input.iter().enumerate() {
                    let angle = -std::f64::consts::TAU * float(j * k % n) / float(n);
                    sum.0 += f64::from(*value) * angle.cos();
                    sum.1 += f64::from(*value) * angle.sin();
                }
                sum
            })
            .collect()
    }

    /// A tone of `hz` at half of full scale.
    fn tone(hz: f64, samples: usize) -> Vec<i16> {
        (0..samples)
            .map(|index| {
                let angle = std::f64::consts::TAU * hz * float(index) / 16_000.0;
                // Within the range of 16-bit samples.
                #[allow(clippy::cast_possible_truncation)]
                let sample = (angle.sin() * 16_384.0) as i16;
                sample
            })
            .collect()
    }

    #[test]
    fn the_transform_is_the_fourier_sum_for_even_and_odd_sizes() {
        for n in [1usize, 2, 12, 25, 50, 400] {
            let input: Vec<f32> = (0..n)
                .map(|i| ((i * 37 % 23) as f32 - 11.0) / 7.0)
                .collect();
            let turns: Vec<Complex> = (0..n)
                .map(|m| {
                    let angle = -std::f64::consts::TAU * float(m) / float(n);
                    // Within -1..=1.
                    #[allow(clippy::cast_possible_truncation)]
                    let turn = (angle.cos() as f32, angle.sin() as f32);
                    turn
                })
                .collect();
            let mut out = vec![(0f32, 0f32); n];
            transform(&input, 1, &mut out, &turns);
            for (found, expected) in out.iter().zip(direct(&input)) {
                assert!((f64::from(found.0) - expected.0).abs() < 2e-3, "size {n}");
                assert!((f64::from(found.1) - expected.1).abs() < 2e-3, "size {n}");
            }
        }
        transform(&[], 1, &mut [], &[]);
    }

    #[test]
    fn a_tone_lights_the_band_of_its_pitch() {
        let mel = WhisperMel::new(128);
        assert_eq!(mel.mel_bins(), 128);
        let values = mel.extract(&tone(1000.0, 32_000));
        assert_eq!(values.len(), 128 * WINDOW_FRAMES);
        // The band whose triangle peaks nearest 1 kHz, by the scale alone.
        let top = hz_to_mel(8000.0);
        let band = (0..128usize)
            .min_by(|a, b| {
                let peak = |band: usize| mel_to_hz(top * float(band + 1) / 129.0);
                (peak(*a) - 1000.0)
                    .abs()
                    .total_cmp(&(peak(*b) - 1000.0).abs())
            })
            .expect("a band");
        let frame = 50;
        let at = |band: usize| values[band * WINDOW_FRAMES + frame];
        let loudest = (0..128)
            .max_by(|a, b| at(*a).total_cmp(&at(*b)))
            .expect("a band");
        assert!(loudest.abs_diff(band) <= 1, "{loudest} is not near {band}");
        // The loudest value maps to at most (0 + 4) / 4 for a half-scale
        // tone, and nothing is more than 8 / 4 below the loudest.
        let max = values.iter().copied().fold(f32::MIN, f32::max);
        let min = values.iter().copied().fold(f32::MAX, f32::min);
        assert!(max <= 2.0 && max > 0.5, "{max}");
        assert!((max - min - 2.0).abs() < 1e-4, "{min} to {max}");
        // After the two seconds of sound every frame is the floor.
        assert!((at(band) - max).abs() < 0.2);
        assert!((values[band * WINDOW_FRAMES + 2999] - min).abs() < 1e-6);
    }

    #[test]
    fn silence_is_flat_and_a_full_window_is_heard_to_its_end() {
        let mel = WhisperMel::new(80);
        let silent = mel.extract(&[]);
        assert_eq!(silent.len(), 80 * WINDOW_FRAMES);
        assert!(silent.iter().all(|v| (*v - silent[0]).abs() < 1e-6));
        // (log10(1e-10) + 4) / 4
        assert!((silent[0] + 1.5).abs() < 1e-5);

        // A full window: the last frame hears the mirrored end, so the
        // tone's band is as loud there as in the frames before it.
        let whole = mel.extract(&tone(440.0, WINDOW_SAMPLES + 5));
        let at = |band: usize, frame: usize| whole[band * WINDOW_FRAMES + frame];
        let band = (0..80)
            .max_by(|a, b| at(*a, 2990).total_cmp(&at(*b, 2990)))
            .expect("a band");
        assert!((at(band, 2999) - at(band, 2990)).abs() < 0.1);
    }
}
