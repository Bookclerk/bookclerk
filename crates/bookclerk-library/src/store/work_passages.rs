//! What the metadata providers' `passages` answered for each work
//! (`work_passages`), and the works due for another lookup.
//!
//! A metadata provider such as the `wikipedia` plugin answers
//! `MetadataProvider.passages` with a work's plot summary. The
//! `passage_lookup` job embeds the summary into the work's narrative vector
//! (`embeddings`, kind [`VECTOR_KIND_NARRATIVE`]) and records here only
//! where it came from: provider, language, page, revision and licence.
//! The text itself is never stored (see `docs/adr/storefront-feeds.md`,
//! *Plot summaries*).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sea_orm::sea_query::Query;
use sea_orm::{ColumnTrait, Condition, EntityTrait, QueryFilter};

use super::keyset::{read_keyset_limit, KeyOrder};
use super::library_model::find_chunked;
use super::vectors::{VectorSpace, VECTOR_KIND_NARRATIVE};
use super::LibraryStore;
use crate::control_plane::{batch, identifiers_of};
use crate::entities::{expressions, work_passages, works};
use crate::error::Result;
use bookclerk_node_proto::LookupIdentifier;
use bookclerk_plugin_abi::TypedDbStatement;

/// How long an answer (found or none) stays current before the work is
/// asked again, so a summary that was written or rewritten since is read.
pub const PASSAGE_REFRESH: Duration = Duration::days(30);

/// The first wait after a failed lookup; each further failure doubles it
/// up to [`PASSAGE_MAX_BACKOFF`].
pub const PASSAGE_BASE_BACKOFF: Duration = Duration::minutes(5);

/// The longest wait between failed lookups of one work.
pub const PASSAGE_MAX_BACKOFF: Duration = Duration::days(1);

/// The most languages kept for one work: the languages its expressions
/// are in.
const MAX_WORK_LANGUAGES: usize = 4;

/// Lookups one batch records: at most three statements each, and at
/// most about 17 KiB of binds each (a found passage's fields are capped at
/// 2,048 bytes by the ABI), so a batch stays far under the smallest
/// `maxStatements` and `maxRequestBytes` a database plugin may advertise.
const RECORD_PASSAGES_PER_BATCH: usize = 10;

/// One work due for a passage lookup, with what it is asked about by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassageWork {
    /// The work (`works.id`).
    pub work_id: String,
    /// The work's title, embedded with its summary.
    pub title: String,
    /// The identifiers its editions and the work itself carry, strong
    /// ones first; empty when it has none to ask by.
    pub identifiers: Vec<LookupIdentifier>,
    /// Lower-cased languages of the work's expressions, at most four.
    pub languages: Vec<String>,
    /// Failed attempts since the last answer.
    pub attempts: u32,
}

/// Where an embedded passage came from; its text is not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassageSource {
    /// PluginKey of the provider that answered.
    pub provider: String,
    /// Language tag of the passage.
    pub language: String,
    /// The source's revision id of the page.
    pub revision: String,
    /// `https://` address of the page, for the credit line.
    pub source_url: String,
    /// SPDX identifier of the passage's licence.
    pub licence: String,
    /// Title of the source page.
    pub title: String,
}

/// What one passage lookup found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkPassageOutcome {
    /// A passage was embedded into the work's narrative vector, stored
    /// beside this record.
    Found(PassageSource),
    /// Every provider answered and none had a passage, or the work has no
    /// identifier to ask by. A narrative vector it had is removed.
    None,
    /// No provider could answer (unavailable, rate limited); asked again
    /// after a backoff.
    Failed,
}

/// `at` as RFC 3339 in whole UTC seconds, the form `retry_at` is stored in
/// so that it compares as text.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The wait before the next lookup of a work that has now failed
/// `attempts` times in a row.
///
/// # Arguments
///
/// * `attempts` - Failed attempts so far, this one included.
///
/// # Returns
///
/// [`PASSAGE_BASE_BACKOFF`] (five minutes) doubled per earlier failure,
/// at most [`PASSAGE_MAX_BACKOFF`] (one day).
#[must_use]
pub fn passage_backoff(attempts: u32) -> Duration {
    let doublings = attempts.saturating_sub(1).min(16);
    let wait = PASSAGE_BASE_BACKOFF * (1_i32 << doublings);
    wait.min(PASSAGE_MAX_BACKOFF)
}

/// The rows that are current at `now` for embeddings in `space`: answered
/// or failed rows not yet due, except a found row whose narrative vector
/// was made in another space (the library's model changed since).
fn current_rows(space: &VectorSpace, now: DateTime<Utc>) -> sea_orm::sea_query::SelectStatement {
    Query::select()
        .column(work_passages::Column::WorkId)
        .from(work_passages::Entity)
        .cond_where(
            Condition::all()
                .add(work_passages::Column::RetryAt.gt(stamp(now)))
                .add(
                    Condition::any()
                        .add(work_passages::Column::State.ne("found"))
                        .add(
                            Condition::all()
                                .add(work_passages::Column::Model.eq(space.model.as_str()))
                                .add(
                                    work_passages::Column::ModelRevision
                                        .eq(space.revision.as_str()),
                                ),
                        ),
                ),
        )
        .to_owned()
}

impl LibraryStore {
    /// Up to `limit` works due for a passage lookup at `now`, for
    /// embeddings in `space`, in work id order.
    ///
    /// A work is due when it was never looked up, when its answer is older
    /// than [`PASSAGE_REFRESH`] or its failure's backoff has passed, and
    /// when its summary was embedded with another model than `space`'s.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_due_for_passages(
        &self,
        space: &VectorSpace,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<PassageWork>> {
        let due = read_keyset_limit(
            self,
            works::Entity::find()
                .filter(works::Column::Id.not_in_subquery(current_rows(space, now))),
            &[works::Column::Id],
            KeyOrder::Ascending,
            limit,
        )
        .await?;
        if due.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = due.iter().map(|work| work.id.clone()).collect();
        let mut identifiers = identifiers_of(self, &ids).await?;
        let mut languages: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for expression in find_chunked::<expressions::Entity, _>(self, &ids, |part| {
            expressions::Entity::find().filter(expressions::Column::WorkId.is_in(part.to_vec()))
        })
        .await?
        {
            if let Some(language) = expression
                .language
                .map(|language| language.trim().to_ascii_lowercase())
                .filter(|language| !language.is_empty())
            {
                languages
                    .entry(expression.work_id)
                    .or_default()
                    .insert(language);
            }
        }
        let attempts: HashMap<String, i64> =
            find_chunked::<work_passages::Entity, _>(self, &ids, |part| {
                work_passages::Entity::find()
                    .filter(work_passages::Column::WorkId.is_in(part.to_vec()))
            })
            .await?
            .into_iter()
            .map(|row| (row.work_id, row.attempts))
            .collect();
        Ok(due
            .into_iter()
            .map(|work| PassageWork {
                identifiers: identifiers.remove(&work.id).unwrap_or_default(),
                languages: languages
                    .remove(&work.id)
                    .unwrap_or_default()
                    .into_iter()
                    .take(MAX_WORK_LANGUAGES)
                    .collect(),
                attempts: attempts
                    .get(&work.id)
                    .and_then(|n| u32::try_from(*n).ok())
                    .unwrap_or(0),
                title: work.title,
                work_id: work.id,
            })
            .collect())
    }

    /// Where the passages embedded for `work_ids` came from, keyed by work
    /// id; works with no found passage are absent.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn work_passage_sources(
        &self,
        work_ids: &[String],
    ) -> Result<HashMap<String, PassageSource>> {
        Ok(
            find_chunked::<work_passages::Entity, _>(self, work_ids, |part| {
                work_passages::Entity::find()
                    .filter(work_passages::Column::WorkId.is_in(part.to_vec()))
                    .filter(work_passages::Column::State.eq("found"))
            })
            .await?
            .into_iter()
            .filter_map(|row| {
                Some((
                    row.work_id,
                    PassageSource {
                        provider: row.provider?,
                        language: row.language?,
                        revision: row.revision?,
                        source_url: row.source_url?,
                        licence: row.licence?,
                        title: row.title.unwrap_or_default(),
                    },
                ))
            })
            .collect(),
        )
    }

    /// Records what the lookups of `outcomes` found, in batches of
    /// [`RECORD_PASSAGES_PER_BATCH`]; each work's record stands on its
    /// own, so batches need not be atomic together.
    ///
    /// A work whose lookup found nothing loses the narrative vector it had
    /// in every space, so the next embedding of its work vector leaves the
    /// old summary out.
    ///
    /// # Arguments
    ///
    /// * `outcomes` - Each looked-up work with its outcome.
    /// * `space` - The space the found passages' narrative vectors were
    ///   made in.
    /// * `now` - When the lookups finished; the next lookup is due from it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_work_passages(
        &self,
        outcomes: &[(PassageWork, WorkPassageOutcome)],
        space: &VectorSpace,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let refresh = stamp(now + PASSAGE_REFRESH);
        for part in outcomes.chunks(RECORD_PASSAGES_PER_BATCH) {
            let mut statements = Vec::with_capacity(part.len() * 2);
            for (work, outcome) in part {
                statements.extend(record_statements(work, outcome, space, &refresh, now));
            }
            let operation_id = format!("work-passages-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }

    /// Deletes the passage records and narrative vectors of works that no
    /// longer exist, and answers how many records it removed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn prune_orphan_work_passages(&self) -> Result<u64> {
        Ok(work_passages::Entity::delete_many()
            .filter(
                work_passages::Column::WorkId.not_in_subquery(
                    Query::select()
                        .column(works::Column::Id)
                        .from(works::Entity)
                        .to_owned(),
                ),
            )
            .exec(&self.db)
            .await
            .map_err(crate::error::LibraryError::Orm)?
            .rows_affected)
    }
}

/// The statements that record one lookup: an update of the work's row,
/// then an insert for a work that had none (canonical SQL-v1 has no
/// `ON CONFLICT … DO UPDATE`), and for a work with nothing found the
/// removal of its narrative vectors.
fn record_statements(
    work: &PassageWork,
    outcome: &WorkPassageOutcome,
    space: &VectorSpace,
    refresh: &str,
    now: DateTime<Utc>,
) -> Vec<TypedDbStatement> {
    let id = batch::text(&work.work_id);
    match outcome {
        WorkPassageOutcome::Found(source) => {
            let values = || {
                vec![
                    batch::text(refresh),
                    batch::text(&source.provider),
                    batch::text(&source.language),
                    batch::text(&source.revision),
                    batch::text(&source.source_url),
                    batch::text(&source.licence),
                    batch::text(&source.title),
                    batch::text(&space.model),
                    batch::text(&space.revision),
                ]
            };
            let mut update = values();
            update.push(id.clone());
            let mut insert = vec![id];
            insert.extend(values());
            vec![
                batch::exec(
                    "UPDATE work_passages SET state = 'found', attempts = 0, retry_at = ?, \
                     provider = ?, language = ?, revision = ?, source_url = ?, licence = ?, \
                     title = ?, model = ?, model_revision = ? WHERE work_id = ?",
                    update,
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO work_passages (work_id, state, attempts, retry_at, \
                     provider, language, revision, source_url, licence, title, model, \
                     model_revision) VALUES (?, 'found', 0, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    insert,
                ),
            ]
        }
        WorkPassageOutcome::None => vec![
            batch::exec(
                "UPDATE work_passages SET state = 'none', attempts = 0, retry_at = ?, \
                 provider = NULL, language = NULL, revision = NULL, source_url = NULL, \
                 licence = NULL, title = NULL, model = NULL, model_revision = NULL \
                 WHERE work_id = ?",
                vec![batch::text(refresh), id.clone()],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO work_passages (work_id, state, attempts, retry_at) \
                 VALUES (?, 'none', 0, ?)",
                vec![id.clone(), batch::text(refresh)],
            ),
            batch::exec(
                "DELETE FROM embeddings WHERE target_kind = ? AND target_id = ?",
                vec![batch::text(VECTOR_KIND_NARRATIVE), id],
            ),
        ],
        WorkPassageOutcome::Failed => {
            let attempts = work.attempts.saturating_add(1);
            let retry = stamp(now + passage_backoff(attempts));
            vec![
                // A found row of this space keeps its record (and its
                // vector) through a failed refresh; the others are marked
                // failed, so a summary embedded with an earlier model is
                // not asked for again before the backoff.
                batch::exec(
                    "UPDATE work_passages SET \
                     state = CASE WHEN state = 'found' AND model = ? AND model_revision = ? \
                     THEN 'found' ELSE 'failed' END, \
                     attempts = ?, retry_at = ? WHERE work_id = ?",
                    vec![
                        batch::text(&space.model),
                        batch::text(&space.revision),
                        batch::int(i64::from(attempts)),
                        batch::text(&retry),
                        id.clone(),
                    ],
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO work_passages (work_id, state, attempts, retry_at) \
                     VALUES (?, 'failed', ?, ?)",
                    vec![id, batch::int(i64::from(attempts)), batch::text(&retry)],
                ),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};

    use super::*;
    use crate::entities::{edition_identifiers, editions, embeddings};
    use crate::store::NewVector;

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-15T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn space(model: &str) -> VectorSpace {
        VectorSpace {
            model: model.into(),
            revision: "r1".into(),
            packs: "en".into(),
        }
    }

    fn source() -> PassageSource {
        PassageSource {
            provider: "wikipedia".into(),
            language: "en".into(),
            revision: "123".into(),
            source_url: "https://en.wikipedia.org/w/index.php?oldid=123".into(),
            licence: "CC-BY-SA-4.0".into(),
            title: "Dune (novel)".into(),
        }
    }

    /// Adds work `id` with one audio edition in `language`, carrying
    /// `isbn` when given.
    async fn add_work(store: &LibraryStore, id: &str, language: &str, isbn: Option<&str>) {
        let now = stamp(at());
        works::ActiveModel {
            id: Set(id.into()),
            kind: Set("book".into()),
            title: Set(format!("Title {id}")),
            match_key: Set(id.into()),
            created_at: Set(now.clone()),
            updated_at: Set(now.clone()),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .unwrap();
        expressions::ActiveModel {
            id: Set(format!("{id}-x")),
            work_id: Set(id.into()),
            kind: Set("narration".into()),
            language: Set(Some(language.into())),
            abridgement: Set("unabridged".into()),
            credit_key: Set(String::new()),
            created_at: Set(now.clone()),
            updated_at: Set(now.clone()),
        }
        .insert(store.db())
        .await
        .unwrap();
        editions::ActiveModel {
            id: Set(format!("{id}-e")),
            expression_id: Set(format!("{id}-x")),
            media_kind: Set("audio".into()),
            title: Set(format!("Title {id}")),
            created_at: Set(now.clone()),
            updated_at: Set(now.clone()),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .unwrap();
        if let Some(isbn) = isbn {
            edition_identifiers::ActiveModel {
                edition_id: Set(format!("{id}-e")),
                scheme: Set("isbn".into()),
                value: Set(isbn.into()),
                marketplace: Set(String::new()),
                strength: Set("weak".into()),
                strong_key: Set(None),
                created_at: Set(now),
            }
            .insert(store.db())
            .await
            .unwrap();
        }
    }

    async fn narratives(store: &LibraryStore) -> u64 {
        use sea_orm::{EntityTrait, PaginatorTrait, QueryFilter};
        embeddings::Entity::find()
            .filter(embeddings::Column::TargetKind.eq(VECTOR_KIND_NARRATIVE))
            .count(store.db())
            .await
            .unwrap()
    }

    #[test]
    fn backoff_doubles_up_to_a_day() {
        assert_eq!(passage_backoff(1), Duration::minutes(5));
        assert_eq!(passage_backoff(2), Duration::minutes(10));
        assert_eq!(passage_backoff(9), Duration::minutes(1280));
        assert_eq!(passage_backoff(10), Duration::days(1));
        assert_eq!(passage_backoff(u32::MAX), Duration::days(1));
    }

    #[tokio::test]
    async fn works_come_due_once_and_again_after_their_answer_ages() {
        for profile in crate::test_support::Profile::ALL {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            add_work(&store, "w1", "en", Some("9780441013593")).await;
            add_work(&store, "w2", "DE", None).await;
            add_work(&store, "w3", "en", None).await;
            let model = space("@embed/m");

            let due = store
                .works_due_for_passages(&model, at(), 10)
                .await
                .unwrap();
            assert_eq!(due.len(), 3, "{profile:?}");
            assert_eq!(due[0].work_id, "w1");
            assert_eq!(due[0].title, "Title w1");
            assert_eq!(due[0].identifiers.len(), 1);
            assert_eq!(due[0].identifiers[0].value, "9780441013593");
            assert_eq!(due[1].languages, ["de"]);
            assert!(due[1].identifiers.is_empty());
            let limited = store.works_due_for_passages(&model, at(), 2).await.unwrap();
            assert_eq!(limited.len(), 2, "{profile:?}");

            let by = |id: &str| due.iter().find(|w| w.work_id == id).unwrap().clone();
            store
                .put_vectors(
                    VECTOR_KIND_NARRATIVE,
                    &model,
                    1,
                    &[
                        NewVector {
                            target_id: "w1",
                            vector: &1.0f32.to_le_bytes(),
                            text_hash: "wikipedia en:123",
                        },
                        NewVector {
                            target_id: "w2",
                            vector: &1.0f32.to_le_bytes(),
                            text_hash: "wikipedia de:9",
                        },
                    ],
                )
                .await
                .unwrap();
            store
                .record_work_passages(
                    &[
                        (by("w1"), WorkPassageOutcome::Found(source())),
                        (by("w2"), WorkPassageOutcome::None),
                        (by("w3"), WorkPassageOutcome::Failed),
                    ],
                    &model,
                    at(),
                )
                .await
                .unwrap();
            // Nothing found drops the work's narrative vector.
            assert_eq!(narratives(&store).await, 1, "{profile:?}");
            assert!(store
                .works_due_for_passages(&model, at(), 10)
                .await
                .unwrap()
                .is_empty());
            let sources = store
                .work_passage_sources(&["w1".into(), "w2".into()])
                .await
                .unwrap();
            assert_eq!(sources.len(), 1);
            assert_eq!(sources["w1"], source());

            // The failure is due after its backoff, with its attempt.
            let later = at() + Duration::minutes(5);
            let due = store
                .works_due_for_passages(&model, later, 10)
                .await
                .unwrap();
            assert_eq!(due.len(), 1, "{profile:?}");
            assert_eq!(due[0].work_id, "w3");
            assert_eq!(due[0].attempts, 1);
            store
                .record_work_passages(
                    &[(due[0].clone(), WorkPassageOutcome::Failed)],
                    &model,
                    later,
                )
                .await
                .unwrap();
            assert!(store
                .works_due_for_passages(&model, later + Duration::minutes(9), 10)
                .await
                .unwrap()
                .is_empty());

            // Another model reads the found summary again; the others wait.
            let other = space("@embed/other");
            let due = store
                .works_due_for_passages(&other, at(), 10)
                .await
                .unwrap();
            assert_eq!(due.len(), 1, "{profile:?}");
            assert_eq!(due[0].work_id, "w1");
            // A failed refresh under the other model stops asking until
            // the backoff, and drops the stale found state.
            store
                .record_work_passages(
                    &[(due[0].clone(), WorkPassageOutcome::Failed)],
                    &other,
                    at(),
                )
                .await
                .unwrap();
            assert!(store
                .works_due_for_passages(&other, at(), 10)
                .await
                .unwrap()
                .is_empty());
            assert!(store
                .work_passage_sources(&["w1".into()])
                .await
                .unwrap()
                .is_empty());

            // Every answer is asked again after the refresh.
            let refresh = at() + PASSAGE_REFRESH;
            assert_eq!(
                store
                    .works_due_for_passages(&model, refresh, 10)
                    .await
                    .unwrap()
                    .len(),
                3,
                "{profile:?}"
            );
        }
    }

    #[tokio::test]
    async fn passages_at_every_field_cap_record_under_every_profile() {
        for profile in crate::test_support::Profile::ALL {
            let store = crate::test_support::sqlite::memory(profile)
                .await
                .into_store();
            let mut outcomes = Vec::new();
            for i in 0..(RECORD_PASSAGES_PER_BATCH * 2 + 1) {
                let id = format!("w{i:02}");
                add_work(&store, &id, "en", None).await;
                let long = |c: char| c.to_string().repeat(2048);
                let wide = PassageSource {
                    provider: "wikipedia".into(),
                    language: "en".into(),
                    revision: long('9'),
                    source_url: format!("https://{}", long('a')),
                    licence: "CC-BY-SA-4.0".into(),
                    title: long('é').chars().take(2048 / 2).collect(),
                };
                outcomes.push((
                    PassageWork {
                        work_id: id,
                        title: String::new(),
                        identifiers: Vec::new(),
                        languages: Vec::new(),
                        attempts: 0,
                    },
                    WorkPassageOutcome::Found(wide),
                ));
            }
            let model = space("@embed/m");
            store
                .record_work_passages(&outcomes, &model, at())
                .await
                .unwrap_or_else(|e| panic!("{profile:?}: {e}"));
            assert!(store
                .works_due_for_passages(&model, at(), 100)
                .await
                .unwrap()
                .is_empty());
        }
    }

    #[tokio::test]
    async fn a_refresh_that_fails_keeps_the_found_summary() {
        let store = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0])
            .await
            .into_store();
        add_work(&store, "w1", "en", Some("9780441013593")).await;
        let model = space("@embed/m");
        let due = store
            .works_due_for_passages(&model, at(), 10)
            .await
            .unwrap();
        store
            .record_work_passages(
                &[(due[0].clone(), WorkPassageOutcome::Found(source()))],
                &model,
                at(),
            )
            .await
            .unwrap();
        let refresh = at() + PASSAGE_REFRESH;
        let due = store
            .works_due_for_passages(&model, refresh, 10)
            .await
            .unwrap();
        store
            .record_work_passages(
                &[(due[0].clone(), WorkPassageOutcome::Failed)],
                &model,
                refresh,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .work_passage_sources(&["w1".into()])
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn records_and_narratives_of_removed_works_are_pruned() {
        use sea_orm::EntityTrait;
        let store = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0])
            .await
            .into_store();
        add_work(&store, "w1", "en", None).await;
        let model = space("@embed/m");
        let due = store
            .works_due_for_passages(&model, at(), 10)
            .await
            .unwrap();
        store
            .record_work_passages(
                &[(due[0].clone(), WorkPassageOutcome::Found(source()))],
                &model,
                at(),
            )
            .await
            .unwrap();
        store
            .put_vectors(
                VECTOR_KIND_NARRATIVE,
                &model,
                1,
                &[NewVector {
                    target_id: "w1",
                    vector: &1.0f32.to_le_bytes(),
                    text_hash: "wikipedia en:123",
                }],
            )
            .await
            .unwrap();
        editions::Entity::delete_many()
            .exec(store.db())
            .await
            .unwrap();
        expressions::Entity::delete_many()
            .exec(store.db())
            .await
            .unwrap();
        works::Entity::delete_many().exec(store.db()).await.unwrap();
        assert_eq!(store.prune_orphan_work_passages().await.unwrap(), 1);
        assert_eq!(store.prune_orphan_work_vectors().await.unwrap(), 1);
        assert_eq!(narratives(&store).await, 0);
    }
}
