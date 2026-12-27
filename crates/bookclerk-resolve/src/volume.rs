//! Which book of a series a listing is, read from its title and its place.
//!
//! Stores title and number one book differently: Audible sells `Children of
//! Ruin: Children of Time, Book 2` where Chirp sells `Children of Ruin`.
//! [`BookTitle::same_book`] tells whether two titles at one place in one
//! series name one book, and says no whenever either is a box set, a part of
//! a longer recording, or a dramatisation the other is not.
//!
//! A title alone never makes two books one: callers compare titles only
//! between listings that already share an author, a series and a place.

use crate::labels::{
    names_dramatisation, series_key, strip_dramatisation_note, strip_edition_marker,
};
use crate::normalize::clean_title;

/// Words before a number that make it a book's place in a series.
const PLACE_WORDS: [&str; 7] = ["book", "bk", "volume", "vol", "no", "number", "novel"];

/// Numbers stores spell out in a title, from one.
const NUMBER_WORDS: [&str; 12] = [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
    "twelve",
];

/// Phrases that name several books sold as one, as cleaned words.
const BOX_SET_WORDS: [&[&str]; 10] = [
    &["box", "set"],
    &["boxed", "set"],
    &["boxset"],
    &["omnibus"],
    &["bundle"],
    &["complete", "series"],
    &["complete", "collection"],
    &["complete", "trilogy"],
    &["complete", "saga"],
    &["trilogy", "collection"],
];

/// What a position label says about where in its series a listing stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// One place, such as `2`, `2.5` or `Book 2`.
    One(f64),
    /// Several places, such as `1-3` or `1 & 3`: a box set. Each is a run
    /// from its first to its last place, which are equal for a single one.
    Several(Vec<(f64, f64)>),
}

/// What stands between two numbers of a position label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Between {
    /// `1-3`, `1 to 3`: the places between them too.
    Range,
    /// `1 & 3`, `1, Book 3`: these two.
    List,
    /// Other words (`1 of 3`): what follows is no place.
    Other,
}

impl Between {
    /// Reads the text between two numbers.
    fn read(text: &str) -> Self {
        let lower = text.to_lowercase();
        let mut joining = words(&lower);
        joining.retain(|word| !PLACE_WORDS.contains(word) && !["books", "and"].contains(word));
        match joining.as_slice() {
            [] if lower.contains(['-', '\u{2013}', '\u{2014}'])
                && !lower.contains([',', '&', '+', ';']) =>
            {
                Self::Range
            }
            [] => Self::List,
            ["to" | "through" | "thru"] => Self::Range,
            _ => Self::Other,
        }
    }
}

impl Place {
    /// Reads a position label.
    ///
    /// # Arguments
    ///
    /// * `label` - The position as a store gave it (`1`, `2.5`, `1-3`,
    ///   `1 & 3`).
    ///
    /// # Returns
    ///
    /// `None` when the label has no number.
    #[must_use]
    pub fn read(label: &str) -> Option<Self> {
        let mut runs: Vec<(f64, f64)> = Vec::new();
        let mut between = String::new();
        for piece in label.split_inclusive(|c: char| !c.is_ascii_digit() && c != '.') {
            let digits = piece.trim_end_matches(|c: char| !c.is_ascii_digit());
            let number = digits.trim_matches('.').parse::<f64>().ok();
            let Some(number) = number.filter(|n| n.is_finite()) else {
                between.push_str(piece);
                continue;
            };
            match (runs.last_mut(), Between::read(&between)) {
                (None, _) => runs.push((number, number)),
                (Some((_, last)), Between::Range) => *last = last.max(number),
                (Some(_), Between::List) => runs.push((number, number)),
                (Some(_), Between::Other) => break,
            }
            between = piece[digits.len()..].to_string();
        }
        runs.dedup();
        match runs.as_slice() {
            [] => None,
            [(first, last)] if first >= last => Some(Self::One(*first)),
            _ => Some(Self::Several(runs)),
        }
    }

    /// Whether `at` is this place or one of these.
    #[must_use]
    pub fn covers(&self, at: f64) -> bool {
        match self {
            Self::One(place) => *place == at,
            Self::Several(runs) => runs.iter().any(|(first, last)| *first <= at && at <= *last),
        }
    }
}

/// The words of a cleaned text, without punctuation.
fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '.')
        .map(|w| w.trim_matches('.'))
        .filter(|w| !w.is_empty())
        .collect()
}

/// The number a word spells, in digits or letters.
fn number(word: &str) -> Option<u32> {
    if let Ok(n) = word.parse::<u32>() {
        return Some(n);
    }
    let at = NUMBER_WORDS.iter().position(|w| *w == word)?;
    u32::try_from(at + 1).ok()
}

/// Whether `word` is a book's number, whole or like `2.5`.
fn is_place_number(word: &str) -> bool {
    number(word).is_some() || word.parse::<f64>().is_ok_and(f64::is_finite)
}

/// `text` without a trailing `Book 2` or `#2`, and whether it had one.
fn without_place(text: &str) -> (Vec<&str>, bool) {
    let mut all = words(text);
    let hash = text.rsplit_once('#').is_some_and(|(_, after)| {
        let after = after.trim();
        !after.is_empty() && is_place_number(after)
    });
    match all.as_slice() {
        [.., word, last] if is_place_number(last) && PLACE_WORDS.contains(word) => {
            all.truncate(all.len() - 2);
            (all, true)
        }
        [.., last] if hash && is_place_number(last) => {
            all.truncate(all.len() - 1);
            (all, true)
        }
        _ => (all, false),
    }
}

/// A listing's title, read for which book of its series it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookTitle {
    /// The title proper, cleaned: without subtitle, series label or notes.
    name: String,
    /// What follows it, cleaned: every subtitle but the series' name and
    /// those that only describe the book (`a novel`). `None` when nothing
    /// is left.
    subtitle: Option<String>,
    /// The part of a longer recording, as `1` of `Some(3)`.
    part: Option<(u32, Option<u32>)>,
    /// Whether it says it is a dramatisation.
    dramatised: bool,
    /// Whether it names several books sold as one.
    box_set: bool,
}

impl BookTitle {
    /// Reads `title`, a book of the series named `series`.
    ///
    /// # Arguments
    ///
    /// * `title` - The display title, HTML entities decoded.
    /// * `series` - The series' name.
    #[must_use]
    pub fn read(title: &str, series: &str) -> Self {
        let dramatised = names_dramatisation(title);
        // The notes in brackets say how it is sold; the part is one of them.
        let lower = title.to_lowercase();
        let all = words(&lower);
        let part = all
            .windows(3)
            .find_map(|w| match w {
                [n, "of", total] => Some((number(n)?, Some(number(total)?))),
                _ => None,
            })
            .or_else(|| {
                all.windows(2).find_map(|w| match w {
                    ["part", n] => Some((number(n)?, None)),
                    _ => None,
                })
            });
        let box_set = BOX_SET_WORDS
            .iter()
            .any(|phrase| all.windows(phrase.len()).any(|w| w == *phrase))
            || all
                .windows(2)
                .any(|w| matches!(w, ["books", n] if number(n).is_some()));

        let bare = strip_dramatisation_note(title).unwrap_or(title);
        let bare = strip_edition_marker(bare);
        // Whole, so each piece between the marks can be told apart.
        let cleaned = clean_title(bare, true);
        let label = words(&series_key(series)).join(" ");
        let pieces: Vec<&str> = cleaned
            .split(": ")
            .flat_map(|piece| piece.split(" - "))
            .map(str::trim)
            .filter(|piece| !piece.is_empty())
            .collect();
        // `Children of Time, Book 2` and `Children of Time 2` are labels;
        // the series' name alone may be a book's title too.
        let is_label = |piece: &str| {
            if label.is_empty() {
                return false;
            }
            let (rest, numbered) = without_place(piece);
            let rest = series_key(&rest.join(" "));
            let rest = words(&rest).join(" ");
            if numbered {
                return rest.is_empty() || rest == label;
            }
            words(piece)
                .split_last()
                .is_some_and(|(last, before)| is_place_number(last) && before.join(" ") == label)
        };
        let mut named = pieces.iter().filter(|piece| !is_label(piece)).map(|piece| {
            let (rest, _) = without_place(piece);
            if rest.is_empty() {
                words(piece).join(" ")
            } else {
                rest.join(" ")
            }
        });
        let mut name = named
            .next()
            .or_else(|| pieces.first().map(|piece| words(piece).join(" ")))
            .unwrap_or_default();
        let is_series =
            |text: &str| !label.is_empty() && words(&series_key(text)).join(" ") == label;
        // All that is left can tell two books apart, not only the first
        // (`Star Wars: The High Republic: Light of the Jedi`).
        let mut rest = named.filter(|text| !is_plain_subtitle(text, &label) && !is_series(text));
        // The series' name alone is the title of its first book, or a label
        // before the title (`Mistborn: The Final Empire`).
        if is_series(&name) {
            if let Some(title) = rest.next() {
                name = title;
            }
        }
        let subtitle: Vec<String> = rest.collect();
        Self {
            name,
            subtitle: (!subtitle.is_empty()).then(|| subtitle.join(": ")),
            part,
            dramatised,
            box_set,
        }
    }

    /// Whether it names several books sold as one.
    #[must_use]
    pub fn is_box_set(&self) -> bool {
        self.box_set
    }

    /// Whether a subtitle narrows it down. A title without one can name the
    /// same book as each of two that differ ([`Self::same_book`]), so read
    /// those with one first when gathering copies.
    #[must_use]
    pub fn has_subtitle(&self) -> bool {
        self.subtitle.is_some()
    }

    /// Whether this and `other`, at one place in one series by one author,
    /// name one book.
    ///
    /// # Returns
    ///
    /// `false` when either is a box set, when only one is a dramatisation or
    /// a given part of a longer recording, when their titles differ, and
    /// when both have a subtitle and those differ.
    #[must_use]
    pub fn same_book(&self, other: &Self) -> bool {
        let subtitles_agree = match (&self.subtitle, &other.subtitle) {
            (Some(a), Some(b)) => a == b,
            (None, _) | (_, None) => true,
        };
        !self.box_set
            && !other.box_set
            && self.dramatised == other.dramatised
            && self.part == other.part
            && !self.name.is_empty()
            && self.name == other.name
            && subtitles_agree
    }
}

/// Whether a subtitle only says what kind of book it is, as `a novel` and
/// `a Mistborn novel` do. Any other one may tell two books apart, also when
/// it starts with an article (`A Beginning`, `An Ending`).
///
/// # Arguments
///
/// * `text` - The subtitle in the words a title is compared by.
/// * `label` - The series' name in the same form; empty when it has none.
fn is_plain_subtitle(text: &str, label: &str) -> bool {
    /// The kinds of book that stores name this way.
    const KINDS: [&str; 8] = [
        "novel",
        "novella",
        "novelette",
        "memoir",
        "thriller",
        "mystery",
        "romance",
        "short story",
    ];
    let Some(kind) = text.strip_prefix("a ").or_else(|| text.strip_prefix("an ")) else {
        return false;
    };
    KINDS.iter().any(|known| {
        kind == *known
            || !label.is_empty()
                && (kind.strip_suffix(known).map(str::trim_end) == Some(label)
                    || kind
                        .strip_prefix(known)
                        .and_then(|rest| rest.strip_prefix(" of "))
                        .is_some_and(|of| of.strip_prefix("the ").unwrap_or(of) == label))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether two titles of `series` name one book.
    fn same(series: &str, a: &str, b: &str) -> bool {
        let (a, b) = (BookTitle::read(a, series), BookTitle::read(b, series));
        assert_eq!(a.same_book(&b), b.same_book(&a));
        a.same_book(&b)
    }

    #[test]
    fn a_series_label_or_subtitle_does_not_make_another_book() {
        for title in [
            "Children of Ruin",
            "Children of Ruin: Children of Time, Book 2",
            "Children of Ruin - Children of Time #2",
            "Children of Time, Book Two: Children of Ruin",
            "Children of Time 2: Children of Ruin",
            "Children of Ruin (Unabridged)",
            "Children of Ruin, Book 2",
            "Children of Ruin: A Novel",
            "Children of Ruin: A Children of Time Novel",
            "Children of Ruin: A Novel of Children of Time",
        ] {
            assert!(
                same("Children of Time", title, "Children of Ruin"),
                "{title}"
            );
        }
    }

    #[test]
    fn a_subtitle_with_an_article_still_tells_two_books_apart() {
        for series in ["Saga", "The Long War"] {
            assert!(!same(series, "Saga: A Beginning", "Saga: An Ending"));
            assert!(!same(series, "Saga: A Love Story", "Saga: A Ghost Story"));
        }
        assert!(same(
            "The Empyrean",
            "Fourth Wing: A Novel of the Empyrean",
            "Fourth Wing: A Novel"
        ));
    }

    #[test]
    fn every_subtitle_tells_two_books_apart() {
        let series = "The High Republic";
        let light = "Star Wars: The High Republic: Light of the Jedi";
        assert!(!same(
            series,
            light,
            "Star Wars: The High Republic: Into the Dark"
        ));
        assert!(same(series, light, "Star Wars: Light of the Jedi: A Novel"));
        assert!(same(
            series,
            "The High Republic: Light of the Jedi",
            "Light of the Jedi"
        ));
        assert!(!same(
            "Saga",
            "Star Wars: A Novel: Alliances",
            "Star Wars: A Novel: Treason"
        ));
    }

    #[test]
    fn a_book_named_like_its_series_is_told_from_a_label() {
        let series = "Children of Time";
        assert!(same(
            series,
            "Children of Time",
            "Children of Time: A Novel"
        ));
        assert!(same(
            series,
            "Children of Time",
            "Children of Time: Children of Time, Book 1"
        ));
        assert!(same(
            "Mistborn",
            "Mistborn: The Final Empire",
            "The Final Empire"
        ));
        assert!(!same(
            "Mistborn",
            "Mistborn: The Final Empire",
            "Mistborn: Secret History"
        ));
        assert!(!same("Mistborn", "Mistborn", "Mistborn: Secret History"));
    }

    #[test]
    fn box_sets_parts_and_dramatisations_stay_apart() {
        for (a, b) in [
            ("The Final Empire", "The Final Empire: Box Set"),
            ("The Final Empire Omnibus", "The Final Empire Omnibus"),
            ("Mistborn: Books 1-3", "Mistborn"),
            ("The Final Empire (1 of 3)", "The Final Empire"),
            ("The Final Empire (1 of 3)", "The Final Empire (2 of 3)"),
            ("The Final Empire, Part 1", "The Final Empire, Part 2"),
            (
                "The Final Empire [Dramatized Adaptation]",
                "The Final Empire",
            ),
        ] {
            assert!(!same("Mistborn", a, b), "{a} / {b}");
        }
        assert!(same(
            "Mistborn",
            "The Final Empire (1 of 3) [Dramatized Adaptation]",
            "The Final Empire (1 of 3) (Dramatized Adaptation)"
        ));
    }

    #[test]
    fn a_title_that_is_only_a_number_or_a_label_still_reads() {
        assert!(same("Dungeon", "Dungeon, Book 2", "Dungeon, Book 2"));
        assert!(!same("Space", "2001", "2010"));
        assert!(!same("", "", ""));
        assert!(!same("Oz", "Fahrenheit 451", "Fahrenheit"));
    }

    #[test]
    fn two_different_subtitles_make_two_books() {
        assert!(!same(
            "Thrawn",
            "Star Wars: Alliances",
            "Star Wars: Treason"
        ));
        assert!(same("Thrawn", "Star Wars: Treason", "Star Wars: Treason"));
    }

    #[test]
    fn a_place_is_one_number_or_a_range() {
        for (label, place) in [
            ("2", Some(Place::One(2.0))),
            ("2.0", Some(Place::One(2.0))),
            ("Book 2.5", Some(Place::One(2.5))),
            ("1-3", Some(Place::Several(vec![(1.0, 3.0)]))),
            ("Books 1 to 3", Some(Place::Several(vec![(1.0, 3.0)]))),
            ("1 \u{2013} 3", Some(Place::Several(vec![(1.0, 3.0)]))),
            ("1 & 3", Some(Place::Several(vec![(1.0, 1.0), (3.0, 3.0)]))),
            (
                "1-3, 5 and 7",
                Some(Place::Several(vec![(1.0, 3.0), (5.0, 5.0), (7.0, 7.0)])),
            ),
            ("2 of 5", Some(Place::One(2.0))),
            ("3-1", Some(Place::One(3.0))),
            ("2-2", Some(Place::One(2.0))),
            ("1.2.3", None),
            ("prequel", None),
            ("", None),
        ] {
            assert_eq!(Place::read(label), place, "{label}");
        }
    }
}
