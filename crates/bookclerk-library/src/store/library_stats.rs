//! What the library holds, counted for its stats: every held work a patron
//! may see with the few facts the page adds up, what is known of works'
//! people and genres, how far each series is complete, and how patrons
//! rated.
//!
//! The reads answer rows, not totals, wherever the page needs more than
//! one total of them; the counting is done by the caller.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use sea_orm::sea_query::{Expr, ExprTrait as _};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::entity_pages::held_recordings;
use super::library_index::{held_works_in_scope, WorkFacet, WorkScope};
use super::library_model::find_chunked_paged;
use super::playback::PlaybackMs;
use super::series_books::of_held_recordings;
use super::{parse_dt, LibraryStore};
use crate::entities::{
    editions, expressions, library_work_facets, library_work_rows, playback_furthest,
    edition_progress,
    playback_sessions, series_entries, user_reviews, user_title_state,
};
use crate::error::{LibraryError, Result};
use crate::store_support::paging::{in_chunk, read_shrinking_with_tail, result_page};
use crate::store_support::read_paged;

/// One held work, as far as the stats count it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfWork {
    /// The work.
    pub work_id: String,
    /// RFC 3339 time of its newest holding.
    pub added_at: String,
    /// Runtime in minutes of its longest held edition, when known.
    pub length_minutes: Option<u64>,
    /// The year its first edition came out, when one says.
    pub published_year: Option<i32>,
}

/// One value a work has in the page index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkFacetValue {
    /// The work.
    pub work_id: String,
    /// The facet's key for the value (a genre's concept id).
    pub key: String,
    /// The value as shown.
    pub value: String,
}

/// The stars one patron gave one work. They are the patron's own: a reader
/// is told a mean of several, never one.
#[derive(Debug, Clone, PartialEq)]
pub struct PatronRating {
    /// The patron (`users.id`).
    pub user_id: i64,
    /// The work.
    pub work_id: String,
    /// Their overall rating, more than 0 and at most 5.
    pub rating: f64,
}

/// A session somebody is listening in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayingNow {
    /// The patron (`users.id`).
    pub user_id: i64,
    /// The edition that plays.
    pub edition_id: String,
    /// Where they are on its timeline.
    pub position: PlaybackMs,
    /// The language of that timeline, when the files have several.
    pub language: Option<String>,
    /// RFC 3339 time the player last reported.
    pub reported_at: String,
}

/// How far one patron has heard in one edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FurthestPlace {
    /// The patron (`users.id`).
    pub user_id: i64,
    /// The edition.
    pub edition_id: String,
    /// The furthest place they heard.
    pub furthest: PlaybackMs,
    /// The runtime their player reported of that recording, when it did.
    pub duration: Option<PlaybackMs>,
    /// Whether they finished the edition.
    pub is_finished: bool,
    /// When they got that far.
    pub heard_at: DateTime<Utc>,
}

/// A written review, without what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedWork {
    /// The patron (`users.id`) who wrote it.
    pub user_id: i64,
    /// The work it is about.
    pub work_id: String,
    /// When its text last changed.
    pub written_at: DateTime<Utc>,
}

/// One held work before its year is known.
#[derive(Debug, sea_orm::FromQueryResult)]
struct ShelfRow {
    /// The work.
    key: String,
    /// When its newest holding came.
    added_at: String,
    /// Its minutes; 0 when unknown.
    length_minutes: i64,
}

/// The first publication of one work.
#[derive(Debug, sea_orm::FromQueryResult)]
struct PublishedRow {
    /// The work.
    key: String,
    /// The earliest date an edition carries.
    published_at: String,
}

/// How many entries of one series a read counted.
#[derive(Debug, sea_orm::FromQueryResult)]
struct EntryCount {
    /// The series.
    key: String,
    /// How many there are.
    entries: i64,
}

/// A row that is read in the order of one text column.
pub(super) trait Keyed: sea_orm::FromQueryResult + Send + Sync {
    /// The column's value.
    fn key(&self) -> &str;
}

impl Keyed for ShelfRow {
    fn key(&self) -> &str {
        &self.key
    }
}

impl Keyed for PublishedRow {
    fn key(&self) -> &str {
        &self.key
    }
}

impl Keyed for EntryCount {
    fn key(&self) -> &str {
        &self.key
    }
}

/// The year a stored date names, for one a library could hold.
fn year_of(date: &str) -> Option<i32> {
    let year: i32 = date.get(..4)?.parse().ok()?;
    (1000..=9999).contains(&year).then_some(year)
}

impl LibraryStore {
    /// Reads every row of `select` in the order of `key`, a page at a time.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub(super) async fn read_by_key<E, T>(
        &self,
        select: sea_orm::Select<E>,
        key: E::Column,
    ) -> Result<Vec<T>>
    where
        E: EntityTrait,
        T: Keyed,
    {
        let select = select.order_by_asc(key);
        read_shrinking_with_tail(
            u64::try_from(result_page(self)).unwrap_or(1),
            None,
            |_, last: Option<&T>, n| {
                let mut select = select.clone();
                if let Some(last) = last {
                    select = select.filter(key.gt(last.key()));
                }
                async move {
                    select
                        .limit(n)
                        .into_model::<T>()
                        .all(self.db())
                        .await
                        .map_err(LibraryError::Orm)
                }
            },
        )
        .await
    }

    /// Every held work inside a patron scope, by id.
    ///
    /// # Arguments
    ///
    /// * `scope` - What the reader may see; `None` for all of it.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn shelf_works(&self, scope: Option<&WorkScope>) -> Result<Vec<ShelfWork>> {
        use library_work_rows::Column as C;
        self.ensure_scope_keys(scope).await?;
        let rows: Vec<ShelfRow> = self
            .read_by_key(
                library_work_rows::Entity::find()
                    .select_only()
                    .column_as(C::WorkId, "key")
                    .column(C::AddedAt)
                    .column(C::LengthMinutes)
                    .filter(C::WorkId.in_subquery(held_works_in_scope(scope, None))),
                C::WorkId,
            )
            .await?;
        // The date is text that sorts by time; a work has as many as its
        // editions.
        let published: BTreeMap<String, String> = self
            .read_by_key::<_, PublishedRow>(
                expressions::Entity::find()
                    .select_only()
                    .column_as(expressions::Column::WorkId, "key")
                    .column_as(editions::Column::PublishedAt.min(), "published_at")
                    .join(
                        sea_orm::JoinType::InnerJoin,
                        expressions::Entity::belongs_to(editions::Entity)
                            .from(expressions::Column::Id)
                            .to(editions::Column::ExpressionId)
                            .into(),
                    )
                    .filter(expressions::Column::WorkId.in_subquery(held_works_in_scope(scope, None)))
                    .filter(editions::Column::PublishedAt.is_not_null())
                    .filter(editions::Column::PublishedAt.ne(""))
                    .group_by(expressions::Column::WorkId),
                expressions::Column::WorkId,
            )
            .await?
            .into_iter()
            .map(|row| (row.key, row.published_at))
            .collect();
        Ok(rows
            .into_iter()
            .map(|row| ShelfWork {
                published_year: published.get(&row.key).and_then(|date| year_of(date)),
                length_minutes: u64::try_from(row.length_minutes)
                    .ok()
                    .filter(|minutes| *minutes > 0),
                added_at: row.added_at,
                work_id: row.key,
            })
            .collect())
    }

    /// What works have in one facet of the page index.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - The works, each once.
    /// * `facet` - The facet.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn facet_values_of_works(
        &self,
        work_ids: &[String],
        facet: WorkFacet,
    ) -> Result<Vec<WorkFacetValue>> {
        use library_work_facets::Column as F;
        Ok(
            find_chunked_paged(self, work_ids, &[F::WorkId, F::Key], |chunk| {
                library_work_facets::Entity::find()
                    .filter(F::Facet.eq(facet.as_str()))
                    .filter(F::WorkId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| WorkFacetValue {
                work_id: row.work_id,
                key: row.key,
                value: row.value,
            })
            .collect(),
        )
    }

    /// The series the library may hold some books of but not all, those that
    /// lack fewest entries first: it holds only some of the entries, or all
    /// of them in more than one kind of recording, so that no one kind need
    /// be whole.
    ///
    /// Entries are not books: two of them can be one book
    /// ([`super::SeriesBooks::count`]), so a series here may prove complete.
    ///
    /// # Arguments
    ///
    /// * `scope` - What the reader may see; `None` for all of it. Only
    ///   works inside it count as held.
    ///
    /// # Returns
    ///
    /// The series' ids.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn series_begun(&self, scope: Option<&WorkScope>) -> Result<Vec<String>> {
        use series_entries::Column as S;
        self.ensure_scope_keys(scope).await?;
        let counted = || {
            series_entries::Entity::find()
                .select_only()
                .column_as(S::SeriesId, "key")
                .column_as(S::WorkId.count(), "entries")
                .group_by(S::SeriesId)
        };
        let held: Vec<EntryCount> = self
            .read_by_key(
                counted()
                    .filter(S::WorkId.in_subquery(held_works_in_scope(scope, None)))
                    .filter(of_held_recordings()),
                S::SeriesId,
            )
            .await?;
        let known: BTreeMap<String, i64> = self
            .read_by_key::<_, EntryCount>(
                counted().having(Expr::col(S::WorkId).count().gt(1)),
                S::SeriesId,
            )
            .await?
            .into_iter()
            .map(|row| (row.key, row.entries))
            .collect();
        let mixed: BTreeSet<String> = self
            .series_held_in_several_kinds()
            .await?
            .into_iter()
            .collect();
        let mut begun: Vec<(i64, i64, String)> = held
            .into_iter()
            .filter_map(|row| {
                let known = *known.get(&row.key)?;
                // One held in several kinds may lack a book in each of them.
                let lacks =
                    std::cmp::max(known - row.entries, i64::from(mixed.contains(&row.key)));
                (lacks > 0).then_some((lacks, -row.entries, row.key))
            })
            .collect();
        begun.sort();
        Ok(begun.into_iter().map(|(_, _, id)| id).collect())
    }

    /// The series whose held recordings are not all of one kind, length and
    /// language, the parts of a [`super::RecordingTrack`].
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn series_held_in_several_kinds(&self) -> Result<Vec<String>> {
        use expressions::Column as X;
        use series_entries::Column as S;
        let column = |column: X| Expr::col((expressions::Entity, column));
        let abridged =
            || Expr::expr(Expr::case(column(X::Abridgement).eq("abridged"), 1).finally(0));
        let differs = Condition::any()
            .add(column(X::Kind).min().ne(column(X::Kind).max()))
            .add(column(X::Language).min().ne(column(X::Language).max()))
            .add(abridged().min().ne(abridged().max()));
        Ok(self
            .read_by_key::<_, EntryCount>(
                series_entries::Entity::find()
                    .select_only()
                    .column_as(S::SeriesId, "key")
                    .column_as(S::WorkId.count(), "entries")
                    .join(
                        sea_orm::JoinType::InnerJoin,
                        series_entries::Entity::belongs_to(expressions::Entity)
                            .from(S::WorkId)
                            .to(X::WorkId)
                            .into(),
                    )
                    .filter(X::Id.in_subquery(held_recordings()))
                    .group_by(S::SeriesId)
                    .having(differs),
                S::SeriesId,
            )
            .await?
            .into_iter()
            .map(|row| row.key)
            .collect())
    }

    /// The sessions patrons are listening in now, the latest of each.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose sessions; none for an empty list.
    /// * `opened_after` - Sessions opened before this are not looked at.
    /// * `reported_after` - A session counts while it is open and its player
    ///   has reported since this.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn playing_now(
        &self,
        users: &[i64],
        opened_after: DateTime<Utc>,
        reported_after: DateTime<Utc>,
    ) -> Result<Vec<PlayingNow>> {
        use playback_sessions::Column as P;
        let mut latest: BTreeMap<i64, PlayingNow> = BTreeMap::new();
        for part in users.chunks(in_chunk(self, 8)) {
            let rows = read_paged(
                self,
                playback_sessions::Entity::find()
                    .filter(P::UserId.is_in(part.iter().copied()))
                    .filter(P::StartedAt.gte(opened_after.to_rfc3339()))
                    .filter(P::UpdatedAt.gte(reported_after.to_rfc3339()))
                    .filter(P::ClosedAt.is_null()),
                None,
            )
            .await?;
            for row in rows {
                let session = PlayingNow {
                    user_id: row.user_id,
                    edition_id: row.edition_id,
                    position: PlaybackMs::new(u64::try_from(row.position_ms).unwrap_or(0))
                        .unwrap_or_default(),
                    language: Some(row.language).filter(|language| !language.is_empty()),
                    reported_at: row.updated_at,
                };
                let newer = latest
                    .get(&session.user_id)
                    .is_none_or(|known| known.reported_at < session.reported_at);
                if newer {
                    latest.insert(session.user_id, session);
                }
            }
        }
        Ok(latest.into_values().collect())
    }

    /// The reviews patrons wrote or changed since `since`. Stars without
    /// words are no review.
    ///
    /// Who hides their reviews, and the library-wide switch, are the
    /// caller's to check.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose reviews; none for an empty list.
    /// * `since` - The oldest change of a text to include.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn reviews_since(
        &self,
        users: &[i64],
        since: DateTime<Utc>,
    ) -> Result<Vec<ReviewedWork>> {
        use user_reviews::Column as R;
        let mut reviews = Vec::new();
        for part in users.chunks(in_chunk(self, 8)) {
            // A row is never written before its text changes.
            let rows = read_paged(
                self,
                user_reviews::Entity::find()
                    .filter(R::UserId.is_in(part.iter().copied()))
                    .filter(R::UpdatedAt.gte(since.to_rfc3339())),
                None,
            )
            .await?;
            reviews.extend(rows.into_iter().map(|row| ReviewedWork {
                user_id: row.user_id,
                written_at: parse_dt(row.changed_at.as_deref().unwrap_or(&row.updated_at)),
                work_id: row.work_id,
            }));
        }
        reviews.retain(|review| review.written_at >= since);
        Ok(reviews)
    }

    /// How far patrons have heard in every edition they got further in since
    /// `since`: in each, the language they were last heard in.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose places; none for an empty list.
    /// * `since` - The oldest advance to include.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn places_since(
        &self,
        users: &[i64],
        since: DateTime<Utc>,
    ) -> Result<Vec<FurthestPlace>> {
        use playback_furthest::Column as F;
        use edition_progress::Column as P;
        let mut furthest: BTreeMap<(i64, String), playback_furthest::Model> = BTreeMap::new();
        for part in users.chunks(in_chunk(self, 8)) {
            let rows = read_paged(
                self,
                playback_furthest::Entity::find()
                    .filter(F::UserId.is_in(part.iter().copied()))
                    .filter(F::UpdatedAt.gte(since.to_rfc3339())),
                None,
            )
            .await?;
            for row in rows {
                let key = (row.user_id, row.edition_id.clone());
                let newer = furthest
                    .get(&key)
                    .is_none_or(|known| known.updated_at < row.updated_at);
                if newer {
                    furthest.insert(key, row);
                }
            }
        }
        let editions: BTreeSet<&String> = furthest.keys().map(|(_, edition)| edition).collect();
        let editions: Vec<String> = editions.into_iter().cloned().collect();
        let progress: BTreeMap<(i64, String), edition_progress::Model> =
            find_chunked_paged(self, &editions, &[P::EditionId, P::UserId], |chunk| {
                edition_progress::Entity::find()
                    .filter(P::EditionId.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| ((row.user_id, row.edition_id.clone()), row))
            .collect();
        Ok(furthest
            .into_iter()
            .map(|(key, row)| {
                let progress = progress.get(&key);
                FurthestPlace {
                    furthest: PlaybackMs::from_stored(row.furthest_ms),
                    // The runtime is of the recording the position is in.
                    duration: progress
                        .filter(|progress| {
                            progress.language == row.language
                        })
                        .and_then(|progress| progress.duration_ms)
                        .map(PlaybackMs::from_stored),
                    is_finished: progress.is_some_and(|progress| progress.is_finished != 0),
                    heard_at: super::parse_dt(&row.updated_at),
                    user_id: key.0,
                    edition_id: key.1,
                }
            })
            .collect())
    }

    /// The overall ratings patrons gave.
    ///
    /// # Arguments
    ///
    /// * `users` - Whose ratings; none for an empty list.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn ratings_by(&self, users: &[i64]) -> Result<Vec<PatronRating>> {
        use user_title_state::Column as T;
        let users: BTreeSet<i64> = users.iter().copied().collect();
        let users: Vec<i64> = users.into_iter().collect();
        let mut out = Vec::new();
        for part in users.chunks(in_chunk(self, 8)) {
            let rows = read_paged(
                self,
                user_title_state::Entity::find()
                    .filter(T::UserId.is_in(part.iter().copied()))
                    .filter(T::RatingOverall.gt(0.0)),
                None,
            )
            .await?;
            out.extend(rows.into_iter().filter_map(|row| {
                Some(PatronRating {
                    rating: row.rating_overall.filter(|rating| *rating <= 5.0)?,
                    user_id: row.user_id,
                    work_id: row.work_id,
                })
            }));
        }
        Ok(out)
    }
}
