//! Splitting a work an automatic merge joined wrongly
//! (`docs/adr/library-data-model.md`: "A wrong automatic merge is undone
//! by an override that splits the work").
//!
//! A split moves some of a work's expressions, with their editions,
//! listings and holdings, to a new work in one atomic batch. The new work
//! copies the old one's title, match key, description, work-level credits
//! and series, its library tags, and each person's own state, tags and
//! review for it. A copied review is not posted to a store: the original
//! keeps its "Also post on" choice and the copy starts without one, so one
//! text is never posted twice. Both works' rows are marked for the
//! person's linked libraries, which hear of a state they have no record of
//! (`docs/adr/person-state.md`). The batch also
//! records an `isolate` override on the new work, so the work matcher keeps
//! joining new listings with the same title to the original work, and
//! publishes `edition_updated` for one edition on each side so the library
//! page index and the works search index refresh both works.

use std::collections::BTreeSet;

use bookclerk_node_proto::PersonKind;
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::Deserialize;
use uuid::Uuid;

use super::person_records::split_change_markers;
use super::{now_str, LibraryStore};
use crate::entities::{editions, expressions, store_listings, works};
use crate::error::{LibraryError, Result};
use crate::sql_plan::EntityTable;
use crate::store_support::batch;

/// Most expressions one split moves: the batch's widest statement binds
/// each id twice plus a few fixed binds, which stays inside the
/// BookclerkSQL minimum of 999 binds, and 256 ids of at most
/// [`MAX_SPLIT_EXPRESSION_ID_BYTES`] keep that statement far under the
/// minimum payload.
pub const MAX_SPLIT_EXPRESSIONS: usize = 256;

/// Binds the widest split statement carries besides its two id lists.
const SPLIT_FIXED_BINDS: usize = 8;

const _: () = assert!(
    2 * MAX_SPLIT_EXPRESSIONS + SPLIT_FIXED_BINDS <= bookclerk_plugin_abi::HOST_MIN_BINDS as usize
);

/// Longest expression id a split body may name, in bytes; ids are UUIDs.
pub const MAX_SPLIT_EXPRESSION_ID_BYTES: usize = 64;

/// `POST /api/library/works/{id}/split` body: the expressions to move.
#[derive(Debug, utoipa::ToSchema)]
// Read by the schema only (no unknown fields); `WorkSplitFields` enforces
// it.
#[serde(deny_unknown_fields)]
pub struct WorkSplitBody {
    /// The expressions to move to the new work (1 to 256 distinct ids, each
    /// at most 64 bytes), from the work detail's editions
    /// (`expression_id`).
    #[schema(example = json!(["4e5f6a7b-8c9d-4e0f-a1b2-c3d4e5f6a7b8"]))]
    expression_ids: Vec<String>,
}

/// [`WorkSplitBody`]'s fields as JSON carries them; read only from a JSON
/// object ([`WorkSplitBody`]'s `Deserialize`), never from an array.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkSplitFields {
    /// See [`WorkSplitBody::expression_ids`].
    expression_ids: Vec<String>,
}

impl<'de> Deserialize<'de> for WorkSplitBody {
    /// Reads the body from a JSON object only.
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let fields: WorkSplitFields = crate::store_support::json::from_object(
            deserializer,
            "a JSON object with expression_ids",
        )?;
        Ok(Self {
            expression_ids: fields.expression_ids,
        })
    }
}

/// A validated [`WorkSplitBody`]: 1 to [`MAX_SPLIT_EXPRESSIONS`] distinct
/// expression ids, each 1 to [`MAX_SPLIT_EXPRESSION_ID_BYTES`] bytes,
/// sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkSplitRequest {
    /// The expressions to move, sorted and distinct.
    expression_ids: Vec<String>,
}

impl WorkSplitRequest {
    /// The expressions to move, sorted and distinct.
    #[must_use]
    pub fn expression_ids(&self) -> &[String] {
        &self.expression_ids
    }
}

impl WorkSplitBody {
    /// Checks the body: every id 1 to [`MAX_SPLIT_EXPRESSION_ID_BYTES`]
    /// bytes, and 1 to [`MAX_SPLIT_EXPRESSIONS`] distinct ids (a repeated
    /// id counts once).
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for an empty or overlong id, or a
    /// count outside the bounds.
    pub fn validate(self) -> Result<WorkSplitRequest> {
        if self
            .expression_ids
            .iter()
            .any(|id| id.is_empty() || id.len() > MAX_SPLIT_EXPRESSION_ID_BYTES)
        {
            return Err(LibraryError::Invalid(format!(
                "an expression id is 1 to {MAX_SPLIT_EXPRESSION_ID_BYTES} bytes"
            )));
        }
        let expression_ids: Vec<String> = self
            .expression_ids
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if expression_ids.is_empty() || expression_ids.len() > MAX_SPLIT_EXPRESSIONS {
            return Err(LibraryError::Invalid(format!(
                "name 1 to {MAX_SPLIT_EXPRESSIONS} expressions to move"
            )));
        }
        Ok(WorkSplitRequest { expression_ids })
    }
}

/// Parses and validates a `POST /api/library/works/{id}/split` body from
/// its raw bytes, sans IO, the way the route reads it: JSON into
/// [`WorkSplitBody`], then [`WorkSplitBody::validate`].
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's JSON
/// shape (unknown or repeated fields, wrong types, a missing field, an
/// array instead of an object) or ids outside the bounds.
pub fn parse_work_split_request(body: &[u8]) -> Result<WorkSplitRequest> {
    serde_json::from_slice::<WorkSplitBody>(body)
        .map_err(|err| LibraryError::Invalid(format!("split body: {err}")))?
        .validate()
}

/// What [`LibraryStore::split_work`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitOutcome {
    /// The expressions now belong to `work_id`, a new work.
    Split {
        /// The new work.
        work_id: String,
    },
    /// No work has this id.
    UnknownWork,
    /// No expression was named, or more than [`MAX_SPLIT_EXPRESSIONS`].
    BadCount,
    /// These named expressions are not the work's.
    NotOfWork(Vec<String>),
    /// The split would leave the work with no expression.
    WouldEmpty,
}

impl LibraryStore {
    /// Moves `expression_ids` out of `work_id` into a new work, as one
    /// atomic batch.
    ///
    /// Every write requires the new work, and the new work is inserted only
    /// while every named expression still belongs to `work_id` and another
    /// stays behind, so a concurrent change writes nothing rather than half
    /// a split.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work to split (`works.id`).
    /// * `expression_ids` - The expressions to move, 1 to
    ///   [`MAX_SPLIT_EXPRESSIONS`]; duplicates count once.
    /// * `user_id` - The Administrator (`users.id`); `None` for the operator.
    ///
    /// # Returns
    ///
    /// What the split did. [`SplitOutcome::Split`] is returned only when
    /// the expressions were moved.
    ///
    /// # Errors
    ///
    /// Returns the database error of a failed read or write, or
    /// [`LibraryError::Conflict`] when the work changed between the read
    /// and the write.
    pub async fn split_work(
        &self,
        work_id: &str,
        expression_ids: &[String],
        user_id: Option<i64>,
    ) -> Result<SplitOutcome> {
        let moved: Vec<String> = expression_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if moved.is_empty() || moved.len() > MAX_SPLIT_EXPRESSIONS {
            return Ok(SplitOutcome::BadCount);
        }
        let known = works::Entity::find_by_id(work_id.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .is_some();
        if !known {
            return Ok(SplitOutcome::UnknownWork);
        }
        let owner = [work_id.to_string()];
        let own: BTreeSet<String> = super::library_model::find_chunked_paged::<
            expressions::Entity,
            _,
        >(self, &owner, &[expressions::Column::Id], |part| {
            expressions::Entity::find()
                .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|x| x.id)
        .collect();
        let foreign: Vec<String> = moved
            .iter()
            .filter(|id| !own.contains(*id))
            .cloned()
            .collect();
        if !foreign.is_empty() {
            return Ok(SplitOutcome::NotOfWork(foreign));
        }
        let kept: Vec<String> = own
            .iter()
            .filter(|id| !moved.contains(id))
            .cloned()
            .collect();
        if kept.is_empty() {
            return Ok(SplitOutcome::WouldEmpty);
        }
        let moved_edition = self.edition_to_publish(&moved).await?;
        let kept_edition = self.edition_to_publish(&kept).await?;

        let new_id = Uuid::new_v4().to_string();
        let revision = Uuid::new_v4().to_string();
        let statements = split_statements(&SplitWrite {
            work_id,
            new_id: &new_id,
            moved: &moved,
            user_id,
            revision: &revision,
            now: &now_str(),
            published: [moved_edition, kept_edition]
                .into_iter()
                .flatten()
                .collect(),
        });
        let operation_id = format!("split-work-{}", Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        let created = works::Entity::find_by_id(new_id.clone())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .is_some();
        if !created {
            return Err(LibraryError::Conflict(format!(
                "work {work_id} changed while it was being split; try again"
            )));
        }
        Ok(SplitOutcome::Split { work_id: new_id })
    }

    /// An edition of `expression_ids` to publish `edition_updated` for,
    /// with the storefront to name as the event's source: one with a
    /// listing when there is one (its store's PluginKey), else any edition
    /// (source `host`), else `None`.
    pub(super) async fn edition_to_publish(
        &self,
        expression_ids: &[String],
    ) -> Result<Option<(String, String)>> {
        let found: Vec<String> = super::library_model::find_chunked_paged::<editions::Entity, _>(
            self,
            expression_ids,
            &[editions::Column::Id],
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|e| e.id)
        .collect();
        let Some(first) = found.first().cloned() else {
            return Ok(None);
        };
        let listed = store_listings::Entity::find()
            .filter(store_listings::Column::EditionId.is_in(found.iter().take(16).cloned()))
            .limit(1)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(Some(match listed {
            Some(listing) => (listing.edition_id, listing.plugin_key),
            None => (first, "host".to_string()),
        }))
    }
}

/// Everything one split writes.
pub struct SplitWrite<'a> {
    /// The work split.
    pub work_id: &'a str,
    /// The new work's id.
    pub new_id: &'a str,
    /// The expressions moved, sorted and distinct.
    pub moved: &'a [String],
    /// The Administrator; `None` for the operator.
    pub user_id: Option<i64>,
    /// This split's revision (a fresh UUID), in the override and the
    /// events' dedup keys.
    pub revision: &'a str,
    /// RFC 3339 write time.
    pub now: &'a str,
    /// Editions to publish `edition_updated` for, with each event's source.
    pub published: Vec<(String, String)>,
}

/// The statements of one split; see [`LibraryStore::split_work`].
pub fn split_statements(p: &SplitWrite<'_>) -> Vec<TypedDbStatement> {
    let list = vec!["?"; p.moved.len()].join(", ");
    let ids = || p.moved.iter().map(|id| batch::text(id));
    let created = "EXISTS (SELECT 1 FROM works WHERE id = ?)";
    let count = i64::try_from(p.moved.len()).unwrap_or(i64::MAX);

    let mut insert_binds: Vec<DbValue> = vec![
        batch::text(p.new_id),
        batch::text(p.now),
        batch::text(p.now),
        batch::text(p.work_id),
        batch::text(p.work_id),
    ];
    insert_binds.extend(ids());
    insert_binds.push(batch::int(count));
    insert_binds.push(batch::text(p.work_id));
    insert_binds.extend(ids());

    let mut move_binds: Vec<DbValue> = vec![
        batch::text(p.new_id),
        batch::text(p.now),
        batch::text(p.work_id),
    ];
    move_binds.extend(ids());
    move_binds.push(batch::text(p.new_id));

    let copy = |sql: &str| {
        batch::exec(
            &format!("{sql} AND {created}"),
            vec![
                batch::text(p.new_id),
                batch::text(p.now),
                batch::text(p.work_id),
                batch::text(p.new_id),
            ],
        )
    };

    let mut out = vec![
        // Takes the original work's row lock first, so on an engine whose
        // batch runs at READ COMMITTED (native Postgres) a concurrent split
        // of the same work waits here, and its guard below then reads the
        // committed state instead of passing on the same snapshot. SQLite
        // already serializes writers.
        batch::exec(
            "UPDATE works SET updated_at = updated_at WHERE id = ?",
            vec![batch::text(p.work_id)],
        ),
        batch::exec(
            &format!(
                "INSERT INTO works \
                 (id, kind, title, match_key, parent_work_id, description, subjects, categories, \
                  cover_url, text_version, vouched, created_at, updated_at) \
                 SELECT ?, kind, title, match_key, parent_work_id, description, subjects, \
                  categories, cover_url, text_version, vouched, ?, ? FROM works \
                 WHERE id = ? \
                   AND (SELECT COUNT(*) FROM expressions WHERE work_id = ? AND id IN ({list})) = ? \
                   AND EXISTS (SELECT 1 FROM expressions WHERE work_id = ? AND id NOT IN ({list}))"
            ),
            insert_binds,
        ),
        // The texts the original keeps in pieces go to the new work too,
        // under the version its copied row names.
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO work_text_parts \
                 (work_id, version, field, seq, parts, body) \
                 SELECT ?, version, field, seq, parts, body FROM work_text_parts \
                 WHERE work_id = ? \
                   AND version IN (SELECT text_version FROM works WHERE id = ?) \
                   AND {created}"
            ),
            vec![
                batch::text(p.new_id),
                batch::text(p.work_id),
                batch::text(p.work_id),
                batch::text(p.new_id),
            ],
        ),
        copy(
            "INSERT OR IGNORE INTO credits \
             (target_kind, target_id, contributor_id, role, position, created_at) \
             SELECT 'work', ?, contributor_id, role, position, ? FROM credits \
             WHERE target_kind = 'work' AND target_id = ?",
        ),
        copy(
            "INSERT OR IGNORE INTO series_entries \
             (series_id, work_id, language, position, sort_position, created_at) \
             SELECT series_id, ?, language, position, sort_position, ? FROM series_entries \
             WHERE work_id = ?",
        ),
        copy(
            "INSERT OR IGNORE INTO user_title_state \
             (user_id, work_id, is_finished, rating_overall, rating_performance, rating_story, \
              tags, finished_changed_at, ratings_changed_at, reading_status, \
              reading_status_changed_at, started_on, finished_on, reading_dates_changed_at, \
              updated_at) \
             SELECT user_id, ?, is_finished, rating_overall, rating_performance, rating_story, \
              tags, finished_changed_at, ratings_changed_at, reading_status, \
              reading_status_changed_at, started_on, finished_on, reading_dates_changed_at, \
              ? FROM user_title_state \
             WHERE work_id = ?",
        ),
        // `post_to_store` starts with no choice made: the original keeps
        // the patron's, two ticked copies would post the same text twice,
        // and a "no" would cross to a library that holds both titles as one
        // work and untick the original there. A row from
        // before `changed_at` was kept is dated by its last write, which
        // the split's own write time must not replace.
        copy(
            "INSERT OR IGNORE INTO user_reviews \
             (user_id, work_id, title, body, post_to_store, updated_at, changed_at) \
             SELECT user_id, ?, title, body, NULL, ?, COALESCE(changed_at, updated_at) \
              FROM user_reviews \
             WHERE work_id = ?",
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO user_work_tags (user_id, work_id, tag_key, tag) \
                 SELECT user_id, ?, tag_key, tag FROM user_work_tags WHERE work_id = ? AND {created}"
            ),
            vec![
                batch::text(p.new_id),
                batch::text(p.work_id),
                batch::text(p.new_id),
            ],
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO work_tags (work_id, source, key, value, created_at) \
                 SELECT ?, source, key, value, created_at FROM work_tags \
                 WHERE work_id = ? AND {created}"
            ),
            vec![
                batch::text(p.new_id),
                batch::text(p.work_id),
                batch::text(p.new_id),
            ],
        ),
        batch::exec(
            &format!(
                "UPDATE expressions SET work_id = ?, updated_at = ? \
                 WHERE work_id = ? AND id IN ({list}) AND {created}"
            ),
            move_binds,
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO resolution_overrides \
                 (subject_kind, subject_id, action, target_id, created_by_user_id, created_at, revision) \
                 SELECT 'work', ?, 'isolate', NULL, ?, ?, ? WHERE {created}"
            ),
            vec![
                batch::text(p.new_id),
                batch::int_opt(p.user_id),
                batch::text(p.now),
                batch::text(p.revision),
                batch::text(p.new_id),
            ],
        ),
    ];
    for (kind, table) in [
        (PersonKind::TitleState, "user_title_state"),
        (PersonKind::Review, "user_reviews"),
    ] {
        out.extend(split_change_markers(kind, table, p.work_id, p.new_id));
    }
    for (edition_id, source) in &p.published {
        out.push(split_event(p, edition_id, source));
    }
    out
}

/// The `edition_updated` outbox insert for `edition_id`, published only
/// when the split created its work.
fn split_event(p: &SplitWrite<'_>, edition_id: &str, source: &str) -> TypedDbStatement {
    edition_updated_when(
        &EditionUpdated {
            edition_id,
            source,
            work_id: p.work_id,
            revision: p.revision,
            now: p.now,
        },
        "EXISTS (SELECT 1 FROM works WHERE id = ?)",
        p.new_id,
    )
}

/// One `edition_updated` event a split or a join publishes.
pub(super) struct EditionUpdated<'a> {
    /// The edition whose work changed.
    pub(super) edition_id: &'a str,
    /// The event's source: a store's PluginKey, or `host`.
    pub(super) source: &'a str,
    /// The work split, or the work joined into another (the event's
    /// correlation id).
    pub(super) work_id: &'a str,
    /// The write's revision, in the event's dedup key.
    pub(super) revision: &'a str,
    /// RFC 3339 write time.
    pub(super) now: &'a str,
}

/// One `edition_updated` event for every work that names the row the merge
/// `merge_id` takes away, so the indexes show the row that stays. It goes
/// after that `entity_merges` row and before the moves of
/// [`crate::sql_plan::entity_merge_statements`] in the batch.
pub(super) fn entity_merge_events(
    table: EntityTable,
    merge_id: &str,
    now: &str,
) -> TypedDbStatement {
    // Read from the credits, so a merge looks only at the books it touches.
    let named = match table {
        EntityTable::Contributor => {
            "SELECT c.target_id AS work_id FROM entity_merges m \
                JOIN credits c ON c.contributor_id = m.loser_id \
                WHERE m.id = ? AND c.target_kind = 'work' \
             UNION SELECT o.work_id AS work_id FROM entity_merges m \
                JOIN credits c ON c.contributor_id = m.loser_id \
                JOIN expressions o ON o.id = c.target_id \
                WHERE m.id = ? AND c.target_kind = 'expression' \
             UNION SELECT o.work_id AS work_id FROM entity_merges m \
                JOIN credits c ON c.contributor_id = m.loser_id \
                JOIN editions d ON d.id = c.target_id \
                JOIN expressions o ON o.id = d.expression_id \
                WHERE m.id = ? AND c.target_kind = 'edition'"
        }
        EntityTable::Series => {
            "SELECT DISTINCT s.work_id AS work_id FROM entity_merges m \
                JOIN series_entries s ON s.series_id = m.loser_id WHERE m.id = ?"
        }
    };
    let mut binds = vec![
        batch::text(merge_id),
        batch::text(now),
        batch::text(merge_id),
        batch::text(now),
        batch::text(&crate::store::current_trace_parent()),
    ];
    binds.extend(named.matches('?').map(|_| batch::text(merge_id)));
    batch::exec(
        &format!(
            "INSERT OR IGNORE INTO domain_events (\
                id, event_type, schema_version, occurred_at, account_id, source, \
                correlation_id, causation_id, dedup_key, payload, ordering_key, \
                dispatch_state, created_at, wake_pending, trace_parent) \
             SELECT CAST(? AS TEXT) || '-' || w.work_id, 'edition_updated', 1, ?, '', 'host', \
                w.work_id, '', 'edition_updated:' || w.edition_id || ':' || CAST(? AS TEXT), \
                '{{\"editionId\":\"' || w.edition_id || '\"}}', w.edition_id, 'pending', ?, 1, ? \
             FROM (SELECT x.work_id AS work_id, MIN(e.id) AS edition_id \
                FROM ({named}) n JOIN expressions x ON x.work_id = n.work_id \
                JOIN editions e ON e.expression_id = x.id GROUP BY x.work_id) w"
        ),
        binds,
    )
}

/// The outbox insert of `event`, published only while the SQL condition
/// `condition`, which binds `bind`, holds.
pub(super) fn edition_updated_when(
    event: &EditionUpdated<'_>,
    condition: &str,
    bind: &str,
) -> TypedDbStatement {
    let dedup_key = format!("edition_updated:{}:{}", event.edition_id, event.revision);
    let payload = serde_json::json!({ "editionId": event.edition_id }).to_string();
    batch::exec(
        &format!(
            "INSERT OR IGNORE INTO domain_events (\
            id, event_type, schema_version, occurred_at, account_id, source, \
            correlation_id, causation_id, dedup_key, payload, ordering_key, \
            dispatch_state, created_at, wake_pending, trace_parent\
         ) SELECT ?, 'edition_updated', 1, ?, '', ?, ?, '', ?, ?, ?, 'pending', ?, 1, ? \
         WHERE NOT EXISTS (\
            SELECT 1 FROM domain_events \
            WHERE queue_name = 'core.events' AND account_id = '' AND source = ? \
              AND event_type = 'edition_updated' AND dedup_key = ?\
         ) AND {condition}"
        ),
        vec![
            batch::text(&Uuid::new_v4().to_string()),
            batch::text(event.now),
            batch::text(event.source),
            batch::text(event.work_id),
            batch::text(&dedup_key),
            batch::text(&payload),
            batch::text(event.edition_id),
            batch::text(event.now),
            batch::text(&crate::store::current_trace_parent()),
            batch::text(event.source),
            batch::text(&dedup_key),
            batch::text(bind),
        ],
    )
}
