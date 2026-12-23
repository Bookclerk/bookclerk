//! The taste match: how well each book of a list goes with the caller's
//! taste, as one percent.
//!
//! The number is the fit shelves are ranked by
//! ([`bookclerk_discover::BookFit::aggregate`]) on the scale of
//! [`bookclerk_discover::match_percent`]. A book has one fit wherever it is
//! listed: a work with a vector in this node's index is measured by that
//! vector, without its own share when it is part of the taste
//! ([`KeptProfile::work_fit`]); any other book by the vector of the text a
//! shelf candidate is embedded from ([`listing_text`]). Lists never ask a
//! model: a book whose text was not embedded yet has no known match, and
//! the list carries none for it. `POST /api/discover/taste/matches` is what
//! a client asks for those; it, and a store search ordered or filtered by
//! the match, embed what is missing within a short time
//! ([`embed_unknown`]).
//!
//! No match is known without a stored taste of the space the library is
//! read in. The caller's scope is checked as the radar checks it, on every
//! read: a taste holding a work they may no longer see measures nothing.
//! See `docs/internals/discovery.md`, *The taste match*.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_discover::{
    embed_text, match_percent, CatalogSearchHit, DiscoverFeed, EmbedFields, RankedQueueEntry,
    Recommendation,
};
use bookclerk_library::{
    LibraryStore, MatchFloor, MatchPercent, MatchesRequest, RadarBook, RadarRequest,
    TitleRequestRecord, WorkScope, VECTOR_KIND_TEXT,
};
use serde::Serialize;

use crate::api::AppState;
use crate::embedding::ModelEmbedder;
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, read_failed};
use crate::taste_radar::KeptProfile;

/// The longest a request waits for the model to embed the books whose
/// match is not known yet. What it embeds later is kept for the next
/// request.
const EMBED_BUDGET: Duration = Duration::from_secs(3);

/// Below this much time the model is not asked at all.
const LEAST_BUDGET: Duration = Duration::from_millis(250);

/// The longest the model may take for one batch.
const MODEL_DEADLINE: Duration = bookclerk_integrations::AI_RUN_TIMEOUT;

/// Books embedded in one call to the model. Each batch is kept as it is
/// done, so a request that stops waiting still shows the first ones.
const EMBED_BATCH: usize = 4;

/// Fewest books with a known match a series or person is given an average
/// of: one book's match says nothing about the rest.
const LEAST_AVERAGED: usize = 2;

/// A book of a list, as its match is read.
#[derive(Debug, Clone)]
#[doc(hidden)]
pub struct MatchBook {
    /// The library's id of the work, when the data model places the book.
    pub work_id: Option<String>,
    /// The text a book without a vector of its own is measured by
    /// ([`listing_text`]).
    pub text: String,
}

/// The text a store title's fit is read from: the one a shelf candidate is
/// embedded from (title, authors, series, genres and synopsis), so a title
/// that is on a shelf finds the vector it was ranked with.
fn listing_text(
    title: &str,
    authors: Option<&str>,
    series: Option<&str>,
    genres: Option<&str>,
    description: Option<&str>,
) -> String {
    embed_text(&EmbedFields {
        title,
        authors,
        series,
        genres,
        description,
    })
}

impl From<&CatalogSearchHit> for MatchBook {
    fn from(hit: &CatalogSearchHit) -> Self {
        Self {
            work_id: hit.library_work_id.clone(),
            text: listing_text(
                &hit.title,
                hit.authors.as_deref(),
                hit.series.as_deref(),
                hit.genres.as_deref(),
                hit.description.as_deref(),
            ),
        }
    }
}

impl From<&Recommendation> for MatchBook {
    fn from(card: &Recommendation) -> Self {
        Self {
            work_id: card.work_id.clone(),
            text: listing_text(
                &card.title,
                card.authors.as_deref(),
                card.series.as_deref(),
                card.genres.as_deref(),
                card.description.as_deref(),
            ),
        }
    }
}

impl From<&TitleRequestRecord> for MatchBook {
    fn from(wish: &TitleRequestRecord) -> Self {
        Self {
            work_id: Some(wish.work_id.clone()),
            text: listing_text(
                &wish.title,
                wish.authors.as_deref(),
                wish.series.as_deref(),
                wish.genres.as_deref(),
                wish.description.as_deref(),
            ),
        }
    }
}

impl From<&RankedQueueEntry> for MatchBook {
    fn from(entry: &RankedQueueEntry) -> Self {
        Self {
            work_id: Some(entry.work_id.clone()),
            text: listing_text(&entry.title, entry.authors.as_deref(), None, None, None),
        }
    }
}

/// A book a client asks about, `None` when it names none a radar would
/// take.
fn asked_book(request: &RadarRequest) -> Option<MatchBook> {
    let (work_id, title) = match request.book().ok()? {
        RadarBook::Work(id) => (Some(id.to_string()), request.fallback_title()),
        RadarBook::Title(title) => (None, Some(title)),
    };
    Some(MatchBook {
        work_id,
        text: title.map_or_else(String::new, |title| {
            listing_text(
                title,
                request.authors.as_deref(),
                request.series.as_deref(),
                request.genres.as_deref(),
                request.description.as_deref(),
            )
        }),
    })
}

/// The percent `fit` is shown as, when it is known.
#[doc(hidden)]
pub fn shown(fit: Option<f32>) -> Option<MatchPercent> {
    fit.map(match_percent)
}

/// Whether a book of `fit` passes a filter for at least `floor`, judged by
/// the percent it is shown as. A book whose match is not known does not.
#[doc(hidden)]
pub fn passes(fit: Option<f32>, floor: MatchFloor) -> bool {
    shown(fit).is_some_and(|percent| percent.get() >= floor.percent())
}

/// The average of the matches known among a series' or person's books,
/// to the nearest percent.
///
/// # Returns
///
/// `None` with fewer than [`LEAST_AVERAGED`] of them known.
pub(crate) fn average(
    matches: impl IntoIterator<Item = Option<MatchPercent>>,
) -> Option<MatchPercent> {
    let known: Vec<f32> = matches
        .into_iter()
        .flatten()
        .map(|percent| f32::from(percent.get()))
        .collect();
    if known.len() < LEAST_AVERAGED {
        return None;
    }
    let (sum, count) = known
        .iter()
        .fold((0.0_f32, 0.0_f32), |(sum, count), percent| {
            (sum + percent, count + 1.0)
        });
    Some(MatchPercent::nearest(sum / count))
}

/// `taste` with the fit of every library work measured, off the async
/// worker threads. Measured once for one taste and one index.
pub(crate) async fn measured(taste: &Arc<KeptProfile>) {
    if taste.work_fits.get().is_some() {
        return;
    }
    let taste = Arc::clone(taste);
    let measuring = bookclerk_config::task::spawn_blocking(move || {
        taste.work_fits();
    });
    if let Err(err) = measuring.await {
        // Each work is then measured as it is asked for.
        tracing::warn!(error = %err, "could not measure the library against a taste");
    }
}

/// The text of `book` when its fit is read from it: `None` for a work with
/// a vector of its own, or a book with no text.
fn measured_text<'a>(taste: &KeptProfile, book: &'a MatchBook) -> Option<&'a String> {
    let own = book
        .work_id
        .as_deref()
        .is_some_and(|id| taste.matrix.vector_of(id).is_some());
    (!own && !book.text.is_empty()).then_some(&book.text)
}

/// How well each of `books` fits `taste`, in their order. Reads vectors
/// only; no model is asked.
///
/// # Returns
///
/// `None` for a book whose fit is not known: no vector is stored or kept
/// for it, or its work was embedded again since the taste was built. A
/// failed read of the stored vectors leaves the books that needed them
/// unknown.
#[doc(hidden)]
pub async fn book_fits(
    state: &AppState,
    library: &LibraryStore,
    taste: &KeptProfile,
    books: &[MatchBook],
) -> Vec<Option<f32>> {
    let space = taste.space();
    let texts: Vec<String> = books
        .iter()
        .filter_map(|book| measured_text(taste, book).cloned())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut vectors: HashMap<String, Arc<Vec<f32>>> = HashMap::with_capacity(texts.len());
    let mut missing: HashMap<String, String> = HashMap::new();
    if !texts.is_empty() {
        let kept = state.work_vectors.cached_hits(&space, &texts).await;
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
        match library.vectors(VECTOR_KIND_TEXT, &space, &hashes).await {
            Ok(stored) => {
                let found: Vec<(String, Arc<Vec<f32>>)> = stored
                    .into_iter()
                    .filter_map(|(hash, bytes)| {
                        let text = missing.remove(&hash)?;
                        Some((text, Arc::new(bookclerk_discover::bytes_to_vector(&bytes))))
                    })
                    .collect();
                vectors.extend(found.iter().cloned());
                state.work_vectors.cache_hits(&space, found).await;
            }
            Err(err) => {
                tracing::debug!(error = %err, "could not read stored vectors for a taste match");
            }
        }
    }
    books
        .iter()
        .map(|book| match measured_text(taste, book) {
            Some(text) => taste.fit(&space, vectors.get(text)?),
            None => taste.work_fit(book.work_id.as_deref()?),
        })
        .collect()
}

/// Gives each of `items` its match with `taste`; without a taste every one
/// stays unknown.
async fn match_items<'a, T: 'a>(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    items: Vec<&'a mut T>,
    set: impl Fn(&mut T, Option<MatchPercent>),
) where
    MatchBook: for<'b> From<&'b T>,
{
    let Some(taste) = taste else {
        return;
    };
    let books: Vec<MatchBook> = items.iter().map(|item| MatchBook::from(&**item)).collect();
    let fits = book_fits(state, library, taste, &books).await;
    for (item, fit) in items.into_iter().zip(fits) {
        set(item, shown(fit));
    }
}

/// Gives every card of `feed` its match with `taste`.
#[doc(hidden)]
pub async fn match_feed(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    feed: &mut DiscoverFeed,
) {
    let cards = feed
        .shelves
        .iter_mut()
        .flat_map(|shelf| shelf.items.iter_mut())
        .collect();
    match_cards(state, library, taste, cards).await;
}

/// Gives each store card its match with `taste`.
pub(crate) async fn match_cards(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    cards: Vec<&mut Recommendation>,
) {
    match_items(state, library, taste, cards, |card, percent| {
        card.taste_match = percent;
    })
    .await;
}

/// Gives each wish its match with `taste`.
#[doc(hidden)]
pub async fn match_wishes(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    wishes: &mut [TitleRequestRecord],
) {
    let wishes = wishes.iter_mut().collect();
    match_items(state, library, taste, wishes, |wish, percent| {
        wish.taste_match = percent;
    })
    .await;
}

/// Gives each entry of everyone's wishes its match with `taste`.
#[doc(hidden)]
pub async fn match_queue(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    entries: &mut [RankedQueueEntry],
) {
    let entries = entries.iter_mut().collect();
    match_items(state, library, taste, entries, |entry, percent| {
        entry.taste_match = percent;
    })
    .await;
}

/// What a page of store results is ordered or filtered by, of the
/// searcher's taste.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct ByTaste {
    /// Order the page best match first, the unknown last.
    pub order: bool,
    /// Leave out results below this match, and those with none known.
    pub floor: Option<MatchFloor>,
}

impl ByTaste {
    /// Whether the page needs every result's match, so that the unknown
    /// ones are worth asking the model for.
    fn needs_all(self) -> bool {
        self.order || self.floor.is_some()
    }
}

/// Gives each store result its match with `taste`, then orders and filters
/// the page by it as `by` says.
///
/// A page ordered or filtered by the match first has the results never
/// measured embedded, within `budget`; any other page shows what is known.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the stored vectors are read from.
/// * `taste` - The searcher's taste; without one nothing is known: the
///   order stays the stores', and a filter leaves nothing.
/// * `hits` - The page, changed in place.
/// * `by` - What to order and filter by.
/// * `budget` - Time left in the search's own budget.
#[doc(hidden)]
pub async fn match_hits(
    state: &Arc<AppState>,
    library: &LibraryStore,
    taste: Option<&Arc<KeptProfile>>,
    hits: &mut Vec<CatalogSearchHit>,
    by: ByTaste,
    budget: Duration,
) {
    let mut fits = vec![None; hits.len()];
    if let Some(taste) = taste {
        let books: Vec<MatchBook> = hits.iter().map(MatchBook::from).collect();
        fits = book_fits(state, library, taste, &books).await;
        if by.needs_all() && fits.iter().any(Option::is_none) {
            embed_unknown(state, taste, &books, &fits, budget).await;
            fits = book_fits(state, library, taste, &books).await;
        }
    }
    let mut page: Vec<(Option<f32>, CatalogSearchHit)> =
        fits.into_iter().zip(std::mem::take(hits)).collect();
    for (fit, hit) in &mut page {
        hit.taste_match = shown(*fit);
    }
    if let Some(floor) = by.floor {
        page.retain(|(fit, _)| passes(*fit, floor));
    }
    if by.order {
        best_first(&mut page, |(fit, _)| *fit);
    }
    hits.extend(page.into_iter().map(|(_, hit)| hit));
}

/// Orders `items` best fit first; those with no known fit, and those of
/// one fit, stay in the order they came, the unknown last.
pub(crate) fn best_first<T>(items: &mut [T], fit: impl Fn(&T) -> Option<f32>) {
    items.sort_by(|a, b| match (fit(a), fit(b)) {
        (Some(a), Some(b)) => b.total_cmp(&a),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
}

/// Has this node's model embed the texts of the books whose fit is not
/// known, and keeps the vectors in memory for [`book_fits`].
///
/// The model works in a task of its own that holds one of the slots store
/// searches share ([`crate::work_vectors::SEARCH_WORK_SLOTS`]) until it has
/// answered, so a request that stops waiting leaves its work to the next
/// one. When every slot is taken, the model is asked for nothing.
///
/// # Returns
///
/// Whether books are still being embedded, or wait for a slot: asking
/// again shortly may know more. `false` when nothing more will come (all
/// were embedded, no model is here, or it failed).
async fn embed_unknown(
    state: &Arc<AppState>,
    taste: &KeptProfile,
    books: &[MatchBook],
    fits: &[Option<f32>],
    budget: Duration,
) -> bool {
    let mut seen = HashSet::new();
    let texts: Vec<String> = books
        .iter()
        .zip(fits)
        .filter(|(_, fit)| fit.is_none())
        .filter_map(|(book, _)| measured_text(taste, book))
        .filter(|text| seen.insert(text.as_str()))
        .cloned()
        .collect();
    let budget = budget.min(EMBED_BUDGET);
    if texts.is_empty() || budget < LEAST_BUDGET {
        return !texts.is_empty();
    }
    let space = taste.space();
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
                    tracing::debug!(error = %err, "the model did not embed books for a taste match");
                    return;
                }
            }
        }
    });
    tokio::time::timeout(budget, work).await.is_err()
}

/// Answer of `POST /api/discover/taste/matches`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TasteMatches {
    /// Each book's match with the caller's taste, 0 to 100, in the order
    /// asked; `null` where it is not known.
    #[schema(value_type = Vec<Option<u8>>, example = json!([83, null, 41]))]
    pub(crate) matches: Vec<Option<MatchPercent>>,
    /// Whether some of the unknown ones are still being measured: ask
    /// again in a few seconds. `false` when the rest stay unknown.
    #[schema(example = false)]
    pub(crate) pending: bool,
}

/// The books of `books` with the works the caller may not see taken off:
/// such a book is measured by its text, as one the library does not have.
/// Works nobody holds (a wish) are kept: no scope can judge them, and the
/// answer is only how the caller's own taste reads them.
///
/// # Errors
///
/// A 500 when the works cannot be read.
async fn without_hidden_works(
    library: &LibraryStore,
    scope: Option<&WorkScope>,
    mut books: Vec<Option<MatchBook>>,
    route: &str,
) -> Result<Vec<Option<MatchBook>>, Response> {
    let Some(scope) = scope else {
        return Ok(books);
    };
    let ids: Vec<String> = books
        .iter()
        .flatten()
        .filter_map(|book| book.work_id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(books);
    }
    let failed = |err: &bookclerk_library::LibraryError| read_failed(route, err).into_response();
    let hidden: Vec<String> = library
        .works_hidden_by(scope, ids)
        .await
        .map_err(|err| failed(&err))?
        .into_iter()
        .collect();
    if hidden.is_empty() {
        return Ok(books);
    }
    let held = library
        .held_works(&hidden)
        .await
        .map_err(|err| failed(&err))?;
    for book in books.iter_mut().flatten() {
        if book.work_id.as_ref().is_some_and(|id| held.contains(id)) {
            book.work_id = None;
        }
    }
    Ok(books)
}

/// Says how well each book of a list matches the caller's taste.
///
/// For the books a list shows without a `taste_match`: store results
/// never seen before have none until their text is embedded. The ones not
/// known yet are embedded here within a few seconds; `pending` says that
/// more will be known shortly. A book scores the same as on a shelf, on
/// its page and in the Library.
#[utoipa::path(
    post,
    path = "/api/discover/taste/matches",
    request_body = MatchesRequest,
    responses(
        (status = 200, description = "Each book's match, in the order asked.", body = TasteMatches),
        (status = 400, description = "More than 48 books were sent.", body = ErrorMessage, example = json!({"error": "at most 48 books are matched at once"})),
        (status = 401, description = "The caller's session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 422, description = "The body is not a list of books.", body = String, content_type = "text/plain", example = json!("Failed to deserialize the JSON body into the target type: missing field `books` at line 1 column 2")),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn taste_matches(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<MatchesRequest>,
) -> Result<Json<TasteMatches>, Response> {
    /// The route these errors are logged under.
    const ROUTE: &str = "POST /api/discover/taste/matches";
    // The same check the fuzz target drives (`parse_taste_matches_request`).
    request.validate().map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            Json(ErrorMessage::new(err.to_string())),
        )
            .into_response()
    })?;
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE)
        .await
        .map_err(IntoResponse::into_response)?;
    let asked: Vec<Option<MatchBook>> = request.books.iter().map(asked_book).collect();
    let unknown = |count| {
        Json(TasteMatches {
            matches: vec![None; count],
            pending: false,
        })
    };
    let Some(taste) =
        crate::taste_radar::taste_in_scope(&state, &library, &headers, scope.as_ref(), ROUTE).await
    else {
        return Ok(unknown(asked.len()));
    };
    let asked = without_hidden_works(&library, scope.as_ref(), asked, ROUTE).await?;
    // A book that names none keeps its place, with nothing to measure.
    let books: Vec<MatchBook> = asked
        .into_iter()
        .map(|book| {
            book.unwrap_or(MatchBook {
                work_id: None,
                text: String::new(),
            })
        })
        .collect();
    let mut fits = book_fits(&state, &library, &taste, &books).await;
    let mut pending = false;
    if fits.iter().any(Option::is_none) {
        pending = embed_unknown(&state, &taste, &books, &fits, EMBED_BUDGET).await;
        fits = book_fits(&state, &library, &taste, &books).await;
    }
    Ok(Json(TasteMatches {
        matches: fits.into_iter().map(shown).collect(),
        pending,
    }))
}

#[cfg(test)]
#[path = "taste_match_tests.rs"]
mod tests;
