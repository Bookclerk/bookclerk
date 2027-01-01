//! What the per-node works search index holds for one work.
//!
//! `GET /api/library/works?q=` matches works in a node-local Tantivy index
//! (`bookclerk-search`), one document per top-level work. This module reads
//! the text a work's document is built from: its title, its editions'
//! titles and subtitles, authors, narrators, series, every identifier
//! its listings and editions carry, its description and the words said in
//! its recordings. The index decides how to tokenize it.

use std::collections::{BTreeSet, HashMap, HashSet};

use bookclerk_transcript::words::SpokenWords;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::library_model::find_chunked_paged;
use super::work_batch::WorkModel;
use super::LibraryStore;
use crate::entities::edition_identifiers;
use crate::error::Result;

/// Most characters of a description the index holds: as much of it as the
/// work's vector is made from. Store descriptions run to a few thousand;
/// this bounds what one malformed record costs.
const MAX_DESCRIPTION_CHARS: usize = 25_600;

/// The searchable text of one held top-level work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkSearchDoc {
    /// The work (a podcast's show, never an episode).
    pub work_id: String,
    /// The work's title.
    pub title: String,
    /// Distinct edition and listing titles and subtitles other than
    /// [`Self::title`] (episode titles, for a show).
    pub other_titles: Vec<String>,
    /// Authors (hosts, for a podcast), from the model's credits and the
    /// listings' author text.
    pub authors: Vec<String>,
    /// Narrators, from the listings' narrator text.
    pub narrators: Vec<String>,
    /// Series names, from the model and the listings.
    pub series: Vec<String>,
    /// Publishers and imprints credited on the work's editions.
    pub publishers: Vec<String>,
    /// Subject headings supplied by enrichment.
    pub subjects: Vec<String>,
    /// Category labels supplied by enrichment or a counted listing.
    pub genres: Vec<String>,
    /// Languages of counted listings and trusted editions' expressions,
    /// including languages supplied by enrichment.
    pub languages: Vec<String>,
    /// The formats of editions trusted for this work.
    pub media: Vec<String>,
    /// Positions as written in series statements and counted listings.
    pub positions: Vec<String>,
    /// Product ids of the listings and identifier values (ISBN, ASIN and
    /// others) of the editions, lowercased.
    pub identifiers: Vec<String>,
    /// What the book is about, as plain text without markup; `None` when no
    /// source described it.
    pub description: Option<String>,
    /// The words said in its recordings and how often, from the stored
    /// transcripts of its editions (every episode's, for a show); empty
    /// when none was listened to.
    pub spoken: SpokenWords,
}

impl LibraryStore {
    /// The search document of `work_id`'s top-level work.
    ///
    /// # Arguments
    ///
    /// * `work_id` - A work; an episode stands for its show.
    ///
    /// # Returns
    ///
    /// The top-level work's id and its document, or `None` for the document
    /// when the work is gone or no longer held (its document is then
    /// removed from the index).
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] when a read fails.
    pub async fn work_search_document(
        &self,
        work_id: &str,
    ) -> Result<(String, Option<WorkSearchDoc>)> {
        let mut docs = self.work_search_documents(&[work_id.to_string()]).await?;
        Ok(docs.pop().unwrap_or_else(|| (work_id.to_string(), None)))
    }

    /// The search documents of the top-level works of `work_ids`, read
    /// together in a few chunked lookups.
    ///
    /// # Arguments
    ///
    /// * `work_ids` - Works; an episode stands for its show.
    ///
    /// # Returns
    ///
    /// One entry per distinct top-level work, in id order: its id and its
    /// document, or `None` for the document when the work is gone or no
    /// longer held (its document is then removed from the index).
    ///
    /// # Errors
    ///
    /// Returns [`crate::LibraryError::Orm`] when a read fails.
    pub async fn work_search_documents(
        &self,
        work_ids: &[String],
    ) -> Result<Vec<(String, Option<WorkSearchDoc>)>> {
        let tops = self.top_level_works(work_ids).await?;
        let mut models = self.work_models(&tops).await?;
        let held: Vec<&WorkModel> = tops
            .iter()
            .filter_map(|top| models.get(top))
            .filter(|model| {
                let inputs = &model.inputs;
                inputs
                    .holdings
                    .iter()
                    .any(|h| inputs.listing_editions.contains_key(&h.listing_id))
            })
            .collect();
        let edition_ids: Vec<String> = held
            .iter()
            .flat_map(|model| model.inputs.editions.iter().map(|e| e.id.clone()))
            .collect();
        let identifiers = find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            &edition_ids,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Value,
                edition_identifiers::Column::Marketplace,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let mut identifiers_of: HashMap<&str, Vec<&str>> = HashMap::new();
        for identifier in &identifiers {
            identifiers_of
                .entry(identifier.edition_id.as_str())
                .or_default()
                .push(identifier.value.as_str());
        }
        let mut words = self.transcript_words(&edition_ids).await?;
        let held: HashSet<String> = held
            .iter()
            .filter_map(|model| model.inputs.work.as_ref().map(|w| w.id.clone()))
            .collect();
        let mut out = Vec::with_capacity(tops.len());
        for top in tops {
            let doc = match models.remove(&top) {
                Some(model) if held.contains(&top) => {
                    search_doc(model, &identifiers_of, &mut words)
                }
                _ => None,
            };
            out.push((top, doc));
        }
        Ok(out)
    }
}

/// Builds a held work's search document from its model and its editions'
/// identifier values, taking its editions' spoken words out of `words`.
fn search_doc(
    model: WorkModel,
    identifiers_of: &HashMap<&str, Vec<&str>>,
    words: &mut HashMap<String, SpokenWords>,
) -> Option<WorkSearchDoc> {
    let WorkModel {
        inputs,
        names,
        series_positions: mut positions,
        expression_languages,
    } = model;
    let work = inputs.work.as_ref()?;
    // Neither a listing nor an edition only outside word made gives a work
    // the library vouches for another title to be found by.
    let counted: BTreeSet<&str> = super::library_index::counted_listings(work, &inputs.listings)
        .map(|listing| listing.edition_id.as_str())
        .collect();
    let told: BTreeSet<&str> = inputs
        .listings
        .iter()
        .map(|listing| listing.edition_id.as_str())
        .filter(|edition| !counted.contains(edition))
        .collect();
    let mut titles = BTreeSet::new();
    let mut media = BTreeSet::new();
    let mut languages = BTreeSet::new();
    let mut genres = BTreeSet::new();
    let labels = |text: &str| super::library_index::genre_labels(text).map(str::to_string).collect::<Vec<_>>();
    genres.extend(work.categories.as_deref().into_iter().flat_map(labels));
    let subjects = work.subjects.as_deref().into_iter().flat_map(labels).collect();
    for edition in &inputs.editions {
        if told.contains(edition.id.as_str()) {
            continue;
        }
        languages.extend(expression_languages.get(&edition.expression_id).cloned());
        media.insert(edition.media_kind.clone());
        if edition.media_kind == "audiobook" {
            media.insert("audio".to_owned());
        }
        titles.insert(edition.title.clone());
        titles.extend(edition.subtitle.clone());
    }
    for listing in super::library_index::counted_listings(work, &inputs.listings) {
        languages.extend(listing.language.clone());
        positions.extend(listing.series_index.clone());
        genres.extend(listing.categories.as_deref().into_iter().flat_map(labels));
        titles.insert(listing.title.clone());
        titles.extend(listing.subtitle.clone());
    }
    titles.remove(&work.title);
    titles.retain(|t| !t.trim().is_empty());

    let mut ids = BTreeSet::new();
    for listing in &inputs.listings {
        ids.insert(listing.product_id.to_ascii_lowercase());
    }
    for edition in &inputs.editions {
        for value in identifiers_of
            .get(edition.id.as_str())
            .into_iter()
            .flatten()
        {
            ids.insert(value.to_ascii_lowercase());
        }
    }
    ids.retain(|id| !id.is_empty());
    let mut spoken = SpokenWords::default();
    for edition in &inputs.editions {
        if let Some(said) = words.remove(&edition.id) {
            spoken.merge(said);
        }
    }

    Some(WorkSearchDoc {
        work_id: work.id.clone(),
        title: work.title.clone(),
        other_titles: titles.into_iter().collect(),
        authors: names.authors.into_iter().collect(),
        narrators: names.narrators.into_iter().collect(),
        series: names.series.into_iter().collect(),
        publishers: names.publishers.into_iter().collect(),
        genres: genres.into_iter().collect(),
        subjects,
        media: media.into_iter().collect(),
        languages: languages.into_iter().collect(),
        positions: positions.into_iter().collect(),
        identifiers: ids.into_iter().collect(),
        description: work
            .description
            .as_deref()
            .map(|text| {
                let plain = plain_description(text);
                match plain.char_indices().nth(MAX_DESCRIPTION_CHARS) {
                    Some((end, _)) => plain[..end].to_string(),
                    None => plain,
                }
            })
            .filter(|text| !text.is_empty()),
        spoken,
    })
}

/// A description as the model reads it: markup dropped (everything
/// between `<` and `>`), the common entities decoded, and runs of white
/// space and control characters made one space. Stores send descriptions
/// as HTML, and the tags would otherwise fill the pieces a description is
/// cut into; a control character could be taken for a mark that parts a
/// text.
#[must_use]
pub fn plain_description(description: &str) -> String {
    let mut text = String::with_capacity(description.len());
    let mut in_tag = false;
    for c in description.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag && c.is_control() => text.push(' '),
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every author, series and publisher name of a work, and the narrators of
/// the recordings the library holds, each once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkNames {
    /// Authors (hosts, for a podcast), from the model's credits on the work
    /// and its editions and the listings' author text.
    pub authors: BTreeSet<String>,
    /// Narrators of the held recordings, from the credits on their editions
    /// and expressions and their listings' narrator text; of every
    /// recording when none is held.
    pub narrators: BTreeSet<String>,
    /// Series names, from the model and the listings.
    pub series: BTreeSet<String>,
    /// Publishers, from the credits on the editions and the listings'
    /// publisher text.
    pub publishers: BTreeSet<String>,
}
