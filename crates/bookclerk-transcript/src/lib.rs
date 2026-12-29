//! Transcripts of audiobook audio (`docs/adr/transcripts.md`).
//!
//! The host's `file_transcribe` job turns a stored audio file into text by
//! running stretches of it through the library's speech-to-text model.
//! This crate holds the parts of that job that touch no file, no model and
//! no clock, so they can be tested and fuzzed on their own:
//!
//! - [`audio`] folds the media worker's decoded samples to one channel at
//!   16,000 samples a second, the form a speech model takes;
//! - [`plan`] says which windows of a file a sampled or a full transcript
//!   covers;
//! - [`cut`] cuts a window into stretches at pauses and says how much of a
//!   stretch is speech;
//! - [`hints`] turns an edition's title and names into the hints a run may
//!   carry;
//! - [`check`] says when a stretch's text looks wrong and should be made
//!   again;
//! - [`mod@file`] is the transcript as it is stored beside the audio;
//! - [`words`] counts the words of a stored transcript for the search
//!   index;
//! - [`passages`] says which windows of a stored transcript a
//!   text-embedding model reads, and makes one vector of several;
//! - [`captions`] cuts a stored transcript into captions and writes them
//!   as WebVTT;
//! - [`ebook`] lays a copy's transcript out as chapters of paragraphs and
//!   writes them as an EPUB file.
//!
//! Nothing here parses audio: the samples come from the confined media
//! worker.

pub mod audio;
pub mod captions;
pub mod check;
pub mod cut;
pub mod ebook;
pub mod file;
pub mod hints;
pub mod passages;
pub mod plan;
pub mod words;

/// Samples a second of the audio a speech model takes, one channel.
pub const SPEECH_RATE: u32 = bookclerk_plugin_abi::AI_SPEECH_SAMPLE_RATE_HZ;

/// Samples in one millisecond of speech audio.
pub const SAMPLES_PER_MS: u64 = 16;

/// Milliseconds of audio `samples` speech samples last, rounded down.
#[must_use]
pub fn samples_ms(samples: u64) -> u64 {
    samples / SAMPLES_PER_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_millisecond_is_sixteen_samples() {
        assert_eq!(u64::from(SPEECH_RATE), SAMPLES_PER_MS * 1000);
        assert_eq!(samples_ms(0), 0);
        assert_eq!(samples_ms(15), 0);
        assert_eq!(samples_ms(16_000), 1000);
    }
}
