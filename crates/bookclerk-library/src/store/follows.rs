//! Follows: the series and people one person follows
//! (`patron_follows`, `docs/internals/discovery.md#follows`).
//!
//! A follow is keyed by the person's Discover subject, so the operator, a
//! first-party user and a portal identity without a user can each follow.
//! It names the series or person by the id it had when followed; a merge
//! since is resolved when the follow is read. Each change publishes
//! a follow event, which refreshes the person's Discover. The
//! daemon's `follow_check` job reads every follow to notify about new
//! titles and to keep wishing for a followed series' track.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, SecondsFormat, Utc};
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter, QueryOrder};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::entity_pages::{EntityRef, PersonRole, SeriesEntryRow};
use super::library_model::find_chunked_paged;
use super::personal_events::ChangeOrigin;
use super::person_records::{follow_ref, subject_change};
use super::recording_tracks::{TrackGroup, WorkRecording};
use super::store_entities::StoreEntityKey;
use super::{DiscoverSubject, LibraryStore};
use crate::entities::{entity_merges, patron_follows, store_listings, title_requests, works};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use bookclerk_node_proto::PersonKind;
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};

/// Most ids an unfollow marks inside its own batch (two statements each,
/// beside the delete, well under the smallest statement limit a profile
/// allows).
const MARKERS_PER_REMOVAL: usize = 40;

/// Most follows one person keeps; a follow past it is refused.
pub const MAX_FOLLOWS: usize = 500;

/// What a follow follows.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FollowKind {
    /// A series.
    Series,
    /// A person, for everything they write, host or read.
    Person,
}

impl FollowKind {
    /// Every kind, in the order of the `entity_kind` CHECK list.
    pub const ALL: [Self; 2] = [Self::Series, Self::Person];

    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Series => "series",
            Self::Person => "person",
        }
    }

    /// Parses the stored spelling; `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "series" => Some(Self::Series),
            "person" => Some(Self::Person),
            _ => None,
        }
    }

    /// The web app page of what is followed.
    ///
    /// # Arguments
    ///
    /// * `id` - The `series` or `contributors` id.
    #[must_use]
    pub fn page_path(self, id: &str) -> String {
        match self {
            Self::Series => format!("/series/{id}"),
            Self::Person => format!("/people/{id}"),
        }
    }
}

/// One follow, as the person sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct Follow {
    /// What is followed.
    pub kind: FollowKind,
    /// The `series` or `contributors` id followed (the survivor, when the
    /// id followed was merged since).
    #[schema(example = "8f3c2a1e-5b7d-4c9a-9e2f-1a0b3c4d5e6f")]
    pub id: String,
    /// Its name as the library keeps it.
    #[schema(example = "The Murderbot Diaries")]
    pub name: String,
    /// Whether a new title sends the person a notification. Only a person
    /// with a patron account receives them; the operator and a sign-in
    /// with no patron behind it get none.
    #[schema(example = true)]
    pub notify: bool,
    /// For a series: the recording track key every entry is wished for in
    /// (`narration:full:en`); absent when the follow wishes for nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "narration:full:en")]
    pub wish_track: Option<String>,
    /// RFC 3339 time the follow was made.
    #[schema(example = "2026-12-07T12:00:00Z")]
    pub created_at: String,
}

/// A follow as set, with the wishes it still owes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowSet {
    /// The follow now.
    pub follow: Follow,
    /// Set while the entries the series had when the follow started
    /// wishing in its track are not all wished for: this change started
    /// it, or an earlier pass over them stopped part way.
    pub backlog: Option<WishBacklog>,
}

/// The entries a series had when a follow started wishing in a track,
/// still to be wished for ([`LibraryStore::wish_follow_backlog`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WishBacklog {
    /// The follower's Discover subject key.
    pub subject_key: String,
    /// The series id the follow is stored under.
    pub entity_id: String,
    /// The track key to wish in.
    pub track: String,
    /// When the follow started wishing in the track, as stored.
    pub since: String,
    /// A wish the person closed at this time or later is not made again:
    /// `since`, or earlier when a merge joined this follow with one that
    /// wished in the track before.
    pub dropped_since: String,
}

/// The backlog the follow that `rows` stand for has left in `track`, if
/// any: `rows` are one follow's rows, oldest first, more than one while a
/// merge has not folded them yet. Any of them may owe it.
fn backlog_of(rows: &[&patron_follows::Model], track: Option<&str>) -> Option<WishBacklog> {
    let track = track?;
    let wishing = || rows.iter().filter(|r| r.wish_track.as_deref() == Some(track));
    let (row, since) =
        wishing().find_map(|r| Some((r, r.wish_backlog_since.as_ref()?)))?;
    let dropped_since = wishing()
        .map(|r| r.wish_backlog_since.as_ref().unwrap_or(&r.created_at))
        .min_by_key(|at| parse_time(at))?;
    Some(WishBacklog {
        subject_key: row.subject_key.clone(),
        entity_id: row.entity_id.clone(),
        track: track.to_string(),
        since: since.clone(),
        dropped_since: dropped_since.clone(),
    })
}

/// The id of the wish for `work_id` that every pass over `backlog` makes.
fn backlog_wish_uuid(backlog: &WishBacklog, work_id: &str) -> String {
    let name = [
        backlog.subject_key.as_str(),
        &backlog.track,
        &backlog.since,
        work_id,
    ]
    .join("\n");
    Uuid::new_v5(&BACKLOG_WISHES, name.as_bytes()).to_string()
}

/// Namespace of the ids [`backlog_wish_uuid`] makes.
const BACKLOG_WISHES: Uuid = Uuid::from_u128(0x6f0c_9d1e_3a57_4b8e_9c42_71d5_e80b_26fa);

/// How a follow is set: what the person chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowChoice<'a> {
    /// What is followed.
    pub kind: FollowKind,
    /// The `series` or `contributors` id.
    pub id: &'a str,
    /// Whether a new title notifies; `None` keeps an existing follow's
    /// choice and notifies on a new one.
    pub notify: Option<bool>,
    /// For a series: the track key to keep wishing in; ignored otherwise.
    pub wish_track: Option<&'a str>,
}

/// A stored follow, for the job that checks every follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowRow {
    /// The follower's Discover subject key.
    pub subject_key: String,
    /// The portal identity a series follow wishes as.
    pub identity_id: Option<i64>,
    /// What is followed.
    pub kind: FollowKind,
    /// The id as stored (before any merge is resolved).
    pub entity_id: String,
    /// Whether a new title notifies.
    pub notify: bool,
    /// The track key a series follow keeps wishing in.
    pub wish_track: Option<String>,
    /// The entries it started with that are still to be wished for.
    pub backlog: Option<WishBacklog>,
    /// Titles first known after this time are new.
    pub seen_at: DateTime<Utc>,
}

/// `at` as a follow's seen time is stored.
fn seen_stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// The statement of [`LibraryStore::mark_follow_seen`], for a batch that
/// also writes what the check found.
pub(super) fn follow_seen_statement(row: &FollowRow, at: DateTime<Utc>) -> TypedDbStatement {
    let stamp = seen_stamp(at);
    batch::exec(
        "UPDATE patron_follows SET seen_at = ? \
         WHERE subject_key = ? AND entity_kind = ? AND entity_id = ? AND seen_at < ?",
        vec![
            batch::text(&stamp),
            batch::text(&row.subject_key),
            batch::text(row.kind.as_str()),
            batch::text(&row.entity_id),
            batch::text(&stamp),
        ],
    )
}

/// The works of a followed series or person, with its store ids.
#[derive(Debug, Clone, PartialEq)]
pub struct FollowedWorks {
    /// The series or person (the survivor of a merge).
    pub entity: EntityRef,
    /// Its works: a series' entries in reading order, a person's by id.
    pub work_ids: Vec<String>,
    /// A series' entries, which say what recordings of each work it lists;
    /// empty for a person.
    pub entries: Vec<SeriesEntryRow>,
    /// Those of `work_ids` a person reads without having written them; empty
    /// for a series.
    pub only_read: BTreeSet<String>,
    /// Its store ids, which a catalog fill lists for new titles.
    pub keys: Vec<StoreEntityKey>,
}

impl FollowedWorks {
    /// The kinds of recording the works exist in; of a series, only the
    /// recordings it lists.
    ///
    /// # Arguments
    ///
    /// * `recordings` - The works' recordings
    ///   ([`LibraryStore::work_recordings`]).
    #[must_use]
    pub fn tracks(&self, recordings: &BTreeMap<String, Vec<WorkRecording>>) -> Vec<TrackGroup> {
        if self.entries.is_empty() {
            super::group_by_track(recordings)
        } else {
            super::series_tracks(&self.entries, recordings)
        }
    }
}

/// The current time in the stored RFC 3339 form.
fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Parses a stored RFC 3339 time; the Unix epoch for a malformed one, so a
/// bad row reads every title as new once rather than failing the check.
fn parse_time(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_default()
}

impl LibraryStore {
    /// The series or person a follow of `kind` names.
    pub(super) async fn resolve_followed(&self, kind: FollowKind, id: &str) -> Result<Option<EntityRef>> {
        match kind {
            FollowKind::Series => self.resolve_series(id).await,
            FollowKind::Person => self.resolve_contributor(id).await,
        }
    }

    /// The ids a follow of the series or person `survivor` may be stored
    /// under: its own and every id that merged into it.
    async fn follow_aliases(&self, kind: FollowKind, survivor: &str) -> Result<Vec<String>> {
        let merge_kind = match kind {
            FollowKind::Series => "series",
            FollowKind::Person => "contributor",
        };
        let mut ids = vec![survivor.to_string()];
        ids.extend(
            entity_merges::Entity::find()
                .filter(entity_merges::Column::Kind.eq(merge_kind))
                .filter(entity_merges::Column::SurvivorId.eq(survivor))
                .all(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
                .into_iter()
                .map(|m| m.loser_id),
        );
        Ok(ids)
    }

    /// Follows a series or person for `subject`, or changes the follow.
    ///
    /// A follow stored under an id that has merged since is moved to the
    /// survivor, keeping its times; two follows a merge made one become
    /// one row.
    ///
    /// # Arguments
    ///
    /// * `subject` - Who follows.
    /// * `identity_id` - The portal identity a series follow wishes as;
    ///   `None` keeps the one stored.
    /// * `choice` - What is followed and how.
    /// * `origin` - Who made the change, for the event.
    ///
    /// # Returns
    ///
    /// The follow and its backlog, or `None` when no series or
    /// person has the id. A new follow counts titles from now on as new;
    /// a changed one keeps its time.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] past [`MAX_FOLLOWS`]; the database
    /// error otherwise.
    pub async fn set_follow(
        &self,
        subject: &DiscoverSubject,
        identity_id: Option<i64>,
        choice: &FollowChoice<'_>,
        origin: ChangeOrigin<'_>,
    ) -> Result<Option<FollowSet>> {
        let Some(entity) = self.resolve_followed(choice.kind, choice.id).await? else {
            return Ok(None);
        };
        let subject_key = subject.key();
        let aliases = self.follow_aliases(choice.kind, &entity.id).await?;
        let existing = patron_follows::Entity::find()
            .filter(patron_follows::Column::SubjectKey.eq(subject_key.clone()))
            .order_by_asc(patron_follows::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        let mine: Vec<&patron_follows::Model> = existing
            .iter()
            .filter(|r| r.entity_kind == choice.kind.as_str() && aliases.contains(&r.entity_id))
            .collect();
        // Rows are counted, so a pair a merge has not yet folded into one
        // counts twice until either is set again.
        if mine.is_empty() && existing.len() >= MAX_FOLLOWS {
            return Err(LibraryError::Invalid(format!(
                "a person follows at most {MAX_FOLLOWS} series and people"
            )));
        }
        let wish_track = match choice.kind {
            FollowKind::Series => choice
                .wish_track
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            FollowKind::Person => None,
        };
        let now = now_rfc3339();
        let keeper = mine
            .iter()
            .find(|r| r.entity_id == entity.id)
            .or_else(|| mine.first())
            .copied();
        let notify = choice
            .notify
            .unwrap_or_else(|| mine.first().is_none_or(|k| k.notify != 0));
        let marker = || {
            subject_change(
                subject,
                PersonKind::Follow,
                &follow_ref(choice.kind, &entity.id),
                &now,
            )
        };
        // The entries a track starts with are owed from the change that
        // starts it, in its own batch, until a pass over them ends.
        let started = |previous: Option<&str>| {
            wish_track
                .as_ref()
                .filter(|track| previous != Some(track.as_str()))
                .map(|_| now.clone())
        };
        let followed = match keeper {
            Some(_) => crate::FOLLOW_UPDATED,
            None => crate::FOLLOW_ADDED,
        };
        let (created_at, backlog_since) = match keeper {
            None => {
                // One host batch: the upsert (UPDATE, then INSERT OR IGNORE,
                // since canonical SQL-v1 has no `ON CONFLICT … DO UPDATE`)
                // and its marker land together, so a failed marker never
                // leaves a saved follow whose retry would skip wish intake.
                // A concurrent first follow wins; this one then only
                // changes how it wishes, and how it notifies when chosen.
                let since = started(None);
                let mut set = String::from("wish_track = ?, wish_backlog_since = ?, updated_at = ?");
                let mut params = vec![
                    batch::text_opt(wish_track.as_deref()),
                    batch::text_opt(since.as_deref()),
                    batch::text(&now),
                ];
                if let Some(chosen) = choice.notify {
                    set.push_str(", notify = ?");
                    params.push(batch::int(i64::from(chosen)));
                }
                params.extend([
                    batch::text(&subject_key),
                    batch::text(choice.kind.as_str()),
                    batch::text(&entity.id),
                ]);
                let mut statements = vec![
                    batch::exec(
                        &format!(
                            "UPDATE patron_follows SET {set} \
                             WHERE subject_key = ? AND entity_kind = ? AND entity_id = ?"
                        ),
                        params,
                    ),
                    batch::exec(
                        "INSERT OR IGNORE INTO patron_follows \
                         (subject_key, identity_id, entity_kind, entity_id, notify, \
                          wish_track, wish_backlog_since, seen_at, created_at, updated_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        vec![
                            batch::text(&subject_key),
                            batch::int_opt(identity_id),
                            batch::text(choice.kind.as_str()),
                            batch::text(&entity.id),
                            batch::int(i64::from(notify)),
                            batch::text_opt(wish_track.as_deref()),
                            batch::text_opt(since.as_deref()),
                            batch::text(&now),
                            batch::text(&now),
                            batch::text(&now),
                        ],
                    ),
                ];
                statements.extend(marker());
                let operation_id = format!("follow-set-{}", Uuid::new_v4());
                self.execute_host_batch(batch::request(&operation_id, statements))
                    .await?;
                (now.clone(), since)
            }
            Some(keeper) => {
                // The oldest row's time stays the follow's.
                let created_at = mine
                    .first()
                    .map_or_else(|| keeper.created_at.clone(), |r| r.created_at.clone());
                let mut statements = Vec::new();
                let others: Vec<&str> = mine
                    .iter()
                    .filter(|r| r.entity_id != keeper.entity_id)
                    .map(|r| r.entity_id.as_str())
                    .collect();
                if !others.is_empty() {
                    let marks = vec!["?"; others.len()].join(", ");
                    let mut params =
                        vec![batch::text(&subject_key), batch::text(choice.kind.as_str())];
                    params.extend(others.iter().map(|id| batch::text(id)));
                    statements.push(batch::exec(
                        &format!(
                            "DELETE FROM patron_follows WHERE subject_key = ? \
                             AND entity_kind = ? AND entity_id IN ({marks})"
                        ),
                        params,
                    ));
                }
                // Folding a merge's rows into a newer one keeps the oldest
                // row's settings: that row is the follow the list shows
                // and the check acts on.
                let oldest = mine
                    .first()
                    .copied()
                    .filter(|r| r.entity_id != keeper.entity_id);
                // Without a notification choice the column is not written
                // (unless the oldest row's choice moves over), so a change
                // saved since `notify` was read stays.
                let mut notify_set = String::new();
                let mut params = Vec::new();
                if let Some(chosen) = choice.notify.map(i64::from).or(oldest.map(|r| r.notify)) {
                    notify_set.push_str("notify = ?, ");
                    params.push(batch::int(chosen));
                }
                if let Some(row) = oldest {
                    notify_set.push_str("seen_at = ?, ");
                    params.push(batch::text(&row.seen_at));
                }
                // The oldest row is the follow the list showed, so its
                // track tells whether wishing started; when it did not, what
                // any of the rows still owes in the track is left. A kept
                // track of a single row leaves the column alone, so a pass
                // that ended since the read stays ended.
                let previous = mine.first().copied().unwrap_or(keeper);
                let same_track = previous.wish_track == wish_track;
                let backlog_since = if same_track {
                    backlog_of(&mine, wish_track.as_deref()).map(|b| b.dropped_since)
                } else {
                    started(previous.wish_track.as_deref())
                };
                if !same_track || mine.len() > 1 {
                    notify_set.push_str("wish_backlog_since = ?, ");
                    params.push(batch::text_opt(backlog_since.as_deref()));
                }
                let mut head = vec![
                    batch::text(&entity.id),
                    batch::int_opt(identity_id.or(keeper.identity_id)),
                ];
                head.append(&mut params);
                head.extend([
                    batch::text_opt(wish_track.as_deref()),
                    batch::text(&created_at),
                    batch::text(&now),
                    batch::text(&subject_key),
                    batch::text(choice.kind.as_str()),
                    batch::text(&keeper.entity_id),
                ]);
                statements.push(batch::exec(
                    &format!(
                        "UPDATE patron_follows SET entity_id = ?, identity_id = ?, {notify_set}\
                         wish_track = ?, created_at = ?, updated_at = ? \
                         WHERE subject_key = ? AND entity_kind = ? AND entity_id = ?"
                    ),
                    head,
                ));
                statements.extend(marker());
                let operation_id = format!("follow-set-{}", Uuid::new_v4());
                self.execute_host_batch(batch::request(&operation_id, statements))
                    .await?;
                (created_at, backlog_since)
            }
        };
        self.publish_follow_event(followed, &subject_key, choice.kind, &entity.id, origin)
            .await;
        let backlog = wish_track
            .clone()
            .zip(backlog_since)
            .map(|(track, since)| WishBacklog {
                subject_key,
                entity_id: entity.id.clone(),
                track,
                dropped_since: since.clone(),
                since,
            });
        Ok(Some(FollowSet {
            backlog,
            follow: Follow {
                kind: choice.kind,
                id: entity.id,
                name: entity.name,
                notify,
                wish_track,
                created_at,
            },
        }))
    }

    /// Stops `subject` following a series or person; `origin` is who asked,
    /// for the event.
    ///
    /// # Returns
    ///
    /// True when a follow was removed: one under the id given, under the
    /// id it merged into, or under any id merged into that one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn remove_follow(
        &self,
        subject: &DiscoverSubject,
        kind: FollowKind,
        id: &str,
        origin: ChangeOrigin<'_>,
    ) -> Result<bool> {
        let (ids, survivor) = match self.resolve_followed(kind, id).await? {
            Some(entity) => {
                let mut ids = self.follow_aliases(kind, &entity.id).await?;
                if !ids.iter().any(|a| a == id) {
                    ids.push(id.to_string());
                }
                (ids, entity.id)
            }
            None => (vec![id.to_string()], id.to_string()),
        };
        let subject_key = subject.key();
        // The removal and its change marker are one batch.
        let marks = vec!["?"; ids.len()].join(", ");
        let mut params = vec![batch::text(&subject_key), batch::text(kind.as_str())];
        params.extend(ids.iter().map(|id| batch::text(id)));
        let mut statements = vec![batch::exec(
            &format!(
                "DELETE FROM patron_follows WHERE subject_key = ? \
                 AND entity_kind = ? AND entity_id IN ({marks})"
            ),
            params,
        )];
        // A marker for every id the follow may have crossed a link under
        // (a record held for an id merged since names that id), so each
        // linked library drops it. They go in the removal's own batch, so
        // a stop cannot leave the delete without them; past what one batch
        // holds (a follow merged dozens of times), the rest are written
        // before the batch as well as after it.
        let now = now_rfc3339();
        let mut marked = vec![survivor.as_str()];
        marked.extend(
            ids.iter()
                .filter(|alias| **alias != survivor)
                .map(String::as_str),
        );
        let (inline, extra) = marked.split_at(marked.len().min(MARKERS_PER_REMOVAL));
        let extra_markers = || -> Vec<Vec<_>> {
            extra
                .chunks(20)
                .map(|chunk| {
                    chunk
                        .iter()
                        .flat_map(|alias| {
                            subject_change(
                                subject,
                                PersonKind::Follow,
                                &follow_ref(kind, alias),
                                &now,
                            )
                        })
                        .collect()
                })
                .collect()
        };
        for markers in extra_markers() {
            self.note_person_change(markers).await?;
        }
        for alias in inline {
            statements.extend(subject_change(
                subject,
                PersonKind::Follow,
                &follow_ref(kind, alias),
                &now,
            ));
        }
        let operation_id = format!("follow-remove-{}", Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        let removed = batch::rows_affected(&reply, 0);
        for markers in extra_markers() {
            self.note_person_change(markers).await?;
        }
        if removed > 0 {
            self.publish_follow_event(crate::FOLLOW_REMOVED, &subject_key, kind, &survivor, origin)
                .await;
        }
        Ok(removed > 0)
    }

    /// Everything `subject` follows, by kind and then name.
    ///
    /// A follow whose series or person is gone is left out; two follows
    /// that a merge made one are listed once.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn list_follows(&self, subject: &DiscoverSubject) -> Result<Vec<Follow>> {
        let rows = patron_follows::Entity::find()
            .filter(patron_follows::Column::SubjectKey.eq(subject.key()))
            .order_by_asc(patron_follows::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        let mut out: BTreeMap<(FollowKind, String), Follow> = BTreeMap::new();
        for row in rows {
            let Some(kind) = FollowKind::parse(&row.entity_kind) else {
                continue;
            };
            let Some(entity) = self.resolve_followed(kind, &row.entity_id).await? else {
                continue;
            };
            out.entry((kind, entity.id.clone())).or_insert(Follow {
                kind,
                id: entity.id,
                name: entity.name,
                notify: row.notify != 0,
                wish_track: row.wish_track,
                created_at: row.created_at,
            });
        }
        let mut follows: Vec<Follow> = out.into_values().collect();
        follows.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(follows)
    }

    /// Whether `subject` follows the series or person `id` names, and how.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn follow_of(
        &self,
        subject: &DiscoverSubject,
        kind: FollowKind,
        id: &str,
    ) -> Result<Option<Follow>> {
        Ok(self
            .list_follows(subject)
            .await?
            .into_iter()
            .find(|f| f.kind == kind && f.id == id))
    }

    /// A page of every stored follow, in key order, after `after`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn follows_page(
        &self,
        after: Option<&(String, String, String)>,
        limit: u64,
    ) -> Result<Vec<FollowRow>> {
        use sea_orm::QuerySelect as _;
        let mut query = patron_follows::Entity::find()
            .order_by_asc(patron_follows::Column::SubjectKey)
            .order_by_asc(patron_follows::Column::EntityKind)
            .order_by_asc(patron_follows::Column::EntityId)
            .limit(limit);
        if let Some((subject, kind, id)) = after {
            query = query.filter(
                Condition::any()
                    .add(patron_follows::Column::SubjectKey.gt(subject.clone()))
                    .add(
                        Condition::all()
                            .add(patron_follows::Column::SubjectKey.eq(subject.clone()))
                            .add(patron_follows::Column::EntityKind.gt(kind.clone())),
                    )
                    .add(
                        Condition::all()
                            .add(patron_follows::Column::SubjectKey.eq(subject.clone()))
                            .add(patron_follows::Column::EntityKind.eq(kind.clone()))
                            .add(patron_follows::Column::EntityId.gt(id.clone())),
                    ),
            );
        }
        Ok(query
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
            .into_iter()
            .filter_map(|r| {
                Some(FollowRow {
                    backlog: backlog_of(&[&r], r.wish_track.as_deref()),
                    kind: FollowKind::parse(&r.entity_kind)?,
                    subject_key: r.subject_key,
                    identity_id: r.identity_id,
                    entity_id: r.entity_id,
                    notify: r.notify != 0,
                    wish_track: r.wish_track,
                    seen_at: parse_time(&r.seen_at),
                })
            })
            .collect())
    }

    /// The follow `subject_key` has of the series or person `survivor`
    /// stands for, read now: of the rows a merge has not yet folded into
    /// one, the oldest, as [`Self::list_follows`] shows it, with the
    /// backlog any of them still owes in its track. `None` when the person
    /// no longer follows it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn effective_follow_row(
        &self,
        subject_key: &str,
        kind: FollowKind,
        survivor: &str,
    ) -> Result<Option<FollowRow>> {
        let aliases = self.follow_aliases(kind, survivor).await?;
        let rows = patron_follows::Entity::find()
            .filter(patron_follows::Column::SubjectKey.eq(subject_key))
            .filter(patron_follows::Column::EntityKind.eq(kind.as_str()))
            .filter(patron_follows::Column::EntityId.is_in(aliases))
            .order_by_asc(patron_follows::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        let rows: Vec<&patron_follows::Model> = rows.iter().collect();
        Ok(rows.first().map(|r| FollowRow {
            backlog: backlog_of(&rows, r.wish_track.as_deref()),
            kind,
            subject_key: r.subject_key.clone(),
            identity_id: r.identity_id,
            entity_id: r.entity_id.clone(),
            notify: r.notify != 0,
            wish_track: r.wish_track.clone(),
            seen_at: parse_time(&r.seen_at),
        }))
    }

    /// Moves a follow's seen time forward to `at`: titles known by then
    /// are no longer new to it. A seen time already past `at` (a later
    /// check finished first) stays.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn mark_follow_seen(&self, row: &FollowRow, at: DateTime<Utc>) -> Result<()> {
        let stamp = seen_stamp(at);
        patron_follows::Entity::update_many()
            .col_expr(
                patron_follows::Column::SeenAt,
                sea_orm::sea_query::Expr::value(stamp.clone()),
            )
            .filter(patron_follows::Column::SubjectKey.eq(row.subject_key.clone()))
            .filter(patron_follows::Column::EntityKind.eq(row.kind.as_str()))
            .filter(patron_follows::Column::EntityId.eq(row.entity_id.clone()))
            .filter(patron_follows::Column::SeenAt.lt(stamp.clone()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(())
    }

    /// The works of the series or person a follow names, with its store
    /// ids; `None` when it is gone.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn followed_works(
        &self,
        kind: FollowKind,
        id: &str,
    ) -> Result<Option<FollowedWorks>> {
        Ok(match kind {
            FollowKind::Series => self.series_page_rows(id).await?.map(|rows| FollowedWorks {
                entity: rows.series,
                work_ids: rows.entries.iter().map(|e| e.work_id.clone()).collect(),
                entries: rows.entries,
                only_read: BTreeSet::new(),
                keys: rows.store.keys,
            }),
            FollowKind::Person => self
                .person_page_rows(id)
                .await?
                .map(|rows| FollowedWorks {
                    work_ids: rows.work_ids(),
                    only_read: rows
                        .works
                        .into_iter()
                        .filter(|(_, roles)| !roles.contains(&PersonRole::Author))
                        .map(|(work, _)| work)
                        .collect(),
                    entity: rows.person,
                    entries: Vec::new(),
                    keys: rows.store.keys,
                }),
        })
    }

    /// Those of `work_ids` the library first knew after `after` and by
    /// `until`: a check that moves a follow's seen time to `until` leaves
    /// a later title to the next check rather than to both.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_known_after(
        &self,
        work_ids: &[String],
        after: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<BTreeSet<String>> {
        let rows = find_chunked_paged(self, work_ids, &[works::Column::Id], |chunk| {
            works::Entity::find().filter(works::Column::Id.is_in(chunk.iter().cloned()))
        })
        .await?;
        Ok(rows
            .into_iter()
            .filter(|w| {
                let known = parse_time(&w.created_at);
                known > after && known <= until
            })
            .map(|w| w.id)
            .collect())
    }

    /// Wishes for what is left of a follow's `backlog`, then marks it
    /// done, so no later pass wishes for those entries again. A pass that
    /// fails leaves the rest to the next one, and so does one that finds no
    /// recording in the track among `work_ids`.
    ///
    /// An entry whose wish in the track the person closed since the follow
    /// started wishing in it is left out: they dropped it. Two passes over
    /// one backlog at once (a route still wishing and a check) make each
    /// wish once.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - Who wishes; `None` for the operator.
    /// * `work_ids` - The series' works the person may wish for.
    /// * `backlog` - The follow's backlog.
    /// * `limit` - Most wishes to make.
    ///
    /// # Returns
    ///
    /// How many entries the person now wishes for that they did not before.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wish_follow_backlog(
        &self,
        identity_id: Option<i64>,
        work_ids: &[String],
        backlog: &WishBacklog,
        limit: usize,
    ) -> Result<usize> {
        let groups = super::group_by_track(&self.work_recordings(work_ids).await?);
        let Some(group) = groups.iter().find(|g| g.track.key() == backlog.track) else {
            return Ok(0);
        };
        let dropped = self
            .wishes_closed_since(
                identity_id,
                work_ids,
                &group.track,
                parse_time(&backlog.dropped_since),
            )
            .await?;
        let only: BTreeSet<String> = work_ids
            .iter()
            .filter(|w| !dropped.contains(*w))
            .cloned()
            .collect();
        let made = self
            .wish_in_track(
                identity_id,
                work_ids,
                &backlog.track,
                Some(&only),
                limit,
                Some(backlog),
            )
            .await?;
        self.finish_follow_backlog(backlog).await?;
        Ok(made)
    }

    /// Wishes for every entry of a series the person asked for in the
    /// follow's track, also those they dropped before, then marks the
    /// follow's `backlog` done.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - Who wishes; `None` for the operator.
    /// * `work_ids` - The series' works the person may wish for.
    /// * `track_key` - The track to wish in.
    /// * `backlog` - What the follow still owes there, if anything.
    /// * `limit` - Most wishes to make.
    ///
    /// # Returns
    ///
    /// How many entries the person now wishes for that they did not before.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wish_whole_series(
        &self,
        identity_id: Option<i64>,
        work_ids: &[String],
        track_key: &str,
        backlog: Option<&WishBacklog>,
        limit: usize,
    ) -> Result<usize> {
        let made = self
            .wish_in_track(identity_id, work_ids, track_key, None, limit, backlog)
            .await?;
        if let Some(backlog) = backlog {
            self.finish_follow_backlog(backlog).await?;
        }
        Ok(made)
    }

    /// Marks a follow's `backlog` done. One started since (in another
    /// track, or again) stays.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn finish_follow_backlog(&self, backlog: &WishBacklog) -> Result<()> {
        patron_follows::Entity::update_many()
            .col_expr(
                patron_follows::Column::WishBacklogSince,
                sea_orm::sea_query::Expr::value(None::<String>),
            )
            .filter(patron_follows::Column::SubjectKey.eq(backlog.subject_key.clone()))
            .filter(patron_follows::Column::EntityKind.eq(FollowKind::Series.as_str()))
            .filter(patron_follows::Column::EntityId.eq(backlog.entity_id.clone()))
            .filter(patron_follows::Column::WishTrack.eq(backlog.track.clone()))
            .filter(patron_follows::Column::WishBacklogSince.eq(backlog.since.clone()))
            .exec(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?;
        Ok(())
    }

    /// Those of `work_ids` the person had a wish for, in a recording the
    /// followed `track` takes in or in any recording, that closed at
    /// `since` or later.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn wishes_closed_since(
        &self,
        identity_id: Option<i64>,
        work_ids: &[String],
        track: &crate::RecordingTrack,
        since: DateTime<Utc>,
    ) -> Result<BTreeSet<String>> {
        let closed: Vec<title_requests::Model> =
            find_chunked_paged(self, work_ids, &[title_requests::Column::Id], |chunk| {
                let query = title_requests::Entity::find()
                    .filter(title_requests::Column::WorkId.is_in(chunk.iter().cloned()))
                    .filter(title_requests::Column::Status.ne(crate::RequestStatus::Open.as_str()));
                match identity_id {
                    Some(id) => query.filter(title_requests::Column::IdentityId.eq(id)),
                    None => query.filter(title_requests::Column::IdentityId.is_null()),
                }
            })
            .await?
            .into_iter()
            .filter(|wish| parse_time(&wish.updated_at) >= since)
            .collect();
        let editions: Vec<String> = closed.iter().filter_map(|w| w.edition_id.clone()).collect();
        let tracks = self.wish_tracks(&editions).await?;
        Ok(closed
            .into_iter()
            .filter(|wish| {
                wish.edition_id
                    .as_ref()
                    .and_then(|edition| tracks.get(edition))
                    .is_none_or(|wished| track.accepts(wished))
            })
            .map(|wish| wish.work_id)
            .collect())
    }

    /// Wishes, as `identity_id`, for the entries of a followed series in
    /// the track `track_key` that the library does not hold there.
    ///
    /// Each wish names an edition of that track, so only a holding of the
    /// track grants it ([`crate::RecordingTrack`]). An entry the person
    /// already wishes for in the track keeps that wish.
    ///
    /// # Arguments
    ///
    /// * `identity_id` - Who wishes; `None` for the operator.
    /// * `work_ids` - The series' works.
    /// * `track_key` - The track to wish in.
    /// * `only` - When given, wish only for these works (the new ones).
    /// * `limit` - Most wishes to make in one call; entries wished for
    ///   already do not count.
    ///
    /// # Returns
    ///
    /// How many entries the person now wishes for that they did not before.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn wish_followed_track(
        &self,
        identity_id: Option<i64>,
        work_ids: &[String],
        track_key: &str,
        only: Option<&BTreeSet<String>>,
        limit: usize,
    ) -> Result<usize> {
        self.wish_in_track(identity_id, work_ids, track_key, only, limit, None)
            .await
    }

    /// [`Self::wish_followed_track`], where a wish made for a `backlog` has
    /// the id every pass over that backlog gives it. The ids are unique, so
    /// of two passes at once only one makes each wish. Without `only`, an
    /// entry whose wish of that id is closed is wished for afresh.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn wish_in_track(
        &self,
        identity_id: Option<i64>,
        work_ids: &[String],
        track_key: &str,
        only: Option<&BTreeSet<String>>,
        limit: usize,
        backlog: Option<&WishBacklog>,
    ) -> Result<usize> {
        let groups = super::group_by_track(&self.work_recordings(work_ids).await?);
        let Some(group) = groups.into_iter().find(|g| g.track.key() == track_key) else {
            return Ok(0);
        };
        // Every candidate, not the first `limit`: the limit counts wishes
        // made, so entries wished for already do not use it up.
        let wanted: Vec<(String, String)> = group
            .works
            .into_iter()
            .filter(|(work, entry)| !entry.held && only.is_none_or(|o| o.contains(work)))
            .filter_map(|(work, entry)| Some((work, entry.listing_ids.into_iter().next()?)))
            .collect();
        if wanted.is_empty() {
            return Ok(0);
        }
        let listing_ids: Vec<String> = wanted.iter().map(|(_, l)| l.clone()).collect();
        let edition_of: BTreeMap<String, String> =
            find_chunked_paged(self, &listing_ids, &[store_listings::Column::Id], |chunk| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|l| (l.id, l.edition_id))
            .collect();
        let work_ids: Vec<String> = wanted.iter().map(|(w, _)| w.clone()).collect();
        let title_of: BTreeMap<String, String> =
            find_chunked_paged(self, &work_ids, &[works::Column::Id], |chunk| {
                works::Entity::find().filter(works::Column::Id.is_in(chunk.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|w| (w.id, w.title))
            .collect();
        let mut made = 0usize;
        for (work, listing) in wanted {
            if made >= limit {
                break;
            }
            let (Some(edition), Some(title)) = (edition_of.get(&listing), title_of.get(&work))
            else {
                continue;
            };
            let before = self
                .find_open_wishlist(identity_id, &work, Some(edition))
                .await?;
            if before.as_ref().is_some_and(|w| w.recording.is_some()) {
                continue;
            }
            let wished = crate::WishWork {
                work_id: work,
                edition_id: Some(edition.clone()),
            };
            let mut request = crate::NewTitleRequest {
                uuid: backlog.map(|b| backlog_wish_uuid(b, &wished.work_id)),
                identity_id,
                title: title.clone(),
                authors: None,
                asin: None,
                isbn: None,
                notes: None,
                status: crate::RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            };
            if let Err(err) = self.create_title_request_for(&request, Some(&wished), super::personal_events::ChangeOrigin::Host).await {
                // The id is taken when another pass made this wish first.
                let taken = match &request.uuid {
                    Some(uuid) => self.get_title_request_by_uuid(uuid).await?,
                    None => None,
                };
                match taken {
                    None => return Err(err),
                    Some(wish) if only.is_some() || wish.status == crate::RequestStatus::Open => {
                        continue;
                    }
                    Some(_) => {
                        request.uuid = None;
                        self.create_title_request_for(&request, Some(&wished), super::personal_events::ChangeOrigin::Host)
                            .await?;
                    }
                }
            }
            made += 1;
        }
        Ok(made)
    }

    /// Publishes a follow event ([`crate::FOLLOW_ADDED`],
    /// [`crate::FOLLOW_UPDATED`] or [`crate::FOLLOW_REMOVED`]). Best
    /// effort: the follow is written, and Discover's daily refresh catches
    /// a missed event.
    pub(crate) async fn publish_follow_event(
        &self,
        event_type: &'static str,
        subject_key: &str,
        kind: FollowKind,
        id: &str,
        origin: ChangeOrigin<'_>,
    ) {
        let name = match self.resolve_followed(kind, id).await {
            Ok(entity) => entity.map(|e| e.name),
            Err(err) => {
                tracing::warn!(entity = %id, error = %err, "could not read what a follow names");
                None
            }
        };
        let payload = serde_json::json!({
            "subjectKey": subject_key,
            "entityKind": kind.as_str(),
            "entityId": id,
            "name": name,
            "origin": origin.as_str(),
            "originPlugin": origin.plugin_key(),
        });
        let spec = crate::PublishDomainEventSpec {
            event_type: event_type.into(),
            schema_version: 1,
            correlation_id: format!("{subject_key}:{}:{id}", kind.as_str()),
            dedup_key: format!("{event_type}:{}", Uuid::new_v4()),
            payload: payload.to_string(),
            ordering_key: subject_key.to_string(),
            ..crate::PublishDomainEventSpec::default()
        };
        if let Err(err) = self.publish_domain_event(spec).await {
            tracing::warn!(subject = %subject_key, event = event_type, error = %err, "could not publish a follow event");
        }
    }
}

/// The statements that write a follow that came over a link (see
/// [`LibraryStore::imported_follow`]).
pub(crate) struct ImportedFollow {
    /// The writes, without change markers.
    pub(crate) statements: Vec<TypedDbStatement>,
    /// The SQL condition (and its parameters) that holds once the write
    /// landed: a follow that would pass [`MAX_FOLLOWS`] writes nothing.
    pub(crate) landed: (String, Vec<DbValue>),
    /// The id the follow is kept under here.
    pub(crate) entity_id: String,
}

impl LibraryStore {
    /// The writes for a person's follow (or stop) that came over a link,
    /// without change markers: the sender's record carries the change.
    ///
    /// A follow updates how the person's row for the series or person
    /// (under any id merged into it) notifies, or adds one while the
    /// person follows fewer than [`MAX_FOLLOWS`]; how a series follow
    /// wishes stays this library's own choice. A stop removes the row
    /// under every such id. The ids are read first: the caller guards the
    /// statements, so a write since the read changes nothing.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The person.
    /// * `kind` - What is followed.
    /// * `id` - Its id here.
    /// * `notify` - `Some` with whether to notify for a follow, `None` for
    ///   a stop.
    ///
    /// # Returns
    ///
    /// `None` when a follow names no series or person known here.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn imported_follow(
        &self,
        user_id: i64,
        kind: FollowKind,
        id: &str,
        notify: Option<bool>,
    ) -> Result<Option<ImportedFollow>> {
        let subject_key = DiscoverSubject::User(user_id).key();
        let (ids, survivor) = match self.resolve_followed(kind, id).await? {
            Some(entity) => {
                let mut ids = self.follow_aliases(kind, &entity.id).await?;
                for known in [id, entity.id.as_str()] {
                    if !ids.iter().any(|a| a == known) {
                        ids.push(known.to_string());
                    }
                }
                (ids, entity.id)
            }
            None if notify.is_some() => return Ok(None),
            None => (vec![id.to_string()], id.to_string()),
        };
        let marks = vec!["?"; ids.len()].join(", ");
        let rows = |params: &mut Vec<DbValue>| {
            params.extend([batch::text(&subject_key), batch::text(kind.as_str())]);
            params.extend(ids.iter().map(|id| batch::text(id)));
        };
        let in_rows = format!("subject_key = ? AND entity_kind = ? AND entity_id IN ({marks})");
        let now = now_rfc3339();
        let statements = match notify {
            Some(notify) => {
                let mut update = vec![batch::int(i64::from(notify)), batch::text(&now)];
                rows(&mut update);
                let mut insert = vec![
                    batch::text(&subject_key),
                    batch::int_opt(None),
                    batch::text(kind.as_str()),
                    batch::text(&survivor),
                    batch::int(i64::from(notify)),
                    batch::text_opt(None),
                    batch::text(&now),
                    batch::text(&now),
                    batch::text(&now),
                ];
                rows(&mut insert);
                insert.extend([
                    batch::text(&subject_key),
                    batch::int(i64::try_from(MAX_FOLLOWS).unwrap_or(i64::MAX)),
                ]);
                vec![
                    batch::exec(
                        &format!(
                            "UPDATE patron_follows SET notify = ?, updated_at = ? WHERE {in_rows}"
                        ),
                        update,
                    ),
                    batch::exec(
                        &format!(
                            "INSERT OR IGNORE INTO patron_follows \
                             (subject_key, identity_id, entity_kind, entity_id, notify, \
                              wish_track, seen_at, created_at, updated_at) \
                             SELECT ?, ?, ?, ?, ?, ?, ?, ?, ? \
                             WHERE NOT EXISTS (SELECT 1 FROM patron_follows WHERE {in_rows}) \
                             AND (SELECT COUNT(*) FROM patron_follows WHERE subject_key = ?) < ?"
                        ),
                        insert,
                    ),
                ]
            }
            None => {
                let mut params = Vec::new();
                rows(&mut params);
                vec![batch::exec(
                    &format!("DELETE FROM patron_follows WHERE {in_rows}"),
                    params,
                )]
            }
        };
        let landed = match notify {
            Some(_) => {
                let mut params = Vec::new();
                rows(&mut params);
                (
                    format!("EXISTS (SELECT 1 FROM patron_follows WHERE {in_rows})"),
                    params,
                )
            }
            None => ("1 = 1".to_string(), Vec::new()),
        };
        Ok(Some(ImportedFollow {
            statements,
            landed,
            entity_id: survivor,
        }))
    }
}
