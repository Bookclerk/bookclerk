//! Captions of an audio file, from its transcript.
//!
//! A stretch of a transcript is as long as the speech model listened in
//! one run, far more than fits on a screen at once. [`cues`] cuts the
//! stretches into cues a reader can follow, and [`to_vtt`] writes them as
//! a WebVTT file. Where the transcript has a time for every word a cue
//! starts and ends with its words; where it has none, a stretch's time is
//! shared among its cues by the length of their text, which is close
//! enough to read along and not enough to highlight a word.
//!
//! Times are milliseconds from the start of the audio file, as in the
//! transcript: one caption file belongs to one audio file.

use crate::file::Transcript;

/// Names the rules below: raised whenever the same transcript would be
/// cut into other cues, so a caller holding captions of older rules reads
/// them again.
pub const FORMAT: u32 = 1;

/// Most characters on one line of a cue.
pub const LINE_CHARS: usize = 42;

/// Most characters in one cue: two lines. A single word longer than a
/// line is a cue of its own.
pub const CUE_CHARS: usize = 2 * LINE_CHARS;

/// Longest a cue stays up, in milliseconds, when its words say when they
/// are spoken.
pub const CUE_MS: u64 = 7_000;

/// A silence between two words, in milliseconds, from which the second
/// starts a new cue.
pub const PAUSE_MS: u64 = 700;

/// One caption: text shown from a time to a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    /// When the cue appears, in milliseconds from the start of the file.
    pub start_ms: u64,
    /// When it goes; after it appears.
    pub end_ms: u64,
    /// One or two lines of at most [`LINE_CHARS`] characters each, or one
    /// line that is a single longer word; without line breaks inside,
    /// never empty.
    pub lines: Vec<String>,
}

impl Cue {
    /// The cue's words on one line.
    #[must_use]
    pub fn text(&self) -> String {
        self.lines.join(" ")
    }
}

/// A word with when it is spoken.
struct Timed<'a> {
    /// The word as written.
    word: &'a str,
    /// When it starts.
    start_ms: u64,
    /// When it ends; not before it starts.
    end_ms: u64,
}

/// Characters in `text`.
fn chars(text: &str) -> usize {
    text.chars().count()
}

/// Whether `word` ends a sentence.
fn ends_sentence(word: &str) -> bool {
    word.trim_end_matches(['"', '\'', ')', '”', '’', '»'])
        .ends_with(['.', '!', '?', '…'])
}

/// `words` on one line, or on two of about the same length when one line
/// would be longer than [`LINE_CHARS`].
fn lines(words: &[&str]) -> Vec<String> {
    let whole = words.join(" ");
    let total = chars(&whole);
    if total <= LINE_CHARS || words.len() < 2 {
        return vec![whole];
    }
    // The break after which the first line is nearest to half the text
    // while both lines fit; the most even break when no break fits.
    let mut best = 1;
    let mut best_cost = usize::MAX;
    let mut first = 0;
    for at in 1..words.len() {
        first += chars(words[at - 1]) + usize::from(at > 1);
        let second = total - first - 1;
        let over = first.saturating_sub(LINE_CHARS) + second.saturating_sub(LINE_CHARS);
        let cost = over * 1_000 + first.abs_diff(second);
        if cost < best_cost {
            best_cost = cost;
            best = at;
        }
    }
    vec![words[..best].join(" "), words[best..].join(" ")]
}

/// The words of a stretch with their times: the model's when the stretch
/// has them, otherwise the stretch's time shared out by length.
fn timed(stretch: &crate::file::Stretch) -> Vec<Timed<'_>> {
    if !stretch.words.is_empty() {
        return stretch
            .words
            .iter()
            .map(|word| Timed {
                word: word.0.as_str(),
                start_ms: word.1,
                end_ms: word.2.max(word.1),
            })
            .collect();
    }
    let words: Vec<&str> = stretch.text.split_whitespace().collect();
    // Each word takes its characters and the space after it.
    let total: u64 = words
        .iter()
        .map(|word| {
            u64::try_from(chars(word))
                .unwrap_or(u64::MAX)
                .saturating_add(1)
        })
        .fold(0, u64::saturating_add)
        .max(1);
    let span = stretch.end_ms.saturating_sub(stretch.start_ms);
    let at = |done: u64| {
        let share = u128::from(span) * u128::from(done) / u128::from(total);
        stretch
            .start_ms
            .saturating_add(u64::try_from(share).unwrap_or(u64::MAX))
    };
    let mut done = 0_u64;
    words
        .into_iter()
        .map(|word| {
            let start_ms = at(done);
            done = done.saturating_add(
                u64::try_from(chars(word))
                    .unwrap_or(u64::MAX)
                    .saturating_add(1),
            );
            Timed {
                word,
                start_ms,
                end_ms: at(done),
            }
        })
        .collect()
}

/// The captions of a transcript, in order, none overlapping.
///
/// A cue ends at the end of a stretch, before a word that would make it
/// longer than [`CUE_CHARS`], after [`CUE_MS`], at a silence of
/// [`PAUSE_MS`], and after a sentence once it holds a line of text. The
/// last three need a time for every word; without them a stretch's cues
/// follow from its text alone. Every word of the transcript is in
/// exactly one cue, in spoken order.
///
/// # Arguments
///
/// * `transcript` - One audio file's transcript.
#[must_use]
pub fn cues(transcript: &Transcript) -> Vec<Cue> {
    let mut cues: Vec<Cue> = Vec::new();
    for stretch in &transcript.stretches {
        let exact = !stretch.words.is_empty();
        let words = timed(stretch);
        let mut from = 0;
        while from < words.len() {
            let mut to = from + 1;
            let mut length = chars(words[from].word);
            while to < words.len() {
                let next = &words[to];
                let longer = length + 1 + chars(next.word);
                let last = &words[to - 1];
                let spoken = exact
                    && (next.end_ms.saturating_sub(words[from].start_ms) > CUE_MS
                        || next.start_ms.saturating_sub(last.end_ms) >= PAUSE_MS);
                let said = length >= LINE_CHARS && ends_sentence(last.word);
                // Under the most characters is not enough: the words
                // must also break into two lines that each fit.
                let candidate: Vec<&str> = words[from..=to].iter().map(|word| word.word).collect();
                let fits = longer <= CUE_CHARS
                    && lines(&candidate)
                        .iter()
                        .all(|line| chars(line) <= LINE_CHARS);
                if !fits || spoken || said {
                    break;
                }
                length = longer;
                to += 1;
            }
            // After the cue before it, and never of no length: a player
            // drops a cue that ends where it starts.
            let after = cues.last().map_or(0, |cue| cue.end_ms);
            let start_ms = words[from].start_ms.max(after);
            let end_ms = words[to - 1].end_ms.max(start_ms.saturating_add(1));
            let text: Vec<&str> = words[from..to].iter().map(|word| word.word).collect();
            cues.push(Cue {
                start_ms,
                end_ms,
                lines: lines(&text),
            });
            from = to;
        }
    }
    cues
}

/// `ms` as a WebVTT timestamp, `hh:mm:ss.ttt`.
fn timestamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}

/// `line` as WebVTT cue text: the three characters that start markup or
/// an arrow are written as entities.
fn escaped(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// `cues` as a WebVTT file.
///
/// # Arguments
///
/// * `cues` - The captions, in order ([`cues`]).
#[must_use]
pub fn to_vtt(cues: &[Cue]) -> String {
    let mut out = String::from("WEBVTT\n");
    for cue in cues {
        out.push('\n');
        out.push_str(&timestamp(cue.start_ms));
        out.push_str(" --> ");
        out.push_str(&timestamp(cue.end_ms));
        out.push('\n');
        for line in &cue.lines {
            out.push_str(&escaped(line));
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{Header, Stretch, Word, FORMAT};
    use crate::plan::Mode;

    /// A transcript of `stretches`.
    fn transcript(stretches: Vec<Stretch>) -> Transcript {
        Transcript {
            header: Header {
                transcript: FORMAT,
                model: "@speech/tiny".into(),
                revision: "r1".into(),
                mode: Mode::Full,
                duration_ms: 3_600_000,
                language: None,
                word_times: stretches.iter().any(|stretch| !stretch.words.is_empty()),
                covered: vec![(0, 3_600_000)],
            },
            stretches,
        }
    }

    /// A stretch of `text` with no word times.
    fn plain(start_ms: u64, end_ms: u64, text: &str) -> Stretch {
        Stretch {
            start_ms,
            end_ms,
            text: text.to_owned(),
            confidence: None,
            words: Vec::new(),
        }
    }

    /// A stretch whose words are each `(word, start, end)`.
    fn worded(words: &[(&str, u64, u64)]) -> Stretch {
        Stretch {
            start_ms: words[0].1,
            end_ms: words[words.len() - 1].2.max(words[0].1 + 1),
            text: words
                .iter()
                .map(|(word, _, _)| *word)
                .collect::<Vec<_>>()
                .join(" "),
            confidence: None,
            words: words
                .iter()
                .map(|(word, start, end)| Word((*word).to_owned(), *start, *end))
                .collect(),
        }
    }

    /// The cues as `(start, end, lines)`.
    fn shown(cues: &[Cue]) -> Vec<(u64, u64, Vec<&str>)> {
        cues.iter()
            .map(|cue| {
                (
                    cue.start_ms,
                    cue.end_ms,
                    cue.lines.iter().map(String::as_str).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_short_stretch_is_one_cue_on_one_line() {
        let heard = transcript(vec![plain(1_000, 3_000, "Call me Ishmael.")]);
        assert_eq!(
            shown(&cues(&heard)),
            vec![(1_000, 3_000, vec!["Call me Ishmael."])]
        );
    }

    #[test]
    fn a_long_line_is_broken_near_its_middle() {
        let text = "It was the best of times, it was the worst of times, it was";
        let heard = transcript(vec![plain(0, 6_000, text)]);
        let cues = cues(&heard);
        assert_eq!(cues.len(), 1);
        assert_eq!(
            cues[0].lines,
            vec![
                "It was the best of times, it",
                "was the worst of times, it was"
            ]
        );
        assert!(cues[0].lines.iter().all(|line| chars(line) <= LINE_CHARS));
        assert_eq!(cues[0].text(), text);
    }

    #[test]
    fn a_stretch_without_word_times_shares_its_time_by_length() {
        // 40 words of four letters: five characters each with the space.
        let text = vec!["word"; 40].join(" ");
        let heard = transcript(vec![plain(10_000, 30_000, &text)]);
        let cues = cues(&heard);
        // 17 words are 84 characters, but no break gives two lines of 42
        // or fewer (8 and 9 words are 39 and 44), so a cue holds 16.
        assert_eq!(
            cues.iter()
                .map(|cue| (cue.start_ms, cue.end_ms, cue.text().split(' ').count()))
                .collect::<Vec<_>>(),
            vec![
                (10_000, 18_000, 16),
                (18_000, 26_000, 16),
                (26_000, 30_000, 8)
            ]
        );
        assert!(cues
            .iter()
            .flat_map(|cue| &cue.lines)
            .all(|line| chars(line) <= LINE_CHARS));
    }

    #[test]
    fn word_times_end_a_cue_at_a_pause_and_after_seven_seconds() {
        let heard = transcript(vec![worded(&[
            ("One", 0, 400),
            ("two.", 500, 900),
            // A pause of 700 ms.
            ("Three", 1_600, 2_000),
            ("four", 2_100, 3_400),
            // Would end later than seven seconds after "Three" began.
            ("five", 8_000, 8_700),
        ])]);
        assert_eq!(
            shown(&cues(&heard)),
            vec![
                (0, 900, vec!["One two."]),
                (1_600, 3_400, vec!["Three four"]),
                (8_000, 8_700, vec!["five"]),
            ]
        );
    }

    #[test]
    fn a_sentence_ends_a_cue_that_holds_a_line() {
        let mut words = Vec::new();
        let mut at = 0;
        for word in "The quick brown fox jumps over the lazy dog again.".split(' ') {
            words.push((word, at, at + 200));
            at += 250;
        }
        words.push(("Then", at, at + 200));
        words.push(("it", at + 250, at + 450));
        words.push(("slept.\"", at + 500, at + 700));
        let cues = cues(&transcript(vec![worded(&words)]));
        assert_eq!(
            cues.iter().map(Cue::text).collect::<Vec<_>>(),
            vec![
                "The quick brown fox jumps over the lazy dog again.",
                "Then it slept.\""
            ]
        );
        assert!(ends_sentence("slept.\""));
        assert!(!ends_sentence("slept"));
    }

    #[test]
    fn cues_never_overlap_and_never_have_no_length() {
        // Words out of order and of no length, as a careless model
        // might write them.
        let heard = transcript(vec![
            worded(&[("a", 1_000, 1_000), ("b", 1_000, 1_000)]),
            Stretch {
                start_ms: 1_000,
                end_ms: 1_001,
                ..worded(&[("c", 500, 500)])
            },
        ]);
        let cues = cues(&heard);
        assert_eq!(
            shown(&cues),
            vec![(1_000, 1_001, vec!["a b"]), (1_001, 1_002, vec!["c"])]
        );
    }

    #[test]
    fn a_word_too_long_for_a_cue_stands_alone() {
        let long = "x".repeat(100);
        let heard = transcript(vec![plain(0, 4_000, &format!("a {long} b"))]);
        let cues = cues(&heard);
        assert_eq!(
            cues.iter().map(Cue::text).collect::<Vec<_>>(),
            vec!["a".to_owned(), long, "b".to_owned()]
        );
        // A word longer than a line has a cue of its own too.
        let first = "y".repeat(40);
        let second = "z".repeat(43);
        let both = cues_of_text(&format!("{first} {second}"));
        assert_eq!(both, vec![vec![first], vec![second]]);
    }

    /// The lines of each cue of one stretch of `text`.
    fn cues_of_text(text: &str) -> Vec<Vec<String>> {
        cues(&transcript(vec![plain(0, 4_000, text)]))
            .into_iter()
            .map(|cue| cue.lines)
            .collect()
    }

    #[test]
    fn a_file_with_nothing_said_has_only_the_header() {
        assert_eq!(to_vtt(&cues(&transcript(Vec::new()))), "WEBVTT\n");
    }

    #[test]
    fn the_file_escapes_markup_and_counts_hours() {
        let heard = transcript(vec![
            plain(0, 1_500, "Q&A <at> noon --> then"),
            plain(3_723_004, 3_725_000, "later"),
        ]);
        assert_eq!(
            to_vtt(&cues(&heard)),
            "WEBVTT\n\n00:00:00.000 --> 00:00:01.500\nQ&amp;A &lt;at&gt; noon --&gt; then\n\n\
             01:02:03.004 --> 01:02:05.000\nlater\n"
        );
    }
}
