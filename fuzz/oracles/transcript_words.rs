//! Shared oracle for the `transcript_words` fuzz target and the
//! `bookclerk-transcript` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is one stored segment of a transcript's words: bytes the
//! database plugin hands back. The invariants:
//!
//! - reading never panics, and a refused segment leaves no word behind;
//! - an accepted one holds words of 1 to [`words::MAX_WORD_BYTES`] bytes,
//!   each once, in byte order, each said at least once, none with a space
//!   or a control character;
//! - its words, written again, read back the same and are no longer than
//!   the input, unless that is so near the limit that they take a second
//!   segment, whose first word is then spelled in full;
//! - the input read as ASCII text gives the counts a plain split gives,
//!   once initials and grouped digits are put together and no more than
//!   [`words::MAX_WORDS`] different words are kept, the first ones, and
//!   those survive being written and read.

use std::collections::BTreeMap;

use bookclerk_transcript::words::{self, SpokenWords};

/// Writes `spoken` and reads it back; panics unless it is the same.
fn round_trip(spoken: &SpokenWords) -> Vec<Vec<u8>> {
    let segments = spoken.to_segments();
    let mut again = SpokenWords::default();
    for segment in &segments {
        assert!(segment.len() <= words::MAX_SEGMENT_BYTES);
        assert_eq!(again.read_segment(segment), Ok(()));
    }
    assert_eq!(&again, spoken, "round trip");
    segments
}

/// Runs every invariant on one input; panics on a violation.
pub fn check(data: &[u8]) {
    let mut read = SpokenWords::default();
    if read.read_segment(data).is_ok() {
        assert!(data.len() <= words::MAX_SEGMENT_BYTES);
        let mut before = "";
        for (word, count) in read.iter() {
            assert!((1..=words::MAX_WORD_BYTES).contains(&word.len()));
            assert!(before < word && count > 0);
            assert!(!word.contains(|c: char| c.is_whitespace() || c.is_control()));
            before = word;
        }
        let segments = round_trip(&read);
        let near_limit = data.len() + words::MAX_WORD_BYTES + 8 > words::MAX_SEGMENT_BYTES;
        let short = |most: usize| segments.iter().map(Vec::len).sum::<usize>() <= most;
        assert!(
            match segments.len() {
                1 => short(data.len()),
                2 => near_limit && short(data.len() + words::MAX_WORD_BYTES + 1),
                _ => false,
            },
            "written longer than it was read"
        );
    } else {
        assert!(read.is_empty(), "a refused segment left words");
    }

    let Some(text) = std::str::from_utf8(data).ok().filter(|t| t.is_ascii()) else {
        return;
    };
    let mark = |c: char| matches!(c, '\'' | '`' | '-');
    // Where each word starts and ends in the text.
    let bytes = text.as_bytes();
    let inside = |at: usize| bytes[at].is_ascii_alphanumeric() || mark(char::from(bytes[at]));
    let mut entries: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let end = (at..bytes.len())
            .find(|at| !inside(*at))
            .unwrap_or(bytes.len());
        let start = at + (text[at..end].len() - text[at..end].trim_start_matches(mark).len());
        let stop = start + text[start..end].trim_end_matches(mark).len();
        if start < stop {
            entries.push((start, stop));
        }
        at = end + 1;
    }
    let mut plain: BTreeMap<String, u32> = BTreeMap::new();
    // Too long a word is left out, and so is a new one once there are
    // `MAX_WORDS`.
    let mut count = |word: String| {
        let full = plain.len() >= words::MAX_WORDS;
        if word.len() <= words::MAX_WORD_BYTES && (!full || plain.contains_key(&word)) {
            *plain.entry(word).or_default() += 1;
        }
    };
    let mut open = String::new();
    for (n, (start, stop)) in entries.iter().enumerate() {
        let word = text[*start..*stop].to_ascii_lowercase();
        let gap = n
            .checked_sub(1)
            .map_or("", |before| &text[entries[before].1..*start]);
        let alone = |word: &str| word.len() == 1 && word.as_bytes()[0].is_ascii_alphabetic();
        // The pieces of the gap with space on both sides.
        let pieces: Vec<&str> = gap.split(char::is_whitespace).collect();
        let marked = (1..pieces.len().saturating_sub(1)).any(|n| !pieces[n].is_empty());
        let initials = !marked && alone(&word) && open.split('.').all(alone);
        let digits = [".", ","].contains(&gap)
            && bytes[start - 2].is_ascii_digit()
            && bytes[*start].is_ascii_digit();
        if (initials || digits) && open.len() + word.len() < words::MAX_WORD_BYTES {
            open = format!("{open}{}{word}", if digits { gap } else { "." });
            continue;
        }
        let ended = std::mem::replace(&mut open, word);
        if n > 0 {
            count(ended);
        }
    }
    if !open.is_empty() {
        count(open);
    }
    let mut spoken = SpokenWords::default();
    spoken.add_text(text);
    assert!(
        spoken
            .iter()
            .eq(plain.iter().map(|(word, count)| (word.as_str(), *count))),
        "another count than a plain split's"
    );
    round_trip(&spoken);
}
