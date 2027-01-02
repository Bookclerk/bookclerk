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
//! Two people of one name are one when
//!
//! - they are credited on one work;
//! - one store sells books of one series that credit them (a series is
//!   known by its name, unless a store's ids show several of that name);
//! - an author wrote with, or was read by, both of them; or
//! - no store lists two people of that name, whatever each is credited as.
//!   Where one does, those credited in a role in which it lists no two are
//!   one (narrators and cast count as one role).
//!
//! The last needs no evidence but the name: most stores give people no ids,
//! and without it an author has one row for every book of theirs.
//!
//! Two series of one name are one when one person wrote in both. Two books
//! are one when they share an author, a series and the place in it, and
//! their titles name one book ([`bookclerk_resolve::BookTitle`]).
//!
//! Only works and listings the library vouches for count, as evidence and as
//! books to join: otherwise a Member's branch could make two people of one
//! name one, or stand a made-up book between two of the library's.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use bookclerk_resolve::labels::is_full_cast_credit;
use bookclerk_resolve::{BookTitle, CreditRole, Level, Place};
use sea_orm::sea_query::{Expr, ExprTrait as _};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect, QueryTrait};
use uuid::Uuid;

use super::library_model::{find_chunked_columns, find_chunked_paged};
use super::library_stats::Keyed;
use super::recording_tracks::WorkRecording;
use super::work_join::JoinEvidence;
use super::work_split::entity_merge_events;
use super::{now_str, LibraryStore};
use crate::entities::{
    contributor_identifiers, contributors, credits, editions, expressions, series, series_entries,
    series_identifiers, store_listings, work_identifiers, works,
};
use crate::error::Result;
use crate::sql_plan::{entity_merge_statements, EntityTable};
use crate::store_support::batch;
use crate::store_support::leases::LeaseFence;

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
    /// What it is credited as ([`role_of_name`]). Empty for a series, whose
    /// name alone joins nothing.
    roles: BTreeSet<String>,
}

/// The role in which rows of one name are taken for one person. A cast
/// member and a narrator are both performers, whichever word a store uses;
/// every other role is its own.
fn role_of_name(role: &str) -> &str {
    if role == CreditRole::Cast.as_str() {
        CreditRole::Narrator.as_str()
    } else {
        role
    }
}

/// Whether a store lists two rows as two: both have ids of one store and
/// marketplace, and none in common.
fn told_apart(a: &StoreIds, b: &StoreIds) -> bool {
    a.iter()
        .any(|(store, ids)| b.get(store).is_some_and(|others| ids.is_disjoint(others)))
}

/// Rows of one name found to be one, with what they know together.
#[derive(Debug, Default)]
struct Cluster {
    /// The rows, in no order.
    rows: Vec<Candidate>,
    /// The store ids of all of them.
    store_ids: StoreIds,
}

impl Cluster {
    /// A cluster of one row.
    fn of(row: Candidate) -> Self {
        Self {
            store_ids: row.store_ids.clone(),
            rows: vec![row],
        }
    }

    /// Takes in the rows of `other`.
    fn take(&mut self, other: Self) {
        self.rows.extend(other.rows);
        for (store, ids) in other.store_ids {
            self.store_ids.entry(store).or_default().extend(ids);
        }
    }

    /// The people its rows worked with, each by the row that stands for
    /// them `now`.
    fn partners(&self, now: &HashMap<String, String>) -> BTreeSet<String> {
        self.rows
            .iter()
            .flat_map(|row| &row.partners)
            .map(|id| now.get(id).unwrap_or(id).clone())
            .collect()
    }

    /// What its rows are credited as.
    fn roles(&self) -> BTreeSet<String> {
        let rows = self.rows.iter();
        rows.flat_map(|row| row.roles.iter().cloned()).collect()
    }

    /// The row that stays: one a store names before one no store does, then
    /// the oldest, then the smallest id.
    fn survivor(&self) -> Option<&Candidate> {
        self.rows
            .iter()
            .min_by_key(|row| (row.store_ids.is_empty(), &row.created_at, &row.id))
    }
}

/// Joins the clusters of one name that share something `facts` gives, but
/// for those a store tells apart when `apart` says so.
///
/// Every cluster is found through what it shares, so the work grows with
/// the facts and not with the square of the rows. What that takes is added
/// to `merges`, each after those it rests on.
///
/// # Returns
///
/// Whether any were joined.
fn join_sharing(
    clusters: &mut Vec<Cluster>,
    facts: impl Fn(&Cluster) -> BTreeSet<String>,
    apart: bool,
    merges: &mut Vec<Merge>,
) -> bool {
    // The row that stays of each is the first found, so every other one is
    // merged straight into it.
    clusters.sort_by_cached_key(|cluster| {
        let row = cluster.survivor()?;
        let named = !row.store_ids.is_empty();
        Some((!named, row.created_at.clone(), row.id.clone()))
    });
    let facts: Vec<BTreeSet<String>> = clusters.iter().map(facts).collect();
    let mut sharing: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, own) in facts.iter().enumerate() {
        for fact in own {
            sharing.entry(fact).or_default().push(at);
        }
    }
    let mut left: Vec<Option<Cluster>> = std::mem::take(clusters).into_iter().map(Some).collect();
    let mut joined = false;
    for at in 0..left.len() {
        let Some(mut cluster) = left.get_mut(at).and_then(Option::take) else {
            continue;
        };
        let kept = cluster.survivor().map(|row| row.id.clone());
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut open: Vec<&str> = facts.get(at).into_iter().flatten().map(|f| &**f).collect();
        while let Some(fact) = open.pop() {
            if !seen.insert(fact) {
                continue;
            }
            for &other in sharing.get(fact).into_iter().flatten() {
                // One that was passed or taken in leaves its place empty.
                // One told apart stays so: a cluster only gains store ids.
                let Some(slot) = left.get_mut(other) else {
                    continue;
                };
                let taken =
                    slot.take_if(|one| !(apart && told_apart(&cluster.store_ids, &one.store_ids)));
                let Some(taken) = taken else {
                    continue;
                };
                let gone = taken.survivor().map(|row| row.id.clone());
                merges.extend(gone.zip(kept.clone()).map(|(loser, survivor)| Merge {
                    loser,
                    survivor,
                    unless_told_apart: !told_apart(&cluster.store_ids, &taken.store_ids),
                }));
                cluster.take(taken);
                open.extend(facts.get(other).into_iter().flatten().map(|f| &**f));
                joined = true;
            }
        }
        clusters.push(cluster);
    }
    joined
}

/// Joins the clusters of one name, whatever they are credited as, unless a
/// store lists two people of the name.
///
/// Where a store does, a row without ids could be either of them. Then only
/// the rows of each role in which it lists no two are joined, and the others
/// are left to the evidence they share.
///
/// # Returns
///
/// Whether any were joined.
fn join_by_name(clusters: &mut Vec<Cluster>, merges: &mut Vec<Merge>) -> bool {
    if !lists_two(clusters, |roles| !roles.is_empty()) {
        let named = |cluster: &Cluster| {
            let known = (!cluster.roles().is_empty()).then(|| "name".to_string());
            known.into_iter().collect()
        };
        return join_sharing(clusters, named, true, merges);
    }
    let roles: BTreeSet<String> = clusters.iter().flat_map(Cluster::roles).collect();
    let mut joined = false;
    for role in roles {
        if lists_two(clusters, |roles| roles.contains(&role)) {
            continue;
        }
        let in_role = |cluster: &Cluster| {
            let mut roles = cluster.roles();
            roles.retain(|own| *own == role);
            roles
        };
        joined |= join_sharing(clusters, in_role, true, merges);
    }
    joined
}

/// Whether a store lists two people among the `clusters` of one name whose
/// roles `count` takes. An id names one row, so two clusters with ids of one
/// store are two people to it.
fn lists_two(clusters: &[Cluster], count: impl Fn(&BTreeSet<String>) -> bool) -> bool {
    let mut stores = BTreeSet::new();
    clusters
        .iter()
        .filter(|cluster| count(&cluster.roles()))
        .flat_map(|cluster| cluster.store_ids.keys())
        .any(|store| !stores.insert(store))
}

/// One row to merge into another.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Merge {
    /// The row merged away.
    loser: String,
    /// The row it merges into.
    survivor: String,
    /// Whether it holds only while no store tells the two apart. `false`
    /// when a store does already and the proof stands against it.
    unless_told_apart: bool,
}

/// The merges that make one row of each set of `names`' rows that are one.
///
/// Rows joined by one name can be the proof for another (two rows of a
/// narrator who read for one author held in two rows), so the names are
/// gone over until nothing more is found. What the names alone join
/// ([`join_by_name`]) comes only then, so that evidence places a row first.
///
/// # Returns
///
/// The merges in the order they were found. Each may rest on any before
/// it, also on one of another name, and on none after it.
fn plan_merges(names: Vec<Vec<Candidate>>) -> Vec<Merge> {
    let mut merges = Vec::new();
    let mut names: Vec<Vec<Cluster>> = names
        .into_iter()
        .map(|rows| {
            let mut clusters = rows.into_iter().map(Cluster::of).collect();
            // Proof stands against store ids, and none is added later.
            let proof = |cluster: &Cluster| {
                let rows = cluster.rows.iter();
                rows.flat_map(|row| row.proof.iter().cloned()).collect()
            };
            join_sharing(&mut clusters, proof, false, &mut merges);
            clusters
        })
        .collect();
    let mut now: HashMap<String, String> = HashMap::new();
    loop {
        for cluster in names.iter().flatten() {
            let Some(survivor) = cluster.survivor() else {
                continue;
            };
            for row in cluster.rows.iter().filter(|row| row.id != survivor.id) {
                now.insert(row.id.clone(), survivor.id.clone());
            }
            now.remove(&survivor.id);
        }
        let mut joined = false;
        for clusters in &mut names {
            let partners = |cluster: &Cluster| cluster.partners(&now);
            joined |= join_sharing(clusters, partners, true, &mut merges);
        }
        if !joined {
            for clusters in &mut names {
                joined |= join_by_name(clusters, &mut merges);
            }
        }
        if !joined {
            break;
        }
    }
    merges
}

/// How long a pass goes on before it looks again whether it holds its lease:
/// well inside the time a lease lasts.
const LEASE_CHECKED_EVERY: Duration = Duration::from_secs(30);

/// One pass, which ends when another node takes over its lease.
struct Pass<'a, 'store> {
    /// The lease it runs under, when it runs under one.
    fence: Option<&'a mut LeaseFence<'store>>,
    /// When the lease was last renewed.
    checked: Option<Instant>,
}

impl Pass<'_, '_> {
    /// Renews the lease when it is time to.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Conflict`] when the lease was lost, or the
    /// write error.
    async fn hold(&mut self) -> Result<()> {
        let Some(fence) = self.fence.as_mut() else {
            return Ok(());
        };
        if self
            .checked
            .is_none_or(|checked| checked.elapsed() >= LEASE_CHECKED_EVERY)
        {
            fence.check().await?;
            self.checked = Some(Instant::now());
        }
        Ok(())
    }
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
    /// The stored texts its titles were read from.
    fn evidence(&self) -> impl Iterator<Item = String> + '_ {
        let recordings = self.recordings.iter();
        recordings.flat_map(|recording| recording.evidence.iter().cloned())
    }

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
/// one book: a recording of each is of one known kind and in one language,
/// the series numbers both alike in that language, and their titles name one
/// book.
///
/// Stores leave the language out of whole catalogs, and a translation is a
/// recording of the same book, so a copy that names none may be any.
///
/// A work has the titles of all its recordings and their editions, so `Star Wars`
/// may stand beside `Star Wars: Alliances` in it. No two titles compared may
/// contradict each other, or `Star Wars: Treason` would join through the
/// first.
fn same_book(a: &PlacedWork<'_>, b: &PlacedWork<'_>, series: &str) -> bool {
    let read = |work: &PlacedWork<'_>| -> Vec<Vec<BookTitle>> {
        let of = |recording: &WorkRecording| {
            let titles = recording.titles.iter();
            titles.map(|title| BookTitle::read(title, series)).collect()
        };
        work.recordings.iter().map(of).collect()
    };
    let (titles_a, titles_b) = (read(a), read(b));
    let mut compared = Vec::new();
    for (x, titles_x) in a.recordings.iter().zip(&titles_a) {
        for (y, titles_y) in b.recordings.iter().zip(&titles_b) {
            let alike = match (&x.track, &y.track) {
                (Some(x), Some(y)) => {
                    let one_language = match (&x.language, &y.language) {
                        (Some(x), Some(y)) => x == y,
                        (None, _) | (_, None) => true,
                    };
                    x.kind == y.kind && one_language
                }
                // A kind this version does not know may be anything.
                (None, _) | (_, None) => false,
            };
            let language = [&x.track, &y.track]
                .into_iter()
                .flatten()
                .find_map(|track| track.language.as_deref());
            if !alike || !a.shares_place(b, language) {
                continue;
            }
            compared.extend(
                titles_x
                    .iter()
                    .flat_map(|x| titles_y.iter().map(move |y| (x, y))),
            );
        }
    }
    BookTitle::all_name_one_book(compared)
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
        self.reconcile(&mut Pass {
            fence: None,
            checked: None,
        })
        .await
    }

    /// [`Self::reconcile_entities`] under a lease, which is renewed while
    /// the pass goes on. A pass that lost it stops before its next join.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Conflict`] when the lease was lost, else as
    /// [`Self::reconcile_entities`].
    pub async fn reconcile_entities_under(
        &self,
        fence: &mut LeaseFence<'_>,
    ) -> Result<EntitiesJoined> {
        self.reconcile(&mut Pass {
            fence: Some(fence),
            checked: None,
        })
        .await
    }

    /// [`Self::reconcile_entities`] as `pass`.
    async fn reconcile(&self, pass: &mut Pass<'_, '_>) -> Result<EntitiesJoined> {
        // People first: a series is known by its authors, a book by both.
        pass.hold().await?;
        let merges = self.people_to_merge().await?;
        let people = self
            .merge_rows(EntityTable::Contributor, merges, pass)
            .await?;
        pass.hold().await?;
        let merges = self.series_to_merge().await?;
        let series = self.merge_rows(EntityTable::Series, merges, pass).await?;
        let joined = EntitiesJoined {
            people,
            series,
            works: self.join_books_of_series(pass).await?,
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
    async fn people_to_merge(&self) -> Result<Vec<Merge>> {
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
        let mut works_of = self.credited_works(&ids).await?;
        let vouched = self
            .vouched_works(works_of.values().flat_map(BTreeMap::keys))
            .await?;
        for works in works_of.values_mut() {
            works.retain(|work, _| vouched.contains(work));
        }
        let works: Vec<String> = works_of
            .values()
            .flat_map(BTreeMap::keys)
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
                .keys()
                .flat_map(|work| shelves.get(work).into_iter().flatten().cloned())
                .collect();
            proof.extend(own.keys().map(|work| format!("work\0{work}")));
            // `Full Cast` names nobody, so there is nobody to keep apart.
            if is_full_cast_credit(&person.name) {
                proof.insert("full cast".to_string());
            }
            names.entry(person.name_key).or_default().push(Candidate {
                store_ids: store_ids.remove(&person.id).unwrap_or_default(),
                partners: own
                    .keys()
                    .flat_map(|work| authors.get(work).into_iter().flatten().cloned())
                    .collect(),
                roles: own.into_values().flatten().collect(),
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
    async fn series_to_merge(&self) -> Result<Vec<Merge>> {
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
        let mut works_of = self.works_of_series(&ids).await?;
        let vouched = self.vouched_works(works_of.values().flatten()).await?;
        for works in works_of.values_mut() {
            works.retain(|work| vouched.contains(work));
        }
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
                roles: BTreeSet::new(),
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

    /// Those of `work_ids` the library vouches for.
    async fn vouched_works(
        &self,
        work_ids: impl Iterator<Item = &String>,
    ) -> Result<BTreeSet<String>> {
        let ids: BTreeSet<String> = work_ids.cloned().collect();
        Ok(find_chunked_columns::<works::Entity, Owned, _>(
            self,
            &ids.into_iter().collect::<Vec<_>>(),
            works::Column::Id,
            |row| &row.id,
            |part| {
                works::Entity::find()
                    .select_only()
                    .column(works::Column::Id)
                    .column_as(works::Column::Id, "owner")
                    .filter(works::Column::Vouched.ne(0))
                    .filter(works::Column::Id.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect())
    }

    /// The works each of `people` is credited on, at any level, and as what
    /// ([`role_of_name`]).
    async fn credited_works(
        &self,
        people: &[String],
    ) -> Result<HashMap<String, BTreeMap<String, BTreeSet<String>>>> {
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
        let mut out: HashMap<String, BTreeMap<String, BTreeSet<String>>> = HashMap::new();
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
                    .entry(work.clone())
                    .or_default()
                    .insert(role_of_name(&credit.role).to_string());
            }
        }
        Ok(out)
    }

    /// The authors of each of `work_ids`.
    pub(super) async fn authors_of(
        &self,
        work_ids: &[String],
    ) -> Result<HashMap<String, Vec<String>>> {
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

    /// The stores (plugin keys) that list each of `work_ids`, by the
    /// library's own word.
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
                    .filter(store_listings::Column::Vouched.ne(0))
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

    /// Makes each of `merges` in a batch of its own, which also publishes
    /// `edition_updated` for the works that name the row merged away.
    ///
    /// One with a row gone since it was read is not made, and neither is
    /// one whose rows a store told apart since. Those after it may rest on
    /// it ([`plan_merges`]), so they are left to the next pass, which reads
    /// everything again.
    ///
    /// # Returns
    ///
    /// How many pairs were merged.
    async fn merge_rows(
        &self,
        table: EntityTable,
        merges: Vec<Merge>,
        pass: &mut Pass<'_, '_>,
    ) -> Result<usize> {
        let mut done = 0;
        for merge in merges {
            pass.hold().await?;
            let Merge {
                loser,
                survivor,
                unless_told_apart,
            } = merge;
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
            let mut binds = vec![
                batch::text(&merge_id),
                batch::text(table.kind()),
                batch::text(&loser),
                batch::text(&survivor),
                batch::text(&now_str()),
                batch::text(&loser),
                batch::text(&survivor),
            ];
            // An id names one row, so two ids of one store are two rows'.
            let mut told_apart = String::new();
            if unless_told_apart {
                let (ids, column) = (table.identifiers(), table.column());
                told_apart = format!(
                    " AND NOT EXISTS (SELECT 1 FROM {ids} a JOIN {ids} b \
                      ON b.scheme = a.scheme AND b.marketplace = a.marketplace \
                      WHERE a.{column} = ? AND b.{column} = ?)"
                );
                binds.extend([batch::text(&loser), batch::text(&survivor)]);
            }
            // The guarded insert is the decision for this pair, including
            // when the plugin replays a committed batch after a lost reply.
            let inserted = statements.len();
            statements.push(batch::exec(
                &format!(
                    "INSERT INTO entity_merges (id, kind, loser_id, survivor_id, merged_at) \
                     SELECT ?, ?, ?, ?, ? \
                     WHERE (SELECT COUNT(*) FROM {name} WHERE id IN (?, ?)) = 2{told_apart}"
                ),
                binds,
            ));
            statements.push(entity_merge_events(table, &merge_id, &now_str()));
            statements.extend(entity_merge_statements(table, &merge_id));
            let operation_id = format!("merge-entities-{merge_id}");
            let reply = self
                .execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            if batch::rows_affected(&reply, inserted) != 1 {
                tracing::debug!(name, "rows changed while they were joined; stopping there");
                break;
            }
            done += 1;
        }
        Ok(done)
    }

    /// Joins the works that are one book of a series.
    ///
    /// # Returns
    ///
    /// How many works were joined into others.
    async fn join_books_of_series(&self, pass: &mut Pass<'_, '_>) -> Result<usize> {
        use series_entries::Column as E;
        // Series where two entries stand at one place. One work with entries
        // in two languages counts too, and drops out below.
        let shared_places = series_entries::Entity::find()
            .select_only()
            .column(E::SeriesId)
            .filter(E::SortPosition.is_not_null())
            .group_by(E::SeriesId)
            .group_by(E::SortPosition)
            .having(Expr::cust("COUNT(*) > 1"))
            .into_query();
        let crowded: Vec<String> = self
            .read_by_key::<_, SharedKey>(
                series_entries::Entity::find()
                    .select_only()
                    .column_as(E::SeriesId, "key")
                    .filter(E::SeriesId.in_subquery(shared_places))
                    .group_by(E::SeriesId),
                E::SeriesId,
            )
            .await?
            .into_iter()
            .map(|row| row.key)
            .collect();
        let mut joined = 0;
        for part in crowded.chunks(SERIES_AT_ONCE) {
            pass.hold().await?;
            joined += self.join_books_among(part, pass).await?;
        }
        Ok(joined)
    }

    /// [`Self::join_books_of_series`] for `series_ids`.
    async fn join_books_among(
        &self,
        series_ids: &[String],
        pass: &mut Pass<'_, '_>,
    ) -> Result<usize> {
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
        let vouched = self
            .vouched_works(places.values().flat_map(BTreeMap::keys))
            .await?;
        places.retain(|_, works| {
            works.retain(|work, _| vouched.contains(work));
            works.len() > 1
        });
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
                let survivor_texts: BTreeSet<String> =
                    book.iter().flat_map(PlacedWork::evidence).collect();
                let loser_texts: BTreeSet<String> = work.evidence().collect();
                let evidence = JoinEvidence::SeriesPlace {
                    series_id,
                    survivor_texts: &survivor_texts,
                    loser_texts: &loser_texts,
                };
                pass.hold().await?;
                if self.join_works(kept.id, work.id, evidence, bookclerk_resolve::Reporter::Library).await? {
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

#[cfg(test)]
mod tests {
    use sea_orm::{ActiveModelTrait as _, ActiveValue::Set};

    use super::*;
    use crate::store::recording_tracks::RecordingTrack;
    use crate::test_support::{sqlite::memory, Profile};

    /// A row named `id` that worked with `partners`, with a store's id when
    /// it has one.
    fn row(id: String, partners: &[String], store_id: Option<&str>) -> Candidate {
        let store = ("audible_person".to_string(), "us".to_string());
        Candidate {
            created_at: id.clone(),
            id,
            store_ids: store_id
                .map(|value| (store, BTreeSet::from([value.to_string()])))
                .into_iter()
                .collect(),
            proof: BTreeSet::new(),
            partners: partners.iter().cloned().collect(),
            roles: BTreeSet::new(),
        }
    }

    /// All rows of a name are one person, until a store lists two; then only
    /// evidence says whose a row without an id is, in that role.
    #[test]
    fn a_name_joins_unless_a_store_lists_two() {
        let of = |id: &str, roles: &[&str], store_id| {
            let mut row = row(id.into(), &[], store_id);
            row.roles = roles.iter().map(|role| (*role).to_string()).collect();
            row
        };
        let pairs = |rows: Vec<Candidate>| -> Vec<(String, String)> {
            plan_merges(vec![rows])
                .into_iter()
                .map(|merge| {
                    assert!(merge.unless_told_apart);
                    (merge.loser, merge.survivor)
                })
                .collect()
        };
        let pair = |loser: &str, survivor: &str| (loser.to_string(), survivor.to_string());
        // The one a store names stays, for the narrator of the name too.
        assert_eq!(
            pairs(vec![
                of("a", &["author"], None),
                of("b", &["author"], Some("1")),
                of("c", &["author"], None),
                of("d", &["narrator"], None),
            ]),
            [pair("a", "b"), pair("c", "b"), pair("d", "b")]
        );
        // Two authors to a store: their rows wait, the narrator's do not.
        assert_eq!(
            pairs(vec![
                of("a", &["author"], Some("1")),
                of("b", &["author"], Some("2")),
                of("c", &["author"], None),
                of("d", &["narrator"], None),
                of("e", &["narrator"], None),
            ]),
            [pair("e", "d")]
        );
        // Rows on no book the library vouches for join nothing.
        assert_eq!(pairs(vec![of("a", &[], None), of("b", &[], None)]), []);
    }

    /// Thousands of rows of one narrator, five for each author, some of
    /// them joined only through the author's own two rows.
    #[test]
    fn a_name_in_thousands_of_rows_is_planned_by_what_the_rows_share() {
        let mut narrator = Vec::new();
        let mut authors = Vec::new();
        for author in 0..1_000 {
            let halves = [format!("a{author:04}-0"), format!("a{author:04}-1")];
            for n in 0..5 {
                narrator.push(row(
                    format!("n{author:04}-{n}"),
                    &halves[usize::from(n > 2)..][..1],
                    None,
                ));
            }
            // One co-writer makes the author's two rows one.
            let co_writer = [format!("c{author:04}")];
            authors.push(halves.map(|half| row(half, &co_writer, None)).to_vec());
        }
        let mut names = vec![narrator];
        names.extend(authors);
        let merges = plan_merges(names);
        assert_eq!(merges.len(), 1_000 * (4 + 1));
        for merge in &merges {
            assert_eq!(merge.loser[..5], merge.survivor[..5]);
            assert!(merge.unless_told_apart);
        }
        // The last merge of a narrator's rows rests on the author's.
        for author in ["0000", "0999"] {
            let last_of = |kind| {
                let name = format!("{kind}{author}");
                merges.iter().rposition(|merge| merge.loser[..5] == name)
            };
            assert!(last_of("a") < last_of("n"), "{author}");
        }
    }

    #[test]
    fn a_store_keeps_apart_what_only_a_partner_joins() {
        let partner = ["p".to_string()];
        let rows = || {
            vec![
                row("a".into(), &partner, Some("1")),
                row("b".into(), &partner, Some("2")),
                row("c".into(), &partner, None),
            ]
        };
        let merge = |loser: &str, survivor: &str, unless_told_apart| Merge {
            loser: loser.into(),
            survivor: survivor.into(),
            unless_told_apart,
        };
        assert_eq!(plan_merges(vec![rows()]), [merge("c", "a", true)]);
        let mut proven = rows();
        for row in &mut proven[..2] {
            row.proof.insert("one work".into());
        }
        assert_eq!(
            plan_merges(vec![proven]),
            [merge("b", "a", false), merge("c", "a", true)]
        );
    }

    /// A kind this version does not know may be anything, on either side; a
    /// language that is not known may be any.
    #[test]
    fn a_recording_of_an_unknown_kind_is_like_no_other() {
        let copy = |kind: &str, language: Option<&str>| {
            [WorkRecording {
                expression_id: String::new(),
                track: RecordingTrack::of_expression(kind, "unabridged", language),
                held: true,
                listing_ids: Vec::new(),
                titles: vec!["Journey".into()],
                published_at: None,
                evidence: BTreeSet::new(),
                kind: bookclerk_resolve::ExpressionKind::parse(kind),
                media: BTreeSet::new(),
            }]
        };
        let anywhere = BTreeSet::from([String::new()]);
        let one_book = |a: &[WorkRecording], b: &[WorkRecording]| {
            let work = |recordings| PlacedWork {
                id: "",
                recordings,
                languages: &anywhere,
                keep: Default::default(),
            };
            same_book(&work(a), &work(b), "Saga")
        };
        let known = copy("narration", Some("en"));
        let unknown = copy("hologram", Some("en"));
        assert!(one_book(&known, &copy("narration", None)));
        assert!(!one_book(&known, &unknown));
        assert!(!one_book(&unknown, &known));
        assert!(!one_book(&unknown, &unknown));
    }

    /// A scan can give two rows different ids after a pass read them. What
    /// comes after them may rest on their merge, so it is not made either.
    #[tokio::test]
    async fn rows_told_apart_since_they_were_read_stay_two() {
        for profile in Profile::ALL {
            let name = profile.name();
            let store = memory(profile).await.into_store();
            for id in ["a", "b", "c", "d"] {
                contributors::ActiveModel {
                    id: Set(id.into()),
                    name: Set("Ann Lee".into()),
                    sort_name: Set("Lee, Ann".into()),
                    name_key: Set("ann lee".into()),
                    created_at: Set(now_str()),
                }
                .insert(store.db())
                .await
                .unwrap();
                if id > "b" {
                    continue;
                }
                contributor_identifiers::ActiveModel {
                    contributor_id: Set(id.into()),
                    scheme: Set("audible_person".into()),
                    marketplace: Set("us".into()),
                    value: Set(id.into()),
                    created_at: Set(now_str()),
                }
                .insert(store.db())
                .await
                .unwrap();
            }
            for (unless_told_apart, merged) in [(true, 0), (false, 2)] {
                let merge = |loser: &str, survivor: &str, unless_told_apart| Merge {
                    loser: loser.into(),
                    survivor: survivor.into(),
                    unless_told_apart,
                };
                let merges = vec![merge("b", "a", unless_told_apart), merge("d", "c", true)];
                let mut pass = Pass {
                    fence: None,
                    checked: None,
                };
                let done = store
                    .merge_rows(EntityTable::Contributor, merges, &mut pass)
                    .await
                    .unwrap();
                assert_eq!(done, merged, "{name}");
            }
        }
    }
}
