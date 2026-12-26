//! What a list shows beside a page-index row: the work's narrators and
//! stores, from its filter values, and how far one listener is in it.
//!
//! The page index stays one table to page; these are read by id, for the
//! works of the page a list shows.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sea_orm::sea_query::{Expr, ExprTrait as _, Query};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter};

use super::library_index::{played_works_subquery, reported_works_subquery, WorkFacet};
use super::library_model::{find_chunked, find_chunked_paged};
use super::playback::PlaybackMs;
use super::{parse_dt, parse_dt_opt, LibraryStore};
use crate::entities::{
    editions, expressions, library_work_facets, listening_progress, edition_progress,
    portal_identities, user_title_state, works,
};
use crate::error::Result;

/// The names a list shows for one work beside its page-index row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkRowNames {
    /// Narrators of the recordings the library holds, by name.
    pub narrators: Vec<String>,
    /// Plugin keys of the storefronts the work is held through.
    pub sources: Vec<String>,
}

/// How far one listener is in one work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkListening {
    /// Whether they finished the work: marked so here, or last reported so
    /// by a listening sync and not marked unfinished since.
    pub is_finished: bool,
    /// Whether they have played any of it, here or in an app a listening
    /// sync reads.
    pub is_started: bool,
    /// Whether they have a position in one of its editions here, held or
    /// not. Without one, `is_started` is all from other players or marks,
    /// which name no recording.
    pub played_here: bool,
    /// Where they are in the edition they last played, unless they reached
    /// its end or marked the work finished since.
    pub position: Option<PlaybackMs>,
    /// The whole runtime of the edition they last played, once a player
    /// reported it.
    pub duration: Option<PlaybackMs>,
}

/// Seconds a listening sync reported, as milliseconds; `None` for a value
/// that is no length of time.
fn reported_ms(seconds: Option<f64>) -> Option<PlaybackMs> {
    let seconds = seconds.filter(|s| s.is_finite() && *s >= 0.0)?;
    std::time::Duration::try_from_secs_f64(seconds)
        .ok()
        .and_then(|length| u64::try_from(length.as_millis()).ok())
        .and_then(PlaybackMs::new)
}

impl LibraryStore {
    /// The narrators and stores of `work_ids`, from the page index's filter
    /// values.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Top-level works, such as one page of the index.
    ///
    /// # Returns
    ///
    /// The names by work id; a work with neither is left out.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`](crate::error::LibraryError::Orm) when a
    /// read fails.
    pub async fn work_row_names(
        &self,
        work_ids: &[String],
    ) -> Result<HashMap<String, WorkRowNames>> {
        use library_work_facets::Column as F;
        let shown = [WorkFacet::Narrator.as_str(), WorkFacet::Source.as_str()];
        let rows = find_chunked_paged::<library_work_facets::Entity, _>(
            self,
            work_ids,
            &[F::WorkId, F::Facet, F::Key],
            |part| {
                library_work_facets::Entity::find()
                    .filter(F::WorkId.is_in(part.iter().cloned()))
                    .filter(F::Facet.is_in(shown))
            },
        )
        .await?;
        let mut names: HashMap<String, WorkRowNames> = HashMap::new();
        for row in rows {
            let entry = names.entry(row.work_id).or_default();
            if row.facet == WorkFacet::Source.as_str() {
                entry.sources.push(row.value);
            } else {
                entry.narrators.push(row.value);
            }
        }
        Ok(names)
    }

    /// How far one listener is in each of `work_ids`.
    ///
    /// The position is the one of the edition they last played here; for a
    /// work they only played elsewhere, the last one a listening sync
    /// reported. A position from before they marked the work finished no
    /// longer counts, so a work finished by hand has none until it is
    /// played again. A podcast's episodes are works of their own, so a show
    /// is started once any of them is, but takes no position and no
    /// finished flag from them.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The listener (`users.id`).
    /// * `work_ids` - Top-level works, such as one page of the index.
    ///
    /// # Returns
    ///
    /// Their state by work id; a work they have none of is left out.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`](crate::error::LibraryError::Orm) when a
    /// read fails.
    pub async fn work_listening(
        &self,
        user_id: i64,
        work_ids: &[String],
    ) -> Result<HashMap<String, WorkListening>> {
        let (marks, played, reported, started) = tokio::try_join!(
            find_chunked::<user_title_state::Entity, _>(self, work_ids, |part| {
                user_title_state::Entity::find()
                    .filter(user_title_state::Column::UserId.eq(user_id))
                    .filter(user_title_state::Column::WorkId.is_in(part.iter().cloned()))
            }),
            self.played_editions_of_works(user_id, work_ids),
            find_chunked_paged::<listening_progress::Entity, _>(
                self,
                work_ids,
                &[listening_progress::Column::Id],
                |part| {
                    let identities = Query::select()
                        .column(portal_identities::Column::Id)
                        .from(portal_identities::Entity)
                        .and_where(portal_identities::Column::UserId.eq(user_id))
                        .to_owned();
                    listening_progress::Entity::find()
                        .filter(listening_progress::Column::IdentityId.in_subquery(identities))
                        .filter(listening_progress::Column::WorkId.is_in(part.iter().cloned()))
                },
            ),
            // The page index's rule for a started work, which counts an
            // episode for its show.
            find_chunked::<works::Entity, _>(self, work_ids, |part| {
                let heard = Condition::any()
                    .add(works::Column::Id.in_subquery(played_works_subquery(user_id, false)))
                    .add(works::Column::Id.in_subquery(reported_works_subquery(user_id, false)));
                works::Entity::find()
                    .filter(works::Column::Id.is_in(part.iter().cloned()))
                    .filter(heard)
            }),
        )?;
        let mut state: HashMap<String, WorkListening> = HashMap::new();
        for work in started {
            state.entry(work.id).or_default().is_started = true;
        }
        let mut finished_at: HashMap<String, Option<DateTime<Utc>>> = HashMap::new();
        let mut unmarked_at: HashMap<String, DateTime<Utc>> = HashMap::new();
        for row in marks {
            let at = parse_dt_opt(row.finished_changed_at.as_deref());
            if row.is_finished != 0 {
                state.entry(row.work_id.clone()).or_default().is_finished = true;
                finished_at.insert(row.work_id, at);
            } else if let Some(at) = at {
                unmarked_at.insert(row.work_id, at);
            }
        }
        // When a player last reported each work finished, unless the
        // listener marked it unfinished since. The page index's
        // `reported_finished_works_subquery` is the same rule.
        let mut reported_finish: HashMap<String, DateTime<Utc>> = HashMap::new();
        for row in reported.iter().filter(|row| row.is_finished != 0) {
            let at = parse_dt(row.last_listened_at.as_ref().unwrap_or(&row.updated_at));
            if unmarked_at.get(&row.work_id).is_some_and(|unmarked| *unmarked >= at) {
                continue;
            }
            state.entry(row.work_id.clone()).or_default().is_finished = true;
            let latest = reported_finish.entry(row.work_id.clone()).or_insert(at);
            *latest = std::cmp::max(at, *latest);
        }
        // Whether an unfinished position from `heard_at` is from before the
        // work was finished; `undated` is the answer for a finish with no
        // stored time. The page index's `finished_since` is the same rule.
        let finished_since = |work_id: &str, heard_at: &str, undated: bool| {
            let heard_at = parse_dt(heard_at);
            let marked = finished_at
                .get(work_id)
                .is_some_and(|marked| marked.map_or(undated, |marked| marked >= heard_at));
            marked || reported_finish.get(work_id).is_some_and(|at| *at >= heard_at)
        };
        // Oldest first, so the newest of a work's rows settles its place. A
        // report without a time counts from when it arrived, as above.
        let mut reported = reported;
        reported.sort_by_cached_key(|row| {
            (
                parse_dt(row.last_listened_at.as_ref().unwrap_or(&row.updated_at)),
                row.id,
            )
        });
        for row in reported {
            let heard = row.is_finished != 0
                || row.progress.is_some_and(|share| share > 0.0)
                || row.current_time_seconds.is_some_and(|at| at > 0.0);
            if !heard {
                continue;
            }
            let heard_at = row.last_listened_at.as_ref().unwrap_or(&row.updated_at);
            let ended = row.is_finished == 0 && finished_since(&row.work_id, heard_at, true);
            let entry = state.entry(row.work_id).or_default();
            if ended {
                continue;
            }
            entry.position = reported_ms(row.current_time_seconds).filter(|_| row.is_finished == 0);
            entry.duration = reported_ms(row.duration_seconds);
        }
        for (work_id, row) in played {
            let heard_at = row.position_changed_at.as_ref().unwrap_or(&row.updated_at);
            let ended = row.is_finished == 0 && finished_since(&work_id, heard_at, false);
            let entry = state.entry(work_id).or_default();
            entry.played_here = true;
            if ended {
                continue;
            }
            entry.position =
                (row.is_finished == 0).then(|| PlaybackMs::from_stored(row.position_ms));
            entry.duration = row.duration_ms.map(PlaybackMs::from_stored);
        }
        Ok(state)
    }

    /// The listener's positions in editions of `work_ids`, with the work
    /// each edition realises, least recently played first.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Orm`](crate::error::LibraryError::Orm) when a
    /// read fails.
    async fn played_editions_of_works(
        &self,
        user_id: i64,
        work_ids: &[String],
    ) -> Result<Vec<(String, edition_progress::Model)>> {
        use edition_progress::Column as P;
        let mut rows = find_chunked_paged::<edition_progress::Entity, _>(
            self,
            work_ids,
            &[P::EditionId],
            |part| {
                let editions = Query::select()
                    .column((editions::Entity, editions::Column::Id))
                    .from(editions::Entity)
                    .inner_join(
                        expressions::Entity,
                        Expr::col((expressions::Entity, expressions::Column::Id))
                            .equals((editions::Entity, editions::Column::ExpressionId)),
                    )
                    .and_where(
                        Expr::col((expressions::Entity, expressions::Column::WorkId))
                            .is_in(part.iter().cloned()),
                    )
                    .to_owned();
                edition_progress::Entity::find()
                    .filter(P::UserId.eq(user_id))
                    .filter(P::EditionId.in_subquery(editions))
            },
        )
        .await?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        rows.sort_by(|a, b| {
            (&a.updated_at, &a.edition_id).cmp(&(&b.updated_at, &b.edition_id))
        });
        let edition_ids: Vec<String> = rows.iter().map(|row| row.edition_id.clone()).collect();
        let editions = find_chunked::<editions::Entity, _>(self, &edition_ids, |part| {
            editions::Entity::find().filter(editions::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        let mut expression_ids: Vec<String> =
            editions.iter().map(|e| e.expression_id.clone()).collect();
        expression_ids.sort_unstable();
        expression_ids.dedup();
        let works: HashMap<String, String> =
            find_chunked::<expressions::Entity, _>(self, &expression_ids, |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|expression| (expression.id, expression.work_id))
            .collect();
        let work_of: HashMap<String, String> = editions
            .into_iter()
            .filter_map(|e| Some((e.id, works.get(&e.expression_id)?.clone())))
            .collect();
        Ok(rows
            .into_iter()
            .filter_map(|row| Some((work_of.get(&row.edition_id)?.clone(), row)))
            .collect())
    }
}
