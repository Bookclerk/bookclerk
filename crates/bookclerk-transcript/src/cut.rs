//! Cutting speech audio into stretches at pauses.
//!
//! A speech model takes a stretch of limited length, and a stretch cut in
//! the middle of a word loses the word (measured: fixed 25-second cuts
//! lost a name at a cut). A [`Cutter`] takes 16 kHz mono samples as they
//! arrive and hands out stretches that end in a pause where the audio has
//! one: it measures how loud each 20 ms of audio is, calls the quiet ones
//! a pause, and cuts in the middle of the longest pause between the
//! shortest and the longest stretch it may make. Audio with no pause there
//! is cut at its quietest moment.
//!
//! Each stretch also says how much of it is speech, so a stretch of
//! silence need not be run at all and a stretch of clear speech that came
//! back with little text can be made again ([`crate::check`]).

use crate::SAMPLES_PER_MS;

/// Samples in one measured frame: 20 ms.
pub const FRAME_SAMPLES: usize = 320;

/// Milliseconds one frame lasts.
pub const FRAME_MS: u64 = 20;

/// Loudness below which a frame is silence whatever the rest of the audio
/// is like: about -54 dB of full scale.
const SILENCE_FLOOR: u32 = 64;

/// How far up from the quiet level to the loud level, in sixteenths, the
/// line between pause and speech is drawn.
const THRESHOLD_SIXTEENTHS: u32 = 3;

/// How long the stretches of a [`Cutter`] may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StretchLimits {
    /// Shortest stretch cut at a pause, in milliseconds; only the last
    /// stretch of the audio may be shorter.
    pub min_ms: u64,
    /// Longest stretch, in milliseconds.
    pub max_ms: u64,
}

impl StretchLimits {
    /// The stretches a book is cut into: about 25 seconds, the length at
    /// which the measured models lose the fewest words, and never more
    /// than the model takes.
    ///
    /// # Arguments
    ///
    /// * `model_max_ms` - The longest audio the model takes in one run.
    #[must_use]
    pub fn for_model(model_max_ms: u64) -> Self {
        let max_ms = model_max_ms.clamp(FRAME_MS * 2, 25_000);
        Self {
            min_ms: (max_ms * 3 / 5).max(FRAME_MS),
            max_ms,
        }
    }

    /// Limits for making a stretch again in shorter pieces: half as long.
    #[must_use]
    pub fn halved(self) -> Self {
        let max_ms = (self.max_ms / 2).max(FRAME_MS * 2);
        Self {
            min_ms: (self.min_ms / 2).clamp(FRAME_MS, max_ms),
            max_ms,
        }
    }

    /// Most whole frames in one stretch; at least two.
    fn max_frames(self) -> usize {
        usize::try_from(self.max_ms / FRAME_MS)
            .unwrap_or(usize::MAX)
            .max(2)
    }

    /// Fewest frames before a cut; at least one and under the most.
    fn min_frames(self) -> usize {
        usize::try_from(self.min_ms / FRAME_MS)
            .unwrap_or(usize::MAX)
            .clamp(1, self.max_frames() - 1)
    }
}

/// One stretch of audio to run through a speech model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    /// Where the stretch starts, in samples from the start of the audio
    /// the cutter was given.
    pub start_sample: u64,
    /// The stretch's samples.
    pub samples: Vec<i16>,
    /// How much of the stretch is louder than a pause, in milliseconds.
    pub voiced_ms: u64,
}

impl Stretch {
    /// Where the stretch starts, in milliseconds from the start of the
    /// cutter's audio, rounded down.
    #[must_use]
    pub fn start_ms(&self) -> u64 {
        self.start_sample / SAMPLES_PER_MS
    }

    /// How long the stretch is, in milliseconds, rounded up.
    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        u64::try_from(self.samples.len())
            .unwrap_or(u64::MAX)
            .div_ceil(SAMPLES_PER_MS)
    }
}

/// How loud each whole frame of `samples` is: the root of the mean square
/// of its samples, 0 to 32,768.
#[must_use]
pub fn frame_levels(samples: &[i16]) -> Vec<u32> {
    samples
        .as_chunks::<FRAME_SAMPLES>()
        .0
        .iter()
        .map(|frame| {
            let sum: u64 = frame
                .iter()
                .map(|sample| u64::from(sample.unsigned_abs()).pow(2))
                .sum();
            let mean = sum / u64::try_from(FRAME_SAMPLES).unwrap_or(u64::MAX);
            u32::try_from(mean.isqrt()).unwrap_or(u32::MAX)
        })
        .collect()
}

/// The loudness at or below which a frame counts as a pause, judged from
/// the frames themselves: a little above the quiet tenth of them, on the
/// way to the loud tenth, at most half the loud tenth and never under the
/// [`SILENCE_FLOOR`].
#[must_use]
pub fn pause_level(levels: &[u32]) -> u32 {
    if levels.is_empty() {
        return SILENCE_FLOOR;
    }
    let mut sorted = levels.to_vec();
    sorted.sort_unstable();
    let at = |tenths: usize| {
        sorted
            .get((sorted.len() - 1) * tenths / 10)
            .copied()
            .unwrap_or(0)
    };
    let (quiet, loud) = (at(1), at(9));
    // Never more than half the loud level: in steady sound, where quiet
    // and loud are the same, nothing is a pause.
    let line = (quiet + (loud - quiet) / 16 * THRESHOLD_SIXTEENTHS).min(loud / 2);
    line.max(SILENCE_FLOOR)
}

/// The frame to cut before: the middle of the longest pause that touches
/// `min..=max`, or the quietest frame there when nothing is a pause.
fn cut_frame(levels: &[u32], pause: u32, min: usize, max: usize) -> usize {
    let max = max.min(levels.len());
    let min = min.min(max);
    // (length, middle) of the longest run of pause frames in range.
    let mut best: Option<(usize, usize)> = None;
    let mut run_start: Option<usize> = None;
    for frame in min..=max {
        let quiet = frame < max && levels.get(frame).is_some_and(|level| *level <= pause);
        match (quiet, run_start) {
            (true, None) => run_start = Some(frame),
            (false, Some(start)) => {
                let length = frame - start;
                if best.is_none_or(|(longest, _)| length > longest) {
                    best = Some((length, start + length / 2));
                }
                run_start = None;
            }
            (true, Some(_)) | (false, None) => {}
        }
    }
    if let Some((_, middle)) = best {
        // Cutting before frame 0 would give an empty stretch.
        return middle.max(1);
    }
    (min.max(1)..max)
        .min_by_key(|frame| levels.get(*frame).copied().unwrap_or(u32::MAX))
        .unwrap_or(max)
        .max(1)
}

/// Cuts 16 kHz mono audio into stretches as it arrives.
#[derive(Debug)]
pub struct Cutter {
    /// How long the stretches may be.
    limits: StretchLimits,
    /// Samples not yet handed out.
    held: Vec<i16>,
    /// Where `held[0]` sits in the audio given so far, in samples.
    held_start: u64,
}

impl Cutter {
    /// Starts a cutter.
    #[must_use]
    pub fn new(limits: StretchLimits) -> Self {
        Self {
            limits,
            held: Vec::new(),
            held_start: 0,
        }
    }

    /// Takes the next samples.
    pub fn push(&mut self, samples: &[i16]) {
        self.held.extend_from_slice(samples);
    }

    /// Samples held and not yet handed out.
    #[must_use]
    pub fn held_samples(&self) -> usize {
        self.held.len()
    }

    /// Hands out the first `samples` held samples as a stretch.
    fn take(&mut self, samples: usize, pause: u32) -> Stretch {
        let rest = self.held.split_off(samples.min(self.held.len()));
        let taken = std::mem::replace(&mut self.held, rest);
        let voiced = frame_levels(&taken)
            .iter()
            .filter(|level| **level > pause)
            .count();
        let stretch = Stretch {
            start_sample: self.held_start,
            voiced_ms: u64::try_from(voiced).unwrap_or(u64::MAX) * FRAME_MS,
            samples: taken,
        };
        self.held_start += u64::try_from(stretch.samples.len()).unwrap_or(u64::MAX);
        stretch
    }

    /// The next stretch, when enough audio is held to choose its end.
    ///
    /// # Arguments
    ///
    /// * `ended` - Whether no more audio will be pushed. Until then a
    ///   stretch is handed out only once more than the longest stretch's
    ///   worth of audio is held; after, the rest is handed out too.
    ///
    /// # Returns
    ///
    /// The stretch, or `None` when more audio is needed or none is left.
    pub fn next_stretch(&mut self, ended: bool) -> Option<Stretch> {
        let max_frames = self.limits.max_frames();
        let max_samples = max_frames * FRAME_SAMPLES;
        if self.held.is_empty() || (!ended && self.held.len() <= max_samples) {
            return None;
        }
        // Judged from the longest stretch's worth of audio only, so the
        // cut does not depend on how much more happens to be held.
        let levels = frame_levels(self.held.get(..max_samples).unwrap_or(&self.held));
        let pause = pause_level(&levels);
        if self.held.len() <= max_samples {
            // The end of the audio: everything left is one stretch.
            return Some(self.take(self.held.len(), pause));
        }
        let cut = cut_frame(&levels, pause, self.limits.min_frames(), max_frames);
        Some(self.take(cut * FRAME_SAMPLES, pause))
    }
}

/// Cuts a whole piece of audio into stretches.
///
/// # Arguments
///
/// * `samples` - 16 kHz mono samples.
/// * `limits` - How long the stretches may be.
#[must_use]
pub fn stretches(samples: &[i16], limits: StretchLimits) -> Vec<Stretch> {
    let mut cutter = Cutter::new(limits);
    cutter.push(samples);
    std::iter::from_fn(|| cutter.next_stretch(true)).collect()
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

    const LIMITS: StretchLimits = StretchLimits {
        min_ms: 15_000,
        max_ms: 25_000,
    };

    /// `ms` of a 200 Hz tone at `amplitude`.
    fn tone(ms: u64, amplitude: f64) -> Vec<i16> {
        (0..ms * SAMPLES_PER_MS)
            .map(|n| ((n as f64 * 0.0785).sin() * amplitude) as i16)
            .collect()
    }

    /// Speech-like audio: loud for `speech_ms`, then quiet for `pause_ms`,
    /// until `total_ms` is filled.
    fn talk(total_ms: u64, speech_ms: u64, pause_ms: u64) -> Vec<i16> {
        let mut audio = Vec::new();
        while (audio.len() as u64) < total_ms * SAMPLES_PER_MS {
            audio.extend(tone(speech_ms, 6000.0));
            audio.extend(tone(pause_ms, 20.0));
        }
        audio.truncate((total_ms * SAMPLES_PER_MS) as usize);
        audio
    }

    #[test]
    fn levels_are_the_root_mean_square_of_each_whole_frame() {
        let mut audio = vec![1000i16; FRAME_SAMPLES];
        audio.extend(vec![-3i16; FRAME_SAMPLES]);
        audio.extend(vec![i16::MIN; FRAME_SAMPLES]);
        audio.extend(vec![9i16; FRAME_SAMPLES - 1]);
        assert_eq!(frame_levels(&audio), vec![1000, 3, 32_768]);
        assert!(frame_levels(&[]).is_empty());
    }

    #[test]
    fn the_pause_level_sits_between_quiet_and_loud() {
        let levels: Vec<u32> = [vec![30; 20], vec![5000; 80]].concat();
        let pause = pause_level(&levels);
        assert!(pause > 30 && pause < 5000, "{pause}");
        // Silence throughout is all pause; so is no audio.
        assert_eq!(pause_level(&[0; 50]), SILENCE_FLOOR);
        assert_eq!(pause_level(&[]), SILENCE_FLOOR);
        // Steady sound has no pauses.
        assert!(pause_level(&[4000; 50]) <= 4000);
    }

    #[test]
    fn stretches_end_in_the_middle_of_a_pause() {
        // Seven seconds of talk, one of pause: pauses at 7-8, 15-16, 23-24 s.
        let audio = talk(60_000, 7_000, 1_000);
        let cut = stretches(&audio, LIMITS);
        let starts: Vec<u64> = cut.iter().map(Stretch::start_ms).collect();
        // The pauses in range are equally long; the first of them is taken.
        assert_eq!(starts, vec![0, 15_500, 31_500, 47_500]);
        for stretch in &cut {
            assert!(stretch.duration_ms() <= LIMITS.max_ms);
        }
        // Every sample is in exactly one stretch, in order.
        let joined: Vec<i16> = cut.iter().flat_map(|s| s.samples.clone()).collect();
        assert_eq!(joined, audio);
    }

    #[test]
    fn the_longest_pause_in_range_wins() {
        let mut audio = tone(16_000, 6000.0);
        audio.extend(tone(200, 10.0));
        audio.extend(tone(3_000, 6000.0));
        audio.extend(tone(1_000, 10.0));
        audio.extend(tone(20_000, 6000.0));
        let cut = stretches(&audio, LIMITS);
        // The one-second pause runs from 19.2 s to 20.2 s.
        assert_eq!(cut[1].start_ms(), 19_700);
    }

    #[test]
    fn audio_without_a_pause_is_cut_at_its_quietest_moment() {
        let mut audio = tone(18_000, 6000.0);
        audio.extend(tone(40, 2500.0));
        audio.extend(tone(30_000, 6000.0));
        let cut = stretches(&audio, LIMITS);
        let first_end = cut[0].duration_ms();
        assert!((18_000..=18_040).contains(&first_end), "{first_end}");
        // Steady sound is cut somewhere within the limits all the same.
        let steady = stretches(&vec![5000i16; 16_000 * 60], LIMITS);
        assert!(steady.iter().all(|s| s.duration_ms() <= LIMITS.max_ms));
        assert!(steady[..steady.len() - 1]
            .iter()
            .all(|s| s.duration_ms() >= LIMITS.min_ms));
    }

    #[test]
    fn speech_time_counts_the_loud_frames() {
        let audio = talk(20_000, 3_000, 2_000);
        let cut = stretches(&audio, LIMITS);
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].voiced_ms, 12_000);
        let silence = stretches(&vec![0i16; 16_000 * 5], LIMITS);
        assert_eq!(silence[0].voiced_ms, 0);
        assert_eq!(silence[0].duration_ms(), 5_000);
    }

    #[test]
    fn a_cutter_waits_for_enough_audio_and_gives_the_rest_at_the_end() {
        let audio = talk(40_000, 7_000, 1_000);
        let mut cutter = Cutter::new(LIMITS);
        let mut cut = Vec::new();
        for piece in audio.chunks(16_000) {
            cutter.push(piece);
            // Nothing is handed out until 25 s are held.
            while let Some(stretch) = cutter.next_stretch(false) {
                cut.push(stretch);
            }
            assert!(cutter.held_samples() < 25 * 16_000 + 16_000);
        }
        assert_eq!(cut.len(), 1);
        while let Some(stretch) = cutter.next_stretch(true) {
            cut.push(stretch);
        }
        assert_eq!(cutter.held_samples(), 0);
        assert!(cutter.next_stretch(true).is_none());
        assert_eq!(cut, stretches(&audio, LIMITS));
    }

    #[test]
    fn audio_shorter_than_a_stretch_is_one_stretch() {
        let audio = tone(1_234, 3000.0);
        let cut = stretches(&audio, LIMITS);
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].samples, audio);
        assert_eq!(cut[0].duration_ms(), 1_234);
        assert!(stretches(&[], LIMITS).is_empty());
        // Less than one frame still comes out, with no speech measured.
        let crumb = stretches(&[100; 10], LIMITS);
        assert_eq!((crumb[0].samples.len(), crumb[0].voiced_ms), (10, 0));
    }

    #[test]
    fn limits_follow_the_model_and_halve_for_a_second_try() {
        assert_eq!(
            StretchLimits::for_model(60_000),
            StretchLimits {
                min_ms: 15_000,
                max_ms: 25_000
            }
        );
        assert_eq!(
            StretchLimits::for_model(10_000),
            StretchLimits {
                min_ms: 6_000,
                max_ms: 10_000
            }
        );
        // A model that takes almost nothing still gets two frames.
        let tiny = StretchLimits::for_model(1);
        assert_eq!((tiny.min_ms, tiny.max_ms), (24, 40));
        assert_eq!((tiny.min_frames(), tiny.max_frames()), (1, 2));
        let half = LIMITS.halved();
        assert_eq!((half.min_ms, half.max_ms), (7_500, 12_500));
        assert_eq!(tiny.halved().max_ms, 40);
        let short = stretches(&talk(30_000, 2_000, 500), half);
        assert!(short.len() >= 3);
        assert!(short.iter().all(|s| s.duration_ms() <= 12_500));
    }
}
