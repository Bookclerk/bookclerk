//! Finds people, series and books the library holds in several rows and
//! makes one of each (`docs/adr/entity-identity.md`, decision 6).
//!
//! A listing is resolved when it arrives, by what the library knew then. A
//! person credited on two books of one store without a store id starts as
//! two rows, and a book two stores title differently starts as two works.
//! What later listings add can show that they are one, so a maintenance
//! pass looks again, over the whole library: libraries built before a rule
//! existed are put right by it too.
//!
//! A name alone still joins nothing. Two people of one name are one when
//!
//! - they are credited on one work;
//! - one store sells books of one series that credit them (a series is
//!   known by its name, unless a store's ids show several of that name); or
//! - an author wrote with, or was read by, both of them.
//!
//! Two series of one name are one when one person wrote in both. Two books
//! are one when they share an author, a series and the place in it, and
//! their titles name one book ([`bookclerk_resolve::BookTitle`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bookclerk_resolve::labels::is_full_cast_credit;
use bookclerk_resolve::{BookTitle, CreditRole, Level, Place};
use sea_orm::sea_query::{Expr, ExprTrait as _};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use uuid::Uuid;

use super::library_model::{find_chunked_columns, find_chunked_paged};
use super::library_stats::Keyed;
use super::recording_tracks::WorkRecording;
use super::work_join::JoinEvidence;
use super::work_split::entity_merge_events;
use super::{now_str, LibraryStore};
use crate::entities::{
    contributor_identifiers, contributors, credits, editions, entity_merges, expressions, series,
    series_entries, series_identifiers, store_listings, work_identifiers, works,
};
use crate::error::{LibraryError, Result};
use crate::sql_plan::{entity_merge_statements, EntityTable};
use crate::store_support::batch;

/// How many rows a pass joined into others.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntitiesJoined {
    /// Authors, narrators and others credited.
    pub people: usize,
    /// Series.
    pub series: usize,
    /// Works.
    pub works: usize,
}

impl EntitiesJoined {
    /// All of them.
    #[must_use]
    pub fn total(self) -> usize {
        self.people + self.series + self.works
    }
}

/// A folded name, or a series, that several rows share.
#[derive(Debug, sea_orm::FromQueryResult)]
struct SharedKey {
    /// The name key or the series id.
    key: String,
}

impl Keyed for SharedKey {
    fn key(&self) -> &str {
        &self.key
    }
}

/// An id and what it belongs to.
#[derive(Debug, sea_orm::FromQueryResult)]
struct Owned {
    /// The row.
    id: String,
    /// The row it hangs on.
    owner: String,
}

/// The store ids of one row: scheme and marketplace, then the values.
type StoreIds = BTreeMap<(String, String), BTreeSet<String>>;

/// One row that may be the same person or series as others of its name.
#[derive(Debug, Clone, Default)]
struct Candidate {
    /// The row's id.
    id: String,
    /// When it was made, as stored.
    created_at: String,
    /// Its store ids.
    store_ids: StoreIds,
    /// Facts that make it one with every row of its name sharing one.
    proof: BTreeSet<String>,
    /// People it worked with, as contributor ids: proof as well, unless a
    /// store tells the two rows apart.
    partners: BTreeSet<String>,
}

/// Whether a store lists two rows as two: both have ids of one store and
/// marketplace, and none in common.
fn told_apart(a: &StoreIds, b: &StoreIds) -> bool {
    a.iter()
        .any(|(store, ids)| b.get(store).is_some_and(|others| ids.is_disjoint(others)))
}

/// Rows of one name found to be one.
#[derive(Debug)]
struct Cluster {
    /// The rows, in no order.
    rows: Vec<Candidate>,
}

impl Cluster {
    /// Whether the rows of the two are one person or series. `now` gives
    /// the row that stands for a contributor.
    fn is(&self, other: &Self, now: &HashMap<String, String>) -> bool {
        let pairs = || {
            self.rows
                .iter()
                .flat_map(|a| other.rows.iter().map(move |b| (a, b)))
        };
        if pairs().any(|(a, b)| !a.proof.is_disjoint(&b.proof)) {
            return true;
        }
        if pairs().any(|(a, b)| told_apart(&a.store_ids, &b.store_ids)) {
            return false;
        }
        let partners = |cluster: &Self| -> BTreeSet<String> {
            cluster
                .rows
                .iter()
                .flat_map(|row| &row.partners)
                .map(|id| now.get(id).unwrap_or(id).clone())
                .collect()
        };
        !partners(self).is_disjoint(&partners(other))
    }

    /// The row that stays: one a store names before one no store does, then
    /// the oldest, then the smallest id.
    fn survivor(&self) -> Option<&Candidate> {
        self.rows
            .iter()
            .min_by_key(|row| (row.store_ids.is_empty(), &row.created_at, &row.id))
    }
}

/// Joins the clusters of one name until no two are one. Returns whether any
/// were joined.
fn join_clusters(clusters: &mut Vec<Cluster>, now: &HashMap<String, String>) -> bool {
    let mut joined = false;
    let mut at = 0;
    while at < clusters.len() {
        let other = (at + 1..clusters.len()).find(|other| {
            matches!((clusters.get(at), clusters.get(*other)), (Some(a), Some(b)) if a.is(b, now))
        });
        let Some(other) = other else {
            at += 1;
            continue;
        };
        let rows = clusters.swap_remove(other).rows;
        if let Some(cluster) = clusters.get_mut(at) {
            cluster.rows.extend(rows);
        }
        joined = true;
        // The larger cluster may be one with a cluster passed before.
        at = 0;
    }
    joined
}

/// The merges that make one row of each set of `names`' rows that are one.
///
/// Rows joined by one name can be the proof for another (two rows of a
/// narrator who read for one author held in two rows), so the names are
/// gone over until nothing more is found.
///
/// # Returns
///
/// Pairs of the row merged away and the row it merges into.
fn plan_merges(names: Vec<Vec<Candidate>>) -> Vec<(String, String)> {
    let mut names: Vec<Vec<Cluster>> = names
        .into_iter()
        .map(|rows| {
            rows.into_iter()
                .map(|row| Cluster { rows: vec![row] })
                .collect()
        })
        .collect();
    let mut now: HashMap<String, String> = HashMap::new();
    loop {
        let mut joined = false;
        for clusters in &mut names {
            if !join_clusters(clusters, &now) {
                continue;
            }
            joined = true;
            for cluster in clusters.iter().filter(|cluster| cluster.rows.len() > 1) {
                let Some(survivor) = cluster.survivor() else {
                    continue;
                };
                for row in &cluster.rows {
                    now.insert(row.id.clone(), survivor.id.clone());
                }
            }
        }
        if !joined {
            break;
        }
    }
    let mut merges: Vec<(String, String)> =
        now.into_iter().filter(|(row, kept)| row != kept).collect();
    merges.sort();
    merges
}

/// One work that may be the same book as another at its place in a series.
struct PlacedWork<'a> {
    /// The work.
    id: &'a str,
    /// Its recordings.
    recordings: &'a [WorkRecording],
    /// The languages the series numbers it at this place in; empty text
    /// for an entry that names none.
    languages: &'a BTreeSet<String>,
    /// The order works are kept in: held before not, named by a metadata
    /// provider before not, then the oldest.
    keep: (bool, bool, String, String),
}

impl PlacedWork<'_> {
    /// Whether it stands at the place in `language`.
    fn stands_in(&self, language: &str) -> bool {
        self.languages.contains("") || self.languages.contains(language)
    }

    /// Whether it and `other` stand at the place in one language: in
    /// `language`, or in any when that is not known.
    fn shares_place(&self, other: &Self, language: Option<&str>) -> bool {
        match language {
            Some(language) => self.stands_in(language) && other.stands_in(language),
            None => {
                self.languages.contains("") || self.languages.iter().any(|l| other.stands_in(l))
            }
        }
    }
}

/// Whether two works of the series named `series`, at one place in it, are
/// one book: a recording of each is of one kind and language, the series
/// numbers both alike in that language, and their titles name one book.
///
/// A work joined before has the titles of all its copies, so `Star Wars`
/// may stand beside `Star Wars: Alliances` in it. No two titles compared may
/// contradict each other, or `Star Wars: Treason` would join through the
/// first.
fn same_book(a: &PlacedWork<'_>, b: &PlacedWork<'_>, series: &str) -> bool {
    let read = |work: &PlacedWork<'_>| -> Vec<Option<BookTitle>> {
        work.recordings
            .iter()
            .map(|recording| Some(BookTitle::read(recording.title.as_deref()?, series)))
            .collect()
    };
    let (titles_a, titles_b) = (read(a), read(b));
    let mut one = false;
    for (x, title_x) in a.recordings.iter().zip(&titles_a) {
        for (y, title_y) in b.recordings.iter().zip(&titles_b) {
            let (Some(title_x), Some(title_y)) = (title_x, title_y) else {
                continue;
            };
            let alike = match (&x.track, &y.track) {
                (Some(x), Some(y)) => {
                    let one_language = match (&x.language, &y.language) {
                        (Some(x), Some(y)) => x == y,
                        (None, _) | (_, None) => true,
                    };
                    x.kind == y.kind && one_language
                }
                (None, _) | (_, None) => true,
            };
            let language = [&x.track, &y.track]
                .into_iter()
                .flatten()
                .find_map(|track| track.language.as_deref());
            if !alike || !a.shares_place(b, language) {
                continue;
            }
            if title_x.contradicts(title_y) {
                return false;
            }
            one |= title_x.same_book(title_y);
        }
    }
    one
}

impl LibraryStore {
    /// Joins the rows that are one person, one series or one book, as the
    /// module docs say.
    ///
    /// Each join is one atomic batch, so a pass that stops leaves whole
    /// joins and the next goes on. A pass over a library with nothing to
    /// join reads the names and places held twice and writes nothing.
    ///
    /// # Returns
    ///
    /// How many rows were joined into others.
    ///
    /// # Errors
    ///
    /// Returns the database error of a failed read or write.
    pub async fn reconcile_entities(&self) -> Result<EntitiesJoined> {
        // People first: a series is known by its authors, a book by both.
        let people = self
            .merge_rows(EntityTable::Contributor, self.people_to_merge().await?)
            .await?;
        let series = self
            .merge_rows(EntityTable::Series, self.series_to_merge().await?)
            .await?;
        let joined = EntitiesJoined {
            people,
            series,
            works: self.join_books_of_series().await?,
        };
        if joined.total() > 0 {
            tracing::info!(
                people = joined.people,
                series = joined.series,
                works = joined.works,
                "joined rows that are one person, series or book"
            );
        }
        Ok(joined)
    }

    /// The merges among people of one name.
    async fn people_to_merge(&self) -> Result<Vec<(String, String)>> {
        use contributors::Column as C;
        let shared: Vec<String> = self
            .read_by_key::<_, SharedKey>(
                contributors::Entity::find()
                    .select_only()
                    .column_as(C::NameKey, "key")
                    .filter(C::NameKey.ne(""))
                    .group_by(C::NameKey)
                    .having(Expr::col(C::Id).count().gt(1)),
                C::NameKey,
            )
            .await?
            .into_iter()
            .map(|row| row.key)
            .collect();
        if shared.is_empty() {
            return Ok(Vec::new());
        }
        let people = find_chunked_paged(self, &shared, &[C::Id], |part| {
            contributors::Entity::find().filter(C::NameKey.is_in(part.iter().cloned()))
        })
        .await?;
        let ids: Vec<String> = people.iter().map(|p| p.id.clone()).collect();
        let mut store_ids: HashMap<String, StoreIds> = HashMap::new();
        for row in find_chunked_paged(
            self,
            &ids,
            &[
                contributor_identifiers::Column::Scheme,
                contributor_identifiers::Column::Marketplace,
                contributor_identifiers::Column::Value,
            ],
            |part| {
                contributor_identifiers::Entity::find().filter(
                    contributor_identifiers::Column::ContributorId.is_in(part.iter().cloned()),
                )
            },
        )
        .await?
        {
            store_ids
                .entry(row.contributor_id)
                .or_default()
                .entry((row.scheme, row.marketplace))
                .or_default()
                .insert(row.value);
        }
        let works_of = self.credited_works(&ids).await?;
        let works: Vec<String> = works_of
            .values()
            .flatten()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let shelves = self.series_at_stores(&works).await?;
        let authors = self.authors_of(&works).await?;
        let mut names: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        for person in people {
            let own = works_of.get(&person.id).cloned().unwrap_or_default();
            let mut proof: BTreeSet<String> = own
                .iter()
                .flat_map(|work| shelves.get(work).into_iter().flatten().cloned())
                .collect();
            proof.extend(own.iter().map(|work| format!("work\0{work}")));
            // `Full Cast` names nobody, so there is nobody to keep apart.
            if is_full_cast_credit(&person.name) {
                proof.insert("full cast".to_string());
            }
            names.entry(person.name_key).or_default().push(Candidate {
                store_ids: store_ids.remove(&person.id).unwrap_or_default(),
                partners: own
                    .iter()
                    .flat_map(|work| authors.get(work).into_iter().flatten().cloned())
                    .collect(),
                proof,
                created_at: person.created_at,
                id: person.id,
            });
        }
        for rows in names.values_mut() {
            // Being one's own author says nothing about a namesake.
            let own: BTreeSet<String> = rows.iter().map(|row| row.id.clone()).collect();
            for row in rows {
                row.partners.retain(|id| !own.contains(id));
            }
        }
        Ok(plan_merges(names.into_values().collect()))
    }

    /// The merges among series of one name.
    async fn series_to_merge(&self) -> Result<Vec<(String, String)>> {
        use series::Column as S;
        let shared: Vec<String> = self
            .read_by_key::<_, SharedKey>(
                series::Entity::find()
                    .select_only()
                    .column_as(S::NameKey, "key")
                    .filter(S::NameKey.ne(""))
                    .group_by(S::NameKey)
                    .having(Expr::col(S::Id).count().gt(1)),
                S::NameKey,
            )
            .await?
            .into_iter()
            .map(|row| row.key)
            .collect();
        if shared.is_empty() {
            return Ok(Vec::new());
        }
        let rows = find_chunked_paged(self, &shared, &[S::Id], |part| {
            series::Entity::find().filter(S::NameKey.is_in(part.iter().cloned()))
        })
        .await?;
        let ids: Vec<String> = rows.iter().map(|s| s.id.clone()).collect();
        let mut store_ids = self.store_ids_of_series(&ids).await?;
        let works_of = self.works_of_series(&ids).await?;
        let works: Vec<String> = works_of
            .values()
            .flatten()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let authors = self.authors_of(&works).await?;
        let mut names: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        for row in rows {
            names.entry(row.name_key).or_default().push(Candidate {
                store_ids: store_ids.remove(&row.id).unwrap_or_default(),
                proof: BTreeSet::new(),
                partners: works_of
                    .get(&row.id)
                    .into_iter()
                    .flatten()
                    .flat_map(|work| authors.get(work).into_iter().flatten().cloned())
                    .collect(),
                created_at: row.created_at,
                id: row.id,
            });
        }
        Ok(plan_merges(names.into_values().collect()))
    }

    /// The store ids of each of `series_ids` that has any.
    async fn store_ids_of_series(
        &self,
        series_ids: &[String],
    ) -> Result<HashMap<String, StoreIds>> {
        let mut out: HashMap<String, StoreIds> = HashMap::new();
        for row in find_chunked_paged(
            self,
            series_ids,
            &[
                series_identifiers::Column::Scheme,
                series_identifiers::Column::Marketplace,
                series_identifiers::Column::Value,
            ],
            |part| {
                series_identifiers::Entity::find()
                    .filter(series_identifiers::Column::SeriesId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            out.entry(row.series_id)
                .or_default()
                .entry((row.scheme, row.marketplace))
                .or_default()
                .insert(row.value);
        }
        Ok(out)
    }

    /// The works each of `people` is credited on, at any level.
    async fn credited_works(&self, people: &[String]) -> Result<HashMap<String, BTreeSet<String>>> {
        let credited = find_chunked_paged(
            self,
            people,
            &[
                credits::Column::TargetKind,
                credits::Column::TargetId,
                credits::Column::ContributorId,
                credits::Column::Role,
            ],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::ContributorId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let targets = |level: Level| -> BTreeSet<String> {
            credited
                .iter()
                .filter(|credit| credit.target_kind == level.as_str())
                .map(|credit| credit.target_id.clone())
                .collect()
        };
        let of_editions: HashMap<String, String> =
            find_chunked_columns::<editions::Entity, Owned, _>(
                self,
                &targets(Level::Edition).into_iter().collect::<Vec<_>>(),
                editions::Column::Id,
                |row| &row.id,
                |part| {
                    editions::Entity::find()
                        .select_only()
                        .column(editions::Column::Id)
                        .column_as(editions::Column::ExpressionId, "owner")
                        .filter(editions::Column::Id.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.id, row.owner))
            .collect();
        let mut spoken = targets(Level::Expression);
        spoken.extend(of_editions.values().cloned());
        let of_expressions: HashMap<String, String> =
            find_chunked_columns::<expressions::Entity, Owned, _>(
                self,
                &spoken.into_iter().collect::<Vec<_>>(),
                expressions::Column::Id,
                |row| &row.id,
                |part| {
                    expressions::Entity::find()
                        .select_only()
                        .column(expressions::Column::Id)
                        .column_as(expressions::Column::WorkId, "owner")
                        .filter(expressions::Column::Id.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.id, row.owner))
            .collect();
        let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
        for credit in credited {
            let work = if credit.target_kind == Level::Work.as_str() {
                Some(&credit.target_id)
            } else if credit.target_kind == Level::Edition.as_str() {
                of_editions
                    .get(&credit.target_id)
                    .and_then(|expression| of_expressions.get(expression))
            } else {
                of_expressions.get(&credit.target_id)
            };
            if let Some(work) = work {
                out.entry(credit.contributor_id)
                    .or_default()
                    .insert(work.clone());
            }
        }
        Ok(out)
    }

    /// The authors of each of `work_ids`.
    async fn authors_of(&self, work_ids: &[String]) -> Result<HashMap<String, Vec<String>>> {
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for credit in find_chunked_paged(
            self,
            work_ids,
            &[credits::Column::TargetId, credits::Column::ContributorId],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::TargetKind.eq(Level::Work.as_str()))
                    .filter(credits::Column::Role.eq(CreditRole::Author.as_str()))
                    .filter(credits::Column::TargetId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            out.entry(credit.target_id)
                .or_default()
                .push(credit.contributor_id);
        }
        Ok(out)
    }

    /// What series, by name, each of `work_ids` is in at which store: one
    /// text for each pair, the same for two works of one series there. A
    /// name that a store's ids show to be several series stands for none of
    /// them, so there the text names the series' row.
    async fn series_at_stores(
        &self,
        work_ids: &[String],
    ) -> Result<HashMap<String, BTreeSet<String>>> {
        let entries = find_chunked_paged(
            self,
            work_ids,
            &[
                series_entries::Column::WorkId,
                series_entries::Column::SeriesId,
                series_entries::Column::Language,
            ],
            |part| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let series_ids: Vec<String> = entries
            .iter()
            .map(|entry| entry.series_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let names: HashMap<String, String> =
            find_chunked_paged(self, &series_ids, &[series::Column::Id], |part| {
                series::Entity::find().filter(series::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .filter(|row| !row.name_key.is_empty())
            .map(|row| (row.id, row.name_key))
            .collect();
        let in_series: Vec<String> = entries
            .iter()
            .map(|entry| entry.work_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let stores = self.stores_of_works(&in_series).await?;
        let mut rows_of: HashMap<&str, Vec<&String>> = HashMap::new();
        for (id, name) in &names {
            rows_of.entry(name).or_default().push(id);
        }
        let store_ids = self.store_ids_of_series(&series_ids).await?;
        let several: BTreeSet<&str> = rows_of
            .into_iter()
            .filter(|(_, rows)| {
                let ids: Vec<&StoreIds> = rows.iter().filter_map(|id| store_ids.get(*id)).collect();
                ids.iter()
                    .enumerate()
                    .any(|(at, a)| ids.iter().skip(at + 1).any(|b| told_apart(a, b)))
            })
            .map(|(name, _)| name)
            .collect();
        let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
        for entry in entries {
            let Some(name) = names.get(&entry.series_id) else {
                continue;
            };
            let known_by = if several.contains(name.as_str()) {
                format!("row\0{}", entry.series_id)
            } else {
                format!("name\0{name}")
            };
            for store in stores.get(&entry.work_id).into_iter().flatten() {
                out.entry(entry.work_id.clone())
                    .or_default()
                    .insert(format!("series\0{store}\0{known_by}"));
            }
        }
        Ok(out)
    }

    /// The stores (plugin keys) that list each of `work_ids`.
    async fn stores_of_works(
        &self,
        work_ids: &[String],
    ) -> Result<HashMap<String, BTreeSet<String>>> {
        let work_of: HashMap<String, String> =
            find_chunked_columns::<expressions::Entity, Owned, _>(
                self,
                work_ids,
                expressions::Column::Id,
                |row| &row.id,
                |part| {
                    expressions::Entity::find()
                        .select_only()
                        .column(expressions::Column::Id)
                        .column_as(expressions::Column::WorkId, "owner")
                        .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
                },
            )
            .await?
            .into_iter()
            .map(|row| (row.id, row.owner))
            .collect();
        let expression_ids: Vec<String> = work_of.keys().cloned().collect();
        let work_of: HashMap<String, String> = find_chunked_columns::<editions::Entity, Owned, _>(
            self,
            &expression_ids,
            editions::Column::Id,
            |row| &row.id,
            |part| {
                editions::Entity::find()
                    .select_only()
                    .column(editions::Column::Id)
                    .column_as(editions::Column::ExpressionId, "owner")
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .filter_map(|row| Some((row.id, work_of.get(&row.owner)?.clone())))
        .collect();
        /// One listing's store.
        #[derive(Debug, sea_orm::FromQueryResult)]
        struct Listed {
            /// The listing.
            id: String,
            /// The edition it sells.
            edition_id: String,
            /// The store.
            plugin_key: String,
        }
        let edition_ids: Vec<String> = work_of.keys().cloned().collect();
        let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
        for listing in find_chunked_columns::<store_listings::Entity, Listed, _>(
            self,
            &edition_ids,
            store_listings::Column::Id,
            |row| &row.id,
            |part| {
                store_listings::Entity::find()
                    .select_only()
                    .column(store_listings::Column::Id)
                    .column(store_listings::Column::EditionId)
                    .column(store_listings::Column::PluginKey)
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            if let Some(work) = work_of.get(&listing.edition_id) {
                out.entry(work.clone())
                    .or_default()
                    .insert(listing.plugin_key);
            }
        }
        Ok(out)
    }

    /// Merges the first row of each pair into the second, each in a batch
    /// of its own, which also publishes `edition_updated` for the works
    /// that name the row merged away; a pair with a row gone since it was read is left out.
    ///
    /// # Returns
    ///
    /// How many pairs were merged.
    async fn merge_rows(&self, table: EntityTable, merges: Vec<(String, String)>) -> Result<usize> {
        let mut done = 0;
        for (loser, survivor) in merges {
            let merge_id = Uuid::new_v4().to_string();
            let name = table.table();
            // Both rows' locks first, in one order, so on an engine whose
            // batch runs at READ COMMITTED (native Postgres) two passes at
            // once cannot merge the pair twice.
            let mut locked = [&loser, &survivor];
            locked.sort_unstable();
            let mut statements: Vec<_> = locked
                .into_iter()
                .map(|id| {
                    batch::exec(
                        &format!("UPDATE {name} SET name_key = name_key WHERE id = ?"),
                        vec![batch::text(id)],
                    )
                })
                .collect();
            statements.push(batch::exec(
                &format!(
                    "INSERT INTO entity_merges (id, kind, loser_id, survivor_id, merged_at) \
                     SELECT ?, ?, ?, ?, ? \
                     WHERE (SELECT COUNT(*) FROM {name} WHERE id IN (?, ?)) = 2"
                ),
                vec![
                    batch::text(&merge_id),
                    batch::text(table.kind()),
                    batch::text(&loser),
                    batch::text(&survivor),
                    batch::text(&now_str()),
                    batch::text(&loser),
                    batch::text(&survivor),
                ],
            ));
            statements.push(entity_merge_events(table, &merge_id, &now_str()));
            statements.extend(entity_merge_statements(table, &merge_id));
            let operation_id = format!("merge-entities-{merge_id}");
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            let written = entity_merges::Entity::find_by_id(merge_id)
                .one(&self.db)
                .await
                .map_err(LibraryError::from_db_err)?
                .is_some();
            done += usize::from(written);
        }
        Ok(done)
    }

    /// Joins the works that are one book of a series.
    ///
    /// # Returns
    ///
    /// How many works were joined into others.
    async fn join_books_of_series(&self) -> Result<usize> {
        use series_entries::Column as E;
        // Series where two entries stand at one place. One work with entries
        // in two languages counts too, and drops out below.
        let crowded: Vec<String> = self
            .read_by_key::<_, SharedKey>(
                series_entries::Entity::find()
                    .select_only()
                    .column_as(E::SeriesId, "key")
                    .filter(E::SortPosition.is_not_null())
                    .group_by(E::SeriesId)
                    .having(Expr::cust(
                        "COUNT(DISTINCT sort_position) < COUNT(sort_position)",
                    )),
                E::SeriesId,
            )
            .await?
            .into_iter()
            .map(|row| row.key)
            .collect();
        let mut joined = 0;
        for part in crowded.chunks(SERIES_AT_ONCE) {
            joined += self.join_books_among(part).await?;
        }
        Ok(joined)
    }

    /// [`Self::join_books_of_series`] for `series_ids`.
    async fn join_books_among(&self, series_ids: &[String]) -> Result<usize> {
        use series_entries::Column as E;
        let names: HashMap<String, String> =
            find_chunked_paged(self, series_ids, &[series::Column::Id], |part| {
                series::Entity::find().filter(series::Column::Id.is_in(part.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|row| (row.id, row.name))
            .collect();
        // The works at each place of each series, with the languages it is
        // theirs in; the place as its bits, so it can be a key.
        let mut places: BTreeMap<(String, u64), BTreeMap<String, BTreeSet<String>>> =
            BTreeMap::new();
        for entry in find_chunked_paged(
            self,
            series_ids,
            &[E::SeriesId, E::WorkId, E::Language],
            |part| series_entries::Entity::find().filter(E::SeriesId.is_in(part.iter().cloned())),
        )
        .await?
        {
            if let Some(Place::One(place)) = entry.position.as_deref().and_then(Place::read) {
                places
                    .entry((entry.series_id, place.to_bits()))
                    .or_default()
                    .entry(entry.work_id)
                    .or_default()
                    .insert(entry.language);
            }
        }
        places.retain(|_, works| works.len() > 1);
        let work_ids: Vec<String> = places
            .values()
            .flat_map(BTreeMap::keys)
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if work_ids.is_empty() {
            return Ok(0);
        }
        let mut recordings = self.work_recordings(&work_ids).await?;
        let made: HashMap<String, String> = find_chunked_columns::<works::Entity, Owned, _>(
            self,
            &work_ids,
            works::Column::Id,
            |row| &row.id,
            |part| {
                works::Entity::find()
                    .select_only()
                    .column(works::Column::Id)
                    .column_as(works::Column::CreatedAt, "owner")
                    .filter(works::Column::Id.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|row| (row.id, row.owner))
        .collect();
        let named: BTreeSet<String> = find_chunked_paged(
            self,
            &work_ids,
            &[
                work_identifiers::Column::Scheme,
                work_identifiers::Column::Value,
            ],
            |part| {
                work_identifiers::Entity::find()
                    .filter(work_identifiers::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
        let mut gone: BTreeSet<String> = BTreeSet::new();
        for ((series_id, _), ids) in &places {
            let Some(series_name) = names.get(series_id) else {
                continue;
            };
            let mut works: Vec<PlacedWork<'_>> = ids
                .iter()
                .filter(|(id, _)| !gone.contains(*id))
                .map(|(id, languages)| {
                    let own = recordings.get(id).map(Vec::as_slice).unwrap_or_default();
                    PlacedWork {
                        id,
                        recordings: own,
                        languages,
                        keep: (
                            !own.iter().any(|recording| recording.held),
                            !named.contains(id),
                            made.get(id).cloned().unwrap_or_default(),
                            id.clone(),
                        ),
                    }
                })
                .collect();
            works.sort_by(|a, b| a.keep.cmp(&b.keep));
            // `Star Wars` alone may be `Star Wars: Alliances` or `Star Wars:
            // Treason`: a work that fits two books which differ joins none.
            let unclear: BTreeSet<&str> = works
                .iter()
                .filter(|work| {
                    let alike: Vec<&PlacedWork<'_>> = works
                        .iter()
                        .filter(|other| other.id != work.id && same_book(work, other, series_name))
                        .collect();
                    alike.iter().enumerate().any(|(at, one)| {
                        alike
                            .iter()
                            .skip(at + 1)
                            .any(|other| !same_book(one, other, series_name))
                    })
                })
                .map(|work| work.id)
                .collect();
            works.retain(|work| !unclear.contains(work.id));
            let mut joins: Vec<(String, String)> = Vec::new();
            // A work joins a book when it is one with every work in it.
            let mut books: Vec<Vec<PlacedWork<'_>>> = Vec::new();
            for work in works {
                let book = books.iter().position(|book| {
                    book.iter()
                        .all(|other| same_book(other, &work, series_name))
                });
                let Some(book) = book.and_then(|at| books.get_mut(at)) else {
                    books.push(vec![work]);
                    continue;
                };
                let Some(kept) = book.first() else {
                    continue;
                };
                let evidence = JoinEvidence::SeriesPlace { series_id };
                if self.join_works(kept.id, work.id, evidence).await? {
                    gone.insert(work.id.to_string());
                    joins.push((kept.id.to_string(), work.id.to_string()));
                    book.push(work);
                }
            }
            // The work kept may stand in another series too, where it is
            // compared by the titles it has now.
            for (kept, joined) in joins {
                let moved = recordings.remove(&joined).unwrap_or_default();
                recordings.entry(kept).or_default().extend(moved);
            }
        }
        Ok(gone.len())
    }
}

/// How many series' books are looked at together, which bounds what a pass
/// holds in memory.
const SERIES_AT_ONCE: usize = 200;
