//! The sans-IO matcher: turns one genre label path from a store or metadata
//! source into vocabulary concepts.
//!
//! A path is a ladder of pieces, broadest first (Audible's
//! "Science Fiction & Fantasy > Fantasy > Epic"), or a single piece for a
//! flat tag. Each piece is tried, in order, as a code in its source id,
//! a drop prefix, a local alias under a concept matched earlier in the same
//! path, a global or composite alias, a drop label, a Thema or BISAC code in
//! its name, a unique Thema heading, and finally a fuzzy match against the
//! aliases. Pieces nothing matches are reported so the host can try its
//! embedding matcher and keep the label for later review.

use std::collections::HashSet;

use crate::normalize::{label_key, similarity};
use crate::vocabulary::{ConceptId, Vocabulary};

/// The lowest similarity, in percent, a fuzzy match needs.
const FUZZY_THRESHOLD: u8 = 85;
/// The shortest label key, in characters, tried fuzzily; shorter keys are
/// too easy to confuse ("epic" and "eric").
const FUZZY_MIN_CHARS: usize = 5;
/// The longest label key, in characters, tried fuzzily; longer labels are
/// sentences, not genre names, and would only cost time.
const FUZZY_MAX_CHARS: usize = 64;

/// One piece of a genre label path, as a plugin sent it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelPiece<'a> {
    /// The piece's display text, such as "Epic" or "FIC009000".
    pub name: &'a str,
    /// The source's own identifier for the piece, when it has one (an
    /// Audible category id, or a code an ONIX feed carried). Only Thema and
    /// BISAC codes in it are matched here; the host keys other ids by the
    /// plugin that sent them.
    pub source_id: Option<&'a str>,
}

/// How a concept was matched, strongest first. The resolver weighs a match
/// by its kind and by how much it trusts the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatchKind {
    /// A Thema code, in the piece's source id or name.
    ThemaCode,
    /// A BISAC code, read through EDItEUR's BISAC-to-Thema mapping.
    BisacCode,
    /// A concept's label or one of its aliases.
    Alias,
    /// A combined store category naming several concepts at once.
    CompositeAlias,
    /// An alias that names the concept only under a label that matched one
    /// of its ancestors earlier in the same path.
    LocalAlias,
    /// A Thema heading no other Thema code shares.
    ThemaHeading,
    /// A near spelling of an alias.
    Fuzzy {
        /// How alike the label and the alias are, in percent (85 to 99).
        similarity: u8,
    },
}

/// What happened to one piece of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PieceOutcome {
    /// The piece matched these concepts.
    Matched(Vec<(ConceptId, MatchKind)>),
    /// The piece says nothing about genre ("Audiobooks", "award:...").
    Dropped,
    /// Nothing in the vocabulary matched; the host may try its embedding
    /// matcher and keeps the label for review.
    Unmatched,
}

/// The result of matching one label path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMatch {
    /// One outcome per input piece, in input order.
    pub pieces: Vec<PieceOutcome>,
    /// The concepts the path stands for, most specific only: a concept is
    /// left out when a descendant also matched, and a composite category's
    /// other concepts are left out once a later piece narrowed it. Each
    /// comes with how it was matched and the index of the piece that
    /// matched it.
    pub concepts: Vec<(ConceptId, MatchKind, usize)>,
}

impl Vocabulary {
    /// Matches one genre label path against the vocabulary.
    ///
    /// # Arguments
    ///
    /// * `path` - The pieces, broadest first. A flat tag is a one-piece
    ///   path.
    ///
    /// # Returns
    ///
    /// Each piece's outcome and the most specific concepts the whole path
    /// stands for.
    pub fn match_path(&self, path: &[LabelPiece<'_>]) -> PathMatch {
        self.match_path_in(path, &[])
    }

    /// Matches one genre label path with concepts already known from
    /// elsewhere, so a local alias can match under them.
    ///
    /// # Arguments
    ///
    /// * `path` - The pieces, broadest first.
    /// * `outer` - Indices of concepts other labels of the same record
    ///   matched; they count as if an earlier piece of this path had.
    ///
    /// # Returns
    ///
    /// As [`Self::match_path`]; outer concepts are never reported.
    pub(crate) fn match_path_in(&self, path: &[LabelPiece<'_>], outer: &[usize]) -> PathMatch {
        let mut pieces = Vec::with_capacity(path.len());
        // Every concept matched so far in this path, for local aliases.
        let mut context: Vec<usize> = outer.to_vec();
        // (piece index, concept index, kind) for every match.
        let mut matched: Vec<(usize, usize, MatchKind)> = Vec::new();
        // Composite matches: (piece index, the concepts it named).
        let mut composites: Vec<(usize, Vec<usize>)> = Vec::new();

        for (at, piece) in path.iter().enumerate() {
            match self.match_piece(piece, &context) {
                Outcome::Matched(found) => {
                    let named: Vec<usize> = found.iter().map(|(c, _)| *c).collect();
                    if found.iter().any(|(_, k)| *k == MatchKind::CompositeAlias) {
                        composites.push((at, named.clone()));
                    }
                    pieces.push(PieceOutcome::Matched(
                        found
                            .iter()
                            .map(|&(c, k)| (self.concepts[c].id.clone(), k))
                            .collect(),
                    ));
                    for (c, k) in found {
                        matched.push((at, c, k));
                    }
                    context.extend(named);
                }
                Outcome::Dropped => pieces.push(PieceOutcome::Dropped),
                Outcome::Unmatched => pieces.push(PieceOutcome::Unmatched),
            }
        }

        // A composite ("Science Fiction & Fantasy") narrowed by a later
        // piece ("Fantasy") keeps only the members the later piece is under.
        let mut pruned: HashSet<usize> = HashSet::new();
        for (at, members) in &composites {
            let kept: Vec<usize> = members
                .iter()
                .copied()
                .filter(|&m| {
                    matched
                        .iter()
                        .any(|&(p, c, _)| p > *at && self.is_within(c, m))
                })
                .collect();
            if !kept.is_empty() {
                pruned.extend(members.iter().filter(|m| !kept.contains(m)));
            }
        }

        let mut concepts: Vec<(usize, MatchKind, usize)> = Vec::new();
        for &(at, c, kind) in &matched {
            if pruned.contains(&c) {
                continue;
            }
            // A later (narrower) piece naming the same concept wins.
            concepts.retain(|&(other, _, _)| other != c);
            concepts.push((c, kind, at));
        }
        let all: Vec<usize> = concepts.iter().map(|&(c, _, _)| c).collect();
        concepts.retain(|&(c, _, _)| !all.iter().any(|&d| d != c && self.is_within(d, c)));

        PathMatch {
            pieces,
            concepts: concepts
                .into_iter()
                .map(|(c, kind, at)| (self.concepts[c].id.clone(), kind, at))
                .collect(),
        }
    }

    /// Matches one piece.
    ///
    /// # Arguments
    ///
    /// * `piece` - The piece.
    /// * `context` - Concepts matched by earlier pieces of the same path.
    ///
    /// # Returns
    ///
    /// The concepts matched, or why there were none.
    fn match_piece(&self, piece: &LabelPiece<'_>, context: &[usize]) -> Outcome {
        if let Some(found) = piece.source_id.and_then(|id| self.code_matches(id.trim())) {
            return Outcome::Matched(found);
        }
        let lowered = piece.name.trim().to_lowercase();
        if self
            .drop_prefixes
            .iter()
            .any(|p| lowered.starts_with(p.as_str()))
        {
            return Outcome::Dropped;
        }
        let key = label_key(piece.name);
        if key.is_empty() {
            return Outcome::Dropped;
        }
        let local = self.local_matches(&key, context);
        if !local.is_empty() {
            return Outcome::Matched(
                local
                    .into_iter()
                    .map(|c| (c, MatchKind::LocalAlias))
                    .collect(),
            );
        }
        if let Some(targets) = self.aliases.get(&key) {
            let kind = if targets.len() > 1 {
                MatchKind::CompositeAlias
            } else {
                MatchKind::Alias
            };
            return Outcome::Matched(targets.iter().map(|&c| (c, kind)).collect());
        }
        if self.drop_labels.contains(&key) {
            return Outcome::Dropped;
        }
        if let Some(found) = self.code_matches(piece.name.trim()) {
            return Outcome::Matched(found);
        }
        if let Some(code) = self.heading_codes.get(&key) {
            let found = self.thema_lookup(code);
            if !found.is_empty() {
                return Outcome::Matched(
                    found
                        .into_iter()
                        .map(|c| (c, MatchKind::ThemaHeading))
                        .collect(),
                );
            }
        }
        match self.fuzzy_match(&key, context) {
            Some((c, score)) => Outcome::Matched(vec![(c, MatchKind::Fuzzy { similarity: score })]),
            None => Outcome::Unmatched,
        }
    }

    /// Finds the concepts a local alias names under the path's context.
    ///
    /// # Arguments
    ///
    /// * `key` - The piece's label key.
    /// * `context` - Concepts matched earlier in the path.
    ///
    /// # Returns
    ///
    /// Each concept with this local alias that sits strictly below a
    /// context concept.
    fn local_matches(&self, key: &str, context: &[usize]) -> Vec<usize> {
        let Some(candidates) = self.local_aliases.get(key) else {
            return Vec::new();
        };
        candidates
            .iter()
            .copied()
            .filter(|&c| context.iter().any(|&a| a != c && self.is_within(c, a)))
            .collect()
    }

    /// Reads a Thema or BISAC code.
    ///
    /// # Arguments
    ///
    /// * `text` - Text that may be a code: a BISAC code is three capital
    ///   letters and six digits; a Thema code is any code Thema defines.
    ///
    /// # Returns
    ///
    /// The concepts the code maps to, or `None` when the text is not a
    /// known code or maps to no concept.
    fn code_matches(&self, text: &str) -> Option<Vec<(usize, MatchKind)>> {
        let found: Vec<(usize, MatchKind)> = if is_bisac_shape(text) {
            let mut out: Vec<(usize, MatchKind)> = Vec::new();
            for code in self.bisac.get(text)? {
                for c in self.thema_lookup(code) {
                    if !out.iter().any(|&(o, _)| o == c) {
                        out.push((c, MatchKind::BisacCode));
                    }
                }
            }
            out
        } else if self.thema_parents.contains_key(text) {
            self.thema_lookup(text)
                .into_iter()
                .map(|c| (c, MatchKind::ThemaCode))
                .collect()
        } else {
            return None;
        };
        (!found.is_empty()).then_some(found)
    }

    /// Maps a Thema code to concepts by walking up Thema's tree.
    ///
    /// # Arguments
    ///
    /// * `code` - A code Thema defines.
    ///
    /// # Returns
    ///
    /// For each facet, the concept listing the code or its nearest listed
    /// ancestor; empty when no concept covers it.
    fn thema_lookup(&self, code: &str) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        let mut at = Some(code);
        // Thema's tree is a few levels deep; the bound guards a malformed
        // table whose parents loop.
        let mut steps = 0;
        while let Some(current) = at {
            if let Some(listed) = self.thema_concepts.get(current) {
                for &c in listed {
                    let facet = self.concepts[c].facet;
                    if !out.iter().any(|&o| self.concepts[o].facet == facet) {
                        out.push(c);
                    }
                }
            }
            steps += 1;
            if steps > 32 {
                break;
            }
            at = self.thema_parents.get(current).and_then(|p| p.as_deref());
        }
        out
    }

    /// Finds the alias nearest to a label key.
    ///
    /// # Arguments
    ///
    /// * `key` - The piece's label key.
    /// * `context` - Concepts matched earlier in the path, whose local
    ///   aliases are candidates too.
    ///
    /// # Returns
    ///
    /// The concept and similarity of the single best alias at or above the
    /// threshold, or `None` when none is close enough, the key is too short
    /// or too long, or two concepts tie for best.
    fn fuzzy_match(&self, key: &str, context: &[usize]) -> Option<(usize, u8)> {
        let chars = key.chars().count();
        if !(FUZZY_MIN_CHARS..=FUZZY_MAX_CHARS).contains(&chars) {
            return None;
        }
        let local = self.local_aliases.iter().flat_map(|(k, cs)| {
            cs.iter()
                .copied()
                .filter(|&c| context.iter().any(|&a| a != c && self.is_within(c, a)))
                .map(move |c| (k.as_str(), c))
        });
        let global = self.fuzzy_keys.iter().map(|(k, c)| (k.as_str(), *c));
        let mut best: Option<(usize, u8)> = None;
        let mut tied = false;
        for (candidate, c) in global.chain(local) {
            // Keys whose lengths differ too much can never reach the
            // threshold; skip the edit-distance table for them.
            let other = candidate.chars().count();
            if other.abs_diff(chars) * 100 > usize::from(100 - FUZZY_THRESHOLD) * chars.max(other) {
                continue;
            }
            let score = similarity(key, candidate);
            if score < FUZZY_THRESHOLD {
                continue;
            }
            match best {
                Some((b, s)) if score < s || (score == s && b == c) => {}
                Some((_, s)) if score == s => tied = true,
                _ => {
                    best = Some((c, score));
                    tied = false;
                }
            }
        }
        if tied {
            None
        } else {
            best
        }
    }
}

/// One piece's result inside the matcher, by concept index.
enum Outcome {
    /// Concept indexes with how each matched.
    Matched(Vec<(usize, MatchKind)>),
    /// The piece says nothing about genre.
    Dropped,
    /// Nothing matched.
    Unmatched,
}

/// Tells whether text has a BISAC subject code's shape: three ASCII capital
/// letters then six digits, such as `FIC009000`.
///
/// # Arguments
///
/// * `text` - The candidate.
///
/// # Returns
///
/// `true` for the BISAC shape.
fn is_bisac_shape(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 9
        && bytes[..3].iter().all(u8::is_ascii_uppercase)
        && bytes[3..].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a path of name-only pieces.
    fn path<'a>(names: &[&'a str]) -> Vec<LabelPiece<'a>> {
        names
            .iter()
            .map(|&name| LabelPiece {
                name,
                source_id: None,
            })
            .collect()
    }

    /// Matches name-only pieces against the bundled vocabulary and returns
    /// the final concept ids.
    fn ids(names: &[&str]) -> Vec<String> {
        Vocabulary::bundled()
            .match_path(&path(names))
            .concepts
            .into_iter()
            .map(|(c, _, _)| c.to_string())
            .collect()
    }

    #[test]
    fn a_ladder_keeps_its_most_specific_concept() {
        assert_eq!(
            ids(&["Science Fiction & Fantasy", "Fantasy", "Epic"]),
            ["epic-fantasy"]
        );
    }

    #[test]
    fn a_composite_without_narrowing_keeps_every_member() {
        let mut found = ids(&["Science Fiction & Fantasy"]);
        found.sort();
        assert_eq!(found, ["fantasy", "science-fiction"]);
    }

    #[test]
    fn local_aliases_need_their_ancestor_in_the_path() {
        let result = Vocabulary::bundled().match_path(&path(&["Epic"]));
        assert_eq!(result.pieces, [PieceOutcome::Unmatched]);
        let result = Vocabulary::bundled().match_path(&path(&["Fantasy", "Epic"]));
        assert!(
            matches!(&result.pieces[1], PieceOutcome::Matched(m) if m[0].1 == MatchKind::LocalAlias)
        );
    }

    #[test]
    fn codes_match_through_thema() {
        assert_eq!(ids(&["FMB"]), ["epic-fantasy"]);
        assert_eq!(ids(&["FIC009000"]), ["fantasy"]);
        let piece = LabelPiece {
            name: "Fantasy (General)",
            source_id: Some("FIC009000"),
        };
        let result = Vocabulary::bundled().match_path(&[piece]);
        assert_eq!(result.concepts[0].1, MatchKind::BisacCode);
        assert_eq!(
            ids(&["JUV037000"]).len(),
            2,
            "children's fantasy is a genre and an audience"
        );
    }

    #[test]
    fn noise_is_dropped_and_strangers_are_unmatched() {
        let result =
            Vocabulary::bundled().match_path(&path(&["Audiobooks", "award:Hugo", "Zzqx Vrrp"]));
        assert_eq!(
            result.pieces,
            [
                PieceOutcome::Dropped,
                PieceOutcome::Dropped,
                PieceOutcome::Unmatched
            ]
        );
        assert!(result.concepts.is_empty());
    }

    #[test]
    fn near_spellings_match_fuzzily() {
        let result = Vocabulary::bundled().match_path(&path(&["Fantassy"]));
        assert!(
            matches!(result.concepts[0].1, MatchKind::Fuzzy { similarity } if similarity >= FUZZY_THRESHOLD)
        );
        assert_eq!(result.concepts[0].0.as_str(), "fantasy");
    }

    #[test]
    fn a_unique_thema_heading_matches() {
        let result = Vocabulary::bundled().match_path(&path(&["High fantasy"]));
        assert_eq!(result.concepts[0].0.as_str(), "epic-fantasy");
    }

    #[test]
    fn bisac_shape_is_strict() {
        assert!(is_bisac_shape("FIC009000"));
        assert!(!is_bisac_shape("fic009000"));
        assert!(!is_bisac_shape("FIC00900"));
        assert!(!is_bisac_shape("FICÉ09000"));
    }
}
