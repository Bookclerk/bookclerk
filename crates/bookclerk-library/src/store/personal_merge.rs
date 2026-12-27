//! The three-way merge behind store personal-state sync
//! (`docs/adr/store-personal-state.md`): for one field of one title, the
//! value Bookclerk holds, the value the store reported, and the value both
//! sides last agreed on (the baseline) decide whether to pull, push or leave
//! it. Sans-IO, so the rules are tested apart from the database and the
//! store.

use bookclerk_plugin_abi::{
    FinishedState, PersonalFields, PersonalStateChange, PersonalStateEntry, RatingScale,
    RatingScaleKind, ReadingStatus,
};
use serde::{Deserialize, Serialize};

use super::playback::{reaches_end, PlaybackMs, READING_AFTER_MS};
use super::user_title_state::local_day;
use crate::models::ReadingShelf;

/// One side's value of a field and when it last changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed<T> {
    /// The value; `None` means the side holds no value (unrated, no
    /// position, no review).
    pub value: Option<T>,
    /// When the value last changed, unix milliseconds (UTC); 0 when the side
    /// did not say.
    pub changed_at_ms: u64,
}

/// What to do with one field after merging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge<T> {
    /// Both sides hold this value; record it as the new baseline.
    Agreed(Option<T>),
    /// The store's value wins: write it to Bookclerk, then record it as the
    /// baseline.
    Pull(Option<T>),
    /// Bookclerk's value wins: send it to the store, and record it as the
    /// baseline once the store applied it.
    Push(Option<T>),
    /// The store did not report the field and Bookclerk did not change it
    /// since the baseline: nothing to do.
    Nothing,
}

/// Merges one field.
///
/// A side whose value equals the baseline has not changed and never
/// overwrites the other. When both changed, the later change time wins; a
/// store that gives no change time loses to a Bookclerk change made since
/// the last sync, and wins on the first sync (no baseline), where the store
/// is the older record.
///
/// # Arguments
///
/// * `local` - Bookclerk's value and change time.
/// * `remote` - The store's value and change time; `None` when the store
///   did not report the field.
/// * `baseline` - The value both sides last agreed on; `None` before the
///   first sync of this title.
///
/// # Returns
///
/// The action for this field.
#[must_use]
pub fn merge_field<T: PartialEq + Clone>(
    local: &Observed<T>,
    remote: Option<&Observed<T>>,
    baseline: Option<&Option<T>>,
) -> Merge<T> {
    let local_changed = baseline.map_or(local.value.is_some(), |base| local.value != *base);
    let Some(remote) = remote else {
        return if local_changed {
            Merge::Push(local.value.clone())
        } else {
            Merge::Nothing
        };
    };
    if local.value == remote.value {
        return Merge::Agreed(local.value.clone());
    }
    let remote_changed = baseline.map_or(remote.value.is_some(), |base| remote.value != *base);
    match (local_changed, remote_changed) {
        (false, true) => Merge::Pull(remote.value.clone()),
        (true, false) => Merge::Push(local.value.clone()),
        // Both changed (or, with no baseline, both hold a value).
        (true, true) | (false, false) => {
            let remote_wins = if remote.changed_at_ms == 0 {
                baseline.is_none()
            } else {
                remote.changed_at_ms > local.changed_at_ms
            };
            if remote_wins {
                Merge::Pull(remote.value.clone())
            } else {
                Merge::Push(local.value.clone())
            }
        }
    }
}

/// Merges one field of which the store may have refused Bookclerk's value.
///
/// While the refused value is still Bookclerk's, `agreed` is what the store
/// held when it refused, so any other value there is a newer change and
/// wins, with or without a change time. Otherwise this is [`merge_field`].
///
/// # Arguments
///
/// * `local`, `remote` - As [`merge_field`].
/// * `agreed` - The agreed value, when the field ever synced.
/// * `refused` - The value the store refused, when a refusal stands.
///
/// # Returns
///
/// The action for this field.
fn merge_refused<T: PartialEq + Clone>(
    local: &Observed<T>,
    remote: Option<&Observed<T>>,
    agreed: Option<&Agreed<T>>,
    refused: Option<&Agreed<T>>,
) -> Merge<T> {
    if let (Some(remote), Some(refused)) = (remote, refused) {
        let held = agreed.and_then(|a| a.value.as_ref());
        if refused.value == local.value
            && remote.value != local.value
            && remote.value.as_ref() != held
        {
            return Merge::Pull(remote.value.clone());
        }
    }
    merge_field(local, remote, agreed.map(|a| &a.value))
}

/// The store's value as the agreed one, for a field about to be pushed: a
/// refusal then tells a later change on the store from the value it kept.
/// What was agreed before stays when the store did not report the field.
fn reported<T: Clone>(remote: Option<&Observed<T>>, agreed: Option<&Agreed<T>>) -> Option<Agreed<T>> {
    remote
        .map(|r| Agreed {
            value: r.value.clone(),
        })
        .or_else(|| agreed.cloned())
}

/// Clamps a store's change time to `now_ms`, so a store clock running ahead
/// cannot win every later merge.
///
/// # Arguments
///
/// * `changed_at_ms` - The time the store reported.
/// * `now_ms` - The host's time when it read the store.
///
/// # Returns
///
/// The earlier of the two.
#[must_use]
pub fn clamp_store_time(changed_at_ms: u64, now_ms: u64) -> u64 {
    changed_at_ms.min(now_ms)
}

/// Whether a store position may cross onto a Bookclerk edition: both
/// runtimes are known and agree within 1 percent, the rule person-state
/// records use between libraries (`docs/adr/person-state.md`).
///
/// # Arguments
///
/// * `store_runtime_ms` - The runtime the store reported.
/// * `edition_runtime_ms` - The edition's runtime as Bookclerk holds it.
///
/// # Returns
///
/// `true` when the timelines match.
#[must_use]
pub fn timelines_match(store_runtime_ms: Option<u64>, edition_runtime_ms: Option<u64>) -> bool {
    match (store_runtime_ms, edition_runtime_ms) {
        (Some(store), Some(edition)) if store > 0 && edition > 0 => {
            store.abs_diff(edition).saturating_mul(100) <= store.max(edition)
        }
        _ => false,
    }
}

/// How far a catalog runtime may be off the recording: stores list whole
/// minutes.
const CATALOG_RUNTIME_SLACK_MS: u64 = 60_000;

/// Whether a copy runs as long as the store's catalog says its product
/// does: within 1 percent, or within a minute for a short recording, since
/// a catalog runtime is rounded to minutes.
///
/// # Arguments
///
/// * `catalog_ms` - The runtime the store's catalog lists.
/// * `copy_ms` - The copy's runtime with its cut added back.
///
/// # Returns
///
/// `true` when the copy can be the product's recording.
fn catalog_runtime_matches(catalog_ms: Option<u64>, copy_ms: Option<u64>) -> bool {
    match (catalog_ms, copy_ms) {
        (Some(catalog), Some(copy)) if catalog > 0 && copy > 0 => {
            timelines_match(catalog_ms, copy_ms)
                || catalog.abs_diff(copy) <= CATALOG_RUNTIME_SLACK_MS
        }
        _ => false,
    }
}

/// Whether `text`, a review a store answered without a headline, is
/// `agreed` as a store that keeps no headline holds it: the text alone, or
/// the headline and the text joined by a blank line.
///
/// # Arguments
///
/// * `text` - The store's trimmed review text.
/// * `agreed` - The review last agreed with the store.
///
/// # Returns
///
/// `true` when the store holds the agreed review.
fn is_headless_form(text: &str, agreed: &Review) -> bool {
    if text == agreed.text {
        return true;
    }
    agreed.title.as_deref().is_some_and(|title| {
        text.strip_prefix(title)
            .and_then(|rest| rest.strip_prefix("\n\n"))
            .is_some_and(|rest| rest == agreed.text)
    })
}

/// True when `position_ms` counts as the end of a copy `runtime_ms` long
/// ([`reaches_end`]).
fn at_end(position_ms: u64, runtime_ms: u64) -> bool {
    PlaybackMs::new(position_ms)
        .zip(PlaybackMs::new(runtime_ms))
        .is_some_and(|(position, runtime)| reaches_end(position, runtime))
}

/// How much of the store's timeline a stored copy leaves out: the
/// milliseconds a store fetch cut from the start and the end (Audible's
/// brand intro and outro when trimming is on). The default cuts nothing,
/// which is also how a copy whose cut is unknown is treated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyTimelineCut {
    /// Milliseconds of the store's timeline before the copy's start.
    pub lead_in_ms: u64,
    /// Milliseconds of the store's timeline after the copy's end.
    pub tail_ms: u64,
}

impl CopyTimelineCut {
    /// The cut two stored columns hold (`lead_in_cut_ms`, `tail_cut_ms`):
    /// `None` when the lead-in is `NULL`, which is how an unknown cut is
    /// stored. A negative cell reads as nothing cut.
    #[must_use]
    pub fn from_stored(lead_in_ms: Option<i64>, tail_ms: Option<i64>) -> Option<Self> {
        let ms = |stored: i64| u64::try_from(stored).unwrap_or(0);
        Some(Self {
            lead_in_ms: ms(lead_in_ms?),
            tail_ms: tail_ms.map_or(0, ms),
        })
    }

    /// The two stored columns of a cut (`lead_in_cut_ms`, `tail_cut_ms`):
    /// both `NULL` when it is unknown.
    #[must_use]
    pub fn to_stored(cut: Option<Self>) -> (Option<i64>, Option<i64>) {
        let ms = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
        (
            cut.map(|cut| ms(cut.lead_in_ms)),
            cut.map(|cut| ms(cut.tail_ms)),
        )
    }

    /// A position measured on a copy with this cut, as a copy of the same
    /// recording with the cut `to` times it.
    ///
    /// # Arguments
    ///
    /// * `position_ms` - The position in the copy with this cut.
    /// * `to` - The other copy's cut.
    ///
    /// # Returns
    ///
    /// The position moved by the difference in lead-in, never before the
    /// start. The start stays the start: a listener who has not begun is
    /// not put past an intro the other copy keeps.
    #[must_use]
    pub fn rebase(self, position_ms: u64, to: Self) -> u64 {
        if position_ms == 0 {
            return 0;
        }
        position_ms
            .saturating_add(self.lead_in_ms)
            .saturating_sub(to.lead_in_ms)
    }

    /// [`Self::rebase`], and never past the other copy's end when the
    /// runtime of the copy with this cut is known: a position in an outro
    /// the other copy cuts is that copy's end.
    ///
    /// # Arguments
    ///
    /// * `position_ms` - The position in the copy with this cut.
    /// * `runtime_ms` - The runtime of the copy with this cut, when known.
    /// * `to` - The other copy's cut.
    #[must_use]
    pub fn rebase_within(self, position_ms: u64, runtime_ms: Option<u64>, to: Self) -> u64 {
        let moved = self.rebase(position_ms, to);
        match runtime_ms {
            Some(runtime) => moved.min(to.copy_runtime(self.store_runtime(runtime))),
            None => moved,
        }
    }

    /// The store's runtime of a copy `copy_runtime_ms` long: the copy plus
    /// both cuts.
    #[must_use]
    pub fn store_runtime(self, copy_runtime_ms: u64) -> u64 {
        copy_runtime_ms
            .saturating_add(self.lead_in_ms)
            .saturating_add(self.tail_ms)
    }

    /// The copy's runtime of a recording the store times at
    /// `store_runtime_ms`: the store's runtime less both cuts, never below
    /// zero.
    #[must_use]
    pub fn copy_runtime(self, store_runtime_ms: u64) -> u64 {
        store_runtime_ms
            .saturating_sub(self.lead_in_ms)
            .saturating_sub(self.tail_ms)
    }

    /// The copy's end on the store's timeline, when the copy cut an outro
    /// and the store gave its runtime: where the cut outro starts.
    fn outro_start(self, store_runtime_ms: Option<u64>) -> Option<u64> {
        store_runtime_ms
            .filter(|runtime| self.tail_ms > 0 && *runtime > 0)
            .map(|runtime| runtime.saturating_sub(self.tail_ms))
    }

    /// A position on the copy's timeline as the store times it.
    ///
    /// # Arguments
    ///
    /// * `position_ms` - The position in the copy.
    /// * `store_runtime_ms` - The runtime the store reported, when it did.
    ///
    /// # Returns
    ///
    /// `position_ms` plus the lead-in cut; when the copy cut an outro, a
    /// position at or past the copy's end is the store's end, so the cut
    /// outro never reads as unheard. A copy that cut nothing keeps the
    /// position as it is.
    #[must_use]
    pub fn to_store(self, position_ms: u64, store_runtime_ms: Option<u64>) -> u64 {
        let position = position_ms.saturating_add(self.lead_in_ms);
        match (self.outro_start(store_runtime_ms), store_runtime_ms) {
            (Some(outro), Some(runtime)) if position >= outro => runtime,
            _ => position,
        }
    }

    /// A position on the store's timeline as the copy times it.
    ///
    /// # Arguments
    ///
    /// * `position_ms` - The store's position.
    /// * `store_runtime_ms` - The runtime the store reported, when it did.
    ///
    /// # Returns
    ///
    /// `position_ms` less the lead-in cut: a position inside the cut intro
    /// is the copy's start, one inside the cut outro its end. A copy that
    /// cut nothing keeps the position as it is.
    #[must_use]
    pub fn to_copy(self, position_ms: u64, store_runtime_ms: Option<u64>) -> u64 {
        let position = match self.outro_start(store_runtime_ms) {
            Some(outro) => position_ms.min(outro),
            None => position_ms,
        };
        position.saturating_sub(self.lead_in_ms)
    }
}

/// A patron's three ratings of one title, each counted in the steps of a
/// scale: half stars (1 to 10) on Bookclerk's side ([`LocalPersonal`],
/// [`PersonalPull`]), and the store's declared [`RatingScale`] in a
/// [`PersonalBaseline`], so a value rounded for the store compares equal to
/// the store's echo of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratings {
    /// Overall rating, when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overall: Option<u32>,
    /// Narration (performance) rating, when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performance: Option<u32>,
    /// Story rating, when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<u32>,
}

impl Ratings {
    /// The ratings as a field value: `None` when all three are unrated.
    #[must_use]
    pub fn into_value(self) -> Option<Self> {
        (self.overall.is_some() || self.performance.is_some() || self.story.is_some())
            .then_some(self)
    }

    /// Half stars (1 to 10) from a stored rating in stars (0 to 5,
    /// possibly fractional): rounded to the nearest half star, `None` below
    /// a quarter star.
    #[must_use]
    pub fn halves(stored: Option<f64>) -> Option<u32> {
        let stored = stored?;
        if !stored.is_finite() || stored < 0.25 {
            return None;
        }
        let rounded = (stored * 2.0).round().min(f64::from(MAX_HALVES));
        // In 1..=10 after the checks above, so the conversion is exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(rounded as u32)
    }

    /// A rating in stars, as stored, from half stars.
    #[must_use]
    pub fn stars(halves: u32) -> f64 {
        f64::from(halves) / 2.0
    }
}

/// The most half stars a rating has.
const MAX_HALVES: u32 = 10;

/// A store's rating scale with its top step resolved, and the conversions
/// between it and Bookclerk's half stars
/// (`docs/adr/store-personal-state.md`, "Rating scales").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    /// The kind of scale.
    kind: RatingScaleKind,
    /// Its top step: 5 for whole stars, 10 for half stars, 2 to 100 for
    /// points, 2 or 3 for thumbs.
    top: u32,
    /// Whether the store rates performance and story apart from overall;
    /// only ever true on a whole-star scale.
    dimensions: bool,
}

impl Scale {
    /// The scale a store declared; a top step out of range falls back to
    /// the nearest one allowed (points 2 to 100, thumbs 2 or 3).
    #[must_use]
    pub fn of(declared: &RatingScale) -> Self {
        let top = match declared.kind {
            RatingScaleKind::WholeStars => 5,
            RatingScaleKind::HalfStars => MAX_HALVES,
            RatingScaleKind::Points => declared.steps.clamp(2, 100),
            RatingScaleKind::Thumbs => {
                if declared.steps >= 3 {
                    3
                } else {
                    2
                }
            }
        };
        Self {
            kind: declared.kind,
            top,
            dimensions: declared.dimensions && declared.kind == RatingScaleKind::WholeStars,
        }
    }

    /// Whether the store rates performance and story apart from overall:
    /// it declared `dimensions` on a whole-star scale. A store that did not
    /// keeps one overall rating, and Bookclerk's performance and story
    /// ratings are left alone.
    #[must_use]
    pub fn has_dimensions(self) -> bool {
        self.dimensions
    }

    /// A Bookclerk rating, in half stars, as the store's step.
    ///
    /// Stars round half up (3.5 is 4 whole stars); points scale linearly;
    /// thumbs are up from 4 stars, down at 2 stars or less, and in between
    /// neutral on three thumbs or no rating on two.
    #[must_use]
    pub fn to_store(self, halves: u32) -> Option<u32> {
        let halves = halves.clamp(1, MAX_HALVES);
        match self.kind {
            RatingScaleKind::WholeStars => Some(halves.div_ceil(2)),
            RatingScaleKind::HalfStars => Some(halves),
            RatingScaleKind::Points => Some(((halves * self.top + 5) / 10).max(1)),
            RatingScaleKind::Thumbs => {
                if halves >= THUMB_UP_HALVES {
                    Some(self.top)
                } else if halves <= THUMB_DOWN_HALVES {
                    Some(1)
                } else if self.top == 3 {
                    Some(2)
                } else {
                    None
                }
            }
        }
    }

    /// A store step as Bookclerk half stars: `None` for 0 (unrated) or a
    /// step past the top.
    ///
    /// A thumb up is 4 stars, neutral 3 and down 2; points scale linearly
    /// to the nearest half star.
    #[must_use]
    pub fn to_local(self, step: u32) -> Option<u32> {
        if step == 0 || step > self.top {
            return None;
        }
        Some(match self.kind {
            RatingScaleKind::WholeStars => step * 2,
            RatingScaleKind::HalfStars => step,
            RatingScaleKind::Points => ((step * 10 + self.top / 2) / self.top).clamp(1, MAX_HALVES),
            RatingScaleKind::Thumbs => {
                if step == self.top {
                    THUMB_UP_HALVES
                } else if step == 1 {
                    THUMB_DOWN_HALVES
                } else {
                    THUMB_NEUTRAL_HALVES
                }
            }
        })
    }

    /// Bookclerk's ratings, in half stars, on the store's scale: performance
    /// and story only on a whole-star store.
    fn ratings_to_store(self, local: Option<&Ratings>) -> Option<Ratings> {
        let local = local?;
        let dimension = |v: Option<u32>| {
            if self.has_dimensions() {
                v.and_then(|h| self.to_store(h))
            } else {
                None
            }
        };
        Ratings {
            overall: local.overall.and_then(|h| self.to_store(h)),
            performance: dimension(local.performance),
            story: dimension(local.story),
        }
        .into_value()
    }

    /// The store's ratings, in its steps, as Bookclerk half stars.
    fn ratings_to_local(self, store: &Ratings) -> Option<Ratings> {
        Ratings {
            overall: store.overall.and_then(|s| self.to_local(s)),
            performance: store.performance.and_then(|s| self.to_local(s)),
            story: store.story.and_then(|s| self.to_local(s)),
        }
        .into_value()
    }

    /// The ratings a store entry reports, in the store's steps: overall,
    /// performance and story from `ratingOverall`, `ratingPerformance` and
    /// `ratingStory` on a store that declared `dimensions`, and overall only
    /// from `ratingSteps` on any other. A step past the top is unrated.
    fn ratings_of(self, entry: &PersonalStateEntry) -> Ratings {
        let step = |v: Option<u32>| v.filter(|s| (1..=self.top).contains(s));
        if self.has_dimensions() {
            Ratings {
                overall: step(entry.rating_overall),
                performance: step(entry.rating_performance),
                story: step(entry.rating_story),
            }
        } else {
            Ratings {
                overall: step(entry.rating_steps),
                performance: None,
                story: None,
            }
        }
    }

    /// Writes `ratings`, in the store's steps, onto a push entry; 0 clears.
    fn write(self, ratings: Option<&Ratings>, entry: &mut PersonalStateEntry) {
        let ratings = ratings.cloned().unwrap_or_default();
        if self.has_dimensions() {
            entry.rating_overall = Some(ratings.overall.unwrap_or(0));
            entry.rating_performance = Some(ratings.performance.unwrap_or(0));
            entry.rating_story = Some(ratings.story.unwrap_or(0));
        } else {
            entry.rating_steps = Some(ratings.overall.unwrap_or(0));
        }
    }
}

/// Half stars from which a rating is a thumb up (4 stars).
const THUMB_UP_HALVES: u32 = 8;

/// Half stars a neutral thumb reads as (3 stars).
const THUMB_NEUTRAL_HALVES: u32 = 6;

/// Half stars up to which a rating is a thumb down (2 stars).
const THUMB_DOWN_HALVES: u32 = 4;

/// The days a patron started and finished a title, `YYYY-MM-DD` each.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingDates {
    /// The day they started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_on: Option<String>,
    /// The day they finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_on: Option<String>,
}

impl ReadingDates {
    /// The dates as a field value: `None` when neither is set.
    #[must_use]
    pub fn into_value(self) -> Option<Self> {
        (self.started_on.is_some() || self.finished_on.is_some()).then_some(self)
    }
}

/// The store's reading status as a field value: `None` when the store did
/// not report one, `Some(None)` when the title is on no shelf there.
pub(super) fn shelf_of(status: ReadingStatus) -> Option<Option<ReadingShelf>> {
    match status {
        ReadingStatus::Unknown => None,
        ReadingStatus::None => Some(None),
        ReadingStatus::WantToRead => Some(Some(ReadingShelf::WantToRead)),
        ReadingStatus::Reading => Some(Some(ReadingShelf::Reading)),
        ReadingStatus::Read => Some(Some(ReadingShelf::Read)),
        ReadingStatus::DidNotFinish => Some(Some(ReadingShelf::DidNotFinish)),
    }
}

/// The wire status for a Bookclerk shelf; `None` (no shelf) is
/// [`ReadingStatus::None`].
pub(super) fn status_of(shelf: Option<ReadingShelf>) -> ReadingStatus {
    match shelf {
        None => ReadingStatus::None,
        Some(ReadingShelf::WantToRead) => ReadingStatus::WantToRead,
        Some(ReadingShelf::Reading) => ReadingStatus::Reading,
        Some(ReadingShelf::Read) => ReadingStatus::Read,
        Some(ReadingShelf::DidNotFinish) => ReadingStatus::DidNotFinish,
    }
}

/// What a store declares for a patron's state: the fields it reads and
/// writes and the scale it rates on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreTerms {
    /// The fields the store reads.
    pub reads: PersonalFields,
    /// The fields the store writes.
    pub writes: PersonalFields,
    /// The store's rating scale.
    pub scale: RatingScale,
}

/// A patron's review of one title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// Its headline, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its text.
    pub text: String,
}

/// The value both sides last agreed on for one field; absent from a
/// [`PersonalBaseline`] until that field first synced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct Agreed<T> {
    /// The agreed value; `None` means both held none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<T>,
}

/// What Bookclerk and the store last agreed on for one title, field by
/// field (`store_personal_baseline.state`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalBaseline {
    /// Listening position, milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Agreed<u64>>,
    /// The cut of the copy [`Self::position`] was agreed on, and a refused
    /// position was measured on; `None` when it was unknown. A copy acquired again with another cut moves the agreed
    /// position with the patron's, so the new copy alone is no change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_cut: Option<CopyTimelineCut>,
    /// Finished (`Some(true)`) or not (`None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<Agreed<bool>>,
    /// The three ratings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratings: Option<Agreed<Ratings>>,
    /// The review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Agreed<Review>>,
    /// The reading status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Agreed<ReadingShelf>>,
    /// The reading dates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<Agreed<ReadingDates>>,
    /// The store's own reference for the title, for a store matched by
    /// identifiers: the last one it reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_ref: Option<String>,
    /// The Bookclerk values the store refused. They are not agreed: the
    /// field keeps its old agreed value, and the refused one is only not
    /// sent again until the patron changes it.
    #[serde(default, skip_serializing_if = "RefusedValues::is_empty")]
    pub refused: RefusedValues,
}

impl PersonalBaseline {
    /// Notes that the store refused a push: each of its fields keeps the
    /// value last agreed on, and the value sent is not sent again until it
    /// changes.
    ///
    /// # Arguments
    ///
    /// * `sent` - The baseline the push would have settled at
    ///   ([`TitlePlan::pushed`]).
    /// * `fields` - The fields the push carried.
    /// * `off_shelf` - The title was on no shelf at the store
    ///   ([`TitlePlan::off_shelf`]).
    pub fn refuse(&mut self, sent: &Self, fields: &PersonalFields, off_shelf: bool) {
        if fields.position {
            // The plan put the agreed position on the same copy's timeline.
            self.refused.position.clone_from(&sent.position);
            self.position_cut = sent.position_cut;
        }
        if fields.finished {
            self.refused.finished.clone_from(&sent.finished);
        }
        if fields.ratings {
            self.refused.ratings.clone_from(&sent.ratings);
        }
        if fields.review {
            self.refused.review.clone_from(&sent.review);
        }
        if fields.reading_status {
            self.refused.status.clone_from(&sent.status);
        }
        if fields.reading_dates {
            self.refused.dates.clone_from(&sent.dates);
        }
        if fields.ratings || fields.review || fields.reading_dates {
            self.refused.off_shelf = off_shelf;
        }
    }

    /// Notes that the store took a push: each of its fields is agreed at
    /// the value sent, and no refusal of it stands.
    ///
    /// # Arguments
    ///
    /// * `sent` - The baseline the push settles at ([`TitlePlan::pushed`]).
    /// * `fields` - The fields the push carried.
    pub fn accept(&mut self, sent: &Self, fields: &PersonalFields) {
        if fields.position {
            self.position.clone_from(&sent.position);
            self.position_cut = sent.position_cut;
            self.refused.position = None;
        }
        if fields.finished {
            self.finished.clone_from(&sent.finished);
            self.refused.finished = None;
        }
        if fields.ratings {
            self.ratings.clone_from(&sent.ratings);
            self.refused.ratings = None;
        }
        if fields.review {
            self.review.clone_from(&sent.review);
            self.refused.review = None;
        }
        if fields.reading_status {
            self.status.clone_from(&sent.status);
            self.refused.status = None;
        }
        if fields.reading_dates {
            self.dates.clone_from(&sent.dates);
            self.refused.dates = None;
        }
        self.refused.settle_off_shelf();
    }
}

/// The last value of each field a store refused, in the form the baseline
/// keeps it ([`PersonalBaseline::refused`]); absent for a field with no
/// refusal standing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedValues {
    /// The refused listening position, milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Agreed<u64>>,
    /// The refused finished mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<Agreed<bool>>,
    /// The refused ratings, in the store's steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratings: Option<Agreed<Ratings>>,
    /// The refused review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Agreed<Review>>,
    /// The refused reading status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Agreed<ReadingShelf>>,
    /// The refused reading dates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<Agreed<ReadingDates>>,
    /// The title was on no shelf at the store when it refused the ratings,
    /// review or dates, which may be why: they go out again once it is on
    /// one. False when none of the three is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off_shelf: bool,
}

impl RefusedValues {
    /// Drops [`Self::off_shelf`] when no refusal it speaks of stands.
    pub fn settle_off_shelf(&mut self) {
        self.off_shelf &= self.ratings.is_some() || self.review.is_some() || self.dates.is_some();
    }

    /// True when no refusal stands.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Bookclerk's side of one title for one patron.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPersonal {
    /// Listening position in the patron's copy of the edition the store's
    /// product is; `None` when the patron has none (or is at the start).
    pub position: Observed<u64>,
    /// `Some(true)` when the patron finished the work, else `None`.
    pub finished: Observed<bool>,
    /// The patron's ratings of the work, in half stars.
    pub ratings: Observed<Ratings>,
    /// The patron's review of the work.
    pub review: Observed<Review>,
    /// The patron's reading status for the work.
    pub status: Observed<ReadingShelf>,
    /// The days the patron started and finished the work.
    pub dates: Observed<ReadingDates>,
    /// True when the patron ticked "Also post on the store" for the review.
    pub post_review: bool,
    /// The runtime of the patron's copy of the edition, milliseconds, when
    /// known.
    pub runtime_ms: Option<u64>,
    /// The runtime the store's catalog lists for the product, milliseconds,
    /// rounded to minutes: what a position is checked against when the
    /// store reports none of its own. `None` when it is not known, or when
    /// [`Self::runtime_ms`] was itself taken from it and so proves nothing.
    pub store_runtime_ms: Option<u64>,
    /// How much of the store's timeline the copy the position was measured
    /// on leaves out; positions are shifted by it between the two
    /// timelines. `None` when unknown, which shifts nothing.
    pub cut: Option<CopyTimelineCut>,
}

/// The changes a merge writes to Bookclerk for one title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonalPull {
    /// A new listening position; `Some(0)` is the start, when the store
    /// restarted the book.
    pub position: Option<u64>,
    /// A new finished flag.
    pub finished: Option<bool>,
    /// New ratings in half stars (`Some(None)` clears them).
    pub ratings: Option<Option<Ratings>>,
    /// A new review (`Some(None)` removes it).
    pub review: Option<Option<Review>>,
    /// A new reading status (`Some(None)` takes the work off every shelf).
    pub status: Option<Option<ReadingShelf>>,
    /// New reading dates (`Some(None)` clears both).
    pub dates: Option<Option<ReadingDates>>,
    /// When the store changed each pulled field, unix milliseconds (UTC),
    /// clamped to the host's clock; 0 where the store gave no time. Stored
    /// as the field's change time, so a pulled value keeps its place in
    /// the last-writer-wins order against another account's store.
    pub changed_at: PulledTimes,
}

/// The store's change times of the fields a [`PersonalPull`] writes,
/// unix milliseconds (UTC); 0 where the store gave none, and the write's
/// own time is used instead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PulledTimes {
    /// The position's change time.
    pub position: u64,
    /// The finished flag's change time.
    pub finished: u64,
    /// The ratings' change time.
    pub ratings: u64,
    /// The review's change time.
    pub review: u64,
    /// The reading status's change time.
    pub status: u64,
    /// The reading dates' change time.
    pub dates: u64,
}

impl PersonalPull {
    /// True when nothing is to be written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.position.is_none()
            && self.finished.is_none()
            && self.ratings.is_none()
            && self.review.is_none()
            && self.status.is_none()
            && self.dates.is_none()
    }
}

/// The merge of one title: what to write here, what to send to the store,
/// and the baselines to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitlePlan {
    /// The changes to write to Bookclerk.
    pub pull: PersonalPull,
    /// The change to send to the store, when any field won here.
    pub push: Option<PersonalStateChange>,
    /// The baseline once the pulls are written (pushed fields keep their
    /// old baseline until the store applies them).
    pub baseline: PersonalBaseline,
    /// The baseline once the store applied the push: [`Self::baseline`]
    /// with the pushed fields at the values sent.
    pub pushed: PersonalBaseline,
    /// True when the store reports the title on no shelf, or keeps none.
    pub off_shelf: bool,
}

/// The store's side of one title's work-level fields, as an entry reports
/// them; `None` for a field the store did not report or does not read.
/// Change times are clamped to the host's clock.
#[derive(Debug, Default)]
struct StoreSide {
    /// `Some(true)` when finished on the store.
    finished: Option<Observed<bool>>,
    /// The ratings, in the store's steps.
    ratings: Option<Observed<Ratings>>,
    /// The review; a store with none reports nothing, so it never clears
    /// Bookclerk's.
    review: Option<Observed<Review>>,
    /// The reading status.
    status: Option<Observed<ReadingShelf>>,
    /// The reading dates.
    dates: Option<Observed<ReadingDates>>,
}

impl StoreSide {
    /// Reads the fields the store declares from `remote`.
    ///
    /// # Arguments
    ///
    /// * `remote` - The store's entry, when it reported the title.
    /// * `base` - The last agreed values, to recognize the agreed review
    ///   from a store that keeps no headline.
    /// * `terms` - The fields the store reads, and its scale.
    /// * `now_ms` - The host's time, to clamp store change times.
    fn of(
        remote: Option<&PersonalStateEntry>,
        base: &PersonalBaseline,
        terms: &StoreTerms,
        now_ms: u64,
    ) -> Self {
        let Some(r) = remote else {
            return Self::default();
        };
        let reads = &terms.reads;
        let at = |t: Option<u64>| clamp_store_time(t.unwrap_or(0), now_ms);
        let finished = match r.finished {
            FinishedState::Finished => Some(Some(true)),
            FinishedState::Unfinished => Some(None),
            FinishedState::Unknown => None,
        }
        .filter(|_| reads.finished)
        .map(|value| Observed {
            value,
            changed_at_ms: at(r.finished_changed_at_unix_ms),
        });
        let rated = r.ratings_changed_at_unix_ms.is_some()
            || r.rating_overall.is_some()
            || r.rating_performance.is_some()
            || r.rating_story.is_some()
            || r.rating_steps.is_some();
        let ratings = (reads.ratings && rated).then(|| Observed {
            value: Scale::of(&terms.scale).ratings_of(r).into_value(),
            changed_at_ms: at(r.ratings_changed_at_unix_ms),
        });
        let status = shelf_of(r.reading_status)
            .filter(|_| reads.reading_status)
            .map(|value| Observed {
                value,
                changed_at_ms: at(r.reading_status_changed_at_unix_ms),
            });
        // Reported when the store gave either day or a change time.
        let days = ReadingDates {
            started_on: r.started_on.clone().filter(|d| !d.is_empty()),
            finished_on: r.finished_on.clone().filter(|d| !d.is_empty()),
        }
        .into_value();
        let dated = r.reading_dates_changed_at_unix_ms.is_some() || days.is_some();
        let dates = (reads.reading_dates && dated).then(|| Observed {
            value: days,
            changed_at_ms: at(r.reading_dates_changed_at_unix_ms),
        });
        Self {
            finished,
            ratings,
            review: reads
                .review
                .then(|| store_review(r, base, now_ms))
                .flatten(),
            status,
            dates,
        }
    }
}

/// The review an entry carries, `None` when it has none. Its text is
/// trimmed the way Bookclerk stores a review, so the same review compares
/// equal on both sides and in the baseline.
///
/// A store that keeps no headline answers the text alone: either the text
/// without it (Hardcover) or the headline as the first paragraph, above a
/// blank line (Chirp). Either way the same review as the agreed one is that
/// review, headline and all, so the headline sent with it is not read as
/// removed or as an edit.
fn store_review(
    r: &PersonalStateEntry,
    base: &PersonalBaseline,
    now_ms: u64,
) -> Option<Observed<Review>> {
    let trimmed = |t: &Option<String>| {
        t.as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    };
    let mut review = Review {
        title: trimmed(&r.review_title),
        text: trimmed(&r.review_text)?,
    };
    if let Some(Agreed {
        value: Some(agreed),
    }) = base.review.as_ref()
    {
        if review.title.is_none() && is_headless_form(&review.text, agreed) {
            review.clone_from(agreed);
        }
    }
    Some(Observed {
        value: Some(review),
        changed_at_ms: clamp_store_time(r.review_changed_at_unix_ms.unwrap_or(0), now_ms),
    })
}

/// One product of a work, with what [`plan_work_titles`] merges for it.
#[derive(Debug, Clone, Copy)]
pub struct TitleSides<'a> {
    /// The store's product id of the title.
    pub product_id: &'a str,
    /// Bookclerk's side; the work-level fields are the same for every
    /// product of the work.
    pub local: &'a LocalPersonal,
    /// The store's entry, when it reported the title.
    pub remote: Option<&'a PersonalStateEntry>,
    /// The last agreed values, before the first sync `None`.
    pub baseline: Option<&'a PersonalBaseline>,
    /// The fields the store reads and writes, and its scale.
    pub terms: &'a StoreTerms,
}

/// Merges the products one account holds of one work.
///
/// The finished flag, shelf, ratings, review and reading dates belong to
/// the work, so when several products report a change the newest store
/// change wins once for the work (the first product on a tie), and the
/// others get it as a push rather than pulling their own older value over
/// it. The finished flag and the shelf move together and are won together.
/// A listening position stays each product's own.
///
/// # Arguments
///
/// * `titles` - The work's products, in sync order.
/// * `now_ms` - The host's time, to clamp store change times.
///
/// # Returns
///
/// One plan per product, in order. The work's pull is on the first one
/// alone; when part of it is not written here, no product's push or
/// baseline of that part may settle.
#[must_use]
pub fn plan_work_titles(titles: &[TitleSides<'_>], now_ms: u64) -> Vec<TitlePlan> {
    let plan = |t: &TitleSides<'_>| {
        plan_title_on(
            t.product_id,
            t.local,
            t.remote,
            t.baseline,
            t.terms,
            now_ms,
        )
    };
    let mut plans: Vec<TitlePlan> = titles.iter().map(plan).collect();
    // Merging puts the winning finish on the first plan, whichever product
    // it came from.
    let finished_by = newest_move(&plans).unwrap_or(0);
    if titles.len() >= 2 {
        merge_work_pulls(titles, &mut plans, now_ms);
    }
    shelve_store_listening(titles, &mut plans, finished_by, now_ms);
    plans
}

/// Settles the work-level fields the products of one work pull apart on
/// their newest value ([`plan_work_titles`]).
fn merge_work_pulls(titles: &[TitleSides<'_>], plans: &mut [TitlePlan], now_ms: u64) {
    let mut won = newest_work_pull(plans);
    if won.is_empty() {
        return;
    }
    let kept = keep_newer_agreeing(titles, &mut won, now_ms);
    // Bookclerk now holds the winning values: merge every product against
    // them. What a product reported counts as agreed for those fields, so
    // the winner is settled and every other one is sent the winner.
    for (title, plan) in titles.iter().zip(plans.iter_mut()) {
        let base = title.baseline.cloned().unwrap_or_default();
        let theirs = StoreSide::of(title.remote, &base, title.terms, now_ms);
        let settled = settle_pulled(&base, &theirs, &won);
        let local = with_pulled(title.local, &won, now_ms);
        let position = (plan.pull.position, plan.pull.changed_at.position);
        *plan = plan_title_on(
            title.product_id,
            &local,
            title.remote,
            Some(&settled),
            title.terms,
            now_ms,
        );
        plan.pull = PersonalPull {
            position: position.0,
            changed_at: PulledTimes {
                position: position.1,
                ..PulledTimes::default()
            },
            ..PersonalPull::default()
        };
    }
    // Bookclerk already holds these.
    if kept.finished {
        won.finished = None;
        won.status = None;
    }
    if kept.ratings {
        won.ratings = None;
    }
    if kept.review {
        won.review = None;
    }
    if kept.dates {
        won.dates = None;
    }
    if let Some(first) = plans.first_mut() {
        first.pull = PersonalPull {
            position: first.pull.position,
            changed_at: PulledTimes {
                position: first.pull.changed_at.position,
                ..won.changed_at
            },
            ..won
        };
    }
}

/// How recent a store's first place, or first finished mark, in a title
/// synced before must be to count as listening since the last sync: thirty
/// days, in milliseconds. An older one was held back until now, such as by a
/// copy whose length did not match.
const FIRST_PLACE_RECENT_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Moves the work through the patron's shelves for listening done in the
/// store's own app, as listening here does: a position that moved there
/// puts it on *reading* with the day they started, and a finish there dates
/// the day they finished.
///
/// Only a change since the last sync counts. The first sync of an account
/// brings in every place the patron ever stopped at, and those say nothing
/// about what they are reading now; a title's first place or finished mark
/// after that counts when it is recent ([`FIRST_PLACE_RECENT_MS`]): a store
/// may say nothing of a title until it is finished. Listening older than the
/// patron's own last change of the shelf, or of the days, does not undo it.
/// A store that keeps shelves or days of its own has said so itself. As with
/// listening here, a finished work or one on *read* stays there, and a day
/// already there is kept.
///
/// `finished_by` is the index of the product whose finished mark the first
/// plan pulls: whether that mark is new is judged by what was agreed with
/// that product, not with another one of the work's.
fn shelve_store_listening(
    titles: &[TitleSides<'_>],
    plans: &mut [TitlePlan],
    finished_by: usize,
    now_ms: u64,
) {
    let Some(title) = titles.first() else {
        return;
    };
    let (local, reads) = (title.local, &title.terms.reads);
    let day = |ms: u64| {
        let ms = if ms == 0 { now_ms } else { ms };
        i64::try_from(ms)
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(local_day)
    };
    let recent = |at: u64| at > 0 && now_ms.saturating_sub(at) <= FIRST_PLACE_RECENT_MS;
    // The newest place that moved on, among the work's products.
    let moved = titles
        .iter()
        .zip(plans.iter())
        .filter(|(title, plan)| {
            let at = plan.pull.changed_at.position;
            title
                .baseline
                .is_some_and(|base| base.position.is_some() || recent(at))
                && plan.pull.position.is_some_and(|ms| ms >= READING_AFTER_MS)
        })
        .map(|(_, plan)| plan.pull.changed_at.position)
        .max();
    let finished_at = plans
        .first()
        .map_or(0, |plan| plan.pull.changed_at.finished);
    let finished_since = titles
        .get(finished_by)
        .and_then(|title| title.baseline)
        .is_some_and(|base| base.finished.is_some() || recent(finished_at));
    let sends_shelf = plans.iter().any(|plan| {
        plan.push
            .as_ref()
            .is_some_and(|push| push.fields.finished || push.fields.reading_status)
    });
    let Some(first) = plans.first_mut() else {
        return;
    };
    let pull = &mut first.pull;
    let days = local.dates.value.clone().unwrap_or_default();
    match pull.finished {
        Some(true) => {
            if finished_since
                && !reads.reading_status
                && !reads.reading_dates
                && pull.dates.is_none()
                && days.finished_on.is_none()
                && local.dates.changed_at_ms <= pull.changed_at.finished
            {
                pull.changed_at.dates = pull.changed_at.finished;
                pull.dates = Some(Some(ReadingDates {
                    finished_on: day(pull.changed_at.finished),
                    ..days
                }));
            }
        }
        Some(false) => {}
        None => {
            let Some(at) = moved else {
                return;
            };
            let unread = local.finished.value.is_none()
                && local.status.changed_at_ms <= at
                && match local.status.value {
                    None | Some(ReadingShelf::WantToRead | ReadingShelf::DidNotFinish) => true,
                    Some(ReadingShelf::Reading | ReadingShelf::Read) => false,
                };
            if !unread || sends_shelf || reads.reading_status || pull.status.is_some() {
                return;
            }
            pull.status = Some(Some(ReadingShelf::Reading));
            pull.changed_at.status = at;
            if !reads.reading_dates
                && pull.dates.is_none()
                && days.started_on.is_none()
                && local.dates.changed_at_ms <= at
            {
                pull.changed_at.dates = at;
                pull.dates = Some(Some(ReadingDates {
                    started_on: day(at),
                    ..days
                }));
            }
        }
    }
}

/// The index of the plan whose pull moves the work's finished flag or shelf
/// last, the first one on a tie; `None` when no plan moves them.
fn newest_move(plans: &[TitlePlan]) -> Option<usize> {
    let mut won: Option<(usize, u64)> = None;
    for (index, plan) in plans.iter().enumerate() {
        let pull = &plan.pull;
        let at = pull.changed_at.finished.max(pull.changed_at.status);
        if (pull.finished.is_some() || pull.status.is_some())
            && won.is_none_or(|(_, newest)| at > newest)
        {
            won = Some((index, at));
        }
    }
    won.map(|(index, _)| index)
}

/// The newest work-level value of each field among several products'
/// pulls, the first one on a tie; the position is left out.
fn newest_work_pull(plans: &[TitlePlan]) -> PersonalPull {
    let mut won = PersonalPull::default();
    // The finished flag and the shelf move together.
    if let Some(plan) = newest_move(plans).and_then(|index| plans.get(index)) {
        let pull = &plan.pull;
        won.finished = pull.finished;
        won.status = pull.status;
        won.changed_at.finished = pull.changed_at.finished;
        won.changed_at.status = pull.changed_at.status;
    }
    for plan in plans {
        let pull = &plan.pull;
        let at = &pull.changed_at;
        if pull.ratings.is_some() && (won.ratings.is_none() || at.ratings > won.changed_at.ratings)
        {
            won.ratings.clone_from(&pull.ratings);
            won.changed_at.ratings = at.ratings;
        }
        if pull.review.is_some() && (won.review.is_none() || at.review > won.changed_at.review) {
            won.review.clone_from(&pull.review);
            won.changed_at.review = at.review;
        }
        if pull.dates.is_some() && (won.dates.is_none() || at.dates > won.changed_at.dates) {
            won.dates.clone_from(&pull.dates);
            won.changed_at.dates = at.dates;
        }
    }
    won
}

/// The work-level fields whose newest store value Bookclerk already holds.
#[derive(Debug, Clone, Copy, Default)]
struct KeptFields {
    /// The finished flag and the shelf, which move together.
    finished: bool,
    /// The ratings.
    ratings: bool,
    /// The review.
    review: bool,
    /// The reading dates.
    dates: bool,
}

/// Lets a product whose value already is Bookclerk's win over an older pull
/// from another product: it asks for no pull of its own, so
/// [`newest_work_pull`] does not see it.
///
/// A pull without a change time stands, as it does for a single product.
///
/// # Arguments
///
/// * `titles` - The work's products.
/// * `won` - The newest pulls. A field a newer agreeing value beats becomes
///   Bookclerk's own value, at the time that store dated it, so the other
///   products are sent it.
/// * `now_ms` - The host's time, to clamp store change times.
///
/// # Returns
///
/// The fields replaced, which need no write here.
fn keep_newer_agreeing(
    titles: &[TitleSides<'_>],
    won: &mut PersonalPull,
    now_ms: u64,
) -> KeptFields {
    /// `at` raised to the time of `side` when it holds `mine`.
    fn agreeing<T: PartialEq>(at: u64, side: Option<&Observed<T>>, mine: Option<&T>) -> u64 {
        side.filter(|s| s.value.as_ref() == mine)
            .map_or(at, |s| at.max(s.changed_at_ms))
    }
    let Some(local) = titles.first().map(|t| t.local) else {
        return KeptFields::default();
    };
    // When each field's newest agreeing value changed in a store, or 0.
    let mut held = PulledTimes::default();
    for title in titles {
        let base = title.baseline.cloned().unwrap_or_default();
        let theirs = StoreSide::of(title.remote, &base, title.terms, now_ms);
        let scale = Scale::of(&title.terms.scale);
        let ratings = ratings_as_agreed(scale, local.ratings.value.as_ref(), &base);
        let finished = theirs.finished.as_ref();
        let status = theirs.status.as_ref();
        // The pair agrees only when neither part of it differs.
        if finished.is_none_or(|f| f.value == local.finished.value)
            && status.is_none_or(|s| s.value == local.status.value)
        {
            held.finished = agreeing(held.finished, finished, local.finished.value.as_ref());
            held.finished = agreeing(held.finished, status, local.status.value.as_ref());
        }
        held.ratings = agreeing(held.ratings, theirs.ratings.as_ref(), ratings.as_ref());
        held.review = agreeing(
            held.review,
            theirs.review.as_ref(),
            local.review.value.as_ref(),
        );
        held.dates = agreeing(
            held.dates,
            theirs.dates.as_ref(),
            local.dates.value.as_ref(),
        );
    }
    let beats = |held: u64, pulled: u64| pulled > 0 && held > pulled;
    let at = won.changed_at;
    let kept = KeptFields {
        finished: beats(held.finished, at.finished.max(at.status)),
        ratings: beats(held.ratings, at.ratings),
        review: beats(held.review, at.review),
        dates: beats(held.dates, at.dates),
    };
    if kept.finished {
        won.finished = Some(local.finished.value.unwrap_or(false));
        won.status = Some(local.status.value);
        won.changed_at.finished = held.finished;
        won.changed_at.status = held.finished;
    }
    if kept.ratings {
        won.ratings = Some(local.ratings.value.clone());
        won.changed_at.ratings = held.ratings;
    }
    if kept.review {
        won.review = Some(local.review.value.clone());
        won.changed_at.review = held.review;
    }
    if kept.dates {
        won.dates = Some(local.dates.value.clone());
        won.changed_at.dates = held.dates;
    }
    kept
}

/// Bookclerk's ratings in the store's steps, as compared with the store's.
///
/// A rating pulled in the store's steps and stored in half stars may not
/// convert back to the same steps (74 points is 3.5 stars, which is 70).
/// While Bookclerk still holds what the agreed value converts to, the
/// patron has not changed it: it compares as the agreed value, so a sync
/// alone never rewrites the store's rating.
///
/// # Arguments
///
/// * `scale` - The store's rating scale.
/// * `local` - Bookclerk's ratings, in half stars.
/// * `base` - The last agreed values.
///
/// # Returns
///
/// The ratings in the store's steps, `None` when unrated.
fn ratings_as_agreed(
    scale: Scale,
    local: Option<&Ratings>,
    base: &PersonalBaseline,
) -> Option<Ratings> {
    let sent = scale.ratings_to_store(local);
    if let Some(Agreed {
        value: Some(agreed),
    }) = base.ratings.as_ref()
    {
        let held = scale.ratings_to_local(agreed);
        if scale.ratings_to_store(held.as_ref()) == sent {
            return Some(agreed.clone());
        }
    }
    sent
}

/// `base` with what the store reported for each field `won` pulls taken as
/// agreed; a field the product did not report keeps its old value.
fn settle_pulled(
    base: &PersonalBaseline,
    theirs: &StoreSide,
    won: &PersonalPull,
) -> PersonalBaseline {
    /// The reported value as an agreed one.
    fn agreed<T: Clone>(side: &Observed<T>) -> Agreed<T> {
        Agreed {
            value: side.value.clone(),
        }
    }
    let mut out = base.clone();
    if won.finished.is_some() || won.status.is_some() {
        if let Some(side) = theirs.finished.as_ref() {
            out.finished = Some(agreed(side));
        }
        if let Some(side) = theirs.status.as_ref() {
            out.status = Some(agreed(side));
        }
    }
    if let Some(side) = theirs.ratings.as_ref().filter(|_| won.ratings.is_some()) {
        out.ratings = Some(agreed(side));
    }
    if let Some(side) = theirs.review.as_ref().filter(|_| won.review.is_some()) {
        out.review = Some(agreed(side));
    }
    if let Some(side) = theirs.dates.as_ref().filter(|_| won.dates.is_some()) {
        out.dates = Some(agreed(side));
    }
    out
}

/// `local` as it is once `won` is written: the pulled values, dated as the
/// store dated them (`now_ms` where it did not).
fn with_pulled(local: &LocalPersonal, won: &PersonalPull, now_ms: u64) -> LocalPersonal {
    let at = |ms: u64| if ms == 0 { now_ms } else { ms };
    let mut out = local.clone();
    if let Some(finished) = won.finished {
        out.finished = Observed {
            value: finished.then_some(true),
            changed_at_ms: at(won.changed_at.finished),
        };
    }
    if let Some(status) = won.status {
        out.status = Observed {
            value: status,
            changed_at_ms: at(won.changed_at.status),
        };
    }
    if let Some(ratings) = won.ratings.as_ref() {
        out.ratings = Observed {
            value: ratings.clone(),
            changed_at_ms: at(won.changed_at.ratings),
        };
    }
    if let Some(review) = won.review.as_ref() {
        out.review = Observed {
            value: review.clone(),
            changed_at_ms: at(won.changed_at.review),
        };
    }
    if let Some(dates) = won.dates.as_ref() {
        out.dates = Observed {
            value: dates.clone(),
            changed_at_ms: at(won.changed_at.dates),
        };
    }
    out
}

/// Merges one title on a whole-star store that rates performance and story
/// apart (as Audible does); see [`plan_title_on`].
///
/// # Arguments
///
/// * `product_id` - The store's product id of the title.
/// * `local` - Bookclerk's side.
/// * `remote` - The store's entry, when it reported the title.
/// * `baseline` - The last agreed values, before the first sync `None`.
/// * `reads` - The fields the store reads.
/// * `writes` - The fields the store writes.
/// * `now_ms` - The host's time, to clamp store change times.
///
/// # Returns
///
/// The plan for this title.
#[must_use]
pub fn plan_title(
    product_id: &str,
    local: &LocalPersonal,
    remote: Option<&PersonalStateEntry>,
    baseline: Option<&PersonalBaseline>,
    reads: PersonalFields,
    writes: PersonalFields,
    now_ms: u64,
) -> TitlePlan {
    let terms = StoreTerms {
        reads,
        writes,
        scale: RatingScale {
            kind: RatingScaleKind::WholeStars,
            steps: 0,
            dimensions: true,
        },
    };
    plan_title_on(product_id, local, remote, baseline, &terms, now_ms)
}

/// Merges one title's fields.
///
/// A field the store does not declare for reading is merged as not
/// reported, and a push of a field it does not declare for writing is
/// dropped. A position syncs only between timelines that match
/// (`timelines_match`). When the store answered for the title and holds no
/// position, Bookclerk's goes out once its copy runs as long as the store says the
/// product does: the runtime the store reported, or else its catalog's
/// (`catalog_runtime_matches`). A review is pushed only when the patron
/// ticked "Also post on the store", and a store that reports no position or
/// no review never clears Bookclerk's.
///
/// A value the store refused ([`PersonalBaseline::refused`]) is not sent
/// again while it is still Bookclerk's; the refusal is dropped once the
/// field agrees, is pulled, or changes here.
///
/// Ratings merge on the store's scale: Bookclerk's half stars are rounded
/// to the store's step first, so a store value replaces Bookclerk's only
/// when it falls in a different step, and the baseline keeps the step sent
/// so the store's echo of a rounded rating is no change. On a store
/// without performance and story ratings, a pull keeps Bookclerk's.
///
/// # Arguments
///
/// * `product_id` - The store's product id of the title.
/// * `local` - Bookclerk's side.
/// * `remote` - The store's entry, when it reported the title.
/// * `baseline` - The last agreed values, before the first sync `None`.
/// * `terms` - The fields the store reads and writes, and its scale.
/// * `now_ms` - The host's time, to clamp store change times.
///
/// # Returns
///
/// The plan for this title.
#[must_use]
#[allow(clippy::too_many_lines)] // One section per field, in wire order.
pub fn plan_title_on(
    product_id: &str,
    local: &LocalPersonal,
    remote: Option<&PersonalStateEntry>,
    baseline: Option<&PersonalBaseline>,
    terms: &StoreTerms,
    now_ms: u64,
) -> TitlePlan {
    let reads = &terms.reads;
    let writes = &terms.writes;
    let scale = Scale::of(&terms.scale);
    let base = baseline.cloned().unwrap_or_default();
    let mut plan = TitlePlan {
        pull: PersonalPull::default(),
        push: None,
        baseline: base.clone(),
        pushed: PersonalBaseline::default(),
        off_shelf: true,
    };
    // The store's own reference, as last reported.
    if let Some(store_ref) = remote
        .and_then(|r| r.store_ref.as_deref())
        .filter(|r| !r.is_empty())
    {
        plan.baseline.store_ref = Some(store_ref.to_owned());
    }
    // The values the push sends, laid over the post-pull baseline once the
    // merge is done, so settling a push keeps what this run pulled.
    let mut sent = PersonalBaseline::default();
    let at = |t: Option<u64>| clamp_store_time(t.unwrap_or(0), now_ms);
    let theirs = StoreSide::of(remote, &base, terms, now_ms);
    // A refusal stands only while the field still wants to send that value.
    let refused = std::mem::take(&mut plan.baseline.refused);
    let mut entry = PersonalStateEntry {
        product_id: product_id.to_owned(),
        store_ref: plan.baseline.store_ref.clone(),
        ..PersonalStateEntry::default()
    };
    let mut fields = PersonalFields::default();

    // Position: only between matching timelines the store reported. A zero
    // with a change time is a restart (the start, like Bookclerk's `None`);
    // a zero without one is no position at all. The wire decodes a zero as
    // `None`, so an absent position counts as zero here.
    // The store's position and runtime include what the copy cut, so the
    // runtimes compare with the cut added back and the position merges on
    // the copy's timeline (one inside the cut intro is the start).
    let cut = local.cut.unwrap_or_default();
    // The agreed and the refused position were measured on the copy of that
    // time: moved to this copy's timeline as the patron's own position was,
    // so acquiring the edition again with another cut changes neither side
    // and ends no refusal.
    let on_this_copy = |kept: &Agreed<u64>| {
        let moved = match (base.position_cut, local.cut) {
            (Some(from), Some(to)) if from != to => kept.value.map(|ms| {
                let moved = from.rebase(ms, to);
                // The patron's own position stopped at the new copy's end
                // when the old one was in an outro it cuts: it is then
                // short of the plain move by no more than the outro cut on
                // top. Any other place near the end is a seek.
                let outro_cut = to.tail_ms.saturating_sub(from.tail_ms);
                match (local.position.value, local.runtime_ms) {
                    (Some(at), Some(runtime))
                        if at < moved && moved - at <= outro_cut && at_end(at, runtime) =>
                    {
                        at
                    }
                    _ => moved,
                }
            }),
            _ => kept.value,
        };
        Agreed {
            value: moved.filter(|ms| *ms > 0),
        }
    };
    let agreed_position = base.position.as_ref().map(on_this_copy);
    let refused_position = refused.position.as_ref().map(on_this_copy);
    let store_runtime = remote.and_then(|r| r.runtime_ms);
    let remote_position = remote.filter(|_| reads.position).and_then(|r| {
        let position = r.position_ms.unwrap_or(0);
        let restarted = r.position_changed_at_unix_ms.is_some_and(|t| t > 0);
        if position == 0 && !restarted {
            return None;
        }
        let copy_as_store = local.runtime_ms.map(|runtime| cut.store_runtime(runtime));
        let position = cut.to_copy(position, r.runtime_ms);
        timelines_match(r.runtime_ms, copy_as_store).then(|| Observed {
            value: (position > 0).then_some(position),
            changed_at_ms: at(r.position_changed_at_unix_ms),
        })
    });
    // A store that answered for the title and holds no position for it has
    // never heard it played (or does not tell that from the start):
    // Bookclerk's position goes out when the copy runs as long as the store
    // says the product does, but nothing is pulled. A title the store left
    // out may have a position nobody saw, and one it agreed a position for
    // was started over there, which some stores show like never played. Nor
    // does a position on a copy whose cut is unknown go out first: where it
    // lies on the store's timeline is a guess.
    let unplayed_there = reads.position
        && local.cut.is_some()
        && base.position.as_ref().is_none_or(|a| a.value.is_none())
        && remote.is_some_and(|r| {
            r.position_ms.unwrap_or(0) == 0 && r.position_changed_at_unix_ms.unwrap_or(0) == 0
        });
    let copy_as_store = local.runtime_ms.map(|runtime| cut.store_runtime(runtime));
    let same_length = match store_runtime.filter(|ms| *ms > 0) {
        Some(reported) => timelines_match(Some(reported), copy_as_store),
        None => catalog_runtime_matches(local.store_runtime_ms, copy_as_store),
    };
    let merged = if remote_position.is_some()
        || (unplayed_there && same_length && local.position.value.is_some())
    {
        merge_refused(
            &local.position,
            remote_position.as_ref(),
            agreed_position.as_ref(),
            refused_position.as_ref(),
        )
    } else {
        // Not merged this run, so a refusal still stands.
        plan.baseline.refused.position.clone_from(&refused.position);
        Merge::Nothing
    };
    match merged {
        Merge::Agreed(v) => {
            plan.baseline.position = Some(Agreed { value: v });
            plan.baseline.position_cut = local.cut;
        }
        Merge::Pull(v) => {
            // `None` is the start: the store restarted the book.
            plan.pull.position = Some(v.unwrap_or(0));
            plan.pull.changed_at.position = remote_position.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.position = Some(Agreed { value: v });
            plan.baseline.position_cut = local.cut;
        }
        // The patron going back to the start (Start over, or a seek to
        // zero) after the last sync sends a zero with its change time,
        // which the store reads as a restart. With no change time there is
        // no progress row here at all, and nothing to send.
        Merge::Push(v) if writes.position && (v.is_some() || local.position.changed_at_ms > 0) => {
            plan.baseline.position = reported(remote_position.as_ref(), agreed_position.as_ref());
            plan.baseline.position_cut = local.cut;
            let value = Some(Agreed { value: v });
            if refused_position == value {
                plan.baseline.refused.position = value;
            } else {
                fields.position = true;
                let runtime = store_runtime.filter(|ms| *ms > 0).or(copy_as_store);
                entry.position_ms = Some(v.map_or(0, |v| cut.to_store(v, runtime)));
                entry.position_changed_at_unix_ms = Some(local.position.changed_at_ms);
                entry.runtime_ms = copy_as_store;
                sent.position = value;
            }
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // Finished.
    match merge_refused(
        &local.finished,
        theirs.finished.as_ref(),
        base.finished.as_ref(),
        refused.finished.as_ref(),
    ) {
        Merge::Agreed(v) => plan.baseline.finished = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            plan.pull.finished = Some(v.is_some());
            plan.pull.changed_at.finished = theirs.finished.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.finished = Some(Agreed { value: v });
        }
        Merge::Push(v) if writes.finished => {
            plan.baseline.finished = reported(theirs.finished.as_ref(), base.finished.as_ref());
            let value = Some(Agreed { value: v });
            if refused.finished == value {
                plan.baseline.refused.finished = value;
            } else {
                fields.finished = true;
                entry.finished = if v.is_some() {
                    FinishedState::Finished
                } else {
                    FinishedState::Unfinished
                };
                entry.finished_changed_at_unix_ms = Some(local.finished.changed_at_ms);
                sent.finished = value;
            }
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // Ratings, merged in the store's steps.
    let local_ratings = Observed {
        value: ratings_as_agreed(scale, local.ratings.value.as_ref(), &base),
        changed_at_ms: local.ratings.changed_at_ms,
    };
    match merge_refused(
        &local_ratings,
        theirs.ratings.as_ref(),
        base.ratings.as_ref(),
        refused.ratings.as_ref(),
    ) {
        Merge::Agreed(v) => plan.baseline.ratings = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            let mut pulled = v.as_ref().and_then(|v| scale.ratings_to_local(v));
            if !scale.has_dimensions() {
                // The store rates overall only: keep Bookclerk's others.
                let kept = local.ratings.value.clone().unwrap_or_default();
                pulled = Ratings {
                    overall: pulled.and_then(|p| p.overall),
                    performance: kept.performance,
                    story: kept.story,
                }
                .into_value();
            }
            plan.pull.ratings = Some(pulled);
            plan.pull.changed_at.ratings = theirs.ratings.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.ratings = Some(Agreed { value: v });
        }
        Merge::Push(v) if writes.ratings => {
            plan.baseline.ratings = reported(theirs.ratings.as_ref(), base.ratings.as_ref());
            fields.ratings = true;
            scale.write(v.as_ref(), &mut entry);
            entry.ratings_changed_at_unix_ms = Some(local.ratings.changed_at_ms);
            sent.ratings = Some(Agreed { value: v });
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // Review.
    match merge_refused(
        &local.review,
        theirs.review.as_ref(),
        base.review.as_ref(),
        refused.review.as_ref(),
    ) {
        Merge::Agreed(v) => plan.baseline.review = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            plan.pull.review = Some(v.clone());
            plan.pull.changed_at.review = theirs.review.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.review = Some(Agreed { value: v });
        }
        // A review is never removed from the store, and posted only when
        // the patron ticked it.
        Merge::Push(Some(v)) if writes.review && local.post_review => {
            plan.baseline.review = reported(theirs.review.as_ref(), base.review.as_ref());
            fields.review = true;
            entry.review_title = v.title.clone();
            entry.review_text = Some(v.text.clone());
            entry.review_changed_at_unix_ms = Some(local.review.changed_at_ms);
            sent.review = Some(Agreed { value: Some(v) });
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // Reading status.
    // A store that keeps shelves but no finished mark learns a finished
    // work without a shelf as read, rather than as unshelved.
    let local_status = if local.status.value.is_none()
        && local.finished.value == Some(true)
        && writes.reading_status
        && !writes.finished
    {
        Observed {
            value: Some(ReadingShelf::Read),
            changed_at_ms: local.finished.changed_at_ms,
        }
    } else {
        local.status.clone()
    };
    match merge_refused(
        &local_status,
        theirs.status.as_ref(),
        base.status.as_ref(),
        refused.status.as_ref(),
    ) {
        Merge::Agreed(v) => plan.baseline.status = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            plan.pull.status = Some(v);
            plan.pull.changed_at.status = theirs.status.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.status = Some(Agreed { value: v });
            // The shelf and the finished flag move together, as they do when
            // the patron edits them: a pulled read finishes the work, and any
            // other shelf (or none) unfinishes it. Left alone when the store's
            // own finished mark was merged this run.
            if plan.pull.finished.is_none() && !fields.finished {
                let finished = v == Some(ReadingShelf::Read);
                if local.finished.value.unwrap_or(false) != finished {
                    plan.pull.finished = Some(finished);
                    plan.pull.changed_at.finished = plan.pull.changed_at.status;
                    if theirs
                        .finished
                        .as_ref()
                        .is_some_and(|r| r.value.is_some() == finished)
                    {
                        plan.baseline.finished = Some(Agreed {
                            value: finished.then_some(true),
                        });
                    }
                }
            }
        }
        Merge::Push(v) if writes.reading_status => {
            plan.baseline.status = reported(theirs.status.as_ref(), base.status.as_ref());
            let value = Some(Agreed { value: v });
            if refused.status == value {
                plan.baseline.refused.status = value;
            } else {
                fields.reading_status = true;
                entry.reading_status = status_of(v);
                entry.reading_status_changed_at_unix_ms = Some(local_status.changed_at_ms);
                sent.status = value;
            }
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // The other way round: a pulled finished mark, with no shelf merged
    // this run (a store such as Audible keeps no shelves), moves the shelf
    // as a finish or unfinish in the editor does: finished goes on read,
    // and unfinished comes off read.
    if let Some(finished) = plan.pull.finished {
        if plan.pull.status.is_none() && !fields.reading_status {
            let on_read = matches!(local.status.value, Some(ReadingShelf::Read));
            let moved = match (finished, on_read) {
                (true, false) => Some(Some(ReadingShelf::Read)),
                (false, true) => Some(None),
                (true, true) | (false, false) => None,
            };
            if let Some(moved) = moved {
                plan.pull.status = Some(moved);
                plan.pull.changed_at.status = plan.pull.changed_at.finished;
            }
        }
    }

    // Reading dates: reported when the store gave either day or a change
    // time; a push carries both days, an absent one cleared.
    match merge_refused(
        &local.dates,
        theirs.dates.as_ref(),
        base.dates.as_ref(),
        refused.dates.as_ref(),
    ) {
        Merge::Agreed(v) => plan.baseline.dates = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            plan.pull.dates = Some(v.clone());
            plan.pull.changed_at.dates = theirs.dates.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.dates = Some(Agreed { value: v });
        }
        Merge::Push(v) if writes.reading_dates => {
            plan.baseline.dates = reported(theirs.dates.as_ref(), base.dates.as_ref());
            fields.reading_dates = true;
            let dates = v.clone().unwrap_or_default();
            entry.started_on = dates.started_on;
            entry.finished_on = dates.finished_on;
            entry.reading_dates_changed_at_unix_ms = Some(local.dates.changed_at_ms);
            sent.dates = Some(Agreed { value: v });
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // A store that keeps ratings, a review and dates only for a shelved
    // title (Hardcover) dropped them when the title left its shelves. When
    // this push shelves it again, send Bookclerk's values with it even though
    // the baseline says they were agreed.
    let unshelved_there = remote.is_some_and(|r| {
        reads.reading_status && r.reading_status == ReadingStatus::None
    });
    let shelving = fields.reading_status
        && !matches!(
            entry.reading_status,
            ReadingStatus::None | ReadingStatus::Unknown
        );
    if unshelved_there && shelving {
        if writes.ratings && !fields.ratings && local_ratings.value.is_some() {
            fields.ratings = true;
            scale.write(local_ratings.value.as_ref(), &mut entry);
            entry.ratings_changed_at_unix_ms = Some(local.ratings.changed_at_ms);
            sent.ratings = Some(Agreed {
                value: local_ratings.value.clone(),
            });
        }
        if writes.reading_dates && !fields.reading_dates {
            if let Some(dates) = local.dates.value.clone() {
                fields.reading_dates = true;
                entry.started_on.clone_from(&dates.started_on);
                entry.finished_on.clone_from(&dates.finished_on);
                entry.reading_dates_changed_at_unix_ms = Some(local.dates.changed_at_ms);
                sent.dates = Some(Agreed { value: Some(dates) });
            }
        }
        if writes.review && local.post_review && !fields.review {
            if let Some(review) = local.review.value.clone() {
                fields.review = true;
                entry.review_title.clone_from(&review.title);
                entry.review_text = Some(review.text.clone());
                entry.review_changed_at_unix_ms = Some(local.review.changed_at_ms);
                sent.review = Some(Agreed {
                    value: Some(review),
                });
            }
        }
    }

    // A title that was on no shelf when the store refused a rating, a
    // review or dates, and is on one now or put on one by this push, may
    // have been refused for that: those refusals are over, and the values
    // go out again.
    plan.off_shelf = theirs.status.as_ref().is_none_or(|s| s.value.is_none());
    let shelved_since = refused.off_shelf && !plan.off_shelf;
    if !shelving && !shelved_since {
        if fields.ratings && refused.ratings == sent.ratings {
            fields.ratings = false;
            entry.rating_overall = None;
            entry.rating_performance = None;
            entry.rating_story = None;
            entry.rating_steps = None;
            entry.ratings_changed_at_unix_ms = None;
            plan.baseline.refused.ratings = sent.ratings.take();
        }
        if fields.review && refused.review == sent.review {
            fields.review = false;
            entry.review_title = None;
            entry.review_text = None;
            entry.review_changed_at_unix_ms = None;
            plan.baseline.refused.review = sent.review.take();
        }
        if fields.reading_dates && refused.dates == sent.dates {
            fields.reading_dates = false;
            entry.started_on = None;
            entry.finished_on = None;
            entry.reading_dates_changed_at_unix_ms = None;
            plan.baseline.refused.dates = sent.dates.take();
        }
    }
    plan.baseline.refused.off_shelf = plan.off_shelf;
    plan.baseline.refused.settle_off_shelf();

    if bookclerk_plugin_abi::any_personal_field(&fields) {
        plan.push = Some(PersonalStateChange { fields, entry });
    }
    plan.pushed = PersonalBaseline {
        position_cut: if sent.position.is_some() {
            local.cut
        } else {
            plan.baseline.position_cut
        },
        position: sent.position.or_else(|| plan.baseline.position.clone()),
        finished: sent.finished.or_else(|| plan.baseline.finished.clone()),
        ratings: sent.ratings.or_else(|| plan.baseline.ratings.clone()),
        review: sent.review.or_else(|| plan.baseline.review.clone()),
        status: sent.status.or_else(|| plan.baseline.status.clone()),
        dates: sent.dates.or_else(|| plan.baseline.dates.clone()),
        store_ref: plan.baseline.store_ref.clone(),
        refused: plan.baseline.refused.clone(),
    };
    plan
}

/// The field merge and the title planner, case by case.
#[cfg(test)]
mod tests {
    use super::*;

    /// One side's rating `value`, changed at `at`.
    fn side(value: Option<u32>, at: u64) -> Observed<u32> {
        Observed {
            value,
            changed_at_ms: at,
        }
    }

    /// Equal sides agree whatever the baseline.
    #[test]
    fn equal_sides_agree_whatever_the_baseline() {
        assert_eq!(
            merge_field(&side(Some(4), 10), Some(&side(Some(4), 20)), Some(&Some(2))),
            Merge::Agreed(Some(4))
        );
        assert_eq!(
            merge_field(&side(None, 0), Some(&side(None, 0)), None),
            Merge::Agreed(None)
        );
    }

    /// Only the side that moved from the baseline wins.
    #[test]
    fn only_the_side_that_moved_from_the_baseline_wins() {
        let base = Some(Some(3));
        assert_eq!(
            merge_field(&side(Some(3), 99), Some(&side(Some(5), 1)), base.as_ref()),
            Merge::Pull(Some(5)),
            "the store changed; an older store time still wins"
        );
        assert_eq!(
            merge_field(&side(Some(1), 1), Some(&side(Some(3), 99)), base.as_ref()),
            Merge::Push(Some(1)),
            "Bookclerk changed; a newer store time on an unchanged value loses"
        );
        assert_eq!(
            merge_field(&side(None, 5), Some(&side(Some(3), 0)), base.as_ref()),
            Merge::Push(None),
            "a cleared rating is a change too"
        );
    }

    /// When both changed the later change wins.
    #[test]
    fn when_both_changed_the_later_change_wins() {
        let base = Some(Some(3));
        assert_eq!(
            merge_field(
                &side(Some(4), 100),
                Some(&side(Some(5), 200)),
                base.as_ref()
            ),
            Merge::Pull(Some(5))
        );
        assert_eq!(
            merge_field(
                &side(Some(4), 300),
                Some(&side(Some(5), 200)),
                base.as_ref()
            ),
            Merge::Push(Some(4))
        );
        assert_eq!(
            merge_field(
                &side(Some(4), 300),
                Some(&side(Some(5), 300)),
                base.as_ref()
            ),
            Merge::Push(Some(4)),
            "a tie keeps Bookclerk's value"
        );
        assert_eq!(
            merge_field(&side(Some(4), 1), Some(&side(Some(5), 0)), base.as_ref()),
            Merge::Push(Some(4)),
            "a store with no change time loses to a Bookclerk change"
        );
    }

    /// The first sync fills the empty side and otherwise trusts the store.
    #[test]
    fn the_first_sync_fills_the_empty_side_and_otherwise_trusts_the_store() {
        assert_eq!(
            merge_field(&side(None, 0), Some(&side(Some(5), 0)), None),
            Merge::Pull(Some(5))
        );
        assert_eq!(
            merge_field(&side(Some(2), 7), Some(&side(None, 0)), None),
            Merge::Push(Some(2))
        );
        assert_eq!(
            merge_field(&side(Some(2), 7), Some(&side(Some(5), 0)), None),
            Merge::Pull(Some(5))
        );
        assert_eq!(
            merge_field(&side(Some(2), 9), Some(&side(Some(5), 8)), None),
            Merge::Push(Some(2))
        );
    }

    /// An unreported field only pushes a bookclerk change.
    #[test]
    fn an_unreported_field_only_pushes_a_bookclerk_change() {
        assert_eq!(
            merge_field(&side(Some(3), 1), None, Some(&Some(3))),
            Merge::<u32>::Nothing
        );
        assert_eq!(
            merge_field(&side(Some(4), 1), None, Some(&Some(3))),
            Merge::Push(Some(4))
        );
        assert_eq!(
            merge_field(&side(None, 0), None, None),
            Merge::<u32>::Nothing
        );
        assert_eq!(
            merge_field(&side(Some(1), 0), None, None),
            Merge::Push(Some(1))
        );
    }

    /// Store times are clamped and timelines must agree within a percent.
    #[test]
    fn store_times_are_clamped_and_timelines_must_agree_within_a_percent() {
        assert_eq!(clamp_store_time(500, 400), 400);
        assert_eq!(clamp_store_time(300, 400), 300);
        assert!(timelines_match(Some(36_000_000), Some(36_300_000)));
        assert!(!timelines_match(Some(36_000_000), Some(36_500_000)));
        assert!(!timelines_match(None, Some(1)));
        assert!(!timelines_match(Some(0), Some(0)));
    }

    /// Every personal-state field.
    const ALL: PersonalFields = PersonalFields {
        position: true,
        finished: true,
        ratings: true,
        review: true,
        reading_status: true,
        reading_dates: true,
    };

    /// An observed `value`, changed at `at`.
    fn seen<T>(value: Option<T>, at: u64) -> Observed<T> {
        Observed {
            value,
            changed_at_ms: at,
        }
    }

    /// Bookclerk's side with nothing set, on a ten-hour edition.
    fn local() -> LocalPersonal {
        LocalPersonal {
            position: seen(None, 0),
            finished: seen(None, 0),
            ratings: seen(None, 0),
            review: seen(None, 0),
            status: seen(None, 0),
            dates: seen(None, 0),
            post_review: false,
            runtime_ms: Some(36_000_000),
            store_runtime_ms: None,
            cut: None,
        }
    }

    /// The store's empty entry for `id`.
    fn store(id: &str) -> PersonalStateEntry {
        PersonalStateEntry {
            product_id: id.into(),
            ..PersonalStateEntry::default()
        }
    }

    /// The first pull fills an empty library from the store.
    #[test]
    fn the_first_pull_fills_an_empty_library_from_the_store() {
        let mut remote = store("B01");
        remote.position_ms = Some(600_000);
        remote.position_changed_at_unix_ms = Some(50);
        remote.runtime_ms = Some(36_100_000);
        remote.finished = FinishedState::Finished;
        remote.rating_overall = Some(4);
        remote.rating_story = Some(0);
        remote.review_title = Some("Good".into());
        remote.review_text = Some("Really good.".into());
        remote.ratings_changed_at_unix_ms = Some(70);
        remote.review_changed_at_unix_ms = Some(5_000);
        let plan = plan_title("B01", &local(), Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, Some(600_000));
        assert_eq!(plan.pull.finished, Some(true));
        // Each pulled field carries the store's change time, clamped to
        // the host's clock; 0 where the store gave none.
        assert_eq!(
            plan.pull.changed_at,
            PulledTimes {
                position: 50,
                finished: 0,
                ratings: 70,
                review: 1_000,
                status: 0,
                dates: 0,
            }
        );
        assert_eq!(
            plan.pull.ratings,
            Some(Some(Ratings {
                overall: Some(8),
                performance: None,
                story: None,
            })),
            "four whole stars are eight half stars"
        );
        assert_eq!(
            plan.pull.review,
            Some(Some(Review {
                title: Some("Good".into()),
                text: "Really good.".into(),
            }))
        );
        assert!(plan.push.is_none());
        assert_eq!(
            plan.baseline.position,
            Some(Agreed {
                value: Some(600_000)
            })
        );
    }

    /// Positions shift by the copy's cut intro between the two timelines,
    /// and the runtimes compare with both cuts added back.
    #[test]
    fn positions_shift_by_the_cut_intro_between_timelines() {
        let cut = CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 3_000,
        };
        let mut mine = local();
        mine.cut = Some(cut);
        // The store times the whole recording: the copy plus both cuts.
        let mut remote = store("B01");
        remote.position_ms = Some(602_000);
        remote.position_changed_at_unix_ms = Some(50);
        remote.runtime_ms = Some(36_005_000);
        let plan = plan_title("B01", &mine, Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, Some(600_000));
        assert_eq!(
            plan.baseline.position,
            Some(Agreed {
                value: Some(600_000)
            })
        );

        // A position inside the cut intro is the copy's start, which a
        // copy with no position already agrees with.
        remote.position_ms = Some(1_500);
        let plan = plan_title("B01", &mine, Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, None);
        assert_eq!(plan.baseline.position, Some(Agreed { value: None }));

        // A position inside the cut outro is the copy's end, measured from
        // the store's exact runtime.
        remote.position_ms = Some(36_004_000);
        let plan = plan_title("B01", &mine, Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, Some(36_000_000));

        // A push adds the intro back, and the copy's end is the store's.
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(600_000),
            }),
            ..PersonalBaseline::default()
        };
        remote.position_ms = Some(602_000);
        mine.position = seen(Some(900_000), 2_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        let push = plan.push.expect("a push");
        assert_eq!(push.entry.position_ms, Some(902_000));
        assert_eq!(push.entry.runtime_ms, Some(36_005_000));
        assert_eq!(
            plan.pushed.position,
            Some(Agreed {
                value: Some(900_000)
            })
        );
        mine.position = seen(Some(36_000_000), 2_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        assert_eq!(
            plan.push.expect("a push").entry.position_ms,
            Some(36_005_000)
        );

        // A copy that cut nothing moves no position, even past the end of
        // a runtime that is only a minute-resolution estimate.
        mine.cut = Some(CopyTimelineCut::default());
        mine.position = seen(None, 0);
        let plan = plan_title("B01", &mine, Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, Some(602_000));
        remote.position_ms = Some(36_004_000);
        let plan = plan_title("B01", &mine, Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, Some(36_004_000));
        mine.position = seen(Some(36_002_000), 2_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        assert_eq!(
            plan.push.expect("a push").entry.position_ms,
            Some(36_002_000)
        );
    }

    /// A cut converts runtimes both ways and never underflows.
    #[test]
    fn a_cut_converts_runtimes_both_ways() {
        let cut = CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 3_000,
        };
        assert_eq!(cut.store_runtime(10_000), 15_000);
        assert_eq!(cut.copy_runtime(15_000), 10_000);
        assert_eq!(cut.copy_runtime(4_000), 0);
        assert_eq!(cut.to_store(500, None), 2_500);
        assert_eq!(cut.to_copy(1_000, None), 0);
        assert_eq!(cut.to_copy(u64::MAX, None), u64::MAX - 2_000);
        // With the store's runtime, the cut outro is the copy's end.
        assert_eq!(cut.to_copy(u64::MAX, Some(15_000)), 10_000);
        assert_eq!(cut.to_store(10_000, Some(15_000)), 15_000);
        assert_eq!(cut.to_store(9_999, Some(15_000)), 11_999);
        assert_eq!(cut.to_store(0, Some(0)), 2_000);
        // A copy that cut nothing keeps every position.
        let none = CopyTimelineCut::default();
        assert_eq!(none.to_copy(20_000, Some(15_000)), 20_000);
        assert_eq!(none.to_store(20_000, Some(15_000)), 20_000);
    }

    /// A copy acquired again with another cut moves the patron's position
    /// and the agreed one alike, so nothing is pulled or pushed for it.
    #[test]
    fn a_copy_with_another_cut_is_no_change() {
        let trimmed = CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 3_000,
        };
        let whole = CopyTimelineCut::default();
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(600_000),
            }),
            position_cut: Some(trimmed),
            ..PersonalBaseline::default()
        };
        let mut mine = local();
        mine.position = seen(Some(trimmed.rebase(600_000, whole)), 40);
        mine.cut = Some(whole);
        mine.runtime_ms = Some(36_005_000);
        let mut remote = store("B01");
        remote.position_ms = Some(602_000);
        remote.position_changed_at_unix_ms = Some(50);
        remote.runtime_ms = Some(36_005_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, None);
        assert!(plan.push.is_none());
        assert_eq!(plan.baseline.position_cut, Some(whole));

        // The store moved on meanwhile: only its change counts.
        remote.position_ms = Some(700_000);
        remote.position_changed_at_unix_ms = None;
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, Some(700_000));
        assert!(plan.push.is_none());
    }

    /// A refused position moves with the copy too: acquiring the edition
    /// again with another cut neither sends it again nor pulls the store's
    /// old one, and a later change on the store still wins.
    #[test]
    fn a_refused_position_follows_the_copys_cut() {
        let trimmed = CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 3_000,
        };
        let whole = CopyTimelineCut::default();
        let mut mine = local();
        mine.position = seen(Some(900_000), 500);
        mine.cut = Some(trimmed);
        let mut remote = store("B01");
        remote.position_ms = Some(602_000);
        remote.runtime_ms = Some(36_005_000);
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(600_000),
            }),
            position_cut: Some(trimmed),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        let push = plan.push.expect("the patron's change");
        assert_eq!(push.entry.position_ms, Some(902_000));
        let mut held = plan.baseline;
        held.refuse(&plan.pushed, &push.fields, plan.off_shelf);
        assert_eq!(held.position_cut, Some(trimmed));

        mine.position = seen(Some(trimmed.rebase(900_000, whole)), 500);
        mine.cut = Some(whole);
        mine.runtime_ms = Some(36_005_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&held), ALL, ALL, 1_000);
        assert!(plan.push.is_none() && plan.pull.is_empty(), "{plan:?}");
        assert_eq!(plan.baseline.position_cut, Some(whole));
        let on_whole = |ms| Some(Agreed { value: Some(ms) });
        assert_eq!(plan.baseline.position, on_whole(602_000));
        assert_eq!(plan.baseline.refused.position, on_whole(902_000));

        // A title the store left out keeps both where they were measured.
        let absent = plan_title("B01", &mine, None, Some(&held), ALL, ALL, 1_000);
        assert_eq!(absent.baseline, held);

        remote.position_ms = Some(700_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&held), ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, Some(700_000));
    }

    /// A position in an outro the new copy cuts stopped at that copy's
    /// end. So did the agreed one, and the store is not sent back there.
    #[test]
    fn a_position_in_a_newly_cut_outro_is_no_change() {
        let whole = CopyTimelineCut::default();
        let trimmed = CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 5_000,
        };
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(3_599_000),
            }),
            position_cut: Some(whole),
            ..PersonalBaseline::default()
        };
        let mut mine = local();
        let at = whole.rebase_within(3_599_000, Some(3_600_000), trimmed);
        assert_eq!(at, 3_593_000);
        mine.position = seen(Some(at), 40);
        mine.cut = Some(trimmed);
        mine.runtime_ms = Some(3_593_000);
        let mut remote = store("B01");
        remote.position_ms = Some(3_599_000);
        remote.position_changed_at_unix_ms = Some(30);
        remote.runtime_ms = Some(3_600_120);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        assert!(plan.push.is_none(), "{plan:?}");

        // Going back from there is the patron's own change.
        mine.position = seen(Some(600_000), 50);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        assert_eq!(plan.push.unwrap().entry.position_ms, Some(602_000));
    }

    /// A seek near the end of a copy that cuts no more of the outro is the
    /// patron's own change, not the end its position stopped at.
    #[test]
    fn a_seek_near_the_end_of_a_recut_copy_is_sent() {
        let trimmed = CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 3_000,
        };
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(3_580_000),
            }),
            position_cut: Some(trimmed),
            ..PersonalBaseline::default()
        };
        let mut mine = local();
        mine.position = seen(Some(3_575_000), 50);
        mine.cut = Some(CopyTimelineCut::default());
        mine.runtime_ms = Some(3_600_000);
        let mut remote = store("B01");
        remote.position_ms = Some(3_582_000);
        remote.position_changed_at_unix_ms = Some(30);
        remote.runtime_ms = Some(3_600_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, None, "{plan:?}");
        assert_eq!(plan.push.unwrap().entry.position_ms, Some(3_575_000));
    }

    /// Moving a position between cuts keeps the place in the recording and
    /// never leaves the copy; the start stays the start.
    #[test]
    fn a_position_moves_between_cuts() {
        let trimmed = CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 3_000,
        };
        let whole = CopyTimelineCut::default();
        assert_eq!(trimmed.rebase(10_000, whole), 12_000);
        assert_eq!(whole.rebase(12_000, trimmed), 10_000);
        assert_eq!(whole.rebase(1_500, trimmed), 0);
        assert_eq!(trimmed.rebase(0, whole), 0);
        assert_eq!(CopyTimelineCut::from_stored(None, Some(3)), None);
        assert_eq!(
            CopyTimelineCut::from_stored(Some(2_000), Some(3_000)),
            Some(trimmed)
        );
        assert_eq!(
            CopyTimelineCut::to_stored(Some(trimmed)),
            (Some(2_000), Some(3_000))
        );
        assert_eq!(CopyTimelineCut::to_stored(None), (None, None));
    }

    /// A position from another recording never crosses.
    #[test]
    fn a_position_from_another_recording_never_crosses() {
        let mut remote = store("B01");
        remote.position_ms = Some(600_000);
        remote.runtime_ms = Some(20_000_000);
        let plan = plan_title("B01", &local(), Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, None);
        remote.runtime_ms = None;
        let plan = plan_title("B01", &local(), Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.position, None);
        assert!(plan.baseline.position.is_none());
    }

    /// A refused value stays Bookclerk's, is not sent again while it is
    /// unchanged, and a store change after it still merges by time.
    #[test]
    fn a_refused_value_is_held_until_it_changes() {
        let mut mine = local();
        mine.ratings = seen(Some(rated(4)), 500);
        let mut remote = store("B01");
        remote.rating_overall = Some(4);
        remote.ratings_changed_at_unix_ms = Some(100);
        let base = PersonalBaseline {
            ratings: Some(Agreed {
                value: Some(rated(4)),
            }),
            ..PersonalBaseline::default()
        };
        let plan = |mine: &LocalPersonal, remote: &PersonalStateEntry, base: &PersonalBaseline| {
            plan_title("B01", mine, Some(remote), Some(base), ALL, ALL, 1_000)
        };
        let first = plan(&mine, &remote, &base);
        let push = first.push.clone().expect("two stars go out");
        let mut held = first.baseline.clone();
        held.refuse(&first.pushed, &push.fields, first.off_shelf);
        assert_eq!(held.ratings, base.ratings, "nothing was agreed");
        // The baseline keeps the refusal through storage.
        let held: PersonalBaseline =
            serde_json::from_str(&serde_json::to_string(&held).unwrap()).unwrap();

        let again = plan(&mine, &remote, &held);
        assert!(again.push.is_none() && again.pull.is_empty());
        assert_eq!(again.baseline, held, "the refusal still stands");

        mine.ratings = seen(Some(rated(6)), 600);
        let changed = plan(&mine, &remote, &held);
        assert!(changed.push.is_some_and(|p| p.fields.ratings));
        assert!(changed.baseline.refused.is_empty());

        mine.ratings = seen(Some(rated(4)), 500);
        remote.rating_overall = Some(5);
        remote.ratings_changed_at_unix_ms = Some(900);
        let theirs = plan(&mine, &remote, &held);
        assert_eq!(theirs.pull.ratings, Some(Some(rated(10))));
        // Without a change time too: it is not what the store kept.
        remote.ratings_changed_at_unix_ms = None;
        let untimed = plan(&mine, &remote, &held);
        assert_eq!(untimed.pull.ratings, Some(Some(rated(10))));
        assert!(theirs.baseline.refused.is_empty());
    }

    /// Ratings of `halves` half stars overall.
    fn rated(halves: u32) -> Ratings {
        Ratings {
            overall: Some(halves),
            performance: None,
            story: None,
        }
    }

    /// A rating refused for want of a shelf goes out once the title is on
    /// one at the store.
    #[test]
    fn a_shelf_ends_the_refusal_of_a_rating() {
        let mut mine = local();
        mine.ratings = seen(Some(rated(8)), 500);
        let mut remote = store("w1");
        remote.reading_status = ReadingStatus::None;
        let base = PersonalBaseline {
            status: Some(Agreed { value: None }),
            refused: RefusedValues {
                ratings: Some(Agreed {
                    value: Some(rated(4)),
                }),
                off_shelf: true,
                ..RefusedValues::default()
            },
            ..PersonalBaseline::default()
        };
        let still = plan_title("w1", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        assert!(still.push.is_none());
        remote.reading_status = ReadingStatus::Reading;
        let shelved = plan_title("w1", &mine, Some(&remote), Some(&base), ALL, ALL, 1_000);
        let push = shelved.push.clone().expect("the rating goes out");
        assert!(push.fields.ratings);
        // Refused again on a shelf, it was not the shelf: no loop, even
        // while the two sides disagree about which shelf.
        let mut held = shelved.baseline.clone();
        held.refuse(&shelved.pushed, &push.fields, shelved.off_shelf);
        let again = plan_title("w1", &mine, Some(&remote), Some(&held), ALL, ALL, 1_000);
        assert!(again.push.is_none_or(|p| !p.fields.ratings));
        assert_eq!(again.baseline.refused.ratings, held.refused.ratings);
    }

    /// A store without a position for the title gets Bookclerk's when the
    /// copy runs as long as the store says, by its own runtime or else its
    /// catalog's.
    #[test]
    fn a_first_position_needs_a_matching_runtime() {
        let mut mine = local();
        mine.position = seen(Some(600_000), 500);
        let sent = |mine: &LocalPersonal, remote: Option<&PersonalStateEntry>| {
            let plan = plan_title("B01", mine, remote, None, ALL, ALL, 1_000);
            assert!(plan.pull.position.is_none());
            plan.push.map(|p| (p.fields.position, p.entry.runtime_ms))
        };
        let unplayed = store("B01");
        assert_eq!(sent(&mine, Some(&unplayed)), None, "no runtime to check");
        mine.store_runtime_ms = Some(36_000_000);
        assert_eq!(sent(&mine, Some(&unplayed)), None, "an unknown cut");
        mine.cut = Some(CopyTimelineCut::default());
        let out = Some((true, Some(36_000_000)));
        assert_eq!(sent(&mine, Some(&unplayed)), out);
        assert_eq!(sent(&mine, None), None, "the store left the title out");
        // A place both sides agreed on is gone there: started over.
        let agreed = PersonalBaseline {
            position: Some(Agreed {
                value: Some(500_000),
            }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("B01", &mine, Some(&unplayed), Some(&agreed), ALL, ALL, 1_000);
        assert!(plan.push.is_none() && plan.baseline == agreed);
        // A position the store holds but the plugin could not place.
        let mut unplaced = store("B01");
        unplaced.position_changed_at_unix_ms = Some(1);
        assert_eq!(sent(&mine, Some(&unplaced)), None);
        // The runtime the store reports counts before its catalog's.
        let mut other = store("B01");
        other.runtime_ms = Some(20_000_000);
        assert_eq!(sent(&mine, Some(&other)), None);
        // A short recording may be a minute off a catalog of whole minutes.
        mine.runtime_ms = Some(290_000);
        mine.store_runtime_ms = Some(240_000);
        assert!(sent(&mine, Some(&unplayed)).is_some());
        mine.store_runtime_ms = Some(180_000);
        assert_eq!(sent(&mine, Some(&unplayed)), None);
        // The end of a trimmed copy is the store's end, cut outro and all.
        mine.cut = Some(CopyTimelineCut {
            lead_in_ms: 2_000,
            tail_ms: 3_000,
        });
        mine.position = seen(mine.runtime_ms, 500);
        mine.store_runtime_ms = Some(300_000);
        let end = plan_title("B01", &mine, Some(&unplayed), None, ALL, ALL, 1_000);
        assert_eq!(end.push.expect("a push").entry.position_ms, Some(295_000));
        // At the start here too: nothing to tell.
        let mut idle = local();
        idle.store_runtime_ms = Some(36_000_000);
        idle.cut = mine.cut;
        assert_eq!(sent(&idle, Some(&unplayed)), None);
    }

    /// The products of one work take the store's newest value of each
    /// field; the finished flag and the shelf come from one product.
    #[test]
    fn products_of_one_work_take_the_newest_store_value() {
        let terms = StoreTerms {
            reads: ALL,
            writes: ALL,
            scale: RatingScale {
                kind: RatingScaleKind::WholeStars,
                steps: 0,
                dimensions: true,
            },
        };
        let mine = local();
        let mut old = store("A");
        old.rating_overall = Some(2);
        old.ratings_changed_at_unix_ms = Some(100);
        old.finished = FinishedState::Finished;
        old.finished_changed_at_unix_ms = Some(300);
        old.position_ms = Some(600_000);
        old.position_changed_at_unix_ms = Some(50);
        old.runtime_ms = Some(36_000_000);
        let mut new = store("B");
        new.rating_overall = Some(5);
        new.ratings_changed_at_unix_ms = Some(200);
        new.finished = FinishedState::Unfinished;
        let sides = [&old, &new].map(|remote| TitleSides {
            product_id: &remote.product_id,
            local: &mine,
            remote: Some(remote),
            baseline: None,
            terms: &terms,
        });
        let plans = plan_work_titles(&sides, 1_000);
        let first = &plans[0];
        assert_eq!(first.pull.ratings, Some(Some(rated(10))));
        assert_eq!(first.pull.changed_at.ratings, 200);
        assert_eq!(first.pull.finished, Some(true));
        assert_eq!(first.pull.status, Some(Some(ReadingShelf::Read)));
        assert_eq!(first.pull.position, Some(600_000), "positions stay apart");
        assert!(plans[1].pull.is_empty(), "the work is written once");
        let to_old = first.push.as_ref().expect("the older rating is replaced");
        assert_eq!(to_old.entry.rating_overall, Some(5));
        assert!(to_old.fields.ratings && !to_old.fields.finished);
        let to_new = plans[1].push.as_ref().expect("the finish is sent");
        assert!(to_new.fields.finished && !to_new.fields.ratings);
        assert_eq!(
            first.baseline.ratings,
            Some(Agreed {
                value: Some(Ratings {
                    overall: Some(2),
                    performance: None,
                    story: None,
                }),
            }),
            "until the store takes the push, its own value is the agreed one"
        );
    }

    /// Listening and finishing in the store's own app move the work through
    /// the shelves, but only when they happened since the last sync.
    #[test]
    fn listening_in_the_stores_app_moves_the_shelf() {
        /// One day, in milliseconds.
        const DAY: u64 = 24 * 60 * 60 * 1000;
        /// When the sync runs, in epoch milliseconds.
        const NOW: u64 = 1_790_000_000_000;
        let mut terms = StoreTerms {
            reads: PersonalFields {
                reading_status: false,
                reading_dates: false,
                ..ALL
            },
            writes: PersonalFields {
                reading_status: false,
                reading_dates: false,
                ..ALL
            },
            scale: RatingScale {
                kind: RatingScaleKind::WholeStars,
                steps: 0,
                dimensions: true,
            },
        };
        let day = |ms: u64| {
            Some(local_day(
                chrono::DateTime::from_timestamp_millis(i64::try_from(ms).unwrap()).unwrap(),
            ))
        };
        let mut mine = local();
        mine.position = seen(None, 0);
        let moved_at = |at: u64| {
            let mut remote = store("A");
            remote.position_ms = Some(600_000);
            remote.position_changed_at_unix_ms = Some(at);
            remote.runtime_ms = Some(36_000_000);
            remote.finished = FinishedState::Unfinished;
            remote
        };
        let synced = PersonalBaseline {
            finished: Some(Agreed { value: None }),
            ..PersonalBaseline::default()
        };
        let pull = |mine: &LocalPersonal,
                    remote: &PersonalStateEntry,
                    base: Option<&PersonalBaseline>,
                    terms: &StoreTerms| {
            plan_work_titles(
                &[TitleSides {
                    product_id: "A",
                    local: mine,
                    remote: Some(remote),
                    baseline: base,
                    terms,
                }],
                NOW,
            )
            .remove(0)
            .pull
        };

        // Started there since the last sync.
        let started = pull(&mine, &moved_at(NOW - DAY), Some(&synced), &terms);
        assert_eq!(started.position, Some(600_000));
        assert_eq!(started.status, Some(Some(ReadingShelf::Reading)));
        assert_eq!(started.changed_at.status, NOW - DAY);
        assert_eq!(started.changed_at.dates, NOW - DAY);
        let dates = started.dates.expect("dated").expect("a day");
        assert_eq!(dates.started_on, day(NOW - DAY));
        assert_eq!(dates.finished_on, None);

        // The first sync, and an old place held back until now, move none.
        assert_eq!(pull(&mine, &moved_at(NOW - DAY), None, &terms).status, None);
        let held_back = pull(&mine, &moved_at(NOW - 60 * DAY), Some(&synced), &terms);
        assert_eq!((held_back.position, held_back.status), (Some(600_000), None));

        // A shelf that says more stays; a typed day is kept.
        for (shelf, moves) in [
            (ReadingShelf::WantToRead, true),
            (ReadingShelf::DidNotFinish, true),
            (ReadingShelf::Reading, false),
            (ReadingShelf::Read, false),
        ] {
            let mut shelved = mine.clone();
            shelved.status = seen(Some(shelf), 5);
            shelved.dates = seen(
                Some(ReadingDates {
                    started_on: Some("2026-01-02".into()),
                    finished_on: None,
                }),
                5,
            );
            let got = pull(&shelved, &moved_at(NOW - DAY), Some(&synced), &terms);
            assert_eq!(got.status.is_some(), moves, "{shelf:?}");
            assert_eq!(got.dates, None, "{shelf:?}");
        }

        // A shelf the patron picked after that listening stays.
        let mut picked = mine.clone();
        picked.status = seen(Some(ReadingShelf::DidNotFinish), NOW - DAY + 1);
        assert_eq!(
            pull(&picked, &moved_at(NOW - DAY), Some(&synced), &terms).status,
            None
        );

        // Finished there since the last sync: read, and dated. The first
        // sync's finishes have no day.
        let mut done = moved_at(NOW - DAY);
        done.finished = FinishedState::Finished;
        done.finished_changed_at_unix_ms = Some(NOW - DAY);
        let finished = pull(&mine, &done, Some(&synced), &terms);
        assert_eq!(finished.status, Some(Some(ReadingShelf::Read)));
        assert_eq!(
            finished.dates.expect("dated").expect("a day").finished_on,
            day(NOW - DAY)
        );
        let first = pull(&mine, &done, None, &terms);
        assert_eq!(first.status, Some(Some(ReadingShelf::Read)));
        assert_eq!(first.dates, None);
        // A store that says nothing of a title until it is finished: a
        // recent mark is dated, an old one held back until now is not.
        let silent = PersonalBaseline::default();
        let marked = pull(&mine, &done, Some(&silent), &terms);
        assert_eq!(
            marked.dates.expect("dated").expect("a day").finished_on,
            day(NOW - DAY)
        );
        done.finished_changed_at_unix_ms = Some(NOW - 60 * DAY);
        assert_eq!(pull(&mine, &done, Some(&silent), &terms).dates, None);

        // Another product of the work, synced before, says nothing about a
        // finish from one that never was.
        let mut other = store("B");
        other.finished = FinishedState::Finished;
        other.finished_changed_at_unix_ms = done.finished_changed_at_unix_ms;
        let idle = moved_at(NOW - DAY);
        let both = |theirs: Option<&PersonalBaseline>| {
            let sides = [(&idle, Some(&synced)), (&other, theirs)].map(|(remote, baseline)| {
                TitleSides {
                    product_id: &remote.product_id,
                    local: &mine,
                    remote: Some(remote),
                    baseline,
                    terms: &terms,
                }
            });
            plan_work_titles(&sides, NOW).remove(0).pull
        };
        let first = both(None);
        assert_eq!((first.finished, first.dates), (Some(true), None));
        let since = both(Some(&synced));
        assert_eq!(
            since.dates.expect("dated").expect("a day").finished_on,
            day(NOW - 60 * DAY)
        );

        // A store that keeps shelves says so itself, and gets no days made
        // up for it.
        terms.reads.reading_status = true;
        let own = pull(&mine, &moved_at(NOW - DAY), Some(&synced), &terms);
        assert_eq!(own.status, None);
        let own = pull(&mine, &done, Some(&synced), &terms);
        assert_eq!((own.finished, own.dates), (Some(true), None));
    }

    /// A product that already holds Bookclerk's value wins with it over
    /// another product's older one, which is sent it; a newer one still
    /// wins.
    #[test]
    fn an_agreeing_product_beats_an_older_value() {
        let terms = StoreTerms {
            reads: ALL,
            writes: ALL,
            scale: RatingScale {
                kind: RatingScaleKind::WholeStars,
                steps: 0,
                dimensions: true,
            },
        };
        let mut mine = local();
        mine.ratings = seen(Some(rated(9)), 50);
        mine.finished = seen(Some(true), 50);
        mine.status = seen(Some(ReadingShelf::Read), 50);
        let mut agrees = store("A");
        agrees.rating_overall = Some(5);
        agrees.ratings_changed_at_unix_ms = Some(300);
        agrees.finished = FinishedState::Finished;
        agrees.finished_changed_at_unix_ms = Some(300);
        let mut other = store("B");
        other.rating_overall = Some(2);
        other.ratings_changed_at_unix_ms = Some(100);
        other.finished = FinishedState::Unfinished;
        other.finished_changed_at_unix_ms = Some(100);
        let plans = |other: &PersonalStateEntry| {
            plan_work_titles(
                &[&agrees, other].map(|remote| TitleSides {
                    product_id: &remote.product_id,
                    local: &mine,
                    remote: Some(remote),
                    baseline: None,
                    terms: &terms,
                }),
                1_000,
            )
        };
        let older = plans(&other);
        assert!(older.iter().all(|p| p.pull.is_empty()), "{older:?}");
        assert!(older[0]
            .push
            .as_ref()
            .is_none_or(|p| !p.fields.ratings && !p.fields.finished));
        let push = older[1].push.as_ref().expect("the older product is sent it");
        assert!(push.fields.ratings && push.fields.finished);
        assert_eq!(push.entry.rating_overall, Some(5));
        assert_eq!(push.entry.ratings_changed_at_unix_ms, Some(300));
        assert_eq!(push.entry.finished, FinishedState::Finished);

        other.ratings_changed_at_unix_ms = Some(400);
        let newer = plans(&other);
        assert_eq!(newer[0].pull.ratings, Some(Some(rated(4))));
        let push = newer[0].push.as_ref().expect("the newer rating goes out");
        assert_eq!(push.entry.rating_overall, Some(2));
    }

    /// Bookclerk changes push only declared fields.
    #[test]
    fn bookclerk_changes_push_only_declared_fields() {
        let mut mine = local();
        mine.position = seen(Some(900_000), 2_000);
        mine.finished = seen(Some(true), 2_000);
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(10),
                performance: Some(8),
                story: None,
            }),
            2_000,
        );
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(600_000),
            }),
            finished: Some(Agreed { value: None }),
            ratings: Some(Agreed { value: None }),
            ..PersonalBaseline::default()
        };
        let mut remote = store("B01");
        remote.position_ms = Some(600_000);
        remote.runtime_ms = Some(36_000_000);
        remote.finished = FinishedState::Unfinished;
        let writes = PersonalFields {
            position: true,
            finished: true,
            ..PersonalFields::default()
        };
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, writes, 3_000);
        assert!(plan.pull.is_empty());
        let push = plan.push.expect("a push");
        assert!(push.fields.position && push.fields.finished);
        assert!(!push.fields.ratings && !push.fields.review);
        assert_eq!(push.entry.position_ms, Some(900_000));
        assert_eq!(push.entry.finished, FinishedState::Finished);
        assert_eq!(
            plan.pushed.position,
            Some(Agreed {
                value: Some(900_000)
            })
        );
        assert_eq!(
            plan.baseline.position, base.position,
            "the baseline waits for the store to apply the push"
        );
    }

    /// A restart in the store moves the patron to the start.
    #[test]
    fn a_restart_in_the_store_moves_the_patron_to_the_start() {
        let mut mine = local();
        mine.position = seen(Some(600_000), 1_000);
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(600_000),
            }),
            ..PersonalBaseline::default()
        };
        let mut remote = store("B01");
        remote.position_ms = Some(0);
        remote.runtime_ms = Some(36_000_000);
        remote.position_changed_at_unix_ms = Some(2_000);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        assert_eq!(plan.pull.position, Some(0));
        assert_eq!(plan.baseline.position, Some(Agreed { value: None }));

        remote.position_changed_at_unix_ms = None;
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        assert_eq!(
            plan.pull.position, None,
            "a zero with no change time is unknown"
        );
        assert!(plan.push.is_none());
    }

    /// A restart read off the wire (where a zero decodes as no position)
    /// still pulls the start.
    #[test]
    fn a_restart_decoded_from_the_wire_pulls_the_start() {
        let mut sent = store("B01");
        sent.position_ms = Some(0);
        sent.runtime_ms = Some(36_000_000);
        sent.position_changed_at_unix_ms = Some(2_000);
        let mut message = capnp::message::Builder::new_default();
        let builder = message
            .init_root::<bookclerk_plugin_abi::plugin_capnp::personal_state_entry::Builder<'_>>();
        bookclerk_plugin_abi::generated::write_personal_state_entry(builder, &sent)
            .expect("encode the entry");
        let reader = message
            .get_root_as_reader::<bookclerk_plugin_abi::plugin_capnp::personal_state_entry::Reader<'_>>()
            .expect("read the entry back");
        let remote = bookclerk_plugin_abi::generated::read_personal_state_entry(reader)
            .expect("decode the entry");
        assert_eq!(remote.position_ms, None, "the wire drops a zero");

        let mut mine = local();
        mine.position = seen(Some(600_000), 1_000);
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(600_000),
            }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        assert_eq!(plan.pull.position, Some(0));
        assert_eq!(plan.baseline.position, Some(Agreed { value: None }));
    }

    /// A restart here sends a timestamped zero.
    #[test]
    fn a_restart_here_sends_a_timestamped_zero() {
        let mut here = local();
        here.position = seen(None, 700);
        let mut remote = store("B01");
        remote.position_ms = Some(600_000);
        remote.position_changed_at_unix_ms = Some(50);
        remote.runtime_ms = Some(36_000_000);
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(600_000),
            }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("B01", &here, Some(&remote), Some(&base), ALL, ALL, 1_000);
        let push = plan.push.expect("the restart is sent");
        assert!(push.fields.position);
        assert_eq!(push.entry.position_ms, Some(0));
        assert_eq!(push.entry.position_changed_at_unix_ms, Some(700));
        assert_eq!(plan.pushed.position, Some(Agreed { value: None }));

        here.position = seen(None, 0);
        let plan = plan_title("B01", &here, Some(&remote), Some(&base), ALL, ALL, 1_000);
        assert!(plan.push.is_none(), "no progress row here: nothing to send");
    }

    /// A store review is trimmed before it is compared.
    #[test]
    fn a_store_review_is_trimmed_before_it_is_compared() {
        let mut here = local();
        here.review = seen(
            Some(Review {
                title: None,
                text: "Good".into(),
            }),
            10,
        );
        let mut remote = store("B01");
        remote.review_title = Some("  ".into());
        remote.review_text = Some(" Good \n".into());
        let plan = plan_title("B01", &here, Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.review, None);
        assert!(plan.push.is_none());
        assert_eq!(
            plan.baseline.review,
            Some(Agreed {
                value: Some(Review {
                    title: None,
                    text: "Good".into(),
                }),
            })
        );
    }

    /// Settling a push keeps what the same run pulled.
    #[test]
    fn settling_a_push_keeps_what_the_same_run_pulled() {
        let mut mine = local();
        mine.position = seen(Some(100_000), 1_000);
        mine.finished = seen(Some(true), 2_000);
        let base = PersonalBaseline {
            position: Some(Agreed {
                value: Some(100_000),
            }),
            finished: Some(Agreed { value: None }),
            ..PersonalBaseline::default()
        };
        let mut remote = store("B01");
        remote.position_ms = Some(200_000);
        remote.runtime_ms = Some(36_000_000);
        remote.finished = FinishedState::Unfinished;
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        assert_eq!(plan.pull.position, Some(200_000));
        assert!(plan.push.expect("a push").fields.finished);
        let pulled = Some(Agreed {
            value: Some(200_000),
        });
        assert_eq!(plan.baseline.position, pulled);
        assert_eq!(
            plan.pushed.position, pulled,
            "the pulled position stays agreed"
        );
        assert_eq!(plan.pushed.finished, Some(Agreed { value: Some(true) }));
    }

    /// A shelf store without a finished mark learns a finished work as read,
    /// and shelving a title again resends what the store dropped with it.
    #[test]
    fn a_shelf_store_gets_finished_works_as_read_and_its_dropped_fields_back() {
        let tracker = PersonalFields {
            ratings: true,
            review: true,
            reading_status: true,
            reading_dates: true,
            ..PersonalFields::default()
        };
        let mut mine = local();
        mine.finished = seen(Some(true), 1_000);
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(8),
                ..Ratings::default()
            }),
            900,
        );
        mine.dates = seen(
            Some(ReadingDates {
                started_on: None,
                finished_on: Some("2026-03-04".into()),
            }),
            900,
        );
        let mut remote = store("w1");
        remote.reading_status = ReadingStatus::None;
        remote.store_ref = Some("42".into());
        // Everything but the shelf was agreed before the store dropped it.
        let base = PersonalBaseline {
            ratings: Some(Agreed {
                value: Some(Ratings {
                    overall: Some(4),
                    ..Ratings::default()
                }),
            }),
            dates: mine.dates.value.clone().map(|d| Agreed { value: Some(d) }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("w1", &mine, Some(&remote), Some(&base), tracker.clone(), tracker, 2_000);
        let push = plan.push.expect("sent");
        assert!(push.fields.reading_status && push.fields.ratings && push.fields.reading_dates);
        assert_eq!(push.entry.reading_status, ReadingStatus::Read);
        assert_eq!(push.entry.rating_overall, Some(4));
        assert_eq!(push.entry.finished_on.as_deref(), Some("2026-03-04"));
        assert!(!push.fields.review, "no review to post");

        // A store that keeps the finished mark itself gets no derived shelf.
        let plan = plan_title("w1", &mine, Some(&remote), Some(&base), ALL, ALL, 2_000);
        assert_eq!(plan.push.expect("sent").entry.reading_status, ReadingStatus::Unknown);
    }

    /// A pulled shelf moves the finished flag with it: read finishes the
    /// work, and taking a finished work off read unfinishes it.
    #[test]
    fn a_pulled_shelf_moves_the_finished_flag() {
        let tracker = PersonalFields {
            reading_status: true,
            ..PersonalFields::default()
        };
        // The store shelves an unfinished work as read.
        let mine = local();
        let mut remote = store("w1");
        remote.reading_status = ReadingStatus::Read;
        remote.reading_status_changed_at_unix_ms = Some(1_500);
        let plan = plan_title("w1", &mine, Some(&remote), None, tracker.clone(), tracker.clone(), 2_000);
        assert_eq!(plan.pull.status, Some(Some(ReadingShelf::Read)));
        assert_eq!(plan.pull.finished, Some(true));
        assert_eq!(plan.pull.changed_at.finished, 1_500);

        // The store moves a finished work back to reading.
        let mut done = local();
        done.finished = seen(Some(true), 1_000);
        done.status = seen(Some(ReadingShelf::Read), 1_000);
        remote.reading_status = ReadingStatus::Reading;
        let base = PersonalBaseline {
            status: Some(Agreed {
                value: Some(ReadingShelf::Read),
            }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("w1", &done, Some(&remote), Some(&base), tracker.clone(), tracker.clone(), 2_000);
        assert_eq!(plan.pull.status, Some(Some(ReadingShelf::Reading)));
        assert_eq!(plan.pull.finished, Some(false));

        // The store unshelves a finished work it only knew as read.
        let mut finished_only = local();
        finished_only.finished = seen(Some(true), 1_000);
        remote.reading_status = ReadingStatus::None;
        let plan = plan_title("w1", &finished_only, Some(&remote), Some(&base), tracker.clone(), tracker, 2_000);
        assert_eq!(plan.pull.status, Some(None));
        assert_eq!(plan.pull.finished, Some(false));
    }

    /// A pulled finished mark moves the shelf when the store keeps none:
    /// finished goes on read, unfinished comes off read.
    #[test]
    fn a_pulled_finish_moves_the_shelf() {
        let marks = PersonalFields {
            finished: true,
            ..PersonalFields::default()
        };
        let mut reading = local();
        reading.status = seen(Some(ReadingShelf::Reading), 1_000);
        let mut remote = store("p1");
        remote.finished = FinishedState::Finished;
        remote.finished_changed_at_unix_ms = Some(1_500);
        let plan = plan_title("p1", &reading, Some(&remote), None, marks.clone(), marks.clone(), 2_000);
        assert_eq!(plan.pull.finished, Some(true));
        assert_eq!(plan.pull.status, Some(Some(ReadingShelf::Read)));
        assert_eq!(plan.pull.changed_at.status, 1_500);

        let mut read = local();
        read.finished = seen(Some(true), 1_000);
        read.status = seen(Some(ReadingShelf::Read), 1_000);
        remote.finished = FinishedState::Unfinished;
        let base = PersonalBaseline {
            finished: Some(Agreed { value: Some(true) }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("p1", &read, Some(&remote), Some(&base), marks.clone(), marks, 2_000);
        assert_eq!(plan.pull.finished, Some(false));
        assert_eq!(plan.pull.status, Some(None));
    }

    /// A store that keeps no headline does not erase the one sent with the
    /// review it answers back.
    #[test]
    fn a_store_without_headlines_keeps_the_patrons_headline() {
        let mut here = local();
        here.post_review = true;
        here.review = seen(
            Some(Review {
                title: Some("Loved it".into()),
                text: "Great narration.".into(),
            }),
            2_000,
        );
        let mut remote = store("p1");
        remote.review_text = Some("Great narration.".into());
        remote.review_changed_at_unix_ms = Some(3_000);
        let base = PersonalBaseline {
            review: Some(Agreed {
                value: Some(Review {
                    title: Some("Loved it".into()),
                    text: "Great narration.".into(),
                }),
            }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("p1", &here, Some(&remote), Some(&base), ALL, ALL, 4_000);
        assert_eq!(plan.pull.review, None, "nothing changed");
        assert!(plan.push.is_none());
        // A store that holds the headline as the first paragraph answers the
        // same review.
        remote.review_text = Some("Loved it\n\nGreat narration.".into());
        let plan = plan_title("p1", &here, Some(&remote), Some(&base), ALL, ALL, 4_000);
        assert_eq!(plan.pull.review, None, "the joined form is the agreed review");
        assert!(plan.push.is_none());
        // Text that only starts like the headline is an edit.
        remote.review_text = Some("Loved it\n\nGreat narration. Ending dragged.".into());
        let plan = plan_title("p1", &here, Some(&remote), Some(&base), ALL, ALL, 4_000);
        assert_eq!(
            plan.pull.review,
            Some(Some(Review {
                title: None,
                text: "Loved it\n\nGreat narration. Ending dragged.".into(),
            }))
        );
        // A different text from the store still wins, without a headline.
        remote.review_text = Some("Changed my mind.".into());
        let plan = plan_title("p1", &here, Some(&remote), Some(&base), ALL, ALL, 4_000);
        assert_eq!(
            plan.pull.review,
            Some(Some(Review {
                title: None,
                text: "Changed my mind.".into(),
            }))
        );
        // A review agreed without a headline stays without one, even when its
        // text looks like a headline above a blank line.
        let untitled = Review {
            title: None,
            text: "Loved it\n\nGreat narration.".into(),
        };
        here.review = seen(Some(untitled.clone()), 2_000);
        remote.review_text = Some(untitled.text.clone());
        let base = PersonalBaseline {
            review: Some(Agreed {
                value: Some(untitled.clone()),
            }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("p1", &here, Some(&remote), Some(&base), ALL, ALL, 4_000);
        assert_eq!(plan.pull.review, None, "nothing changed");
        assert!(plan.push.is_none());
        assert_eq!(
            plan.baseline.review,
            Some(Agreed {
                value: Some(untitled)
            }),
            "the agreed review keeps no headline"
        );
    }

    /// A review posts only when ticked and is never cleared by the store.
    #[test]
    fn a_review_posts_only_when_ticked_and_is_never_cleared_by_the_store() {
        let mut mine = local();
        mine.review = seen(
            Some(Review {
                title: None,
                text: "Mine.".into(),
            }),
            2_000,
        );
        let plan = plan_title("B01", &mine, Some(&store("B01")), None, ALL, ALL, 3_000);
        assert!(plan.push.is_none(), "not ticked");
        assert!(plan.pull.review.is_none(), "the store had none");
        mine.post_review = true;
        let plan = plan_title("B01", &mine, Some(&store("B01")), None, ALL, ALL, 3_000);
        let push = plan.push.expect("ticked");
        assert!(push.fields.review);
        assert_eq!(push.entry.review_text.as_deref(), Some("Mine."));
    }

    /// Store times from the future lose to a later bookclerk change.
    #[test]
    fn store_times_from_the_future_lose_to_a_later_bookclerk_change() {
        let mut mine = local();
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(4),
                ..Ratings::default()
            }),
            900,
        );
        let mut remote = store("B01");
        remote.rating_overall = Some(5);
        remote.ratings_changed_at_unix_ms = Some(u64::MAX);
        let base = PersonalBaseline {
            ratings: Some(Agreed {
                value: Some(Ratings {
                    overall: Some(3),
                    ..Ratings::default()
                }),
            }),
            ..PersonalBaseline::default()
        };
        // The store time clamps to now (800), before Bookclerk's change.
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 800);
        assert!(plan.pull.ratings.is_none());
        assert!(plan.push.is_some_and(|p| p.fields.ratings));
    }

    /// Fields the store does not read are left alone.
    #[test]
    fn fields_the_store_does_not_read_are_left_alone() {
        let mut remote = store("B01");
        remote.finished = FinishedState::Finished;
        let plan = plan_title(
            "B01",
            &local(),
            Some(&remote),
            None,
            PersonalFields::default(),
            PersonalFields::default(),
            1_000,
        );
        assert!(plan.pull.is_empty());
        assert!(plan.push.is_none());
    }
    /// Rating steps convert both ways on every kind of scale.
    #[test]
    fn rating_steps_convert_on_every_scale() {
        let scale = |kind, steps| {
            Scale::of(&RatingScale {
                kind,
                steps,
                dimensions: false,
            })
        };
        let whole = Scale::of(&RatingScale::default());
        let half = scale(RatingScaleKind::HalfStars, 0);
        let points = scale(RatingScaleKind::Points, 100);
        let thumbs3 = scale(RatingScaleKind::Thumbs, 3);
        let thumbs2 = scale(RatingScaleKind::Thumbs, 0);
        // 3.5 stars rounds half up on whole stars.
        assert_eq!(whole.to_store(7), Some(4));
        assert_eq!(whole.to_store(1), Some(1));
        assert_eq!(whole.to_local(4), Some(8));
        assert_eq!(whole.to_local(6), None, "past the top");
        assert_eq!(whole.to_local(0), None, "unrated");
        assert_eq!(half.to_store(7), Some(7));
        assert_eq!(half.to_local(9), Some(9));
        assert_eq!(points.to_store(7), Some(70));
        assert_eq!(points.to_local(64), Some(6));
        assert_eq!(points.to_local(1), Some(1), "never below half a star");
        assert_eq!(scale(RatingScaleKind::Points, 1).to_store(10), Some(2));
        assert_eq!(scale(RatingScaleKind::Points, 500).to_local(100), Some(10));
        for (halves, three, two) in [
            (10, Some(3), Some(2)),
            (8, Some(3), Some(2)),
            (7, Some(2), None),
            (5, Some(2), None),
            (4, Some(1), Some(1)),
            (1, Some(1), Some(1)),
        ] {
            assert_eq!(thumbs3.to_store(halves), three, "{halves} on three thumbs");
            assert_eq!(thumbs2.to_store(halves), two, "{halves} on two thumbs");
        }
        assert_eq!(thumbs3.to_local(3), Some(8));
        assert_eq!(thumbs3.to_local(2), Some(6));
        assert_eq!(thumbs3.to_local(1), Some(4));
        assert_eq!(thumbs2.to_local(2), Some(8));
        assert_eq!(thumbs2.to_local(1), Some(4));
        assert_eq!(Ratings::halves(Some(3.4)), Some(7));
        assert_eq!(Ratings::halves(Some(0.2)), None);
        assert_eq!(Ratings::halves(Some(f64::NAN)), None);
        assert_eq!(Ratings::halves(Some(9.0)), Some(10));
        assert!((Ratings::stars(7) - 3.5).abs() < f64::EPSILON);
    }

    /// The store's echo of a rounded rating changes nothing here.
    #[test]
    fn a_rounded_echo_never_overwrites_the_patrons_rating() {
        let mut mine = local();
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(7),
                ..Ratings::default()
            }),
            2_000,
        );
        // First sync: the store has nothing, so 3.5 stars goes out as 4.
        let mut remote = store("B01");
        remote.ratings_changed_at_unix_ms = Some(10);
        let base = PersonalBaseline {
            ratings: Some(Agreed { value: None }),
            ..PersonalBaseline::default()
        };
        let plan = plan_title("B01", &mine, Some(&remote), Some(&base), ALL, ALL, 3_000);
        let push = plan.push.expect("the rating is sent");
        assert_eq!(push.entry.rating_overall, Some(4));
        let settled = plan.pushed;
        // The store now reports 4; Bookclerk keeps 3.5.
        remote.rating_overall = Some(4);
        remote.ratings_changed_at_unix_ms = Some(2_500);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&settled), ALL, ALL, 3_000);
        assert!(plan.pull.ratings.is_none());
        assert!(plan.push.is_none());
        // A change inside the same whole star is not sent either.
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(8),
                ..Ratings::default()
            }),
            2_800,
        );
        let plan = plan_title("B01", &mine, Some(&remote), Some(&settled), ALL, ALL, 3_000);
        assert!(plan.push.is_none());
        // A store change to another step does replace it.
        remote.rating_overall = Some(2);
        remote.ratings_changed_at_unix_ms = Some(2_900);
        let plan = plan_title("B01", &mine, Some(&remote), Some(&settled), ALL, ALL, 3_000);
        assert_eq!(
            plan.pull.ratings,
            Some(Some(Ratings {
                overall: Some(4),
                ..Ratings::default()
            }))
        );
    }

    /// A thumbs store sends one value and keeps the other ratings here.
    #[test]
    fn a_thumbs_store_sends_one_value_and_keeps_the_others_here() {
        let terms = StoreTerms {
            reads: ALL,
            writes: ALL,
            scale: RatingScale {
                kind: RatingScaleKind::Thumbs,
                steps: 3,
                dimensions: false,
            },
        };
        let mut mine = local();
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(9),
                performance: Some(6),
                story: Some(10),
            }),
            2_000,
        );
        let plan = plan_title_on("B01", &mine, None, None, &terms, 3_000);
        let push = plan.push.expect("sent");
        assert_eq!(push.entry.rating_steps, Some(3));
        assert_eq!(push.entry.rating_overall, None);
        assert_eq!(push.entry.rating_performance, None);
        // The store turns it down: overall reads as two stars, the
        // narration and story ratings stay.
        let mut remote = store("B01");
        remote.rating_steps = Some(1);
        remote.ratings_changed_at_unix_ms = Some(2_500);
        let plan = plan_title_on("B01", &mine, Some(&remote), Some(&plan.pushed), &terms, 3_000);
        assert_eq!(
            plan.pull.ratings,
            Some(Some(Ratings {
                overall: Some(4),
                performance: Some(6),
                story: Some(10),
            }))
        );
        // A step past the top is unrated.
        remote.rating_steps = Some(9);
        let plan = plan_title_on("B01", &local(), Some(&remote), None, &terms, 3_000);
        assert_eq!(plan.pull.ratings, None);
    }

    /// A whole-star store that keeps one overall rating sends only that, in
    /// `ratingSteps`, and a pull keeps Bookclerk's performance and story ratings.
    #[test]
    fn an_overall_only_whole_star_store_keeps_performance_and_story_here() {
        let terms = StoreTerms {
            reads: ALL,
            writes: ALL,
            scale: RatingScale::default(),
        };
        let mut mine = local();
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(7),
                performance: Some(6),
                story: Some(10),
            }),
            2_000,
        );
        let plan = plan_title_on("B01", &mine, None, None, &terms, 3_000);
        let push = plan.push.expect("sent");
        assert_eq!(push.entry.rating_steps, Some(4), "3.5 stars rounds up");
        assert_eq!(push.entry.rating_overall, None);
        assert_eq!(push.entry.rating_performance, None);
        assert_eq!(push.entry.rating_story, None);
        // The store answers performance and story anyway: they are not
        // read, and Bookclerk's stay.
        let mut remote = store("B01");
        remote.rating_steps = Some(2);
        remote.rating_overall = Some(5);
        remote.rating_performance = Some(1);
        remote.rating_story = Some(1);
        remote.ratings_changed_at_unix_ms = Some(2_500);
        let plan = plan_title_on("B01", &mine, Some(&remote), Some(&plan.pushed), &terms, 3_000);
        assert_eq!(
            plan.pull.ratings,
            Some(Some(Ratings {
                overall: Some(4),
                performance: Some(6),
                story: Some(10),
            }))
        );
    }

    /// A point rating pulled into half stars is not sent back rounded on
    /// the next sync, while the patron leaves it alone.
    #[test]
    fn a_pulled_point_rating_is_not_rewritten_by_the_next_sync() {
        let terms = StoreTerms {
            reads: ALL,
            writes: ALL,
            scale: RatingScale {
                kind: RatingScaleKind::Points,
                steps: 100,
                dimensions: false,
            },
        };
        let mut remote = store("B01");
        remote.rating_steps = Some(74);
        remote.ratings_changed_at_unix_ms = Some(1_000);
        let plan = plan_title_on("B01", &local(), Some(&remote), None, &terms, 2_000);
        let pulled = plan.pull.ratings.clone().flatten().expect("pulled");
        assert_eq!(pulled.overall, Some(7), "74 points is three and a half stars");
        assert!(plan.push.is_none());
        // The next sync: Bookclerk holds 3.5 stars, the store still 74.
        let mut mine = local();
        mine.ratings = seen(Some(pulled), 2_000);
        let again = plan_title_on("B01", &mine, Some(&remote), Some(&plan.baseline), &terms, 3_000);
        assert!(again.push.is_none(), "no rounded 70 goes back");
        assert!(again.pull.ratings.is_none());
        // A real change is still sent.
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(8),
                ..Ratings::default()
            }),
            4_000,
        );
        let changed = plan_title_on("B01", &mine, Some(&remote), Some(&again.baseline), &terms, 5_000);
        assert_eq!(changed.push.expect("sent").entry.rating_steps, Some(80));
    }

    /// Reading status and dates merge like the other fields.
    #[test]
    fn reading_status_and_dates_merge_like_the_other_fields() {
        let mut remote = store("B01");
        remote.reading_status = ReadingStatus::Reading;
        remote.reading_status_changed_at_unix_ms = Some(40);
        remote.started_on = Some("2026-01-02".into());
        remote.store_ref = Some("hc-1".into());
        let plan = plan_title("B01", &local(), Some(&remote), None, ALL, ALL, 1_000);
        assert_eq!(plan.pull.status, Some(Some(ReadingShelf::Reading)));
        assert_eq!(plan.pull.changed_at.status, 40);
        assert_eq!(
            plan.pull.dates,
            Some(Some(ReadingDates {
                started_on: Some("2026-01-02".into()),
                finished_on: None,
            }))
        );
        assert_eq!(plan.baseline.store_ref.as_deref(), Some("hc-1"));
        assert_eq!(plan.pushed.store_ref.as_deref(), Some("hc-1"));

        // The patron finished it here: both go out, with the store's ref.
        let mut mine = local();
        mine.status = seen(Some(ReadingShelf::Read), 2_000);
        mine.dates = seen(
            Some(ReadingDates {
                started_on: Some("2026-01-02".into()),
                finished_on: Some("2026-02-03".into()),
            }),
            2_000,
        );
        let plan2 = plan_title("B01", &mine, Some(&remote), Some(&plan.baseline), ALL, ALL, 3_000);
        let push = plan2.push.expect("sent");
        assert!(push.fields.reading_status && push.fields.reading_dates);
        assert_eq!(push.entry.reading_status, ReadingStatus::Read);
        assert_eq!(push.entry.finished_on.as_deref(), Some("2026-02-03"));
        assert_eq!(push.entry.store_ref.as_deref(), Some("hc-1"));
        assert_eq!(
            plan2.pushed.status,
            Some(Agreed {
                value: Some(ReadingShelf::Read)
            })
        );

        // Taken off every shelf here: sent as no status, dates cleared.
        mine.status = seen(None, 2_000);
        mine.dates = seen(None, 2_000);
        let plan3 = plan_title("B01", &mine, Some(&remote), Some(&plan.baseline), ALL, ALL, 3_000);
        let push = plan3.push.expect("sent");
        assert_eq!(push.entry.reading_status, ReadingStatus::None);
        assert_eq!(push.entry.started_on, None);

        // A store that says nothing about status leaves it alone, and a
        // store that does not write status gets nothing.
        remote.reading_status = ReadingStatus::Unknown;
        let reads_only = PersonalFields {
            reading_status: true,
            ..PersonalFields::default()
        };
        let plan4 = plan_title(
            "B01",
            &mine,
            Some(&remote),
            Some(&plan.baseline),
            reads_only.clone(),
            reads_only,
            3_000,
        );
        assert!(plan4.pull.status.is_none());
        let none = PersonalFields::default();
        let plan5 = plan_title("B01", &mine, Some(&remote), Some(&plan.baseline), ALL, none, 3_000);
        assert!(plan5.push.is_none());
    }

    /// Wire statuses map to shelves and back.
    #[test]
    fn wire_statuses_map_to_shelves_and_back() {
        assert_eq!(shelf_of(ReadingStatus::Unknown), None);
        for shelf in [None]
            .into_iter()
            .chain(ReadingShelf::ALL.iter().copied().map(Some))
        {
            assert_eq!(shelf_of(status_of(shelf)), Some(shelf));
        }
    }
}
