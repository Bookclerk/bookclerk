//! Which parts of a file a transcript covers.
//!
//! A **sampled** transcript covers 16 windows of two minutes spread evenly
//! over the file: enough text for vectors of what a book says, for about a
//! twentieth of the work of a ten-hour book. A **full** transcript covers
//! the whole file. A file no longer than the windows together is covered
//! whole either way.

use serde::{Deserialize, Serialize};

/// Windows in a sampled transcript.
pub const SAMPLE_WINDOWS: u64 = 16;

/// Length of each window of a sampled transcript, in milliseconds.
pub const SAMPLE_WINDOW_MS: u64 = 120_000;

/// Longest audio a transcript covers, in milliseconds: 1,000 hours.
pub const MAX_AUDIO_MS: u64 = 3_600_000_000;

/// How much of a file a transcript covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// [`SAMPLE_WINDOWS`] windows of [`SAMPLE_WINDOW_MS`] spread over the
    /// file.
    Sample,
    /// The whole file.
    Full,
}

impl Mode {
    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sample => "sample",
            Self::Full => "full",
        }
    }

    /// Reads the stored spelling.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "sample" => Some(Self::Sample),
            "full" => Some(Self::Full),
            _ => None,
        }
    }
}

/// A span of a file's audio, in milliseconds from its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Window {
    /// Where the span starts.
    pub start_ms: u64,
    /// Where it ends; more than `start_ms`.
    pub end_ms: u64,
}

impl Window {
    /// How long the span is, in milliseconds.
    #[must_use]
    pub fn len_ms(self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// The windows a transcript of `mode` covers in a file of `duration_ms`.
///
/// # Arguments
///
/// * `mode` - Sampled or full.
/// * `duration_ms` - The file's length, when it is known. Audio past
///   [`MAX_AUDIO_MS`] is not covered.
///
/// # Returns
///
/// The windows in order, none overlapping. A file of unknown length is
/// covered from its start: for as long as the windows of a sample
/// together, or to its end. A file of no length has no window.
#[must_use]
pub fn windows(mode: Mode, duration_ms: Option<u64>) -> Vec<Window> {
    let sampled_ms = SAMPLE_WINDOWS * SAMPLE_WINDOW_MS;
    let whole = |end_ms: u64| {
        if end_ms == 0 {
            Vec::new()
        } else {
            vec![Window {
                start_ms: 0,
                end_ms,
            }]
        }
    };
    let Some(duration_ms) = duration_ms.map(|ms| ms.min(MAX_AUDIO_MS)) else {
        return whole(match mode {
            Mode::Sample => sampled_ms,
            Mode::Full => MAX_AUDIO_MS,
        });
    };
    if mode == Mode::Full || duration_ms <= sampled_ms {
        return whole(duration_ms);
    }
    // Each window sits in the middle of its sixteenth of the file, so the
    // opening and closing credits are mostly passed over.
    let slice_ms = duration_ms / SAMPLE_WINDOWS;
    (0..SAMPLE_WINDOWS)
        .map(|index| {
            let start_ms = index * slice_ms + (slice_ms - SAMPLE_WINDOW_MS) / 2;
            Window {
                start_ms,
                end_ms: start_ms + SAMPLE_WINDOW_MS,
            }
        })
        .collect()
}

/// A span of one file of a copy that plays as several files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileSpan {
    /// Which file, by its place in playing order, from 0.
    pub file: usize,
    /// The span, in milliseconds from the start of that file.
    pub window: Window,
}

/// The spans a transcript of `mode` covers in a copy made of several
/// files: the windows of [`windows`] over the copy's whole running time,
/// each given to the file or files it falls in.
///
/// # Arguments
///
/// * `mode` - Sampled or full.
/// * `durations_ms` - The length of each file, in playing order. A file
///   of no length gets no span.
///
/// # Returns
///
/// The spans in playing order, none overlapping. Audio past
/// [`MAX_AUDIO_MS`] of the copy is not covered.
#[must_use]
pub fn copy_spans(mode: Mode, durations_ms: &[u64]) -> Vec<FileSpan> {
    let total_ms = durations_ms
        .iter()
        .fold(0_u64, |total, ms| total.saturating_add(*ms));
    let mut spans = Vec::new();
    for window in windows(mode, Some(total_ms)) {
        let mut offset_ms = 0_u64;
        for (file, duration_ms) in durations_ms.iter().enumerate() {
            let file_end = offset_ms.saturating_add(*duration_ms);
            let start = window.start_ms.max(offset_ms);
            let end = window.end_ms.min(file_end);
            if start < end {
                spans.push(FileSpan {
                    file,
                    window: Window {
                        start_ms: start - offset_ms,
                        end_ms: end - offset_ms,
                    },
                });
            }
            offset_ms = file_end;
        }
    }
    spans
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_full_transcript_covers_the_file() {
        assert_eq!(
            windows(Mode::Full, Some(36_000_000)),
            vec![Window {
                start_ms: 0,
                end_ms: 36_000_000
            }]
        );
        assert_eq!(
            windows(Mode::Full, None),
            vec![Window {
                start_ms: 0,
                end_ms: MAX_AUDIO_MS
            }]
        );
        assert_eq!(windows(Mode::Full, Some(u64::MAX))[0].end_ms, MAX_AUDIO_MS);
        assert!(windows(Mode::Full, Some(0)).is_empty());
        assert!(windows(Mode::Sample, Some(0)).is_empty());
    }

    #[test]
    fn a_sample_is_sixteen_windows_spread_over_the_file() {
        // Ten hours: a window in the middle of each 37.5 minutes.
        let sample = windows(Mode::Sample, Some(36_000_000));
        assert_eq!(sample.len(), 16);
        assert_eq!(
            sample[0],
            Window {
                start_ms: 1_065_000,
                end_ms: 1_185_000
            }
        );
        assert_eq!(sample[15].end_ms, 33_750_000 + 1_185_000);
        assert!(sample.iter().all(|w| w.len_ms() == SAMPLE_WINDOW_MS));
        assert!(sample
            .windows(2)
            .all(|pair| pair[0].end_ms <= pair[1].start_ms));
        assert!(sample[15].end_ms <= 36_000_000);
    }

    #[test]
    fn a_short_file_is_sampled_whole() {
        let limit = SAMPLE_WINDOWS * SAMPLE_WINDOW_MS;
        assert_eq!(
            windows(Mode::Sample, Some(limit)),
            vec![Window {
                start_ms: 0,
                end_ms: limit
            }]
        );
        // One millisecond more and the windows are apart, touching.
        let sample = windows(Mode::Sample, Some(limit + 16));
        assert_eq!(sample.len(), 16);
        assert_eq!(sample[0].start_ms, 0);
        assert_eq!(sample[1].start_ms, SAMPLE_WINDOW_MS + 1);
        assert_eq!(
            windows(Mode::Sample, None),
            vec![Window {
                start_ms: 0,
                end_ms: limit
            }]
        );
    }

    #[test]
    fn modes_are_stored_by_name() {
        for mode in [Mode::Sample, Mode::Full] {
            assert_eq!(Mode::parse(mode.as_str()), Some(mode));
            assert_eq!(
                serde_json::to_string(&mode).unwrap(),
                format!("\"{}\"", mode.as_str())
            );
        }
        assert_eq!(Mode::parse("Sample"), None);
    }

    #[test]
    fn a_copy_of_several_files_is_sampled_as_one_book() {
        // Three files of an hour, no length and 30 minutes: the sixteen
        // windows fall over the 90 minutes, and the one over the end of
        // the first file is shared with the third.
        let hour = 3_600_000;
        let spans = copy_spans(Mode::Sample, &[hour, 0, hour / 2]);
        assert_eq!(spans.len(), 17);
        let heard: u64 = spans.iter().map(|span| span.window.len_ms()).sum();
        assert_eq!(heard, SAMPLE_WINDOWS * SAMPLE_WINDOW_MS);
        assert_eq!(spans.iter().filter(|span| span.file == 0).count(), 11);
        assert_eq!(spans.iter().filter(|span| span.file == 2).count(), 6);
        assert_eq!(spans[10].window.end_ms, hour);
        assert_eq!(spans[11].window.start_ms, 0);
        assert!(spans.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_window_over_a_file_boundary_is_split_between_the_files() {
        // 17 files of two minutes and a bit: every window crosses none or
        // one boundary, and the pieces add up to the sample.
        let spans = copy_spans(Mode::Sample, &[125_000; 17]);
        let heard: u64 = spans.iter().map(|span| span.window.len_ms()).sum();
        assert_eq!(heard, SAMPLE_WINDOWS * SAMPLE_WINDOW_MS);
        assert!(spans.len() > 16);
        assert!(spans.iter().all(|span| span.window.end_ms <= 125_000));
    }

    #[test]
    fn a_full_transcript_covers_every_file_of_the_copy() {
        assert_eq!(
            copy_spans(Mode::Full, &[1_000, 0, 2_500]),
            vec![
                FileSpan {
                    file: 0,
                    window: Window {
                        start_ms: 0,
                        end_ms: 1_000
                    }
                },
                FileSpan {
                    file: 2,
                    window: Window {
                        start_ms: 0,
                        end_ms: 2_500
                    }
                },
            ]
        );
        assert!(copy_spans(Mode::Sample, &[]).is_empty());
        assert!(copy_spans(Mode::Full, &[0, 0]).is_empty());
    }
}
