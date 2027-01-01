//! The taste match: how well each book of a list goes with the caller's
//! taste, as one percent.
//!
//! The number is the fit shelves are ranked by
//! ([`bookclerk_discover::BookFit::aggregate`]) on the scale of
//! [`bookclerk_discover::match_percent`]. A book has one fit wherever it is
//! listed: a work with a vector in this node's index is measured by that
//! vector, without its own share when it is part of the taste
//! ([`KeptProfile::work_fit`]); any other book by the vector of the text a
//! shelf candidate is embedded from (`listing_text`). Lists never ask a
//! model: a book whose text was not embedded yet has no known match, and
//! the list carries none for it. `POST /api/discover/taste/matches` is what
//! a client asks for those; it, and a store search ordered or filtered by
//! the match, embed what is missing within a short time
//! (`embed_unknown`).
//!
//! No match is known without a stored taste of the space the library is
//! read in. The caller's scope is checked as the radar checks it, on every
//! read: a taste holding a work they may no longer see measures nothing,
//! and a listed book whose work they may not see is measured by its text
//! (`books_in_scope`).
//! See `docs/internals/discovery.md`, *The taste match*.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_discover::{
    embed_text, match_percent, BookFit, CatalogSearchHit, DiscoverFeed, EmbedFields,
    RankedQueueEntry, Recommendation,
};
use bookclerk_library::{
    ByTaste, LibraryError, LibraryStore, MatchFloor, MatchPercent, MatchesRequest, RadarBook,
    RadarRequest, TitleRequestRecord, WorkScope,
};
use bookclerk_plugin_abi::BookRadarAxis;
use serde::Serialize;

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, read_failed};
use crate::listing_vectors::{embed_texts, text_vectors};
use crate::taste_radar::KeptProfile;

/// The longest a request waits for the model to embed the books whose
/// match is not known yet. What it embeds later is kept for the next
/// request.
const EMBED_BUDGET: Duration = Duration::from_secs(3);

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
    /// (`listing_text`).
    pub text: String,
}

/// The text a store title's fit is read from: the one a shelf candidate is
/// embedded from (title, authors, series, genres and synopsis), so a title
/// that is on a shelf finds the vector it was ranked with.
#[doc(hidden)]
pub fn listing_text(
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
    read_fits(state, library, taste, books, false).await.0
}

/// Read the list's percentages or retain one full fit for a requested
/// radar. The percentage and spokes then share one vector and projection.
async fn read_fits(
    state: &AppState,
    library: &LibraryStore,
    taste: &KeptProfile,
    books: &[MatchBook],
    radar: bool,
) -> (Vec<Option<f32>>, Option<BookFit>) {
    let space = taste.space();
    let texts: Vec<String> = books
        .iter()
        .filter_map(|book| measured_text(taste, book).cloned())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let vectors = text_vectors(state, library, &space, texts).await;
    if let (true, [book]) = (radar, books) {
        let fit = match measured_text(taste, book) {
            Some(text) => vectors
                .get(text)
                .and_then(|vector| taste.profile.fit(&space, vector).ok()),
            None => book.work_id.as_deref().and_then(|id| {
                taste
                    .profile
                    .fit_known_stamped(
                        &space,
                        taste.matrix.vector_of(id)?,
                        id,
                        taste.matrix.stamp_of(id)?,
                    )
                    .ok()
            }),
        };
        return (vec![fit.as_ref().map(|fit| fit.aggregate)], fit);
    }
    let fits = books
        .iter()
        .map(|book| match measured_text(taste, book) {
            Some(text) => taste.fit(&space, vectors.get(text)?),
            None => taste.work_fit(book.work_id.as_deref()?),
        })
        .collect();
    (fits, None)
}

/// Gives each of `items` its match with `taste`; without a taste every one
/// stays unknown. `scope` is what the caller may see ([`books_in_scope`]).
async fn match_items<'a, T: 'a>(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    scope: Option<&WorkScope>,
    items: Vec<&'a mut T>,
    set: impl Fn(&mut T, Option<MatchPercent>),
) where
    MatchBook: for<'b> From<&'b T>,
{
    let Some(taste) = taste else {
        return;
    };
    let books = books_in_scope(library, scope, items.iter().map(|item| &**item)).await;
    let fits = book_fits(state, library, taste, &books).await;
    for (item, fit) in items.into_iter().zip(fits) {
        set(item, shown(fit));
    }
}

/// Gives every card of `feed` its match with `taste`, for a caller of
/// `scope`.
#[doc(hidden)]
pub async fn match_feed(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    scope: Option<&WorkScope>,
    feed: &mut DiscoverFeed,
) {
    let cards = feed
        .shelves
        .iter_mut()
        .flat_map(|shelf| shelf.items.iter_mut())
        .collect();
    match_items(state, library, taste, scope, cards, |card, percent| {
        card.taste_match = percent;
    })
    .await;
}

/// Gives each store card its match with `taste`. The cards are those of
/// `scoped_works`, which already left out every work the caller may not
/// see.
pub(crate) async fn match_cards(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    cards: Vec<&mut Recommendation>,
) {
    match_items(state, library, taste, None, cards, |card, percent| {
        card.taste_match = percent;
    })
    .await;
}

/// Gives each wish its match with `taste`, for a caller of `scope`.
#[doc(hidden)]
pub async fn match_wishes(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    scope: Option<&WorkScope>,
    wishes: &mut [TitleRequestRecord],
) {
    let wishes = wishes.iter_mut().collect();
    match_items(state, library, taste, scope, wishes, |wish, percent| {
        wish.taste_match = percent;
    })
    .await;
}

/// Gives each entry of everyone's wishes its match with `taste`, for a
/// caller of `scope`.
#[doc(hidden)]
pub async fn match_queue(
    state: &AppState,
    library: &LibraryStore,
    taste: Option<&KeptProfile>,
    scope: Option<&WorkScope>,
    entries: &mut [RankedQueueEntry],
) {
    let entries = entries.iter_mut().collect();
    match_items(state, library, taste, scope, entries, |entry, percent| {
        entry.taste_match = percent;
    })
    .await;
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
/// * `scope` - What the searcher may see ([`books_in_scope`]).
/// * `hits` - The page, changed in place.
/// * `by` - What to order and filter by.
/// * `budget` - Time left in the search's own budget.
#[doc(hidden)]
pub async fn match_hits(
    state: &Arc<AppState>,
    library: &LibraryStore,
    taste: Option<&Arc<KeptProfile>>,
    scope: Option<&WorkScope>,
    hits: &mut Vec<CatalogSearchHit>,
    by: ByTaste,
    budget: Duration,
) {
    let mut fits = vec![None; hits.len()];
    if let Some(taste) = taste {
        let books = books_in_scope(library, scope, hits.iter()).await;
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
/// known, for up to `budget`, and keeps the vectors in memory for
/// [`book_fits`]. See [`embed_texts`].
///
/// # Returns
///
/// Whether asking again shortly may know more.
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
    embed_texts(state, taste.space(), texts, budget.min(EMBED_BUDGET)).await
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
/// Returns the library's error when the works cannot be read.
async fn without_hidden_works(
    library: &LibraryStore,
    scope: Option<&WorkScope>,
    mut books: Vec<MatchBook>,
) -> Result<Vec<MatchBook>, LibraryError> {
    let Some(scope) = scope else {
        return Ok(books);
    };
    let ids: Vec<String> = books
        .iter()
        .filter_map(|book| book.work_id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(books);
    }
    let hidden: Vec<String> = library
        .works_hidden_by(scope, ids)
        .await?
        .into_iter()
        .collect();
    if hidden.is_empty() {
        return Ok(books);
    }
    let held = library.held_works(&hidden).await?;
    for book in &mut books {
        if book.work_id.as_ref().is_some_and(|id| held.contains(id)) {
            book.work_id = None;
        }
    }
    Ok(books)
}

/// One requested chart, only for a private single-book match.
#[doc(hidden)]
pub struct PatronRadar<'a> {
    /// Maximum number of spokes, validated by the plugin host.
    pub limit: usize,
    /// The store's genres when a library work cannot supply its own.
    pub genres: Option<&'a str>,
}

/// A reader's match with one book, optionally including its private chart.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct PatronMatch {
    /// Same score as on the reader's shelves, absent when unknown.
    pub percent: Option<MatchPercent>,
    /// Label and radii only, empty unless explicitly requested.
    pub radar: Vec<BookRadarAxis>,
}

/// How well each of `books` goes with one patron's taste, for a call made
/// about them rather than by them. Books never measured are embedded first,
/// within a short time.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the taste is stored in.
/// * `patron` - Whose taste.
/// * `scope` - What they may see. A work outside it is measured by its text.
/// * `books` - The books, in the order answered.
/// * `radar` - Optional chart for a single-book reply.
///
/// # Returns
///
/// The score of each book and any requested chart. An unknown match has
/// neither, which applies to every book while the patron has no taste.
#[doc(hidden)]
pub async fn patron_matches(
    state: &Arc<AppState>,
    library: &LibraryStore,
    patron: i64,
    scope: Option<&WorkScope>,
    books: Vec<MatchBook>,
    radar: Option<PatronRadar<'_>>,
) -> Vec<PatronMatch> {
    let taste =
        crate::taste_radar::patron_taste(state, library, patron, scope, "discover.matches").await;
    let Some((taste, choices)) = taste else {
        return vec![PatronMatch::default(); books.len()];
    };
    let books = books_in_scope(library, scope, books).await;
    let read = || read_fits(state, library, &taste, &books, radar.is_some());
    let (mut fits, mut fit) = read().await;
    if fits.iter().any(Option::is_none) {
        embed_unknown(state, &taste, &books, &fits, EMBED_BUDGET).await;
        (fits, fit) = read().await;
    }
    let mut answers: Vec<_> = fits
        .into_iter()
        .map(|score| PatronMatch {
            percent: shown(score),
            radar: Vec::new(),
        })
        .collect();
    if let (Some(request), Some(fit), [book], [answer]) =
        (radar, fit, books.as_slice(), answers.as_mut_slice())
    {
        answer.radar = crate::taste_radar::patron_radar(
            library,
            &taste,
            &choices,
            &fit,
            book.work_id.as_deref(),
            request.genres,
            request.limit,
        )
        .await;
    }
    answers
}

/// `items` as a list measures them for a caller of `scope`: a work they
/// may not see is never read by its own vector ([`without_hidden_works`]).
/// When that cannot be told, every book is measured by its text.
pub(crate) async fn books_in_scope(
    library: &LibraryStore,
    scope: Option<&WorkScope>,
    items: impl IntoIterator<Item = impl Into<MatchBook>>,
) -> Vec<MatchBook> {
    let books: Vec<MatchBook> = items.into_iter().map(Into::into).collect();
    match without_hidden_works(library, scope, books.clone()).await {
        Ok(books) => books,
        Err(err) => {
            tracing::warn!(error = %err, "could not tell which books of a list the caller may see");
            books
                .into_iter()
                .map(|book| MatchBook {
                    work_id: None,
                    ..book
                })
                .collect()
        }
    }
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
    // A book that names none keeps its place, with nothing to measure.
    let books = asked
        .into_iter()
        .map(|book| {
            book.unwrap_or(MatchBook {
                work_id: None,
                text: String::new(),
            })
        })
        .collect();
    let books = without_hidden_works(&library, scope.as_ref(), books)
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())?;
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
