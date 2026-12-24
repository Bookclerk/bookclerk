//! When people listened, by quarter hour, and what is counted from it.
//!
//! `listening_slots` holds one row per quarter hour of a session: the
//! slot is Unix time in seconds over [`SLOT_SECS`]. Every time zone in use
//! is a whole number of quarter hours from UTC, so a day, an hour or a
//! weekday anywhere is a whole number of rows and nothing is counted on
//! the wrong side of midnight. Three writers fill it:
//!
//! - a play session's report ([`LibraryStore::sync_playback_session`]),
//!   which adds the time heard since the last one;
//! - a session an app played offline
//!   ([`LibraryStore::record_outside_listening`]), and a session an
//!   integration imported ([`LibraryStore::record_outside_sessions`]), each
//!   written as a whole, so reporting it again replaces it rather than
//!   counting it twice.
//!
//! The counting itself ([`StatsZone`], [`longest_run`], [`current_run`],
//! [`longest_sitting`]) is plain arithmetic on what the reads return.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use chrono::{DateTime, Days, NaiveDate, NaiveTime, Offset as _, TimeDelta, TimeZone as _, Utc};
use futures::{StreamExt as _, TryStreamExt as _};
use sea_orm::sea_query::{Expr, SimpleExpr};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::playback::PlaybackMs;
use super::user_title_state::local_day;
use super::write_batches::WriteBatches;
use super::{now_str, LibraryStore};
use crate::entities::{
    listening_progress, listening_settings, listening_slots, portal_identities, user_title_state,
};
use crate::error::{LibraryError, Result};
use crate::store_support::paging::{in_chunk, read_shrinking_with_tail, result_page};
use crate::store_support::{batch, read_paged};

/// Seconds in one slot: a quarter of an hour.
pub const SLOT_SECS: i64 = 900;

/// Slots in a day of 24 hours.
const SLOTS_PER_DAY: i64 = 24 * 3600 / SLOT_SECS;

/// Slots in an hour.
const SLOTS_PER_HOUR: i64 = 3600 / SLOT_SECS;

/// Milliseconds in one slot.
const SLOT_MS: i64 = SLOT_SECS * 1000;

/// Least listening that makes a day count as one with a book: one minute.
pub const LISTENED_DAY_MS: u64 = 60_000;

/// Most time one session is spread over, in milliseconds: a day. What a
/// player or a server claims beyond it is not counted.
const MAX_SPREAD_MS: i64 = 24 * 3600 * 1000;

/// How many reads of days run at a time.
const DAY_READS: usize = 4;

/// Longest id of an outside session, in bytes.
pub const MAX_OUTSIDE_SESSION_ID_BYTES: usize = 256;

/// Longest time zone name read, in bytes; the longest IANA name is 32.
const MAX_ZONE_NAME_BYTES: usize = 64;

/// Longest yearly goal: no more books, or hours, than a year could hold.
pub const MAX_GOAL_TARGET: u32 = 8784;

/// The slot a moment falls in.
#[must_use]
pub fn slot_of(at: DateTime<Utc>) -> i64 {
    at.timestamp().div_euclid(SLOT_SECS)
}

/// When a slot starts; the Unix epoch for a slot no clock can show.
#[must_use]
pub fn slot_start(slot: i64) -> DateTime<Utc> {
    slot.checked_mul(SLOT_SECS)
        .and_then(|secs| DateTime::from_timestamp(secs, 0))
        .unwrap_or(DateTime::UNIX_EPOCH)
}

/// The slots of one unbroken stretch, with the milliseconds in each.
///
/// # Arguments
///
/// * `from_ms` - When it starts, in Unix milliseconds.
/// * `to_ms` - When it ends; nothing is returned unless it is later.
fn stretch(from_ms: i64, to_ms: i64) -> Vec<(i64, i64)> {
    let mut slots = Vec::new();
    let mut at = from_ms.max(to_ms.saturating_sub(MAX_SPREAD_MS));
    while at < to_ms {
        let slot = at.div_euclid(SLOT_MS);
        let end = slot.saturating_add(1).saturating_mul(SLOT_MS).min(to_ms);
        slots.push((slot, end.saturating_sub(at)));
        at = end;
    }
    slots
}

/// The slots of time a player just reported: the `listened` before `now`,
/// none of it before `opened`, when the session began.
pub(crate) fn heard_until(
    now: DateTime<Utc>,
    opened: DateTime<Utc>,
    listened: PlaybackMs,
) -> Vec<(i64, i64)> {
    let to = now.timestamp_millis();
    let from = to
        .saturating_sub(listened.stored())
        .max(opened.timestamp_millis());
    stretch(from, to)
}

/// The statements that add `slots` to a play session's listening. Each does
/// nothing unless `condition` (binding `binds`) holds.
///
/// # Arguments
///
/// * `user_id` - The listener.
/// * `session_id` - The play session.
/// * `edition_id` - What played.
/// * `slots` - Slots with the milliseconds to add to each.
/// * `condition` - SQL condition.
/// * `binds` - What the condition binds.
pub(crate) fn add_slots(
    user_id: i64,
    session_id: &str,
    edition_id: &str,
    slots: &[(i64, i64)],
    condition: &str,
    binds: &[DbValue],
) -> Vec<TypedDbStatement> {
    let mut statements = Vec::with_capacity(slots.len().saturating_mul(2));
    for (slot, ms) in slots {
        let mut row = vec![
            batch::int(user_id),
            batch::text(session_id),
            batch::int(*slot),
            batch::text(edition_id),
        ];
        row.extend(binds.iter().cloned());
        statements.push(batch::exec(
            &format!(
                "INSERT OR IGNORE INTO listening_slots \
                 (user_id, session_id, slot, edition_id, listened_ms) \
                 SELECT ?, ?, ?, ?, 0 WHERE {condition}"
            ),
            row,
        ));
        let mut added = vec![
            batch::int(*ms),
            batch::int(user_id),
            batch::text(session_id),
            batch::int(*slot),
        ];
        added.extend(binds.iter().cloned());
        statements.push(batch::exec(
            &format!(
                "UPDATE listening_slots SET listened_ms = listened_ms + ? \
                 WHERE user_id = ? AND session_id = ? AND slot = ? AND {condition}"
            ),
            added,
        ));
    }
    statements
}

/// What a report of a session another program kept may replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replaces {
    /// Whatever is stored of the session: the report is its keeper's
    /// latest word.
    Anything,
    /// Only a report of no more listening. An app's session only grows and
    /// its uploads can arrive out of order, so a shorter one is an older
    /// one.
    Shorter,
}

/// A session of listening another program kept: an app that played
/// offline, or a server an integration reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideSession<'a> {
    /// Who kept it: `app`, or the integration's plugin key. With
    /// [`Self::id`] it names the session, so the same one reported again
    /// replaces what was stored.
    pub source: &'a str,
    /// The keeper's id for the session.
    pub id: &'a str,
    /// The listener (`users.id`).
    pub user_id: i64,
    /// What played (`editions.id`).
    pub edition_id: &'a str,
    /// When it started; `None` when only the end is known, which counts
    /// its time backwards from there.
    pub started_at: Option<DateTime<Utc>>,
    /// When it was last heard from.
    pub ended_at: DateTime<Utc>,
    /// Time heard in it.
    pub listened: PlaybackMs,
}

impl OutsideSession<'_> {
    /// `listening_slots.session_id` of the session; `None` when its id is
    /// empty or longer than [`MAX_OUTSIDE_SESSION_ID_BYTES`] with its
    /// source.
    pub(super) fn key(&self) -> Option<String> {
        let key = format!("{}:{}", self.source, self.id);
        (!self.source.is_empty()
            && !self.id.is_empty()
            && !key.contains('\0')
            && key.len() <= MAX_OUTSIDE_SESSION_ID_BYTES)
            .then_some(key)
    }

    /// The quarter hours it filled: from its start on, or back from its
    /// end when the start is unknown. None of it is after `now` or its own
    /// end, and it never holds more time than passed while it ran.
    pub(super) fn slots(&self, now: DateTime<Utc>) -> Vec<(i64, i64)> {
        let end = self.ended_at.min(now).timestamp_millis();
        let listened = self.listened.stored();
        match self.started_at.map(|at| at.timestamp_millis()) {
            // 1970 is what an unset clock says, not a start.
            Some(start) if start > 0 && start < end => {
                let to = start
                    .saturating_add(listened.min(MAX_SPREAD_MS))
                    .min(end);
                stretch(start, to)
            }
            // A start no earlier than the end says nothing.
            _ => stretch(end.saturating_sub(listened), end),
        }
    }
}

/// A time zone days are counted in, by its IANA name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatsZone(chrono_tz::Tz);

impl StatsZone {
    /// Coordinated Universal Time, for a patron whose zone is not known.
    pub const UTC: Self = Self(chrono_tz::Tz::UTC);

    /// The zone of an IANA name such as `Europe/Paris`, as a browser
    /// reports it; `None` for a name the zone data does not have.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        if name.len() > MAX_ZONE_NAME_BYTES {
            return None;
        }
        name.parse().ok().map(Self)
    }

    /// The zone's IANA name.
    #[must_use]
    pub fn name(self) -> &'static str {
        self.0.name()
    }

    /// How many slots the zone's clocks are ahead of UTC at a slot.
    fn ahead(self, slot: i64) -> i64 {
        let secs = self
            .0
            .offset_from_utc_datetime(&slot_start(slot).naive_utc())
            .fix()
            .local_minus_utc();
        i64::from(secs).div_euclid(SLOT_SECS)
    }

    /// Slots since midnight, 1970-01-01, on the zone's clocks.
    fn local_slot(self, slot: i64) -> i64 {
        slot.saturating_add(self.ahead(slot))
    }

    /// The day a slot falls on.
    #[must_use]
    pub fn day(self, slot: i64) -> NaiveDate {
        day_of_index(self.local_slot(slot).div_euclid(SLOTS_PER_DAY))
    }

    /// The hour of the day a slot falls in, 0 to 23.
    #[must_use]
    pub fn hour(self, slot: i64) -> usize {
        let hour = self
            .local_slot(slot)
            .rem_euclid(SLOTS_PER_DAY)
            .div_euclid(SLOTS_PER_HOUR);
        usize::try_from(hour).unwrap_or(0)
    }

    /// The day it is at `now`.
    #[must_use]
    pub fn today(self, now: DateTime<Utc>) -> NaiveDate {
        self.day(slot_of(now))
    }

    /// The first slot of a day. Where the clocks skip midnight, the day
    /// starts at the first time they show.
    #[must_use]
    pub fn day_start(self, day: NaiveDate) -> i64 {
        // Midnight UTC is within a day of the zone's own midnight, so the
        // first slot on `day` is found by halving that window.
        let utc = slot_of(day.and_time(NaiveTime::MIN).and_utc());
        let (mut before, mut from) = (utc - SLOTS_PER_DAY, utc + SLOTS_PER_DAY);
        while from - before > 1 {
            let middle = before + (from - before) / 2;
            if self.day(middle) < day {
                before = middle;
            } else {
                from = middle;
            }
        }
        from
    }

    /// Cuts `slots` where the zone's clocks change: each part with how far
    /// ahead of UTC they are all through it.
    fn parts(self, slots: Range<i64>) -> Vec<(Range<i64>, i64)> {
        /// Slots looked ahead at once; clocks never change twice in it.
        const STEP: i64 = 7 * SLOTS_PER_DAY;
        let mut parts = Vec::new();
        let mut start = slots.start;
        let mut at = slots.start;
        while at < slots.end {
            let ahead = self.ahead(start);
            let next = at.saturating_add(STEP).min(slots.end);
            if self.ahead(next) == ahead {
                at = next;
                continue;
            }
            let (mut same, mut changed) = (at, next);
            while changed - same > 1 {
                let middle = same + (changed - same) / 2;
                if self.ahead(middle) == ahead {
                    same = middle;
                } else {
                    changed = middle;
                }
            }
            parts.push((start..changed, ahead));
            start = changed;
            at = changed;
        }
        if start < slots.end {
            parts.push((start..slots.end, self.ahead(start)));
        }
        parts
    }
}

/// The day `index` days after 1970-01-01, kept inside the calendar.
fn day_of_index(index: i64) -> NaiveDate {
    TimeDelta::try_days(index)
        .and_then(|days| NaiveDate::default().checked_add_signed(days))
        .unwrap_or_default()
}

/// Days in a row with a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// The first day.
    pub from: NaiveDate,
    /// How many days, at least 1.
    pub days: u32,
}

/// Every run of consecutive days in `days`, first to last.
fn runs(days: &BTreeSet<NaiveDate>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut last: Option<NaiveDate> = None;
    for day in days {
        let follows = last.is_some_and(|last| last.succ_opt() == Some(*day));
        match runs.last_mut() {
            Some(run) if follows => run.days = run.days.saturating_add(1),
            _ => runs.push(Run {
                from: *day,
                days: 1,
            }),
        }
        last = Some(*day);
    }
    runs
}

/// The longest run in `days`, the first of equals; `None` with no day.
#[must_use]
pub fn longest_run(days: &BTreeSet<NaiveDate>) -> Option<Run> {
    runs(days)
        .into_iter()
        .rev()
        .max_by_key(|run| run.days)
}

/// The run still going on `today`: it reaches today, or yesterday while
/// today has no listening yet. `None` when it broke.
#[must_use]
pub fn current_run(days: &BTreeSet<NaiveDate>, today: NaiveDate) -> Option<Run> {
    let run = runs(days).pop()?;
    let last = run
        .from
        .checked_add_days(Days::new(u64::from(run.days.saturating_sub(1))))?;
    (last == today || last.succ_opt() == Some(today)).then_some(run)
}

/// The most listened to without a break: quarter hours in a row with
/// listening in each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sitting {
    /// Its first slot.
    pub slot: i64,
    /// Its last slot.
    pub last_slot: i64,
    /// Time heard in it, in milliseconds.
    pub listened_ms: u64,
}

/// The longest sitting in `slots`, the first of equals.
///
/// # Arguments
///
/// * `slots` - One person's slots with the time heard in each, in order.
#[must_use]
pub fn longest_sitting(slots: &[SlotListening]) -> Option<Sitting> {
    let mut best: Option<Sitting> = None;
    let mut open: Option<Sitting> = None;
    for heard in slots {
        let sitting = match open {
            Some(sitting) if sitting.last_slot.checked_add(1) == Some(heard.slot) => Sitting {
                last_slot: heard.slot,
                listened_ms: sitting.listened_ms.saturating_add(heard.listened_ms),
                ..sitting
            },
            _ => Sitting {
                slot: heard.slot,
                last_slot: heard.slot,
                listened_ms: heard.listened_ms,
            },
        };
        if best.is_none_or(|best| sitting.listened_ms > best.listened_ms) {
            best = Some(sitting);
        }
        open = Some(sitting);
    }
    best
}

/// Time one person heard in one slot, over every book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotListening {
    /// The listener.
    pub user_id: i64,
    /// The slot.
    pub slot: i64,
    /// Time heard, in milliseconds.
    pub listened_ms: u64,
}

/// Time one person heard on one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayListening {
    /// The listener.
    pub user_id: i64,
    /// The day, in the zone the read was asked for.
    pub day: NaiveDate,
    /// Time heard, in milliseconds.
    pub listened_ms: u64,
}

/// One person's listening to one edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionListening {
    /// The listener.
    pub user_id: i64,
    /// The edition.
    pub edition_id: String,
    /// The first slot they ever heard it in.
    pub first_slot: i64,
    /// The last slot they heard it in.
    pub last_slot: i64,
    /// Time heard in the slots asked for, in milliseconds.
    pub listened_ms: u64,
    /// Time heard in all, in milliseconds.
    pub total_ms: u64,
}

/// A book someone finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedWork {
    /// Who.
    pub user_id: i64,
    /// The work.
    pub work_id: String,
    /// The day they finished it, as it is written down, when it is known:
    /// the one they chose, or the server's day at [`Self::at`].
    pub day: Option<NaiveDate>,
    /// When they finished it, when the library saw it happen.
    pub at: Option<DateTime<Utc>>,
}

impl FinishedWork {
    /// The day they finished it on a zone's clocks. A day they chose is
    /// that day in every zone.
    #[must_use]
    pub fn day_in(&self, zone: StatsZone) -> Option<NaiveDate> {
        self.at.map(|at| zone.day(slot_of(at))).or(self.day)
    }
}

/// What a yearly goal counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoalKind {
    /// Books finished.
    Books,
    /// Hours listened.
    Hours,
}

impl GoalKind {
    /// The kind's name on the wire and in `listening_settings.goal_kind`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Books => "books",
            Self::Hours => "hours",
        }
    }

    /// The kind of a name; `None` for any other text.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Books, Self::Hours]
            .into_iter()
            .find(|kind| kind.as_str() == name)
    }
}

/// A patron's goal for a calendar year.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
pub struct ListeningGoal {
    /// What it counts.
    pub kind: GoalKind,
    /// How many, from 1 to [`MAX_GOAL_TARGET`].
    #[schema(minimum = 1, maximum = 8784, example = 12)]
    pub target: u32,
}

/// What a patron set for their listening stats.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListeningSettings {
    /// The zone their days are counted in; `None` until a browser has
    /// reported one.
    pub time_zone: Option<StatsZone>,
    /// Their goal for the year.
    pub goal: Option<ListeningGoal>,
    /// Whether they answered the note that patrons see each other's
    /// listening.
    pub notice_seen: bool,
}

/// A change to a patron's [`ListeningSettings`]; what is `None` stays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListeningSettingsEdit {
    /// The zone to count their days in.
    pub time_zone: Option<StatsZone>,
    /// A new goal, or `Some(None)` to have none.
    pub goal: Option<Option<ListeningGoal>>,
    /// True once they answered the note.
    pub notice_seen: bool,
}

/// One group of [`LibraryStore::listening_slots`] or
/// [`LibraryStore::listening_days`]. Read by name: the database proxy does
/// not keep the order a statement selects its columns in.
#[derive(Debug, sea_orm::FromQueryResult)]
struct SlotGroup {
    /// The listener.
    user_id: i64,
    /// The group's slot, or its first one.
    first_slot: i64,
    /// Its milliseconds.
    listened: i64,
}

/// One group of [`LibraryStore::listening_by_edition`].
#[derive(Debug, sea_orm::FromQueryResult)]
struct EditionGroup {
    /// The listener.
    user_id: i64,
    /// The edition.
    edition_id: String,
    /// Its first slot.
    first_slot: i64,
    /// Its last slot.
    last_slot: i64,
    /// Milliseconds inside the range asked for.
    in_range: i64,
    /// All of its milliseconds.
    listened: i64,
}

/// Reads a stored sum as milliseconds; a negative one counts as none.
fn heard_ms(stored: i64) -> u64 {
    u64::try_from(stored).unwrap_or(0)
}

/// `SUM(listened_ms)` of a group.
fn sum_listened() -> SimpleExpr {
    use sea_orm::sea_query::ExprTrait as _;
    Expr::col(listening_slots::Column::ListenedMs).sum()
}

/// Rows past `(user, key)` in an order by user and then `key`.
fn past(user: i64, key: SimpleExpr, seen: SimpleExpr) -> Condition {
    use listening_slots::Column as S;
    use sea_orm::sea_query::ExprTrait as _;
    Condition::any()
        .add(S::UserId.gt(user))
        .add(Condition::all().add(S::UserId.eq(user)).add(key.gt(seen)))
}

impl LibraryStore {
    /// Records a session an app kept while it was offline, replacing what
    /// it said of the same session before unless that was more: its uploads
    /// can arrive out of order, and a session only grows. Only the hours are
    /// recorded here: the position and the shelves have their own writes.
    ///
    /// # Returns
    ///
    /// False, with nothing written, for a session with no usable id. True
    /// also when a longer report of it is stored already.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_outside_listening(&self, session: &OutsideSession<'_>) -> Result<bool> {
        self.write_outside_sessions(std::slice::from_ref(session), Replaces::Shorter)
            .await
            .map(|written| written > 0)
    }

    /// Records listening from the server that keeps it, whose latest word
    /// replaces what was stored even when it is less, in as few batches as
    /// the database's limits allow.
    ///
    /// # Returns
    ///
    /// How many had a usable id and were written.
    ///
    /// # Errors
    ///
    /// Returns the database error; sessions in batches before it are kept.
    pub async fn record_outside_sessions(&self, sessions: &[OutsideSession<'_>]) -> Result<usize> {
        self.write_outside_sessions(sessions, Replaces::Anything)
            .await
    }

    /// Replaces what is stored of each session, as far as `replaces` lets
    /// it. Each session is compared and written in one batch, so two reports
    /// of it at once cannot shorten it either, and a failed write leaves
    /// what was stored.
    ///
    /// # Returns
    ///
    /// How many had a usable id.
    ///
    /// # Errors
    ///
    /// Returns the database error; sessions in batches before it are kept.
    async fn write_outside_sessions(
        &self,
        sessions: &[OutsideSession<'_>],
        replaces: Replaces,
    ) -> Result<usize> {
        let now = Utc::now();
        let mut batches = WriteBatches::new(self.db_capabilities(), "outside listening session");
        let mut full = Vec::new();
        let mut written = 0usize;
        for session in sessions {
            let Some(key) = session.key() else { continue };
            written = written.saturating_add(1);
            let slots = session.slots(now);
            let total = slots
                .iter()
                .fold(0i64, |sum, (_, ms)| sum.saturating_add(*ms));
            // Holds while no more than this report is stored: before the
            // rows are replaced, and while its own go in.
            let (guard, guarded) = match replaces {
                Replaces::Anything => ("", Vec::new()),
                Replaces::Shorter => (
                    " AND (SELECT COALESCE(SUM(s.listened_ms), 0) FROM listening_slots s \
                     WHERE s.user_id = ? AND s.session_id = ?) <= ?",
                    vec![
                        batch::int(session.user_id),
                        batch::text(&key),
                        batch::int(total),
                    ],
                ),
            };
            let mut params = vec![batch::int(session.user_id), batch::text(&key)];
            params.extend(guarded.iter().cloned());
            let mut statements = vec![batch::exec(
                &format!("DELETE FROM listening_slots WHERE user_id = ? AND session_id = ?{guard}"),
                params,
            )];
            for (slot, ms) in slots {
                let mut params = vec![
                    batch::int(session.user_id),
                    batch::text(&key),
                    batch::int(slot),
                    batch::text(session.edition_id),
                    batch::int(ms),
                ];
                params.extend(guarded.iter().cloned());
                statements.push(batch::exec(
                    &format!(
                        "INSERT OR IGNORE INTO listening_slots \
                         (user_id, session_id, slot, edition_id, listened_ms) \
                         SELECT ?, ?, ?, ?, ? WHERE 1 = 1{guard}"
                    ),
                    params,
                ));
            }
            // One batch per session, so a failure or another report of it
            // never leaves half of it. A day is 97 slots at most, which
            // with the delete is within what every database takes.
            full.extend(batches.push_group(statements)?);
        }
        full.extend(batches.finish());
        for statements in full {
            self.run_slot_batch(statements).await?;
        }
        Ok(written)
    }

    /// Runs slot writes in as few batches as the database's limits allow.
    ///
    /// # Errors
    ///
    /// Returns the database error; batches before it are kept.
    pub(crate) async fn write_slots(&self, statements: Vec<TypedDbStatement>) -> Result<()> {
        let mut batches = WriteBatches::new(self.db_capabilities(), "listening slot");
        for statement in statements {
            if let Some(done) = batches.push(statement)? {
                self.run_slot_batch(done).await?;
            }
        }
        if let Some(rest) = batches.finish() {
            self.run_slot_batch(rest).await?;
        }
        Ok(())
    }

    /// Runs one batch of slot writes.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn run_slot_batch(&self, statements: Vec<TypedDbStatement>) -> Result<()> {
        let operation_id = format!("listening-slots-{}", uuid::Uuid::new_v4().simple());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// What people heard in each slot of a range, by person and slot.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose listening; none for an empty list.
    /// * `slots` - The range of slots.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn listening_slots(
        &self,
        users: &[i64],
        slots: Range<i64>,
    ) -> Result<Vec<SlotListening>> {
        use listening_slots::Column as S;
        let mut out = Vec::new();
        for part in users.chunks(in_chunk(self, 8)) {
            let select = listening_slots::Entity::find()
                .select_only()
                .column(S::UserId)
                .column_as(S::Slot, "first_slot")
                .expr_as(sum_listened(), "listened")
                .filter(S::UserId.is_in(part.iter().copied()))
                .filter(S::Slot.gte(slots.start))
                .filter(S::Slot.lt(slots.end))
                .group_by(S::UserId)
                .group_by(S::Slot)
                .order_by_asc(S::UserId)
                .order_by_asc(S::Slot);
            let rows = read_shrinking_with_tail(
                self.stats_page(),
                None,
                |_, last: Option<&SlotGroup>, n| {
                    let mut select = select.clone();
                    if let Some(last) = last {
                        select = select.filter(past(
                            last.user_id,
                            Expr::col(S::Slot),
                            Expr::val(last.first_slot),
                        ));
                    }
                    async move {
                        select
                            .limit(n)
                            .into_model::<SlotGroup>()
                            .all(self.db())
                            .await
                            .map_err(LibraryError::Orm)
                    }
                },
            )
            .await?;
            out.extend(rows.into_iter().map(|row| SlotListening {
                user_id: row.user_id,
                slot: row.first_slot,
                listened_ms: heard_ms(row.listened),
            }));
        }
        out.sort_by_key(|heard| (heard.user_id, heard.slot));
        Ok(out)
    }

    /// The part of a range people listened in: from the first quarter hour
    /// anyone of them heard in it to the last; `None` when nobody did.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn heard_between(
        &self,
        users: &[i64],
        slots: &Range<i64>,
    ) -> Result<Option<Range<i64>>> {
        /// The ends of a range.
        #[derive(sea_orm::FromQueryResult)]
        struct Ends {
            /// Its first slot.
            first_slot: Option<i64>,
            /// Its last.
            last_slot: Option<i64>,
        }
        use listening_slots::Column as S;
        let ends = listening_slots::Entity::find()
            .select_only()
            .column_as(S::Slot.min(), "first_slot")
            .column_as(S::Slot.max(), "last_slot")
            .filter(S::UserId.is_in(users.iter().copied()))
            .filter(S::Slot.gte(slots.start))
            .filter(S::Slot.lt(slots.end))
            .into_model::<Ends>()
            .one(self.db())
            .await?;
        Ok(ends
            .and_then(|ends| Some(ends.first_slot?..ends.last_slot?.saturating_add(1))))
    }

    /// What people heard on each day of a range, by person and day.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose listening; none for an empty list.
    /// * `zone` - The zone whose days they are.
    /// * `slots` - The range of slots, usually from one
    ///   [`StatsZone::day_start`] to another.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn listening_days(
        &self,
        users: &[i64],
        zone: StatsZone,
        slots: Range<i64>,
    ) -> Result<Vec<DayListening>> {
        use listening_slots::Column as S;
        let mut days: BTreeMap<(i64, i64), u64> = BTreeMap::new();
        for part in users.chunks(in_chunk(self, 8)) {
            let Some(range) = self.heard_between(part, &slots).await? else {
                continue;
            };
            // Clocks change twice a year, and each stretch between is a read
            // of its own; a few run at a time.
            let reads = zone.parts(range).into_iter().map(|(range, ahead)| async move {
                // Slots since 1970 are positive, so SQL's division, which
                // cuts towards zero, is the calendar's.
                let day = || -> SimpleExpr {
                    use sea_orm::sea_query::ExprTrait as _;
                    Expr::col(S::Slot)
                        .add(Expr::val(ahead))
                        .div(Expr::val(SLOTS_PER_DAY))
                };
                // The day is grouped as a value of its own, so the engine
                // sees one expression whatever it binds.
                let select = listening_slots::Entity::find()
                    .select_only()
                    .column(S::UserId)
                    .column_as(S::Slot.min(), "first_slot")
                    .expr_as(sum_listened(), "listened")
                    .filter(S::UserId.is_in(part.iter().copied()))
                    .filter(S::Slot.gte(range.start))
                    .filter(S::Slot.lt(range.end))
                    .group_by(S::UserId)
                    .group_by(day())
                    .order_by_asc(S::UserId)
                    .order_by_asc(S::Slot.min());
                let rows = read_shrinking_with_tail(
                    self.stats_page(),
                    None,
                    |_, last: Option<&SlotGroup>, n| {
                        let mut select = select.clone();
                        if let Some(last) = last {
                            // From the day after the last one read.
                            let next = last
                                .first_slot
                                .saturating_add(ahead)
                                .div_euclid(SLOTS_PER_DAY)
                                .saturating_add(1)
                                .saturating_mul(SLOTS_PER_DAY)
                                .saturating_sub(ahead);
                            select = select.filter(past(
                                last.user_id,
                                Expr::col(S::Slot),
                                Expr::val(next.saturating_sub(1)),
                            ));
                        }
                        async move {
                            select
                                .limit(n)
                                .into_model::<SlotGroup>()
                                .all(self.db())
                                .await
                                .map_err(LibraryError::Orm)
                        }
                    },
                )
                .await?;
                Ok::<_, LibraryError>((ahead, rows))
            });
            let mut reads = futures::stream::iter(reads).buffered(DAY_READS);
            while let Some((ahead, rows)) = reads.try_next().await? {
                for row in rows {
                    let day = row
                        .first_slot
                        .saturating_add(ahead)
                        .div_euclid(SLOTS_PER_DAY);
                    // A day the clocks change on is in two parts.
                    let heard = days.entry((row.user_id, day)).or_default();
                    *heard = heard.saturating_add(heard_ms(row.listened));
                }
            }
        }
        Ok(days
            .into_iter()
            .map(|((user_id, day), listened_ms)| DayListening {
                user_id,
                day: day_of_index(day),
                listened_ms,
            })
            .collect())
    }

    /// Everything people ever listened to, one row per person and edition,
    /// with how much of it fell in a range.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose listening; none for an empty list.
    /// * `slots` - The range [`EditionListening::listened_ms`] counts.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn listening_by_edition(
        &self,
        users: &[i64],
        slots: Range<i64>,
    ) -> Result<Vec<EditionListening>> {
        use listening_slots::Column as S;
        use sea_orm::sea_query::ExprTrait as _;
        let mut out = Vec::new();
        for part in users.chunks(in_chunk(self, 8)) {
            let in_range: SimpleExpr = Expr::case(
                Expr::col(S::Slot)
                    .gte(slots.start)
                    .and(Expr::col(S::Slot).lt(slots.end)),
                Expr::col(S::ListenedMs),
            )
            .finally(0i64)
            .into();
            let select = listening_slots::Entity::find()
                .select_only()
                .column(S::UserId)
                .column(S::EditionId)
                .column_as(S::Slot.min(), "first_slot")
                .column_as(S::Slot.max(), "last_slot")
                .expr_as(in_range.sum(), "in_range")
                .expr_as(sum_listened(), "listened")
                .filter(S::UserId.is_in(part.iter().copied()))
                .group_by(S::UserId)
                .group_by(S::EditionId)
                .order_by_asc(S::UserId)
                .order_by_asc(S::EditionId);
            let rows = read_shrinking_with_tail(
                self.stats_page(),
                None,
                |_, last: Option<&EditionGroup>, n| {
                    let mut select = select.clone();
                    if let Some(last) = last {
                        select = select.filter(past(
                            last.user_id,
                            Expr::col(S::EditionId),
                            Expr::val(last.edition_id.clone()),
                        ));
                    }
                    async move {
                        select
                            .limit(n)
                            .into_model::<EditionGroup>()
                            .all(self.db())
                            .await
                            .map_err(LibraryError::Orm)
                    }
                },
            )
            .await?;
            out.extend(rows.into_iter().map(|row| EditionListening {
                user_id: row.user_id,
                edition_id: row.edition_id,
                first_slot: row.first_slot,
                last_slot: row.last_slot,
                listened_ms: heard_ms(row.in_range),
                total_ms: heard_ms(row.listened),
            }));
        }
        Ok(out)
    }

    /// Rows a stats read asks for at once.
    fn stats_page(&self) -> u64 {
        u64::try_from(result_page(self)).unwrap_or(1)
    }

    /// The books people finished, here or on a server an integration
    /// follows, one row per person and work.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose books; none for an empty list.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn finished_works(&self, users: &[i64]) -> Result<Vec<FinishedWork>> {
        /// The day written down, and the moment when it is known.
        type Finish = (Option<NaiveDate>, Option<DateTime<Utc>>);
        let moment = |at: Option<&str>| {
            at.and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.with_timezone(&Utc))
        };
        let mut found: BTreeMap<(i64, String), Finish> = BTreeMap::new();
        for part in users.chunks(in_chunk(self, 8)) {
            use user_title_state::Column as T;
            let states = read_paged(
                self,
                user_title_state::Entity::find()
                    .filter(T::UserId.is_in(part.iter().copied()))
                    .filter(T::IsFinished.eq(1)),
                None,
            )
            .await?;
            for state in states {
                // The day was written with the finish when they agree;
                // another was chosen, or is when an app played offline.
                let at = moment(state.finished_changed_at.as_deref())
                    .filter(|at| state.finished_on.as_deref() == Some(local_day(*at).as_str()));
                let day = state
                    .finished_on
                    .as_deref()
                    .and_then(|day| day.parse().ok());
                found.insert((state.user_id, state.work_id), (day, at));
            }
            use portal_identities::Column as I;
            let identities: BTreeMap<i64, i64> = read_paged(
                self,
                portal_identities::Entity::find()
                    .filter(I::UserId.is_in(part.iter().copied())),
                None,
            )
            .await?
            .into_iter()
            .filter_map(|identity| Some((identity.id, identity.user_id?)))
            .collect();
            let ids: Vec<i64> = identities.keys().copied().collect();
            for ids in ids.chunks(in_chunk(self, 8)) {
                use listening_progress::Column as L;
                let elsewhere = read_paged(
                    self,
                    listening_progress::Entity::find()
                        .filter(L::IdentityId.is_in(ids.iter().copied()))
                        .filter(L::IsFinished.eq(1)),
                    None,
                )
                .await?;
                for row in elsewhere {
                    let Some(user) = row.identity_id.and_then(|id| identities.get(&id)) else {
                        continue;
                    };
                    let at = moment(row.last_listened_at.as_deref());
                    let day = at.and_then(|at| local_day(at).parse().ok());
                    // The day this library knows wins.
                    let known = found.entry((*user, row.work_id)).or_insert((day, at));
                    if known.0.is_none() {
                        *known = (day, at);
                    }
                }
            }
        }
        Ok(found
            .into_iter()
            .map(|((user_id, work_id), (day, at))| FinishedWork {
                user_id,
                work_id,
                day,
                at,
            })
            .collect())
    }

    /// What patrons set for their stats, by patron; one who set nothing is
    /// left out.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn listening_settings(
        &self,
        users: &[i64],
    ) -> Result<BTreeMap<i64, ListeningSettings>> {
        use listening_settings::Column as C;
        let mut out = BTreeMap::new();
        for part in users.chunks(in_chunk(self, 8)) {
            let rows = read_paged(
                self,
                listening_settings::Entity::find().filter(C::UserId.is_in(part.iter().copied())),
                None,
            )
            .await?;
            for row in rows {
                let goal = row
                    .goal_kind
                    .as_deref()
                    .and_then(GoalKind::parse)
                    .zip(row.goal_target.and_then(|target| u32::try_from(target).ok()))
                    .map(|(kind, target)| ListeningGoal { kind, target });
                out.insert(
                    row.user_id,
                    ListeningSettings {
                        time_zone: row.time_zone.as_deref().and_then(StatsZone::parse),
                        goal,
                        notice_seen: row.notice_seen_at.is_some(),
                    },
                );
            }
        }
        Ok(out)
    }

    /// Changes what a patron set for their stats.
    ///
    /// # Returns
    ///
    /// The settings after the change.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn change_listening_settings(
        &self,
        user_id: i64,
        edit: &ListeningSettingsEdit,
    ) -> Result<ListeningSettings> {
        let now = now_str();
        let mut statements = vec![batch::exec(
            "INSERT OR IGNORE INTO listening_settings (user_id, updated_at) VALUES (?, ?)",
            vec![batch::int(user_id), batch::text(&now)],
        )];
        if let Some(zone) = edit.time_zone {
            statements.push(batch::exec(
                "UPDATE listening_settings SET time_zone = ?, updated_at = ? WHERE user_id = ?",
                vec![
                    batch::text(zone.name()),
                    batch::text(&now),
                    batch::int(user_id),
                ],
            ));
        }
        if let Some(goal) = edit.goal {
            statements.push(batch::exec(
                "UPDATE listening_settings SET goal_kind = ?, goal_target = ?, updated_at = ? \
                 WHERE user_id = ?",
                vec![
                    batch::text_opt(goal.map(|goal| goal.kind.as_str())),
                    batch::int_opt(goal.map(|goal| i64::from(goal.target))),
                    batch::text(&now),
                    batch::int(user_id),
                ],
            ));
        }
        if edit.notice_seen {
            statements.push(batch::exec(
                "UPDATE listening_settings SET notice_seen_at = ?, updated_at = ? \
                 WHERE user_id = ? AND notice_seen_at IS NULL",
                vec![batch::text(&now), batch::text(&now), batch::int(user_id)],
            ));
        }
        let operation_id = format!("listening-settings-{}", uuid::Uuid::new_v4().simple());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(self
            .listening_settings(&[user_id])
            .await?
            .remove(&user_id)
            .unwrap_or_default())
    }
}
