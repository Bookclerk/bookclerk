//! Resolving a whole record's genre labels to concepts: every path matched,
//! flat tags given the record's other concepts as context, and the result
//! reduced to the most specific concepts, the set a library index expands
//! with ancestors so a parent filter finds its descendants.

use std::collections::HashSet;

use crate::matcher::{LabelPiece, PieceOutcome};
use crate::normalize::label_key;
use crate::vocabulary::{Concept, ConceptId, Vocabulary};

impl Vocabulary {
    /// Resolves all of one record's genre label paths.
    ///
    /// Each path is matched on its own first. A one-piece path nothing
    /// matched is then tried again with the concepts the record's other
    /// paths matched as context, so a flat "Epic" beside "Fantasy" (a store
    /// that sends a ladder as separate tags) finds Epic fantasy. Concepts
    /// another resolved concept sits below are left out.
    ///
    /// # Arguments
    ///
    /// * `paths` - The record's label paths, each broadest first.
    ///
    /// # Returns
    ///
    /// The record's most specific concepts, in first-matched order, each
    /// once.
    pub fn record_concepts(&self, paths: &[Vec<LabelPiece<'_>>]) -> Vec<&Concept> {
        let mut found: Vec<usize> = Vec::new();
        let mut retry: Vec<usize> = Vec::new();
        for (i, path) in paths.iter().enumerate() {
            let result = self.match_path_in(path, &[]);
            if path.len() == 1 && result.pieces == [PieceOutcome::Unmatched] {
                retry.push(i);
            }
            self.push_concepts(&mut found, &result.concepts);
        }
        if !found.is_empty() {
            let context = found.clone();
            for i in retry {
                let result = self.match_path_in(&paths[i], &context);
                self.push_concepts(&mut found, &result.concepts);
            }
        }
        let kept: Vec<usize> = found
            .iter()
            .copied()
            .filter(|&c| !found.iter().any(|&d| d != c && self.is_within(d, c)))
            .collect();
        kept.into_iter().map(|c| &self.concepts[c]).collect()
    }

    /// Adds a path's concepts to a record's, each once.
    ///
    /// # Arguments
    ///
    /// * `found` - The record's concept indices so far.
    /// * `concepts` - One path's matched concepts.
    fn push_concepts(
        &self,
        found: &mut Vec<usize>,
        concepts: &[(ConceptId, crate::MatchKind, usize)],
    ) {
        for (id, _, _) in concepts {
            if let Some(&c) = self.by_id.get(id) {
                if !found.contains(&c) {
                    found.push(c);
                }
            }
        }
    }

    /// Expands concepts with all their ancestors.
    ///
    /// # Arguments
    ///
    /// * `concepts` - Concepts, such as [`Self::record_concepts`] returns.
    ///
    /// # Returns
    ///
    /// Each concept followed by its ancestors nearest first, every concept
    /// once.
    pub fn with_ancestors<'a>(&'a self, concepts: &[&'a Concept]) -> Vec<&'a Concept> {
        let mut seen: HashSet<&ConceptId> = HashSet::new();
        let mut out = Vec::new();
        for &concept in concepts {
            for c in std::iter::once(concept).chain(self.ancestors(&concept.id)) {
                if seen.insert(&c.id) {
                    out.push(c);
                }
            }
        }
        out
    }

    /// Finds the concept a filter or scope value names.
    ///
    /// # Arguments
    ///
    /// * `value` - A concept id, or a concept's label in any case and
    ///   punctuation ("Epic fantasy", "epic-fantasy").
    ///
    /// # Returns
    ///
    /// The concept, or `None` when the value names none.
    pub fn find(&self, value: &str) -> Option<&Concept> {
        let trimmed = value.trim();
        if let Ok(id) = ConceptId::parse(trimmed) {
            if let Some(concept) = self.concept(&id) {
                return Some(concept);
            }
        }
        let key = label_key(trimmed);
        if key.is_empty() {
            return None;
        }
        self.concepts.iter().find(|c| label_key(&c.label) == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-piece path.
    fn flat(name: &str) -> Vec<LabelPiece<'_>> {
        vec![LabelPiece {
            name,
            source_id: None,
        }]
    }

    #[test]
    fn flat_tags_use_the_record_as_context() {
        let vocabulary = Vocabulary::bundled();
        let found = vocabulary.record_concepts(&[flat("Fantasy"), flat("Epic")]);
        let ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["epic-fantasy"]);
        let alone = vocabulary.record_concepts(&[flat("Epic")]);
        assert!(alone.is_empty());
    }

    #[test]
    fn ancestors_are_added_once_and_values_are_found_by_id_or_label() {
        let vocabulary = Vocabulary::bundled();
        let found = vocabulary.record_concepts(&[flat("Epic Fantasy"), flat("Urban Fantasy")]);
        let expanded = vocabulary.with_ancestors(&found);
        let ids: Vec<&str> = expanded.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids.iter().filter(|id| **id == "fantasy").count(), 1);
        assert!(ids.contains(&"epic-fantasy"));
        let by_label = vocabulary.find("Epic Fantasy").map(|c| c.id.as_str());
        let by_id = vocabulary.find(" epic-fantasy ").map(|c| c.id.as_str());
        assert_eq!(by_label, Some("epic-fantasy"));
        assert_eq!(by_id, by_label);
        assert!(vocabulary.find("Not a genre at all").is_none());
    }
}
