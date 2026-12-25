//! A person's own state that follows them across linked libraries
//! (`docs/adr/person-state.md`).
//!
//! Five tables carry it:
//!
//! - `person_links`: the links this install exchanges a person's state
//!   over, each bound to one local user (`library:<id>` on a branch for the
//!   library it joined, `node:<id>` on a library for a branch node), with
//!   how far this side has pulled the other's records.
//! - `person_records`: the newest version of every record this install
//!   holds for a person, keyed by kind and record key
//!   ([`bookclerk_node_proto::PersonState::key`]), with the local row it
//!   applied to (`target`) and the link it came from (`via_link`, empty for
//!   a local write).
//! - `person_outbox`: records waiting to go out on one link. A record is
//!   queued on every link of its person except the one it came from, in
//!   the same write that stores it, so a forward exists only for a record
//!   that was taken.
//! - `person_changes`: local writes not yet turned into records. Each
//!   write to a person's progress, bookmarks, title state, reviews, follows
//!   or taste exclusions adds one in its own batch (when the person has a
//!   link); the exchange turns them into records ([`LibraryStore::materialize_person_changes`])
//!   before it sends.
//! - `entity_catalog_ids`: the global catalog id of a local work, edition,
//!   series or contributor, once the catalog assigned one. Records name
//!   things by it first and by strong identifiers otherwise.
//!
//! A received record is taken only when it is newer than the one held for
//! the same person, kind and key (last writer wins on the version), each in
//! one atomic batch whose statements are guarded by that version. It is then
//! written into the person's own table through the same store writes the
//! web app uses ([`LibraryStore::apply_pending_person_records`]), so that
//! library's own events and taste counters move. That write adds a change
//! marker like any other; the marker turns into nothing because the state
//! it reads back equals the record already held for that row, which is
//! what stops a record from echoing back.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_node_proto::{
    is_language_code, BookmarkState, EntityIdentifier, EntityKind, EntityRef, FollowState, Hlc, ItemRef,
    LookupIdentifier, LookupScheme, PersonKind, PersonRecord, PersonState, Present, ProgressState,
    MAX_BOOKMARK_TITLE_BYTES, MAX_PERSON_BATCH_BYTES, MAX_PERSON_RECORDS,
    MAX_RATING_TENTHS, MAX_REF_IDENTIFIERS,
};
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use sea_orm::{QueryResult, Value};
use serde::{Deserialize, Serialize};

use super::personal_events::{ChangeOrigin, PersonalState};
use super::playback::{PlaybackMs, EditionProgressEdit, MAX_BOOKMARKS_PER_EDITION};
use super::user_title_state::FieldEdit;
use super::{now_str, DiscoverSubject, FollowKind, LibraryStore, TasteWorkId};
use crate::error::{LibraryError, Result};
use crate::store_support::{batch, bump, LiveTopic};

/// Most change markers one [`LibraryStore::materialize_person_changes`]
/// pass turns into records.
pub const PERSON_CHANGES_PAGE: u64 = 200;

/// Most pages of one work's markers [`LibraryStore::settle_work_changes`]
/// turns into records, so writes that keep coming cannot hold it.
const WORK_CHANGES_PAGES: usize = 50;

/// Most pending records one [`LibraryStore::apply_pending_person_records`]
/// pass writes.
pub const PERSON_APPLY_PAGE: u64 = 200;

/// Most pages one [`LibraryStore::apply_pending_person_records`] call
/// reads, so a pass stays bounded.
pub const PERSON_APPLY_PAGES: usize = 10;

/// How far a received runtime may differ from the edition's own before
/// a progress position is not carried over, in parts per thousand.
const RUNTIME_TOLERANCE_PERMILLE: u64 = 10;

/// `person_records.applied`: waiting for its local row.
const APPLY_PENDING: i64 = 0;

/// Days a removal record (tombstone) is kept after its last write.
pub const PERSON_TOMBSTONE_DAYS: i64 = 180;

/// Tombstones one sweep drops at most.
const PERSON_SWEEP_PAGE: u64 = 200;

/// Hours between two reconciles of one link.
pub const PERSON_RECONCILE_INTERVAL_HOURS: i64 = 24;

/// Days a library card's link may go without an exchange before it is let
/// go ([`LibraryStore::retire_idle_person_links`]).
pub const PERSON_IDLE_LINK_DAYS: i64 = 30;

/// `at` as the RFC 3339 text, to the millisecond, stored in the person
/// tables' time columns.
fn stamp(at: chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
/// `person_records.applied`: written into (or read from) its local row.
pub const APPLY_DONE: i64 = 1;
/// `person_records.applied`: known here but not carried into a row (a
/// progress position whose edition differs, or a record a newer one for
/// the same row replaced).
const APPLY_SKIPPED: i64 = 2;

/// The marker a local write adds for a person's state, in the write's own
/// batch, when the person exchanges state over any link.
///
/// Two statements: the first gives a marker already there a new token, the
/// second adds one when there is none. A pass that turned the marker into
/// a record deletes it only while it still carries the token that pass
/// read, so a write that lands during the pass leaves its marker behind.
///
/// # Arguments
///
/// * `user_id` - The person.
/// * `kind` - What changed.
/// * `local_ref` - The local row: an edition id (progress), a bookmark id,
///   a work id (title state, review, exclusion) or `<kind>:<entity id>`
///   (follow).
/// * `now` - The write's time.
pub fn person_change(
    user_id: i64,
    kind: PersonKind,
    local_ref: &str,
    now: &str,
) -> [TypedDbStatement; 2] {
    person_change_if(user_id, kind, local_ref, now, "1 = 1", &[])
}

/// [`person_change`], written only when the SQL condition `condition`
/// (with its parameters `params`) holds when the marker is written: for a
/// batch whose state change is itself conditional, so a write that
/// changed nothing leaves no marker.
pub fn person_change_if(
    user_id: i64,
    kind: PersonKind,
    local_ref: &str,
    now: &str,
    condition: &str,
    params: &[DbValue],
) -> [TypedDbStatement; 2] {
    let token = uuid::Uuid::new_v4().to_string();
    let mut update = vec![
        batch::text(&token),
        batch::text(now),
        batch::int(user_id),
        batch::text(kind.as_str()),
        batch::text(local_ref),
    ];
    update.extend(params.iter().cloned());
    let mut insert = vec![
        batch::int(user_id),
        batch::text(kind.as_str()),
        batch::text(local_ref),
        batch::text(now),
        batch::text(&token),
        batch::int(user_id),
    ];
    insert.extend(params.iter().cloned());
    [
        batch::exec(
            &format!(
                "UPDATE person_changes SET token = ?, changed_at = ?, split_with = '' \
                 WHERE user_id = ? AND kind = ? AND local_ref = ? AND {condition}"
            ),
            update,
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO person_changes \
                 (user_id, kind, local_ref, changed_at, token) \
                 SELECT ?, ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM person_links WHERE user_id = ?) AND {condition}"
            ),
            insert,
        ),
    ]
}

/// The markers a work split adds for each linked person's row of `kind` on
/// the split work: one for the copy on `new_id`, and one for the original,
/// whose strongest identifier may have moved to the new work, so that no
/// library knows its state under the name it has now.
///
/// Each names the other work in `split_with`, for
/// [`LibraryStore::split_record`]. A local write still waiting on the
/// original keeps its own marker.
///
/// # Arguments
///
/// * `kind` - [`PersonKind::TitleState`] or [`PersonKind::Review`].
/// * `table` - The kind's table, keyed `(user_id, work_id)`, with an
///   `updated_at`.
/// * `work_id` - The work split.
/// * `new_id` - The new work; nothing is marked when it does not exist.
pub(super) fn split_change_markers(
    kind: PersonKind,
    table: &'static str,
    work_id: &str,
    new_id: &str,
) -> [TypedDbStatement; 2] {
    [(new_id, work_id), (work_id, new_id)].map(|(local_ref, other)| {
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO person_changes \
                 (user_id, kind, local_ref, changed_at, token, split_with) \
                 SELECT s.user_id, ?, ?, s.updated_at, ?, ? FROM {table} s \
                 WHERE s.work_id = ? \
                 AND EXISTS (SELECT 1 FROM person_links l WHERE l.user_id = s.user_id) \
                 AND EXISTS (SELECT 1 FROM works w WHERE w.id = ?)"
            ),
            vec![
                batch::text(kind.as_str()),
                batch::text(local_ref),
                batch::text(&uuid::Uuid::new_v4().to_string()),
                batch::text(other),
                batch::text(work_id),
                batch::text(new_id),
            ],
        )
    })
}

/// The marker for a Discover subject's write: only a first-party user's
/// state follows them.
pub fn subject_change(
    subject: &DiscoverSubject,
    kind: PersonKind,
    local_ref: &str,
    now: &str,
) -> Vec<TypedDbStatement> {
    match subject {
        DiscoverSubject::User(user_id) => person_change(*user_id, kind, local_ref, now).into(),
        DiscoverSubject::Operator | DiscoverSubject::Portal(_) => Vec::new(),
    }
}

/// Change markers for everything the person holds now, so state from
/// before their first link becomes records on the next pass. A row whose
/// record is already current produces nothing then.
fn seed_changes(user_id: i64, now: &str) -> Vec<TypedDbStatement> {
    let subject = DiscoverSubject::User(user_id).key();
    let token = uuid::Uuid::new_v4().to_string();
    let by_user = |kind: PersonKind, column: &str, table: &str| {
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO person_changes \
                 (user_id, kind, local_ref, changed_at, token) \
                 SELECT user_id, ?, {column}, ?, ? FROM {table} WHERE user_id = ?"
            ),
            vec![
                batch::text(kind.as_str()),
                batch::text(now),
                batch::text(&token),
                batch::int(user_id),
            ],
        )
    };
    vec![
        by_user(PersonKind::Progress, "edition_id", "edition_progress"),
        by_user(PersonKind::Bookmark, "id", "bookmarks"),
        by_user(PersonKind::TitleState, "work_id", "user_title_state"),
        by_user(PersonKind::Review, "work_id", "user_reviews"),
        batch::exec(
            "INSERT OR IGNORE INTO person_changes (user_id, kind, local_ref, changed_at, token) \
             SELECT ?, ?, entity_kind || ':' || entity_id, ?, ? FROM patron_follows \
             WHERE subject_key = ?",
            vec![
                batch::int(user_id),
                batch::text(PersonKind::Follow.as_str()),
                batch::text(now),
                batch::text(&token),
                batch::text(&subject),
            ],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO person_changes (user_id, kind, local_ref, changed_at, token) \
             SELECT DISTINCT p.user_id, ?, r.work_id, ?, ? FROM title_requests r \
             JOIN portal_identities p ON p.id = r.identity_id \
             WHERE p.user_id = ? AND r.status <> 'cancelled'",
            vec![
                batch::text(PersonKind::Wish.as_str()),
                batch::text(now),
                batch::text(&token),
                batch::int(user_id),
            ],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO person_changes (user_id, kind, local_ref, changed_at, token) \
             SELECT ?, ?, work_id, ?, ? FROM discover_taste_exclusions WHERE subject_key = ?",
            vec![
                batch::int(user_id),
                batch::text(PersonKind::Exclusion.as_str()),
                batch::text(now),
                batch::text(&token),
                batch::text(&subject),
            ],
        ),
        by_user(PersonKind::Notified, "work_id", "person_notified_works"),
    ]
    .into_iter()
    .chain(held::held_change_markers(user_id, now, &token))
    .collect()
}

/// The `local_ref` of a follow.
pub fn follow_ref(kind: FollowKind, entity_id: &str) -> String {
    format!("{}:{entity_id}", kind.as_str())
}

/// One link a person's state goes over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonLink {
    /// `library:<library id>` on a branch, `node:<node id>` on a library.
    pub link_id: String,
    /// The local user bound to it.
    pub user_id: i64,
    /// The other side's `next` this side last stored (a branch's pull
    /// cursor on the library).
    pub pulled_after: u64,
}

/// What [`LibraryStore::receive_person_records`] took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonReceipt {
    /// Records newer than what was held, now stored.
    pub applied: u32,
    /// Records at or behind what was held, dropped.
    pub stale: u32,
}

/// One page of a link's outbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonOutboxPage {
    /// The records, at most [`MAX_PERSON_RECORDS`], each named once.
    pub records: Vec<PersonRecord>,
    /// The cursor to acknowledge once these are stored on the other side.
    pub next: u64,
    /// True when more rows wait after these.
    pub more: bool,
}

/// One stored record, as read back.
#[derive(Debug, Clone)]
struct StoredRecord {
    /// `person_records.record_key`.
    record_key: String,
    /// The version.
    hlc: Hlc,
    /// The record.
    state: PersonState,
    /// `person_records.applied`.
    applied: i64,
}

/// Maps a database error.
fn orm(err: sea_orm::DbErr) -> LibraryError {
    LibraryError::Orm(err)
}

/// Reads a text column.
pub fn text_col(row: &QueryResult, column: &str) -> Result<String> {
    row.try_get("", column).map_err(orm)
}

/// Reads a nullable text column.
fn text_opt_col(row: &QueryResult, column: &str) -> Result<Option<String>> {
    row.try_get("", column).map_err(orm)
}

/// Reads an integer column.
pub fn int_col(row: &QueryResult, column: &str) -> Result<i64> {
    row.try_get("", column).map_err(orm)
}

/// Parses a stored record row (`record_key`, `version`, `body`, `target`,
/// `applied`); `None` for a row this binary cannot read.
fn stored_record(row: &QueryResult) -> Result<Option<StoredRecord>> {
    let version = text_col(row, "version")?;
    let body = text_col(row, "body")?;
    let (Some(hlc), Ok(state)) = (
        Hlc::decode(&version),
        serde_json::from_str::<PersonState>(&body),
    ) else {
        return Ok(None);
    };
    Ok(Some(StoredRecord {
        record_key: text_col(row, "record_key")?,
        hlc,
        state,
        applied: int_col(row, "applied")?,
    }))
}

/// Serializes a record's body.
fn body_json(state: &PersonState) -> Result<String> {
    serde_json::to_string(state)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("person record: {err}")))
}

/// A rating (0 to 5 stars) in tenths of a star, to the nearest tenth.
pub fn tenths(rating: Option<f64>) -> Option<u16> {
    let scaled = rating.filter(|r| r.is_finite())?.clamp(0.0, 5.0) * 10.0;
    (0..=MAX_RATING_TENTHS).find(|t| (f64::from(*t) - scaled).abs() <= 0.5)
}

/// A rating in tenths of a star as stars.
fn stars(tenths: Option<u16>) -> FieldEdit<f64> {
    match tenths {
        Some(t) => FieldEdit::Set(f64::from(t) / 10.0),
        None => FieldEdit::Clear,
    }
}

/// Tags from their stored whitespace-separated text, sorted and without
/// repeats.
pub fn tag_list(tags: Option<&str>) -> Vec<String> {
    let set: BTreeSet<String> = tags
        .unwrap_or("")
        .split_whitespace()
        .filter(|t| {
            t.len() <= bookclerk_node_proto::MAX_PERSON_TAG_BYTES
                && !t.chars().any(char::is_control)
        })
        .map(str::to_string)
        .collect();
    set.into_iter()
        .take(bookclerk_node_proto::MAX_PERSON_TAGS)
        .collect()
}

/// The same state, compared as a reader sees it: the record kind, its
/// local row and its state, ignoring how the item is named.
fn same_state(a: &PersonState, b: &PersonState) -> bool {
    match (a, b) {
        (PersonState::Progress { state: x, .. }, PersonState::Progress { state: y, .. }) => x == y,
        (
            PersonState::Bookmark {
                bookmark: i,
                state: x,
                ..
            },
            PersonState::Bookmark {
                bookmark: j,
                state: y,
                ..
            },
        ) => {
            // The runtime describes the recording, not the person's state.
            i == j
                && match (x, y) {
                    (Some(x), Some(y)) => x.position_ms == y.position_ms && x.title == y.title,
                    (None, None) => true,
                    _ => false,
                }
        }
        (PersonState::TitleState { state: x, .. }, PersonState::TitleState { state: y, .. }) => {
            match (x, y) {
                (Some(x), Some(y)) => title_state::same_title_state(x, y),
                (None, None) => true,
                _ => false,
            }
        }
        (PersonState::Review { state: x, .. }, PersonState::Review { state: y, .. }) => {
            match (x, y) {
                (Some(x), Some(y)) => title_state::same_review(x, y),
                (None, None) => true,
                _ => false,
            }
        }
        (PersonState::Follow { state: x, .. }, PersonState::Follow { state: y, .. }) => x == y,
        (PersonState::Exclusion { state: x, .. }, PersonState::Exclusion { state: y, .. }) => {
            x == y
        }
        // A wish is open or not; its title and people only help a library
        // that does not know the book place it.
        (PersonState::Wish { state: x, .. }, PersonState::Wish { state: y, .. }) => {
            x.is_some() == y.is_some()
        }
        (PersonState::Held { state: x, .. }, PersonState::Held { state: y, .. }) => x == y,
        (PersonState::Notified { state: x, .. }, PersonState::Notified { state: y, .. }) => x == y,
        _ => false,
    }
}

/// The same record with its state removed: the tombstone of whatever it
/// named.
fn tombstone_of(state: &PersonState) -> PersonState {
    match state {
        PersonState::Progress { edition, .. } => PersonState::Progress {
            edition: edition.clone(),
            state: None,
        },
        PersonState::Bookmark {
            edition, bookmark, ..
        } => PersonState::Bookmark {
            edition: edition.clone(),
            bookmark: bookmark.clone(),
            state: None,
        },
        PersonState::TitleState { work, .. } => PersonState::TitleState {
            work: work.clone(),
            state: None,
        },
        PersonState::Review { work, .. } => PersonState::Review {
            work: work.clone(),
            state: None,
        },
        PersonState::Follow { entity, .. } => PersonState::Follow {
            entity: entity.clone(),
            state: None,
        },
        PersonState::Exclusion { work, .. } => PersonState::Exclusion {
            work: work.clone(),
            state: None,
        },
        PersonState::Wish { work, .. } => PersonState::Wish {
            work: work.clone(),
            state: None,
        },
        PersonState::Held { work, .. } => PersonState::Held {
            work: work.clone(),
            state: None,
        },
        PersonState::Notified { work, .. } => PersonState::Notified {
            work: work.clone(),
            state: None,
        },
    }
}

/// A follow kind as the protocol names it.
fn entity_kind(kind: FollowKind) -> EntityKind {
    match kind {
        FollowKind::Series => EntityKind::Series,
        FollowKind::Author => EntityKind::Author,
        FollowKind::Narrator => EntityKind::Narrator,
    }
}

/// A protocol entity kind as a follow kind.
fn follow_kind(kind: EntityKind) -> FollowKind {
    match kind {
        EntityKind::Series => FollowKind::Series,
        EntityKind::Author => FollowKind::Author,
        EntityKind::Narrator => FollowKind::Narrator,
    }
}

impl LibraryStore {
    /// Writes a change marker on its own, for a store write that is not
    /// one atomic batch.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn note_person_change(&self, marker: Vec<TypedDbStatement>) -> Result<()> {
        if marker.is_empty() {
            return Ok(());
        }
        let operation_id = format!("person-change-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, marker))
            .await?;
        Ok(())
    }

    /// Wakes the branch nodes of `user_id`'s links other than `except`,
    /// so they pull what waits for them. Best effort: a missed wake is
    /// caught by the branch's next poll.
    async fn wake_person_nodes(&self, user_id: i64, except: &str) {
        let rows = match bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT link_id FROM person_links WHERE user_id = ? AND link_id <> ?",
            [Value::from(user_id), Value::from(except)],
        )
        .await
        {
            Ok(rows) => rows,
            Err(err) => {
                tracing::debug!(error = %err, "could not list a person's links to wake");
                return;
            }
        };
        for row in &rows {
            let Ok(link_id) = text_col(row, "link_id") else {
                continue;
            };
            if let Some(node_id) = link_id.strip_prefix("node:") {
                crate::store_support::node_queue::notify_node(
                    self,
                    node_id,
                    crate::store_support::node_queue::NodeMessage::PersonChanged {},
                )
                .await;
            }
        }
    }

    /// The link `link_id`, when this install exchanges state over it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_link(&self, link_id: &str) -> Result<Option<PersonLink>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT link_id, user_id, pulled_after FROM person_links WHERE link_id = ?",
            [Value::from(link_id)],
        )
        .await
        .map_err(orm)?;
        rows.first()
            .map(|row| {
                Ok(PersonLink {
                    link_id: text_col(row, "link_id")?,
                    user_id: int_col(row, "user_id")?,
                    pulled_after: u64::try_from(int_col(row, "pulled_after")?).unwrap_or(0),
                })
            })
            .transpose()
    }

    /// Binds `link_id` to `user_id` for the exchange.
    ///
    /// A new link (or one bound to another user before) starts with every
    /// record this install holds for the person queued on it, so the other
    /// side catches up on what changed before the link existed. A link
    /// already bound to the user is left as it is.
    ///
    /// # Returns
    ///
    /// True when the link was new or rebound.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn bind_person_link(&self, link_id: &str, user_id: i64) -> Result<bool> {
        if let Some(link) = self.person_link(link_id).await? {
            if link.user_id == user_id {
                return Ok(false);
            }
        }
        let now = now_str();
        let statements = vec![
            batch::exec(
                "DELETE FROM person_outbox WHERE link_id = ?",
                vec![batch::text(link_id)],
            ),
            batch::exec(
                "DELETE FROM person_links WHERE link_id = ?",
                vec![batch::text(link_id)],
            ),
            // Cards the link brought for the person it was bound to before.
            linked_cards::forget_linked_cards(link_id),
            batch::exec(
                "INSERT INTO person_links (link_id, user_id, pulled_after, created_at, seen_at) \
                 VALUES (?, ?, 0, ?, ?)",
                vec![
                    batch::text(link_id),
                    batch::int(user_id),
                    batch::text(&now),
                    batch::text(&now),
                ],
            ),
            batch::exec(
                "INSERT INTO person_outbox (link_id, user_id, kind, record_key, created_at) \
                 SELECT ?, user_id, kind, record_key, ? FROM person_records \
                 WHERE user_id = ?",
                vec![batch::text(link_id), batch::text(&now), batch::int(user_id)],
            ),
        ];
        let mut statements = statements;
        statements.extend(seed_changes(user_id, &now));
        let operation_id = format!("person-link-bind-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(true)
    }

    /// Notes that the clerk on `link_id` exchanged records now, at most
    /// once an hour, so [`Self::retire_idle_person_links`] keeps it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn touch_person_link(
        &self,
        link_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<()> {
        let hour_ago = stamp(now - chrono::Duration::hours(1));
        let statements = vec![batch::exec(
            "UPDATE person_links SET seen_at = ? WHERE link_id = ? AND seen_at < ?",
            vec![
                batch::text(&stamp(now)),
                batch::text(link_id),
                batch::text(&hour_ago),
            ],
        )];
        let operation_id = format!("person-link-seen-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Lets go of the links whose ids start with `prefix` and whose clerk
    /// exchanged nothing for `PERSON_IDLE_LINK_DAYS`: their queues and
    /// bindings are dropped, and what came over them stays, as the
    /// person's own writes here. A clerk that comes back is bound again,
    /// and everything is queued for it once more.
    ///
    /// # Arguments
    ///
    /// * `prefix` - The links' common start, such as `clerk:`.
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// How many links were let go.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn retire_idle_person_links(
        &self,
        prefix: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<usize> {
        let cutoff = stamp(now - chrono::Duration::days(PERSON_IDLE_LINK_DAYS));
        // The ids from `prefix` up to the next prefix of the same length.
        let mut end = prefix.to_string();
        let Some(last) = end.pop() else {
            return Ok(0);
        };
        end.push(char::from_u32(u32::from(last) + 1).unwrap_or(char::MAX));
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT link_id FROM person_links \
             WHERE link_id >= ? AND link_id < ? AND seen_at < ? ORDER BY link_id LIMIT 50",
            [
                Value::from(prefix),
                Value::from(end.as_str()),
                Value::from(cutoff.as_str()),
            ],
        )
        .await
        .map_err(orm)?;
        let mut retired = 0;
        for row in &rows {
            let link_id = text_col(row, "link_id")?;
            let idle = "EXISTS (SELECT 1 FROM person_links WHERE link_id = ? AND seen_at < ?)";
            let params = [batch::text(&link_id), batch::text(&cutoff)];
            let statements = vec![
                batch::guarded(
                    batch::exec(
                        "DELETE FROM person_outbox WHERE link_id = ?",
                        vec![batch::text(&link_id)],
                    ),
                    idle,
                    &params,
                )?,
                batch::guarded(linked_cards::forget_linked_cards(&link_id), idle, &params)?,
                batch::exec(
                    "DELETE FROM person_links WHERE link_id = ? AND seen_at < ?",
                    params.to_vec(),
                ),
            ];
            let operation_id = format!("person-link-retire-{}", uuid::Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            retired += usize::from(batch::rows_affected(&reply, 2) > 0);
        }
        Ok(retired)
    }

    /// Stores how far this side has pulled the other side's records.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_person_pulled(&self, link_id: &str, after: u64) -> Result<()> {
        let after = i64::try_from(after)
            .map_err(|_| LibraryError::Invalid("pull cursor out of range".into()))?;
        let statements = vec![batch::exec(
            "UPDATE person_links SET pulled_after = ? WHERE link_id = ?",
            vec![batch::int(after), batch::text(link_id)],
        )];
        let operation_id = format!("person-link-pulled-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The global catalog id recorded for a local row, if any.
    async fn catalog_id_of(&self, target_kind: &str, target_id: &str) -> Result<Option<String>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT catalog_id FROM entity_catalog_ids WHERE target_kind = ? AND target_id = ?",
            [Value::from(target_kind), Value::from(target_id)],
        )
        .await
        .map_err(orm)?;
        rows.first()
            .map(|row| text_col(row, "catalog_id"))
            .transpose()
    }

    /// The local row a global catalog id names, if any.
    async fn target_of_catalog(&self, target_kind: &str, catalog: &str) -> Result<Option<String>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT target_id FROM entity_catalog_ids WHERE target_kind = ? AND catalog_id = ?",
            [Value::from(target_kind), Value::from(catalog)],
        )
        .await
        .map_err(orm)?;
        rows.first()
            .map(|row| text_col(row, "target_id"))
            .transpose()
    }

    /// Records the global catalog id of a local work, edition, series or
    /// contributor (`target_kind` `work`, `edition`, `series` or
    /// `contributor`), replacing any it had. An id already recorded for
    /// another row is refused.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for an unknown kind or a malformed id; the
    /// database error otherwise.
    pub async fn set_entity_catalog_id(
        &self,
        target_kind: &str,
        target_id: &str,
        catalog_id: &str,
    ) -> Result<()> {
        let letter = match target_kind {
            "work" => b'W',
            "edition" => b'E',
            "series" => b'S',
            "contributor" => b'P',
            _ => return Err(LibraryError::Invalid("unknown catalog target kind".into())),
        };
        if !bookclerk_node_proto::is_catalog_id(catalog_id, letter) {
            return Err(LibraryError::Invalid("malformed catalog id".into()));
        }
        let now = now_str();
        let statements = vec![
            batch::exec(
                "DELETE FROM entity_catalog_ids WHERE target_kind = ? AND target_id = ?",
                vec![batch::text(target_kind), batch::text(target_id)],
            ),
            batch::exec(
                "INSERT INTO entity_catalog_ids (target_kind, target_id, catalog_id, created_at) \
                 VALUES (?, ?, ?, ?)",
                vec![
                    batch::text(target_kind),
                    batch::text(target_id),
                    batch::text(catalog_id),
                    batch::text(&now),
                ],
            ),
        ];
        let operation_id = format!("entity-catalog-id-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Identifier rows of one query as reference identifiers: strong
    /// schemes first, at most [`MAX_REF_IDENTIFIERS`], well formed only.
    fn lookup_ids(rows: &[QueryResult]) -> Result<Vec<LookupIdentifier>> {
        let mut ids = BTreeSet::new();
        for row in rows {
            let Some(scheme) = LookupScheme::parse(&text_col(row, "scheme")?) else {
                continue;
            };
            let marketplace = if scheme.is_scoped() {
                text_col(row, "marketplace")?.to_ascii_lowercase()
            } else {
                String::new()
            };
            let id = LookupIdentifier {
                scheme,
                value: text_col(row, "value")?,
                marketplace,
            };
            if id.is_well_formed() {
                ids.insert(id);
            }
        }
        let rank = |id: &LookupIdentifier| match id.scheme {
            LookupScheme::Asin => 0,
            LookupScheme::OpenlibraryEdition => 1,
            LookupScheme::OpenlibraryWork => 2,
            LookupScheme::Isbn => 3,
        };
        let mut ids: Vec<LookupIdentifier> = ids.into_iter().collect();
        ids.sort_by_key(|id| (rank(id), id.clone()));
        ids.truncate(MAX_REF_IDENTIFIERS);
        Ok(ids)
    }

    /// How a local edition is named to other libraries.
    async fn edition_ref(&self, edition_id: &str) -> Result<ItemRef> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT scheme, value, marketplace FROM edition_identifiers WHERE edition_id = ?",
            [Value::from(edition_id)],
        )
        .await
        .map_err(orm)?;
        Ok(ItemRef {
            catalog: self.catalog_id_of("edition", edition_id).await?,
            ids: Self::lookup_ids(&rows)?,
        })
    }

    /// How a local work is named to other libraries: its own identifiers,
    /// then its editions'.
    async fn work_ref(&self, work_id: &str) -> Result<ItemRef> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT scheme, value, '' AS marketplace FROM work_identifiers WHERE work_id = ? \
             UNION SELECT i.scheme, i.value, i.marketplace FROM edition_identifiers i \
             JOIN editions e ON e.id = i.edition_id \
             JOIN expressions x ON x.id = e.expression_id WHERE x.work_id = ?",
            [Value::from(work_id), Value::from(work_id)],
        )
        .await
        .map_err(orm)?;
        Ok(ItemRef {
            catalog: self.catalog_id_of("work", work_id).await?,
            ids: Self::lookup_ids(&rows)?,
        })
    }

    /// How a local series or contributor is named to other libraries.
    async fn entity_ref(&self, kind: FollowKind, entity_id: &str) -> Result<EntityRef> {
        let (sql, target_kind) = match kind {
            FollowKind::Series => (
                "SELECT scheme, marketplace, value FROM series_identifiers WHERE series_id = ?",
                "series",
            ),
            FollowKind::Author | FollowKind::Narrator => (
                "SELECT scheme, marketplace, value FROM contributor_identifiers \
                 WHERE contributor_id = ?",
                "contributor",
            ),
        };
        let rows = bookclerk_db_exec::query_canonical(self.db(), sql, [Value::from(entity_id)])
            .await
            .map_err(orm)?;
        let mut ids = BTreeSet::new();
        for row in &rows {
            let id = EntityIdentifier {
                scheme: text_col(row, "scheme")?,
                value: text_col(row, "value")?,
                marketplace: text_col(row, "marketplace")?.to_ascii_lowercase(),
            };
            if id.is_well_formed() {
                ids.insert(id);
            }
        }
        Ok(EntityRef {
            kind: entity_kind(kind),
            catalog: self.catalog_id_of(target_kind, entity_id).await?,
            ids: ids.into_iter().take(MAX_REF_IDENTIFIERS).collect(),
        })
    }

    /// The person's current state for one local row, read from its own
    /// table, as a record; `Ok(None)` when the row cannot be named to
    /// other libraries (no catalog id and no identifier).
    async fn local_state(
        &self,
        user_id: i64,
        kind: PersonKind,
        local_ref: &str,
        held: Option<&StoredRecord>,
    ) -> Result<Option<PersonState>> {
        let state = match kind {
            PersonKind::Progress => {
                let progress = self.edition_progress(user_id, local_ref).await?;
                // A position the player saved without a duration is
                // measured on the edition's runtime, so the receiver can
                // check that it fits its own recording. The catalog states
                // the runtime of the edition's own language, which says
                // nothing about a stream in another one.
                let runtime = match &progress {
                    Some(p) if p.duration.is_none() => self
                        .playback_edition(local_ref)
                        .await?
                        .filter(|edition| {
                            p.language.is_none()
                                || edition.language.is_none()
                                || p.language == edition.language
                        })
                        .and_then(|edition| edition.runtime)
                        .map(|runtime| runtime.get()),
                    _ => None,
                };
                let furthest = self.furthest_beside_position(user_id, local_ref).await?;
                PersonState::Progress {
                    edition: self.edition_ref(local_ref).await?,
                    state: progress.map(|p| ProgressState {
                        position_ms: p.position.get(),
                        duration_ms: p.duration.map(PlaybackMs::get).or(runtime),
                        finished: p.is_finished,
                        language: p.language.filter(|code| is_language_code(code)),
                        furthest_ms: furthest.map(PlaybackMs::get),
                    }),
                }
            }
            PersonKind::Bookmark => match self.bookmark(local_ref).await? {
                Some(mark) if mark.user_id == user_id => PersonState::Bookmark {
                    edition: self.edition_ref(&mark.edition_id).await?,
                    bookmark: mark.id.clone(),
                    // The catalog's runtime, whatever the language: the
                    // receiver compares it with its own catalog's.
                    state: Some(BookmarkState {
                        position_ms: mark.position.get(),
                        language: mark.language.clone().filter(|code| is_language_code(code)),
                        title: wire_text(&mark.title, MAX_BOOKMARK_TITLE_BYTES),
                        runtime_ms: self
                            .playback_edition(&mark.edition_id)
                            .await?
                            .and_then(|edition| edition.runtime)
                            .map(|runtime| runtime.get()),
                    }),
                },
                // Gone: the tombstone names the edition the held record
                // named.
                _ => return Ok(held.map(|held| tombstone_of(&held.state))),
            },
            PersonKind::TitleState => PersonState::TitleState {
                work: self.work_ref(local_ref).await?,
                state: self.title_state_record(user_id, local_ref).await?,
            },
            PersonKind::Review => PersonState::Review {
                work: self.work_ref(local_ref).await?,
                state: self.review_record(user_id, local_ref).await?,
            },
            PersonKind::Follow => {
                let Some((kind_text, entity_id)) = local_ref.split_once(':') else {
                    return Ok(None);
                };
                let Some(follow) = FollowKind::parse(kind_text) else {
                    return Ok(None);
                };
                let rows = bookclerk_db_exec::query_canonical(
                    self.db(),
                    "SELECT notify FROM patron_follows \
                     WHERE subject_key = ? AND entity_kind = ? AND entity_id = ?",
                    [
                        Value::from(DiscoverSubject::User(user_id).key()),
                        Value::from(kind_text),
                        Value::from(entity_id),
                    ],
                )
                .await
                .map_err(orm)?;
                let state = rows
                    .first()
                    .map(|row| int_col(row, "notify").map(|n| FollowState { notify: n != 0 }))
                    .transpose()?;
                PersonState::Follow {
                    entity: self.entity_ref(follow, entity_id).await?,
                    state,
                }
            }
            PersonKind::Exclusion => {
                let rows = bookclerk_db_exec::query_canonical(
                    self.db(),
                    "SELECT 1 AS present FROM discover_taste_exclusions \
                     WHERE subject_key = ? AND work_id = ?",
                    [
                        Value::from(DiscoverSubject::User(user_id).key()),
                        Value::from(local_ref),
                    ],
                )
                .await
                .map_err(orm)?;
                PersonState::Exclusion {
                    work: self.work_ref(local_ref).await?,
                    state: (!rows.is_empty()).then_some(Present {}),
                }
            }
            PersonKind::Wish => PersonState::Wish {
                work: self.work_ref(local_ref).await?,
                state: self.open_wish(user_id, local_ref).await?,
            },
            PersonKind::Held => PersonState::Held {
                work: self.work_ref(local_ref).await?,
                state: self.held_here(user_id, local_ref).await?,
            },
            PersonKind::Notified => PersonState::Notified {
                work: self.work_ref(local_ref).await?,
                state: self.notified_here(user_id, local_ref).await?,
            },
        };
        // A tombstone for a row whose identifiers went with it names what
        // the held record named.
        if state.key().is_none() {
            return Ok(match held {
                Some(held) if state.is_tombstone() => Some(tombstone_of(&held.state)),
                _ => None,
            });
        }
        Ok(Some(state))
    }

    /// The records held for one person, kind and local row, newest first.
    async fn records_for_target(
        &self,
        user_id: i64,
        kind: PersonKind,
        target: &str,
    ) -> Result<Vec<StoredRecord>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT record_key, version, body, target, applied FROM person_records \
             WHERE user_id = ? AND kind = ? AND target = ? ORDER BY version DESC",
            [
                Value::from(user_id),
                Value::from(kind.as_str()),
                Value::from(target),
            ],
        )
        .await
        .map_err(orm)?;
        let mut held = Vec::new();
        for row in &rows {
            if let Some(record) = stored_record(row)? {
                held.push(record);
            }
        }
        Ok(held)
    }

    /// The records that speak for a title state or review row, newest first:
    /// of `held` (the ones last written from or onto it), those whose key
    /// still names this work, and the one held under the key the row has
    /// now, when that key names no other work too (an ISBN may).
    ///
    /// A work split can move the identifier a record is keyed by to the
    /// other work. The record then speaks for that work, whichever row it
    /// was last written from.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The person.
    /// * `kind` - The row's kind; for any but these two `held` is answered
    ///   as it is.
    /// * `work_id` - The local work.
    /// * `named` - The row's key now, when it has one.
    /// * `held` - Its records by [`Self::records_for_target`].
    async fn records_of_work(
        &self,
        user_id: i64,
        kind: PersonKind,
        work_id: &str,
        named: Option<&str>,
        held: Vec<StoredRecord>,
    ) -> Result<Vec<StoredRecord>> {
        if !matches!(kind, PersonKind::TitleState | PersonKind::Review) {
            return Ok(held);
        }
        let mut own = Vec::with_capacity(held.len());
        for record in held {
            let moved = named != Some(record.record_key.as_str())
                && match keyed_ref(&record) {
                    Some(item) => self
                        .resolve_work(&item)
                        .await?
                        .is_some_and(|found| found != work_id),
                    None => false,
                };
            if !moved {
                own.push(record);
            }
        }
        let Some(key) = named else {
            return Ok(own);
        };
        if own.iter().any(|record| record.record_key == key) {
            return Ok(own);
        }
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT record_key, version, body, target, applied FROM person_records \
             WHERE user_id = ? AND kind = ? AND record_key = ?",
            [
                Value::from(user_id),
                Value::from(kind.as_str()),
                Value::from(key),
            ],
        )
        .await
        .map_err(orm)?;
        let Some(record) = rows.first().map(stored_record).transpose()?.flatten() else {
            return Ok(own);
        };
        let names_this = match keyed_ref(&record) {
            Some(item) => self.resolve_work(&item).await?.as_deref() == Some(work_id),
            None => false,
        };
        if names_this {
            own.push(record);
            own.sort_by(|a, b| b.hlc.cmp(&a.hlc));
        }
        Ok(own)
    }

    /// The writes that settle one row a work split wrote or renamed (a
    /// marker with `split_with`). The person never said anything about this
    /// book apart from the other, so what they did say comes first:
    ///
    /// - A record held under the row's key moves to this row with its book.
    ///   When it says something else than the row (the person's word from
    ///   before the titles were joined, on another library), it waits
    ///   again, and the next apply pass writes it here.
    /// - Otherwise the row becomes a record that repeats the one the joined
    ///   work was last written from: the same version, so any change made
    ///   since wins, and the same link, so a library is never sent back its
    ///   own words and leaving it takes them all away. A review carries no
    ///   choice about posting: it was made once, for the original. A row
    ///   whose name the other work's record already has gets none.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The person.
    /// * `marker` - The marker.
    /// * `current` - The row as a record; `None` when it cannot be named.
    /// * `newest` - The newest record that speaks for the row
    ///   ([`Self::records_of_work`]).
    /// * `fallback` - The version when the joined work has no record.
    ///
    /// # Returns
    ///
    /// The writes, and true when they store a new record (their first two
    /// statements then say whether it was taken).
    async fn split_record(
        &self,
        user_id: i64,
        marker: &SplitMarker<'_>,
        current: Option<PersonState>,
        newest: Option<&StoredRecord>,
        fallback: Hlc,
    ) -> Result<(Vec<TypedDbStatement>, bool)> {
        let Some(mut current) = current else {
            return Ok((Vec::new(), false));
        };
        let kind = current.kind().as_str();
        let key = |record_key: &str| {
            vec![
                batch::int(user_id),
                batch::text(kind),
                batch::text(record_key),
            ]
        };
        // The record of the joined work's last write is on either row by
        // now, whichever marker came first.
        let source = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT applied_version, applied_via FROM person_records \
             WHERE user_id = ? AND kind = ? AND applied_target IN (?, ?) \
             ORDER BY applied_version DESC LIMIT 1",
            [
                Value::from(user_id),
                Value::from(kind),
                Value::from(marker.local_ref),
                Value::from(marker.split_with),
            ],
        )
        .await
        .map_err(orm)?;
        if let Some(newest) = newest {
            let mut statements: Vec<TypedDbStatement> = ["target", "applied_target"]
                .into_iter()
                .map(|column| {
                    let mut params = vec![batch::text(marker.local_ref)];
                    params.extend(key(&newest.record_key));
                    params.push(batch::text(marker.split_with));
                    batch::exec(
                        &format!(
                            "UPDATE person_records SET {column} = ? WHERE user_id = ? \
                             AND kind = ? AND record_key = ? AND {column} = ?"
                        ),
                        params,
                    )
                })
                .collect();
            // The joined work's last record stands even where the row moved
            // on without one (a finish that came with a position). By its
            // version: the other row's copy may repeat it by now.
            let last_written = match source.first() {
                Some(row) => {
                    text_opt_col(row, "applied_version")?.as_deref()
                        == Some(newest.hlc.encode().as_str())
                }
                None => false,
            };
            if !last_written && !same_said(&current, &newest.state) {
                let mut params = key(&newest.record_key);
                params.push(batch::text(&newest.hlc.encode()));
                statements.push(batch::exec(
                    &format!(
                        "UPDATE person_records SET applied = {APPLY_PENDING}, waited_at = '' \
                         WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ?"
                    ),
                    params,
                ));
            }
            return Ok((statements, false));
        }
        let Some(record_key) = current.key().filter(|_| !current.is_tombstone()) else {
            return Ok((Vec::new(), false));
        };
        // Both works may have one name between them (an ISBN on both). The
        // record under it stays the other work's.
        let shared = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT 1 AS present FROM person_records WHERE user_id = ? AND kind = ? \
             AND record_key = ? AND (target = ? OR applied_target = ?)",
            [
                Value::from(user_id),
                Value::from(kind),
                Value::from(record_key.as_str()),
                Value::from(marker.split_with),
                Value::from(marker.split_with),
            ],
        )
        .await
        .map_err(orm)?;
        if !shared.is_empty() {
            return Ok((Vec::new(), false));
        }
        let (hlc, via) = match source.first() {
            Some(row) => (
                text_opt_col(row, "applied_version")?
                    .and_then(|version| Hlc::decode(&version))
                    .unwrap_or(fallback),
                text_opt_col(row, "applied_via")?.unwrap_or_default(),
            ),
            None => (fallback, String::new()),
        };
        current.cap_change_times(hlc.ms);
        if let PersonState::Review {
            state: Some(review), ..
        } = &mut current
        {
            review.post_to_store = None;
        }
        let statements = record_write(
            user_id,
            &record_key,
            &hlc,
            &current,
            Some(marker.local_ref),
            &via,
            APPLY_DONE,
            &now_str(),
            &WriteGuard::Marker {
                local_ref: marker.local_ref,
                token: marker.token,
            },
        )?;
        Ok((statements, true))
    }

    /// Whether a removal of the title state or review at `target` names a
    /// record that was never written there, while another record the person
    /// has not removed was: one of two books kept as one work here, whose
    /// copy was removed where they are two. The row stays.
    async fn removes_another(
        &self,
        user_id: i64,
        record: &StoredRecord,
        target: &str,
        on_target: &[StoredRecord],
    ) -> Result<bool> {
        let kind = record.state.kind();
        let another = on_target.iter().any(|held| {
            held.applied == APPLY_DONE
                && held.record_key != record.record_key
                && !held.state.is_tombstone()
        });
        if !record.state.is_tombstone()
            || !matches!(kind, PersonKind::TitleState | PersonKind::Review)
            || !another
        {
            return Ok(false);
        }
        let wrote = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT 1 AS present FROM person_records \
             WHERE user_id = ? AND kind = ? AND record_key = ? AND applied_target = ?",
            [
                Value::from(user_id),
                Value::from(kind.as_str()),
                Value::from(record.record_key.as_str()),
                Value::from(target),
            ],
        )
        .await
        .map_err(orm)?;
        Ok(wrote.is_empty())
    }

    /// Turns local writes into records: for each change marker, reads the
    /// person's row as it stands, and when it differs from the newest
    /// record held for that row, stores a record versioned by the write's
    /// time (and later than the record the row was last written from) and
    /// queues it on every link of the person. A received record that is
    /// newer still and waits to be written keeps its place. A row a work
    /// split wrote is settled by what is already recorded. Markers of a
    /// person with no link are dropped.
    ///
    /// # Arguments
    ///
    /// * `origin` - This install's library id, written into new versions.
    /// * `now_ms` - Wall-clock milliseconds.
    ///
    /// # Returns
    ///
    /// How many records were stored.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn materialize_person_changes(&self, origin: &str, now_ms: u64) -> Result<usize> {
        let markers = bookclerk_db_exec::query_canonical(
            self.db(),
            &format!(
                "SELECT user_id, kind, local_ref, changed_at, token, split_with FROM person_changes \
                 ORDER BY changed_at, user_id, kind, local_ref LIMIT {PERSON_CHANGES_PAGE}"
            ),
            [],
        )
        .await
        .map_err(orm)?;
        self.materialize_markers(&markers, origin, now_ms).await
    }

    /// [`Self::materialize_person_changes`] for everyone's title state and
    /// review of one work, however many other changes wait: around a work
    /// split, whose two works must be told apart from what was said before.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work.
    /// * `origin` - This install's library id, written into new versions.
    /// * `now_ms` - Wall-clock milliseconds.
    ///
    /// # Returns
    ///
    /// How many records were stored.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn settle_work_changes(
        &self,
        work_id: &str,
        origin: &str,
        now_ms: u64,
    ) -> Result<usize> {
        let mut stored = 0;
        for _ in 0..WORK_CHANGES_PAGES {
            let markers = bookclerk_db_exec::query_canonical(
                self.db(),
                &format!(
                    "SELECT user_id, kind, local_ref, changed_at, token, split_with \
                     FROM person_changes WHERE local_ref = ? AND kind IN (?, ?) \
                     ORDER BY changed_at, user_id, kind LIMIT {PERSON_CHANGES_PAGE}"
                ),
                [
                    Value::from(work_id),
                    Value::from(PersonKind::TitleState.as_str()),
                    Value::from(PersonKind::Review.as_str()),
                ],
            )
            .await
            .map_err(orm)?;
            stored += self.materialize_markers(&markers, origin, now_ms).await?;
            if u64::try_from(markers.len()).unwrap_or(u64::MAX) < PERSON_CHANGES_PAGE {
                break;
            }
        }
        Ok(stored)
    }

    /// Turns one page of change markers into records (see
    /// [`Self::materialize_person_changes`]).
    ///
    /// # Returns
    ///
    /// How many records were stored.
    async fn materialize_markers(
        &self,
        markers: &[QueryResult],
        origin: &str,
        now_ms: u64,
    ) -> Result<usize> {
        let mut stored = 0;
        for marker in markers {
            let user_id = int_col(marker, "user_id")?;
            let kind_text = text_col(marker, "kind")?;
            let local_ref = text_col(marker, "local_ref")?;
            let token = text_col(marker, "token")?;
            let split_with = text_col(marker, "split_with")?;
            // The write's own time versions it, so the newer of a local
            // write and a record that crossed meanwhile wins.
            let written_ms = chrono::DateTime::parse_from_rfc3339(&text_col(marker, "changed_at")?)
                .ok()
                .and_then(|at| u64::try_from(at.timestamp_millis()).ok())
                .map_or(now_ms, |at| at.min(now_ms));
            let mut statements = Vec::new();
            let mut wrote = false;
            if let Some(kind) = PersonKind::parse(&kind_text) {
                let held = self.records_for_target(user_id, kind, &local_ref).await?;
                let mut current = self.local_state(user_id, kind, &local_ref, None).await?;
                let named = current.as_ref().and_then(PersonState::key);
                let held = self
                    .records_of_work(user_id, kind, &local_ref, named.as_deref(), held)
                    .await?;
                let newest = held.first();
                if current.is_none() && newest.is_some() {
                    // Named by the held record once its own names are gone.
                    current = self.local_state(user_id, kind, &local_ref, newest).await?;
                }
                // A removal names what the held record named, so the
                // other side drops that record (a follow held under an id
                // merged since keeps its old key). Under the same key the
                // row's own names stand: the held record may also name a
                // book split off since, whose state stays.
                if let (Some(state), Some(newest)) = (&current, newest) {
                    if state.is_tombstone()
                        && state.key().as_deref() != Some(newest.record_key.as_str())
                    {
                        current = Some(tombstone_of(&newest.state));
                    }
                }
                let changed = match (&current, newest) {
                    (Some(current), Some(newest)) => !same_state(current, &newest.state),
                    // A row that never had a record and has nothing now.
                    (Some(current), None) => !current.is_tombstone(),
                    (None, _) => false,
                };
                // A row that would make a record the other side refuses
                // is left out, so it cannot stall the link's pages.
                let refused = current.as_ref().and_then(PersonState::problem);
                if let Some(problem) = refused {
                    tracing::warn!(
                        user_id,
                        kind = %kind_text,
                        problem,
                        "a person's row cannot cross a link"
                    );
                }
                if !split_with.is_empty() {
                    (statements, wrote) = self
                        .split_record(
                            user_id,
                            &SplitMarker {
                                local_ref: &local_ref,
                                token: &token,
                                split_with: &split_with,
                            },
                            current.filter(|_| refused.is_none()),
                            newest,
                            Hlc::next(None, written_ms, origin),
                        )
                        .await?;
                } else if let (true, None, Some(mut current)) = (changed, refused, current) {
                    if let Some(record_key) = current.key() {
                        // Later than the record the row was last written
                        // from (the write follows it), but not forced past
                        // a received record still waiting to be written:
                        // when that one is newer, the guarded write below
                        // keeps it and it lands on the row next.
                        let base = held.iter().find(|held| held.applied == APPLY_DONE);
                        let hlc = Hlc::next(base.map(|n| &n.hlc), written_ms, origin);
                        // A clock set back since a field changed would date
                        // the field after the record, which is refused.
                        current.cap_change_times(hlc.ms);
                        statements.extend(record_write(
                            user_id,
                            &record_key,
                            &hlc,
                            &current,
                            Some(&local_ref),
                            "",
                            APPLY_DONE,
                            &now_str(),
                            &WriteGuard::Marker {
                                local_ref: &local_ref,
                                token: &token,
                            },
                        )?);
                        wrote = true;
                        if current.is_tombstone() {
                            // The same words under the row's other names (a
                            // split elsewhere repeated them) go with it.
                            for copy in held.iter().skip(1).filter(|copy| {
                                copy.record_key != record_key
                                    && !copy.state.is_tombstone()
                                    && newest.is_some_and(|newest| {
                                        same_said(&copy.state, &newest.state)
                                            || same_said(&newest.state, &copy.state)
                                    })
                            }) {
                                statements.extend(record_write(
                                    user_id,
                                    &copy.record_key,
                                    &hlc,
                                    &tombstone_of(&copy.state),
                                    Some(&local_ref),
                                    "",
                                    APPLY_DONE,
                                    &now_str(),
                                    &WriteGuard::Marker {
                                        local_ref: &local_ref,
                                        token: &token,
                                    },
                                )?);
                            }
                        }
                    }
                }
            }
            // Only the marker this pass read: a write since gave it a new
            // token, and its state is turned into a record next pass.
            statements.push(batch::exec(
                "DELETE FROM person_changes \
                 WHERE user_id = ? AND kind = ? AND local_ref = ? AND token = ?",
                vec![
                    batch::int(user_id),
                    batch::text(&kind_text),
                    batch::text(&local_ref),
                    batch::text(&token),
                ],
            ));
            let operation_id = format!("person-materialize-{}", uuid::Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            // The record's insert: none when a newer version is held or
            // the marker moved on.
            if wrote && record_stored(&reply, 0) {
                stored += 1;
                self.wake_person_nodes(user_id, "").await;
            }
        }
        Ok(stored)
    }

    /// Stores the records that came over `link_id` for the person bound to
    /// it: each record newer than the one held for its kind and key replaces
    /// it, waits to be written into its table, and is queued on the
    /// person's other links; the rest are dropped. Each record is one atomic
    /// batch guarded by its version, so a batch sent again after a lost
    /// answer is counted stale and changes nothing.
    ///
    /// # Arguments
    ///
    /// * `link_id` - The link the frame came over.
    /// * `user_id` - The person bound to it.
    /// * `records` - Records already checked by
    ///   [`bookclerk_node_proto::person_records_problem`].
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for more than [`MAX_PERSON_RECORDS`]; the
    /// store transaction's errors otherwise.
    pub async fn receive_person_records(
        &self,
        link_id: &str,
        user_id: i64,
        records: &[PersonRecord],
    ) -> Result<PersonReceipt> {
        if records.len() > MAX_PERSON_RECORDS {
            return Err(LibraryError::Invalid("too many person records".into()));
        }
        let now = now_str();
        let mut receipt = PersonReceipt::default();
        for record in records {
            let Some(key) = record.record.key() else {
                receipt.stale += 1;
                continue;
            };
            let kind = record.record.kind().as_str();
            let held = bookclerk_db_exec::query_canonical(
                self.db(),
                "SELECT version FROM person_records \
                 WHERE user_id = ? AND kind = ? AND record_key = ?",
                [
                    Value::from(user_id),
                    Value::from(kind),
                    Value::from(key.as_str()),
                ],
            )
            .await
            .map_err(orm)?;
            let newer = match held.first() {
                Some(row) => {
                    Hlc::decode(&text_col(row, "version")?).is_none_or(|held| record.hlc > held)
                }
                None => true,
            };
            if !newer {
                receipt.stale += 1;
                continue;
            }
            let statements = record_write(
                user_id,
                &key,
                &record.hlc,
                &record.record,
                None,
                link_id,
                APPLY_PENDING,
                &now,
                &WriteGuard::Link(link_id),
            )?;
            let operation_id = format!("person-receive-{}", uuid::Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            // Taken only when the insert ran: a newer version stored
            // since the read, or a link forgotten meanwhile, keeps it out.
            if record_stored(&reply, 0) {
                receipt.applied += 1;
            } else {
                receipt.stale += 1;
            }
        }
        if receipt.applied > 0 {
            self.wake_person_nodes(user_id, link_id).await;
        }
        Ok(receipt)
    }

    /// Writes waiting records into their tables: resolves each to a local
    /// row (by catalog id, then strong identifiers), and writes it through
    /// the same store writes the web app uses, unless a newer record for
    /// the same row is already there. A record whose book, series or
    /// person is not known here stays waiting and is tried again on the
    /// next pass.
    ///
    /// # Arguments
    ///
    /// * `user_id` - Only this person's records, or every person's.
    ///
    /// # Returns
    ///
    /// How many records were written.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn apply_pending_person_records(&self, user_id: Option<i64>) -> Result<usize> {
        let mut written = 0;
        // Rows with a local write not yet turned into a record: a record
        // must not overwrite it before it is versioned, so a record for
        // such a row waits until the next pass (by then the write is a
        // record of its own, and the newer of the two wins).
        let marked = self.marked_rows(user_id).await?;
        // A record that still waits is stamped with this pass's time, so
        // the next page skips it and the next pass tries it after the
        // records not tried yet: those that cannot land yet rotate to the
        // back instead of blocking the ones behind them.
        let pass = now_str();
        for _ in 0..PERSON_APPLY_PAGES {
            let mut sql = format!(
                "SELECT user_id, kind, record_key, version, body, target, applied \
                 FROM person_records WHERE applied = {APPLY_PENDING} AND waited_at <> ?"
            );
            let mut values: Vec<Value> = vec![Value::from(pass.as_str())];
            if let Some(user_id) = user_id {
                sql.push_str(" AND user_id = ?");
                values.push(Value::from(user_id));
            }
            sql.push_str(&format!(
                " ORDER BY waited_at, version, user_id, kind, record_key \
                 LIMIT {PERSON_APPLY_PAGE}"
            ));
            let rows = bookclerk_db_exec::query_canonical(self.db(), &sql, values)
                .await
                .map_err(orm)?;
            written += self.apply_person_rows(&rows, &marked, &pass).await?;
            if u64::try_from(rows.len()).unwrap_or(u64::MAX) < PERSON_APPLY_PAGE {
                break;
            }
        }
        Ok(written)
    }

    /// The rows (person, kind, local ref) that carry a change marker now.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    #[doc(hidden)]
    pub async fn marked_rows(&self, user_id: Option<i64>) -> Result<BTreeSet<(i64, String, String)>> {
        let rows = match user_id {
            Some(user_id) => {
                bookclerk_db_exec::query_canonical(
                    self.db(),
                    "SELECT user_id, kind, local_ref FROM person_changes WHERE user_id = ?",
                    [Value::from(user_id)],
                )
                .await
            }
            None => {
                bookclerk_db_exec::query_canonical(
                    self.db(),
                    "SELECT user_id, kind, local_ref FROM person_changes",
                    [],
                )
                .await
            }
        }
        .map_err(orm)?;
        rows.iter()
            .map(|row| {
                Ok((
                    int_col(row, "user_id")?,
                    text_col(row, "kind")?,
                    text_col(row, "local_ref")?,
                ))
            })
            .collect()
    }

    /// Writes one page of pending records (see
    /// [`Self::apply_pending_person_records`]).
    ///
    /// Each record is one atomic batch: its writes into the person's
    /// table, built by the same helpers as a local write but without
    /// change markers, then the update that marks it written. Every
    /// statement is guarded by the [`apply_fence`]: the record is still
    /// the waiting version, its row carries no marker (no local write
    /// since the pass began) and no newer version was written onto the
    /// row. A record that would add a row past a limit marks nothing
    /// written and waits.
    ///
    /// # Returns
    ///
    /// How many records were written.
    #[doc(hidden)]
    pub async fn apply_person_rows(
        &self,
        rows: &[sea_orm::QueryResult],
        marked: &BTreeSet<(i64, String, String)>,
        pass: &str,
    ) -> Result<usize> {
        let mut written = 0;
        let mut waiting = Vec::new();
        let wait = |row: &sea_orm::QueryResult| -> Result<TypedDbStatement> {
            Ok(waited(
                int_col(row, "user_id")?,
                &text_col(row, "kind")?,
                &text_col(row, "record_key")?,
                &text_col(row, "version")?,
                pass,
            ))
        };
        for row in rows {
            let user = int_col(row, "user_id")?;
            let Some(record) = stored_record(row)? else {
                waiting.push(wait(row)?);
                continue;
            };
            let Some(target) = self.resolve_target(&record.state).await? else {
                waiting.push(wait(row)?);
                continue;
            };
            let (target, edition) = match target {
                Resolved::Here(target) => (Some(target), None),
                Resolved::Bookmark { edition, bookmark } => (Some(bookmark), Some(edition)),
                Resolved::NotCarried => (None, None),
            };
            let kind = record.state.kind().as_str();
            let version = record.hlc.encode();
            let Some(target) = target else {
                self.settle_record(user, &record, APPLY_SKIPPED, None)
                    .await?;
                continue;
            };
            if marked.contains(&(user, kind.to_string(), target.clone())) {
                waiting.push(wait(row)?);
                continue;
            }
            let on_target = self
                .records_for_target(user, record.state.kind(), &target)
                .await?;
            // Newer, or the same words under this book's other name: a
            // work split repeats a record's version for the other work.
            let newer = on_target.iter().any(|held| {
                held.applied == APPLY_DONE
                    && (held.hlc > record.hlc
                        || (held.hlc == record.hlc && same_said(&record.state, &held.state)))
            });
            if newer || self.removes_another(user, &record, &target, &on_target).await? {
                self.settle_record(user, &record, APPLY_SKIPPED, Some(&target))
                    .await?;
                continue;
            }
            let fence = apply_fence(user, kind, &record.record_key, &version, &target);
            let before = self.reading_before(user, &record.state, &target).await?;
            let write = self
                .imported_write(
                    user,
                    &record.state,
                    Some(&record.hlc),
                    &target,
                    edition.as_deref(),
                )
                .await?;
            let mut statements = write
                .statements
                .into_iter()
                .map(|statement| batch::guarded(statement, &fence.0, &fence.1))
                .collect::<Result<Vec<_>>>()?;
            let flip = statements.len();
            let mut params = vec![
                batch::text(&target),
                batch::text(&target),
                batch::int(user),
                batch::text(kind),
                batch::text(&record.record_key),
                batch::text(&version),
            ];
            params.extend(fence.1.iter().cloned());
            params.extend(write.landed.1.iter().cloned());
            statements.push(batch::exec(
                &format!(
                    "UPDATE person_records SET applied = {APPLY_DONE}, target = ?, \
                     applied_version = version, applied_body = body, applied_target = ?, \
                     applied_via = via_link, waited_at = '' \
                     WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ? \
                     AND applied = {APPLY_PENDING} AND ({}) AND ({})",
                    fence.0, write.landed.0
                ),
                params,
            ));
            // Still waiting when the write did not land (a local write
            // since the read, or no room): tried again on a later pass.
            statements.push(waited(user, kind, &record.record_key, &version, pass));
            let operation_id = format!("person-apply-{}", uuid::Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            if batch::rows_affected(&reply, flip) == 0 {
                continue;
            }
            written += 1;
            self.after_imported_write(user, &reply, write.after, before)
                .await;
        }
        // Well under the smallest batch statement limit a profile allows.
        for chunk in waiting.chunks(50) {
            let operation_id = format!("person-waiting-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, chunk.to_vec()))
                .await?;
        }
        Ok(written)
    }

    /// Marks a waiting record as known but not written onto a row
    /// (`applied` [`APPLY_SKIPPED`]): a newer version is already on the
    /// row, or the record is not carried here. What was last written
    /// (`applied_*`) stays.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn settle_record(
        &self,
        user_id: i64,
        record: &StoredRecord,
        applied: i64,
        target: Option<&str>,
    ) -> Result<()> {
        let statements = vec![batch::exec(
            "UPDATE person_records SET applied = ?, target = ? \
             WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ? AND applied = ?",
            vec![
                batch::int(applied),
                batch::text_opt(target),
                batch::int(user_id),
                batch::text(record.state.kind().as_str()),
                batch::text(&record.record_key),
                batch::text(&record.hlc.encode()),
                batch::int(APPLY_PENDING),
            ],
        )];
        let operation_id = format!("person-settled-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The local edition an [`ItemRef`] names: by catalog id, then by a
    /// strong identifier (an ASIN in its marketplace, an OpenLibrary
    /// edition id), then by an ISBN that only one edition carries.
    async fn resolve_edition(&self, item: &ItemRef, strong_only: bool) -> Result<Option<String>> {
        if let Some(catalog) = &item.catalog {
            if let Some(found) = self.target_of_catalog("edition", catalog).await? {
                return Ok(Some(found));
            }
        }
        for id in &item.ids {
            let strong = matches!(
                id.scheme,
                LookupScheme::Asin | LookupScheme::OpenlibraryEdition
            );
            if strong_only && !strong {
                continue;
            }
            if matches!(id.scheme, LookupScheme::OpenlibraryWork) {
                continue;
            }
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                "SELECT DISTINCT edition_id FROM edition_identifiers \
                 WHERE scheme = ? AND value = ? AND lower(marketplace) = ? LIMIT 2",
                [
                    Value::from(id.scheme.as_str()),
                    Value::from(id.value.as_str()),
                    Value::from(id.marketplace.as_str()),
                ],
            )
            .await
            .map_err(orm)?;
            if rows.len() == 1 {
                if let Some(row) = rows.first() {
                    return Ok(Some(text_col(row, "edition_id")?));
                }
            }
        }
        Ok(None)
    }

    /// The local work an [`ItemRef`] names: by catalog id, then by a work
    /// identifier, then through one of its editions.
    async fn resolve_work(&self, item: &ItemRef) -> Result<Option<String>> {
        if let Some(catalog) = &item.catalog {
            if let Some(found) = self.target_of_catalog("work", catalog).await? {
                return Ok(Some(found));
            }
        }
        for id in &item.ids {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                "SELECT work_id FROM work_identifiers WHERE scheme = ? AND value = ?",
                [
                    Value::from(id.scheme.as_str()),
                    Value::from(id.value.as_str()),
                ],
            )
            .await
            .map_err(orm)?;
            if let Some(row) = rows.first() {
                return Ok(Some(text_col(row, "work_id")?));
            }
        }
        for id in &item.ids {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                "SELECT DISTINCT x.work_id FROM edition_identifiers i \
                 JOIN editions e ON e.id = i.edition_id \
                 JOIN expressions x ON x.id = e.expression_id \
                 WHERE i.scheme = ? AND i.value = ? AND lower(i.marketplace) = ? LIMIT 2",
                [
                    Value::from(id.scheme.as_str()),
                    Value::from(id.value.as_str()),
                    Value::from(id.marketplace.as_str()),
                ],
            )
            .await
            .map_err(orm)?;
            if rows.len() == 1 {
                if let Some(row) = rows.first() {
                    return Ok(Some(text_col(row, "work_id")?));
                }
            }
        }
        Ok(None)
    }

    /// The local series or contributor an [`EntityRef`] names.
    async fn resolve_entity(&self, entity: &EntityRef) -> Result<Option<String>> {
        let (target_kind, sql, column) = match entity.kind {
            EntityKind::Series => (
                "series",
                "SELECT series_id FROM series_identifiers \
                 WHERE scheme = ? AND lower(marketplace) = ? AND value = ?",
                "series_id",
            ),
            EntityKind::Author | EntityKind::Narrator => (
                "contributor",
                "SELECT contributor_id FROM contributor_identifiers \
                 WHERE scheme = ? AND lower(marketplace) = ? AND value = ?",
                "contributor_id",
            ),
        };
        if let Some(catalog) = &entity.catalog {
            if let Some(found) = self.target_of_catalog(target_kind, catalog).await? {
                return Ok(Some(found));
            }
        }
        for id in &entity.ids {
            let rows = bookclerk_db_exec::query_canonical(
                self.db(),
                sql,
                [
                    Value::from(id.scheme.as_str()),
                    Value::from(id.marketplace.as_str()),
                    Value::from(id.value.as_str()),
                ],
            )
            .await
            .map_err(orm)?;
            if let Some(row) = rows.first() {
                return Ok(Some(text_col(row, column)?));
            }
        }
        Ok(None)
    }

    /// Whether a position measured on a recording of `runtime_ms` fits the
    /// local edition `edition_id`: true only when both runtimes are known
    /// and differ by at most the tolerance (1%, at least a minute). A
    /// position whose sender did not know its length is not carried.
    ///
    /// # Returns
    ///
    /// `None` when the edition is gone or its own runtime is not known
    /// yet: the record waits, and lands once metadata fills it in.
    async fn runtime_fits(
        &self,
        edition_id: &str,
        runtime_ms: Option<u64>,
    ) -> Result<Option<bool>> {
        let Some(edition) = self.playback_edition(edition_id).await? else {
            return Ok(None);
        };
        let Some(runtime) = edition.runtime else {
            return Ok(None);
        };
        Ok(Some(match runtime_ms {
            Some(other) => {
                let own = runtime.get();
                let tolerance = (own.max(other) * RUNTIME_TOLERANCE_PERMILLE)
                    .div_ceil(1000)
                    .max(60_000);
                own.abs_diff(other) <= tolerance
            }
            None => false,
        }))
    }

    /// Where a record lands here; `None` while what it names is unknown.
    async fn resolve_target(&self, state: &PersonState) -> Result<Option<Resolved>> {
        Ok(match state {
            PersonState::Progress { edition, state } => {
                let Some(found) = self.resolve_edition(edition, true).await? else {
                    return Ok(None);
                };
                // A position is carried only onto an edition of the same
                // runtime; a removal always is.
                let fits = match state {
                    Some(progress) => {
                        let Some(fits) = self.runtime_fits(&found, progress.duration_ms).await?
                        else {
                            return Ok(None);
                        };
                        fits
                    }
                    None => true,
                };
                Some(if fits {
                    Resolved::Here(found)
                } else {
                    Resolved::NotCarried
                })
            }
            PersonState::Bookmark {
                edition,
                bookmark,
                state,
            } => {
                let Some(found) = self.resolve_edition(edition, true).await? else {
                    return Ok(None);
                };
                // A position is carried only onto an edition of the same
                // runtime; a removal always is.
                let fits = match state {
                    Some(mark) => {
                        let Some(fits) = self.runtime_fits(&found, mark.runtime_ms).await? else {
                            return Ok(None);
                        };
                        fits
                    }
                    None => true,
                };
                Some(if fits {
                    Resolved::Bookmark {
                        edition: found,
                        bookmark: bookmark.clone(),
                    }
                } else {
                    Resolved::NotCarried
                })
            }
            PersonState::TitleState { work, .. }
            | PersonState::Review { work, .. }
            | PersonState::Exclusion { work, .. } => {
                self.resolve_work(work).await?.map(Resolved::Here)
            }
            PersonState::Follow { entity, .. } => self
                .resolve_entity(entity)
                .await?
                .map(|id| Resolved::Here(follow_ref(follow_kind(entity.kind), &id))),
            PersonState::Wish { work, state } => match self.resolve_work(work).await? {
                Some(found) => Some(Resolved::Here(found)),
                // A wish is placed even for a book nobody here holds: its
                // title, people and identifiers find or make the work, as
                // a wish made here does.
                None => match state {
                    Some(wish) => Some(Resolved::Here(
                        self.work_for_imported_wish(work, wish).await?,
                    )),
                    None => Some(Resolved::NotCarried),
                },
            },
            // What the person holds elsewhere is evidence only about a
            // work this library knows: it waits for the work, as other
            // records for an unknown book do.
            PersonState::Held { work, .. } => self.resolve_work(work).await?.map(Resolved::Here),
            // A notice names a work this library may not know yet: it
            // waits for the work, and the follow check applies what
            // waits before it sends a notice of its own.
            PersonState::Notified { work, .. } => {
                self.resolve_work(work).await?.map(Resolved::Here)
            }
        })
    }

    /// The writes that put one record into the person's own table at
    /// `target`, without change markers (the record itself crosses the
    /// person's other links); a bookmark also needs the local `edition` it
    /// is in, unless it is a tombstone. The caller guards them (see
    /// [`batch::guarded`]): they read what they need first, and a write
    /// since that read makes the guard fail.
    ///
    /// `version` is the record's version, `None` for a removal made here;
    /// its time dates the fields the record gives no change time for.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn imported_write(
        &self,
        user_id: i64,
        state: &PersonState,
        version: Option<&Hlc>,
        target: &str,
        edition: Option<&str>,
    ) -> Result<ImportedWrite> {
        let now = now_str();
        let written = super::store_personal::store_time(version.map_or(0, |v| v.ms), &now);
        let done = |statements: Vec<TypedDbStatement>| ImportedWrite {
            statements,
            landed: ("1 = 1".to_string(), Vec::new()),
            after: AfterWrite::Nothing,
        };
        Ok(match state {
            PersonState::Progress { state, .. } => match state {
                Some(progress) => {
                    let mut work_id = self
                        .playback_edition(target)
                        .await?
                        .and_then(|edition| edition.work_id);
                    // A finish also marks the work finished and read, unless
                    // the work's title state is already at least as new: a
                    // position that waited must not undo a later change of
                    // the finished mark or the reading status.
                    if let (Some(work), Some(version)) = (&work_id, version) {
                        let settled = self
                            .records_for_target(user_id, PersonKind::TitleState, work)
                            .await?
                            .iter()
                            .any(|held| held.applied == APPLY_DONE && held.hlc >= *version);
                        if settled {
                            work_id = None;
                        }
                    }
                    let edit = EditionProgressEdit {
                        position: PlaybackMs::new(progress.position_ms),
                        duration: progress.duration_ms.and_then(PlaybackMs::new),
                        finished: Some(progress.finished),
                    };
                    let built = super::playback::progress_statements(
                        user_id,
                        target,
                        work_id.as_deref(),
                        &edit,
                        super::playback::ProgressWrite {
                            now: &now,
                            position_at: None,
                        // Measured on the sender's copy, whose cut a
                        // record does not say. One equal to the row's own
                        // position to the millisecond is the one the sender
                        // got from here (it only marked it finished, say),
                        // so the row keeps the cut it has.
                            cut: super::playback::PositionCut::Of(None),
                            by: super::playback::FinishedBy::Edit,
                        },
                    );
                    let mut statements = built.statements;
                    statements.push(super::playback::progress_language_statement(
                        user_id,
                        target,
                        progress.language.as_deref(),
                    ));
                    // What they heard at the other library. The position
                    // alone does not say: it may have been set by hand.
                    if let Some(furthest) = progress.furthest_ms.and_then(PlaybackMs::new) {
                        let place = super::playback::HeardPlace {
                            user_id,
                            edition_id: target,
                            language: progress.language.as_deref(),
                            position: furthest,
                            cut: None,
                        };
                        statements.extend(place.raise(&now));
                    }
                    ImportedWrite {
                        statements,
                        landed: ("1 = 1".to_string(), Vec::new()),
                        after: match work_id {
                            Some(work_id) => AfterWrite::Browse {
                                index: built.browse,
                                work_id,
                            },
                            None => AfterWrite::Nothing,
                        },
                    }
                }
                None => done(super::playback::progress_delete_statements(user_id, target)),
            },
            PersonState::Bookmark { state, .. } => match (state, edition) {
                (Some(mark), Some(edition_id)) => ImportedWrite {
                    statements: bookmark_put_statements(user_id, edition_id, target, mark, &now),
                    // A full edition wrote nothing: the record waits.
                    landed: (
                        "EXISTS (SELECT 1 FROM bookmarks WHERE id = ? AND user_id = ?)".to_string(),
                        vec![batch::text(target), batch::int(user_id)],
                    ),
                    after: AfterWrite::Nothing,
                },
                (Some(_), None) => done(Vec::new()),
                (None, _) => done(super::playback::bookmark_delete_statements(user_id, target)),
            },
            PersonState::TitleState { state, .. } => {
                let (statements, browse) = self
                    .imported_title_state(user_id, target, state.as_ref(), &written, &now)
                    .await?;
                ImportedWrite {
                    statements,
                    landed: ("1 = 1".to_string(), Vec::new()),
                    after: match browse {
                        Some(index) => AfterWrite::Browse {
                            index,
                            work_id: target.to_string(),
                        },
                        None => AfterWrite::Nothing,
                    },
                }
            }
            PersonState::Review { state, .. } => done(title_state::imported_review(
                user_id,
                target,
                state.as_ref(),
                &written,
                &now,
            )),
            PersonState::Follow { state, .. } => {
                let parsed = target
                    .split_once(':')
                    .and_then(|(kind, id)| FollowKind::parse(kind).map(|kind| (kind, id)));
                let Some((kind, entity_id)) = parsed else {
                    return Ok(done(Vec::new()));
                };
                let notify = state.as_ref().map(|follow| follow.notify);
                match self
                    .imported_follow(user_id, kind, entity_id, notify)
                    .await?
                {
                    Some(follow) => ImportedWrite {
                        statements: follow.statements,
                        landed: follow.landed,
                        after: AfterWrite::Follow {
                            kind,
                            entity_id: follow.entity_id,
                            following: notify.is_some(),
                        },
                    },
                    None => done(Vec::new()),
                }
            }
            PersonState::Exclusion { state, .. } => {
                let Some(work) = TasteWorkId::parse(target) else {
                    return Ok(done(Vec::new()));
                };
                let subject = DiscoverSubject::User(user_id).key();
                let (statements, landed) = super::taste_choices::imported_exclusion(
                    &subject,
                    &work,
                    state.is_some(),
                    &now,
                );
                ImportedWrite {
                    statements,
                    landed,
                    after: AfterWrite::Nothing,
                }
            }
            PersonState::Wish { work, state } => {
                self.imported_wish(user_id, target, work, state.as_ref(), &now)
                    .await?
            }
            PersonState::Held { state, .. } => {
                done(held::imported_held(user_id, target, state.is_some(), &now))
            }
            PersonState::Notified { state, .. } => done(notified::imported_notified(
                user_id,
                target,
                state.is_some(),
                &now,
            )),
        })
    }

    /// One page of the records waiting to go out on `link_id`, after
    /// dropping the rows up to `after` (the cursor the other side last
    /// confirmed).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_outbox_page(&self, link_id: &str, after: u64) -> Result<PersonOutboxPage> {
        self.person_outbox_page_within(link_id, after, MAX_PERSON_BATCH_BYTES)
            .await
    }

    /// [`Self::person_outbox_page`] with the page's records held to
    /// `max_bytes` of JSON (a page always carries at least one record when
    /// one waits), for a socket whose frames are smaller than a node's.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_outbox_page_within(
        &self,
        link_id: &str,
        after: u64,
        max_bytes: usize,
    ) -> Result<PersonOutboxPage> {
        let max_bytes = max_bytes.min(MAX_PERSON_BATCH_BYTES);
        let after = i64::try_from(after).unwrap_or(i64::MAX);
        if after > 0 {
            let statements = vec![batch::exec(
                "DELETE FROM person_outbox WHERE link_id = ? AND id <= ?",
                vec![batch::text(link_id), batch::int(after)],
            )];
            let operation_id = format!("person-outbox-ack-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        let limit = MAX_PERSON_RECORDS + 1;
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            &format!(
                "SELECT o.id AS outbox_id, r.record_key, r.version, r.body, r.target, r.applied \
                 FROM person_outbox o LEFT JOIN person_records r \
                 ON r.user_id = o.user_id AND r.kind = o.kind AND r.record_key = o.record_key \
                 WHERE o.link_id = ? AND o.id > ? ORDER BY o.id LIMIT {limit}"
            ),
            [Value::from(link_id), Value::from(after)],
        )
        .await
        .map_err(orm)?;
        let mut more = rows.len() > MAX_PERSON_RECORDS;
        let mut next = u64::try_from(after).unwrap_or(0);
        let mut picked: BTreeMap<(PersonKind, String), PersonRecord> = BTreeMap::new();
        // The list's brackets; each record adds its JSON and a comma. The
        // page stays within what a receiver parses, so it fits a frame.
        let mut bytes = 2;
        for row in rows.iter().take(MAX_PERSON_RECORDS) {
            let id = u64::try_from(int_col(row, "outbox_id")?).unwrap_or(next);
            // A record replaced or forgotten since it was queued.
            if text_opt_col(row, "version")?.is_none() {
                next = id;
                continue;
            }
            if let Some(stored) = stored_record(row)? {
                let key = (stored.state.kind(), stored.record_key);
                let record = PersonRecord {
                    hlc: stored.hlc,
                    record: stored.state,
                };
                let size = serde_json::to_vec(&record)
                    .map_err(|err| LibraryError::Other(err.into()))?
                    .len()
                    + 1;
                if !picked.is_empty() && bytes + size > max_bytes {
                    more = true;
                    break;
                }
                bytes += size;
                picked.insert(key, record);
            }
            next = id;
        }
        Ok(PersonOutboxPage {
            records: picked.into_values().collect(),
            next,
            more,
        })
    }

    /// Ends the exchange over `link_id`: drops its outbox and binding, and
    /// the records that came over it together with what only they put
    /// into the person's tables (a row whose state is still the one that
    /// record wrote).
    ///
    /// # Returns
    ///
    /// How many records were dropped.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn forget_person_link(&self, link_id: &str) -> Result<usize> {
        let Some(link) = self.person_link(link_id).await? else {
            return Ok(0);
        };
        let user = link.user_id;
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT kind, record_key, version, via_link, applied_version, applied_body, \
             applied_target, applied_via FROM person_records \
             WHERE user_id = ? AND (via_link = ? OR applied_via = ?)",
            [
                Value::from(user),
                Value::from(link_id),
                Value::from(link_id),
            ],
        )
        .await
        .map_err(orm)?;
        let mut dropped = 0;
        for row in &rows {
            let kind = text_col(row, "kind")?;
            let record_key = text_col(row, "record_key")?;
            let version = text_col(row, "version")?;
            let via = text_col(row, "via_link")?;
            let applied_version = text_opt_col(row, "applied_version")?;
            let applied_body = text_opt_col(row, "applied_body")?;
            let applied_target = text_opt_col(row, "applied_target")?;
            let applied_via = text_opt_col(row, "applied_via")?;
            let key = [
                batch::int(user),
                batch::text(&kind),
                batch::text(&record_key),
            ];
            let mut statements = Vec::new();
            let mut undone = None;
            // What this link last wrote onto a local row is taken back,
            // only while the row still holds it: the record still names
            // that write, no local write marked the row since and no
            // newer record was written onto it.
            let applied = applied_body
                .as_deref()
                .and_then(|body| serde_json::from_str::<PersonState>(body).ok())
                .filter(|state| !state.is_tombstone());
            if let (Some(state), Some(target), Some(written), Some(true)) = (
                applied,
                applied_target.as_deref(),
                applied_version.as_deref(),
                applied_via.as_deref().map(|via| via == link_id),
            ) {
                let mut params = key.to_vec();
                params.extend([
                    batch::text(link_id),
                    batch::text(written),
                    batch::int(user),
                    batch::text(&kind),
                    batch::text(target),
                    batch::int(user),
                    batch::text(&kind),
                    batch::text(target),
                    batch::text(written),
                ]);
                // Another record (another key for the same book, or a
                // local write) that wrote the row since owns it now.
                let fence = (
                    "EXISTS (SELECT 1 FROM person_records WHERE user_id = ? AND kind = ? \
                     AND record_key = ? AND applied_via = ? AND applied_version = ?) \
                     AND NOT EXISTS (SELECT 1 FROM person_changes \
                     WHERE user_id = ? AND kind = ? AND local_ref = ?) \
                     AND NOT EXISTS (SELECT 1 FROM person_records WHERE user_id = ? \
                     AND kind = ? AND applied_target = ? AND applied_version > ?)",
                    params,
                );
                let before = self.reading_before(user, &state, target).await?;
                let write = self
                    .imported_write(user, &tombstone_of(&state), None, target, None)
                    .await?;
                for statement in write.statements {
                    statements.push(batch::guarded(statement, fence.0, &fence.1)?);
                }
                // The removal crosses the person's other links: a local
                // write, so it gets a marker, written last (it ends the
                // fence) and only when the fence held.
                statements.extend(person_change_if(
                    user,
                    state.kind(),
                    target,
                    &now_str(),
                    fence.0,
                    &fence.1,
                ));
                undone = Some((statements.len() - 1, write.after, before));
            }
            if via == link_id {
                dropped += 1;
                let restored_tombstone = applied_body
                    .as_deref()
                    .and_then(|body| serde_json::from_str::<PersonState>(body).ok())
                    .is_some_and(|state| state.is_tombstone());
                let mut params = vec![];
                let restore = matches!(
                    (&applied_via, &applied_version, &applied_body),
                    (Some(other), Some(_), Some(_)) if other != link_id
                );
                let sql = if restore {
                    // A newer version from this link waited on a row
                    // another write is on: the record goes back to that
                    // write.
                    "UPDATE person_records SET version = applied_version, body = applied_body, \
                     target = applied_target, via_link = applied_via, applied = 1, \
                     waited_at = '', tombstone = ? \
                     WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ? \
                     AND via_link = ?"
                } else {
                    "DELETE FROM person_records \
                     WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ? \
                     AND via_link = ?"
                };
                if restore {
                    params.push(batch::int(i64::from(restored_tombstone)));
                }
                params.extend(key.iter().cloned());
                params.extend([batch::text(&version), batch::text(link_id)]);
                statements.push(batch::exec(sql, params));
            } else {
                let mut params = key.to_vec();
                params.push(batch::text(link_id));
                statements.push(batch::exec(
                    "UPDATE person_records SET applied_version = NULL, applied_body = NULL, \
                     applied_target = NULL, applied_via = NULL \
                     WHERE user_id = ? AND kind = ? AND record_key = ? AND applied_via = ?",
                    params,
                ));
            }
            let operation_id = format!("person-forget-{}", uuid::Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            if let Some((marker, after, before)) = undone {
                if batch::rows_affected(&reply, marker) > 0 {
                    self.after_imported_write(user, &reply, after, before).await;
                }
            }
        }
        let statements = vec![
            batch::exec(
                "DELETE FROM person_outbox WHERE link_id = ?",
                vec![batch::text(link_id)],
            ),
            batch::exec(
                "DELETE FROM person_links WHERE link_id = ?",
                vec![batch::text(link_id)],
            ),
            linked_cards::forget_linked_cards(link_id),
        ];
        let operation_id = format!("person-unlink-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        // The removals written above leave markers; with the link gone
        // and no other link they are dropped by the next pass.
        Ok(dropped)
    }

    /// Drops removal records (tombstones) last written more than
    /// `PERSON_TOMBSTONE_DAYS` ago, a page of `PERSON_SWEEP_PAGE` at a
    /// time: by then every install the person is bound on has had them.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// How many were dropped; fewer than a page means none are left.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn sweep_person_tombstones(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<usize> {
        let cutoff = (now - chrono::Duration::days(PERSON_TOMBSTONE_DAYS))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            &format!(
                "SELECT user_id, kind, record_key, version FROM person_records \
                 WHERE tombstone = 1 AND updated_at < ? \
                 ORDER BY updated_at, user_id, kind, record_key LIMIT {PERSON_SWEEP_PAGE}"
            ),
            [Value::from(cutoff.as_str())],
        )
        .await
        .map_err(orm)?;
        let mut statements = Vec::new();
        for row in &rows {
            // Only the version read: a newer write since keeps the row.
            statements.push(batch::exec(
                "DELETE FROM person_records WHERE user_id = ? AND kind = ? AND record_key = ? \
                 AND version = ? AND tombstone = 1",
                vec![
                    batch::int(int_col(row, "user_id")?),
                    batch::text(&text_col(row, "kind")?),
                    batch::text(&text_col(row, "record_key")?),
                    batch::text(&text_col(row, "version")?),
                ],
            ));
        }
        for chunk in statements.chunks(50) {
            let operation_id = format!("person-sweep-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, chunk.to_vec()))
                .await?;
        }
        Ok(rows.len())
    }

    /// Queues every record of `user_id` on `link_id` again, including the
    /// ones that came over the link itself and the ones queued already.
    ///
    /// For a clerk that pulls from the start (cursor 0): a new patron link
    /// of a branch may reuse the link of an earlier patron of the same
    /// branch, who already took and confirmed what was queued, and who
    /// may have sent some of the person's records itself. The new rows
    /// come after every row the earlier patron can have been sent, so a
    /// confirmation of theirs still on its way takes none of them; a
    /// record that arrives twice is dropped as not newer.
    ///
    /// # Returns
    ///
    /// How many records were queued.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn replay_person_link(&self, link_id: &str, user_id: i64) -> Result<u64> {
        let statements = vec![batch::exec(
            "INSERT INTO person_outbox (link_id, user_id, kind, record_key, created_at) \
             SELECT ?, user_id, kind, record_key, ? FROM person_records \
             WHERE user_id = ? \
             AND EXISTS (SELECT 1 FROM person_links WHERE link_id = ? AND user_id = ?)",
            vec![
                batch::text(link_id),
                batch::text(&now_str()),
                batch::int(user_id),
                batch::text(link_id),
                batch::int(user_id),
            ],
        )];
        let operation_id = format!("person-link-replay-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(batch::rows_affected(&reply, 0))
    }

    /// Makes the links whose ids start with `prefix` due for
    /// [`Self::reconcile_person_links`] on its next pass, so their other
    /// side is sent every record again soon. Nothing is dropped: queued
    /// records stay, and a record the other side already holds is dropped
    /// there as not newer.
    ///
    /// Used when a person signs a new patron link in: the branch forgot
    /// what came over the link before, and the outbox already let go of
    /// what it confirmed then.
    ///
    /// # Arguments
    ///
    /// * `prefix` - The links' common start, such as `clerk:7:`.
    ///
    /// # Returns
    ///
    /// How many links were made due.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn reconcile_person_links_soon(&self, prefix: &str) -> Result<u64> {
        // The ids from `prefix` up to the next prefix of the same length.
        let mut end = prefix.to_string();
        let Some(last) = end.pop() else {
            return Ok(0);
        };
        end.push(char::from_u32(u32::from(last) + 1).unwrap_or(char::MAX));
        let statements = vec![batch::exec(
            "UPDATE person_links SET reconciled_at = ? WHERE link_id >= ? AND link_id < ?",
            vec![
                batch::text(&stamp(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH)),
                batch::text(prefix),
                batch::text(&end),
            ],
        )];
        let operation_id = format!("person-link-reconcile-soon-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(batch::rows_affected(&reply, 0))
    }

    /// Queues every record of each link's person on the link again, once
    /// a day per link (`PERSON_RECONCILE_INTERVAL_HOURS`): a record the
    /// other side lost reaches it on the next exchange, and one it already
    /// holds is dropped there as not newer. Records that came over the
    /// link itself, and ones already queued on it, are left out.
    /// The same pass marks the works the person's linked accounts here
    /// gained or lost, for their held records.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// How many links were reconciled.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn reconcile_person_links(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<usize> {
        let due = stamp(now - chrono::Duration::hours(PERSON_RECONCILE_INTERVAL_HOURS));
        let now = stamp(now);
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT link_id, user_id, reconciled_at FROM person_links \
             WHERE reconciled_at < ? ORDER BY reconciled_at, link_id LIMIT 50",
            [Value::from(due.as_str())],
        )
        .await
        .map_err(orm)?;
        for row in &rows {
            let link_id = text_col(row, "link_id")?;
            let user_id = int_col(row, "user_id")?;
            let reconciled_at = text_col(row, "reconciled_at")?;
            let token = uuid::Uuid::new_v4().to_string();
            let mut statements = vec![
                batch::exec(
                    "INSERT INTO person_outbox (link_id, user_id, kind, record_key, created_at) \
                     SELECT ?, user_id, kind, record_key, ? FROM person_records \
                     WHERE user_id = ? AND via_link <> ? AND NOT EXISTS (\
                     SELECT 1 FROM person_outbox WHERE person_outbox.link_id = ? \
                     AND person_outbox.user_id = person_records.user_id \
                     AND person_outbox.kind = person_records.kind \
                     AND person_outbox.record_key = person_records.record_key) \
                     AND EXISTS (SELECT 1 FROM person_links \
                     WHERE link_id = ? AND user_id = ? AND reconciled_at = ?)",
                    vec![
                        batch::text(&link_id),
                        batch::text(&now),
                        batch::int(user_id),
                        batch::text(&link_id),
                        batch::text(&link_id),
                        batch::text(&link_id),
                        batch::int(user_id),
                        batch::text(&reconciled_at),
                    ],
                ),
                // Only the reconcile read: another pass that took this
                // link meanwhile queued nothing twice.
                batch::exec(
                    "UPDATE person_links SET reconciled_at = ? \
                     WHERE link_id = ? AND reconciled_at = ?",
                    vec![
                        batch::text(&now),
                        batch::text(&link_id),
                        batch::text(&reconciled_at),
                    ],
                ),
            ];
            // What the person's accounts here gained or lost since: the
            // next pass turns it into held records.
            statements.extend(held::held_change_markers(user_id, &now, &token));
            let operation_id = format!("person-reconcile-{}", uuid::Uuid::new_v4());
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            if batch::rows_affected(&reply, 0) > 0 {
                self.wake_person_nodes(user_id, "").await;
            }
        }
        Ok(rows.len())
    }

    /// What the person has recorded about the work a record writes to, read
    /// before the write so its events report what differs; `None` for a
    /// record that changes none of it. Positions listened to elsewhere
    /// publish nothing: the library they were reported to did.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn reading_before(
        &self,
        user_id: i64,
        state: &PersonState,
        target: &str,
    ) -> Result<Option<(String, PersonalState)>> {
        let work_id = match state {
            PersonState::TitleState { .. } | PersonState::Review { .. } => target.to_owned(),
            PersonState::Progress {
                state: Some(progress),
                ..
            } if progress.finished => {
                let Some(work_id) = self
                    .works_of_editions(BTreeSet::from([target.to_owned()]))
                    .await?
                    .remove(target)
                else {
                    return Ok(None);
                };
                work_id
            }
            PersonState::Progress { .. }
            | PersonState::Bookmark { .. }
            | PersonState::Follow { .. }
            | PersonState::Exclusion { .. }
            | PersonState::Wish { .. }
            | PersonState::Held { .. }
            | PersonState::Notified { .. } => return Ok(None),
        };
        let before = self.personal_state(user_id, &work_id).await?;
        Ok(Some((work_id, before)))
    }

    /// What follows a write that came over a link, once it landed.
    /// `before` is what [`Self::reading_before`] read.
    async fn after_imported_write(
        &self,
        user_id: i64,
        reply: &bookclerk_plugin_abi::ExecuteReply,
        after: AfterWrite,
        before: Option<(String, PersonalState)>,
    ) {
        if let Some((work_id, before)) = before {
            self.publish_personal_changes(user_id, &work_id, &before, ChangeOrigin::Library)
                .await;
        }
        match after {
            AfterWrite::Nothing => {}
            AfterWrite::Browse { index, work_id } => {
                self.record_browse_change(reply, index, &work_id);
            }
            AfterWrite::Wish(landed) => self.after_imported_wish(reply, landed).await,
            AfterWrite::Follow {
                kind,
                entity_id,
                following,
            } => {
                // `LibraryStore::imported_follow`: a stop is one delete; a
                // follow updates the row there is, or inserts one.
                let event = match (following, batch::rows_affected(reply, 0) > 0) {
                    (true, true) => crate::FOLLOW_UPDATED,
                    (true, false) => crate::FOLLOW_ADDED,
                    (false, true) => crate::FOLLOW_REMOVED,
                    (false, false) => return,
                };
                let subject = DiscoverSubject::User(user_id).key();
                self.publish_follow_event(event, &subject, kind, &entity_id, ChangeOrigin::Library)
                    .await;
            }
        }
    }
}

/// A change marker a work split wrote.
struct SplitMarker<'a> {
    /// The row: one of the split's two works.
    local_ref: &'a str,
    /// The token read with the marker.
    token: &'a str,
    /// The other work.
    split_with: &'a str,
}

/// True when `copy` says nothing that `held` does not: the same state,
/// where a review with no choice about posting agrees with any.
fn same_said(copy: &PersonState, held: &PersonState) -> bool {
    match (copy, held) {
        (
            PersonState::Review { state: Some(x), .. },
            PersonState::Review { state: Some(y), .. },
        ) => {
            x.title == y.title
                && x.text == y.text
                && (x.post_to_store.is_none() || x.post_to_store == y.post_to_store)
        }
        _ => same_state(copy, held),
    }
}

/// The one name in a title state or review record that its key was made
/// from: its catalog id, else the strongest identifier. `None` for another
/// kind, or a key none of its names make.
fn keyed_ref(record: &StoredRecord) -> Option<ItemRef> {
    let (PersonState::TitleState { work, .. } | PersonState::Review { work, .. }) = &record.state
    else {
        return None;
    };
    let catalog = work.catalog.iter().map(|catalog| ItemRef {
        catalog: Some(catalog.clone()),
        ids: Vec::new(),
    });
    let ids = work.ids.iter().map(|id| ItemRef {
        catalog: None,
        ids: vec![id.clone()],
    });
    catalog
        .chain(ids)
        .find(|item| item.key().as_deref() == Some(record.record_key.as_str()))
}

/// Where a received record lands.
enum Resolved {
    /// On this local row.
    Here(String),
    /// A bookmark, by its id, in this local edition.
    Bookmark {
        /// The local edition.
        edition: String,
        /// The bookmark's id (its target).
        bookmark: String,
    },
    /// Known here, but not carried into a row.
    NotCarried,
}

/// `text` in the form records carry: control characters (a tab or a line
/// break a person typed) become spaces, then it is trimmed and cut to
/// `max` bytes.
fn wire_text(text: &str, max: usize) -> String {
    let plain: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    truncate_text(plain.trim(), max)
}

/// `text` cut to at most `max` bytes on a character boundary.
pub fn truncate_text(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end().to_string()
}

/// The writes that put a record that came over a link into the person's
/// own table (see [`LibraryStore::imported_write`]).
struct ImportedWrite {
    /// The writes, without change markers, unguarded.
    statements: Vec<TypedDbStatement>,
    /// The SQL condition (and its parameters) that holds once the write
    /// landed; false when the person is at a limit here (follows,
    /// exclusions, bookmarks in the edition) and the record would add a
    /// row, so it waits until there is room.
    landed: (String, Vec<DbValue>),
    /// What follows once it landed.
    after: AfterWrite,
}

/// What follows a write that came over a link, once it landed.
enum AfterWrite {
    /// Nothing.
    Nothing,
    /// The Library pages that list the work may have changed: the browse
    /// bump at `index` of the batch's reply says.
    Browse {
        /// Index of the browse bump in the batch.
        index: usize,
        /// The work.
        work_id: String,
    },
    /// A wish was added or cancelled.
    Wish(wishes::WishLanded),
    /// A follow was set or stopped.
    Follow {
        /// What is followed.
        kind: FollowKind,
        /// The id it is kept under here.
        entity_id: String,
        /// True when it is followed now.
        following: bool,
    },
}

/// The condition every statement of an imported write is guarded by (see
/// [`LibraryStore::apply_person_rows`]): the record is still the waiting
/// version, the row carries no change marker, and no newer version was
/// written onto the row.
fn apply_fence(
    user_id: i64,
    kind: &str,
    record_key: &str,
    version: &str,
    target: &str,
) -> (String, Vec<DbValue>) {
    (
        format!(
            "EXISTS (SELECT 1 FROM person_records WHERE user_id = ? AND kind = ? \
             AND record_key = ? AND version = ? AND applied = {APPLY_PENDING}) \
             AND NOT EXISTS (SELECT 1 FROM person_changes \
             WHERE user_id = ? AND kind = ? AND local_ref = ?) \
             AND NOT EXISTS (SELECT 1 FROM person_records WHERE user_id = ? AND kind = ? \
             AND applied_target = ? AND applied_version > ?)"
        ),
        vec![
            batch::int(user_id),
            batch::text(kind),
            batch::text(record_key),
            batch::text(version),
            batch::int(user_id),
            batch::text(kind),
            batch::text(target),
            batch::int(user_id),
            batch::text(kind),
            batch::text(target),
            batch::text(version),
        ],
    )
}

/// The statement that stamps a waiting record with the pass that found
/// it still waiting.
fn waited(
    user_id: i64,
    kind: &str,
    record_key: &str,
    version: &str,
    pass: &str,
) -> TypedDbStatement {
    batch::exec(
        &format!(
            "UPDATE person_records SET waited_at = ? \
             WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ? \
             AND applied = {APPLY_PENDING}"
        ),
        vec![
            batch::text(pass),
            batch::int(user_id),
            batch::text(kind),
            batch::text(record_key),
            batch::text(version),
        ],
    )
}

/// The writes that store a bookmark under the id it has on every
/// install: created when the person has none by that id (and fewer than
/// [`MAX_BOOKMARKS_PER_EDITION`] in the edition), else moved and renamed.
/// A full edition gets nothing.
fn bookmark_put_statements(
    user_id: i64,
    edition_id: &str,
    bookmark_id: &str,
    mark: &BookmarkState,
    now: &str,
) -> Vec<TypedDbStatement> {
    let position = i64::try_from(mark.position_ms).unwrap_or(i64::MAX);
    let language = mark.language.as_deref().unwrap_or_default();
    let title = truncate_text(mark.title.trim(), MAX_BOOKMARK_TITLE_BYTES);
    let cap = i64::try_from(MAX_BOOKMARKS_PER_EDITION).unwrap_or(i64::MAX);
    vec![
        // First, so two additions queue on the topic's row and the second
        // counts the first's bookmark, as a local add does.
        bump(LiveTopic::Playback),
        batch::exec(
            "INSERT INTO bookmarks \
             (id, user_id, edition_id, position_ms, language, title, created_at, updated_at) \
             SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE NOT EXISTS (\
             SELECT 1 FROM bookmarks WHERE id = ?) AND \
             (SELECT COUNT(*) FROM bookmarks WHERE user_id = ? AND edition_id = ?) < ?",
            vec![
                batch::text(bookmark_id),
                batch::int(user_id),
                batch::text(edition_id),
                batch::int(position),
                batch::text(language),
                batch::text(&title),
                batch::text(now),
                batch::text(now),
                batch::text(bookmark_id),
                batch::int(user_id),
                batch::text(edition_id),
                batch::int(cap),
            ],
        ),
        batch::exec(
            "UPDATE bookmarks SET position_ms = ?, language = ?, title = ?, updated_at = ? \
             WHERE id = ? AND user_id = ?",
            vec![
                batch::int(position),
                batch::text(language),
                batch::text(&title),
                batch::text(now),
                batch::text(bookmark_id),
                batch::int(user_id),
            ],
        ),
    ]
}

/// What must still hold, in the batch itself, for a record to be stored.
enum WriteGuard<'a> {
    /// The change marker the record was made from, still carrying the
    /// token the pass read: a write since gave it a new token, and that
    /// write is versioned by its own time on the next pass.
    Marker {
        /// The marked row.
        local_ref: &'a str,
        /// The token read with the marker.
        token: &'a str,
    },
    /// The link the record came over, still bound to the person: a record
    /// that arrives after the link was forgotten is not kept.
    Link(&'a str),
}

impl WriteGuard<'_> {
    /// The SQL condition (starting with ` AND`) and its parameters, for a
    /// record of `kind` held for `user_id`.
    fn clause(&self, user_id: i64, kind: &str) -> (&'static str, Vec<DbValue>) {
        match self {
            Self::Marker { local_ref, token } => (
                " AND EXISTS (SELECT 1 FROM person_changes \
                 WHERE user_id = ? AND kind = ? AND local_ref = ? AND token = ?)",
                vec![
                    batch::int(user_id),
                    batch::text(kind),
                    batch::text(local_ref),
                    batch::text(token),
                ],
            ),
            Self::Link(link_id) => (
                " AND EXISTS (SELECT 1 FROM person_links WHERE link_id = ? AND user_id = ?)",
                vec![batch::text(link_id), batch::int(user_id)],
            ),
        }
    }
}

/// The statements that store one record: it replaces the record held for
/// its kind and key only when its version is newer, and is queued on the
/// person's links other than `via_link` only when it was stored. Guarded in
/// SQL, so a concurrent write of a newer version is never overwritten.
///
/// The replacement updates the held row in place, so the version last
/// written onto a local row (`applied_*`) stays with it while a newer one
/// waits; a record stored as written (`applied` is [`APPLY_DONE`]) is that
/// version itself.
///
/// Statement 0 replaces a held row and statement 1 adds one when none is
/// held: the record was stored when either changed a row.
#[allow(clippy::too_many_arguments)] // One row's columns, all needed.
fn record_write(
    user_id: i64,
    record_key: &str,
    hlc: &Hlc,
    state: &PersonState,
    target: Option<&str>,
    via_link: &str,
    applied: i64,
    now: &str,
    guard: &WriteGuard<'_>,
) -> Result<Vec<TypedDbStatement>> {
    let kind = state.kind().as_str();
    let body = body_json(state)?;
    let version = hlc.encode();
    let (guard_sql, guard_params) = guard.clause(user_id, kind);
    let written = applied == APPLY_DONE;
    let (applied_set, mut update_params) = if written {
        (
            "applied_version = ?, applied_body = ?, applied_target = ?, applied_via = ?",
            vec![
                batch::text(&version),
                batch::text(&body),
                batch::text_opt(target),
                batch::text(via_link),
            ],
        )
    } else {
        ("applied_version = applied_version", Vec::new())
    };
    let tombstone = i64::from(state.is_tombstone());
    let mut head = vec![
        batch::text(&version),
        batch::text(&body),
        batch::text_opt(target),
        batch::text(via_link),
        batch::int(applied),
        batch::text(now),
        batch::int(tombstone),
    ];
    head.append(&mut update_params);
    head.extend([
        batch::int(user_id),
        batch::text(kind),
        batch::text(record_key),
        batch::text(&version),
    ]);
    head.extend(guard_params.iter().cloned());
    let applied_cols = |on: bool| -> (Vec<DbValue>, [&'static str; 2]) {
        if on {
            (
                vec![
                    batch::text(&version),
                    batch::text(&body),
                    batch::text_opt(target),
                    batch::text(via_link),
                ],
                [
                    ", applied_version, applied_body, applied_target, applied_via",
                    ", ?, ?, ?, ?",
                ],
            )
        } else {
            (Vec::new(), ["", ""])
        }
    };
    let (applied_values, [applied_names, applied_marks]) = applied_cols(written);
    let mut insert_params = vec![
        batch::int(user_id),
        batch::text(kind),
        batch::text(record_key),
        batch::text(&version),
        batch::text(&body),
        batch::text_opt(target),
        batch::text(via_link),
        batch::int(applied),
        batch::text(now),
        batch::int(tombstone),
    ];
    insert_params.extend(applied_values);
    insert_params.extend([
        batch::int(user_id),
        batch::text(kind),
        batch::text(record_key),
    ]);
    insert_params.extend(guard_params);
    Ok(vec![
        batch::exec(
            &format!(
                "UPDATE person_records SET version = ?, body = ?, target = ?, via_link = ?, \
                 applied = ?, updated_at = ?, waited_at = '', tombstone = ?, {applied_set} \
                 WHERE user_id = ? AND kind = ? AND record_key = ? AND version < ?{guard_sql}"
            ),
            head,
        ),
        batch::exec(
            &format!(
                "INSERT INTO person_records \
                 (user_id, kind, record_key, version, body, target, via_link, applied, \
                 updated_at, tombstone{applied_names}) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?{applied_marks} WHERE NOT EXISTS (\
                 SELECT 1 FROM person_records WHERE user_id = ? AND kind = ? AND record_key = ?)\
                 {guard_sql}"
            ),
            insert_params,
        ),
        batch::exec(
            "INSERT INTO person_outbox (link_id, user_id, kind, record_key, created_at) \
             SELECT link_id, user_id, ?, ?, ? FROM person_links \
             WHERE user_id = ? AND link_id <> ? AND EXISTS (\
             SELECT 1 FROM person_records \
             WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ?)",
            vec![
                batch::text(kind),
                batch::text(record_key),
                batch::text(now),
                batch::int(user_id),
                batch::text(via_link),
                batch::int(user_id),
                batch::text(kind),
                batch::text(record_key),
                batch::text(&version),
            ],
        ),
    ])
}

/// Whether the statements of [`record_write`] stored the record.
fn record_stored(reply: &bookclerk_plugin_abi::ExecuteReply, first: usize) -> bool {
    batch::rows_affected(reply, first) + batch::rows_affected(reply, first + 1) > 0
}

pub use linked_cards::{
    linked_source, linked_store_key, parse_linked_store_key, LinkedRow, LINKED_CARD_TTL,
    LINKED_FEED_EVERY, LINKED_SOURCE_PREFIX, LINKED_STORE_PREFIX,
};
mod held;
mod linked_cards;
mod notified;
mod title_state;
mod wishes;
