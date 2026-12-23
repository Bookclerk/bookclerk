//! One user's own state for a work (`user_title_state`): finished flag,
//! ratings and tags.
//!
//! The state is keyed `(user_id, work_id)`, so members who share a
//! storefront account each keep their own, and one person's state follows
//! the work across every account and store that holds it
//! (`docs/adr/library-data-model.md`). Writes go to the database plugin as
//! one atomic batch per call (an `UPDATE` that keeps fields the caller left
//! out, then `INSERT OR IGNORE`), never an interactive transaction.

use std::collections::BTreeSet;

use bookclerk_plugin_abi::{DbType, DbValue, TypedDbStatement};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::person_records::person_change;
use super::personal_events::ChangeOrigin;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{account_links, portal_identities, user_title_state};
use crate::error::Result;
use crate::models::UserTitleState;
use crate::store::library_index::facet_key;
use crate::store::UserBookFields;
use crate::store_support::batch;
use bookclerk_node_proto::PersonKind;

impl LibraryStore {
    /// Records `fields`, read from another program's library, as
    /// `user_id`'s state for `work_id`.
    ///
    /// Fields left `None` keep their stored value (a new row starts
    /// unfinished, unrated and untagged). New tags also replace the work's
    /// `user_work_tags` rows, which the library page filters by. The write
    /// is one atomic batch.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user (`users.id`).
    /// * `work_id` - The work (`works.id`).
    /// * `fields` - The fields to set.
    ///
    /// # Errors
    ///
    /// Returns the database error, for example when the user or the work
    /// does not exist on an engine that checks foreign keys.
    pub async fn set_user_title_state(
        &self,
        user_id: i64,
        work_id: &str,
        fields: &UserBookFields,
    ) -> Result<()> {
        let before = self.personal_state(user_id, work_id).await?;
        let mut statements = user_title_state_upsert(user_id, work_id, fields, &now_str()).to_vec();
        if let Some(tags) = fields.tags.as_deref() {
            statements.extend(user_work_tags_replace(user_id, work_id, tags));
        }
        // A rating, a finish or a tag is evidence of taste: a taste being
        // built without it is not published.
        statements.extend(super::taste_inputs::taste_input_bump(
            super::taste_inputs::TasteInputKey::Evidence,
        ));
        // A finish or a tag changes which Library pages list the work; a
        // rating alone does not.
        let bump_index =
            (fields.is_finished.is_some() || fields.tags.is_some()).then_some(statements.len());
        if bump_index.is_some() {
            statements.extend(super::library_index::browse_bump(None));
        }
        statements.extend(person_change(
            user_id,
            PersonKind::TitleState,
            work_id,
            &now_str(),
        ));
        let operation_id = format!("user-title-state-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        if let Some(bump_index) = bump_index {
            self.record_browse_change(&reply, bump_index, work_id);
        }
        self.publish_personal_changes(user_id, work_id, &before, ChangeOrigin::Import)
            .await;
        Ok(())
    }

    /// Applies `edit` to `user_id`'s state for `work_id` and returns the
    /// state as stored afterwards.
    ///
    /// Unlike [`LibraryStore::set_user_title_state`], a field can be
    /// cleared as well as kept or set. New tags also replace the work's
    /// `user_work_tags` rows. The write is one atomic batch, and every
    /// statement in it requires the work to exist, so an unknown work
    /// writes nothing.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user (`users.id`).
    /// * `work_id` - The work (`works.id`).
    /// * `edit` - What to change.
    ///
    /// # Returns
    ///
    /// The stored state, or `None` when no such work exists.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn edit_user_title_state(
        &self,
        user_id: i64,
        work_id: &str,
        edit: &UserStateEdit,
    ) -> Result<Option<UserTitleState>> {
        let before = self.personal_state(user_id, work_id).await?;
        let (mut statements, bump_index) = title_state_edit_statements(user_id, work_id, edit);
        statements.extend(person_change(
            user_id,
            PersonKind::TitleState,
            work_id,
            &now_str(),
        ));
        let operation_id = format!("user-title-state-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        if let Some(bump_index) = bump_index {
            self.record_browse_change(&reply, bump_index, work_id);
        }
        self.publish_personal_changes(user_id, work_id, &before, ChangeOrigin::Patron)
            .await;
        self.user_title_state(user_id, work_id).await
    }

    /// Every work state of the given users, read in chunks.
    ///
    /// # Arguments
    ///
    /// * `user_ids` - Users whose state to read.
    ///
    /// # Returns
    ///
    /// The stored rows, ordered by user then work.
    ///
    /// # Errors
    ///
    /// Returns a [`LibraryError`](crate::error::LibraryError) when a read fails.
    pub async fn user_title_states(&self, user_ids: &[i64]) -> Result<Vec<UserTitleState>> {
        let users: Vec<i64> = user_ids
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let out = super::library_model::find_chunked_paged_by::<_, user_title_state::Entity, _>(
            self,
            &users,
            &[
                user_title_state::Column::UserId,
                user_title_state::Column::WorkId,
            ],
            |part| {
                user_title_state::Entity::find()
                    .filter(user_title_state::Column::UserId.is_in(part.iter().copied()))
            },
        )
        .await?
        .into_iter()
        .map(map_state)
        .collect();
        Ok(out)
    }

    /// One user's stored state for each of `work_ids`, read in chunks
    /// that fit the database's limits.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The user (`users.id`).
    /// * `work_ids` - Works whose state to read; duplicates are read once.
    ///
    /// # Returns
    ///
    /// The stored rows, one per work the user has state for, ordered by
    /// work.
    ///
    /// # Errors
    ///
    /// Returns a [`LibraryError`](crate::error::LibraryError) when a read fails.
    pub async fn user_title_states_of_works(
        &self,
        user_id: i64,
        work_ids: &[String],
    ) -> Result<Vec<UserTitleState>> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        // `(user_id, work_id)` is the key, so each work names at most one row.
        Ok(
            super::library_model::find_chunked::<user_title_state::Entity, _>(self, &ids, |part| {
                user_title_state::Entity::find()
                    .filter(user_title_state::Column::UserId.eq(user_id))
                    .filter(user_title_state::Column::WorkId.is_in(part.iter().cloned()))
                    .order_by_asc(user_title_state::Column::WorkId)
            })
            .await?
            .into_iter()
            .map(map_state)
            .collect(),
        )
    }

    /// The users linked to a storefront account: the users of the portal
    /// identities whose account links name it.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin.
    /// * `account_id` - The account id at that plugin.
    ///
    /// # Returns
    ///
    /// Distinct user ids, ascending; empty when no linked identity has a
    /// user.
    ///
    /// # Errors
    ///
    /// Returns a [`LibraryError`](crate::error::LibraryError) when a read fails.
    pub async fn users_linked_to_account(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Vec<i64>> {
        let identities: Vec<i64> = super::keyset::read_keyset(
            self,
            account_links::Entity::find()
                .filter(account_links::Column::PluginKey.eq(plugin_key))
                .filter(account_links::Column::AccountId.eq(account_id)),
            &[account_links::Column::Id],
        )
        .await?
        .into_iter()
        .map(|link| link.identity_id)
        .collect();
        let users: BTreeSet<i64> = super::library_model::find_chunked_by::<
            _,
            portal_identities::Entity,
            _,
        >(self, &identities, 1, |part| {
            portal_identities::Entity::find()
                .filter(portal_identities::Column::Id.is_in(part.iter().copied()))
        })
        .await?
        .into_iter()
        .filter_map(|identity| identity.user_id)
        .collect();
        Ok(users.into_iter().collect())
    }
}

/// Real bind, or a typed NULL when unknown.
fn real_opt(value: Option<f32>) -> DbValue {
    match value {
        Some(value) => DbValue::Float64(f64::from(value)),
        None => DbValue::Null(DbType::Float64),
    }
}

/// The calendar day of `at`, `YYYY-MM-DD`, in this server's time zone: the
/// day a person listening here would call it, where UTC would date an
/// evening's listening to the next day.
pub(crate) fn local_day(at: chrono::DateTime<chrono::Utc>) -> String {
    at.with_timezone(&chrono::Local)
        .format("%Y-%m-%d")
        .to_string()
}

/// One field of a [`UserStateEdit`].
#[derive(Debug, Clone, PartialEq, Default)]
pub enum FieldEdit<T> {
    /// Leave the stored value as it is.
    #[default]
    Keep,
    /// Remove the stored value.
    Clear,
    /// Store this value.
    Set(T),
}

impl<T> FieldEdit<T> {
    /// The bind pair for `col = CASE WHEN ? = 1 THEN ? ELSE col END`:
    /// whether to write, and the value written (NULL when clearing).
    ///
    /// # Arguments
    ///
    /// * `value` - Maps a set value to its bind.
    /// * `null` - The typed NULL for the column.
    fn binds(&self, value: impl Fn(&T) -> DbValue, null: DbValue) -> (DbValue, DbValue) {
        match self {
            Self::Keep => (batch::int(0), null),
            Self::Clear => (batch::int(1), null),
            Self::Set(v) => (batch::int(1), value(v)),
        }
    }
}

/// A change to one user's state for one work, applied by
/// [`LibraryStore::edit_user_title_state`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UserStateEdit {
    /// The finished flag to store; `None` keeps it (a new row starts
    /// unfinished).
    pub is_finished: Option<bool>,
    /// Overall rating, 0 to 5.
    pub rating_overall: FieldEdit<f64>,
    /// Narration rating, 0 to 5.
    pub rating_performance: FieldEdit<f64>,
    /// Story rating, 0 to 5.
    pub rating_story: FieldEdit<f64>,
    /// Tags, whitespace-separated.
    pub tags: FieldEdit<String>,
    /// Reading status; clearing takes the work off every shelf.
    pub reading_status: FieldEdit<crate::models::ReadingShelf>,
    /// The day the person started the work, `YYYY-MM-DD`.
    pub started_on: FieldEdit<String>,
    /// The day the person finished the work, `YYYY-MM-DD`.
    pub finished_on: FieldEdit<String>,
}

/// When the fields an edit writes changed, when that is not the write's
/// own time: the store's change times of values the store sync pulled.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FieldTimes<'a> {
    /// The finished flag's change time (RFC 3339).
    pub(crate) finished: &'a str,
    /// The ratings' change time (RFC 3339).
    pub(crate) ratings: &'a str,
    /// The reading status's change time (RFC 3339).
    pub(crate) status: &'a str,
    /// The reading dates' change time (RFC 3339).
    pub(crate) dates: &'a str,
}

/// The two statements that apply `edit` to one user's state for one work,
/// each guarded so nothing is written for an unknown work.
///
/// # Arguments
///
/// * `user_id` - The user.
/// * `work_id` - The work.
/// * `edit` - What to change.
/// * `now` - The write time (RFC 3339).
/// * `times` - The fields' change times, when not `now`.
fn user_title_state_edit(
    user_id: i64,
    work_id: &str,
    edit: &UserStateEdit,
    now: &str,
    times: Option<FieldTimes<'_>>,
) -> [TypedDbStatement; 2] {
    let real = |v: &f64| DbValue::Float64(*v);
    let null_real = || DbValue::Null(DbType::Float64);
    let (overall_set, overall) = edit.rating_overall.binds(real, null_real());
    let (performance_set, performance) = edit.rating_performance.binds(real, null_real());
    let (story_set, story) = edit.rating_story.binds(real, null_real());
    let (tags_set, tags) = edit
        .tags
        .binds(|v: &String| batch::text(v), DbValue::Null(DbType::Text));
    let text = |v: &String| batch::text(v);
    let null_text = || DbValue::Null(DbType::Text);
    let (status_set, status) = edit
        .reading_status
        .binds(|v| batch::text(v.as_str()), null_text());
    let (started_set, started) = edit.started_on.binds(text, null_text());
    let (finished_on_set, finished_on) = edit.finished_on.binds(text, null_text());
    let finished = batch::int_opt(edit.is_finished.map(i64::from));
    // Each field's own change time, so a write of one field never dates
    // another (the store sync orders conflicting changes by them).
    let times = times.unwrap_or(FieldTimes {
        finished: now,
        ratings: now,
        status: now,
        dates: now,
    });
    let status_at = batch::text_opt(
        (!matches!(edit.reading_status, FieldEdit::Keep)).then_some(times.status),
    );
    let dated = !matches!(edit.started_on, FieldEdit::Keep)
        || !matches!(edit.finished_on, FieldEdit::Keep);
    let dates_at = batch::text_opt(dated.then_some(times.dates));
    let finished_at = batch::text_opt(edit.is_finished.is_some().then_some(times.finished));
    let rated = !matches!(edit.rating_overall, FieldEdit::Keep)
        || !matches!(edit.rating_performance, FieldEdit::Keep)
        || !matches!(edit.rating_story, FieldEdit::Keep);
    let ratings_at = batch::text_opt(rated.then_some(times.ratings));
    [
        batch::exec(
            "UPDATE user_title_state SET \
             is_finished = COALESCE(?, is_finished), \
             rating_overall = CASE WHEN ? = 1 THEN ? ELSE rating_overall END, \
             rating_performance = CASE WHEN ? = 1 THEN ? ELSE rating_performance END, \
             rating_story = CASE WHEN ? = 1 THEN ? ELSE rating_story END, \
             tags = CASE WHEN ? = 1 THEN ? ELSE tags END, \
             reading_status = CASE WHEN ? = 1 THEN ? ELSE reading_status END, \
             started_on = CASE WHEN ? = 1 THEN ? ELSE started_on END, \
             finished_on = CASE WHEN ? = 1 THEN ? ELSE finished_on END, \
             finished_changed_at = COALESCE(?, finished_changed_at), \
             ratings_changed_at = COALESCE(?, ratings_changed_at), \
             reading_status_changed_at = COALESCE(?, reading_status_changed_at), \
             reading_dates_changed_at = COALESCE(?, reading_dates_changed_at), \
             updated_at = ? \
             WHERE user_id = ? AND work_id = ?",
            vec![
                finished.clone(),
                overall_set,
                overall.clone(),
                performance_set,
                performance.clone(),
                story_set,
                story.clone(),
                tags_set,
                tags.clone(),
                status_set,
                status.clone(),
                started_set,
                started.clone(),
                finished_on_set,
                finished_on.clone(),
                finished_at.clone(),
                ratings_at.clone(),
                status_at.clone(),
                dates_at.clone(),
                batch::text(now),
                batch::int(user_id),
                batch::text(work_id),
            ],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO user_title_state \
             (user_id, work_id, is_finished, rating_overall, rating_performance, rating_story, \
              tags, reading_status, started_on, finished_on, finished_changed_at, \
              ratings_changed_at, reading_status_changed_at, reading_dates_changed_at, updated_at) \
             SELECT ?, ?, COALESCE(?, 0), ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ? \
             WHERE EXISTS (SELECT 1 FROM works WHERE id = ?)",
            vec![
                batch::int(user_id),
                batch::text(work_id),
                finished,
                overall,
                performance,
                story,
                tags,
                status,
                started,
                finished_on,
                finished_at,
                ratings_at,
                status_at,
                dates_at,
                batch::text(now),
                batch::text(work_id),
            ],
        ),
    ]
}

/// The two statements that store one user's state for one work.
///
/// `UPDATE` first, keeping each stored field the caller left out with
/// `COALESCE`, then `INSERT OR IGNORE` (canonical SQL-v1 has no
/// `ON CONFLICT … DO UPDATE`): an existing row is updated and the insert is
/// ignored; a new row is missed by the update and inserted.
///
/// # Arguments
///
/// * `user_id` - The user.
/// * `work_id` - The work.
/// * `fields` - The fields to set.
/// * `now` - `updated_at` for the write (RFC 3339).
fn user_title_state_upsert(
    user_id: i64,
    work_id: &str,
    fields: &UserBookFields,
    now: &str,
) -> [TypedDbStatement; 2] {
    let finished = batch::int_opt(fields.is_finished.map(i64::from));
    let finished_at = batch::text_opt(fields.is_finished.is_some().then_some(now));
    let rated = fields.rating_overall.is_some()
        || fields.rating_performance.is_some()
        || fields.rating_story.is_some();
    let ratings_at = batch::text_opt(rated.then_some(now));
    [
        batch::exec(
            "UPDATE user_title_state SET \
             is_finished = COALESCE(?, is_finished), \
             rating_overall = COALESCE(?, rating_overall), \
             rating_performance = COALESCE(?, rating_performance), \
             rating_story = COALESCE(?, rating_story), \
             tags = COALESCE(?, tags), \
             finished_changed_at = COALESCE(?, finished_changed_at), \
             ratings_changed_at = COALESCE(?, ratings_changed_at), \
             updated_at = ? \
             WHERE user_id = ? AND work_id = ?",
            vec![
                finished.clone(),
                real_opt(fields.rating_overall),
                real_opt(fields.rating_performance),
                real_opt(fields.rating_story),
                batch::text_opt(fields.tags.as_deref()),
                finished_at.clone(),
                ratings_at.clone(),
                batch::text(now),
                batch::int(user_id),
                batch::text(work_id),
            ],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO user_title_state \
             (user_id, work_id, is_finished, rating_overall, rating_performance, rating_story, \
              tags, finished_changed_at, ratings_changed_at, updated_at) \
             VALUES (?, ?, COALESCE(?, 0), ?, ?, ?, ?, ?, ?, ?)",
            vec![
                batch::int(user_id),
                batch::text(work_id),
                finished,
                real_opt(fields.rating_overall),
                real_opt(fields.rating_performance),
                real_opt(fields.rating_story),
                batch::text_opt(fields.tags.as_deref()),
                finished_at,
                ratings_at,
                batch::text(now),
            ],
        ),
    ]
}

/// The statements that replace one user's `user_work_tags` rows for one
/// work with `tags`: whitespace-separated, each distinct [`facet_key`] once,
/// its first spelling kept. Nothing is inserted for an unknown work.
///
/// # Arguments
///
/// * `user_id` - The user.
/// * `work_id` - The work.
/// * `tags` - The tags as stored in `user_title_state.tags`.
fn user_work_tags_replace(user_id: i64, work_id: &str, tags: &str) -> Vec<TypedDbStatement> {
    let mut statements = vec![batch::exec(
        "DELETE FROM user_work_tags WHERE user_id = ? AND work_id = ?",
        vec![batch::int(user_id), batch::text(work_id)],
    )];
    let mut seen = BTreeSet::new();
    for tag in tags.split_whitespace() {
        let key = facet_key(tag);
        if seen.insert(key.clone()) {
            statements.push(batch::exec(
                "INSERT OR IGNORE INTO user_work_tags (user_id, work_id, tag_key, tag) \
                 SELECT ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM works WHERE id = ?)",
                vec![
                    batch::int(user_id),
                    batch::text(work_id),
                    batch::text(&key),
                    batch::text(tag),
                    batch::text(work_id),
                ],
            ));
        }
    }
    statements
}

/// Maps a stored row; `is_finished` is stored as 0/1.
pub(super) fn map_state(m: user_title_state::Model) -> UserTitleState {
    UserTitleState {
        user_id: m.user_id,
        work_id: m.work_id,
        is_finished: m.is_finished != 0,
        rating_overall: m.rating_overall,
        rating_performance: m.rating_performance,
        rating_story: m.rating_story,
        tags: m.tags,
        reading_status: m
            .reading_status
            .as_deref()
            .and_then(crate::models::ReadingShelf::parse),
        started_on: m.started_on,
        finished_on: m.finished_on,
        updated_at: parse_dt(&m.updated_at),
    }
}

/// The statements that apply `edit` to one person's state for one work,
/// without the change marker a local write adds (see
/// [`LibraryStore::edit_user_title_state`]).
///
/// # Returns
///
/// The statements, and the index of the Library browse bump when the edit
/// changes which pages list the work.
pub(crate) fn title_state_edit_statements(
    user_id: i64,
    work_id: &str,
    edit: &UserStateEdit,
) -> (Vec<TypedDbStatement>, Option<usize>) {
    title_state_edit_statements_at(user_id, work_id, edit, &now_str(), None)
}

/// [`title_state_edit_statements`] with the change time `now` given, for a
/// caller that must know the `updated_at` the edit stores, and the
/// fields' own change times when they are not `now` (`times`).
pub(crate) fn title_state_edit_statements_at(
    user_id: i64,
    work_id: &str,
    edit: &UserStateEdit,
    now: &str,
    times: Option<FieldTimes<'_>>,
) -> (Vec<TypedDbStatement>, Option<usize>) {
    let mut statements = user_title_state_edit(user_id, work_id, edit, now, times).to_vec();
    match &edit.tags {
        FieldEdit::Keep => {}
        FieldEdit::Clear => statements.extend(user_work_tags_replace(user_id, work_id, "")),
        FieldEdit::Set(tags) => {
            statements.extend(user_work_tags_replace(user_id, work_id, tags));
        }
    }
    // A rating, a finish or a tag is evidence of taste: a taste being
    // built without it is not published.
    statements.extend(super::taste_inputs::taste_input_bump(
        super::taste_inputs::TasteInputKey::Evidence,
    ));
    // A finish or a tag changes which Library pages list the work; a
    // rating alone does not.
    let bump_index = (edit.is_finished.is_some() || !matches!(edit.tags, FieldEdit::Keep))
        .then_some(statements.len());
    if bump_index.is_some() {
        let existing_work = batch::query(
            "SELECT 1 FROM works WHERE id = ?",
            vec![batch::text(work_id)],
            1,
        );
        statements.extend(super::library_index::browse_bump(Some(existing_work)));
    }
    (statements, bump_index)
}
