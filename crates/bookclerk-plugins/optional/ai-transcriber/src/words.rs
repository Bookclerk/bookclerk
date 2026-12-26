//! Decoded tokens to a transcript: one line of text and a time for every
//! word.
//!
//! A vocabulary piece that starts with `▁` (U+2581) starts a word; every
//! other piece continues the word before it, so punctuation stays on its
//! word. Pieces written `<like this>` are markers, not text, and are left
//! out. A piece of only digits that follows a word of letters starts a
//! word of its own: the vocabulary's digits carry no `▁`, and without the
//! rule "at 60" would read "at60" (the rule `parakeet-rs`, MIT OR
//! Apache-2.0, applies for the same models).

use bookclerk_plugin_sdk::{
    AiSpeechWord, MAX_AI_SPEECH_TEXT_BYTES, MAX_AI_SPEECH_WORDS, MAX_AI_SPEECH_WORD_BYTES,
};

/// The mark a piece carries when it starts a word.
const WORD_START: char = '\u{2581}';

/// One token the decoder gave.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Token {
    /// Index of the vocabulary piece.
    pub piece: usize,
    /// Encoder frame the token was given at.
    pub frame: usize,
    /// Encoder frames the model says the token lasts; 0 when it gave more
    /// tokens for the same frame.
    pub frames: usize,
    /// Probability the model gave the piece, 0 to 1.
    pub probability: f32,
}

/// Why tokens could not become a reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WordsError {
    /// More words, or more text, than one reply holds.
    #[error("the model gave more text than one reply holds")]
    TooLong,
}

/// A transcript of one piece of audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    /// The words, in order, joined by single spaces.
    pub text: String,
    /// Every word with its time.
    pub words: Vec<AiSpeechWord>,
    /// How sure the model was, 1 to 100; `None` when it gave no words.
    pub confidence: Option<u32>,
}

/// Whether a piece is a marker, not text: `<unk>`, `<|en|>`.
fn is_marker(piece: &str) -> bool {
    piece.len() > 2 && piece.starts_with('<') && piece.ends_with('>')
}

/// Whether a piece of digits starts its own word after `word`: after two
/// or more letters, or after the article "a".
fn digits_start_a_word(word: &str, piece: &str) -> bool {
    if piece.is_empty() || !piece.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let letters = word.chars().rev().take_while(|c| c.is_alphabetic()).count();
    letters > 1 || (letters == 1 && word.ends_with('a'))
}

/// A word being put together.
struct Open {
    /// Its text so far.
    text: String,
    /// Frame of its first piece.
    first: usize,
    /// Frame after its last piece.
    end: usize,
}

/// Milliseconds of an encoder frame index, capped at the audio's length.
fn frame_ms(frame: usize, frame_ms: u32, audio_ms: u32) -> u32 {
    let ms = u64::try_from(frame)
        .unwrap_or(u64::MAX)
        .saturating_mul(u64::from(frame_ms));
    u32::try_from(ms).unwrap_or(u32::MAX).min(audio_ms)
}

/// Puts decoded tokens together as a transcript.
///
/// # Arguments
///
/// * `tokens` - The tokens in the order the decoder gave them.
/// * `vocabulary` - The model's pieces; a token of another index is left
///   out.
/// * `ms_per_frame` - Milliseconds one encoder frame stands for.
/// * `audio_ms` - Length of the audio; no time is later.
/// * `word_times` - Whether the reply lists words; without it only the
///   text and the confidence are given.
///
/// # Errors
///
/// [`WordsError::TooLong`] when the words or the text do not fit one reply.
pub fn assemble(
    tokens: &[Token],
    vocabulary: &[String],
    ms_per_frame: u32,
    audio_ms: u32,
    word_times: bool,
) -> Result<Transcript, WordsError> {
    let max_word = usize::try_from(MAX_AI_SPEECH_WORD_BYTES).unwrap_or(usize::MAX);
    let mut done: Vec<Open> = Vec::new();
    let mut open: Option<Open> = None;
    let mut sum = 0.0f64;
    let mut counted = 0u32;

    for token in tokens {
        let Some(piece) = vocabulary
            .get(token.piece)
            .filter(|piece| !is_marker(piece))
        else {
            continue;
        };
        sum += f64::from(token.probability.clamp(0.0, 1.0));
        counted = counted.saturating_add(1);
        let starts = piece.starts_with(WORD_START);
        let rest = piece.trim_start_matches(WORD_START);
        let end = token.frame.saturating_add(token.frames.max(1));
        let continues = open.as_ref().is_some_and(|word| {
            !starts
                && !digits_start_a_word(&word.text, rest)
                && word.text.len().saturating_add(rest.len()) <= max_word
        });
        if continues {
            if let Some(word) = open.as_mut() {
                word.text.push_str(rest);
                word.end = end;
            }
        } else {
            done.extend(open.take().filter(|word| !word.text.is_empty()));
            open = Some(Open {
                text: rest.to_owned(),
                first: token.frame,
                end,
            });
        }
    }
    done.extend(open.filter(|word| !word.text.is_empty()));

    if done.len() > usize::try_from(MAX_AI_SPEECH_WORDS).unwrap_or(usize::MAX) {
        return Err(WordsError::TooLong);
    }
    let text = done
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if text.len() > usize::try_from(MAX_AI_SPEECH_TEXT_BYTES).unwrap_or(usize::MAX) {
        return Err(WordsError::TooLong);
    }
    let mut last_start = 0u32;
    let words = done
        .into_iter()
        .filter(|_| word_times)
        .map(|word| {
            // Starts never go back, and an end is never before its start.
            let start_ms = frame_ms(word.first, ms_per_frame, audio_ms).max(last_start);
            last_start = start_ms;
            AiSpeechWord {
                text: word.text,
                start_ms,
                end_ms: frame_ms(word.end, ms_per_frame, audio_ms).max(start_ms),
            }
        })
        .collect();
    let confidence = (counted > 0 && !text.is_empty()).then(|| {
        let mean = sum / f64::from(counted);
        // `mean` is within 0..=1, so the percentage is within 0..=100.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let percent = (mean * 100.0).round() as u32;
        percent.clamp(1, 100)
    });
    Ok(Transcript {
        text,
        words,
        confidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vocabulary from pieces.
    fn vocabulary(pieces: &[&str]) -> Vec<String> {
        pieces.iter().map(|piece| (*piece).to_owned()).collect()
    }

    /// One token per piece index, two frames apart, each lasting one frame.
    fn tokens(pieces: &[usize]) -> Vec<Token> {
        pieces
            .iter()
            .enumerate()
            .map(|(index, piece)| Token {
                piece: *piece,
                frame: index * 2,
                frames: 1,
                probability: 0.9,
            })
            .collect()
    }

    /// Words as `(text, start, end)`.
    fn listed(transcript: &Transcript) -> Vec<(&str, u32, u32)> {
        transcript
            .words
            .iter()
            .map(|word| (word.text.as_str(), word.start_ms, word.end_ms))
            .collect()
    }

    #[test]
    fn pieces_join_into_words_with_times() {
        let vocabulary = vocabulary(&["▁Hel", "lo", ",", "▁wor", "ld", ".", "<unk>", "▁"]);
        let transcript = assemble(
            &tokens(&[0, 1, 2, 6, 3, 4, 5]),
            &vocabulary,
            80,
            10_000,
            true,
        )
        .expect("fits");
        assert_eq!(transcript.text, "Hello, world.");
        assert_eq!(
            listed(&transcript),
            vec![("Hello,", 0, 400), ("world.", 640, 1040)]
        );
        // The marker is not text and does not count towards confidence.
        assert_eq!(transcript.confidence, Some(90));
    }

    #[test]
    fn a_lone_word_mark_starts_a_word() {
        let vocabulary = vocabulary(&["▁", "a", "b"]);
        let transcript =
            assemble(&tokens(&[0, 1, 0, 2]), &vocabulary, 80, 10_000, true).expect("fits");
        assert_eq!(transcript.text, "a b");
        // A word's start is its first piece, here the lone mark.
        assert_eq!(listed(&transcript), vec![("a", 0, 240), ("b", 320, 560)]);
    }

    #[test]
    fn digits_after_letters_start_a_word() {
        let vocabulary = vocabulary(&["▁like", "1", "0", "▁A", "4", "▁a", "$", "▁In"]);
        let text = |pieces: &[usize]| {
            assemble(&tokens(pieces), &vocabulary, 80, 60_000, false)
                .expect("fits")
                .text
        };
        assert_eq!(text(&[0, 1, 2, 2]), "like 100");
        assert_eq!(text(&[3, 4]), "A4");
        assert_eq!(text(&[5, 1, 4]), "a 14");
        assert_eq!(text(&[6, 1, 2]), "$10");
        assert_eq!(text(&[7, 1, 2]), "In 10");
    }

    #[test]
    fn times_stay_inside_the_audio_and_in_order() {
        let vocabulary = vocabulary(&["▁a", "▁b"]);
        let given = [
            Token {
                piece: 0,
                frame: 10,
                frames: 0,
                probability: 1.0,
            },
            // A token the decoder placed earlier than the word before it.
            Token {
                piece: 1,
                frame: 4,
                frames: 400,
                probability: 0.0,
            },
        ];
        let transcript = assemble(&given, &vocabulary, 80, 1_000, true).expect("fits");
        assert_eq!(listed(&transcript), vec![("a", 800, 880), ("b", 800, 1000)]);
        assert_eq!(transcript.confidence, Some(50));
    }

    #[test]
    fn no_words_without_word_times_and_nothing_from_nothing() {
        let vocabulary = vocabulary(&["▁a", "<|en|>"]);
        let plain = assemble(&tokens(&[0]), &vocabulary, 80, 1_000, false).expect("fits");
        assert_eq!((plain.text.as_str(), plain.words.len()), ("a", 0));
        for silent in [&[][..], &[1][..], &[99][..]] {
            let empty = assemble(&tokens(silent), &vocabulary, 80, 1_000, true).expect("fits");
            assert_eq!(empty.text, "");
            assert!(empty.words.is_empty());
            assert_eq!(empty.confidence, None);
        }
        // Confidence is never 0 for a reply with text.
        let unsure = [Token {
            piece: 0,
            frame: 0,
            frames: 1,
            probability: 0.0,
        }];
        let transcript = assemble(&unsure, &vocabulary, 80, 1_000, true).expect("fits");
        assert_eq!(transcript.confidence, Some(1));
    }

    #[test]
    fn a_long_run_of_pieces_is_cut_into_words_and_too_much_is_refused() {
        let vocabulary = vocabulary(&["▁x", "yyyyyyyyyyyyyyyy", "▁w"]);
        // 1 + 8 * 16 = 129 bytes would pass the word limit: the last piece
        // starts another word.
        let mut long = vec![0];
        long.extend([1; 8]);
        let transcript = assemble(&tokens(&long), &vocabulary, 80, 60_000, true).expect("fits");
        let lengths: Vec<usize> = transcript.words.iter().map(|w| w.text.len()).collect();
        assert_eq!(lengths, vec![113, 16]);

        let many = vec![2; 1025];
        assert_eq!(
            assemble(&tokens(&many), &vocabulary, 80, 60_000, true),
            Err(WordsError::TooLong)
        );
        assert!(assemble(&tokens(&many[..1024]), &vocabulary, 80, 60_000, true).is_ok());
        // 1,024 words of 17 bytes are over the text limit.
        let mut wide = Vec::new();
        for _ in 0..1024 {
            wide.extend([0, 1]);
        }
        assert_eq!(
            assemble(&tokens(&wide), &vocabulary, 80, 60_000, false),
            Err(WordsError::TooLong)
        );
    }
}
