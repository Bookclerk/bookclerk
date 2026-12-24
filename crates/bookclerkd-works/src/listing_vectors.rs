//! The vectors of store books the library may not have: kept in memory or
//! stored for the text a shelf candidate is embedded from, so a book that
//! is on a shelf finds the vector it was ranked with.
//!
//! Reading them ([`text_vectors`]) never asks a model; embedding what is
//! missing ([`embed_texts`]) waits only as long as it is told to.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use bookclerk_discover::{embed_text, EmbedFields, Recommendation};
use bookclerk_library::{LibraryStore, VectorSpace, VECTOR_KIND_TEXT};

use crate::api::AppState;
use crate::embedding::ModelEmbedder;

/// Below this much time the model is not asked at all.
pub(crate) const LEAST_BUDGET: Duration = Duration::from_millis(250);

/// The longest the model may take for one batch.
const MODEL_DEADLINE: Duration = bookclerk_integrations::AI_RUN_TIMEOUT;

/// Books embedded in one call to the model. Each batch is kept as it is
/// done, so a request that stops waiting still finds the first ones.
const EMBED_BATCH: usize = 4;

/// How long the model is left alone after it failed, in seconds. A failure
/// may come long after the page was answered, so without this a page that
/// asks again would start the same work, and be told to ask again, without
/// end.
const FAILED_PAUSE_SECS: i64 = 60;

/// Whether the model failed to embed store books within
/// [`FAILED_PAUSE_SECS`].
fn failed_lately(state: &AppState) -> bool {
    let failed = state
        .work_vectors
        .listings_failed_at
        .load(Ordering::Relaxed);
    failed > 0 && chrono::Utc::now().timestamp() - failed < FAILED_PAUSE_SECS
}

/// The text a store card's vector is made of: title, authors, series,
/// genres and synopsis.
pub(crate) fn card_text(card: &Recommendation) -> String {
    embed_text(&EmbedFields {
        title: &card.title,
        authors: card.authors.as_deref(),
        series: card.series.as_deref(),
        genres: card.genres.as_deref(),
        description: card.description.as_deref(),
    })
}

/// The vectors in `space` of those of `texts` that have one, kept in
/// memory or stored. No model is asked.
///
/// # Returns
///
/// The vectors by text. A failed read of the stored ones leaves those out
/// (logged).
pub(crate) async fn text_vectors(
    state: &AppState,
    library: &LibraryStore,
    space: &VectorSpace,
    texts: Vec<String>,
) -> HashMap<String, Arc<Vec<f32>>> {
    let mut vectors: HashMap<String, Arc<Vec<f32>>> = HashMap::with_capacity(texts.len());
    let mut missing: HashMap<String, String> = HashMap::new();
    if !texts.is_empty() {
        let kept = state.work_vectors.cached_hits(space, &texts).await;
        for (text, vector) in texts.into_iter().zip(kept) {
            match vector {
                Some(vector) => {
                    vectors.insert(text, vector);
                }
                None => {
                    missing.insert(bookclerk_discover::text_hash(&text), text);
                }
            }
        }
    }
    if !missing.is_empty() {
        let mut hashes: Vec<String> = missing.keys().cloned().collect();
        hashes.sort();
        match library.vectors(VECTOR_KIND_TEXT, space, &hashes).await {
            Ok(stored) => {
                let found: Vec<(String, Arc<Vec<f32>>)> = stored
                    .into_iter()
                    .filter_map(|(hash, bytes)| {
                        let text = missing.remove(&hash)?;
                        Some((text, Arc::new(bookclerk_discover::bytes_to_vector(&bytes))))
                    })
                    .collect();
                vectors.extend(found.iter().cloned());
                state.work_vectors.cache_hits(space, found).await;
            }
            Err(err) => {
                tracing::debug!(error = %err, "could not read stored vectors of store books");
            }
        }
    }
    vectors
}

/// Has this node's model embed `texts` for `space`, and keeps the vectors
/// in memory for [`text_vectors`].
///
/// The model works in a task of its own that holds one of the slots store
/// searches share ([`crate::work_vectors::SEARCH_WORK_SLOTS`]) until it has
/// answered, so a request that stops waiting leaves its work to the next
/// one. When every slot is taken, or the model failed within
/// [`FAILED_PAUSE_SECS`], the model is asked for nothing.
///
/// # Returns
///
/// Whether texts are still being embedded, or wait for a slot: asking
/// again shortly may know more. `false` when nothing more will come (all
/// were embedded, no model is here, or it failed lately).
pub(crate) async fn embed_texts(
    state: &Arc<AppState>,
    space: VectorSpace,
    texts: Vec<String>,
    budget: Duration,
) -> bool {
    if texts.is_empty() || budget < LEAST_BUDGET {
        return !texts.is_empty();
    }
    if failed_lately(state) {
        return false;
    }
    let router = Arc::clone(&state.deployment_runtime().ai);
    let Some(model) = ModelEmbedder::current(&router)
        .await
        .filter(|model| model.vector_space().same_as(&space))
    else {
        return false;
    };
    let Ok(slot) = Arc::clone(&state.work_vectors.search_work.0).try_acquire_owned() else {
        return true;
    };
    let state = Arc::clone(state);
    let work = bookclerk_config::task::spawn(async move {
        let _slot = slot;
        for batch in texts.chunks(EMBED_BATCH) {
            match model.embed_documents(batch, MODEL_DEADLINE).await {
                Ok(vectors) => {
                    let made = batch
                        .iter()
                        .cloned()
                        .zip(vectors.into_iter().map(Arc::new))
                        .collect();
                    state.work_vectors.cache_hits(&space, made).await;
                }
                Err(err) => {
                    tracing::debug!(error = %err, "the model did not embed store books");
                    state
                        .work_vectors
                        .listings_failed_at
                        .store(chrono::Utc::now().timestamp(), Ordering::Relaxed);
                    return;
                }
            }
        }
    });
    tokio::time::timeout(budget, work).await.is_err()
}
