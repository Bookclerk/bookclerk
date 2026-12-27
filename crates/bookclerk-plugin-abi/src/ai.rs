//! The checks the host runs on model listings, model runs and their replies.
//!
//! A plugin serves models on its `ai` entrypoint ([`crate::AiModels`]) and
//! any plugin with the grant calls them through the `AI` binding
//! ([`crate::AiRunner`]). Three things cross a trust boundary, and each is
//! checked by sans-IO code that the fuzz targets and the host share:
//!
//! - **A model plugin's listing** ([`check_models`]): the models it serves,
//!   each with a task, a revision and the facts a caller needs.
//! - **A caller's run** on the `AI` binding ([`check_binding_run_params`]):
//!   a model name ([`AiModelName`]) and an input for exactly one task. The
//!   host checks the same input again before a model plugin sees it
//!   ([`check_entrypoint_run_params`]).
//! - **A model plugin's reply** to a run ([`check_run_output`]): for text
//!   embeddings, one finite vector per input text, of the length and
//!   revision the model declared; for speech to text, one line of text
//!   and words whose times lie inside the audio.
//!
//! Nothing here loads or runs a model.

use std::collections::BTreeSet;

use crate::{
    AiInput, AiModel, AiModelList, AiRunOk, AiRunParams, AiSpeechToTextInput, AiSpeechToTextOutput,
    AiTask, AiTextEmbeddingsOutput, PluginError, AI_SPEECH_SAMPLE_RATE_HZ, MAX_AI_EMBED_DIMENSIONS,
    MAX_AI_EMBED_TEXTS, MAX_AI_EMBED_TEXT_BYTES, MAX_AI_LANGUAGES, MAX_AI_MODELS,
    MAX_AI_MODEL_NAME_BYTES, MAX_AI_SPEECH_AUDIO_BYTES, MAX_AI_SPEECH_HINTS,
    MAX_AI_SPEECH_HINT_BYTES, MAX_AI_SPEECH_TEXT_BYTES, MAX_AI_SPEECH_WORDS,
    MAX_AI_SPEECH_WORD_BYTES,
};

/// The name space of task aliases: `@library/text-embeddings` names the
/// model the library chose for the task. No plugin serving models may use
/// it as its id.
pub const AI_ALIAS_NAMESPACE: &str = "library";

/// Longest model revision digest, in bytes. Revisions are printable ASCII
/// without spaces.
pub const MAX_AI_REVISION_BYTES: usize = 128;

/// Longest language tag on a model, in bytes (the longest well-formed
/// BCP 47 tag).
pub const MAX_AI_LANGUAGE_TAG_BYTES: usize = 35;

/// Bytes in one vector component: an IEEE 754 32-bit float.
const F32_BYTES: usize = 4;

/// Bytes in one sample of speech audio: a signed 16-bit integer.
const SPEECH_SAMPLE_BYTES: usize = 2;

/// Highest confidence a speech-to-text reply may state.
const MAX_SPEECH_CONFIDENCE: u32 = 100;

/// Why a model listing, run or reply was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    /// A model name is not `@<plugin id>/<model id>` or a task alias, or
    /// is over [`MAX_AI_MODEL_NAME_BYTES`].
    BadModelName,
    /// A model id is not `[a-z0-9][a-z0-9._-]*`, or its full name would be
    /// over [`MAX_AI_MODEL_NAME_BYTES`].
    BadModelId,
    /// A task alias names no known task.
    UnknownAlias,
    /// A listing has more than [`MAX_AI_MODELS`] models.
    TooManyModels,
    /// A listing names the same model id twice.
    DuplicateModel(String),
    /// A revision is empty, too long, or holds a space or a non-printable
    /// byte.
    BadRevision,
    /// A vector length is zero, over [`MAX_AI_EMBED_DIMENSIONS`], or
    /// missing on a text-embedding model.
    BadDimensions,
    /// A text-embedding model declares no token limit, or zero.
    BadMaxTokens,
    /// A model's language list is too long, repeats a tag or holds a
    /// malformed one.
    BadLanguages,
    /// A run carries no input for any task.
    NoInput,
    /// A task alias was given input for another task.
    AliasOfAnotherTask,
    /// A run carries input for more than one task.
    ManyInputs,
    /// Speech audio is empty, over [`MAX_AI_SPEECH_AUDIO_BYTES`], or not a
    /// whole number of 16-bit samples.
    BadAudio,
    /// Speech audio is longer than the model's listed limit.
    AudioTooLong,
    /// The language of a speech input or reply is not a language tag.
    BadSpeechLanguage,
    /// A speech input has more than [`MAX_AI_SPEECH_HINTS`] hints.
    TooManyHints,
    /// The hint at this index is empty, over [`MAX_AI_SPEECH_HINT_BYTES`]
    /// or holds a control character.
    BadHint(usize),
    /// A speech-to-text model lists no audio limit, zero, or more than
    /// [`MAX_AI_SPEECH_AUDIO_BYTES`] holds.
    BadMaxAudio,
    /// A transcript is over [`MAX_AI_SPEECH_TEXT_BYTES`] or holds a
    /// control character.
    BadTranscript,
    /// A reply has more than [`MAX_AI_SPEECH_WORDS`] words, words without
    /// text, or words from a model that listed none.
    BadWordList,
    /// The word at this index is empty, over [`MAX_AI_SPEECH_WORD_BYTES`],
    /// holds a control character, ends before it starts, ends after the
    /// audio or starts before the word in front of it.
    BadWord(usize),
    /// A reply's confidence is over 100.
    BadConfidence,
    /// A reply carries the output of another task than the model's.
    WrongOutput,
    /// A text-embedding input has more than [`MAX_AI_EMBED_TEXTS`] texts.
    TooManyTexts,
    /// The text at this index is empty or over
    /// [`MAX_AI_EMBED_TEXT_BYTES`].
    BadText(usize),
    /// The reply's vector bytes are not one vector of the declared length
    /// per input text.
    VectorCount,
    /// The vector at this index holds a number that is not finite.
    NotFinite(usize),
    /// The fallback indexes are not ascending, repeat, or point past the
    /// input.
    BadFallbacks,
    /// The reply's vector length differs from the model's listing.
    DimensionsChanged,
    /// The reply's revision differs from the model's listing.
    RevisionChanged,
    /// A model plugin's reply named a model; only the host does.
    UnexpectedModelName,
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadModelName => {
                f.write_str("model name is not `@<plugin id>/<model id>` or a task alias")
            }
            Self::BadModelId => {
                f.write_str("model id is not lowercase letters, digits, `.`, `_` or `-`")
            }
            Self::UnknownAlias => f.write_str("model alias names no known task"),
            Self::TooManyModels => write!(f, "more than {MAX_AI_MODELS} models"),
            Self::DuplicateModel(id) => write!(f, "model `{id}` is listed twice"),
            Self::BadRevision => f.write_str("model revision is not a short printable digest"),
            Self::BadDimensions => write!(
                f,
                "vector length is not between 1 and {MAX_AI_EMBED_DIMENSIONS}"
            ),
            Self::BadMaxTokens => f.write_str("text-embedding model declares no token limit"),
            Self::BadLanguages => f.write_str("model language list is malformed"),
            Self::NoInput => f.write_str("model run carries no input"),
            Self::AliasOfAnotherTask => {
                f.write_str("model run names the alias of another task than its input's")
            }
            Self::ManyInputs => f.write_str("model run carries input for more than one task"),
            Self::BadAudio => write!(
                f,
                "audio is not 1 to {MAX_AI_SPEECH_AUDIO_BYTES} bytes of whole 16-bit samples"
            ),
            Self::AudioTooLong => f.write_str("audio is longer than the model takes in one run"),
            Self::BadSpeechLanguage => f.write_str("speech language is not a language tag"),
            Self::TooManyHints => write!(f, "more than {MAX_AI_SPEECH_HINTS} hints in one run"),
            Self::BadHint(index) => write!(
                f,
                "hint {index} is empty, over {MAX_AI_SPEECH_HINT_BYTES} bytes or holds a control character"
            ),
            Self::BadMaxAudio => f.write_str("speech-to-text model declares no usable audio limit"),
            Self::BadTranscript => write!(
                f,
                "transcript is over {MAX_AI_SPEECH_TEXT_BYTES} bytes or holds a control character"
            ),
            Self::BadWordList => f.write_str("reply word list is malformed"),
            Self::BadWord(index) => write!(f, "word {index} is malformed or outside the audio"),
            Self::BadConfidence => f.write_str("reply confidence is over 100"),
            Self::WrongOutput => f.write_str("reply carries the output of another task"),
            Self::TooManyTexts => write!(f, "more than {MAX_AI_EMBED_TEXTS} texts in one run"),
            Self::BadText(index) => write!(
                f,
                "text {index} is empty or over {MAX_AI_EMBED_TEXT_BYTES} bytes"
            ),
            Self::VectorCount => f.write_str("reply does not hold one vector per text"),
            Self::NotFinite(index) => write!(f, "vector {index} holds a number that is not finite"),
            Self::BadFallbacks => f.write_str("reply fallback indexes are malformed"),
            Self::DimensionsChanged => {
                f.write_str("reply vector length differs from the model's listing")
            }
            Self::RevisionChanged => f.write_str("reply revision differs from the model's listing"),
            Self::UnexpectedModelName => f.write_str("a model plugin's reply may not name a model"),
        }
    }
}

impl std::error::Error for AiError {}

impl From<AiError> for PluginError {
    fn from(err: AiError) -> Self {
        PluginError::invalid_params(err.to_string())
    }
}

/// Converts a `u32` ABI cap to `usize`, saturating on 16-bit targets.
fn cap(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The name of a task in a task alias (`text-embeddings`).
///
/// # Arguments
///
/// * `task` - The task.
///
/// # Returns
///
/// The alias segment after `@library/`.
#[must_use]
pub fn task_alias(task: AiTask) -> &'static str {
    match task {
        AiTask::TextEmbeddings => "text-embeddings",
        AiTask::SpeechToText => "speech-to-text",
    }
}

/// Every task, for looking an alias up.
const ALL_TASKS: [AiTask; 2] = [AiTask::TextEmbeddings, AiTask::SpeechToText];

/// Whether `text` is one line of plain text: no control character, so no
/// line break, tab or NUL.
fn is_plain_line(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// How long speech audio of `bytes` bytes plays, in milliseconds, rounded
/// up to a whole millisecond.
///
/// # Arguments
///
/// * `bytes` - Length of [`AiSpeechToTextInput::audio`].
///
/// # Returns
///
/// The duration; `u32::MAX` when it does not fit.
#[must_use]
pub fn speech_audio_ms(bytes: usize) -> u32 {
    let samples = u64::try_from(bytes / SPEECH_SAMPLE_BYTES).unwrap_or(u64::MAX);
    let rate = u64::from(AI_SPEECH_SAMPLE_RATE_HZ);
    let ms = samples.saturating_mul(1000).div_ceil(rate);
    u32::try_from(ms).unwrap_or(u32::MAX)
}

/// Longest audio one run may carry, in milliseconds: what
/// [`MAX_AI_SPEECH_AUDIO_BYTES`] holds.
///
/// # Returns
///
/// The limit a model's `max_audio_ms` may not exceed.
#[must_use]
pub fn max_speech_audio_ms() -> u32 {
    speech_audio_ms(cap(MAX_AI_SPEECH_AUDIO_BYTES))
}

/// Whether `id` is a model id as a plugin lists it: a lowercase letter or
/// digit, then lowercase letters, digits, `.`, `_` and `-`, short enough
/// that the longest plugin id still fits before it in
/// [`MAX_AI_MODEL_NAME_BYTES`].
///
/// # Arguments
///
/// * `id` - The model id, without its `@<plugin id>/` prefix.
///
/// # Returns
///
/// True when the id is well formed.
#[must_use]
pub fn is_ai_model_id(id: &str) -> bool {
    /// Room kept for `@`, the longest plugin id (32 bytes) and `/`.
    const PREFIX_ROOM: usize = 34;
    let bytes = id.as_bytes();
    let fits = bytes.len() <= cap(MAX_AI_MODEL_NAME_BYTES).saturating_sub(PREFIX_ROOM);
    match bytes.split_first() {
        Some((first, rest)) => {
            fits && (first.is_ascii_lowercase() || first.is_ascii_digit())
                && rest.iter().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
                })
        }
        None => false,
    }
}

/// Whether `id` follows the plugin id grammar: `[a-z0-9_]{2,32}` with no
/// leading, trailing or doubled `_`.
fn is_plugin_id(id: &str) -> bool {
    (2..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !id.starts_with('_')
        && !id.ends_with('_')
        && !id.contains("__")
}

/// A model as a caller names it on the `AI` binding.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AiModelName {
    /// One model of one plugin: `@<plugin id>/<model id>`.
    Model {
        /// Id of the plugin that serves the model.
        plugin: String,
        /// The model's id within that plugin.
        model: String,
    },
    /// The model the library chose for a task: `@library/<task>`.
    Alias(AiTask),
}

impl AiModelName {
    /// Parses a model name.
    ///
    /// # Arguments
    ///
    /// * `name` - The name as a caller wrote it.
    ///
    /// # Returns
    ///
    /// The plugin and model it names, or the task it is an alias for.
    ///
    /// # Errors
    ///
    /// [`AiError::BadModelName`] when the name is malformed or too long,
    /// and [`AiError::UnknownAlias`] when it is `@library/` followed by
    /// something that is not a task.
    pub fn parse(name: &str) -> Result<Self, AiError> {
        if name.len() > cap(MAX_AI_MODEL_NAME_BYTES) {
            return Err(AiError::BadModelName);
        }
        let (plugin, model) = name
            .strip_prefix('@')
            .and_then(|rest| rest.split_once('/'))
            .ok_or(AiError::BadModelName)?;
        if plugin == AI_ALIAS_NAMESPACE {
            return ALL_TASKS
                .into_iter()
                .find(|task| task_alias(*task) == model)
                .map(Self::Alias)
                .ok_or(AiError::UnknownAlias);
        }
        if !is_plugin_id(plugin) || !is_ai_model_id(model) {
            return Err(AiError::BadModelName);
        }
        Ok(Self::Model {
            plugin: plugin.to_string(),
            model: model.to_string(),
        })
    }
}

impl std::fmt::Display for AiModelName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Model { plugin, model } => write!(f, "@{plugin}/{model}"),
            Self::Alias(task) => write!(f, "@{AI_ALIAS_NAMESPACE}/{}", task_alias(*task)),
        }
    }
}

/// Whether `revision` is a usable revision digest: 1 to
/// [`MAX_AI_REVISION_BYTES`] bytes of printable ASCII with no space.
fn is_revision(revision: &str) -> bool {
    !revision.is_empty()
        && revision.len() <= MAX_AI_REVISION_BYTES
        && revision.bytes().all(|b| b.is_ascii_graphic())
}

/// Whether `tag` has the shape of a language tag: ASCII letters and digits
/// in `-`-separated parts of 1 to 8 characters.
fn is_language_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= MAX_AI_LANGUAGE_TAG_BYTES
        && tag.split('-').all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// Checks one listed model.
///
/// # Arguments
///
/// * `model` - The model as the plugin listed it.
///
/// # Errors
///
/// The first rule the model breaks.
pub fn check_model(model: &AiModel) -> Result<(), AiError> {
    if !is_ai_model_id(&model.model_id) {
        return Err(AiError::BadModelId);
    }
    if !is_revision(&model.revision) {
        return Err(AiError::BadRevision);
    }
    if model.languages.len() > cap(MAX_AI_LANGUAGES) {
        return Err(AiError::BadLanguages);
    }
    let mut seen = BTreeSet::new();
    for tag in &model.languages {
        if !is_language_tag(tag) || !seen.insert(tag.to_ascii_lowercase()) {
            return Err(AiError::BadLanguages);
        }
    }
    match model.task {
        AiTask::TextEmbeddings => {
            match model.dimensions {
                Some(dimensions) if (1..=MAX_AI_EMBED_DIMENSIONS).contains(&dimensions) => {}
                Some(_) | None => return Err(AiError::BadDimensions),
            }
            match model.max_tokens {
                Some(tokens) if tokens > 0 => {}
                Some(_) | None => return Err(AiError::BadMaxTokens),
            }
        }
        AiTask::SpeechToText => match model.max_audio_ms {
            Some(ms) if (1..=max_speech_audio_ms()).contains(&ms) => {}
            Some(_) | None => return Err(AiError::BadMaxAudio),
        },
    }
    Ok(())
}

/// Checks a model plugin's listing: at most [`MAX_AI_MODELS`] well-formed
/// models, each id once.
///
/// # Arguments
///
/// * `list` - The reply to `AiModels.models`.
///
/// # Errors
///
/// The first rule the listing breaks.
pub fn check_models(list: &AiModelList) -> Result<(), AiError> {
    if list.models.len() > cap(MAX_AI_MODELS) {
        return Err(AiError::TooManyModels);
    }
    let mut seen = BTreeSet::new();
    for model in &list.models {
        check_model(model)?;
        if !seen.insert(model.model_id.as_str()) {
            return Err(AiError::DuplicateModel(model.model_id.clone()));
        }
    }
    Ok(())
}

/// Checks the input of one run and says which task it is for.
///
/// # Arguments
///
/// * `input` - The run's input.
///
/// # Returns
///
/// The task whose field is set.
///
/// # Errors
///
/// [`AiError::NoInput`] when no task's field is set,
/// [`AiError::ManyInputs`] when more than one is, otherwise the first rule
/// that task's input breaks.
pub fn check_input(input: &AiInput) -> Result<AiTask, AiError> {
    let texts = &input.text_embeddings.texts;
    let speech = &input.speech_to_text;
    let speech_set =
        !speech.audio.is_empty() || speech.language.is_some() || !speech.hints.is_empty();
    match (texts.is_empty(), speech_set) {
        (true, false) => return Err(AiError::NoInput),
        (false, true) => return Err(AiError::ManyInputs),
        (true, true) => return check_speech_input(speech).map(|()| AiTask::SpeechToText),
        (false, false) => {}
    }
    if texts.len() > cap(MAX_AI_EMBED_TEXTS) {
        return Err(AiError::TooManyTexts);
    }
    for (index, item) in texts.iter().enumerate() {
        if item.text.is_empty() || item.text.len() > cap(MAX_AI_EMBED_TEXT_BYTES) {
            return Err(AiError::BadText(index));
        }
    }
    Ok(AiTask::TextEmbeddings)
}

/// Checks the input of one speech-to-text run.
///
/// # Errors
///
/// The first rule the input breaks.
fn check_speech_input(input: &AiSpeechToTextInput) -> Result<(), AiError> {
    let bytes = input.audio.len();
    if bytes == 0
        || bytes > cap(MAX_AI_SPEECH_AUDIO_BYTES)
        || !bytes.is_multiple_of(SPEECH_SAMPLE_BYTES)
    {
        return Err(AiError::BadAudio);
    }
    if input
        .language
        .as_deref()
        .is_some_and(|tag| !is_language_tag(tag))
    {
        return Err(AiError::BadSpeechLanguage);
    }
    if input.hints.len() > cap(MAX_AI_SPEECH_HINTS) {
        return Err(AiError::TooManyHints);
    }
    for (index, hint) in input.hints.iter().enumerate() {
        if hint.is_empty() || hint.len() > cap(MAX_AI_SPEECH_HINT_BYTES) || !is_plain_line(hint) {
            return Err(AiError::BadHint(index));
        }
    }
    Ok(())
}

/// Checks that a checked input fits the model it is sent to. Speech audio
/// may be no longer than the model listed; text embeddings have no
/// per-model limit, because a model cuts a long text off itself.
///
/// # Arguments
///
/// * `model` - The model as its plugin listed it (checked by
///   [`check_model`]).
/// * `input` - The input (checked by [`check_input`]).
///
/// # Errors
///
/// [`AiError::AudioTooLong`] when the audio is longer than the model's
/// `max_audio_ms`.
pub fn check_input_fits_model(model: &AiModel, input: &AiInput) -> Result<(), AiError> {
    match model.task {
        AiTask::TextEmbeddings => Ok(()),
        AiTask::SpeechToText => {
            let limit = model.max_audio_ms.unwrap_or(0);
            if speech_audio_ms(input.speech_to_text.audio.len()) > limit {
                return Err(AiError::AudioTooLong);
            }
            Ok(())
        }
    }
}

/// Checks a caller's run on the `AI` binding.
///
/// # Arguments
///
/// * `params` - The params of `AiRunner.run`.
///
/// # Returns
///
/// The parsed model name and the task the input is for. An alias for
/// another task than the input's is refused.
///
/// # Errors
///
/// The first rule the name or the input breaks.
pub fn check_binding_run_params(params: &AiRunParams) -> Result<(AiModelName, AiTask), AiError> {
    let name = AiModelName::parse(&params.model)?;
    let task = check_input(&params.input)?;
    match &name {
        AiModelName::Alias(alias) if *alias != task => Err(AiError::AliasOfAnotherTask),
        AiModelName::Alias(_) | AiModelName::Model { .. } => Ok((name, task)),
    }
}

/// Checks a run before a model plugin sees it on its `ai` entrypoint.
///
/// # Arguments
///
/// * `params` - The params of `AiModels.run`; `model` is the plugin's own
///   model id.
///
/// # Returns
///
/// The task the input is for.
///
/// # Errors
///
/// The first rule the model id or the input breaks.
pub fn check_entrypoint_run_params(params: &AiRunParams) -> Result<AiTask, AiError> {
    if !is_ai_model_id(&params.model) {
        return Err(AiError::BadModelId);
    }
    check_input(&params.input)
}

/// Splits checked text-embedding output into its vectors.
///
/// # Arguments
///
/// * `output` - Output that passed [`check_run_output`].
///
/// # Returns
///
/// One vector per input text, in input order. Empty when `dimensions` is
/// zero.
#[must_use]
pub fn embedding_vectors(output: &AiTextEmbeddingsOutput) -> Vec<Vec<f32>> {
    let width = cap(output.dimensions).saturating_mul(F32_BYTES);
    if width == 0 {
        return Vec::new();
    }
    output
        .vectors
        .chunks_exact(width)
        .map(|vector| {
            vector
                .as_chunks::<F32_BYTES>()
                .0
                .iter()
                .map(|le| f32::from_le_bytes(*le))
                .collect()
        })
        .collect()
}

/// Packs vectors into the wire form of [`AiTextEmbeddingsOutput::vectors`]:
/// little-endian 32-bit floats, concatenated.
///
/// # Arguments
///
/// * `vectors` - The vectors, all of one length.
///
/// # Returns
///
/// The bytes.
#[must_use]
pub fn pack_embedding_vectors(vectors: &[Vec<f32>]) -> Vec<u8> {
    vectors
        .iter()
        .flat_map(|vector| vector.iter().flat_map(|value| value.to_le_bytes()))
        .collect()
}

/// Packs samples into the wire form of [`AiSpeechToTextInput::audio`]:
/// signed 16-bit little-endian integers, concatenated.
///
/// # Arguments
///
/// * `samples` - One channel of audio at [`AI_SPEECH_SAMPLE_RATE_HZ`].
///
/// # Returns
///
/// The bytes.
#[must_use]
pub fn pack_speech_samples(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect()
}

/// Splits the wire form of [`AiSpeechToTextInput::audio`] into samples.
///
/// # Arguments
///
/// * `audio` - Audio that passed [`check_input`]. A trailing odd byte is
///   dropped.
///
/// # Returns
///
/// One channel of samples at [`AI_SPEECH_SAMPLE_RATE_HZ`].
#[must_use]
pub fn speech_samples(audio: &[u8]) -> Vec<i16> {
    audio
        .as_chunks::<SPEECH_SAMPLE_BYTES>()
        .0
        .iter()
        .map(|le| i16::from_le_bytes(*le))
        .collect()
}

/// Checks a model plugin's reply to a run against the input it answers and
/// the model's listing.
///
/// For text embeddings: the vector length is the one the model listed,
/// there is exactly one vector per input text, every number is finite, the
/// revision is the model's, and the fallback indexes are ascending, unique
/// and inside the input.
///
/// For speech to text: the text is one line within its size limit, the
/// revision is the model's, and the words (none unless the model listed
/// word times) each have text, lie inside the audio and never start
/// before the word in front of them.
///
/// Either way the output of the other task is absent.
///
/// # Arguments
///
/// * `model` - The model as its plugin listed it (checked by
///   [`check_model`]).
/// * `input` - The input the reply answers (checked by [`check_input`]).
/// * `reply` - The success payload of `AiModels.run`.
///
/// # Errors
///
/// The first rule the reply breaks.
pub fn check_run_output(model: &AiModel, input: &AiInput, reply: &AiRunOk) -> Result<(), AiError> {
    if reply.model.as_deref().is_some_and(|name| !name.is_empty()) {
        return Err(AiError::UnexpectedModelName);
    }
    match model.task {
        AiTask::TextEmbeddings => {
            if reply.output.speech_to_text != AiSpeechToTextOutput::default() {
                return Err(AiError::WrongOutput);
            }
            check_text_embeddings_output(
                model,
                input.text_embeddings.texts.len(),
                &reply.output.text_embeddings,
            )
        }
        AiTask::SpeechToText => {
            if reply.output.text_embeddings != AiTextEmbeddingsOutput::default() {
                return Err(AiError::WrongOutput);
            }
            check_speech_to_text_output(
                model,
                speech_audio_ms(input.speech_to_text.audio.len()),
                &reply.output.speech_to_text,
            )
        }
    }
}

/// Checks speech-to-text output for audio of `audio_ms` milliseconds.
///
/// # Errors
///
/// The first rule the output breaks.
fn check_speech_to_text_output(
    model: &AiModel,
    audio_ms: u32,
    output: &AiSpeechToTextOutput,
) -> Result<(), AiError> {
    if !is_revision(&output.revision) {
        return Err(AiError::BadRevision);
    }
    if output.revision != model.revision {
        return Err(AiError::RevisionChanged);
    }
    if output.text.len() > cap(MAX_AI_SPEECH_TEXT_BYTES) || !is_plain_line(&output.text) {
        return Err(AiError::BadTranscript);
    }
    if output
        .language
        .as_deref()
        .is_some_and(|tag| !is_language_tag(tag))
    {
        return Err(AiError::BadSpeechLanguage);
    }
    if output.confidence.is_some_and(|c| c > MAX_SPEECH_CONFIDENCE) {
        return Err(AiError::BadConfidence);
    }
    let words = &output.words;
    let unexpected = !words.is_empty() && (!model.word_times || output.text.is_empty());
    if unexpected || words.len() > cap(MAX_AI_SPEECH_WORDS) {
        return Err(AiError::BadWordList);
    }
    let mut previous_start = 0;
    for (index, word) in words.iter().enumerate() {
        let text_ok = !word.text.is_empty()
            && word.text.len() <= cap(MAX_AI_SPEECH_WORD_BYTES)
            && is_plain_line(&word.text);
        let time_ok = word.start_ms <= word.end_ms
            && word.end_ms <= audio_ms
            && word.start_ms >= previous_start;
        if !text_ok || !time_ok {
            return Err(AiError::BadWord(index));
        }
        previous_start = word.start_ms;
    }
    Ok(())
}

/// Checks text-embedding output for `texts` input texts.
///
/// # Errors
///
/// The first rule the output breaks.
fn check_text_embeddings_output(
    model: &AiModel,
    texts: usize,
    output: &AiTextEmbeddingsOutput,
) -> Result<(), AiError> {
    if !(1..=MAX_AI_EMBED_DIMENSIONS).contains(&output.dimensions) {
        return Err(AiError::BadDimensions);
    }
    if model.dimensions != Some(output.dimensions) {
        return Err(AiError::DimensionsChanged);
    }
    if !is_revision(&output.revision) {
        return Err(AiError::BadRevision);
    }
    if output.revision != model.revision {
        return Err(AiError::RevisionChanged);
    }
    let width = cap(output.dimensions).saturating_mul(F32_BYTES);
    if texts == 0 || texts.checked_mul(width) != Some(output.vectors.len()) {
        return Err(AiError::VectorCount);
    }
    for (index, vector) in output.vectors.chunks_exact(width).enumerate() {
        let finite = vector
            .as_chunks::<F32_BYTES>()
            .0
            .iter()
            .all(|le| f32::from_le_bytes(*le).is_finite());
        if !finite {
            return Err(AiError::NotFinite(index));
        }
    }
    let mut previous: Option<u32> = None;
    for &index in &output.fallbacks {
        let inside = usize::try_from(index).is_ok_and(|i| i < texts);
        if !inside || previous.is_some_and(|p| p >= index) {
            return Err(AiError::BadFallbacks);
        }
        previous = Some(index);
    }
    Ok(())
}

/// Reads one unpacked Cap'n Proto message with a traversal limit sized to
/// the input, so a message cannot make the reader walk more than it holds.
///
/// # Errors
///
/// Returns the Cap'n Proto error the reader reports.
fn read_message(
    bytes: &[u8],
) -> capnp::Result<capnp::message::Reader<capnp::serialize::OwnedSegments>> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)
}

/// Decodes an `AiRunReply` from an unpacked Cap'n Proto message, the form
/// a model plugin's reply crosses the plugin boundary in.
///
/// # Arguments
///
/// * `bytes` - The message bytes.
///
/// # Returns
///
/// The reply: the output, or the plugin's typed error.
///
/// # Errors
///
/// Returns the Cap'n Proto error the reader reports.
pub fn decode_ai_run_reply_bytes(bytes: &[u8]) -> capnp::Result<Result<AiRunOk, PluginError>> {
    let reader = read_message(bytes)?;
    crate::read_ai_run_reply(reader.get_root::<crate::plugin_capnp::ai_run_reply::Reader<'_>>()?)
}

/// Encodes an `AiRunReply`, the inverse of [`decode_ai_run_reply_bytes`].
///
/// # Arguments
///
/// * `reply` - The reply to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_ai_run_reply_bytes(reply: &Result<AiRunOk, PluginError>) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_ai_run_reply(
        message.init_root::<crate::plugin_capnp::ai_run_reply::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// Decodes `AiRunParams` from an unpacked Cap'n Proto message, the form a
/// plugin's run on the `AI` binding crosses the plugin boundary in.
///
/// # Arguments
///
/// * `bytes` - The message bytes.
///
/// # Returns
///
/// The run.
///
/// # Errors
///
/// Returns the Cap'n Proto error the reader reports.
pub fn decode_ai_run_params_bytes(bytes: &[u8]) -> capnp::Result<AiRunParams> {
    let reader = read_message(bytes)?;
    crate::read_ai_run_params(reader.get_root::<crate::plugin_capnp::ai_run_params::Reader<'_>>()?)
}

/// Encodes `AiRunParams`, the inverse of [`decode_ai_run_params_bytes`].
///
/// # Arguments
///
/// * `params` - The run to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_ai_run_params_bytes(params: &AiRunParams) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_ai_run_params(
        message.init_root::<crate::plugin_capnp::ai_run_params::Builder<'_>>(),
        params,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

/// Decodes an `AiModelsReply` from an unpacked Cap'n Proto message, the
/// form a model plugin's listing crosses the plugin boundary in.
///
/// # Arguments
///
/// * `bytes` - The message bytes.
///
/// # Returns
///
/// The listing, or the plugin's typed error.
///
/// # Errors
///
/// Returns the Cap'n Proto error the reader reports.
pub fn decode_ai_models_reply_bytes(
    bytes: &[u8],
) -> capnp::Result<Result<AiModelList, PluginError>> {
    let reader = read_message(bytes)?;
    crate::read_ai_models_reply(
        reader.get_root::<crate::plugin_capnp::ai_models_reply::Reader<'_>>()?,
    )
}

/// Encodes an `AiModelsReply`, the inverse of
/// [`decode_ai_models_reply_bytes`].
///
/// # Arguments
///
/// * `reply` - The listing to encode.
///
/// # Returns
///
/// The message bytes.
///
/// # Errors
///
/// Returns the Cap'n Proto error the builder reports.
pub fn encode_ai_models_reply_bytes(
    reply: &Result<AiModelList, PluginError>,
) -> capnp::Result<Vec<u8>> {
    let mut message = capnp::message::Builder::new_default();
    crate::write_ai_models_reply(
        message.init_root::<crate::plugin_capnp::ai_models_reply::Builder<'_>>(),
        reply,
    )?;
    Ok(capnp::serialize::write_message_to_words(&message))
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::{AiEmbedText, AiOutput, AiTextEmbeddingsInput, AiTextRole};

    fn model() -> AiModel {
        AiModel {
            model_id: "bekko-a8m".into(),
            task: AiTask::TextEmbeddings,
            revision: "sha256:0a1b".into(),
            dimensions: Some(2),
            max_tokens: Some(512),
            languages: vec!["en".into(), "pt-BR".into()],
            max_audio_ms: None,
            word_times: false,
        }
    }

    fn input(texts: &[&str]) -> AiInput {
        AiInput {
            text_embeddings: AiTextEmbeddingsInput {
                texts: texts
                    .iter()
                    .map(|text| AiEmbedText {
                        text: (*text).to_string(),
                        role: AiTextRole::Document,
                    })
                    .collect(),
            },
            speech_to_text: Default::default(),
        }
    }

    fn reply(vectors: &[Vec<f32>]) -> AiRunOk {
        AiRunOk {
            output: AiOutput {
                text_embeddings: AiTextEmbeddingsOutput {
                    dimensions: 2,
                    vectors: pack_embedding_vectors(vectors),
                    revision: "sha256:0a1b".into(),
                    fallbacks: Vec::new(),
                },
                speech_to_text: Default::default(),
            },
            model: None,
        }
    }

    #[test]
    fn names_parse_and_print_back() {
        let name = AiModelName::parse("@embedder/bekko-a8m").unwrap();
        assert_eq!(
            name,
            AiModelName::Model {
                plugin: "embedder".into(),
                model: "bekko-a8m".into()
            }
        );
        assert_eq!(name.to_string(), "@embedder/bekko-a8m");
        let alias = AiModelName::parse("@library/text-embeddings").unwrap();
        assert_eq!(alias, AiModelName::Alias(AiTask::TextEmbeddings));
        assert_eq!(alias.to_string(), "@library/text-embeddings");
    }

    #[test]
    fn malformed_names_are_refused() {
        for bad in [
            "",
            "bekko",
            "embedder/bekko",
            "@embedder",
            "@embedder/",
            "@/bekko",
            "@Embedder/bekko",
            "@embedder/Bekko",
            "@embedder/a/b",
            "@embedder/-x",
            "@_bad/x",
            "@a/x",
        ] {
            assert_eq!(AiModelName::parse(bad), Err(AiError::BadModelName), "{bad}");
        }
        assert_eq!(
            AiModelName::parse("@library/translation"),
            Err(AiError::UnknownAlias)
        );
        let long = format!("@embedder/{}", "a".repeat(200));
        assert_eq!(AiModelName::parse(&long), Err(AiError::BadModelName));
    }

    #[test]
    fn the_longest_model_id_fits_behind_the_longest_plugin_id() {
        let id = "a".repeat(cap(MAX_AI_MODEL_NAME_BYTES) - 34);
        assert!(is_ai_model_id(&id));
        let name = format!("@{}/{id}", "p".repeat(32));
        assert!(AiModelName::parse(&name).is_ok());
        assert!(!is_ai_model_id(&format!("{id}a")));
    }

    #[test]
    fn listings_are_checked() {
        let good = AiModelList {
            models: vec![model()],
        };
        assert_eq!(check_models(&good), Ok(()));
        let twice = AiModelList {
            models: vec![model(), model()],
        };
        assert_eq!(
            check_models(&twice),
            Err(AiError::DuplicateModel("bekko-a8m".into()))
        );
        let many = AiModelList {
            models: (0..=MAX_AI_MODELS)
                .map(|n| AiModel {
                    model_id: format!("m{n}"),
                    ..model()
                })
                .collect(),
        };
        assert_eq!(check_models(&many), Err(AiError::TooManyModels));
    }

    #[test]
    fn a_model_must_carry_its_facts() {
        let cases: [(AiModel, AiError); 8] = [
            (
                AiModel {
                    model_id: "Bad".into(),
                    ..model()
                },
                AiError::BadModelId,
            ),
            (
                AiModel {
                    revision: String::new(),
                    ..model()
                },
                AiError::BadRevision,
            ),
            (
                AiModel {
                    revision: "has space".into(),
                    ..model()
                },
                AiError::BadRevision,
            ),
            (
                AiModel {
                    dimensions: None,
                    ..model()
                },
                AiError::BadDimensions,
            ),
            (
                AiModel {
                    dimensions: Some(MAX_AI_EMBED_DIMENSIONS + 1),
                    ..model()
                },
                AiError::BadDimensions,
            ),
            (
                AiModel {
                    max_tokens: None,
                    ..model()
                },
                AiError::BadMaxTokens,
            ),
            (
                AiModel {
                    languages: vec!["en".into(), "EN".into()],
                    ..model()
                },
                AiError::BadLanguages,
            ),
            (
                AiModel {
                    languages: vec!["en_US".into()],
                    ..model()
                },
                AiError::BadLanguages,
            ),
        ];
        for (candidate, want) in cases {
            assert_eq!(check_model(&candidate), Err(want));
        }
    }

    #[test]
    fn inputs_are_checked() {
        assert_eq!(check_input(&input(&["a"])), Ok(AiTask::TextEmbeddings));
        assert_eq!(check_input(&input(&[])), Err(AiError::NoInput));
        assert_eq!(check_input(&input(&["a", ""])), Err(AiError::BadText(1)));
        let long = "a".repeat(cap(MAX_AI_EMBED_TEXT_BYTES) + 1);
        assert_eq!(check_input(&input(&[&long])), Err(AiError::BadText(0)));
        let many: Vec<&str> = (0..=MAX_AI_EMBED_TEXTS).map(|_| "a").collect();
        assert_eq!(check_input(&input(&many)), Err(AiError::TooManyTexts));
    }

    #[test]
    fn run_params_are_checked_on_both_sides() {
        let run = AiRunParams {
            model: "@library/text-embeddings".into(),
            input: input(&["a"]),
        };
        assert_eq!(
            check_binding_run_params(&run),
            Ok((
                AiModelName::Alias(AiTask::TextEmbeddings),
                AiTask::TextEmbeddings
            ))
        );
        assert_eq!(
            check_entrypoint_run_params(&run),
            Err(AiError::BadModelId),
            "a model plugin is called by its own model id"
        );
        let own = AiRunParams {
            model: "bekko-a8m".into(),
            input: input(&["a"]),
        };
        assert_eq!(
            check_entrypoint_run_params(&own),
            Ok(AiTask::TextEmbeddings)
        );
        assert_eq!(check_binding_run_params(&own), Err(AiError::BadModelName));
    }

    #[test]
    fn a_good_reply_passes_and_splits_into_vectors() {
        let vectors = vec![vec![0.5, -1.0], vec![2.0, 3.0]];
        let mut ok = reply(&vectors);
        ok.output.text_embeddings.fallbacks = vec![1];
        assert_eq!(check_run_output(&model(), &input(&["a", "b"]), &ok), Ok(()));
        assert_eq!(embedding_vectors(&ok.output.text_embeddings), vectors);
    }

    #[test]
    fn bad_replies_are_refused() {
        let two = input(&["a", "b"]);
        let good = reply(&[vec![0.5, -1.0], vec![2.0, 3.0]]);

        let short = reply(&[vec![0.5, -1.0]]);
        assert_eq!(
            check_run_output(&model(), &two, &short),
            Err(AiError::VectorCount)
        );

        let mut ragged = good.clone();
        ragged.output.text_embeddings.vectors.pop();
        assert_eq!(
            check_run_output(&model(), &two, &ragged),
            Err(AiError::VectorCount)
        );

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let reply = reply(&[vec![0.5, -1.0], vec![bad, 3.0]]);
            assert_eq!(
                check_run_output(&model(), &two, &reply),
                Err(AiError::NotFinite(1))
            );
        }

        let mut wide = good.clone();
        wide.output.text_embeddings.dimensions = 4;
        assert_eq!(
            check_run_output(&model(), &two, &wide),
            Err(AiError::DimensionsChanged)
        );

        let mut zero = good.clone();
        zero.output.text_embeddings.dimensions = 0;
        assert_eq!(
            check_run_output(&model(), &two, &zero),
            Err(AiError::BadDimensions)
        );
        assert!(embedding_vectors(&zero.output.text_embeddings).is_empty());

        let mut other = good.clone();
        other.output.text_embeddings.revision = "sha256:ffff".into();
        assert_eq!(
            check_run_output(&model(), &two, &other),
            Err(AiError::RevisionChanged)
        );

        let mut blank = good.clone();
        blank.output.text_embeddings.revision = String::new();
        assert_eq!(
            check_run_output(&model(), &two, &blank),
            Err(AiError::BadRevision)
        );

        for fallbacks in [vec![2], vec![1, 0], vec![0, 0]] {
            let mut reply = good.clone();
            reply.output.text_embeddings.fallbacks = fallbacks;
            assert_eq!(
                check_run_output(&model(), &two, &reply),
                Err(AiError::BadFallbacks)
            );
        }

        let mut named = good;
        named.model = Some("@embedder/other".into());
        assert_eq!(
            check_run_output(&model(), &two, &named),
            Err(AiError::UnexpectedModelName)
        );
    }

    #[test]
    fn messages_round_trip() {
        let run = AiRunParams {
            model: "@embedder/bekko-a8m".into(),
            input: input(&["a", "b"]),
        };
        let bytes = encode_ai_run_params_bytes(&run).unwrap();
        assert_eq!(decode_ai_run_params_bytes(&bytes).unwrap(), run);

        let ok = Ok(reply(&[vec![0.5, -1.0]]));
        let bytes = encode_ai_run_reply_bytes(&ok).unwrap();
        assert_eq!(decode_ai_run_reply_bytes(&bytes).unwrap(), ok);

        let listing = Ok(AiModelList {
            models: vec![model()],
        });
        let bytes = encode_ai_models_reply_bytes(&listing).unwrap();
        assert_eq!(decode_ai_models_reply_bytes(&bytes).unwrap(), listing);

        assert!(decode_ai_run_reply_bytes(&[0xff; 7]).is_err());
    }

    /// A speech-to-text model that lists word times and takes 30 s.
    fn speech_model() -> AiModel {
        AiModel {
            model_id: "parakeet-v3".into(),
            task: AiTask::SpeechToText,
            revision: "sha256:0a1b".into(),
            dimensions: None,
            max_tokens: None,
            languages: vec!["en".into()],
            max_audio_ms: Some(30_000),
            word_times: true,
        }
    }

    /// Speech input of `ms` milliseconds of silence.
    fn speech_input(ms: usize) -> AiInput {
        AiInput {
            text_embeddings: AiTextEmbeddingsInput::default(),
            speech_to_text: AiSpeechToTextInput {
                audio: vec![0; ms * 32],
                language: Some("en".into()),
                hints: vec!["Winston Smith".into()],
            },
        }
    }

    /// A reply that passes for two seconds of audio.
    fn speech_reply() -> AiRunOk {
        let word = |text: &str, start_ms, end_ms| crate::AiSpeechWord {
            text: text.into(),
            start_ms,
            end_ms,
        };
        AiRunOk {
            output: AiOutput {
                text_embeddings: AiTextEmbeddingsOutput::default(),
                speech_to_text: AiSpeechToTextOutput {
                    text: "It was day.".into(),
                    words: vec![
                        word("It", 80, 240),
                        word("was", 240, 400),
                        word("day.", 400, 2_000),
                    ],
                    language: Some("en".into()),
                    revision: "sha256:0a1b".into(),
                    confidence: Some(100),
                },
            },
            model: None,
        }
    }

    #[test]
    fn audio_length_is_measured_in_whole_milliseconds() {
        assert_eq!(speech_audio_ms(0), 0);
        assert_eq!(speech_audio_ms(2), 1, "one sample rounds up");
        assert_eq!(speech_audio_ms(32), 1);
        assert_eq!(speech_audio_ms(34), 2);
        assert_eq!(speech_audio_ms(32_000), 1_000);
        assert_eq!(max_speech_audio_ms(), 60_000);
        assert_eq!(speech_audio_ms(usize::MAX), u32::MAX);
        assert_eq!(task_alias(AiTask::SpeechToText), "speech-to-text");
        assert_eq!(
            AiModelName::parse("@library/speech-to-text"),
            Ok(AiModelName::Alias(AiTask::SpeechToText))
        );
    }

    #[test]
    fn samples_pack_and_split() {
        let samples = [1_i16, -2, i16::MIN, i16::MAX];
        let bytes = pack_speech_samples(&samples);
        assert_eq!(&bytes[..4], &[1, 0, 254, 255]);
        assert_eq!(speech_samples(&bytes), samples);
        assert_eq!(
            speech_samples(&[1, 0, 7]),
            [1],
            "a trailing byte is dropped"
        );
    }

    #[test]
    fn a_speech_model_must_carry_its_audio_limit() {
        assert_eq!(check_model(&speech_model()), Ok(()));
        for limit in [None, Some(0), Some(60_001)] {
            let mut model = speech_model();
            model.max_audio_ms = limit;
            assert_eq!(check_model(&model), Err(AiError::BadMaxAudio), "{limit:?}");
        }
        let mut longest = speech_model();
        longest.max_audio_ms = Some(60_000);
        assert_eq!(check_model(&longest), Ok(()));
    }

    #[test]
    fn speech_inputs_are_checked() {
        let with = |change: &dyn Fn(&mut AiSpeechToTextInput)| {
            let mut input = speech_input(100);
            change(&mut input.speech_to_text);
            check_input(&input)
        };
        assert_eq!(with(&|_| {}), Ok(AiTask::SpeechToText));
        assert_eq!(
            with(&|i| {
                i.language = None;
                i.hints.clear();
            }),
            Ok(AiTask::SpeechToText)
        );
        assert_eq!(with(&|i| i.audio.clear()), Err(AiError::BadAudio));
        assert_eq!(with(&|i| i.audio.push(0)), Err(AiError::BadAudio));
        assert_eq!(
            with(&|i| i.audio = vec![0; cap(MAX_AI_SPEECH_AUDIO_BYTES)]),
            Ok(AiTask::SpeechToText)
        );
        assert_eq!(
            with(&|i| i.audio = vec![0; cap(MAX_AI_SPEECH_AUDIO_BYTES) + 2]),
            Err(AiError::BadAudio)
        );
        assert_eq!(
            with(&|i| i.language = Some("en_US".into())),
            Err(AiError::BadSpeechLanguage)
        );
        assert_eq!(
            with(&|i| i.hints = vec!["a".into(); cap(MAX_AI_SPEECH_HINTS)]),
            Ok(AiTask::SpeechToText)
        );
        assert_eq!(
            with(&|i| i.hints = vec!["a".into(); cap(MAX_AI_SPEECH_HINTS) + 1]),
            Err(AiError::TooManyHints)
        );
        for bad in [
            String::new(),
            "two\nlines".to_string(),
            "a".repeat(cap(MAX_AI_SPEECH_HINT_BYTES) + 1),
        ] {
            assert_eq!(
                with(&|i| i.hints.push(bad.clone())),
                Err(AiError::BadHint(1)),
                "{bad:?}"
            );
        }

        let mut both = speech_input(100);
        both.text_embeddings = input(&["a"]).text_embeddings;
        assert_eq!(check_input(&both), Err(AiError::ManyInputs));
    }

    #[test]
    fn an_alias_must_match_the_input_and_audio_must_fit_the_model() {
        let run = |model: &str| AiRunParams {
            model: model.into(),
            input: speech_input(100),
        };
        assert_eq!(
            check_binding_run_params(&run("@library/speech-to-text")),
            Ok((
                AiModelName::Alias(AiTask::SpeechToText),
                AiTask::SpeechToText
            ))
        );
        assert_eq!(
            check_binding_run_params(&run("@library/text-embeddings")),
            Err(AiError::AliasOfAnotherTask)
        );
        assert_eq!(
            check_entrypoint_run_params(&run("parakeet-v3")),
            Ok(AiTask::SpeechToText)
        );

        let model = speech_model();
        assert_eq!(
            check_input_fits_model(&model, &speech_input(30_000)),
            Ok(())
        );
        assert_eq!(
            check_input_fits_model(&model, &speech_input(30_001)),
            Err(AiError::AudioTooLong)
        );
        assert_eq!(
            check_input_fits_model(&self::model(), &input(&["a"])),
            Ok(()),
            "texts have no per-model limit"
        );
    }

    #[test]
    fn speech_replies_are_checked() {
        let model = speech_model();
        let sent = speech_input(2_000);
        let check = |model: &AiModel, change: &dyn Fn(&mut AiRunOk)| {
            let mut reply = speech_reply();
            change(&mut reply);
            check_run_output(model, &sent, &reply)
        };
        assert_eq!(check(&model, &|_| {}), Ok(()));
        assert_eq!(
            check(&model, &|r| {
                let out = &mut r.output.speech_to_text;
                out.text.clear();
                out.words.clear();
                out.language = None;
                out.confidence = None;
            }),
            Ok(()),
            "silence is an empty text"
        );
        let speech = |change: &dyn Fn(&mut AiSpeechToTextOutput)| {
            check(&model, &|r| change(&mut r.output.speech_to_text))
        };
        assert_eq!(
            speech(&|o| o.revision = "two\nlines".into()),
            Err(AiError::BadRevision)
        );
        assert_eq!(
            speech(&|o| o.revision = "sha256:other".into()),
            Err(AiError::RevisionChanged)
        );
        assert_eq!(
            speech(&|o| o.text = "two\nlines".into()),
            Err(AiError::BadTranscript)
        );
        assert_eq!(
            speech(&|o| {
                o.words.clear();
                o.text = "a".repeat(cap(MAX_AI_SPEECH_TEXT_BYTES) + 1);
            }),
            Err(AiError::BadTranscript)
        );
        assert_eq!(
            speech(&|o| o.language = Some("not a tag".into())),
            Err(AiError::BadSpeechLanguage)
        );
        assert_eq!(
            speech(&|o| o.confidence = Some(101)),
            Err(AiError::BadConfidence)
        );
        assert_eq!(speech(&|o| o.text.clear()), Err(AiError::BadWordList));
        assert_eq!(
            speech(&|o| {
                let word = o.words[0].clone();
                o.words = vec![word; cap(MAX_AI_SPEECH_WORDS) + 1];
            }),
            Err(AiError::BadWordList)
        );
        assert_eq!(
            speech(&|o| o.words[1].text.clear()),
            Err(AiError::BadWord(1))
        );
        assert_eq!(
            speech(&|o| o.words[1].text = "a".repeat(cap(MAX_AI_SPEECH_WORD_BYTES) + 1)),
            Err(AiError::BadWord(1))
        );
        assert_eq!(
            speech(&|o| o.words[0].end_ms = 79),
            Err(AiError::BadWord(0)),
            "a word ends no earlier than it starts"
        );
        assert_eq!(
            speech(&|o| o.words[2].end_ms = 2_001),
            Err(AiError::BadWord(2)),
            "a word ends inside the audio"
        );
        assert_eq!(
            speech(&|o| o.words[2].start_ms = 239),
            Err(AiError::BadWord(2)),
            "starts never go back"
        );

        let mut untimed = speech_model();
        untimed.word_times = false;
        assert_eq!(check(&untimed, &|_| {}), Err(AiError::BadWordList));
        assert_eq!(
            check(&untimed, &|r| r.output.speech_to_text.words.clear()),
            Ok(())
        );

        // Each task's reply carries nothing of the other task.
        assert_eq!(
            check(&model, &|r| r.output.text_embeddings.dimensions = 2),
            Err(AiError::WrongOutput)
        );
        let mut mixed = reply(&[vec![1.0, 2.0]]);
        mixed.output.speech_to_text.text = "words".into();
        assert_eq!(
            check_run_output(&self::model(), &input(&["a"]), &mixed),
            Err(AiError::WrongOutput)
        );
        assert_eq!(
            check(&model, &|r| r.model = Some("@other/model".into())),
            Err(AiError::UnexpectedModelName)
        );
    }

    #[test]
    fn speech_messages_round_trip() {
        let run = AiRunParams {
            model: "parakeet-v3".into(),
            input: speech_input(3),
        };
        let bytes = encode_ai_run_params_bytes(&run).expect("encode");
        assert_eq!(decode_ai_run_params_bytes(&bytes).expect("decode"), run);
        let json = serde_json::to_string(&run).expect("json");
        assert!(json.contains("\"speechToText\""), "{json}");
        assert_eq!(
            serde_json::from_str::<AiRunParams>(&json).expect("json"),
            run
        );

        let reply = speech_reply();
        let bytes = encode_ai_run_reply_bytes(&Ok(reply.clone())).expect("encode");
        assert_eq!(
            decode_ai_run_reply_bytes(&bytes).expect("decode"),
            Ok(reply)
        );
        let list = AiModelList {
            models: vec![speech_model()],
        };
        let bytes = encode_ai_models_reply_bytes(&Ok(list.clone())).expect("encode");
        assert_eq!(
            decode_ai_models_reply_bytes(&bytes).expect("decode"),
            Ok(list)
        );
    }

    #[test]
    fn errors_reach_callers_as_invalid_params() {
        let err: PluginError = AiError::BadText(3).into();
        assert_eq!(err.code, crate::PluginErrorCode::InvalidParams);
        assert!(err.message.contains("text 3"));
        for err in [
            AiError::BadModelName,
            AiError::BadModelId,
            AiError::UnknownAlias,
            AiError::TooManyModels,
            AiError::DuplicateModel("m".into()),
            AiError::BadRevision,
            AiError::BadDimensions,
            AiError::BadMaxTokens,
            AiError::BadLanguages,
            AiError::NoInput,
            AiError::TooManyTexts,
            AiError::VectorCount,
            AiError::NotFinite(0),
            AiError::BadFallbacks,
            AiError::DimensionsChanged,
            AiError::RevisionChanged,
            AiError::UnexpectedModelName,
            AiError::ManyInputs,
            AiError::AliasOfAnotherTask,
            AiError::BadAudio,
            AiError::AudioTooLong,
            AiError::BadSpeechLanguage,
            AiError::TooManyHints,
            AiError::BadHint(0),
            AiError::BadMaxAudio,
            AiError::BadTranscript,
            AiError::BadWordList,
            AiError::BadWord(0),
            AiError::BadConfidence,
            AiError::WrongOutput,
        ] {
            assert!(!err.to_string().is_empty());
        }
    }
}
