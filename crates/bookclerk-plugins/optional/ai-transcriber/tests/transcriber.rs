//! The transcriber plugin on a tiny model, end to end: model directory on
//! disk, `ai` entrypoint, real runtime.
//!
//! The model is the tiny one `support/tiny_model.rs` writes: its weights
//! are a formula, so the frames the encoder gives and the tokens the
//! decoder gives are checked against arithmetic done in the test,
//! independently of the plugin's code.

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
#![allow(clippy::missing_docs_in_private_items)]

use std::path::Path;

use bookclerk_model_pack::{
    SpeechArchitecture, SpeechManifest, TdtDecoderSpec, TdtEncoderSpec, MANIFEST_FILE,
};
use bookclerk_plugin_ai_transcriber::features::{FeatureExtractor, Features};
use bookclerk_plugin_ai_transcriber::plugin::TranscriberRoot;
use bookclerk_plugin_ai_transcriber::tdt::{EngineError, Transducer};
use bookclerk_plugin_sdk::ai::{check_models, check_run_output, pack_speech_samples};
use bookclerk_plugin_sdk::{
    AiInput, AiModel, AiModels, AiRunOk, AiRunParams, AiSpeechToTextInput, AiTask, BindingValues,
    Bindings, Invocation, PluginErrorCode, PluginWorker, MAX_AI_MODELS,
};

#[path = "support/tiny_model.rs"]
mod tiny_model;
use tiny_model::{
    audio, decode, encode, features, manifest, text, write_model, Walk, DECODER, ENCODER, MEL_BINS,
    MS_PER_FRAME, PIECES, STRIDE,
};

async fn entrypoint(models_dir: &Path) -> Box<dyn AiModels> {
    let root = TranscriberRoot::new(Some(models_dir.to_path_buf()));
    let describe = root.describe().await.unwrap();
    assert_eq!(describe.id, "transcriber");
    root.open(
        Invocation::default(),
        Bindings::from_values(BindingValues::default()),
    )
    .await
    .unwrap()
    .ai
    .expect("ai entrypoint")
}

fn speech(samples: &[i16], language: Option<&str>) -> AiInput {
    AiInput {
        text_embeddings: Default::default(),
        speech_to_text: AiSpeechToTextInput {
            audio: pack_speech_samples(samples),
            language: language.map(str::to_owned),
            hints: vec!["Hello World".into()],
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

fn transducer() -> Transducer {
    let manifest = manifest("tiny", true);
    let SpeechArchitecture::Tdt { encoder, decoder } = &manifest.architecture else {
        panic!("the tiny model is a transducer");
    };
    Transducer::load(
        ENCODER.to_vec(),
        DECODER.to_vec(),
        encoder,
        decoder,
        PIECES,
        1,
    )
    .unwrap()
}

/// Features whose numbers are multiples of 1/4, so every sum the graphs
/// make is exact and the runtime must agree with the test to the last bit.
fn exact_features(frames: usize, seed: usize) -> Features {
    let values = (0..MEL_BINS * frames)
        .map(|index| ((index * 13 + seed * 7 + index / frames * 5) % 17) as f32 / 4.0 - 2.0)
        .collect();
    Features {
        mel_bins: MEL_BINS,
        frames,
        values,
    }
}

#[test]
fn the_graphs_give_the_reference_frames_and_tokens() {
    let transducer = transducer();
    let mut seen = Walk::default();
    let mut tokens_seen = 0;
    for (frames, seed) in [(1, 0), (2, 1), (7, 2), (40, 3), (41, 4), (120, 5), (333, 6)] {
        let features = exact_features(frames, seed);
        let encoded = transducer.encode(&features).unwrap();
        let reference = encode(&features.values, frames);
        assert_eq!(encoded.frames(), frames.div_ceil(STRIDE));
        assert_eq!(encoded.frames(), reference.len());

        let (expected, walk) = decode(&reference);
        let tokens = transducer.decode(&encoded).unwrap();
        assert_eq!(tokens.len(), expected.len(), "{frames} frames");
        for (token, expected) in tokens.iter().zip(&expected) {
            assert_eq!(
                (token.piece, token.frame, token.frames),
                (expected.piece, expected.frame, expected.frames)
            );
            assert!((f64::from(token.probability) - expected.probability).abs() < 1e-5);
        }
        tokens_seen += tokens.len();
        seen.blanks += walk.blanks;
        seen.long_jumps += walk.long_jumps;
        seen.stayed += walk.stayed;
        seen.capped += walk.capped;
    }
    // The inputs walked every branch of the decoding rule.
    assert!(tokens_seen > 20, "{tokens_seen} tokens");
    assert!(seen.blanks > 0 && seen.long_jumps > 0, "{seen:?}");
    assert!(seen.stayed > 0 && seen.capped > 0, "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_gives_the_models_text_with_a_time_for_every_word() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "tiny", true);
    let ai = entrypoint(models.path()).await;

    let health = ai.health().await.unwrap();
    assert!(health.ok, "{}", health.detail);
    assert_eq!(health.detail, "1 model(s) installed");

    let model = only_model(ai.as_ref()).await;
    assert_eq!(model.model_id, "tiny");
    assert_eq!(model.task, AiTask::SpeechToText);
    assert_eq!(model.languages, ["de", "en"]);
    assert_eq!(model.max_audio_ms, Some(30_000));
    assert!(model.word_times);
    assert_eq!((model.dimensions, model.max_tokens), (None, None));

    let extractor = FeatureExtractor::new(&features());
    for seed in 0..4 {
        let samples = audio(3, seed);
        let reply = run(ai.as_ref(), &model, speech(&samples, Some("en-GB"))).await;
        let output = &reply.output.speech_to_text;
        assert_eq!(output.revision, model.revision);
        assert_eq!(output.language, None);
        assert_eq!(reply.model, None);

        // What the graphs must give for this audio's features.
        let features = extractor.extract(&samples);
        assert_eq!(features.frames, 300);
        let (expected, _) = decode(&encode(&features.values, features.frames));
        assert!(!expected.is_empty(), "seed {seed} gives no tokens");
        assert_eq!(output.text, text(&expected));
        let spoken: Vec<&str> = output.words.iter().map(|word| word.text.as_str()).collect();
        assert_eq!(spoken.join(" "), output.text);
        let first = expected[0].frame as u32 * MS_PER_FRAME;
        assert_eq!(output.words[0].start_ms, first);
        let mean =
            expected.iter().map(|token| token.probability).sum::<f64>() / expected.len() as f64;
        let confidence = (mean * 100.0).round().clamp(1.0, 100.0) as u32;
        assert_eq!(output.confidence, Some(confidence));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_without_word_times_gives_text_only() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "plain", false);
    let ai = entrypoint(models.path()).await;
    let model = only_model(ai.as_ref()).await;
    assert!(!model.word_times);
    let reply = run(ai.as_ref(), &model, speech(&audio(2, 1), None)).await;
    let output = &reply.output.speech_to_text;
    assert!(!output.text.is_empty());
    assert!(output.words.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_too_short_to_hear_gives_an_empty_transcript() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "tiny", true);
    let ai = entrypoint(models.path()).await;
    let model = only_model(ai.as_ref()).await;
    let reply = run(ai.as_ref(), &model, speech(&[100; 159], None)).await;
    let output = &reply.output.speech_to_text;
    assert_eq!(output.text, "");
    assert!(output.words.is_empty());
    assert_eq!(output.confidence, None);
    assert_eq!(output.revision, model.revision);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_inputs_are_refused() {
    let models = tempfile::tempdir().unwrap();
    write_model(models.path(), "tiny", true);
    let ai = entrypoint(models.path()).await;
    let samples = audio(1, 0);

    let code = |params: AiRunParams| {
        let ai = ai.as_ref();
        async move { ai.run(params).await.unwrap_err().code }
    };
    let run = |model: &str, input: AiInput| AiRunParams {
        model: model.to_owned(),
        input,
    };
    // A language the model does not list.
    assert_eq!(
        code(run("tiny", speech(&samples, Some("ja")))).await,
        PluginErrorCode::InvalidParams
    );
    // Text embeddings input.
    assert_eq!(
        code(run("tiny", AiInput::default())).await,
        PluginErrorCode::InvalidParams
    );
    // A model that is not installed, and a name that is not a model id.
    for missing in ["other", "../tiny", ""] {
        assert_eq!(
            code(run(missing, speech(&samples, None))).await,
            PluginErrorCode::NotFound
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_files_are_refused_and_broken_directories_are_not_listed() {
    let models = tempfile::tempdir().unwrap();
    let dir = write_model(models.path(), "tiny", true);
    let ai = entrypoint(models.path()).await;
    let model = only_model(ai.as_ref()).await;
    let samples = audio(1, 2);
    let params = || AiRunParams {
        model: "tiny".into(),
        input: speech(&samples, None),
    };

    // A graph of the listed length with other bytes: listed, refused at load.
    let mut encoder = ENCODER.to_vec();
    let last = encoder.len() - 1;
    encoder[last] ^= 0x55;
    std::fs::write(dir.join("encoder.onnx"), &encoder).unwrap();
    assert_eq!(only_model(ai.as_ref()).await, model);
    let refused = ai.run(params()).await.unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::Unavailable);
    assert!(
        refused.message.contains("encoder.onnx"),
        "{}",
        refused.message
    );

    // Put back, the model runs; the reply carries the same revision.
    std::fs::write(dir.join("encoder.onnx"), ENCODER).unwrap();
    let reply = ai.run(params()).await.unwrap();
    assert_eq!(reply.output.speech_to_text.revision, model.revision);

    // Another description is another revision, and the model is loaded again.
    let other = manifest("tiny", false).to_json().unwrap();
    std::fs::write(dir.join(MANIFEST_FILE), other).unwrap();
    let changed = only_model(ai.as_ref()).await;
    assert_ne!(changed.revision, model.revision);
    let reply = ai.run(params()).await.unwrap();
    assert_eq!(reply.output.speech_to_text.revision, changed.revision);
    assert!(reply.output.speech_to_text.words.is_empty());

    // A graph cut short is not listed, and health says why.
    std::fs::write(dir.join("decoder.onnx"), &DECODER[..DECODER.len() - 1]).unwrap();
    assert!(ai.models().await.unwrap().models.is_empty());
    let health = ai.health().await.unwrap();
    assert!(health.ok);
    assert!(health
        .detail
        .contains("tiny: `decoder.onnx` is missing or incomplete"));
    assert_eq!(
        ai.run(params()).await.unwrap_err().code,
        PluginErrorCode::Unavailable
    );
    std::fs::write(dir.join("decoder.onnx"), DECODER).unwrap();

    // A directory named differently from its model, an embedding model's
    // description and a file that is not a description are skipped.
    let renamed = models.path().join("renamed");
    std::fs::create_dir_all(&renamed).unwrap();
    std::fs::copy(dir.join(MANIFEST_FILE), renamed.join(MANIFEST_FILE)).unwrap();
    let junk = models.path().join("junk");
    std::fs::create_dir_all(&junk).unwrap();
    std::fs::write(junk.join(MANIFEST_FILE), b"{\"format\": 2}").unwrap();
    std::fs::create_dir_all(models.path().join(".incoming-next")).unwrap();
    let list = ai.models().await.unwrap();
    assert_eq!(list.models.len(), 1);
    let health = ai.health().await.unwrap();
    assert!(
        health.detail.contains("renamed: the directory is named"),
        "{}",
        health.detail
    );
    assert!(health.detail.contains("junk: "), "{}", health.detail);
    assert!(!health.detail.contains("incoming"), "{}", health.detail);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_files_the_plugin_lists_nothing() {
    for root in [
        TranscriberRoot::new(None),
        TranscriberRoot::new(Some("/nonexistent/models".into())),
    ] {
        let ai = root
            .open(
                Invocation::default(),
                Bindings::from_values(BindingValues::default()),
            )
            .await
            .unwrap()
            .ai
            .unwrap();
        assert!(ai.models().await.unwrap().models.is_empty());
        assert_eq!(ai.health().await.unwrap().detail, "0 model(s) installed");
        let missing = ai
            .run(AiRunParams {
                model: "tiny".into(),
                input: speech(&[0; 320], None),
            })
            .await
            .unwrap_err();
        assert_eq!(missing.code, PluginErrorCode::NotFound);
    }
}

/// A transducer over the tiny graphs with the description changed.
fn changed_transducer(
    pieces: usize,
    change: impl FnOnce(&mut TdtEncoderSpec, &mut TdtDecoderSpec),
) -> Result<Transducer, EngineError> {
    let manifest = manifest("tiny", true);
    let SpeechArchitecture::Tdt { encoder, decoder } = &manifest.architecture else {
        panic!("the tiny model is a transducer");
    };
    let (mut encoder, mut decoder) = (encoder.clone(), decoder.clone());
    change(&mut encoder, &mut decoder);
    Transducer::load(
        ENCODER.to_vec(),
        DECODER.to_vec(),
        &encoder,
        &decoder,
        pieces,
        1,
    )
}

#[test]
fn a_file_that_is_not_a_graph_and_a_missing_name_are_refused_at_load() {
    let manifest = manifest("tiny", true);
    let SpeechArchitecture::Tdt { encoder, decoder } = &manifest.architecture else {
        panic!("the tiny model is a transducer");
    };
    let refused = Transducer::load(
        b"not a graph".to_vec(),
        DECODER.to_vec(),
        encoder,
        decoder,
        PIECES,
        1,
    )
    .unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::Graph {
                graph: "encoder",
                ..
            }
        ),
        "{refused:?}"
    );

    // An input is not an output, and a name nothing carries is missing.
    for name in ["audio_signal", "nothing"] {
        let refused =
            changed_transducer(PIECES, |encoder, _| encoder.output = name.into()).unwrap_err();
        assert!(
            matches!(
                &refused,
                EngineError::MissingName { graph: "encoder", kind: "output", name: missing }
                    if missing == name
            ),
            "{refused:?}"
        );
    }
    let refused = changed_transducer(PIECES, |_, decoder| decoder.token_input = "outputs".into())
        .unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::MissingName {
                graph: "decoder",
                kind: "input",
                ..
            }
        ),
        "{refused:?}"
    );

    let shown = format!("{:?}", transducer());
    assert!(shown.starts_with("Transducer"), "{shown}");
    assert!(shown.contains("pieces"), "{shown}");
}

#[test]
fn an_encoder_that_does_not_give_the_listed_frames_is_refused() {
    let features = exact_features(4, 1);

    // A width the output is not whole frames of.
    let wide = changed_transducer(PIECES, |encoder, _| encoder.width += 1).unwrap();
    let refused = wide.encode(&features).unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::OutputShape {
                graph: "encoder",
                ..
            }
        ),
        "{refused:?}"
    );

    // An output that is a count, not frames.
    let counts = changed_transducer(PIECES, |encoder, _| {
        encoder.output = "encoded_lengths".into()
    })
    .unwrap();
    let refused = counts.encode(&features).unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::Run {
                graph: "encoder",
                ..
            }
        ),
        "{refused:?}"
    );

    // Features of another height than the graph takes.
    let tall = Features {
        mel_bins: MEL_BINS + 1,
        frames: 4,
        values: vec![0.25; (MEL_BINS + 1) * 4],
    };
    let refused = transducer().encode(&tall).unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::Run {
                graph: "encoder",
                ..
            }
        ),
        "{refused:?}"
    );
}

#[test]
fn a_decoder_that_does_not_give_the_listed_shapes_is_refused() {
    let encoded = transducer().encode(&exact_features(4, 1)).unwrap();

    // One logit more than the vocabulary the description lists.
    let refused = changed_transducer(PIECES - 1, |_, _| {})
        .unwrap()
        .decode(&encoded)
        .unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::OutputShape {
                graph: "decoder",
                ..
            }
        ),
        "{refused:?}"
    );

    // A state output that is a count, not a state.
    let refused = changed_transducer(PIECES, |_, decoder| {
        decoder.state_outputs[0] = "prednet_lengths".into()
    })
    .unwrap()
    .decode(&encoded)
    .unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::Run {
                graph: "decoder",
                ..
            }
        ),
        "{refused:?}"
    );

    // An output that is a count, not logits.
    let refused = changed_transducer(PIECES, |_, decoder| {
        decoder.output = "prednet_lengths".into()
    })
    .unwrap()
    .decode(&encoded)
    .unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::Run {
                graph: "decoder",
                ..
            }
        ),
        "{refused:?}"
    );

    // A state of another width than the graph takes.
    let refused = changed_transducer(PIECES, |_, decoder| decoder.state_width += 1)
        .unwrap()
        .decode(&encoded)
        .unwrap_err();
    assert!(
        matches!(
            refused,
            EngineError::Run {
                graph: "decoder",
                ..
            }
        ),
        "{refused:?}"
    );
}

/// Writes the tiny model with its description changed.
fn write_changed_model(models_dir: &Path, change: impl FnOnce(&mut SpeechManifest)) {
    let dir = write_model(models_dir, "tiny", true);
    let mut changed = manifest("tiny", true);
    change(&mut changed);
    std::fs::write(dir.join(MANIFEST_FILE), changed.to_json().unwrap()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_description_the_graphs_do_not_fit_fails_the_run_not_the_listing() {
    let samples = audio(1, 2);
    let params = || AiRunParams {
        model: "tiny".into(),
        input: speech(&samples, None),
    };

    // A name the graph lacks: the model cannot be loaded.
    let models = tempfile::tempdir().unwrap();
    write_changed_model(models.path(), |manifest| {
        let SpeechArchitecture::Tdt { encoder, .. } = &mut manifest.architecture else {
            panic!("the tiny model is a transducer");
        };
        encoder.output = "nothing".into();
    });
    let ai = entrypoint(models.path()).await;
    only_model(ai.as_ref()).await;
    let refused = ai.run(params()).await.unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::Unavailable);
    assert!(refused.message.contains("nothing"), "{}", refused.message);

    // A vocabulary the decoder's logits do not match: the run fails.
    let models = tempfile::tempdir().unwrap();
    write_changed_model(models.path(), |manifest| {
        manifest.vocabulary.push("extra".into());
    });
    let ai = entrypoint(models.path()).await;
    only_model(ai.as_ref()).await;
    let refused = ai.run(params()).await.unwrap_err();
    assert_eq!(refused.code, PluginErrorCode::Internal);
}

#[tokio::test(flavor = "multi_thread")]
async fn models_past_the_limit_are_not_listed_and_health_says_so() {
    let models = tempfile::tempdir().unwrap();
    let limit = usize::try_from(MAX_AI_MODELS).unwrap();
    for index in 0..=limit {
        write_model(models.path(), &format!("tiny-{index:03}"), true);
    }
    let ai = entrypoint(models.path()).await;
    let list = ai.models().await.unwrap();
    check_models(&list).expect("the host accepts the listing");
    assert_eq!(list.models.len(), limit);
    let health = ai.health().await.unwrap();
    assert!(
        health
            .detail
            .contains(&format!("tiny-{limit:03}: over the model limit")),
        "{}",
        health.detail
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_plugin_the_host_starts_answers_from_its_data_directory() {
    // Wherever this test's home is, describing and listing must work.
    let root = TranscriberRoot::from_environment();
    assert_eq!(root.describe().await.unwrap().id, "transcriber");
    let ai = root
        .open(
            Invocation::default(),
            Bindings::from_values(BindingValues::default()),
        )
        .await
        .unwrap()
        .ai
        .expect("ai entrypoint");
    check_models(&ai.models().await.unwrap()).expect("the host accepts the listing");
}
