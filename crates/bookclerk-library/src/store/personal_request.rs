//! What a patron sends about their store sync and reviews, read sans IO.
//!
//! The `review` object of `PATCH /api/library/works/{id}/state` and the
//! body of `POST /api/portal/sources/{source}/connections/{account_id}/personal-sync`
//! are a signed-in patron's bytes. The routes read them as
//! [`ReviewRequest`] (then [`ReviewRequest::validate`]) and with
//! [`parse_personal_sync_request`]; [`parse_review_request`] does the
//! review's read over raw bytes. The `personal_request` fuzz target and
//! its corpus replay drive them (`docs/contributing/fuzzing.md`).

use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::personal_merge::Review;
use super::store_personal::{MAX_USER_REVIEW_BYTES, MAX_USER_REVIEW_TITLE_BYTES};
use crate::{LibraryError, Result};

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

/// The personal-sync body as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonalSyncFields {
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
    struct Body(bool);
    impl<'de> Deserialize<'de> for Body {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            let fields: PersonalSyncFields = d.deserialize_map(ObjectOnly(PhantomData))?;
            Ok(Self(fields.enabled))
        }
    }
    serde_json::from_slice::<Body>(body)
        .map(|body| body.0)
        .map_err(|err| LibraryError::Invalid(format!("personal-sync body: {err}")))
}

/// The request bodies' admission rules.
#[cfg(test)]
mod tests {
    use super::*;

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
        for bad in [
            &b"{}"[..],
            br#"{"enabled":"yes"}"#,
            br#"[true]"#,
            br#"{"enabled":true,"enabled":false}"#,
        ] {
            assert!(parse_personal_sync_request(bad).is_err());
        }
    }
}
