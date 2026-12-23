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
    /// that sends a ladder as separate tags) finds Epic Fantasy. Concepts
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

    /// Resolves a record's genre label paths as [`Self::record_concepts`]
    /// does, and lets one path settle what another leaves open.
    ///
    /// A composite label ("Science Fiction & Fantasy") names each of its
    /// members. When another label of the record names one of them, or a
    /// concept below it, that is the one the record means, and the members
    /// only the composite named are left out.
    ///
    /// # Arguments
    ///
    /// * `paths` - The record's label paths, each broadest first.
    ///
    /// # Returns
    ///
    /// The record's most specific concepts, in first-matched order, each
    /// once.
    pub fn settled_concepts(&self, paths: &[Vec<LabelPiece<'_>>]) -> Vec<&Concept> {
        let mut plain: Vec<usize> = Vec::new();
        let mut composites: Vec<Vec<usize>> = Vec::new();
        let mut pieces: Vec<PieceOutcome> = Vec::new();
        let mut context: Vec<usize> = Vec::new();
        let mut retry: Vec<&[LabelPiece<'_>]> = Vec::new();
        for path in paths {
            let result = self.match_path_in(path, &[]);
            if path.len() == 1 && result.pieces == [PieceOutcome::Unmatched] {
                retry.push(path);
            }
            self.push_concepts(&mut context, &result.concepts);
            pieces.extend(result.pieces);
        }
        if !context.is_empty() {
            for path in retry {
                pieces.extend(self.match_path_in(path, &context).pieces);
            }
        }
        for piece in pieces {
            let PieceOutcome::Matched(found) = piece else {
                continue;
            };
            let composite = found
                .iter()
                .any(|(_, kind)| *kind == crate::MatchKind::CompositeAlias);
            let named = found
                .iter()
                .filter_map(|(id, _)| self.by_id.get(id).copied());
            if composite {
                composites.push(named.collect());
            } else {
                plain.extend(named);
            }
        }
        let backed = |member: usize| plain.iter().any(|&c| self.is_within(c, member));
        let open: Vec<usize> = composites
            .iter()
            .filter(|members| members.iter().any(|&m| backed(m)))
            .flatten()
            .copied()
            .filter(|&m| !backed(m))
            .collect();
        self.record_concepts(paths)
            .into_iter()
            .filter(|concept| {
                self.by_id
                    .get(&concept.id)
                    .is_none_or(|index| !open.contains(index))
            })
            .collect()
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
    ///   punctuation ("Epic Fantasy", "epic-fantasy").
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

impl Vocabulary {
    /// The concepts a filter or rule value names: the concept with that id
    /// or label; else whatever the value matches as a flat store label
    /// (aliases, codes and composite labels, which name several); else
    /// every concept the value names under some ancestor ("Epic" names
    /// Epic Fantasy, since a store says it under "Fantasy").
    ///
    /// # Arguments
    ///
    /// * `value` - The value as a client or a saved rule wrote it.
    ///
    /// # Returns
    ///
    /// The concepts, most specific first and without duplicates; empty when
    /// the value names none.
    #[must_use]
    pub fn value_concepts(&self, value: &str) -> Vec<&Concept> {
        if let Some(concept) = self.find(value) {
            return vec![concept];
        }
        let name = value.trim();
        let flat = vec![LabelPiece {
            name,
            source_id: None,
        }];
        let found = self.record_concepts(&[flat]);
        if !found.is_empty() {
            return found;
        }
        let mut out: Vec<&Concept> = Vec::new();
        for &c in self
            .local_aliases
            .get(&label_key(name))
            .into_iter()
            .flatten()
        {
            let concept = &self.concepts[c];
            if !out.iter().any(|o| o.id == concept.id) {
                out.push(concept);
            }
        }
        out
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

    #[test]
    fn values_name_concepts_by_label_alias_or_context() {
        let vocabulary = Vocabulary::bundled();
        let ids = |value: &str| -> Vec<String> {
            vocabulary
                .value_concepts(value)
                .iter()
                .map(|c| c.id.as_str().to_owned())
                .collect()
        };
        assert_eq!(ids("epic-fantasy"), ["epic-fantasy"]);
        assert_eq!(ids("Kids"), ["children"]);
        let composite = ids("Science Fiction & Fantasy");
        assert!(
            composite.contains(&"science-fiction".to_owned()),
            "{composite:?}"
        );
        assert!(composite.contains(&"fantasy".to_owned()), "{composite:?}");
        assert!(ids("Epic").contains(&"epic-fantasy".to_owned()));
        assert!(ids("Not a genre at all").is_empty());
    }

    #[test]
    fn another_label_settles_which_genre_a_composite_means() {
        let vocabulary = Vocabulary::bundled();
        let path = |names: &[&'static str]| -> Vec<LabelPiece<'static>> {
            names
                .iter()
                .map(|&name| LabelPiece {
                    name,
                    source_id: None,
                })
                .collect()
        };
        let ids = |paths: &[Vec<LabelPiece<'_>>]| -> Vec<&str> {
            vocabulary
                .settled_concepts(paths)
                .iter()
                .map(|c| c.id.as_str())
                .collect()
        };
        let both = path(&["Science Fiction & Fantasy"]);
        let epic = path(&["Science Fiction & Fantasy", "Fantasy", "Epic"]);
        assert_eq!(ids(&[both.clone(), epic]), ["epic-fantasy"]);
        assert_eq!(ids(std::slice::from_ref(&both)).len(), 2, "still open");
        // A flat tag only the record's other labels give a meaning to.
        assert_eq!(ids(&[both.clone(), path(&["Epic"])]), ["epic-fantasy"]);
        // A genre a label names on its own stays.
        let sf = path(&["Science Fiction"]);
        let named = ids(&[both, sf, path(&["Fantasy"])]);
        assert_eq!(named.len(), 2, "{named:?}");
    }
}
