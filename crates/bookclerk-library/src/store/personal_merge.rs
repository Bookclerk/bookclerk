//! The three-way merge behind store personal-state sync
//! (`docs/adr/store-personal-state.md`): for one field of one title, the
//! value Bookclerk holds, the value the store reported, and the value both
//! sides last agreed on (the baseline) decide whether to pull, push or leave
//! it. Sans-IO, so the rules are tested apart from the database and the
//! store.

use bookclerk_plugin_abi::{
    FinishedState, PersonalFields, PersonalStateChange, PersonalStateEntry,
};
use serde::{Deserialize, Serialize};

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

/// A patron's three ratings of one title, whole stars 1 to 5 each.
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

    /// Whole stars from a stored rating (0 to 5, possibly fractional, from
    /// another library): `None` below half a star.
    #[must_use]
    pub fn stars(stored: Option<f64>) -> Option<u32> {
        let stored = stored?;
        if !stored.is_finite() || stored < 0.5 {
            return None;
        }
        let rounded = stored.round().min(f64::from(MAX_STARS));
        // In 1..=5 after the checks above, so the conversion is exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(rounded as u32)
    }

    /// A store rating as whole stars: 0 (unrated) and values past 5 are
    /// `None` (validation already refused values past 5).
    #[must_use]
    pub fn from_store(value: Option<u32>) -> Option<u32> {
        value.filter(|stars| (1..=MAX_STARS).contains(stars))
    }
}

/// The most stars a rating has.
const MAX_STARS: u32 = 5;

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
    /// Finished (`Some(true)`) or not (`None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<Agreed<bool>>,
    /// The three ratings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratings: Option<Agreed<Ratings>>,
    /// The review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Agreed<Review>>,
}

/// Bookclerk's side of one title for one patron.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPersonal {
    /// Listening position in the edition the store's product is; `None`
    /// when the patron has none (or is at the start).
    pub position: Observed<u64>,
    /// `Some(true)` when the patron finished the work, else `None`.
    pub finished: Observed<bool>,
    /// The patron's ratings of the work.
    pub ratings: Observed<Ratings>,
    /// The patron's review of the work.
    pub review: Observed<Review>,
    /// True when the patron ticked "Also post on the store" for the review.
    pub post_review: bool,
    /// The edition's runtime, milliseconds, when known.
    pub runtime_ms: Option<u64>,
}

/// The changes a merge writes to Bookclerk for one title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonalPull {
    /// A new listening position; `Some(0)` is the start, when the store
    /// restarted the book.
    pub position: Option<u64>,
    /// A new finished flag.
    pub finished: Option<bool>,
    /// New ratings (`Some(None)` clears them).
    pub ratings: Option<Option<Ratings>>,
    /// A new review (`Some(None)` removes it).
    pub review: Option<Option<Review>>,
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
}

impl PersonalPull {
    /// True when nothing is to be written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.position.is_none()
            && self.finished.is_none()
            && self.ratings.is_none()
            && self.review.is_none()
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
}

/// Merges one title's four fields.
///
/// A field the store does not declare for reading is merged as not
/// reported, and a push of a field it does not declare for writing is
/// dropped. A position syncs only between timelines that match
/// (`timelines_match`), and only when the store reported one: Bookclerk
/// never pushes a position the store has not confirmed is the same
/// recording. A review is pushed only when the patron ticked "Also post on
/// the store", and a store that reports no position or no review never
/// clears Bookclerk's.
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
    let base = baseline.cloned().unwrap_or_default();
    let mut plan = TitlePlan {
        pull: PersonalPull::default(),
        push: None,
        baseline: base.clone(),
        pushed: PersonalBaseline::default(),
    };
    // The values the push sends, laid over the post-pull baseline once the
    // merge is done, so settling a push keeps what this run pulled.
    let mut sent = PersonalBaseline::default();
    let at = |t: Option<u64>| clamp_store_time(t.unwrap_or(0), now_ms);
    let mut entry = PersonalStateEntry {
        product_id: product_id.to_owned(),
        ..PersonalStateEntry::default()
    };
    let mut fields = PersonalFields::default();

    // Position: only between matching timelines the store reported. A zero
    // with a change time is a restart (the start, like Bookclerk's `None`);
    // a zero without one is no position at all. The wire decodes a zero as
    // `None`, so an absent position counts as zero here.
    let remote_position = remote.filter(|_| reads.position).and_then(|r| {
        let position = r.position_ms.unwrap_or(0);
        let restarted = r.position_changed_at_unix_ms.is_some_and(|t| t > 0);
        if position == 0 && !restarted {
            return None;
        }
        timelines_match(r.runtime_ms, local.runtime_ms).then(|| Observed {
            value: (position > 0).then_some(position),
            changed_at_ms: at(r.position_changed_at_unix_ms),
        })
    });
    if let Some(remote_position) = remote_position.as_ref() {
        let merged = merge_field(
            &local.position,
            Some(remote_position),
            base.position.as_ref().map(|a| &a.value),
        );
        match merged {
            Merge::Agreed(v) => plan.baseline.position = Some(Agreed { value: v }),
            Merge::Pull(v) => {
                // `None` is the start: the store restarted the book.
                plan.pull.position = Some(v.unwrap_or(0));
                plan.pull.changed_at.position = remote_position.changed_at_ms;
                plan.baseline.position = Some(Agreed { value: v });
            }
            Merge::Push(Some(v)) if writes.position => {
                fields.position = true;
                entry.position_ms = Some(v);
                entry.position_changed_at_unix_ms = Some(local.position.changed_at_ms);
                entry.runtime_ms = local.runtime_ms;
                sent.position = Some(Agreed { value: Some(v) });
            }
            // The patron went back to the start (Start over, or a seek to
            // zero) after the last sync: send a zero with its change time,
            // which the store reads as a restart. With no change time there
            // is no progress row here at all, and nothing to send.
            Merge::Push(None) if writes.position && local.position.changed_at_ms > 0 => {
                fields.position = true;
                entry.position_ms = Some(0);
                entry.position_changed_at_unix_ms = Some(local.position.changed_at_ms);
                entry.runtime_ms = local.runtime_ms;
                sent.position = Some(Agreed { value: None });
            }
            Merge::Push(_) | Merge::Nothing => {}
        }
    }

    // Finished.
    let remote_finished = remote.filter(|_| reads.finished).and_then(|r| {
        let value = match r.finished {
            FinishedState::Finished => Some(true),
            FinishedState::Unfinished => None,
            FinishedState::Unknown => return None,
        };
        Some(Observed {
            value,
            changed_at_ms: at(r.finished_changed_at_unix_ms),
        })
    });
    match merge_field(
        &local.finished,
        remote_finished.as_ref(),
        base.finished.as_ref().map(|a| &a.value),
    ) {
        Merge::Agreed(v) => plan.baseline.finished = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            plan.pull.finished = Some(v.is_some());
            plan.pull.changed_at.finished = remote_finished.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.finished = Some(Agreed { value: v });
        }
        Merge::Push(v) if writes.finished => {
            fields.finished = true;
            entry.finished = if v.is_some() {
                FinishedState::Finished
            } else {
                FinishedState::Unfinished
            };
            entry.finished_changed_at_unix_ms = Some(local.finished.changed_at_ms);
            sent.finished = Some(Agreed { value: v });
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // Ratings.
    let remote_ratings = remote.filter(|_| reads.ratings).and_then(|r| {
        let reported = r.ratings_changed_at_unix_ms.is_some()
            || r.rating_overall.is_some()
            || r.rating_performance.is_some()
            || r.rating_story.is_some();
        if !reported {
            return None;
        }
        Some(Observed {
            value: Ratings {
                overall: Ratings::from_store(r.rating_overall),
                performance: Ratings::from_store(r.rating_performance),
                story: Ratings::from_store(r.rating_story),
            }
            .into_value(),
            changed_at_ms: at(r.ratings_changed_at_unix_ms),
        })
    });
    match merge_field(
        &local.ratings,
        remote_ratings.as_ref(),
        base.ratings.as_ref().map(|a| &a.value),
    ) {
        Merge::Agreed(v) => plan.baseline.ratings = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            plan.pull.ratings = Some(v.clone());
            plan.pull.changed_at.ratings = remote_ratings.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.ratings = Some(Agreed { value: v });
        }
        Merge::Push(v) if writes.ratings => {
            fields.ratings = true;
            let ratings = v.clone().unwrap_or_default();
            entry.rating_overall = Some(ratings.overall.unwrap_or(0));
            entry.rating_performance = Some(ratings.performance.unwrap_or(0));
            entry.rating_story = Some(ratings.story.unwrap_or(0));
            entry.ratings_changed_at_unix_ms = Some(local.ratings.changed_at_ms);
            sent.ratings = Some(Agreed { value: v });
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    // Review: a store with none never clears Bookclerk's. The store's text
    // is trimmed the way Bookclerk stores a review, so the same review
    // compares equal on both sides and in the baseline.
    let remote_review = remote.filter(|_| reads.review).and_then(|r| {
        let text = r
            .review_text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())?
            .to_owned();
        Some(Observed {
            value: Some(Review {
                title: r
                    .review_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned),
                text,
            }),
            changed_at_ms: at(r.review_changed_at_unix_ms),
        })
    });
    match merge_field(
        &local.review,
        remote_review.as_ref(),
        base.review.as_ref().map(|a| &a.value),
    ) {
        Merge::Agreed(v) => plan.baseline.review = Some(Agreed { value: v }),
        Merge::Pull(v) => {
            plan.pull.review = Some(v.clone());
            plan.pull.changed_at.review = remote_review.as_ref().map_or(0, |r| r.changed_at_ms);
            plan.baseline.review = Some(Agreed { value: v });
        }
        // A review is never removed from the store, and posted only when
        // the patron ticked it.
        Merge::Push(Some(v)) if writes.review && local.post_review => {
            fields.review = true;
            entry.review_title = v.title.clone();
            entry.review_text = Some(v.text.clone());
            entry.review_changed_at_unix_ms = Some(local.review.changed_at_ms);
            sent.review = Some(Agreed { value: Some(v) });
        }
        Merge::Push(_) | Merge::Nothing => {}
    }

    if fields.position || fields.finished || fields.ratings || fields.review {
        plan.push = Some(PersonalStateChange { fields, entry });
    }
    plan.pushed = PersonalBaseline {
        position: sent.position.or_else(|| plan.baseline.position.clone()),
        finished: sent.finished.or_else(|| plan.baseline.finished.clone()),
        ratings: sent.ratings.or_else(|| plan.baseline.ratings.clone()),
        review: sent.review.or_else(|| plan.baseline.review.clone()),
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
            post_review: false,
            runtime_ms: Some(36_000_000),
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
            }
        );
        assert_eq!(
            plan.pull.ratings,
            Some(Some(Ratings {
                overall: Some(4),
                performance: None,
                story: None,
            }))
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

    /// Bookclerk changes push only declared fields.
    #[test]
    fn bookclerk_changes_push_only_declared_fields() {
        let mut mine = local();
        mine.position = seen(Some(900_000), 2_000);
        mine.finished = seen(Some(true), 2_000);
        mine.ratings = seen(
            Some(Ratings {
                overall: Some(5),
                performance: Some(4),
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
            review: None,
        };
        let mut remote = store("B01");
        remote.position_ms = Some(600_000);
        remote.runtime_ms = Some(36_000_000);
        remote.finished = FinishedState::Unfinished;
        let writes = PersonalFields {
            position: true,
            finished: true,
            ratings: false,
            review: false,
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
            ratings: None,
            review: None,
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
                overall: Some(2),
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
}
