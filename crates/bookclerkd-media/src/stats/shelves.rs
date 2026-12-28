//! `GET /api/stats/library`: what the library holds.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use bookclerk_library::{
    parse_stats_query, FacetValue, FacetValuesOf, LibraryError, LibraryStore, ShelfWork, StatsZone,
    WorkFacet, WorkScope,
};
use bookclerkd_core::plugin_names::{store_id_of, store_ids};
use chrono::{NaiveDate, Utc};
use serde::Serialize;

use bookclerkd_works::entity_pages::series_to_finish;

use super::everyone::{shown_to, Shown};
use super::me::months;
use super::readers::{readers, ReadersJson};
use super::{
    back, broad_genres, day_of, month_of, refused, visible_works, Named, Reader, StatsQuery,
    TOP_NAMES,
};
use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{read_failed, WorkSummaryJson, WorksError};

/// The route these errors are logged under.
const ROUTE: &str = "GET /api/stats/library";

/// How many months the added chart covers, this one included.
const ADDED_MONTHS: u32 = 12;

/// How many genres the page draws.
const GENRES: usize = 8;

/// How many books each short list holds.
pub(super) const LISTED: usize = 4;

/// How many series to finish the page lists.
const OPEN_SERIES: usize = 4;

/// How many facet values one read asks for.
const VALUES_PAGE: u64 = 1_000;

/// Something the library holds a number of books of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct HeldName {
    /// The author, narrator, genre or store.
    #[schema(example = "Fantasy")]
    name: String,
    /// How many books.
    #[schema(example = 42)]
    works: u64,
}

/// Books added in one month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct AddedMonth {
    /// The year and month.
    #[schema(example = "2026-12")]
    month: String,
    /// How many books.
    #[schema(example = 3)]
    works: usize,
}

/// Books first published in one decade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct DecadeJson {
    /// Its first year.
    #[schema(example = 1990)]
    decade: i32,
    /// How many books.
    #[schema(example = 12)]
    works: usize,
}

/// Books of about one length.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct LengthJson {
    /// The hours the shortest of them has, included.
    #[schema(example = 6)]
    from_hours: u64,
    /// The hours they are all shorter than; absent for the longest group.
    #[schema(example = 12)]
    to_hours: Option<u64>,
    /// How many books.
    #[schema(example = 31)]
    works: usize,
}

/// A series the library holds some books of but not all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct OpenSeriesJson {
    /// The series.
    #[schema(example = "ser_923b1b33f6d5e7adca185a308b05436c")]
    series_id: String,
    /// Its name.
    #[schema(example = "The Expanse")]
    name: String,
    /// One of its books the library holds, for its cover.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// How many of its books the library holds, as the series' page counts
    /// them.
    #[schema(example = 7)]
    held: usize,
    /// How many books it is known to have, as the series' page counts them.
    #[schema(example = 9)]
    known: usize,
}

/// Answer of `GET /api/stats/library`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct LibraryHoldings {
    /// How many books the library holds.
    #[schema(example = 214)]
    books: usize,
    /// Minutes of audio in them: each counts its longest recording once.
    #[schema(example = 133_440)]
    minutes: u64,
    /// How many were added in the last 30 days.
    #[schema(example = 3)]
    added_lately: usize,
    /// How many authors wrote them.
    #[schema(example = 96)]
    authors: usize,
    /// How many narrators read them.
    #[schema(example = 120)]
    narrators: usize,
    /// How many series they are from.
    #[schema(example = 38)]
    series: usize,
    /// Books added in each of the last 12 months, this one last.
    added: Vec<AddedMonth>,
    /// The broad genres with the most books. A book can be in several.
    genres: Vec<HeldName>,
    /// When the books came out, by decade, in order. Books whose date no
    /// source gave are left out, and so are the decades without any.
    decades: Vec<DecadeJson>,
    /// How long the books are. Books of unknown length are left out.
    lengths: Vec<LengthJson>,
    /// The authors with the most books.
    top_authors: Vec<HeldName>,
    /// The narrators with the most books.
    top_narrators: Vec<HeldName>,
    /// The stores the books came from, by plugin id, the most books first.
    sources: Vec<HeldName>,
    /// The longest books, the longest first.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    longest: Vec<String>,
    /// The books added last, the newest first.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    newest: Vec<String>,
    /// Series to finish: those that lack the fewest books first.
    open_series: Vec<OpenSeriesJson>,
    /// What patrons played and liked of it. Absent while the library or the
    /// caller hides patrons' listening, and for the operator.
    readers: Option<ReadersJson>,
    /// The works named above, each once.
    works: Vec<WorkSummaryJson>,
}

/// Every value the held works have in one facet.
///
/// # Errors
///
/// Returns the read error.
async fn held_values(
    library: &LibraryStore,
    facet: WorkFacet,
    scope: Option<&WorkScope>,
) -> Result<Vec<FacetValue>, LibraryError> {
    let mut values = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let page = library
            .library_facet_values(
                FacetValuesOf::Facet(facet),
                after.as_deref(),
                VALUES_PAGE,
                scope,
            )
            .await?;
        values.extend(page.values);
        match page.next {
            Some(next) => after = Some(next),
            None => return Ok(values),
        }
    }
}

/// The `most` values with the most books.
fn top(mut values: Vec<FacetValue>, most: usize) -> Vec<HeldName> {
    values.sort_by(|a, b| {
        b.works
            .cmp(&a.works)
            .then_with(|| a.value.cmp(&b.value))
            .then_with(|| a.key.cmp(&b.key))
    });
    values
        .into_iter()
        .take(most)
        .map(|value| HeldName {
            name: value.value,
            works: value.works,
        })
        .collect()
}

/// What the shelf adds up to by day, date and length.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Shelf {
    /// Minutes of audio.
    pub(super) minutes: u64,
    /// Books added in the last 30 days.
    pub(super) added_lately: usize,
    /// Books added by month.
    pub(super) added: Vec<AddedMonth>,
    /// Books by decade.
    pub(super) decades: Vec<DecadeJson>,
    /// Books by length.
    pub(super) lengths: Vec<LengthJson>,
    /// The longest books.
    pub(super) longest: Vec<String>,
    /// The newest books.
    pub(super) newest: Vec<String>,
}

impl Shelf {
    /// Adds up `works` as of `today` in `zone`.
    pub(super) fn of(works: &[ShelfWork], zone: StatsZone, today: NaiveDate) -> Self {
        /// Where the length groups part, in hours.
        const CUTS: [u64; 4] = [0, 6, 12, 18];
        let lately = back(today, 29);
        let first = today
            .checked_sub_months(chrono::Months::new(ADDED_MONTHS - 1))
            .unwrap_or(today);
        let mut added: BTreeMap<String, usize> = months(first, today)
            .into_iter()
            .map(|month| (month, 0))
            .collect();
        let mut decades: BTreeMap<i32, usize> = BTreeMap::new();
        let mut lengths = [0usize; CUTS.len()];
        let mut shelf = Self::default();
        for work in works {
            if let Some(day) = day_of(zone, &work.added_at) {
                if day >= lately {
                    shelf.added_lately += 1;
                }
                if let Some(month) = added.get_mut(&month_of(day)) {
                    *month += 1;
                }
            }
            if let Some(year) = work.published_year {
                *decades.entry(year.div_euclid(10) * 10).or_default() += 1;
            }
            if let Some(minutes) = work.length_minutes {
                shelf.minutes = shelf.minutes.saturating_add(minutes);
                let group = CUTS.iter().rposition(|cut| minutes >= cut * 60);
                if let Some(count) = group.and_then(|group| lengths.get_mut(group)) {
                    *count += 1;
                }
            }
        }
        shelf.added = added
            .into_iter()
            .map(|(month, works)| AddedMonth { month, works })
            .collect();
        shelf.decades = decades
            .into_iter()
            .map(|(decade, works)| DecadeJson { decade, works })
            .collect();
        shelf.lengths = CUTS
            .iter()
            .zip(lengths)
            .enumerate()
            .map(|(at, (from_hours, works))| LengthJson {
                from_hours: *from_hours,
                to_hours: CUTS.get(at + 1).copied(),
                works,
            })
            .collect();
        shelf.longest = first_by(works, LISTED, |work| work.length_minutes.unwrap_or(0));
        shelf.newest = first_by(works, LISTED, added_rank);
        shelf
    }
}

/// When a work was added, as a rank.
pub(super) fn added_rank(work: &ShelfWork) -> i64 {
    chrono::DateTime::parse_from_rfc3339(&work.added_at).map_or(i64::MIN, |at| at.timestamp())
}

/// The `most` works with the highest `rank`, the highest first and equals by
/// id.
pub(super) fn first_by<K: Ord>(
    works: &[ShelfWork],
    most: usize,
    rank: impl Fn(&ShelfWork) -> K,
) -> Vec<String> {
    let mut ranked: Vec<(std::cmp::Reverse<K>, &str)> = works
        .iter()
        .map(|work| (std::cmp::Reverse(rank(work)), work.work_id.as_str()))
        .collect();
    ranked.sort_unstable();
    ranked
        .into_iter()
        .take(most)
        .map(|(_, id)| id.to_string())
        .collect()
}

/// Shows what the library holds: how much, when it was added, its genres,
/// people and lengths, and which series it could finish. A patron's answer
/// covers the books they may see. The period does not change it.
#[utoipa::path(
    get,
    path = "/api/stats/library",
    params(StatsQuery),
    responses(
        (status = 200, description = "What the library holds.", body = LibraryHoldings),
        (status = 400, description = "The period or the zone does not exist.", body = ErrorMessage, example = json!({"error": "that is not the name of a time zone"})),
        (status = 401, description = "The session ended since the request was admitted.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn library_stats(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<StatsQuery>,
) -> Result<Json<LibraryHoldings>, WorksError> {
    let failed = |err: LibraryError| read_failed(ROUTE, &err);
    let ask = parse_stats_query(query.period.as_deref(), query.tz.as_deref())
        .map_err(|err| refused(ROUTE, &err))?;
    let library = state.library_snapshot().await;
    let reader = Reader::of(&state, &library, &headers, ROUTE).await?;
    let scope = reader.scope.as_ref();
    let saved = match (ask.zone, reader.user_id) {
        (None, Some(user_id)) => library
            .listening_settings(&[user_id])
            .await
            .map_err(failed)?
            .remove(&user_id)
            .and_then(|settings| settings.time_zone),
        _ => None,
    };
    let zone = ask.zone.or(saved).unwrap_or(StatsZone::UTC);
    let (works, authors, narrators, series, genres, sources) = tokio::try_join!(
        library.shelf_works(scope),
        held_values(&library, WorkFacet::Author, scope),
        held_values(&library, WorkFacet::Narrator, scope),
        held_values(&library, WorkFacet::Series, scope),
        held_values(&library, WorkFacet::Genre, scope),
        held_values(&library, WorkFacet::Source, scope),
    )
    .map_err(failed)?;
    let open_series = series_to_finish(&state, &library, scope, OPEN_SERIES, ROUTE).await?;
    let shelf = Shelf::of(&works, zone, zone.today(Utc::now()));
    let broad: BTreeSet<&str> = broad_genres();
    let genres = genres
        .into_iter()
        .filter(|genre| broad.contains(genre.key.as_str()))
        .collect();
    let shown = match reader.user_id {
        Some(user_id) => match shown_to(&library, user_id).await.map_err(failed)? {
            Shown::Patrons(faces, _) => Some(faces),
            Shown::Nobody(_) => None,
        },
        None => None,
    };
    let readers = match shown {
        Some(faces) => {
            let ids: Vec<i64> = faces.iter().map(|face| face.user_id).collect();
            Some(readers(&library, &works, &ids).await.map_err(failed)?)
        }
        None => None,
    };
    let mut named = Named::default();
    for id in shelf
        .longest
        .iter()
        .chain(&shelf.newest)
        .chain(open_series.iter().map(|series| &series.work_id))
        .chain(readers.iter().flat_map(|readers| {
            let loved = readers.loved.iter().map(|loved| &loved.work_id);
            readers.waiting.iter().chain(loved)
        }))
    {
        named.add(id);
    }
    let rows = visible_works(&library, named.ids.iter().cloned(), scope)
        .await
        .map_err(failed)?;
    let stores = store_ids(&*state.sources.read().await);
    Ok(Json(LibraryHoldings {
        books: works.len(),
        minutes: shelf.minutes,
        added_lately: shelf.added_lately,
        authors: authors.len(),
        narrators: narrators.len(),
        series: series.len(),
        added: shelf.added,
        genres: top(genres, GENRES),
        decades: shelf.decades,
        lengths: shelf.lengths,
        top_authors: top(authors, TOP_NAMES),
        top_narrators: top(narrators, TOP_NAMES),
        sources: top(sources, usize::MAX)
            .into_iter()
            .map(|held| HeldName {
                name: store_id_of(&stores, &held.name),
                works: held.works,
            })
            .collect(),
        longest: shelf.longest,
        newest: shelf.newest,
        open_series: open_series
            .into_iter()
            .map(|series| OpenSeriesJson {
                series_id: series.series.id,
                name: series.series.name,
                work_id: series.work_id,
                held: series.count.held,
                known: series.count.books,
            })
            .collect(),
        readers,
        works: named.summaries(&state, &library, &rows, ROUTE).await?,
    }))
}
