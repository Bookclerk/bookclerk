//! One order out of two: what a query's words found and what its meaning
//! found.
//!
//! Both sides score a work from 0 to about 1 on their own scale, and the
//! blend adds them with fixed weights. A name typed in full wins by its
//! words; a description wins by its meaning, since no title holds much of
//! it. Nothing here knows about the library, so a store search can blend
//! its results the same way. See `docs/internals/library-search.md`, *The
//! blend*.

use std::collections::{HashMap, HashSet};

/// What a full match of the words is worth.
pub const WORDS_WEIGHT: f32 = 0.6;

/// What the strongest match of the meaning is worth.
pub const MEANING_WEIGHT: f32 = 0.4;

/// Standard deviations above the library's mean similarity that count as
/// the strongest match of a meaning. More earns nothing.
pub const FULL_STANDING: f32 = 4.0;

/// Least standing of a work found by its meaning alone when some work
/// holds every word: the query is likely a name, and a loose likeness to a
/// name is noise.
pub const MEANING_FLOOR_BESIDE_WORDS: f32 = 2.0;

/// Word score of a title that is the query, or that holds a very long one
/// side by side. Such a work is taken to be what the query means as well.
pub const WHOLE_NAME: f32 = 0.99;

/// Least word score of a work listed for its words alone when no work
/// holds all of them.
pub const WORDS_FLOOR: f32 = 0.45;

/// A work the words of a query found.
#[derive(Debug, Clone, PartialEq)]
pub struct WordMatch {
    /// The work.
    pub work_id: String,
    /// How much of the query it holds, 0 to about 1.
    pub score: f32,
}

/// A work the meaning of a query found.
#[derive(Debug, Clone, PartialEq)]
pub struct MeaningMatch {
    /// The work.
    pub work_id: String,
    /// Standard deviations its similarity stands above the library's mean.
    pub standing: f32,
}

/// What the words of a query found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WordRanking {
    /// Every work found, best first.
    pub matches: Vec<WordMatch>,
    /// Whether each of them holds every word of the query. When no work
    /// does, `matches` are the works that hold some.
    pub every_word: bool,
    /// The works that pass the query's conditions (a field, a phrase,
    /// something left out), or `None` when it has none.
    pub allowed: Option<HashSet<String>>,
}

/// Work ids in the order a search shows them, best first.
///
/// A work both sides found gets both scores. One that only the words found
/// is kept when it holds every word, or enough of them
/// ([`WORDS_FLOOR`]). When no work holds every word, a work's word score
/// counts for the share of the query it holds: a stray word a description
/// has in common with a title says little. One that only the meaning found is kept when it passes
/// the query's conditions and, beside works that hold every word, stands out
/// clearly ([`MEANING_FLOOR_BESIDE_WORDS`]). Ties are in work id order, so
/// two pages of one search agree.
///
/// # Arguments
///
/// * `words` - What the words found.
/// * `meaning` - What the meaning found; the caller has left out works that
///   do not stand out at all.
#[must_use]
pub fn blend(words: &WordRanking, meaning: &[MeaningMatch]) -> Vec<String> {
    let standing: HashMap<&str, f32> = meaning
        .iter()
        .map(|found| (found.work_id.as_str(), found.standing))
        .collect();
    let worth = |standing: f32| MEANING_WEIGHT * (standing / FULL_STANDING).clamp(0.0, 1.0);
    let named = |score: f32| {
        let sure = if words.every_word { 1.0 } else { score };
        WORDS_WEIGHT * score * sure
    };
    let mut listed: Vec<(f32, &str)> = Vec::with_capacity(words.matches.len() + meaning.len());
    let mut held: HashSet<&str> = HashSet::with_capacity(words.matches.len());
    for found in &words.matches {
        let id = found.work_id.as_str();
        held.insert(id);
        if found.score >= WHOLE_NAME {
            listed.push((WORDS_WEIGHT * found.score + MEANING_WEIGHT, id));
            continue;
        }
        match standing.get(id) {
            Some(standing) => listed.push((named(found.score) + worth(*standing), id)),
            None if words.every_word || found.score >= WORDS_FLOOR => {
                listed.push((named(found.score), id));
            }
            None => {}
        }
    }
    let beside_words = words.every_word && !words.matches.is_empty();
    for found in meaning {
        let id = found.work_id.as_str();
        let clear = !beside_words || found.standing >= MEANING_FLOOR_BESIDE_WORDS;
        let allowed = words.allowed.as_ref().is_none_or(|ids| ids.contains(id));
        if clear && allowed && !held.contains(id) {
            listed.push((worth(found.standing), id));
        }
    }
    listed.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    listed.into_iter().map(|(_, id)| id.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A word ranking of `(id, score)`.
    fn words(every_word: bool, matches: &[(&str, f32)]) -> WordRanking {
        WordRanking {
            matches: matches
                .iter()
                .map(|(id, score)| WordMatch {
                    work_id: (*id).to_string(),
                    score: *score,
                })
                .collect(),
            every_word,
            allowed: None,
        }
    }

    /// Meaning matches of `(id, standing)`.
    fn meaning(matches: &[(&str, f32)]) -> Vec<MeaningMatch> {
        matches
            .iter()
            .map(|(id, standing)| MeaningMatch {
                work_id: (*id).to_string(),
                standing: *standing,
            })
            .collect()
    }

    #[test]
    fn a_name_typed_in_full_leads_whatever_the_meaning_says() {
        let order = blend(
            &words(true, &[("dune", 1.0), ("dune-messiah", 0.9)]),
            &meaning(&[("arrakis", 9.0), ("loose", 1.5), ("dune-messiah", 1.0)]),
        );
        assert_eq!(order, ["dune", "dune-messiah", "arrakis"]);
        let order = blend(&words(true, &[("dune", 0.9)]), &meaning(&[("sand", 99.0)]));
        assert_eq!(order, ["dune", "sand"]);
    }

    #[test]
    fn a_description_is_led_by_its_meaning() {
        let order = blend(
            &words(false, &[("small-town", 0.5), ("slow", 0.2), ("both", 0.3)]),
            &meaning(&[("cosy", 3.5), ("both", 3.0), ("loose", 1.0)]),
        );
        assert_eq!(order, ["both", "cosy", "small-town", "loose"]);
    }

    #[test]
    fn a_condition_holds_for_works_found_by_meaning() {
        let mut found = words(false, &[]);
        found.allowed = Some(HashSet::from(["king".to_string()]));
        let order = blend(&found, &meaning(&[("other", 4.0), ("king", 2.0)]));
        assert_eq!(order, ["king"]);
    }

    #[test]
    fn ties_are_in_id_order() {
        let order = blend(&words(true, &[("b", 0.9), ("a", 0.9)]), &[]);
        assert_eq!(order, ["a", "b"]);
        assert!(blend(&WordRanking::default(), &[]).is_empty());
    }
}
