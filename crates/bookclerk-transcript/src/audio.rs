//! Decoded audio made ready for a speech model: one channel, 16,000
//! samples a second.
//!
//! The media worker hands out a file's samples at the rate and channel
//! count the file was encoded with. A [`Resampler`] folds the channels to
//! one by averaging them and changes the rate with a windowed-sinc filter
//! that removes what the lower rate cannot carry, so speech above 8 kHz
//! does not fold back into the band the model listens to. Audio that is
//! already 16 kHz mono passes through unchanged.

use std::collections::VecDeque;

use crate::SPEECH_RATE;

/// Zero crossings of the sinc on each side of an output sample. Eight give
/// a stop band about 60 dB down, well under the 8-bit model's own noise.
const ZERO_CROSSINGS: f64 = 8.0;

/// Share of the narrower band the filter passes: the rest is the slope
/// between pass band and stop band.
const PASS_SHARE: f64 = 0.94;

/// Most filter weights kept between output samples. A rate that shares a
/// large factor with 16,000 (every common one) needs a few thousand; a
/// rate that shares none would need millions, and has its weights worked
/// out again for each sample instead.
const MAX_KEPT_WEIGHTS: usize = 1 << 20;

/// Why a [`Resampler`] could not be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AudioError {
    /// The sample rate is zero or more than [`MAX_INPUT_RATE`].
    #[error("a sample rate of {0} Hz cannot be resampled")]
    Rate(u32),
    /// There are no channels or more than [`MAX_INPUT_CHANNELS`].
    #[error("audio with {0} channels cannot be folded to one")]
    Channels(u8),
}

/// Highest input sample rate taken, in Hz.
pub const MAX_INPUT_RATE: u32 = 384_000;

/// Most interleaved input channels taken.
pub const MAX_INPUT_CHANNELS: u8 = 8;

/// Greatest common divisor of two rates.
fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `sin(pi x) / (pi x)`, and 1 at 0.
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let scaled = std::f64::consts::PI * x;
        scaled.sin() / scaled
    }
}

/// Rounds to the nearest 16-bit sample, clamping what does not fit.
fn to_sample(value: f64) -> i16 {
    let clamped = value
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX));
    // In range after the clamp, and whole after the round.
    #[allow(clippy::cast_possible_truncation)]
    let sample = clamped as i16;
    sample
}

/// Turns interleaved samples at any rate into 16 kHz mono, a piece at a
/// time.
#[derive(Debug)]
pub struct Resampler {
    /// Interleaved channels in the input.
    channels: usize,
    /// Input samples per second divided by the rates' common divisor: the
    /// input advances this many samples every [`Self::out_step`] outputs.
    in_step: u64,
    /// Output samples per second divided by the rates' common divisor; the
    /// number of distinct positions an output sample takes between two
    /// input samples.
    out_step: u64,
    /// Input samples the filter reaches on each side of an output sample.
    reach: usize,
    /// Width of the filter's pass band as a share of the input's.
    cutoff: f64,
    /// Filter weights by position between input samples, filled when first
    /// used; empty when there would be more than [`MAX_KEPT_WEIGHTS`].
    kept: Vec<Option<Box<[f64]>>>,
    /// Folded input not yet behind every output that needs it.
    window: VecDeque<f64>,
    /// Index in the whole input of `window[0]`; negative while the window
    /// still holds the silence put ahead of the first sample.
    window_start: i64,
    /// Folded input samples taken so far.
    taken: u64,
    /// Output samples given so far.
    given: u64,
    /// A sample frame cut by the end of a piece, kept for the next.
    partial: Vec<i16>,
}

impl Resampler {
    /// Starts a resampler for input of `rate` samples a second per channel
    /// in `channels` interleaved channels.
    ///
    /// # Errors
    ///
    /// [`AudioError`] for a rate or channel count outside what is taken.
    pub fn new(rate: u32, channels: u8) -> Result<Self, AudioError> {
        if rate == 0 || rate > MAX_INPUT_RATE {
            return Err(AudioError::Rate(rate));
        }
        if channels == 0 || channels > MAX_INPUT_CHANNELS {
            return Err(AudioError::Channels(channels));
        }
        let common = gcd(rate, SPEECH_RATE);
        let (in_step, out_step) = (rate / common, SPEECH_RATE / common);
        let cutoff = (f64::from(SPEECH_RATE) / f64::from(rate)).min(1.0) * PASS_SHARE;
        let reach_exact = (ZERO_CROSSINGS / cutoff).ceil();
        // At most 8 / (16000 / 384000 * 0.94), about 205.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let reach = reach_exact as usize;
        let positions = usize::try_from(out_step).unwrap_or(usize::MAX);
        let kept = if positions.saturating_mul(reach * 2) <= MAX_KEPT_WEIGHTS {
            vec![None; positions]
        } else {
            Vec::new()
        };
        let reach_back = i64::try_from(reach).unwrap_or(i64::MAX);
        Ok(Self {
            channels: usize::from(channels),
            in_step: u64::from(in_step),
            out_step: u64::from(out_step),
            reach,
            cutoff,
            kept,
            // Silence ahead of the first sample, so the first outputs have
            // a full filter.
            window: std::iter::repeat_n(0.0, reach).collect(),
            window_start: -reach_back,
            taken: 0,
            given: 0,
            partial: Vec::new(),
        })
    }

    /// Whether the input is already what a speech model takes.
    fn passes_through(&self) -> bool {
        self.in_step == self.out_step && self.channels == 1
    }

    /// The filter weights for an output that sits `position` of
    /// [`Self::out_step`] of the way from one input sample to the next:
    /// one weight for each of the `2 * reach` input samples around it.
    fn weights(&self, position: u64) -> Box<[f64]> {
        // Both are below 2^53, so the division is exact enough.
        #[allow(clippy::cast_precision_loss)]
        let fraction = position as f64 / self.out_step as f64;
        #[allow(clippy::cast_precision_loss)]
        let reach = self.reach as f64;
        let mut weights: Vec<f64> = (0..self.reach * 2)
            .map(|tap| {
                // Distance from the output to this input sample, in input
                // samples: the first tap is `reach - 1` samples before the
                // input sample at or before the output.
                #[allow(clippy::cast_precision_loss)]
                let distance = tap as f64 - (reach - 1.0) - fraction;
                let window = 0.5 + 0.5 * (std::f64::consts::PI * distance / reach).cos();
                if distance.abs() >= reach {
                    0.0
                } else {
                    sinc(self.cutoff * distance) * window
                }
            })
            .collect();
        // A steady input must give the same steady output.
        let sum: f64 = weights.iter().sum();
        if sum.abs() > f64::EPSILON {
            for weight in &mut weights {
                *weight /= sum;
            }
        }
        weights.into_boxed_slice()
    }

    /// Gives every output sample whose filter is covered by the input
    /// taken so far (or, with `flush`, by silence after it).
    fn drain(&mut self, flush: bool, out: &mut Vec<i16>) {
        let reach = i64::try_from(self.reach).unwrap_or(i64::MAX);
        loop {
            // Where output `given` sits in the input: at sample `at`, plus
            // `position / out_step` of a sample.
            let scaled = self.given.saturating_mul(self.in_step);
            let (at, position) = (scaled / self.out_step, scaled % self.out_step);
            if at >= self.taken {
                // Past the end of the input: nothing more to give.
                break;
            }
            let at = i64::try_from(at).unwrap_or(i64::MAX);
            let first = at - (reach - 1);
            let last = at + reach;
            let have = self.window_start + i64::try_from(self.window.len()).unwrap_or(i64::MAX);
            if last >= have {
                if !flush {
                    break;
                }
                let missing = usize::try_from(last + 1 - have).unwrap_or(0);
                self.window.extend(std::iter::repeat_n(0.0, missing));
            }
            // Input before `first` is behind every later output too.
            let behind = usize::try_from(first - self.window_start).unwrap_or(0);
            self.window.drain(..behind.min(self.window.len()));
            self.window_start = first;
            let index = usize::try_from(position).unwrap_or(usize::MAX);
            let computed;
            let weights: &[f64] = match self.kept.get(index) {
                Some(Some(kept)) => kept,
                Some(None) => {
                    let fresh = self.weights(position);
                    if let Some(slot) = self.kept.get_mut(index) {
                        *slot = Some(fresh);
                    }
                    match self.kept.get(index) {
                        Some(Some(kept)) => kept,
                        _ => &[],
                    }
                }
                None => {
                    computed = self.weights(position);
                    &computed
                }
            };
            let value: f64 = self
                .window
                .iter()
                .zip(weights)
                .map(|(sample, weight)| sample * weight)
                .sum();
            out.push(to_sample(value));
            self.given += 1;
        }
    }

    /// Takes the next piece of interleaved input and appends the 16 kHz
    /// mono samples it completes to `out`.
    ///
    /// # Arguments
    ///
    /// * `interleaved` - Samples in channel order; a piece may end in the
    ///   middle of a frame, and the next piece continues it.
    /// * `out` - Where the output samples are appended.
    pub fn push(&mut self, interleaved: &[i16], out: &mut Vec<i16>) {
        if self.passes_through() {
            out.extend_from_slice(interleaved);
            return;
        }
        let mut frame = std::mem::take(&mut self.partial);
        #[allow(clippy::cast_precision_loss)]
        let channels = self.channels as f64;
        for sample in interleaved {
            frame.push(*sample);
            if frame.len() == self.channels {
                let sum: f64 = frame.iter().map(|sample| f64::from(*sample)).sum();
                self.window.push_back(sum / channels);
                self.taken += 1;
                frame.clear();
            }
        }
        self.partial = frame;
        self.drain(false, out);
    }

    /// Ends the input and appends the last output samples to `out`. A
    /// frame cut short by the end of the input is dropped.
    pub fn finish(&mut self, out: &mut Vec<i16>) {
        if self.passes_through() {
            return;
        }
        self.partial.clear();
        self.drain(true, out);
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
mod tests {
    use super::*;

    /// A sine of `hz` at `rate` for `seconds`, at a quarter of full scale.
    fn tone(hz: f64, rate: u32, seconds: f64) -> Vec<i16> {
        let count = (f64::from(rate) * seconds) as usize;
        (0..count)
            .map(|n| {
                let phase = 2.0 * std::f64::consts::PI * hz * n as f64 / f64::from(rate);
                (phase.sin() * 8192.0).round() as i16
            })
            .collect()
    }

    fn resample(rate: u32, channels: u8, input: &[i16], piece: usize) -> Vec<i16> {
        let mut resampler = Resampler::new(rate, channels).unwrap();
        let mut out = Vec::new();
        for chunk in input.chunks(piece.max(1)) {
            resampler.push(chunk, &mut out);
        }
        resampler.finish(&mut out);
        out
    }

    /// Root mean square of the middle of a signal, away from its edges.
    fn level(samples: &[i16]) -> f64 {
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        let sum: f64 = middle.iter().map(|s| f64::from(*s).powi(2)).sum();
        (sum / middle.len() as f64).sqrt()
    }

    #[test]
    fn speech_rate_mono_passes_through_unchanged() {
        let input = tone(440.0, 16_000, 0.5);
        assert_eq!(resample(16_000, 1, &input, 777), input);
    }

    #[test]
    fn the_output_is_as_long_as_the_audio() {
        for rate in [8_000, 11_025, 22_050, 32_000, 44_100, 48_000, 96_000] {
            let out = resample(rate, 1, &tone(300.0, rate, 2.0), 4096);
            assert_eq!(out.len(), 32_000, "{rate} Hz");
        }
        // A rate that shares no factor with 16,000 keeps no weights.
        let out = resample(16_001, 1, &tone(300.0, 16_001, 1.0), 4096);
        assert_eq!(out.len(), 16_000);
    }

    #[test]
    fn a_tone_in_the_speech_band_keeps_its_pitch_and_level() {
        for rate in [22_050, 44_100, 48_000, 16_001] {
            let out = resample(rate, 1, &tone(1_000.0, rate, 1.0), 1000);
            let expected = tone(1_000.0, 16_000, 1.0);
            // Same level, and the same samples but for filter rounding.
            let (got, want) = (level(&out), level(&expected));
            assert!((got / want - 1.0).abs() < 0.01, "{rate}: {got} vs {want}");
            let worst = out[2000..14_000]
                .iter()
                .zip(&expected[2000..14_000])
                .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                .max()
                .unwrap();
            assert!(worst < 120, "{rate}: off by {worst}");
        }
    }

    #[test]
    fn sound_above_the_speech_band_is_removed_not_folded_back() {
        // 12 kHz at 48 kHz would fold to 4 kHz at 16 kHz.
        let out = resample(48_000, 1, &tone(12_000.0, 48_000, 1.0), 4800);
        assert!(level(&out) < 20.0, "{}", level(&out));
    }

    #[test]
    fn channels_are_averaged() {
        let left = tone(500.0, 44_100, 1.0);
        // The right channel is the left turned over: the two cancel.
        let cancelled: Vec<i16> = left.iter().flat_map(|s| [*s, -*s]).collect();
        assert!(level(&resample(44_100, 2, &cancelled, 999)) < 2.0);
        let doubled: Vec<i16> = left.iter().flat_map(|s| [*s, *s]).collect();
        assert_eq!(
            resample(44_100, 2, &doubled, 999),
            resample(44_100, 1, &left, 500)
        );
        // Stereo at the speech rate is folded too.
        let stereo: Vec<i16> = tone(500.0, 16_000, 0.5)
            .iter()
            .flat_map(|s| [*s, *s])
            .collect();
        let folded = resample(16_000, 2, &stereo, 333);
        assert_eq!(folded.len(), 8_000);
        assert!((level(&folded) / level(&tone(500.0, 16_000, 0.5)) - 1.0).abs() < 0.01);
    }

    #[test]
    fn the_pieces_the_input_comes_in_do_not_change_the_output() {
        let input: Vec<i16> = tone(700.0, 44_100, 0.7)
            .iter()
            .flat_map(|s| [*s, s / 2])
            .collect();
        let whole = resample(44_100, 2, &input, input.len());
        for piece in [1, 3, 1024, 4097] {
            assert_eq!(
                resample(44_100, 2, &input, piece),
                whole,
                "pieces of {piece}"
            );
        }
    }

    #[test]
    fn a_steady_level_stays_steady() {
        let out = resample(44_100, 1, &vec![1000; 44_100], 5000);
        assert!(out[1000..15_000].iter().all(|s| (*s - 1000).abs() <= 1));
    }

    #[test]
    fn loud_input_is_clamped_not_wrapped() {
        let square: Vec<i16> = (0..48_000)
            .map(|n| if n / 40 % 2 == 0 { i16::MAX } else { i16::MIN })
            .collect();
        let out = resample(48_000, 1, &square, 4800);
        assert!(out.contains(&i16::MAX) && out.contains(&i16::MIN));
    }

    #[test]
    fn rates_and_channel_counts_out_of_range_are_refused() {
        assert_eq!(Resampler::new(0, 1).unwrap_err(), AudioError::Rate(0));
        assert_eq!(
            Resampler::new(MAX_INPUT_RATE + 1, 1).unwrap_err(),
            AudioError::Rate(MAX_INPUT_RATE + 1)
        );
        assert_eq!(
            Resampler::new(44_100, 0).unwrap_err(),
            AudioError::Channels(0)
        );
        assert_eq!(
            Resampler::new(44_100, 9).unwrap_err(),
            AudioError::Channels(9)
        );
        assert!(Resampler::new(MAX_INPUT_RATE, MAX_INPUT_CHANNELS).is_ok());
        assert!(AudioError::Rate(0).to_string().contains("0 Hz"));
        assert!(AudioError::Channels(9).to_string().contains("9 channels"));
    }

    #[test]
    fn no_input_gives_no_output() {
        assert!(resample(44_100, 2, &[], 16).is_empty());
        // A lone half frame is dropped.
        assert!(resample(44_100, 2, &[5], 16).is_empty());
    }
}
