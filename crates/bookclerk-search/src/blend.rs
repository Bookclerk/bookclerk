//! One order out of three signals: what a query's words found in the books'
//! names, what they found in the books' texts, and what its meaning found.
//!
//! Each signal scores a work from 0 to about 1 on a scale of its own that
//! does not depend on what else was found, so the blend can add them with
//! fixed weights and each can be weighed alone. A name typed in full wins by
//! its names; a description finds its book by what that is about, which the text
//! and the meaning say in equal parts. Nothing here knows about the library,
//! so a store search can blend its results the same way. See
//! `docs/internals/library-search.md`, *The blend*.

use std::collections::{HashMap, HashSet};

/// What a full match of the names is worth when some work's names hold
/// every word: the query is then likely a name.
pub const NAMES_WEIGHT: f32 = 0.6;

/// What standing out by its meaning adds to such a match, and the most a
/// work found by its text or its meaning alone gets beside one.
pub const BESIDE_NAMES_WEIGHT: f32 = 0.4;

/// Standard deviations that earn all of [`BESIDE_NAMES_WEIGHT`].
pub const FULL_STANDING_BESIDE_NAMES: f32 = 4.0;

/// What a match of the names adds to a query that no work's names hold in
/// full, times the square of how much of it they do hold: the query is then
/// likely a description, and a word it shares with a title says little.
pub const PARTIAL_NAMES_WEIGHT: f32 = 0.1;

/// [`PARTIAL_NAMES_WEIGHT`] when no work stands out by its meaning, or none
/// was read: the names take the place it leaves.
pub const PARTIAL_NAMES_WEIGHT_WITHOUT_MEANING: f32 = 0.5;

/// What a text that holds the whole query is worth in what a work is about.
pub const TEXT_WEIGHT: f32 = 0.5;

/// What the strongest match of the meaning is worth in what a work is
/// about: as much as the text.
pub const MEANING_WEIGHT: f32 = 0.5;

/// Standard deviations above the library's mean similarity that count as
/// the strongest match of a meaning. More earns nothing. A book's own
/// description stands 5 to 8 above, so a lower limit makes it tie with
/// books that are merely alike.
pub const FULL_STANDING: f32 = 8.0;

/// Least standing of a work found by its meaning alone when some work's
/// names hold every word: a loose likeness to a name is noise.
pub const MEANING_FLOOR_BESIDE_NAMES: f32 = 2.0;

/// Least share of the query in the text of a work found by it alone when
/// some work's names hold every word: a book whose description names the
/// one asked for is worth listing after it.
pub const TEXT_FLOOR_BESIDE_NAMES: f32 = 0.4;

/// Name score of a title that is the query, or that holds a very long one
/// side by side. Such a work is taken to be all the query is about.
pub const WHOLE_NAME: f32 = 0.99;

/// Least name score of a work listed for its names alone when no work's
/// names hold every word.
pub const NAMES_FLOOR: f32 = 0.45;

/// Least share of the query in the text of a work listed for it alone when
/// no work's names hold every word.
pub const TEXT_FLOOR: f32 = 0.1;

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
    /// Every work whose names and ids hold the query, best first.
    pub matches: Vec<WordMatch>,
    /// Whether each of `matches` holds every word of the query. When no work
    /// does, `matches` are the works that hold some.
    pub every_word: bool,
    /// The works whose text (names and description) holds most of the
    /// query, best first, with the share of the query each holds. Empty for
    /// a query that asks for names only.
    pub in_text: Vec<WordMatch>,
    /// The works that pass the query's conditions (a field, a phrase,
    /// something left out), or `None` when it has none.
    pub allowed: Option<HashSet<String>>,
}

/// What the signals beside its names say of one work.
#[derive(Debug, Clone, Copy, Default)]
struct About {
    /// Share of the query its text holds.
    text: f32,
    /// How far it stands out by its meaning.
    standing: f32,
}

impl About {
    /// How far its meaning stands out beside names that hold every word,
    /// from 0 to 1.
    fn beside_names(self) -> f32 {
        (self.standing / FULL_STANDING_BESIDE_NAMES).clamp(0.0, 1.0)
    }

    /// How much the work is about the query, from 0 to 1.
    fn score(self) -> f32 {
        TEXT_WEIGHT * self.text.clamp(0.0, 1.0)
            + MEANING_WEIGHT * (self.standing / FULL_STANDING).clamp(0.0, 1.0)
    }
}

/// Works in the order a search shows them, best first, each with its score.
///
/// When some work's names hold every word, the names lead and the meaning
/// parts those that hold them equally well (every one of their texts holds
/// the words too, so those say nothing); works found only by their text or
/// their meaning follow when they stand out clearly
/// ([`TEXT_FLOOR_BESIDE_NAMES`], [`MEANING_FLOOR_BESIDE_NAMES`]). When none
/// does, what the works are about leads and their names add a little; works
/// that say little of the query are left out ([`NAMES_FLOOR`],
/// [`TEXT_FLOOR`]) unless no meaning stands out, when the words are all
/// there is to go by. A work
/// found only by its text or its meaning has to pass the query's conditions
/// too. Ties are in work id order, so two pages of one search agree.
///
/// # Arguments
///
/// * `words` - What the words found.
/// * `meaning` - What the meaning found; the caller has left out works that
///   do not stand out at all. Empty when the meaning was not read: the
///   words alone order the works then.
#[must_use]
pub fn blend(words: &WordRanking, meaning: &[MeaningMatch]) -> Vec<WordMatch> {
    let mut about: HashMap<&str, About> =
        HashMap::with_capacity(words.in_text.len() + meaning.len());
    for found in &words.in_text {
        about.entry(&found.work_id).or_default().text = found.score;
    }
    for found in meaning {
        about.entry(&found.work_id).or_default().standing = found.standing;
    }
    let words_alone = meaning.is_empty();
    let stands_alone = |told: About| words_alone || told.text >= TEXT_FLOOR || told.standing > 0.0;
    let partial_weight = if words_alone {
        PARTIAL_NAMES_WEIGHT_WITHOUT_MEANING
    } else {
        PARTIAL_NAMES_WEIGHT
    };
    let mut listed: Vec<(f32, &str)> = Vec::with_capacity(words.matches.len() + about.len());
    for found in &words.matches {
        let id = found.work_id.as_str();
        // Taken out: what is left was not found by its names.
        let told = about.remove(id).unwrap_or_default();
        if found.score >= WHOLE_NAME {
            listed.push((NAMES_WEIGHT * found.score + BESIDE_NAMES_WEIGHT, id));
        } else if words.every_word {
            let beside = BESIDE_NAMES_WEIGHT * told.beside_names();
            listed.push((NAMES_WEIGHT * found.score + beside, id));
        } else if stands_alone(told) || found.score >= NAMES_FLOOR {
            let named = partial_weight * found.score * found.score;
            listed.push((named + told.score(), id));
        }
    }
    let named = words.every_word && !words.matches.is_empty();
    for (id, told) in about {
        let clear = if named {
            told.text >= TEXT_FLOOR_BESIDE_NAMES || told.standing >= MEANING_FLOOR_BESIDE_NAMES
        } else {
            stands_alone(told)
        };
        if clear && words.allowed.as_ref().is_none_or(|ids| ids.contains(id)) {
            let score = if named {
                BESIDE_NAMES_WEIGHT * told.beside_names().max(told.text)
            } else {
                told.score()
            };
            listed.push((score, id));
        }
    }
    listed.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    listed
        .into_iter()
        .map(|(score, id)| WordMatch {
            work_id: id.to_string(),
            score,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Word matches of `(id, score)`.
    fn found(matches: &[(&str, f32)]) -> Vec<WordMatch> {
        matches
            .iter()
            .map(|(id, score)| WordMatch {
                work_id: (*id).to_string(),
                score: *score,
            })
            .collect()
    }

    /// What words found in names and in texts.
    fn words(every_word: bool, names: &[(&str, f32)], in_text: &[(&str, f32)]) -> WordRanking {
        WordRanking {
            matches: found(names),
            every_word,
            in_text: found(in_text),
            allowed: None,
        }
    }

    /// The ids of a blend, best first, with meaning matches of
    /// `(id, standing)`.
    fn order(words: &WordRanking, meaning: &[(&str, f32)]) -> Vec<String> {
        let meaning: Vec<MeaningMatch> = meaning
            .iter()
            .map(|(id, standing)| MeaningMatch {
                work_id: (*id).to_string(),
                standing: *standing,
            })
            .collect();
        let blended = blend(words, &meaning);
        assert!(blended.iter().all(|one| (0.0..=1.2).contains(&one.score)));
        blended.into_iter().map(|one| one.work_id).collect()
    }

    #[test]
    fn a_name_typed_in_full_leads_whatever_else_says() {
        assert_eq!(
            order(
                &words(
                    true,
                    &[("dune", 1.0), ("dune-messiah", 0.9)],
                    &[("arrakis", 0.9), ("in-passing", 0.3)]
                ),
                &[("arrakis", 9.0), ("loose", 1.5), ("dune-messiah", 1.0)],
            ),
            ["dune", "dune-messiah", "arrakis"]
        );
        assert_eq!(
            order(&words(true, &[("dune", 0.9)], &[]), &[("sand", 99.0)]),
            ["dune", "sand"]
        );
    }

    #[test]
    fn a_description_is_led_by_what_the_books_are_about() {
        assert_eq!(
            order(
                &words(
                    false,
                    &[("title-word", 0.5), ("slow", 0.2)],
                    &[("both", 0.5), ("text-only", 0.6), ("a-word", 0.05)]
                ),
                &[("both", 4.0), ("meaning-only", 4.5), ("loose", 1.0)],
            ),
            ["both", "text-only", "meaning-only", "loose", "title-word"]
        );
    }

    #[test]
    fn text_and_meaning_count_alike() {
        let text = blend(&words(false, &[], &[("a", 1.0)]), &[]);
        let meaning = blend(
            &WordRanking::default(),
            &[MeaningMatch {
                work_id: "a".into(),
                standing: FULL_STANDING,
            }],
        );
        assert_eq!(text, meaning);
    }

    #[test]
    fn the_words_alone_order_the_books_without_a_model() {
        let named = words(true, &[("b", 0.9), ("a", 0.9)], &[("b", 0.8), ("c", 0.5)]);
        assert_eq!(order(&named, &[]), ["a", "b", "c"], "a text parts no names");
        // Nearly a name, and nothing else vouches for the other.
        let nearly = words(false, &[("c", 0.8)], &[("d", 0.6), ("c", 0.1)]);
        assert_eq!(order(&nearly, &[]), ["c", "d"]);
        assert_eq!(order(&nearly, &[("d", 2.0)]), ["d", "c"]);
        // With nothing else to go by, a book that says one word is listed.
        let little = words(false, &[("e", 0.2)], &[("f", 0.05)]);
        assert_eq!(order(&little, &[]), ["f", "e"], "a text word tops a name's");
        assert_eq!(order(&little, &[("g", 1.0)]), ["g"]);
    }

    #[test]
    fn a_condition_holds_for_works_found_by_text_or_meaning() {
        let mut found = words(false, &[], &[("another", 0.9), ("king", 0.2)]);
        found.allowed = Some(HashSet::from(["king".to_string()]));
        assert_eq!(order(&found, &[("other", 4.0)]), ["king"]);
    }

    #[test]
    fn ties_are_in_id_order() {
        assert_eq!(
            order(&words(true, &[("b", 0.9), ("a", 0.9)], &[]), &[]),
            ["a", "b"]
        );
        assert!(blend(&WordRanking::default(), &[]).is_empty());
    }
}
