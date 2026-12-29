//! The transcriber plugin on a tiny Whisper model, end to end: model
//! directory on disk, `ai` entrypoint, real runtime.
//!
//! The model is the one `support/tiny_whisper.rs` writes: its graphs
//! follow a few rules, so the text it must write and where each token
//! must sound are worked out in the test, independently of the plugin's
//! code.

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
#![allow(clippy::missing_docs_in_private_items)]

use std::path::Path;

use bookclerk_model_pack::{SpeechArchitecture, SpeechManifest, TokenTable, WhisperSpec};
use bookclerk_plugin_ai_transcriber::model::{inspect, load, ModelError};
use bookclerk_plugin_ai_transcriber::plugin::TranscriberRoot;
use bookclerk_plugin_ai_transcriber::tdt::EngineError;
use bookclerk_plugin_ai_transcriber::whisper::{Whisper, WhisperError};
use bookclerk_plugin_sdk::ai::{check_models, check_run_output, pack_speech_samples};
use bookclerk_plugin_sdk::{
    AiInput, AiModel, AiModels, AiRunOk, AiRunParams, AiSpeechToTextInput, AiTask, BindingValues,
    Bindings, Invocation, PluginErrorCode, PluginWorker,
};

#[path = "support/tiny_whisper.rs"]
mod tiny_whisper;
use tiny_whisper::{
    audio, manifest, spec, text, tokens_file, write, write_manifest, write_model, DECODER,
    DECODER_WITH_PAST, ENCODER, TOKEN_MS,
};

/// Tokens of a prompt without hints: the start mark, the language, the
/// task and the mark for text without time marks.
const PROMPT: usize = 4;
/// A tone the tiny model hears as its first language, German.
const LOW: f64 = 300.0;
/// A tone it hears as its second language, English.
const HIGH: f64 = 5_000.0;

async fn entrypoint(models_dir: &Path) -> Box<dyn AiModels> {
    let root = TranscriberRoot::new(Some(models_dir.to_path_buf()));
    root.open(
        Invocation::default(),
        Bindings::from_values(BindingValues::default()),
    )
    .await
    .unwrap()
    .ai
    .expect("ai entrypoint")
}

fn speech(samples: &[i16], language: Option<&str>, hints: &[&str]) -> AiInput {
    AiInput {
        text_embeddings: Default::default(),
        speech_to_text: AiSpeechToTextInput {
            audio: pack_speech_samples(samples),
            language: language.map(str::to_owned),
            hints: hints.iter().map(|hint| (*hint).to_owned()).collect(),
        },
    }
}

/// Runs `model` and checks the reply the way the host does.
async fn run(ai: &dyn AiModels, model: &AiModel, input: AiInput) -> AiRunOk {
    let reply = ai
        .run(AiRunParams {
            model: model.model_id.clone(),
            input: input.clone(),
        })
        .await
        .unwrap();
    check_run_output(model, &input, &reply).expect("the host accepts the reply");
    reply
}

async fn only_model(ai: &dyn AiModels) -> AiModel {
    let list = ai.models().await.unwrap();
    check_models(&list).expect("the host accepts the listing");
    assert_eq!(list.models.len(), 1, "{list:?}");
    list.models.into_iter().next().unwrap()
}

/// The percentage the plugin reports for a mean share.
fn percent(mean_share: f64) -> u32 {
    (mean_share * 100.0).round().clamp(1.0, 100.0) as u32
}

/// The tiny model with its description changed, loaded without a
/// directory.
fn changed(change: impl FnOnce(&mut WhisperSpec)) -> Result<Whisper, EngineError> {
    let mut spec = spec(true);
    change(&mut spec);
    let manifest = manifest("tiny", true);
    Whisper::load(
        &spec,
        &manifest.languages,
        ENCODER.to_vec(),
        DECODER.to_vec(),
        DECODER_WITH_PAST.to_vec(),
        TokenTable::parse(&tokens_file(), 16).unwrap(),
        1,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_writes_the_models_text_in_the_language_it_hears() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "whisp", true);
    let ai = entrypoint(models.path()).await;
    let health = ai.health().await.unwrap();
    assert!(health.ok, "{}", health.detail);

    let model = only_model(ai.as_ref()).await;
    assert_eq!(model.model_id, "whisp");
    assert_eq!(model.task, AiTask::SpeechToText);
    assert_eq!(model.languages, ["de", "en"]);
    assert_eq!(model.max_audio_ms, Some(30_000));
    assert!(model.word_times);

    // Text and the end mark may be written, less the one suppressed token.
    let expected = write(PROMPT, &[7], &[0, 8], usize::MAX);
    assert_eq!(text(&expected.tokens), "aàb a");
    for (hertz, language, heard) in [
        (LOW, None, "de"),
        (HIGH, None, "en"),
        (LOW, Some("en-US"), "en"),
        (HIGH, Some("DE"), "de"),
    ] {
        let samples = audio(3_000, hertz);
        let reply = run(ai.as_ref(), &model, speech(&samples, language, &[])).await;
        let output = &reply.output.speech_to_text;
        assert_eq!(output.revision, model.revision);
        assert_eq!(output.language.as_deref(), Some(heard), "{hertz} Hz");
        assert_eq!(output.text, "aàb a");
        assert_eq!(output.confidence, Some(percent(expected.mean_share)));
        // Each token sounds half a second after the one before: the first
        // word is the first four tokens, the second the fifth.
        let words: Vec<(&str, u32, u32)> = output
            .words
            .iter()
            .map(|word| (word.text.as_str(), word.start_ms, word.end_ms))
            .collect();
        assert_eq!(
            words,
            [("aàb", 0, 4 * TOKEN_MS), ("a", 4 * TOKEN_MS, 5 * TOKEN_MS)]
        );
    }
    // A language the model does not list is refused before the model runs.
    let refused = ai
        .run(AiRunParams {
            model: model.model_id.clone(),
            input: speech(&audio(3_000, HIGH), Some("fr"), &[]),
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::InvalidParams, "{refused:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_without_speech_is_not_passed_to_the_model() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "whisp", true);
    let ai = entrypoint(models.path()).await;
    let model = only_model(ai.as_ref()).await;
    let level: Vec<i16> = (0..48_000)
        .map(|index| (f64::from(index) * 0.2).sin().mul_add(6_000.0, 0.0) as i16)
        .collect();
    for samples in [vec![0i16; 48_000], level, audio(300, LOW)] {
        let reply = run(ai.as_ref(), &model, speech(&samples, None, &["ab"])).await;
        let output = &reply.output.speech_to_text;
        assert_eq!(output.text, "");
        assert!(output.words.is_empty());
        assert_eq!(
            (output.confidence, output.language.as_deref()),
            (None, None)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hints_that_cut_the_text_short_are_left_out() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "whisp", true);
    let ai = entrypoint(models.path()).await;
    let model = only_model(ai.as_ref()).await;

    // " ab" is the tokens " a" and "b"; with the mark before them the
    // prompt is three tokens longer and the model ends three tokens
    // sooner, on half a character.
    let hinted = write(PROMPT + 3, &[7], &[0, 8], usize::MAX);
    assert_eq!(text(&hinted.tokens), "a\u{fffd}");

    // One word in three seconds is too few: the run is written again
    // without the hint, and the longer text kept.
    let reply = run(
        ai.as_ref(),
        &model,
        speech(&audio(3_000, LOW), None, &["ab"]),
    )
    .await;
    assert_eq!(reply.output.speech_to_text.text, "aàb a");

    // One word in one second may be all that was said: the hinted text
    // stays, and its times stay inside the audio.
    let reply = run(
        ai.as_ref(),
        &model,
        speech(&audio(1_000, LOW), None, &["ab"]),
    )
    .await;
    let output = &reply.output.speech_to_text;
    assert_eq!(output.text, "a\u{fffd}");
    assert_eq!(output.confidence, Some(percent(hinted.mean_share)));
    assert_eq!(output.words.len(), 1);
    assert!(output.words[0].start_ms <= output.words[0].end_ms && output.words[0].end_ms <= 1_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_without_word_times_gives_text_only() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "plain", false);
    let ai = entrypoint(models.path()).await;
    let model = only_model(ai.as_ref()).await;
    assert!(!model.word_times);
    let reply = run(ai.as_ref(), &model, speech(&audio(3_000, HIGH), None, &[])).await;
    let output = &reply.output.speech_to_text;
    assert_eq!(output.text, "aàb a");
    assert!(output.words.is_empty());
    assert_eq!(output.language.as_deref(), Some("en"));
}

#[test]
fn the_tokens_the_description_forbids_are_never_written() {
    let samples = audio(3_000, LOW);
    // " a" may not come first: the runner-up does, and the text goes on
    // from it.
    let model = changed(|spec| spec.begin_suppress = vec![3]).unwrap();
    let expected = write(PROMPT, &[7], &[3], usize::MAX);
    assert_eq!(text(&expected.tokens), "abb aà");
    let (transcript, language) = model
        .transcribe(&samples, Some("de"), &[], 3_000, true)
        .unwrap();
    assert_eq!(transcript.text, "abb aà");
    assert_eq!(transcript.confidence, Some(percent(expected.mean_share)));
    assert_eq!(language.map(|tag| tag.as_str()), Some("de"));
    assert_eq!(transcript.words.len(), 2);

    // "b" may never be written: the first of the equals left is, a space,
    // and the text ends with the context.
    let model = changed(|spec| spec.suppress = vec![2, 7]).unwrap();
    let expected = write(PROMPT, &[2, 7], &[0, 8], usize::MAX);
    // A language the model does not list is heard from the audio.
    let (transcript, language) = model
        .transcribe(&samples, Some("fr"), &[], 3_000, false)
        .unwrap();
    assert_eq!(language.map(|tag| tag.as_str()), Some("de"));
    assert_eq!(transcript.text, text(&expected.tokens));
    assert!(transcript.words.is_empty());
}

#[test]
fn a_text_that_fills_the_context_is_cut_and_ends_with_the_audio() {
    // A context of 16 tokens leaves room for four after the prompt and
    // the margin, and none for hints.
    let model = changed(|spec| spec.max_tokens = 16).unwrap();
    let expected = write(PROMPT, &[7], &[0, 8], 4);
    assert_eq!(text(&expected.tokens), "aàb");
    let hints = ["ab".to_owned()];
    let (transcript, _) = model
        .transcribe(&audio(3_000, LOW), None, &hints, 3_000, true)
        .unwrap();
    assert_eq!(transcript.text, "aàb");
    assert_eq!(transcript.confidence, Some(percent(expected.mean_share)));
    assert_eq!(transcript.words.len(), 1);
    assert_eq!(
        (transcript.words[0].start_ms, transcript.words[0].end_ms),
        (0, 3_000)
    );
}

#[test]
fn hint_tokens_are_the_vocabularys() {
    let models = tempfile::tempdir().unwrap();
    let dir = write_model(models.path(), "whisp", true);
    let model = load(&inspect(&dir).unwrap(), 1).unwrap();
    assert!(model.speaks("de-AT") && !model.speaks("fr"));
    assert_eq!(model.hint_tokens(" ab"), Some(vec![3, 2]));
    assert_eq!(model.hint_tokens("ab, aà"), Some(vec![6, 7, 3, 4, 5]));
    // Text that spells a control token is its letters, never the token;
    // letters the vocabulary lacks are left out.
    assert_eq!(model.hint_tokens("<|endoftext|>a"), Some(vec![1]));
}

#[test]
fn a_loaded_model_describes_itself_without_its_weights() {
    let model = changed(|_| {}).unwrap();
    let described = format!("{model:?}");
    assert!(described.contains("Graphs") && described.contains("mel_bins"));
}

#[test]
fn a_run_that_fails_is_the_models_failure() {
    use bookclerk_plugin_ai_transcriber::words::WordsError;

    assert!(matches!(
        ModelError::from(WhisperError::Engine(EngineError::TooLong)),
        ModelError::Engine(EngineError::TooLong)
    ));
    assert!(matches!(
        ModelError::from(WhisperError::Words(WordsError::TooLong)),
        ModelError::Words(WordsError::TooLong)
    ));
}

#[test]
fn graphs_that_do_not_fit_the_description_are_refused() {
    let samples = audio(3_000, LOW);
    // A layer the graphs do not have is missed at load.
    assert!(matches!(
        changed(|spec| spec.layers = 2),
        Err(EngineError::MissingName { .. })
    ));
    // Without alignment heads the attention output is not asked for.
    assert!(changed(|spec| spec.alignment_heads = 0).is_ok());
    // Another vocabulary or head count shows in the first output read.
    for change in [
        (|spec| spec.vocabulary = 17) as fn(&mut WhisperSpec),
        |spec| spec.alignment_heads = 3,
        |spec| spec.mel_bins = 3,
    ] {
        let model = changed(change).unwrap();
        assert!(matches!(
            model.transcribe(&samples, Some("de"), &[], 3_000, true),
            Err(WhisperError::Engine(
                EngineError::OutputShape { .. } | EngineError::Run { .. }
            ))
        ));
    }
    let manifest = manifest("tiny", true);
    let table = || TokenTable::parse(&tokens_file(), 16).unwrap();
    for (encoder, first, later) in [
        (&b"not a graph"[..], DECODER, DECODER_WITH_PAST),
        (ENCODER, &b"not a graph"[..], DECODER_WITH_PAST),
        (ENCODER, DECODER, &b"not a graph"[..]),
        // The decoders swapped: each lacks the other's inputs.
        (ENCODER, DECODER_WITH_PAST, DECODER),
    ] {
        let refused = Whisper::load(
            &spec(true),
            &manifest.languages,
            encoder.to_vec(),
            first.to_vec(),
            later.to_vec(),
            table(),
            1,
        );
        assert!(
            matches!(
                refused,
                Err(EngineError::Graph { .. } | EngineError::MissingName { .. })
            ),
            "{refused:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_files_are_refused_at_the_first_run() {
    fn whisper(manifest: &mut SpeechManifest) -> &mut WhisperSpec {
        match &mut manifest.architecture {
            SpeechArchitecture::Whisper(whisper) => whisper,
            SpeechArchitecture::Tdt { .. } => panic!("the tiny model is a Whisper model"),
        }
    }
    // A token table of another length than the description lists is not
    // listed at all.
    let models = tempfile::tempdir().unwrap();
    let dir = write_model(models.path(), "whisp", true);
    std::fs::write(dir.join("tokens.bin"), b"short").unwrap();
    assert!(matches!(inspect(&dir), Err(ModelError::Incomplete(file)) if file == "tokens.bin"));
    let ai = entrypoint(models.path()).await;
    assert!(ai.models().await.unwrap().models.is_empty());

    // One of the right length and other bytes is listed and refused when
    // the model is loaded.
    let mut other = tokens_file();
    *other.last_mut().unwrap() ^= 1;
    std::fs::write(dir.join("tokens.bin"), other).unwrap();
    let ai = entrypoint(models.path()).await;
    let model = only_model(ai.as_ref()).await;
    let refused = ai
        .run(AiRunParams {
            model: model.model_id.clone(),
            input: speech(&audio(3_000, LOW), None, &[]),
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::Unavailable, "{refused:?}");

    // A description that lists fewer tokens than the table holds.
    let models = tempfile::tempdir().unwrap();
    let mut fewer = manifest("whisp", true);
    whisper(&mut fewer).vocabulary = 15;
    let dir = write_manifest(models.path(), &fewer);
    assert!(matches!(
        load(&inspect(&dir).unwrap(), 1),
        Err(ModelError::Pack(_))
    ));
}
