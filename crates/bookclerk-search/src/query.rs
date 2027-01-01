//! What a person typed into the Library's search, read without ever
//! refusing it.
//!
//! A search box gets titles pasted from anywhere, so nothing is a syntax
//! error: `Dune: Messiah` and `[bio]` are words. A few forms mean more:
//!
//! - `author:herbert` (also `narrator:`, `series:`, `title:`, `asin:`,
//!   `isbn:`) looks in one place only;
//! - `"small gods"` keeps words together;
//! - `-abridged` or `NOT abridged` leaves matches out;
//! - `tolkien OR herbert` finds either side.
//!
//! A text of more words than a query has ([`MAX_QUERY_WORDS`]) is a pasted
//! description. Fields and exclusions still apply, but ordinary quotes
//! around a review or phrase do not require those words in a book's name.
//!
//! See `docs/internals/library-search.md`, *What a query may say*.

use crate::text::{language_key, metadata_key, Folder};

/// Most words one query is searched by; the rest are ignored. Each costs a
/// few reads of the term dictionary.
pub const MAX_QUERY_WORDS: usize = 32;

/// Most sides of `OR` one query has; the rest are ignored.
pub const MAX_ALTERNATIVES: usize = 8;

/// Least letters and digits of a product id or ISBN written with
/// separators (`978-0-441-17271-9`).
const MIN_CODE_CHARS: usize = 8;

/// Where a query may ask to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchField {
    /// The work's title and every other title it goes by.
    Title,
    /// Authors, or a podcast's hosts.
    Author,
    /// Narrators.
    Narrator,
    /// Series names.
    Series,
    /// Publisher and imprint names.
    Publisher,
    /// Genre and category labels.
    Genre,
    /// Subject headings.
    Subject,
    /// Language codes.
    Language,
    /// Edition formats.
    Media,
    /// Series ordinals.
    Position,
    /// Product ids, ASINs and ISBNs, whole.
    Identifier,
}

impl SearchField {
    /// The field `name` stands for before a colon, in any case.
    fn named(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "title" | "titles" | "other_titles" => Self::Title,
            "author" | "authors" => Self::Author,
            "narrator" | "narrators" => Self::Narrator,
            "series" => Self::Series,
            "publisher" => Self::Publisher,
            "genre" => Self::Genre,
            "subject" => Self::Subject,
            "language" => Self::Language,
            "media" => Self::Media,
            "position" => Self::Position,

            "asin" | "isbn" | "productid" | "product_id" | "identifier" | "identifiers" => {
                Self::Identifier
            }
            _ => return None,
        })
    }
}

/// Words that must be found, in one place or anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTerm {
    /// The only place to look, or `None` for all of them.
    pub field: Option<SearchField>,
    /// The words, folded; never empty.
    pub words: Vec<String>,
    /// Whether they must stand side by side, in this order.
    pub together: bool,
}

/// One side of an `OR`: everything in it has to hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Alternative {
    /// Words looked for anywhere, folded, in the order they were typed.
    pub words: Vec<String>,
    /// Fielded words and phrases a match must have.
    pub required: Vec<SearchTerm>,
    /// Fielded words and phrases a match must not have.
    pub excluded: Vec<SearchTerm>,
}

impl Alternative {
    /// Whether it asks for anything. One that only leaves things out
    /// matches nothing.
    fn asks(&self) -> bool {
        !self.words.is_empty() || !self.required.is_empty()
    }
}

/// A query, read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchText {
    /// The sides of its `OR`s; one for most queries, none for a query
    /// without a word.
    pub alternatives: Vec<Alternative>,
    /// The free text, as typed, for a search by meaning. `None` when the
    /// query names only fields or ids, or has an `OR`: those ask for names,
    /// not for what a book is about.
    pub meaning: Option<String>,
}

/// One item of the query text, before it is folded.
enum Item<'a> {
    /// A quoted run or a run without spaces, with its field and whether a
    /// `-` stood before it.
    Text {
        /// Field named before a colon.
        field: Option<SearchField>,
        /// The text inside the quotes, or the run itself.
        text: &'a str,
        /// Whether it was quoted.
        quoted: bool,
        /// Whether a `-` stood before it.
        minus: bool,
    },
    /// `OR` between two sides.
    Or,
    /// `AND`: what a space already means.
    And,
    /// `NOT`: leaves out the next item.
    Not,
}

/// Takes the next item off `rest`, or `None` at the end.
fn next_item<'a>(rest: &mut &'a str) -> Option<Item<'a>> {
    let text = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '(');
    if text.is_empty() {
        *rest = text;
        return None;
    }
    let (minus, text) = match text.strip_prefix('-') {
        Some(after) if after.starts_with(|c: char| c.is_alphanumeric() || c == '"') => {
            (true, after)
        }
        _ => (false, text),
    };
    // Inspect only this run. Looking ahead for a colon in the whole text
    // would repeatedly scan a long description with a field at the end.
    let at = text
        .find(|c: char| !c.is_ascii_alphabetic() && c != '_')
        .unwrap_or(text.len());
    let (name, suffix) = text.split_at(at);
    let (field, text) = match suffix.strip_prefix(':') {
        Some(after) if after.starts_with(|c: char| c.is_alphanumeric() || c == '"') => {
            match SearchField::named(name) {
                Some(field) => (Some(field), after),
                None => (None, text),
            }
        }
        _ => (None, text),
    };
    if let Some(inner) = text.strip_prefix('"') {
        let (quoted, after) = inner.split_once('"').unwrap_or((inner, ""));
        *rest = after;
        return Some(Item::Text {
            field,
            text: quoted,
            quoted: true,
            minus,
        });
    }
    let end = text.find(|c: char| c.is_whitespace()).unwrap_or(text.len());
    let (run, after) = text.split_at(end);
    *rest = after;
    if field.is_none() && !minus {
        match run {
            "OR" | "||" => return Some(Item::Or),
            "AND" | "&&" => return Some(Item::And),
            "NOT" => return Some(Item::Not),
            _ => {}
        }
    }
    Some(Item::Text {
        field,
        text: run,
        quoted: false,
        minus,
    })
}

/// Whether a run without spaces is an ISBN written with hyphens.
fn is_hyphened_code(run: &str) -> bool {
    run.contains('-')
        && run.chars().filter(|c| c.is_ascii_digit()).count() + 1 >= MIN_CODE_CHARS
        && run
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | 'x' | 'X'))
}

/// Builds the alternatives while the items are read.
struct Reader {
    /// Folds words.
    folder: Folder,
    /// Sides already ended by an `OR`.
    done: Vec<Alternative>,
    /// The side being read.
    current: Alternative,
    /// Its free text not folded yet. Initials (`J. K. Rowling`) are only
    /// joined when their runs are folded together.
    free: String,
    /// Words read so far, over every side.
    words: usize,
    /// A condition on the current side exceeded its limits.
    incomplete: bool,
}

impl Reader {
    /// Folds the free text collected so far into words.
    fn flush(&mut self) {
        let free = std::mem::take(&mut self.free);
        for word in self.folder.words(&free) {
            if self.words < MAX_QUERY_WORDS {
                self.words += 1;
                self.current.words.push(word);
            }
        }
    }

    /// Adds one run of free text, which is read as words later.
    fn push_free(&mut self, run: &str) {
        self.free.push(' ');
        if is_hyphened_code(run) {
            self.free.push_str(&self.folder.code(run));
        } else {
            self.free.push_str(run);
        }
    }

    /// Extracts explicit fields and exclusions from a pasted description.
    /// Ordinary quotes and conjunctions stay in the prose. Conditions use
    /// the word budget before prose, even at the end of the description.
    fn pasted(mut self, text: &str) -> SearchText {
        let mut prose = String::new();
        let mut rest = text;
        let mut start = text;
        while !rest.is_empty() {
            let before = rest;
            let Some(mut item) = next_item(&mut rest) else {
                break;
            };
            let not = matches!(item, Item::Not);
            if not {
                let Some(next) = next_item(&mut rest) else {
                    break;
                };
                item = next;
            }
            let Item::Text {
                field,
                text: value,
                quoted,
                minus,
            } = item
            else {
                continue;
            };
            // A dash on its own or a word bracketed by dashes is punctuation.
            let exclude = not || minus;
            if field.is_none()
                && (!exclude
                    || (minus && !quoted && value.ends_with('-'))
                    || !value.chars().any(char::is_alphanumeric))
            {
                continue;
            }
            let Some(term) = self.term(field, value, quoted) else {
                return SearchText::default();
            };
            if exclude {
                self.current.excluded.push(term);
            } else {
                self.current.required.push(term);
            }
            let part = start[..start.len() - before.len()].trim();
            if !part.is_empty() {
                prose.push_str(part);
                prose.push(' ');
            }
            start = rest;
        }
        prose.push_str(start.trim());
        let free = prose.trim();
        for run in free.split_whitespace() {
            self.push_free(run);
        }
        self.end_side();
        let says_something = !self.done.is_empty() && free.chars().any(char::is_alphabetic);
        SearchText {
            meaning: says_something.then(|| free.to_string()),
            alternatives: self.done,
        }
    }

    /// Ends the side being read.
    fn end_side(&mut self) {
        self.flush();
        let side = std::mem::take(&mut self.current);
        if !std::mem::take(&mut self.incomplete)
            && side.asks()
            && self.done.len() < MAX_ALTERNATIVES
        {
            self.done.push(side);
        }
    }

    /// The term an item stands for, or `None` when it holds no word or the
    /// query has enough of them.
    fn term(&mut self, field: Option<SearchField>, text: &str, quoted: bool) -> Option<SearchTerm> {
        let words = match field {
            Some(SearchField::Identifier) => vec![self.folder.code(text)],
            Some(SearchField::Language) => vec![language_key(text)],
            Some(SearchField::Position | SearchField::Media) => vec![metadata_key(text)],
            None
            | Some(
                SearchField::Author
                | SearchField::Title
                | SearchField::Narrator
                | SearchField::Series
                | SearchField::Publisher
                | SearchField::Genre
                | SearchField::Subject,
            ) => self.folder.condition_words(text)?,
        };
        if words.iter().any(String::is_empty)
            || words.len() > MAX_QUERY_WORDS.saturating_sub(self.words)
        {
            return None;
        }
        self.words += words.len();
        (!words.is_empty()).then_some(SearchTerm {
            field,
            together: quoted && words.len() > 1,
            words,
        })
    }
}

impl SearchText {
    /// Reads `query`. Every text is a query; one without a letter or digit
    /// asks for nothing.
    #[must_use]
    pub fn parse(query: &str) -> Self {
        let mut reader = Reader {
            folder: Folder::new(),
            done: Vec::new(),
            current: Alternative::default(),
            free: String::new(),
            words: 0,
            incomplete: false,
        };
        if query.split_whitespace().nth(MAX_QUERY_WORDS).is_some() {
            return reader.pasted(query);
        }
        let mut meaning = String::new();
        let mut sides = false;
        let mut not = false;
        let mut rest = query;
        while let Some(item) = next_item(&mut rest) {
            match item {
                Item::Or => {
                    sides = true;
                    not = false;
                    reader.end_side();
                }
                Item::And => {}
                Item::Not => not = true,
                Item::Text {
                    field,
                    text,
                    quoted,
                    minus,
                } => {
                    let exclude = std::mem::take(&mut not) || minus;
                    if exclude {
                        if let Some(term) = reader.term(field, text, quoted) {
                            reader.current.excluded.push(term);
                        } else if text.chars().any(char::is_alphanumeric) {
                            reader.incomplete = true;
                        }
                        continue;
                    }
                    if field.is_none() {
                        if !meaning.is_empty() {
                            meaning.push(' ');
                        }
                        meaning.push_str(text);
                    }
                    if field.is_none() && !quoted {
                        reader.push_free(text);
                    } else if let Some(term) = reader.term(field, text, quoted) {
                        reader.current.required.push(term);
                    } else if text.chars().any(char::is_alphanumeric) {
                        reader.incomplete = true;
                    }
                }
            }
        }
        reader.end_side();
        let asks_in_words = meaning.chars().any(char::is_alphabetic);
        Self {
            meaning: (!sides && asks_in_words && reader.done.len() == 1).then_some(meaning),
            alternatives: reader.done,
        }
    }

    /// Whether the query asks for nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.alternatives.is_empty()
    }

    /// Whether a match must hold more than free words: a field, a phrase or
    /// something left out. A book found by meaning alone has to pass these
    /// too.
    #[must_use]
    pub fn has_conditions(&self) -> bool {
        self.alternatives
            .iter()
            .any(|side| !side.required.is_empty() || !side.excluded.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The free words of a query with one side.
    fn words(query: &str) -> String {
        let read = SearchText::parse(query);
        assert_eq!(read.alternatives.len(), 1, "{query}: {read:?}");
        assert!(!read.has_conditions(), "{query}: {read:?}");
        read.alternatives[0].words.join(" ")
    }

    /// A term in `field`.
    fn term(field: Option<SearchField>, words: &[&str], together: bool) -> SearchTerm {
        SearchTerm {
            field,
            words: words.iter().map(ToString::to_string).collect(),
            together,
        }
    }

    #[test]
    fn a_pasted_title_is_only_words() {
        assert_eq!(words("Sorcerer's Stone"), "sorcerers stone");
        assert_eq!(words("Dune: Messiah"), "dune messiah");
        assert_eq!(words("[bio]"), "bio");
        assert_eq!(
            words("Who Goes There? (and other stories"),
            "who goes there and other stories"
        );
        assert_eq!(words("X - Y^2 ~ *"), "x y 2");
        assert_eq!(words("J. K. Rowling"), "jk rowling");
        assert_eq!(words("author: king"), "author king");
        assert_eq!(words("978-0-441-17271-9"), "9780441172719");
    }

    #[test]
    fn fields_phrases_and_exclusions_are_conditions() {
        let read = SearchText::parse("Author:\"JK Rowling\" stone -abridged NOT title:guide");
        assert_eq!(
            read.alternatives,
            [Alternative {
                words: vec!["stone".into()],
                required: vec![term(Some(SearchField::Author), &["jk", "rowling"], true)],
                excluded: vec![
                    term(None, &["abridged"], false),
                    term(Some(SearchField::Title), &["guide"], false),
                ],
            }]
        );
        assert_eq!(read.meaning.as_deref(), Some("stone"));
        let read = SearchText::parse("isbn:978-0-441-17271-9");
        assert_eq!(
            read.alternatives[0].required,
            [term(
                Some(SearchField::Identifier),
                &["9780441172719"],
                false
            )]
        );
        assert_eq!(read.meaning, None);
        let read = SearchText::parse("\"small gods");
        assert_eq!(
            read.alternatives[0].required,
            [term(None, &["small", "gods"], true)]
        );
        assert_eq!(read.meaning.as_deref(), Some("small gods"));
    }

    #[test]
    fn complete_positions_count_as_one_condition_even_in_pasted_text() {
        for prefix in [String::new(), "a long description ".repeat(MAX_QUERY_WORDS)] {
            let read =
                SearchText::parse(&format!(r#"{prefix}position:" １．５ " NOT position:1-5"#));
            assert_eq!(
                read.alternatives[0].required,
                [term(Some(SearchField::Position), &["1.5"], false)]
            );
            assert_eq!(
                read.alternatives[0].excluded,
                [term(Some(SearchField::Position), &["1-5"], false)]
            );
        }
    }

    #[test]
    fn or_splits_the_query_and_asks_for_no_meaning() {
        let read = SearchText::parse("tolkien OR frank AND herbert OR");
        let sides: Vec<String> = read
            .alternatives
            .iter()
            .map(|side| side.words.join(" "))
            .collect();
        assert_eq!(sides, ["tolkien", "frank herbert"]);
        assert_eq!(read.meaning, None);
        assert_eq!(words("trick or treat"), "trick or treat");
    }

    #[test]
    fn nothing_to_look_for_is_an_empty_query() {
        for query in [
            "",
            "   ",
            "\u{1f41d}",
            "-",
            "\"\"",
            "OR",
            "NOT",
            "-abridged",
        ] {
            assert!(SearchText::parse(query).is_empty(), "{query}");
        }
    }

    #[test]
    fn a_long_query_is_cut_not_refused() {
        let many: Vec<String> = (0..100).map(|n| format!("word{n}")).collect();
        let read = SearchText::parse(&many.join(" "));
        assert_eq!(read.alternatives[0].words.len(), MAX_QUERY_WORDS);
        let read = SearchText::parse(&many[..12].join(" OR "));
        assert_eq!(read.alternatives.len(), MAX_ALTERNATIVES);
    }

    #[test]
    fn explicit_conditions_in_pasted_prose_take_priority_over_free_words() {
        let prose = format!(
            "{} \"A triumph\" - The Times -the- sky OR the sea",
            "planet ".repeat(33)
        );
        for query in [
            format!("author:\"Frank Herbert\" {prose} -abridged"),
            format!("NOT abridged {prose} author:\"Frank Herbert\""),
        ] {
            let read = SearchText::parse(&query);
            assert_eq!(read.meaning.as_deref(), Some(prose.as_str()));
            let side = &read.alternatives[0];
            assert_eq!(side.words.len(), MAX_QUERY_WORDS - 3);
            assert_eq!(
                side.required,
                [term(Some(SearchField::Author), &["frank", "herbert"], true)]
            );
            assert_eq!(side.excluded, [term(None, &["abridged"], false)]);
        }
        let mixed = SearchText::parse(&format!("A journey -author:Herbert {prose}"));
        assert_eq!(mixed.meaning, Some(format!("A journey {prose}")));
        assert_eq!(
            mixed.alternatives[0].excluded,
            [term(Some(SearchField::Author), &["herbert"], false)]
        );
    }

    #[test]
    fn a_condition_that_cannot_fit_never_becomes_a_free_text_search() {
        let oversized = "x".repeat(41);
        for query in [
            format!("planet author:\"Herbert {oversized}\""),
            format!(
                "planet {}-author:\"Herbert {oversized}\"",
                "space ".repeat(33)
            ),
            format!("planet {}-ann", "author:herbert ".repeat(MAX_QUERY_WORDS)),
            format!(
                "planet -title:\"{}\"",
                "planet ".repeat(MAX_QUERY_WORDS + 1)
            ),
        ] {
            let read = SearchText::parse(&query);
            assert!(read.is_empty() && read.meaning.is_none(), "{query}");
        }
        let with_alternative = SearchText::parse(&format!("planet -author:{oversized} OR dune"));
        assert_eq!(with_alternative.alternatives.len(), 1);
        assert_eq!(with_alternative.alternatives[0].words, ["dune"]);
    }

    #[test]
    fn a_pasted_description_is_only_words() {
        let text = "\"A triumph\" - The Times. title: DARE you, OR will you NOT, \
             enter -the- maze? "
            .to_string()
            + &"A boy wakes in a lift. ".repeat(8);
        let read = SearchText::parse(&text);
        assert!(!read.has_conditions(), "{read:?}");
        assert_eq!(read.alternatives.len(), 1);
        assert_eq!(read.alternatives[0].words[..2], ["a", "triumph"]);
        assert_eq!(read.meaning.as_deref(), Some(text.trim()));
        assert!(SearchText::parse(&"! ".repeat(100)).is_empty());
        let numbers = SearchText::parse(&"9 ".repeat(100));
        assert!(numbers.meaning.is_none() && !numbers.is_empty());
    }
}
