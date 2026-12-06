//! Genre vocabulary concepts on the wire: one shape for a library work's
//! genres and a store record's, so every title dialog shows the same
//! normalized genres instead of a store's raw label ladder.

/// A facet of the genre vocabulary.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
#[schema(as = GenreFacetJson)]
pub enum GenreFacet {
    /// What kind of story or subject the book is (the browsable tree).
    Genre,
    /// Who the book is written for.
    Audience,
    /// How the book is made (short stories, dramatized, graphic novel).
    Form,
    /// Tropes, settings and representation.
    Theme,
}

impl From<bookclerk_genres::Facet> for GenreFacet {
    fn from(facet: bookclerk_genres::Facet) -> Self {
        match facet {
            bookclerk_genres::Facet::Genre => Self::Genre,
            bookclerk_genres::Facet::Audience => Self::Audience,
            bookclerk_genres::Facet::Form => Self::Form,
            bookclerk_genres::Facet::Theme => Self::Theme,
        }
    }
}

/// One genre vocabulary concept of a title.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
#[schema(as = WorkGenreJson)]
pub struct GenreConcept {
    /// The concept's id, which `value` of `GET /api/library/works` takes
    /// for the `genre` facet.
    #[schema(example = "epic-fantasy")]
    pub id: String,
    /// The concept's name.
    #[schema(example = "Epic Fantasy")]
    pub label: String,
    /// The vocabulary facet the concept belongs to.
    pub facet: GenreFacet,
}

/// The wire form of `genres`, dropping any whose id the bundled vocabulary
/// no longer knows.
///
/// # Arguments
///
/// * `genres` - Concepts as the library resolved them.
///
/// # Returns
///
/// The concepts the bundled vocabulary knows, in the given order.
#[must_use]
pub fn genre_concepts_json(genres: Vec<bookclerk_library::WorkGenre>) -> Vec<GenreConcept> {
    genres
        .into_iter()
        .filter_map(|g| {
            let id = bookclerk_genres::ConceptId::parse(&g.id).ok()?;
            let concept = bookclerk_genres::Vocabulary::bundled().concept(&id)?;
            Some(GenreConcept {
                id: g.id,
                label: g.label,
                facet: concept.facet.into(),
            })
        })
        .collect()
}

/// The concepts a store record's genre text resolves to, as the library
/// resolves a work's (most specific only); empty when it has none.
///
/// # Arguments
///
/// * `categories` - The record's genre text, as the store gave it.
#[must_use]
pub fn genre_concepts_of_text(categories: Option<&str>) -> Vec<GenreConcept> {
    match categories.map(str::trim).filter(|t| !t.is_empty()) {
        Some(text) => genre_concepts_json(bookclerk_library::genre_concepts_of(&[text])),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_ladders_resolve_to_vocabulary_concepts() {
        let concepts = genre_concepts_of_text(Some(
            "Science Fiction & Fantasy > Science Fiction > Cyberpunk",
        ));
        assert!(!concepts.is_empty(), "a known ladder resolves");
        assert!(concepts.iter().all(|c| !c.label.is_empty()));
        assert!(genre_concepts_of_text(None).is_empty());
        assert!(genre_concepts_of_text(Some("  ")).is_empty());
    }
}
