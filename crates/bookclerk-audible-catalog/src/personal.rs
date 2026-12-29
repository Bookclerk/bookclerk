//! The account holder's own state on Audible (listening position, finished
//! marks, star ratings, review and wishlist), read from and written to
//! Audible's signed API by the `audible` guest's `readPersonalState`,
//! `writePersonalState` and `listWantedTitles`
//! (`docs/adr/store-personal-state.md`).
//!
//! Everything here is sans-IO: the guest sends the requests and hands the
//! reply bodies to the parsers, which the `audible_personal` fuzz target and
//! the corpus replay test drive the same way. A reply is untrusted, so the
//! parsers keep only what fits the plugin ABI's bounds: ten-character ASINs,
//! positions within `MAX_PERSONAL_TIMELINE_MS`, whole-star ratings from 1 to
//! `MAX_STAR_RATING`, and review text within its byte limits with no
//! control characters the host would refuse.
//!
//! The endpoints, as the Audible Android app calls them (paths relative to
//! `https://api.audible.{tld}/1.0/`):
//!
//! | Field | Read | Write |
//! | --- | --- | --- |
//! | Position | `GET annotations/lastpositions?asins=…` | `PUT lastpositions/{asin}` |
//! | Finished | `GET stats/status/finished` | `PUT stats/events` |
//! | Ratings, review | `GET library/reviews/{asin}` | `PUT catalog/review` |
//! | Wishlist | `GET collections/__WISHLIST/items` | `POST` and `DELETE` of the same |
//!
//! A wishlist write names the state of the list it changes: the
//! `state_token` that `GET collections/__WISHLIST` answers
//! ([`parse_collection_state`]).
//!
//! A position write names the recording by its content reference (ACR),
//! which `GET content/{asin}/metadata?response_groups=content_reference`
//! answers ([`parse_content_acr`]); Audible refuses a position whose ACR
//! does not belong to the ASIN.

use bookclerk_plugin_abi::{
    MAX_PERSONAL_TIMELINE_MS, MAX_REVIEW_TEXT_BYTES, MAX_REVIEW_TITLE_BYTES, MAX_STAR_RATING,
};
use chrono::{DateTime, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use serde_json::{json, Map, Value};

use crate::public_meta::normalize_review_body;

/// Why a personal-state reply could not be read at all; a reply that reads
/// but carries odd entries drops those entries instead.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PersonalReplyError {
    /// The body is not JSON.
    #[error("Audible's reply is not JSON")]
    NotJson,
    /// The body is JSON but not an object holding the expected list.
    #[error("Audible's reply has no `{0}` list")]
    MissingList(&'static str),
    /// The body is JSON but not an object, or holds something other than
    /// an object under the named key.
    #[error("Audible's reply has no `{0}` object")]
    MissingObject(&'static str),
}

/// One title's listening position on Audible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionRead {
    /// The title's ASIN, upper-cased.
    pub asin: String,
    /// Milliseconds from the start, at most `MAX_PERSONAL_TIMELINE_MS`;
    /// `None` when Audible holds a position that does not read, so nobody
    /// takes the title for one never played.
    pub position_ms: Option<u64>,
    /// When Audible says the position last changed, unix milliseconds; 0
    /// when it gave no time that parses.
    pub changed_at_ms: u64,
}

/// One title's finished mark on Audible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedRead {
    /// The title's ASIN, upper-cased.
    pub asin: String,
    /// Whether the title is marked finished.
    pub finished: bool,
    /// When the mark was set, unix milliseconds; 0 when Audible gave no time
    /// that parses.
    pub changed_at_ms: u64,
}

/// One page of Audible's finished marks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FinishedPage {
    /// The marks on this page, each ASIN at most once (its latest mark).
    pub marks: Vec<FinishedRead>,
    /// The token for the next page; `None` on the last page or when the
    /// reply's token cannot be used.
    pub continuation: Option<String>,
    /// True when the reply named a next page with a token that cannot be
    /// used (not a string, too long or not visible ASCII): the listing
    /// does not end here, it cannot be followed.
    pub unusable_continuation: bool,
}

/// The account holder's own rating and review of one title.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewRead {
    /// Overall rating, 1 to `MAX_STAR_RATING`; `None` when unrated.
    pub overall: Option<u32>,
    /// Performance rating, 1 to `MAX_STAR_RATING`; `None` when unrated.
    pub performance: Option<u32>,
    /// Story rating, 1 to `MAX_STAR_RATING`; `None` when unrated.
    pub story: Option<u32>,
    /// Review headline: one line, at most `MAX_REVIEW_TITLE_BYTES`; `None`
    /// when empty.
    pub title: Option<String>,
    /// Review body: plain text, at most `MAX_REVIEW_TEXT_BYTES`; `None` when
    /// empty.
    pub text: Option<String>,
    /// When the review was submitted, unix milliseconds; 0 when Audible gave
    /// no time that parses.
    pub changed_at_ms: u64,
}

/// The longest continuation token kept from a page of finished marks or of
/// the wishlist, and the longest state token kept from the wishlist; a
/// longer one is refused rather than travel in a request.
pub const MAX_FINISHED_CONTINUATION_BYTES: usize = 2_048;

/// Audible's id of the account holder's wishlist among their collections.
pub const WISHLIST_ID: &str = "__WISHLIST";

/// One title on the account holder's wishlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WishlistItem {
    /// The title's ASIN, upper-cased.
    pub asin: String,
    /// When it was added, unix milliseconds; 0 when Audible gave no time
    /// that parses.
    pub added_at_ms: u64,
}

/// One page of the account holder's wishlist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WishlistPage {
    /// The titles on this page in Audible's order, each ASIN once.
    pub items: Vec<WishlistItem>,
    /// The token for the next page; `None` on the last page or when the
    /// reply's token cannot be used.
    pub continuation: Option<String>,
    /// True when the reply named a next page with a token that cannot be
    /// used, as in [`FinishedPage::unusable_continuation`].
    pub unusable_continuation: bool,
}

/// Where a part of the wishlist starts, as the cursor of `listWantedTitles`
/// spells it: Audible's token of the page, and how many of its titles
/// earlier parts listed. Audible may put more titles on a page than one
/// reply carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WishlistPlace {
    /// Audible's continuation token; `None` for the first page.
    pub token: Option<String>,
    /// Titles of the page already listed.
    pub skip: usize,
}

impl WishlistPlace {
    /// The place `cursor` names; the start for an empty one.
    ///
    /// # Returns
    ///
    /// `None` for anything but the empty cursor and what [`Self::cursor`]
    /// writes for a place past the start.
    pub fn parse(cursor: &str) -> Option<Self> {
        if cursor.is_empty() {
            return Some(Self::default());
        }
        let (skip, token) = cursor.split_once('.')?;
        let usable = token.len() <= MAX_FINISHED_CONTINUATION_BYTES
            && token.bytes().all(|b| b.is_ascii_graphic());
        let place = Self {
            token: (!token.is_empty()).then(|| token.to_owned()),
            skip: skip.parse().ok()?,
        };
        // Another spelling of a number (`+5`, `05`) is not one of ours.
        (usable && place != Self::default() && place.cursor() == cursor).then_some(place)
    }

    /// The cursor [`Self::parse`] reads back: the count, a dot and the
    /// token.
    pub fn cursor(&self) -> String {
        format!("{}.{}", self.skip, self.token.as_deref().unwrap_or(""))
    }
}

/// Audible's store name in a listening-stats event.
const STATS_STORE: &str = "Audible";

/// The ASIN in `value`, trimmed and upper-cased, when it is ten ASCII
/// letters or digits.
fn asin_of(value: Option<&Value>) -> Option<String> {
    let asin = value?.as_str()?.trim().to_ascii_uppercase();
    crate::is_valid_asin(&asin).then_some(asin)
}

/// Unix milliseconds of an Audible time: RFC 3339 (`2026-12-16T05:10:00Z`,
/// `…00.123+00:00`), an offset without a colon (`…00.123+0000`) or no zone
/// at all (read as UTC), with a `T` or, as `annotations/lastpositions`
/// writes `last_updated` (`2026-12-17 04:00:36.246`), a space between the
/// date and the time. `None` for anything else or a time before 1970.
///
/// # Arguments
///
/// * `text` - The time as Audible wrote it.
#[must_use]
pub fn parse_audible_time(text: &str) -> Option<u64> {
    let text = text.trim();
    let at = DateTime::parse_from_rfc3339(text)
        .map(|t| t.with_timezone(&Utc))
        .or_else(|_| {
            DateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f%z").map(|t| t.with_timezone(&Utc))
        })
        .or_else(|_| {
            NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
                .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f"))
                .map(|t| Utc.from_utc_datetime(&t))
        })
        .ok()?;
    u64::try_from(at.timestamp_millis()).ok()
}

/// [`parse_audible_time`] of a JSON string field; 0 when it is missing or
/// does not parse.
fn time_field(entry: &Value, key: &str) -> u64 {
    entry
        .get(key)
        .and_then(Value::as_str)
        .and_then(parse_audible_time)
        .unwrap_or(0)
}

/// The top-level list `key` of a JSON object body.
///
/// # Errors
///
/// [`PersonalReplyError::NotJson`] or [`PersonalReplyError::MissingList`].
fn reply_list(body: &[u8], key: &'static str) -> Result<(Value, Vec<Value>), PersonalReplyError> {
    let reply: Value = serde_json::from_slice(body).map_err(|_| PersonalReplyError::NotJson)?;
    let list = match reply.get(key) {
        Some(Value::Array(items)) => items.clone(),
        // Audible leaves the list out when nothing matches.
        None | Some(Value::Null) if reply.is_object() => Vec::new(),
        _ => return Err(PersonalReplyError::MissingList(key)),
    };
    Ok((reply, list))
}

/// The positions in Audible's `annotations/lastpositions` reply: one per
/// ASIN whose `last_position_heard.status` is `Exists` (any case), with its
/// `position_ms` when that is a whole number from 0 to
/// `MAX_PERSONAL_TIMELINE_MS`.
/// An ASIN listed twice keeps its first entry.
///
/// # Arguments
///
/// * `body` - The reply body.
///
/// # Errors
///
/// [`PersonalReplyError`] when the body is not a JSON object with an
/// `asin_last_position_heard_annots` list.
pub fn parse_last_positions(body: &[u8]) -> Result<Vec<PositionRead>, PersonalReplyError> {
    let (_, entries) = reply_list(body, "asin_last_position_heard_annots")?;
    let mut out: Vec<PositionRead> = Vec::new();
    for entry in &entries {
        let Some(asin) = asin_of(entry.get("asin")) else {
            continue;
        };
        let Some(heard) = entry.get("last_position_heard") else {
            continue;
        };
        let exists = heard
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("exists"));
        if !exists || out.iter().any(|p| p.asin == asin) {
            continue;
        }
        let position_ms = heard
            .get("position_ms")
            .and_then(Value::as_u64)
            .filter(|ms| *ms <= MAX_PERSONAL_TIMELINE_MS);
        out.push(PositionRead {
            asin,
            position_ms,
            changed_at_ms: time_field(heard, "last_updated"),
        });
    }
    Ok(out)
}

/// One page of Audible's `stats/status/finished` reply: each entry with an
/// ASIN and a boolean `is_marked_as_finished`, dated by `event_timestamp`
/// (else `update_date`). An ASIN listed twice keeps its latest mark (the
/// later one on a tie). The continuation is the non-empty
/// `continuation_token`, at most [`MAX_FINISHED_CONTINUATION_BYTES`] of
/// visible ASCII; any other token that is not null or empty marks the page
/// [`FinishedPage::unusable_continuation`].
///
/// # Arguments
///
/// * `body` - The reply body.
///
/// # Errors
///
/// [`PersonalReplyError`] when the body is not a JSON object with a
/// `mark_as_finished_status_list` list.
pub fn parse_finished_page(body: &[u8]) -> Result<FinishedPage, PersonalReplyError> {
    let (reply, entries) = reply_list(body, "mark_as_finished_status_list")?;
    let mut marks: Vec<FinishedRead> = Vec::new();
    for entry in &entries {
        let Some(asin) = asin_of(entry.get("asin")) else {
            continue;
        };
        let Some(finished) = entry.get("is_marked_as_finished").and_then(Value::as_bool) else {
            continue;
        };
        let changed_at_ms = match time_field(entry, "event_timestamp") {
            0 => time_field(entry, "update_date"),
            at => at,
        };
        let mark = FinishedRead {
            asin,
            finished,
            changed_at_ms,
        };
        match marks.iter_mut().find(|m| m.asin == mark.asin) {
            Some(held) if mark.changed_at_ms >= held.changed_at_ms => *held = mark,
            Some(_) => {}
            None => marks.push(mark),
        }
    }
    let (continuation, unusable_continuation) = continuation_of(&reply);
    Ok(FinishedPage {
        marks,
        continuation,
        unusable_continuation,
    })
}

/// `token` when it is safe to send back: 1 to
/// [`MAX_FINISHED_CONTINUATION_BYTES`] bytes of visible ASCII.
fn usable_token(token: &Value) -> Option<String> {
    token
        .as_str()
        .filter(|t| {
            !t.is_empty()
                && t.len() <= MAX_FINISHED_CONTINUATION_BYTES
                && t.bytes().all(|b| b.is_ascii_graphic())
        })
        .map(str::to_owned)
}

/// The `continuation_token` of a paged reply, and whether the reply named
/// one that cannot be used. None is a missing, null or empty token.
fn continuation_of(reply: &Value) -> (Option<String>, bool) {
    let named = reply
        .get("continuation_token")
        .filter(|t| !t.is_null() && t.as_str() != Some(""));
    let continuation = named.and_then(usable_token);
    let unusable = named.is_some() && continuation.is_none();
    (continuation, unusable)
}

/// One page of Audible's `collections/__WISHLIST/items` reply: each entry
/// with an ASIN, dated by `addition_date`. An ASIN listed twice keeps its
/// first entry. The continuation reads as in [`parse_finished_page`].
///
/// # Arguments
///
/// * `body` - The reply body.
///
/// # Errors
///
/// [`PersonalReplyError`] when the body is not a JSON object with an
/// `items` list.
pub fn parse_wishlist_page(body: &[u8]) -> Result<WishlistPage, PersonalReplyError> {
    let (reply, entries) = reply_list(body, "items")?;
    let mut seen = std::collections::HashSet::new();
    let items = entries
        .iter()
        .filter_map(|entry| {
            let asin = asin_of(entry.get("asin"))?;
            seen.insert(asin.clone()).then(|| WishlistItem {
                asin,
                added_at_ms: time_field(entry, "addition_date"),
            })
        })
        .collect();
    let (continuation, unusable_continuation) = continuation_of(&reply);
    Ok(WishlistPage {
        items,
        continuation,
        unusable_continuation,
    })
}

/// The `state_token` of Audible's `collections/{id}` reply, which a change
/// to that collection must name.
///
/// # Arguments
///
/// * `body` - The reply body.
///
/// # Returns
///
/// The token; `None` when the reply has none of 1 to
/// [`MAX_FINISHED_CONTINUATION_BYTES`] bytes of visible ASCII.
///
/// # Errors
///
/// [`PersonalReplyError::NotJson`] when the body is not JSON.
pub fn parse_collection_state(body: &[u8]) -> Result<Option<String>, PersonalReplyError> {
    let reply: Value = serde_json::from_slice(body).map_err(|_| PersonalReplyError::NotJson)?;
    Ok(reply.get("state_token").and_then(usable_token))
}

/// The body of the `POST collections/__WISHLIST/items` that puts `asins` on
/// the wishlist.
///
/// # Arguments
///
/// * `asins` - The titles.
/// * `state_token` - The list's state ([`parse_collection_state`]).
#[must_use]
pub fn wishlist_add_body(asins: &[String], state_token: &str) -> Value {
    json!({
        "collection_id": WISHLIST_ID,
        "asins": asins,
        "state_token": state_token,
    })
}

/// A rating field as whole stars: an integer from 1 to `MAX_STAR_RATING`;
/// anything else (0, absent, a fraction, out of range) is unrated.
fn stars(ratings: &Value, key: &str) -> Option<u32> {
    ratings
        .get(key)?
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (1..=MAX_STAR_RATING).contains(n))
}

/// `text` cut to at most `max` bytes on a character boundary.
fn clip(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// A review headline as the host accepts it: entities decoded, every
/// control character (line breaks included) a space, trimmed, within
/// `MAX_REVIEW_TITLE_BYTES`; `None` when that leaves nothing.
fn review_title(raw: &str) -> Option<String> {
    let line: String = normalize_review_body(raw)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = clip(line.trim().to_owned(), MAX_REVIEW_TITLE_BYTES);
    let line = line.trim_end().to_owned();
    (!line.is_empty()).then_some(line)
}

/// A guided review (Audible's questionnaire, kept as a JSON array of
/// `{ type, question, id, answer }` by [`normalize_review_body`]) as plain
/// text: each answered question on its own line followed by its answer,
/// sections apart by a blank line. Any other body is returned as it is.
fn readable_review_body(body: &str) -> String {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(body) else {
        return body.to_owned();
    };
    let field = |item: &Value, key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if !crate::public_meta::looks_like_guided_review_array(&items) {
        return body.to_owned();
    }
    items
        .iter()
        .filter_map(|item| {
            let answer = field(item, "answer")?;
            Some(match field(item, "question") {
                Some(question) => format!("{question}\n{answer}"),
                None => answer,
            })
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A review body as the host accepts it: entities decoded, a guided
/// review flattened to plain text, control
/// characters other than line breaks and tabs dropped, trimmed, within
/// `MAX_REVIEW_TEXT_BYTES`; `None` when that leaves nothing.
fn review_text(raw: &str) -> Option<String> {
    let text: String = readable_review_body(&normalize_review_body(raw))
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect();
    let text = clip(text.trim().to_owned(), MAX_REVIEW_TEXT_BYTES);
    let text = text.trim_end().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The account holder's review in Audible's `library/reviews/{asin}`
/// reply: the first object in `review_list`, with its `ratings`
/// (`overall_rating`, `performance_rating`, `story_rating`), `title`,
/// `body` and `submission_date`. `None` when the list is empty or its first
/// entry carries no rating and no text.
///
/// # Arguments
///
/// * `body` - The reply body.
///
/// # Errors
///
/// [`PersonalReplyError`] when the body is not a JSON object with a
/// `review_list` list.
pub fn parse_user_review(body: &[u8]) -> Result<Option<ReviewRead>, PersonalReplyError> {
    let (_, entries) = reply_list(body, "review_list")?;
    let Some(entry) = entries.first().filter(|e| e.is_object()) else {
        return Ok(None);
    };
    let ratings = entry.get("ratings").cloned().unwrap_or(Value::Null);
    let read = ReviewRead {
        overall: stars(&ratings, "overall_rating"),
        performance: stars(&ratings, "performance_rating"),
        story: stars(&ratings, "story_rating"),
        title: entry
            .get("title")
            .and_then(Value::as_str)
            .and_then(review_title),
        text: entry
            .get("body")
            .and_then(Value::as_str)
            .and_then(review_text),
        changed_at_ms: time_field(entry, "submission_date"),
    };
    let empty = read.overall.is_none()
        && read.performance.is_none()
        && read.story.is_none()
        && read.title.is_none()
        && read.text.is_none();
    Ok((!empty).then_some(read))
}

/// The rating and review to save with `PUT catalog/review`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewWrite {
    /// The title's ASIN.
    pub asin: String,
    /// Overall rating, 1 to `MAX_STAR_RATING`; `None` leaves it out.
    pub overall: Option<u32>,
    /// Performance rating; `None` leaves it out.
    pub performance: Option<u32>,
    /// Story rating; `None` leaves it out.
    pub story: Option<u32>,
    /// Review headline; `None` or empty leaves it out.
    pub title: Option<String>,
    /// Review body; `None` or empty leaves it out.
    pub text: Option<String>,
}

/// The JSON body of `PUT catalog/review`, as the Audible app sends it: the
/// ratings set (1 to `MAX_STAR_RATING`) as `rating_dimensions`, and the
/// title and text only when not empty. Audible has no way to clear a rating
/// here, so a rating outside 1 to `MAX_STAR_RATING` is left out.
///
/// # Arguments
///
/// * `write` - What to save.
#[must_use]
pub fn review_request_body(write: &ReviewWrite) -> Value {
    let dimensions: Vec<Value> = [
        ("overall", write.overall),
        ("performance", write.performance),
        ("story", write.story),
    ]
    .into_iter()
    .filter_map(|(dimension, rating)| {
        rating
            .filter(|r| (1..=MAX_STAR_RATING).contains(r))
            .map(|r| json!({ "dimension": dimension, "rating": r }))
    })
    .collect();
    let mut review = Map::new();
    review.insert("asin".into(), json!(write.asin));
    review.insert("rating_dimensions".into(), Value::Array(dimensions));
    for (key, value) in [("title", &write.title), ("text", &write.text)] {
        if let Some(value) = value.as_deref().filter(|v| !v.trim().is_empty()) {
            review.insert(key.into(), json!(value));
        }
    }
    json!({ "review": Value::Object(review) })
}

/// Whether Audible saved a review: its reply carries a non-empty
/// `review_id` (a string or a number).
///
/// # Arguments
///
/// * `body` - The reply body of `PUT catalog/review`.
#[must_use]
pub fn review_saved(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|reply| reply.get("review_id").cloned())
        .is_some_and(|id| match id {
            Value::String(s) => !s.trim().is_empty(),
            Value::Number(_) => true,
            _ => false,
        })
}

/// One finished mark to save with `PUT stats/events`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedWrite {
    /// The title's ASIN.
    pub asin: String,
    /// Mark finished (`true`) or unfinished.
    pub finished: bool,
    /// When the patron set the mark, unix milliseconds.
    pub at_ms: u64,
    /// The recording's runtime in milliseconds, when known.
    pub runtime_ms: Option<u64>,
}

/// `at_ms` as Audible's stats event time (`2026-12-16T10:09:58.000+0000`),
/// or the Unix epoch when it is out of range.
fn event_time(at_ms: u64) -> String {
    let at = i64::try_from(at_ms)
        .ok()
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
        .unwrap_or_default();
    at.format("%Y-%m-%dT%H:%M:%S%.3f%z").to_string()
}

/// The JSON body of `PUT stats/events` for `marks`, as the Audible app
/// sends a manual mark: `ManualMarkAsFinished` or `ManualMarkAsUnfinished`,
/// the event time in UTC, the store, and the book's length when known.
///
/// # Arguments
///
/// * `marks` - The marks to save.
#[must_use]
pub fn finished_events_body(marks: &[FinishedWrite]) -> Value {
    let stats: Vec<Value> = marks
        .iter()
        .map(|mark| {
            let mut event = Map::new();
            event.insert("asin".into(), json!(mark.asin));
            event.insert("asin_owned".into(), json!(true));
            event.insert(
                "event_type".into(),
                json!(if mark.finished {
                    "ManualMarkAsFinished"
                } else {
                    "ManualMarkAsUnfinished"
                }),
            );
            event.insert("event_timestamp".into(), json!(event_time(mark.at_ms)));
            event.insert("local_timezone".into(), json!("UTC"));
            event.insert("store".into(), json!(STATS_STORE));
            if let Some(length) = mark.runtime_ms.filter(|ms| *ms > 0) {
                event.insert("length_of_book".into(), json!(length));
            }
            Value::Object(event)
        })
        .collect();
    json!({ "stats": stats })
}

/// `ms` as RFC 3339 in UTC with milliseconds, for the `start_date` of a
/// finished listing.
///
/// # Arguments
///
/// * `ms` - Unix milliseconds.
#[must_use]
pub fn finished_start_date(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(|ms| Utc.timestamp_millis_opt(ms).single())
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The longest content reference kept from a metadata reply; a longer one
/// is not an ACR and the position is not sent.
pub const MAX_ACR_BYTES: usize = 256;

/// The content reference (ACR) in Audible's
/// `content/{asin}/metadata?response_groups=content_reference` reply: its
/// `content_metadata.content_reference.acr`, trimmed, when that is 1 to
/// [`MAX_ACR_BYTES`] of visible ASCII; `None` when the reply names none.
///
/// # Arguments
///
/// * `body` - The reply body.
///
/// # Errors
///
/// [`PersonalReplyError::NotJson`], or [`PersonalReplyError::MissingObject`]
/// when the body has no `content_metadata` object.
pub fn parse_content_acr(body: &[u8]) -> Result<Option<String>, PersonalReplyError> {
    let reply: Value = serde_json::from_slice(body).map_err(|_| PersonalReplyError::NotJson)?;
    let Some(metadata @ Value::Object(_)) = reply.get("content_metadata") else {
        return Err(PersonalReplyError::MissingObject("content_metadata"));
    };
    let acr = metadata
        .get("content_reference")
        .and_then(|r| r.get("acr"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|acr| {
            !acr.is_empty()
                && acr.len() <= MAX_ACR_BYTES
                && acr.bytes().all(|b| (0x21..=0x7e).contains(&b))
        });
    Ok(acr.map(str::to_owned))
}

/// The JSON body of `PUT lastpositions/{asin}`, as the Audible app sends
/// it: the recording's ACR, the ASIN and the position in milliseconds.
///
/// # Arguments
///
/// * `asin` - The title's ASIN.
/// * `acr` - The recording's content reference ([`parse_content_acr`]).
/// * `position_ms` - Milliseconds from the start.
#[must_use]
pub fn position_request_body(asin: &str, acr: &str, position_ms: u64) -> Value {
    json!({ "acr": acr, "asin": asin, "position_ms": position_ms })
}

#[cfg(test)]
#[path = "personal_tests.rs"]
mod tests;
