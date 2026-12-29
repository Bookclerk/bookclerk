//! The events a change to one patron's reading publishes: progress,
//! reading status, ratings and reviews (`docs/plugins/abi.md`, *Reading
//! events*).
//!
//! Events are published after the write they describe, best effort: the
//! write stands when a publish fails. A write that can change several
//! things at once (the editor, a store sync, a record from a linked
//! library) takes a [`PersonalState`] first and publishes what differs
//! afterwards, so an event always reports a real change.

use std::collections::{BTreeMap, HashMap};

use chrono::{TimeDelta, Utc};
use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};

use super::event_outbox::prepare_publish_domain_event;
use super::library_model::find_chunked_by;
use super::playback::{EditionProgress, PlaybackMs, ProgressEvent};
use super::write_batches::WriteBatches;
use super::LibraryStore;
use crate::entities::{editions, user_reviews, user_title_state};
use crate::error::{LibraryError, Result};
use crate::models::PublishDomainEventSpec;
use crate::store_support::batch;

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

    /// Publishes one event about a patron's reading ([`reading_event`]).
    async fn publish_reading_event(
        &self,
        event_type: &'static str,
        user_id: i64,
        work_id: Option<&str>,
        fields: serde_json::Value,
        origin: ChangeOrigin<'_>,
    ) {
        let spec = reading_event(event_type, user_id, work_id, fields, origin);
        if let Err(err) = self.publish_domain_event(spec).await {
            tracing::warn!(event = event_type, error = %err, "could not publish a reading event");
        }
    }

    /// What `user_id` has recorded about each of `works`
    /// ([`Self::personal_state`]), read together. A work without a row is
    /// left out, which reads as the empty state.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub(super) async fn personal_states(
        &self,
        user_id: i64,
        works: &[String],
    ) -> Result<BTreeMap<String, PersonalState>> {
        let mut reviews: HashMap<String, user_reviews::Model> =
            find_chunked_by::<_, user_reviews::Entity, _>(self, works, 1, |part| {
                user_reviews::Entity::find()
                    .filter(user_reviews::Column::UserId.eq(user_id))
                    .filter(user_reviews::Column::WorkId.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| (row.work_id.clone(), row))
            .collect();
        let states = find_chunked_by::<_, user_title_state::Entity, _>(self, works, 1, |part| {
            user_title_state::Entity::find()
                .filter(user_title_state::Column::UserId.eq(user_id))
                .filter(user_title_state::Column::WorkId.is_in(part.iter().cloned()))
        })
        .await?;
        let mut out: BTreeMap<String, PersonalState> = BTreeMap::new();
        for state in states {
            let work_id = state.work_id.clone();
            let review = reviews.remove(&work_id);
            out.insert(work_id, PersonalState::of(Some(state), review));
        }
        for (work_id, review) in reviews {
            out.insert(work_id, PersonalState::of(None, Some(review)));
        }
        Ok(out)
    }

    /// Publishes what one write of several works and editions changed: a
    /// progress event for each edition in `moved`, and an event for each
    /// thing about a work of `before` that differs now. All of them go out
    /// in shared batches. Best effort: a failure is logged.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `moved` - The editions whose position was written, each with its
    ///   work.
    /// * `works` - The works written.
    /// * `before` - Their states before the write
    ///   ([`Self::personal_states`]).
    /// * `origin` - Who made the changes.
    pub(super) async fn publish_pulled(
        &self,
        user_id: i64,
        moved: &[(String, String)],
        works: &[String],
        before: &BTreeMap<String, PersonalState>,
        origin: ChangeOrigin<'_>,
    ) {
        let published = async {
            let mut events = self.moved_events(user_id, moved, origin).await?;
            let after = self.personal_states(user_id, works).await?;
            let empty = PersonalState::default();
            for work_id in works {
                let was = before.get(work_id).unwrap_or(&empty);
                let is = after.get(work_id).unwrap_or(&empty);
                for (event_type, fields) in was.changes(is) {
                    events.push(reading_event(
                        event_type,
                        user_id,
                        Some(work_id),
                        fields,
                        origin,
                    ));
                }
            }
            self.publish_reading_events(events).await
        };
        if let Err(err) = published.await {
            tracing::warn!(error = %err, "could not publish what a store sync changed");
        }
    }

    /// The `progress_updated` event of each edition in `moved` (edition and
    /// work), with the progress now stored for it.
    async fn moved_events(
        &self,
        user_id: i64,
        moved: &[(String, String)],
        origin: ChangeOrigin<'_>,
    ) -> Result<Vec<PublishDomainEventSpec>> {
        let ids: Vec<String> = moved.iter().map(|(edition, _)| edition.clone()).collect();
        let kinds: HashMap<String, String> =
            find_chunked_by::<_, editions::Entity, _>(self, &ids, 1, |part| {
                editions::Entity::find()
                    .filter(editions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| (row.id, row.media_kind))
            .collect();
        let progress = self.editions_progress(user_id, &ids).await?;
        Ok(moved
            .iter()
            .filter_map(|(edition_id, work_id)| {
                let progress = progress.get(edition_id)?;
                let fields = progress_fields(
                    Some(progress),
                    kinds.get(edition_id).map(String::as_str),
                    None,
                    fraction_of(progress),
                );
                Some(reading_event(
                    ProgressEvent::Updated.as_str(),
                    user_id,
                    Some(work_id),
                    fields,
                    origin,
                ))
            })
            .collect())
    }

    /// Adds `events` to the outbox in shared batches, in order.
    ///
    /// # Errors
    ///
    /// Returns the first write error; the batches before it stay published.
    async fn publish_reading_events(&self, events: Vec<PublishDomainEventSpec>) -> Result<()> {
        let mut batches = WriteBatches::new(self.db_capabilities(), "reading event");
        let mut full = Vec::new();
        let trace = crate::store::current_trace_parent();
        let mut stamp = Utc::now();
        for event in events {
            let event = prepare_publish_domain_event(event)?;
            // Readers and the dispatcher order by `created_at` first, so each
            // event is stamped after the one before it.
            stamp = Utc::now().max(stamp + TimeDelta::nanoseconds(1));
            let now = stamp.to_rfc3339();
            // Its key names this change alone, so no earlier row can hold
            // it; a batch sent twice finds its own and leaves it.
            full.extend(batches.push(batch::exec(
                "INSERT OR IGNORE INTO domain_events (\
                    id, event_type, schema_version, occurred_at, account_id, source, \
                    correlation_id, causation_id, dedup_key, payload, ordering_key, \
                    dispatch_state, created_at, wake_pending, trace_parent\
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, 1, ?)",
                vec![
                    batch::text(&event.id),
                    batch::text(&event.event_type),
                    batch::int(event.schema_version),
                    batch::text(&now),
                    batch::text(&event.account_id),
                    batch::text(&event.source),
                    batch::text(&event.correlation_id),
                    batch::text(&event.causation_id),
                    batch::text(&event.dedup_key),
                    batch::text(&event.payload),
                    batch::text(&event.ordering_key),
                    batch::text(&now),
                    batch::text(&trace),
                ],
            ))?);
        }
        full.extend(batches.finish());
        for statements in full {
            let operation_id = format!("reading-events-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }
}

/// One event about a patron's reading: `fields` with `userId`, `workId`,
/// `origin` and `originPlugin` added. One patron's events about one work are
/// delivered in order.
fn reading_event(
    event_type: &'static str,
    user_id: i64,
    work_id: Option<&str>,
    mut fields: serde_json::Value,
    origin: ChangeOrigin<'_>,
) -> PublishDomainEventSpec {
    let key = match work_id {
        Some(work_id) => format!("{user_id}:{work_id}"),
        None => format!("{user_id}:{}", fields["editionId"].as_str().unwrap_or("-")),
    };
    fields["userId"] = user_id.into();
    fields["workId"] = work_id.into();
    fields["origin"] = origin.as_str().into();
    fields["originPlugin"] = origin.plugin_key().into();
    PublishDomainEventSpec {
        event_type: event_type.into(),
        schema_version: 1,
        correlation_id: fields["sessionId"].as_str().unwrap_or(&key).to_owned(),
        // Each write is its own change: a book can be started, rated and
        // finished many times.
        dedup_key: format!("{event_type}:{key}:{}", uuid::Uuid::new_v4()),
        payload: fields.to_string(),
        ordering_key: key,
        ..PublishDomainEventSpec::default()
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
