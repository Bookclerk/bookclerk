//! `GET /api/stats/patrons`: the patrons' listening, as they show it to
//! each other.
//!
//! Who is in it is decided here, on the server: nobody while the library's
//! `stats` switch is off or the caller hides their own listening, and never
//! a patron who hides theirs, in a total or by name. Where somebody is in a
//! book is a choice of its own (`places`), which the parts that need it
//! check too. Works outside the caller's scope are not named.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use bookclerk_control_plane::{patron_sharing, shared_listening_goal, PatronSharing};
use bookclerk_library::{
    current_run, longest_run, longest_sitting, parse_stats_query, slot_start, EditionListening,
    FinishedWork, FurthestPlace, LibraryError, LibraryStore, LibraryWorkRow, ListeningSettings,
    PatronFace, PatronShare, PlayingNow, QueueWisher, ReviewedWork, SlotListening, StatsPeriod,
    StatsZone, WorkFacet, LISTENED_DAY_MS,
};
use bookclerkd_auth::profile;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use serde::Serialize;

use super::{refused, values_of, visible_works, Named, Reader, Span, SpanJson, StatsQuery};
use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{read_failed, WorkSummaryJson, WorksError};
use crate::patron_places::{chapters_of, edition_patrons, face, EditionPatronsJson};

/// The route these errors are logged under.
const ROUTE: &str = "GET /api/stats/patrons";

/// How long after its player last reported a session still counts as
/// playing: players report every 15 to 60 seconds.
const PLAYING_FOR: TimeDelta = TimeDelta::seconds(120);

/// The longest a session open now may have been open.
const OPEN_FOR: TimeDelta = TimeDelta::days(2);

/// How far back the latest listens, the awards and the books read together
/// look, in days.
const LATELY_DAYS: i64 = 30;

/// How many events the latest listens hold.
const EVENTS: usize = 20;

/// How many books read together are listed.
const TOGETHER: usize = 4;

/// How many of the year's most played books are listed.
const MOST_PLAYED: usize = 4;

/// Most works one read together looks up for its caller, so a patron with
/// hundreds of open books does not cost hundreds of reads.
const TOGETHER_TRIED: usize = 12;

/// Time heard at night from which somebody is a night owl, in
/// milliseconds: half an hour.
const NIGHT_MS: u64 = 1_800_000;

/// A share of a book, in percent, from which somebody is halfway through
/// it, and up to which they still are.
const HALFWAY: std::ops::RangeInclusive<u64> = 45..=60;

/// Why an answer holds patrons or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum PatronStatsState {
    /// The patrons who show their listening are listed.
    On,
    /// The caller hides theirs, so they see nobody's.
    Hidden,
    /// The library does not let patrons see each other's listening.
    Off,
}

/// One patron's place on the leaderboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct BoardRow {
    /// The patron (`user_id` in `patrons`).
    #[schema(example = 7)]
    user_id: i64,
    /// Time heard in the period, in milliseconds.
    #[schema(example = 54_000_000)]
    listened_ms: u64,
    /// Books finished in it.
    #[schema(example = 2)]
    finished: usize,
    /// The most days in a row with listening in it, by the patron's own
    /// days.
    #[schema(example = 9)]
    longest_run: u32,
    /// Authors they first heard in it.
    #[schema(example = 3)]
    new_authors: usize,
}

/// Somebody listening right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct NowPlaying {
    /// The patron.
    #[schema(example = 7)]
    user_id: i64,
    /// The book.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// The number of the chapter that plays, from 1; absent when the
    /// recording has none, or the patron or the caller hides their place in
    /// a book.
    #[schema(example = 12)]
    chapter: Option<usize>,
}

/// What somebody did with a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum ListenKind {
    /// They heard it for the first time.
    Started,
    /// They are about halfway through.
    Halfway,
    /// They finished it.
    Finished,
    /// They wrote a review of it, or changed what it says.
    Reviewed,
}

/// One of the latest listens.
#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct ListenEvent {
    /// The patron.
    #[schema(example = 7)]
    user_id: i64,
    /// What they did.
    kind: ListenKind,
    /// The book.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// When, to the quarter hour (RFC 3339). With a `day` it only puts the
    /// event in order: the last they heard of the book that day, or the
    /// start of the day.
    #[schema(example = "2026-01-18T21:15:00Z")]
    at: DateTime<Utc>,
    /// The day by the patron's own calendar, when no more than that is
    /// known: they finished the book where the library did not see it.
    #[schema(example = "2026-01-18")]
    day: Option<NaiveDate>,
}

/// What an award is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum AwardKind {
    /// Most listening from 10 in the evening to 4 in the morning, by the
    /// patron's own clock.
    NightOwl,
    /// The longest sitting.
    LongestSitting,
    /// The most different broad genres.
    Explorer,
    /// The most days in a row up to today.
    OnARoll,
}

/// An award for the last 30 days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct AwardJson {
    /// What for.
    kind: AwardKind,
    /// Who has it.
    #[schema(example = 7)]
    user_id: i64,
    /// Time heard, in milliseconds, for `night_owl` and `longest_sitting`.
    #[schema(example = 15_120_000)]
    listened_ms: Option<u64>,
    /// How many genres for `explorer`, or days for `on_a_roll`.
    #[schema(example = 6)]
    count: Option<u32>,
}

/// A book the caller and others are in the middle of.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TogetherJson {
    /// The book.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// The edition the caller plays, which the places are counted in.
    #[schema(example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f")]
    edition_id: String,
    /// How far each of them is, and which chapters are safe to talk about.
    places: EditionPatronsJson,
}

/// A book several patrons played this year.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct MostPlayed {
    /// The book.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// How many patrons.
    #[schema(example = 4)]
    patrons: usize,
}

/// What the listed patrons add up to this calendar year.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SharedYear {
    /// Time heard, in milliseconds.
    #[schema(example = 1_260_000_000)]
    listened_ms: u64,
    /// The hours the library aims for in the year; absent with no goal.
    #[schema(example = 500)]
    goal_hours: Option<u32>,
    /// Whether the caller may change that goal (`PUT /api/stats/goal`).
    #[schema(example = false)]
    may_set_goal: bool,
    /// The books the most patrons played, of those more than one did.
    most_played: Vec<MostPlayed>,
}

/// Answer of `GET /api/stats/patrons`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PatronStats {
    /// Whether patrons are listed, and why not.
    state: PatronStatsState,
    /// Whether to tell the caller that patrons see each other's listening:
    /// true until they have answered.
    #[schema(example = false)]
    notice: bool,
    /// The days the leaderboard is over.
    span: SpanJson,
    /// The patrons who show their listening, the caller included.
    patrons: Vec<QueueWisher>,
    /// How each of them did in the period, the most time heard first.
    board: Vec<BoardRow>,
    /// Who is listening right now.
    now: Vec<NowPlaying>,
    /// The latest listens of the last 30 days, the newest first.
    latest: Vec<ListenEvent>,
    /// Awards for the last 30 days; one nobody earned is left out.
    awards: Vec<AwardJson>,
    /// Books the caller is in the middle of together with others.
    together: Vec<TogetherJson>,
    /// This calendar year, over all of them.
    year: SharedYear,
    /// The works named above, each once.
    works: Vec<WorkSummaryJson>,
}

/// Whose listening a caller may be shown.
pub(super) enum Shown {
    /// Nobody's, for this reason.
    Nobody(PatronStatsState),
    /// These patrons', the caller's included.
    Patrons(Vec<PatronFace>, PatronSharing),
}

/// Works out whose listening `user_id` may be shown.
///
/// # Errors
///
/// Returns the read error; the caller shows nobody then.
pub(super) async fn shown_to(library: &LibraryStore, user_id: i64) -> Result<Shown, LibraryError> {
    let sharing = patron_sharing(library).await?;
    if !sharing.stats {
        return Ok(Shown::Nobody(PatronStatsState::Off));
    }
    if !library.shares(user_id, PatronShare::Stats).await? {
        return Ok(Shown::Nobody(PatronStatsState::Hidden));
    }
    let everyone: Vec<i64> = library
        .list_users()
        .await?
        .into_iter()
        .map(|user| user.id)
        .collect();
    let faces = library
        .patrons_shown_to(user_id, PatronShare::Stats, &everyone)
        .await?;
    Ok(Shown::Patrons(faces, sharing))
}

/// One patron's listening of the last weeks and their days.
#[derive(Debug)]
struct Patron {
    /// The patron.
    user_id: i64,
    /// The zone their own days are counted in.
    zone: StatsZone,
    /// Time heard by day, in their zone, over the whole history.
    days: BTreeMap<NaiveDate, u64>,
    /// The quarter hours of the last 30 days, in order.
    lately: Vec<SlotListening>,
}

impl Patron {
    /// The days of `span` that count as listened on.
    fn listened_days(&self, span: Span) -> BTreeSet<NaiveDate> {
        self.days
            .iter()
            .filter(|(day, ms)| span.holds(**day) && **ms >= LISTENED_DAY_MS)
            .map(|(day, _)| *day)
            .collect()
    }

    /// Time heard at night in the last weeks.
    fn night_ms(&self) -> u64 {
        self.lately
            .iter()
            .filter(|heard| matches!(self.zone.hour(heard.slot), 22.. | 0..=3))
            .fold(0, |sum, heard| sum.saturating_add(heard.listened_ms))
    }
}

/// Everything the page reads about the listed patrons.
struct Readings {
    /// When it was read.
    now: DateTime<Utc>,
    /// The patrons, by user id.
    patrons: Vec<Patron>,
    /// What they finished.
    finished: Vec<FinishedWork>,
    /// Their listening by edition: in the period asked for and in all.
    period: Vec<EditionListening>,
    /// The same with the last 30 days as the period.
    lately: Vec<EditionListening>,
    /// The same with the calendar year as the period.
    year: Vec<EditionListening>,
    /// Where they are in the books they played in the last 30 days.
    places: Vec<FurthestPlace>,
    /// Who is playing.
    playing: Vec<PlayingNow>,
    /// What those of them who show their reviews reviewed in the last 30
    /// days.
    reviews: Vec<ReviewedWork>,
    /// The work of each edition any of these name.
    work_of: BTreeMap<String, String>,
    /// The works among them the caller may see.
    works: BTreeMap<String, LibraryWorkRow>,
}

impl Readings {
    /// Reads it all.
    ///
    /// # Arguments
    ///
    /// * `library` - The library.
    /// * `reader` - Who asks.
    /// * `ids` - The patrons to read.
    /// * `reviewers` - Those of them whose reviews the caller may see.
    /// * `settings` - What each of them set.
    /// * `period` - The quarter hours of the period asked for.
    /// * `year` - The quarter hours of the calendar year.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn read(
        library: &LibraryStore,
        reader: &Reader,
        ids: &[i64],
        reviewers: &[i64],
        settings: &BTreeMap<i64, ListeningSettings>,
        period: Range<i64>,
        year: Range<i64>,
    ) -> Result<Self, LibraryError> {
        let now = Utc::now();
        let since = now - TimeDelta::days(LATELY_DAYS);
        let lately = bookclerk_library::slot_of(since)..i64::MAX;
        let zone_of = |id: &i64| {
            settings
                .get(id)
                .and_then(|settings| settings.time_zone)
                .unwrap_or(StatsZone::UTC)
        };
        let mut patrons: BTreeMap<i64, Patron> = ids
            .iter()
            .map(|id| {
                let patron = Patron {
                    user_id: *id,
                    zone: zone_of(id),
                    days: BTreeMap::new(),
                    lately: Vec::new(),
                };
                (*id, patron)
            })
            .collect();
        // One read for each zone: a day starts where its patron lives.
        let mut zones: BTreeMap<&'static str, (StatsZone, Vec<i64>)> = BTreeMap::new();
        for id in ids {
            let zone = zone_of(id);
            zones
                .entry(zone.name())
                .or_insert_with(|| (zone, Vec::new()))
                .1
                .push(*id);
        }
        let to = bookclerk_library::slot_of(now).saturating_add(1);
        for (zone, ids) in zones.into_values() {
            for heard in library.listening_days(&ids, zone, 0..to).await? {
                if let Some(patron) = patrons.get_mut(&heard.user_id) {
                    patron.days.insert(heard.day, heard.listened_ms);
                }
            }
        }
        for heard in library.listening_slots(ids, lately.clone()).await? {
            if let Some(patron) = patrons.get_mut(&heard.user_id) {
                patron.lately.push(heard);
            }
        }
        let (finished, period, lately, year, places, playing, reviews) = tokio::try_join!(
            library.finished_works(ids),
            library.listening_by_edition(ids, period),
            library.listening_by_edition(ids, lately),
            library.listening_by_edition(ids, year),
            library.places_since(ids, since),
            library.playing_now(ids, now - OPEN_FOR, now - PLAYING_FOR),
            library.reviews_since(reviewers, since),
        )?;
        let work_of = library
            .works_of_editions(
                period
                    .iter()
                    .map(|heard| heard.edition_id.clone())
                    .chain(places.iter().map(|place| place.edition_id.clone()))
                    .chain(playing.iter().map(|session| session.edition_id.clone()))
                    .collect(),
            )
            .await?;
        let works = visible_works(
            library,
            work_of
                .values()
                .cloned()
                .chain(finished.iter().map(|book| book.work_id.clone()))
                .chain(reviews.iter().map(|review| review.work_id.clone())),
            reader.scope.as_ref(),
        )
        .await?;
        Ok(Self {
            now,
            patrons: patrons.into_values().collect(),
            finished,
            period,
            lately,
            year,
            places,
            playing,
            reviews,
            work_of,
            works,
        })
    }

    /// The work of an edition, when the caller may see it.
    fn work(&self, edition_id: &str) -> Option<&LibraryWorkRow> {
        self.works.get(self.work_of.get(edition_id)?)
    }

    /// The first and last quarter hour each patron heard each work the
    /// caller may see, and the time they heard of it in all.
    fn heard_works(&self) -> BTreeMap<(i64, &str), (i64, i64, u64)> {
        let mut heard: BTreeMap<(i64, &str), (i64, i64, u64)> = BTreeMap::new();
        for edition in &self.period {
            let Some(work) = self.work(&edition.edition_id) else {
                continue;
            };
            let of = heard
                .entry((edition.user_id, work.work_id.as_str()))
                .or_insert((edition.first_slot, edition.last_slot, 0));
            of.0 = of.0.min(edition.first_slot);
            of.1 = of.1.max(edition.last_slot);
            of.2 = of.2.saturating_add(edition.total_ms);
        }
        heard
    }

    /// The leaderboard over a period.
    ///
    /// # Arguments
    ///
    /// * `covers` - The period.
    /// * `zone` - The caller's zone.
    /// * `span` - Its days where the caller is.
    /// * `authors` - The authors of every work heard, by work.
    fn board(
        &self,
        covers: StatsPeriod,
        zone: StatsZone,
        span: Span,
        authors: &BTreeMap<String, Vec<String>>,
    ) -> Vec<BoardRow> {
        let from = span.slots(zone).start;
        // The first time each patron heard each author.
        let mut met: BTreeMap<(i64, &str), i64> = BTreeMap::new();
        for ((user_id, work), (first, _, _)) in self.heard_works() {
            for author in authors.get(work).into_iter().flatten() {
                let at = met.entry((user_id, author)).or_insert(first);
                *at = (*at).min(first);
            }
        }
        let mut board: Vec<BoardRow> = self
            .patrons
            .iter()
            .map(|patron| {
                let id = patron.user_id;
                // Their own days, so nobody's streak breaks at the
                // caller's midnight.
                let own = Span::of(covers, patron.zone.today(self.now));
                BoardRow {
                    user_id: id,
                    listened_ms: self
                        .period
                        .iter()
                        .filter(|heard| heard.user_id == id)
                        .fold(0, |sum, heard| sum.saturating_add(heard.listened_ms)),
                    finished: self
                        .finished
                        .iter()
                        .filter(|book| book.user_id == id)
                        .filter(|book| {
                            book.day_in(zone)
                                .map_or(span.from.is_none(), |day| span.holds(day))
                        })
                        .count(),
                    longest_run: longest_run(&patron.listened_days(own)).map_or(0, |run| run.days),
                    new_authors: met
                        .range((id, "")..)
                        .take_while(|((user_id, _), _)| *user_id == id)
                        .filter(|(_, first)| **first >= from)
                        .count(),
                }
            })
            .collect();
        board.sort_by_key(|row| (std::cmp::Reverse(row.listened_ms), row.user_id));
        board
    }

    /// The latest listens, the newest first.
    ///
    /// # Arguments
    ///
    /// * `placed` - The patrons who show their place in a book.
    fn latest(&self, placed: &BTreeSet<i64>) -> Vec<ListenEvent> {
        let since = self.now - TimeDelta::days(LATELY_DAYS);
        let heard = self.heard_works();
        let mut events: Vec<ListenEvent> = Vec::new();
        for ((user_id, work), (first, _, total_ms)) in &heard {
            if *total_ms >= LISTENED_DAY_MS {
                events.push(ListenEvent {
                    user_id: *user_id,
                    kind: ListenKind::Started,
                    work_id: (*work).to_string(),
                    at: slot_start(*first),
                    day: None,
                });
            }
        }
        for book in &self.finished {
            if !self.works.contains_key(&book.work_id) {
                continue;
            }
            let zone = self
                .patrons
                .iter()
                .find(|patron| patron.user_id == book.user_id)
                .map_or(StatsZone::UTC, |patron| patron.zone);
            let (at, day) = match (book.at, book.day) {
                (Some(at), _) => (bookclerk_library::slot_of(at), None),
                // Of a day they wrote down, the last they heard of the book
                // when that was on it. That orders the finish; it is not
                // when they finished.
                (None, Some(day)) => heard
                    .get(&(book.user_id, book.work_id.as_str()))
                    .map(|(_, last, _)| *last)
                    .filter(|last| zone.day(*last) == day)
                    .map_or_else(
                        || (zone.day_start(day), Some(day)),
                        |last| (last, Some(day)),
                    ),
                (None, None) => continue,
            };
            events.push(ListenEvent {
                user_id: book.user_id,
                kind: ListenKind::Finished,
                work_id: book.work_id.clone(),
                at: slot_start(at),
                day,
            });
        }
        for place in &self.places {
            let Some(work) = self
                .work(&place.edition_id)
                .filter(|_| placed.contains(&place.user_id) && !place.is_finished)
            else {
                continue;
            };
            let whole = place
                .duration
                .map(bookclerk_library::PlaybackMs::get)
                .or_else(|| {
                    work.length_minutes
                        .map(|minutes| minutes.saturating_mul(60_000))
                })
                .filter(|ms| *ms > 0);
            let share = whole.map(|ms| place.furthest.get().saturating_mul(100) / ms);
            if share.is_some_and(|share| HALFWAY.contains(&share)) {
                events.push(ListenEvent {
                    user_id: place.user_id,
                    kind: ListenKind::Halfway,
                    work_id: work.work_id.clone(),
                    at: place.heard_at,
                    day: None,
                });
            }
        }
        for review in &self.reviews {
            if self.works.contains_key(&review.work_id) {
                events.push(ListenEvent {
                    user_id: review.user_id,
                    kind: ListenKind::Reviewed,
                    work_id: review.work_id.clone(),
                    at: slot_start(bookclerk_library::slot_of(review.written_at)),
                    day: None,
                });
            }
        }
        events.retain(|event| event.at >= since && event.at <= self.now);
        events.sort_by(|a, b| {
            (b.at, b.kind)
                .cmp(&(a.at, a.kind))
                .then_with(|| (a.user_id, &a.work_id).cmp(&(b.user_id, &b.work_id)))
        });
        events.truncate(EVENTS);
        events
    }

    /// The awards of the last 30 days.
    ///
    /// # Arguments
    ///
    /// * `genres` - How many broad genres each patron heard in them.
    fn awards(&self, genres: &BTreeMap<i64, u32>) -> Vec<AwardJson> {
        /// Who has the most, the first of equals; `None` when nobody has
        /// `least`.
        fn most<T: Ord + Copy>(of: impl Iterator<Item = (i64, T)>, least: T) -> Option<(i64, T)> {
            of.filter(|(_, has)| *has >= least)
                .max_by_key(|(id, has)| (*has, std::cmp::Reverse(*id)))
        }
        let night = most(
            self.patrons
                .iter()
                .map(|patron| (patron.user_id, patron.night_ms())),
            NIGHT_MS,
        );
        let sitting = most(
            self.patrons.iter().filter_map(|patron| {
                longest_sitting(&patron.lately).map(|sitting| (patron.user_id, sitting.listened_ms))
            }),
            LISTENED_DAY_MS,
        );
        let explorer = most(genres.iter().map(|(id, count)| (*id, *count)), 2);
        let roll = most(
            self.patrons.iter().filter_map(|patron| {
                let today = patron.zone.today(self.now);
                let every_day = Span {
                    from: None,
                    to: today,
                };
                current_run(&patron.listened_days(every_day), today)
                    .map(|run| (patron.user_id, run.days))
            }),
            2,
        );
        let timed = |kind, (user_id, ms)| AwardJson {
            kind,
            user_id,
            listened_ms: Some(ms),
            count: None,
        };
        let counted = |kind, (user_id, count)| AwardJson {
            kind,
            user_id,
            listened_ms: None,
            count: Some(count),
        };
        [
            night.map(|won| timed(AwardKind::NightOwl, won)),
            sitting.map(|won| timed(AwardKind::LongestSitting, won)),
            explorer.map(|won| counted(AwardKind::Explorer, won)),
            roll.map(|won| counted(AwardKind::OnARoll, won)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// What the patrons add up to in the calendar year.
    ///
    /// # Arguments
    ///
    /// * `goal_hours` - The library's goal.
    /// * `may_set_goal` - Whether the caller may change it.
    fn shared_year(&self, goal_hours: Option<u32>, may_set_goal: bool) -> SharedYear {
        let mut listened_ms = 0u64;
        let mut players: BTreeMap<&str, BTreeMap<i64, u64>> = BTreeMap::new();
        for heard in &self.year {
            listened_ms = listened_ms.saturating_add(heard.listened_ms);
            if let Some(work) = self.work(&heard.edition_id) {
                let ms = players
                    .entry(&work.work_id)
                    .or_default()
                    .entry(heard.user_id)
                    .or_default();
                *ms = ms.saturating_add(heard.listened_ms);
            }
        }
        let mut most_played: Vec<(usize, u64, &str)> = players
            .into_iter()
            .map(|(work, by)| {
                let patrons = by.values().filter(|ms| **ms >= LISTENED_DAY_MS).count();
                (patrons, by.values().sum(), work)
            })
            .filter(|(patrons, _, _)| *patrons > 1)
            .collect();
        most_played.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)).then_with(|| a.2.cmp(b.2)));
        SharedYear {
            listened_ms,
            goal_hours,
            may_set_goal,
            most_played: most_played
                .into_iter()
                .take(MOST_PLAYED)
                .map(|(patrons, _, work)| MostPlayed {
                    work_id: work.to_string(),
                    patrons,
                })
                .collect(),
        }
    }

    /// The editions the caller is part way through that somebody else is
    /// too, in any edition of the same work, the last played first.
    ///
    /// # Arguments
    ///
    /// * `me` - The caller.
    /// * `placed` - The patrons who show their place in a book.
    fn read_together(&self, me: i64, placed: &BTreeSet<i64>) -> Vec<(String, String)> {
        let open = |place: &&FurthestPlace| {
            !place.is_finished
                && placed.contains(&place.user_id)
                && place.furthest.get() >= LISTENED_DAY_MS
        };
        let others: BTreeSet<&str> = self
            .places
            .iter()
            .filter(open)
            .filter(|place| place.user_id != me)
            .filter_map(|place| Some(self.work(&place.edition_id)?.work_id.as_str()))
            .collect();
        let mut mine: Vec<&FurthestPlace> = self
            .places
            .iter()
            .filter(open)
            .filter(|place| place.user_id == me)
            .collect();
        mine.sort_by_key(|place| std::cmp::Reverse(place.heard_at));
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        mine.into_iter()
            .filter_map(|place| {
                let work = self.work(&place.edition_id)?.work_id.as_str();
                (others.contains(work) && seen.insert(work))
                    .then(|| (work.to_string(), place.edition_id.clone()))
            })
            .take(TOGETHER_TRIED)
            .collect()
    }
}

/// The values of one facet by work.
///
/// # Errors
///
/// Returns the read error.
async fn by_work(
    library: &LibraryStore,
    works: impl Iterator<Item = &LibraryWorkRow>,
    facet: WorkFacet,
) -> Result<BTreeMap<String, Vec<String>>, LibraryError> {
    let ids: Vec<String> = works.map(|work| work.work_id.clone()).collect();
    let mut of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for value in values_of(library, &ids, facet).await? {
        of.entry(value.work_id).or_default().push(value.key);
    }
    Ok(of)
}

/// Shows the patrons' listening to each other: who listens now, a
/// leaderboard, the latest listens, awards, books read together and what
/// everyone adds up to this year. Only patrons who show their listening are
/// in it, by name or in a total, and a caller who hides theirs, or a
/// library that turned it off, gets nobody (`state`).
#[utoipa::path(
    get,
    path = "/api/stats/patrons",
    params(StatsQuery),
    responses(
        (status = 200, description = "The patrons' listening, or why there is none to show.", body = PatronStats),
        (status = 400, description = "The period or the zone does not exist.", body = ErrorMessage, example = json!({"error": "a period is week, month, year or all"})),
        (status = 401, description = "The session ended since the request was admitted.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The caller is the operator, who has no listening.", body = ErrorMessage, example = json!({"error": "only a patron has listening of their own"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn patron_stats(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<StatsQuery>,
) -> Result<Json<PatronStats>, WorksError> {
    let failed = |err: LibraryError| read_failed(ROUTE, &err);
    let ask = parse_stats_query(query.period.as_deref(), query.tz.as_deref())
        .map_err(|err| refused(ROUTE, &err))?;
    let library = state.library_snapshot().await;
    let reader = Reader::of(&state, &library, &headers, ROUTE).await?;
    let me = reader.patron()?;
    let shown = shown_to(&library, me).await.map_err(failed)?;
    let ids: Vec<i64> = match &shown {
        Shown::Nobody(_) => vec![me],
        Shown::Patrons(faces, _) => faces.iter().map(|face| face.user_id).collect(),
    };
    let settings = library.listening_settings(&ids).await.map_err(failed)?;
    let mine = settings.get(&me).copied().unwrap_or_default();
    let zone = ask.zone.or(mine.time_zone).unwrap_or(StatsZone::UTC);
    let today = zone.today(Utc::now());
    let span = Span::of(ask.period, today);
    let mut answer = PatronStats {
        state: PatronStatsState::On,
        notice: false,
        span: SpanJson {
            period: ask.period,
            from: span.from,
            to: span.to,
            time_zone: zone.name(),
        },
        patrons: Vec::new(),
        board: Vec::new(),
        now: Vec::new(),
        latest: Vec::new(),
        awards: Vec::new(),
        together: Vec::new(),
        year: SharedYear::default(),
        works: Vec::new(),
    };
    let (faces, sharing) = match shown {
        Shown::Nobody(why) => {
            answer.state = why;
            return Ok(Json(answer));
        }
        Shown::Patrons(faces, sharing) => (faces, sharing),
    };
    answer.notice = !mine.notice_seen;
    let period = span.slots(zone);
    let year = Span::of(StatsPeriod::Year, today).slots(zone);
    let goal_hours = shared_listening_goal(&library).await.map_err(failed)?;
    let showing = |share: PatronShare, allowed: bool| {
        let (library, ids) = (&library, &ids);
        async move {
            if !allowed {
                return Ok(BTreeSet::new());
            }
            let faces = library.patrons_shown_to(me, share, ids).await?;
            Ok::<BTreeSet<i64>, LibraryError>(faces.into_iter().map(|face| face.user_id).collect())
        }
    };
    // Who of them may be shown where in a book, and with their reviews.
    let (placed, reviewers) = tokio::try_join!(
        showing(PatronShare::Places, sharing.places),
        showing(PatronShare::Reviews, sharing.reviews),
    )
    .map_err(failed)?;
    let reviewers: Vec<i64> = reviewers.into_iter().collect();
    let readings = Readings::read(
        &library,
        &reader,
        &ids,
        &reviewers,
        &settings,
        period.clone(),
        year,
    )
    .await
    .map_err(failed)?;
    if answer.span.from.is_none() {
        answer.span.from = readings
            .patrons
            .iter()
            .filter_map(|patron| patron.days.keys().next().copied())
            .min();
    }

    let authors = by_work(&library, readings.works.values(), WorkFacet::Author)
        .await
        .map_err(failed)?;
    answer.board = readings.board(ask.period, zone, span, &authors);
    answer.latest = readings.latest(&placed);
    answer.awards = readings.awards(&genres_heard(&library, &readings).await.map_err(failed)?);
    // The check `PUT /api/stats/goal` makes, so nobody is offered what it
    // would refuse.
    let may_set_goal = super::settings::administrator(&state, &headers)
        .await
        .is_ok();
    answer.year = readings.shared_year(goal_hours, may_set_goal);
    for session in &readings.playing {
        let Some(work) = readings.work(&session.edition_id) else {
            continue;
        };
        let chapter = if placed.contains(&session.user_id) {
            chapter_playing(&library, session).await.map_err(failed)?
        } else {
            None
        };
        answer.now.push(NowPlaying {
            user_id: session.user_id,
            work_id: work.work_id.clone(),
            chapter,
        });
    }
    for (work_id, edition_id) in readings.read_together(me, &placed) {
        if answer.together.len() == TOGETHER {
            break;
        }
        let Some(edition) = library
            .playback_edition(&edition_id)
            .await
            .map_err(failed)?
        else {
            continue;
        };
        let places =
            edition_patrons(&state, &library, me, &edition, None, Some(&placed), ROUTE).await?;
        if places.has_company() {
            answer.together.push(TogetherJson {
                work_id,
                edition_id,
                places,
            });
        }
    }

    let mut named = Named::default();
    for id in answer
        .now
        .iter()
        .map(|it| &it.work_id)
        .chain(answer.latest.iter().map(|it| &it.work_id))
        .chain(answer.together.iter().map(|it| &it.work_id))
        .chain(answer.year.most_played.iter().map(|it| &it.work_id))
    {
        named.add(id);
    }
    answer.works = named
        .summaries(&state, &library, &readings.works, ROUTE)
        .await?;
    let files = profile::files_dir(&state).await;
    answer.patrons = faces
        .into_iter()
        .map(|patron| face(patron, files.as_deref(), &state.covers))
        .collect();
    Ok(Json(answer))
}

/// How many broad genres each patron heard in the last 30 days.
///
/// # Errors
///
/// Returns the read error.
async fn genres_heard(
    library: &LibraryStore,
    readings: &Readings,
) -> Result<BTreeMap<i64, u32>, LibraryError> {
    let heard: Vec<(i64, &LibraryWorkRow)> = readings
        .lately
        .iter()
        .filter(|heard| heard.listened_ms >= LISTENED_DAY_MS)
        .filter_map(|heard| Some((heard.user_id, readings.work(&heard.edition_id)?)))
        .collect();
    let works: BTreeMap<&str, &LibraryWorkRow> = heard
        .iter()
        .map(|(_, work)| (work.work_id.as_str(), *work))
        .collect();
    let genres = by_work(library, works.into_values(), WorkFacet::Genre).await?;
    let mut of: BTreeMap<i64, BTreeSet<&str>> = BTreeMap::new();
    for (user_id, work) in heard {
        for genre in genres.get(&work.work_id).into_iter().flatten() {
            of.entry(user_id).or_default().insert(genre);
        }
    }
    Ok(of
        .into_iter()
        .map(|(id, genres)| (id, u32::try_from(genres.len()).unwrap_or(u32::MAX)))
        .collect())
}

/// The number of the chapter a session is in; `None` when its edition has
/// no chapters.
///
/// # Errors
///
/// Returns the read error.
async fn chapter_playing(
    library: &LibraryStore,
    session: &PlayingNow,
) -> Result<Option<usize>, LibraryError> {
    let chapters = chapters_of(library, &session.edition_id, session.language.as_deref()).await?;
    let at = session.position.get();
    Ok((!chapters.is_empty()).then(|| {
        chapters
            .iter()
            .rposition(|chapter| chapter.start_ms <= at)
            .map_or(1, |index| index + 1)
    }))
}
