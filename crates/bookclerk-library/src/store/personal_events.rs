//! The events a change to one patron's reading publishes: progress,
//! reading status, ratings and reviews (`docs/plugins/abi.md`, *Reading
//! events*).
//!
//! Events are published after the write they describe, best effort: the
//! write stands when a publish fails. A write that can change several
//! things at once (the editor, a store sync, a record from a linked
//! library) takes a [`PersonalState`] first and publishes what differs
//! afterwards, so an event always reports a real change.

use sea_orm::EntityTrait as _;

use super::playback::{EditionProgress, PlaybackMs, ProgressEvent};
use super::LibraryStore;
use crate::entities::{editions, user_reviews, user_title_state};
use crate::error::{LibraryError, Result};
use crate::models::PublishDomainEventSpec;

/// Who made a change to a patron's reading or wishlist. A consumer that writes changes
/// itself reads it from the payload to leave its own alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeOrigin<'a> {
    /// The patron, in Bookclerk or in a player signed in to it.
    Patron,
    /// A sync read it from a store account of the patron's; the store's
    /// plugin key.
    Store(&'a str),
    /// A library the patron is linked to sent it.
    Library,
    /// A plugin made it for the patron through the `ACTIVITY` binding; the
    /// plugin's key.
    Plugin(&'a str),
    /// An import of another program's library, or the command line.
    Import,
    /// Bookclerk itself: a wish made from a follow, the store lookups of a
    /// wish, or what goes with a deleted user.
    Host,
}

impl ChangeOrigin<'_> {
    /// The payload's `origin`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Patron => "patron",
            Self::Store(_) => "store",
            Self::Library => "library",
            Self::Plugin(_) => "plugin",
            Self::Import => "import",
            Self::Host => "host",
        }
    }

    /// The plugin the change came through: the store a sync read, or the
    /// plugin that made it.
    pub(super) fn plugin_key(self) -> Option<String> {
        match self {
            Self::Store(key) | Self::Plugin(key) => Some(key.to_owned()),
            Self::Patron | Self::Library | Self::Import | Self::Host => None,
        }
    }
}

/// What one patron has recorded about one work, as far as events report
/// it.
#[derive(Debug, Clone, Default, PartialEq)]
#[doc(hidden)]
pub struct PersonalState {
    /// Whether they finished it.
    finished: bool,
    /// Their overall, performance and story ratings.
    ratings: [Option<f64>; 3],
    /// Their shelf, and the days they started and finished it.
    reading: [Option<String>; 3],
    /// Their review: its headline, its text and whether it may be posted
    /// to a store.
    review: Option<(Option<String>, String, bool)>,
}

impl PersonalState {
    /// The state two stored rows describe.
    fn of(state: Option<user_title_state::Model>, review: Option<user_reviews::Model>) -> Self {
        let review = review.map(|r| (r.title, r.body, r.post_to_store == Some(1)));
        match state {
            Some(s) => Self {
                finished: s.is_finished != 0,
                ratings: [s.rating_overall, s.rating_performance, s.rating_story],
                reading: [s.reading_status, s.started_on, s.finished_on],
                review,
            },
            None => Self {
                review,
                ..Self::default()
            },
        }
    }

    /// The events that turn `self` into `after`: each event's type and the
    /// payload fields of its own.
    fn changes(&self, after: &Self) -> Vec<(&'static str, serde_json::Value)> {
        let mut out = Vec::new();
        if self.finished != after.finished {
            // The work as a whole is marked, not a place in one edition.
            let (event, fraction) = if after.finished {
                (crate::PROGRESS_FINISHED, Some(1.0))
            } else {
                (crate::PROGRESS_UPDATED, None)
            };
            out.push((event, progress_fields(None, None, None, fraction)));
        }
        if self.reading != after.reading {
            out.push((
                crate::READING_STATUS_CHANGED,
                reading_fields(&after.reading),
            ));
        }
        if self.ratings != after.ratings {
            let [overall, performance, story] = after.ratings;
            if after.ratings.iter().any(Option::is_some) {
                out.push((
                    crate::RATING_SAVED,
                    serde_json::json!({
                        "overall": overall,
                        "performance": performance,
                        "story": story,
                    }),
                ));
            } else {
                out.push((crate::RATING_REMOVED, serde_json::json!({})));
            }
        }
        if self.review != after.review {
            let event = if after.review.is_some() {
                crate::REVIEW_SAVED
            } else {
                crate::REVIEW_REMOVED
            };
            out.push((event, serde_json::json!({})));
        }
        out
    }
}

/// The payload fields of `reading_status_changed`: the shelf, and the days
/// the patron started and finished the work.
fn reading_fields(reading: &[Option<String>; 3]) -> serde_json::Value {
    let [status, started_on, finished_on] = reading;
    serde_json::json!({
        "status": status,
        "startedOn": started_on,
        "finishedOn": finished_on,
    })
}

/// The payload fields every progress event has. A change to the work as a
/// whole names no edition, media kind, session or place.
fn progress_fields(
    progress: Option<&EditionProgress>,
    media_kind: Option<&str>,
    session_id: Option<&str>,
    fraction: Option<f64>,
) -> serde_json::Value {
    serde_json::json!({
        "editionId": progress.map(|p| p.edition_id.as_str()),
        "mediaKind": media_kind,
        "sessionId": session_id,
        "fraction": fraction,
        "positionMs": progress.map(|p| p.position.get()),
        "durationMs": progress.and_then(|p| p.duration).map(PlaybackMs::get),
    })
}

/// How far through the edition `progress` is, from 0 to 1: `1` once
/// finished, `None` while its length is not known.
#[allow(clippy::cast_precision_loss)]
fn fraction_of(progress: &EditionProgress) -> Option<f64> {
    if progress.is_finished {
        return Some(1.0);
    }
    let duration = progress.duration.map(PlaybackMs::get).filter(|ms| *ms > 0)?;
    // Lengths are at most sixty days, which an `f64` holds exactly.
    Some((progress.position.get() as f64 / duration as f64).clamp(0.0, 1.0))
}

impl LibraryStore {
    /// What `user_id` has recorded about `work_id`, to compare with after
    /// a write ([`Self::publish_personal_changes`]).
    ///
    /// # Errors
    ///
    /// Returns the read error.
    #[doc(hidden)]
    pub async fn personal_state(&self, user_id: i64, work_id: &str) -> Result<PersonalState> {
        let state = user_title_state::Entity::find_by_id((user_id, work_id.to_owned()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        let review = user_reviews::Entity::find_by_id((user_id, work_id.to_owned()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(PersonalState::of(state, review))
    }

    /// Publishes one event for each thing about `user_id` and `work_id`
    /// that differs from `before`, after the write that changed it.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `work_id` - The work.
    /// * `before` - The state read before the write.
    /// * `origin` - Who made the change.
    #[doc(hidden)]
    pub async fn publish_personal_changes(
        &self,
        user_id: i64,
        work_id: &str,
        before: &PersonalState,
        origin: ChangeOrigin<'_>,
    ) {
        let after = match self.personal_state(user_id, work_id).await {
            Ok(after) => after,
            Err(err) => {
                tracing::warn!(work = %work_id, error = %err, "could not read what a patron changed");
                return;
            }
        };
        for (event_type, fields) in before.changes(&after) {
            self.publish_reading_event(event_type, user_id, Some(work_id), fields, origin)
                .await;
        }
    }

    /// Publishes a progress event about one edition, after the write it
    /// describes.
    ///
    /// # Arguments
    ///
    /// * `event` - Which event.
    /// * `progress` - The patron's progress after the write.
    /// * `work_id` - The edition's work.
    /// * `session_id` - The play session, when the write came from one.
    /// * `origin` - Who made the change.
    pub async fn publish_progress_event(
        &self,
        event: ProgressEvent,
        progress: &EditionProgress,
        work_id: Option<&str>,
        session_id: Option<&str>,
        origin: ChangeOrigin<'_>,
    ) {
        let media_kind = match editions::Entity::find_by_id(progress.edition_id.clone())
            .one(self.db())
            .await
        {
            Ok(edition) => edition.map(|e| e.media_kind),
            Err(err) => {
                tracing::warn!(edition = %progress.edition_id, error = %err, "could not read an edition's media kind");
                None
            }
        };
        let fields = progress_fields(
            Some(progress),
            media_kind.as_deref(),
            session_id,
            fraction_of(progress),
        );
        self.publish_reading_event(event.as_str(), progress.user_id, work_id, fields, origin)
            .await;
    }

    /// Publishes `reading_status_changed` when the write stamped `now`
    /// moved the work to another shelf, as finishing a book does.
    pub(super) async fn publish_shelf_moved_at(
        &self,
        user_id: i64,
        work_id: &str,
        now: &str,
        origin: ChangeOrigin<'_>,
    ) {
        match user_title_state::Entity::find_by_id((user_id, work_id.to_owned()))
            .one(self.db())
            .await
        {
            Ok(Some(row)) if row.reading_status_changed_at.as_deref() == Some(now) => {
                self.publish_reading_event(
                    crate::READING_STATUS_CHANGED,
                    user_id,
                    Some(work_id),
                    reading_fields(&[row.reading_status, row.started_on, row.finished_on]),
                    origin,
                )
                .await;
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(work = %work_id, error = %err, "could not read a patron's shelf");
            }
        }
    }

    /// Publishes one event about a patron's reading: `fields` with
    /// `userId`, `workId`, `origin` and `originPlugin` added. One patron's
    /// events about one work are delivered in order.
    async fn publish_reading_event(
        &self,
        event_type: &'static str,
        user_id: i64,
        work_id: Option<&str>,
        mut fields: serde_json::Value,
        origin: ChangeOrigin<'_>,
    ) {
        let key = match work_id {
            Some(work_id) => format!("{user_id}:{work_id}"),
            None => format!("{user_id}:{}", fields["editionId"].as_str().unwrap_or("-")),
        };
        fields["userId"] = user_id.into();
        fields["workId"] = work_id.into();
        fields["origin"] = origin.as_str().into();
        fields["originPlugin"] = origin.plugin_key().into();
        let spec = PublishDomainEventSpec {
            event_type: event_type.into(),
            schema_version: 1,
            correlation_id: fields["sessionId"].as_str().unwrap_or(&key).to_owned(),
            // Each write is its own change: a book can be started, rated
            // and finished many times.
            dedup_key: format!("{event_type}:{key}:{}", uuid::Uuid::new_v4()),
            payload: fields.to_string(),
            ordering_key: key,
            ..PublishDomainEventSpec::default()
        };
        if let Err(err) = self.publish_domain_event(spec).await {
            tracing::warn!(event = event_type, error = %err, "could not publish a reading event");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The event types that turn `before` into `after`.
    fn types(before: &PersonalState, after: &PersonalState) -> Vec<&'static str> {
        before.changes(after).into_iter().map(|(t, _)| t).collect()
    }

    /// Only what differs is reported, and clearing is its own event.
    #[test]
    fn each_difference_is_one_event() {
        let blank = PersonalState::default();
        let full = PersonalState {
            finished: true,
            ratings: [Some(4.5), None, None],
            reading: [Some("read".into()), None, None],
            review: Some((None, "Good".into(), false)),
        };
        assert!(types(&full, &full).is_empty());
        assert_eq!(
            types(&blank, &full),
            [
                crate::PROGRESS_FINISHED,
                crate::READING_STATUS_CHANGED,
                crate::RATING_SAVED,
                crate::REVIEW_SAVED,
            ]
        );
        assert_eq!(
            types(&full, &blank),
            [
                crate::PROGRESS_UPDATED,
                crate::READING_STATUS_CHANGED,
                crate::RATING_REMOVED,
                crate::REVIEW_REMOVED,
            ]
        );
        // The payload of a review never carries its text.
        let saved = blank.changes(&full).pop().expect("a review");
        assert_eq!(saved.1, serde_json::json!({}));
    }
}
