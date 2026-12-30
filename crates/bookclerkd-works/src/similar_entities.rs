//! What a series or person is known for, and the ones most like it:
//! `GET /api/series/{id}/similar` and `GET /api/contributors/{id}/similar`.
//!
//! A series or person points where its books point: the mean of the
//! books' vectors, with what every book of the library shares taken out
//! ([`WorkMatrix::mean`]). Two are alike when those means are. Books are
//! placed by the data model alone (`series_entries`, `credits`); no title
//! or name is compared.
//!
//! Every series and person is not measured each time. The books nearest
//! to the mean are looked up in this node's index, and the store's books
//! by what a store relates to these books or files under the same genre
//! (`store_works`); who those books belong to is measured, by all of
//! their books and not only the near ones.
//!
//! The caller's scope is applied before anything is measured
//! (`scoped_works`), so a hidden book moves no order. Lists ask no
//! model while they are read: a store book never embedded is embedded in
//! the background and counts at the next read (`pending`). See
//! `docs/internals/discovery.md`, *Similar series and people*.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::HeaderMap;
use axum::Json;
use bookclerk_discover::{KnownFor, LabelledBook, Recommendation};
use bookclerk_library::{
    main_role, EntityRef, EntityWorks, LibraryError, LibraryStore, MatchPercent, PersonRole,
    RelationKind, VectorSpace, WorkScope,
};
use serde::Serialize;

use crate::api::AppState;
use crate::entity_pages::{not_found, scoped_works, EntityLinkJson, PersonRoleJson, ScopedWorks};
use crate::http_error::ErrorMessage;
use crate::library_meaning::{matrix, MeaningState, Standing};
use crate::library_works::{caller_scope, read_failed, summaries, WorksError};
use crate::listing_vectors::{card_text, embed_texts, text_vectors, LEAST_BUDGET};
use crate::taste_match::{average, match_cards, shown};
use crate::taste_radar::{taste_in_scope, KeptProfile};
use crate::work_vectors::WorkMatrix;

/// Most series or people listed.
const MAX_SIMILAR: usize = 12;

/// Most books of the series or person asked about that it is measured by
/// and known for; the library's own come first.
const MAX_OWN_WORKS: usize = 200;

/// Nearest library books whose series or people are looked at.
const NEAR_WORKS: usize = 300;

/// Most store books whose series or people are looked at.
const MAX_STORE_WORKS: usize = 200;

/// Fewer store books than this from what stores relate to these, and the
/// books of the same genre are looked at too.
const FEW_STORE_WORKS: usize = 40;

/// Most rows read of one store's listings of a genre.
const GENRE_READ: u64 = 120;

/// Series or people measured from each of the library and the stores.
const MEASURED_EACH: usize = 16;

/// Most books each of them is measured by.
const MEASURED_WORKS: usize = 30;

/// How alike two must be to be listed: the cosine of their means with
/// what the library shares taken out, 0 for two with nothing in common.
/// On real books, an author's neighbours in kind stand at 0.2 to 0.6 and
/// the middle of all authors a little below 0.
const LEAST_ALIKE: f32 = 0.2;

/// The same for a library with too few books for what they all share to be
/// known ([`WorkMatrix::mean`]): any two authors then stand at about 0.5,
/// and one in ten pairs above this.
const LEAST_ALIKE_FEW_BOOKS: f32 = 0.65;

/// Books of the library what is known of a series or person is told from.
const BACKGROUND_WORKS: usize = 200;

/// Covers shown of each.
const MAX_COVERS: usize = 5;

/// Most genres and themes named as why two are alike.
const MAX_SHARED: usize = 3;

/// Most store books embedded in the background for one answer.
const MAX_EMBEDDED: usize = 24;

/// A cover of a similar series' or person's books.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub(crate) struct SimilarCoverJson {
    /// The library's id of the work.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// The book's title.
    #[schema(example = "Leviathan Wakes")]
    title: String,
    /// Path of its cover on this server; absent when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ")]
    cover_path: Option<String>,
}

/// A series or person like the one asked about.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct SimilarEntityJson {
    /// The id its page is opened with.
    #[schema(example = "ser_923b1b33f6d5e7adca185a308b05436c")]
    id: String,
    /// Display name.
    #[schema(example = "Red Rising")]
    name: String,
    /// A series' authors, most books first; empty for a person.
    authors: Vec<EntityLinkJson>,
    /// Path of a person's picture on this server; absent for a series and
    /// when no source has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "/api/covers/eyJ1IjoiaHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGcifQ")]
    image_path: Option<String>,
    /// Its books the caller may see, in the library and at the stores.
    #[schema(example = 6)]
    books: usize,
    /// How many of those the library holds.
    #[schema(example = 2)]
    held: usize,
    /// How well its books match the caller's taste, 0 to 100: the average
    /// of those of them with a known match; absent with fewer than two.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<u8>, example = 78)]
    taste_match: Option<MatchPercent>,
    /// Up to five of its books for their covers: a series' in reading
    /// order, a person's with the library's own first.
    covers: Vec<SimilarCoverJson>,
    /// Genres and themes both are known for, at most three: why they are
    /// alike. Empty when they are only close in meaning.
    #[schema(example = json!(["Space Opera", "Military Science Fiction"]))]
    shared: Vec<String>,
}

/// What a series or person is known for, and the ones most like it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SimilarEntitiesJson {
    /// What a person is compared as: the role with more of their books,
    /// author when both have as many. Absent for a series.
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<PersonRoleJson>,
    /// Genres and themes its books share, best first. Given whatever
    /// `state` is.
    known_for: KnownFor,
    /// `ready` when `similar` was looked up; otherwise why it is empty.
    state: MeaningState,
    /// Whether store books are still being read by the model: asking again
    /// in a few seconds may list more.
    #[schema(example = false)]
    pending: bool,
    /// The most alike in the library and at the stores, closest first, at
    /// most 12.
    similar: Vec<SimilarEntityJson>,
}

/// What kind of page is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A series.
    Series,
    /// A person in one role.
    Person(PersonRole),
}

impl Kind {
    /// Whether `scope` hides one by name.
    fn hidden_by(self, scope: &WorkScope, name: &str) -> bool {
        match self {
            Self::Series => scope.hides_series(name),
            Self::Person(_) => scope.hides_person(name),
        }
    }

    /// Whether a list that names both `a` and `b` would show one person
    /// twice. The library keeps a person a store gave no id apart from one
    /// of the same name it cannot match, and readers see only the name.
    /// Two series may share a name, so they never read as one.
    fn reads_as_one(self, a: &EntityRef, b: &EntityRef) -> bool {
        match self {
            Self::Series => false,
            Self::Person(_) => letters(&a.name).eq(letters(&b.name)),
        }
    }

    /// The series or people `works` belong to.
    async fn of_works(
        self,
        library: &LibraryStore,
        works: &[String],
    ) -> Result<Vec<EntityWorks>, LibraryError> {
        match self {
            Self::Series => library.series_of_works(works, None).await,
            Self::Person(role) => library.people_of_works(works, role).await,
        }
    }

    /// Every book of each of `ids`.
    async fn works_of(
        self,
        library: &LibraryStore,
        ids: &[String],
    ) -> Result<BTreeMap<String, Vec<String>>, LibraryError> {
        match self {
            Self::Series => library.works_of_series(ids).await,
            Self::Person(role) => library.works_of_people(ids, role).await,
        }
    }
}

/// The letters and digits of a name in lower case: `N.K. Jemisin` and
/// `N. K. Jemisin` have the same ones.
fn letters(name: &str) -> impl Iterator<Item = char> + '_ {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
}

/// Who asks, and how the library is read for them.
struct Asked<'a> {
    /// The daemon.
    state: &'a Arc<AppState>,
    /// The library.
    library: &'a LibraryStore,
    /// The part of it the caller may see; none for all of it.
    scope: Option<&'a WorkScope>,
    /// The caller's taste, when they have one that scope allows.
    taste: Option<&'a KeptProfile>,
    /// The kind of page.
    kind: Kind,
    /// The route errors are logged under.
    route: &'static str,
}

impl Asked<'_> {
    /// The 500 answer of a failed read.
    fn failed(&self, err: &LibraryError) -> WorksError {
        read_failed(self.route, err)
    }

    /// What the caller may see of `works`.
    async fn visible(&self, works: &[String]) -> Result<ScopedWorks, WorksError> {
        scoped_works(
            self.state,
            self.library,
            works,
            None,
            self.scope,
            None,
            self.route,
        )
        .await
    }

    /// Which of `works` the caller may see; `None` for a caller who sees
    /// all of the library, for whom nothing is read.
    async fn visible_ids(&self, works: &[String]) -> Result<Option<BTreeSet<String>>, WorksError> {
        if self.scope.is_none() {
            return Ok(None);
        }
        let seen = self.visible(works).await?;
        Ok(Some(
            seen.held
                .into_iter()
                .map(|row| row.work_id)
                .chain(seen.cards.into_keys())
                .collect(),
        ))
    }

    /// `works` without those the caller may not see.
    async fn without_hidden(&self, works: Vec<String>) -> Result<Vec<String>, WorksError> {
        Ok(match self.visible_ids(&works).await? {
            Some(visible) => works
                .into_iter()
                .filter(|id| visible.contains(id))
                .collect(),
            None => works,
        })
    }

    /// Whether the caller may be shown `entity` by name. `Full Cast`
    /// names nobody, so it is like no one.
    fn shows(&self, entity: &EntityRef) -> bool {
        !bookclerk_resolve::labels::is_full_cast_credit(&entity.name)
            && self
                .scope
                .is_none_or(|scope| !self.kind.hidden_by(scope, &entity.name))
    }

    /// The genres and themes of the visible books of `works`, in the order
    /// of `ids`: a held one's as the library knows them, a store book's as
    /// its card says.
    async fn labelled(
        &self,
        ids: &[String],
        works: &ScopedWorks,
    ) -> Result<Vec<LabelledBook>, WorksError> {
        let asked_for: BTreeSet<&String> = ids.iter().collect();
        let held: Vec<String> = works
            .held
            .iter()
            .filter(|row| asked_for.contains(&row.work_id))
            .map(|row| row.work_id.clone())
            .collect();
        let texts = self
            .library
            .works_by_ids(&held)
            .await
            .map_err(|err| self.failed(&err))?;
        Ok(ids
            .iter()
            .filter_map(|id| {
                if let Some(work) = texts.get(id) {
                    return Some(of_record(work));
                }
                let card = works.cards.get(id)?;
                Some(LabelledBook::of(
                    id,
                    card.genres.as_deref(),
                    card.description.as_deref(),
                ))
            })
            .collect())
    }
}

/// A library work with the genres and themes it carries.
fn of_record(work: &bookclerk_library::WorkRecord) -> LabelledBook {
    let filled = |text: &'_ Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    let genres = filled(&work.categories).or_else(|| filled(&work.subjects));
    LabelledBook::of(&work.id, genres.as_deref(), work.description.as_deref())
}

/// The space similar ones are measured in.
struct Measure {
    /// This node's index of the library.
    matrix: Arc<WorkMatrix>,
    /// The space of its vectors.
    space: VectorSpace,
    /// The books of the index the caller may see; `None` for all.
    visible: Option<BTreeSet<String>>,
    /// What all of those books share, when there are enough of them.
    mean: Option<Vec<f32>>,
}

impl Measure {
    /// Whether the caller may see `work_id`, a book of the index.
    fn sees(&self, work_id: &str) -> bool {
        self.visible
            .as_ref()
            .is_none_or(|visible| visible.contains(work_id))
    }

    /// How alike two must be to be listed.
    const fn least_alike(&self) -> f32 {
        match self.mean {
            Some(_) => LEAST_ALIKE,
            None => LEAST_ALIKE_FEW_BOOKS,
        }
    }

    /// `vector` at length 1 with what the library shares taken out.
    fn parted(&self, vector: &[f32]) -> Option<Vec<f32>> {
        let unit = bookclerk_discover::axis_centroid(&[(1.0, vector)])?;
        match &self.mean {
            Some(mean) if mean.len() == unit.len() => Some(
                unit.iter()
                    .zip(mean)
                    .map(|(x, shared)| x - shared)
                    .collect(),
            ),
            Some(_) => None,
            None => Some(unit),
        }
    }

    /// Where the books of `ids` point together, by the vectors of `known`;
    /// `None` when none of them has one.
    fn centre<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a String>,
        known: &HashMap<String, Arc<Vec<f32>>>,
    ) -> Option<Vec<f32>> {
        let parted: Vec<Vec<f32>> = ids
            .into_iter()
            .filter_map(|id| match self.matrix.vector_of(id) {
                Some(vector) => self.parted(vector),
                None => self.parted(known.get(id)?),
            })
            .collect();
        let members: Vec<(f64, &[f32])> = parted.iter().map(|v| (1.0, v.as_slice())).collect();
        bookclerk_discover::axis_centroid(&members)
    }

    /// The vectors already known of the store books of `cards` that have
    /// none in the index, by work id, and the texts of those with none at
    /// all.
    async fn store_vectors(
        &self,
        asked: &Asked<'_>,
        cards: &BTreeMap<String, Recommendation>,
    ) -> (HashMap<String, Arc<Vec<f32>>>, BTreeMap<String, String>) {
        let texts: BTreeMap<String, String> = cards
            .iter()
            .filter(|(id, _)| self.matrix.vector_of(id).is_none())
            .map(|(id, card)| (id.clone(), card_text(card)))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        let distinct: BTreeSet<String> = texts.values().cloned().collect();
        let vectors = text_vectors(
            asked.state,
            asked.library,
            &self.space,
            distinct.into_iter().collect(),
        )
        .await;
        let mut known = HashMap::new();
        let mut unknown = BTreeMap::new();
        for (id, text) in texts {
            match vectors.get(&text) {
                Some(vector) => {
                    known.insert(id, Arc::clone(vector));
                }
                None => {
                    unknown.insert(id, text);
                }
            }
        }
        (known, unknown)
    }
}

/// Store books that may stand near those of `own`: what a store relates to
/// them, best first, then, when those are few, the ones most rated of
/// their first genre at the stores and in the languages they are sold in.
///
/// Best effort: a failed read gives none (logged), and the library's own
/// are still listed.
async fn store_works(asked: &Asked<'_>, own: &[String], known: &KnownFor) -> Vec<String> {
    let library = asked.library;
    let failed = |err: LibraryError| asked.failed(&err);
    let read = async {
        let listings: Vec<String> = library
            .pool_listings_of_works(own)
            .await
            .map_err(failed)?
            .into_values()
            .flatten()
            .collect();
        let since = chrono::Utc::now() - bookclerk_discover::RELATED_MAX_AGE;
        let related = library
            .listing_relations_from(&listings, RelationKind::Related, since)
            .await
            .map_err(failed)?;
        // The first of each list, then the second of each: no book's list
        // fills the answer alone.
        let lists: Vec<Vec<String>> = related.into_values().collect();
        let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
        let mut named: Vec<String> = (0..longest)
            .flat_map(|at| lists.iter().filter_map(move |list| list.get(at)))
            .cloned()
            .collect();
        if asked.scope.is_none() {
            // With a scope, what is hidden must not use up the places.
            named.truncate(MAX_STORE_WORKS * 2);
        }
        let of = library.work_by_listing(&named).await.map_err(failed)?;
        let mut seen = BTreeSet::new();
        let related: Vec<String> = named
            .iter()
            .filter_map(|listing| of.get(listing))
            .filter(|work| seen.insert((*work).clone()))
            .cloned()
            .collect();
        let mut works = asked.without_hidden(related).await?;
        let genre = known.genres.first().and_then(|genre| genre.id.as_deref());
        if let Some(genre) = genre.filter(|_| works.len() < FEW_STORE_WORKS) {
            let sold = library.catalog_listings(&listings).await.map_err(failed)?;
            let language =
                |text: Option<&str>| text.and_then(bookclerk_discover::normalize_language);
            let languages: BTreeSet<String> = sold
                .iter()
                .filter_map(|listing| language(listing.detail.language.as_deref()))
                .collect();
            let stores: BTreeSet<(String, String)> = sold
                .into_iter()
                .map(|listing| (listing.plugin_key, listing.marketplace))
                .collect();
            let mut filed_there: Vec<String> = Vec::new();
            for (plugin, marketplace) in stores {
                let filed = library
                    .pooled_genre_listings(&plugin, &marketplace, genre, GENRE_READ)
                    .await
                    .map_err(failed)?;
                filed_there.extend(
                    filed
                        .into_iter()
                        .filter(|listing| {
                            language(listing.language.as_deref()).is_none_or(|code| {
                                languages.is_empty() || languages.contains(&code)
                            })
                        })
                        .filter_map(|listing| listing.work_id)
                        .filter(|work| seen.insert(work.clone())),
                );
            }
            works.extend(asked.without_hidden(filed_there).await?);
        }
        works.truncate(MAX_STORE_WORKS);
        Ok::<_, WorksError>(works)
    };
    read.await.unwrap_or_else(|_| {
        // The read that failed has logged why.
        tracing::warn!(
            route = asked.route,
            "listed without the store books near the page"
        );
        Vec::new()
    })
}

/// A series or person measured against the one asked about.
struct Measured {
    /// The series or person.
    entity: EntityRef,
    /// Every book of it, in the order its covers are shown.
    works: Vec<String>,
    /// How alike the two are; `None` until a book of it has a vector.
    alike: Option<f32>,
}

/// The series or people whose books are to be read and measured: those
/// with books nearest to `target` from the library, and those the store
/// books `store` name first. Only books the caller may see are looked at.
async fn shortlist(
    asked: &Asked<'_>,
    measure: &Measure,
    target: &[f32],
    entity: &EntityRef,
    own: &BTreeSet<String>,
    store: &[String],
) -> Result<Vec<Measured>, WorksError> {
    let near: Vec<String> = measure
        .matrix
        .ranked(target, None)
        .into_iter()
        .map(|scored| scored.work_id)
        .filter(|id| !own.contains(id) && measure.sees(id))
        .take(NEAR_WORKS)
        .collect();
    let mut chosen: Vec<EntityRef> = Vec::new();
    for works in [near.as_slice(), store] {
        let place: HashMap<&str, usize> = works
            .iter()
            .enumerate()
            .map(|(at, id)| (id.as_str(), at))
            .collect();
        let mut found: Vec<(usize, EntityRef)> = asked
            .kind
            .of_works(asked.library, works)
            .await
            .map_err(|err| asked.failed(&err))?
            .into_iter()
            .filter(|group| group.entity.id != entity.id && asked.shows(&group.entity))
            .filter(|group| !chosen.iter().any(|kept| kept.id == group.entity.id))
            .filter(|group| !asked.kind.reads_as_one(&group.entity, entity))
            .filter_map(|group| {
                let nearest = group
                    .work_ids
                    .iter()
                    .filter_map(|id| place.get(id.as_str()))
                    .min()?;
                Some((*nearest, group.entity))
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
        chosen.extend(
            found
                .into_iter()
                .take(MEASURED_EACH)
                .map(|(_, entity)| entity),
        );
    }
    let ids: Vec<String> = chosen.iter().map(|entity| entity.id.clone()).collect();
    let mut works_of = asked
        .kind
        .works_of(asked.library, &ids)
        .await
        .map_err(|err| asked.failed(&err))?;
    Ok(chosen
        .into_iter()
        .filter_map(|entity| {
            let mut works = works_of.remove(&entity.id)?;
            if let Kind::Person(_) = asked.kind {
                // The library's own first; the sort keeps the rest as is.
                works.sort_by_key(|id| measure.matrix.vector_of(id).is_none());
            }
            Some(Measured {
                entity,
                works,
                alike: None,
            })
        })
        .collect())
}

/// The page others are compared with.
struct Page<'a> {
    /// The series or person.
    entity: &'a EntityRef,
    /// Every book of it.
    works: BTreeSet<String>,
    /// The visible ones it is measured by ([`own_sample`]).
    sample: &'a [String],
    /// What the caller may see of its books.
    seen: &'a ScopedWorks,
    /// What it is known for.
    known: &'a KnownFor,
}

impl Page<'_> {
    /// Its books the caller may see.
    fn sees(&self) -> impl Iterator<Item = &str> {
        self.seen
            .held
            .iter()
            .map(|row| row.work_id.as_str())
            .chain(self.seen.cards.keys().map(String::as_str))
    }
}

/// The books a page is measured by and known for: at most
/// [`MAX_OWN_WORKS`] of `visible`, in its order. When there are more, the
/// ones the library holds go before those only stores have, so a narrator
/// of hundreds of books is told by the ones on the shelf.
fn own_sample(visible: Vec<String>, held: &BTreeSet<&str>) -> Vec<String> {
    if visible.len() <= MAX_OWN_WORKS {
        return visible;
    }
    let (mut sample, others): (Vec<String>, Vec<String>) = visible
        .into_iter()
        .partition(|id| held.contains(id.as_str()));
    sample.extend(others);
    sample.truncate(MAX_OWN_WORKS);
    sample
}

/// Lists what is most like `page`.
///
/// One that shares half of its books or more with the page is left out: a
/// second listing of a series, or someone who mostly writes with them, is
/// the page's own books again.
///
/// # Returns
///
/// The list, closest first, and whether store books are still being
/// embedded for it.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn similar(
    asked: &Asked<'_>,
    measure: &Measure,
    page: &Page<'_>,
) -> Result<(Vec<SimilarEntityJson>, bool), WorksError> {
    let cards = page
        .sample
        .iter()
        .filter_map(|id| Some((id.clone(), page.seen.cards.get(id)?.clone())))
        .collect();
    let (vectors, unread) = measure.store_vectors(asked, &cards).await;
    let Some(target) = measure.centre(page.sample, &vectors) else {
        let texts = unread.into_values().take(MAX_EMBEDDED).collect();
        let pending = in_background(asked, measure, texts).await;
        return Ok((Vec::new(), pending));
    };
    let store = store_works(asked, page.sample, page.known).await;
    let mut measured = shortlist(asked, measure, &target, page.entity, &page.works, &store).await?;
    // With a scope every book is looked at, so that hidden ones do not take
    // the places of those the caller may see.
    let most = match asked.scope {
        Some(_) => usize::MAX,
        None => MEASURED_WORKS,
    };
    let read: BTreeSet<String> = measured
        .iter()
        .flat_map(|one| {
            let others = one.works.iter().filter(|id| !page.works.contains(*id));
            others.take(most)
        })
        .cloned()
        .collect();
    let seen = asked.visible(&read.into_iter().collect::<Vec<_>>()).await?;
    let visible: BTreeSet<&str> = seen
        .held
        .iter()
        .map(|row| row.work_id.as_str())
        .chain(seen.cards.keys().map(String::as_str))
        .collect();
    let own_seen: BTreeSet<&str> = page.sees().collect();
    measured.retain(|one| {
        let shared = one
            .works
            .iter()
            .filter(|id| own_seen.contains(id.as_str()))
            .count();
        let others = one
            .works
            .iter()
            .filter(|id| !page.works.contains(*id))
            .filter(|id| asked.scope.is_none() || visible.contains(id.as_str()))
            .count();
        shared < others
    });
    let theirs_of = |one: &Measured| -> Vec<String> {
        one.works
            .iter()
            .filter(|id| !page.works.contains(*id))
            .take(most)
            .filter(|id| visible.contains(id.as_str()))
            .take(MEASURED_WORKS)
            .cloned()
            .collect()
    };
    let sampled: BTreeSet<String> = measured.iter().flat_map(&theirs_of).collect();
    let cards = seen
        .cards
        .iter()
        .filter(|(id, _)| sampled.contains(*id))
        .map(|(id, card)| (id.clone(), card.clone()))
        .collect();
    let (vectors, unread) = measure.store_vectors(asked, &cards).await;
    let mut to_embed: Vec<String> = Vec::new();
    for one in &mut measured {
        let theirs = theirs_of(one);
        one.alike = measure
            .centre(&theirs, &vectors)
            .map(|centre| bookclerk_discover::cosine(&centre, &target));
        if one.alike.is_none() {
            // One book says where to look; the others follow at later reads.
            to_embed.extend(theirs.iter().find_map(|id| unread.get(id)).cloned());
        }
    }
    to_embed.truncate(MAX_EMBEDDED);
    let pending = in_background(asked, measure, to_embed).await;
    measured.retain(|one| {
        one.alike
            .is_some_and(|alike| alike >= measure.least_alike())
    });
    measured.sort_by(|a, b| {
        b.alike
            .unwrap_or_default()
            .total_cmp(&a.alike.unwrap_or_default())
            .then_with(|| a.entity.id.cmp(&b.entity.id))
    });
    // Only now: a person's nearest entry may have been left out above, and
    // another entry of theirs stands for them then.
    let mut listed: Vec<Measured> = Vec::new();
    for one in measured {
        if listed.len() == MAX_SIMILAR {
            break;
        }
        if !listed
            .iter()
            .any(|kept| asked.kind.reads_as_one(&kept.entity, &one.entity))
        {
            listed.push(one);
        }
    }
    let similar = present(asked, listed, page.known).await?;
    Ok((similar, pending))
}

/// Has the model embed `texts`, which the answer being made does without.
///
/// # Returns
///
/// Whether asking again may list more: the model is still at work, or was
/// done so soon that this answer missed what it made. `false` when it
/// made nothing, so a model that fails is not asked for without end.
async fn in_background(asked: &Asked<'_>, measure: &Measure, texts: Vec<String>) -> bool {
    if texts.is_empty() {
        return false;
    }
    let space = &measure.space;
    embed_texts(asked.state, space.clone(), texts.clone(), LEAST_BUDGET).await
        || !text_vectors(asked.state, asked.library, space, texts)
            .await
            .is_empty()
}

/// `measured` as the page lists them, in their order.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn present(
    asked: &Asked<'_>,
    measured: Vec<Measured>,
    known: &KnownFor,
) -> Result<Vec<SimilarEntityJson>, WorksError> {
    let (state, library) = (asked.state, asked.library);
    let all: BTreeSet<String> = measured
        .iter()
        .flat_map(|one| &one.works)
        .cloned()
        .collect();
    let all: Vec<String> = all.into_iter().collect();
    let mut seen = asked.visible(&all).await?;
    let cards = seen.cards.values_mut().collect();
    match_cards(state, library, asked.taste, cards).await;
    let seen = seen;
    let held: BTreeSet<String> = seen.held.iter().map(|row| row.work_id.clone()).collect();
    let shown_of = |one: &Measured| -> Vec<String> {
        one.works
            .iter()
            .filter(|id| held.contains(*id) || seen.cards.contains_key(*id))
            .cloned()
            .collect()
    };
    let mut books: Vec<Vec<String>> = measured.iter().map(shown_of).collect();
    if let Kind::Person(_) = asked.kind {
        for works in &mut books {
            works.sort_by_key(|id| !held.contains(id));
        }
    }
    let covered: BTreeSet<&String> = books
        .iter()
        .flat_map(|works| works.iter().take(MAX_COVERS))
        .collect();
    let rows = seen
        .held
        .iter()
        .filter(|row| covered.contains(&row.work_id))
        .cloned()
        .collect();
    let mut covers: HashMap<String, SimilarCoverJson> =
        summaries(state, library, None, None, rows, asked.route)
            .await?
            .into_iter()
            .map(|work| {
                let cover = SimilarCoverJson {
                    cover_path: work.cover_path().map(str::to_string),
                    title: work.title,
                    work_id: work.id.clone(),
                };
                (work.id, cover)
            })
            .collect();
    for id in covered {
        if let Some(card) = seen.cards.get(id) {
            let cover_path = card
                .cover_url
                .as_deref()
                .and_then(|url| state.covers.path_for(url));
            covers.insert(
                id.clone(),
                SimilarCoverJson {
                    work_id: id.clone(),
                    title: card.title.clone(),
                    cover_path,
                },
            );
        }
    }
    let sampled: BTreeSet<String> = books
        .iter()
        .flat_map(|works| works.iter().take(MEASURED_WORKS))
        .cloned()
        .collect();
    let sampled: Vec<String> = sampled.into_iter().collect();
    let labels: HashMap<String, LabelledBook> = asked
        .labelled(&sampled, &seen)
        .await?
        .into_iter()
        .map(|book| (book.work_id().to_string(), book))
        .collect();
    let ids: Vec<String> = measured.iter().map(|one| one.entity.id.clone()).collect();
    let (authors, images) = match asked.kind {
        Kind::Series => {
            let people = library
                .people_of_works(&all, PersonRole::Author)
                .await
                .map_err(|err| asked.failed(&err))?;
            (people, HashMap::new())
        }
        Kind::Person(_) => {
            let images = library
                .person_pictures(&ids)
                .await
                .map_err(|err| asked.failed(&err))?;
            (Vec::new(), images)
        }
    };
    Ok(measured
        .into_iter()
        .zip(books)
        .filter(|(_, works)| !works.is_empty())
        .map(|(one, works)| {
            let labelled: Vec<&LabelledBook> = works
                .iter()
                .take(MEASURED_WORKS)
                .filter_map(|id| labels.get(id))
                .collect();
            SimilarEntityJson {
                authors: authors_of(asked.scope, &authors, &works),
                image_path: images
                    .get(&one.entity.id)
                    .and_then(|url| state.covers.path_for(url)),
                books: works.len(),
                held: works.iter().filter(|id| held.contains(*id)).count(),
                taste_match: average(works.iter().map(|id| match seen.cards.get(id) {
                    Some(card) => card.taste_match,
                    None => shown(asked.taste?.work_fit(id)),
                })),
                covers: works
                    .iter()
                    .take(MAX_COVERS)
                    .filter_map(|id| covers.get(id).cloned())
                    .collect(),
                shared: known.shared_with(&labelled, MAX_SHARED),
                id: one.entity.id,
                name: one.entity.name,
            }
        })
        .collect())
}

/// The authors of `works`, most of them first, without those the scope
/// hides by name.
fn authors_of(
    scope: Option<&WorkScope>,
    people: &[EntityWorks],
    works: &[String],
) -> Vec<EntityLinkJson> {
    let mut authors: Vec<(usize, &EntityRef)> = people
        .iter()
        .filter(|person| scope.is_none_or(|scope| !scope.hides_person(&person.entity.name)))
        .map(|person| {
            let books = person
                .work_ids
                .iter()
                .filter(|id| works.contains(id))
                .count();
            (books, &person.entity)
        })
        .filter(|(books, _)| *books > 0)
        .collect();
    // Already by name; a stable sort keeps that order among equal counts.
    authors.sort_by_key(|(books, _)| std::cmp::Reverse(*books));
    authors
        .into_iter()
        .map(|(_, person)| EntityLinkJson::from(person.clone()))
        .collect()
}

/// Every `n`th work the caller may see, up to [`BACKGROUND_WORKS`],
/// without `own`: the books what is known of a page is told from.
fn background(measure: &Measure, own: &BTreeSet<&String>) -> Vec<String> {
    let mut ids: Vec<&str> = measure
        .matrix
        .work_ids()
        .filter(|id| measure.sees(id))
        .collect();
    ids.sort_unstable();
    let step = ids.len().div_ceil(BACKGROUND_WORKS).max(1);
    ids.into_iter()
        .step_by(step)
        .map(str::to_string)
        .filter(|id| !own.contains(id))
        .collect()
}

/// Answers for the page of `entity`, whose books are `works`.
///
/// # Errors
///
/// A 404 when the caller's scope hides it, a 500 when the library cannot
/// be read.
async fn answer(
    asked: &Asked<'_>,
    entity: &EntityRef,
    works: &[String],
    what: &str,
) -> Result<SimilarEntitiesJson, WorksError> {
    if asked
        .scope
        .is_some_and(|scope| asked.kind.hidden_by(scope, &entity.name))
    {
        return Err(not_found(what));
    }
    let own = asked.visible(works).await?;
    if own.all_hidden() {
        return Err(not_found(what));
    }
    let held: BTreeSet<&str> = own.held.iter().map(|row| row.work_id.as_str()).collect();
    let own_ids = own_sample(own.ids_in(works), &held);
    let standing = Standing::read(asked.state, asked.library, asked.route).await?;
    let state = standing.similar();
    let measure = match state {
        MeaningState::Ready => {
            let space = standing.reading;
            let matrix = matrix(asked.state, asked.library, &space, asked.route).await?;
            let ids: Vec<String> = matrix.work_ids().map(str::to_string).collect();
            let visible = asked.visible_ids(&ids).await?;
            let mean =
                matrix.mean(|id| visible.as_ref().is_none_or(|visible| visible.contains(id)));
            Some(Measure {
                mean,
                visible,
                matrix,
                space,
            })
        }
        MeaningState::NoModel | MeaningState::Embedding => None,
    };
    let own_books = asked.labelled(&own_ids, &own).await?;
    let others = match &measure {
        Some(measure) => {
            let ids = background(measure, &own_ids.iter().collect());
            asked
                .library
                .works_by_ids(&ids)
                .await
                .map_err(|err| asked.failed(&err))?
                .values()
                .map(of_record)
                .collect()
        }
        None => Vec::new(),
    };
    let series = asked
        .library
        .series_of_works(&own_ids, None)
        .await
        .map_err(|err| asked.failed(&err))?;
    let names: Vec<&str> = std::iter::once(entity.name.as_str())
        .chain(series.iter().map(|series| series.entity.name.as_str()))
        .collect();
    let known_for = bookclerk_discover::known_for(&own_books, &others, &names);
    let (similar, pending) = match &measure {
        Some(measure) => {
            let page = Page {
                entity,
                works: works.iter().cloned().collect(),
                sample: &own_ids,
                seen: &own,
                known: &known_for,
            };
            similar(asked, measure, &page).await?
        }
        None => (Vec::new(), false),
    };
    Ok(SimilarEntitiesJson {
        role: None,
        known_for,
        state,
        pending,
        similar,
    })
}

/// Lists the series most like one, and what it is known for.
///
/// Two series are alike when their books are, taken together, as the
/// library's embedding model reads them. The library's own series and
/// those of store books are listed together, closest first, each with the
/// genres and themes both are known for. Only books inside the caller's
/// scope count, and a series is never compared by name.
///
/// Slower than the series' own page, so ask for it after the page is
/// shown.
#[utoipa::path(
    get,
    path = "/api/series/{id}/similar",
    params(
        ("id" = String, Path, description = "The series' id; an id a merge retired reads the series it merged into."),
    ),
    responses(
        (status = 200, description = "What it is known for, and the similar series or why there are none.", body = SimilarEntitiesJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such series, or the caller's scope hides it.", body = ErrorMessage, example = json!({"error": "series not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_similar_series(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SimilarEntitiesJson>, WorksError> {
    const ROUTE: &str = "GET /api/series/{id}/similar";
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let failed = |err: LibraryError| read_failed(ROUTE, &err);
    let Some(series) = library.resolve_series(&id).await.map_err(failed)? else {
        return Err(not_found("series"));
    };
    let works = library
        .works_of_series(std::slice::from_ref(&series.id))
        .await
        .map_err(failed)?
        .remove(&series.id)
        .unwrap_or_default();
    let taste = taste_in_scope(&state, &library, &headers, scope.as_ref(), ROUTE).await;
    let asked = Asked {
        state: &state,
        library: &library,
        scope: scope.as_ref(),
        taste: taste.as_deref(),
        kind: Kind::Series,
        route: ROUTE,
    };
    Ok(Json(answer(&asked, &series, &works, "series").await?))
}

/// The role a person is compared in, and their works in it.
///
/// Someone who mostly writes is measured by what they wrote, so a few books
/// read for others do not move them. Only what the caller sees counts:
/// books their scope hides would otherwise pick a role with nothing in it
/// to show.
///
/// # Arguments
///
/// * `works` - Everything the person is credited on, with their roles.
/// * `visible` - Which of them the caller may see; `None` for all.
fn compared_works(
    works: BTreeMap<String, BTreeSet<PersonRole>>,
    visible: Option<&BTreeSet<String>>,
) -> (PersonRole, Vec<String>) {
    let seen = |work: &str| visible.is_none_or(|visible| visible.contains(work));
    // With all of them hidden the page is refused, whichever role is named.
    let none_seen = !works.keys().any(|work| seen(work));
    let role = main_role(
        works
            .iter()
            .filter(|(work, _)| none_seen || seen(work))
            .map(|(_, roles)| roles),
    );
    let works = works
        .into_iter()
        .filter(|(_, roles)| roles.contains(&role))
        .map(|(work, _)| work)
        .collect();
    (role, works)
}

/// Lists the people most like one, and what their books are known for.
///
/// Two people are alike when the books they wrote are, taken together, as
/// the library's embedding model reads them. Someone with more books read
/// than written is measured by the ones they read, against other
/// narrators; `role` says which, and what they are known for is told from
/// the same books. Someone most of
/// whose books are also this person's is left out. Otherwise as
/// `GET /api/series/{id}/similar`.
#[utoipa::path(
    get,
    path = "/api/contributors/{id}/similar",
    params(
        ("id" = String, Path, description = "The person's id; an id a merge retired reads the person it merged into."),
    ),
    responses(
        (status = 200, description = "What their books are known for, and the similar people or why there are none.", body = SimilarEntitiesJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such person, or the caller's scope hides them.", body = ErrorMessage, example = json!({"error": "person not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_similar_people(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SimilarEntitiesJson>, WorksError> {
    const ROUTE: &str = "GET /api/contributors/{id}/similar";
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let failed = |err: LibraryError| read_failed(ROUTE, &err);
    let Some(page) = library.person_page_rows(&id).await.map_err(failed)? else {
        return Err(not_found("person"));
    };
    let ids = page.work_ids();
    let person = page.person;
    let taste = taste_in_scope(&state, &library, &headers, scope.as_ref(), ROUTE).await;
    let mut asked = Asked {
        state: &state,
        library: &library,
        scope: scope.as_ref(),
        taste: taste.as_deref(),
        kind: Kind::Person(PersonRole::Author),
        route: ROUTE,
    };
    let visible = asked.visible_ids(&ids).await?;
    let (role, works) = compared_works(page.works, visible.as_ref());
    asked.kind = Kind::Person(role);
    let mut found = answer(&asked, &person, &works, "person").await?;
    found.role = Some(role.into());
    Ok(Json(found))
}

#[cfg(test)]
#[path = "similar_entities_tests.rs"]
mod tests;
