//! What a patron sends about their store sync, reading and reviews, read
//! sans IO.
//!
//! The `review` object, the rating fields (`rating_overall`,
//! `rating_performance`, `rating_story`) and the reading fields
//! (`is_finished`, `reading_status`, `started_on`, `finished_on`) of
//! `PUT /api/library/works/{id}/state`, and the body of
//! `POST /api/portal/sources/{source}/connections/{account_id}/personal-sync`,
//! are a signed-in patron's bytes. The routes read them as
//! [`ReviewRequest`] (then [`ReviewRequest::validate`]), as
//! [`RatingsRequest`] (then [`RatingsRequest::validate`]), as
//! [`ReadingRequest`] (then [`ReadingRequest::validate`] and
//! [`CheckedReading::settle`]) and with [`parse_personal_sync_request`];
//! [`parse_review_request`], [`parse_work_state_ratings`] and
//! [`parse_work_state_reading`] do the same over raw bytes. The `personal_request` fuzz target and its corpus replay
//! drive them (`docs/contributing/fuzzing.md`).

use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::personal_merge::Review;
use super::store_personal::{MAX_USER_REVIEW_BYTES, MAX_USER_REVIEW_TITLE_BYTES};
use super::user_title_state::FieldEdit;
use crate::{LibraryError, ReadingShelf, Result};

/// A patron's review as sent, before its checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRequest {
    /// The headline, when sent.
    pub title: Option<String>,
    /// The text.
    pub text: String,
    /// Whether the store sync may post it ("Also post on the store"); off
    /// unless sent.
    pub post_to_store: bool,
}

/// A review that passed its checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedReview {
    /// The review, trimmed, with a blank headline dropped.
    pub review: Review,
    /// Whether the store sync may post it.
    pub post_to_store: bool,
}

/// The review object as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewFields {
    /// `title`, absent or `null` for none.
    #[serde(default)]
    title: Option<String>,
    /// `text`.
    text: String,
    /// `post_to_store`, absent for false.
    #[serde(default)]
    post_to_store: bool,
}

/// The body of a route that turns one thing on or off, as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchFields {
    /// `enabled`.
    enabled: bool,
}

/// Reads `T` only from a JSON object, never from the array form a derived
/// struct also accepts.
struct ObjectOnly<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectOnly<T> {
    type Value = T;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
    }
}

impl<'de> Deserialize<'de> for ReviewRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let fields: ReviewFields = d.deserialize_map(ObjectOnly(PhantomData))?;
        Ok(Self {
            title: fields.title,
            text: fields.text,
            post_to_store: fields.post_to_store,
        })
    }
}

impl ReviewRequest {
    /// Checks the review and trims it.
    ///
    /// # Returns
    ///
    /// The trimmed review: text 1 to [`MAX_USER_REVIEW_BYTES`] bytes, and a
    /// headline of at most [`MAX_USER_REVIEW_TITLE_BYTES`] bytes, dropped
    /// when blank.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for blank or longer text, a
    /// longer headline, a control character in the headline, or one in
    /// the text other than a line break or tab. Those are the characters
    /// the plugin ABI refuses in a review a store reads back, so every
    /// review accepted here survives the round trip.
    pub fn validate(self) -> Result<CheckedReview> {
        let text = self.text.trim();
        if text.is_empty() || text.len() > MAX_USER_REVIEW_BYTES {
            return Err(LibraryError::Invalid(format!(
                "review.text must be 1 to {MAX_USER_REVIEW_BYTES} bytes"
            )));
        }
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(LibraryError::Invalid(
                "review.text may hold no control character but line breaks and tabs".into(),
            ));
        }
        let title = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        if title.is_some_and(|t| t.len() > MAX_USER_REVIEW_TITLE_BYTES) {
            return Err(LibraryError::Invalid(format!(
                "review.title must be at most {MAX_USER_REVIEW_TITLE_BYTES} bytes"
            )));
        }
        if title.is_some_and(|t| t.chars().any(char::is_control)) {
            return Err(LibraryError::Invalid(
                "review.title may hold no control character".into(),
            ));
        }
        Ok(CheckedReview {
            review: Review {
                title: title.map(str::to_owned),
                text: text.to_owned(),
            },
            post_to_store: self.post_to_store,
        })
    }
}

/// What a work-state edit says about the patron's review, as sent.
///
/// Read from the edit's `review` key with `#[serde(default)]`: a missing
/// key keeps the stored review, `null` removes it, and an object sets it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReviewEdit {
    /// `review` was left out: the stored review stays.
    #[default]
    Keep,
    /// `review` was `null`: the stored review is removed.
    Remove,
    /// `review` was an object: it replaces the stored review once checked.
    Set(ReviewRequest),
}

impl<'de> Deserialize<'de> for ReviewEdit {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(match Option::<ReviewRequest>::deserialize(d)? {
            None => Self::Remove,
            Some(review) => Self::Set(review),
        })
    }
}

/// A [`ReviewEdit`] that passed its checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckedReviewEdit {
    /// Keep the stored review.
    Keep,
    /// Remove the stored review.
    Remove,
    /// Store this review.
    Set(CheckedReview),
}

impl ReviewEdit {
    /// Checks a review being set ([`ReviewRequest::validate`]).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when the review fails its checks.
    pub fn validate(self) -> Result<CheckedReviewEdit> {
        Ok(match self {
            Self::Keep => CheckedReviewEdit::Keep,
            Self::Remove => CheckedReviewEdit::Remove,
            Self::Set(review) => CheckedReviewEdit::Set(review.validate()?),
        })
    }
}

/// A work-state edit that carries only its `review` key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkStateReviewFields {
    /// `review`; left out keeps the stored review.
    #[serde(default)]
    review: ReviewEdit,
}

/// Reads and checks the `review` key of a work-state edit, as the
/// work-state route does (it reads the same [`ReviewEdit`] and runs its
/// `validate`).
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// whose only key is `review`, written at most once, holding `null` or a
/// review object [`parse_review_request`] accepts.
pub fn parse_work_state_review(body: &[u8]) -> Result<CheckedReviewEdit> {
    /// The body, read only from an object.
    struct Body(ReviewEdit);
    impl<'de> Deserialize<'de> for Body {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            let fields: WorkStateReviewFields = d.deserialize_map(ObjectOnly(PhantomData))?;
            Ok(Self(fields.review))
        }
    }
    serde_json::from_slice::<Body>(body)
        .map_err(|err| LibraryError::Invalid(format!("work state: {err}")))?
        .0
        .validate()
}

/// Reads and checks a review object, as the work-state route does.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// with `text` (a string), and optionally `title` (`null` or a string) and
/// `post_to_store` (a boolean), each written at most once and nothing else,
/// or whose review fails [`ReviewRequest::validate`].
pub fn parse_review_request(body: &[u8]) -> Result<CheckedReview> {
    let request: ReviewRequest = serde_json::from_slice(body)
        .map_err(|err| LibraryError::Invalid(format!("review: {err}")))?;
    request.validate()
}

/// The reading fields of a work-state edit, as sent. A field left out
/// keeps its stored value; `null` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadingRequest {
    /// Whether the patron finished the work, when sent.
    pub is_finished: Option<bool>,
    /// The shelf to put the work on; `Some(None)` takes it off every
    /// shelf.
    pub reading_status: Option<Option<ReadingShelf>>,
    /// The day the patron started, `YYYY-MM-DD`; `Some(None)` clears it.
    pub started_on: Option<Option<String>>,
    /// The day the patron finished, `YYYY-MM-DD`; `Some(None)` clears it.
    pub finished_on: Option<Option<String>>,
}

/// A [`ReadingRequest`] whose days passed their checks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckedReading {
    /// Whether the patron finished the work, when sent.
    pub is_finished: Option<bool>,
    /// The shelf as sent; [`Self::settle`] pairs it with the finished flag.
    pub reading_status: Option<Option<ReadingShelf>>,
    /// The start day's edit.
    pub started_on: FieldEdit<String>,
    /// The finish day's edit.
    pub finished_on: FieldEdit<String>,
}

/// A reading edit ready to store: the finished flag and the shelf agree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettledReading {
    /// The finished flag to store, when it changes.
    pub is_finished: Option<bool>,
    /// The shelf's edit.
    pub reading_status: FieldEdit<ReadingShelf>,
    /// The start day's edit.
    pub started_on: FieldEdit<String>,
    /// The finish day's edit.
    pub finished_on: FieldEdit<String>,
}

/// Checks one reading day and maps it to its edit.
///
/// # Arguments
///
/// * `name` - The field's wire name, for the error message.
/// * `value` - The field as sent.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] when the day is not a real
/// `YYYY-MM-DD` date.
fn day_edit(name: &str, value: Option<Option<String>>) -> Result<FieldEdit<String>> {
    match value {
        None => Ok(FieldEdit::Keep),
        Some(None) => Ok(FieldEdit::Clear),
        Some(Some(day)) if bookclerk_plugin_abi::is_valid_reading_day(&day) => {
            Ok(FieldEdit::Set(day))
        }
        Some(Some(_)) => Err(LibraryError::Invalid(format!(
            "{name} must be a date, YYYY-MM-DD"
        ))),
    }
}

impl ReadingRequest {
    /// Checks the reading days.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when `started_on` or `finished_on`
    /// is not a real `YYYY-MM-DD` date.
    pub fn validate(self) -> Result<CheckedReading> {
        Ok(CheckedReading {
            started_on: day_edit("started_on", self.started_on)?,
            finished_on: day_edit("finished_on", self.finished_on)?,
            is_finished: self.is_finished,
            reading_status: self.reading_status,
        })
    }
}

impl CheckedReading {
    /// Pairs the finished flag with the shelf, each implying the other when
    /// only one is sent, so the two never disagree: finishing puts the work
    /// on `read` and unfinishing takes it off `read`; `read` marks it
    /// finished and any other shelf, or none, marks it unfinished.
    ///
    /// # Arguments
    ///
    /// * `current` - The work's stored shelf before the edit.
    ///
    /// # Returns
    ///
    /// The edit to store.
    #[must_use]
    pub fn settle(self, current: Option<ReadingShelf>) -> SettledReading {
        let status_edit = match self.reading_status {
            None => FieldEdit::Keep,
            Some(None) => FieldEdit::Clear,
            Some(Some(shelf)) => FieldEdit::Set(shelf),
        };
        let (is_finished, reading_status) = match (self.is_finished, self.reading_status) {
            (Some(true), None) => (Some(true), FieldEdit::Set(ReadingShelf::Read)),
            (Some(false), None) if current == Some(ReadingShelf::Read) => {
                (Some(false), FieldEdit::Clear)
            }
            (None, Some(Some(ReadingShelf::Read))) => (Some(true), status_edit),
            // Off every shelf is off read too: the work is no longer
            // finished, so no store derives a read shelf from the flag left
            // behind.
            (None, Some(None)) => (Some(false), status_edit),
            (
                None,
                Some(Some(
                    ReadingShelf::WantToRead | ReadingShelf::Reading | ReadingShelf::DidNotFinish,
                )),
            ) => (Some(false), status_edit),
            _ => (self.is_finished, status_edit),
        };
        SettledReading {
            is_finished,
            reading_status,
            started_on: self.started_on,
            finished_on: self.finished_on,
        }
    }
}

/// A work-state edit that carries only its reading fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkStateReadingFields {
    /// `is_finished`.
    #[serde(default)]
    is_finished: Option<bool>,
    /// `reading_status`; `null` takes the work off every shelf.
    #[serde(default, deserialize_with = "present")]
    reading_status: Option<Option<ReadingShelf>>,
    /// `started_on`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    started_on: Option<Option<String>>,
    /// `finished_on`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    finished_on: Option<Option<String>>,
}

/// Deserializes a field that was present, so `Option<Option<T>>` tells an
/// explicit `null` (`Some(None)`) from a missing field (`None`, by
/// `serde(default)`).
fn present<'de, D, T>(deserializer: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Reads, checks and settles the reading fields of a work-state edit, as
/// the work-state route does (it reads the same fields into a
/// [`ReadingRequest`], runs its `validate`, then `settle` with the stored
/// shelf).
///
/// # Arguments
///
/// * `body` - The edit's bytes.
/// * `current` - The work's stored shelf before the edit.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// whose keys are among `is_finished` (a boolean), `reading_status` (`null`
/// or a shelf: `want_to_read`, `reading`, `read`, `did_not_finish`),
/// `started_on` and `finished_on` (`null` or a real `YYYY-MM-DD` day), each
/// written at most once.
pub fn parse_work_state_reading(
    body: &[u8],
    current: Option<ReadingShelf>,
) -> Result<SettledReading> {
    /// The body, read only from an object.
    struct Body(ReadingRequest);
    impl<'de> Deserialize<'de> for Body {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            let fields: WorkStateReadingFields = d.deserialize_map(ObjectOnly(PhantomData))?;
            Ok(Self(ReadingRequest {
                is_finished: fields.is_finished,
                reading_status: fields.reading_status,
                started_on: fields.started_on,
                finished_on: fields.finished_on,
            }))
        }
    }
    let request = serde_json::from_slice::<Body>(body)
        .map_err(|err| LibraryError::Invalid(format!("work state: {err}")))?
        .0;
    Ok(request.validate()?.settle(current))
}

/// The rating fields of a work-state edit, as sent. A field left out keeps
/// its stored value; `null` clears it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RatingsRequest {
    /// `rating_overall`: 0.5 to 5 in half stars.
    pub overall: Option<Option<f64>>,
    /// `rating_performance`: the narration, 0.5 to 5 in half stars.
    pub performance: Option<Option<f64>>,
    /// `rating_story`: 0.5 to 5 in half stars.
    pub story: Option<Option<f64>>,
}

/// A [`RatingsRequest`] whose ratings passed their checks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckedRatings {
    /// The overall rating's edit.
    pub overall: FieldEdit<f64>,
    /// The narration rating's edit.
    pub performance: FieldEdit<f64>,
    /// The story rating's edit.
    pub story: FieldEdit<f64>,
}

/// Checks one rating and maps it to its edit.
///
/// # Arguments
///
/// * `name` - The field's wire name, for the error message.
/// * `value` - The field as sent.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] when the rating is not a whole or
/// half star from 0.5 to 5.
fn rating_edit(name: &str, value: Option<Option<f64>>) -> Result<FieldEdit<f64>> {
    match value {
        None => Ok(FieldEdit::Keep),
        Some(None) => Ok(FieldEdit::Clear),
        Some(Some(rating))
            if rating.is_finite()
                && (0.5..=5.0).contains(&rating)
                && (rating * 2.0).fract() == 0.0 =>
        {
            Ok(FieldEdit::Set(rating))
        }
        Some(Some(_)) => Err(LibraryError::Invalid(format!(
            "{name} must be from 0.5 to 5 in half stars"
        ))),
    }
}

impl RatingsRequest {
    /// Checks the three ratings.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] when a rating is not a whole or
    /// half star from 0.5 to 5.
    pub fn validate(self) -> Result<CheckedRatings> {
        Ok(CheckedRatings {
            overall: rating_edit("rating_overall", self.overall)?,
            performance: rating_edit("rating_performance", self.performance)?,
            story: rating_edit("rating_story", self.story)?,
        })
    }
}

/// A work-state edit that carries only its rating fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkStateRatingFields {
    /// `rating_overall`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    rating_overall: Option<Option<f64>>,
    /// `rating_performance`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    rating_performance: Option<Option<f64>>,
    /// `rating_story`; `null` clears it.
    #[serde(default, deserialize_with = "present")]
    rating_story: Option<Option<f64>>,
}

/// Reads and checks the rating fields of a work-state edit, as the
/// work-state route does (it reads the same fields into a
/// [`RatingsRequest`] and runs its `validate`).
///
/// # Arguments
///
/// * `body` - The edit's bytes.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// whose keys are among `rating_overall`, `rating_performance` and
/// `rating_story`, each `null` or a whole or half star from 0.5 to 5 and
/// written at most once.
pub fn parse_work_state_ratings(body: &[u8]) -> Result<CheckedRatings> {
    /// The body, read only from an object.
    struct Body(RatingsRequest);
    impl<'de> Deserialize<'de> for Body {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            let fields: WorkStateRatingFields = d.deserialize_map(ObjectOnly(PhantomData))?;
            Ok(Self(RatingsRequest {
                overall: fields.rating_overall,
                performance: fields.rating_performance,
                story: fields.rating_story,
            }))
        }
    }
    serde_json::from_slice::<Body>(body)
        .map_err(|err| LibraryError::Invalid(format!("work state: {err}")))?
        .0
        .validate()
}

/// Reads the body of the personal-sync route.
///
/// # Returns
///
/// Whether the account's personal state should sync.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// whose only key is `enabled`, a boolean, written once.
pub fn parse_personal_sync_request(body: &[u8]) -> Result<bool> {
    parse_switch(body, "personal-sync")
}

/// Reads the body of the route that turns the checks of a store account for
/// new books on or off.
///
/// # Returns
///
/// Whether the account should be checked.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// whose only key is `enabled`, a boolean, written once.
pub fn parse_account_scan_request(body: &[u8]) -> Result<bool> {
    parse_switch(body, "scan")
}

/// Reads the body of the route that answers whether an outside service may
/// be asked for a Widevine device file with a store account.
///
/// # Returns
///
/// Whether the owner allows it.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON object
/// whose only key is `enabled`, a boolean, written once.
pub fn parse_widevine_device_request(body: &[u8]) -> Result<bool> {
    parse_switch(body, "widevine-device")
}

/// Reads `{"enabled": <boolean>}`, naming the route `what` in a refusal.
fn parse_switch(body: &[u8], what: &str) -> Result<bool> {
    struct Body(bool);
    impl<'de> Deserialize<'de> for Body {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            let fields: SwitchFields = d.deserialize_map(ObjectOnly(PhantomData))?;
            Ok(Self(fields.enabled))
        }
    }
    serde_json::from_slice::<Body>(body)
        .map(|body| body.0)
        .map_err(|err| LibraryError::Invalid(format!("{what} body: {err}")))
}

/// The request bodies' admission rules.
#[cfg(test)]
mod tests {
    use super::*;

    /// The reading fields of `body` settled over `current`.
    fn reading(body: &str, current: Option<ReadingShelf>) -> Result<SettledReading> {
        parse_work_state_reading(body.as_bytes(), current)
    }

    /// The finished flag and shelf a settled edit stores.
    fn flag_and_shelf(
        body: &str,
        current: Option<ReadingShelf>,
    ) -> (Option<bool>, FieldEdit<ReadingShelf>) {
        let settled = reading(body, current).expect("accepted");
        (settled.is_finished, settled.reading_status)
    }

    /// Days are real dates, and finishing and the read shelf imply each
    /// other.
    #[test]
    fn days_are_real_dates_and_finishing_implies_read() {
        let keep = reading("{}", None).expect("empty");
        assert_eq!(keep, SettledReading::default());
        let cleared = reading(r#"{"started_on":null}"#, None).expect("null");
        assert_eq!(cleared.started_on, FieldEdit::Clear);
        let leap = reading(r#"{"finished_on":"2024-02-29"}"#, None).expect("leap day");
        assert_eq!(leap.finished_on, FieldEdit::Set("2024-02-29".into()));
        for bad in ["2023-02-29", "2026-1-02", "02/01/2026", ""] {
            let err = reading(&format!(r#"{{"started_on":"{bad}"}}"#), None).unwrap_err();
            assert_eq!(err.to_string(), "started_on must be a date, YYYY-MM-DD");
        }
        for bad in [
            r#"{"reading_status":"shelved"}"#,
            r#"{"is_finished":1}"#,
            r#"{"rating_overall":4}"#,
            r#"{"is_finished":true,"is_finished":false}"#,
            "[]",
        ] {
            assert!(reading(bad, None).is_err(), "{bad}");
        }
        use ReadingShelf::{DidNotFinish, Read, Reading};
        assert_eq!(
            flag_and_shelf(r#"{"is_finished":true}"#, None),
            (Some(true), FieldEdit::Set(Read))
        );
        assert_eq!(
            flag_and_shelf(r#"{"reading_status":"read"}"#, None),
            (Some(true), FieldEdit::Set(Read))
        );
        assert_eq!(
            flag_and_shelf(r#"{"is_finished":false,"reading_status":"reading"}"#, None),
            (Some(false), FieldEdit::Set(Reading))
        );
        assert_eq!(flag_and_shelf("{}", None), (None, FieldEdit::Keep));
        assert_eq!(
            flag_and_shelf(r#"{"reading_status":null}"#, Some(Read)),
            (Some(false), FieldEdit::Clear),
            "off every shelf is off read"
        );
        // Unfinishing takes the work off "read", and only off "read".
        assert_eq!(
            flag_and_shelf(r#"{"is_finished":false}"#, Some(Read)),
            (Some(false), FieldEdit::Clear)
        );
        assert_eq!(
            flag_and_shelf(r#"{"is_finished":false}"#, Some(Reading)),
            (Some(false), FieldEdit::Keep)
        );
        // Any other shelf marks it unfinished.
        assert_eq!(
            flag_and_shelf(r#"{"reading_status":"did_not_finish"}"#, None),
            (Some(false), FieldEdit::Set(DidNotFinish))
        );
    }

    /// Ratings are whole or half stars from 0.5 to 5.
    #[test]
    fn ratings_are_half_stars_from_a_half_to_five() {
        let got =
            parse_work_state_ratings(br#"{"rating_overall":4.5,"rating_story":null}"#).unwrap();
        assert_eq!(
            got,
            CheckedRatings {
                overall: FieldEdit::Set(4.5),
                performance: FieldEdit::Keep,
                story: FieldEdit::Clear,
            }
        );
        assert_eq!(
            parse_work_state_ratings(br#"{"rating_performance":5}"#)
                .unwrap()
                .performance,
            FieldEdit::Set(5.0)
        );
        for bad in ["0", "0.25", "4.4", "5.5", "-1", "\"4\"", "true"] {
            let body = format!(r#"{{"rating_overall":{bad}}}"#);
            assert!(parse_work_state_ratings(body.as_bytes()).is_err(), "{body}");
        }
        for odd in [f64::NAN, f64::INFINITY, -0.5, 0.0, 2.25] {
            let request = RatingsRequest {
                overall: Some(Some(odd)),
                ..RatingsRequest::default()
            };
            assert!(request.validate().is_err(), "{odd}");
        }
        let err = parse_work_state_ratings(br#"{"rating_story":4.25}"#).unwrap_err();
        assert_eq!(
            err.to_string(),
            "rating_story must be from 0.5 to 5 in half stars"
        );
        for bad in [
            &br#"{"rating_overall":4,"rating_overall":5}"#[..],
            br#"{"is_finished":true}"#,
            b"[4]",
        ] {
            assert!(parse_work_state_ratings(bad).is_err());
        }
    }

    /// A review is trimmed and its blank headline dropped.
    #[test]
    fn a_review_is_trimmed_and_its_blank_headline_dropped() {
        let got = parse_review_request(br#"{"title":"  ","text":" Good. ","post_to_store":true}"#)
            .unwrap();
        assert_eq!(got.review.title, None);
        assert_eq!(got.review.text, "Good.");
        assert!(got.post_to_store);
        for bad in [
            &br#"{"text":"   "}"#[..],
            br#"["t","text",false]"#,
            br#"{"text":"a","text":"b"}"#,
            br#"{"text":"a","extra":1}"#,
        ] {
            assert!(
                matches!(parse_review_request(bad), Err(LibraryError::Invalid(_))),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    /// A review keeps its line breaks and tabs but refuses the control
    /// characters a store's read-back of it would be refused for.
    #[test]
    fn a_review_refuses_the_control_characters_a_store_read_refuses() {
        let got = parse_review_request(br#"{"text":"One\nTwo\r\n\tThree"}"#).unwrap();
        assert_eq!(got.review.text, "One\nTwo\r\n\tThree");
        for bad in [
            &br#"{"text":"good\u0000book"}"#[..],
            br#"{"text":"bell\u0007"}"#,
            br#"{"text":"a\u0085b"}"#,
            br#"{"title":"Two\nlines","text":"fine"}"#,
            br#"{"title":"tab\there","text":"fine"}"#,
        ] {
            assert!(
                matches!(parse_review_request(bad), Err(LibraryError::Invalid(_))),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    /// The sync switch is one boolean.
    #[test]
    fn the_sync_switch_is_one_boolean() {
        assert!(parse_personal_sync_request(br#"{"enabled":true}"#).unwrap());
        assert!(!parse_personal_sync_request(br#"{"enabled":false}"#).unwrap());
        assert!(!parse_account_scan_request(br#"{"enabled":false}"#).unwrap());
        for bad in [
            &b"{}"[..],
            br#"{"enabled":"yes"}"#,
            br#"[true]"#,
            br#"{"enabled":true,"enabled":false}"#,
        ] {
            assert!(parse_personal_sync_request(bad).is_err());
            let refused = parse_account_scan_request(bad).unwrap_err();
            assert!(refused.to_string().contains("scan body"), "{refused}");
        }
    }
}
