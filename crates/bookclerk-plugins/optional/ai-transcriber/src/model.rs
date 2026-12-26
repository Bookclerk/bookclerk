//! A speech model directory: what is in it, and the model loaded from it.
//!
//! [`inspect`] is cheap: it reads `model.json` and looks at file sizes, so
//! the plugin can list its models without loading one. [`load`] reads the
//! graphs, checks them against the SHA-256 the description lists and
//! prepares them to run.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use bookclerk_model_pack::{
    revision, PackError, PackFile, SpeechArchitecture, SpeechManifest, MANIFEST_FILE,
    MAX_MANIFEST_BYTES,
};
use bookclerk_plugin_sdk::ai::speech_audio_ms;
use bookclerk_plugin_sdk::{AiModel, AiTask};

use crate::features::{FeatureExtractor, SAMPLE_RATE_HZ};
use crate::tdt::{EngineError, Transducer};
use crate::words::{assemble, Transcript, WordsError};

/// Why a model directory could not be listed, loaded or run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    /// A file could not be read.
    #[error("cannot read `{file}`: {reason}")]
    Io {
        /// File name inside the model directory.
        file: String,
        /// The operating system's reason.
        reason: String,
    },
    /// A file is not what the layout or the model description says.
    #[error(transparent)]
    Pack(#[from] PackError),
    /// The directory's name is not the model id its description gives.
    #[error("the directory is named `{directory}` but describes model `{model}`")]
    Name {
        /// The directory's name.
        directory: String,
        /// `model_id` of its `model.json`.
        model: String,
    },
    /// A file the model needs is missing or has another length.
    #[error("`{0}` is missing or incomplete")]
    Incomplete(String),
    /// A graph could not be loaded or run.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// The model gave more text than a reply holds.
    #[error(transparent)]
    Words(#[from] WordsError),
}

/// What [`inspect`] found in a model directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The model directory.
    dir: PathBuf,
    /// The bytes of `model.json`, kept for the revision.
    manifest_bytes: Vec<u8>,
    /// The checked description.
    manifest: SpeechManifest,
    /// Revision of the model: a digest of its description.
    revision: String,
}

/// Whether `file` is present in `dir` as a regular file of the listed length.
fn is_present(dir: &Path, file: &PackFile) -> bool {
    fs::metadata(dir.join(file.file.as_str()))
        .is_ok_and(|meta| meta.is_file() && meta.len() == file.bytes)
}

/// Reads at most `limit` bytes of `dir/name`.
fn read_capped(dir: &Path, name: &str, limit: u64) -> Result<Vec<u8>, ModelError> {
    let io = |err: std::io::Error| ModelError::Io {
        file: name.to_owned(),
        reason: err.to_string(),
    };
    let mut bytes = Vec::new();
    fs::File::open(dir.join(name))
        .map_err(io)?
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    Ok(bytes)
}

/// Reads a listed file whole and checks it against the description.
fn read_listed(dir: &Path, file: &PackFile) -> Result<Vec<u8>, ModelError> {
    // One byte past the listed length shows a longer file without reading it all.
    let bytes = read_capped(dir, file.file.as_str(), file.bytes.saturating_add(1))?;
    file.verify(&bytes)?;
    Ok(bytes)
}

/// Reads the description of a model directory, at most one byte past the
/// largest a description may be.
fn read_description(dir: &Path) -> Result<Vec<u8>, ModelError> {
    let limit = u64::try_from(MAX_MANIFEST_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    read_capped(dir, MANIFEST_FILE, limit)
}

/// Looks at a model directory without loading the model.
///
/// # Arguments
///
/// * `dir` - `models/<model id>` in the plugin's data directory.
///
/// # Returns
///
/// The checked description and the model's revision.
///
/// # Errors
///
/// When `model.json` is missing or invalid, the directory is named
/// differently from the model, or a graph is missing or has another length
/// than listed.
pub fn inspect(dir: &Path) -> Result<Listing, ModelError> {
    let manifest_bytes = read_description(dir)?;
    let manifest = SpeechManifest::parse(&manifest_bytes)?;
    let directory = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if directory != manifest.model_id {
        return Err(ModelError::Name {
            directory,
            model: manifest.model_id,
        });
    }
    if let Some(missing) = manifest.files().find(|file| !is_present(dir, file)) {
        return Err(ModelError::Incomplete(missing.file.as_str().to_owned()));
    }
    let revision = revision(&manifest_bytes, &[]);
    Ok(Listing {
        dir: dir.to_path_buf(),
        manifest_bytes,
        manifest,
        revision,
    })
}

impl Listing {
    /// Revision of the model.
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// The model as the `ai` entrypoint lists it.
    #[must_use]
    pub fn info(&self) -> AiModel {
        AiModel {
            model_id: self.manifest.model_id.clone(),
            task: AiTask::SpeechToText,
            revision: self.revision.clone(),
            dimensions: None,
            max_tokens: None,
            languages: self
                .manifest
                .languages
                .iter()
                .map(|tag| tag.as_str().to_owned())
                .collect(),
            max_audio_ms: Some(self.manifest.max_audio_ms),
            word_times: self.manifest.word_times,
        }
    }
}

/// A model in memory, ready to transcribe.
#[derive(Debug)]
pub struct LoadedModel {
    /// Revision of the files it was loaded from.
    revision: String,
    /// The checked description.
    manifest: SpeechManifest,
    /// Samples to features.
    features: FeatureExtractor,
    /// The graphs.
    transducer: Transducer,
    /// Milliseconds one encoder frame stands for.
    ms_per_frame: u32,
}

/// Loads a listed model.
///
/// # Arguments
///
/// * `listing` - What [`inspect`] found.
/// * `threads` - Threads a run may use, at least one.
///
/// # Errors
///
/// When the description changed since it was listed, a graph is not the
/// file the description lists, or the runtime refuses a graph.
pub fn load(listing: &Listing, threads: usize) -> Result<LoadedModel, ModelError> {
    let manifest = &listing.manifest;
    let dir = listing.dir.as_path();
    // The description must still be the one listed: every other check
    // hangs on the digests in it.
    if read_description(dir)? != listing.manifest_bytes {
        return Err(ModelError::Incomplete(MANIFEST_FILE.to_owned()));
    }
    let (transducer, stride) = match &manifest.architecture {
        SpeechArchitecture::Tdt { encoder, decoder } => (
            Transducer::load(
                read_listed(dir, &encoder.model)?,
                read_listed(dir, &decoder.model)?,
                encoder,
                decoder,
                manifest.vocabulary.len(),
                threads,
            )?,
            encoder.stride,
        ),
    };
    // Samples per encoder frame, as milliseconds. Both factors are small
    // (checked by the description's reader), so the product fits.
    let samples = u64::from(stride).saturating_mul(u64::from(manifest.features.hop_samples));
    let ms = samples.saturating_mul(1000) / u64::from(SAMPLE_RATE_HZ);
    Ok(LoadedModel {
        revision: listing.revision.clone(),
        features: FeatureExtractor::new(&manifest.features),
        transducer,
        ms_per_frame: u32::try_from(ms).unwrap_or(u32::MAX),
        manifest: manifest.clone(),
    })
}

impl LoadedModel {
    /// Revision of the files the model was loaded from.
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Whether the model transcribes a language, by the tag's first part
    /// (`en` for `en-GB`), whatever its case.
    #[must_use]
    pub fn speaks(&self, tag: &str) -> bool {
        let primary = tag.split('-').next().unwrap_or(tag).to_ascii_lowercase();
        self.manifest
            .languages
            .iter()
            .any(|listed| listed.as_str().split('-').next() == Some(primary.as_str()))
    }

    /// Transcribes one piece of audio.
    ///
    /// # Arguments
    ///
    /// * `samples` - One channel of 16-bit audio at 16 kHz, no longer than
    ///   the model listed.
    ///
    /// # Returns
    ///
    /// The transcript; empty for audio shorter than one feature frame or
    /// without speech.
    ///
    /// # Errors
    ///
    /// When a graph fails or the model gives more text than a reply holds.
    pub fn transcribe(&self, samples: &[i16]) -> Result<Transcript, ModelError> {
        let audio_ms = speech_audio_ms(samples.len().saturating_mul(2));
        let features = self.features.extract(samples);
        if features.frames == 0 {
            return Ok(Transcript {
                text: String::new(),
                words: Vec::new(),
                confidence: None,
            });
        }
        let encoded = self.transducer.encode(&features)?;
        let tokens = self.transducer.decode(&encoded)?;
        Ok(assemble(
            &tokens,
            &self.manifest.vocabulary,
            self.ms_per_frame,
            audio_ms,
            self.manifest.word_times,
        )?)
    }
}
