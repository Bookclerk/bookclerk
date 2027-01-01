//! Reads the models of many top-level works at once, for the page index
//! and the works search index.
//!
//! A work's page index row, its filter values and its search document are
//! derived from its editions, listings, holdings, acquire rows, credits and
//! series. Reading those one work at a time costs about twenty round trips
//! to the database plugin per work, which made a rebuild of a 10,000-work
//! library take minutes (#1001). `LibraryStore::work_models` reads them for
//! a whole set of works in a fixed number of chunked lookups, so a page of
//! works costs about as many round trips as one work did.

use std::collections::{BTreeSet, HashMap, HashSet};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::library_index::{counted_listings, WorkRowInputs};
use super::library_model::{find_chunked, find_chunked_paged};
use super::work_search::WorkNames;
use super::LibraryStore;
use crate::entities::{
    contributors, credits, edition_acquisitions, edition_files, editions, expressions, holdings,
    series, series_entries, store_listings, work_tags, works,
};
use crate::error::Result;
use crate::{ExpressionKind, WorkKind};

/// Credit target kinds the derived rows read.
const CREDIT_TARGET_KINDS: [&str; 3] = ["work", "expression", "edition"];

/// Credit roles the derived rows read.
const CREDIT_ROLES: [&str; 4] = ["author", "host", "narrator", "publisher"];

/// What one top-level work's derived rows are built from.
#[derive(Debug, Clone, Default)]
pub struct WorkModel {
    /// The work's editions, listings, holdings, first authors and series.
    pub inputs: WorkRowInputs,
    /// Every author, series and publisher name of the work, and the
    /// narrators of the recordings held.
    pub names: WorkNames,
    /// Positions in every series shown for the work, including those
    /// beyond the first series displayed in its page row.
    pub series_positions: BTreeSet<String>,
    /// Languages supplied for the editions' expressions, by expression id.
    /// Search counts one only through an edition it trusts.
    pub expression_languages: HashMap<String, String>,
}

/// The credits read for a batch, by `(target kind, target id, role)`, each
/// list in billing order (position, then contributor id).
type CreditIndex = HashMap<(String, String, String), Vec<credits::Model>>;

/// Adds each comma-separated, trimmed, non-empty name in `text` to `out`.
fn add_names(out: &mut BTreeSet<String>, text: Option<&str>) {
    for name in text.unwrap_or_default().split(',') {
        let name = name.trim();
        if !name.is_empty() {
            out.insert(name.to_string());
        }
    }
}

/// The role a work's authors are credited in: `host` for a podcast,
/// `author` otherwise.
fn author_role(work: &works::Model) -> &'static str {
    if work.kind == WorkKind::Podcast.as_str() {
        "host"
    } else {
        "author"
    }
}

/// Builds one work's [`WorkModel`] from the rows a batch read.
struct Assembler<'a> {
    /// Editions by the top-level work they belong to, each list in id order.
    editions_of: HashMap<&'a str, Vec<&'a editions::Model>>,
    /// The expressions of this batch's editions, by expression id.
    expressions: HashMap<&'a str, &'a expressions::Model>,
    /// Listings by edition id, each list in id order.
    listings_of: HashMap<&'a str, Vec<&'a store_listings::Model>>,
    /// Holdings by listing id, each list in id order.
    holdings_of: HashMap<&'a str, Vec<&'a holdings::Model>>,
    /// Acquire rows by edition id.
    acquisitions_of: HashMap<&'a str, Vec<&'a edition_acquisitions::Model>>,
    /// Credits by target and role.
    credits: CreditIndex,
    /// Contributors by id.
    people: HashMap<&'a str, &'a contributors::Model>,
    /// Series entries by work id, each list in series id order.
    entries_of: HashMap<&'a str, Vec<&'a series_entries::Model>>,
    /// Series names by series id.
    series_names: HashMap<&'a str, &'a str>,
    /// Library tags by work id, each list in key order, one per key.
    tags_of: HashMap<&'a str, Vec<&'a str>>,
    /// Storage keys of the files of each edition (by edition id), read
    /// only when the library defines collections.
    file_keys_of: HashMap<&'a str, Vec<&'a str>>,
    /// The library's collections.
    collections: &'a crate::config_documents::LibraryCollections,
}

impl Assembler<'_> {
    /// The credits of one target in one role, in billing order.
    fn credits(&self, kind: &str, id: &str, role: &str) -> &[credits::Model] {
        self.credits
            .get(&(kind.to_string(), id.to_string(), role.to_string()))
            .map_or(&[], Vec::as_slice)
    }

    /// Names of the contributors credited in `role` on any of `targets`.
    fn credited_names<'t>(
        &self,
        targets: impl IntoIterator<Item = (&'t str, &'t str)>,
        role: &str,
        out: &mut BTreeSet<String>,
    ) {
        for (kind, id) in targets {
            for credit in self.credits(kind, id, role) {
                if let Some(person) = self.people.get(credit.contributor_id.as_str()) {
                    out.insert(person.name.clone());
                }
            }
        }
    }

    /// The work's authors (hosts for a podcast) in billing order, and the
    /// first one's sort name: the work's own credits, or without any, the
    /// first edition's (by id) that has some.
    fn authors(
        &self,
        work: &works::Model,
        editions: &[editions::Model],
    ) -> (Vec<String>, Option<String>) {
        let role = author_role(work);
        let targets = std::iter::once(("work", work.id.as_str()))
            .chain(editions.iter().map(|e| ("edition", e.id.as_str())));
        for (kind, id) in targets {
            let credits = self.credits(kind, id, role);
            if credits.is_empty() {
                continue;
            }
            let ordered: Vec<&contributors::Model> = credits
                .iter()
                .filter_map(|c| self.people.get(c.contributor_id.as_str()).copied())
                .collect();
            let first = ordered.first().map(|c| c.sort_name.clone());
            return (ordered.into_iter().map(|c| c.name.clone()).collect(), first);
        }
        (Vec::new(), None)
    }

    /// The editions of the recordings the library holds: each edition whose
    /// expression has an edition with a holding.
    /// All of `editions` when it holds none of them.
    fn held_recordings<'e>(&self, editions: &'e [editions::Model]) -> Vec<&'e editions::Model> {
        let held: BTreeSet<&str> = editions
            .iter()
            .filter(|e| {
                self.listings_of
                    .get(e.id.as_str())
                    .into_iter()
                    .flatten()
                    .any(|l| self.holdings_of.contains_key(l.id.as_str()))
            })
            .map(|e| e.expression_id.as_str())
            .collect();
        editions
            .iter()
            .filter(|e| held.is_empty() || held.contains(e.expression_id.as_str()))
            .collect()
    }

    /// The collections any file of `editions` is in.
    fn collections_of(&self, editions: &[editions::Model]) -> Vec<String> {
        if self.collections.collections.is_empty() {
            return Vec::new();
        }
        let keys: Vec<&str> = editions
            .iter()
            .flat_map(|e| self.file_keys_of.get(e.id.as_str()).into_iter().flatten())
            .copied()
            .collect();
        self.collections
            .names_for_keys(keys.iter().copied())
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    /// Builds the model of `work`.
    fn model(&self, work: &works::Model) -> WorkModel {
        let editions: Vec<editions::Model> = self
            .editions_of
            .get(work.id.as_str())
            .map(|list| list.iter().map(|e| (*e).clone()).collect())
            .unwrap_or_default();
        let mut listings: Vec<store_listings::Model> = editions
            .iter()
            .flat_map(|e| self.listings_of.get(e.id.as_str()).into_iter().flatten())
            .map(|l| (*l).clone())
            .collect();
        listings.sort_by(|a, b| a.id.cmp(&b.id));
        let listing_editions: HashMap<String, String> = listings
            .iter()
            .map(|l| (l.id.clone(), l.edition_id.clone()))
            .collect();
        let mut holdings: Vec<holdings::Model> = listings
            .iter()
            .flat_map(|l| self.holdings_of.get(l.id.as_str()).into_iter().flatten())
            .map(|h| (*h).clone())
            .collect();
        holdings.sort_by(|a, b| a.id.cmp(&b.id));
        let acquisitions: Vec<edition_acquisitions::Model> = editions
            .iter()
            .flat_map(|e| {
                self.acquisitions_of
                    .get(e.id.as_str())
                    .into_iter()
                    .flatten()
            })
            .map(|a| (*a).clone())
            .collect();
        let (authors, first_author_sort) = self.authors(work, &editions);
        let entries = self
            .entries_of
            .get(work.id.as_str())
            .map_or(&[][..], Vec::as_slice);
        let series = entries.first().and_then(|entry| {
            self.series_names
                .get(entry.series_id.as_str())
                .map(|name| ((*name).to_string(), entry.position.clone()))
        });

        let mut names = WorkNames::default();
        // The narrators are those of the recordings the library holds: a
        // store also lists the work's other recordings, such as a
        // translation, whose narrators nobody here can listen to.
        let read_aloud = self.held_recordings(&editions);
        let narrator_targets = read_aloud.iter().map(|e| ("edition", e.id.as_str())).chain(
            read_aloud
                .iter()
                .map(|e| ("expression", e.expression_id.as_str())),
        );
        self.credited_names(narrator_targets, "narrator", &mut names.narrators);
        let author_targets = std::iter::once(("work", work.id.as_str()))
            .chain(editions.iter().map(|e| ("edition", e.id.as_str())));
        self.credited_names(author_targets, author_role(work), &mut names.authors);
        self.credited_names(
            editions.iter().map(|e| ("edition", e.id.as_str())),
            "publisher",
            &mut names.publishers,
        );
        let mut series_positions = BTreeSet::new();
        for entry in entries {
            if let Some(name) = self.series_names.get(entry.series_id.as_str()) {
                names.series.insert((*name).to_string());
                series_positions.extend(entry.position.clone());
            }
        }
        for listing in counted_listings(work, &listings) {
            add_names(&mut names.authors, listing.authors.as_deref());
            if read_aloud.iter().any(|e| e.id == listing.edition_id) {
                add_names(&mut names.narrators, listing.narrators.as_deref());
            }
            if let Some(name) = listing.publisher.as_deref().map(str::trim) {
                if !name.is_empty() {
                    names.publishers.insert(name.to_string());
                }
            }
            if let Some(name) = listing.series.as_deref().map(str::trim) {
                // A translation's series is not the original's.
                if !name.is_empty() && read_aloud.iter().any(|e| e.id == listing.edition_id) {
                    names.series.insert(name.to_string());
                }
            }
        }

        let collections = self.collections_of(&editions);
        let mut expression_kinds = HashMap::new();
        let mut expression_languages = HashMap::new();
        for edition in &editions {
            let Some(expression) = self.expressions.get(edition.expression_id.as_str()) else {
                continue;
            };
            if let Some(kind) = ExpressionKind::parse(&expression.kind) {
                expression_kinds.insert(expression.id.clone(), kind);
            }
            if let Some(language) = &expression.language {
                expression_languages.insert(expression.id.clone(), language.clone());
            }
        }
        WorkModel {
            inputs: WorkRowInputs {
                work: Some(work.clone()),
                editions,
                expression_kinds,
                listing_editions,
                listings,
                holdings,
                authors,
                first_author_sort,
                series,
                acquisitions,
                tags: self
                    .tags_of
                    .get(work.id.as_str())
                    .map(|list| list.iter().map(|t| (*t).to_string()).collect())
                    .unwrap_or_default(),
                collections,
            },
            names,
            series_positions,
            expression_languages,
        }
    }
}

impl LibraryStore {
    /// Reads the models of `work_ids` (top-level works) in chunked lookups:
    /// a few statements per kind of row for the whole set, not per work.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Top-level works (a podcast's show, not its episodes).
    ///
    /// # Returns
    ///
    /// Each work's model by id. A work that is gone is left out; a show's
    /// model covers its episodes' editions.
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] when a read fails.
    pub(crate) async fn work_models(
        &self,
        work_ids: &[String],
    ) -> Result<HashMap<String, WorkModel>> {
        let ids: Vec<String> = work_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut found = find_chunked::<works::Entity, _>(self, &ids, |part| {
            works::Entity::find().filter(works::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        // The row derives genres from the work's categories.
        self.complete_work_texts(&mut found).await?;
        let top_ids: Vec<String> = found.iter().map(|w| w.id.clone()).collect();
        let episodes =
            find_chunked_paged::<works::Entity, _>(self, &top_ids, &[works::Column::Id], |part| {
                works::Entity::find()
                    .filter(works::Column::ParentWorkId.is_in(part.iter().cloned()))
            })
            .await?;
        // Each work, episode or not, to the top-level work its rows count for.
        let mut top_of: HashMap<String, String> =
            top_ids.iter().map(|id| (id.clone(), id.clone())).collect();
        for episode in &episodes {
            if let Some(parent) = &episode.parent_work_id {
                top_of.insert(episode.id.clone(), parent.clone());
            }
        }
        let all_work_ids: Vec<String> = top_of.keys().cloned().collect();
        let expressions = find_chunked_paged::<expressions::Entity, _>(
            self,
            &all_work_ids,
            &[expressions::Column::Id],
            |part| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let expressions_by_id: HashMap<&str, &expressions::Model> = expressions
            .iter()
            .map(|x| (x.id.as_str(), x))
            .collect();
        let expression_ids: Vec<String> = expressions.iter().map(|x| x.id.clone()).collect();
        let editions = find_chunked_paged::<editions::Entity, _>(
            self,
            &expression_ids,
            &[editions::Column::Id],
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let edition_ids: Vec<String> = editions.iter().map(|e| e.id.clone()).collect();
        let listings = find_chunked_paged::<store_listings::Entity, _>(
            self,
            &edition_ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let listing_ids: Vec<String> = listings.iter().map(|l| l.id.clone()).collect();
        let holdings = find_chunked_paged::<holdings::Entity, _>(
            self,
            &listing_ids,
            &[holdings::Column::Id],
            |part| {
                holdings::Entity::find()
                    .filter(holdings::Column::ListingId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let acquisitions =
            find_chunked::<edition_acquisitions::Entity, _>(self, &edition_ids, |part| {
                edition_acquisitions::Entity::find()
                    .filter(edition_acquisitions::Column::EditionId.is_in(part.iter().cloned()))
            })
            .await?;
        // One credit lookup for every target the rows read: the works, the
        // editions and the editions' expressions.
        let mut targets: BTreeSet<String> = top_ids.iter().cloned().collect();
        targets.extend(edition_ids.iter().cloned());
        targets.extend(editions.iter().map(|e| e.expression_id.clone()));
        let targets: Vec<String> = targets.into_iter().collect();
        let mut credit_rows = find_chunked_paged::<credits::Entity, _>(
            self,
            &targets,
            &[
                credits::Column::TargetKind,
                credits::Column::TargetId,
                credits::Column::ContributorId,
                credits::Column::Role,
            ],
            |part| {
                credits::Entity::find()
                    .filter(credits::Column::TargetKind.is_in(CREDIT_TARGET_KINDS))
                    .filter(credits::Column::TargetId.is_in(part.iter().cloned()))
                    .filter(credits::Column::Role.is_in(CREDIT_ROLES))
            },
        )
        .await?;
        credit_rows.sort_by(|a, b| {
            (a.position, a.contributor_id.as_str()).cmp(&(b.position, b.contributor_id.as_str()))
        });
        let people_ids: Vec<String> = credit_rows
            .iter()
            .map(|c| c.contributor_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let people = find_chunked::<contributors::Entity, _>(self, &people_ids, |part| {
            contributors::Entity::find()
                .filter(contributors::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        let entries = self.series_entries_of(&top_ids).await?;
        let series_ids: Vec<String> = entries
            .iter()
            .map(|e| e.series_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let series_rows = find_chunked::<series::Entity, _>(self, &series_ids, |part| {
            series::Entity::find().filter(series::Column::Id.is_in(part.iter().cloned()))
        })
        .await?;
        // Collection membership comes from the editions' file keys, read
        // only when the library defines any collection.
        let collections = crate::config_documents::library_collections(self).await?;
        let file_rows = if collections.collections.is_empty() {
            Vec::new()
        } else {
            find_chunked_paged::<edition_files::Entity, _>(
                self,
                &edition_ids,
                &[
                    edition_files::Column::OwnerId,
                    edition_files::Column::Destination,
                    edition_files::Column::StorageKey,
                ],
                |part| {
                    edition_files::Entity::find()
                        .filter(edition_files::Column::OwnerKind.eq("edition"))
                        .filter(edition_files::Column::OwnerId.is_in(part.iter().cloned()))
                },
            )
            .await?
        };
        let tag_rows = find_chunked_paged::<work_tags::Entity, _>(
            self,
            &top_ids,
            &[
                work_tags::Column::WorkId,
                work_tags::Column::Key,
                work_tags::Column::Source,
            ],
            |part| {
                work_tags::Entity::find()
                    .filter(work_tags::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?;

        let mut assembler = Assembler {
            editions_of: HashMap::new(),
            expressions: expressions_by_id,
            listings_of: HashMap::new(),
            holdings_of: HashMap::new(),
            acquisitions_of: HashMap::new(),
            credits: HashMap::new(),
            people: people.iter().map(|p| (p.id.as_str(), p)).collect(),
            entries_of: HashMap::new(),
            series_names: series_rows
                .iter()
                .map(|s| (s.id.as_str(), s.name.as_str()))
                .collect(),
            tags_of: HashMap::new(),
            file_keys_of: HashMap::new(),
            collections: &collections,
        };
        for file in &file_rows {
            assembler
                .file_keys_of
                .entry(file.owner_id.as_str())
                .or_default()
                .push(file.storage_key.as_str());
        }
        for edition in &editions {
            let top = assembler.expressions
                .get(edition.expression_id.as_str())
                .and_then(|expression| top_of.get(&expression.work_id));
            if let Some(top) = top {
                assembler
                    .editions_of
                    .entry(top.as_str())
                    .or_default()
                    .push(edition);
            }
        }
        for listing in &listings {
            assembler
                .listings_of
                .entry(listing.edition_id.as_str())
                .or_default()
                .push(listing);
        }
        for holding in &holdings {
            assembler
                .holdings_of
                .entry(holding.listing_id.as_str())
                .or_default()
                .push(holding);
        }
        for acquisition in &acquisitions {
            assembler
                .acquisitions_of
                .entry(acquisition.edition_id.as_str())
                .or_default()
                .push(acquisition);
        }
        for credit in credit_rows {
            assembler
                .credits
                .entry((
                    credit.target_kind.clone(),
                    credit.target_id.clone(),
                    credit.role.clone(),
                ))
                .or_default()
                .push(credit);
        }
        for entry in &entries {
            assembler
                .entries_of
                .entry(entry.work_id.as_str())
                .or_default()
                .push(entry);
        }
        for tag in &tag_rows {
            let list = assembler.tags_of.entry(tag.work_id.as_str()).or_default();
            // Rows come in key order, so a key two sources share is adjacent;
            // the first spelling stands.
            let last_key = list
                .last()
                .map(|v| crate::store::library_index::facet_key(v));
            if last_key.as_deref() != Some(tag.key.as_str()) {
                list.push(tag.value.as_str());
            }
        }
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        Ok(found
            .iter()
            .filter(|w| wanted.contains(w.id.as_str()))
            .map(|work| (work.id.clone(), assembler.model(work)))
            .collect())
    }
}
