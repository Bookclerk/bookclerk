//! `GET /api/stats/me`: a patron's own listening.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use bookclerk_library::{
    current_run, longest_run, longest_sitting, slot_start, EditionListening, FinishedWork,
    GoalKind, LibraryStore, ListeningGoal, SlotListening, StatsZone, WorkFacet, LISTENED_DAY_MS,
};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::Serialize;

use super::{
    back, month_of, most_heard, parse_stats_query, refused, values_of, visible_works, year_start,
    HeardName, Named, Reader, Span, SpanJson, StatsQuery,
};
use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{read_failed, WorkSummaryJson, WorksError};

/// The route these errors are logged under.
const ROUTE: &str = "GET /api/stats/me";

/// How many days the calendar goes back: 53 weeks, so a year of whole
/// weeks fills whatever day today is.
const CALENDAR_DAYS: u64 = 371;

/// How many finished books the year in books lists.
const YEAR_BOOKS: usize = 100;

/// One day of the calendar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct HeardDay {
    /// The day.
    #[schema(example = "2026-12-22")]
    day: NaiveDate,
    /// Time heard on it, in milliseconds.
    #[schema(example = 5_400_000)]
    listened_ms: u64,
}

/// One month of the history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct HeardMonth {
    /// The year and month.
    #[schema(example = "2026-12")]
    month: String,
    /// Time heard in it, in milliseconds.
    #[schema(example = 54_000_000)]
    listened_ms: u64,
}

/// Days in a row with listening on each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct RunJson {
    /// The first of them.
    #[schema(example = "2026-07-16")]
    from: NaiveDate,
    /// How many.
    #[schema(example = 24)]
    days: u32,
}

impl From<bookclerk_library::Run> for RunJson {
    fn from(run: bookclerk_library::Run) -> Self {
        Self {
            from: run.from,
            days: run.days,
        }
    }
}

/// The caller's goal, and how far they are this calendar year.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct GoalJson {
    /// What it counts.
    kind: GoalKind,
    /// How many they aim for.
    #[schema(example = 12)]
    target: u32,
    /// How many they have: books finished, or whole hours listened.
    #[schema(example = 7)]
    done: u64,
}

impl GoalJson {
    /// How many they have.
    #[cfg(test)]
    pub(super) fn done(&self) -> u64 {
        self.done
    }
}

/// The caller's longest sitting: quarter hours in a row, each with
/// listening in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SittingJson {
    /// When it began, to the quarter hour (RFC 3339).
    #[schema(example = "2026-01-18T21:15:00Z")]
    started_at: DateTime<Utc>,
    /// Time heard in it, in milliseconds.
    #[schema(example = 12_300_000)]
    listened_ms: u64,
    /// The book most of it went to; absent when the caller may not see it
    /// or the library no longer has it.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: Option<String>,
}

/// The book the caller finished in the fewest days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct FastestJson {
    /// The book.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    pub(super) work_id: String,
    /// Days from the first one it was heard on to the one it was finished
    /// on, both included.
    #[schema(example = 2)]
    pub(super) days: u32,
}

/// The caller's records over their whole history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct RecordsJson {
    /// The longest sitting.
    sitting: Option<SittingJson>,
    /// The fastest finish, of the books at least half of which was heard
    /// where the library saw it.
    fastest: Option<FastestJson>,
    /// The longest book they finished.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    longest_work_id: Option<String>,
    /// The most days in a row.
    run: Option<RunJson>,
}

/// The caller's calendar year so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct YearJson {
    /// The year.
    #[schema(example = 2026)]
    year: i32,
    /// Time heard in it, in milliseconds.
    #[schema(example = 720_000_000)]
    listened_ms: u64,
    /// How many books they finished in it.
    #[schema(example = 11)]
    finished: usize,
    /// Up to 100 of those the caller may see, the last finished first.
    #[schema(example = json!(["0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"]))]
    work_ids: Vec<String>,
    /// The most days in a row in it.
    run: Option<RunJson>,
}

/// Answer of `GET /api/stats/me`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct MyStats {
    /// The days the totals are over.
    span: SpanJson,
    /// Time heard, in milliseconds.
    #[schema(example = 54_000_000)]
    listened_ms: u64,
    /// The same over the stretch before: as many days, or the same days of
    /// last year. Absent for the whole history.
    #[schema(example = 39_600_000)]
    listened_before_ms: Option<u64>,
    /// How many books they finished.
    #[schema(example = 2)]
    finished: usize,
    /// The same over the stretch before.
    #[schema(example = 1)]
    finished_before: Option<usize>,
    /// How many days the period has had so far.
    #[schema(example = 30)]
    days: u32,
    /// On how many of them they listened for a minute or more.
    #[schema(example = 21)]
    days_listened: usize,
    /// Days in a row up to today, or up to yesterday while today has none.
    current_run: Option<RunJson>,
    /// The days of the last 53 weeks with listening, in order.
    calendar: Vec<HeardDay>,
    /// Every month since the first with listening, those without included.
    months: Vec<HeardMonth>,
    /// Time heard in each hour of the day in the period, from midnight:
    /// 24 values, in milliseconds.
    #[schema(example = json!([0, 0, 0, 0, 0, 0, 900_000, 1_800_000, 600_000, 0, 0, 0, 0, 0, 0, 0, 0, 1_200_000, 0, 0, 0, 2_700_000, 1_500_000, 0]))]
    hours: Vec<u64>,
    /// Time heard on each day of the week in the period, from Monday: 7
    /// values, in milliseconds.
    #[schema(example = json!([3_600_000, 0, 5_400_000, 1_800_000, 0, 7_200_000, 2_700_000]))]
    weekdays: Vec<u64>,
    /// Their goal for the year; absent when they set none.
    goal: Option<GoalJson>,
    /// The authors they heard most in the period.
    authors: Vec<HeardName>,
    /// The narrators they heard most in the period.
    narrators: Vec<HeardName>,
    /// The broad genres they heard most in the period.
    genres: Vec<HeardName>,
    /// Their records over the whole history.
    records: RecordsJson,
    /// Their calendar year.
    year: YearJson,
    /// The works named above, each once.
    works: Vec<WorkSummaryJson>,
}

/// One patron's history as the page reads it.
pub(super) struct History {
    /// The zone their days are counted in.
    zone: StatsZone,
    /// The day it is there.
    pub(super) today: NaiveDate,
    /// Every quarter hour with listening, in order.
    slots: Vec<SlotListening>,
    /// Time heard by day.
    days: BTreeMap<NaiveDate, u64>,
    /// The books they finished.
    finished: Vec<FinishedWork>,
}

impl History {
    /// Sorts a history by day.
    pub(super) fn new(
        zone: StatsZone,
        now: DateTime<Utc>,
        slots: Vec<SlotListening>,
        finished: Vec<FinishedWork>,
    ) -> Self {
        let mut days: BTreeMap<NaiveDate, u64> = BTreeMap::new();
        for heard in &slots {
            let day = days.entry(zone.day(heard.slot)).or_default();
            *day = day.saturating_add(heard.listened_ms);
        }
        Self {
            zone,
            today: zone.today(now),
            slots,
            days,
            finished,
        }
    }

    /// Time heard on the days of `span`.
    pub(super) fn listened(&self, span: Span) -> u64 {
        self.days
            .iter()
            .filter(|(day, _)| span.holds(**day))
            .fold(0, |sum, (_, ms)| sum.saturating_add(*ms))
    }

    /// The days of `span` that count as listened on.
    pub(super) fn listened_days(&self, span: Span) -> BTreeSet<NaiveDate> {
        self.days
            .iter()
            .filter(|(day, ms)| span.holds(**day) && **ms >= LISTENED_DAY_MS)
            .map(|(day, _)| *day)
            .collect()
    }

    /// How many books were finished on the days of `span`. One whose day
    /// is not known counts in the whole history only.
    pub(super) fn finished_in(&self, span: Span) -> usize {
        self.finished
            .iter()
            .filter(|book| {
                book.day_in(self.zone)
                    .map_or(span.from.is_none(), |day| span.holds(day))
            })
            .count()
    }

    /// The calendar year so far.
    pub(super) fn this_year(&self) -> Span {
        Span {
            from: Some(year_start(self.today)),
            to: self.today,
        }
    }

    /// The days of the calendar with listening.
    pub(super) fn calendar(&self) -> Vec<HeardDay> {
        let span = Span {
            from: Some(back(self.today, CALENDAR_DAYS - 1)),
            to: self.today,
        };
        self.days
            .iter()
            .filter(|(day, _)| span.holds(**day))
            .map(|(day, listened_ms)| HeardDay {
                day: *day,
                listened_ms: *listened_ms,
            })
            .collect()
    }

    /// Every month from the first with listening to this one.
    pub(super) fn months(&self) -> Vec<HeardMonth> {
        let Some(first) = self.days.keys().next() else {
            return Vec::new();
        };
        let mut heard: BTreeMap<String, u64> = months(*first, self.today)
            .into_iter()
            .map(|month| (month, 0))
            .collect();
        for (day, ms) in &self.days {
            let month = heard.entry(month_of(*day)).or_default();
            *month = month.saturating_add(*ms);
        }
        heard
            .into_iter()
            .map(|(month, listened_ms)| HeardMonth { month, listened_ms })
            .collect()
    }

    /// Time heard in each hour of the day on the days of `span`.
    pub(super) fn hours(&self, span: Span) -> Vec<u64> {
        let mut hours = vec![0u64; 24];
        for heard in &self.slots {
            if !span.holds(self.zone.day(heard.slot)) {
                continue;
            }
            if let Some(hour) = hours.get_mut(self.zone.hour(heard.slot)) {
                *hour = hour.saturating_add(heard.listened_ms);
            }
        }
        hours
    }

    /// Time heard on each day of the week on the days of `span`.
    pub(super) fn weekdays(&self, span: Span) -> Vec<u64> {
        let mut weekdays = vec![0u64; 7];
        for (day, ms) in self.days.iter().filter(|(day, _)| span.holds(**day)) {
            let at = usize::try_from(day.weekday().num_days_from_monday()).unwrap_or(0);
            if let Some(weekday) = weekdays.get_mut(at) {
                *weekday = weekday.saturating_add(*ms);
            }
        }
        weekdays
    }

    /// How far the year has come towards `goal`.
    pub(super) fn goal(&self, goal: ListeningGoal) -> GoalJson {
        let year = self.this_year();
        GoalJson {
            kind: goal.kind,
            target: goal.target,
            done: match goal.kind {
                GoalKind::Books => u64::try_from(self.finished_in(year)).unwrap_or(u64::MAX),
                GoalKind::Hours => self.listened(year) / 3_600_000,
            },
        }
    }

    /// The books finished this year, the last one first.
    pub(super) fn finished_this_year(&self) -> Vec<&FinishedWork> {
        let year = self.this_year();
        let mut books: Vec<&FinishedWork> = self
            .finished
            .iter()
            .filter(|book| book.day_in(self.zone).is_some_and(|day| year.holds(day)))
            .collect();
        books.sort_by(|a, b| {
            b.day_in(self.zone)
                .cmp(&a.day_in(self.zone))
                .then_with(|| a.work_id.cmp(&b.work_id))
        });
        books
    }
}

/// The months from `from`'s to `to`'s, both included.
pub(super) fn months(from: NaiveDate, to: NaiveDate) -> Vec<String> {
    let mut months = Vec::new();
    let mut at = from.with_day(1).unwrap_or(from);
    while at <= to {
        months.push(month_of(at));
        let Some(next) = at.checked_add_months(chrono::Months::new(1)) else {
            break;
        };
        at = next;
    }
    months
}

/// The book finished in the fewest days, first heard to finished, among
/// those the library saw at least half of.
///
/// # Arguments
///
/// * `history` - The patron's history.
/// * `heard` - Their listening by edition.
/// * `work_of` - The work of each edition.
/// * `lengths` - Minutes of each work they may see whose length is known.
pub(super) fn fastest(
    history: &History,
    heard: &[EditionListening],
    work_of: &BTreeMap<String, String>,
    lengths: &BTreeMap<String, u64>,
) -> Option<FastestJson> {
    // First slot and time in all, by work.
    let mut seen: BTreeMap<&str, (i64, u64)> = BTreeMap::new();
    for edition in heard {
        let Some(work) = work_of.get(&edition.edition_id) else {
            continue;
        };
        let of = seen.entry(work).or_insert((edition.first_slot, 0));
        of.0 = of.0.min(edition.first_slot);
        of.1 = of.1.saturating_add(edition.total_ms);
    }
    history
        .finished
        .iter()
        .filter_map(|book| {
            let (first, listened_ms) = seen.get(book.work_id.as_str())?;
            let half_ms = lengths.get(&book.work_id)?.saturating_mul(30_000);
            let days = (book.day_in(history.zone)? - history.zone.day(*first)).num_days();
            (*listened_ms >= half_ms && days >= 0).then_some(FastestJson {
                work_id: book.work_id.clone(),
                days: u32::try_from(days).ok()?.saturating_add(1),
            })
        })
        .min_by(|a, b| (a.days, &a.work_id).cmp(&(b.days, &b.work_id)))
}

/// The edition most of a sitting went to.
///
/// # Errors
///
/// Returns the read error.
async fn sitting_edition(
    library: &LibraryStore,
    user_id: i64,
    slots: std::ops::Range<i64>,
) -> Result<Option<String>, bookclerk_library::LibraryError> {
    Ok(library
        .listening_by_edition(&[user_id], slots)
        .await?
        .into_iter()
        .filter(|edition| edition.listened_ms > 0)
        .max_by_key(|edition| edition.listened_ms)
        .map(|edition| edition.edition_id))
}

/// Shows the caller's own listening: totals, streaks, a calendar, when they
/// listen, who they hear most, their goal and their records. It covers
/// everything the library recorded, players' offline sessions and an
/// Audiobookshelf server's included.
#[utoipa::path(
    get,
    path = "/api/stats/me",
    params(StatsQuery),
    responses(
        (status = 200, description = "The caller's listening.", body = MyStats),
        (status = 400, description = "The period or the zone does not exist.", body = ErrorMessage, example = json!({"error": "a period is week, month, year or all"})),
        (status = 401, description = "The session ended since the request was admitted.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The caller is the operator, who has no listening.", body = ErrorMessage, example = json!({"error": "only a patron has listening of their own"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn my_stats(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<StatsQuery>,
) -> Result<Json<MyStats>, WorksError> {
    let failed = |err: &bookclerk_library::LibraryError| read_failed(ROUTE, err);
    let ask = parse_stats_query(query.period.as_deref(), query.tz.as_deref())
        .map_err(|err| refused(ROUTE, &err))?;
    let library = state.library_snapshot().await;
    let reader = Reader::of(&state, &library, &headers, ROUTE).await?;
    let user_id = reader.patron()?;
    let settings = library
        .listening_settings(&[user_id])
        .await
        .map_err(|err| failed(&err))?
        .remove(&user_id)
        .unwrap_or_default();
    let zone = ask.zone.or(settings.time_zone).unwrap_or(StatsZone::UTC);
    let now = Utc::now();
    let span = Span::of(ask.period, zone.today(now));
    let before = span.before(ask.period);

    let everything = 0..i64::MAX;
    let history = History::new(
        zone,
        now,
        library
            .listening_slots(&[user_id], everything)
            .await
            .map_err(|err| failed(&err))?,
        library
            .finished_works(&[user_id])
            .await
            .map_err(|err| failed(&err))?,
    );
    let editions = library
        .listening_by_edition(&[user_id], span.slots(zone))
        .await
        .map_err(|err| failed(&err))?;
    let sitting = longest_sitting(&history.slots);
    let sitting_edition = match sitting {
        Some(sitting) => {
            let slots = sitting.slot..sitting.last_slot.saturating_add(1);
            sitting_edition(&library, user_id, slots)
                .await
                .map_err(|err| failed(&err))?
        }
        None => None,
    };
    let work_of = library
        .works_of_editions(
            editions
                .iter()
                .map(|edition| edition.edition_id.clone())
                .collect(),
        )
        .await
        .map_err(|err| failed(&err))?;
    let works = visible_works(
        &library,
        work_of
            .values()
            .cloned()
            .chain(history.finished.iter().map(|book| book.work_id.clone())),
        reader.scope.as_ref(),
    )
    .await
    .map_err(|err| failed(&err))?;

    // Time heard in the period, by work the caller may see.
    let mut heard: BTreeMap<String, u64> = BTreeMap::new();
    for edition in &editions {
        let Some(work) = work_of
            .get(&edition.edition_id)
            .filter(|work| works.contains_key(*work) && edition.listened_ms > 0)
        else {
            continue;
        };
        let ms = heard.entry(work.clone()).or_default();
        *ms = ms.saturating_add(edition.listened_ms);
    }
    let heard_ids: Vec<String> = heard.keys().cloned().collect();
    let (authors, narrators, genres) = tokio::try_join!(
        values_of(&library, &heard_ids, WorkFacet::Author),
        values_of(&library, &heard_ids, WorkFacet::Narrator),
        values_of(&library, &heard_ids, WorkFacet::Genre),
    )
    .map_err(|err| failed(&err))?;

    let mut named = Named::default();
    let year_books = history.finished_this_year();
    let year = YearJson {
        year: history.today.year(),
        listened_ms: history.listened(history.this_year()),
        finished: year_books.len(),
        work_ids: year_books
            .iter()
            .filter(|book| works.contains_key(&book.work_id))
            .take(YEAR_BOOKS)
            .map(|book| book.work_id.clone())
            .collect(),
        run: longest_run(&history.listened_days(history.this_year())).map(RunJson::from),
    };
    let every_day = history.listened_days(Span {
        from: None,
        to: history.today,
    });
    let lengths: BTreeMap<String, u64> = works
        .iter()
        .filter_map(|(id, work)| Some((id.clone(), work.length_minutes?)))
        .collect();
    let records = RecordsJson {
        sitting: sitting.map(|sitting| SittingJson {
            started_at: slot_start(sitting.slot),
            listened_ms: sitting.listened_ms,
            work_id: sitting_edition
                .and_then(|edition| work_of.get(&edition))
                .filter(|work| works.contains_key(*work))
                .cloned(),
        }),
        fastest: fastest(&history, &editions, &work_of, &lengths),
        longest_work_id: history
            .finished
            .iter()
            .filter_map(|book| Some((*lengths.get(&book.work_id)?, &book.work_id)))
            .max()
            .map(|(_, work)| work.clone()),
        run: longest_run(&every_day).map(RunJson::from),
    };
    for id in year
        .work_ids
        .iter()
        .chain(records.sitting.iter().filter_map(|it| it.work_id.as_ref()))
        .chain(records.fastest.iter().map(|it| &it.work_id))
        .chain(records.longest_work_id.iter())
    {
        named.add(id);
    }
    let from = span.from.or_else(|| history.days.keys().next().copied());
    let days = from.map_or(0, |from| (span.to - from).num_days().saturating_add(1));
    Ok(Json(MyStats {
        listened_ms: history.listened(span),
        listened_before_ms: before.map(|before| history.listened(before)),
        finished: history.finished_in(span),
        finished_before: before.map(|before| history.finished_in(before)),
        days: u32::try_from(days).unwrap_or(0),
        days_listened: history.listened_days(span).len(),
        current_run: current_run(&every_day, history.today).map(RunJson::from),
        calendar: history.calendar(),
        months: history.months(),
        hours: history.hours(span),
        weekdays: history.weekdays(span),
        goal: settings.goal.map(|goal| history.goal(goal)),
        authors: most_heard(&heard, &authors),
        narrators: most_heard(&heard, &narrators),
        genres: most_heard(&heard, &genres),
        records,
        year,
        works: named.summaries(&state, &library, &works, ROUTE).await?,
        span: SpanJson {
            period: ask.period,
            from,
            to: span.to,
            time_zone: zone.name(),
        },
    }))
}
