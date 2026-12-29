//! A time for every word Whisper wrote.
//!
//! Whisper does not write word times. They are worked out from its
//! cross-attention: how much the decoder listened to each 20 ms of the
//! audio while it wrote each token. As in OpenAI's own program, the
//! attention of the heads known to follow the speech is normalised,
//! smoothed over seven frames and averaged, and the best path through
//! tokens and frames that never goes back ([`token_frames`]) says where
//! each token begins.
//!
//! The path has to spend a pause somewhere and mostly gives it to the
//! word after it, so a caption would come up early. [`leave_pauses`]
//! moves word edges out of the quiet stretches the audio's loudness
//! shows.
//!
//! Everything here is arithmetic on slices; no model is run.

use super::loudness::Gap;

/// Milliseconds one attention frame stands for.
pub const FRAME_MS: u32 = 20;

/// Frames the attention is smoothed over; odd.
const SMOOTH_FRAMES: usize = 7;

/// A word's start this close after a pause's end, in milliseconds, is
/// moved to the end of the pause.
const START_REACH_MS: i64 = 400;

/// A word edge this far inside a pause, in milliseconds, is moved out of
/// it.
const EDGE_REACH_MS: i64 = 300;

/// A word must keep this many milliseconds on its side of a pause for an
/// edge to be moved.
const KEPT_MS: i64 = 20;

/// The attention of the alignment heads over one run.
#[derive(Debug, Clone, PartialEq)]
pub struct Attention {
    /// Heads.
    pub heads: usize,
    /// Decoder steps, one row each. Row `r` belongs to the step that read
    /// token `r` and wrote token `r + 1`.
    pub rows: usize,
    /// Frames per row.
    pub width: usize,
    /// `heads * rows * width` numbers, head by head and row by row.
    pub values: Vec<f32>,
}

/// The frame at which each token begins.
///
/// # Arguments
///
/// * `attention` - The attention of one run.
/// * `skip` - Leading rows that wrote control tokens. They take part in
///   normalising and get no frame.
/// * `frames` - Frames that hold sound; the rest of each row is not read.
///
/// # Returns
///
/// For each row after the skipped ones, the frame at which the token it
/// wrote begins, never going back. Empty when the attention is not the
/// size it states or has no row to place.
#[must_use]
pub fn token_frames(attention: &Attention, skip: usize, frames: usize) -> Vec<usize> {
    let (heads, rows, width) = (attention.heads, attention.rows, attention.width);
    let sized = heads
        .checked_mul(rows)
        .and_then(|cells| cells.checked_mul(width))
        == Some(attention.values.len());
    if !sized || heads == 0 || width == 0 || rows <= skip {
        return Vec::new();
    }
    let used = frames.clamp(1, width);
    let placed = rows - skip;
    let mut sum = vec![0f32; placed * used];
    let mut head = vec![0f32; rows * used];
    let mut window = [0f32; SMOOTH_FRAMES];
    for values in attention.values.chunks_exact(rows * width) {
        // Each row to a share of its own total over the frames with sound.
        for (row, out) in values.chunks_exact(width).zip(head.chunks_exact_mut(used)) {
            let row = row.get(..used).unwrap_or_default();
            let total = row.iter().sum::<f32>().max(1e-9);
            for (slot, value) in out.iter_mut().zip(row) {
                *slot = value / total;
            }
        }
        // Each frame to mean 0 and deviation 1 over the rows.
        let count = rows as f32;
        for frame in 0..used {
            let column = || head.iter().skip(frame).step_by(used);
            let mean = column().sum::<f32>() / count;
            let spread = column().map(|value| (value - mean).powi(2)).sum::<f32>() / count;
            let deviation = spread.sqrt().max(1e-9);
            for value in head.iter_mut().skip(frame).step_by(used) {
                *value = (*value - mean) / deviation;
            }
        }
        // The median over neighbouring frames, added to the other heads'.
        for (row, out) in head
            .chunks_exact(used)
            .skip(skip)
            .zip(sum.chunks_exact_mut(used))
        {
            for (frame, slot) in out.iter_mut().enumerate() {
                for (offset, value) in window.iter_mut().enumerate() {
                    let at = (frame + offset)
                        .saturating_sub(SMOOTH_FRAMES / 2)
                        .min(used - 1);
                    *value = row.get(at).copied().unwrap_or_default();
                }
                window.sort_by(f32::total_cmp);
                *slot += window[SMOOTH_FRAMES / 2];
            }
        }
    }
    best_path(&sum, placed, used)
}

/// Where a step of the best path came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    /// The row and the frame before.
    Both,
    /// The row before, the same frame.
    Row,
    /// The same row, the frame before.
    Frame,
}

/// The first frame of each row on the path from the first row and frame
/// to the last that gathers the most attention, moving on by a row, a
/// frame or both at each step.
fn best_path(gain: &[f32], rows: usize, frames: usize) -> Vec<usize> {
    let mut cost = vec![f32::INFINITY; rows * frames];
    let mut from = vec![From::Both; rows * frames];
    for row in 0..rows {
        for frame in 0..frames {
            let at = row * frames + frame;
            let get = |row: Option<usize>, frame: Option<usize>| match (row, frame) {
                (Some(row), Some(frame)) => cost[row * frames + frame],
                _ => f32::INFINITY,
            };
            let both = get(row.checked_sub(1), frame.checked_sub(1));
            let by_row = get(row.checked_sub(1), Some(frame));
            let by_frame = get(Some(row), frame.checked_sub(1));
            let (best, step) = if at == 0 {
                (0.0, From::Both)
            } else if both < by_row && both < by_frame {
                (both, From::Both)
            } else if by_row < by_frame {
                (by_row, From::Row)
            } else {
                (by_frame, From::Frame)
            };
            cost[at] = best - gain[at];
            from[at] = step;
        }
    }
    let mut first = vec![0; rows];
    let (mut row, mut frame) = (rows - 1, frames - 1);
    loop {
        first[row] = frame;
        if row == 0 && frame == 0 {
            return first;
        }
        match from[row * frames + frame] {
            From::Both => {
                row = row.saturating_sub(1);
                frame = frame.saturating_sub(1);
            }
            From::Row if row > 0 => row -= 1,
            From::Frame if frame > 0 => frame -= 1,
            // A step that cannot be taken (numbers that are not numbers
            // leave such steps behind) is taken the other way, so the
            // walk always ends.
            From::Row => frame = frame.saturating_sub(1),
            From::Frame => row = row.saturating_sub(1),
        }
    }
}

/// One word with its time in the audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedWord {
    /// The word as written, with its punctuation.
    pub text: String,
    /// Where it begins, in milliseconds.
    pub start_ms: u32,
    /// Where it ends, in milliseconds.
    pub end_ms: u32,
}

/// The words of a transcript, each from the token its first letter is in
/// to the token after its last.
///
/// # Arguments
///
/// * `text` - The transcript's bytes.
/// * `ends` - For each token, the length of the text up to and including
///   it.
/// * `starts_ms` - Where each token begins, then where the last one ends:
///   one more than there are tokens.
///
/// # Returns
///
/// The words split at white space. Punctuation stays on its word and
/// does not stretch it: a word lasts from its first letter or digit to
/// its last. Empty when `starts_ms` is not one longer than `ends`.
#[must_use]
pub fn words(text: &[u8], ends: &[usize], starts_ms: &[u32]) -> Vec<TimedWord> {
    if ends.is_empty() || starts_ms.len() != ends.len() + 1 {
        return Vec::new();
    }
    let last = ends.len() - 1;
    let mut out = Vec::new();
    let mut offset = 0;
    for word in text.split(u8::is_ascii_whitespace) {
        let at = offset;
        offset += word.len() + 1;
        if word.is_empty() {
            continue;
        }
        let shown = String::from_utf8_lossy(word);
        // The letters and digits of the word, where it is whole
        // characters; otherwise all of it.
        let (from, to) = match std::str::from_utf8(word) {
            Ok(valid) => {
                let first = valid.char_indices().find(|(_, c)| c.is_alphanumeric());
                let after = valid
                    .char_indices()
                    .rev()
                    .find(|(_, c)| c.is_alphanumeric());
                (
                    first.map_or(0, |(index, _)| index),
                    after.map_or(word.len(), |(index, c)| index + c.len_utf8()),
                )
            }
            Err(_) => (0, word.len()),
        };
        let first_token = ends.iter().position(|end| *end > at + from).unwrap_or(last);
        let last_token = ends
            .iter()
            .position(|end| *end >= at + to)
            .unwrap_or(last)
            .max(first_token);
        let start_ms = starts_ms.get(first_token).copied().unwrap_or_default();
        let end_ms = starts_ms.get(last_token + 1).copied().unwrap_or(start_ms);
        out.push(TimedWord {
            text: shown.into_owned(),
            start_ms,
            end_ms: end_ms.max(start_ms),
        });
    }
    out
}

/// Moves word edges out of pauses.
///
/// For each pause, the word that mostly sounds after it starts at the
/// pause's end when it began inside or shortly after the pause, and the
/// word before it ends at the pause's start when it ran into the pause.
/// Words away from a pause are left as they are.
///
/// # Arguments
///
/// * `words` - The words in order.
/// * `gaps` - The quiet stretches of the same audio, in order.
pub fn leave_pauses(words: &mut [TimedWord], gaps: &[Gap]) {
    for gap in gaps {
        let (quiet_from, quiet_to) = (i64::from(gap.start_ms), i64::from(gap.end_ms));
        // The first word with more of its sound after the pause than
        // before it.
        let after = words.iter().position(|word| {
            let (start, end) = (i64::from(word.start_ms), i64::from(word.end_ms));
            (end - quiet_to).max(0) > (quiet_from - start).max(0)
        });
        let Some(after) = after else {
            continue;
        };
        if let Some(word) = words.get_mut(after) {
            let (start, end) = (i64::from(word.start_ms), i64::from(word.end_ms));
            if start < quiet_to + START_REACH_MS
                && end > quiet_to + KEPT_MS
                && start > quiet_from - EDGE_REACH_MS
            {
                word.start_ms = gap.end_ms;
            }
        }
        if let Some(word) = after
            .checked_sub(1)
            .and_then(|before| words.get_mut(before))
        {
            let (start, end) = (i64::from(word.start_ms), i64::from(word.end_ms));
            if end > quiet_from - EDGE_REACH_MS && start < quiet_from - KEPT_MS {
                word.end_ms = gap.start_ms;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A word from `start_ms` to `end_ms`.
    fn word(start_ms: u32, end_ms: u32) -> TimedWord {
        TimedWord {
            text: "word".into(),
            start_ms,
            end_ms,
        }
    }

    /// The times of words.
    fn times(words: &[TimedWord]) -> Vec<(u32, u32)> {
        words.iter().map(|w| (w.start_ms, w.end_ms)).collect()
    }

    #[test]
    fn tokens_begin_where_the_heads_listen() {
        // Two control rows, then five rows that listen to frames 0-9,
        // 10-29, 30-34, 35-59 and (the end mark) 60-79, in both heads.
        let edges = [0, 0, 0, 10, 30, 35, 60, 80];
        let (rows, width) = (7, 100);
        let mut head = vec![1e-4f32; rows * width];
        for row in 2..rows {
            for frame in edges[row]..edges[row + 1] {
                head[row * width + frame] = 0.05;
            }
        }
        let attention = Attention {
            heads: 2,
            rows,
            width,
            values: [head.clone(), head].concat(),
        };
        let frames = token_frames(&attention, 2, 80);
        assert_eq!(frames.len(), 5);
        for (found, expected) in frames.iter().zip([0usize, 10, 30, 35, 60]) {
            assert!(found.abs_diff(expected) <= 3, "{found} for {expected}");
        }
        assert!(frames.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn attention_of_another_size_gives_no_frames() {
        let attention = |heads, rows, width, len| Attention {
            heads,
            rows,
            width,
            values: vec![0.1; len],
        };
        assert!(token_frames(&attention(2, 3, 4, 23), 1, 4).is_empty());
        assert!(token_frames(&attention(0, 3, 4, 0), 1, 4).is_empty());
        assert!(token_frames(&attention(1, 3, 0, 0), 1, 4).is_empty());
        assert!(token_frames(&attention(1, 2, 4, 8), 2, 4).is_empty());
        assert!(token_frames(&attention(usize::MAX, 2, 4, 8), 1, 4).is_empty());
        // No frame with sound still places every row, on the one frame
        // read.
        assert_eq!(token_frames(&attention(1, 3, 4, 12), 1, 0), [0, 0]);
        // One row on many frames starts at the first.
        assert_eq!(token_frames(&attention(1, 2, 4, 8), 1, 4), [0]);
    }

    #[test]
    fn words_span_their_tokens_without_their_punctuation() {
        let text = "¿Qué tal, amigo?";
        let ends = [
            "¿",
            "¿Qué",
            "¿Qué tal",
            "¿Qué tal,",
            "¿Qué tal, ami",
            "¿Qué tal, amigo",
            text,
        ]
        .map(str::len);
        let starts = [0, 1000, 2000, 3000, 5000, 6000, 7000, 9000];
        let found = words(text.as_bytes(), &ends, &starts);
        let listed: Vec<(&str, u32, u32)> = found
            .iter()
            .map(|w| (w.text.as_str(), w.start_ms, w.end_ms))
            .collect();
        assert_eq!(
            listed,
            [
                ("¿Qué", 1000, 2000),
                ("tal,", 2000, 3000),
                ("amigo?", 5000, 7000)
            ]
        );
    }

    #[test]
    fn words_of_broken_text_and_mismatched_lists_are_handled() {
        // A word that is not whole characters keeps all its tokens; a
        // word of punctuation only has no letters and keeps them too.
        let text = [b' ', 0xC3, b' ', b'-', b'-'];
        let found = words(&text, &[2, 5], &[100, 200, 300]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].text, "\u{FFFD}");
        assert_eq!((found[0].start_ms, found[0].end_ms), (100, 200));
        assert_eq!((found[1].start_ms, found[1].end_ms), (200, 300));
        // Times that go back still give an end at or after the start.
        let back = words(b"a b", &[1, 3], &[500, 400, 300]);
        assert_eq!(times(&back), [(500, 500), (400, 400)]);
        assert!(words(b"a", &[1], &[0]).is_empty());
        assert!(words(b"a", &[], &[0]).is_empty());
    }

    #[test]
    fn a_pause_is_left_to_neither_word() {
        let gap = [Gap {
            start_ms: 1000,
            end_ms: 1800,
        }];
        // The first word ends early; the second begins inside the pause.
        let mut early = [word(400, 950), word(1250, 2400), word(2400, 2700)];
        leave_pauses(&mut early, &gap);
        assert_eq!(times(&early), [(400, 1000), (1800, 2400), (2400, 2700)]);
        // A late start is pulled to the pause's end; a word away from the
        // pause stays.
        let mut late = [word(0, 500), word(500, 900), word(1950, 2400)];
        leave_pauses(&mut late, &gap);
        assert_eq!(times(&late), [(0, 500), (500, 1000), (1800, 2400)]);
        // A pause after the last word, and one far from any word edge,
        // change nothing.
        let mut last = [word(0, 500)];
        leave_pauses(&mut last, &gap);
        assert_eq!(times(&last), [(0, 500)]);
        let mut far = [word(0, 300), word(3000, 3500)];
        leave_pauses(&mut far, &gap);
        assert_eq!(times(&far), [(0, 300), (3000, 3500)]);
    }
}
