//! Telling when a stretch's text looks wrong.
//!
//! Speech models fail in a few known ways (`docs/adr/transcripts.md`):
//! they skip a passage, they write the same words over and over, and a
//! model that takes a prompt sometimes writes the prompt back. None of
//! these is an error to the model, so the job looks at what came back and
//! makes a suspicious stretch again, in shorter pieces or without hints.

/// Speech a stretch must hold before little text is suspicious, in
/// milliseconds: under this a stretch may be a cough or a single word.
const MIN_SPEECH_MS: u64 = 4_000;

/// Fewest words per ten seconds of speech that are not suspicious. A
/// narrator says about 25; music with a voice over it says few.
const MIN_WORDS_PER_10_S: u64 = 5;

/// Times in a row a phrase must be said for the text to count as
/// repeating itself.
const REPEATS: usize = 4;

/// Longest phrase looked for when counting repeats, in words.
const MAX_PHRASE_WORDS: usize = 8;

/// Fewest words the repeats must cover together: `no no no no` in a
/// stretch is something a narrator may well say.
const MIN_REPEATED_WORDS: usize = 8;

/// Why a stretch's text looks wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suspicion {
    /// The stretch holds clear speech and the text has few words: a
    /// passage was probably skipped.
    LittleText,
    /// The text says the same phrase over and over.
    Repeats,
    /// The text is made of the hints and nothing else.
    EchoesHints,
}

/// The words of `text` in lower case without punctuation, for comparing.
fn plain_words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// Whether some phrase of 1 to [`MAX_PHRASE_WORDS`] words is said
/// [`REPEATS`] times in a row, covering [`MIN_REPEATED_WORDS`] words.
fn repeats(words: &[String]) -> bool {
    (1..=MAX_PHRASE_WORDS).any(|phrase| {
        let times = REPEATS.max(MIN_REPEATED_WORDS.div_ceil(phrase));
        let needed = phrase * times;
        words.windows(needed).any(|window| {
            window
                .chunks(phrase)
                .all(|chunk| Some(chunk) == window.get(..phrase))
        })
    })
}

/// Whether `words` is hints said one after another, and nothing else.
fn echoes(words: &[String], hints: &[Vec<String>]) -> bool {
    // reachable[n]: the first n words are whole hints.
    let mut reachable = vec![false; words.len() + 1];
    if let Some(first) = reachable.first_mut() {
        *first = true;
    }
    for start in 0..words.len() {
        if !reachable.get(start).copied().unwrap_or(false) {
            continue;
        }
        for hint in hints.iter().filter(|hint| !hint.is_empty()) {
            let end = start + hint.len();
            if words.get(start..end) == Some(hint.as_slice()) {
                if let Some(slot) = reachable.get_mut(end) {
                    *slot = true;
                }
            }
        }
    }
    reachable.last().copied().unwrap_or(false)
}

/// Says whether a stretch's text looks wrong.
///
/// # Arguments
///
/// * `voiced_ms` - How much of the stretch is speech
///   ([`crate::cut::Stretch::voiced_ms`]).
/// * `text` - What the model wrote.
/// * `hints` - The hints the run carried; empty when it carried none.
///
/// # Returns
///
/// The first thing wrong, or `None` for text that looks like the stretch.
#[must_use]
pub fn suspicion(voiced_ms: u64, text: &str, hints: &[String]) -> Option<Suspicion> {
    let words = plain_words(text);
    let count = u64::try_from(words.len()).unwrap_or(u64::MAX);
    if voiced_ms >= MIN_SPEECH_MS
        && count.saturating_mul(10_000) < voiced_ms.saturating_mul(MIN_WORDS_PER_10_S)
    {
        return Some(Suspicion::LittleText);
    }
    if repeats(&words) {
        return Some(Suspicion::Repeats);
    }
    let hint_words: Vec<Vec<String>> = hints.iter().map(|hint| plain_words(hint)).collect();
    // One hint alone may be what was said: a chapter that opens with the
    // book's title. Two or more in a row is the prompt coming back.
    let said_alone = hint_words.contains(&words);
    if !words.is_empty() && !said_alone && echoes(&words, &hint_words) {
        return Some(Suspicion::EchoesHints);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints() -> Vec<String> {
        vec!["Pride and Prejudice".into(), "Jane Austen".into()]
    }

    #[test]
    fn ordinary_narration_is_not_suspicious() {
        let text = "It is a truth universally acknowledged, that a single man in possession \
                    of a good fortune, must be in want of a wife.";
        assert_eq!(suspicion(9_000, text, &hints()), None);
        // Silence with no text, and a word in a short stretch.
        assert_eq!(suspicion(0, "", &hints()), None);
        assert_eq!(suspicion(3_900, "No.", &[]), None);
    }

    #[test]
    fn clear_speech_with_few_words_is_suspicious() {
        assert_eq!(suspicion(20_000, "", &[]), Some(Suspicion::LittleText));
        assert_eq!(
            suspicion(20_000, "Chapter one. It was late.", &[]),
            Some(Suspicion::LittleText)
        );
        // Ten words in twenty seconds is slow, not missing.
        let slow = "one two three four five six seven eight nine ten";
        assert_eq!(suspicion(20_000, slow, &[]), None);
        assert_eq!(suspicion(4_000, "Yes.", &[]), Some(Suspicion::LittleText));
        assert_eq!(suspicion(4_000, "Yes, of course.", &[]), None);
    }

    #[test]
    fn a_phrase_said_over_and_over_is_suspicious() {
        let stuck = "and then and then and then and then he left";
        assert_eq!(suspicion(5_000, stuck, &[]), Some(Suspicion::Repeats));
        let word = "the the the the the the the the";
        assert_eq!(suspicion(3_000, word, &[]), Some(Suspicion::Repeats));
        let long = "thank you for watching. ".repeat(4);
        assert_eq!(suspicion(8_000, &long, &[]), Some(Suspicion::Repeats));
        // Capitals and punctuation do not hide a repeat.
        let dressed = "Go on. go on! GO ON, go on?";
        assert_eq!(suspicion(3_000, dressed, &[]), Some(Suspicion::Repeats));
        // Four of one word, or three of a phrase, a narrator may say.
        assert_eq!(suspicion(2_000, "No, no, no, no!", &[]), None);
        let thrice = "he ran and he ran and he ran and then stopped";
        assert_eq!(suspicion(4_000, thrice, &[]), None);
    }

    #[test]
    fn hints_written_back_are_suspicious() {
        assert_eq!(
            suspicion(2_000, "Pride and Prejudice Jane Austen", &hints()),
            Some(Suspicion::EchoesHints)
        );
        assert_eq!(
            suspicion(2_000, "Jane Austen, Jane Austen.", &hints()),
            Some(Suspicion::EchoesHints)
        );
        // One hint on its own may be the title being read.
        assert_eq!(suspicion(2_000, "Pride and Prejudice.", &hints()), None);
        // Hints inside a sentence are narration.
        let credit = "Pride and Prejudice by Jane Austen";
        assert_eq!(suspicion(3_000, credit, &hints()), None);
        // Without hints nothing can echo them, and an empty hint is no hint.
        assert_eq!(suspicion(2_000, "Jane Austen Jane Austen", &[]), None);
        assert_eq!(suspicion(2_000, "Hello there", &["...".into()]), None);
    }
}
