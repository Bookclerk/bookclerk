//! `GET /api/stats/taste`: the patrons whose taste is closest to the
//! caller's, and books others finished that fit it.
//!
//! Whose taste and books are used follows the sharing of
//! `GET /api/stats/patrons` (`shown_to`). A taste is told as one percent
//! and at most one genre both have finished books of, so neither patron's
//! profile, stars or wishes are.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use bookclerk_discover::{taste_alike, SemanticProfile};
use bookclerk_library::{
    DiscoverSubject, EditionListening, FinishedWork, LibraryError, LibraryStore, LibraryWorkRow,
    MatchPercent, PatronFace, QueueWisher, WorkFacet, WorkFacetValue, LISTENED_DAY_MS,
};
use bookclerkd_auth::profile;
use futures::{StreamExt, TryStreamExt};
use serde::Serialize;

use super::everyone::{shown_to, PatronStatsState, Shown};
use super::{broad_genres, visible_works, Reader};
use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{read_failed, summaries, WorkSummaryJson, WorksError};
use crate::patron_places::face;
use crate::taste_match::shown;
use crate::taste_radar::taste_in_scope;

/// The route these errors are logged under.
const ROUTE: &str = "GET /api/stats/taste";

/// How many patrons of a close taste are listed.
const CLOSEST: usize = 3;

/// How many books others finished are listed.
const FITTING: usize = 4;

/// The match, in percent, from which a book fits: the lower of the two the
/// Library's filter offers.
const FITS_FROM: u8 = 60;

/// How many books of a genre each of two patrons must have finished before
/// it is told as one both like.
const GENRE_WORKS: usize = 2;

/// How many patrons' tastes are read at a time.
const READ_TOGETHER: usize = 4;

/// A patron whose taste is close to the caller's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct AlikeJson {
    /// The patron (`user_id` in `patrons`).
    #[schema(example = 7)]
    user_id: i64,
    /// How alike the two tastes are, from 0 to 100.
    #[schema(value_type = u8, example = 84)]
    alike: MatchPercent,
    /// The genre both finished the most books of; absent when there is none
    /// with two books or more of each.
    #[schema(example = "Gothic")]
    genre: Option<String>,
}

/// A book others finished that fits the caller's taste.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct FittingJson {
    /// The book. Its `taste_match` in `works` says how well it fits.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// The patrons who finished it, the last to do so first.
    #[schema(example = json!([7, 9]))]
    finished_by: Vec<i64>,
}

/// Answer of `GET /api/stats/taste`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TasteStats {
    /// Why patrons are listed, or not.
    state: PatronStatsState,
    /// Up to 3 patrons whose taste has the most in common with the
    /// caller's, the closest first.
    closest: Vec<AlikeJson>,
    /// Up to 4 books other patrons finished and the caller has not started,
    /// the best match first.
    fitting: Vec<FittingJson>,
    /// The patrons named above, each once.
    patrons: Vec<QueueWisher>,
    /// The books named above, each once.
    works: Vec<WorkSummaryJson>,
}

/// The taste stored for a patron, as their books made it.
///
/// # Errors
///
/// Returns the read error.
async fn taste_of(
    library: &LibraryStore,
    user_id: i64,
) -> Result<Option<SemanticProfile>, LibraryError> {
    Ok(library
        .get_discover_taste(&DiscoverSubject::User(user_id))
        .await?
        .and_then(|taste| SemanticProfile::decode(taste.profile_json.as_deref()?)))
}

/// The patrons among `others` whose taste is closest to `mine`, with how
/// alike the two are; one with nothing in common is left out.
///
/// # Errors
///
/// Returns the read error.
async fn closest_to(
    library: &LibraryStore,
    mine: &SemanticProfile,
    others: &[i64],
) -> Result<Vec<(i64, MatchPercent)>, LibraryError> {
    let mut alike: Vec<(i64, MatchPercent)> = futures::stream::iter(others.iter().copied())
        .map(|user_id| async move {
            let taste = taste_of(library, user_id).await?;
            let percent = taste.and_then(|taste| taste_alike(mine, &taste));
            Ok::<_, LibraryError>(percent.map(|percent| (user_id, percent)))
        })
        .buffer_unordered(READ_TOGETHER)
        .try_collect::<Vec<_>>()
        .await?
        .into_iter()
        .flatten()
        .filter(|(_, percent)| percent.get() > 0)
        .collect();
    alike.sort_by_key(|(user_id, percent)| (std::cmp::Reverse(percent.get()), *user_id));
    alike.truncate(CLOSEST);
    Ok(alike)
}

/// The books a patron listened to for a minute or more, all editions of one
/// together, by the quarter hours kept of all listening. These know of sessions an app played or an
/// integration kept that left no place in the book.
///
/// # Errors
///
/// Returns the read error.
async fn listened_works(
    library: &LibraryStore,
    user_id: i64,
) -> Result<BTreeSet<String>, LibraryError> {
    let editions = library
        .listening_by_edition(&[user_id], 0..i64::MAX)
        .await?;
    let works = library
        .works_of_editions(
            editions
                .iter()
                .map(|heard| heard.edition_id.clone())
                .collect(),
        )
        .await?;
    Ok(heard_a_minute(&editions, &works))
}

/// The works heard for a minute or more in all their editions together.
///
/// # Arguments
///
/// * `editions` - How much was heard of each edition.
/// * `works` - The work of each edition; one without is left out.
pub(super) fn heard_a_minute(
    editions: &[EditionListening],
    works: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    let mut totals: BTreeMap<&String, u64> = BTreeMap::new();
    for heard in editions {
        if let Some(work) = works.get(&heard.edition_id) {
            let total = totals.entry(work).or_default();
            *total = total.saturating_add(heard.total_ms);
        }
    }
    totals
        .into_iter()
        .filter(|(_, total)| *total >= LISTENED_DAY_MS)
        .map(|(work, _)| work.clone())
        .collect()
}

/// The genre two patrons both finished the most books of.
///
/// # Arguments
///
/// * `one`, `other` - The books each finished.
/// * `genres` - The genres of all of them, the broad ones included.
/// * `broad` - The ids of the broad genres, which say little: one is told
///   only when no narrower genre will do.
///
/// # Returns
///
/// `None` when each has fewer than [`GENRE_WORKS`] books of every genre.
fn shared_genre(
    one: &BTreeSet<&str>,
    other: &BTreeSet<&str>,
    genres: &[WorkFacetValue],
    broad: &BTreeSet<&str>,
) -> Option<String> {
    let mut counts: BTreeMap<&str, (&str, usize, usize)> = BTreeMap::new();
    for genre in genres {
        let (_, mine, theirs) = counts.entry(&genre.key).or_insert((&genre.value, 0, 0));
        *mine += usize::from(one.contains(genre.work_id.as_str()));
        *theirs += usize::from(other.contains(genre.work_id.as_str()));
    }
    counts
        .into_iter()
        .map(|(key, (name, mine, theirs))| (!broad.contains(key), mine.min(theirs), name))
        .filter(|(_, books, _)| *books >= GENRE_WORKS)
        // The first by name of equals.
        .max_by_key(|(narrow, books, name)| (*narrow, *books, std::cmp::Reverse(*name)))
        .map(|(_, _, name)| name.to_string())
}

/// The books each patron finished, of those the caller may see.
fn finished_by_patron<'a>(
    finished: &'a [FinishedWork],
    visible: &BTreeMap<String, LibraryWorkRow>,
) -> BTreeMap<i64, BTreeSet<&'a str>> {
    let mut of: BTreeMap<i64, BTreeSet<&str>> = BTreeMap::new();
    for book in finished {
        if visible.contains_key(&book.work_id) {
            of.entry(book.user_id).or_default().insert(&book.work_id);
        }
    }
    of
}

/// The books of `finished` that others than `me` finished and `me` did not,
/// each with who did, the last to do so first.
fn finished_by_others(finished: &[FinishedWork], me: i64) -> BTreeMap<&str, Vec<i64>> {
    let mine: BTreeSet<&str> = finished
        .iter()
        .filter(|book| book.user_id == me)
        .map(|book| book.work_id.as_str())
        .collect();
    let mut theirs: Vec<&FinishedWork> = finished
        .iter()
        .filter(|book| !mine.contains(book.work_id.as_str()))
        .collect();
    theirs.sort_by_key(|book| (std::cmp::Reverse((book.day, book.at)), book.user_id));
    let mut by: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for book in theirs {
        by.entry(&book.work_id).or_default().push(book.user_id);
    }
    by
}

/// Shows the patrons whose taste is closest to the caller's, and books
/// others finished that fit it. Only patrons who show their listening are
/// in it, and a caller who hides theirs, or a library that turned it off,
/// gets nobody (`state`). Both lists are empty until the caller has a taste
/// of their own.
#[utoipa::path(
    get,
    path = "/api/stats/taste",
    responses(
        (status = 200, description = "The closest patrons and the books, or why there are none.", body = TasteStats),
        (status = 401, description = "The session ended since the request was admitted.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The caller is the operator, who has no listening.", body = ErrorMessage, example = json!({"error": "only a patron has listening of their own"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn taste_stats(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<TasteStats>, WorksError> {
    let failed = |err: LibraryError| read_failed(ROUTE, &err);
    let library = state.library_snapshot().await;
    let reader = Reader::of(&state, &library, &headers, ROUTE).await?;
    let me = reader.patron()?;
    let mut answer = TasteStats {
        state: PatronStatsState::On,
        closest: Vec::new(),
        fitting: Vec::new(),
        patrons: Vec::new(),
        works: Vec::new(),
    };
    let faces: Vec<PatronFace> = match shown_to(&library, me).await.map_err(failed)? {
        Shown::Nobody(why) => {
            answer.state = why;
            return Ok(Json(answer));
        }
        Shown::Patrons(faces, _) => faces,
    };
    let everyone: Vec<i64> = faces.iter().map(|face| face.user_id).collect();
    let others: Vec<i64> = everyone.iter().copied().filter(|id| *id != me).collect();
    if others.is_empty() {
        return Ok(Json(answer));
    }
    let scope = reader.scope.as_ref();
    let Some(taste) = taste_in_scope(&state, &library, &headers, scope, ROUTE).await else {
        return Ok(Json(answer));
    };
    let compare = async {
        match taste_of(&library, me).await? {
            Some(mine) => closest_to(&library, &mine, &others).await,
            None => Ok(Vec::new()),
        }
    };
    let (closest, finished) =
        tokio::try_join!(compare, library.finished_works(&everyone)).map_err(failed)?;

    let by = finished_by_others(&finished, me);
    let matching: Vec<(MatchPercent, &str)> = by
        .keys()
        .filter_map(|work| Some((shown(taste.work_fit(work))?, *work)))
        .filter(|(percent, _)| percent.get() >= FITS_FROM)
        .collect();
    let named: BTreeSet<i64> = closest.iter().map(|(user_id, _)| *user_id).collect();
    let visible = visible_works(
        &library,
        finished
            .iter()
            .filter(|book| {
                (!named.is_empty() && book.user_id == me) || named.contains(&book.user_id)
            })
            .map(|book| book.work_id.clone())
            .chain(matching.iter().map(|(_, work)| (*work).to_string())),
        scope,
    )
    .await
    .map_err(failed)?;

    if !closest.is_empty() {
        let books = finished_by_patron(&finished, &visible);
        let compared: BTreeSet<String> = books
            .iter()
            .filter(|(user_id, _)| **user_id == me || named.contains(user_id))
            .flat_map(|(_, works)| works.iter().map(|work| (*work).to_string()))
            .collect();
        let compared: Vec<String> = compared.into_iter().collect();
        let genres = library
            .facet_values_of_works(&compared, WorkFacet::Genre)
            .await
            .map_err(failed)?;
        let broad = broad_genres();
        let none = BTreeSet::new();
        let of = |user_id: i64| books.get(&user_id).unwrap_or(&none);
        answer.closest = closest
            .into_iter()
            .map(|(user_id, alike)| AlikeJson {
                user_id,
                alike,
                genre: shared_genre(of(me), of(user_id), &genres, &broad),
            })
            .collect();
    }

    let mut fitting: Vec<(MatchPercent, &str)> = matching
        .into_iter()
        .filter(|(_, work)| visible.contains_key(*work))
        .collect();
    let ids: Vec<String> = fitting.iter().map(|(_, id)| (*id).to_string()).collect();
    let (heard, listened) = tokio::try_join!(
        library.work_listening(me, &ids),
        listened_works(&library, me)
    )
    .map_err(failed)?;
    fitting.retain(|(_, work)| {
        !listened.contains(*work)
            && heard
                .get(*work)
                .is_none_or(|heard| !heard.is_started && !heard.is_finished)
    });
    let readers = |work: &str| by.get(work).map_or(0, Vec::len);
    fitting.sort_by_key(|(percent, work)| {
        (
            std::cmp::Reverse((percent.get(), readers(work))),
            work.to_string(),
        )
    });
    fitting.truncate(FITTING);
    let rows = fitting
        .iter()
        .filter_map(|(_, work)| visible.get(*work).cloned())
        .collect();
    answer.works = summaries(&state, &library, Some(me), Some(&taste), rows, ROUTE).await?;
    answer.fitting = fitting
        .iter()
        .map(|(_, work)| FittingJson {
            work_id: (*work).to_string(),
            finished_by: by.get(work).cloned().unwrap_or_default(),
        })
        .collect();

    let named: BTreeSet<i64> = answer
        .closest
        .iter()
        .map(|patron| patron.user_id)
        .chain(
            answer
                .fitting
                .iter()
                .flat_map(|book| &book.finished_by)
                .copied(),
        )
        .collect();
    let files = profile::files_dir(&state).await;
    answer.patrons = faces
        .into_iter()
        .filter(|patron| named.contains(&patron.user_id))
        .map(|patron| face(patron, files.as_deref(), &state.covers))
        .collect();
    Ok(Json(answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `work` in the genre `key`.
    fn genre(work: &str, key: &str) -> WorkFacetValue {
        WorkFacetValue {
            work_id: work.into(),
            key: key.into(),
            value: key.to_uppercase(),
        }
    }

    #[test]
    fn the_shared_genre_is_the_narrow_one_both_finished_the_most_of() {
        let genres: Vec<WorkFacetValue> = ["a", "b", "c", "d"]
            .into_iter()
            .map(|work| genre(work, "fiction"))
            .chain([
                genre("a", "gothic"),
                genre("b", "gothic"),
                genre("a", "western"),
            ])
            .collect();
        let broad = BTreeSet::from(["fiction"]);
        let shared = |one: &[&str], other: &[&str]| {
            shared_genre(
                &one.iter().copied().collect(),
                &other.iter().copied().collect(),
                &genres,
                &broad,
            )
        };
        assert_eq!(
            shared(&["a", "b", "c"], &["a", "b", "d"]).as_deref(),
            Some("GOTHIC")
        );
        assert_eq!(
            shared(&["a", "c"], &["b", "d"]).as_deref(),
            Some("FICTION"),
            "one gothic book each is no liking yet"
        );
        assert_eq!(shared(&["a"], &["a", "b"]), None);
    }
}
