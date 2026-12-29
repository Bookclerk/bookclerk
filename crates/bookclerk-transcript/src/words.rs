//! The words of a transcript and how often each is said, for a search by
//! word (`docs/adr/transcripts.md`, *Words*).
//!
//! A library's search index is kept by every node, and the transcript
//! files only by the node whose destination holds the audio. So the words
//! go into the library's database, where every node reads them:
//! [`SpokenWords`] counts them, [`SpokenWords::to_segments`] writes them
//! small and [`SpokenWords::read_segment`] reads them back. The order in
//! which they were said is not kept, so the text cannot be made from them.
//!
//! The words are kept as they were written, in lowercase, and not as the
//! index looks them up: an index that folds or stems words another way is
//! built again from the same rows. What such a reader has to see together
//! is one entry: a word with its apostrophes and hyphens, a run of initials
//! (`J. R. R.` is `j.r.r`) and a number in groups (`2,000`).

use std::collections::BTreeMap;

use crate::file::Transcript;

/// Layout of a segment, its first byte.
pub const FORMAT: u8 = 1;

/// Most bytes in one segment, so a row of it stays well under the smallest
/// value a database plugin accepts.
pub const MAX_SEGMENT_BYTES: usize = 24 * 1024;

/// Longest word kept, in bytes: 40 characters of any script. What is
/// longer is no word.
pub const MAX_WORD_BYTES: usize = 160;

/// Most distinct words one transcript keeps, more than any book has. Words
/// first said after that many are left out.
pub const MAX_WORDS: usize = 1 << 17;

/// Most bytes a count takes: seven bits of a 32-bit number in each.
const MAX_COUNT_BYTES: usize = 5;

/// Marks written inside a word: apostrophes and the hyphen.
const INSIDE_MARKS: [char; 6] = ['\'', '\u{2018}', '\u{2019}', '\u{2BC}', '`', '-'];

/// Why a stored segment was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WordsError {
    /// The segment is empty or longer than [`MAX_SEGMENT_BYTES`].
    #[error("a segment of spoken words has a wrong length")]
    Length,
    /// The segment has another layout than [`FORMAT`].
    #[error("a segment of spoken words has an unknown layout")]
    Format,
    /// The segment ends inside a word or its count.
    #[error("a segment of spoken words is cut off")]
    CutOff,
    /// A word is empty, too long, no text, holds a space or a control
    /// character, or is not after the one before it.
    #[error("a segment of spoken words holds a malformed word")]
    Word,
    /// A count is zero or no 32-bit number.
    #[error("a segment of spoken words holds a malformed count")]
    Count,
}

/// Distinct words with how often each is said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpokenWords {
    /// How often each word is said, at least once.
    counts: BTreeMap<String, u32>,
}

/// Whether `c` is an accent written as a character of its own.
fn is_accent(c: char) -> bool {
    ('\u{300}'..='\u{36F}').contains(&c)
}

/// Whether `c` is part of a word: a letter, a digit, an accent written as
/// a character of its own, or one of [`INSIDE_MARKS`].
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || is_accent(c) || INSIDE_MARKS.contains(&c)
}

/// What parts `next` from the entry `run` when it goes on that entry, and
/// `between` is all that stands between them in the text
/// ([`SpokenWords::add_text`]); `None` when `next` starts an entry of its
/// own. An entry that would grow past [`MAX_WORD_BYTES`] ends instead.
fn joined_by(run: &str, between: &str, next: &str) -> Option<char> {
    if run.len() + 1 + next.len() > MAX_WORD_BYTES {
        return None;
    }
    let letter = |word: &str| {
        let mut chars = word.chars().filter(|c| !is_accent(*c));
        chars.next().is_some_and(char::is_alphabetic) && chars.next().is_none()
    };
    let digit = |c: Option<char>| c.is_some_and(char::is_numeric);
    if digit(run.chars().next_back()) && digit(next.chars().next()) {
        return match between {
            "." => Some('.'),
            "," => Some(','),
            _ => None,
        };
    }
    // A mark with space on both sides (`X & Y`) parts two letters, as it
    // does in what a person types.
    let stands_alone = |between: &str| {
        let mut marks = between.split(char::is_whitespace).skip(1).peekable();
        std::iter::from_fn(|| marks.next().filter(|_| marks.peek().is_some()))
            .any(|mark| !mark.is_empty())
    };
    (letter(next) && run.split('.').all(letter) && !stands_alone(between)).then_some('.')
}

/// How many bytes `a` and `b` start with in common, at most 255.
fn shared_start(a: &str, b: &str) -> u8 {
    let same = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    u8::try_from(same).unwrap_or(u8::MAX)
}

/// The next byte of `bytes`, which moves past it.
///
/// # Errors
///
/// [`WordsError::CutOff`] when none is left.
fn next_byte(bytes: &mut &[u8]) -> Result<u8, WordsError> {
    let (first, rest) = bytes.split_first().ok_or(WordsError::CutOff)?;
    *bytes = rest;
    Ok(*first)
}

/// The count at the start of `bytes`, which moves past it: seven bits in
/// each byte, the lowest first, every byte but the last with its high bit
/// set.
///
/// # Errors
///
/// [`WordsError::CutOff`] when it does not end, [`WordsError::Count`] when
/// it is zero or more than 32 bits.
fn read_count(bytes: &mut &[u8]) -> Result<u32, WordsError> {
    let mut count = 0_u64;
    for place in 0..MAX_COUNT_BYTES {
        let byte = next_byte(bytes)?;
        count |= u64::from(byte & 0x7F) << (7 * place);
        if byte & 0x80 == 0 {
            return u32::try_from(count)
                .ok()
                .filter(|count| *count > 0)
                .ok_or(WordsError::Count);
        }
    }
    Err(WordsError::Count)
}

/// Writes `count` the way [`read_count`] reads it.
fn write_count(mut count: u32, into: &mut Vec<u8>) {
    loop {
        let [low, ..] = (count & 0x7F).to_le_bytes();
        count >>= 7;
        if count == 0 {
            into.push(low);
            return;
        }
        into.push(low | 0x80);
    }
}

impl SpokenWords {
    /// The words of `transcripts`, the files of one copy.
    #[must_use]
    pub fn of<'a>(transcripts: impl IntoIterator<Item = &'a Transcript>) -> Self {
        let mut words = Self::default();
        for transcript in transcripts {
            for stretch in &transcript.stretches {
                words.add_text(&stretch.text);
            }
        }
        words
    }

    /// Counts the words of `text`. Letters that stand alone one after
    /// another are the initials of one name and count as one word, unless a
    /// mark stands alone between them (`X & Y`); so do digits with a period
    /// or a comma between them.
    pub fn add_text(&mut self, text: &str) {
        let mut run = String::new();
        // What stands between the last word and this one.
        let mut between = String::new();
        for part in text.split_inclusive(|c| !in_word(c)) {
            let end = part.chars().next_back().filter(|c| !in_word(*c));
            let raw = end.map_or(part, |c| &part[..part.len() - c.len_utf8()]);
            // A mark at an edge of a word is no part of it, and parts it from
            // what is on that side.
            let word = raw.trim_start_matches(INSIDE_MARKS);
            if word.len() < raw.len() {
                between.push('-');
            }
            let trimmed = word.trim_end_matches(INSIDE_MARKS);
            if !trimmed.is_empty() {
                let next = trimmed.to_lowercase();
                if let Some(mark) = joined_by(&run, &between, &next) {
                    run.push(mark);
                } else if !run.is_empty() {
                    self.add(std::mem::take(&mut run), 1);
                }
                run.push_str(&next);
                between.clear();
                if trimmed.len() < word.len() {
                    between.push('-');
                }
            }
            between.extend(end);
        }
        if !run.is_empty() {
            self.add(run, 1);
        }
    }

    /// Counts `word` as said `times` more.
    fn add(&mut self, word: String, times: u32) {
        if word.len() > MAX_WORD_BYTES {
            return;
        }
        if let Some(count) = self.counts.get_mut(&word) {
            *count = count.saturating_add(times);
        } else if self.counts.len() < MAX_WORDS {
            self.counts.insert(word, times);
        }
    }

    /// Counts every word of `other` as said here too.
    pub fn merge(&mut self, other: Self) {
        for (word, count) in other.counts {
            self.add(word, count);
        }
    }

    /// Whether no word was said.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }

    /// Each word with how often it is said, in byte order of the words.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> + Clone {
        self.counts
            .iter()
            .map(|(word, count)| (word.as_str(), *count))
    }

    /// The words in segments of at most [`MAX_SEGMENT_BYTES`], each
    /// readable on its own; one segment without words when there are none.
    ///
    /// A segment is [`FORMAT`] and then each word, in byte order: how many
    /// bytes it starts with in common with the word before it in the
    /// segment, how many bytes follow, those bytes, and the count.
    #[must_use]
    pub fn to_segments(&self) -> Vec<Vec<u8>> {
        let mut segments = Vec::new();
        let mut segment = vec![FORMAT];
        let mut before = "";
        for (word, count) in &self.counts {
            // The two lengths, the word and its count.
            if segment.len() + 2 + word.len() + MAX_COUNT_BYTES > MAX_SEGMENT_BYTES {
                segments.push(std::mem::replace(&mut segment, vec![FORMAT]));
                before = "";
            }
            let shared = shared_start(before, word);
            let rest = word
                .as_bytes()
                .get(usize::from(shared)..)
                .unwrap_or_default();
            segment.push(shared);
            // A word is at most `MAX_WORD_BYTES` long, which one byte holds.
            segment.push(u8::try_from(rest.len()).unwrap_or(u8::MAX));
            segment.extend_from_slice(rest);
            write_count(*count, &mut segment);
            before = word;
        }
        segments.push(segment);
        segments
    }

    /// Adds the words of one stored `segment` to these.
    ///
    /// # Errors
    ///
    /// Returns what is wrong with a segment [`Self::to_segments`] did not
    /// write; no word of it is added then.
    pub fn read_segment(&mut self, segment: &[u8]) -> Result<(), WordsError> {
        if segment.len() > MAX_SEGMENT_BYTES {
            return Err(WordsError::Length);
        }
        let (format, mut rest) = segment.split_first().ok_or(WordsError::Length)?;
        if *format != FORMAT {
            return Err(WordsError::Format);
        }
        let mut read: Vec<(String, u32)> = Vec::new();
        while !rest.is_empty() {
            let before = read.last().map_or("", |(word, _)| word.as_str());
            let shared = usize::from(next_byte(&mut rest)?);
            let more = usize::from(next_byte(&mut rest)?);
            let (own, after) = rest.split_at_checked(more).ok_or(WordsError::CutOff)?;
            rest = after;
            let start = before.as_bytes().get(..shared).ok_or(WordsError::Word)?;
            let word = String::from_utf8([start, own].concat()).map_err(|_| WordsError::Word)?;
            // The search index keeps a word to a line, so a space or a line
            // break in one would be read as more than the word.
            let parted = word.contains(|c: char| c.is_whitespace() || c.is_control());
            if word.is_empty() || word.len() > MAX_WORD_BYTES || parted || word.as_str() <= before {
                return Err(WordsError::Word);
            }
            read.push((word, read_count(&mut rest)?));
        }
        for (word, count) in read {
            self.add(word, count);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of `text`.
    fn words(text: &str) -> SpokenWords {
        let mut words = SpokenWords::default();
        words.add_text(text);
        words
    }

    /// What `segments` hold together.
    fn read(segments: &[Vec<u8>]) -> SpokenWords {
        let mut words = SpokenWords::default();
        for segment in segments {
            words.read_segment(segment).unwrap();
        }
        words
    }

    #[test]
    fn words_are_counted_without_case_or_marks() {
        let words =
            words("The sea, the 'sea'... Sorcerer's twenty-five \u{2014} e\u{301}tranger -");
        assert_eq!(
            words.iter().collect::<Vec<_>>(),
            vec![
                ("e\u{301}tranger", 1),
                ("sea", 2),
                ("sorcerer's", 1),
                ("the", 2),
                ("twenty-five", 1),
            ]
        );
    }

    #[test]
    fn initials_and_grouped_numbers_are_one_word() {
        let counted = |text: &str| {
            words(text)
                .iter()
                .map(|(word, count)| format!("{word} {count}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            counted("J. R. R. Tolkien, J.R.R. and J R R; the U.S."),
            ["and 1", "j.r.r 3", "the 1", "tolkien 1", "u.s 1"]
        );
        assert_eq!(
            counted("2,000 or 3.5, 10, 20 and 1,000,000."),
            [
                "1,000,000 1",
                "10 1",
                "2,000 1",
                "20 1",
                "3.5 1",
                "and 1",
                "or 1"
            ]
        );
        // However they are spaced or accented.
        assert_eq!(
            counted("J.  R.\u{a0} R.\nTolkien; \u{130} A or e\u{301} a, J, R/R."),
            [
                "e\u{301}.a.j.r.r 1",
                "i\u{307}.a 1",
                "j.r.r 1",
                "or 1",
                "tolkien 1"
            ]
        );
        // Neither a mark that stands alone nor another word joins.
        assert_eq!(
            counted("X & Y - Z\n-- b end.Next v2.a"),
            ["a 1", "b 1", "end 1", "next 1", "v2 1", "x 1", "y 1", "z 1"]
        );
    }

    #[test]
    fn a_run_too_long_for_a_word_is_left_out() {
        let longest = "a".repeat(MAX_WORD_BYTES);
        let words = words(&format!("{longest} {longest}a sea"));
        assert_eq!(
            words.iter().map(|(word, _)| word).collect::<Vec<_>>(),
            vec![longest.as_str(), "sea"]
        );
        assert_eq!(read(&words.to_segments()), words);
    }

    #[test]
    fn segments_give_the_words_back() {
        assert_eq!(SpokenWords::default().to_segments(), vec![vec![FORMAT]]);
        assert!(read(&SpokenWords::default().to_segments()).is_empty());

        let mut many = SpokenWords::default();
        for n in 0..20_000_u32 {
            many.add(format!("word{n:05}\u{e9}"), n * 1_000 + 1);
        }
        many.add("said".into(), u32::MAX);
        let segments = many.to_segments();
        assert!(segments.len() > 1);
        assert!(segments.iter().all(|s| s.len() <= MAX_SEGMENT_BYTES));
        assert_eq!(read(&segments), many);
        // The words of two editions of a book are counted together.
        let mut twice = read(&segments);
        twice
            .read_segment(&words("said word00000\u{e9}").to_segments()[0])
            .unwrap();
        assert_eq!(twice.counts["said"], u32::MAX);
        assert_eq!(twice.counts["word00000\u{e9}"], 2);
    }

    #[test]
    fn a_segment_nobody_wrote_is_refused_whole() {
        let refused = |segment: &[u8]| {
            let mut words = SpokenWords::default();
            let error = words.read_segment(segment).unwrap_err();
            assert!(words.is_empty(), "{segment:?}");
            error
        };
        assert_eq!(refused(&[]), WordsError::Length);
        assert_eq!(
            refused(&vec![FORMAT; MAX_SEGMENT_BYTES + 1]),
            WordsError::Length
        );
        assert_eq!(refused(&[FORMAT + 1]), WordsError::Format);
        let good = [FORMAT, 0, 3, b's', b'e', b'a', 2];
        assert!(SpokenWords::default().read_segment(&good).is_ok());
        for end in 2..good.len() {
            assert_eq!(refused(&good[..end]), WordsError::CutOff, "{end}");
        }
        // A count of zero, one that does not end and one past 32 bits.
        assert_eq!(refused(&[FORMAT, 0, 1, b'a', 0]), WordsError::Count);
        assert_eq!(
            refused(&[FORMAT, 0, 1, b'a', 0x80, 0x80, 0x80, 0x80, 0x80, 1]),
            WordsError::Count
        );
        assert_eq!(
            refused(&[FORMAT, 0, 1, b'a', 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]),
            WordsError::Count
        );
        // A line of its own in the search index, with a count nobody wrote.
        for parted in ["a\n4294967295 b", "a b", "a\u{a0}b", "a\r", "\0"] {
            let mut segment = vec![FORMAT, 0, u8::try_from(parted.len()).unwrap()];
            segment.extend_from_slice(parted.as_bytes());
            segment.push(1);
            assert_eq!(refused(&segment), WordsError::Word, "{parted:?}");
        }
        // An empty word, one that is no text, one that shares more than
        // the word before it has, and one out of order.
        assert_eq!(refused(&[FORMAT, 0, 0, 1]), WordsError::Word);
        assert_eq!(refused(&[FORMAT, 0, 1, 0xFF, 1]), WordsError::Word);
        assert_eq!(refused(&[FORMAT, 1, 1, b'a', 1]), WordsError::Word);
        assert_eq!(
            refused(&[FORMAT, 0, 1, b'b', 1, 0, 1, b'a', 1]),
            WordsError::Word
        );
    }
}
