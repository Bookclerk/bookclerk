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
//!   write to a person's progress, bookmarks, title state, follows or taste
//!   exclusions adds one in its own batch (when the person has a link); the
//!   exchange turns them into records ([`LibraryStore::materialize_person_changes`])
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
    BookmarkState, EntityIdentifier, EntityKind, EntityRef, FollowState, Hlc, ItemRef,
    LookupIdentifier, LookupScheme, PersonKind, PersonRecord, PersonState, Present, ProgressState,
    TitleState, MAX_BOOKMARK_TITLE_BYTES, MAX_PERSON_BATCH_BYTES, MAX_PERSON_RECORDS,
    MAX_RATING_TENTHS, MAX_REF_IDENTIFIERS,
};
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use sea_orm::{QueryResult, Value};
use serde::{Deserialize, Serialize};

use super::playback::{PlaybackMs, PlaybackProgressEdit, MAX_BOOKMARKS_PER_EDITION};
use super::user_title_state::{FieldEdit, UserStateEdit};
use super::{now_str, DiscoverSubject, FollowChoice, FollowKind, LibraryStore, TasteWorkId};
use crate::control_plane::{batch, bump, LiveTopic};
use crate::error::{LibraryError, Result};

/// Most change markers one [`LibraryStore::materialize_person_changes`]
/// pass turns into records.
pub const PERSON_CHANGES_PAGE: u64 = 200;

/// Most pending records one [`LibraryStore::apply_pending_person_records`]
/// pass writes.
pub const PERSON_APPLY_PAGE: u64 = 200;

/// Most pages one [`LibraryStore::apply_pending_person_records`] call
/// reads, so a pass stays bounded.
const PERSON_APPLY_PAGES: usize = 10;

/// How far a received runtime may differ from the edition's own before
/// a progress position is not carried over, in parts per thousand.
const RUNTIME_TOLERANCE_PERMILLE: u64 = 10;

/// `person_records.applied`: waiting for its local row.
const APPLY_PENDING: i64 = 0;
/// `person_records.applied`: written into (or read from) its local row.
const APPLY_DONE: i64 = 1;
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
///   a work id (title state, exclusion) or `<kind>:<entity id>` (follow).
/// * `now` - The write's time.
pub(crate) fn person_change(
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
pub(crate) fn person_change_if(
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
                "UPDATE person_changes SET token = ?, changed_at = ? \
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

/// The marker for a Discover subject's write: only a first-party user's
/// state follows them.
pub(crate) fn subject_change(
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
        by_user(PersonKind::Progress, "edition_id", "playback_progress"),
        by_user(PersonKind::Bookmark, "id", "bookmarks"),
        by_user(PersonKind::TitleState, "work_id", "user_title_state"),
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
             SELECT ?, ?, work_id, ?, ? FROM discover_taste_exclusions WHERE subject_key = ?",
            vec![
                batch::int(user_id),
                batch::text(PersonKind::Exclusion.as_str()),
                batch::text(now),
                batch::text(&token),
                batch::text(&subject),
            ],
        ),
    ]
}

/// The `local_ref` of a follow.
pub(crate) fn follow_ref(kind: FollowKind, entity_id: &str) -> String {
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
    /// `person_records.target`.
    target: Option<String>,
    /// `person_records.applied`.
    applied: i64,
}

/// Maps a database error.
fn orm(err: sea_orm::DbErr) -> LibraryError {
    LibraryError::Orm(err)
}

/// Reads a text column.
fn text_col(row: &QueryResult, column: &str) -> Result<String> {
    row.try_get("", column).map_err(orm)
}

/// Reads a nullable text column.
fn text_opt_col(row: &QueryResult, column: &str) -> Result<Option<String>> {
    row.try_get("", column).map_err(orm)
}

/// Reads an integer column.
fn int_col(row: &QueryResult, column: &str) -> Result<i64> {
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
        target: text_opt_col(row, "target")?,
        applied: int_col(row, "applied")?,
    }))
}

/// Serializes a record's body.
fn body_json(state: &PersonState) -> Result<String> {
    serde_json::to_string(state)
        .map_err(|err| LibraryError::Other(anyhow::anyhow!("person record: {err}")))
}

/// A rating (0 to 5 stars) in tenths of a star, to the nearest tenth.
fn tenths(rating: Option<f64>) -> Option<u16> {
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
fn tag_list(tags: Option<&str>) -> Vec<String> {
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
                (Some(x), Some(y)) => {
                    let mut xt = x.tags.clone();
                    let mut yt = y.tags.clone();
                    xt.sort();
                    yt.sort();
                    x.finished == y.finished
                        && x.rating_overall == y.rating_overall
                        && x.rating_performance == y.rating_performance
                        && x.rating_story == y.rating_story
                        && xt == yt
                }
                (None, None) => true,
                _ => false,
            }
        }
        (PersonState::Follow { state: x, .. }, PersonState::Follow { state: y, .. }) => x == y,
        (PersonState::Exclusion { state: x, .. }, PersonState::Exclusion { state: y, .. }) => {
            x == y
        }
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
        PersonState::Follow { entity, .. } => PersonState::Follow {
            entity: entity.clone(),
            state: None,
        },
        PersonState::Exclusion { work, .. } => PersonState::Exclusion {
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
                crate::control_plane::node_queue::notify_node(
                    self,
                    node_id,
                    crate::control_plane::NodeMessage::PersonChanged {},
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
            batch::exec(
                "INSERT INTO person_links (link_id, user_id, pulled_after, created_at) \
                 VALUES (?, ?, 0, ?)",
                vec![batch::text(link_id), batch::int(user_id), batch::text(&now)],
            ),
            batch::exec(
                "INSERT INTO person_outbox (link_id, user_id, kind, record_key, created_at) \
                 SELECT ?, user_id, kind, record_key, ? FROM person_records \
                 WHERE user_id = ? AND via_link <> ?",
                vec![
                    batch::text(link_id),
                    batch::text(&now),
                    batch::int(user_id),
                    batch::text(link_id),
                ],
            ),
        ];
        let mut statements = statements;
        statements.extend(seed_changes(user_id, &now));
        let operation_id = format!("person-link-bind-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(true)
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
                let progress = self.playback_progress(user_id, local_ref).await?;
                // A position the player saved without a duration is
                // measured on the edition's runtime, so the receiver can
                // check that it fits its own recording.
                let runtime = match &progress {
                    Some(p) if p.duration.is_none() => self
                        .playback_edition(local_ref)
                        .await?
                        .and_then(|edition| edition.runtime)
                        .map(|runtime| runtime.get()),
                    _ => None,
                };
                PersonState::Progress {
                    edition: self.edition_ref(local_ref).await?,
                    state: progress.map(|p| ProgressState {
                        position_ms: p.position.get(),
                        duration_ms: p.duration.map(PlaybackMs::get).or(runtime),
                        finished: p.is_finished,
                    }),
                }
            }
            PersonKind::Bookmark => match self.bookmark(local_ref).await? {
                Some(mark) if mark.user_id == user_id => PersonState::Bookmark {
                    edition: self.edition_ref(&mark.edition_id).await?,
                    bookmark: mark.id.clone(),
                    state: Some(BookmarkState {
                        position_ms: mark.position.get(),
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
            PersonKind::TitleState => {
                let row = self.user_title_state(user_id, local_ref).await?;
                let state = row.and_then(|row| {
                    let state = TitleState {
                        finished: row.is_finished,
                        rating_overall: tenths(row.rating_overall),
                        rating_performance: tenths(row.rating_performance),
                        rating_story: tenths(row.rating_story),
                        tags: tag_list(row.tags.as_deref()),
                    };
                    let empty = !state.finished
                        && state.rating_overall.is_none()
                        && state.rating_performance.is_none()
                        && state.rating_story.is_none()
                        && state.tags.is_empty();
                    (!empty).then_some(state)
                });
                PersonState::TitleState {
                    work: self.work_ref(local_ref).await?,
                    state,
                }
            }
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

    /// Turns local writes into records: for each change marker, reads the
    /// person's row as it stands, and when it differs from the newest
    /// record held for that row, stores a record versioned by the write's
    /// time (and later than the record the row was last written from) and
    /// queues it on every link of the person. A received record that is
    /// newer still and waits to be written keeps its place. Markers of a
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
                "SELECT user_id, kind, local_ref, changed_at, token FROM person_changes \
                 ORDER BY changed_at, user_id, kind, local_ref LIMIT {PERSON_CHANGES_PAGE}"
            ),
            [],
        )
        .await
        .map_err(orm)?;
        let mut stored = 0;
        for marker in &markers {
            let user_id = int_col(marker, "user_id")?;
            let kind_text = text_col(marker, "kind")?;
            let local_ref = text_col(marker, "local_ref")?;
            let token = text_col(marker, "token")?;
            // The write's own time versions it, so the newer of a local
            // write and a record that crossed meanwhile wins.
            let written_ms = chrono::DateTime::parse_from_rfc3339(&text_col(marker, "changed_at")?)
                .ok()
                .and_then(|at| u64::try_from(at.timestamp_millis()).ok())
                .map_or(now_ms, |at| at.min(now_ms));
            let mut statements = Vec::new();
            if let Some(kind) = PersonKind::parse(&kind_text) {
                let held = self.records_for_target(user_id, kind, &local_ref).await?;
                let newest = held.first();
                let mut current = self.local_state(user_id, kind, &local_ref, newest).await?;
                // A removal names what the held record named, so the
                // other side drops that record (a follow held under an id
                // merged since keeps its old key).
                if let (Some(state), Some(newest)) = (&current, newest) {
                    if state.is_tombstone() {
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
                if let (true, None, Some(current)) = (changed, refused, current) {
                    if let Some(record_key) = current.key() {
                        // Later than the record the row was last written
                        // from (the write follows it), but not forced past
                        // a received record still waiting to be written:
                        // when that one is newer, the guarded write below
                        // keeps it and it lands on the row next.
                        let base = held.iter().find(|held| held.applied == APPLY_DONE);
                        let hlc = Hlc::next(base.map(|n| &n.hlc), written_ms, origin);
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
                    }
                }
            }
            let wrote = !statements.is_empty();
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
            if wrote && batch::rows_affected(&reply, 1) > 0 {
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
            if batch::rows_affected(&reply, 1) > 0 {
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
        // Rows this pass wrote: their own markers are not a local write.
        let mut written_here = BTreeSet::new();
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
            written += self
                .apply_person_rows(&rows, &marked, &mut written_here, &pass)
                .await?;
            if u64::try_from(rows.len()).unwrap_or(u64::MAX) < PERSON_APPLY_PAGE {
                break;
            }
        }
        Ok(written)
    }

    /// Whether the row (person, kind, local ref) carries a change marker.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn has_marker(&self, (user_id, kind, local_ref): &(i64, String, String)) -> Result<bool> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT 1 AS found FROM person_changes \
             WHERE user_id = ? AND kind = ? AND local_ref = ?",
            [
                Value::from(*user_id),
                Value::from(kind.as_str()),
                Value::from(local_ref.as_str()),
            ],
        )
        .await
        .map_err(orm)?;
        Ok(!rows.is_empty())
    }

    /// The rows (person, kind, local ref) that carry a change marker now.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn marked_rows(&self, user_id: Option<i64>) -> Result<BTreeSet<(i64, String, String)>> {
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
    /// # Returns
    ///
    /// How many records were written.
    async fn apply_person_rows(
        &self,
        rows: &[sea_orm::QueryResult],
        marked: &BTreeSet<(i64, String, String)>,
        written_here: &mut BTreeSet<(i64, String, String)>,
        pass: &str,
    ) -> Result<usize> {
        let mut written = 0;
        let mut waiting = Vec::new();
        let wait = |row: &sea_orm::QueryResult| -> Result<TypedDbStatement> {
            Ok(batch::exec(
                "UPDATE person_records SET waited_at = ? \
                 WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ?",
                vec![
                    batch::text(pass),
                    batch::int(int_col(row, "user_id")?),
                    batch::text(&text_col(row, "kind")?),
                    batch::text(&text_col(row, "record_key")?),
                    batch::text(&text_col(row, "version")?),
                ],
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
            if let Some(target) = &target {
                let key = (
                    user,
                    record.state.kind().as_str().to_string(),
                    target.clone(),
                );
                if marked.contains(&key) {
                    waiting.push(wait(row)?);
                    continue;
                }
                // Read again just before the write, so a local write since
                // the pass began is not overwritten either.
                if !written_here.contains(&key) && self.has_marker(&key).await? {
                    waiting.push(wait(row)?);
                    continue;
                }
            }
            let outcome = match target {
                Some(target) => {
                    let newer = self
                        .records_for_target(user, record.state.kind(), &target)
                        .await?
                        .into_iter()
                        .any(|held| held.applied == APPLY_DONE && held.hlc > record.hlc);
                    if newer {
                        (APPLY_SKIPPED, Some(target))
                    } else {
                        // The record names its row before the row is
                        // written, so a pass that reads the write's marker
                        // in between finds the record and sees no local
                        // edit (the record stays pending until written).
                        self.set_record_target(user, &record, Some(&target)).await?;
                        match self
                            .write_local(user, &record.state, &target, edition.as_deref())
                            .await?
                        {
                            LocalWrite::Written => {}
                            // Full here for now: it waits, and lands once
                            // the person makes room.
                            LocalWrite::Full => {
                                self.set_record_target(user, &record, None).await?;
                                waiting.push(wait(row)?);
                                continue;
                            }
                        }
                        written_here.insert((
                            user,
                            record.state.kind().as_str().to_string(),
                            target.clone(),
                        ));
                        written += 1;
                        (APPLY_DONE, Some(target))
                    }
                }
                None => (APPLY_SKIPPED, None),
            };
            let statements = vec![batch::exec(
                "UPDATE person_records SET applied = ?, target = ? \
                 WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ?",
                vec![
                    batch::int(outcome.0),
                    batch::text_opt(outcome.1.as_deref()),
                    batch::int(user),
                    batch::text(record.state.kind().as_str()),
                    batch::text(&record.record_key),
                    batch::text(&record.hlc.encode()),
                ],
            )];
            let operation_id = format!("person-applied-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        // Well under the smallest batch statement limit a profile allows.
        for chunk in waiting.chunks(50) {
            let operation_id = format!("person-waiting-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, chunk.to_vec()))
                .await?;
        }
        Ok(written)
    }

    /// Points a held record (still pending) at the local row it is being
    /// written to, or at none again.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn set_record_target(
        &self,
        user_id: i64,
        record: &StoredRecord,
        target: Option<&str>,
    ) -> Result<()> {
        let statements = vec![batch::exec(
            "UPDATE person_records SET target = ? \
             WHERE user_id = ? AND kind = ? AND record_key = ? AND version = ?",
            vec![
                batch::text_opt(target),
                batch::int(user_id),
                batch::text(record.state.kind().as_str()),
                batch::text(&record.record_key),
                batch::text(&record.hlc.encode()),
            ],
        )];
        let operation_id = format!("person-target-{}", uuid::Uuid::new_v4());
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
            PersonState::TitleState { work, .. } | PersonState::Exclusion { work, .. } => {
                self.resolve_work(work).await?.map(Resolved::Here)
            }
            PersonState::Follow { entity, .. } => self
                .resolve_entity(entity)
                .await?
                .map(|id| Resolved::Here(follow_ref(follow_kind(entity.kind), &id))),
        })
    }

    /// Writes one record into the person's own table at `target`; a
    /// bookmark also needs the local `edition` it is in, unless it is a
    /// tombstone.
    ///
    /// # Returns
    ///
    /// [`LocalWrite::Full`] when the person is at a limit here (follows,
    /// exclusions, bookmarks in the edition) and the record adds a row.
    async fn write_local(
        &self,
        user_id: i64,
        state: &PersonState,
        target: &str,
        edition: Option<&str>,
    ) -> Result<LocalWrite> {
        match state {
            PersonState::Progress { state, .. } => match state {
                Some(progress) => {
                    let work_id = self
                        .playback_edition(target)
                        .await?
                        .and_then(|edition| edition.work_id);
                    let edit = PlaybackProgressEdit {
                        position: PlaybackMs::new(progress.position_ms),
                        duration: progress.duration_ms.and_then(PlaybackMs::new),
                        finished: Some(progress.finished),
                    };
                    self.store_playback_progress(
                        user_id,
                        target,
                        work_id.as_deref(),
                        &edit,
                        super::playback::TitleMarker::Leave,
                    )
                    .await?;
                }
                None => {
                    self.delete_playback_progress(user_id, target).await?;
                }
            },
            PersonState::Bookmark { state, .. } => match (state, edition) {
                (Some(mark), Some(edition_id)) => {
                    return self.put_bookmark(user_id, edition_id, target, mark).await;
                }
                (Some(_), None) => {}
                (None, _) => {
                    self.delete_bookmark(user_id, target).await?;
                }
            },
            PersonState::TitleState { state, .. } => {
                let edit = match state {
                    Some(state) => UserStateEdit {
                        is_finished: Some(state.finished),
                        rating_overall: stars(state.rating_overall),
                        rating_performance: stars(state.rating_performance),
                        rating_story: stars(state.rating_story),
                        tags: if state.tags.is_empty() {
                            FieldEdit::Clear
                        } else {
                            FieldEdit::Set(state.tags.join(" "))
                        },
                    },
                    None => UserStateEdit {
                        is_finished: Some(false),
                        rating_overall: FieldEdit::Clear,
                        rating_performance: FieldEdit::Clear,
                        rating_story: FieldEdit::Clear,
                        tags: FieldEdit::Clear,
                    },
                };
                self.edit_user_title_state(user_id, target, &edit).await?;
            }
            PersonState::Follow { state, .. } => {
                let Some((kind_text, entity_id)) = target.split_once(':') else {
                    return Ok(LocalWrite::Written);
                };
                let Some(kind) = FollowKind::parse(kind_text) else {
                    return Ok(LocalWrite::Written);
                };
                let subject = DiscoverSubject::User(user_id);
                match state {
                    Some(follow) => {
                        // How a series follow wishes is this library's own
                        // choice: a synced change keeps it.
                        let kept = self
                            .effective_follow_row(&subject.key(), kind, entity_id)
                            .await?
                            .and_then(|row| row.wish_track);
                        let choice = FollowChoice {
                            kind,
                            id: entity_id,
                            notify: Some(follow.notify),
                            wish_track: kept.as_deref(),
                        };
                        // Past the follow limit the record waits.
                        match self.set_follow(&subject, None, &choice).await {
                            Ok(_) => {}
                            Err(LibraryError::Invalid(_)) => return Ok(LocalWrite::Full),
                            Err(err) => return Err(err),
                        }
                    }
                    None => {
                        self.remove_follow(&subject, kind, entity_id).await?;
                    }
                }
            }
            PersonState::Exclusion { state, .. } => {
                let Some(work) = TasteWorkId::parse(target) else {
                    return Ok(LocalWrite::Written);
                };
                let subject = DiscoverSubject::User(user_id);
                match self
                    .set_taste_exclusion(&subject, &work, state.is_some())
                    .await
                {
                    Ok(_) => {}
                    Err(LibraryError::Invalid(_)) => return Ok(LocalWrite::Full),
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(LocalWrite::Written)
    }

    /// Stores a bookmark under the id it has on every install: created
    /// when the person has none by that id (and fewer than
    /// [`MAX_BOOKMARKS_PER_EDITION`] in the edition), else moved and
    /// renamed.
    ///
    /// # Returns
    ///
    /// [`LocalWrite::Full`] when the bookmark is new and the edition is
    /// full.
    async fn put_bookmark(
        &self,
        user_id: i64,
        edition_id: &str,
        bookmark_id: &str,
        mark: &BookmarkState,
    ) -> Result<LocalWrite> {
        let now = now_str();
        let position = i64::try_from(mark.position_ms).unwrap_or(i64::MAX);
        let title = truncate_text(mark.title.trim(), MAX_BOOKMARK_TITLE_BYTES);
        let cap = i64::try_from(MAX_BOOKMARKS_PER_EDITION).unwrap_or(i64::MAX);
        let mut statements = vec![
            // First, so two additions queue on the topic's row and the
            // second counts the first's bookmark, as a local add does.
            bump(LiveTopic::Playback),
            batch::exec(
                "INSERT INTO bookmarks \
                 (id, user_id, edition_id, position_ms, title, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ? WHERE NOT EXISTS (\
                 SELECT 1 FROM bookmarks WHERE id = ?) AND \
                 (SELECT COUNT(*) FROM bookmarks WHERE user_id = ? AND edition_id = ?) < ?",
                vec![
                    batch::text(bookmark_id),
                    batch::int(user_id),
                    batch::text(edition_id),
                    batch::int(position),
                    batch::text(&title),
                    batch::text(&now),
                    batch::text(&now),
                    batch::text(bookmark_id),
                    batch::int(user_id),
                    batch::text(edition_id),
                    batch::int(cap),
                ],
            ),
            batch::exec(
                "UPDATE bookmarks SET position_ms = ?, title = ?, updated_at = ? \
                 WHERE id = ? AND user_id = ?",
                vec![
                    batch::int(position),
                    batch::text(&title),
                    batch::text(&now),
                    batch::text(bookmark_id),
                    batch::int(user_id),
                ],
            ),
        ];
        // Only when the bookmark is there: a full edition wrote nothing.
        let exists = [batch::text(bookmark_id), batch::int(user_id)];
        statements.extend(person_change_if(
            user_id,
            PersonKind::Bookmark,
            bookmark_id,
            &now,
            "EXISTS (SELECT 1 FROM bookmarks WHERE id = ? AND user_id = ?)",
            &exists,
        ));
        let operation_id = format!("bookmark-put-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        // The update touches the row whether it was there or just made.
        Ok(if batch::rows_affected(&reply, 2) > 0 {
            LocalWrite::Written
        } else {
            LocalWrite::Full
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
                if !picked.is_empty() && bytes + size > MAX_PERSON_BATCH_BYTES {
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
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT record_key, version, body, target, applied FROM person_records \
             WHERE user_id = ? AND via_link = ?",
            [Value::from(link.user_id), Value::from(link_id)],
        )
        .await
        .map_err(orm)?;
        let mut dropped = 0;
        for row in &rows {
            let Some(record) = stored_record(row)? else {
                continue;
            };
            if let (APPLY_DONE, Some(target)) = (record.applied, record.target.as_deref()) {
                let current = self
                    .local_state(link.user_id, record.state.kind(), target, Some(&record))
                    .await?;
                if current.is_some_and(|c| same_state(&c, &record.state))
                    && !record.state.is_tombstone()
                {
                    self.write_local(link.user_id, &tombstone_of(&record.state), target, None)
                        .await?;
                }
            }
            let statements = vec![batch::exec(
                "DELETE FROM person_records WHERE user_id = ? AND kind = ? AND record_key = ? \
                 AND via_link = ?",
                vec![
                    batch::int(link.user_id),
                    batch::text(record.state.kind().as_str()),
                    batch::text(&record.record_key),
                    batch::text(link_id),
                ],
            )];
            let operation_id = format!("person-forget-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            dropped += 1;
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
        ];
        let operation_id = format!("person-unlink-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        // The tombstones written above leave markers; with the link gone
        // and no other link they are dropped by the next pass.
        Ok(dropped)
    }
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
fn truncate_text(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end().to_string()
}

/// How writing a record into the person's own table went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocalWrite {
    /// The row holds the record's state.
    Written,
    /// The person is at a limit here and the record would add a row; it
    /// waits until there is room.
    Full,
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
    let mut delete_params = vec![
        batch::int(user_id),
        batch::text(kind),
        batch::text(record_key),
        batch::text(&version),
    ];
    delete_params.extend(guard_params.iter().cloned());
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
        batch::int(user_id),
        batch::text(kind),
        batch::text(record_key),
    ];
    insert_params.extend(guard_params);
    Ok(vec![
        batch::exec(
            &format!(
                "DELETE FROM person_records \
                 WHERE user_id = ? AND kind = ? AND record_key = ? AND version < ?{guard_sql}"
            ),
            delete_params,
        ),
        batch::exec(
            &format!(
                "INSERT INTO person_records \
                 (user_id, kind, record_key, version, body, target, via_link, applied, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ? WHERE NOT EXISTS (\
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

#[cfg(test)]
#[path = "person_records_tests.rs"]
mod tests;
