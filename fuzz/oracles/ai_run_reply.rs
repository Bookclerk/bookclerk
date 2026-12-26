//! Shared oracle for the `ai_run_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A model plugin answers the host on its `ai` entrypoint. Byte 0 modulo 3
//! picks what the rest is:
//!
//! - 0: a reply to a text-embedding `AiModels.run`. Byte 1 modulo 65 is the
//!   number of texts the host sent, bytes 2 and 3 are the vector length the
//!   model listed (little-endian), and the rest is an unpacked `AiRunReply`
//!   message. The model's listed revision is [`REVISION`].
//! - 1: a reply to `AiModels.models`, an unpacked `AiModelsReply` message.
//! - 2: a reply to a speech-to-text `AiModels.run`. Bit 0 of byte 1 says
//!   whether the model listed word times, bytes 2 and 3 are the length of
//!   the audio the host sent in milliseconds (little-endian, modulo
//!   60,001), and the rest is an unpacked `AiRunReply` message.
//!
//! The invariants:
//!
//! - decoding and checking never panic;
//! - [`check_run_output`] accepts a text-embedding reply exactly when the
//!   independent restatement below finds it names no model, carries no
//!   speech output, carries the listed vector length and revision, holds
//!   exactly one vector of finite numbers per text, and lists fallbacks
//!   that ascend strictly inside the input;
//! - an accepted reply splits into that many vectors of that length, and
//!   packing them gives the reply's bytes back;
//! - it accepts a speech-to-text reply exactly when the restatement finds
//!   it names no model, carries no vectors, carries the listed revision,
//!   one line of text of at most 16 KiB, a well-formed language if any, a
//!   confidence of at most 100 if any, and at most 1024 words, none unless
//!   the model listed word times and the text is not empty, each of 1 to
//!   128 bytes on one line, ending no earlier than it starts and no later
//!   than the audio, and starting no earlier than the word before it;
//! - [`check_models`] accepts a listing exactly when the restatement finds
//!   at most 64 models, each id once and well formed, with a printable
//!   revision, well-formed languages listed once and, by task, a vector
//!   length from 1 to 4096 with a token limit above zero, or an audio limit
//!   from 1 to 60,000 milliseconds;
//! - an accepted reply or listing round-trips through the codec.

use bookclerk_plugin_abi::ai::{
    check_models, check_run_output, decode_ai_models_reply_bytes, decode_ai_run_reply_bytes,
    embedding_vectors, encode_ai_models_reply_bytes, encode_ai_run_reply_bytes,
    pack_embedding_vectors,
};
use bookclerk_plugin_abi::{
    AiEmbedText, AiInput, AiModel, AiModelList, AiRunOk, AiSpeechToTextInput, AiSpeechToTextOutput,
    AiTask, AiTextEmbeddingsInput, AiTextEmbeddingsOutput, AiTextRole,
};

/// Largest input worth decoding: 64 vectors of 4096 numbers and room for
/// the message around them.
pub const MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;

/// The revision the model in a run case listed.
pub const REVISION: &str = "sha256:seed";

/// Vector length cap (`maxAiEmbedDimensions`).
const DIMENSIONS: u32 = 4_096;
/// Model count cap (`maxAiModels`).
const MODELS: usize = 64;
/// Language count cap (`maxAiLanguages`).
const LANGUAGES: usize = 64;
/// Longest model id: the 192-byte name cap less `@`, a 32-byte plugin id
/// and `/`.
const MODEL_ID: usize = 158;
/// Longest audio of one run in milliseconds: what `maxAiSpeechAudioBytes`
/// holds at 16,000 16-bit samples a second.
const AUDIO_MS: u32 = 60_000;
/// Bytes of audio in one millisecond: 16 samples of 2 bytes.
const BYTES_PER_MS: usize = 32;
/// Transcript cap in bytes (`maxAiSpeechTextBytes`).
const TRANSCRIPT: usize = 16_384;
/// Word count cap (`maxAiSpeechWords`).
const WORDS: usize = 1_024;
/// Word cap in bytes (`maxAiSpeechWordBytes`).
const WORD: usize = 128;

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((selector, rest)) = data.split_first() else {
        return;
    };
    match selector % 3 {
        0 => check_run(rest),
        1 => check_listing(rest),
        _ => check_speech_run(rest),
    }
}

/// Checks a reply to a speech-to-text run.
fn check_speech_run(data: &[u8]) {
    let [flags, low, high, message @ ..] = data else {
        return;
    };
    let word_times = flags & 1 == 1;
    let audio_ms = u32::from(u16::from_le_bytes([*low, *high])) % (AUDIO_MS + 1);
    let Ok(Ok(reply)) = decode_ai_run_reply_bytes(message) else {
        return;
    };
    let model = AiModel {
        model_id: "seed".into(),
        task: AiTask::SpeechToText,
        revision: REVISION.into(),
        dimensions: None,
        max_tokens: None,
        languages: Vec::new(),
        max_audio_ms: Some(AUDIO_MS),
        word_times,
    };
    let bytes = usize::try_from(audio_ms).unwrap_or(0) * BYTES_PER_MS;
    let input = AiInput {
        text_embeddings: AiTextEmbeddingsInput::default(),
        speech_to_text: AiSpeechToTextInput {
            audio: vec![0; bytes],
            language: None,
            hints: Vec::new(),
        },
    };
    let accepted = check_run_output(&model, &input, &reply).is_ok();
    assert_eq!(
        accepted,
        expected_speech(audio_ms, word_times, &reply),
        "audio {audio_ms} ms word times {word_times} reply {reply:?}"
    );
    if !accepted {
        return;
    }
    let bytes = encode_ai_run_reply_bytes(&Ok(reply.clone()))
        .unwrap_or_else(|err| panic!("encode an accepted reply: {err}"));
    let again = decode_ai_run_reply_bytes(&bytes)
        .unwrap_or_else(|err| panic!("decode an encoded reply: {err}"))
        .unwrap_or_else(|err| panic!("an encoded reply became an error: {err:?}"));
    assert_eq!(again.output, reply.output);
    assert!(check_run_output(&model, &input, &again).is_ok());
}

/// Whether `c` is a control character, restated as the two ranges of the
/// Unicode `Cc` category.
fn control(c: char) -> bool {
    matches!(u32::from(c), 0x00..=0x1f | 0x7f..=0x9f)
}

/// Whether a reply carries no speech-to-text output.
fn no_speech(output: &AiSpeechToTextOutput) -> bool {
    output.text.is_empty()
        && output.words.is_empty()
        && output.language.is_none()
        && output.revision.is_empty()
        && output.confidence.is_none()
}

/// Whether a reply carries no text-embedding output.
fn no_vectors(output: &AiTextEmbeddingsOutput) -> bool {
    output.dimensions == 0
        && output.vectors.is_empty()
        && output.revision.is_empty()
        && output.fallbacks.is_empty()
}

/// The independent restatement of every rule on a speech-to-text reply.
fn expected_speech(audio_ms: u32, word_times: bool, reply: &AiRunOk) -> bool {
    let output = &reply.output.speech_to_text;
    let unnamed = reply.model.as_deref().unwrap_or("").is_empty();
    let text_ok = output.text.len() <= TRANSCRIPT && !output.text.chars().any(control);
    let language_ok = output.language.as_deref().is_none_or(language);
    let confidence_ok = output.confidence.is_none_or(|c| c <= 100);
    let listed_ok = output.words.is_empty() || (word_times && !output.text.is_empty());
    let each = output.words.iter().all(|word| {
        (1..=WORD).contains(&word.text.len())
            && !word.text.chars().any(control)
            && word.start_ms <= word.end_ms
            && word.end_ms <= audio_ms
    });
    let ordered = output
        .words
        .windows(2)
        .all(|pair| pair[0].start_ms <= pair[1].start_ms);
    unnamed
        && no_vectors(&reply.output.text_embeddings)
        && output.revision == REVISION
        && text_ok
        && language_ok
        && confidence_ok
        && listed_ok
        && output.words.len() <= WORDS
        && each
        && ordered
}

/// Checks a reply to a run.
fn check_run(data: &[u8]) {
    let [count, low, high, message @ ..] = data else {
        return;
    };
    let texts = usize::from(count % 65);
    let listed = u32::from(u16::from_le_bytes([*low, *high]));
    let Ok(Ok(reply)) = decode_ai_run_reply_bytes(message) else {
        return;
    };
    let model = AiModel {
        model_id: "seed".into(),
        task: AiTask::TextEmbeddings,
        revision: REVISION.into(),
        dimensions: Some(listed),
        max_tokens: Some(512),
        languages: Vec::new(),
        max_audio_ms: None,
        word_times: false,
    };
    let input = AiInput {
        text_embeddings: AiTextEmbeddingsInput {
            texts: (0..texts)
                .map(|_| AiEmbedText {
                    text: "t".into(),
                    role: AiTextRole::Document,
                })
                .collect(),
        },
        speech_to_text: Default::default(),
    };
    let accepted = check_run_output(&model, &input, &reply).is_ok();
    assert_eq!(
        accepted,
        expected_run(texts, listed, &reply),
        "texts {texts} listed {listed} reply {reply:?}"
    );
    if !accepted {
        return;
    }
    let output = &reply.output.text_embeddings;
    let vectors = embedding_vectors(output);
    assert_eq!(vectors.len(), texts, "one vector per text");
    for vector in &vectors {
        assert_eq!(u32::try_from(vector.len()).ok(), Some(listed));
        assert!(vector.iter().all(|value| value.is_finite()));
    }
    assert_eq!(pack_embedding_vectors(&vectors), output.vectors);
    let bytes = encode_ai_run_reply_bytes(&Ok(reply.clone()))
        .unwrap_or_else(|err| panic!("encode an accepted reply: {err}"));
    let again = decode_ai_run_reply_bytes(&bytes)
        .unwrap_or_else(|err| panic!("decode an encoded reply: {err}"))
        .unwrap_or_else(|err| panic!("an encoded reply became an error: {err:?}"));
    assert_eq!(again.output, reply.output);
    assert!(check_run_output(&model, &input, &again).is_ok());
}

/// The independent restatement of every rule on a run reply.
fn expected_run(texts: usize, listed: u32, reply: &AiRunOk) -> bool {
    let output = &reply.output.text_embeddings;
    let unnamed = reply.model.as_deref().unwrap_or("").is_empty();
    let length_ok = (1..=DIMENSIONS).contains(&output.dimensions) && output.dimensions == listed;
    let revision_ok = output.revision == REVISION;
    let want = u64::try_from(texts).unwrap_or(u64::MAX) * u64::from(output.dimensions) * 4;
    let count_ok = texts > 0 && u64::try_from(output.vectors.len()).ok() == Some(want);
    let finite = output.vectors.chunks(4).all(|bytes| {
        // The exponent bits are all set exactly for infinities and NaNs.
        bytes.len() == 4
            && (u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) >> 23) & 0xff != 0xff
    });
    let fallbacks_ok = output.fallbacks.windows(2).all(|pair| pair[0] < pair[1])
        && output
            .fallbacks
            .iter()
            .all(|index| u64::from(*index) < u64::try_from(texts).unwrap_or(u64::MAX));
    unnamed
        && no_speech(&reply.output.speech_to_text)
        && length_ok
        && revision_ok
        && count_ok
        && finite
        && fallbacks_ok
}

/// Checks a reply to a listing.
fn check_listing(message: &[u8]) {
    let Ok(Ok(list)) = decode_ai_models_reply_bytes(message) else {
        return;
    };
    let accepted = check_models(&list).is_ok();
    assert_eq!(accepted, expected_listing(&list), "listing {list:?}");
    if accepted {
        let bytes = encode_ai_models_reply_bytes(&Ok(list.clone()))
            .unwrap_or_else(|err| panic!("encode an accepted listing: {err}"));
        let again = decode_ai_models_reply_bytes(&bytes)
            .unwrap_or_else(|err| panic!("decode an encoded listing: {err}"))
            .unwrap_or_else(|err| panic!("an encoded listing became an error: {err:?}"));
        assert_eq!(again, list);
    }
}

/// Whether `id` is a model id, restated over characters.
fn model_id(id: &str) -> bool {
    let mut chars = id.chars();
    let head = chars
        .next()
        .is_some_and(|c| matches!(c, 'a'..='z' | '0'..='9'));
    head && id.len() <= MODEL_ID
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '.' | '_' | '-'))
}

/// Whether `tag` has the shape of a language tag, restated over characters.
fn language(tag: &str) -> bool {
    tag.len() <= 35
        && tag.split('-').all(|part| {
            !part.is_empty()
                && part.len() <= 8
                && part
                    .chars()
                    .all(|c| matches!(c, 'a'..='z' | 'A'..='Z' | '0'..='9'))
        })
}

/// The independent restatement of every rule on a listing.
fn expected_listing(list: &AiModelList) -> bool {
    let each = list.models.iter().all(|model| {
        let revision = !model.revision.is_empty()
            && model.revision.len() <= 128
            && model.revision.chars().all(|c| ('!'..='~').contains(&c));
        let tags: Vec<String> = model.languages.iter().map(|t| t.to_lowercase()).collect();
        let languages = tags.len() <= LANGUAGES
            && model.languages.iter().all(|tag| language(tag))
            && tags
                .iter()
                .enumerate()
                .all(|(at, tag)| !tags[..at].contains(tag));
        let facts = match model.task {
            AiTask::TextEmbeddings => {
                model
                    .dimensions
                    .is_some_and(|d| (1..=DIMENSIONS).contains(&d))
                    && model.max_tokens.is_some_and(|t| t != 0)
            }
            AiTask::SpeechToText => model
                .max_audio_ms
                .is_some_and(|ms| (1..=AUDIO_MS).contains(&ms)),
        };
        model_id(&model.model_id) && revision && languages && facts
    });
    let once = list.models.iter().enumerate().all(|(at, model)| {
        list.models[..at]
            .iter()
            .all(|earlier| earlier.model_id != model.model_id)
    });
    list.models.len() <= MODELS && each && once
}
