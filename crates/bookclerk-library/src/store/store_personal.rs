//! Store personal-state sync storage (`docs/adr/store-personal-state.md`):
//! which store accounts sync, the titles each holds with their patron's
//! own state, the baselines of the three-way merge, and patrons' reviews.
//!
//! The merge itself is sans-IO in [`super::personal_merge`]; the daemon's
//! sync job reads through here, asks the store, and writes back through
//! here. Writes are atomic batches, never interactive transactions.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Value};

use super::edition_copies::CopyState;
use super::personal_merge::{
    CopyTimelineCut, LocalPersonal, Observed, PersonalBaseline, PersonalPull, Ratings,
    ReadingDates, Review,
};
use crate::models::ReadingShelf;
use bookclerk_node_proto::PersonKind;
use bookclerk_plugin_abi::TypedDbStatement;

use super::person_records::person_change;
use super::personal_events::ChangeOrigin;
use super::playback::{
    progress_statements, reaches_end, EditionProgressEdit, FinishedBy, PlaybackMs, PositionCut,
    ProgressStatements, ProgressWrite,
};
use super::user_title_state::{
    title_state_edit_statements_at, FieldEdit, FieldTimes, UserStateEdit,
};
use super::write_batches::WriteBatches;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{
    edition_copies, edition_identifiers, edition_progress, editions, expressions,
    store_personal_baseline, store_personal_sync, user_reviews, user_title_state, work_identifiers,
};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// Titles read per page of [`LibraryStore::personal_sync_titles`].
const TITLES_PAGE: u32 = 200;

/// Longest error text kept on a sync row.
const MAX_SYNC_ERROR_BYTES: usize = 1024;

/// How close a played duration may be to the listed runtime before it is
/// taken for that runtime handed back: a session with no measured track
/// lengths spreads the listed minutes over its tracks.
const ECHOED_RUNTIME_MS: u64 = 100;

/// Longest review headline kept.
pub const MAX_USER_REVIEW_TITLE_BYTES: usize = 256;

/// Longest review text kept.
pub const MAX_USER_REVIEW_BYTES: usize = 8192;

/// Whether one store account syncs its patron's own state, and for whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonalSyncTarget {
    /// The sync is turned off for the account.
    Disabled,
    /// No patron is linked to the account, so there is no one to sync for.
    NoPatron,
    /// More than one patron is linked to the account: whose state the
    /// store holds is unknown, so nothing syncs.
    SharedAccount,
    /// The sync runs for `user_id`.
    Ready {
        /// The linked patron (`users.id`).
        user_id: i64,
        /// The store's sync token from the last read, when it gave one.
        sync_token: Option<String>,
    },
}

/// The sync state of one store account, as the Accounts page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalSyncStatus {
    /// Whether the sync runs for the account.
    pub enabled: bool,
    /// When the last pull finished.
    pub pulled_at: Option<chrono::DateTime<chrono::Utc>>,
    /// When the last push finished.
    pub pushed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The last run's error, if it failed.
    pub last_error: Option<String>,
}

/// One title a store account holds, with its patron's state here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalTitle {
    /// The store's product id; for a store matched by identifiers, the
    /// work id.
    pub product_id: String,
    /// The edition the listing is; for a store matched by identifiers, the
    /// edition the patron last played, or else the work's first.
    pub edition_id: String,
    /// The edition's work.
    pub work_id: String,
    /// The work's identifiers, for a store matched by identifiers (empty
    /// otherwise): its own, then its editions', the store's own schemes
    /// first, at most [`bookclerk_plugin_abi::MAX_PERSONAL_TITLE_IDENTIFIERS`].
    pub identifiers: Vec<bookclerk_plugin_abi::Identifier>,
    /// The patron's state here.
    pub local: LocalPersonal,
    /// What both sides last agreed on, before the first sync `None`.
    pub baseline: Option<PersonalBaseline>,
    /// When the rows `local` was read from last changed, so a pull writes
    /// only over rows the patron has not changed since.
    pub stamps: LocalStamps,
}

/// The stored `updated_at` of the rows a [`PersonalTitle`]'s local state
/// came from; `None` where the patron had no row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalStamps {
    /// The patron's `edition_progress` row for the edition.
    pub progress: Option<String>,
    /// The patron's `user_title_state` row for the work.
    pub state: Option<String>,
    /// The patron's `user_reviews` row for the work.
    pub review: Option<String>,
}

/// The fields of a pull that were written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PulledFields {
    /// The listening position.
    pub position: bool,
    /// The finished flag.
    pub finished: bool,
    /// The ratings.
    pub ratings: bool,
    /// The review.
    pub review: bool,
    /// The reading status.
    pub status: bool,
    /// The reading dates.
    pub dates: bool,
}

impl PulledFields {
    /// True when at least one field was written.
    #[must_use]
    pub fn any(self) -> bool {
        self.position || self.finished || self.ratings || self.review || self.status || self.dates
    }
}

/// One patron's review of one work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserReview {
    /// The review.
    pub review: Review,
    /// True when the store sync may post it on the patron's linked store
    /// account.
    pub post_to_store: bool,
    /// When it last changed.
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// The outcome of one sync run, recorded on the account's sync row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonalSyncRun {
    /// The store's new sync token, when it gave one.
    pub sync_token: Option<String>,
    /// True when the pull finished.
    pub pulled: bool,
    /// True when the push finished.
    pub pushed: bool,
    /// The error that stopped the run, if any.
    pub error: Option<String>,
}

/// Milliseconds since the Unix epoch of `at`, 0 before it.
fn unix_ms(at: chrono::DateTime<chrono::Utc>) -> u64 {
    u64::try_from(at.timestamp_millis()).unwrap_or(0)
}

/// A store's change time `ms` (unix milliseconds) as the RFC 3339 text a
/// field's change time is stored as; `now` when the store gave none.
pub(crate) fn store_time(ms: u64, now: &str) -> String {
    i64::try_from(ms)
        .ok()
        .filter(|ms| *ms > 0)
        .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
        .map_or_else(|| now.to_owned(), |at| at.to_rfc3339())
}

/// `text` cut to at most `max` bytes on a character boundary.
fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl LibraryStore {
    /// Whom the store personal-state sync of one account runs for.
    ///
    /// The sync row is created (enabled) on first use. When the linked
    /// patron is not the one the baselines were recorded for, the baselines
    /// and the seen want-to-read entries are dropped, so the new patron's
    /// first sync starts over.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The account's plugin key.
    /// * `account_id` - The store's account id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn personal_sync_target(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<PersonalSyncTarget> {
        let row = self.personal_sync_row(plugin_key, account_id).await?;
        if row.as_ref().is_some_and(|row| row.enabled == 0) {
            return Ok(PersonalSyncTarget::Disabled);
        }
        let users = self.users_linked_to_account(plugin_key, account_id).await?;
        let user_id = match users.as_slice() {
            [] => return Ok(PersonalSyncTarget::NoPatron),
            [user_id] => *user_id,
            _ => return Ok(PersonalSyncTarget::SharedAccount),
        };
        let same_patron = row.as_ref().and_then(|row| row.user_id) == Some(user_id);
        if !same_patron {
            let now = now_str();
            let statements = vec![
                batch::exec(
                    "DELETE FROM store_personal_baseline WHERE plugin_key = ? AND account_id = ?",
                    vec![batch::text(plugin_key), batch::text(account_id)],
                ),
                batch::exec(
                    "DELETE FROM store_wanted_titles WHERE plugin_key = ? AND account_id = ?",
                    vec![batch::text(plugin_key), batch::text(account_id)],
                ),
                batch::exec(
                    "UPDATE store_personal_sync SET user_id = ?, sync_token = NULL, updated_at = ? \
                     WHERE plugin_key = ? AND account_id = ?",
                    vec![
                        batch::int(user_id),
                        batch::text(&now),
                        batch::text(plugin_key),
                        batch::text(account_id),
                    ],
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO store_personal_sync \
                     (plugin_key, account_id, enabled, user_id, updated_at) \
                     SELECT ?, ?, 1, ?, ? FROM accounts WHERE plugin_key = ? AND account_id = ?",
                    vec![
                        batch::text(plugin_key),
                        batch::text(account_id),
                        batch::int(user_id),
                        batch::text(&now),
                        batch::text(plugin_key),
                        batch::text(account_id),
                    ],
                ),
            ];
            let operation_id = format!("store-personal-patron-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            return Ok(PersonalSyncTarget::Ready {
                user_id,
                sync_token: None,
            });
        }
        Ok(PersonalSyncTarget::Ready {
            user_id,
            sync_token: row.and_then(|row| row.sync_token),
        })
    }

    /// Whether a run that started for `user_id` may still write: the
    /// account's sync is on, recorded for `user_id`, and `user_id` is still
    /// the one patron linked to the account. Unlike
    /// [`Self::personal_sync_target`] it changes nothing.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn personal_sync_still_for(
        &self,
        plugin_key: &str,
        account_id: &str,
        user_id: i64,
    ) -> Result<bool> {
        let row = self.personal_sync_row(plugin_key, account_id).await?;
        if !row.is_some_and(|row| row.enabled != 0 && row.user_id == Some(user_id)) {
            return Ok(false);
        }
        let users = self.users_linked_to_account(plugin_key, account_id).await?;
        Ok(users == [user_id])
    }

    /// The reviews of `work_ids` that `user_id` lets the store sync post,
    /// by work, as they are now: a sync sends a review only while it is
    /// still here, unchanged since the sync read it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn reviews_posting(
        &self,
        user_id: i64,
        work_ids: &[String],
    ) -> Result<HashMap<String, Review>> {
        Ok(
            super::library_model::find_chunked_by::<_, user_reviews::Entity, _>(
                self,
                work_ids,
                1,
                |part| {
                    user_reviews::Entity::find()
                        .filter(user_reviews::Column::UserId.eq(user_id))
                        .filter(user_reviews::Column::WorkId.is_in(part.iter().cloned()))
                        .filter(user_reviews::Column::PostToStore.ne(0))
                },
            )
            .await?
            .into_iter()
            .map(|row| {
                let review = Review {
                    title: row.title,
                    text: row.body,
                };
                (row.work_id, review)
            })
            .collect(),
        )
    }

    /// The account's sync row, when one exists.
    async fn personal_sync_row(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<Option<store_personal_sync::Model>> {
        store_personal_sync::Entity::find_by_id((plugin_key.to_owned(), account_id.to_owned()))
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)
    }

    /// The store personal-state sync state of one account; an account that
    /// never synced reads as enabled with no runs.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn personal_sync_status(
        &self,
        plugin_key: &str,
        account_id: &str,
    ) -> Result<PersonalSyncStatus> {
        let row = self.personal_sync_row(plugin_key, account_id).await?;
        Ok(match row {
            Some(row) => PersonalSyncStatus {
                enabled: row.enabled != 0,
                pulled_at: row.pulled_at.as_deref().map(parse_dt),
                pushed_at: row.pushed_at.as_deref().map(parse_dt),
                last_error: row.last_error,
            },
            None => PersonalSyncStatus {
                enabled: true,
                pulled_at: None,
                pushed_at: None,
                last_error: None,
            },
        })
    }

    /// Turns the store personal-state sync of one account on or off.
    ///
    /// # Returns
    ///
    /// False when no such account exists.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_personal_sync_enabled(
        &self,
        plugin_key: &str,
        account_id: &str,
        enabled: bool,
    ) -> Result<bool> {
        let now = now_str();
        let statements = vec![
            batch::exec(
                "UPDATE store_personal_sync SET enabled = ?, updated_at = ? \
                 WHERE plugin_key = ? AND account_id = ?",
                vec![
                    batch::int(i64::from(enabled)),
                    batch::text(&now),
                    batch::text(plugin_key),
                    batch::text(account_id),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO store_personal_sync \
                 (plugin_key, account_id, enabled, updated_at) \
                 SELECT ?, ?, ?, ? FROM accounts WHERE plugin_key = ? AND account_id = ?",
                vec![
                    batch::text(plugin_key),
                    batch::text(account_id),
                    batch::int(i64::from(enabled)),
                    batch::text(&now),
                    batch::text(plugin_key),
                    batch::text(account_id),
                ],
            ),
            batch::query(
                "SELECT 1 AS present FROM store_personal_sync \
                 WHERE plugin_key = ? AND account_id = ?",
                vec![batch::text(plugin_key), batch::text(account_id)],
                1,
            ),
        ];
        let operation_id = format!("store-personal-enable-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(!batch::rows(&reply, 2).is_empty())
    }

    /// Records how a sync run of one account ended.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn finish_personal_sync(
        &self,
        plugin_key: &str,
        account_id: &str,
        run: &PersonalSyncRun,
    ) -> Result<()> {
        let now = now_str();
        let error = run
            .error
            .as_deref()
            .map(|error| truncate_bytes(error, MAX_SYNC_ERROR_BYTES));
        let statements = vec![batch::exec(
            "UPDATE store_personal_sync SET \
             sync_token = COALESCE(?, sync_token), \
             pulled_at = CASE WHEN ? = 1 THEN ? ELSE pulled_at END, \
             pushed_at = CASE WHEN ? = 1 THEN ? ELSE pushed_at END, \
             last_error = ?, updated_at = ? \
             WHERE plugin_key = ? AND account_id = ?",
            vec![
                batch::text_opt(run.sync_token.as_deref().filter(|t| !t.is_empty())),
                batch::int(i64::from(run.pulled)),
                batch::text(&now),
                batch::int(i64::from(run.pushed)),
                batch::text(&now),
                batch::text_opt(error),
                batch::text(&now),
                batch::text(plugin_key),
                batch::text(account_id),
            ],
        )];
        let operation_id = format!("store-personal-run-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Every title the account holds (or only those of `work_id`), with
    /// `user_id`'s state here and the last agreed baseline.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn personal_sync_titles(
        &self,
        plugin_key: &str,
        account_id: &str,
        user_id: i64,
        work_id: Option<&str>,
    ) -> Result<Vec<PersonalTitle>> {
        let held = self
            .personal_sync_holdings(plugin_key, account_id, work_id)
            .await?;
        self.personal_titles_for(plugin_key, account_id, user_id, held)
            .await
    }

    /// The works `user_id` has state for (finished, ratings, tags, status,
    /// a review, a listening position) or holds through a store account
    /// linked to them, or only `work_id` when given, as titles for a store
    /// matched by identifiers rather than product ids: the product id is
    /// the work id, and each title carries the work's identifiers.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn personal_sync_patron_titles(
        &self,
        plugin_key: &str,
        account_id: &str,
        user_id: i64,
        work_id: Option<&str>,
    ) -> Result<Vec<PersonalTitle>> {
        let works = match work_id {
            Some(work_id) => vec![work_id.to_owned()],
            None => self.patron_works(user_id).await?,
        };
        let held = self.patron_editions(user_id, &works).await?;
        let mut identifiers = self.patron_identifiers(&works).await?;
        let mut titles = self
            .personal_titles_for(plugin_key, account_id, user_id, held)
            .await?;
        for title in &mut titles {
            title.identifiers = identifiers.remove(&title.work_id).unwrap_or_default();
        }
        Ok(titles)
    }

    /// Every work `user_id` has state for or holds through a linked store
    /// account, in id order, read a page at a time.
    async fn patron_works(&self, user_id: i64) -> Result<Vec<String>> {
        let mut works: Vec<String> = Vec::new();
        let mut after = String::new();
        loop {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "WITH w AS (\
                     SELECT work_id FROM user_title_state WHERE user_id = ? \
                     UNION SELECT work_id FROM user_reviews WHERE user_id = ? \
                     UNION SELECT x.work_id AS work_id FROM edition_progress g \
                     JOIN editions e ON e.id = g.edition_id \
                     JOIN expressions x ON x.id = e.expression_id WHERE g.user_id = ? \
                     UNION SELECT x.work_id AS work_id FROM holdings h \
                     JOIN store_listings l ON l.id = h.listing_id \
                     JOIN editions e ON e.id = l.edition_id \
                     JOIN expressions x ON x.id = e.expression_id \
                     JOIN account_links a ON a.plugin_key = h.plugin_key \
                     AND a.account_id = h.account_id \
                     JOIN portal_identities p ON p.id = a.identity_id \
                     WHERE h.holder_kind = 'account' AND p.user_id = ?) \
                     SELECT work_id FROM w WHERE work_id > ? \
                     ORDER BY work_id LIMIT {TITLES_PAGE}"
                ),
                [
                    Value::from(user_id),
                    Value::from(user_id),
                    Value::from(user_id),
                    Value::from(user_id),
                    Value::from(after.as_str()),
                ],
            )
            .await
            .map_err(LibraryError::Orm)?;
            let count = rows.len();
            for row in rows {
                let work_id: String = row.try_get("", "work_id").map_err(LibraryError::Orm)?;
                after.clone_from(&work_id);
                works.push(work_id);
            }
            if count < usize::try_from(TITLES_PAGE).unwrap_or(usize::MAX) {
                break;
            }
        }
        Ok(works)
    }

    /// Which title of a store account holds each of `refs`: the product id
    /// whose baseline keeps that store reference.
    ///
    /// A sync of one work (after an edit or a play) sees only that work's
    /// baseline, so before it lets the work take a reference the store
    /// reported for it, it asks here whether another title of the account
    /// already holds it. Reads the account's baselines a page at a time,
    /// and only when `refs` is not empty.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store plugin.
    /// * `account_id` - The store account.
    /// * `refs` - The store references to look for.
    ///
    /// # Returns
    ///
    /// The holding product id of each reference some baseline keeps.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn personal_store_ref_holders(
        &self,
        plugin_key: &str,
        account_id: &str,
        refs: &std::collections::HashSet<String>,
    ) -> Result<HashMap<String, String>> {
        let mut holders: HashMap<String, String> = HashMap::new();
        if refs.is_empty() {
            return Ok(holders);
        }
        let mut after = String::new();
        loop {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT product_id, state FROM store_personal_baseline \
                     WHERE plugin_key = ? AND account_id = ? AND product_id > ? \
                     ORDER BY product_id LIMIT {TITLES_PAGE}"
                ),
                [
                    Value::from(plugin_key),
                    Value::from(account_id),
                    Value::from(after.as_str()),
                ],
            )
            .await
            .map_err(LibraryError::Orm)?;
            let count = rows.len();
            for row in rows {
                let product_id: String =
                    row.try_get("", "product_id").map_err(LibraryError::Orm)?;
                let state: String = row.try_get("", "state").map_err(LibraryError::Orm)?;
                after.clone_from(&product_id);
                // An unreadable baseline holds nothing, as when a sync reads it.
                let held = serde_json::from_str::<PersonalBaseline>(&state)
                    .ok()
                    .and_then(|b| b.store_ref)
                    .filter(|r| refs.contains(r));
                if let Some(store_ref) = held {
                    holders.entry(store_ref).or_insert(product_id);
                }
            }
            if count < usize::try_from(TITLES_PAGE).unwrap_or(usize::MAX) {
                break;
            }
        }
        Ok(holders)
    }

    /// One edition for each of `works` that has any: the one `user_id`
    /// last played, or else the work's first by id. A work with no edition
    /// is left out.
    pub(super) async fn patron_editions(&self, user_id: i64, works: &[String]) -> Result<Vec<HeldTitle>> {
        let expressions: HashMap<String, String> =
            super::library_model::find_chunked_by::<_, expressions::Entity, _>(
                self,
                works,
                1,
                |part| {
                    expressions::Entity::find()
                        .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.id, row.work_id))
            .collect();
        let expression_ids: Vec<String> = expressions.keys().cloned().collect();
        let editions = super::library_model::find_chunked_by::<_, editions::Entity, _>(
            self,
            &expression_ids,
            1,
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let edition_ids: Vec<String> = editions.iter().map(|e| e.id.clone()).collect();
        let played: HashMap<String, String> =
            super::library_model::find_chunked_by::<_, edition_progress::Entity, _>(
                self,
                &edition_ids,
                1,
                |part| {
                    edition_progress::Entity::find()
                        .filter(edition_progress::Column::UserId.eq(user_id))
                        .filter(edition_progress::Column::EditionId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.edition_id, row.updated_at))
            .collect();
        // Per work: (played at, not, edition id) — the latest play wins,
        // then the lowest id.
        let mut chosen: BTreeMap<String, (Option<String>, editions::Model)> = BTreeMap::new();
        for edition in editions {
            let Some(work_id) = expressions.get(&edition.expression_id) else {
                continue;
            };
            let at = played.get(&edition.id).cloned();
            let better = match chosen.get(work_id) {
                None => true,
                Some((best_at, best)) => match (&at, best_at) {
                    (Some(a), Some(b)) => a > b || (a == b && edition.id < best.id),
                    (Some(_), None) => true,
                    (None, Some(_)) => false,
                    (None, None) => edition.id < best.id,
                },
            };
            if better {
                chosen.insert(work_id.clone(), (at, edition));
            }
        }
        Ok(chosen
            .into_iter()
            .map(|(work_id, (_, edition))| HeldTitle {
                product_id: work_id.clone(),
                runtime_ms: edition
                    .duration_minutes
                    .and_then(|m| u64::try_from(m).ok())
                    .and_then(|m| m.checked_mul(60_000))
                    .filter(|ms| *ms > 0),
                edition_id: edition.id,
                work_id,
            })
            .collect())
    }

    /// The identifiers of each of `works`, by work: the work's own and its
    /// editions', ordered by
    /// [`identifier_rank`] and capped at
    /// [`bookclerk_plugin_abi::MAX_PERSONAL_TITLE_IDENTIFIERS`].
    pub(super) async fn patron_identifiers(
        &self,
        works: &[String],
    ) -> Result<HashMap<String, Vec<bookclerk_plugin_abi::Identifier>>> {
        let mut by_work: HashMap<String, Vec<bookclerk_plugin_abi::Identifier>> = HashMap::new();
        for row in super::library_model::find_chunked_by::<_, work_identifiers::Entity, _>(
            self,
            works,
            1,
            |part| {
                work_identifiers::Entity::find()
                    .filter(work_identifiers::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            if let Some(identifier) = abi_identifier(&row.scheme, row.value, String::new()) {
                by_work.entry(row.work_id).or_default().push(identifier);
            }
        }
        // Every edition of the works, not only the chosen one: the store
        // may know the work by any of them.
        let expressions: HashMap<String, String> =
            super::library_model::find_chunked_by::<_, expressions::Entity, _>(
                self,
                works,
                1,
                |part| {
                    expressions::Entity::find()
                        .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.id, row.work_id))
            .collect();
        let expression_ids: Vec<String> = expressions.keys().cloned().collect();
        let edition_work: HashMap<String, String> =
            super::library_model::find_chunked_by::<_, editions::Entity, _>(
                self,
                &expression_ids,
                1,
                |part| {
                    editions::Entity::find()
                        .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .filter_map(|e| Some((e.id, expressions.get(&e.expression_id)?.clone())))
            .collect();
        let all_editions: Vec<String> = edition_work.keys().cloned().collect();
        for row in super::library_model::find_chunked_by::<_, edition_identifiers::Entity, _>(
            self,
            &all_editions,
            1,
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            let Some(work_id) = edition_work.get(&row.edition_id) else {
                continue;
            };
            if let Some(identifier) = abi_identifier(&row.scheme, row.value, row.marketplace) {
                by_work.entry(work_id.clone()).or_default().push(identifier);
            }
        }
        for identifiers in by_work.values_mut() {
            identifiers.sort_by(|a, b| {
                identifier_rank(a.scheme)
                    .cmp(&identifier_rank(b.scheme))
                    .then_with(|| a.value.cmp(&b.value))
                    .then_with(|| a.marketplace.cmp(&b.marketplace))
            });
            identifiers.dedup();
            identifiers.truncate(bookclerk_plugin_abi::MAX_PERSONAL_TITLE_IDENTIFIERS);
        }
        Ok(by_work)
    }

    /// The titles `held` names, with `user_id`'s state here and the
    /// account's baselines.
    pub(super) async fn personal_titles_for(
        &self,
        plugin_key: &str,
        account_id: &str,
        user_id: i64,
        held: Vec<HeldTitle>,
    ) -> Result<Vec<PersonalTitle>> {
        let product_ids: Vec<String> = held.iter().map(|h| h.product_id.clone()).collect();
        let editions: Vec<String> = held.iter().map(|h| h.edition_id.clone()).collect();
        let works: Vec<String> = {
            let mut works: Vec<String> = held.iter().map(|h| h.work_id.clone()).collect();
            works.sort();
            works.dedup();
            works
        };
        let progress: HashMap<String, edition_progress::Model> =
            super::library_model::find_chunked_by::<_, edition_progress::Entity, _>(
                self,
                &editions,
                1,
                |part| {
                    edition_progress::Entity::find()
                        .filter(edition_progress::Column::UserId.eq(user_id))
                        .filter(edition_progress::Column::EditionId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.edition_id.clone(), row))
            .collect();
        // The cut of each edition's stored copy, for a patron with no
        // position yet: the first one's, as `progress_statements`
        // picks it.
        let mut cuts: HashMap<String, CopyTimelineCut> = HashMap::new();
        for row in super::library_model::find_chunked_paged::<edition_copies::Entity, _>(
            self,
            &editions,
            &super::edition_copies::COPY_KEY,
            |part| {
                edition_copies::Entity::find()
                    .filter(edition_copies::Column::EditionId.is_in(part.iter().cloned()))
                    .filter(edition_copies::Column::State.eq(CopyState::Stored.as_str()))
                    .filter(edition_copies::Column::LeadInCutMs.is_not_null())
            },
        )
        .await?
        {
            if let Some(cut) = CopyTimelineCut::from_stored(row.lead_in_cut_ms, row.tail_cut_ms) {
                cuts.entry(row.edition_id).or_insert(cut);
            }
        }
        let states: HashMap<String, user_title_state::Model> =
            super::library_model::find_chunked_by::<_, user_title_state::Entity, _>(
                self,
                &works,
                1,
                |part| {
                    user_title_state::Entity::find()
                        .filter(user_title_state::Column::UserId.eq(user_id))
                        .filter(user_title_state::Column::WorkId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.work_id.clone(), row))
            .collect();
        let reviews: HashMap<String, user_reviews::Model> =
            super::library_model::find_chunked_by::<_, user_reviews::Entity, _>(
                self,
                &works,
                1,
                |part| {
                    user_reviews::Entity::find()
                        .filter(user_reviews::Column::UserId.eq(user_id))
                        .filter(user_reviews::Column::WorkId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.work_id.clone(), row))
            .collect();
        let baselines: HashMap<String, PersonalBaseline> =
            super::library_model::find_chunked_by::<_, store_personal_baseline::Entity, _>(
                self,
                &product_ids,
                1,
                |part| {
                    store_personal_baseline::Entity::find()
                        .filter(store_personal_baseline::Column::PluginKey.eq(plugin_key))
                        .filter(store_personal_baseline::Column::AccountId.eq(account_id))
                        .filter(
                            store_personal_baseline::Column::ProductId.is_in(part.iter().cloned()),
                        )
                },
            )
            .await?
            .into_iter()
            .filter_map(|row| {
                // An unreadable baseline is dropped: that title starts over.
                serde_json::from_str(&row.state)
                    .ok()
                    .map(|state| (row.product_id, state))
            })
            .collect();
        Ok(held
            .into_iter()
            .map(|h| {
                let progress = progress.get(&h.edition_id);
                let state = states.get(&h.work_id);
                let review = reviews.get(&h.work_id);
                // Each field's own change time, so a write of another
                // field (tags, the other of the two) never dates it.
                // A field never written has no change time.
                let field_at = |at: fn(&user_title_state::Model) -> Option<&String>| {
                    state.and_then(at).map_or(0, |t| unix_ms(parse_dt(t)))
                };
                let finished_at = field_at(|s| s.finished_changed_at.as_ref());
                let ratings_at = field_at(|s| s.ratings_changed_at.as_ref());
                let status_at = field_at(|s| s.reading_status_changed_at.as_ref());
                let dates_at = field_at(|s| s.reading_dates_changed_at.as_ref());
                // The copy's runtime: what a player reported for it, else
                // the store's runtime less what the copy cut.
                // A position measured on a copy whose cut is unknown says
                // nothing of another copy's.
                let measured = progress.is_some_and(|p| p.position_ms != 0);
                let cut = progress
                    .and_then(|p| CopyTimelineCut::from_stored(p.lead_in_cut_ms, p.tail_cut_ms))
                    .or_else(|| cuts.get(&h.edition_id).copied().filter(|_| !measured));
                let played_ms = progress
                    .and_then(|p| p.duration_ms)
                    .and_then(|ms| u64::try_from(ms).ok())
                    .filter(|ms| *ms > 0);
                let runtime_ms = played_ms
                    .or_else(|| {
                        h.runtime_ms
                            .map(|ms| cut.unwrap_or_default().copy_runtime(ms))
                    })
                    .filter(|ms| *ms > 0);
                let local = LocalPersonal {
                    position: Observed {
                        value: progress
                            .and_then(|p| u64::try_from(p.position_ms).ok())
                            .filter(|ms| *ms > 0),
                        // A row from before positions were dated goes by
                        // its last write.
                        changed_at_ms: progress.map_or(0, |p| {
                            unix_ms(parse_dt(
                                p.position_changed_at.as_ref().unwrap_or(&p.updated_at),
                            ))
                        }),
                    },
                    finished: Observed {
                        value: state.filter(|s| s.is_finished != 0).map(|_| true),
                        changed_at_ms: finished_at,
                    },
                    ratings: Observed {
                        value: state.and_then(|s| {
                            Ratings {
                                overall: Ratings::halves(s.rating_overall),
                                performance: Ratings::halves(s.rating_performance),
                                story: Ratings::halves(s.rating_story),
                            }
                            .into_value()
                        }),
                        changed_at_ms: ratings_at,
                    },
                    review: Observed {
                        value: review.map(|r| Review {
                            title: r.title.clone(),
                            text: r.body.clone(),
                        }),
                        changed_at_ms: review.map_or(0, |r| {
                            unix_ms(parse_dt(r.changed_at.as_ref().unwrap_or(&r.updated_at)))
                        }),
                    },
                    status: Observed {
                        value: state
                            .and_then(|s| s.reading_status.as_deref())
                            .and_then(ReadingShelf::parse),
                        changed_at_ms: status_at,
                    },
                    dates: Observed {
                        value: state.and_then(|s| {
                            ReadingDates {
                                started_on: s.started_on.clone(),
                                finished_on: s.finished_on.clone(),
                            }
                            .into_value()
                        }),
                        changed_at_ms: dates_at,
                    },
                    post_review: review.is_some_and(|r| r.post_to_store == Some(1)),
                    runtime_ms,
                    store_runtime_ms: h.runtime_ms.filter(|listed| {
                        played_ms.is_some_and(|ms| ms.abs_diff(*listed) > ECHOED_RUNTIME_MS)
                    }),
                    cut,
                };
                let stamps = LocalStamps {
                    progress: progress.map(|p| p.updated_at.clone()),
                    state: state.map(|s| s.updated_at.clone()),
                    review: review.map(|r| r.updated_at.clone()),
                };
                PersonalTitle {
                    identifiers: Vec::new(),
                    stamps,
                    baseline: baselines.get(&h.product_id).cloned(),
                    product_id: h.product_id,
                    edition_id: h.edition_id,
                    work_id: h.work_id,
                    local,
                }
            })
            .collect())
    }

    /// The account's held titles (only `work_id`'s when given): product
    /// id, edition, work and runtime, one per product id, read a page at a
    /// time.
    async fn personal_sync_holdings(
        &self,
        plugin_key: &str,
        account_id: &str,
        work_id: Option<&str>,
    ) -> Result<Vec<HeldTitle>> {
        let work_filter = if work_id.is_some() {
            "AND x.work_id = ? "
        } else {
            ""
        };
        let mut out: BTreeMap<String, HeldTitle> = BTreeMap::new();
        let mut after = String::new();
        loop {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT l.product_id AS product_id, l.edition_id AS edition_id, \
                     x.work_id AS work_id, e.duration_minutes AS duration_minutes \
                     FROM holdings h \
                     JOIN store_listings l ON l.id = h.listing_id \
                     JOIN editions e ON e.id = l.edition_id \
                     JOIN expressions x ON x.id = e.expression_id \
                     WHERE h.holder_kind = 'account' AND h.plugin_key = ? AND h.account_id = ? \
                     {work_filter}AND l.product_id > ? ORDER BY l.product_id LIMIT {TITLES_PAGE}"
                ),
                [Value::from(plugin_key), Value::from(account_id)]
                    .into_iter()
                    .chain(work_id.map(Value::from))
                    .chain([Value::from(after.as_str())]),
            )
            .await
            .map_err(LibraryError::Orm)?;
            let count = rows.len();
            for row in rows {
                let product_id: String =
                    row.try_get("", "product_id").map_err(LibraryError::Orm)?;
                let edition_id: String =
                    row.try_get("", "edition_id").map_err(LibraryError::Orm)?;
                let work_id: String = row.try_get("", "work_id").map_err(LibraryError::Orm)?;
                let minutes: Option<i64> = row
                    .try_get("", "duration_minutes")
                    .map_err(LibraryError::Orm)?;
                after.clone_from(&product_id);
                out.entry(product_id.clone()).or_insert(HeldTitle {
                    product_id,
                    edition_id,
                    work_id,
                    runtime_ms: minutes
                        .and_then(|m| u64::try_from(m).ok())
                        .and_then(|m| m.checked_mul(60_000))
                        .filter(|ms| *ms > 0),
                });
            }
            if count < usize::try_from(TITLES_PAGE).unwrap_or(usize::MAX) {
                break;
            }
        }
        Ok(out.into_values().collect())
    }

    /// Writes the values a sync pulled from a store, or a plugin set, for
    /// one title ([`Self::apply_personal_pulls`] for one).
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `origin` - Who changed the values, for the events.
    /// * `title` - The title as it was read before the sync.
    /// * `pull` - The values the store holds.
    ///
    /// # Returns
    ///
    /// The fields that were written.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn apply_personal_pull(
        &self,
        user_id: i64,
        origin: ChangeOrigin<'_>,
        title: &PersonalTitle,
        pull: &PersonalPull,
    ) -> Result<PulledFields> {
        let written = self
            .apply_personal_pulls(user_id, origin, &[(title, pull.clone())])
            .await?;
        Ok(written.first().copied().unwrap_or_default())
    }

    /// Writes the values a sync pulled from a store, or a plugin set, for
    /// several titles, sharing their reads and their batches.
    ///
    /// Each part (position, title state, review) of a title is written only
    /// over the row `title` was read from: a patron's change that landed
    /// while the store was being read wins, and that field merges again next
    /// run.
    ///
    /// A review a store holds keeps the patron's choice about posting. One a
    /// plugin wrote is never posted: the patron did not write it, so it stays
    /// in the library until they save it themselves.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `origin` - Who changed the values, for the events.
    /// * `pulls` - Each title as it was read before the sync, with the
    ///   values the store holds.
    ///
    /// # Returns
    ///
    /// The fields that were written, for each of `pulls` in order.
    ///
    /// # Errors
    ///
    /// Returns the database error. The batches before it stay written.
    pub async fn apply_personal_pulls(
        &self,
        user_id: i64,
        origin: ChangeOrigin<'_>,
        pulls: &[(&PersonalTitle, PersonalPull)],
    ) -> Result<Vec<PulledFields>> {
        let mut written = vec![PulledFields::default(); pulls.len()];
        let works: Vec<String> = pulls
            .iter()
            .filter(|(_, pull)| !pull.is_empty())
            .map(|(title, _)| title.work_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if works.is_empty() {
            return Ok(written);
        }
        let before = self.personal_states(user_id, &works).await?;
        let played: Vec<String> = pulls
            .iter()
            .filter(|(_, pull)| pull.position.is_some())
            .map(|(title, _)| title.edition_id.clone())
            .collect();
        let progress = self.editions_progress(user_id, &played).await?;
        let mut shared = GuardedWrites::new(self);
        for (index, (title, pull)) in pulls.iter().enumerate() {
            let language = progress
                .get(&title.edition_id)
                .and_then(|row| row.language.as_deref());
            shared.add(index, position_write(user_id, title, pull, language))?;
            shared.add(index, state_write(user_id, title, pull))?;
            shared.add(index, review_write(user_id, title, pull, origin))?;
        }
        let applied = shared.run().await;
        // What went in before an error is still told.
        let (parts, failed) = match applied {
            Ok(parts) => (parts, None),
            Err((parts, err)) => (parts, Some(err)),
        };
        let mut moved = Vec::new();
        for (index, part) in parts {
            let (Some(fields), Some((title, pull))) = (written.get_mut(index), pulls.get(index))
            else {
                continue;
            };
            match part {
                PulledPart::Position => {
                    fields.position = true;
                    moved.push((title.edition_id.clone(), title.work_id.clone()));
                }
                PulledPart::State => {
                    fields.finished = pull.finished.is_some();
                    fields.ratings = pull.ratings.is_some();
                    fields.status = pull.status.is_some();
                    fields.dates = pull.dates.is_some();
                }
                PulledPart::Review => fields.review = true,
            }
        }
        self.publish_pulled(user_id, &moved, &works, &before, origin)
            .await;
        match failed {
            Some(err) => Err(err),
            None => Ok(written),
        }
    }

    /// Records the baselines of several titles of one account.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_personal_baselines(
        &self,
        plugin_key: &str,
        account_id: &str,
        baselines: &[(String, PersonalBaseline)],
    ) -> Result<()> {
        let now = now_str();
        let mut batches = WriteBatches::new(self.db_capabilities(), "store personal baseline");
        let mut full = Vec::new();
        for (product_id, baseline) in baselines {
            let state =
                serde_json::to_string(baseline).map_err(|err| LibraryError::Other(err.into()))?;
            // One title's delete and insert share a batch, so a failed batch
            // never leaves a title without its baseline.
            let group = vec![
                batch::exec(
                    "DELETE FROM store_personal_baseline \
                     WHERE plugin_key = ? AND account_id = ? AND product_id = ?",
                    vec![
                        batch::text(plugin_key),
                        batch::text(account_id),
                        batch::text(product_id),
                    ],
                ),
                batch::exec(
                    "INSERT INTO store_personal_baseline \
                     (plugin_key, account_id, product_id, state, synced_at) \
                     SELECT ?, ?, ?, ?, ? FROM accounts WHERE plugin_key = ? AND account_id = ?",
                    vec![
                        batch::text(plugin_key),
                        batch::text(account_id),
                        batch::text(product_id),
                        batch::text(&state),
                        batch::text(&now),
                        batch::text(plugin_key),
                        batch::text(account_id),
                    ],
                ),
            ];
            if let Some(closed) = batches.push_group(group)? {
                full.push(closed);
            }
        }
        full.extend(batches.finish());
        for statements in full {
            let operation_id = format!("store-personal-baseline-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }

    /// The store accounts a patron's change to `work_id` may sync to, as
    /// `(plugin_key, account_id)`: those linked to `user_id` that hold the
    /// work, those whose sync already runs for `user_id`, and every other
    /// account linked to `user_id` whose sync is not switched off. The last
    /// lets a store that holds no titles (a reading tracker matched by
    /// identifiers) get its first change before any full sync has named
    /// its patron; a store matched by product ids finds no titles there and
    /// does nothing.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn personal_sync_accounts_for(
        &self,
        user_id: i64,
        work_id: &str,
    ) -> Result<Vec<(String, String)>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT DISTINCT h.plugin_key AS plugin_key, h.account_id AS account_id \
             FROM holdings h \
             JOIN store_listings l ON l.id = h.listing_id \
             JOIN editions e ON e.id = l.edition_id \
             JOIN expressions x ON x.id = e.expression_id \
             JOIN account_links a ON a.plugin_key = h.plugin_key AND a.account_id = h.account_id \
             JOIN portal_identities p ON p.id = a.identity_id \
             WHERE h.holder_kind = 'account' AND x.work_id = ? AND p.user_id = ? \
             UNION SELECT s.plugin_key AS plugin_key, s.account_id AS account_id \
             FROM store_personal_sync s WHERE s.user_id = ? AND s.enabled = 1 \
             UNION SELECT a.plugin_key AS plugin_key, a.account_id AS account_id \
             FROM account_links a \
             JOIN portal_identities p ON p.id = a.identity_id \
             LEFT JOIN store_personal_sync s \
             ON s.plugin_key = a.plugin_key AND s.account_id = a.account_id \
             WHERE p.user_id = ? AND (s.enabled IS NULL OR s.enabled = 1) \
             ORDER BY plugin_key, account_id LIMIT 50",
            [
                Value::from(work_id),
                Value::from(user_id),
                Value::from(user_id),
                Value::from(user_id),
            ],
        )
        .await
        .map_err(LibraryError::Orm)?;
        rows.iter()
            .map(|row| {
                Ok((
                    row.try_get("", "plugin_key").map_err(LibraryError::Orm)?,
                    row.try_get("", "account_id").map_err(LibraryError::Orm)?,
                ))
            })
            .collect()
    }

    /// `user_id`'s review of `work_id`, when they wrote one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn user_review(&self, user_id: i64, work_id: &str) -> Result<Option<UserReview>> {
        Ok(
            user_reviews::Entity::find_by_id((user_id, work_id.to_owned()))
                .one(self.db())
                .await
                .map_err(LibraryError::Orm)?
                .map(|row| UserReview {
                    review: Review {
                        title: row.title,
                        text: row.body,
                    },
                    post_to_store: row.post_to_store == Some(1),
                    updated_at: parse_dt(&row.updated_at),
                }),
        )
    }

    /// Applies a patron's state edit and, when `review` is given, their
    /// review change as one atomic batch, so a failure leaves neither.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `work_id` - The work.
    /// * `edit` - The title-state edit (ratings, finished, tags).
    /// * `review` - `Some((review, post_to_store))` to save (`review`
    ///   `None` removes it; see [`Self::write_user_review`]), `None` to
    ///   leave the review alone.
    ///
    /// # Returns
    ///
    /// The stored title state, `None` for an unknown work.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn edit_title_state_and_review(
        &self,
        user_id: i64,
        work_id: &str,
        edit: &UserStateEdit,
        review: Option<(Option<&Review>, Option<bool>)>,
    ) -> Result<Option<crate::models::UserTitleState>> {
        let before = self.personal_state(user_id, work_id).await?;
        let now = now_str();
        let (mut statements, bump) =
            title_state_edit_statements_at(user_id, work_id, edit, &now, None);
        statements.extend(person_change(
            user_id,
            PersonKind::TitleState,
            work_id,
            &now,
        ));
        if let Some((review, post_to_store)) = review {
            statements.extend(review_statements(
                user_id,
                work_id,
                review,
                post_to_store,
                &now,
                &now,
            ));
            statements.extend(person_change(
                user_id,
                PersonKind::Review,
                work_id,
                &now,
            ));
        }
        let operation_id = format!("user-title-state-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        if let Some(bump) = bump {
            self.record_browse_change(&reply, bump, work_id);
        }
        self.publish_personal_changes(user_id, work_id, &before, ChangeOrigin::Patron)
            .await;
        self.user_title_state(user_id, work_id).await
    }

    /// Saves or removes `user_id`'s review of `work_id`.
    ///
    /// Text past [`MAX_USER_REVIEW_BYTES`] (headline past
    /// [`MAX_USER_REVIEW_TITLE_BYTES`]) is cut; blank text removes the
    /// review.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `work_id` - The work.
    /// * `review` - The review, `None` to remove it.
    /// * `post_to_store` - Whether the store sync may post it; `None` keeps
    ///   the stored choice (none made, so not posted, for a new review).
    ///
    /// # Errors
    ///
    /// Returns the database error, for example for an unknown work on an
    /// engine that checks foreign keys.
    pub async fn write_user_review(
        &self,
        user_id: i64,
        work_id: &str,
        review: Option<&Review>,
        post_to_store: Option<bool>,
    ) -> Result<()> {
        let before = self.personal_state(user_id, work_id).await?;
        let now = now_str();
        let mut statements =
            review_statements(user_id, work_id, review, post_to_store, &now, &now);
        statements.extend(person_change(user_id, PersonKind::Review, work_id, &now));
        let operation_id = format!("user-review-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        self.publish_personal_changes(user_id, work_id, &before, ChangeOrigin::Patron)
            .await;
        Ok(())
    }
}

/// The statements that store one patron's review of one work, or remove
/// it when `review` is `None` or blank.
///
/// # Arguments
///
/// * `user_id` - The patron.
/// * `work_id` - The work.
/// * `review` - The review, `None` to remove it.
/// * `post_to_store` - Whether the store sync may post it; `None` keeps the
///   stored choice (none made, so not posted, for a new review).
/// * `now` - The write time to store (`updated_at`).
/// * `changed_at` - When the text changed: `now`, or the store's change
///   time for a review the store sync pulled.
pub(crate) fn review_statements(
    user_id: i64,
    work_id: &str,
    review: Option<&Review>,
    post_to_store: Option<bool>,
    now: &str,
    changed_at: &str,
) -> Vec<bookclerk_plugin_abi::TypedDbStatement> {
    let review = review.filter(|r| !r.text.trim().is_empty());
    match review {
        // The removal is dated only when there is a review to remove. The
        // delete stays last: a guarded pull reads whether it wrote from it.
        None => vec![
            batch::exec(
                "UPDATE removed_reviews SET removed_at = ? WHERE user_id = ? AND work_id = ? \
                 AND EXISTS (SELECT 1 FROM user_reviews WHERE user_id = ? AND work_id = ?)",
                vec![
                    batch::text(changed_at),
                    batch::int(user_id),
                    batch::text(work_id),
                    batch::int(user_id),
                    batch::text(work_id),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO removed_reviews (user_id, work_id, removed_at) \
                 SELECT user_id, work_id, ? FROM user_reviews WHERE user_id = ? AND work_id = ?",
                vec![
                    batch::text(changed_at),
                    batch::int(user_id),
                    batch::text(work_id),
                ],
            ),
            batch::exec(
                "DELETE FROM user_reviews WHERE user_id = ? AND work_id = ?",
                vec![batch::int(user_id), batch::text(work_id)],
            ),
        ],
        Some(review) => {
            let title = review
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(|t| truncate_bytes(t, MAX_USER_REVIEW_TITLE_BYTES));
            let body = truncate_bytes(review.text.trim(), MAX_USER_REVIEW_BYTES);
            let post = batch::int_opt(post_to_store.map(i64::from));
            vec![
                batch::exec(
                    "UPDATE user_reviews SET title = ?, body = ?, \
                     post_to_store = COALESCE(?, post_to_store), changed_at = ?, \
                     updated_at = ? WHERE user_id = ? AND work_id = ?",
                    vec![
                        batch::text_opt(title),
                        batch::text(body),
                        post.clone(),
                        batch::text(changed_at),
                        batch::text(now),
                        batch::int(user_id),
                        batch::text(work_id),
                    ],
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO user_reviews \
                     (user_id, work_id, title, body, post_to_store, changed_at, updated_at) \
                     SELECT ?, ?, ?, ?, ?, ?, ? FROM works WHERE id = ?",
                    vec![
                        batch::int(user_id),
                        batch::text(work_id),
                        batch::text_opt(title),
                        batch::text(body),
                        post,
                        batch::text(changed_at),
                        batch::text(now),
                        batch::text(work_id),
                    ],
                ),
                batch::exec(
                    "DELETE FROM removed_reviews WHERE user_id = ? AND work_id = ?",
                    vec![batch::int(user_id), batch::text(work_id)],
                ),
            ]
        }
    }
}

/// The part of a title's pulled state one guarded group writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PulledPart {
    /// The listening position (`edition_progress`).
    Position,
    /// The finished flag, ratings, shelf and dates (`user_title_state`).
    State,
    /// The review (`user_reviews`).
    Review,
}

/// One part of a title's pulled state, to be written only over the row it
/// was merged from.
struct GuardedWrite {
    /// The part.
    part: PulledPart,
    /// The row it writes.
    table: &'static str,
    /// The table's key column next to `user_id`.
    column: &'static str,
    /// The patron.
    user_id: i64,
    /// The value of `column`.
    id: String,
    /// The row's `updated_at` when it was read; `None` when there was none.
    stamp: Option<String>,
    /// The `updated_at` this write gives the row, which no other write has.
    now: String,
    /// The statements.
    statements: Vec<TypedDbStatement>,
    /// Where the browse-revision bump sits in `statements`, when one does.
    bump: Option<usize>,
}

/// How to read one group's outcome from its batch's reply.
struct GuardedGroup {
    /// The caller's index of the title.
    index: usize,
    /// The part it writes.
    part: PulledPart,
    /// The position of the statement that asks whether it wrote.
    probe: usize,
    /// The statement before the probe removes the row when the pull does,
    /// so its count tells as well.
    removes: bool,
    /// The position of the browse-revision bump, when the group has one.
    bump: Option<usize>,
    /// The value of the row's key column.
    id: String,
}

/// Guarded writes of several titles, cut into batches the database takes.
struct GuardedWrites<'a> {
    /// The library.
    library: &'a LibraryStore,
    /// The open batch.
    open: WriteBatches,
    /// How many statements it holds.
    open_len: usize,
    /// Its groups.
    open_groups: Vec<GuardedGroup>,
    /// The closed batches with their groups, in order.
    closed: Vec<(Vec<TypedDbStatement>, Vec<GuardedGroup>)>,
}

/// What [`GuardedWrites::run`] wrote: the caller's index and the part.
type WrittenParts = Vec<(usize, PulledPart)>;

impl<'a> GuardedWrites<'a> {
    /// No writes yet.
    fn new(library: &'a LibraryStore) -> Self {
        Self {
            library,
            open: WriteBatches::new(library.db_capabilities(), "store personal state"),
            open_len: 0,
            open_groups: Vec::new(),
            closed: Vec::new(),
        }
    }

    /// Adds `write` for the title at `index`, when there is one. Its
    /// statements run only while the row is as it was read: its `updated_at`
    /// is still the stamp (or, with no stamp, the row is still missing), or
    /// is the write's own time, which only this group writes.
    ///
    /// # Errors
    ///
    /// Returns an error when a statement cannot be guarded or encoded.
    fn add(&mut self, index: usize, write: Option<GuardedWrite>) -> Result<()> {
        let Some(write) = write else {
            return Ok(());
        };
        let GuardedWrite {
            part,
            table,
            column,
            user_id,
            id,
            stamp,
            now,
            statements,
            bump,
        } = write;
        let (condition, params) = match &stamp {
            Some(stamp) => (
                format!(
                    "EXISTS (SELECT 1 FROM {table} WHERE user_id = ? AND {column} = ? \
                     AND (updated_at = ? OR updated_at = ?))"
                ),
                vec![
                    batch::int(user_id),
                    batch::text(&id),
                    batch::text(stamp),
                    batch::text(&now),
                ],
            ),
            None => (
                format!(
                    "NOT EXISTS (SELECT 1 FROM {table} WHERE user_id = ? AND {column} = ? \
                     AND updated_at <> ?)"
                ),
                vec![batch::int(user_id), batch::text(&id), batch::text(&now)],
            ),
        };
        let mut guarded = statements
            .into_iter()
            .map(|statement| batch::guarded(statement, &condition, &params))
            .collect::<Result<Vec<_>>>()?;
        let probe = guarded.len();
        guarded.push(batch::query(
            &format!("SELECT 1 FROM {table} WHERE user_id = ? AND {column} = ? AND updated_at = ?"),
            vec![batch::int(user_id), batch::text(&id), batch::text(&now)],
            1,
        ));
        let len = guarded.len();
        let group = |at: usize| GuardedGroup {
            index,
            part,
            probe: at + probe,
            removes: part == PulledPart::Review && stamp.is_some(),
            bump: bump.map(|bump| at + bump),
            id: id.clone(),
        };
        // A group too large to share a batch (a long review) goes alone,
        // after everything before it.
        match self.open.push_group(guarded.clone()) {
            Ok(None) => {}
            Ok(Some(batch)) => {
                self.closed
                    .push((batch, std::mem::take(&mut self.open_groups)));
                self.open_len = 0;
            }
            Err(_) => {
                self.close();
                self.closed.push((guarded, vec![group(0)]));
                return Ok(());
            }
        }
        self.open_groups.push(group(self.open_len));
        self.open_len += len;
        Ok(())
    }

    /// Closes the open batch, when it holds anything.
    fn close(&mut self) {
        let open = std::mem::replace(
            &mut self.open,
            WriteBatches::new(self.library.db_capabilities(), "store personal state"),
        );
        if let Some(batch) = open.finish() {
            self.closed
                .push((batch, std::mem::take(&mut self.open_groups)));
        }
        self.open_len = 0;
    }

    /// Runs the batches in order.
    ///
    /// # Returns
    ///
    /// The parts that were written; one whose row had changed is left out.
    ///
    /// # Errors
    ///
    /// Returns the first batch's error, with what was written before it.
    async fn run(mut self) -> std::result::Result<WrittenParts, (WrittenParts, LibraryError)> {
        self.close();
        let mut wrote = Vec::new();
        for (statements, groups) in self.closed {
            let operation_id = format!("store-personal-pull-{}", uuid::Uuid::new_v4());
            let reply = match self
                .library
                .execute_host_batch(batch::request(&operation_id, statements))
                .await
            {
                Ok(reply) => reply,
                Err(err) => return Err((wrote, err)),
            };
            for group in groups {
                // A pulled review removal leaves no row: it wrote when its
                // delete, the statement before the probe, took the row that
                // was read.
                let removed = group.removes
                    && group
                        .probe
                        .checked_sub(1)
                        .is_some_and(|last| batch::rows_affected(&reply, last) > 0);
                if batch::rows(&reply, group.probe).is_empty() && !removed {
                    continue;
                }
                if let Some(bump) = group.bump {
                    self.library.record_browse_change(&reply, bump, &group.id);
                }
                wrote.push((group.index, group.part));
            }
        }
        Ok(wrote)
    }
}

/// The write of the position `pull` holds for `title`, when it holds one.
///
/// # Arguments
///
/// * `user_id` - The patron.
/// * `title` - The title as it was read.
/// * `pull` - The store's values.
/// * `language` - The language of the patron's stored progress.
fn position_write(
    user_id: i64,
    title: &PersonalTitle,
    pull: &PersonalPull,
    language: Option<&str>,
) -> Option<GuardedWrite> {
    let position = pull.position.and_then(PlaybackMs::new)?;
    let now = now_str();
    // Position only: no work is passed, so a pull to the end of the
    // recording never marks the work finished outside the title state's own
    // guarded write (the store's finished flag syncs as its own field). A
    // position short of the end means the patron resumed the edition at the
    // store, so it is no longer complete here either: a play session opens a
    // complete edition at the start, which would drop the pulled position.
    let at_end = title
        .local
        .runtime_ms
        .and_then(PlaybackMs::new)
        .is_some_and(|runtime| reaches_end(position, runtime));
    let ProgressStatements { mut statements, .. } = progress_statements(
        user_id,
        &title.edition_id,
        None,
        &EditionProgressEdit {
            position: Some(position),
            duration: None,
            finished: (!at_end).then_some(false),
        },
        ProgressWrite {
            now: &now,
            position_at: Some(&store_time(pull.changed_at.position, &now)),
            cut: PositionCut::Of(title.local.cut),
            by: FinishedBy::Edit,
        },
    );
    // The store names it the last place heard, and does not say how the
    // patron got there, so it counts as heard.
    let place = super::playback::HeardPlace {
        user_id,
        edition_id: &title.edition_id,
        language,
        position,
        cut: title.local.cut,
    };
    statements.extend(place.raise(&now));
    statements.extend(person_change(
        user_id,
        PersonKind::Progress,
        &title.edition_id,
        &now,
    ));
    Some(GuardedWrite {
        part: PulledPart::Position,
        table: "edition_progress",
        column: "edition_id",
        user_id,
        id: title.edition_id.clone(),
        stamp: title.stamps.progress.clone(),
        now,
        statements,
        bump: None,
    })
}

/// The write of the finished flag, ratings, shelf and dates `pull` holds for
/// `title`, when it holds any.
fn state_write(user_id: i64, title: &PersonalTitle, pull: &PersonalPull) -> Option<GuardedWrite> {
    if pull.finished.is_none()
        && pull.ratings.is_none()
        && pull.status.is_none()
        && pull.dates.is_none()
    {
        return None;
    }
    let rating = |value: Option<u32>| match value {
        Some(halves) => FieldEdit::Set(Ratings::stars(halves)),
        None => FieldEdit::Clear,
    };
    let text = |value: Option<String>| match value {
        Some(v) => FieldEdit::Set(v),
        None => FieldEdit::Clear,
    };
    let mut edit = UserStateEdit {
        is_finished: pull.finished,
        ..UserStateEdit::default()
    };
    if let Some(ratings) = pull.ratings.as_ref() {
        let ratings = ratings.clone().unwrap_or_default();
        edit.rating_overall = rating(ratings.overall);
        edit.rating_performance = rating(ratings.performance);
        edit.rating_story = rating(ratings.story);
    }
    if let Some(status) = pull.status {
        edit.reading_status = match status {
            Some(shelf) => FieldEdit::Set(shelf),
            None => FieldEdit::Clear,
        };
    }
    if let Some(dates) = pull.dates.as_ref() {
        let dates = dates.clone().unwrap_or_default();
        edit.started_on = text(dates.started_on);
        edit.finished_on = text(dates.finished_on);
    }
    let now = now_str();
    let (mut statements, bump) = title_state_edit_statements_at(
        user_id,
        &title.work_id,
        &edit,
        &now,
        Some(FieldTimes {
            finished: &store_time(pull.changed_at.finished, &now),
            ratings: &store_time(pull.changed_at.ratings, &now),
            status: &store_time(pull.changed_at.status, &now),
            dates: &store_time(pull.changed_at.dates, &now),
        }),
    );
    statements.extend(person_change(
        user_id,
        PersonKind::TitleState,
        &title.work_id,
        &now,
    ));
    Some(GuardedWrite {
        part: PulledPart::State,
        table: "user_title_state",
        column: "work_id",
        user_id,
        id: title.work_id.clone(),
        stamp: title.stamps.state.clone(),
        now,
        statements,
        bump,
    })
}

/// The write of the review `pull` holds for `title` (or of its removal),
/// when it holds one.
fn review_write(
    user_id: i64,
    title: &PersonalTitle,
    pull: &PersonalPull,
    origin: ChangeOrigin<'_>,
) -> Option<GuardedWrite> {
    let review = pull.review.as_ref()?;
    let now = now_str();
    let changed_at = store_time(pull.changed_at.review, &now);
    // The marker goes first: once a removal ran, the row the guard reads is
    // gone.
    let mut statements: Vec<TypedDbStatement> =
        person_change(user_id, PersonKind::Review, &title.work_id, &now).into();
    statements.extend(review_statements(
        user_id,
        &title.work_id,
        review.as_ref(),
        match origin {
            ChangeOrigin::Plugin(_) => Some(false),
            ChangeOrigin::Patron
            | ChangeOrigin::Store(_)
            | ChangeOrigin::Library
            | ChangeOrigin::Import
            | ChangeOrigin::Host => None,
        },
        &now,
        &changed_at,
    ));
    Some(GuardedWrite {
        part: PulledPart::Review,
        table: "user_reviews",
        column: "work_id",
        user_id,
        id: title.work_id.clone(),
        stamp: title.stamps.review.clone(),
        now,
        statements,
        bump: None,
    })
}

/// One title a store account holds.
#[derive(Debug, Clone)]
pub(super) struct HeldTitle {
    /// The store's product id.
    pub(super) product_id: String,
    /// The edition the listing is.
    pub(super) edition_id: String,
    /// The edition's work.
    pub(super) work_id: String,
    /// The edition's catalog runtime, milliseconds.
    pub(super) runtime_ms: Option<u64>,
}

/// An identifier row as the ABI's [`bookclerk_plugin_abi::Identifier`];
/// `None` for a scheme this build does not know. An empty marketplace is
/// none.
fn abi_identifier(
    scheme: &str,
    value: String,
    marketplace: String,
) -> Option<bookclerk_plugin_abi::Identifier> {
    use bookclerk_plugin_abi::IdentifierScheme as Abi;
    use bookclerk_resolve::IdentifierScheme as Stored;
    let scheme = match Stored::parse(scheme)? {
        Stored::Isbn => Abi::Isbn,
        Stored::Asin => Abi::Asin,
        Stored::OpenLibraryEdition => Abi::OpenLibraryEdition,
        Stored::OpenLibraryWork => Abi::OpenLibraryWork,
        Stored::HardcoverBook => Abi::HardcoverBook,
        Stored::HardcoverEdition => Abi::HardcoverEdition,
        Stored::CatalogEdition => Abi::CatalogEdition,
        Stored::CatalogWork => Abi::CatalogWork,
        Stored::SourceEdition => Abi::SourceEdition,
        Stored::SourceWork => Abi::SourceWork,
    };
    Some(bookclerk_plugin_abi::Identifier {
        scheme,
        value,
        marketplace: (!marketplace.is_empty()).then_some(marketplace),
    })
}

/// The order identifiers go to a store matched by them: the stores' own
/// work and edition ids, then ISBNs, then the rest, so the cap keeps the
/// ones a store matches best.
fn identifier_rank(scheme: bookclerk_plugin_abi::IdentifierScheme) -> u8 {
    use bookclerk_plugin_abi::IdentifierScheme as Abi;
    match scheme {
        Abi::HardcoverBook | Abi::OpenLibraryWork | Abi::CatalogWork => 0,
        Abi::HardcoverEdition | Abi::OpenLibraryEdition | Abi::CatalogEdition => 1,
        Abi::Isbn => 2,
        // One other source's own ids, which few stores know.
        Abi::Asin | Abi::SourceEdition | Abi::SourceWork => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_resolve::IdentifierScheme as Stored;

    #[test]
    fn every_stored_scheme_reaches_a_store_in_rank_order() {
        // Work ids, then edition ids, then ISBNs, then the rest.
        let ranks = [
            (Stored::OpenLibraryWork, 0),
            (Stored::HardcoverBook, 0),
            (Stored::CatalogWork, 0),
            (Stored::OpenLibraryEdition, 1),
            (Stored::HardcoverEdition, 1),
            (Stored::CatalogEdition, 1),
            (Stored::Isbn, 2),
            (Stored::Asin, 3),
            (Stored::SourceEdition, 3),
            (Stored::SourceWork, 3),
        ];
        for (stored, rank) in ranks {
            let id = abi_identifier(stored.as_str(), "value".into(), String::new())
                .unwrap_or_else(|| panic!("{stored:?} has a contract scheme"));
            // The scheme comes back as the one it was stored under.
            assert_eq!(super::super::wanted_titles::stored_scheme(id.scheme), stored);
            assert_eq!(identifier_rank(id.scheme), rank, "{stored:?}");
            assert_eq!(id.marketplace, None);
        }
        assert!(abi_identifier("unknown", "value".into(), String::new()).is_none());
    }
}
