//! Splitting a work an automatic merge joined wrongly
//! (`docs/adr/library-data-model.md`: "A wrong automatic merge is undone
//! by an override that splits the work").
//!
//! A split moves some of a work's expressions, with their editions,
//! listings and holdings, to a new work in one atomic batch. The new work
//! copies the old one's title, match key, description, work-level credits
//! and series, its library tags, and each person's own state and tags for
//! it. The batch also
//! records an `isolate` override on the new work, so the work matcher keeps
//! joining new listings with the same title to the original work, and
//! publishes `edition_updated` for one edition on each side so the library
//! page index and the works search index refresh both works.

use std::collections::BTreeSet;

use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::Deserialize;
use uuid::Uuid;

use super::{now_str, LibraryStore};
use crate::entities::{editions, expressions, store_listings, works};
use crate::error::{LibraryError, Result};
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
    async fn edition_to_publish(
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
struct SplitWrite<'a> {
    /// The work split.
    work_id: &'a str,
    /// The new work's id.
    new_id: &'a str,
    /// The expressions moved, sorted and distinct.
    moved: &'a [String],
    /// The Administrator; `None` for the operator.
    user_id: Option<i64>,
    /// This split's revision (a fresh UUID), in the override and the
    /// events' dedup keys.
    revision: &'a str,
    /// RFC 3339 write time.
    now: &'a str,
    /// Editions to publish `edition_updated` for, with each event's source.
    published: Vec<(String, String)>,
}

/// The statements of one split; see [`LibraryStore::split_work`].
fn split_statements(p: &SplitWrite<'_>) -> Vec<TypedDbStatement> {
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
                  cover_url, text_version, created_at, updated_at) \
                 SELECT ?, kind, title, match_key, parent_work_id, description, subjects, \
                  categories, cover_url, text_version, ?, ? FROM works \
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
             (series_id, work_id, position, sort_position, created_at) \
             SELECT series_id, ?, position, sort_position, ? FROM series_entries \
             WHERE work_id = ?",
        ),
        copy(
            "INSERT OR IGNORE INTO user_title_state \
             (user_id, work_id, is_finished, rating_overall, rating_performance, rating_story, \
              tags, finished_changed_at, ratings_changed_at, updated_at) \
             SELECT user_id, ?, is_finished, rating_overall, rating_performance, rating_story, \
              tags, finished_changed_at, ratings_changed_at, ? FROM user_title_state \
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
    for (edition_id, source) in &p.published {
        out.push(split_event(p, edition_id, source));
    }
    out
}

/// The `edition_updated` outbox insert for `edition_id`, published only
/// when the split created its work.
fn split_event(p: &SplitWrite<'_>, edition_id: &str, source: &str) -> TypedDbStatement {
    let dedup_key = format!("edition_updated:{edition_id}:{}", p.revision);
    let payload = serde_json::json!({ "editionId": edition_id }).to_string();
    batch::exec(
        "INSERT OR IGNORE INTO domain_events (\
            id, event_type, schema_version, occurred_at, account_id, source, \
            correlation_id, causation_id, dedup_key, payload, ordering_key, \
            dispatch_state, created_at, wake_pending, trace_parent\
         ) SELECT ?, 'edition_updated', 1, ?, '', ?, ?, '', ?, ?, ?, 'pending', ?, 1, ? \
         WHERE NOT EXISTS (\
            SELECT 1 FROM domain_events \
            WHERE queue_name = 'core.events' AND account_id = '' AND source = ? \
              AND event_type = 'edition_updated' AND dedup_key = ?\
         ) AND EXISTS (SELECT 1 FROM works WHERE id = ?)",
        vec![
            batch::text(&Uuid::new_v4().to_string()),
            batch::text(p.now),
            batch::text(source),
            batch::text(p.work_id),
            batch::text(&dedup_key),
            batch::text(&payload),
            batch::text(edition_id),
            batch::text(p.now),
            batch::text(&crate::store::current_trace_parent()),
            batch::text(source),
            batch::text(&dedup_key),
            batch::text(p.new_id),
        ],
    )
}

#[cfg(test)]
mod tests {
    use bookclerk_resolve as resolve;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

    use super::*;
    use crate::entities::{credits, domain_events, resolution_overrides, series_entries};
    use crate::models::UserRole;
    use crate::test_support::{sqlite, Profile};
    use crate::{FieldEdit, UserStateEdit};

    #[test]
    fn a_split_body_is_validated_like_the_route_reads_it() {
        let ok = parse_work_split_request(br#"{"expression_ids": ["b", "a", "b"]}"#).unwrap();
        assert_eq!(ok.expression_ids(), ["a", "b"], "sorted, distinct");
        let most: Vec<String> = (0..MAX_SPLIT_EXPRESSIONS)
            .map(|i| format!("e{i:03}"))
            .collect();
        let body = serde_json::json!({ "expression_ids": most }).to_string();
        assert_eq!(
            parse_work_split_request(body.as_bytes())
                .unwrap()
                .expression_ids()
                .len(),
            MAX_SPLIT_EXPRESSIONS
        );
        let longest = serde_json::json!({ "expression_ids": ["x".repeat(64)] }).to_string();
        assert!(parse_work_split_request(longest.as_bytes()).is_ok());
        let too_many: Vec<String> = (0..=MAX_SPLIT_EXPRESSIONS)
            .map(|i| format!("e{i:03}"))
            .collect();
        for refused in [
            serde_json::json!({ "expression_ids": too_many }).to_string(),
            serde_json::json!({ "expression_ids": [] }).to_string(),
            serde_json::json!({ "expression_ids": [""] }).to_string(),
            serde_json::json!({ "expression_ids": ["x".repeat(65)] }).to_string(),
            r#"{"expression_ids": ["a"], "extra": 1}"#.into(),
            r#"{"expression_ids": ["a"], "expression_ids": ["b"]}"#.into(),
            r#"[["a"]]"#.into(),
            r#"{"expression_ids": "a"}"#.into(),
            "{}".into(),
            "not json".into(),
        ] {
            assert!(
                matches!(
                    parse_work_split_request(refused.as_bytes()),
                    Err(LibraryError::Invalid(_))
                ),
                "{refused}"
            );
        }
    }

    /// A catalog listing of "Dune" by Frank Herbert in series "Dune": an
    /// unabridged audiobook (`abridged` false) or an abridged one, each
    /// with its own ASIN, so one work with two expressions.
    fn dune(product: &str, abridged: bool) -> resolve::Listing {
        resolve::Listing::from_draft(&resolve::ListingDraft {
            plugin_key: "plugin:audible".into(),
            marketplace: Some("us".into()),
            product_id: product.into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: Some("en".into()),
            abridgement: Some(if abridged {
                resolve::Abridgement::Abridged
            } else {
                resolve::Abridgement::Unabridged
            }),
            title: "Dune".into(),
            identifiers: vec![(resolve::IdentifierScheme::Asin, product.into(), None)],
            credits: vec![("Frank Herbert".into(), resolve::CreditRole::Author, None)],
            series: vec![("Dune".into(), Some("1".into()))],
            ..resolve::ListingDraft::default()
        })
        .unwrap()
    }

    /// The work, unabridged expression and abridged expression of two
    /// recorded Dune listings.
    async fn merged(store: &LibraryStore) -> (String, String, String) {
        let full = store
            .record_catalog_listing(&dune("FULL", false))
            .await
            .unwrap();
        let short = store
            .record_catalog_listing(&dune("SHORT", true))
            .await
            .unwrap();
        let full_edition = editions::Entity::find_by_id(full.listing.edition_id.clone())
            .one(&store.db)
            .await
            .unwrap()
            .unwrap();
        let short_edition = editions::Entity::find_by_id(short.listing.edition_id.clone())
            .one(&store.db)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(full_edition.expression_id, short_edition.expression_id);
        let work = store
            .work_of_edition(&full_edition.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .work_of_edition(&short_edition.id)
                .await
                .unwrap()
                .as_deref(),
            Some(work.as_str()),
            "one work before the split"
        );
        (
            work,
            full_edition.expression_id,
            short_edition.expression_id,
        )
    }

    /// The work `expression_id` belongs to.
    async fn work_of(store: &LibraryStore, expression_id: &str) -> String {
        expressions::Entity::find_by_id(expression_id.to_string())
            .one(&store.db)
            .await
            .unwrap()
            .unwrap()
            .work_id
    }

    #[tokio::test]
    async fn a_split_moves_expressions_to_an_isolated_copy() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            let (work, full, short) = merged(store).await;
            let ana = store
                .create_user(UserRole::Owner, Some("Ana"), None)
                .await
                .unwrap();
            store
                .edit_user_title_state(
                    ana.id,
                    &work,
                    &UserStateEdit {
                        is_finished: Some(true),
                        tags: FieldEdit::Set("classic".into()),
                        ..UserStateEdit::default()
                    },
                )
                .await
                .unwrap();

            let outcome = store
                .split_work(&work, &[short.clone(), short.clone()], Some(ana.id))
                .await
                .unwrap();
            let SplitOutcome::Split { work_id: new } = outcome else {
                panic!("{name}: {outcome:?}");
            };
            assert_eq!(work_of(store, &short).await, new, "{name}");
            assert_eq!(work_of(store, &full).await, work, "{name}");

            let copy = works::Entity::find_by_id(new.clone())
                .one(&store.db)
                .await
                .unwrap()
                .unwrap();
            let original = works::Entity::find_by_id(work.clone())
                .one(&store.db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(copy.title, original.title, "{name}");
            assert_eq!(copy.match_key, original.match_key, "{name}");
            let authors = credits::Entity::find()
                .filter(credits::Column::TargetKind.eq("work"))
                .filter(credits::Column::TargetId.eq(new.as_str()))
                .all(&store.db)
                .await
                .unwrap();
            assert_eq!(authors.len(), 1, "{name}: the author is copied");
            let series = series_entries::Entity::find()
                .filter(series_entries::Column::WorkId.eq(new.as_str()))
                .all(&store.db)
                .await
                .unwrap();
            assert_eq!(series.len(), 1, "{name}: the series entry is copied");
            let state = store.user_title_state(ana.id, &new).await.unwrap().unwrap();
            assert!(state.is_finished, "{name}: own state is copied");
            assert_eq!(state.tags.as_deref(), Some("classic"), "{name}");
            let isolated = resolution_overrides::Entity::find()
                .filter(resolution_overrides::Column::SubjectKind.eq("work"))
                .filter(resolution_overrides::Column::SubjectId.eq(new.as_str()))
                .one(&store.db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(isolated.action, "isolate", "{name}");
            assert_eq!(isolated.created_by_user_id, Some(ana.id), "{name}");
            let updated = crate::test_support::uncapped(
                domain_events::Entity::find()
                    .filter(domain_events::Column::EventType.eq("edition_updated"))
                    .filter(domain_events::Column::DedupKey.ends_with(isolated.revision.as_str()))
                    .all(&store.db),
            )
            .await
            .unwrap();
            assert_eq!(updated.len(), 2, "{name}: one edition on each side");

            // A new listing with the same title joins the original work,
            // not the isolated copy.
            let again = store
                .record_catalog_listing(&dune("THIRD", false))
                .await
                .unwrap();
            assert_eq!(
                store
                    .work_of_edition(&again.listing.edition_id)
                    .await
                    .unwrap()
                    .as_deref(),
                Some(work.as_str()),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_split_refuses_what_it_cannot_do() {
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            let (work, full, short) = merged(store).await;

            assert_eq!(
                store
                    .split_work("nope", std::slice::from_ref(&short), None)
                    .await
                    .unwrap(),
                SplitOutcome::UnknownWork,
                "{name}"
            );
            assert_eq!(
                store.split_work(&work, &[], None).await.unwrap(),
                SplitOutcome::BadCount,
                "{name}"
            );
            let many: Vec<String> = (0..=MAX_SPLIT_EXPRESSIONS)
                .map(|n| format!("x{n}"))
                .collect();
            assert_eq!(
                store.split_work(&work, &many, None).await.unwrap(),
                SplitOutcome::BadCount,
                "{name}"
            );
            assert_eq!(
                store
                    .split_work(&work, &[short.clone(), "elsewhere".into()], None)
                    .await
                    .unwrap(),
                SplitOutcome::NotOfWork(vec!["elsewhere".into()]),
                "{name}"
            );
            assert_eq!(
                store
                    .split_work(&work, &[short.clone(), full.clone()], None)
                    .await
                    .unwrap(),
                SplitOutcome::WouldEmpty,
                "{name}"
            );
            assert_eq!(work_of(store, &short).await, work, "{name}: nothing moved");

            // The batch itself writes nothing once the work no longer has
            // another expression to keep.
            let statements = split_statements(&SplitWrite {
                work_id: &work,
                new_id: "new-work",
                moved: &[full.clone(), short.clone()],
                user_id: None,
                revision: "r1",
                now: &now_str(),
                published: Vec::new(),
            });
            store
                .execute_host_batch(batch::request("split-all", statements))
                .await
                .unwrap();
            assert!(
                works::Entity::find_by_id("new-work".to_string())
                    .one(&store.db)
                    .await
                    .unwrap()
                    .is_none(),
                "{name}"
            );
            assert_eq!(work_of(store, &full).await, work, "{name}");
        }
    }

    /// The most expressions a split may name, each with the longest id the
    /// body admits, move in one host batch under every profile: the D1-era
    /// cap of 12 is gone and the widest statement still fits the minimums.
    #[tokio::test]
    async fn the_most_expressions_a_split_names_move_in_one_batch_under_every_profile() {
        use sea_orm::{ActiveValue::Set, PaginatorTrait};
        for profile in Profile::ALL {
            let kit = sqlite::memory(profile).await;
            let store = kit.store();
            let name = profile.name();
            let (work, full, short) = merged(store).await;
            let extra: Vec<String> = (1..MAX_SPLIT_EXPRESSIONS)
                .map(|i| format!("{i:0>width$}", width = MAX_SPLIT_EXPRESSION_ID_BYTES))
                .collect();
            for part in extra.chunks(64) {
                expressions::Entity::insert_many(part.iter().map(|id| expressions::ActiveModel {
                    id: Set(id.clone()),
                    work_id: Set(work.clone()),
                    kind: Set("narration".into()),
                    language: Set(Some("en".into())),
                    abridgement: Set("unknown".into()),
                    credit_key: Set(String::new()),
                    created_at: Set(now_str()),
                    updated_at: Set(now_str()),
                }))
                .exec(&store.db)
                .await
                .unwrap();
            }
            let mut moved = extra;
            moved.push(short);
            assert_eq!(moved.len(), MAX_SPLIT_EXPRESSIONS, "{name}");
            let batches = kit.batch_sizes().len();
            let outcome = store.split_work(&work, &moved, None).await.unwrap();
            assert!(
                matches!(outcome, SplitOutcome::Split { .. }),
                "{name}: {outcome:?}"
            );
            assert_eq!(kit.batch_sizes().len() - batches, 1, "{name}: one batch");
            let left = expressions::Entity::find()
                .filter(expressions::Column::WorkId.eq(work.as_str()))
                .count(&store.db)
                .await
                .unwrap();
            assert_eq!(left, 1, "{name}: only the unabridged expression stays");
            assert_eq!(work_of(store, &full).await, work, "{name}");
        }
    }
}
