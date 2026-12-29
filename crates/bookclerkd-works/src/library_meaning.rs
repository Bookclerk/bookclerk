//! The library by meaning: the half of `GET /api/library/works?q=…` that
//! finds works whose description is about the query (`about`),
//! `GET /api/library/works/{id}/similar` lists the works most like one,
//! and `GET /api/library/works/meaning` says whether each is ready.
//!
//! Both read this node's index of work vectors
//! ([`crate::work_vectors`]) in the space that serves the library. A
//! search also needs the library's embedding model on this node, to turn
//! the query into a vector of that space; "more like this" compares two
//! stored vectors and needs no model here. Neither is offered on the hash
//! stand-in, whose vectors carry no meaning. The daemon loads no model:
//! with no model plugin the routes say so, and a search goes by its words
//! alone. See `docs/internals/library-search.md`.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::{SpaceCoverage, VectorSpace, WorkPageQuery};
use bookclerk_search::MeaningMatch;
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::embedding::ModelEmbedder;
use crate::http_error::ErrorMessage;
use crate::library_works::{
    caller_view, read_failed, require_in_scope, summaries, WorkSummaryJson, WorksError,
};
use crate::work_vectors::WorkMatrix;

/// How long a search waits for the model to embed its query. A sleeping
/// model plugin first loads the model, which takes seconds on a small
/// machine.
const QUERY_DEADLINE: Duration = Duration::from_secs(15);

/// How long a search whose words were all found waits for its meaning: the
/// books it names are there already.
pub(crate) const BRIEFLY: Duration = Duration::from_secs(1);

/// How long a search waits for its meaning when no work holds all of its
/// words, or when it goes on from a page that was ordered with it.
pub(crate) const PATIENTLY: Duration = QUERY_DEADLINE;

/// The route a search is logged under.
const SEARCH_ROUTE: &str = "GET /api/library/works";

/// How much of a text is read by meaning, in characters: its start, about
/// as much as the model reads at once. A pasted description says what its
/// book is about there, and reading all of it in pieces found the book no
/// more often (`docs/internals/taste-evaluation.md`).
const MAX_QUERY_CHARS: usize = 1_600;

/// The start of `text` that is read by meaning: up to [`MAX_QUERY_CHARS`],
/// ending after a whole word where there is one to end after.
fn start_of(text: &str) -> &str {
    let Some((end, next)) = text.char_indices().nth(MAX_QUERY_CHARS) else {
        return text;
    };
    let start = &text[..end];
    if next.is_whitespace() {
        return start.trim_end();
    }
    match start.trim_end().rfind(char::is_whitespace) {
        Some(space) => start[..space].trim_end(),
        None => start,
    }
}

/// Similar works listed when the request names no `limit`.
const DEFAULT_SIMILAR: usize = 12;

/// Most similar works one request lists.
const MAX_SIMILAR: usize = 40;

/// Nearest works looked up at a time for one similar-works answer: more
/// than it lists, since the caller's scope and unheld works drop some.
const SIMILAR_WINDOW: usize = 200;

/// The share of the library's works (numerator, denominator) a model's
/// space must hold for these routes to read it before it serves.
const NEARLY_ALL: (u64, u64) = (9, 10);

/// Whether a way of reading the library by meaning can be used now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MeaningState {
    /// It answers.
    Ready,
    /// No embedding model is there for it: none is installed or its
    /// plugin is off (for a search, on the node that answered).
    NoModel,
    /// The library is still being embedded with the model.
    Embedding,
}

/// Answer of `GET /api/library/works/meaning`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct MeaningStatus {
    /// Whether a search (`q`) also finds works by what they are about on
    /// this node; until it does, a search goes by its words.
    search: MeaningState,
    /// Whether `GET /api/library/works/{id}/similar` lists works.
    similar: MeaningState,
}

/// Answer of `GET /api/library/works/{id}/similar`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SimilarWorks {
    /// `ready` when `works` was looked up; otherwise why it is empty.
    state: MeaningState,
    /// The held works most like the one asked about, most alike first.
    /// Empty when the work has no vector yet.
    works: Vec<WorkSummaryJson>,
}

/// Query string of `GET /api/library/works/{id}/similar`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct SimilarQuery {
    /// Most works to list, clamped to 1–40 (default 12).
    limit: Option<usize>,
}

/// What this node can do by meaning right now.
pub(crate) struct Standing {
    /// This node's embedding model, when a plugin serves one here.
    pub(crate) model: Option<ModelEmbedder>,
    /// The space that serves the library's rankings.
    pub(crate) serving: VectorSpace,
    /// The space these routes read: `serving`, or a model's space that
    /// misses only the newest works while the stand-in serves.
    pub(crate) reading: VectorSpace,
}

/// The model space to read while the stand-in serves: one that holds a
/// vector for at least [`NEARLY_ALL`] of the works. A search that misses
/// the books scanned a minute ago is better than no search until their
/// embedding ends, and a ranking that misses them is better than one
/// scored with the stand-in, which would also store a taste without a
/// profile.
///
/// # Arguments
///
/// * `library` - The library store.
/// * `current` - The space of this node's model, preferred when it
///   qualifies; otherwise the space written most recently.
///
/// # Errors
///
/// Returns the library read error.
pub(crate) async fn nearly_covering(
    library: &bookclerk_library::LibraryStore,
    current: &VectorSpace,
) -> bookclerk_library::Result<Option<VectorSpace>> {
    let (works, spaces) = tokio::try_join!(library.count_works(), library.work_vector_spaces())?;
    Ok(nearly_covering_of(works, spaces, current))
}

/// [`nearly_covering`], given how many works the library has and the spaces
/// that hold work vectors.
fn nearly_covering_of(
    works: u64,
    spaces: Vec<SpaceCoverage>,
    current: &VectorSpace,
) -> Option<VectorSpace> {
    let mut spaces: Vec<_> = spaces
        .into_iter()
        .filter(|coverage| {
            !bookclerk_discover::is_stand_in(&coverage.space)
                && coverage.works > 0
                && coverage.works.saturating_mul(NEARLY_ALL.1) >= works.saturating_mul(NEARLY_ALL.0)
        })
        .collect();
    spaces.sort_by_key(|coverage| {
        (
            !coverage.space.same_as(current),
            std::cmp::Reverse(coverage.newest),
        )
    });
    spaces.into_iter().next().map(|coverage| coverage.space)
}

impl Standing {
    /// Reads the node's model and the spaces.
    ///
    /// # Errors
    ///
    /// A 500 when the library cannot be read.
    pub(crate) async fn read(
        state: &AppState,
        library: &bookclerk_library::LibraryStore,
        route: &str,
    ) -> Result<Self, WorksError> {
        let failed = |err: &dyn std::fmt::Display| {
            tracing::error!(error = %err, route, "could not read the vector spaces");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
        };
        let router = Arc::clone(&state.deployment_runtime().ai);
        let model = ModelEmbedder::current(&router).await;
        let current = model
            .as_ref()
            .map_or_else(bookclerk_discover::stand_in_space, |model| {
                model.vector_space().clone()
            });
        let (works, spaces) = tokio::try_join!(library.count_works(), library.work_vector_spaces())
            .map_err(|err| failed(&err))?;
        let serving = bookclerk_discover::serving_of(works, &spaces, &current);
        let reading = if bookclerk_discover::is_stand_in(&serving) {
            nearly_covering_of(works, spaces, &current).unwrap_or_else(|| serving.clone())
        } else {
            serving.clone()
        };
        Ok(Self {
            model,
            serving,
            reading,
        })
    }

    /// Whether a search by meaning answers here.
    pub(crate) fn search(&self) -> MeaningState {
        match &self.model {
            None => MeaningState::NoModel,
            Some(model) if model.vector_space().same_as(&self.reading) => MeaningState::Ready,
            Some(_) => MeaningState::Embedding,
        }
    }

    /// Whether similar works can be listed.
    pub(crate) fn similar(&self) -> MeaningState {
        if !bookclerk_discover::is_stand_in(&self.reading) {
            MeaningState::Ready
        } else if self.model.is_some() {
            MeaningState::Embedding
        } else {
            MeaningState::NoModel
        }
    }
}

/// A 503 answer with `message`.
pub(crate) fn unavailable(message: &str) -> WorksError {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(ErrorMessage::new(message)),
    )
}

/// The index of the serving space.
///
/// # Errors
///
/// A 500 when the vectors cannot be read.
pub(crate) async fn matrix(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    serving: &VectorSpace,
    route: &str,
) -> Result<Arc<WorkMatrix>, WorksError> {
    state
        .work_vectors
        .current(library, serving)
        .await
        .map_err(|err| read_failed(route, &err))
}

/// This node's model when the query of a search can be read by meaning now.
///
/// A library that is not embedded with the model yet gets a job that does
/// it, and its searches go by their words until then.
///
/// # Returns
///
/// `None` without a model here, before the library is embedded with it, or
/// when the library's vector spaces cannot be read (logged).
pub(crate) async fn ready_model(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
) -> Option<ModelEmbedder> {
    let standing = Standing::read(state, library, SEARCH_ROUTE).await.ok()?;
    if let Some(model) = &standing.model {
        // Works without a vector in the model's space are embedded in a
        // job; make sure one is queued.
        crate::embedding::embed_if_needed(state, model.vector_space(), &standing.serving).await;
    }
    match standing.search() {
        MeaningState::Ready => standing.model,
        MeaningState::NoModel | MeaningState::Embedding => None,
    }
}

/// The works that `text` is about, as `model` reads it, with how far each
/// stands out from the rest of the library
/// ([`crate::work_vectors::MATCH_STANDING`]).
///
/// The model works in a task of its own that holds one of the few slots
/// searches share, so a search that stops waiting leaves its vector for
/// the next one and cannot pile work onto the model.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the vectors are read from.
/// * `model` - The model of [`ready_model`].
/// * `text` - What to look for, as typed; only the start of a long one is
///   read.
/// * `patience` - How long to wait for the answer.
///
/// # Returns
///
/// `None` when the model or the index did not answer in time or failed
/// (logged): the search then goes by its words.
pub(crate) async fn about(
    state: &Arc<AppState>,
    library: &bookclerk_library::LibraryStore,
    model: ModelEmbedder,
    text: &str,
    patience: Duration,
) -> Option<Arc<Vec<MeaningMatch>>> {
    let text = start_of(text);
    let answer = tokio::time::timeout(patience, async {
        let space = model.vector_space().clone();
        let kept = state.work_vectors.cached_query(&space, text).await;
        let slot = match kept {
            Some(_) => None,
            None => Some(
                Arc::clone(&state.work_vectors.search_work.0)
                    .acquire_owned()
                    .await
                    .ok()?,
            ),
        };
        let (state, library, text) = (Arc::clone(state), library.clone(), text.to_string());
        bookclerk_config::task::spawn(async move {
            let query = match kept {
                Some(vector) => vector,
                None => {
                    let embedded = model.embed_query(&text, QUERY_DEADLINE).await;
                    drop(slot);
                    let vector = Arc::new(
                        embedded
                            .inspect_err(|err| {
                                tracing::warn!(error = %err, "library search goes by words: the model failed");
                            })
                            .ok()?,
                    );
                    state
                        .work_vectors
                        .cache_query(&space, &text, Arc::clone(&vector))
                        .await;
                    vector
                }
            };
            let matrix = matrix(&state, &library, &space, SEARCH_ROUTE).await.ok()?;
            matrix
                .matches(text, query, &state.work_vectors.rank_work)
                .await
                .inspect_err(|err| {
                    tracing::warn!(error = ?err, "library search goes by words: scoring failed");
                })
                .ok()
        })
        .await
        .ok()?
    })
    .await;
    answer.unwrap_or_else(|_| {
        tracing::debug!("library search goes by words: the model did not answer in time");
        None
    })
}

/// Refuses a work the caller cannot see: one outside the scope of
/// `filters` answers as one that does not exist, as the work's own route
/// does.
///
/// # Errors
///
/// A 404 for a work that does not exist or is outside the scope; a 500
/// when the library cannot be read.
pub(crate) async fn require_visible_work(
    library: &bookclerk_library::LibraryStore,
    filters: &WorkPageQuery,
    id: &str,
    route: &str,
) -> Result<(), WorksError> {
    if !library
        .library_works_by_ids(&[id.to_string()], filters)
        .await
        .map_err(|err| read_failed(route, &err))?
        .is_empty()
    {
        return Ok(());
    }
    // Held by nobody (no row in the page index) or outside the scope.
    require_in_scope(
        library,
        filters.scope.as_ref(),
        id,
        bookclerk_library::EntityKind::Work,
        id,
        route,
    )
    .await?;
    if library
        .library_work_detail(id)
        .await
        .map_err(|err| read_failed(route, &err))?
        .is_none()
    {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new(
                bookclerk_library::LibraryError::not_found(bookclerk_library::EntityKind::Work, id),
            )),
        ));
    }
    Ok(())
}

/// Says whether search by meaning and similar works are ready.
///
/// A client asks before it offers either. `search` is about the node
/// that answers: it needs the library's embedding model there.
#[utoipa::path(
    get,
    path = "/api/library/works/meaning",
    responses(
        (status = 200, description = "What is ready.", body = MeaningStatus),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_meaning_status(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeaningStatus>, WorksError> {
    let library = state.library_snapshot().await;
    let standing = Standing::read(&state, &library, "GET /api/library/works/meaning").await?;
    Ok(Json(MeaningStatus {
        search: standing.search(),
        similar: standing.similar(),
    }))
}

/// Lists the held works most like one work.
///
/// Likeness is how close the works' descriptions are in meaning, as the
/// library's embedding model reads them. The caller sees only works
/// inside their own scope.
#[utoipa::path(
    get,
    path = "/api/library/works/{id}/similar",
    params(
        ("id" = String, Path, description = "Work id (a podcast's show)."),
        SimilarQuery,
    ),
    responses(
        (status = 200, description = "The similar works, or why there are none.", body = SimilarWorks),
        (status = 404, description = "No such work.", body = ErrorMessage, example = json!({"error": "work 0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn list_similar_works(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<SimilarQuery>,
) -> Result<Json<SimilarWorks>, WorksError> {
    /// The route these errors are logged under.
    const ROUTE: &str = "GET /api/library/works/{id}/similar";
    let library = state.library_snapshot().await;
    let (user_id, scope) = caller_view(&state, &library, &headers, ROUTE).await?;
    let filters = WorkPageQuery {
        scope,
        limit: 1,
        ..WorkPageQuery::default()
    };
    require_visible_work(&library, &filters, &id, ROUTE).await?;
    let standing = Standing::read(&state, &library, ROUTE).await?;
    let similar = standing.similar();
    if similar != MeaningState::Ready {
        return Ok(Json(SimilarWorks {
            state: similar,
            works: Vec::new(),
        }));
    }
    let matrix = matrix(&state, &library, &standing.reading, ROUTE).await?;
    let ranked = match matrix.vector_of(&id) {
        Some(vector) => matrix.ranked(vector, Some(&id)),
        None => Vec::new(),
    };
    // The scope and unheld works drop some of the nearest, so read them a
    // window at a time, nearest first, until the list is full.
    let wanted = query.limit.unwrap_or(DEFAULT_SIMILAR).clamp(1, MAX_SIMILAR);
    // Sized by the constant, not by the number the caller sent.
    let mut rows = Vec::with_capacity(MAX_SIMILAR);
    for window in ranked.chunks(SIMILAR_WINDOW) {
        let ids: Vec<String> = window.iter().map(|s| s.work_id.clone()).collect();
        rows.extend(
            library
                .library_works_by_ids(&ids, &filters)
                .await
                .map_err(|err| read_failed(ROUTE, &err))?,
        );
        if rows.len() >= wanted {
            break;
        }
    }
    rows.truncate(wanted);
    let taste = crate::taste_radar::taste_in_scope(
        &state,
        &library,
        &headers,
        filters.scope.as_ref(),
        ROUTE,
    )
    .await;
    Ok(Json(SimilarWorks {
        state: MeaningState::Ready,
        works: summaries(&state, &library, user_id, taste.as_deref(), rows, ROUTE).await?,
    }))
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{JobKind, JobState, LibraryStore};

    use super::*;
    use crate::embedding::tests::{daemon, payload, FakeModel};
    use crate::library_works::{list_works, WorksPage, WorksQuery};

    /// Titles of the test library: two about dragons, as the fake model
    /// reads them, and ten about something else.
    const TITLES: [&str; 12] = [
        "A Dragon Tale",
        "The Dragon Returns",
        "Bread at Home",
        "Knots for Sailors",
        "A Short History of Salt",
        "Gardening in Shade",
        "The Night Train",
        "Letters from Oslo",
        "Maps of the Tide",
        "The Clockmaker",
        "Winter Beekeeping",
        "A Year of Soup",
    ];

    /// A daemon over [`TITLES`], every work in the page index.
    async fn library(
        files: &tempfile::TempDir,
        model: Option<&Arc<FakeModel>>,
    ) -> (Arc<AppState>, LibraryStore) {
        let (state, library) = daemon(files, &TITLES, model).await;
        let ids: Vec<String> = library
            .list_works_page(None, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|work| work.id)
            .collect();
        library.refresh_library_works(&ids).await.unwrap();
        index(&state, &library).await;
        (state, library)
    }

    /// Builds the works search index the daemon's searches read.
    async fn index(state: &Arc<AppState>, library: &LibraryStore) {
        let dir = state.config.read().await.paths().search_index_dir.clone();
        bookclerk_search::WorkSearchIndex::open(&dir)
            .unwrap()
            .rebuild(library)
            .await
            .unwrap();
    }

    /// The titles a page lists, in its order.
    fn titles(page: &WorksPage) -> Vec<&str> {
        page.works.iter().map(|w| w.title.as_str()).collect()
    }

    /// A search for `q`, `limit` works from `cursor`.
    fn search(q: &str, limit: Option<u64>, cursor: Option<String>) -> WorksQuery {
        let mut query = WorksQuery::default();
        query.q = Some(q.into());
        query.limit = limit;
        query.cursor = cursor;
        query
    }

    /// Lists works with `query`: the page, or the refusal.
    async fn list(
        state: &Arc<AppState>,
        query: WorksQuery,
    ) -> Result<WorksPage, (StatusCode, String)> {
        list_works(State(state.clone()), HeaderMap::new(), Query(query))
            .await
            .map(|Json(page)| page)
            .map_err(|(status, Json(body))| (status, body.error))
    }

    /// What `GET /api/library/works/meaning` says.
    async fn status(state: &Arc<AppState>) -> (MeaningState, MeaningState) {
        let Json(status) = get_meaning_status(State(state.clone())).await.unwrap();
        (status.search, status.similar)
    }

    /// The works similar to `id`.
    async fn similar(state: &Arc<AppState>, id: &str, limit: Option<usize>) -> SimilarWorks {
        list_similar_works(
            State(state.clone()),
            HeaderMap::new(),
            AxumPath(id.to_string()),
            Query(SimilarQuery { limit }),
        )
        .await
        .map(|Json(similar)| similar)
        .map_err(|(status, Json(body))| (status, body.error))
        .unwrap()
    }

    /// The id of the work titled `title`.
    async fn work_titled(state: &Arc<AppState>, title: &str) -> String {
        list(state, WorksQuery::default())
            .await
            .unwrap()
            .works
            .into_iter()
            .find(|work| work.title == title)
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn without_a_model_a_search_goes_by_its_words() {
        let files = tempfile::tempdir().unwrap();
        let (state, _library) = library(&files, None).await;
        assert_eq!(
            status(&state).await,
            (MeaningState::NoModel, MeaningState::NoModel)
        );
        // A search goes by its words, and forgives the plural.
        let page = list(&state, search("dragons", None, None)).await.unwrap();
        assert_eq!(page.works.len(), 2, "{:?}", titles(&page));
        let page = list(&state, search("wyrms and hoards", None, None))
            .await
            .unwrap();
        assert!(page.works.is_empty(), "{:?}", titles(&page));
        let bread = work_titled(&state, "Bread at Home").await;
        let answer = similar(&state, &bread, None).await;
        assert_eq!(answer.state, MeaningState::NoModel);
        assert!(answer.works.is_empty());
    }

    #[tokio::test]
    async fn a_library_not_embedded_yet_says_so_and_queues_the_embedding() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        assert_eq!(
            status(&state).await,
            (MeaningState::Embedding, MeaningState::Embedding)
        );
        let page = list(&state, search("bread", None, None)).await.unwrap();
        assert_eq!(titles(&page), ["Bread at Home"]);
        let queued = library
            .list_jobs(100)
            .await
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == JobKind::DiscoverEmbed && job.state == JobState::Pending)
            .count();
        assert_eq!(queued, 1, "the search asked for the embedding");
        let bread = work_titled(&state, "Bread at Home").await;
        assert_eq!(
            similar(&state, &bread, None).await.state,
            MeaningState::Embedding
        );
    }

    #[tokio::test]
    async fn a_search_finds_what_stands_out_and_pages_it() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, _library) = library(&files, Some(&model)).await;
        crate::embedding::run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        assert_eq!(
            status(&state).await,
            (MeaningState::Ready, MeaningState::Ready)
        );

        // No title holds the word: the two works the model reads as about
        // dragons, and no other.
        let page = list(&state, search("Dragonkind", None, None))
            .await
            .unwrap();
        let mut listed = titles(&page);
        listed.sort_unstable();
        assert_eq!(listed, ["A Dragon Tale", "The Dragon Returns"]);
        assert!(page.next_cursor.is_none());

        // One at a time, by cursor; the query is embedded once.
        let embedded = model.texts_embedded();
        let first = list(&state, search("Dragonkind", Some(1), None))
            .await
            .unwrap();
        assert_eq!(first.works.len(), 1);
        let cursor = first.next_cursor.clone().expect("a second page");
        let second = list(&state, search("Dragonkind", Some(1), Some(cursor.clone())))
            .await
            .unwrap();
        assert_eq!(second.works.len(), 1);
        assert_ne!(first.works[0].id, second.works[0].id);
        assert_eq!(
            model.texts_embedded(),
            embedded,
            "the pages reuse the vector"
        );

        // A pasted text is read by its start, and once.
        let long = format!("{}machines", "Dragonkind ".repeat(MAX_QUERY_CHARS / 8));
        let page = list(&state, search(&long, None, None)).await.unwrap();
        let mut listed = titles(&page);
        listed.sort_unstable();
        assert_eq!(listed, ["A Dragon Tale", "The Dragon Returns"]);
        let embedded = model.texts_embedded();
        let longer = format!("{long} and more");
        list(&state, search(&longer, None, None)).await.unwrap();
        assert_eq!(model.texts_embedded(), embedded, "the same start");
    }

    #[test]
    fn a_long_text_is_cut_after_a_whole_word() {
        assert_eq!(start_of("a dragon"), "a dragon");
        let long = "é—x ".repeat(MAX_QUERY_CHARS);
        let start = start_of(&long);
        assert!(start.chars().count() <= MAX_QUERY_CHARS);
        assert!(start.ends_with('x'), "{start}");
        let unbroken = "本".repeat(MAX_QUERY_CHARS + 1);
        assert_eq!(start_of(&unbroken).chars().count(), MAX_QUERY_CHARS);
    }

    #[tokio::test]
    async fn a_name_leads_what_the_meaning_finds() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, _library) = library(&files, Some(&model)).await;
        crate::embedding::run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        let page = list(&state, search("The Dragon Returns", None, None))
            .await
            .unwrap();
        assert_eq!(titles(&page), ["The Dragon Returns", "A Dragon Tale"]);
        // What the query leaves out stays out, however alike it is.
        let page = list(&state, search("Dragonkind -tale", None, None))
            .await
            .unwrap();
        assert_eq!(titles(&page), ["The Dragon Returns"]);
        // A fielded query asks for a name: the model is not asked.
        let embedded = model.texts_embedded();
        let page = list(&state, search("title:\"dragon tale\"", None, None))
            .await
            .unwrap();
        assert_eq!(titles(&page), ["A Dragon Tale"]);
        assert_eq!(model.texts_embedded(), embedded);
    }

    #[tokio::test]
    async fn a_search_started_by_words_goes_on_by_words() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, _library) = library(&files, Some(&model)).await;
        let first = list(&state, search("Dragon", Some(1), None)).await.unwrap();
        let cursor = first.next_cursor.clone().expect("a second page");
        // The library is embedded between the two pages.
        crate::embedding::run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        let embedded = model.texts_embedded();
        let second = list(&state, search("Dragon", Some(1), Some(cursor)))
            .await
            .unwrap();
        assert_eq!(second.works.len(), 1);
        assert_ne!(first.works[0].id, second.works[0].id);
        assert!(second.next_cursor.is_none());
        assert_eq!(model.texts_embedded(), embedded);
    }

    #[tokio::test]
    async fn a_book_scanned_since_the_embedding_does_not_turn_the_search_off() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        crate::embedding::run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        let before = list(&state, search("Dragonkind", None, None))
            .await
            .unwrap();
        assert_eq!(before.works.len(), 2);

        // A scan adds a book: the model's space no longer covers the
        // library, so rankings fall back, but the search keeps answering
        // from the vectors it has and asks for the new book's.
        let mut book =
            bookclerk_library::NewBook::minimal("B999999", "acct", "us", "The Dragon Sleeps");
        book.source = "libro".into();
        book.plugin_key = "libro".into();
        let saved = library.upsert_book(&book).await.unwrap();
        let work = library
            .work_of_holding(&saved.holding_id)
            .await
            .unwrap()
            .unwrap();
        library.refresh_library_works(&[work]).await.unwrap();
        assert_eq!(
            status(&state).await,
            (MeaningState::Ready, MeaningState::Ready)
        );
        let page = list(&state, search("Dragonkind", None, None))
            .await
            .unwrap();
        assert_eq!(page.works.len(), 2, "the new book has no vector yet");
        let queued = library
            .list_jobs(100)
            .await
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == JobKind::DiscoverEmbed && job.state == JobState::Pending)
            .count();
        assert_eq!(queued, 1, "the search asked for the embedding");

        // Once it is embedded, this node's index picks it up at once.
        crate::embedding::run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        let page = list(&state, search("Dragonkind", None, None))
            .await
            .unwrap();
        assert_eq!(page.works.len(), 3);
    }

    #[tokio::test]
    async fn similar_works_come_most_alike_first_without_the_work_itself() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, _library) = library(&files, Some(&model)).await;
        crate::embedding::run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        let tale = work_titled(&state, "A Dragon Tale").await;
        let answer = similar(&state, &tale, None).await;
        assert_eq!(answer.state, MeaningState::Ready);
        assert_eq!(answer.works.len(), TITLES.len() - 1);
        assert_eq!(answer.works[0].title, "The Dragon Returns");
        assert!(answer.works.iter().all(|work| work.id != tale));
        // The limit is honoured, and clamped to at least one work.
        assert_eq!(similar(&state, &tale, Some(3)).await.works.len(), 3);
        assert_eq!(similar(&state, &tale, Some(0)).await.works.len(), 1);

        let (code, message) = list_similar_works(
            State(state.clone()),
            HeaderMap::new(),
            AxumPath("no-such-work".to_string()),
            Query(SimilarQuery::default()),
        )
        .await
        .map(|_| ())
        .map_err(|(status, Json(body))| (status, body.error))
        .unwrap_err();
        assert_eq!(code, StatusCode::NOT_FOUND);
        assert!(message.contains("no-such-work"), "{message}");
    }
}
