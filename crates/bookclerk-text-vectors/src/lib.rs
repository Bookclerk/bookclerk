//! Turns batches of texts into a model's vectors, over HTTP.
//!
//! The global catalog (`tools/catalog`) runs this in a Container to embed new
//! podcast episodes and their transcripts. It is the code its search Worker
//! runs as Wasm (`bookclerk-search-words`), so both give the vectors a library
//! would compute, but as native code, which needs a fraction of the computing.
//!
//! There is one route besides `GET /health`: `POST /embed` with
//! `{"texts": ["…"]}` answers the vectors one after another as little-endian
//! 32-bit floats, and names the model in the headers [`MODEL_HEADER`] and
//! [`REVISION_HEADER`]. Only the Worker that starts the Container reaches it.
//! Texts are neither logged nor kept.

use std::path::Path;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bookclerk_search_words::model::{Block, Files, Loading, SearchModel, WordsError};
use bookclerk_text_model::text::Role;
use serde::Deserialize;
use tokio::sync::Semaphore;

/// Response header with the model's id.
pub const MODEL_HEADER: HeaderName = HeaderName::from_static("x-model");

/// Response header with the model's revision.
pub const REVISION_HEADER: HeaderName = HeaderName::from_static("x-revision");

/// Most texts in one request.
pub const MAX_TEXTS: usize = 64;

/// Largest request body in bytes: the most text one call of the catalog
/// sends, 64 texts of 6,000 characters, in any script and with JSON's escapes.
const MAX_BODY: usize = 4 * 1024 * 1024;

/// Bytes at the start of a row pack that tell how long its head is.
const ROWS_START: usize = 16;

/// Why a model could not be read from its folder or run.
#[derive(Debug, thiserror::Error)]
pub enum VectorsError {
    /// A file could not be read.
    #[error("{0} could not be read: {1}")]
    Read(String, std::io::Error),
    /// The model's files or a text were refused.
    #[error(transparent)]
    Model(#[from] WordsError),
}

/// A model held in memory, its token rows included.
pub struct TextModel {
    /// The model without its rows.
    model: SearchModel,
    /// The base rows file, whole.
    rows: Vec<u8>,
    /// What the model calls itself.
    files: Files,
}

impl std::fmt::Debug for TextModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextModel")
            .field("files", &self.files)
            .finish_non_exhaustive()
    }
}

impl TextModel {
    /// Reads a model from its folder. Every file is checked against the
    /// digests in `model.json`.
    ///
    /// # Arguments
    ///
    /// * `folder` - The folder, with the files under the names `model.json`
    ///   gives them.
    ///
    /// # Errors
    ///
    /// When a file is missing or is not what `model.json` says.
    pub fn read(folder: &Path) -> Result<Self, VectorsError> {
        let read = |name: &str| {
            std::fs::read(folder.join(name))
                .map_err(|error| VectorsError::Read(name.to_owned(), error))
        };
        let mut loading = Loading::new(&read("model.json")?)?;
        let files = loading.files();
        let rows = read(&files.rows)?;
        let start = rows.get(..ROWS_START).ok_or(WordsError::Input)?;
        let head = loading.head_bytes(start)?;
        loading.rows(rows.get(..head).ok_or(WordsError::Input)?)?;
        loading.tokenizer(read(&files.tokenizer)?)?;
        loading.graph(read(&files.graph)?)?;
        Ok(Self {
            model: loading.finish()?,
            rows,
            files,
        })
    }

    /// The vector of a text to be found, scaled to length one. Search words
    /// are read another way and go to the search Worker. Runs on one core.
    ///
    /// # Errors
    ///
    /// When the rows were changed or the graph fails.
    pub fn vector(&self, text: &str) -> Result<Vec<f32>, WordsError> {
        let mut bytes = Vec::new();
        for Block {
            offset,
            bytes: length,
        } in self.model.plan(text, Role::Document)?
        {
            let block = usize::try_from(offset)
                .ok()
                .and_then(|from| self.rows.get(from..from.checked_add(length)?))
                .ok_or(WordsError::Blocks)?;
            bytes.extend_from_slice(block);
        }
        self.model.vector(text, Role::Document, &bytes)
    }
}

/// What the routes share.
struct Service {
    /// The model.
    model: TextModel,
    /// One permit for each core: more requests at once would only slow each
    /// other down.
    cores: Semaphore,
}

/// The body of `POST /embed`.
#[derive(Debug, Deserialize)]
struct EmbedRequest {
    /// The texts, at most [`MAX_TEXTS`].
    texts: Vec<String>,
}

/// The routes over a model.
///
/// # Arguments
///
/// * `model` - The model.
/// * `cores` - Requests worked on at once; the others wait their turn.
pub fn routes(model: TextModel, cores: usize) -> Router {
    let service = Service {
        model,
        cores: Semaphore::new(cores),
    };
    Router::new()
        .route("/health", get(|| async { "ok\n" }))
        .route("/embed", post(embed))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(Arc::new(service))
}

/// Answers `POST /embed`. Too many texts are a 400; a model that fails is a
/// 500, whose reason goes to the log and never names a text.
async fn embed(
    State(service): State<Arc<Service>>,
    Json(EmbedRequest { texts }): Json<EmbedRequest>,
) -> Response {
    if texts.len() > MAX_TEXTS {
        return (StatusCode::BAD_REQUEST, "too many texts\n").into_response();
    }
    let Ok(_core) = service.cores.acquire().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let own = Arc::clone(&service);
    let made = tokio::task::spawn_blocking(move || {
        let mut bytes = Vec::new();
        for text in &texts {
            bytes.extend(
                own.model
                    .vector(text)?
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
        }
        Ok::<_, WordsError>(bytes)
    })
    .await;
    let failed = match made {
        Ok(Ok(bytes)) => {
            let files = &service.model.files;
            return (
                [
                    (header::CONTENT_TYPE, "application/octet-stream"),
                    (MODEL_HEADER, files.model.as_str()),
                    (REVISION_HEADER, files.revision.as_str()),
                ],
                bytes,
            )
                .into_response();
        }
        Ok(Err(error)) => error.to_string(),
        Err(error) => error.to_string(),
    };
    eprintln!("embed: {failed}");
    (StatusCode::INTERNAL_SERVER_ERROR, "the model failed\n").into_response()
}
