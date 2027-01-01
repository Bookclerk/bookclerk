//! How a name becomes searchable words: the one rule the index and a
//! query share, so what is stored and what is asked for always meet.
//!
//! A word ignores case and accents, drops its apostrophes (`Sorcerer's` is
//! `sorcerers`) and joins initials (`J. K.` and `JK` are both `jk`). See
//! `docs/internals/library-search.md`, *Words*.

use tantivy::tokenizer::{
    AsciiFoldingFilter, Language, LowerCaser, RawTokenizer, Stemmer, TextAnalyzer, Token,
    TokenStream, Tokenizer,
};
use unicode_normalization::UnicodeNormalization;

/// A complete filter value, as in the catalog's `fieldTerms`. Punctuation
/// inside a series position distinguishes ordinals such as 1, 1.5 and 1-5.
pub(crate) fn metadata_key(value: &str) -> String {
    value.nfkc().collect::<String>().trim().to_lowercase()
}

/// A complete language code, retaining an unfamiliar label as one value.
pub(crate) fn language_key(value: &str) -> String {
    let key = metadata_key(value);
    bookclerk_language::normalize_language(&key).unwrap_or(key)
}

/// Longest word kept, in characters. Longer runs are not names, and each
/// would cost an index term of its own.
pub(crate) const MAX_WORD_CHARS: usize = 40;

/// First character of an indexed stem. No word holds it, so a word never
/// matches another word's stem by accident.
pub(crate) const STEM_MARK: char = '\u{1}';

/// Positions left between two names of one field, so a phrase never spans
/// the end of one title and the start of the next.
const NAME_GAP: usize = 8;

/// Characters written inside a word that are not part of it.
const APOSTROPHES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{2BC}', '`'];

/// Scripts whose ordinary spelling need not put a space between words.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{0e00}'..='\u{0eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')
}

/// Split an unspaced run into overlapping pairs so an interior word is searchable.
/// Single characters remain searchable on their own.
fn split_runs(text: String) -> String {
    if !text.contains(unspaced) {
        return text;
    }
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if !unspaced(c) {
            out.push(c);
            continue;
        }
        out.push(' ');
        let mut last = c;
        let mut paired = false;
        while let Some(next) = chars.next_if(|ch| unspaced(*ch)) {
            out.push(last);
            out.push(next);
            out.push(' ');
            last = next;
            paired = true;
        }
        if !paired {
            out.push(c);
            out.push(' ');
        }
    }
    out
}

/// One word of a name and the other ways it may be typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Piece {
    /// The word itself.
    pub(crate) word: String,
    /// Other spellings indexed at the same place: `spiderman` for the
    /// `spider` of `Spider-Man`, `etranger` for `L'Étranger`.
    pub(crate) also: Vec<String>,
}

/// Folds case and accents of whole lines, and stems single words.
pub(crate) struct Folder {
    /// Lowercases and maps accented letters to plain ones.
    fold: TextAnalyzer,
    /// Cuts an English ending off a word.
    stem: TextAnalyzer,
}

impl Folder {
    /// A folder; cheap enough to make one per name or query.
    pub(crate) fn new() -> Self {
        Self {
            fold: TextAnalyzer::builder(RawTokenizer::default())
                .filter(LowerCaser)
                .filter(AsciiFoldingFilter)
                .build(),
            stem: TextAnalyzer::builder(RawTokenizer::default())
                .filter(Stemmer::new(Language::English))
                .build(),
        }
    }

    /// The one token `analyzer` makes of `text`.
    fn whole(analyzer: &mut TextAnalyzer, text: &str) -> String {
        let mut stream = analyzer.token_stream(text);
        if stream.advance() {
            std::mem::take(&mut stream.token_mut().text)
        } else {
            String::new()
        }
    }

    /// `text` in lowercase without accents, whether they were written as
    /// one character or as a letter and a combining mark.
    pub(crate) fn fold(&mut self, text: &str) -> String {
        let is_mark = |c: &char| ('\u{300}'..='\u{36F}').contains(c);
        let bare: String = text.chars().filter(|c| !is_mark(c)).collect();
        let folded = Self::whole(&mut self.fold, &bare);
        // Lowercasing can itself write a mark (`İ`).
        folded.chars().filter(|c| !is_mark(c)).collect()
    }

    /// The indexed form of `word`'s stem.
    pub(crate) fn stem(&mut self, word: &str) -> String {
        format!("{STEM_MARK}{}", Self::whole(&mut self.stem, word))
    }

    /// The words of one name, in order.
    pub(crate) fn pieces(&mut self, name: &str) -> Vec<Piece> {
        self.split(name).0
    }

    /// A condition cannot silently lose part of its phrase to a word limit.
    pub(crate) fn condition_words(&mut self, name: &str) -> Option<Vec<String>> {
        let (pieces, omitted) = self.split(name);
        (!omitted).then(|| pieces.into_iter().map(|piece| piece.word).collect())
    }

    /// Returns the indexed words and whether an oversized word was omitted.
    fn split(&mut self, name: &str) -> (Vec<Piece>, bool) {
        let folded = split_runs(self.fold(name));
        let mut pieces: Vec<Piece> = Vec::new();
        let mut omitted = false;
        // How many letters the run of initials that ends the list holds.
        let mut initials = 0_usize;
        for chunk in folded.split(char::is_whitespace) {
            let start = pieces.len();
            let mut joined = String::new();
            let mut parts = 0_usize;
            for part in chunk.split(|c: char| !c.is_alphanumeric() && !APOSTROPHES.contains(&c)) {
                let word: String = part.chars().filter(|c| c.is_alphanumeric()).collect();
                if word.is_empty() {
                    continue;
                }
                parts += 1;
                joined.push_str(&word);
                if word.chars().count() > MAX_WORD_CHARS {
                    initials = 0;
                    omitted = true;
                    continue;
                }
                let mut letters = word.chars();
                let single = letters
                    .next()
                    .is_some_and(|c| c.is_alphabetic() && !unspaced(c))
                    && letters.next().is_none();
                if single && initials > 0 {
                    if let Some(last) = pieces.last_mut() {
                        if last.word.chars().count() < MAX_WORD_CHARS {
                            last.word.push_str(&word);
                            initials += 1;
                            continue;
                        }
                    }
                }
                initials = usize::from(single);
                let also = Self::after_elision(part).into_iter().collect();
                pieces.push(Piece { word, also });
            }
            if parts == 0 && !chunk.is_empty() {
                // `X & Y` are two letters, not initials.
                initials = 0;
            }
            // A compound is also found by its parts written as one word.
            // Joined initials already are one.
            if parts > 1 && pieces.len() > start + 1 && joined.chars().count() <= MAX_WORD_CHARS {
                if let Some(first) = pieces.get_mut(start) {
                    first.also.push(joined);
                }
            }
        }
        (pieces, omitted)
    }

    /// The words of one name without their other spellings.
    pub(crate) fn words(&mut self, name: &str) -> Vec<String> {
        self.pieces(name)
            .into_iter()
            .map(|piece| piece.word)
            .collect()
    }

    /// A whole name as one term: its words, one space apart, without a
    /// leading article. Two titles with the same key read the same.
    pub(crate) fn name_key(&mut self, name: &str) -> String {
        let words = self.words(name);
        let rest = match words.split_first() {
            Some((first, rest))
                if !rest.is_empty() && ["the", "a", "an"].contains(&first.as_str()) =>
            {
                rest
            }
            _ => &words,
        };
        rest.join(" ")
    }

    /// `text` as one identifier: its letters and digits, folded, so an ISBN
    /// is the same with and without hyphens.
    pub(crate) fn code(&mut self, text: &str) -> String {
        self.fold(text)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect()
    }

    /// What follows a one- or two-letter elision (`l'étranger`,
    /// `o'brien`), since people type the word without it.
    fn after_elision(part: &str) -> Option<String> {
        let (before, after) = part.split_once(APOSTROPHES)?;
        let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).count();
        let rest: String = after.chars().filter(|c| c.is_alphanumeric()).collect();
        ((1..=2).contains(&letters(before)) && (3..=MAX_WORD_CHARS).contains(&letters(&rest)))
            .then_some(rest)
    }
}

/// Tantivy tokenizer of the name fields: each word, its other spellings and
/// their stems, all at the word's own position.
#[derive(Clone, Default)]
pub(crate) struct NameTokenizer;

/// Tantivy tokenizer of the book text field: the stem of each word and of
/// its other spellings, and nothing else. A text is long and only ever
/// searched by stem, so the words themselves would double the index for
/// nothing.
#[derive(Clone, Default)]
pub(crate) struct TextTokenizer;

impl Tokenizer for TextTokenizer {
    type TokenStream<'a> = NameTokens;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> NameTokens {
        let mut folder = Folder::new();
        let mut tokens = Vec::new();
        for (position, piece) in folder.pieces(text).into_iter().enumerate() {
            for form in std::iter::once(piece.word).chain(piece.also) {
                tokens.push(Token {
                    offset_from: 0,
                    offset_to: 0,
                    position,
                    text: folder.stem(&form),
                    position_length: 1,
                });
            }
        }
        NameTokens {
            tokens: tokens.into_iter(),
            current: Token::default(),
        }
    }
}

/// Most tokens one work's spoken words are indexed as. A long show says
/// more; its counts are then all made smaller alike, which leaves what
/// each word is worth as it is.
const MAX_SPOKEN_TOKENS: u64 = 1 << 22;

/// The value of the spoken words field for `words`, each with how often it
/// is said: a line for each, the count and the word.
/// [`SpokenTokenizer`] reads it.
pub(crate) fn spoken_value<'a>(words: impl Iterator<Item = (&'a str, u32)> + Clone) -> String {
    let all: u64 = words.clone().map(|(_, count)| u64::from(count)).sum();
    let mut value = String::new();
    for (word, count) in words {
        let count = if all > MAX_SPOKEN_TOKENS {
            (u64::from(count) * MAX_SPOKEN_TOKENS / all).max(1)
        } else {
            u64::from(count)
        };
        value.push_str(&format!("{count} {word}\n"));
    }
    value
}

/// Tantivy tokenizer of the spoken words field: the stems
/// [`TextTokenizer`] makes of each word of a [`spoken_value`], as often as
/// the word is said. A word said a thousand times is folded and stemmed
/// once.
#[derive(Clone, Default)]
pub(crate) struct SpokenTokenizer;

impl Tokenizer for SpokenTokenizer {
    type TokenStream<'a> = SpokenTokens;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> SpokenTokens {
        let mut folder = Folder::new();
        let mut stems = Vec::new();
        for (count, word) in text.lines().filter_map(|line| line.split_once(' ')) {
            let count: u32 = count.parse().unwrap_or(0);
            for piece in folder.pieces(word) {
                for form in std::iter::once(piece.word).chain(piece.also) {
                    stems.push((folder.stem(&form), count));
                }
            }
        }
        SpokenTokens {
            stems: stems.into_iter(),
            more: 0,
            current: Token::default(),
        }
    }
}

/// The tokens of a spoken words field, a stem at a time.
pub(crate) struct SpokenTokens {
    /// Stems not read yet, each with how often it is said.
    stems: std::vec::IntoIter<(String, u32)>,
    /// How many more times the current token is to be given.
    more: u32,
    /// The token last read.
    current: Token,
}

impl TokenStream for SpokenTokens {
    fn advance(&mut self) -> bool {
        while self.more == 0 {
            let Some((stem, count)) = self.stems.next() else {
                return false;
            };
            self.current.text = stem;
            self.current.offset_from = 0;
            self.current.offset_to = 0;
            self.current.position = 0;
            self.more = count;
        }
        self.more -= 1;
        true
    }

    fn token(&self) -> &Token {
        &self.current
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.current
    }
}

/// The tokens of one field value.
pub(crate) struct NameTokens {
    /// Tokens not read yet, in order.
    tokens: std::vec::IntoIter<Token>,
    /// The token last read.
    current: Token,
}

impl Tokenizer for NameTokenizer {
    type TokenStream<'a> = NameTokens;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> NameTokens {
        let mut folder = Folder::new();
        let mut tokens = Vec::new();
        let mut position = 0_usize;
        for name in text.lines() {
            for piece in folder.pieces(name) {
                let mut forms = vec![piece.word];
                forms.extend(piece.also);
                let stems: Vec<String> = forms.iter().map(|form| folder.stem(form)).collect();
                forms.extend(stems);
                for text in forms {
                    tokens.push(Token {
                        offset_from: 0,
                        offset_to: 0,
                        position,
                        text,
                        position_length: 1,
                    });
                }
                position += 1;
            }
            position += NAME_GAP;
        }
        NameTokens {
            tokens: tokens.into_iter(),
            current: Token::default(),
        }
    }
}

impl TokenStream for NameTokens {
    fn advance(&mut self) -> bool {
        match self.tokens.next() {
            Some(token) => {
                self.current = token;
                true
            }
            None => false,
        }
    }

    fn token(&self) -> &Token {
        &self.current
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of `name`, space separated.
    fn words(name: &str) -> String {
        Folder::new().words(name).join(" ")
    }

    #[test]
    fn a_name_and_what_people_type_for_it_are_the_same_words() {
        for (written, typed) in [
            (
                "Harry Potter and the Sorcerer's Stone",
                "harry potter and the sorcerers stone",
            ),
            (
                "Harry Potter and the Sorcerer\u{2019}s Stone",
                "Harry Potter and the Sorcerer's Stone",
            ),
            ("Les Mis\u{e9}rables", "les miserables"),
            ("Les Mise\u{301}rables", "les miserables"),
            ("J. K. Rowling", "JK Rowling"),
            ("J.R.R. Tolkien", "j r r tolkien"),
            ("Dune: Messiah", "dune messiah"),
            ("Sm\u{f8}rrebr\u{f8}d", "smorrebrod"),
            ("The A.B.C. Murders", "the abc murders"),
        ] {
            assert_eq!(words(written), words(typed), "{written}");
        }
        assert_eq!(words("I, Robot"), "i robot");
        assert_eq!(words(" -- \u{1f41d} "), "");
        assert_eq!(words(&"x".repeat(MAX_WORD_CHARS + 1)), "");
    }

    #[test]
    fn compounds_and_elisions_keep_their_other_spelling() {
        let mut folder = Folder::new();
        assert_eq!(folder.pieces("Spider-Man")[0].also, ["spiderman"]);
        assert_eq!(folder.pieces("L'\u{c9}tranger")[0].also, ["etranger"]);
        assert_eq!(folder.pieces("O'Brien")[0].also, ["brien"]);
        assert!(folder.pieces("Ender's Game")[0].also.is_empty());
        assert!(folder.pieces("J.K.")[0].also.is_empty());
    }

    #[test]
    fn a_name_key_drops_a_leading_article_but_never_the_whole_name() {
        let mut folder = Folder::new();
        assert_eq!(folder.name_key("The Stand"), "stand");
        assert_eq!(folder.name_key("A"), "a");
        assert_eq!(folder.name_key("It"), "it");
    }

    #[test]
    fn words_of_one_name_are_apart_from_the_next_ones() {
        let mut tokenizer = NameTokenizer;
        let mut stream = tokenizer.token_stream("Dune\nMessiah");
        let mut at = Vec::new();
        while let Some(token) = stream.next() {
            if !token.text.starts_with(STEM_MARK) {
                at.push((token.text.clone(), token.position));
            }
        }
        assert_eq!(at[0], ("dune".to_string(), 0));
        assert!(at[1].1 > 1, "{at:?}");
    }

    #[test]
    fn spoken_words_are_read_as_often_as_they_are_said() {
        let tokens = |value: &str| {
            let mut tokenizer = SpokenTokenizer;
            let mut stream = tokenizer.token_stream(value);
            let mut counts = std::collections::BTreeMap::new();
            while let Some(token) = stream.next() {
                *counts.entry(token.text.clone()).or_insert(0_u64) += 1;
            }
            counts
        };
        let stem = |word: &str| Folder::new().stem(word);
        let value =
            spoken_value([("Sorcerer's", 3), ("sorcerers", 1), ("spider-man", 2)].into_iter());
        assert_eq!(
            tokens(&value),
            [
                (stem("sorcerers"), 4),
                (stem("spider"), 2),
                (stem("spiderman"), 2),
                (stem("man"), 2),
            ]
            .into()
        );
        // More than is indexed: each word's share stays.
        let value = spoken_value([("sea", u32::MAX), ("land", u32::MAX), ("once", 1)].into_iter());
        let counts = tokens(&value);
        assert_eq!(counts[&stem("sea")], counts[&stem("land")]);
        assert_eq!(counts[&stem("once")], 1);
        assert!(counts.values().sum::<u64>() <= MAX_SPOKEN_TOKENS + 1);
        assert!(tokens("").is_empty() && tokens("many sea\nsea").is_empty());
    }
}
