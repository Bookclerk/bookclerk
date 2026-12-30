//! One model held in memory, except for its token rows.

use std::collections::BTreeMap;

use bookclerk_model_pack::{revision, PackError, PackManifest, RowIndex, RowPlace};
use bookclerk_text_model::engine::{EngineError, Graph};
use bookclerk_text_model::text::{Role, TextEncoder, TextError};
use bookclerk_text_model::unit;
use serde::Serialize;

/// Why a model could not be loaded or a text not turned into a vector.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WordsError {
    /// A file is not what the layout or the model description says.
    #[error(transparent)]
    Pack(#[from] PackError),
    /// The tokenizer could not be set up.
    #[error(transparent)]
    Text(#[from] TextError),
    /// The graph could not be loaded or run.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// A part was handed over before one it depends on, or never.
    #[error("the model's {0} is not loaded")]
    NotLoaded(&'static str),
    /// The base rows lack a token every text needs.
    #[error("the base rows have no row for token {0}")]
    BaseRow(u32),
    /// The blocks given are not the ones the text needs.
    #[error("the row blocks given are not the ones the text needs")]
    Blocks,
    /// The input is not text, or not laid out as the call expects.
    #[error("the input is malformed")]
    Input,
    /// The graph gave a number that is not finite.
    #[error("the model gave a number that is not finite")]
    NotFinite,
}

/// The files of a model the caller has to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Files {
    /// The model's id, such as `bookclerk-a8m-1`.
    pub model: String,
    /// The model's revision without language packs, as the `embedder`
    /// plugin reports it.
    pub revision: String,
    /// Numbers per vector.
    pub dimensions: u32,
    /// Name of the tokenizer file.
    pub tokenizer: String,
    /// Name of the graph file.
    pub graph: String,
    /// Name of the base rows file.
    pub rows: String,
}

/// A stretch of the base rows file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Block {
    /// Where it starts in the file, in bytes.
    pub offset: u64,
    /// Its length in bytes.
    pub bytes: usize,
}

/// A model whose files are still coming in.
#[derive(Debug)]
pub struct Loading {
    /// The checked description.
    manifest: PackManifest,
    /// The model's revision.
    revision: String,
    /// The tokenizer, once given.
    encoder: Option<TextEncoder>,
    /// The graph, once given.
    graph: Option<Graph>,
    /// The index of the base rows, once given.
    rows: Option<RowIndex>,
}

impl Loading {
    /// Starts with the model description.
    ///
    /// # Arguments
    ///
    /// * `manifest` - The bytes of `model.json`. The caller has checked
    ///   their digest; every other file is checked against them.
    ///
    /// # Errors
    ///
    /// When it is not a model description.
    pub fn new(manifest: &[u8]) -> Result<Self, WordsError> {
        Ok(Self {
            revision: revision(manifest, &[]),
            manifest: PackManifest::parse(manifest)?,
            encoder: None,
            graph: None,
            rows: None,
        })
    }

    /// The files to read next.
    #[must_use]
    pub fn files(&self) -> Files {
        let manifest = &self.manifest;
        Files {
            model: manifest.model_id.clone(),
            revision: self.revision.clone(),
            dimensions: manifest.dimensions,
            tokenizer: manifest.tokenizer.model.file.as_str().to_owned(),
            graph: manifest.graph.model.file.as_str().to_owned(),
            rows: manifest.base_rows.pack.file.as_str().to_owned(),
        }
    }

    /// Length of the base rows' head.
    ///
    /// # Arguments
    ///
    /// * `start` - The first [`bookclerk_model_pack::ROWS_HEADER_BYTES`] of the file.
    ///
    /// # Errors
    ///
    /// When they are not the start of a row pack of this model.
    pub fn head_bytes(&self, start: &[u8]) -> Result<usize, WordsError> {
        Ok(RowIndex::head_bytes(
            start,
            self.manifest.base_rows.pack.bytes,
            self.manifest.row_bytes(),
        )?)
    }

    /// Takes the tokenizer file.
    ///
    /// # Errors
    ///
    /// When it is not the file listed or cannot be set up.
    pub fn tokenizer(&mut self, bytes: Vec<u8>) -> Result<(), WordsError> {
        let spec = &self.manifest.tokenizer;
        spec.model.verify(&bytes)?;
        self.encoder = Some(TextEncoder::new(bytes, spec, self.manifest.max_tokens)?);
        Ok(())
    }

    /// Takes the graph file.
    ///
    /// # Errors
    ///
    /// When it is not the file listed or the runtime refuses it.
    pub fn graph(&mut self, bytes: Vec<u8>) -> Result<(), WordsError> {
        let manifest = &self.manifest;
        manifest.graph.model.verify(&bytes)?;
        self.graph = Some(Graph::load(
            bytes,
            &manifest.graph,
            &manifest.tables,
            manifest.dimensions,
        )?);
        Ok(())
    }

    /// Takes the head of the base rows.
    ///
    /// # Errors
    ///
    /// When it is not the head listed.
    pub fn rows(&mut self, head: &[u8]) -> Result<(), WordsError> {
        let row_bytes = self.manifest.row_bytes();
        self.rows = Some(self.manifest.base_rows.index(head, row_bytes)?);
        Ok(())
    }

    /// The model, once every part is in.
    ///
    /// # Errors
    ///
    /// When a part is missing, or the base rows lack a token every text
    /// needs.
    pub fn finish(self) -> Result<SearchModel, WordsError> {
        let encoder = self.encoder.ok_or(WordsError::NotLoaded("tokenizer"))?;
        let graph = self.graph.ok_or(WordsError::NotLoaded("graph"))?;
        let rows = self.rows.ok_or(WordsError::NotLoaded("row index"))?;
        if let Some(missing) = encoder.required_ids().find(|id| rows.locate(*id).is_none()) {
            return Err(WordsError::BaseRow(missing));
        }
        Ok(SearchModel {
            encoder,
            graph,
            rows,
        })
    }
}

/// A model ready to run on search words and on texts to be found.
#[derive(Debug)]
pub struct SearchModel {
    /// The tokenizer.
    encoder: TextEncoder,
    /// The graph.
    graph: Graph,
    /// Where each token's row is.
    rows: RowIndex,
}

impl SearchModel {
    /// Where the rows of a text's tokens are, in token order. The model's
    /// language packs are not used: published packs have none.
    fn places(&self, text: &str, role: Role) -> Result<Vec<RowPlace>, WordsError> {
        let (ids, _) = self
            .encoder
            .resolve(text, role, |id| self.rows.locate(id).is_some());
        ids.into_iter()
            .map(|id| self.rows.locate(id).ok_or(WordsError::BaseRow(id)))
            .collect()
    }

    /// The blocks a text needs, each once, in file order.
    ///
    /// # Arguments
    ///
    /// * `text` - The search words, or a text to be found.
    /// * `role` - Which of the two it is.
    ///
    /// # Errors
    ///
    /// Not for a model [`Loading::finish`] accepted.
    pub fn plan(&self, text: &str, role: Role) -> Result<Vec<Block>, WordsError> {
        Ok(blocks(&self.places(text, role)?).into_values().collect())
    }

    /// The vector of a text.
    ///
    /// # Arguments
    ///
    /// * `text`, `role` - As [`Self::plan`] got them.
    /// * `bytes` - The planned blocks' bytes, one after another.
    ///
    /// # Returns
    ///
    /// The vector, scaled to length one.
    ///
    /// # Errors
    ///
    /// When the bytes are not those blocks or the graph fails.
    pub fn vector(&self, text: &str, role: Role, bytes: &[u8]) -> Result<Vec<f32>, WordsError> {
        let places = self.places(text, role)?;
        let mut rest = bytes;
        let mut found = BTreeMap::new();
        for (block, Block { bytes: length, .. }) in blocks(&places) {
            let (one, after) = rest.split_at_checked(length).ok_or(WordsError::Blocks)?;
            self.rows.check_block(block, one)?;
            found.insert(block, one);
            rest = after;
        }
        if !rest.is_empty() {
            return Err(WordsError::Blocks);
        }
        let row_bytes = self.rows.row_bytes();
        let rows = places
            .iter()
            .map(|place| {
                found
                    .get(&place.block)?
                    .get(place.row_start..place.row_start.checked_add(row_bytes)?)
            })
            .collect::<Option<Vec<&[u8]>>>()
            .ok_or(WordsError::Blocks)?;
        unit(self.graph.run(&rows)?).ok_or(WordsError::NotFinite)
    }
}

/// The distinct blocks some rows are in, by block number.
fn blocks(places: &[RowPlace]) -> BTreeMap<usize, Block> {
    places
        .iter()
        .map(|place| {
            let block = Block {
                offset: place.offset,
                bytes: place.bytes,
            };
            (place.block, block)
        })
        .collect()
}
