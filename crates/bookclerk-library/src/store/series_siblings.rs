//! The other books of a listing's series at the same store, read from the
//! pool alone: one of the edges Discover's ranking draws candidates from
//! without asking the store (see `docs/internals/discovery.md`, *Edges
//! from the pool*).
//!
//! A sibling is a listing of the same store whose work shares a series with
//! the listing's work, in the same track: the same expression kind and
//! language, so a narrated run does not draw the dramatized one.

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::entity_pages::SeriesEntryRow;
use super::library_model::find_chunked_paged;
use super::series_books::{entries_by_work, sort_entries};
use super::LibraryStore;
use crate::entities::{editions, expressions, series_entries, store_listings};
use crate::error::Result;

/// The track a recording belongs to: its expression kind and language.
type Track = (String, Option<String>);

impl LibraryStore {
    /// For each of `listing_ids`, the listings of `plugin_key` in the same
    /// marketplace whose works share a series with its work, in the same
    /// track, in series order.
    ///
    /// # Arguments
    ///
    /// * `listing_ids` - Pool listings (`store_listings.id`).
    /// * `plugin_key` - The store whose listings are wanted.
    /// * `limit` - Most siblings returned for one listing.
    ///
    /// # Returns
    ///
    /// Each listing with siblings, mapped to their listing ids: by series
    /// position, then title order of the pool; the listing's own work is
    /// left out. A listing in no series, or with no sibling at the store,
    /// is absent.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn series_sibling_listings(
        &self,
        listing_ids: &[String],
        plugin_key: &str,
        limit: usize,
    ) -> Result<BTreeMap<String, Vec<String>>> {
        if listing_ids.is_empty() || limit == 0 {
            return Ok(BTreeMap::new());
        }
        // Each listing's edition, expression, work and track.
        let listings = find_chunked_paged(self, listing_ids, &[store_listings::Column::Id], |c| {
            store_listings::Entity::find()
                .filter(store_listings::Column::Id.is_in(c.iter().cloned()))
        })
        .await?;
        let edition_ids: Vec<String> = listings.iter().map(|l| l.edition_id.clone()).collect();
        let editions_of = self.editions_by_id(&edition_ids).await?;
        let expression_ids: Vec<String> = editions_of
            .values()
            .map(|e| e.expression_id.clone())
            .collect();
        let expressions_of = self.expressions_by_id(&expression_ids).await?;
        // The seeds' series, and every entry of those series.
        let seed_works: Vec<String> = expressions_of
            .values()
            .map(|x| x.work_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let seed_entries = find_chunked_paged(
            self,
            &seed_works,
            &[
                series_entries::Column::SeriesId,
                series_entries::Column::WorkId,
                series_entries::Column::Language,
            ],
            |c| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::WorkId.is_in(c.iter().cloned()))
            },
        )
        .await?;
        let series_ids: Vec<String> = seed_entries
            .iter()
            .map(|e| e.series_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let all_entries = find_chunked_paged(
            self,
            &series_ids,
            &[
                series_entries::Column::SeriesId,
                series_entries::Column::WorkId,
                series_entries::Column::Language,
            ],
            |c| {
                series_entries::Entity::find()
                    .filter(series_entries::Column::SeriesId.is_in(c.iter().cloned()))
            },
        )
        .await?;
        // The sibling works' recordings at the store, by work and track.
        let sibling_works: Vec<String> = all_entries
            .iter()
            .map(|e| e.work_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let sibling_expressions =
            find_chunked_paged(self, &sibling_works, &[expressions::Column::Id], |c| {
                expressions::Entity::find()
                    .filter(expressions::Column::WorkId.is_in(c.iter().cloned()))
            })
            .await?;
        let sibling_expression_ids: Vec<String> =
            sibling_expressions.iter().map(|x| x.id.clone()).collect();
        let sibling_editions = find_chunked_paged(
            self,
            &sibling_expression_ids,
            &[editions::Column::Id],
            |c| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(c.iter().cloned()))
            },
        )
        .await?;
        let sibling_edition_ids: Vec<String> =
            sibling_editions.iter().map(|e| e.id.clone()).collect();
        let sibling_listings = find_chunked_paged(
            self,
            &sibling_edition_ids,
            &[store_listings::Column::Id],
            |c| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(c.iter().cloned()))
                    .filter(store_listings::Column::PluginKey.eq(plugin_key))
            },
        )
        .await?;
        let expression_of_edition: BTreeMap<&str, &str> = sibling_editions
            .iter()
            .map(|e| (e.id.as_str(), e.expression_id.as_str()))
            .collect();
        let expression_by_id: BTreeMap<&str, &expressions::Model> = sibling_expressions
            .iter()
            .map(|x| (x.id.as_str(), x))
            .collect();
        // (work, track, marketplace) -> listings at the store, in pool
        // title order.
        let mut at_store: BTreeMap<(String, Track, String), Vec<(String, String)>> =
            BTreeMap::new();
        for listing in sibling_listings {
            let Some(expression) = expression_of_edition
                .get(listing.edition_id.as_str())
                .and_then(|x| expression_by_id.get(x))
            else {
                continue;
            };
            at_store
                .entry((
                    expression.work_id.clone(),
                    (expression.kind.clone(), expression.language.clone()),
                    listing.marketplace.to_ascii_lowercase(),
                ))
                .or_default()
                .push((listing.title, listing.id));
        }
        for found in at_store.values_mut() {
            found.sort();
        }
        let mut series_of_work: BTreeMap<&str, Vec<&series_entries::Model>> = BTreeMap::new();
        for entry in &seed_entries {
            series_of_work
                .entry(entry.work_id.as_str())
                .or_default()
                .push(entry);
        }
        let mut rows_of: BTreeMap<String, Vec<series_entries::Model>> = BTreeMap::new();
        for entry in all_entries {
            rows_of
                .entry(entry.series_id.clone())
                .or_default()
                .push(entry);
        }
        let members: BTreeMap<String, Vec<SeriesEntryRow>> = rows_of
            .into_iter()
            .map(|(series, rows)| (series, entries_by_work(rows)))
            .collect();
        // Each series in the order of each language it is asked for in,
        // with only the works it lists there.
        let mut ordered: BTreeMap<(String, Option<String>), Vec<String>> = BTreeMap::new();
        let mut out = BTreeMap::new();
        for listing in &listings {
            let Some(expression) = editions_of
                .get(&listing.edition_id)
                .and_then(|e| expressions_of.get(&e.expression_id))
            else {
                continue;
            };
            let track: Track = (expression.kind.clone(), expression.language.clone());
            // Siblings come from the listing's own marketplace only.
            let market = listing.marketplace.to_ascii_lowercase();
            // A translation's series is not the original's: the listing and
            // its siblings are in a series only through entries in the
            // listing's language, which also gives each its place.
            let language = expression
                .language
                .as_deref()
                .filter(|language| !language.is_empty());
            let mut seen: BTreeSet<String> = BTreeSet::from([expression.work_id.clone()]);
            let mut siblings = Vec::new();
            for series in series_of_work
                .get(expression.work_id.as_str())
                .into_iter()
                .flatten()
                .filter(|entry| {
                    entry.language.is_empty()
                        || language.is_none_or(|language| language == entry.language)
                })
                .map(|entry| &entry.series_id)
            {
                let works = ordered
                    .entry((series.clone(), language.map(str::to_string)))
                    .or_insert_with(|| {
                        let mut entries = members.get(series).cloned().unwrap_or_default();
                        entries.retain(|entry| entry.covers(language));
                        sort_entries(&mut entries, language);
                        entries.into_iter().map(|entry| entry.work_id).collect()
                    });
                for work in works {
                    if !seen.insert(work.clone()) {
                        continue;
                    }
                    if let Some(found) =
                        at_store.get(&(work.clone(), track.clone(), market.clone()))
                    {
                        // One listing per sibling work: its first in the pool.
                        if let Some((_, id)) = found.first() {
                            siblings.push(id.clone());
                        }
                    }
                }
            }
            siblings.truncate(limit);
            if !siblings.is_empty() {
                out.insert(listing.id.clone(), siblings);
            }
        }
        Ok(out)
    }

    /// Editions by id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn editions_by_id(
        &self,
        ids: &[String],
    ) -> Result<BTreeMap<String, editions::Model>> {
        Ok(find_chunked_paged(self, ids, &[editions::Column::Id], |c| {
            editions::Entity::find().filter(editions::Column::Id.is_in(c.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|e| (e.id.clone(), e))
        .collect())
    }

    /// Expressions by id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn expressions_by_id(
        &self,
        ids: &[String],
    ) -> Result<BTreeMap<String, expressions::Model>> {
        Ok(
            find_chunked_paged(self, ids, &[expressions::Column::Id], |c| {
                expressions::Entity::find().filter(expressions::Column::Id.is_in(c.iter().cloned()))
            })
            .await?
            .into_iter()
            .map(|x| (x.id.clone(), x))
            .collect(),
        )
    }
}
