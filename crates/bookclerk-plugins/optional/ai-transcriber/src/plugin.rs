//! The plugin's `ai` entrypoint over the model directories on disk.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use bookclerk_plugin_sdk::ai::{is_ai_model_id, speech_samples};
use bookclerk_plugin_sdk::{
    manifest_capabilities, AiModelList, AiModels, AiOutput, AiRunOk, AiRunParams,
    AiSpeechToTextOutput, Bindings, Entrypoints, HealthOk, Invocation, PluginDescribe, PluginError,
    PluginWorker, ScalarLimits, FEATURE_SCALAR_LIMITS, MAX_AI_MODELS, PRODUCT_API_VERSION,
};

use crate::model::{inspect, load, Listing, LoadedModel, ModelError};
use crate::{ID, MODELS_DIR};

/// Result alias matching the ABI crate.
type Result<T> = std::result::Result<T, PluginError>;

/// Most threads one run uses. A book is transcribed in the background, so
/// the plugin leaves the rest of the machine to playback and downloads.
const MAX_THREADS: usize = 4;

/// Threads a run uses on this machine: half its processors, 1 to
/// [`MAX_THREADS`].
fn run_threads() -> usize {
    let processors = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    (processors / 2).clamp(1, MAX_THREADS)
}

/// What every invocation of the plugin shares: where its files are and
/// the models already in memory.
#[derive(Debug)]
struct Shared {
    /// `models/` in the plugin's data directory; `None` when the plugin
    /// was started without one.
    models_dir: Option<PathBuf>,
    /// Loaded models by model id. A model is loaded on its first run and
    /// loaded again when the files on disk give another revision.
    loaded: Mutex<BTreeMap<String, Arc<LoadedModel>>>,
}

/// Root capability of the `transcriber` guest.
#[derive(Debug, Clone)]
pub struct TranscriberRoot {
    /// State shared with every entrypoint this root opens.
    shared: Arc<Shared>,
}

impl TranscriberRoot {
    /// A plugin over the models in a directory.
    ///
    /// # Arguments
    ///
    /// * `models_dir` - Directory with one directory per model; `None` for a
    ///   plugin without any.
    #[must_use]
    pub fn new(models_dir: Option<PathBuf>) -> Self {
        Self {
            shared: Arc::new(Shared {
                models_dir,
                loaded: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// The plugin as the host starts it: models under `models/` in its
    /// data directory (its `HOME`).
    #[must_use]
    pub fn from_environment() -> Self {
        let models_dir = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| PathBuf::from(home).join(MODELS_DIR));
        Self::new(models_dir)
    }
}

/// The model directories found and what was wrong with the others.
#[derive(Debug, Default)]
struct Found {
    /// Usable models, ascending by model id.
    listings: Vec<Listing>,
    /// One line per directory that was skipped.
    problems: Vec<String>,
}

impl Shared {
    /// Looks at every model directory. Cheap: no model is loaded.
    fn found(&self) -> Found {
        let mut found = Found::default();
        let Some(models_dir) = &self.models_dir else {
            return found;
        };
        let Ok(entries) = std::fs::read_dir(models_dir) else {
            // No directory yet: no model has been installed.
            return found;
        };
        let mut names: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| is_ai_model_id(name))
            .collect();
        names.sort_unstable();
        let cap = usize::try_from(MAX_AI_MODELS).unwrap_or(usize::MAX);
        for name in names {
            match inspect(&models_dir.join(&name)) {
                Ok(listing) if found.listings.len() < cap => found.listings.push(listing),
                Ok(_) => found.problems.push(format!("{name}: over the model limit")),
                Err(err) => found.problems.push(format!("{name}: {err}")),
            }
        }
        found
    }

    /// The model in memory for a listing, loading it when it is not there
    /// or was loaded from other files.
    fn loaded(&self, model: &str, listing: &Listing) -> Result<Arc<LoadedModel>> {
        let mut loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = loaded.get(model) {
            if current.revision() == listing.revision() {
                return Ok(Arc::clone(current));
            }
        }
        // A speech model takes gigabytes: drop every other model first, so
        // two are never held at once.
        loaded.clear();
        let fresh = Arc::new(load(listing, run_threads()).map_err(unavailable)?);
        loaded.insert(model.to_owned(), Arc::clone(&fresh));
        Ok(fresh)
    }

    /// Runs one request; blocking.
    fn run(&self, params: &AiRunParams) -> Result<AiRunOk> {
        let input = &params.input.speech_to_text;
        if input.audio.is_empty() {
            return Err(PluginError::invalid_params(
                "this plugin's models take speech-to-text input",
            ));
        }
        let dir = self
            .models_dir
            .as_deref()
            .filter(|_| is_ai_model_id(&params.model))
            .map(|models_dir| models_dir.join(&params.model))
            .filter(|dir| dir.is_dir())
            .ok_or_else(|| PluginError::not_found(format!("no model `{}`", params.model)))?;
        let listing = inspect(&dir).map_err(unavailable)?;
        let model = self.loaded(&params.model, &listing)?;
        if let Some(language) = input.language.as_deref().filter(|tag| !model.speaks(tag)) {
            return Err(PluginError::invalid_params(format!(
                "model `{}` does not transcribe `{language}`",
                params.model
            )));
        }
        let heard = model
            .transcribe(
                &speech_samples(&input.audio),
                input.language.as_deref(),
                &input.hints,
            )
            .map_err(failed)?;
        let transcript = heard.transcript;
        Ok(AiRunOk {
            output: AiOutput {
                text_embeddings: Default::default(),
                speech_to_text: AiSpeechToTextOutput {
                    text: transcript.text,
                    words: transcript.words,
                    // A transducer writes the language it hears and does
                    // not say which one that was.
                    language: heard.language,
                    revision: model.revision().to_owned(),
                    confidence: transcript.confidence,
                },
            },
            model: None,
        })
    }
}

/// A model that cannot be loaded now: files missing, changed or refused.
fn unavailable(err: impl std::fmt::Display) -> PluginError {
    PluginError::unavailable(err.to_string())
}

/// A loaded model that failed on a piece of audio.
fn failed(err: ModelError) -> PluginError {
    match err {
        ModelError::Io { .. } | ModelError::Pack(_) | ModelError::Incomplete(_) => unavailable(err),
        ModelError::Name { .. } | ModelError::Engine(_) | ModelError::Words(_) => {
            PluginError::internal(err.to_string())
        }
    }
}

/// The `ai` entrypoint of one invocation.
#[derive(Debug)]
struct Transcriber {
    /// The plugin's shared state.
    shared: Arc<Shared>,
}

#[async_trait(?Send)]
impl AiModels for Transcriber {
    async fn health(&self) -> Result<HealthOk> {
        let found = self.shared.found();
        let mut detail = format!("{} model(s) installed", found.listings.len());
        for problem in &found.problems {
            detail.push_str("; ");
            detail.push_str(problem);
        }
        Ok(HealthOk { ok: true, detail })
    }

    async fn models(&self) -> Result<AiModelList> {
        Ok(AiModelList {
            models: self
                .shared
                .found()
                .listings
                .iter()
                .map(Listing::info)
                .collect(),
        })
    }

    async fn run(&self, params: AiRunParams) -> Result<AiRunOk> {
        let shared = Arc::clone(&self.shared);
        // Loading a model takes seconds and a run about a second per half
        // minute of audio; off the RPC thread, so health checks still
        // answer.
        tokio::task::spawn_blocking(move || shared.run(&params))
            .await
            .map_err(|err| PluginError::internal(format!("model run stopped: {err}")))?
    }
}

#[async_trait(?Send)]
impl PluginWorker for TranscriberRoot {
    async fn describe(&self) -> Result<PluginDescribe> {
        Ok(PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: ID.into(),
            display_name: Some("Transcripts".into()),
            rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
            scalar_limits: ScalarLimits::default().into(),
            capabilities: manifest_capabilities(include_str!("../plugin.toml"))?,
            ..PluginDescribe::default()
        })
    }

    async fn open(&self, _invocation: Invocation, _bindings: Bindings) -> Result<Entrypoints> {
        Ok(Entrypoints {
            ai: Some(Box::new(Transcriber {
                shared: Arc::clone(&self.shared),
            })),
            ..Entrypoints::default()
        })
    }
}
