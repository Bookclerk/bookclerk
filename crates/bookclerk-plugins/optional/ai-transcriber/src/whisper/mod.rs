//! Transcribing with an OpenAI Whisper model.
//!
//! A run hears at most 30 seconds:
//!
//! 1. Audio that is silent or one level sound is not passed to the model
//!    ([`loudness`]): Whisper writes a word for it.
//! 2. [`mel`] turns the samples into the features the model was trained
//!    on and the encoder turns those into frames ([`graphs`]).
//! 3. The decoder writes the text token by token, always the most likely
//!    one. Hints are passed as the text said before, which makes the
//!    model spell the names in them the same way.
//! 4. A run that wrote up to its limit or very few words for its length
//!    has looped or skipped speech, which hints can set off. It is
//!    written again without hints and the better text kept.
//! 5. [`align`] gives each word its time from the decoder's attention.

pub mod align;
pub mod graphs;
pub mod loudness;
pub mod mel;
pub mod vocabulary;

use bookclerk_model_pack::{LanguageTag, TokenTable, WhisperSpec};
use bookclerk_plugin_sdk::{
    AiSpeechWord, MAX_AI_SPEECH_TEXT_BYTES, MAX_AI_SPEECH_WORDS, MAX_AI_SPEECH_WORD_BYTES,
};
use rten::Value;

use crate::tdt::EngineError;
use crate::words::{Transcript, WordsError};

use align::{leave_pauses, token_frames, words, TimedWord, FRAME_MS};
use graphs::Graphs;
use loudness::Loudness;
use mel::WhisperMel;
use vocabulary::Vocabulary;

/// Tokens of the context left unused, as the model's own program leaves
/// them.
const CONTEXT_MARGIN: usize = 8;

/// Tokens of the context hints may never take, on top of half of it.
const HINT_MARGIN: usize = 24;

/// Words a second below which a run with hints is written again without
/// them, in thousandths.
const FEWEST_WORDS_PER_SECOND_MILLI: u64 = 800;

/// Shortest quiet stretch word edges are moved out of, in milliseconds.
const PAUSE_MS: u32 = 200;

/// Why a Whisper run failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WhisperError {
    /// A graph failed.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// The model gave more text than a reply holds.
    #[error(transparent)]
    Words(#[from] WordsError),
}

/// A count from a model description as an index.
fn size(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Index of the largest number among the allowed ones, and its share
/// after a softmax over them; `None` when nothing is allowed.
fn pick(logits: &[f32], allowed: &[bool]) -> Option<(usize, f32)> {
    let candidates = || {
        logits
            .iter()
            .zip(allowed)
            .enumerate()
            .filter(|(_, (logit, allowed))| **allowed && !logit.is_nan())
            .map(|(index, (logit, _))| (index, *logit))
    };
    let mut best: Option<(usize, f32)> = None;
    for (index, logit) in candidates() {
        if best.is_none_or(|(_, top)| logit > top) {
            best = Some((index, logit));
        }
    }
    let (index, top) = best?;
    let total: f64 = candidates()
        .map(|(_, logit)| f64::from(logit - top).exp())
        .sum();
    // The picked logit is the largest, so its share is `1 / total`,
    // within 0..=1.
    #[allow(clippy::cast_possible_truncation)]
    let share = if total.is_finite() && total > 0.0 {
        (1.0 / total) as f32
    } else {
        0.0
    };
    Some((index, share))
}

/// What the decoder wrote for one prompt.
#[derive(Debug)]
struct Written {
    /// The text tokens, in order.
    tokens: Vec<u32>,
    /// Sum of the shares of the tokens written, the end mark included.
    shares: f64,
    /// Steps the shares were summed over.
    steps: u32,
    /// Whether the run stopped at its limit and not at an end mark.
    capped: bool,
    /// Where each token begins, in milliseconds, then where the last
    /// ends; empty when the model gives no attention.
    starts_ms: Vec<u32>,
}

/// A loaded Whisper model.
#[derive(Debug)]
pub struct Whisper {
    /// The graphs.
    graphs: Graphs,
    /// Samples to features.
    mel: WhisperMel,
    /// The model's tokens.
    vocabulary: Vocabulary,
    /// The Whisper part of the model description.
    spec: WhisperSpec,
    /// The languages, in the order of the description's language tokens.
    languages: Vec<LanguageTag>,
    /// For each token, whether the decoder may write it.
    allowed: Vec<bool>,
    /// For each token, whether the decoder may write it first.
    allowed_first: Vec<bool>,
}

impl Whisper {
    /// Loads a Whisper model from files already checked against the model
    /// description.
    ///
    /// # Arguments
    ///
    /// * `spec` - The Whisper part of a checked description.
    /// * `languages` - The description's languages.
    /// * `encoder` - The encoder graph file.
    /// * `first` - The first-step decoder graph file.
    /// * `later` - The later-step decoder graph file.
    /// * `tokens` - The token table.
    /// * `threads` - Threads a run may use, at least one.
    ///
    /// # Errors
    ///
    /// What [`Graphs::load`] reports.
    pub fn load(
        spec: &WhisperSpec,
        languages: &[LanguageTag],
        encoder: Vec<u8>,
        first: Vec<u8>,
        later: Vec<u8>,
        tokens: TokenTable,
        threads: usize,
    ) -> Result<Self, EngineError> {
        let graphs = Graphs::load(encoder, first, later, spec, threads)?;
        // Text and the end mark may be written, less the tokens the model
        // lists; control tokens and time marks never.
        let mut allowed: Vec<bool> = (0..spec.vocabulary)
            .map(|token| token <= spec.end_of_text)
            .collect();
        for token in &spec.suppress {
            if let Some(slot) = allowed.get_mut(size(*token)) {
                *slot = false;
            }
        }
        let mut allowed_first = allowed.clone();
        for token in &spec.begin_suppress {
            if let Some(slot) = allowed_first.get_mut(size(*token)) {
                *slot = false;
            }
        }
        Ok(Self {
            graphs,
            mel: WhisperMel::new(size(spec.mel_bins)),
            vocabulary: Vocabulary::new(tokens, spec.end_of_text),
            spec: spec.clone(),
            languages: languages.to_vec(),
            allowed,
            allowed_first,
        })
    }

    /// The model's vocabulary.
    #[must_use]
    pub fn vocabulary(&self) -> &Vocabulary {
        &self.vocabulary
    }

    /// The listed language a tag names, by the tag's first part.
    fn language(&self, tag: &str) -> Option<usize> {
        let primary = tag.split('-').next().unwrap_or(tag).to_ascii_lowercase();
        self.languages
            .iter()
            .position(|listed| listed.as_str().split('-').next() == Some(primary.as_str()))
    }

    /// The language the model hears: the most likely language token after
    /// the start mark.
    fn hear_language(&self, frames: &Value) -> Result<usize, EngineError> {
        let (logits, _) = self
            .graphs
            .start(frames, &[self.spec.start_of_transcript], None)?;
        let mut best: Option<(usize, f32)> = None;
        for (index, token) in self.spec.language_tokens.iter().enumerate() {
            let logit = logits.get(size(*token)).copied().unwrap_or(f32::MIN);
            if best.is_none_or(|(_, top)| logit > top) {
                best = Some((index, logit));
            }
        }
        Ok(best.map_or(0, |(index, _)| index))
    }

    /// The tokens hints take in a prompt: the hints as one line of text.
    fn hint_tokens(&self, hints: &[String]) -> Vec<u32> {
        if hints.is_empty() {
            return Vec::new();
        }
        let room = (size(self.spec.max_tokens) / 2).saturating_sub(HINT_MARGIN);
        self.vocabulary
            .encode(&format!(" {}", hints.join(", ")), room)
    }

    /// Writes the transcript of encoded audio after a prompt.
    ///
    /// # Arguments
    ///
    /// * `frames` - The encoder's frames.
    /// * `language` - Index of the language spoken.
    /// * `hints` - Tokens of the hint text; may be empty.
    /// * `audio_ms` - Length of the audio.
    /// * `timed` - Whether to work out where each token begins.
    fn write(
        &self,
        frames: &Value,
        language: usize,
        hints: &[u32],
        audio_ms: u32,
        timed: bool,
    ) -> Result<Written, EngineError> {
        let spec = &self.spec;
        let mut prompt = Vec::with_capacity(hints.len() + 5);
        if !hints.is_empty() {
            prompt.push(spec.start_of_previous);
            prompt.extend_from_slice(hints);
        }
        let start = prompt.len();
        let language = spec
            .language_tokens
            .get(language)
            .copied()
            .unwrap_or(spec.transcribe);
        prompt.extend([
            spec.start_of_transcript,
            language,
            spec.transcribe,
            spec.no_timestamps,
        ]);
        // Rows of attention that wrote control tokens: the start mark's,
        // the language's and the task's.
        let control_rows = prompt.len() - start - 1;
        let limit = size(spec.max_tokens)
            .saturating_sub(prompt.len())
            .saturating_sub(CONTEXT_MARGIN)
            .max(1);

        let (mut logits, mut decoding) =
            self.graphs.start(frames, &prompt, timed.then_some(start))?;
        let mut written = Written {
            tokens: Vec::new(),
            shares: 0.0,
            steps: 0,
            capped: false,
            starts_ms: Vec::new(),
        };
        loop {
            let allowed = if written.tokens.is_empty() {
                &self.allowed_first
            } else {
                &self.allowed
            };
            let Some((token, share)) = pick(&logits, allowed) else {
                break;
            };
            written.shares += f64::from(share);
            written.steps = written.steps.saturating_add(1);
            let token = u32::try_from(token).unwrap_or(spec.end_of_text);
            if token >= spec.end_of_text {
                break;
            }
            written.tokens.push(token);
            if written.tokens.len() >= limit {
                written.capped = true;
                break;
            }
            logits = self.graphs.next(&mut decoding, token)?;
        }
        if let Some(attention) = self.graphs.attention(decoding) {
            let sound = usize::try_from(audio_ms.div_ceil(FRAME_MS)).unwrap_or(usize::MAX);
            let frames = token_frames(&attention, control_rows, sound);
            let mut starts: Vec<u32> = frames
                .into_iter()
                .map(|frame| {
                    u32::try_from(frame)
                        .unwrap_or(u32::MAX)
                        .saturating_mul(FRAME_MS)
                        .min(audio_ms)
                })
                .collect();
            // A run stopped at its limit has no step that wrote the end
            // mark; its last token ends with the audio.
            if starts.len() == written.tokens.len() {
                starts.push(audio_ms);
            }
            if starts.len() == written.tokens.len() + 1 {
                written.starts_ms = starts;
            }
        }
        Ok(written)
    }

    /// The words of what was written, split at white space.
    fn word_count(&self, written: &Written) -> usize {
        let (text, _) = self.vocabulary.text(&written.tokens);
        text.split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty())
            .count()
    }

    /// Transcribes one piece of audio.
    ///
    /// # Arguments
    ///
    /// * `samples` - One channel of 16-bit audio at 16 kHz, at most 30
    ///   seconds.
    /// * `language` - The language spoken, when known; otherwise the
    ///   model's own guess is used.
    /// * `hints` - Names and words the audio may hold.
    /// * `audio_ms` - Length of the audio in milliseconds.
    /// * `word_times` - Whether the reply lists words with their times.
    ///
    /// # Returns
    ///
    /// The transcript and the language it was written in; `None` for
    /// audio without speech, which gets an empty transcript.
    ///
    /// # Errors
    ///
    /// [`WhisperError::Engine`] when a graph fails and
    /// [`WhisperError::Words`] when the text does not fit one reply.
    pub fn transcribe(
        &self,
        samples: &[i16],
        language: Option<&str>,
        hints: &[String],
        audio_ms: u32,
        word_times: bool,
    ) -> Result<(Transcript, Option<&LanguageTag>), WhisperError> {
        let loudness = Loudness::of(samples);
        if !loudness.has_speech() {
            let nothing = Transcript {
                text: String::new(),
                words: Vec::new(),
                confidence: None,
            };
            return Ok((nothing, None));
        }
        let frames = self.graphs.encode(self.mel.extract(samples))?;
        let language = match language.and_then(|tag| self.language(tag)) {
            Some(index) => index,
            None => self.hear_language(&frames)?,
        };
        let hint_tokens = self.hint_tokens(hints);
        let mut written = self.write(&frames, language, &hint_tokens, audio_ms, word_times)?;
        let count = u64::try_from(self.word_count(&written)).unwrap_or(u64::MAX);
        let sparse = count.saturating_mul(1_000_000)
            < FEWEST_WORDS_PER_SECOND_MILLI.saturating_mul(u64::from(audio_ms));
        if !hint_tokens.is_empty() && (written.capped || sparse) {
            let again = self.write(&frames, language, &[], audio_ms, word_times)?;
            // A text that ended by itself beats one that ran to the
            // limit; between two alike, the one with more words.
            let better = match (written.capped, again.capped) {
                (true, false) => true,
                (false, true) => false,
                _ => self.word_count(&again) > self.word_count(&written),
            };
            if better {
                written = again;
            }
        }
        let transcript = self.assemble(&written, &loudness, audio_ms, word_times)?;
        Ok((transcript, self.languages.get(language)))
    }

    /// Puts what was written together as a transcript.
    fn assemble(
        &self,
        written: &Written,
        loudness: &Loudness,
        audio_ms: u32,
        word_times: bool,
    ) -> Result<Transcript, WordsError> {
        let (text, ends) = self.vocabulary.text(&written.tokens);
        let mut timed = if written.starts_ms.is_empty() {
            // No attention to go by: the words share the audio evenly.
            let all: Vec<&[u8]> = text
                .split(u8::is_ascii_whitespace)
                .filter(|word| !word.is_empty())
                .collect();
            let count = u64::try_from(all.len()).unwrap_or(u64::MAX).max(1);
            let at = |index: usize| {
                let index = u64::try_from(index).unwrap_or(u64::MAX);
                u32::try_from(u64::from(audio_ms).saturating_mul(index) / count).unwrap_or(audio_ms)
            };
            all.iter()
                .enumerate()
                .map(|(index, word)| TimedWord {
                    text: String::from_utf8_lossy(word).into_owned(),
                    start_ms: at(index),
                    end_ms: at(index + 1),
                })
                .collect()
        } else {
            let mut timed = words(&text, &ends, &written.starts_ms);
            leave_pauses(&mut timed, &loudness.gaps(PAUSE_MS));
            timed
        };

        let max_word = usize::try_from(MAX_AI_SPEECH_WORD_BYTES).unwrap_or(usize::MAX);
        let mut listed: Vec<AiSpeechWord> = Vec::with_capacity(timed.len());
        let mut last_start = 0u32;
        for word in &mut timed {
            // A reply is one plain line: control characters are left out.
            word.text.retain(|c| !c.is_control());
            let start_ms = word.start_ms.min(audio_ms).max(last_start);
            let end_ms = word.end_ms.min(audio_ms).max(start_ms);
            last_start = start_ms;
            // A word longer than a reply's words may be is listed in
            // parts, each with the whole word's time.
            let mut rest = word.text.as_str();
            while !rest.is_empty() {
                let mut cut = rest.len().min(max_word);
                while cut > 0 && !rest.is_char_boundary(cut) {
                    cut -= 1;
                }
                if cut == 0 {
                    break;
                }
                let (part, after) = rest.split_at(cut);
                listed.push(AiSpeechWord {
                    text: part.to_owned(),
                    start_ms,
                    end_ms,
                });
                rest = after;
            }
        }
        if listed.len() > usize::try_from(MAX_AI_SPEECH_WORDS).unwrap_or(usize::MAX) {
            return Err(WordsError::TooLong);
        }
        let text = listed
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if text.len() > usize::try_from(MAX_AI_SPEECH_TEXT_BYTES).unwrap_or(usize::MAX) {
            return Err(WordsError::TooLong);
        }
        let confidence = (written.steps > 0 && !text.is_empty()).then(|| {
            let mean = written.shares / f64::from(written.steps);
            // `mean` is within 0..=1, so the percentage is within 0..=100.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let percent = (mean * 100.0).round() as u32;
            percent.clamp(1, 100)
        });
        Ok(Transcript {
            text,
            words: if word_times { listed } else { Vec::new() },
            confidence,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pick_is_the_largest_allowed_logit_with_its_share() {
        let logits = [5.0, 1.0, (3.0f32).ln(), 0.0];
        let (index, share) = pick(&logits, &[false, false, true, true]).expect("a pick");
        assert_eq!(index, 2);
        assert!((share - 0.75).abs() < 1e-6);
        // The first of equals; nothing allowed gives nothing.
        assert_eq!(pick(&[1.0, 1.0], &[true, true]).map(|(i, _)| i), Some(0));
        assert_eq!(pick(&logits, &[false; 4]), None);
        assert_eq!(pick(&[], &[]), None);
        // A logit that is no number never beats one that is.
        assert_eq!(
            pick(&[f32::NAN, 0.0], &[true, true]).map(|(i, _)| i),
            Some(1)
        );
        // Logits without bound leave no share to give.
        assert_eq!(
            pick(&[f32::INFINITY, f32::INFINITY], &[true, true]),
            Some((0, 0.0))
        );
    }
}
