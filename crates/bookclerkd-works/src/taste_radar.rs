//! The taste radar of one book: `POST /api/discover/taste/radar` says how
//! close a book lands to each part of the caller's taste.
//!
//! The axes are those of the caller's stored taste profile
//! ([`bookclerk_discover::SemanticProfile`]): their books and open wishes
//! grouped by meaning when their taste was last stored, the same profile
//! their shelves are ranked against and a search breaks ties with. A
//! book's score on an axis is its fit to that axis as the profile
//! measures it ([`bookclerk_discover::SemanticProfile::fit`]), so a book
//! scores the same here, on a shelf and in a search for one revision of
//! the profile. Nothing is measured again per request.
//!
//! A library work is read from this node's index of work vectors
//! ([`crate::work_vectors`]) and needs no model here; a work that is one
//! of the taste's own is measured against its axis without itself. A
//! store title is embedded from the fields the client sends, as a
//! candidate is; the vector a ranking stored for the same text is used
//! when there is one, and otherwise this node's model makes it and it is
//! kept in memory only.
//!
//! An axis names only works the caller may see: their own, or ones their
//! scope shows. See `docs/internals/discovery.md`, *The taste profile* and
//! *The taste radar*.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_discover::{
    embed_text, BookFit, EmbedFields, Evidence, ProfileAxis, ProfileGroup, ProfileMember,
    SemanticProfile,
};
use bookclerk_library::{
    LibraryStore, RadarBook, RadarRequest, TasteChoices, TasteImportance, VectorSpace,
    WorkPageQuery, WorkScope, VECTOR_KIND_TEXT,
};
use bookclerk_plugin_abi::BookRadarAxis;
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_meaning::{matrix, require_visible_work, unavailable, MeaningState, Standing};
use crate::library_works::{caller_scope, read_failed};
use crate::search_rerank::cosine;
use crate::work_vectors::WorkMatrix;

/// The route these errors are logged under.
const ROUTE: &str = "POST /api/discover/taste/radar";

/// How long a radar waits for the model to embed a store title. A
/// sleeping model plugin first loads the model, which takes seconds on a
/// small machine.
const EMBED_DEADLINE: Duration = Duration::from_secs(15);
pub use bookclerkd_core::taste_profiles::KeptProfile;
use bookclerkd_core::taste_profiles::WorkLine;

/// Most of the caller's own books an axis names for one book.
const AXIS_EXAMPLES: usize = 3;

/// The works of an axis nearest a book that are looked at for its
/// examples: the nearest of them the caller may see are named.
const EXAMPLE_CANDIDATES: usize = 12;

/// How many spokes of a radar show the caller's taste whatever the book:
/// the parts that weigh most in it. The rest, up to
/// [`bookclerk_discover::MAX_TASTE_AXES`], are the interests the book is
/// nearest that those do not show.
const TASTE_SPOKES: usize = 4;

/// What an axis is called for a caller who may not see the work it is
/// named after.
pub(crate) const UNNAMED_AXIS: &str = "From the library's shelves";

/// Why a radar has axes or has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RadarState {
    /// The book is placed on every axis.
    Ready,
    /// No embedding model is there for it: none is installed or its
    /// plugin is off (for a store title, on the node that answered).
    NoModel,
    /// The library, or this work, is still being embedded with the model.
    Embedding,
    /// No taste is stored for the caller yet, or their books and wishes
    /// make no axis: too few of them, or none that sit together. Also
    /// when every interest is named after a work they have not finished
    /// or rated and the book ranks by none of them and names no genre:
    /// nothing is left to draw.
    NoTaste,
    /// A taste is stored, but its profile is not one this book can be
    /// measured against: it was built for another model, is being
    /// built, or holds works the caller may no longer see. The next
    /// ranking of the caller's shelves replaces it. A book has no score
    /// meanwhile; it does not score zero.
    Rebuilding,
}

/// One of the works on an axis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct RadarExample {
    /// The work.
    #[schema(example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    work_id: String,
    /// Its title proper: the display title without the subtitle its
    /// cover edition records ("Path of Daggers", not "Path of Daggers:
    /// Book Eight of The Wheel of Time").
    #[schema(example = "The Dispossessed")]
    title: String,
    /// The subtitle taken off `title`, when the work's display title
    /// carried its cover edition's subtitle.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "An Ambiguous Utopia")]
    subtitle: Option<String>,
    /// Same-origin path of the work's cover, when it has one: the
    /// library's, or for a book it does not hold the wish's or a store's.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ")]
    cover_path: Option<String>,
    /// Whether the library holds the work where the caller may see it. A
    /// wish for a book the library does not have is not held; its page
    /// (`/books/{work_id}`) shows what the stores say of it.
    #[schema(example = true)]
    held: bool,
    /// Why the work is part of the caller's taste. `household` alone
    /// marks a work that is the library's and not the caller's own.
    evidence: Vec<Evidence>,
}

/// `title` without `subtitle` when it ends in it after a colon, as store
/// titles print it ("Path of Daggers: Book Eight of The Wheel of Time").
///
/// # Arguments
///
/// * `title` - A work's display title.
/// * `subtitle` - Its cover edition's subtitle.
///
/// # Returns
///
/// The title proper, or `None` when `title` does not end in `subtitle`
/// (the title is then shown as it is).
fn title_proper<'a>(title: &'a str, subtitle: &str) -> Option<&'a str> {
    let title = title.trim();
    let subtitle = subtitle.trim();
    if subtitle.is_empty() || title.len() <= subtitle.len() {
        return None;
    }
    let cut = title.len() - subtitle.len();
    let (head, tail) = (title.get(..cut)?, title.get(cut..)?);
    if !tail.eq_ignore_ascii_case(subtitle) {
        return None;
    }
    let head = head.trim_end().strip_suffix(':')?.trim_end();
    (!head.is_empty()).then_some(head)
}

/// Gives each axis's examples their title proper, cover and whether they
/// are held, from what the library shows the caller of each work: a work
/// their `scope` hides keeps its title, has no cover and is not held. A
/// wish for a book the library does not hold is not held either, and has
/// the cover [`unheld_covers`] finds.
///
/// # Arguments
///
/// * `state` - Where cover paths are made.
/// * `library` - The library store.
/// * `headers` - The request, whose caller's languages choose a store's cover.
/// * `scope` - The works the caller may see.
/// * `axes` - The radar's axes, their examples filled in place.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn decorate_examples(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    scope: Option<&WorkScope>,
    axes: &mut [RadarAxis],
) -> Result<(), Response> {
    let ids: Vec<String> = axes
        .iter()
        .flat_map(|axis| axis.examples.iter().map(|example| example.work_id.clone()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let rows = library
        .held_works_among(&ids, scope)
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())?;
    let cover_editions: HashMap<String, String> = rows
        .iter()
        .filter_map(|row| Some((row.work_id.clone(), row.cover_edition_id.clone()?)))
        .collect();
    let editions: Vec<String> = cover_editions.values().cloned().collect();
    let subtitles = library
        .edition_subtitles(&editions)
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())?;
    let covers: HashMap<String, Option<String>> =
        crate::library_works::summaries(state, library, None, None, rows, ROUTE)
            .await
            .map_err(IntoResponse::into_response)?
            .into_iter()
            .map(|summary| (summary.id.clone(), summary.cover_path().map(str::to_string)))
            .collect();
    let unlisted: Vec<String> = ids
        .into_iter()
        .filter(|id| !covers.contains_key(id))
        .collect();
    let wished = unheld_covers(state, library, headers, unlisted).await?;
    for example in axes.iter_mut().flat_map(|axis| axis.examples.iter_mut()) {
        example.held = covers.contains_key(&example.work_id);
        example.cover_path = covers
            .get(&example.work_id)
            .cloned()
            .flatten()
            .or_else(|| wished.get(&example.work_id).cloned());
        let subtitle = cover_editions
            .get(&example.work_id)
            .and_then(|edition| subtitles.get(edition));
        if let Some(subtitle) = subtitle {
            if let Some(proper) = title_proper(&example.title, subtitle) {
                example.title = proper.to_string();
                example.subtitle = Some(subtitle.clone());
            }
        }
    }
    Ok(())
}

/// The covers of works the library does not hold: the one an open wish for
/// the work carries, as the Wishlist shows it, else its store listings'.
///
/// # Arguments
///
/// * `state` - Where cover paths are made.
/// * `library` - The library store.
/// * `headers` - The request: a store's cover is of a recording in a
///   language its caller reads, where the work is sold in one, as on the
///   page the book opens.
/// * `ids` - The works a caller's own read of the library left out. One
///   the library holds after all is one their scope hides, and is skipped.
///
/// # Returns
///
/// Same-origin cover paths by work id; a work without one is left out.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn unheld_covers(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    mut ids: Vec<String>,
) -> Result<HashMap<String, String>, Response> {
    let failed = |err| read_failed(ROUTE, &err).into_response();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let held = library.held_works(&ids).await.map_err(failed)?;
    ids.retain(|id| !held.contains(id));
    let mut urls: HashMap<String, String> = HashMap::new();
    for wish in library
        .request_queue_for_works(&ids)
        .await
        .map_err(failed)?
    {
        if let Some(url) = wish.cover_url.filter(|url| !url.trim().is_empty()) {
            urls.entry(wish.work_id).or_insert(url);
        }
    }
    ids.retain(|id| !urls.contains_key(id));
    if !ids.is_empty() {
        let languages = crate::entity_pages::caller_languages(state, library, headers, ROUTE).await;
        let cards = bookclerk_discover::work_cards(
            library,
            &ids,
            &crate::entity_pages::storefront_ids(state).await,
            chrono::Utc::now(),
            Some(&languages),
        )
        .await
        .map_err(|err| {
            tracing::error!(error = %err, route = ROUTE, "store cards could not be read");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
                .into_response()
        })?;
        urls.extend(
            cards
                .into_iter()
                .filter_map(|(work, card)| Some((work, card.cover_url?))),
        );
    }
    Ok(urls
        .into_iter()
        .filter_map(|(work, url)| {
            let mut path = None;
            state.covers.decorate(Some(&url), &mut path);
            Some((work, path?))
        })
        .collect())
}

/// Whose works make an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AxisProvenance {
    /// Every work is the caller's own: held, finished, rated, listened to
    /// or wished for by them.
    Own,
    /// Every work is the library's and not the caller's own, blended in
    /// while they have few books of their own.
    Library,
    /// Some of each.
    Mixed,
}

/// Why a spoke is on a book's radar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RadarPick {
    /// It is one of the parts that weigh most in the caller's taste,
    /// shown on every book's radar.
    Taste,
    /// It is an interest shown for this book beside the taste's own
    /// parts: the one the book ranks by, one that carries the book's
    /// genres wherever the book sits on it (its `position` may be 0 or
    /// below, a miss), or one the book sits above 0 on.
    Book,
    /// It is a genre of the book's that no spoke drawn stands for: not an
    /// interest, so it has no examples and adds nothing
    /// to a ranking. The book sits on it in full (`position` 1); `share`
    /// is how much of the caller's taste carries the genre, often none.
    Genre,
}

/// One spoke of a radar, with the book placed on it: one of the caller's
/// fine interests, or one of the book's genres no spoke drawn stands
/// for (`picked` `genre`).
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct RadarAxis {
    /// What identifies the spoke: the interest's `ax_` id, stable across
    /// revisions of the caller's profile while the interest keeps it, or
    /// for a genre spoke `genre:` and the genre's path in lower case.
    #[schema(example = "ax_3f9c1d2e4a")]
    id: String,
    /// The same as `id`: the fine interest whose numbers are given.
    #[schema(example = "ax_3f9c1d2e4a")]
    interest: String,
    /// What that interest is called, as My Taste names it: the same as
    /// `name`.
    #[schema(example = "Cosy mysteries")]
    interest_name: String,
    /// How many fine interests the spoke is: 1, or 0 for a genre spoke.
    #[schema(example = 1)]
    interests: usize,
    /// What the axis's works have in common and the caller's other works
    /// lack: a genre, a series, a phrase their descriptions share, or
    /// "Like" and the title of the work at its middle, or the name the
    /// caller gave the axis on their My Taste page. A caller who may not
    /// see the work it is named after gets a name that does not carry its
    /// title.
    #[schema(example = "Science Fiction")]
    pub(crate) name: String,
    /// How well the book fits the axis, 0 to 1: 0 is no closer than
    /// books that have nothing to do with it, 1 as close as the axis's
    /// own works sit to each other. A low score says little similarity
    /// was found, not that the caller would dislike the book.
    #[schema(example = 0.72)]
    score: f32,
    /// Where the book sits on the axis's scale before `score` clamps it
    /// to 0 to 1: 0 where a fit starts, 1 as close as the axis's own
    /// works, below 0 the further the book's closeness falls below where
    /// a fit starts. What the radar draws the book's shape with, so
    /// a book that fits one axis still shows which of the others it leans
    /// towards; nothing is ranked by it. On a spoke it is lifted by half
    /// the share of the interest's weight that carries the book's genres,
    /// so a book filed with the interest's works moves out along it even
    /// where its text reads unlike them. 1 on a genre spoke.
    #[schema(example = -0.35)]
    position: f32,
    /// What the caller asked of the axis, as the factor a ranking applies:
    /// 0.5 for less, 1 for usual, 1.5 for more.
    #[schema(example = 1.0)]
    importance_factor: f32,
    /// What the axis adds to the book's place on the caller's shelves:
    /// `score` times the axis's pull (half, and half of its strength)
    /// times `importance_factor`, so from 0 to 1.5. A ranking takes the
    /// largest over the axes (`ranked_by`); `score` alone is the raw fit.
    #[schema(example = 0.61)]
    contribution: f32,
    /// How much the axis weighs in the caller's taste when shelves are
    /// ranked, 0 to 1: 1 for the axis whose works weigh most. A property
    /// of the caller's taste, not of the book: a book that fits an axis
    /// in full need not reach its strength, and the two together are no
    /// measure of a match.
    #[schema(example = 0.82)]
    pub(crate) strength: f32,
    /// How much of the caller's taste the spoke carries: the square root
    /// of the interest's part of the taste over the heaviest interest's,
    /// so the heaviest interest is 1. Each of the caller's works counts in
    /// full in the interest it belongs to and is lent a little to the
    /// others that carry its genres, and an interest's
    /// part is the sum of those shares by the works' weights. It grows
    /// with the spoke's books, where `strength` is how much each weighs
    /// on average; the radar draws and words the taste's shape from it. A
    /// property of the taste, not of the book, except on a genre spoke
    /// (`picked` `genre`): there it is the weight of the caller's works
    /// that carry the genre, leaving out the book itself, so the book
    /// shown can change it; it may pass 1 where those works outweigh the
    /// heaviest interest.
    #[schema(example = 0.71)]
    pub(crate) share: f32,
    /// How much of the book the spoke carries, on the same scale as
    /// `share` so the two compare directly: the book is shared out over
    /// the caller's interests by how well it fits each (its position with
    /// the genre lift, from 0 to 1, cubed) and over its genre spokes (1
    /// each), and its part here goes through the transform the taste's
    /// does (over the heaviest interest's part of the whole taste, square
    /// root), then drawn with as much area as the taste's `share` over
    /// the spokes drawn and times how near the book comes to the taste at
    /// all (its highest lifted position, 0 to 1), so a book unlike the
    /// taste draws small. A book that is all of one interest reaches past a taste
    /// that is partly of it; one that fits nothing is 0 on every spoke.
    /// At most 1, the rim.
    #[schema(example = 0.9)]
    pub(crate) book_share: f32,
    /// How far the axis can be trusted as a lasting interest, 0 to below
    /// 1: two equally weighted works give 0.5 and eight give 0.8. Told to
    /// the reader; it does not change the score.
    #[schema(example = 0.8)]
    confidence: f32,
    /// How many books and wishes make the axis, over all of its
    /// interests.
    #[schema(example = 9)]
    books: usize,
    /// Whose works make the axis.
    provenance: AxisProvenance,
    /// The works of `interest` nearest the book asked about that the
    /// caller may see, nearest first, without that book itself.
    examples: Vec<RadarExample>,
    /// Why the spoke is on this radar: `taste` for the parts that weigh
    /// most in the caller's taste, on every book's radar; `book` for an
    /// interest shown for this book that those do not show (the one it
    /// ranks by, one carrying its genres even where it misses, or one it
    /// sits above 0 on); `genre` for a genre of the book's no spoke drawn
    /// stands for.
    pub(crate) picked: RadarPick,
}

/// Answer of `POST /api/discover/taste/radar`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TasteRadar {
    /// `ready` when `axes` places the book; otherwise why it is empty.
    pub(crate) state: RadarState,
    /// The revision of the caller's taste profile the book was measured
    /// against. A book's scores are the same wherever they are shown
    /// while this stays, for the same request: a work known by its title
    /// alone may be measured by the listing text sent with it, so its id
    /// sent alone can score otherwise. Absent unless `state` is `ready`.
    #[schema(example = "9f2c4e6a8b0d1f35")]
    profile_revision: Option<String>,
    /// One to six spokes, each one interest or one of the book's genres.
    /// Four show the parts that weigh most in the caller's taste
    /// (`picked` `taste`): its broad groups shared out by weight, each
    /// group's spokes its interests that carry the book's genres first,
    /// then its heaviest. Then what the book is that those leave out
    /// (`picked` `book`): the interest it ranks by, interests that carry
    /// its genres wherever the book sits on them; up to two of its genres
    /// no spoke drawn stands for (`picked` `genre`); then interests where
    /// its `position` is above 0. An
    /// interest named after one work is a spoke only while the caller
    /// finished or rated that work, or when it is the one the book ranks
    /// by (`ranked_by` always names a spoke). Spokes of one broad group sit
    /// together, the heaviest group's first, genre spokes last. Empty
    /// unless `state` is `ready`.
    pub(crate) axes: Vec<RadarAxis>,
    /// The id of the axis the book ranks by on the caller's shelves: the
    /// one of the largest `contribution`, which need not be the one of
    /// the largest `score`. Absent when the book fits no axis.
    #[schema(example = "ax_3f9c1d2e4a")]
    ranked_by: Option<String>,
}

impl TasteRadar {
    /// A radar without axes, for `state`.
    fn empty(state: RadarState) -> Json<Self> {
        Json(Self {
            state,
            profile_revision: None,
            axes: Vec::new(),
            ranked_by: None,
        })
    }
}

/// `profile` with the titles of its works, from the cache when the
/// subject's profile of this revision was last read against `matrix`.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the works are read from.
/// * `subject_key` - Whose profile it is.
/// * `choices` - What the subject set for its axes, which weighs them;
///   `None` keeps the profile as stored.
/// * `profile` - The stored profile.
/// * `matrix` - The vectors to read it against.
///
/// # Errors
///
/// A 500 when the works cannot be read.
async fn kept_profile(
    state: &AppState,
    library: &LibraryStore,
    subject_key: String,
    choices: Option<&TasteChoices>,
    profile: &SemanticProfile,
    matrix: &Arc<WorkMatrix>,
) -> Result<Arc<KeptProfile>, Response> {
    let cache = &state.work_vectors.radars;
    let weighing = choices.map(weighing_key);
    let kept = || cache.get(&subject_key, weighing.as_deref(), &profile.revision, matrix);
    if let Some(kept) = kept().await {
        return Ok(kept);
    }
    // The lists of one page ask at once: the first reads, the rest wait.
    let reading = cache.reading(&subject_key);
    let _reading = reading.lock().await;
    if let Some(kept) = kept().await {
        return Ok(kept);
    }
    let profile = match choices {
        Some(choices) => profile.clone().weighing_choices(choices),
        None => profile.clone(),
    };
    let earlier = cache.lines(&subject_key, &profile.revision).await;
    let mut lines: HashMap<String, WorkLine> = HashMap::new();
    let mut ids: Vec<String> = Vec::new();
    for member in profile.axes.iter().flat_map(|axis| axis.members.iter()) {
        let id = &member.work_id;
        let Some(stamp) = matrix.stamp_of(id) else {
            continue;
        };
        let same = earlier
            .as_ref()
            .and_then(|earlier| earlier.get(id))
            .filter(|line| line.stamp == stamp);
        match same {
            Some(line) => {
                lines.insert(id.clone(), line.clone());
            }
            None => ids.push(id.clone()),
        }
    }
    if !ids.is_empty() {
        let works = library
            .works_by_ids(&ids)
            .await
            .map_err(|err| read_failed(ROUTE, &err).into_response())?;
        let listed: Vec<bookclerk_library::WorkRecord> = works.values().cloned().collect();
        let wished = wish_texts(library, &listed).await?;
        for (id, work) in works {
            let Some(stamp) = matrix.stamp_of(&id) else {
                continue;
            };
            // Read as the profile was named: a work only a wish names
            // carries the wish's genres.
            let line = bookclerk_discover::AxisBook::of_wished(&work, wished.get(&id), 1.0).genres;
            let line = line.as_deref().unwrap_or_default();
            let genres = bookclerk_discover::genre_paths(line);
            let narrowest = if genres.is_empty() {
                Vec::new()
            } else {
                bookclerk_discover::narrowest_genres(line)
                    .iter()
                    .map(bookclerk_discover::GenreRung::path)
                    .collect()
            };
            let stamp = stamp.to_owned();
            lines.insert(
                id,
                WorkLine {
                    stamp,
                    title: work.title,
                    genres,
                    narrowest,
                },
            );
        }
        cache
            .keep_lines(&subject_key, &profile.revision, lines.clone())
            .await;
    }
    let mut titles = HashMap::with_capacity(lines.len());
    let mut genres = HashMap::with_capacity(lines.len());
    let mut narrowest = HashMap::with_capacity(lines.len());
    for (id, line) in lines {
        if !line.genres.is_empty() {
            genres.insert(id.clone(), line.genres);
            narrowest.insert(id.clone(), line.narrowest);
        }
        titles.insert(id, line.title);
    }
    let kept = Arc::new(KeptProfile {
        subject: subject_key,
        weighing,
        matrix: Arc::clone(matrix),
        profile,
        titles,
        work_fits: std::sync::OnceLock::new(),
        genres,
        narrowest,
        taste_parts: std::sync::OnceLock::new(),
    });
    cache.put(Arc::clone(&kept)).await;
    Ok(kept)
}

/// What each open wish for one of `works` knows of its book, by work id,
/// and for a work with no synopsis from either, what its store listings
/// say ([`bookclerk_discover::fill_from_listings`]): what a profile is
/// named and a work embedded from where the work has none of it. Only the
/// wishes and listings of those works are read.
///
/// # Errors
///
/// A 500 when those wishes or listings cannot be read.
async fn wish_texts(
    library: &LibraryStore,
    works: &[bookclerk_library::WorkRecord],
) -> Result<HashMap<String, bookclerk_discover::WishText>, Response> {
    let ids: Vec<String> = works.iter().map(|work| work.id.clone()).collect();
    let mut wished: HashMap<String, bookclerk_discover::WishText> = library
        .request_queue_for_works(&ids)
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())?
        .iter()
        .map(|entry| {
            (
                entry.work_id.clone(),
                bookclerk_discover::WishText::of(entry),
            )
        })
        .collect();
    bookclerk_discover::fill_from_listings(library, works, &mut wished)
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())?;
    Ok(wished)
}

/// The caller's taste profile and scope, for a route that shows how well
/// books match the taste.
///
/// # Returns
///
/// No profile when [`taste_in_scope`] gives none, or the scope cannot be
/// read: the list then shows no match.
#[doc(hidden)]
pub async fn caller_taste(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
) -> (Option<Arc<KeptProfile>>, Option<WorkScope>) {
    /// The route these reads are logged under.
    const ROUTE: &str = "the caller's taste";
    let Ok(scope) = caller_scope(state, library, headers, ROUTE).await else {
        return (None, None);
    };
    let taste = taste_in_scope(state, library, headers, scope.as_ref(), ROUTE).await;
    (taste, scope)
}

/// The profile of [`caller_taste`] alone.
#[cfg(test)]
pub(crate) async fn caller_profile(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
) -> Option<Arc<KeptProfile>> {
    caller_taste(state, library, headers).await.0
}

/// The caller's taste profile, for a route that has read their scope and
/// orders by the taste or shows how well books match it.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the taste is stored in.
/// * `headers` - The request's, which say who the caller is.
/// * `scope` - What the caller may see ([`caller_scope`]).
/// * `route` - The route the reads are logged under.
///
/// # Returns
///
/// `None` when the caller has no stored profile or it has no axes, no
/// model's vectors serve the library, the profile is of another space
/// than the library is read in, or anything fails on the way: a search is
/// then ordered without the taste.
#[doc(hidden)]
pub async fn taste_in_scope(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    scope: Option<&WorkScope>,
    route: &str,
) -> Option<Arc<KeptProfile>> {
    let (subject_key, _) = crate::auth::prefs_subject_for_caller(state, headers)
        .await
        .ok()?;
    // A key that names no subject orders by no taste.
    let subject = crate::auth::discover_subject(&subject_key).ok()?;
    subject_taste(state, library, subject_key, &subject, scope, route)
        .await
        .map(|(taste, _)| taste)
}

/// One patron's scoped profile and axis choices for a plugin match.
///
/// # Arguments
///
/// * `patron` - Whose.
/// * `scope` - What they may see.
/// * `route` - The name the reads are logged under.
pub(crate) async fn patron_taste(
    state: &AppState,
    library: &LibraryStore,
    patron: i64,
    scope: Option<&WorkScope>,
    route: &str,
) -> Option<(Arc<KeptProfile>, TasteChoices)> {
    let subject_key = bookclerk_library::models::user_prefs_key(patron);
    let subject = bookclerk_library::DiscoverSubject::User(patron);
    subject_taste(state, library, subject_key, &subject, scope, route).await
}

/// The taste profile stored for `subject`, whose preferences key is
/// `subject_key` ([`taste_in_scope`]).
async fn subject_taste(
    state: &AppState,
    library: &LibraryStore,
    subject_key: String,
    subject: &bookclerk_library::DiscoverSubject,
    scope: Option<&WorkScope>,
    route: &str,
) -> Option<(Arc<KeptProfile>, TasteChoices)> {
    // A list waits for these, so the reads that do not need one another
    // are made together.
    let (stored, standing, choices) = tokio::join!(
        stored_taste(state, library, subject),
        Standing::read(state, library, route),
        library.taste_weights(subject),
    );
    let stored = stored.ok().flatten()?;
    let profile = stored
        .profile
        .as_ref()
        .filter(|profile| !profile.axes.is_empty())?;
    let standing = standing.ok()?;
    if standing.similar() != MeaningState::Ready || !profile.serves(&standing.reading) {
        return None;
    }
    let (visible, matrix) = tokio::join!(
        shows_only_visible(library, scope, profile),
        matrix(state, library, &standing.reading, route),
    );
    if !visible.ok()? {
        crate::my_taste::rebuild(state, subject).await;
        return None;
    }
    // The taste as the caller weighed it, as their shelves are ranked by.
    let choices = choices.ok()?;
    let kept = kept_profile(
        state,
        library,
        subject_key,
        Some(&choices),
        profile,
        &matrix.ok()?,
    )
    .await
    .ok()?;
    Some((kept, choices))
}

/// The profile stored with `subject`'s taste
/// ([`bookclerk_discover::stored_profile`]), read again only when the
/// subject's taste was built again: it is a large document whose digest is
/// checked on every decode, and every list of a page asks for it.
///
/// # Errors
///
/// Returns the library read error.
async fn stored_taste(
    state: &AppState,
    library: &LibraryStore,
    subject: &bookclerk_library::DiscoverSubject,
) -> anyhow::Result<Option<Arc<bookclerk_discover::StoredProfile>>> {
    let cache = &state.work_vectors.radars;
    let Some(generation) = library.active_taste_generation(subject).await? else {
        return Ok(None);
    };
    if let Some(stored) = cache.stored(&generation).await {
        return Ok(Some(stored));
    }
    let Some(stored) = bookclerk_discover::stored_profile(library, subject).await? else {
        return Ok(None);
    };
    // A taste built between the two reads is kept under the generation
    // before it, which no pointer names again.
    let stored = Arc::new(stored);
    cache.keep_stored(generation, Arc::clone(&stored)).await;
    Ok(Some(stored))
}

/// Names how `choices` weigh a profile's axes: each axis whose importance
/// is not the usual one, with its factor, in axis id order. Two sets of
/// choices with the same key weigh a profile the same.
fn weighing_key(choices: &TasteChoices) -> String {
    choices
        .axes
        .iter()
        .filter(|choice| choice.importance != TasteImportance::Usual)
        .map(|choice| format!("{}={}", choice.axis_id.as_str(), choice.importance.factor()))
        .collect::<Vec<_>>()
        .join(",")
}

/// The vector of the store title in `request` in `space`, the space of
/// the caller's profile.
///
/// The text is the one a candidate is embedded from. The vector kept in
/// memory for it is used first, then the one a ranking stored for the
/// same text, so a title on a shelf is measured here from the very
/// vector it was ranked with. Only a text never embedded is given to
/// this node's model, when its space is `space`.
///
/// # Returns
///
/// The vector, or the state that says why there is none.
///
/// # Errors
///
/// A 500 when the stored vectors cannot be read; a 503 when the model did
/// not answer in time.
async fn title_vector(
    state: &AppState,
    library: &LibraryStore,
    standing: &Standing,
    space: &VectorSpace,
    request: &RadarRequest,
) -> Result<Result<Arc<Vec<f32>>, RadarState>, Response> {
    let title = request.title.as_deref().map(str::trim).unwrap_or_default();
    let text = embed_text(&EmbedFields {
        title,
        authors: request.authors.as_deref(),
        series: request.series.as_deref(),
        genres: request.genres.as_deref(),
        description: request.description.as_deref(),
    });
    let texts = [text];
    if let Some(Some(vector)) = state
        .work_vectors
        .cached_hits(space, &texts)
        .await
        .into_iter()
        .next()
    {
        return Ok(Ok(vector));
    }
    let hash = bookclerk_discover::text_hash(&texts[0]);
    let stored = library
        .vectors(VECTOR_KIND_TEXT, space, std::slice::from_ref(&hash))
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())?
        .remove(&hash)
        .map(|bytes| bookclerk_discover::bytes_to_vector(&bytes));
    let vector = match stored {
        Some(vector) => Arc::new(vector),
        None => {
            let model = match &standing.model {
                Some(model) if model.vector_space().same_as(space) => model,
                // The model here is newer than the profile: the profile
                // is built again once the library is embedded with it.
                Some(_) => return Ok(Err(RadarState::Rebuilding)),
                None => return Ok(Err(RadarState::NoModel)),
            };
            model
                .embed_documents(&texts, EMBED_DEADLINE)
                .await
                .ok()
                .and_then(|vectors| vectors.into_iter().next())
                .map(Arc::new)
                .ok_or_else(|| {
                    tracing::warn!("{ROUTE}: the model did not embed the title");
                    unavailable("the embedding model did not answer; try again shortly")
                        .into_response()
                })?
        }
    };
    let [text] = texts;
    state
        .work_vectors
        .cache_hits(space, vec![(text, Arc::clone(&vector))])
        .await;
    Ok(Ok(vector))
}

/// Whether a work is the caller's own on their profile: anything but a
/// work blended in from the library.
fn is_own(member: &ProfileMember) -> bool {
    member
        .evidence
        .iter()
        .any(|kind| !matches!(kind, Evidence::Household))
}

/// Whether the caller wished for the work themselves. A wish for a work
/// nobody holds is theirs to see, since they wrote it and no scope can
/// judge it ([`hidden_members`]).
pub(crate) fn is_own_wish(member: &ProfileMember) -> bool {
    member.evidence.contains(&Evidence::Wished)
}

/// Whether `profile` holds `work_id` as a wish of the caller's own, on an
/// axis or unplaced.
fn wishes_for(profile: &SemanticProfile, work_id: &str) -> bool {
    profile
        .axes
        .iter()
        .flat_map(|axis| axis.members.iter())
        .chain(profile.unplaced.iter())
        .any(|member| member.work_id == work_id && is_own_wish(member))
}

/// Whether `subject` has an open wish for `work_id` and nobody holds it:
/// a wish made since the stored profile, which holds only works with a
/// vector, so not on it yet. As for the profile, the operator's wishes are
/// the household's and anyone else's are those of their own identities. A
/// wish for a held work is judged by the scope like the work.
///
/// # Errors
///
/// Returns the library read error.
async fn open_wish_for_unheld(
    library: &LibraryStore,
    subject: &bookclerk_library::DiscoverSubject,
    work_id: &str,
) -> bookclerk_library::Result<bool> {
    use bookclerk_library::DiscoverSubject;
    let identities: Option<HashSet<i64>> = match subject {
        DiscoverSubject::Operator => None,
        DiscoverSubject::User(user_id) => Some(
            library
                .list_portal_identities_for_user(*user_id)
                .await?
                .iter()
                .map(|identity| identity.id)
                .collect(),
        ),
        DiscoverSubject::Portal(id) => Some(
            library
                .get_portal_identity_by_id(*id)
                .await?
                .iter()
                .map(|identity| identity.id)
                .collect(),
        ),
    };
    let wished = library
        .list_title_requests(Some(bookclerk_library::RequestStatus::Open))
        .await?
        .iter()
        .filter(|wish| wish.work_id == work_id)
        .any(|wish| {
            identities.as_ref().is_none_or(|own| {
                wish.identity_id
                    .is_some_and(|identity| own.contains(&identity))
            })
        });
    Ok(wished && library.held_works(&[work_id.to_string()]).await?.is_empty())
}

/// Whose works make `axis`.
pub(crate) fn provenance(axis: &ProfileAxis) -> AxisProvenance {
    provenance_of(&axis.members)
}

/// Whose works `members` are; none count as the caller's own.
fn provenance_of<'a>(members: impl IntoIterator<Item = &'a ProfileMember>) -> AxisProvenance {
    let (mut own, mut all) = (0_usize, 0_usize);
    for member in members {
        all += 1;
        own += usize::from(is_own(member));
    }
    if own == all {
        AxisProvenance::Own
    } else if own == 0 {
        AxisProvenance::Library
    } else {
        AxisProvenance::Mixed
    }
}

/// The works of each axis that may be named as examples for `book`: the
/// [`EXAMPLE_CANDIDATES`] nearest it with a title here, nearest first,
/// without the book itself.
fn example_candidates<'a>(
    kept: &'a KeptProfile,
    book: &[f32],
    work_id: Option<&str>,
) -> Vec<Vec<&'a ProfileMember>> {
    kept.profile
        .axes
        .iter()
        .map(|axis| {
            let mut nearest: Vec<(f32, &ProfileMember)> = axis
                .members
                .iter()
                .filter(|member| Some(member.work_id.as_str()) != work_id)
                .filter(|member| kept.titles.contains_key(&member.work_id))
                .filter_map(|member| {
                    let vector = kept.matrix.vector_of(&member.work_id)?;
                    Some((cosine(book, vector), member))
                })
                .collect();
            nearest.sort_by(|a, b| {
                b.0.total_cmp(&a.0)
                    .then_with(|| a.1.work_id.cmp(&b.1.work_id))
            });
            nearest
                .into_iter()
                .take(EXAMPLE_CANDIDATES)
                .map(|(_, member)| member)
                .collect()
        })
        .collect()
}

/// The works among `ids` the caller's `scope` hides.
///
/// A work held by nobody (a wish) has no row to be shown or hidden by, so
/// it counts as hidden here; the caller's own wishes are let through by
/// the caller of this function.
///
/// # Errors
///
/// A 500 when the works cannot be read.
pub(crate) async fn hidden_works(
    library: &LibraryStore,
    scope: &WorkScope,
    ids: Vec<String>,
) -> Result<HashSet<String>, Response> {
    library
        .works_hidden_by(scope, ids)
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())
}

/// The works of `members` hidden from a caller whose reads are made in
/// `scope`: those the scope hides, without the caller's own wishes for
/// works nobody holds.
///
/// A wish for a book the library does not have has no row a scope could
/// show or hide, and the caller wrote it, so it is theirs to see. A
/// wished work the library holds is judged by the scope like any other:
/// a rule that hides the book hides it in their taste too, as a taste
/// built now leaves it out.
///
/// # Errors
///
/// A 500 when the works cannot be read.
pub(crate) async fn hidden_members<'a>(
    library: &LibraryStore,
    scope: &WorkScope,
    members: impl IntoIterator<Item = &'a ProfileMember>,
) -> Result<HashSet<String>, Response> {
    let members: Vec<&ProfileMember> = members.into_iter().collect();
    let mut ids: Vec<String> = members
        .iter()
        .map(|member| member.work_id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let mut hidden = hidden_works(library, scope, ids).await?;
    let mut wished: Vec<String> = members
        .iter()
        .filter(|member| is_own_wish(member) && hidden.contains(&member.work_id))
        .map(|member| member.work_id.clone())
        .collect();
    wished.sort();
    wished.dedup();
    if wished.is_empty() {
        return Ok(hidden);
    }
    let held: HashSet<String> = library
        .library_works_by_ids(&wished, &WorkPageQuery::default())
        .await
        .map_err(|err| read_failed(ROUTE, &err).into_response())?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
    hidden.retain(|id| held.contains(id) || !wished.contains(id));
    Ok(hidden)
}

/// Whether `profile` may be shown to a caller whose reads are made in
/// `scope`: every work in it, on an axis or unplaced, is one the scope
/// lets them see, or a wish of their own for a work nobody holds
/// ([`hidden_members`]).
///
/// A profile is a summary of its works: its axes, names, strengths,
/// support, confidence and every fit read against it come from all of
/// them, so a profile holding one work the caller may not see is not
/// shown at all rather than shown with that work's title taken out (see
/// `docs/internals/discovery.md#what-a-taste-may-show`). The check is made
/// on every read, against the scope and the works as they are now, so a
/// scope narrowed or a work retagged since the profile was built takes
/// effect at once.
///
/// # Errors
///
/// A 500 when the works cannot be read: the caller sees no taste.
pub(crate) async fn shows_only_visible(
    library: &LibraryStore,
    scope: Option<&WorkScope>,
    profile: &SemanticProfile,
) -> Result<bool, Response> {
    let Some(scope) = scope else {
        return Ok(true);
    };
    let members = profile
        .axes
        .iter()
        .flat_map(|axis| axis.members.iter())
        .chain(profile.unplaced.iter());
    Ok(hidden_members(library, scope, members).await?.is_empty())
}

/// The axis a book placed on `axes` ranks by: the one of the largest
/// contribution above zero, the first of equals, as
/// [`bookclerk_discover::BookFit::best_axis`] picks it.
fn ranked_by(axes: &[RadarAxis]) -> Option<String> {
    axes.iter()
        .enumerate()
        .filter(|(_, axis)| axis.contribution > 0.0)
        .max_by(|a, b| {
            a.1.contribution
                .total_cmp(&b.1.contribution)
                .then(b.0.cmp(&a.0))
        })
        .map(|(_, axis)| axis.id.clone())
}

/// What a profile calls `group` for a caller: its name, unless it is
/// named after a work `may_see` refuses.
///
/// # Arguments
///
/// * `profile` - The profile the group is of.
/// * `group` - One of its broad groups.
/// * `hidden` - The works the caller may not see.
pub(crate) fn group_name(
    profile: &SemanticProfile,
    group: &ProfileGroup,
    hidden: &HashSet<String>,
) -> String {
    let hidden_after = group.named_after.as_ref().is_some_and(|work| {
        group
            .axes
            .iter()
            .filter_map(|at| profile.axes.get(*at))
            .flat_map(|axis| axis.members.iter())
            .find(|member| &member.work_id == work)
            .map_or(hidden.contains(work), |member| {
                !is_own_wish(member) && hidden.contains(work)
            })
    });
    if hidden_after {
        UNNAMED_AXIS.to_string()
    } else {
        group.name.clone()
    }
}

/// The axes with a book placed on each.
///
/// # Arguments
///
/// * `kept` - The caller's profile.
/// * `fit` - The book's fit to it.
/// * `candidates` - The works each axis may name ([`example_candidates`]).
/// * `hidden` - The works the caller may not see.
/// * `names` - The caller's own names for axes, by axis id.
/// * `weighed` - The same profile weighed by the caller's choices, as
///   their shelves read it.
fn placed(
    kept: &KeptProfile,
    fit: &BookFit,
    candidates: &[Vec<&ProfileMember>],
    hidden: &HashSet<String>,
    names: &HashMap<&str, &str>,
    weighed: &SemanticProfile,
) -> Vec<RadarAxis> {
    let may_see = |member: &ProfileMember| is_own_wish(member) || !hidden.contains(&member.work_id);
    let shares = kept.profile.axis_shares();
    kept.profile
        .axes
        .iter()
        .zip(&fit.axes)
        .zip(candidates)
        .zip(&weighed.axes)
        .zip(shares)
        .map(|((((axis, fit), candidates), weighed), share)| {
            // A name that carries one work's title is shown only to a
            // caller who may see that work.
            let named_after_hidden = axis.named_after.as_ref().is_some_and(|work| {
                axis.members
                    .iter()
                    .find(|member| &member.work_id == work)
                    .map_or(hidden.contains(work), |member| !may_see(member))
            });
            let name = match names.get(axis.id.as_str()) {
                Some(own) => (*own).to_string(),
                None if named_after_hidden => UNNAMED_AXIS.to_string(),
                None => axis.name.clone(),
            };
            RadarAxis {
                id: axis.id.clone(),
                interest: axis.id.clone(),
                interest_name: name.clone(),
                interests: 1,
                name,
                score: fit.fit,
                position: axis.scale().position(fit.closeness),
                importance_factor: weighed.importance,
                contribution: fit.fit * weighed.pull(),
                strength: axis.strength,
                share,
                book_share: 0.0,
                confidence: axis.confidence(),
                books: axis.support(),
                provenance: provenance(axis),
                examples: candidates
                    .iter()
                    .filter(|member| may_see(member))
                    .take(AXIS_EXAMPLES)
                    .filter_map(|member| {
                        Some(RadarExample {
                            work_id: member.work_id.clone(),
                            title: kept.titles.get(&member.work_id)?.clone(),
                            subtitle: None,
                            cover_path: None,
                            held: false,
                            evidence: member.evidence.clone(),
                        })
                    })
                    .collect(),
                picked: RadarPick::Taste,
            }
        })
        .collect()
}

/// How many of `slots` spokes each broad group gets, by its weight: each
/// its whole share rounded down, then one each to the largest remainders
/// (the heavier of equals), never more than it has interests.
///
/// # Arguments
///
/// * `masses` - Each group's weight, heaviest first.
/// * `caps` - How many interests each group has.
/// * `slots` - How many spokes to share out.
///
/// # Returns
///
/// The spokes of each group, in the order of `masses`.
fn taste_slots(masses: &[f64], caps: &[usize], slots: usize) -> Vec<usize> {
    /// A count as a float; counts here are a handful.
    fn count(n: usize) -> f64 {
        f64::from(u32::try_from(n).unwrap_or(u32::MAX))
    }
    let mut given = vec![0_usize; masses.len()];
    let total: f64 = masses.iter().map(|mass| mass.max(0.0)).sum();
    if total <= 0.0 {
        return given;
    }
    let mut left = slots.min(caps.iter().sum());
    let quota = |at: usize| masses[at].max(0.0) / total * count(slots);
    for (at, given) in given.iter_mut().enumerate() {
        let whole = (0..=slots)
            .take_while(|k| count(*k) <= quota(at))
            .last()
            .unwrap_or(0);
        *given = whole.min(caps[at]).min(left);
        left -= *given;
    }
    while left > 0 {
        let next = (0..masses.len())
            .filter(|at| given[*at] < caps[*at])
            .max_by(|a, b| {
                let over = |at: usize| quota(at) - count(given[at]);
                over(*a).total_cmp(&over(*b)).then(b.cmp(a))
            });
        let Some(next) = next else { break };
        given[next] += 1;
        left -= 1;
    }
    given
}

/// The least share of an interest's weight that must carry a genre for
/// the interest to stand for it on a radar, as (numerator, denominator).
const CARRIES_GENRE: (f64, f64) = (1.0, 3.0);

/// How many times its share of the whole taste a genre's share of an
/// interest must be for the interest to stand for it.
const GENRE_LIFT: f64 = 2.0;

/// Most spokes a radar gives to genres of the book that no interest of
/// the caller's stands for.
const GENRE_SPOKES: usize = 2;

/// How far a shared genre moves the book out along an interest's spoke:
/// this times the share of the interest's weight that carries the book's
/// genre, added to where its text places it. An interest all of whose
/// works carry the book's genre lifts it half the way from where a fit
/// starts to the interest's own works, so a book filed with a reader's
/// books but described unlike them does not sit at the centre.
const GENRE_BLEND: f32 = 0.5;

/// Where a book or work is drawn on an interest, from 0 to 1: its text's
/// `position` there lifted by [`GENRE_BLEND`] times the share of the
/// interest that carries its genres, inside the scale. A book's or a
/// work's part of the interest is [`spread`] of this over its sum across them.
fn blended(position: f32, carried: f64) -> f64 {
    #[allow(clippy::cast_possible_truncation)] // A share is 0 to 1.
    let lift = GENRE_BLEND * carried as f32;
    f64::from((position + lift).clamp(0.0, 1.0))
}

/// How sharply a book (or a work of the taste) is shared out over the
/// interests: each takes its [`blended`] position to this power, so the
/// interests a book is nearest hold most of it and the many it is only
/// somewhat like hold little, as a reader would file it.
const SPREAD_POWER: i32 = 3;

/// A [`blended`] position as the weight it shares a book out by
/// ([`SPREAD_POWER`]).
fn spread(blended: f64) -> f64 {
    blended.clamp(0.0, 1.0).powi(SPREAD_POWER)
}

/// What a book's drawn shares are multiplied by so that, over the spokes
/// drawn, its shape covers as much as the taste's (a radar's area grows
/// with the square of its spokes): the square root of the taste's sum of
/// squares over the book's, or 0 where the book has none. A book that is
/// all of one interest then reaches past the taste there by the square
/// root of how many spokes the taste spreads over, not by all of them.
fn same_area(book: impl Iterator<Item = f32>, taste: impl Iterator<Item = f32>) -> f32 {
    let book: f32 = book.map(|value| value * value).sum();
    let taste: f32 = taste.map(|value| value * value).sum();
    if book > 0.0 {
        (taste / book).sqrt()
    } else {
        0.0
    }
}

/// How near a book comes to the taste at all: its highest [`blended`]
/// position among `positions`, between 0 and 1.
fn closest(positions: &[f64]) -> f64 {
    positions
        .iter()
        .copied()
        .fold(0.0_f64, f64::max)
        .clamp(0.0, 1.0)
}

/// The weight of works carrying each genre path: in each of a profile's
/// interests and in the whole taste (each work once), with the totals,
/// read once so a work's genre lift is a lookup.
struct GenreWeights {
    /// Each interest's weight carrying each path, in axis order.
    axes: Vec<HashMap<String, f64>>,
    /// Each interest's whole weight, in axis order.
    axis_totals: Vec<f64>,
    /// The whole taste's weight carrying each path.
    taste: HashMap<String, f64>,
    /// The whole taste's weight.
    taste_total: f64,
}

impl GenreWeights {
    /// Reads `profile`'s works' genre paths from `works`, leaving out
    /// `skip` (the book being drawn, so it does not lift itself).
    fn of(
        profile: &SemanticProfile,
        works: &HashMap<String, Vec<String>>,
        skip: Option<&str>,
    ) -> Self {
        let mut axes = Vec::with_capacity(profile.axes.len());
        let mut axis_totals = Vec::with_capacity(profile.axes.len());
        let mut taste: HashMap<String, f64> = HashMap::new();
        let mut taste_total = 0.0_f64;
        let mut seen: HashSet<&str> = HashSet::new();
        for axis in &profile.axes {
            let mut carried: HashMap<String, f64> = HashMap::new();
            let mut total = 0.0_f64;
            for member in axis
                .members
                .iter()
                .filter(|member| skip != Some(member.work_id.as_str()))
            {
                let weight = member.weight.max(0.0);
                total += weight;
                let paths = works.get(&member.work_id);
                let first = seen.insert(member.work_id.as_str());
                if first {
                    taste_total += weight;
                }
                for path in paths.into_iter().flatten() {
                    *carried.entry(path.clone()).or_default() += weight;
                    if first {
                        *taste.entry(path.clone()).or_default() += weight;
                    }
                }
            }
            axes.push(carried);
            axis_totals.push(total);
        }
        Self {
            axes,
            axis_totals,
            taste,
            taste_total,
        }
    }

    /// How much interest `at` stands for any of `paths`, as
    /// [`SpokeGenres::stands_for`] reads it: the largest share of its
    /// weight carrying one of them that is at least [`CARRIES_GENRE`] and
    /// [`GENRE_LIFT`] times the path's share of the whole taste; 0 when
    /// none is.
    fn carried(&self, at: usize, paths: &[String]) -> f64 {
        let (Some(carried), Some(total)) = (self.axes.get(at), self.axis_totals.get(at)) else {
            return 0.0;
        };
        if *total <= 0.0 {
            return 0.0;
        }
        paths
            .iter()
            .map(|path| {
                let share = carried.get(path).copied().unwrap_or(0.0) / total;
                let common = if self.taste_total > 0.0 {
                    self.taste.get(path).copied().unwrap_or(0.0) / self.taste_total
                } else {
                    0.0
                };
                if share * CARRIES_GENRE.1 >= CARRIES_GENRE.0 && share >= common * GENRE_LIFT {
                    share
                } else {
                    0.0
                }
            })
            .fold(0.0, f64::max)
    }
}

/// How much of a work of the taste is lent to another interest that
/// carries its genres, per share of that interest carrying them: a tenth
/// of what its own interest holds at most. Lent as a book is lifted
/// ([`GENRE_BLEND`]), many small interests that share a broad genre with
/// a heavy one each borrowed half of its works and the outline flattened
/// (a five-book interest drawn level with a forty-five-book one).
const TASTE_LEND: f64 = 0.1;

/// How much of the caller's taste each interest holds: each work on the
/// profile (once, by its weight) counts in full in the interest it
/// belongs to, and is lent to each other interest by [`TASTE_LEND`]
/// times the share of that interest that carries its narrowest genres,
/// the whole shared out over those, and the parts summed. A work is not lent to interests by how
/// alike their texts are: interests near a heavy one would borrow from
/// every work of it, and a few works would outweigh many. Linear in the
/// works: a lookup of each genre on each interest.
///
/// # Returns
///
/// One part per interest, in the profile's axis order.
fn taste_parts(kept: &KeptProfile) -> Vec<f64> {
    parts_of(&kept.profile, &kept.genres, &kept.narrowest)
}

/// [`taste_parts`] of `profile`, with every genre path of each work
/// (`genres`) and the narrowest of each of its ladders (`narrowest`).
fn parts_of(
    profile: &SemanticProfile,
    genres: &HashMap<String, Vec<String>>,
    narrowest: &HashMap<String, Vec<String>>,
) -> Vec<f64> {
    let genres = GenreWeights::of(profile, genres, None);
    let mut parts = vec![0.0_f64; profile.axes.len()];
    let mut seen: HashSet<&str> = HashSet::new();
    for (home, axis) in profile.axes.iter().enumerate() {
        for member in &axis.members {
            let id = member.work_id.as_str();
            let weight = member.weight.max(0.0);
            if !seen.insert(id) || weight <= 0.0 {
                continue;
            }
            let paths: &[String] = narrowest.get(id).map_or(&[], Vec::as_slice);
            let shares: Vec<f64> = (0..profile.axes.len())
                .map(|at| {
                    if at == home {
                        1.0
                    } else {
                        TASTE_LEND * genres.carried(at, paths)
                    }
                })
                .collect();
            let whole: f64 = shares.iter().sum();
            for (part, share) in parts.iter_mut().zip(&shares) {
                *part += weight * share / whole;
            }
        }
    }
    parts
}

/// What a radar reads of the book and the caller's works to pick spokes.
pub(crate) struct SpokeGenres<'a> {
    /// The book's narrowest genres ([`bookclerk_discover::narrowest_genres`]).
    pub(crate) book: Vec<bookclerk_discover::GenreRung>,
    /// Every genre path of each of the caller's works, by work id
    /// ([`bookclerk_discover::genre_paths`]).
    pub(crate) works: &'a HashMap<String, Vec<String>>,
    /// The book's own work, when it is a library work: not counted among
    /// the caller's works that carry one of its genres.
    pub(crate) own: Option<&'a str>,
}

impl SpokeGenres<'_> {
    /// How much each of `profile`'s interests stands for each of the
    /// book's own genres, by interest then by genre in [`Self::book`]'s
    /// order: the share of its weight carrying the genre, where that
    /// share is at least [`CARRIES_GENRE`] and [`GENRE_LIFT`] times the
    /// genre's share of the whole taste; 0 otherwise. A genre most of the
    /// taste carries ("Science Fiction" in a reader of science fiction)
    /// says nothing of which of its interests the book belongs to. The
    /// members are read once ([`GenreWeights`]), not once per genre, and
    /// the book's own work ([`Self::own`]) not at all: a book of the taste
    /// does not make its interest carry its genres.
    fn stands_for(&self, profile: &SemanticProfile) -> Vec<Vec<f64>> {
        let paths: Vec<String> = self
            .book
            .iter()
            .map(bookclerk_discover::GenreRung::path)
            .collect();
        let weights = GenreWeights::of(profile, self.works, self.own);
        (0..profile.axes.len())
            .map(|at| {
                paths
                    .iter()
                    .map(|path| weights.carried(at, std::slice::from_ref(path)))
                    .collect()
            })
            .collect()
    }
}

/// Whether an interest may be a spoke: one named after a single work
/// ("Like *title*") only while that work is one the caller finished or
/// rated, since its other works share no genre or words to say what the
/// spoke is about.
fn may_be_spoke(axis: &ProfileAxis) -> bool {
    axis.named_after.as_ref().is_none_or(|work| {
        axis.members.iter().any(|member| {
            &member.work_id == work
                && member
                    .evidence
                    .iter()
                    .any(|kind| matches!(kind, Evidence::Finished | Evidence::Rated))
        })
    })
}

/// A book's spokes: the parts that weigh most in the caller's taste, as
/// the interests in them nearest the book's genres, then what the book is
/// that those do not show.
///
/// [`TASTE_SPOKES`] are shared out among the broad groups by weight
/// ([`taste_slots`]; a taste of no more interests than a radar draws is
/// one interest a group). Each group's spokes are its interests that
/// carry the book's narrowest genres, matched by their place in the
/// store's ladder ([`CARRIES_GENRE`], and [`GENRE_LIFT`] times as much as
/// the whole taste does) and where the book's position is above 0, the closest
/// match first, then its heaviest. A spoke is always one interest, never
/// a whole group, and an interest named after one work only where
/// [`may_be_spoke`] allows it (the interest the book ranks by is shown
/// whatever it is). The rest, up to
/// [`bookclerk_discover::MAX_TASTE_AXES`], go to the book: the interest
/// it ranks by, other interests that carry its genres, up to
/// [`GENRE_SPOKES`] of its genres no spoke drawn stands for (a spoke of the
/// genre itself, where a mismatch shows), then interests where its
/// position is above 0. Spokes of one group sit together, the heaviest
/// group's first, and genre spokes last; no genre spoke repeats the name
/// of an interest drawn. Each spoke's share is of the heaviest
/// interest's part ([`taste_parts`]). An interest spoke's position is then lifted
/// by the share of the interest that carries the book's genres
/// ([`GENRE_BLEND`]).
///
/// # Arguments
///
/// * `profile` - The caller's profile.
/// * `interests` - The book placed on each of its fine interests, in
///   the order of [`SemanticProfile::axes`] ([`placed`]).
/// * `genres` - The book's genres and those of the caller's works.
fn spokes(
    profile: &SemanticProfile,
    interests: Vec<RadarAxis>,
    genres: &SpokeGenres<'_>,
    parts: &[f64],
) -> Vec<RadarAxis> {
    let groups = profile.broad_groups();
    let mass = |at: usize| profile.axes.get(at).map_or(0.0, |axis| axis.mass);
    let masses: Vec<f64> = groups
        .iter()
        .map(|group| group.axes.iter().map(|at| mass(*at)).sum())
        .collect();
    // What the spokes draw the taste by: each interest's part of it with
    // its works shared out as a book is ([`taste_parts`]); its works'
    // weight where no part was worked out.
    let parted = parts.len() == profile.axes.len() && parts.iter().any(|part| *part > 0.0);
    let part = |at: usize| {
        if parted {
            parts.get(at).copied().unwrap_or(0.0)
        } else {
            mass(at)
        }
    };
    let whole_taste: f64 = (0..profile.axes.len()).map(part).sum();
    let heaviest = (0..profile.axes.len()).map(part).fold(0.0_f64, f64::max);
    // The whole of a fraction of the taste or of the book, as the rim
    // reads it: over the heaviest interest's fraction of the taste, square
    // root. Not capped: a book that is all of one interest reaches past
    // the taste's part of it.
    let scaled = |fraction: f64| -> f32 {
        if heaviest > 0.0 && whole_taste > 0.0 {
            #[allow(clippy::cast_possible_truncation)] // A share's square root.
            let share = (fraction.max(0.0) * whole_taste / heaviest).sqrt() as f32;
            share
        } else {
            0.0
        }
    };
    let raw_whole: f64 = profile.axes.iter().map(|axis| axis.mass.max(0.0)).sum();
    // An interest's part of the taste, or a genre's by the weight of the
    // works that carry it (at most the whole taste).
    let share = |weight: f64| {
        if raw_whole > 0.0 {
            scaled((weight / raw_whole).min(1.0))
        } else {
            0.0
        }
    };
    let interest_share = |at: usize| {
        if whole_taste > 0.0 {
            scaled(part(at) / whole_taste)
        } else {
            0.0
        }
    };
    let allowed = |at: &usize| profile.axes.get(*at).is_some_and(may_be_spoke);
    // How much each interest stands for each of the book's genres, and
    // for the one it stands for most.
    let stands = genres.stands_for(profile);
    let carries: Vec<f64> = stands
        .iter()
        .map(|row| row.iter().copied().fold(0.0, f64::max))
        .collect();
    // Choosing among a group's taste spokes, a genre counts only where the
    // book is inside the interest's fit too: a taste spoke is the taste's,
    // and a stray label should not pick it over the group's heaviest.
    let matches: Vec<f64> = carries
        .iter()
        .zip(&interests)
        .map(
            |(carried, placed)| {
                if placed.position > 0.0 {
                    *carried
                } else {
                    0.0
                }
            },
        )
        .collect();
    let caps: Vec<usize> = groups
        .iter()
        .map(|group| group.axes.iter().filter(|at| allowed(at)).count())
        .collect();
    let slots = taste_slots(
        &masses,
        &caps,
        TASTE_SPOKES.min(bookclerk_discover::MAX_TASTE_AXES),
    );
    // Each spoke with its group and place in it, to order them.
    let mut chosen: Vec<(usize, usize, RadarAxis)> = Vec::new();
    let mut shown: HashSet<usize> = HashSet::new();
    let place = |interest: usize| {
        groups.iter().enumerate().find_map(|(at, group)| {
            group
                .axes
                .iter()
                .position(|axis| *axis == interest)
                .map(|rank| (at, rank))
        })
    };
    for (at, group) in groups.iter().enumerate() {
        // The interests that carry the book's genres, the closest match
        // first; then the heaviest (the order the group lists them in).
        let mut order: Vec<usize> = group.axes.iter().copied().filter(allowed).collect();
        order.sort_by(|a, b| matches[*b].total_cmp(&matches[*a]));
        for interest in order.into_iter().take(slots[at]) {
            if let (Some(axis), Some((_, rank))) = (interests.get(interest), place(interest)) {
                let mut axis = axis.clone();
                axis.share = interest_share(interest);
                chosen.push((at, rank, axis));
                shown.insert(interest);
            }
        }
    }
    let room = |chosen: &Vec<(usize, usize, RadarAxis)>, genre_spokes: usize| {
        bookclerk_discover::MAX_TASTE_AXES.saturating_sub(chosen.len() + genre_spokes)
    };
    let mut add = |interest: usize, chosen: &mut Vec<(usize, usize, RadarAxis)>| {
        if shown.contains(&interest) {
            return;
        }
        let (Some(axis), Some((at, rank))) = (interests.get(interest), place(interest)) else {
            return;
        };
        let mut axis = axis.clone();
        axis.share = interest_share(interest);
        axis.picked = RadarPick::Book;
        chosen.push((at, rank, axis));
        shown.insert(interest);
    };
    // The interest the book ranks by, even one named after a work the
    // caller did not finish or rate: it is what places the book on their
    // shelves, and `ranked_by` names it.
    let ranks_by = (0..interests.len())
        .filter(|at| interests[*at].contribution > 0.0)
        .max_by(|a, b| {
            interests[*a]
                .contribution
                .total_cmp(&interests[*b].contribution)
                .then(b.cmp(a))
        });
    if let Some(interest) = ranks_by {
        if room(&chosen, 0) > 0 {
            add(interest, &mut chosen);
        }
    }
    // Interests that carry the book's genres, the closest match first.
    let mut carrying: Vec<usize> = (0..interests.len())
        .filter(allowed)
        .filter(|at| carries[*at] > 0.0)
        .collect();
    carrying.sort_by(|a, b| carries[*b].total_cmp(&carries[*a]).then(a.cmp(b)));
    for interest in carrying {
        if room(&chosen, 0) == 0 {
            break;
        }
        add(interest, &mut chosen);
    }
    // The book's genres no interest carries: the spoke is the genre
    // itself, the book on it in full, the taste as far as the caller's
    // works carry it.
    let mut genre_axes: Vec<RadarAxis> = Vec::new();
    // The shelf each genre spoke drawn sits under.
    let mut genre_shelves: Vec<Option<&String>> = Vec::new();
    for (at_rung, rung) in genres.book.iter().enumerate() {
        if genre_axes.len() == GENRE_SPOKES || room(&chosen, genre_axes.len()) == 0 {
            break;
        }
        let path = rung.path();
        // A genre a spoke already drawn stands for is shown by it (the
        // step above adds those wherever the book sits).
        let stood_for = stands.iter().zip(&interests).any(|(row, placed)| {
            chosen.iter().any(|(_, _, drawn)| drawn.id == placed.id)
                && row.get(at_rung).is_some_and(|share| *share > 0.0)
        });
        // Nor is a genre an interest drawn is named after or files it
        // under ("Family Life" under a drawn "Children's Audiobooks"), nor
        // one under the same shelf as a genre spoke already drawn: one
        // spoke says it once.
        let names_or_holds = |name: &str| {
            let key = name.to_lowercase();
            key == rung.key || rung.above.contains(&key)
        };
        let named = chosen
            .iter()
            .any(|(_, _, drawn)| names_or_holds(&drawn.name));
        let sibling = genre_shelves
            .iter()
            .any(|shelf| shelf.is_some() && *shelf == rung.above.last());
        // Nor one of the same name under another shelf ("Dramatizations"
        // under Fantasy and under Science Fiction): the radar would show
        // two spokes it cannot tell apart.
        let same_name = genre_axes
            .iter()
            .any(|drawn| drawn.name.eq_ignore_ascii_case(&rung.label));
        if stood_for || named || sibling || same_name {
            continue;
        }
        let mut weight = 0.0_f64;
        let mut whole = 0.0_f64;
        let mut counted: Vec<&ProfileMember> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for member in profile.axes.iter().flat_map(|axis| axis.members.iter()) {
            let own = genres.own == Some(member.work_id.as_str());
            if own || !seen.insert(member.work_id.as_str()) {
                continue;
            }
            whole += member.weight.max(0.0);
            let carries = genres
                .works
                .get(&member.work_id)
                .is_some_and(|keys| keys.contains(&path));
            if carries {
                weight += member.weight.max(0.0);
                counted.push(member);
            }
        }
        // A genre the taste as a whole carries ([`CARRIES_GENRE`] of it)
        // is no gap in it, though no one interest carries it more than the
        // rest: no spoke says the taste lacks it.
        if whole > 0.0 && weight / whole * CARRIES_GENRE.1 >= CARRIES_GENRE.0 {
            continue;
        }
        let books = counted.len();
        // Whose works carry it, as for an interest: none counts as the
        // caller's own.
        let provenance = provenance_of(counted.iter().copied());
        genre_shelves.push(rung.above.last());
        genre_axes.push(RadarAxis {
            id: format!("genre:{path}"),
            interest: format!("genre:{path}"),
            interest_name: rung.label.clone(),
            interests: 0,
            name: rung.label.clone(),
            score: 1.0,
            position: 1.0,
            importance_factor: 1.0,
            contribution: 0.0,
            strength: 0.0,
            share: share(weight),
            book_share: 0.0,
            confidence: 0.0,
            books,
            provenance,
            examples: Vec::new(),
            picked: RadarPick::Genre,
        });
    }
    // Past those, an interest is added only where the book sits inside a
    // fit: one it lies below says nothing a taste spoke does not.
    let mut rest: Vec<usize> = (0..interests.len())
        .filter(allowed)
        .filter(|at| interests[*at].position > 0.0)
        .collect();
    rest.sort_by(|a, b| {
        interests[*b]
            .position
            .total_cmp(&interests[*a].position)
            .then(a.cmp(b))
    });
    for interest in rest {
        if room(&chosen, genre_axes.len()) == 0 {
            break;
        }
        add(interest, &mut chosen);
    }
    // Where the drawn spokes place the book: its text's position, lifted
    // by how much of each interest carries its genres ([`GENRE_BLEND`]).
    // Only the drawing moves; `score` and what a ranking adds keep the
    // text's fit.
    let carried = |at: usize| carries.get(at).copied().unwrap_or(0.0);
    for (_, _, axis) in &mut chosen {
        if let Some(at) = interests.iter().position(|placed| placed.id == axis.id) {
            #[allow(clippy::cast_possible_truncation)] // A share is 0 to 1.
            let lift = GENRE_BLEND * carried(at) as f32;
            axis.position += lift;
        }
    }
    // The book shared out as each of the taste's works is ([`spread`]),
    // with each genre spoke's part in full, and scaled as the taste's
    // parts are; the whole shape then drawn as far out as the book comes
    // to the taste at its closest ([`closest`]), so a book unlike the
    // taste draws small whatever its mix.
    let positions: Vec<f64> = (0..interests.len())
        .map(|at| blended(interests[at].position, carried(at)))
        .collect();
    let near = closest(&positions);
    let fits: Vec<f64> = positions.iter().copied().map(spread).collect();
    #[allow(clippy::cast_precision_loss)] // At most two genre spokes.
    let whole_book = fits.iter().sum::<f64>() + genre_axes.len() as f64;
    let book_share = |part: f64| -> f32 {
        if whole_book > 0.0 {
            scaled(part / whole_book)
        } else {
            0.0
        }
    };
    for (_, _, axis) in &mut chosen {
        if let Some(at) = interests.iter().position(|placed| placed.id == axis.id) {
            axis.book_share = book_share(fits[at]);
        }
    }
    for axis in &mut genre_axes {
        axis.book_share = book_share(spread(1.0));
    }
    // One book leans further than a whole taste ever does, so its shape is
    // drawn with as much area as the taste's outline over the spokes
    // drawn ([`same_area`]), then as far out as it comes to the taste.
    let drawn = || {
        chosen
            .iter()
            .map(|(_, _, axis)| axis)
            .chain(genre_axes.iter())
    };
    let factor = same_area(
        drawn().map(|axis| axis.book_share),
        drawn().map(|axis| axis.share),
    );
    #[allow(clippy::cast_possible_truncation)] // 0 to 1.
    let factor = factor * near as f32;
    // At most the rim (the heaviest interest): a book all of one small
    // interest would otherwise reach many times past the chart.
    for (_, _, axis) in &mut chosen {
        axis.book_share = (axis.book_share * factor).min(1.0);
    }
    for axis in &mut genre_axes {
        axis.book_share = (axis.book_share * factor).min(1.0);
    }
    chosen.sort_by_key(|(at, rank, _)| (*at, *rank));
    chosen
        .into_iter()
        .map(|(_, _, axis)| axis)
        .chain(genre_axes)
        .collect()
}

/// A visible work's own genre and description fields, filled from its
/// listings and wishes when needed. The caller has already checked scope.
///
/// # Errors
///
/// Returns the library read error if work or wish metadata is unavailable.
async fn radar_work(
    library: &LibraryStore,
    work_id: Option<&str>,
) -> Result<Option<bookclerk_discover::AxisBook>, Response> {
    // What the library knows of the work: its genres steer the spokes,
    // and a work it knows only the title of is measured by the store
    // listing's text when one is sent, as its own vector says nothing.
    let record = match work_id {
        Some(id) => library
            .works_by_ids(&[id.to_string()])
            .await
            .map_err(|err| read_failed(ROUTE, &err).into_response())?
            .remove(id),
        None => None,
    };
    // What the work was embedded from: its own fields, and what an open
    // wish for it knows where it has none, its genres included (a work
    // with a description but no genres takes its wish's, as the taste's
    // naming and genre counts read it).
    let known = match (&record, work_id) {
        (Some(work), Some(id)) => {
            let plain = bookclerk_discover::AxisBook::of(work);
            let has_genres = plain
                .genres
                .as_deref()
                .is_some_and(|genres| !genres.trim().is_empty());
            if plain.says_something() && has_genres {
                Some(plain)
            } else {
                let wished = wish_texts(library, std::slice::from_ref(work)).await?;
                Some(bookclerk_discover::AxisBook::of_wished(
                    work,
                    wished.get(id),
                    1.0,
                ))
            }
        }
        _ => None,
    };
    Ok(known)
}

/// Pick and size the same spokes on the book page and in private plugin replies.
async fn draw_spokes(
    kept: &Arc<KeptProfile>,
    interests: Vec<RadarAxis>,
    book_genres: Vec<bookclerk_discover::GenreRung>,
    work_id: Option<&str>,
) -> Vec<RadarAxis> {
    // Worked out once a profile, off the request's thread: it reads every
    // work of the taste against every interest.
    let parts = match kept.taste_parts.get() {
        Some(parts) => parts.clone(),
        None => {
            let reading = Arc::clone(kept);
            let parts = bookclerk_config::task::spawn_blocking(move || taste_parts(&reading))
                .await
                .unwrap_or_default();
            if !parts.is_empty() {
                let _ = kept.taste_parts.set(parts.clone());
            }
            parts
        }
    };
    spokes(
        &kept.profile,
        interests,
        &SpokeGenres {
            book: book_genres,
            works: &kept.genres,
            own: work_id,
        },
        &parts,
    )
}

/// Bound the display name to one line and 64 UTF-8 bytes on the plugin wire.
fn radar_label(label: &str) -> String {
    let mut name = String::new();
    for ch in label.trim().chars() {
        if ch.is_control() || bookclerk_plugin_abi::notifications::is_layout_char(ch) {
            continue;
        }
        if name.len() + ch.len_utf8() > 64 {
            break;
        }
        name.push(ch);
    }
    if name.trim().is_empty() {
        UNNAMED_AXIS.to_owned()
    } else {
        name.trim_end().to_owned()
    }
}

/// Export just the label and the two radii as thousandths of the same rim
/// as the web app. A genre can extend the rim beyond one.
fn compact_axes(axes: &[RadarAxis], limit: usize) -> Vec<BookRadarAxis> {
    let top = axes.iter().fold(1.0_f32, |top, axis| {
        top.max(axis.share).max(axis.book_share)
    });
    let radius = |share: f32| ((share / top).clamp(0.0, 1.0) * 1000.0).round() as u32;
    axes.iter()
        .take(limit)
        .map(|axis| BookRadarAxis {
            name: radar_label(&axis.name),
            share: radius(axis.share),
            book_share: radius(axis.book_share),
        })
        .collect()
}

/// Keep a reader's chosen label but never send an automatic "Like [book]"
/// label that would identify a work from their taste profile.
fn patron_labels<'a>(
    profile: &'a SemanticProfile,
    choices: &'a TasteChoices,
) -> HashMap<&'a str, &'a str> {
    let mut names = crate::my_taste::names(choices);
    for axis in &profile.axes {
        if axis.named_after.is_some() {
            names.entry(axis.id.as_str()).or_insert(UNNAMED_AXIS);
        }
    }
    names
}

/// Draw a private plugin match with the already scoped and weighted profile.
/// Skip example selection, cover lookups and automatic labels based on titles.
/// A failed metadata read leaves the percentage usable on its own.
pub(crate) async fn patron_radar(
    library: &LibraryStore,
    kept: &Arc<KeptProfile>,
    choices: &TasteChoices,
    fit: &BookFit,
    work_id: Option<&str>,
    genres: Option<&str>,
    limit: usize,
) -> Vec<BookRadarAxis> {
    let Ok(known) = radar_work(library, work_id).await else {
        return Vec::new();
    };
    let book_genres = known
        .as_ref()
        .and_then(|book| book.genres.as_deref())
        .or(genres)
        .filter(|text| !text.trim().is_empty())
        .map(bookclerk_discover::narrowest_genres)
        .unwrap_or_default();
    let names = patron_labels(&kept.profile, choices);
    let candidates = vec![Vec::new(); kept.profile.axes.len()];
    let interests = placed(
        kept,
        fit,
        &candidates,
        &HashSet::new(),
        &names,
        &kept.profile,
    );
    let axes = draw_spokes(kept, interests, book_genres, work_id).await;
    compact_axes(&axes, limit)
}

/// Places one book on the caller's taste radar.
///
/// The axes are the caller's taste profile: their books and open wishes,
/// grouped by meaning as the library's embedding model reads them. Each
/// axis says how well the book fits it and names the nearest of its
/// works the caller may see. A book scores the same here as on the
/// caller's shelves for one `profile_revision`.
/// Send `work_id` for a library work, or what is known of a store title.
#[utoipa::path(
    post,
    path = "/api/discover/taste/radar",
    request_body = RadarRequest,
    responses(
        (status = 200, description = "The radar, or why it has no axes.", body = TasteRadar),
        (status = 400, description = "Neither a work nor a title was sent, or the title's fields are too long.", body = ErrorMessage, example = json!({"error": "a radar needs a work_id or a title"})),
        (status = 401, description = "The caller has no portal identity, or their session ended.", body = String, content_type = "text/plain", example = json!("Unauthorized")),
        (status = 404, description = "No such work.", body = ErrorMessage, example = json!({"error": "work 0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
        (status = 503, description = "The embedding model did not answer in time.", body = ErrorMessage, example = json!({"error": "the embedding model did not answer; try again shortly"})),
    ),
)]
pub(crate) async fn taste_radar(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<RadarRequest>,
) -> Result<Json<TasteRadar>, Response> {
    // The same check the fuzz target drives (`parse_taste_radar_request`).
    let mut work_id = match request.book().map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            Json(ErrorMessage::new(err.to_string())),
        )
            .into_response()
    })? {
        RadarBook::Work(id) => Some(id),
        RadarBook::Title(_) => None,
    };
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE)
        .await
        .map_err(IntoResponse::into_response)?;
    // A work the caller may not see is refused below, once their taste is
    // read: a wish of their own for it is theirs to see.
    let mut refused = None;
    if let Some(id) = work_id {
        let filters = WorkPageQuery {
            scope: scope.clone(),
            limit: 1,
            ..WorkPageQuery::default()
        };
        refused = match require_visible_work(&library, &filters, id, ROUTE).await {
            Ok(()) => None,
            // Only a work the caller cannot see waits for the wish and
            // title exceptions: a library that could not be read fails
            // the request.
            Err(err) if err.0 == StatusCode::NOT_FOUND => Some(err),
            Err(err) => return Err(err.into_response()),
        };
    }
    let (subject_key, _) = crate::auth::prefs_subject_for_caller(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let subject =
        crate::auth::discover_subject(&subject_key).map_err(IntoResponse::into_response)?;
    let Some(stored) = stored_taste(&state, &library, &subject)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, route = ROUTE, "could not read the stored taste");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
                .into_response()
        })?
    else {
        return match refused {
            Some(err) if request.fallback_title().is_none() => Err(err.into_response()),
            _ => Ok(TasteRadar::empty(RadarState::NoTaste)),
        };
    };
    if let (Some(id), Some(err)) = (work_id, refused) {
        let wished = stored
            .profile
            .as_ref()
            .is_some_and(|profile| wishes_for(profile, id))
            || open_wish_for_unheld(&library, &subject, id)
                .await
                .map_err(|err| read_failed(ROUTE, &err).into_response())?;
        if !wished {
            // A store title sent as a work the caller may not see (the
            // catalog's work for it, say) is measured by its text, as a
            // title sent alone is: nothing of the work is shown.
            if request.fallback_title().is_none() {
                return Err(err.into_response());
            }
            work_id = None;
        }
    }
    let standing = Standing::read(&state, &library, ROUTE)
        .await
        .map_err(IntoResponse::into_response)?;
    match standing.similar() {
        MeaningState::Ready => {}
        MeaningState::NoModel => return Ok(TasteRadar::empty(RadarState::NoModel)),
        MeaningState::Embedding => return Ok(TasteRadar::empty(RadarState::Embedding)),
    }
    // A taste stored without a profile, or with one of another space
    // than the library is read in, is being replaced: nothing can be
    // measured against it, and nothing is made up.
    let seeded = stored.seeded;
    let Some(profile) = stored
        .profile
        .as_ref()
        .filter(|profile| profile.serves(&standing.reading))
    else {
        // A taste that names no seed work has nothing to be built from.
        return Ok(TasteRadar::empty(if seeded {
            RadarState::Rebuilding
        } else {
            RadarState::NoTaste
        }));
    };
    if profile.axes.is_empty() {
        return Ok(TasteRadar::empty(RadarState::NoTaste));
    }
    if !shows_only_visible(&library, scope.as_ref(), profile).await? {
        crate::my_taste::rebuild(&state, &subject).await;
        return Ok(TasteRadar::empty(RadarState::Rebuilding));
    }
    // A profile grouped by an earlier release is still drawn, and built
    // again by this one's grouping.
    if !profile.is_current_grouping() {
        crate::my_taste::rebuild(&state, &subject).await;
    }
    let matrix = matrix(&state, &library, &standing.reading, ROUTE)
        .await
        .map_err(IntoResponse::into_response)?;
    let kept = kept_profile(&state, &library, subject_key, None, profile, &matrix).await?;
    let known = radar_work(&library, work_id).await?;
    let bare = known.as_ref().is_some_and(|book| !book.says_something());
    let title_sent =
        request.fallback_title().is_some() || matches!(request.book(), Ok(RadarBook::Title(_)));
    let book_genres = known
        .as_ref()
        .and_then(|book| book.genres.as_deref())
        // The request's own genres only within the size a title sent
        // alone may have, whether it is sent alone or beside a work
        // (`fallback_title`).
        .or(title_sent.then_some(request.genres.as_deref()).flatten())
        .filter(|text| !text.trim().is_empty())
        .map(bookclerk_discover::narrowest_genres)
        .unwrap_or_default();
    let (book, fit): (Arc<Vec<f32>>, _) = match work_id {
        // Known by its title alone: the listing's text says more, where
        // it says more than a title (a book opened from another's radar
        // sends its title alone, and its stored vector says more).
        // It is still found in the profile by its id and its own vector,
        // so a member whose vector changed waits for the rebuild and its
        // own share of its axis is taken out.
        Some(id) if bare && request.fallback_says_something() => {
            let own = matrix.vector_of(id).zip(matrix.stamp_of(id));
            let listing =
                title_vector(&state, &library, &standing, &standing.reading, &request).await;
            match (listing, own) {
                (Ok(Ok(vector)), own) => {
                    let fit = match own {
                        Some((built, stamp)) => kept.profile.fit_known_by_listing(
                            &standing.reading,
                            &vector,
                            id,
                            built,
                            stamp,
                        ),
                        None => kept.profile.fit(&standing.reading, &vector),
                    };
                    (vector, fit)
                }
                // The listing's text cannot be read here (no model to
                // embed it with on this node, or the model or store did
                // not answer): the work's own vector still places it.
                (_, Some((vector, stamp))) => (
                    Arc::new(vector.to_vec()),
                    kept.profile
                        .fit_known_stamped(&standing.reading, vector, id, stamp),
                ),
                (Ok(Err(state)), None) => return Ok(TasteRadar::empty(state)),
                (Err(response), None) => return Err(response),
            }
        }
        // A library work is measured by its own vector and found in the
        // profile by its id and that vector's stamp as stored, whatever
        // else the request says of it.
        Some(id) => match matrix.vector_of(id).zip(matrix.stamp_of(id)) {
            Some((vector, stamp)) => (
                Arc::new(vector.to_vec()),
                kept.profile
                    .fit_known_stamped(&standing.reading, vector, id, stamp),
            ),
            // Not embedded yet (scanned since the library was, or a wish
            // the next pass reaches): a wished store title is read from
            // its text meanwhile, and a library work waits for its turn.
            None if request.fallback_title().is_some() => {
                match title_vector(&state, &library, &standing, &standing.reading, &request).await?
                {
                    Ok(vector) => {
                        let fit = kept.profile.fit(&standing.reading, &vector);
                        (vector, fit)
                    }
                    Err(state) => return Ok(TasteRadar::empty(state)),
                }
            }
            None => return Ok(TasteRadar::empty(RadarState::Embedding)),
        },
        None => match title_vector(&state, &library, &standing, &standing.reading, &request).await?
        {
            Ok(vector) => {
                let fit = kept.profile.fit(&standing.reading, &vector);
                (vector, fit)
            }
            Err(state) => return Ok(TasteRadar::empty(state)),
        },
    };
    let fit = match fit {
        Ok(fit) => fit,
        Err(why) => {
            match why {
                // One of the caller's own works was embedded again since
                // their profile was built: nothing is shown of it until
                // the profile holds its new vector, which is asked for.
                bookclerk_discover::FitUnavailable::KnownWorkChanged => {
                    crate::my_taste::rebuild(&state, &subject).await;
                }
                // The profile is of another model or text: the build
                // that follows the embedding pass replaces it.
                bookclerk_discover::FitUnavailable::OtherSpace
                | bookclerk_discover::FitUnavailable::OtherLength => {}
            }
            return Ok(TasteRadar::empty(RadarState::Rebuilding));
        }
    };
    let candidates = example_candidates(&kept, &book, work_id);
    let hidden = match &scope {
        None => HashSet::new(),
        Some(scope) => {
            let mut ids: Vec<String> = candidates
                .iter()
                .flatten()
                .map(|member| member.work_id.clone())
                .chain(
                    kept.profile
                        .axes
                        .iter()
                        .filter_map(|axis| axis.named_after.clone())
                        .chain(
                            kept.profile
                                .groups
                                .iter()
                                .filter_map(|group| group.named_after.clone()),
                        ),
                )
                .collect();
            ids.sort();
            ids.dedup();
            hidden_works(&library, scope, ids).await?
        }
    };
    let choices = library.taste_choices(&subject).await.map_err(|err| {
        tracing::error!(error = %err, route = ROUTE, "could not read the taste choices");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorMessage::new("the library could not be read")),
        )
            .into_response()
    })?;
    let names = crate::my_taste::names(&choices);
    // The same profile as the caller's shelves read it, for what each
    // axis adds there; the scores stay the raw fit.
    let weighed = kept.profile.clone().weighing_choices(&choices);
    let interests = placed(&kept, &fit, &candidates, &hidden, &names, &weighed);
    // Chosen in the profile's order, as the shelves choose it, before the
    // spokes are ordered for drawing; `spokes` always shows it.
    let ranked = ranked_by(&interests);
    let mut axes = draw_spokes(&kept, interests, book_genres, work_id).await;
    // A taste whose every interest is named after a work the caller has
    // not finished or rated, for a book that ranks by none and names no
    // genre, has nothing to draw.
    if axes.is_empty() {
        return Ok(TasteRadar::empty(RadarState::NoTaste));
    }
    decorate_examples(&state, &library, &headers, scope.as_ref(), &mut axes).await?;
    Ok(Json(TasteRadar {
        state: RadarState::Ready,
        profile_revision: Some(kept.profile.revision.clone()),
        ranked_by: ranked,
        axes,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use bookclerk_integrations::Integration;
    use bookclerk_library::{DiscoverSubject, NewBook, UserBookFields, UserRole};

    use super::*;
    use crate::embedding::tests::{payload, FakeModel};

    /// The test library: title, genres and whether someone finished the
    /// book. The fake model reads a text with "Dragon" in it one way, one
    /// with "Starship" another and every other text a third.
    const BOOKS: [(&str, &str, bool); 7] = [
        ("A Dragon Tale", "Fantasy", true),
        ("The Dragon Returns", "Fantasy, Humor", true),
        ("Bread at Home", "Cooking", true),
        ("A Year of Soup", "Cooking, Humor", true),
        ("Starship Down", "Science Fiction", true),
        ("The Last Starship", "Science Fiction", true),
        ("Dragon Song", "Poetry", false),
    ];

    /// A daemon over [`BOOKS`], with `model` deployed when given.
    pub(crate) async fn library(
        files: &tempfile::TempDir,
        model: Option<&Arc<FakeModel>>,
    ) -> (Arc<AppState>, LibraryStore) {
        let (state, library) = crate::node_api::tests::test_state(files).await;
        library
            .upsert_account("libro", "acct", "us", None, true, "libro")
            .await
            .unwrap();
        for (n, (title, genres, _)) in BOOKS.iter().enumerate() {
            let id = format!("B{n:06}");
            let mut book = NewBook::minimal(&id, "acct", "us", *title);
            book.source = "libro".into();
            book.plugin_key = "libro".into();
            book.categories = Some((*genres).to_string());
            library.upsert_book(&book).await.unwrap();
        }
        let reader = library
            .create_user(UserRole::Member, Some("Reader"), None)
            .await
            .unwrap();
        let works = library.list_works_page(None, 100).await.unwrap();
        for work in &works {
            let finished = BOOKS
                .iter()
                .any(|(title, _, read)| *read && *title == work.title);
            if finished {
                let fields = UserBookFields {
                    is_finished: Some(true),
                    ..UserBookFields::default()
                };
                library
                    .set_user_title_state(reader.id, &work.id, &fields)
                    .await
                    .unwrap();
            }
        }
        let ids: Vec<String> = works.into_iter().map(|work| work.id).collect();
        library.refresh_library_works(&ids).await.unwrap();
        if let Some(model) = model {
            state
                .integrations
                .write()
                .await
                .register(Arc::clone(model) as Arc<dyn Integration>);
        }
        (state, library)
    }

    /// Stores the operator's taste, as a candidate fetch does, with the
    /// vectors a ranking on this node reads.
    pub(crate) async fn store_taste(state: &AppState, library: &LibraryStore) {
        store_taste_of(state, library, &DiscoverSubject::Operator).await;
    }

    /// [`store_taste`] of `subject`.
    pub(crate) async fn store_taste_of(
        state: &AppState,
        library: &LibraryStore,
        subject: &DiscoverSubject,
    ) {
        let node = crate::embedding::node_embedder(state).await;
        let vectors = crate::embedding::vector_source(library, node)
            .await
            .unwrap();
        bookclerk_discover::refresh_subject_taste(
            library,
            subject,
            &bookclerk_discover::RecommendOptions {
                vectors,
                ..bookclerk_discover::RecommendOptions::default()
            },
        )
        .await
        .unwrap();
    }

    /// Embeds the library with the node's model, then stores the taste
    /// again, as the ranking that follows an embedding does.
    pub(crate) async fn embed(state: &Arc<AppState>, library: &LibraryStore) {
        crate::embedding::run_discover_embed(state, &payload(state).await, None)
            .await
            .unwrap();
        store_taste(state, library).await;
    }

    /// The radar of `request`, or the status it was refused with.
    pub(crate) async fn radar(
        state: &Arc<AppState>,
        request: RadarRequest,
    ) -> Result<TasteRadar, StatusCode> {
        taste_radar(State(state.clone()), HeaderMap::new(), Json(request))
            .await
            .map(|Json(radar)| radar)
            .map_err(|response| response.status())
    }

    /// A request for the library work titled `title`.
    pub(crate) async fn work(library: &LibraryStore, title: &str) -> RadarRequest {
        let id = library
            .list_works_page(None, 100)
            .await
            .unwrap()
            .into_iter()
            .find(|work| work.title == title)
            .unwrap()
            .id;
        RadarRequest {
            work_id: Some(id),
            ..RadarRequest::default()
        }
    }

    #[test]
    fn an_example_title_loses_the_subtitle_it_ends_in() {
        assert_eq!(
            title_proper(
                "Path of Daggers: Book Eight of The Wheel of Time",
                "Book Eight of The Wheel of Time"
            ),
            Some("Path of Daggers")
        );
        assert_eq!(
            title_proper("1632: Ring of Fire, Book 1", "ring of fire, book 1"),
            Some("1632")
        );
        // A title that does not end in its subtitle after a colon is kept.
        assert_eq!(
            title_proper("The Dispossessed", "An Ambiguous Utopia"),
            None
        );
        assert_eq!(title_proper("Ring of Fire I", "Ring of Fire I"), None);
        assert_eq!(title_proper("Dune Messiah", "Messiah"), None);
        assert_eq!(title_proper(": Subtitle", "Subtitle"), None);
    }

    /// The titles an axis names, sorted.
    fn examples(axis: &RadarAxis) -> Vec<&str> {
        let mut titles: Vec<&str> = axis.examples.iter().map(|e| e.title.as_str()).collect();
        titles.sort_unstable();
        titles
    }

    #[tokio::test]
    async fn a_radar_says_why_it_has_no_axes() {
        let files = tempfile::tempdir().unwrap();
        let (state, library) = library(&files, None).await;
        let song = work(&library, "Dragon Song").await;
        let id = song.work_id.clone();
        let answer = radar(&state, song).await.unwrap();
        assert_eq!(answer.state, RadarState::NoTaste, "no taste is stored yet");
        assert!(answer.axes.is_empty());

        store_taste(&state, &library).await;
        let again = RadarRequest {
            work_id: id,
            ..RadarRequest::default()
        };
        assert_eq!(
            radar(&state, again).await.unwrap().state,
            RadarState::NoModel
        );

        assert_eq!(
            radar(&state, RadarRequest::default()).await.unwrap_err(),
            StatusCode::BAD_REQUEST,
            "neither a work nor a title"
        );
        let missing = RadarRequest {
            work_id: Some("no-such-work".into()),
            ..RadarRequest::default()
        };
        assert_eq!(
            radar(&state, missing).await.unwrap_err(),
            StatusCode::NOT_FOUND
        );
    }

    /// The axis of `radar` named `name`.
    fn axis<'a>(radar: &'a TasteRadar, name: &str) -> &'a RadarAxis {
        radar
            .axes
            .iter()
            .find(|axis| axis.name == name)
            .unwrap_or_else(|| panic!("no axis {name}: {:?}", radar.axes))
    }

    #[tokio::test]
    async fn a_library_work_is_placed_on_the_axes_of_the_callers_taste() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        store_taste(&state, &library).await;
        let song = work(&library, "Dragon Song").await;
        assert_eq!(
            radar(&state, song).await.unwrap().state,
            RadarState::Embedding,
            "the library is not embedded yet"
        );
        embed(&state, &library).await;

        let answer = radar(&state, work(&library, "Dragon Song").await)
            .await
            .unwrap();
        assert_eq!(answer.state, RadarState::Ready);
        let mut names: Vec<&str> = answer
            .axes
            .iter()
            .filter(|a| a.picked != RadarPick::Genre)
            .map(|a| a.name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["Cooking", "Fantasy", "Science Fiction"],
            "the books grouped by meaning, each group named by the genre \
             the others lack"
        );
        // The song's own genre, which none of the caller's books carry,
        // is a spoke of its own with the song on it in full.
        let poetry = axis(&answer, "Poetry");
        assert_eq!(poetry.picked, RadarPick::Genre);
        assert_eq!(poetry.books, 0);
        assert!((poetry.position - 1.0).abs() < f32::EPSILON);
        let revision = answer.profile_revision.clone().unwrap();
        assert_eq!(revision.len(), 16);
        // The song lands where the dragon books do, and no closer to the
        // starships than unrelated books are.
        let fantasy = axis(&answer, "Fantasy");
        assert!((fantasy.score - 1.0).abs() < 1e-3, "{}", fantasy.score);
        assert!(axis(&answer, "Science Fiction").score.abs() < 1e-3);
        assert!(fantasy.id.starts_with("ax_"));
        assert_eq!(fantasy.provenance, AxisProvenance::Own);
        // The song is in the library, so it is a work of the axis too, at
        // the half point of a book nobody finished. It is not its own
        // example.
        assert_eq!(fantasy.books, 3);
        assert_eq!(examples(fantasy), ["A Dragon Tale", "The Dragon Returns"]);

        let tale = radar(&state, work(&library, "A Dragon Tale").await)
            .await
            .unwrap();
        assert_eq!(
            examples(axis(&tale, "Fantasy")),
            ["Dragon Song", "The Dragon Returns"]
        );
        assert_eq!(axis(&tale, "Fantasy").books, 3);
        assert_eq!(
            tale.profile_revision.as_deref(),
            Some(revision.as_str()),
            "one profile, whichever book is asked about"
        );
        // A cooking book fits the cooking books and nothing else, and
        // that is said as no fit on the other axes, not as an error.
        let bread = radar(&state, work(&library, "Bread at Home").await)
            .await
            .unwrap();
        assert_eq!(bread.state, RadarState::Ready);
        assert!((axis(&bread, "Cooking").score - 1.0).abs() < 1e-3);
        assert!(bread
            .axes
            .iter()
            .filter(|axis| axis.name != "Cooking")
            .all(|axis| axis.score.abs() < 1e-3));
        // Its positions keep what the scores clamp: no further fit than
        // none, and the position of a fit inside the scale is the fit,
        // on the axes that carry none of its genres. The cooking axis
        // that does is drawn no nearer the centre than its fit.
        assert!(axis(&bread, "Cooking").position >= 1.0 - 1e-3);
        for axis in bread.axes.iter().filter(|axis| axis.name != "Cooking") {
            assert!(axis.position <= axis.score + 1e-6, "{}", axis.name);
            if axis.score > 1e-3 && axis.score < 1.0 - 1e-3 {
                assert!((axis.position - axis.score).abs() < 1e-5, "{}", axis.name);
            }
        }
        assert!(
            bread.axes.iter().any(|axis| axis.position < 0.0),
            "a cooking book sits below where a fit starts on another axis"
        );
    }

    /// A library with no book has no taste: a taste stored with nothing
    /// to build a profile from is not shown as one being built, which
    /// nothing would ever finish.
    #[tokio::test]
    async fn an_empty_library_has_no_taste_rather_than_one_being_built() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = crate::node_api::tests::test_state(&files).await;
        state
            .integrations
            .write()
            .await
            .register(Arc::clone(&model) as Arc<dyn Integration>);
        // Stored before the model serves the library: no profile.
        bookclerk_discover::refresh_subject_taste(
            &library,
            &DiscoverSubject::Operator,
            &bookclerk_discover::RecommendOptions::default(),
        )
        .await
        .unwrap();
        crate::embedding::run_discover_embed(&state, &payload(&state).await, None)
            .await
            .unwrap();
        let stored = bookclerk_discover::stored_profile(&library, &DiscoverSubject::Operator)
            .await
            .unwrap()
            .unwrap();
        assert!(stored.profile.is_none() && !stored.seeded);
        let request = RadarRequest {
            title: Some("A Dragon Tale".into()),
            ..RadarRequest::default()
        };
        let shown = radar(&state, request).await.unwrap();
        assert_eq!(shown.state, RadarState::NoTaste);
    }

    /// A known work is found by its work id and measured by its own
    /// vector, whatever else the request says of it; once that vector is
    /// not the one its axis was built with, nothing is shown of it and
    /// the taste is asked to be built again.
    #[tokio::test]
    async fn a_known_work_embedded_again_shows_the_taste_as_rebuilding() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        embed(&state, &library).await;
        let by_id = work(&library, "A Dragon Tale").await;
        let id = by_id.work_id.clone().unwrap();
        let alone = radar(&state, by_id).await.unwrap();
        assert_eq!(alone.state, RadarState::Ready);
        // The same work reached with a store listing's words beside its
        // id: the work's own vector is measured, not the words.
        let described = RadarRequest {
            work_id: Some(id.clone()),
            title: Some("A Starship Tale (Unabridged)".into()),
            genres: Some("Science Fiction".into()),
            ..RadarRequest::default()
        };
        let with_words = radar(&state, described).await.unwrap();
        let scores = |radar: &TasteRadar| -> Vec<(String, f32)> {
            radar
                .axes
                .iter()
                .map(|axis| (axis.id.clone(), axis.score))
                .collect()
        };
        assert_eq!(scores(&with_words), scores(&alone));

        // The work is embedded again from changed text.
        let space = caller_profile(&state, &library, &HeaderMap::new())
            .await
            .unwrap()
            .space();
        let queued = || async {
            library
                .list_jobs(100)
                .await
                .unwrap()
                .into_iter()
                .filter(|job| job.kind == bookclerk_library::JobKind::DiscoverCandidates)
                .count()
        };
        let before = queued().await;
        let moved = bookclerk_discover::vector_to_bytes(&[0.2_f32, 0.9, 0.4]);
        library
            .put_vectors(
                bookclerk_library::VECTOR_KIND_WORK,
                &space,
                3,
                &[bookclerk_library::NewVector {
                    target_id: &id,
                    vector: &moved,
                    text_hash: "changed-text",
                }],
            )
            .await
            .unwrap();
        state.work_vectors.reset().await;
        let after = radar(&state, work(&library, "A Dragon Tale").await)
            .await
            .unwrap();
        assert_eq!(after.state, RadarState::Rebuilding);
        assert!(after.axes.is_empty() && after.profile_revision.is_none());
        assert_eq!(queued().await, before + 1, "the taste is built again");
        // A work whose vector did not change is placed as before.
        let other = radar(&state, work(&library, "Bread at Home").await)
            .await
            .unwrap();
        assert_eq!(other.state, RadarState::Ready);

        // Built again, the profile holds the new vector and the work has
        // a fit once more.
        store_taste(&state, &library).await;
        state.work_vectors.reset().await;
        let rebuilt = radar(&state, work(&library, "A Dragon Tale").await)
            .await
            .unwrap();
        assert_eq!(rebuilt.state, RadarState::Ready);
        assert_ne!(rebuilt.profile_revision, alone.profile_revision);
    }

    /// The operator's stored taste with `profile` in place of its own.
    async fn swap_profile(library: &LibraryStore, profile: &SemanticProfile) {
        let row = library
            .get_discover_taste(&DiscoverSubject::Operator)
            .await
            .unwrap()
            .unwrap();
        library
            .put_discover_taste(
                &DiscoverSubject::Operator,
                &row.taste_json,
                Some(&profile.encode().unwrap()),
                row.seed_scope,
            )
            .await
            .unwrap();
    }

    /// A profile in `space` with one axis named `name` of two dragon
    /// books, measured against nothing else.
    fn dragon_profile(space: &VectorSpace, name: &str, works: [&str; 2]) -> SemanticProfile {
        let vectors = [[1.0_f32, 0.0, 0.5], [1.0, 0.05, 0.5]];
        SemanticProfile::assemble(
            space,
            vec![bookclerk_discover::AxisDraft {
                name: name.into(),
                named_after: name.starts_with("Like ").then(|| works[0].to_string()),
                members: works
                    .iter()
                    .zip(&vectors)
                    .map(|(work, vector)| {
                        (
                            ProfileMember {
                                work_id: (*work).to_string(),
                                weight: 1.0,
                                evidence: vec![Evidence::Household],
                                also: Vec::new(),
                                built_with: None,
                            },
                            vector.as_slice(),
                        )
                    })
                    .collect(),
            }],
            Vec::new(),
            None,
            bookclerk_discover::SeedCoverage {
                wanted: 2,
                with_vector: 2,
            },
        )
    }

    /// A radar axis for the interest `id` that the book adds
    /// `contribution` to.
    fn placed_on(id: &str, contribution: f32) -> RadarAxis {
        RadarAxis {
            id: id.into(),
            interest: id.into(),
            interest_name: format!("{id} books"),
            interests: 1,
            name: format!("{id} books"),
            score: contribution,
            position: contribution,
            importance_factor: 1.0,
            contribution,
            strength: 0.5,
            share: 0.5,
            book_share: 0.0,
            confidence: 0.5,
            books: 2,
            provenance: AxisProvenance::Own,
            examples: Vec::new(),
            picked: RadarPick::Taste,
        }
    }

    #[test]
    fn private_charts_replace_a_title_label_but_keep_the_readers_own_name() {
        let space = VectorSpace {
            model: "@embedder/test".into(),
            revision: "r0".into(),
            packs: String::new(),
        };
        let profile = dragon_profile(&space, "Like Dragon Song", ["a", "b"]);
        let id = profile.axes[0].id.as_str();
        let mut choices = TasteChoices::default();
        assert_eq!(patron_labels(&profile, &choices)[id], UNNAMED_AXIS);
        choices.axes.push(bookclerk_library::TasteAxisChoice {
            axis_id: bookclerk_library::TasteAxisId::parse(id).unwrap(),
            name: Some("Folklore".into()),
            importance: TasteImportance::Usual,
        });
        assert_eq!(patron_labels(&profile, &choices)[id], "Folklore");
    }

    #[test]
    fn plugin_radii_use_one_rim_and_one_line_labels() {
        let mut taste = placed_on("a", 0.5);
        taste.share = 0.5;
        taste.book_share = 1.0;
        taste.name = "日".repeat(22);
        let mut genre = placed_on("b", 0.5);
        genre.share = 2.0;
        genre.book_share = 0.25;
        genre.name = "\t\n".into();
        let axes = compact_axes(&[taste, genre], 6);
        assert_eq!(axes[0].name, "日".repeat(21));
        assert_eq!(axes[1].name, UNNAMED_AXIS);
        assert_eq!((axes[0].share, axes[0].book_share), (250, 500));
        assert_eq!((axes[1].share, axes[1].book_share), (1000, 125));
    }

    /// Taste spokes go to the heaviest groups and the interests in them
    /// that carry the book's genres; then the interest it ranks by,
    /// genre-carrying interests even where it misses, genre spokes for
    /// what no drawn spoke stands for, and interests above 0, in order.
    #[test]
    fn spokes_share_the_taste_out_by_weight_and_follow_the_books_genres() {
        let space = VectorSpace {
            model: "@embedder/test".into(),
            revision: "r0".into(),
            packs: String::new(),
        };
        let mut profile = dragon_profile(&space, "i0", ["w0", "x0"]);
        for at in 1..7 {
            let (w, x) = (format!("w{at}"), format!("x{at}"));
            let mut more = dragon_profile(&space, &format!("i{at}"), [&w, &x]).axes;
            profile.axes.append(&mut more);
        }
        for (at, (axis, mass)) in profile
            .axes
            .iter_mut()
            .zip([4.0, 3.0, 2.0, 1.0, 3.0, 2.0, 0.5])
            .enumerate()
        {
            axis.id = format!("ax_{at}");
            axis.mass = mass;
        }
        let group = |id: &str, axes: Vec<usize>| ProfileGroup {
            id: id.into(),
            name: id.into(),
            named_after: None,
            axes,
        };
        profile.groups = vec![
            group("gr_a", vec![0, 1, 2, 3]),
            group("gr_b", vec![4, 5]),
            group("gr_c", vec![6]),
        ];
        // The lighter interest of the second group is the caller's
        // technothrillers.
        let works: HashMap<String, Vec<String>> = ["w5", "x5"]
            .into_iter()
            .map(|work| {
                (
                    work.to_string(),
                    bookclerk_discover::genre_paths(
                        "Mystery, Thriller & Suspense > Thriller & Suspense > Technothrillers",
                    ),
                )
            })
            .collect();
        let placed_all = || -> Vec<RadarAxis> {
            let mut interests: Vec<RadarAxis> = (0..7)
                .map(|at| placed_on(&format!("ax_{at}"), 0.1))
                .collect();
            // The book ranks by the light group's interest.
            interests[6].contribution = 0.9;
            interests[4].contribution = 0.3;
            interests
        };
        let genres = SpokeGenres {
            book: bookclerk_discover::narrowest_genres(
                "Mystery, Thriller & Suspense > Thriller & Suspense > Technothrillers; \
                 Science Fiction & Fantasy > Science Fiction > Cyberpunk",
            ),
            works: &works,
            own: None,
        };

        let axes = spokes(&profile, placed_all(), &genres, &[]);

        let shown: Vec<(&str, RadarPick)> = axes
            .iter()
            .map(|axis| (axis.id.as_str(), axis.picked))
            .collect();
        // Weights 10, 5 and 0.5 share four spokes 3, 1 and 0: the heavy
        // group shows its three heaviest interests, the next the one that
        // carries the book's genre over its heavier one. The book adds
        // the interest it ranks by and its genre no interest carries.
        assert_eq!(
            shown,
            [
                ("ax_0", RadarPick::Taste),
                ("ax_1", RadarPick::Taste),
                ("ax_2", RadarPick::Taste),
                ("ax_5", RadarPick::Taste),
                ("ax_6", RadarPick::Book),
                ("genre:science fiction > cyberpunk", RadarPick::Genre),
            ]
        );
        // Shares read on one scale: of the heaviest interest's weight.
        assert!((axes[0].share - 1.0).abs() < 1e-6);
        assert!((axes[3].share - (0.5_f32).sqrt()).abs() < 1e-6);
        assert!((axes[4].share - (0.125_f32).sqrt()).abs() < 1e-6);
        // The genre spoke has the book on it in full and none of the
        // caller's books.
        let genre = &axes[5];
        assert_eq!(genre.name, "Cyberpunk");
        assert!((genre.position - 1.0).abs() < f32::EPSILON);
        assert_eq!((genre.books, genre.share), (0, 0.0));
        assert!(genre.contribution.abs() < f32::EPSILON);
        assert_eq!(ranked_by(&axes).as_deref(), Some("ax_6"));
        // A genre the whole taste carries is no gap in it, though no one
        // interest carries it more than the rest: no genre spoke says the
        // taste lacks it.
        let everywhere: HashMap<String, Vec<String>> = (0..7)
            .flat_map(|at| [format!("w{at}"), format!("x{at}")])
            .map(|work| {
                (
                    work,
                    bookclerk_discover::genre_paths(
                        "Science Fiction & Fantasy > Science Fiction > Cyberpunk",
                    ),
                )
            })
            .collect();
        let common = SpokeGenres {
            book: genres.book.clone(),
            works: &everywhere,
            own: None,
        };
        let axes = spokes(&profile, placed_all(), &common, &[]);
        assert!(
            axes.iter()
                .all(|axis| axis.id != "genre:science fiction > cyberpunk"),
            "{:?}",
            axes.iter().map(|axis| &axis.id).collect::<Vec<_>>()
        );

        // Two genres of one name under different shelves are one spoke.
        let twins = SpokeGenres {
            book: bookclerk_discover::narrowest_genres(
                "Science Fiction & Fantasy > Fantasy > Dramatizations; \
                 Science Fiction & Fantasy > Science Fiction > Dramatizations",
            ),
            works: &works,
            own: None,
        };
        let axes = spokes(&profile, placed_all(), &twins, &[]);
        let drawn = axes
            .iter()
            .filter(|axis| axis.picked == RadarPick::Genre)
            .count();
        assert_eq!(drawn, 1);

        // An interest named after one work the caller did not finish or
        // rate is no spoke; the next heaviest takes its place.
        profile.axes[1].named_after = Some("w1".into());
        let axes = spokes(&profile, placed_all(), &genres, &[]);
        let taste: Vec<&str> = axes
            .iter()
            .filter(|axis| axis.picked == RadarPick::Taste)
            .map(|axis| axis.id.as_str())
            .collect();
        assert_eq!(taste, ["ax_0", "ax_2", "ax_3", "ax_5"]);
        // Once that work is finished, it is one again.
        profile.axes[1].members[0].evidence = vec![Evidence::Finished];
        let axes = spokes(&profile, placed_all(), &genres, &[]);
        assert_eq!(axes[1].id, "ax_1");

        // A book with no genres, below every left-out interest but the one
        // it ranks by, gets that one alone.
        let mut interests = placed_all();
        for axis in &mut interests {
            axis.position = -0.3;
        }
        let bare = SpokeGenres {
            book: Vec::new(),
            works: &works,
            own: None,
        };
        let axes = spokes(&profile, interests, &bare, &[]);
        let books: Vec<&str> = axes
            .iter()
            .filter(|axis| axis.picked != RadarPick::Taste)
            .map(|axis| axis.id.as_str())
            .collect();
        assert_eq!(books, ["ax_6"]);
        assert_eq!(axes.len(), 5);

        // A book filed under the technothrillers' genre but far from them
        // still shows that interest, as a miss, and no genre spoke for
        // the genre it stands for.
        let mut interests = placed_all();
        interests[5].position = -0.8;
        interests[4].position = 0.6;
        let axes = spokes(&profile, interests, &genres, &[]);
        let techno = axes.iter().find(|axis| axis.id == "ax_5");
        assert!(techno.is_some_and(|axis| axis.position < 0.0));
        // Its genre lifts it out along the spoke by half the share of the
        // interest that carries it (all of it here), from where its text
        // places it; the score is the text's.
        assert!(techno.is_some_and(|axis| (axis.position - (-0.8 + GENRE_BLEND)).abs() < 1e-5));
        // An interest that carries none of the book's genres is drawn
        // where its text places it.
        let heavy = axes.iter().find(|axis| axis.id == "ax_0");
        assert!(heavy.is_some_and(|axis| (axis.position - 0.1).abs() < 1e-5));

        // With the taste's parts worked out as a book's are, a spoke's
        // share reads from them (of 10, the heaviest interest 4), and the
        // book is shared out the same way on the same scale, cubed: 0.1
        // on six interests, 0.6 on the technothrillers its genre lifts,
        // and a full part on its genre spoke, 1.222 in all. The shape is
        // drawn as far out as its closest, 0.6.
        let parts = [2.0, 1.0, 1.0, 1.0, 4.0, 1.0, 0.0];
        let axes = spokes(&profile, placed_all(), &genres, &parts);
        let on = |id: &str| axes.iter().find(|axis| axis.id == id).unwrap();
        assert!((on("ax_0").share - 0.5_f32.sqrt()).abs() < 1e-6);
        assert!((on("ax_5").share - 0.5).abs() < 1e-6);
        let raw = |part: f32| (part.powi(3) / 1.222 * 10.0 / 4.0).sqrt();
        // Drawn with as much area as the taste over the spokes drawn.
        let book_area: f32 = axes
            .iter()
            .map(|axis| {
                if axis.picked == RadarPick::Genre {
                    raw(1.0)
                } else if axis.id == "ax_5" {
                    raw(0.6)
                } else {
                    raw(0.1)
                }
            })
            .map(|value| value * value)
            .sum();
        let taste_area: f32 = axes.iter().map(|axis| axis.share * axis.share).sum();
        let book = |part: f32| (raw(part) * (taste_area / book_area).sqrt() * 0.6).min(1.0);
        assert!((on("ax_0").book_share - book(0.1)).abs() < 1e-5);
        assert!((on("ax_5").book_share - book(0.6)).abs() < 1e-5);
        let genre = on("genre:science fiction > cyberpunk");
        assert!((genre.book_share - book(1.0)).abs() < 1e-5);
        let drawn: f32 = axes.iter().map(|axis| axis.book_share.powi(2)).sum();
        // As much area as the taste's at most: less where the rim caps it.
        assert!(drawn <= taste_area * 0.36 + 1e-4);
        assert!(axes.iter().all(|axis| axis.book_share <= 1.0));
        // A book that fits nothing and has no genre spoke has no part.
        let mut far = placed_all();
        for axis in &mut far {
            axis.position = -0.5;
        }
        let axes = spokes(&profile, far, &bare, &parts);
        assert!(axes.iter().all(|axis| axis.book_share == 0.0));
        assert!(!axes.iter().any(|axis| axis.id.contains("technothrillers")));

        // Genres of one shelf draw one spoke, and none where an interest
        // drawn is that shelf.
        let kids = SpokeGenres {
            book: bookclerk_discover::narrowest_genres(
                "Children's Audiobooks > Family Life; \
                 Children's Audiobooks > Growing Up & Facts of Life",
            ),
            works: &works,
            own: None,
        };
        let genre_spokes = |axes: &[RadarAxis]| -> Vec<String> {
            axes.iter()
                .filter(|axis| axis.picked == RadarPick::Genre)
                .map(|axis| axis.name.clone())
                .collect()
        };
        let axes = spokes(&profile, placed_all(), &kids, &parts);
        assert_eq!(genre_spokes(&axes), ["Family Life"]);
        let mut named = placed_all();
        named[6].name = "Children's Audiobooks".into();
        let axes = spokes(&profile, named, &kids, &parts);
        assert!(axes.iter().any(|axis| axis.id == "ax_6"));
        assert!(genre_spokes(&axes).is_empty(), "{:?}", genre_spokes(&axes));
    }

    #[test]
    fn a_works_position_blends_spreads_and_comes_closest() {
        assert!((blended(0.3, 1.0) - 0.8).abs() < 1e-6);
        assert!((blended(0.9, 1.0) - 1.0).abs() < 1e-6);
        assert!(blended(-0.8, 0.5).abs() < 1e-6);
        assert!((spread(0.5) - 0.125).abs() < 1e-9);
        assert!(spread(-0.2).abs() < 1e-9);
        assert!((closest(&[0.2, 1.4, -0.3]) - 1.0).abs() < 1e-9);
        assert!((closest(&[0.2, 0.4]) - 0.4).abs() < 1e-9);
        assert!(closest(&[]).abs() < 1e-9);
        assert!((same_area([3.0, 4.0].into_iter(), [1.0].into_iter()) - 0.2).abs() < 1e-6);
        assert!(same_area(std::iter::empty(), [1.0].into_iter()).abs() < 1e-6);
    }

    /// A taste work counts in full in its own interest and is lent to
    /// another only where that interest carries its genres.
    #[test]
    fn a_taste_work_counts_in_its_own_interest_and_lends_by_genre() {
        let space = VectorSpace {
            model: "@embedder/test".into(),
            revision: "r0".into(),
            packs: String::new(),
        };
        let mut profile = dragon_profile(&space, "i0", ["a", "b"]);
        profile
            .axes
            .append(&mut dragon_profile(&space, "i1", ["c", "d"]).axes);
        profile
            .axes
            .append(&mut dragon_profile(&space, "i2", ["e", "f"]).axes);
        for axis in &mut profile.axes {
            for member in &mut axis.members {
                member.weight = 1.0;
            }
        }
        let paths = |line: &str| bookclerk_discover::genre_paths(line);
        let narrow = |line: &str| -> Vec<String> {
            bookclerk_discover::narrowest_genres(line)
                .iter()
                .map(bookclerk_discover::GenreRung::path)
                .collect()
        };
        let opera = "Science Fiction & Fantasy > Science Fiction > Space Opera";
        let epic = "Science Fiction & Fantasy > Fantasy > Epic";
        let mystery = "Mystery, Thriller & Suspense > Mystery > Traditional Detectives";
        // Space opera, epic fantasy (one of whose works is space opera
        // too) and mysteries.
        let lines = [
            ("a", opera),
            ("b", opera),
            ("c", epic),
            ("d", opera),
            ("e", mystery),
            ("f", mystery),
        ];
        let genres: HashMap<String, Vec<String>> = lines
            .iter()
            .map(|(id, line)| ((*id).to_string(), paths(line)))
            .collect();
        let narrowest: HashMap<String, Vec<String>> = lines
            .iter()
            .map(|(id, line)| ((*id).to_string(), narrow(line)))
            .collect();
        let parts = parts_of(&profile, &genres, &narrowest);
        // The space-opera interest carries d's genre (all of it, twice
        // the taste's half), so d lends it TASTE_LEND of a part: 0.1 of
        // 1.1. Space opera is no more of the epic interest than of the
        // whole taste, so a and b lend it nothing, and the mysteries keep
        // to themselves.
        assert_eq!(parts.len(), 3);
        assert!((parts.iter().sum::<f64>() - 6.0).abs() < 1e-9);
        assert!((parts[0] - (2.0 + 0.1 / 1.1)).abs() < 1e-9, "{parts:?}");
        assert!((parts[1] - (1.0 + 1.0 / 1.1)).abs() < 1e-9, "{parts:?}");
        assert!((parts[2] - 2.0).abs() < 1e-9, "{parts:?}");
        // The epic interest carries epic fantasy through c alone: c's own
        // radar does not read c as its interest's reason to carry it.
        let book = bookclerk_discover::narrowest_genres(epic);
        let stands = |own: Option<&str>| {
            SpokeGenres {
                book: book.clone(),
                works: &genres,
                own,
            }
            .stands_for(&profile)
        };
        assert!((stands(None)[1][0] - 0.5).abs() < 1e-9);
        assert!(stands(Some("c"))[1][0].abs() < 1e-9);
    }

    /// Taste slots are shared out among broad groups by weight (largest
    /// remainders), never more to a group than it has interests that may
    /// be spokes.
    #[test]
    fn taste_slots_go_by_weight_within_what_each_group_has() {
        assert_eq!(taste_slots(&[10.0, 5.0, 0.5], &[4, 2, 1], 4), [3, 1, 0]);
        // A group of one interest takes one spoke at most; the rest go
        // to the next largest remainder.
        assert_eq!(taste_slots(&[10.0, 1.0], &[1, 5], 4), [1, 3]);
        assert_eq!(taste_slots(&[1.0, 1.0, 1.0], &[1, 1, 1], 4), [1, 1, 1]);
        assert_eq!(taste_slots(&[1.0, 1.0], &[3, 3], 4), [2, 2]);
        assert_eq!(taste_slots(&[0.0, 0.0], &[3, 3], 4), [0, 0]);
        assert!(taste_slots(&[], &[], 4).is_empty());
    }

    #[tokio::test]
    async fn a_profile_of_another_space_places_nothing_and_says_so() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        embed(&state, &library).await;
        let other = VectorSpace {
            model: "@embedder/other".into(),
            revision: "r0".into(),
            packs: String::new(),
        };
        swap_profile(&library, &dragon_profile(&other, "Fantasy", ["a", "b"])).await;
        let answer = radar(&state, work(&library, "Dragon Song").await)
            .await
            .unwrap();
        assert_eq!(
            answer.state,
            RadarState::Rebuilding,
            "a book is not measured against another model's profile"
        );
        assert!(answer.axes.is_empty());
        assert_eq!(answer.profile_revision, None);
        assert!(
            caller_profile(&state, &library, &HeaderMap::new())
                .await
                .is_none(),
            "nor is a search ordered by it"
        );
        // The next ranking replaces it.
        store_taste(&state, &library).await;
        let answer = radar(&state, work(&library, "Dragon Song").await)
            .await
            .unwrap();
        assert_eq!(answer.state, RadarState::Ready);
    }

    /// A rebuilt index costs a read of the works whose vectors changed; the
    /// others keep what was read of them.
    #[tokio::test]
    async fn a_rebuilt_index_reads_only_the_changed_works_again() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        embed(&state, &library).await;
        let tale = work(&library, "A Dragon Tale").await.work_id.unwrap();
        let returns = work(&library, "The Dragon Returns").await.work_id.unwrap();
        let standing = Standing::read(&state, &library, ROUTE).await.unwrap();
        let profile = dragon_profile(
            &standing.reading,
            "Dragons",
            [tale.as_str(), returns.as_str()],
        );
        let read = |matrix: Arc<WorkMatrix>| {
            let (state, library, profile) = (&state, &library, &profile);
            async move {
                kept_profile(state, library, "operator".into(), None, profile, &matrix)
                    .await
                    .map_err(|response| response.status())
                    .unwrap()
            }
        };
        let first_matrix = matrix(&state, &library, &standing.reading, ROUTE)
            .await
            .unwrap();
        let first = read(Arc::clone(&first_matrix)).await;
        assert!(Arc::ptr_eq(&first, &read(Arc::clone(&first_matrix)).await));
        // Marks what is kept, so a work read again is told from one that
        // was not.
        let cache = &state.work_vectors.radars;
        let mut lines = HashMap::clone(&*cache.lines("operator", &profile.revision).await.unwrap());
        for line in lines.values_mut() {
            line.title.push('*');
        }
        cache.keep_lines("operator", &profile.revision, lines).await;
        let dims = first_matrix.vector_of(&tale).unwrap().len();
        let mut vector = vec![0.0_f32; dims];
        vector[0] = 3.0;
        library
            .put_vectors(
                bookclerk_library::VECTOR_KIND_WORK,
                &standing.reading,
                i64::try_from(dims).unwrap(),
                &[bookclerk_library::NewVector {
                    target_id: &tale,
                    vector: &bookclerk_discover::vector_to_bytes(&vector),
                    text_hash: "changed",
                }],
            )
            .await
            .unwrap();
        state.work_vectors.changed().await;
        let next_matrix = matrix(&state, &library, &standing.reading, ROUTE)
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&first_matrix, &next_matrix));
        let next = read(Arc::clone(&next_matrix)).await;
        assert_eq!(next.titles[&tale], "A Dragon Tale");
        assert_eq!(next.titles[&returns], "The Dragon Returns*");
        assert_eq!(next.genres, first.genres);
        assert_eq!(next.narrowest, first.narrowest);
        // A taste built again reads every work again.
        assert!(cache.lines("operator", "another revision").await.is_none());
    }

    #[tokio::test]
    async fn a_radar_names_only_works_the_caller_may_see() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        embed(&state, &library).await;
        let id = |title: &'static str| {
            let library = library.clone();
            async move { work(&library, title).await.work_id.unwrap() }
        };
        let (tale, returns, song) = (
            id("A Dragon Tale").await,
            id("The Dragon Returns").await,
            id("Dragon Song").await,
        );
        // An axis of the library's books, named after the first of them.
        let standing = Standing::read(&state, &library, ROUTE).await.unwrap();
        let profile = dragon_profile(
            &standing.reading,
            "Like A Dragon Tale",
            [tale.as_str(), returns.as_str()],
        );
        let matrix = matrix(&state, &library, &standing.reading, ROUTE)
            .await
            .unwrap();
        let kept = kept_profile(&state, &library, "operator".into(), None, &profile, &matrix)
            .await
            .unwrap();
        let book = matrix.vector_of(&song).unwrap().to_vec();
        let fit = kept
            .profile
            .fit_known_stamped(
                &standing.reading,
                &book,
                &song,
                matrix.stamp_of(&song).unwrap(),
            )
            .unwrap();
        let candidates = example_candidates(&kept, &book, Some(&song));
        // A scope that hides the fantasy books hides both works.
        let scope = WorkScope {
            exclude: vec![(
                bookclerk_library::WorkFacet::Genre,
                bookclerk_library::facet_key("Fantasy"),
            )],
            ..WorkScope::default()
        };
        let hidden = hidden_works(&library, &scope, vec![tale.clone(), returns.clone()])
            .await
            .map_err(|response| response.status())
            .unwrap();
        assert_eq!(hidden, HashSet::from([tale.clone(), returns.clone()]));
        let axes = placed(
            &kept,
            &fit,
            &candidates,
            &hidden,
            &HashMap::new(),
            &kept.profile,
        );
        assert_eq!(axes[0].name, UNNAMED_AXIS, "the title is not shown");
        assert!(axes[0].examples.is_empty());
        assert_eq!(axes[0].provenance, AxisProvenance::Library);
        assert_eq!(axes[0].books, 2, "the axis still counts its works");
        assert!((axes[0].score - fit.axes[0].fit).abs() < f32::EPSILON);
        assert!((axes[0].strength - kept.profile.axes[0].strength).abs() < f32::EPSILON);
        assert_eq!(
            axes.iter().map(|axis| axis.share).collect::<Vec<_>>(),
            kept.profile.axis_shares()
        );
        // A name the caller gave the axis is theirs to see.
        let own = HashMap::from([(kept.profile.axes[0].id.as_str(), "Dragons, mostly")]);
        let axes = placed(&kept, &fit, &candidates, &hidden, &own, &kept.profile);
        assert_eq!(axes[0].name, "Dragons, mostly");
        // Nothing hidden: both are named, and marked as the library's.
        let axes = placed(
            &kept,
            &fit,
            &candidates,
            &HashSet::new(),
            &HashMap::new(),
            &kept.profile,
        );
        assert_eq!(axes[0].name, "Like A Dragon Tale");
        assert_eq!(examples(&axes[0]), ["A Dragon Tale", "The Dragon Returns"]);
        assert!(axes[0]
            .examples
            .iter()
            .all(|example| example.evidence == [Evidence::Household]));
        // A wish is the caller's own to see whatever the scope hides.
        let mut wished = dragon_profile(
            &standing.reading,
            "Like A Dragon Tale",
            [tale.as_str(), returns.as_str()],
        );
        wished.axes[0].members[0].evidence = vec![Evidence::Wished];
        let first = wished.axes[0].members[0].work_id.clone();
        let kept = KeptProfile {
            subject: "operator".into(),
            weighing: None,
            matrix: Arc::clone(&matrix),
            titles: kept.titles.clone(),
            genres: kept.genres.clone(),
            narrowest: kept.narrowest.clone(),
            profile: wished,
            work_fits: std::sync::OnceLock::new(),
            taste_parts: std::sync::OnceLock::new(),
        };
        let candidates = example_candidates(&kept, &book, Some(&song));
        let axes = placed(
            &kept,
            &fit,
            &candidates,
            &hidden,
            &HashMap::new(),
            &kept.profile,
        );
        assert_eq!(axes[0].provenance, AxisProvenance::Mixed);
        assert_eq!(axes[0].examples.len(), 1);
        assert_eq!(axes[0].examples[0].work_id, first);
        assert_eq!(
            axes[0].name == "Like A Dragon Tale",
            first == tale,
            "the name shows only when the work it carries may be seen"
        );
    }

    #[tokio::test]
    async fn a_wish_is_a_work_of_its_axis() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        let wish = library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: "Dragon Rider".into(),
                authors: None,
                asin: Some("B0WISH0001".into()),
                isbn: None,
                notes: None,
                status: bookclerk_library::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: Some("https://images.example.com/rider.jpg".into()),
            })
            .await
            .unwrap();
        // The store's record of the wished book: a wish nothing is known
        // of beyond its title would be left out of the grouping.
        library
            .upsert_title_request_sources(
                wish.id,
                &[bookclerk_library::NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B0WISH0001".into(),
                    categories: Some("Fantasy".into()),
                    ..Default::default()
                }],
            )
            .await
            .unwrap();
        embed(&state, &library).await;
        let answer = radar(&state, work(&library, "Dragon Song").await)
            .await
            .unwrap();
        let fantasy = axis(&answer, "Fantasy");
        assert_eq!(fantasy.books, 4, "three books and the wish");
        assert_eq!(
            examples(fantasy),
            ["A Dragon Tale", "Dragon Rider", "The Dragon Returns"]
        );
        // Not the library's, and still shown with the wish's own cover.
        let rider = fantasy.examples.iter().find(|e| e.work_id == wish.work_id);
        let rider = rider.expect("the wish");
        assert!(!rider.held);
        let cover = state
            .covers
            .path_for("https://images.example.com/rider.jpg");
        assert!(cover.is_some());
        assert_eq!(rider.cover_path, cover);
    }

    #[tokio::test]
    async fn a_book_nobody_holds_shows_its_wishs_cover_else_its_stores() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        let listed = bookclerk_resolve::ListingDraft {
            plugin_key: "audible".into(),
            marketplace: Some("us".into()),
            product_id: "B0LISTED01".into(),
            work_kind: Some(bookclerk_resolve::WorkKind::Book),
            expression_kind: Some(bookclerk_resolve::ExpressionKind::Narration),
            media_kind: Some(bookclerk_resolve::MediaKind::Audio),
            title: "Dragon Rider".into(),
            ..bookclerk_resolve::ListingDraft::default()
        };
        let store = "https://images.example.com/store.jpg";
        let recorded = library
            .record_catalog_listings(&[bookclerk_library::CatalogListing {
                draft: listed,
                detail: bookclerk_library::ListingDetail {
                    cover_url: Some(store.into()),
                    ..bookclerk_library::ListingDetail::default()
                },
                offers: Vec::new(),
            }])
            .await
            .unwrap();
        let ids: Vec<String> = recorded.ids.into_iter().flatten().collect();
        let rider = library.catalog_listings(&ids).await.unwrap()[0]
            .work_id
            .clone()
            .expect("a work");
        let held = work(&library, "Dragon Song").await.work_id.unwrap();
        let asked = vec![rider.clone(), held.clone()];
        let covers = unheld_covers(&state, &library, &HeaderMap::new(), asked.clone())
            .await
            .unwrap();
        assert_eq!(covers.get(&rider), state.covers.path_for(store).as_ref());
        // A held book left out of the caller's own read is one hidden from them.
        assert!(!covers.contains_key(&held));
        let own = "https://images.example.com/wish.jpg";
        let wish = library
            .create_title_request_for(
                &bookclerk_library::NewTitleRequest {
                    uuid: None,
                    identity_id: None,
                    title: "Dragon Rider".into(),
                    authors: None,
                    asin: Some("B0LISTED01".into()),
                    isbn: None,
                    notes: None,
                    status: bookclerk_library::RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: Some(own.into()),
                },
                Some(&bookclerk_library::WishWork {
                    work_id: rider.clone(),
                    edition_id: None,
                }),
                bookclerk_library::ChangeOrigin::Import,
            )
            .await
            .unwrap();
        assert_eq!(wish.work_id, rider);
        let covers = unheld_covers(&state, &library, &HeaderMap::new(), asked)
            .await
            .unwrap();
        assert_eq!(covers.get(&rider), state.covers.path_for(own).as_ref());
    }

    #[tokio::test]
    async fn a_wished_store_title_is_not_its_own_nearest_book() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        let wish = library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: "Dragon Rider".into(),
                authors: None,
                asin: Some("B0WISH0001".into()),
                isbn: None,
                notes: None,
                status: bookclerk_library::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        library
            .upsert_title_request_sources(
                wish.id,
                &[bookclerk_library::NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B0WISH0001".into(),
                    categories: Some("Fantasy".into()),
                    ..Default::default()
                }],
            )
            .await
            .unwrap();
        embed(&state, &library).await;
        let text = || RadarRequest {
            title: Some("Dragon Rider".into()),
            genres: Some("Fantasy".into()),
            ..RadarRequest::default()
        };
        // Its store text alone is measured with the wish still in its axis.
        // The fake model gives every dragon book one vector, so which three
        // of the four are named is a tie broken by random work ids.
        let by_text = radar(&state, text()).await.unwrap();
        let with_wish = axis(&by_text, "Fantasy");
        assert_eq!(with_wish.books, 4, "three books and the wish");
        assert_eq!(examples(with_wish).len(), 3);
        assert!(examples(with_wish).iter().all(|title| {
            [
                "A Dragon Tale",
                "Dragon Rider",
                "Dragon Song",
                "The Dragon Returns",
            ]
            .contains(title)
        }));
        // Sent as its wish's work, it is placed without itself.
        let as_wish = RadarRequest {
            work_id: Some(wish.work_id.clone()),
            ..text()
        };
        let answer = radar(&state, as_wish.clone()).await.unwrap();
        assert_eq!(answer.state, RadarState::Ready);
        let fantasy = axis(&answer, "Fantasy");
        assert_eq!(
            examples(fantasy),
            ["A Dragon Tale", "Dragon Song", "The Dragon Returns"]
        );
        assert!(
            fantasy.score <= axis(&by_text, "Fantasy").score,
            "no closer than with itself in the axis"
        );
        // A work the caller may not see sent with the store title's text
        // is measured by that text, as the text alone is: the answer says
        // nothing of the work.
        let stranger = RadarRequest {
            work_id: Some("0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b".into()),
            ..text()
        };
        let by_stranger = radar(&state, stranger).await.unwrap();
        assert_eq!(by_stranger.state, RadarState::Ready);
        assert_eq!(
            examples(axis(&by_stranger, "Fantasy")).len(),
            examples(axis(&by_text, "Fantasy")).len()
        );
        assert!(
            (axis(&by_stranger, "Fantasy").score - axis(&by_text, "Fantasy").score).abs()
                < f32::EPSILON
        );
        // Its genres pick spokes the same whether the listing is sent
        // alone or beside a work the caller may not see.
        let listing = || RadarRequest {
            genres: Some("Fantasy; Westerns > Frontier".into()),
            ..text()
        };
        let ids = |answer: &TasteRadar| -> Vec<String> {
            answer.axes.iter().map(|axis| axis.id.clone()).collect()
        };
        let alone = radar(&state, listing()).await.unwrap();
        let beside = radar(
            &state,
            RadarRequest {
                work_id: Some("0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b".into()),
                ..listing()
            },
        )
        .await
        .unwrap();
        assert!(
            ids(&alone).iter().any(|id| id.ends_with("frontier")),
            "{:?}",
            ids(&alone)
        );
        assert_eq!(ids(&alone), ids(&beside));
        // A wish made since the profile was stored has no vector and is
        // not on it yet.
        let alice = library
            .upsert_portal_identity("oidc", "alice", Some("Alice"))
            .await
            .unwrap();
        let bob = library
            .upsert_portal_identity("oidc", "bob", Some("Bob"))
            .await
            .unwrap();
        let newer = library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: Some(alice.id),
                title: "Dragon Wing".into(),
                authors: None,
                asin: Some("B0WISH0002".into()),
                isbn: None,
                notes: None,
                status: bookclerk_library::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        // A scoped caller's radar lets such a wish through by the wish
        // itself, for its maker alone; a held work, or one nobody wished
        // for, is left to the scope.
        use bookclerk_library::DiscoverSubject;
        let (hers, his) = (
            DiscoverSubject::Portal(alice.id),
            DiscoverSubject::Portal(bob.id),
        );
        assert!(open_wish_for_unheld(&library, &hers, &newer.work_id)
            .await
            .unwrap());
        assert!(!open_wish_for_unheld(&library, &his, &newer.work_id)
            .await
            .unwrap());
        assert!(
            open_wish_for_unheld(&library, &DiscoverSubject::Operator, &newer.work_id)
                .await
                .unwrap(),
            "the operator's wishes are the household's"
        );
        let held = work(&library, "A Dragon Tale").await.work_id.unwrap();
        assert!(!open_wish_for_unheld(&library, &hers, &held).await.unwrap());
        assert!(
            !open_wish_for_unheld(&library, &hers, "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")
                .await
                .unwrap()
        );
        // A work the caller neither may see nor wished for is still refused
        // when it is all the request says.
        let stranger = RadarRequest {
            work_id: Some("0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b".into()),
            ..RadarRequest::default()
        };
        assert_eq!(
            radar(&state, stranger).await.unwrap_err(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn a_search_page_breaks_ties_by_the_searchers_taste() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        let headers = HeaderMap::new();
        assert!(
            caller_profile(&state, &library, &headers).await.is_none(),
            "no stored taste, no profile"
        );
        embed(&state, &library).await;
        let kept = caller_profile(&state, &library, &headers).await.unwrap();
        assert_eq!(kept.profile.axes.len(), 3);
        // A taste for dragons alone, in the model's space.
        let space = kept.space();
        let dragons = Arc::new(KeptProfile {
            subject: kept.subject.clone(),
            weighing: None,
            matrix: Arc::clone(&kept.matrix),
            profile: dragon_profile(&space, "Fantasy", ["a", "b"]),
            titles: HashMap::new(),
            work_fits: std::sync::OnceLock::new(),
            genres: HashMap::new(),
            narrowest: HashMap::new(),
            taste_parts: std::sync::OnceLock::new(),
        });
        let near = dragons.fit(&space, &[1.0, 0.0, 0.5]).unwrap();
        assert!((near - 1.0).abs() < 1e-3, "{near}");
        assert!(dragons.fit(&space, &[0.0, 1.0, 0.5]).unwrap().abs() < 1e-6);
        let other = VectorSpace {
            model: "@embedder/other".into(),
            ..space.clone()
        };
        assert_eq!(
            dragons.fit(&other, &[1.0, 0.0, 0.5]),
            None,
            "another model's vectors are not measured, and not scored zero"
        );
        assert_eq!(dragons.fit(&space, &[1.0, 0.0]), None, "nor another length");

        let hit = |title: &str| -> bookclerk_discover::CatalogSearchHit {
            serde_json::from_value(serde_json::json!({
                "work_key": format!("soft:{title}"),
                "title": title,
                "authors": "A. Writer",
                "narrators": null,
                "series": null,
                "asin": null,
                "isbn": null,
                "store_editions": [],
                "sources": ["libro"],
            }))
            .unwrap()
        };
        let page = || {
            vec![
                hit("Emma"),
                hit("Persuasion"),
                hit("Dragon Flight"),
                hit("Dragon Song"),
            ]
        };
        let titles = |hits: &[bookclerk_discover::CatalogSearchHit]| {
            hits.iter()
                .map(|hit| hit.title.clone())
                .collect::<Vec<String>>()
        };
        let budget = Duration::from_secs(5);
        // Without the taste the store's first result keeps its place on
        // each tie; with it the dragon of each pair leads.
        let mut plain = page();
        crate::search_rerank::by_meaning(
            &state,
            &library,
            "Dragon tales",
            &mut plain,
            None,
            None,
            budget,
        )
        .await;
        assert_eq!(
            titles(&plain),
            ["Emma", "Dragon Flight", "Persuasion", "Dragon Song"]
        );
        let mut tasted = page();
        crate::search_rerank::by_meaning(
            &state,
            &library,
            "Dragon tales",
            &mut tasted,
            Some(&dragons),
            None,
            budget,
        )
        .await;
        assert_eq!(
            titles(&tasted),
            ["Dragon Flight", "Emma", "Dragon Song", "Persuasion"]
        );
    }

    #[tokio::test]
    async fn importance_moves_the_contribution_and_the_search_not_the_score() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        embed(&state, &library).await;
        let song = work(&library, "Dragon Song").await;
        let song_id = song.work_id.clone().unwrap();
        let before = radar(&state, song).await.unwrap();
        let fantasy = before
            .axes
            .iter()
            .find(|axis| axis.name == "Fantasy")
            .unwrap();
        assert!((fantasy.importance_factor - 1.0).abs() < f32::EPSILON);
        assert!(fantasy.contribution > 0.0 && fantasy.contribution <= fantasy.score);
        assert_eq!(before.ranked_by.as_deref(), Some(fantasy.id.as_str()));
        let searched = caller_profile(&state, &library, &HeaderMap::new())
            .await
            .unwrap();
        let matrix = Arc::clone(&searched.matrix);
        let vector = matrix.vector_of(&song_id).unwrap().to_vec();
        let space = searched.space();
        let plain = searched.fit(&space, &vector).unwrap();

        // The patron asks for more of the axis: what it adds grows, its
        // raw fit does not, and a search reads it weighed.
        let axis = bookclerk_library::TasteAxisId::parse(&fantasy.id).unwrap();
        let current: Vec<_> = before
            .axes
            .iter()
            .filter(|axis| axis.picked != RadarPick::Genre)
            .map(|axis| bookclerk_library::TasteAxisId::parse(&axis.id).unwrap())
            .collect();
        library
            .set_taste_axis_choice(
                &DiscoverSubject::Operator,
                &axis,
                bookclerk_library::TasteAxisChange {
                    name: None,
                    importance: Some(TasteImportance::More),
                },
                &current,
            )
            .await
            .unwrap();
        let after = radar(&state, work(&library, "Dragon Song").await)
            .await
            .unwrap();
        let more = after.axes.iter().find(|a| a.id == fantasy.id).unwrap();
        assert!((more.score - fantasy.score).abs() < f32::EPSILON, "raw fit");
        assert!((more.importance_factor - 1.5).abs() < f32::EPSILON);
        assert!((more.contribution - 1.5 * fantasy.contribution).abs() < 1e-5);
        assert_eq!(after.ranked_by, before.ranked_by);
        let weighed = caller_profile(&state, &library, &HeaderMap::new())
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&weighed, &searched), "another weighing");
        let heavier = weighed.fit(&space, &vector).unwrap();
        assert!(heavier > plain, "{heavier} > {plain}");
        // The radar's own profile stays the one as stored.
        let again = radar(&state, work(&library, "Dragon Song").await)
            .await
            .unwrap();
        let same = again.axes.iter().find(|a| a.id == fantasy.id).unwrap();
        assert!((same.score - fantasy.score).abs() < f32::EPSILON);
    }

    #[tokio::test]
    async fn one_book_has_one_fit_on_every_surface() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        embed(&state, &library).await;
        let kept = caller_profile(&state, &library, &HeaderMap::new())
            .await
            .unwrap();
        let space = kept.space();
        // A candidate a ranking embedded and stored: its vector is not
        // the one the model would make for the text now.
        let fields = EmbedFields {
            title: "Sky Riders",
            authors: Some("A. Writer"),
            series: None,
            genres: Some("Fantasy"),
            description: Some("Up they went."),
        };
        let hash = bookclerk_discover::text_hash(&embed_text(&fields));
        let vector = [0.9_f32, 0.3, 0.6];
        library
            .put_vectors(
                VECTOR_KIND_TEXT,
                &space,
                3,
                &[bookclerk_library::NewVector {
                    target_id: &hash,
                    vector: &bookclerk_discover::vector_to_bytes(&vector),
                    text_hash: &hash,
                }],
            )
            .await
            .unwrap();
        // What a ranking scores the candidate with.
        let ranked = kept.profile.fit(&space, &vector).unwrap();
        assert!(
            ranked.aggregate > 0.0 && ranked.aggregate < 1.0,
            "{ranked:?}"
        );

        // The radar reads the stored vector and shows the same fits; the
        // model is not asked.
        let embedded = model.texts_embedded();
        let request = || RadarRequest {
            title: Some(fields.title.into()),
            authors: fields.authors.map(Into::into),
            genres: fields.genres.map(Into::into),
            description: fields.description.map(Into::into),
            ..RadarRequest::default()
        };
        let answer = radar(&state, request()).await.unwrap();
        assert_eq!(answer.state, RadarState::Ready);
        assert_eq!(model.texts_embedded(), embedded);
        assert_eq!(
            answer.profile_revision.as_deref(),
            Some(kept.profile.revision.as_str())
        );
        for (axis, fit) in answer.axes.iter().zip(&ranked.axes) {
            assert!((axis.score - fit.fit).abs() < f32::EPSILON, "{}", axis.name);
        }

        // A search orders the same title by the same fit, whatever else
        // is on the page and wherever the title is on it; a result no
        // ranking embedded has no fit, not a fit of zero.
        let hit = |title: &str| -> bookclerk_discover::CatalogSearchHit {
            serde_json::from_value(serde_json::json!({
                "work_key": format!("soft:{title}"),
                "title": title,
                "authors": "A. Writer",
                "narrators": null,
                "series": null,
                "asin": null,
                "isbn": null,
                "store_editions": [],
                "sources": ["libro"],
                "genres": "Fantasy",
                "description": "Up they went.",
            }))
            .unwrap()
        };
        let fits = async |hits: &[bookclerk_discover::CatalogSearchHit]| {
            let books: Vec<crate::taste_match::MatchBook> = hits.iter().map(Into::into).collect();
            crate::taste_match::book_fits(&state, &library, &kept, &books).await
        };
        let alone = fits(&[hit("Sky Riders")]).await;
        assert_eq!(alone, [Some(ranked.aggregate)]);
        let among = fits(&[hit("Never Ranked"), hit("Other Book"), hit("Sky Riders")]).await;
        assert_eq!(among, [None, None, Some(ranked.aggregate)]);
        assert_eq!(model.texts_embedded(), embedded);
    }

    #[tokio::test]
    async fn a_store_title_is_embedded_once_and_placed() {
        let files = tempfile::tempdir().unwrap();
        let model = FakeModel::new();
        let (state, library) = library(&files, Some(&model)).await;
        embed(&state, &library).await;
        let embedded = model.texts_embedded();
        let flight = || RadarRequest {
            title: Some("Dragon Flight".into()),
            authors: Some("A. Writer".into()),
            // As the library's dragon books carry it.
            genres: Some("Fantasy".into()),
            description: Some("A long way up.".into()),
            ..RadarRequest::default()
        };
        let answer = radar(&state, flight()).await.unwrap();
        assert_eq!(answer.state, RadarState::Ready);
        let fantasy = axis(&answer, "Fantasy");
        assert!((fantasy.score - 1.0).abs() < 1e-3);
        assert_eq!(
            examples(fantasy),
            ["A Dragon Tale", "Dragon Song", "The Dragon Returns"]
        );
        // Its text and its genre line.
        assert_eq!(model.texts_embedded(), embedded + 2);
        radar(&state, flight()).await.unwrap();
        assert_eq!(model.texts_embedded(), embedded + 2, "kept in memory");

        let long = RadarRequest {
            title: Some("Dragon Flight".into()),
            description: Some("x".repeat(bookclerk_library::MAX_RADAR_TITLE_BYTES)),
            ..RadarRequest::default()
        };
        assert_eq!(
            radar(&state, long).await.unwrap_err(),
            StatusCode::BAD_REQUEST
        );
    }
}
