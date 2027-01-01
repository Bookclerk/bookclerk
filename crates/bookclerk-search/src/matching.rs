//! The index query a [`SearchText`] becomes, and what its scores mean.
//!
//! A score says how much of what was typed a work holds, not how rare its
//! words are in the library: 0.9 is every word found as written, in the
//! title or an author; the last tenth is for a title that is the query.
//! That makes the scores of two queries comparable, which the blend with a
//! search by meaning needs ([`crate::blend`]). See
//! `docs/internals/library-search.md`, *How words are scored*.

use std::borrow::Cow;
use std::collections::BTreeSet;

use tantivy::query::{
    AllQuery, BooleanQuery, BoostQuery, ConstScoreQuery, DisjunctionMaxQuery, EnableScoring,
    FuzzyTermQuery, Occur, PhraseQuery, Query, TermQuery,
};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{Searcher, Term};

use crate::query::{Alternative, SearchField, SearchTerm, SearchText};
use crate::text::{language_key, Folder};
use crate::{Result, SearchError};

/// Words so common in names that a match may lack them.
const COMMON_WORDS: [&str; 15] = [
    "a", "an", "and", "at", "by", "for", "from", "in", "is", "of", "on", "or", "the", "to", "with",
];

/// What the words of a query are worth together when each is found as
/// written in the best place.
const WORDS_SHARE: f32 = 0.9;

/// What a title that is the query is worth on top.
const WHOLE_NAME_SHARE: f32 = 0.1;

/// What a title that holds the query's words side by side is worth on top.
const PHRASE_SHARE: f32 = 0.03;

/// How much of a title's own relevance score is added. It only orders
/// titles that hold the query equally well: the shorter one comes first.
const RELEVANCE_SHARE: f32 = 0.001;

/// What a word is worth when only its stem is found (`dragons` for
/// `dragon`).
const STEM: f32 = 0.95;

/// What a word is worth when it is only the start of the one found.
const PREFIX: f32 = 0.8;

/// What a word is worth when the one found is spelled slightly otherwise.
const MISSPELT: f32 = 0.6;

/// Least length, in characters, of a word looked for with one letter wrong.
const ONE_TYPO_CHARS: usize = 4;

/// Least length, in characters, of a word looked for with two.
const TWO_TYPOS_CHARS: usize = 8;

/// Most stems a query is looked for by in the books' texts, its rarest.
/// More of a long description changed nothing in the measured searches
/// (`docs/internals/taste-evaluation.md`).
const MAX_TEXT_WORDS: usize = 32;

/// Most stems of a query whose rarity is looked up.
const MAX_TEXT_WORDS_READ: usize = 512;

/// What a word said in a book's recordings is worth beside the same word in
/// its names or description. A book without a transcript has one place to
/// hold a word and one with a transcript two; at full worth the books with
/// one crowded out the others, at half they stand about even and most of
/// what the spoken words bring stays (`docs/internals/taste-evaluation.md`).
///
/// The average length BM25 measures a recording by is the index's: over all
/// books, those nobody listened to counting as empty. While few books have a
/// transcript each looks long and its words count for less, which is meant.
/// That is when they would crowd out the most books, and averaging over the
/// transcribed books alone found the right book less often.
const SPOKEN_WORTH: f32 = 0.5;

/// The most BM25 gives a term, as a multiple of its rarity: tantivy's
/// `k1` of 1.2, plus 1.
const BM25_MOST: f32 = 2.2;

/// The fields a query reads.
#[derive(Clone, Copy)]
pub(crate) struct Fields {
    /// The work's title.
    pub(crate) title: Field,
    /// Every other title and subtitle.
    pub(crate) other_titles: Field,
    /// Authors or hosts.
    pub(crate) authors: Field,
    /// Narrators.
    pub(crate) narrators: Field,
    /// Series names.
    pub(crate) series: Field,
    /// Publisher and imprint names.
    pub(crate) publishers: Field,
    /// Genre and category labels.
    pub(crate) genres: Field,
    /// Subject headings.
    pub(crate) subjects: Field,
    /// Language codes.
    pub(crate) languages: Field,
    /// Edition formats.
    pub(crate) media: Field,
    /// Series ordinals.
    pub(crate) positions: Field,
    /// Identifiers, one term each.
    pub(crate) identifiers: Field,
    /// Each title as one term ([`Folder::name_key`]).
    pub(crate) whole_titles: Field,
    /// Stems of what the book is about: its names and its description.
    pub(crate) text: Field,
    /// Stems of what is said in its recordings.
    pub(crate) spoken: Field,
}

impl Fields {
    /// The name fields a word is looked for in and what each is worth.
    fn names(&self, field: Option<SearchField>) -> Vec<(Field, f32)> {
        match field {
            None => vec![
                (self.title, 1.0),
                (self.authors, 1.0),
                (self.series, 0.95),
                (self.narrators, 0.85),
                (self.other_titles, 0.8),
                (self.publishers, 0.7),
                (self.genres, 0.7),
                (self.subjects, 0.7),
            ],
            Some(SearchField::Title) => vec![(self.title, 1.0), (self.other_titles, 0.8)],
            Some(SearchField::Author) => vec![(self.authors, 1.0)],
            Some(SearchField::Narrator) => vec![(self.narrators, 1.0)],
            Some(SearchField::Series) => vec![(self.series, 1.0)],
            Some(SearchField::Publisher) => vec![(self.publishers, 1.0)],
            Some(SearchField::Genre) => vec![(self.genres, 1.0)],
            Some(SearchField::Subject) => vec![(self.subjects, 1.0)],
            Some(
                SearchField::Identifier
                | SearchField::Language
                | SearchField::Media
                | SearchField::Position,
            ) => Vec::new(),
        }
    }

    /// Fields that match a complete value, with their weights and lookup
    /// terms. For a bare word, try its language code only in the language
    /// field. Explicit language filters already carry the normalized code.
    fn whole<'a>(
        &self,
        field: Option<SearchField>,
        word: &'a str,
    ) -> impl Iterator<Item = (Field, f32, Cow<'a, str>)> {
        [
            (SearchField::Identifier, self.identifiers, 1.0),
            (SearchField::Language, self.languages, 0.7),
            (SearchField::Media, self.media, 0.7),
            (SearchField::Position, self.positions, 0.7),
        ]
        .into_iter()
        .filter_map(move |(kind, place, worth)| match field {
            None if kind == SearchField::Language => {
                Some((place, worth, Cow::Owned(language_key(word))))
            }
            None => Some((place, worth, Cow::Borrowed(word))),
            Some(asked) if asked == kind => Some((place, 1.0, Cow::Borrowed(word))),
            Some(_) => None,
        })
    }
}

/// How strictly the free words of a query are required.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Strictness {
    /// Every word but the common ones.
    EveryWord,
    /// Any of them.
    AnyWord,
}

/// Turns queries into index queries against one generation of the index.
pub(crate) struct Matcher<'a> {
    /// The generation searched.
    searcher: &'a Searcher,
    /// Its fields.
    fields: Fields,
    /// Folds and stems words.
    folder: Folder,
}

/// A boxed index query.
type BoxQuery = Box<dyn Query>;

/// Maps a displayable error to [`SearchError::Index`].
fn index_error(err: impl std::fmt::Display) -> SearchError {
    SearchError::Index(err.to_string())
}

/// A number of documents as a float, to the nearest one a float holds; the
/// index holds far fewer than 2^32.
fn float(n: u64) -> f32 {
    let [a, b, c, d] = u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes();
    let high = f32::from(u16::from_be_bytes([a, b]));
    high.mul_add(65_536.0, f32::from(u16::from_be_bytes([c, d])))
}

impl<'a> Matcher<'a> {
    /// A matcher for `searcher`.
    pub(crate) fn new(searcher: &'a Searcher, fields: Fields) -> Self {
        Self {
            searcher,
            fields,
            folder: Folder::new(),
        }
    }

    /// The index query of `text`, or `None` when it asks for nothing.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the term dictionary cannot be
    /// read.
    pub(crate) fn query(
        &mut self,
        text: &SearchText,
        strictness: Strictness,
    ) -> Result<Option<BoxQuery>> {
        let mut sides = Vec::with_capacity(text.alternatives.len());
        for side in &text.alternatives {
            sides.push(self.side(side, strictness)?);
        }
        Ok(match sides.len() {
            0 => None,
            1 => sides.pop(),
            _ => Some(Box::new(DisjunctionMaxQuery::new(sides))),
        })
    }

    /// The query for books whose text or recordings hold words of `asked`,
    /// or `None` when no book's do.
    ///
    /// A match scores the share of the query its text holds, from 0 to
    /// under 1. Each stem is worth its rarity, and a book earns the more of
    /// it the more often its text says it and the shorter that text is
    /// (BM25, over the most BM25 could give). A stem said in a book's
    /// recordings is scored the same way in a field of its own, is worth [`SPOKEN_WORTH`] of that, and the better of the two places
    /// counts, so nothing is counted twice. A stem no book holds counts
    /// in the whole, so one stray word of a query in another language is a
    /// small share. Only the [`MAX_TEXT_WORDS`] rarest stems are asked for.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the term dictionary cannot be
    /// read.
    pub(crate) fn text(&mut self, asked: &str) -> Result<Option<BoxQuery>> {
        let words = self.folder.words(asked);
        let telling: Vec<&String> = words
            .iter()
            .filter(|word| !COMMON_WORDS.contains(&word.as_str()))
            .collect();
        let telling = if telling.is_empty() {
            words.iter().collect()
        } else {
            telling
        };
        let mut stems = BTreeSet::new();
        for word in telling {
            if stems.len() >= MAX_TEXT_WORDS_READ {
                break;
            }
            stems.insert(self.folder.stem(word));
        }
        let mut weighed = Vec::with_capacity(stems.len());
        for stem in stems {
            let in_text = self.count(self.fields.text, &stem)?;
            let in_spoken = self.count(self.fields.spoken, &stem)?;
            weighed.push((in_text.max(in_spoken), stem, in_text, in_spoken));
        }
        weighed.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        // Rarest first; equally rare ones in the order of their letters.
        // A name a book's text gives is as rare as the books that hold it,
        // whichever way. Those are at least as many as either place has, so
        // the counting ends at the first stem that cannot be rare enough.
        let mut rarest: Vec<(u64, String, u64, u64)> = Vec::with_capacity(MAX_TEXT_WORDS + 1);
        for (least, stem, in_text, in_spoken) in weighed {
            if rarest.len() == MAX_TEXT_WORDS && rarest.last().is_some_and(|last| last.0 < least) {
                break;
            }
            let holding = if in_text > 0 && in_spoken > 0 {
                self.in_either(&stem)?
            } else {
                least
            };
            let place = rarest.partition_point(|kept| (kept.0, &kept.1) < (holding, &stem));
            rarest.insert(place, (holding, stem, in_text, in_spoken));
            rarest.truncate(MAX_TEXT_WORDS);
        }
        let mut most = 0.0;
        let mut held: Vec<BoxQuery> = Vec::with_capacity(rarest.len());
        for (holding, stem, in_text, in_spoken) in rarest {
            let rarity = self.bm25_rarity(holding);
            most += rarity * BM25_MOST;
            // The index scores a term by its rarity in its own field.
            let mut ways: Vec<BoxQuery> = [
                (self.fields.text, in_text, 1.0),
                (self.fields.spoken, in_spoken, SPOKEN_WORTH),
            ]
            .into_iter()
            .filter(|(_, own, _)| *own > 0)
            .map(|(field, own, worth)| {
                let term = Term::from_field_text(field, &stem);
                let query = TermQuery::new(term, IndexRecordOption::WithFreqs);
                let scale = worth * rarity / self.bm25_rarity(own);
                Box::new(BoostQuery::new(Box::new(query), scale)) as BoxQuery
            })
            .collect();
            if ways.len() > 1 {
                held.push(Box::new(DisjunctionMaxQuery::new(ways)));
            } else {
                held.extend(ways.pop());
            }
        }
        if held.is_empty() {
            return Ok(None);
        }
        Ok(Some(Box::new(BoostQuery::new(
            Box::new(BooleanQuery::union(held)),
            most.max(f32::MIN_POSITIVE).recip(),
        ))))
    }

    /// How many documents hold `stem` in their text, their recordings or
    /// both. Counted as the index counts one field's: documents deleted but
    /// not merged away yet are in it.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the index cannot be read.
    fn in_either(&self, stem: &str) -> Result<u64> {
        let places = [self.fields.text, self.fields.spoken]
            .map(|field| {
                let term = Term::from_field_text(field, stem);
                Box::new(TermQuery::new(term, IndexRecordOption::Basic)) as BoxQuery
            })
            .into();
        let weight = BooleanQuery::union(places)
            .weight(EnableScoring::disabled_from_searcher(self.searcher))
            .map_err(index_error)?;
        let mut holding = 0;
        for segment in self.searcher.segment_readers() {
            let mut documents = weight.scorer(segment, 1.0).map_err(index_error)?;
            holding += u64::from(documents.count_including_deleted());
        }
        Ok(holding)
    }

    /// The inverse document frequency BM25 gives a term `holding` documents
    /// hold. As the index counts them: documents deleted but not merged
    /// away yet are in it.
    fn bm25_rarity(&self, holding: u64) -> f32 {
        let all = self
            .searcher
            .segment_readers()
            .iter()
            .map(|segment| u64::from(segment.max_doc()))
            .sum();
        let all = float(all);
        let holding = float(holding).min(all);
        (1.0 + (all - holding + 0.5) / (holding + 0.5)).ln()
    }

    /// The index query of `text`'s conditions alone: what a work found by
    /// meaning has to pass too. `None` when it has none.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError::Index`] when the term dictionary cannot be
    /// read.
    pub(crate) fn conditions(&mut self, text: &SearchText) -> Result<Option<BoxQuery>> {
        let [side] = text.alternatives.as_slice() else {
            return Ok(None);
        };
        if side.required.is_empty() && side.excluded.is_empty() {
            return Ok(None);
        }
        let mut parts: Vec<(Occur, BoxQuery)> = vec![(Occur::Must, Box::new(AllQuery))];
        for term in &side.required {
            parts.push((Occur::Must, self.term(term, 1.0)?));
        }
        for term in &side.excluded {
            parts.push((Occur::MustNot, self.excluded(term)));
        }
        Ok(Some(Box::new(BooleanQuery::new(parts))))
    }

    /// The query of one side of an `OR`.
    fn side(&mut self, side: &Alternative, strictness: Strictness) -> Result<BoxQuery> {
        let mut weights = Vec::with_capacity(side.words.len());
        for word in &side.words {
            weights.push(self.rarity(word, None)?);
        }
        let mut term_weights = Vec::with_capacity(side.required.len());
        for term in &side.required {
            let mut weight = 0.0;
            for word in &term.words {
                weight += self.rarity(word, term.field)?;
            }
            term_weights.push(weight);
        }
        let sum: f32 = weights.iter().chain(&term_weights).sum();
        let share = WORDS_SHARE / sum.max(f32::MIN_POSITIVE);

        let is_common = |word: &String| COMMON_WORDS.contains(&word.as_str());
        // `It` and `The Who` are made of common words, or nearly: a query
        // of nothing else needs them all.
        let all_common = side.words.iter().all(is_common);
        let mut parts: Vec<(Occur, BoxQuery)> = Vec::new();
        let mut any: Vec<BoxQuery> = Vec::new();
        for (word, weight) in side.words.iter().zip(&weights) {
            let query = self.word(word, None, weight * share)?;
            if is_common(word) && !all_common {
                parts.push((Occur::Should, query));
            } else if strictness == Strictness::EveryWord {
                parts.push((Occur::Must, query));
            } else {
                any.push(query);
            }
        }
        if !any.is_empty() {
            parts.push((Occur::Must, Box::new(BooleanQuery::union(any))));
        }
        for (term, weight) in side.required.iter().zip(&term_weights) {
            parts.push((Occur::Must, self.term(term, weight * share)?));
        }
        for term in &side.excluded {
            parts.push((Occur::MustNot, self.excluded(term)));
        }
        parts.extend(
            self.title_extras(side)
                .into_iter()
                .map(|q| (Occur::Should, q)),
        );
        Ok(Box::new(BooleanQuery::new(parts)))
    }

    /// What a title earns beyond holding the words: being the query,
    /// holding it as a phrase, being short.
    fn title_extras(&mut self, side: &Alternative) -> Vec<BoxQuery> {
        let mut extras: Vec<BoxQuery> = Vec::new();
        if side.words.is_empty() {
            return extras;
        }
        // A whole product id wins even when another work happens to use it as a title.
        if let [word] = side.words.as_slice() {
            extras.push(scored(exact(self.fields.identifiers, word), 0.2));
        }
        let key = self.folder.name_key(&side.words.join(" "));
        extras.push(scored(
            exact(self.fields.whole_titles, &key),
            WHOLE_NAME_SHARE,
        ));
        if side.words.len() > 1 {
            extras.push(scored(phrase(self.fields.title, &side.words), PHRASE_SHARE));
        }
        for word in &side.words {
            let term = Term::from_field_text(self.fields.title, word);
            extras.push(Box::new(BoostQuery::new(
                Box::new(TermQuery::new(term, IndexRecordOption::WithFreqs)),
                RELEVANCE_SHARE,
            )));
        }
        extras
    }

    /// The query of one fielded term or phrase, worth `score`.
    fn term(&mut self, term: &SearchTerm, score: f32) -> Result<BoxQuery> {
        if term.together {
            let mut places: Vec<BoxQuery> = self
                .fields
                .names(term.field)
                .into_iter()
                .map(|(field, worth)| scored(phrase(field, &term.words), worth * score))
                .collect();
            // The resolver stores "Second Series" as "Second". Offer the
            // same spelling as a literal phrase, only for positive series
            // filters. "The Series" and other names the resolver keeps
            // stay whole, and exclusions still require the original phrase.
            if term.field == Some(SearchField::Series) {
                if let Some((last, name)) = term.words.split_last() {
                    if last == "series"
                        && !name.is_empty()
                        && bookclerk_library::clean_series_name(&term.words.join(" "))
                            == name.join(" ")
                    {
                        places.push(scored(phrase(self.fields.series, name), score));
                    }
                }
            }
            return Ok(Box::new(DisjunctionMaxQuery::new(places)));
        }
        let mut count = 0.0_f32;
        for _ in &term.words {
            count += 1.0;
        }
        let mut parts = Vec::with_capacity(term.words.len());
        for word in &term.words {
            parts.push(self.word(word, term.field, score / count.max(1.0))?);
        }
        Ok(Box::new(BooleanQuery::intersection(parts)))
    }

    /// The query of a term to leave out: as written or by its stem, never
    /// a guess at another spelling.
    fn excluded(&mut self, term: &SearchTerm) -> BoxQuery {
        let mut places: Vec<BoxQuery> = Vec::new();
        for (field, _) in self.fields.names(term.field) {
            places.push(phrase(field, &term.words));
            if let [word] = term.words.as_slice() {
                places.push(exact(field, &self.folder.stem(word)));
            } else {
                // Named twice so that the index reads a union. It asks what
                // is left out about works before the first one that has it,
                // which a phrase on its own does not allow (tantivy 0.27
                // stops there in a debug build).
                places.push(phrase(field, &term.words));
            }
        }
        if let [word] = term.words.as_slice() {
            for (field, _, key) in self.fields.whole(term.field, word) {
                places.push(exact(field, &key));
            }
        }
        Box::new(BooleanQuery::union(places))
    }

    /// The query of one word, worth `score` as written in the best place
    /// and less the further what is found is from it.
    fn word(&mut self, word: &str, field: Option<SearchField>, score: f32) -> Result<BoxQuery> {
        let mut ways: Vec<BoxQuery> = Vec::new();
        let mut known = false;
        for (place, worth, key) in self.fields.whole(field, word) {
            let value = scored(exact(place, &key), worth * score);
            if field.is_some() {
                return Ok(value);
            }
            ways.push(value);
            known = known || self.holds(place, &key)?;
        }
        let names = self.fields.names(field);
        let stem = self.folder.stem(word);
        let chars = word.chars().count();
        // One letter starts far too many words, one ideograph does not.
        let as_start = chars > 1 || !word.is_ascii();
        // A word a description says is a word too: `morlocks` is no
        // misspelt `warlocks`.
        known = known || (field.is_none() && self.holds(self.fields.text, &stem)?);
        for (place, worth) in &names {
            let worth = worth * score;
            ways.push(scored(exact(*place, word), worth));
            ways.push(scored(exact(*place, &stem), worth * STEM));
            if as_start {
                let start = Term::from_field_text(*place, word);
                ways.push(scored(
                    Box::new(FuzzyTermQuery::new_prefix(start, 0, true)),
                    worth * PREFIX,
                ));
            }
            known = known
                || self.holds(*place, &stem)?
                || if as_start {
                    self.starts_a_word(*place, word)?
                } else {
                    self.holds(*place, word)?
                };
        }
        // Another spelling is only guessed at when the library has no such
        // word: `dune` never finds `june`.
        let typos = match chars {
            TWO_TYPOS_CHARS.. => 2,
            ONE_TYPO_CHARS.. => 1,
            _ => 0,
        };
        if !known && typos > 0 {
            for (place, worth) in names {
                let term = Term::from_field_text(place, word);
                ways.push(scored(
                    Box::new(FuzzyTermQuery::new(term, typos, true)),
                    worth * score * MISSPELT,
                ));
            }
        }
        Ok(Box::new(DisjunctionMaxQuery::new(ways)))
    }

    /// How much finding `word` says: more for a word few works hold, by the
    /// usual inverse document frequency.
    fn rarity(&mut self, word: &str, field: Option<SearchField>) -> Result<f32> {
        let mut holding = 0;
        for (place, _, key) in self.fields.whole(field, word) {
            holding = holding.max(self.count(place, &key)?);
        }
        let stem = self.folder.stem(word);
        for (place, _) in self.fields.names(field) {
            holding = holding
                .max(self.count(place, word)?)
                .max(self.count(place, &stem)?);
        }
        let all = float(self.searcher.num_docs());
        let holding = float(holding).min(all);
        Ok((1.0 + (all - holding + 0.5) / (holding + 0.5)).ln())
    }

    /// How many documents hold `text` as a term of `field`.
    fn count(&self, field: Field, text: &str) -> Result<u64> {
        self.searcher
            .doc_freq(&Term::from_field_text(field, text))
            .map_err(index_error)
    }

    /// Whether any document holds `text` as a term of `field`.
    fn holds(&self, field: Field, text: &str) -> Result<bool> {
        Ok(self.count(field, text)? > 0)
    }

    /// Whether a term of `field` starts with `text`.
    fn starts_a_word(&self, field: Field, text: &str) -> Result<bool> {
        for segment in self.searcher.segment_readers() {
            let index = segment.inverted_index(field).map_err(index_error)?;
            let mut terms = index
                .terms()
                .range()
                .ge(text.as_bytes())
                .into_stream()
                .map_err(index_error)?;
            if terms.advance() && terms.key().starts_with(text.as_bytes()) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// `query` with every match worth `score`.
fn scored(query: BoxQuery, score: f32) -> BoxQuery {
    Box::new(ConstScoreQuery::new(query, score))
}

/// Documents that hold `text` as a term of `field`.
fn exact(field: Field, text: &str) -> BoxQuery {
    Box::new(TermQuery::new(
        Term::from_field_text(field, text),
        IndexRecordOption::Basic,
    ))
}

/// Documents that hold `words` side by side in `field`.
fn phrase(field: Field, words: &[String]) -> BoxQuery {
    match words {
        [word] => exact(field, word),
        _ => Box::new(PhraseQuery::new(
            words
                .iter()
                .map(|word| Term::from_field_text(field, word))
                .collect(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_number_of_documents_keeps_its_low_digits() {
        for (n, read) in [
            (0, 0.0),
            (65_535, 65_535.0),
            (65_536, 65_536.0),
            (70_000, 70_000.0),
            (100_000, 100_000.0),
            (16_777_215, 16_777_215.0),
        ] {
            assert!((float(n) - read).abs() < f32::EPSILON, "{n}");
        }
        assert!(float(u64::MAX) > 4.0e9);
    }
}
