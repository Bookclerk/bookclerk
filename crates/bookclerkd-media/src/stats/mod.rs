//! Listening and library stats: what the Stats page shows.
//!
//! - `GET /api/stats/me`: the caller's own listening ([`me`]);
//! - `GET /api/stats/patrons`: the patrons' listening, as they show it to
//!   each other ([`everyone`]);
//! - `GET /api/stats/taste`: the patrons whose taste is closest to the
//!   caller's, and books others finished that fit it ([`taste`]);
//! - `GET /api/stats/library`: what the library holds ([`shelves`]);
//! - `PATCH /api/stats/settings` and `PUT /api/stats/goal`: the caller's
//!   goal and zone, and the library's shared goal ([`settings`]).
//!
//! Every total is added up from the quarter hours the library keeps of all
//! listening (`listening_slots`), so none is cut off, and days start at
//! midnight in the reader's own zone. An answer carries the works it names
//! once, in `works`, and only those inside the reader's patron scope: time
//! heard in a book they may no longer see still counts, but the book, its
//! people and its genres are not named. See `docs/server/stats.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::{
    parse_stats_query, LibraryError, LibraryStore, LibraryWorkRow, StatsPeriod, StatsZone,
    WorkFacet, WorkFacetValue, WorkScope,
};
use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, read_failed, summaries, WorkSummaryJson, WorksError};

pub mod everyone;
pub mod me;
pub mod readers;
pub mod settings;
pub mod shelves;
pub mod taste;

/// How many names a list of authors, narrators or genres holds.
const TOP_NAMES: usize = 5;

/// Query of the stats pages.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct StatsQuery {
    /// What the page covers: `week` (the last 7 days), `month` (the last
    /// 30 days, the default), `year` (this calendar year) or `all`.
    #[param(example = "year")]
    period: Option<String>,
    /// IANA name of the zone days are counted in; the caller's saved zone
    /// when absent, or UTC.
    #[param(example = "Europe/Paris")]
    tz: Option<String>,
}

/// Who asks, and what they may see.
struct Reader {
    /// The patron; `None` for the operator, or a session of nobody.
    user_id: Option<i64>,
    /// The works they may see; `None` for all of them.
    scope: Option<WorkScope>,
}

impl Reader {
    /// Identifies the caller.
    ///
    /// # Errors
    ///
    /// A 401 when they are signed out; a 500 when the library cannot be
    /// read.
    async fn of(
        state: &AppState,
        library: &LibraryStore,
        headers: &HeaderMap,
        route: &str,
    ) -> Result<Self, WorksError> {
        use crate::auth::CallerSubject;
        let scope = caller_scope(state, library, headers, route).await?;
        // `caller_scope` answered for a caller who is signed out or
        // cannot be read; one who became so since names nobody.
        let user_id = match crate::auth::caller_subject(state, library, headers).await {
            CallerSubject::Person(user_id) => user_id,
            CallerSubject::Operator | CallerSubject::SignedOut | CallerSubject::Unavailable => None,
        };
        Ok(Self { user_id, scope })
    }

    /// The patron asking.
    ///
    /// # Errors
    ///
    /// A 403 for the operator: listening belongs to a patron.
    fn patron(&self) -> Result<i64, WorksError> {
        self.user_id.ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(ErrorMessage::new(
                    "only a patron has listening of their own",
                )),
            )
        })
    }
}

/// A 400 for what the library refused, or the 500 of a failed read.
fn refused(route: &str, err: &LibraryError) -> WorksError {
    match err {
        LibraryError::Invalid(message) => {
            (StatusCode::BAD_REQUEST, Json(ErrorMessage::new(message)))
        }
        other => read_failed(route, other),
    }
}

/// Days of the reader's calendar, first and last included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    /// The first day; `None` for the whole history.
    from: Option<NaiveDate>,
    /// The last day.
    to: NaiveDate,
}

impl Span {
    /// The days `period` covers when it is `today`.
    fn of(period: StatsPeriod, today: NaiveDate) -> Self {
        let from = match period {
            StatsPeriod::Week => Some(back(today, 6)),
            StatsPeriod::Month => Some(back(today, 29)),
            StatsPeriod::Year => Some(year_start(today)),
            StatsPeriod::All => None,
        };
        Self { from, to: today }
    }

    /// The stretch it is compared with: as many days right before it, and
    /// for a year the same days of the year before. The whole history has
    /// none.
    fn before(self, period: StatsPeriod) -> Option<Self> {
        let from = self.from?;
        match period {
            StatsPeriod::Week => Some(Self {
                from: Some(back(from, 7)),
                to: back(from, 1),
            }),
            StatsPeriod::Month => Some(Self {
                from: Some(back(from, 30)),
                to: back(from, 1),
            }),
            StatsPeriod::Year => {
                let last = self.to.year() - 1;
                Some(Self {
                    from: from.with_year(last),
                    // February 29 has no last year.
                    to: self
                        .to
                        .with_year(last)
                        .or_else(|| back(self.to, 1).with_year(last))?,
                })
            }
            StatsPeriod::All => None,
        }
    }

    /// Whether `day` is one of its days.
    fn holds(self, day: NaiveDate) -> bool {
        self.from.is_none_or(|from| from <= day) && day <= self.to
    }

    /// The quarter hours of its days in `zone`.
    fn slots(self, zone: StatsZone) -> Range<i64> {
        let from = self.from.map_or(0, |from| zone.day_start(from));
        let to = self.to.succ_opt().unwrap_or(self.to);
        from..zone.day_start(to)
    }
}

/// `days` days before `day`.
fn back(day: NaiveDate, days: u64) -> NaiveDate {
    day.checked_sub_days(Days::new(days)).unwrap_or(day)
}

/// The first day of `day`'s year.
fn year_start(day: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(day.year(), 1, 1).unwrap_or(day)
}

/// `day`'s month as the answers write it (`2026-12`).
fn month_of(day: NaiveDate) -> String {
    day.format("%Y-%m").to_string()
}

/// A stretch of days as the answers write it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SpanJson {
    /// What was asked for.
    period: StatsPeriod,
    /// Its first day; for the whole history the first day anything was
    /// heard or added, absent when nothing was.
    #[schema(example = "2026-01-01")]
    from: Option<NaiveDate>,
    /// Its last day: today where the reader is.
    #[schema(example = "2026-12-23")]
    to: NaiveDate,
    /// IANA name of the zone the days are counted in.
    #[schema(example = "Europe/Paris")]
    time_zone: &'static str,
}

/// One name of a list with what was heard of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct HeardName {
    /// The author, narrator or genre.
    #[schema(example = "Ursula K. Le Guin")]
    name: String,
    /// Time heard, in milliseconds. A book with several authors counts in
    /// full for each.
    #[schema(example = 72_000_000)]
    listened_ms: u64,
    /// How many books that was.
    #[schema(example = 4)]
    works: usize,
}

/// The names of one facet of what was heard, the most heard first.
///
/// # Arguments
///
/// * `heard` - Time heard by work, in milliseconds.
/// * `values` - The works' values in the facet.
fn most_heard(heard: &BTreeMap<String, u64>, values: &[WorkFacetValue]) -> Vec<HeardName> {
    let mut names: BTreeMap<&str, HeardName> = BTreeMap::new();
    for value in values {
        let Some(ms) = heard.get(&value.work_id).filter(|ms| **ms > 0) else {
            continue;
        };
        let name = names.entry(&value.key).or_insert_with(|| HeardName {
            name: value.value.clone(),
            listened_ms: 0,
            works: 0,
        });
        name.listened_ms = name.listened_ms.saturating_add(*ms);
        name.works += 1;
    }
    let mut names: Vec<HeardName> = names.into_values().collect();
    names.sort_by(|a, b| {
        (b.listened_ms, b.works)
            .cmp(&(a.listened_ms, a.works))
            .then_with(|| a.name.cmp(&b.name))
    });
    names.truncate(TOP_NAMES);
    names
}

/// The ids of the genres that stand at the top of the vocabulary. A work's
/// genres carry every genre above them, so these alone sort every work
/// that has a genre into broad groups.
fn broad_genres() -> BTreeSet<&'static str> {
    bookclerk_genres::Vocabulary::bundled()
        .concepts()
        .iter()
        .filter(|concept| {
            concept.facet == bookclerk_genres::Facet::Genre && concept.parent.is_none()
        })
        .map(|concept| concept.id.as_str())
        .collect()
}

/// The works' values in one facet; only the broad genres of
/// [`WorkFacet::Genre`].
///
/// # Errors
///
/// Returns the read error.
async fn values_of(
    library: &LibraryStore,
    works: &[String],
    facet: WorkFacet,
) -> Result<Vec<WorkFacetValue>, LibraryError> {
    let mut values = library.facet_values_of_works(works, facet).await?;
    if facet == WorkFacet::Genre {
        let broad = broad_genres();
        values.retain(|value| broad.contains(value.key.as_str()));
    }
    Ok(values)
}

/// The works an answer names, each once, in the order they were first
/// named.
#[derive(Debug, Default)]
struct Named {
    /// Their ids.
    ids: Vec<String>,
}

impl Named {
    /// Names a work.
    fn add(&mut self, work_id: &str) {
        if !self.ids.iter().any(|id| id == work_id) {
            self.ids.push(work_id.to_string());
        }
    }

    /// The named works among `rows`, as the API lists works.
    ///
    /// # Errors
    ///
    /// A 500 when the covers' addresses cannot be read.
    async fn summaries(
        &self,
        state: &AppState,
        library: &LibraryStore,
        rows: &BTreeMap<String, LibraryWorkRow>,
        route: &str,
    ) -> Result<Vec<WorkSummaryJson>, WorksError> {
        let rows = self
            .ids
            .iter()
            .filter_map(|id| rows.get(id).cloned())
            .collect();
        summaries(state, library, None, None, rows, route).await
    }
}

/// The held works among `ids` the reader may see, by id.
///
/// # Errors
///
/// Returns the read error.
async fn visible_works(
    library: &LibraryStore,
    ids: impl IntoIterator<Item = String>,
    scope: Option<&WorkScope>,
) -> Result<BTreeMap<String, LibraryWorkRow>, LibraryError> {
    let ids: BTreeSet<String> = ids.into_iter().collect();
    let ids: Vec<String> = ids.into_iter().collect();
    Ok(library
        .held_works_among(&ids, scope)
        .await?
        .into_iter()
        .map(|row| (row.work_id.clone(), row))
        .collect())
}

/// The day a stored RFC 3339 time falls on in `zone`.
fn day_of(zone: StatsZone, at: &str) -> Option<NaiveDate> {
    let at = DateTime::parse_from_rfc3339(at).ok()?.with_timezone(&Utc);
    Some(zone.day(bookclerk_library::slot_of(at)))
}

#[cfg(test)]
mod tests;
