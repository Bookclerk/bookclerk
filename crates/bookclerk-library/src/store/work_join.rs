//! Joining two works that turn out to be one
//! (`docs/adr/library-data-model.md`, decision 4).
//!
//! A new listing joins the work that already holds one of its work
//! identifiers. Two works that were both stored before anyone knew better
//! are found later, when a metadata provider names an identifier for one
//! that the other already has: a second store's copy of a book, or a
//! translation whose record names the original's work. The join moves the
//! second work's expressions, with their editions, listings and holdings,
//! under the work that holds the identifier, in one atomic batch, and
//! deletes the emptied work. The rows both works have for one author are
//! merged with it; an anthology with more of them than a batch holds has the
//! first ones merged before, under the same conditions, so a pass that stops
//! between leaves nothing lost and the next goes on. `entity_merges` keeps the retired id, so an
//! address handed out before still opens the book.
//!
//! Two stores' copies of one book of a series, titled differently, are
//! found by the maintenance pass (`entity_reconcile.rs`): one author, one
//! series, one place in it, and titles that name one book. A title alone is
//! never a reason. The works stay apart when:
//!
//! - they have no author in common, so one wrong identifier or
//!   number in a store's data cannot join two books by different people;
//! - an Administrator split either of them off (an `isolate` override);
//! - either is a podcast or an episode;
//! - the library vouches for only one of them: otherwise a Member's branch
//!   could put its own listings on a title everyone sees;
//! - one person has said something about both (a shelf, a rating, a
//!   review, an open wish), so nothing anyone wrote is dropped.
//!
//! The way back from a wrong join is the split (`work_split.rs`), whose
//! `isolate` override keeps the two apart afterwards.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_node_proto::PersonKind;
use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use uuid::Uuid;

use super::recording_tracks::EVIDENCE_TEXT;
use super::taste_rows::{mark_time, taste_mark_of_work, taste_row_of_joined};
use super::vectors::{VECTOR_KIND_NARRATIVE, VECTOR_KIND_WORK};
use super::work_split::{edition_updated_when, entity_merge_events, EditionUpdated};
use super::work_texts::WorkTexts;
use super::{now_str, LibraryStore};
use crate::entities::{
    contributors, credits, entity_merges, expressions, series, series_entries, work_identifiers,
    works,
};
use crate::error::{LibraryError, Result};
use crate::sql_plan::{entity_merge_statements, EntityTable};
use crate::store_support::batch;

/// The condition every write of a join carries: its `entity_merges` row was
/// written, so the join was allowed. Binds the join's id.
const JOINED: &str = "EXISTS (SELECT 1 FROM entity_merges WHERE id = ?)";

/// How many people or series one batch of a join merges. Each takes seven
/// statements beside the join's own, and every database runs at least
/// [`bookclerk_plugin_abi::HOST_MIN_STATEMENTS`] in a batch.
pub const PAIRS_PER_BATCH: usize = 6;

/// The most bytes, as a request encodes them, that the texts of two works
/// joined by their place in a series may take. Each text is bound twice in
/// a condition, and a batch of [`PAIRS_PER_BATCH`] people carries the
/// condition once for each, so this keeps every statement and batch of a
/// join under the least a database may take
/// ([`bookclerk_plugin_abi::DbCapabilities::host_minimum`]). It is room for
/// about a hundred titles; a book has a handful.
const MOST_TEXT_BYTES: usize = 12 * 1024;

/// The person-record kinds whose local row is a work.
const WORK_KINDS: [PersonKind; 6] = [
    PersonKind::TitleState,
    PersonKind::Review,
    PersonKind::Exclusion,
    PersonKind::Wish,
    PersonKind::Held,
    PersonKind::Notified,
];

/// The tables whose rows for the joined work go to the survivor, each with
/// the other columns of its key: a row the survivor already has stays, and
/// the joined work's twin is deleted with it.
const KEYED_BY_WORK: [(&str, &[&str]); 11] = [
    ("user_title_state", &["user_id"]),
    ("user_reviews", &["user_id"]),
    ("removed_reviews", &["user_id"]),
    ("user_work_tags", &["user_id", "tag_key"]),
    ("work_tags", &["source", "key"]),
    ("series_entries", &["series_id", "language"]),
    ("playback_queue", &["user_id"]),
    ("discover_taste_exclusions", &["subject_key"]),
    ("person_held_works", &["user_id"]),
    ("person_notified_works", &["user_id"]),
    ("price_alerts", &["user_id", "currency", "edition_id"]),
];

/// The tables that only point at a work, each with the column that does.
const POINT_AT_WORK: [(&str, &str); 6] = [
    ("expressions", "work_id"),
    ("work_identifiers", "work_id"),
    ("title_requests", "work_id"),
    ("listening_progress", "work_id"),
    ("edition_lookups", "work_id"),
    ("window_books", "local_work_id"),
];

/// Two rows of one series or person, one on each work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityPair {
    /// Which table the rows are in.
    pub table: EntityTable,
    /// The joined work's row, merged away.
    pub loser_id: String,
    /// The surviving work's row.
    pub survivor_id: String,
}

/// Why two works are one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinEvidence<'a> {
    /// Both have this identifier, which the surviving work owns.
    Identifier(&'a resolve::IdentifierKey),
    /// Both stand at one place in this series; the caller compared their
    /// titles ([`resolve::BookTitle::same_book`]).
    SeriesPlace {
        /// The series (`series.id`).
        series_id: &'a str,
        /// Every text of the surviving work's recordings that was compared
        /// ([`super::recording_tracks::WorkRecording::evidence`]). A join
        /// writes nothing when one of them has any other by then: it may
        /// name another book. The texts themselves are compared, as the
        /// time a row says it changed can be before the time it did.
        survivor_texts: &'a BTreeSet<String>,
        /// The same of the work joined into it. Each work is held to its
        /// own: two texts of one work are never compared with each other.
        loser_texts: &'a BTreeSet<String>,
    },
}

impl<'a> JoinEvidence<'a> {
    /// What it is, for the log.
    fn label(self) -> &'a str {
        match self {
            Self::Identifier(identifier) => identifier.scheme.as_str(),
            Self::SeriesPlace { .. } => "series-place",
        }
    }

    /// Whether every database takes the statements that check it: one that
    /// is too large joins nothing.
    fn fits(self) -> bool {
        match self {
            Self::Identifier(_) => true,
            Self::SeriesPlace {
                survivor_texts,
                loser_texts,
                ..
            } => {
                let mut left = MOST_TEXT_BYTES;
                survivor_texts.iter().chain(loser_texts).all(|text| {
                    bookclerk_plugin_abi::encoded_db_value_len(&batch::text(text))
                        .ok()
                        .and_then(|size| left.checked_sub(size))
                        .map(|rest| left = rest)
                        .is_some()
                })
            }
        }
    }

    /// The condition that it still holds. Binds [`Self::binds`].
    fn condition(self) -> String {
        match self {
            Self::Identifier(_) => "EXISTS (SELECT 1 FROM work_identifiers \
                 WHERE scheme = ? AND value = ? AND work_id = ?)"
                .to_string(),
            Self::SeriesPlace {
                survivor_texts,
                loser_texts,
                ..
            } => {
                let mut condition = "EXISTS (SELECT 1 FROM series_entries x \
                     JOIN series_entries y ON y.series_id = x.series_id \
                        AND y.sort_position = x.sort_position \
                        AND (y.language = x.language OR x.language = '' OR y.language = '') \
                     WHERE x.series_id = ? AND x.work_id = ? AND y.work_id = ?)"
                    .to_string();
                for texts in [survivor_texts, loser_texts] {
                    let known = vec!["?"; texts.len().max(1)].join(", ");
                    for named in [
                        "editions n ON n.expression_id = x.id",
                        "editions e ON e.expression_id = x.id \
                         JOIN store_listings n ON n.edition_id = e.id",
                    ] {
                        condition.push_str(&format!(
                            " AND NOT EXISTS (SELECT 1 FROM expressions x JOIN {named} \
                             WHERE x.work_id = ? AND {EVIDENCE_TEXT} NOT IN ({known}))"
                        ));
                    }
                }
                condition
            }
        }
    }

    /// The values [`Self::condition`] binds, in order.
    fn binds(self, survivor: &'a str, loser: &'a str) -> Vec<&'a str> {
        match self {
            Self::Identifier(identifier) => vec![
                identifier.scheme.as_str(),
                identifier.value.as_str(),
                survivor,
            ],
            Self::SeriesPlace {
                series_id,
                survivor_texts,
                loser_texts,
            } => {
                let mut binds = vec![series_id, survivor, loser];
                for (work, texts) in [(survivor, survivor_texts), (loser, loser_texts)] {
                    for _table in ["editions", "store_listings"] {
                        binds.push(work);
                        binds.extend(texts.iter().map(String::as_str));
                        // A list needs one; no text is empty.
                        binds.extend(texts.is_empty().then_some(""));
                    }
                }
                binds
            }
        }
    }
}

/// Everything one join writes.
pub struct JoinWrite<'a> {
    /// The work that keeps its id.
    pub survivor: &'a str,
    /// The work joined into it, deleted at the end.
    pub loser: &'a str,
    /// `works.updated_at` of `loser` when its texts were read. A join over a
    /// row changed since writes nothing, so no newer text is lost with it.
    pub loser_updated_at: &'a str,
    /// What says the two are one, which must still hold.
    pub evidence: JoinEvidence<'a>,
    /// The join's `entity_merges` id (a fresh UUID), also the revision in
    /// the events' dedup keys.
    pub join_id: &'a str,
    /// RFC 3339 write time.
    pub now: &'a str,
    /// Authors and series both works have under one folded name.
    pub pairs: &'a [EntityPair],
    /// The edition to publish `edition_updated` for, with the event's
    /// source; `None` when neither work has one.
    pub published: Option<(String, String)>,
}

impl LibraryStore {
    /// The work `work_id` names now: itself, or the work it was joined
    /// into.
    ///
    /// # Returns
    ///
    /// `None` when no work has the id and none was joined under it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn current_work_id(&self, work_id: &str) -> Result<Option<String>> {
        let exists = |id: String| async move {
            works::Entity::find_by_id(id)
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)
                .map(|row| row.map(|work| work.id))
        };
        if let Some(id) = exists(work_id.to_string()).await? {
            return Ok(Some(id));
        }
        match self.merge_survivor("work", work_id).await? {
            Some(survivor) => exists(survivor).await,
            None => Ok(None),
        }
    }

    /// The ids of works joined into any of `work_ids`, for an index that
    /// still holds something under them.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn works_joined_into(&self, work_ids: &[String]) -> Result<Vec<String>> {
        Ok(
            super::library_model::find_chunked_paged::<entity_merges::Entity, _>(
                self,
                work_ids,
                &[entity_merges::Column::Id],
                |part| {
                    entity_merges::Entity::find()
                        .filter(entity_merges::Column::Kind.eq("work"))
                        .filter(entity_merges::Column::SurvivorId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| row.loser_id)
            .collect(),
        )
    }

    /// Joins `loser` into `survivor`, which `evidence` says is the same
    /// work, when nothing keeps them apart (see the module docs), as one
    /// atomic batch.
    ///
    /// The batch checks every condition itself, so a change made since this
    /// call read the works writes nothing rather than half a join. The
    /// survivor takes the texts it lacks before the batch, which deletes the
    /// joined work's: a call that stops in between leaves both works, and the
    /// next one joins them.
    ///
    /// Evidence that outside word led to (`led_by`) joins no work the library
    /// vouches for: the batch writes nothing when `loser` changed since it
    /// was read here.
    ///
    /// # Returns
    ///
    /// Whether the works are one now.
    ///
    /// # Errors
    ///
    /// Returns the database error of a failed read or write.
    #[doc(hidden)]
    pub async fn join_works(
        &self,
        survivor: &str,
        loser: &str,
        evidence: JoinEvidence<'_>,
        led_by: resolve::Reporter,
    ) -> Result<bool> {
        let Some(joined) = works::Entity::find_by_id(loser.to_string())
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
        else {
            return Ok(false);
        };
        let settled = led_by == resolve::Reporter::Outside && joined.vouched != 0;
        if settled || !self.may_join(survivor, loser, evidence).await? {
            tracing::debug!(
                survivor,
                loser,
                evidence = evidence.label(),
                "two works look like one and stay apart"
            );
            return Ok(false);
        }
        // Its long texts are kept in pieces, which go with its row.
        let mut joined = [joined];
        self.complete_work_texts(&mut joined).await?;
        let [joined] = joined;
        // What the survivor has no text for, it takes from the joined work.
        // Checked against the row each attempt writes: another scan may
        // confirm the survivor meanwhile, and outside word fills no work the
        // library vouches for.
        self.update_work_texts(survivor, |work| {
            if work.vouched != joined.vouched {
                return None;
            }
            let texts = WorkTexts {
                description: work.description.clone().or(joined.description.clone()),
                subjects: work.subjects.clone().or(joined.subjects.clone()),
                categories: work.categories.clone().or(joined.categories.clone()),
                cover_url: work.cover_url.clone().or(joined.cover_url.clone()),
            };
            let fills = texts.description != work.description
                || texts.subjects != work.subjects
                || texts.categories != work.categories
                || texts.cover_url != work.cover_url;
            fills.then_some(texts)
        })
        .await?;
        let pairs = self.shared_entities(survivor, loser).await?;
        let mut published = None;
        for work_id in [loser, survivor] {
            if published.is_none() {
                let own = self.expression_ids_of(work_id).await?;
                published = self.edition_to_publish(&own).await?;
            }
        }
        // Series come last, so what goes ahead is people.
        let (ahead, pairs) = pairs.split_at(pairs.len().saturating_sub(PAIRS_PER_BATCH));
        let join_id = Uuid::new_v4().to_string();
        for part in ahead.chunks(PAIRS_PER_BATCH) {
            let statements = pairs_ahead_statements(&JoinWrite {
                survivor,
                loser,
                loser_updated_at: &joined.updated_at,
                evidence,
                join_id: &join_id,
                now: &now_str(),
                pairs: part,
                published: None,
            });
            let operation_id = format!("join-works-people-{}", Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        let statements = join_statements(&JoinWrite {
            survivor,
            loser,
            loser_updated_at: &joined.updated_at,
            evidence,
            join_id: &join_id,
            now: &now_str(),
            pairs,
            published,
        });
        let operation_id = format!("join-works-{join_id}");
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        let done = entity_merges::Entity::find_by_id(join_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::from_db_err)?
            .is_some();
        if !done {
            tracing::debug!(
                survivor,
                loser,
                evidence = evidence.label(),
                "two works changed while they were joined and stay apart for now"
            );
            return Ok(false);
        }
        tracing::info!(
            survivor,
            loser,
            evidence = evidence.label(),
            "joined two works that are one"
        );
        Ok(true)
    }

    /// Whether every condition of the module docs holds for the two works
    /// now. The join's batch checks them again. Evidence too large to check
    /// ([`JoinEvidence::fits`]) allows nothing.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn may_join(
        &self,
        survivor: &str,
        loser: &str,
        evidence: JoinEvidence<'_>,
    ) -> Result<bool> {
        if !evidence.fits() {
            return Ok(false);
        }
        let binds = join_condition_binds(survivor, loser, evidence);
        let rows = bookclerk_db_exec::query_canonical(
            &self.db,
            &format!(
                "SELECT 1 AS allowed WHERE {} {JOIN_CONDITION}",
                evidence.condition()
            ),
            binds.into_iter().map(sea_orm::Value::from),
        )
        .await
        .map_err(LibraryError::Orm)?;
        Ok(!rows.is_empty())
    }

    /// The expressions of `work_id`.
    async fn expression_ids_of(&self, work_id: &str) -> Result<Vec<String>> {
        Ok(
            super::library_model::find_chunked_paged::<expressions::Entity, _>(
                self,
                &[work_id.to_string()],
                &[expressions::Column::Id],
                |part| {
                    expressions::Entity::find()
                        .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|x| x.id)
            .collect(),
        )
    }

    /// The authors and series both works have under one folded name but in
    /// two rows: one entity each once the works are one
    /// (`docs/adr/entity-identity.md`, decision 1).
    async fn shared_entities(&self, survivor: &str, loser: &str) -> Result<Vec<EntityPair>> {
        let mut pairs = Vec::new();
        for table in [EntityTable::Contributor, EntityTable::Series] {
            let kept = self.named_entities(table, survivor).await?;
            let kept_ids: BTreeSet<&String> = kept.values().collect();
            for (name_key, loser_id) in self.named_entities(table, loser).await? {
                let Some(survivor_id) = kept.get(&name_key) else {
                    continue;
                };
                if !kept_ids.contains(&loser_id) {
                    pairs.push(EntityPair {
                        table,
                        loser_id,
                        survivor_id: survivor_id.clone(),
                    });
                }
            }
        }
        Ok(pairs)
    }

    /// A work's authors or series by folded name. Of two with one name the
    /// smaller id is kept, so the pairing does not depend on row order.
    async fn named_entities(
        &self,
        table: EntityTable,
        work_id: &str,
    ) -> Result<BTreeMap<String, String>> {
        let named: Vec<(String, String)> = match table {
            EntityTable::Contributor => {
                let ids: BTreeSet<String> = credits::Entity::find()
                    .filter(credits::Column::TargetKind.eq("work"))
                    .filter(credits::Column::TargetId.eq(work_id))
                    .filter(credits::Column::Role.eq("author"))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(|c| c.contributor_id)
                    .collect();
                let ids: Vec<String> = ids.into_iter().collect();
                super::library_model::find_chunked::<contributors::Entity, _>(self, &ids, |part| {
                    contributors::Entity::find()
                        .filter(contributors::Column::Id.is_in(part.iter().cloned()))
                })
                .await?
                .into_iter()
                .map(|c| (c.name_key, c.id))
                .collect()
            }
            EntityTable::Series => {
                let ids: BTreeSet<String> = series_entries::Entity::find()
                    .filter(series_entries::Column::WorkId.eq(work_id))
                    .all(&self.db)
                    .await
                    .map_err(LibraryError::from_db_err)?
                    .into_iter()
                    .map(|e| e.series_id)
                    .collect();
                let ids: Vec<String> = ids.into_iter().collect();
                super::library_model::find_chunked::<series::Entity, _>(self, &ids, |part| {
                    series::Entity::find().filter(series::Column::Id.is_in(part.iter().cloned()))
                })
                .await?
                .into_iter()
                .map(|s| (s.name_key, s.id))
                .collect()
            }
        };
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        for (name_key, id) in named {
            if name_key.is_empty() {
                continue;
            }
            match out.get(&name_key) {
                Some(kept) if *kept <= id => {}
                _ => {
                    out.insert(name_key, id);
                }
            }
        }
        Ok(out)
    }

    /// The row of the work-level identifier `key`, naming the work that
    /// holds it.
    pub(super) async fn owner_of_work_identifier(
        &self,
        key: &resolve::IdentifierKey,
    ) -> Result<Option<work_identifiers::Model>> {
        work_identifiers::Entity::find()
            .filter(work_identifiers::Column::Scheme.eq(key.scheme.as_str()))
            .filter(work_identifiers::Column::Value.eq(key.value.as_str()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }
}

/// What two works that are one must also meet to be joined (see the module
/// docs), after [`JoinEvidence::condition`]; [`join_condition_binds`] binds
/// both.
const JOIN_CONDITION: &str = "AND (SELECT COUNT(*) FROM works \
    WHERE id IN (?, ?) AND kind = 'book' AND parent_work_id IS NULL) = 2 \
 AND NOT EXISTS (SELECT 1 FROM works a JOIN works b ON b.vouched <> a.vouched \
    WHERE a.id = ? AND b.id = ?) \
 AND NOT EXISTS (SELECT 1 FROM resolution_overrides \
    WHERE subject_kind = 'work' AND action = 'isolate' AND subject_id IN (?, ?)) \
 AND EXISTS (SELECT 1 FROM credits a \
    JOIN credits b ON b.target_kind = a.target_kind AND b.role = a.role \
    JOIN contributors ca ON ca.id = a.contributor_id \
    JOIN contributors cb ON cb.id = b.contributor_id \
    WHERE a.target_kind = 'work' AND a.role = 'author' \
      AND a.target_id = ? AND b.target_id = ? \
      AND (ca.id = cb.id OR (ca.name_key = cb.name_key AND ca.name_key <> ''))) \
 AND NOT EXISTS (SELECT 1 FROM user_title_state a \
    JOIN user_title_state b ON b.user_id = a.user_id \
    WHERE a.work_id = ? AND b.work_id = ?) \
 AND NOT EXISTS (SELECT 1 FROM user_reviews a \
    JOIN user_reviews b ON b.user_id = a.user_id \
    WHERE a.work_id = ? AND b.work_id = ?) \
 AND NOT EXISTS (SELECT 1 FROM title_requests a \
    JOIN title_requests b ON COALESCE(b.identity_id, 0) = COALESCE(a.identity_id, 0) \
    WHERE a.status = 'open' AND b.status = 'open' AND a.work_id = ? AND b.work_id = ?)";

/// The values the evidence's condition and [`JOIN_CONDITION`] bind, in
/// order.
fn join_condition_binds<'a>(
    survivor: &'a str,
    loser: &'a str,
    evidence: JoinEvidence<'a>,
) -> Vec<&'a str> {
    let mut binds = evidence.binds(survivor, loser);
    // One pair for each condition that names the two works.
    for _ in 0..7 {
        binds.extend([survivor, loser]);
    }
    binds
}

/// Everything that must hold for `p` to write, with what it binds: its
/// evidence, [`JOIN_CONDITION`], and that the joined work's row is the one
/// whose texts were kept.
fn whole_condition<'a>(p: &JoinWrite<'a>) -> (String, Vec<&'a str>) {
    let mut binds = join_condition_binds(p.survivor, p.loser, p.evidence);
    binds.extend([p.loser, p.loser_updated_at]);
    let condition = format!(
        "{} {JOIN_CONDITION} \
         AND EXISTS (SELECT 1 FROM works WHERE id = ? AND updated_at = ?)",
        p.evidence.condition()
    );
    (condition, binds)
}

/// The row that records the join, written only while [`whole_condition`]
/// holds.
fn join_row(p: &JoinWrite<'_>) -> TypedDbStatement {
    let (condition, holds) = whole_condition(p);
    let mut binds = vec![p.join_id, p.loser, p.survivor, p.now];
    binds.extend(holds);
    batch::exec(
        &format!(
            "INSERT INTO entity_merges (id, kind, loser_id, survivor_id, merged_at) \
             SELECT ?, 'work', ?, ?, ? WHERE {condition}"
        ),
        binds.into_iter().map(batch::text).collect(),
    )
}

/// Takes both works' row locks, in one order, so on an engine whose batch
/// runs at READ COMMITTED (native Postgres) a concurrent split or join of
/// either waits here and is seen by the conditions after it.
fn work_locks(survivor: &str, loser: &str) -> Vec<TypedDbStatement> {
    let mut locked = [survivor, loser];
    locked.sort_unstable();
    locked
        .into_iter()
        .map(|id| {
            batch::exec(
                "UPDATE works SET updated_at = updated_at WHERE id = ?",
                vec![batch::text(id)],
            )
        })
        .collect()
}

/// Merges the rows of one pair while `condition`, which binds `binds`,
/// holds and both rows exist.
fn pair_merge(
    pair: &EntityPair,
    now: &str,
    condition: &str,
    binds: &[&str],
) -> Vec<TypedDbStatement> {
    let merge_id = Uuid::new_v4().to_string();
    let table = pair.table.table();
    let (loser, survivor) = (pair.loser_id.as_str(), pair.survivor_id.as_str());
    let mut values = vec![merge_id.as_str(), pair.table.kind(), loser, survivor, now];
    values.extend(binds);
    values.extend([loser, survivor]);
    let mut out = vec![batch::exec(
        &format!(
            "INSERT INTO entity_merges (id, kind, loser_id, survivor_id, merged_at) \
             SELECT ?, ?, ?, ?, ? WHERE {condition} \
             AND (SELECT COUNT(*) FROM {table} WHERE id IN (?, ?)) = 2"
        ),
        values.into_iter().map(batch::text).collect(),
    )];
    out.push(entity_merge_events(pair.table, &merge_id, now));
    out.extend(entity_merge_statements(pair.table, &merge_id));
    out
}

/// Merges the pairs of `p` ahead of its join, for a join with more pairs
/// than its batch holds. They merge under the join's own conditions, so a
/// joined work that changed since it was read, such as by the library
/// confirming it, merges no one either.
pub fn pairs_ahead_statements(p: &JoinWrite<'_>) -> Vec<TypedDbStatement> {
    let (condition, binds) = whole_condition(p);
    let mut out = work_locks(p.survivor, p.loser);
    for pair in p.pairs {
        out.extend(pair_merge(pair, p.now, &condition, &binds));
    }
    out
}

/// The statements of one join; see [`LibraryStore::add_work_identifier`].
pub fn join_statements(p: &JoinWrite<'_>) -> Vec<TypedDbStatement> {
    let mut out = work_locks(p.survivor, p.loser);
    out.push(join_row(p));
    for pair in p.pairs {
        out.extend(pair_merge(pair, p.now, JOINED, &[p.join_id]));
    }
    let moved = |sql: String| {
        batch::exec(
            &sql,
            vec![
                batch::text(p.survivor),
                batch::text(p.loser),
                batch::text(p.join_id),
            ],
        )
    };
    for (table, column) in POINT_AT_WORK {
        out.push(moved(format!(
            "UPDATE {table} SET {column} = ? WHERE {column} = ? AND {JOINED}"
        )));
    }
    // A review removed from one work must not hide the review the same
    // person wrote on the other.
    for (removed, reviewed) in [(p.loser, p.survivor), (p.survivor, p.loser)] {
        out.push(batch::exec(
            &format!(
                "DELETE FROM removed_reviews WHERE work_id = ? \
                 AND user_id IN (SELECT user_id FROM user_reviews WHERE work_id = ?) AND {JOINED}"
            ),
            vec![
                batch::text(removed),
                batch::text(reviewed),
                batch::text(p.join_id),
            ],
        ));
    }
    // Of two removals the later counts: an older one would let a review
    // changed between them come back.
    out.push(batch::exec(
        &format!(
            "DELETE FROM removed_reviews WHERE work_id = ? AND {JOINED} \
             AND EXISTS (SELECT 1 FROM removed_reviews o WHERE o.work_id = ? \
                AND o.user_id = removed_reviews.user_id \
                AND o.removed_at > removed_reviews.removed_at)"
        ),
        vec![
            batch::text(p.survivor),
            batch::text(p.join_id),
            batch::text(p.loser),
        ],
    ));
    for (table, key) in KEYED_BY_WORK {
        out.push(keyed_move(p, table, key));
        out.push(delete_of_loser(p, table, "work_id = ?"));
    }
    out.extend(person_record_moves(p));
    // The catalog's id for the work goes along unless the survivor has one.
    out.push(batch::exec(
        &format!(
            "UPDATE entity_catalog_ids SET target_id = ? \
             WHERE target_kind = 'work' AND target_id = ? AND {JOINED} \
             AND NOT EXISTS (SELECT 1 FROM entity_catalog_ids o \
                WHERE o.target_kind = 'work' AND o.target_id = ?)"
        ),
        vec![
            batch::text(p.survivor),
            batch::text(p.loser),
            batch::text(p.join_id),
            batch::text(p.survivor),
        ],
    ));
    // Two stores' copies of one book in one language: an author only one of
    // them names is an author of the book. An identifier can join a
    // translation, whose store may name the translator as an author, so
    // there the survivor's own credits stand.
    if matches!(p.evidence, JoinEvidence::SeriesPlace { .. }) {
        out.push(batch::exec(
            &format!(
                "INSERT INTO credits \
                 (target_kind, target_id, contributor_id, role, position, created_at) \
                 SELECT 'work', ?, l.contributor_id, l.role, \
                    l.position + (SELECT COALESCE(MAX(m.position), -1) + 1 FROM credits m \
                       WHERE m.target_kind = 'work' AND m.target_id = ?), l.created_at \
                 FROM credits l WHERE l.target_kind = 'work' AND l.target_id = ? AND {JOINED} \
                 AND NOT EXISTS (SELECT 1 FROM credits o WHERE o.target_kind = 'work' \
                    AND o.target_id = ? AND o.contributor_id = l.contributor_id \
                    AND o.role = l.role)"
            ),
            vec![
                batch::text(p.survivor),
                batch::text(p.survivor),
                batch::text(p.loser),
                batch::text(p.join_id),
                batch::text(p.survivor),
            ],
        ));
    }
    for table in ["credits", "entity_catalog_ids"] {
        out.push(delete_of_loser(
            p,
            table,
            "target_kind = 'work' AND target_id = ?",
        ));
    }
    // The jobs that made the joined work's plot summary and vectors make
    // the survivor's own.
    out.push(delete_of_loser(p, "work_passages", "work_id = ?"));
    for kind in [VECTOR_KIND_WORK, VECTOR_KIND_NARRATIVE] {
        out.push(delete_of_loser(
            p,
            "embeddings",
            &format!("target_kind = '{kind}' AND target_id = ?"),
        ));
    }
    // Ids retired into the joined work name the survivor now.
    out.push(batch::exec(
        &format!(
            "UPDATE entity_merges SET survivor_id = ? \
             WHERE kind = 'work' AND survivor_id = ? AND {JOINED}"
        ),
        vec![
            batch::text(p.survivor),
            batch::text(p.loser),
            batch::text(p.join_id),
        ],
    ));
    // Its index and taste rows, and its text pieces, go with it.
    out.push(delete_of_loser(p, "works", "id = ?"));
    if let Some((edition_id, source)) = &p.published {
        out.push(edition_updated_when(
            &EditionUpdated {
                edition_id,
                source,
                work_id: p.loser,
                revision: p.join_id,
                now: p.now,
            },
            JOINED,
            p.join_id,
        ));
    }
    out.extend(taste_mark_of_work(p.survivor, &mark_time()));
    out.extend(taste_row_of_joined(p.survivor, JOINED, p.join_id));
    out
}

/// Gives the survivor the joined work's rows of `table`, but for those
/// whose other key columns (`key`) the survivor already has a row for.
fn keyed_move(p: &JoinWrite<'_>, table: &str, key: &[&str]) -> TypedDbStatement {
    let same: String = key
        .iter()
        .map(|column| format!(" AND o.{column} = {table}.{column}"))
        .collect();
    batch::exec(
        &format!(
            "UPDATE {table} SET work_id = ? WHERE work_id = ? AND {JOINED} \
             AND NOT EXISTS (SELECT 1 FROM {table} o WHERE o.work_id = ?{same})"
        ),
        vec![
            batch::text(p.survivor),
            batch::text(p.loser),
            batch::text(p.join_id),
            batch::text(p.survivor),
        ],
    )
}

/// Deletes the rows of `table` that `condition`, which binds the joined
/// work's id, selects.
fn delete_of_loser(p: &JoinWrite<'_>, table: &str, condition: &str) -> TypedDbStatement {
    batch::exec(
        &format!("DELETE FROM {table} WHERE {condition} AND {JOINED}"),
        vec![batch::text(p.loser), batch::text(p.join_id)],
    )
}

/// Points what linked people said about the joined work at the survivor:
/// the records held for it and the changes still waiting to become records
/// (`docs/adr/person-state.md`).
///
/// Nobody's state changed, so nothing new is recorded: a record keeps the
/// name it was made under, and that name's identifiers are the survivor's
/// now. A change waiting on both works is one change of the survivor.
fn person_record_moves(p: &JoinWrite<'_>) -> Vec<TypedDbStatement> {
    let kinds = vec!["?"; WORK_KINDS.len()].join(", ");
    let kind_binds = || WORK_KINDS.iter().map(|kind| batch::text(kind.as_str()));
    let pointed = |table: &str, column: &str, extra: &str, extra_binds: Vec<DbValue>| {
        let mut binds = vec![batch::text(p.survivor), batch::text(p.loser)];
        binds.extend(kind_binds());
        binds.push(batch::text(p.join_id));
        binds.extend(extra_binds);
        batch::exec(
            &format!(
                "UPDATE {table} SET {column} = ? \
                 WHERE {column} = ? AND kind IN ({kinds}) AND {JOINED}{extra}"
            ),
            binds,
        )
    };
    let mut left = vec![batch::text(p.loser)];
    left.extend(kind_binds());
    left.push(batch::text(p.join_id));
    vec![
        pointed("person_records", "target", "", Vec::new()),
        pointed("person_records", "applied_target", "", Vec::new()),
        pointed(
            "person_changes",
            "local_ref",
            " AND NOT EXISTS (SELECT 1 FROM person_changes o \
              WHERE o.user_id = person_changes.user_id AND o.kind = person_changes.kind \
              AND o.local_ref = ?)",
            vec![batch::text(p.survivor)],
        ),
        pointed("person_changes", "split_with", "", Vec::new()),
        batch::exec(
            &format!(
                "DELETE FROM person_changes WHERE local_ref = ? AND kind IN ({kinds}) AND {JOINED}"
            ),
            left,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place both works stand at, with the texts compared.
    fn comparing<'a>(
        survivor_texts: &'a BTreeSet<String>,
        loser_texts: &'a BTreeSet<String>,
    ) -> JoinEvidence<'a> {
        JoinEvidence::SeriesPlace {
            series_id: "x",
            survivor_texts,
            loser_texts,
        }
    }

    /// The largest join fits the statements and batches every database takes,
    /// with a few long texts to compare or with many short ones.
    #[test]
    fn a_full_join_fits_one_batch() {
        let id = |n: usize| format!("{n:036}");
        let pairs: Vec<EntityPair> = (0..PAIRS_PER_BATCH)
            .map(|n| EntityPair {
                table: EntityTable::Contributor,
                loser_id: id(n),
                survivor_id: id(n + PAIRS_PER_BATCH),
            })
            .collect();
        let none = BTreeSet::new();
        let least = bookclerk_plugin_abi::DbCapabilities::host_minimum();
        for width in [0, 100, 2_000] {
            // As many texts as are compared, and one more.
            let mut texts = BTreeSet::new();
            while comparing(&texts, &none).fits() {
                texts.insert(format!("{:04}{}", texts.len(), "\u{e9}".repeat(width)));
            }
            assert!(texts.len() > 3, "{width}");
            texts.pop_last();
            let evidence = comparing(&texts, &none);
            assert!(evidence.fits(), "{width}");
            let (survivor, loser, join_id) = (id(100), id(101), id(102));
            let write = JoinWrite {
                survivor: &survivor,
                loser: &loser,
                loser_updated_at: "2026-12-26T00:00:00Z",
                evidence,
                join_id: &join_id,
                now: "2026-12-26T00:00:00Z",
                pairs: &pairs,
                published: Some((id(103), "test".into())),
            };
            for statements in [join_statements(&write), pairs_ahead_statements(&write)] {
                let request = batch::request("join-works", statements);
                crate::sql_plan::validate_execute_request(&request, &least)
                    .unwrap_or_else(|err| panic!("{width}: {err}"));
            }
        }
    }
}
