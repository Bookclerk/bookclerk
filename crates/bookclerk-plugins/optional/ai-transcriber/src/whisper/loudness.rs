//! How loud a piece of audio is, hundredth of a second by hundredth.
//!
//! Whisper writes words for audio without speech ("you" for silence), and
//! the times worked out for its words give a pause to the word after it.
//! Both are repaired with the audio's loudness alone: audio that is
//! silent or level throughout is not passed to the model
//! ([`Loudness::has_speech`]), and the quiet stretches between words
//! ([`Loudness::gaps`]) are where word edges are moved out of.

/// Samples in one measure of loudness: a hundredth of a second at 16 kHz.
const STEP_SAMPLES: usize = 160;

/// Milliseconds one measure stands for.
const STEP_MS: u32 = 10;

/// Audio whose louder parts stay below this level, in decibels against
/// full scale, holds nothing to transcribe.
const SILENCE_DB: f32 = -60.0;

/// Audio whose louder and quieter parts are closer than this many
/// decibels is a level sound, such as a tone or noise: speech rises and
/// falls with every syllable.
const LEVEL_DB: f32 = 3.0;

/// Fewest measures a judgement is made from: half a second.
const FEWEST_STEPS: usize = 50;

/// Most measures that must be loud for audio to hold speech: half a
/// second, so a short sentence in a long silence is still heard, and a
/// click is not.
const SPEECH_STEPS: usize = 50;

/// How far up from the quiet level towards the loud level sound counts as
/// loud.
const LOUD_SHARE: f32 = 0.35;

/// Measures looked at to tell the start of sound from a click.
const ONSET_STEPS: usize = 6;

/// Loud measures among [`ONSET_STEPS`] that make a start of sound.
const ONSET_LOUD: usize = 4;

/// A quiet stretch of audio, in milliseconds from the audio's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    /// Where the quiet begins.
    pub start_ms: u32,
    /// Where sound begins again, or the audio ends.
    pub end_ms: u32,
}

/// The loudness of one piece of audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Loudness {
    /// Decibels against full scale of each hundredth of a second.
    steps: Vec<f32>,
    /// The level a twentieth of the measures stay under.
    quiet: f32,
    /// The level a tenth of the measures are over.
    loud: f32,
    /// The level the loudest tenth of the measures are over, or the
    /// loudest [`SPEECH_STEPS`] when that is fewer.
    peak: f32,
}

impl Loudness {
    /// Measures a piece of audio.
    ///
    /// # Arguments
    ///
    /// * `samples` - One channel of 16-bit audio at 16 kHz.
    #[must_use]
    pub fn of(samples: &[i16]) -> Self {
        let steps: Vec<f32> = samples
            .as_chunks::<STEP_SAMPLES>()
            .0
            .iter()
            .map(|chunk| {
                let power: f64 = chunk
                    .iter()
                    .map(|sample| {
                        let value = f64::from(*sample) / 32768.0;
                        value * value
                    })
                    .sum::<f64>()
                    / 160.0;
                // Decibels between -90 and 0 fit any float.
                #[allow(clippy::cast_possible_truncation)]
                let decibels = (10.0 * (power + 1e-9).log10()) as f32;
                decibels
            })
            .collect();
        let mut sorted = steps.clone();
        sorted.sort_by(f32::total_cmp);
        let at = |index: usize| sorted.get(index).copied().unwrap_or(-90.0);
        let loudest = (sorted.len() / 10).clamp(1, SPEECH_STEPS);
        Self {
            peak: at(sorted.len().saturating_sub(loudest)),
            quiet: at(sorted.len() / 20),
            loud: at(sorted.len() * 9 / 10),
            steps,
        }
    }

    /// Whether the audio may hold speech: long enough to judge, not
    /// silent and not one level sound.
    ///
    /// Half a second of sound above the rest is enough, wherever it is:
    /// a few words in a long silence are speech.
    #[must_use]
    pub fn has_speech(&self) -> bool {
        self.steps.len() >= FEWEST_STEPS
            && self.peak > SILENCE_DB
            && self.peak - self.quiet > LEVEL_DB
    }

    /// Whether measure `index` is loud.
    fn is_loud(&self, index: usize) -> bool {
        self.steps
            .get(index)
            .is_some_and(|step| *step > self.quiet + LOUD_SHARE * (self.loud - self.quiet))
    }

    /// The quiet stretches of the audio.
    ///
    /// # Arguments
    ///
    /// * `least_ms` - Shortest stretch to list.
    ///
    /// # Returns
    ///
    /// The stretches in order; none for audio too short to judge. A
    /// stretch ends where sound holds for most of the next 60 ms, so a
    /// click does not end it.
    #[must_use]
    pub fn gaps(&self, least_ms: u32) -> Vec<Gap> {
        let count = self.steps.len();
        let mut gaps = Vec::new();
        if count < FEWEST_STEPS {
            return gaps;
        }
        let ms = |index: usize| {
            u32::try_from(index)
                .unwrap_or(u32::MAX)
                .saturating_mul(STEP_MS)
        };
        let mut index = 0;
        while index < count {
            if self.is_loud(index) {
                index += 1;
                continue;
            }
            let mut end = index;
            while end < count {
                let onset = self.is_loud(end)
                    && (end..(end + ONSET_STEPS).min(count))
                        .filter(|step| self.is_loud(*step))
                        .count()
                        >= ONSET_LOUD;
                if onset {
                    break;
                }
                end += 1;
            }
            if ms(end - index) >= least_ms {
                gaps.push(Gap {
                    start_ms: ms(index),
                    end_ms: ms(end),
                });
            }
            index = end + 1;
        }
        gaps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone that is loud in the given stretches (in hundredths of a
    /// second) and nearly silent elsewhere.
    fn audio(steps: usize, loud: &[(usize, usize)]) -> Vec<i16> {
        (0..steps * STEP_SAMPLES)
            .map(|index| {
                let step = index / STEP_SAMPLES;
                let level = if loud.iter().any(|(from, to)| (*from..*to).contains(&step)) {
                    8000.0
                } else {
                    8.0
                };
                // Within the range of 16-bit samples.
                #[allow(clippy::cast_possible_truncation)]
                let sample = ((index as f64 * 0.3).sin() * level) as i16;
                sample
            })
            .collect()
    }

    #[test]
    fn quiet_stretches_between_sound_are_listed() {
        let heard = Loudness::of(&audio(300, &[(20, 100), (150, 220)]));
        assert!(heard.has_speech());
        assert_eq!(
            heard.gaps(200),
            [
                Gap {
                    start_ms: 0,
                    end_ms: 200
                },
                Gap {
                    start_ms: 1000,
                    end_ms: 1500
                },
                Gap {
                    start_ms: 2200,
                    end_ms: 3000
                },
            ]
        );
        // A stretch shorter than asked for is left out.
        assert_eq!(heard.gaps(600).len(), 1);
    }

    #[test]
    fn a_click_does_not_end_a_quiet_stretch() {
        let heard = Loudness::of(&audio(200, &[(0, 50), (80, 82), (120, 200)]));
        assert_eq!(
            heard.gaps(200),
            [Gap {
                start_ms: 500,
                end_ms: 1200
            }]
        );
    }

    #[test]
    fn silence_level_sound_and_short_audio_hold_no_speech() {
        assert!(!Loudness::of(&vec![0i16; 16_000]).has_speech());
        assert!(!Loudness::of(&audio(100, &[])).has_speech());
        // A steady tone: loud, but level.
        assert!(!Loudness::of(&audio(100, &[(0, 100)])).has_speech());
        // A click in a long silence is not speech; a second of sound is.
        assert!(!Loudness::of(&audio(3000, &[(1000, 1002)])).has_speech());
        assert!(Loudness::of(&audio(3000, &[(1000, 1100)])).has_speech());
        assert!(Loudness::of(&audio(3000, &[(2940, 3000)])).has_speech());
        // Under half a second there is nothing to judge by.
        let short = audio(40, &[(10, 30)]);
        assert!(!Loudness::of(&short).has_speech());
        assert!(Loudness::of(&short).gaps(100).is_empty());
        assert!(Loudness::of(&[]).gaps(0).is_empty());
    }
}
