//! A model directory: what is in it, and the model loaded from it.
//!
//! [`inspect`] is cheap: it reads `model.json` and looks at file sizes, so
//! the plugin can list its models without loading one. [`load`] reads the
//! graph and the tokenizer, checks them against the SHA-256 the description
//! lists and builds both. The token rows stay on disk and are checked as
//! they are read ([`RowFile`]).

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use bookclerk_model_pack::{
    revision, LanguageTag, PackError, PackFile, PackManifest, RowPlace, MANIFEST_FILE,
    MAX_MANIFEST_BYTES,
};
use bookclerk_plugin_sdk::{AiModel, AiTask};

use crate::engine::{EngineError, Graph};
use crate::rows::RowFile;
use crate::text::{Role, TextEncoder, TextError};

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
    /// A file every text needs is missing or has another length.
    #[error("`{0}` is missing or incomplete")]
    Incomplete(String),
    /// The rows of a pack changed on disk.
    #[error("`{0}` is damaged")]
    Damaged(String),
    /// The tokenizer could not be set up.
    #[error(transparent)]
    Text(#[from] TextError),
    /// The graph could not be loaded or run.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// The base rows lack a token every text needs.
    #[error("the base rows have no row for token {0}")]
    BaseRow(u32),
    /// The graph gave a number that is not finite.
    #[error("the model gave a number that is not finite")]
    NotFinite,
}

/// What [`inspect`] found in a model directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The model directory.
    dir: PathBuf,
    /// The bytes of `model.json`, kept for the revision.
    manifest_bytes: Vec<u8>,
    /// The checked description.
    manifest: PackManifest,
    /// Tags of the language packs present, ascending.
    languages: Vec<LanguageTag>,
    /// Revision of the model with exactly these language packs.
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

/// Looks at a model directory without loading the model.
///
/// # Arguments
///
/// * `dir` - `models/<model id>` in the plugin's data directory.
///
/// # Returns
///
/// The description and the language packs present on disk.
///
/// # Errors
///
/// When `model.json` is missing or invalid, the directory is named
/// differently from the model, or the graph, the tokenizer or the base rows
/// are missing or have another length than listed.
pub fn inspect(dir: &Path) -> Result<Listing, ModelError> {
    let limit = u64::try_from(MAX_MANIFEST_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let manifest_bytes = read_capped(dir, MANIFEST_FILE, limit)?;
    let manifest = PackManifest::parse(&manifest_bytes)?;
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
    for file in [
        &manifest.graph.model,
        &manifest.tokenizer.model,
        &manifest.base_rows.pack,
    ] {
        if !is_present(dir, file) {
            return Err(ModelError::Incomplete(file.file.as_str().to_owned()));
        }
    }
    let languages: Vec<LanguageTag> = manifest
        .languages
        .iter()
        .filter(|(_, rows)| is_present(dir, &rows.pack))
        .map(|(tag, _)| tag.clone())
        .collect();
    let revision = revision(&manifest_bytes, &languages);
    Ok(Listing {
        dir: dir.to_path_buf(),
        manifest_bytes,
        manifest,
        languages,
        revision,
    })
}

impl Listing {
    /// Revision of the model with the language packs present.
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// The model as the plugin lists it to the host.
    #[must_use]
    pub fn info(&self) -> AiModel {
        AiModel {
            model_id: self.manifest.model_id.clone(),
            task: AiTask::TextEmbeddings,
            revision: self.revision.clone(),
            dimensions: Some(self.manifest.dimensions),
            max_tokens: Some(self.manifest.max_tokens),
            languages: self
                .languages
                .iter()
                .map(|tag| tag.as_str().to_owned())
                .collect(),
            max_audio_ms: None,
            word_times: false,
        }
    }
}

/// One text's vector and whether a pack was missing for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Embedding {
    /// The vector, scaled to length one.
    pub vector: Vec<f32>,
    /// True when a token of the text had no row in the loaded packs and
    /// was spelled with smaller pieces.
    pub fallback: bool,
}

/// A model ready to run: the tokenizer and the graph in memory, the token
/// rows read from disk as texts need them.
#[derive(Debug)]
pub struct LoadedModel {
    /// Revision of the listing it was loaded from.
    revision: String,
    /// Numbers per vector.
    dimensions: u32,
    /// The tokenizer.
    encoder: TextEncoder,
    /// The base rows, then one pack per loaded language.
    packs: Vec<RowFile>,
    /// Bytes of one token's row; never zero.
    row_bytes: usize,
    /// The graph.
    graph: Graph,
}

/// Loads the model a listing describes.
///
/// # Arguments
///
/// * `listing` - What [`inspect`] found.
///
/// # Errors
///
/// When a file changed since the listing or fails its SHA-256 (of a row
/// pack, its head's), the tokenizer or the graph cannot be set up, or the
/// base rows lack a token every text needs.
pub fn load(listing: &Listing) -> Result<LoadedModel, ModelError> {
    let manifest = &listing.manifest;
    let dir = listing.dir.as_path();
    // The description must still be the one listed: every other check
    // hangs on the digests in it.
    if read_capped(
        dir,
        MANIFEST_FILE,
        u64::try_from(MAX_MANIFEST_BYTES)
            .unwrap_or(u64::MAX)
            .saturating_add(1),
    )? != listing.manifest_bytes
    {
        return Err(ModelError::Incomplete(MANIFEST_FILE.to_owned()));
    }
    let row_bytes = manifest.row_bytes();
    let mut packs = vec![RowFile::open(dir, &manifest.base_rows, row_bytes)?];
    for tag in &listing.languages {
        if let Some(file) = manifest.languages.get(tag) {
            packs.push(RowFile::open(dir, file, row_bytes)?);
        }
    }
    let encoder = TextEncoder::new(
        read_listed(dir, &manifest.tokenizer.model)?,
        &manifest.tokenizer,
        manifest.max_tokens,
    )?;
    if let Some(missing) = encoder
        .required_ids()
        .find(|id| packs.first().is_none_or(|base| base.locate(*id).is_none()))
    {
        return Err(ModelError::BaseRow(missing));
    }
    let graph = Graph::load(
        read_listed(dir, &manifest.graph.model)?,
        &manifest.graph,
        &manifest.tables,
        manifest.dimensions,
    )?;
    Ok(LoadedModel {
        revision: listing.revision.clone(),
        dimensions: manifest.dimensions,
        encoder,
        packs,
        row_bytes,
        graph,
    })
}

impl LoadedModel {
    /// Revision of the listing the model was loaded from.
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Numbers per vector.
    #[must_use]
    pub fn dimensions(&self) -> u32 {
        self.dimensions
    }

    /// The first pack that holds token `id`, as its position in
    /// [`Self::packs`], and where its row is.
    fn locate(&self, id: u32) -> Option<(usize, RowPlace)> {
        self.packs
            .iter()
            .enumerate()
            .find_map(|(pack, rows)| Some((pack, rows.locate(id)?)))
    }

    /// Reads the rows of `ids`, one after another.
    fn read_rows(&self, ids: &[u32]) -> Result<Vec<u8>, ModelError> {
        // At most the model's token limit times its row length.
        let mut rows = vec![0u8; ids.len().saturating_mul(self.row_bytes)];
        let mut wanted = ids
            .iter()
            .zip(rows.chunks_exact_mut(self.row_bytes))
            .map(|(id, row)| {
                let (pack, place) = self.locate(*id).ok_or(ModelError::BaseRow(*id))?;
                Ok((pack, place, row))
            })
            .collect::<Result<Vec<_>, ModelError>>()?;
        // In file order, so a block that holds several rows is read once.
        wanted.sort_unstable_by_key(|(pack, place, _)| (*pack, place.block));
        let mut block = Vec::new();
        let mut read = None;
        for (pack, place, row) in wanted {
            if read != Some((pack, place.block)) {
                self.packs[pack].read_block(&place, &mut block)?;
                read = Some((pack, place.block));
            }
            row.copy_from_slice(&block[place.row_start..place.row_start + self.row_bytes]);
        }
        Ok(rows)
    }

    /// The ids the graph runs on for a text, and whether a row was missing.
    fn resolve(&self, text: &str, role: Role) -> (Vec<u32>, bool) {
        let encoder = &self.encoder;
        let body = encoder.body_ids(text, role);
        let mut fallback = false;
        let mut resolved = Vec::with_capacity(body.len());
        for id in body {
            if self.locate(id).is_some() {
                resolved.push(id);
                continue;
            }
            fallback = true;
            for spelled in encoder.spell(id) {
                resolved.push(if self.locate(spelled).is_some() {
                    spelled
                } else {
                    encoder.unknown_id()
                });
            }
        }
        // Spelling makes a text longer; the frame cuts it at the limit again.
        (encoder.frame(resolved), fallback)
    }

    /// Embeds one text.
    ///
    /// # Arguments
    ///
    /// * `text` - The text.
    /// * `role` - Document or query.
    ///
    /// # Errors
    ///
    /// When the graph fails, a row cannot be read or was changed, or
    /// the output is not finite.
    pub fn embed(&self, text: &str, role: Role) -> Result<Embedding, ModelError> {
        let (ids, fallback) = self.resolve(text, role);
        let rows = self.read_rows(&ids)?;
        let rows: Vec<&[u8]> = rows.chunks_exact(self.row_bytes).collect();
        let mut vector = self.graph.run(&rows)?;
        if vector.iter().any(|number| !number.is_finite()) {
            return Err(ModelError::NotFinite);
        }
        let norm = vector
            .iter()
            .map(|number| f64::from(*number).powi(2))
            .sum::<f64>()
            .sqrt();
        if norm > 0.0 {
            for number in &mut vector {
                // Narrowing back to the vector's own precision.
                #[allow(clippy::cast_possible_truncation)]
                let scaled = (f64::from(*number) / norm) as f32;
                *number = scaled;
            }
        }
        Ok(Embedding { vector, fallback })
    }
}
