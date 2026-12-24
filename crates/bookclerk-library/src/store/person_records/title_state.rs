//! A person's title state (finished mark, reading status and days, ratings,
//! tags) and reviews as person records (`docs/adr/person-state.md`): how the
//! stored rows read as records, and the writes that put a record from
//! another library into them.
//!
//! Each field crosses with its own change time. The receiver stores that
//! time rather than the time the record arrived, so its store sync
//! (`docs/adr/store-personal-state.md`) orders the field against the
//! store's changes as the library it was changed on would.

use bookclerk_node_proto::{
    is_calendar_day, ReadingStatus, ReviewState, TitleChangeTimes, TitleState,
    MAX_REVIEW_TEXT_BYTES, MAX_REVIEW_TITLE_BYTES,
};
use bookclerk_plugin_abi::TypedDbStatement;
use sea_orm::EntityTrait;

use super::{stars, tag_list, tenths, truncate_text, wire_text};
use crate::entities::{user_reviews, user_title_state};
use crate::error::{LibraryError, Result};
use crate::models::ReadingShelf;
use crate::store::personal_merge::Review;
use crate::store::store_personal::{review_statements, store_time};
use crate::store::user_title_state::{
    title_state_edit_statements_at, FieldEdit, FieldTimes, UserStateEdit,
};
use crate::store::LibraryStore;

/// A stored change time as unix milliseconds; `None` when there is none or
/// it is not a time after 1970.
fn change_ms(stored: Option<&str>) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(stored?)
        .ok()
        .and_then(|at| u64::try_from(at.timestamp_millis()).ok())
}

/// A stored day as a record carries it; `None` when it is not a real day.
fn wire_day(stored: Option<String>) -> Option<String> {
    stored.filter(|day| is_calendar_day(day))
}

/// A shelf as a record names it.
fn wire_status(shelf: ReadingShelf) -> ReadingStatus {
    match shelf {
        ReadingShelf::WantToRead => ReadingStatus::WantToRead,
        ReadingShelf::Reading => ReadingStatus::Reading,
        ReadingShelf::Read => ReadingStatus::Read,
        ReadingShelf::DidNotFinish => ReadingStatus::DidNotFinish,
    }
}

/// A record's reading status as the shelf stored here.
fn shelf(status: ReadingStatus) -> ReadingShelf {
    match status {
        ReadingStatus::WantToRead => ReadingShelf::WantToRead,
        ReadingStatus::Reading => ReadingShelf::Reading,
        ReadingStatus::Read => ReadingShelf::Read,
        ReadingStatus::DidNotFinish => ReadingShelf::DidNotFinish,
    }
}

/// A stored title-state row as a record's state.
fn wire_title_state(row: user_title_state::Model) -> TitleState {
    TitleState {
        finished: row.is_finished != 0,
        rating_overall: tenths(row.rating_overall),
        rating_performance: tenths(row.rating_performance),
        rating_story: tenths(row.rating_story),
        tags: tag_list(row.tags.as_deref()),
        reading_status: row
            .reading_status
            .as_deref()
            .and_then(ReadingShelf::parse)
            .map(wire_status),
        started_on: wire_day(row.started_on),
        finished_on: wire_day(row.finished_on),
        changed_at_ms: TitleChangeTimes {
            finished: change_ms(row.finished_changed_at.as_deref()),
            ratings: change_ms(row.ratings_changed_at.as_deref()),
            reading_status: change_ms(row.reading_status_changed_at.as_deref()),
            reading_dates: change_ms(row.reading_dates_changed_at.as_deref()),
        },
    }
}

/// A title state with nothing set: what a removal leaves, and what a work
/// without a row has.
fn blank() -> TitleState {
    TitleState {
        finished: false,
        rating_overall: None,
        rating_performance: None,
        rating_story: None,
        tags: Vec::new(),
        reading_status: None,
        started_on: None,
        finished_on: None,
        changed_at_ms: TitleChangeTimes::default(),
    }
}

/// True when two title states hold the same values. When a field changed
/// is not compared: saving a value again changes nothing for a reader.
pub(super) fn same_title_state(a: &TitleState, b: &TitleState) -> bool {
    let values = |state: &TitleState| {
        let mut state = state.clone();
        state.tags.sort();
        state.changed_at_ms = TitleChangeTimes::default();
        state
    };
    values(a) == values(b)
}

/// True when two reviews say the same and carry the same choice about
/// posting, whenever they changed. No choice is not a "no": a receiver
/// keeps its own for the first and turns it off for the second.
pub(super) fn same_review(a: &ReviewState, b: &ReviewState) -> bool {
    a.title == b.title && a.text == b.text && a.post_to_store == b.post_to_store
}

/// A stored review's text in the form records carry: control characters
/// other than line breaks and tabs become spaces, then it is cut to the
/// record's limit and trimmed.
fn wire_review_text(text: &str) -> String {
    let plain: String = text
        .chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => c,
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    truncate_text(plain.trim(), MAX_REVIEW_TEXT_BYTES)
}

impl LibraryStore {
    /// The person's stored title state for a work, blank when they have
    /// none.
    async fn title_state_here(&self, user_id: i64, work_id: &str) -> Result<TitleState> {
        Ok(
            user_title_state::Entity::find_by_id((user_id, work_id.to_owned()))
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .map_or_else(blank, wire_title_state),
        )
    }

    /// The person's title state for a work as a record's state; `None` when
    /// nothing is set.
    pub(super) async fn title_state_record(
        &self,
        user_id: i64,
        work_id: &str,
    ) -> Result<Option<TitleState>> {
        let state = self.title_state_here(user_id, work_id).await?;
        Ok((!same_title_state(&state, &blank())).then_some(state))
    }

    /// The person's review of a work as a record's state; `None` when they
    /// have none.
    pub(super) async fn review_record(
        &self,
        user_id: i64,
        work_id: &str,
    ) -> Result<Option<ReviewState>> {
        let row = user_reviews::Entity::find_by_id((user_id, work_id.to_owned()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.and_then(|row| {
            let text = wire_review_text(&row.body);
            (!text.is_empty()).then(|| ReviewState {
                title: row
                    .title
                    .map(|title| wire_text(&title, MAX_REVIEW_TITLE_BYTES))
                    .filter(|title| !title.is_empty()),
                text,
                post_to_store: row.post_to_store.map(|post| post != 0),
                changed_at_ms: change_ms(row.changed_at.as_deref()),
            })
        }))
    }

    /// The writes that put a title-state record from another library into
    /// `user_title_state`, without change markers. `None` clears the state.
    ///
    /// Every field takes the record's value, with the record's change time
    /// for it, or `written` when the record knows none. A field the record
    /// has no change time for and that already reads the same here is left
    /// alone, so a field nobody ever set stays undated.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The local user.
    /// * `work_id` - The local work.
    /// * `state` - The record's state.
    /// * `written` - When the record was written (RFC 3339).
    /// * `now` - The write time (RFC 3339).
    ///
    /// # Returns
    ///
    /// The writes, and the index of the Library browse bump among them.
    pub(super) async fn imported_title_state(
        &self,
        user_id: i64,
        work_id: &str,
        state: Option<&TitleState>,
        written: &str,
        now: &str,
    ) -> Result<(Vec<TypedDbStatement>, Option<usize>)> {
        let cleared = blank();
        let state = state.unwrap_or(&cleared);
        let here = self.title_state_here(user_id, work_id).await?;
        let times = state.changed_at_ms;
        let mut edit = UserStateEdit {
            tags: if state.tags.is_empty() {
                FieldEdit::Clear
            } else {
                FieldEdit::Set(state.tags.join(" "))
            },
            ..UserStateEdit::default()
        };
        if times.finished.is_some() || here.finished != state.finished {
            edit.is_finished = Some(state.finished);
        }
        let ratings = |s: &TitleState| (s.rating_overall, s.rating_performance, s.rating_story);
        if times.ratings.is_some() || ratings(&here) != ratings(state) {
            edit.rating_overall = stars(state.rating_overall);
            edit.rating_performance = stars(state.rating_performance);
            edit.rating_story = stars(state.rating_story);
        }
        if times.reading_status.is_some() || here.reading_status != state.reading_status {
            edit.reading_status = set_or_clear(state.reading_status.map(shelf));
        }
        let days = |s: &TitleState| (s.started_on.clone(), s.finished_on.clone());
        if times.reading_dates.is_some() || days(&here) != days(state) {
            edit.started_on = set_or_clear(state.started_on.clone());
            edit.finished_on = set_or_clear(state.finished_on.clone());
        }
        let at = |ms: Option<u64>| store_time(ms.unwrap_or(0), written);
        Ok(title_state_edit_statements_at(
            user_id,
            work_id,
            &edit,
            now,
            Some(FieldTimes {
                finished: &at(times.finished),
                ratings: &at(times.ratings),
                status: &at(times.reading_status),
                dates: &at(times.reading_dates),
            }),
        ))
    }
}

/// The edit that makes a stored field `value`.
fn set_or_clear<T>(value: Option<T>) -> FieldEdit<T> {
    match value {
        Some(value) => FieldEdit::Set(value),
        None => FieldEdit::Clear,
    }
}

/// The writes that put a review record from another library into
/// `user_reviews`, without change markers; `None` removes the review. The
/// person's choice about posting it to a store crosses with it; a record
/// without one leaves the choice stored here alone.
///
/// # Arguments
///
/// * `user_id` - The local user.
/// * `work_id` - The local work.
/// * `state` - The record's state.
/// * `written` - When the record was written (RFC 3339), for a review whose
///   change time is not known.
/// * `now` - The write time (RFC 3339).
pub(super) fn imported_review(
    user_id: i64,
    work_id: &str,
    state: Option<&ReviewState>,
    written: &str,
    now: &str,
) -> Vec<TypedDbStatement> {
    let review = state.map(|state| Review {
        title: state.title.clone(),
        text: state.text.clone(),
    });
    review_statements(
        user_id,
        work_id,
        review.as_ref(),
        state.and_then(|state| state.post_to_store),
        now,
        &store_time(state.and_then(|s| s.changed_at_ms).unwrap_or(0), written),
    )
}

// A stored review always fits its record, so none is cut on its way.
const _: () = assert!(
    crate::store::store_personal::MAX_USER_REVIEW_BYTES <= MAX_REVIEW_TEXT_BYTES
        && crate::store::store_personal::MAX_USER_REVIEW_TITLE_BYTES <= MAX_REVIEW_TITLE_BYTES
);
