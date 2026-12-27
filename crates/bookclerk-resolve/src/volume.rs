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

use std::collections::BTreeSet;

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

/// Roman numerals, from one: how some stores number parts and volumes.
const ROMAN_NUMBERS: [&str; 20] = [
    "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv", "xv",
    "xvi", "xvii", "xviii", "xix", "xx",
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

/// The longest run of places read as the books of one set.
const MAX_RUN: u8 = 100;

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

    /// The places it names one by one: the ends of each run and the whole
    /// numbers between them. A run of more than a hundred places is left
    /// out, as no set of books is that long.
    #[must_use]
    pub fn named(&self) -> Vec<f64> {
        let runs = match self {
            Self::One(place) => return vec![*place],
            Self::Several(runs) => runs,
        };
        let mut places = Vec::new();
        for (first, last) in runs {
            if last - first > f64::from(MAX_RUN) {
                continue;
            }
            places.extend([*first, *last]);
            places.extend(
                (0..=MAX_RUN)
                    .map(|n| first.ceil() + f64::from(n))
                    .take_while(|at| at < last),
            );
        }
        places.sort_by(f64::total_cmp);
        places.dedup();
        places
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

/// The number a word spells, in digits, letters or Roman numerals. Only for
/// a word that follows one saying it is a number: `I` is a word too.
fn numeral(word: &str) -> Option<u32> {
    number(word).or_else(|| {
        let at = ROMAN_NUMBERS.iter().position(|w| *w == word)?;
        u32::try_from(at + 1).ok()
    })
}

/// A book's number, whole or like `2.5`, in one spelling. `None` when
/// `word` is no number.
fn place_number(word: &str) -> Option<String> {
    if let Some(n) = number(word) {
        return Some(n.to_string());
    }
    let n = word.parse::<f64>().ok().filter(|n| n.is_finite())?;
    Some(n.to_string())
}

/// `text` without a trailing `Book 2` or `#2`, and the number that had.
fn without_place(text: &str) -> (Vec<&str>, Option<String>) {
    let mut all = words(text);
    let hash = text.rsplit_once('#').is_some_and(|(_, after)| {
        let after = after.trim();
        !after.is_empty() && place_number(after).is_some()
    });
    let (drop, place) = match all.as_slice() {
        [.., word, last] if PLACE_WORDS.contains(word) => (
            2,
            place_number(last).or_else(|| numeral(last).map(|n| n.to_string())),
        ),
        [.., last] if hash => (1, place_number(last)),
        _ => (0, None),
    };
    if place.is_some() {
        all.truncate(all.len().saturating_sub(drop));
    }
    (all, place)
}

/// The part of a longer recording a title's lower-cased words name: its
/// number, and of how many.
///
/// A number that cannot be read stays the word it is, so `Part Alpha` and
/// `Part Omega` are two parts.
fn read_part(all: &[&str]) -> Option<(String, Option<u32>)> {
    all.windows(3)
        .find_map(|w| match w {
            [n, "of", total] => Some((numeral(n)?.to_string(), Some(numeral(total)?))),
            _ => None,
        })
        .or_else(|| {
            all.windows(2).find_map(|w| match w {
                ["part" | "pt", n] if *n != "of" => Some((
                    numeral(n).map_or_else(|| (*n).to_string(), |n| n.to_string()),
                    None,
                )),
                _ => None,
            })
        })
}

/// Whether a title's lower-cased words number several books, as `Books 1-3`,
/// `Books I to III` and `Volumes I & II` do.
///
/// One Roman numeral is not enough: `The Books I Love` is a title.
fn names_several_places(all: &[&str]) -> bool {
    all.iter().enumerate().any(|(at, word)| {
        if !["books", "volumes", "vols"].contains(word) {
            return false;
        }
        let mut after = all[at + 1..].iter().copied();
        let Some(first) = after.next() else {
            return false;
        };
        let joined = |word: &&str| !["to", "through", "thru", "and"].contains(word);
        number(first).is_some()
            || numeral(first).is_some() && after.find(joined).and_then(numeral).is_some()
    })
}

/// The texts in parentheses, which [`clean_title`] leaves out. One that is
/// not closed runs to the end.
fn parenthesised(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once('(') {
        let (note, next) = after.split_once(')').unwrap_or((after, ""));
        found.push(note);
        rest = next;
    }
    found
}

/// Whether a text in parentheses says only how the recording is sold or
/// which part it is, both of which are read from the whole title.
fn is_sales_note(note: &str) -> bool {
    let lower = note.to_lowercase();
    names_dramatisation(note)
        || strip_edition_marker(&format!("x ({note})")) == "x"
        || matches!(
            words(&lower).as_slice(),
            [_, "of", _] | ["part" | "pt", _] | ["part" | "pt", _, "of", _]
        ) && read_part(&words(&lower)).is_some()
}

/// A listing's title with the subtitle the store gives apart from it, as
/// [`BookTitle::read`] takes it.
///
/// # Arguments
///
/// * `title` - The display title.
/// * `subtitle` - The subtitle, when the store has one.
///
/// # Returns
///
/// `title` alone when it ends in that subtitle already.
#[must_use]
pub fn title_with_subtitle(title: &str, subtitle: Option<&str>) -> String {
    let Some(subtitle) = subtitle.map(str::trim).filter(|text| !text.is_empty()) else {
        return title.to_string();
    };
    let (lower, end) = (title.to_lowercase(), subtitle.to_lowercase());
    let repeated = lower
        .trim_end_matches([')', ' '])
        .strip_suffix(end.trim_end_matches([')', ' ']))
        .is_some_and(|before| {
            before
                .trim_end()
                .ends_with([':', '-', '\u{2013}', '\u{2014}', '('])
        });
    if repeated {
        return title.to_string();
    }
    format!("{title}: {subtitle}")
}

/// A piece of a title: its words without a trailing `Book 2`, and that
/// number.
struct Piece {
    /// The words.
    text: String,
    /// The number, in one spelling.
    place: Option<String>,
}

impl Piece {
    /// The words with the number, which tells two pieces of one text apart.
    fn whole(self) -> String {
        match self.place {
            Some(place) => format!("{} {place}", self.text),
            None => self.text,
        }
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
    /// What it says in parentheses, cleaned, but how it is sold: `None`
    /// when nothing is left.
    note: Option<String>,
    /// The numbers it gives the book, in one spelling each.
    places: BTreeSet<String>,
    /// The part of a longer recording, as `1` of `Some(3)`.
    part: Option<(String, Option<u32>)>,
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
        let part = read_part(&all);
        let box_set = BOX_SET_WORDS
            .iter()
            .any(|phrase| all.windows(phrase.len()).any(|w| w == *phrase))
            || names_several_places(&all);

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
        let is_series =
            |text: &str| !label.is_empty() && words(&series_key(text)).join(" ") == label;
        // `Children of Time, Book 2` and `Children of Time 2` are labels;
        // the series' name alone may be a book's title too. The number of
        // a label, or `None` when the piece is none.
        let label_place = |piece: &str| -> Option<String> {
            let (rest, place) = without_place(piece);
            if place.is_some() {
                let rest = rest.join(" ");
                return place.filter(|_| rest.is_empty() || is_series(&rest));
            }
            let all = words(piece);
            // `Book One of the Stormlight Archive`.
            if let [word, n, "of" | "in", of @ ..] = all.as_slice() {
                let bare = of.strip_prefix(&["the"]).unwrap_or(of);
                if PLACE_WORDS.contains(word)
                    && [of, bare].iter().any(|name| is_series(&name.join(" ")))
                {
                    return place_number(n).or_else(|| numeral(n).map(|n| n.to_string()));
                }
            }
            let (last, before) = all.split_last()?;
            place_number(last).filter(|_| !label.is_empty() && before.join(" ") == label)
        };
        let mut places = BTreeSet::new();
        let mut named = Vec::new();
        for piece in &pieces {
            if let Some(place) = label_place(piece) {
                places.insert(place);
                continue;
            }
            let (rest, place) = without_place(piece);
            named.push(Piece {
                text: rest.join(" "),
                place,
            });
        }
        let mut named = named.into_iter();
        let mut name = named.next().unwrap_or_else(|| Piece {
            text: pieces
                .first()
                .map(|piece| words(piece).join(" "))
                .unwrap_or_default(),
            place: None,
        });
        // All that is left can tell two books apart, not only the first
        // (`Star Wars: The High Republic: Light of the Jedi`).
        let tells = |text: &str| !is_plain_subtitle(text, &label) && !is_series(text);
        let mut rest = named.filter(|piece| tells(&piece.text));
        // The series' name alone is the title of its first book, or a label
        // before the title (`Mistborn: The Final Empire`).
        if is_series(&name.text) {
            if let Some(title) = rest.next() {
                name = title;
            }
        }
        places.extend(name.place.take());
        let subtitle: Vec<String> = rest.map(Piece::whole).collect();
        let mut notes = Vec::new();
        for note in parenthesised(bare) {
            if is_sales_note(note) {
                continue;
            }
            let note = clean_title(note, true);
            if let Some(place) = label_place(&note) {
                places.insert(place);
                continue;
            }
            let text = words(&note).join(" ");
            if !text.is_empty() && tells(&text) {
                notes.push(text);
            }
        }
        Self {
            name: name.text,
            subtitle: (!subtitle.is_empty()).then(|| subtitle.join(": ")),
            note: (!notes.is_empty()).then(|| notes.join(": ")),
            places,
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

    /// How many things beside its name narrow it down. A title with fewer
    /// can name the same book as each of two that differ
    /// ([`Self::same_book`]), so read those with most first when gathering
    /// copies.
    #[must_use]
    pub fn detail(&self) -> usize {
        usize::from(self.subtitle.is_some()) + usize::from(self.note.is_some()) + self.places.len()
    }

    /// Whether this and `other`, at one place in one series by one author,
    /// name one book.
    ///
    /// # Returns
    ///
    /// `false` when either is a box set, when only one is a dramatisation or
    /// a given part of a longer recording, when their titles differ, and
    /// when both have a subtitle, a note in parentheses or a number and
    /// those differ.
    #[must_use]
    pub fn same_book(&self, other: &Self) -> bool {
        !self.box_set && !other.box_set && self.same_name(other) && self.details_agree(other)
    }

    /// Whether this and `other` share a name but say different things
    /// beside it, as `Star Wars: Alliances` and `Star Wars: Treason` do: two
    /// books, also when a third title (`Star Wars`) fits both.
    #[must_use]
    pub fn contradicts(&self, other: &Self) -> bool {
        self.same_name(other) && !self.details_agree(other)
    }

    /// Whether both have one name, for one part of one kind of recording.
    fn same_name(&self, other: &Self) -> bool {
        self.dramatised == other.dramatised
            && self.part == other.part
            && !self.name.is_empty()
            && self.name == other.name
    }

    /// Whether what both say beside the name is alike.
    fn details_agree(&self, other: &Self) -> bool {
        let agree = |a: &Option<String>, b: &Option<String>| match (a, b) {
            (Some(a), Some(b)) => a == b,
            (None, _) | (_, None) => true,
        };
        agree(&self.subtitle, &other.subtitle)
            && agree(&self.note, &other.note)
            && (self.places.is_subset(&other.places) || other.places.is_subset(&self.places))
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
            "Children of Ruin: Book Two of Children of Time",
            "Children of Ruin: Volume II in the Children of Time Series",
            "Children of Ruin: Book 2 of the Children of Time",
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
    fn a_subtitle_given_apart_is_part_of_the_title() {
        let full = title_with_subtitle;
        assert_eq!(full("Journey", None), "Journey");
        assert_eq!(full("Journey", Some(" ")), "Journey");
        assert_eq!(full("Journey", Some("Dawn")), "Journey: Dawn");
        assert_eq!(full("Journey: Dawn", Some("dawn")), "Journey: Dawn");
        assert_eq!(full("Journey (Dawn)", Some("Dawn")), "Journey (Dawn)");
        assert_eq!(full("The Dawn", Some("Dawn")), "The Dawn: Dawn");
        let told = |a, b| !same("Saga", &full("Journey", Some(a)), &full("Journey", Some(b)));
        assert!(told("Dawn", "Dusk"));
        assert!(told("Part 1", "Part 2"));
        assert!(!told("A Novel", "Saga, Book 1"));
        assert!(same(
            "Saga",
            &full("Journey (Unabridged)", Some("Dawn")),
            "Journey: Dawn"
        ));
    }

    #[test]
    fn a_label_names_its_places_one_by_one() {
        let named = |label: &str| Place::read(label).unwrap().named();
        assert_eq!(named("2.5"), [2.5]);
        assert_eq!(named("1-3"), [1.0, 2.0, 3.0]);
        assert_eq!(named("0.5-2"), [0.5, 1.0, 2.0]);
        assert_eq!(named("1-2 & 5"), [1.0, 2.0, 5.0]);
        assert_eq!(named("1-999999999999 & 5"), [5.0]);
    }

    #[test]
    fn a_title_that_numbers_several_books_is_a_box_set() {
        for title in [
            "Journey: Books 1-3",
            "Journey: Books One to Three",
            "Journey: Books I\u{2013}III",
            "Journey: Books I to III",
            "Journey (Books IV, V & VI)",
            "Journey: Volumes I and II",
            "Journey, Vols. 1-2",
        ] {
            assert!(BookTitle::read(title, "Saga").is_box_set(), "{title}");
            assert!(!same("Saga", title, "Journey"), "{title}");
        }
        for title in ["The Books I Love", "Journey, Book I", "Books"] {
            assert!(!BookTitle::read(title, "Saga").is_box_set(), "{title}");
        }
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
    fn parts_and_volumes_stay_apart_however_they_are_numbered() {
        let first = "Journey (Part I): Saga, Book 1";
        for (a, b) in [
            (first, "Journey (Part II)"),
            (first, "Journey"),
            ("Journey (Part Alpha)", "Journey (Part Omega)"),
            ("Journey (Pt. 1)", "Journey (Pt. 2)"),
            ("Journey (I of II)", "Journey (II of II)"),
            ("Journey (Volume I)", "Journey (Volume II)"),
            ("Journey (Volume 1)", "Journey (Volume 2)"),
            ("Journey, Volume 1", "Journey, Volume 2"),
            ("Journey (Disc A)", "Journey (Disc B)"),
            (
                "Journey, Volume 1: Saga, Book 3",
                "Journey, Volume 2: Saga, Book 3",
            ),
            (
                "Journey: Other Tales, Book 1",
                "Journey: Other Tales, Book 2",
            ),
        ] {
            assert!(!same("Saga", a, b), "{a} / {b}");
        }
        for (a, b) in [
            (first, "Journey (Part 1)"),
            (first, "Journey (Part One) (Unabridged)"),
            ("Journey (Saga, Book 1)", "Journey (Book I)"),
            ("Journey (Saga, Book 1)", "Journey"),
            ("Journey (A Saga Novel)", "Journey (Movie Tie-In)"),
            ("Journey, Book II", "Journey: Saga, Book Two"),
        ] {
            assert!(same("Saga", a, b), "{a} / {b}");
        }
    }

    #[test]
    fn a_title_contradicts_only_another_of_its_name() {
        let read = |title| BookTitle::read(title, "Thrawn");
        let alliances = read("Star Wars: Alliances");
        assert!(alliances.contradicts(&read("Star Wars: Treason")));
        for title in ["Star Wars", "Star Wars: Alliances", "Heir to the Empire"] {
            assert!(!alliances.contradicts(&read(title)), "{title}");
        }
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
