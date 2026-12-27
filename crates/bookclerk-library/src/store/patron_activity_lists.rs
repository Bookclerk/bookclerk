//! What plugins look up through the `ACTIVITY` and `PATRONS` bindings: the
//! wishes, follows, progress, reading status, ratings and reviews of every
//! patron, and the patrons by name (`docs/adr/plugin-activity-bindings.md`).
//!
//! Pages are ordered by the book, series or person an entry is about, never
//! by patron, and a cursor names only that and how many of its entries came
//! before. So neither the order nor the cursor tells a plugin that may not
//! know who entries belong to anything about them.

use std::collections::{BTreeSet, HashMap};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use bookclerk_plugin_abi::activity::CheckedQuery;
use bookclerk_plugin_abi::{
    ActivityEntry, ActivityFollowKind, ActivityFollowRef, ActivityKind, ActivityPage, FollowEntry,
    PatronEntry, PatronPage, PluginError, ProgressEntry, RatingEntry, ReadingStatusEntry,
    ReviewEntry, WishEntry,
};
use sea_orm::sea_query::Query;
use sea_orm::{
    ColumnTrait as _, Condition, EntityTrait, FromQueryResult, QueryFilter as _, QueryOrder as _,
    QuerySelect as _, Select,
};

use super::follows::FollowKind;
use super::library_model::find_chunked;
use super::patron_activity::refusal;
use super::personal_merge::status_of;
use super::{parse_dt, DiscoverSubject, LibraryStore};
use crate::entities::{
    contributors, edition_progress, editions, expressions, patron_follows, portal_identities,
    series, title_requests, user_reviews, user_title_state, users,
};
use crate::error::{LibraryError, Result};
use crate::models::{ReadingShelf, RequestStatus, UserStatus};

/// Where a page of activity starts: the subject of the last entry given out
/// and how many entries about it were.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Position {
    /// The subject: one id, or a follow's kind and id. Empty at the start.
    keys: Vec<String>,
    /// How many of its entries came before.
    seen: u64,
}

impl Position {
    /// Reads a cursor of `width` keys.
    ///
    /// # Errors
    ///
    /// `invalid_cursor` for one this module did not write.
    pub(super) fn parse(cursor: Option<&str>, width: usize) -> std::result::Result<Self, PluginError> {
        let Some(cursor) = cursor else {
            return Ok(Self::default());
        };
        URL_SAFE_NO_PAD
            .decode(cursor)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<(u64, Vec<String>)>(&bytes).ok())
            .filter(|(seen, keys)| {
                keys.len() == width && *seen > 0 && *seen <= u64::from(u32::MAX)
            })
            .map(|(seen, keys)| Self { keys, seen })
            .ok_or_else(|| PluginError::invalid_cursor("unknown cursor"))
    }

    /// The position after `seen` entries about `keys`; `seen` is at least 1,
    /// or its cursor is refused.
    pub(super) fn at(keys: Vec<String>, seen: u64) -> Self {
        Self { keys, seen }
    }

    /// The first of its keys; `None` at the start.
    pub(super) fn first_key(&self) -> Option<&str> {
        self.keys.first().map(String::as_str)
    }

    /// How many entries about its keys came before.
    pub(super) fn seen(&self) -> u64 {
        self.seen
    }

    /// The cursor for the page after this position.
    pub(super) fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(serde_json::json!([self.seen, self.keys]).to_string())
    }
}

/// How a table's rows are put in the order of a page.
pub(super) struct PageOrder<E: EntityTrait, const N: usize> {
    /// The columns that name what a row is about.
    pub(super) keys: [E::Column; N],
    /// What orders the rows about one subject: times, which say nothing
    /// about whose they are. Empty when `keys` name one row.
    pub(super) ties: Vec<E::Column>,
}

/// Unix milliseconds of a stored time, 0 for one before the epoch.
pub(super) fn unix_ms(stored: &str) -> u64 {
    u64::try_from(parse_dt(stored).timestamp_millis()).unwrap_or(0)
}

/// A stored millisecond count, 0 for a negative one.
fn millis(stored: i64) -> u64 {
    u64::try_from(stored).unwrap_or(0)
}

impl LibraryStore {
    /// One page of `select` from `from`, in `order`, and the cursor of the
    /// next one.
    ///
    /// # Arguments
    ///
    /// * `select` - The rows, filtered.
    /// * `order` - What the rows are ordered by.
    /// * `from` - Where the page starts.
    /// * `limit` - Most rows to answer.
    /// * `key_of` - A row's values of the key columns.
    pub(super) async fn patron_activity_rows<E, const N: usize>(
        &self,
        select: Select<E>,
        order: PageOrder<E, N>,
        from: &Position,
        limit: u32,
        key_of: impl Fn(&E::Model) -> [String; N],
    ) -> Result<(Vec<E::Model>, Option<String>)>
    where
        E: EntityTrait,
        E::Model: FromQueryResult + Send,
    {
        let mut select = select;
        if from.keys.len() == N {
            // A row its keys name alone is never read again, so the page goes
            // on after it even when it no longer passes the filter. Rows that
            // share their keys go on at the same ones, after those seen.
            let unique = order.ties.is_empty();
            // (a, b) >= (x, y), written out: a > x, or a = x and b >= y.
            let mut at_or_after = Condition::any();
            for (last, key) in order.keys.iter().enumerate() {
                let mut part = Condition::all();
                for (column, value) in order.keys.iter().zip(&from.keys).take(last) {
                    part = part.add(column.eq(value.clone()));
                }
                let value = from.keys[last].clone();
                part = part.add(if last + 1 == N && !unique {
                    key.gte(value)
                } else {
                    key.gt(value)
                });
                at_or_after = at_or_after.add(part);
            }
            select = select.filter(at_or_after);
            if !unique {
                select = select.offset(from.seen);
            }
        }
        for column in order.keys.into_iter().chain(order.ties) {
            select = select.order_by_asc(column);
        }
        // One more row than asked tells whether there is another page.
        let cap = self.result_row_cap();
        let take = u64::from(limit).min(cap.saturating_sub(1)).max(1);
        let mut rows = select
            .limit(take.saturating_add(1).min(cap))
            .all(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        let take = usize::try_from(take).unwrap_or(usize::MAX);
        if rows.len() <= take {
            return Ok((rows, None));
        }
        rows.truncate(take);
        let next = rows.last().map(|last| {
            let keys = key_of(last);
            let here = rows.iter().filter(|row| key_of(row) == keys).count();
            let before = if from.keys == keys { from.seen } else { 0 };
            Position {
                keys: keys.to_vec(),
                seen: before.saturating_add(u64::try_from(here).unwrap_or(u64::MAX)),
            }
            .encode()
        });
        Ok((rows, next))
    }

    /// Answers a plugin's lookup of one kind of activity.
    ///
    /// The caller has checked that the operator approved reading the kind.
    ///
    /// # Arguments
    ///
    /// * `query` - The checked lookup.
    /// * `identity` - Whether the plugin may learn who entries belong to.
    ///
    /// # Returns
    ///
    /// The page; without `identity`, no entry names a patron.
    ///
    /// # Errors
    ///
    /// `forbidden` for a lookup of one patron without `identity`,
    /// `invalid_cursor` for a cursor this did not answer, and `unavailable`
    /// when the library cannot be read.
    pub async fn list_patron_activity(
        &self,
        query: &CheckedQuery<'_>,
        identity: bool,
    ) -> std::result::Result<ActivityPage, PluginError> {
        if query.patron.is_some() && !identity {
            return Err(PluginError::forbidden(
                "looking up one patron needs the scope that says who",
            ));
        }
        let width = match query.kind {
            ActivityKind::Follow => 2,
            ActivityKind::Wish
            | ActivityKind::Progress
            | ActivityKind::ReadingStatus
            | ActivityKind::Rating
            | ActivityKind::Review => 1,
        };
        let from = Position::parse(query.cursor, width)?;
        let page = match query.kind {
            ActivityKind::Wish => self.wish_entries(query, &from, identity).await,
            ActivityKind::Follow => self.follow_entries(query, &from, identity).await,
            ActivityKind::Progress => self.progress_entries(query, &from, identity).await,
            ActivityKind::ReadingStatus | ActivityKind::Rating => {
                self.title_state_entries(query, &from, identity).await
            }
            ActivityKind::Review => self.review_entries(query, &from, identity).await,
        };
        page.map_err(refusal)
    }

    /// A page of open wishes.
    async fn wish_entries(
        &self,
        query: &CheckedQuery<'_>,
        from: &Position,
        identity: bool,
    ) -> Result<ActivityPage> {
        use title_requests::Column as C;
        let mut select = title_requests::Entity::find()
            .filter(C::Status.eq(RequestStatus::Open.as_str()));
        if let Some(work) = query.work_id {
            select = select.filter(C::WorkId.eq(work));
        }
        if let Some(patron) = query.patron {
            select = select.filter(
                C::IdentityId.in_subquery(
                    Query::select()
                        .column(portal_identities::Column::Id)
                        .from(portal_identities::Entity)
                        .and_where(portal_identities::Column::UserId.eq(patron))
                        .to_owned(),
                ),
            );
        }
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::WorkId],
                    ties: vec![C::CreatedAt, C::Id],
                },
                from,
                query.limit,
                |row| [row.work_id.clone()],
            )
            .await?;
        let owners = if identity {
            self.users_of_identities(rows.iter().filter_map(|row| row.identity_id).collect())
                .await?
        } else {
            HashMap::new()
        };
        let entries = self
            .hydrate_requests(rows)
            .await?
            .into_iter()
            .map(|wish| {
                ActivityEntry::Wish(WishEntry {
                    patron_id: wish
                        .identity_id
                        .and_then(|id| owners.get(&id))
                        .map(i64::to_string),
                    created_at_unix_ms: u64::try_from(wish.created_at.timestamp_millis())
                        .unwrap_or(0),
                    work_id: wish.work_id,
                    edition_id: wish.edition_id,
                    title: wish.title,
                    authors: wish.authors,
                    asin: wish.asin,
                    isbn: wish.isbn,
                })
            })
            .collect();
        Ok(ActivityPage { entries, cursor })
    }

    /// The library user each portal identity belongs to.
    pub(super) async fn users_of_identities(&self, ids: BTreeSet<i64>) -> Result<HashMap<i64, i64>> {
        let ids: Vec<i64> = ids.into_iter().collect();
        Ok(
            super::library_model::find_chunked_by::<_, portal_identities::Entity, _>(
                self,
                &ids,
                1,
                |part| {
                    portal_identities::Entity::find()
                        .filter(portal_identities::Column::Id.is_in(part.iter().copied()))
                },
            )
            .await?
            .into_iter()
            .filter_map(|row| Some((row.id, row.user_id?)))
            .collect(),
        )
    }

    /// A page of follows. One whose series or person is gone is left out,
    /// so a page can hold fewer entries than asked.
    async fn follow_entries(
        &self,
        query: &CheckedQuery<'_>,
        from: &Position,
        identity: bool,
    ) -> Result<ActivityPage> {
        use patron_follows::Column as C;
        let mut select = patron_follows::Entity::find();
        if let Some(patron) = query.patron {
            select = select.filter(C::SubjectKey.eq(DiscoverSubject::User(patron).key()));
        }
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::EntityKind, C::EntityId],
                    ties: vec![C::CreatedAt],
                },
                from,
                query.limit,
                |row| [row.entity_kind.clone(), row.entity_id.clone()],
            )
            .await?;
        let mut named = self.follow_names(&rows).await?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(kind) = FollowKind::parse(&row.entity_kind) else {
                continue;
            };
            let key = (kind == FollowKind::Series, row.entity_id.clone());
            // An id that merged into another is not under its own name.
            if !named.contains_key(&key) {
                if let Some(entity) = self.resolve_followed(kind, &row.entity_id).await? {
                    named.insert(key.clone(), (entity.id, entity.name));
                }
            }
            let Some((id, name)) = named.get(&key).cloned() else {
                continue;
            };
            entries.push(ActivityEntry::Follow(FollowEntry {
                patron_id: match DiscoverSubject::parse(&row.subject_key) {
                    Some(DiscoverSubject::User(id)) if identity => Some(id.to_string()),
                    Some(
                        DiscoverSubject::User(_)
                        | DiscoverSubject::Operator
                        | DiscoverSubject::Portal(_),
                    )
                    | None => None,
                },
                follow: ActivityFollowRef {
                    kind: match kind {
                        FollowKind::Series => ActivityFollowKind::Series,
                        FollowKind::Author => ActivityFollowKind::Author,
                        FollowKind::Narrator => ActivityFollowKind::Narrator,
                    },
                    id,
                },
                name,
                created_at_unix_ms: unix_ms(&row.created_at),
            }));
        }
        Ok(ActivityPage { entries, cursor })
    }

    /// The ids and names of what `rows` follow, by whether it is a series
    /// and the id the follow is stored under.
    async fn follow_names(
        &self,
        rows: &[patron_follows::Model],
    ) -> Result<HashMap<(bool, String), (String, String)>> {
        let ids = |is_series: bool| -> Vec<String> {
            rows.iter()
                .filter(|row| {
                    (row.entity_kind == FollowKind::Series.as_str()) == is_series
                })
                .map(|row| row.entity_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        let mut named = HashMap::new();
        for row in find_chunked::<series::Entity, _>(self, &ids(true), |part| {
            series::Entity::find().filter(series::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        {
            named.insert((true, row.id.clone()), (row.id, row.name));
        }
        for row in find_chunked::<contributors::Entity, _>(self, &ids(false), |part| {
            contributors::Entity::find()
                .filter(contributors::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        {
            named.insert((false, row.id.clone()), (row.id, row.name));
        }
        Ok(named)
    }

    /// A page of positions, by edition.
    async fn progress_entries(
        &self,
        query: &CheckedQuery<'_>,
        from: &Position,
        identity: bool,
    ) -> Result<ActivityPage> {
        use edition_progress::Column as C;
        let mut select = edition_progress::Entity::find();
        if let Some(patron) = query.patron {
            select = select.filter(C::UserId.eq(patron));
        }
        if let Some(work) = query.work_id {
            let recordings = Query::select()
                .column(expressions::Column::Id)
                .from(expressions::Entity)
                .and_where(expressions::Column::WorkId.eq(work))
                .to_owned();
            select = select.filter(
                C::EditionId.in_subquery(
                    Query::select()
                        .column(editions::Column::Id)
                        .from(editions::Entity)
                        .and_where(editions::Column::ExpressionId.in_subquery(recordings))
                        .to_owned(),
                ),
            );
        }
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::EditionId],
                    ties: vec![C::StartedAt, C::UpdatedAt],
                },
                from,
                query.limit,
                |row| [row.edition_id.clone()],
            )
            .await?;
        let works = self
            .works_of_editions(rows.iter().map(|row| row.edition_id.clone()).collect())
            .await?;
        let entries = rows
            .into_iter()
            .map(|row| {
                ActivityEntry::Progress(ProgressEntry {
                    patron_id: identity.then(|| row.user_id.to_string()),
                    work_id: works.get(&row.edition_id).cloned(),
                    position_ms: millis(row.position_ms),
                    duration_ms: row.duration_ms.map(millis).filter(|ms| *ms > 0),
                    finished: row.is_finished != 0,
                    changed_at_unix_ms: unix_ms(
                        row.position_changed_at.as_ref().unwrap_or(&row.updated_at),
                    ),
                    edition_id: row.edition_id,
                })
            })
            .collect();
        Ok(ActivityPage { entries, cursor })
    }

    /// A page of shelves or of ratings, which one table holds.
    async fn title_state_entries(
        &self,
        query: &CheckedQuery<'_>,
        from: &Position,
        identity: bool,
    ) -> Result<ActivityPage> {
        use user_title_state::Column as C;
        let ratings = query.kind == ActivityKind::Rating;
        let recorded = if ratings {
            Condition::any()
                .add(C::RatingOverall.is_not_null())
                .add(C::RatingPerformance.is_not_null())
                .add(C::RatingStory.is_not_null())
        } else {
            Condition::any()
                .add(C::IsFinished.ne(0))
                .add(C::ReadingStatus.is_not_null())
                .add(C::StartedOn.is_not_null())
                .add(C::FinishedOn.is_not_null())
        };
        let mut select = user_title_state::Entity::find().filter(recorded);
        if let Some(patron) = query.patron {
            select = select.filter(C::UserId.eq(patron));
        }
        if let Some(work) = query.work_id {
            select = select.filter(C::WorkId.eq(work));
        }
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::WorkId],
                    ties: vec![C::UpdatedAt],
                },
                from,
                query.limit,
                |row| [row.work_id.clone()],
            )
            .await?;
        let entries = rows
            .into_iter()
            .map(|row| {
                let patron_id = identity.then(|| row.user_id.to_string());
                if ratings {
                    return ActivityEntry::Rating(RatingEntry {
                        patron_id,
                        overall: row.rating_overall,
                        performance: row.rating_performance,
                        story: row.rating_story,
                        changed_at_unix_ms: unix_ms(
                            row.ratings_changed_at.as_ref().unwrap_or(&row.updated_at),
                        ),
                        work_id: row.work_id,
                    });
                }
                let changed_at = [
                    &row.finished_changed_at,
                    &row.reading_status_changed_at,
                    &row.reading_dates_changed_at,
                ]
                .into_iter()
                .flatten()
                .map(|at| unix_ms(at))
                .max();
                ActivityEntry::ReadingStatus(ReadingStatusEntry {
                    patron_id,
                    status: status_of(
                        row.reading_status
                            .as_deref()
                            .and_then(ReadingShelf::parse),
                    ),
                    finished: row.is_finished != 0,
                    started_on: row.started_on,
                    finished_on: row.finished_on,
                    changed_at_unix_ms: changed_at.unwrap_or_else(|| unix_ms(&row.updated_at)),
                    work_id: row.work_id,
                })
            })
            .collect();
        Ok(ActivityPage { entries, cursor })
    }

    /// A page of which books were reviewed. The words are never read.
    async fn review_entries(
        &self,
        query: &CheckedQuery<'_>,
        from: &Position,
        identity: bool,
    ) -> Result<ActivityPage> {
        use user_reviews::Column as C;
        let mut select = user_reviews::Entity::find();
        if let Some(patron) = query.patron {
            select = select.filter(C::UserId.eq(patron));
        }
        if let Some(work) = query.work_id {
            select = select.filter(C::WorkId.eq(work));
        }
        let (rows, cursor) = self
            .patron_activity_rows(
                select,
                PageOrder {
                    keys: [C::WorkId],
                    ties: vec![C::UpdatedAt],
                },
                from,
                query.limit,
                |row| [row.work_id.clone()],
            )
            .await?;
        let entries = rows
            .into_iter()
            .map(|row| {
                ActivityEntry::Review(ReviewEntry {
                    patron_id: identity.then(|| row.user_id.to_string()),
                    changed_at_unix_ms: unix_ms(
                        row.changed_at.as_ref().unwrap_or(&row.updated_at),
                    ),
                    work_id: row.work_id,
                })
            })
            .collect();
        Ok(ActivityPage { entries, cursor })
    }

    /// The library's active patrons by name, in id order.
    ///
    /// # Arguments
    ///
    /// * `after` - The id the page before ended with.
    /// * `limit` - Most patrons to answer.
    ///
    /// # Errors
    ///
    /// `unavailable` when the library cannot be read.
    pub async fn list_patrons(
        &self,
        after: Option<i64>,
        limit: u32,
    ) -> std::result::Result<PatronPage, PluginError> {
        use users::Column as C;
        let cap = self.result_row_cap();
        let take = u64::from(limit).min(cap.saturating_sub(1)).max(1);
        let mut rows = users::Entity::find()
            .filter(C::Status.eq(UserStatus::Active.as_str()))
            .filter(C::Id.gt(after.unwrap_or(0)))
            .order_by_asc(C::Id)
            .limit(take.saturating_add(1).min(cap))
            .all(self.db())
            .await
            .map_err(|err| refusal(LibraryError::Orm(err)))?;
        let take = usize::try_from(take).unwrap_or(usize::MAX);
        let more = rows.len() > take;
        rows.truncate(take);
        Ok(PatronPage {
            cursor: rows.last().filter(|_| more).map(|row| row.id.to_string()),
            patrons: rows
                .into_iter()
                .map(|row| PatronEntry {
                    patron_id: row.id.to_string(),
                    name: row
                        .display_name
                        .or(row.login_name)
                        .unwrap_or_else(|| format!("Patron {}", row.id)),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cursor reads back as written, and anything else is refused.
    #[test]
    fn cursors_round_trip_and_nothing_else_is_one() {
        let at = Position {
            keys: vec!["series".into(), "s-1".into()],
            seen: 3,
        };
        let cursor = at.encode();
        assert_eq!(Position::parse(Some(&cursor), 2).unwrap(), at);
        assert_eq!(Position::parse(None, 1).unwrap(), Position::default());
        for (bad, width) in [
            (cursor.as_str(), 1),
            ("not a cursor", 1),
            ("", 1),
            (&URL_SAFE_NO_PAD.encode("[0,[\"w\"]]"), 1),
            (&URL_SAFE_NO_PAD.encode("[-1,[\"w\"]]"), 1),
            (&URL_SAFE_NO_PAD.encode("[18446744073709551615,[\"w\"]]"), 1),
        ] {
            let err = Position::parse(Some(bad), width).unwrap_err();
            assert_eq!(err.code, bookclerk_plugin_abi::PluginErrorCode::InvalidCursor);
        }
    }
}
