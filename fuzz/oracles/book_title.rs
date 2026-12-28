//! Shared oracle for the `book_title` fuzz target and the
//! `bookclerk-resolve` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is what two stores say of two books, one text a line: the
//! series' name, then a position and a title, then another position and
//! title. Works whose titles name one book at one place are joined, so the
//! invariants are about what must never be joined:
//!
//! - whether two titles name one book does not depend on which comes first,
//!   nor on how often they are read;
//! - no title that names a box set, by a restatement of its phrases here,
//!   is one book with any title;
//! - a dramatisation and a title that says nothing of one are two books;
//! - two titles of plain ASCII that are one book share a word;
//! - a title and the same title marked as a part, another part, a box set
//!   (by a phrase or by the numbers of its books) or a dramatisation are two
//!   books, also when the part has a Roman number or none that can be read;
//! - two parts of a title are two books whatever parts the title names
//!   itself, and so are two volumes of a dramatisation;
//! - a title with one note in parentheses and with another are two books;
//! - a plain title with one more subtitle and with another are two books;
//! - a position is a finite number of at least zero that the label spells,
//!   or several of those, which are a run only when the label has a mark or
//!   word for one.

use bookclerk_resolve::labels::{names_dramatisation, series_key};
use bookclerk_resolve::{BookTitle, Place};

/// Largest input worth decoding: titles are bounded far below it.
pub const MAX_INPUT_BYTES: usize = 8 * 1024;

/// Phrases that name several books sold as one.
const BOX_SETS: [&str; 10] = [
    " box set ",
    " boxed set ",
    " boxset ",
    " omnibus ",
    " bundle ",
    " complete series ",
    " complete collection ",
    " complete trilogy ",
    " complete saga ",
    " trilogy collection ",
];

/// The lower-cased words of a title with one space around each. A point is
/// part of one only between two digits.
fn spaced(title: &str) -> String {
    let lower: Vec<char> = title.to_lowercase().chars().collect();
    let digit = |at: Option<usize>| {
        at.and_then(|at| lower.get(at))
            .is_some_and(|c| c.is_ascii_digit())
    };
    let mut out = String::from(" ");
    for (at, c) in lower.iter().enumerate() {
        if c.is_alphanumeric() || *c == '.' && digit(at.checked_sub(1)) && digit(at.checked_add(1))
        {
            out.push(*c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

/// Whether two titles have a word in common, apostrophes left out.
fn share_a_word(a: &str, b: &str) -> bool {
    let a = spaced(&a.replace('\'', ""));
    let b = spaced(&b.replace('\'', ""));
    a.split_whitespace()
        .any(|word| b.contains(&format!(" {word} ")))
}

/// Checks one position label.
fn check_place(label: &str) {
    let numbers: Vec<f64> = label
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter_map(|run| run.trim_matches('.').parse().ok())
        .collect();
    let spelled = |n: f64| n.is_finite() && n >= 0.0 && numbers.contains(&n);
    match Place::read(label) {
        None => assert!(
            !numbers.iter().any(|n| n.is_finite()),
            "a number in {label:?} was not read"
        ),
        Some(Place::One(n)) => assert!(spelled(n), "{label:?} does not say {n}"),
        Some(Place::Several(runs)) => {
            let lower = label.to_lowercase();
            let ranges = ["-", "\u{2013}", "\u{2014}", "to", "thr"]
                .iter()
                .any(|mark| lower.contains(mark));
            for (first, last) in &runs {
                assert!(
                    spelled(*first) && spelled(*last) && first <= last,
                    "{label:?} does not say {first} to {last}"
                );
                assert!(
                    first == last || ranges,
                    "{label:?} lists its places, but {first} to {last} was read"
                );
            }
            assert!(
                runs.len() > 1 || runs.iter().any(|(first, last)| first < last),
                "{label:?} is one place"
            );
        }
    }
}

/// Checks that `title` is told from its own parts, sets and dramatisation.
fn check_variants(title: &str, series: &str) {
    let plain = BookTitle::read(title, series);
    let differs = |variant: String| {
        assert!(
            !plain.same_book(&BookTitle::read(&variant, series)),
            "{title:?} and {variant:?} are one book of {series:?}"
        );
    };
    differs(format!("{title} Box Set"));
    differs(format!("{title} Omnibus"));
    for books in [
        "Books 1-3",
        "Books I\u{2013}III",
        "Volumes I & II",
        "Book 1-3",
        "Vol. 1 & 2",
    ] {
        differs(format!("{title}: {books}"));
    }
    if !names_dramatisation(title) {
        differs(format!("{title} [Dramatized Adaptation]"));
    }
    // A piece that is the series' name is a label, however it is accented.
    let label = series_key(series);
    // Marks other than a colon can end the title before the subtitle.
    let plain_text = |text: &str| {
        text.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == ':')
    };
    if plain_text(title)
        && title.contains(|c: char| c.is_ascii_alphanumeric())
        && !label.contains("ending")
    {
        let ends = |end: &str| BookTitle::read(&format!("{title}: {end} Ending"), series);
        assert!(
            !ends("Bright").same_book(&ends("Dark")),
            "two subtitles of {title:?} are one book of {series:?}"
        );
        if !title.contains(':') {
            let noted = BookTitle::read(&format!("{title} (Dark Ending)"), series);
            assert!(
                !ends("Bright").same_book(&noted),
                "a subtitle and another note of {title:?} are one book of {series:?}"
            );
        }
    }
    let noted = |note: &str| BookTitle::read(&format!("{title} ({note})"), series);
    if !title.contains('(') && !label.contains("disc") {
        assert!(
            !noted("Disc A").same_book(&noted("Disc B")),
            "two discs of {title:?} are one book"
        );
    }
    // Numbers the title does not say itself tell two parts or volumes apart,
    // whatever else it says.
    if !["71", "72"].iter().any(|n| title.contains(n)) {
        assert!(
            !noted("Part 71").same_book(&noted("Part 72")),
            "two parts of {title:?} are one book"
        );
        if !title.contains(['(', '[']) {
            assert!(
                !noted("Full Cast, Volume 71").same_book(&noted("Full Cast, Volume 72")),
                "two dramatised volumes of {title:?} are one book"
            );
        }
    }
    // A title that names a part already may name the same one.
    let words = spaced(title);
    if title.contains('/')
        || [" of ", " part ", " pt "]
            .iter()
            .any(|word| words.contains(word))
    {
        return;
    }
    differs(format!("{title} (1 of 2)"));
    differs(format!("{title} (1/2)"));
    differs(format!("{title} (Pt.1)"));
    differs(format!("{title}, Part 1"));
    let part = |n: u8| BookTitle::read(&format!("{title} ({n} of 3)"), series);
    assert!(
        !part(1).same_book(&part(2)),
        "two parts of {title:?} are one book"
    );
    for (one, other) in [("Part I", "Part II"), ("Part Alpha", "Part Omega")] {
        differs(format!("{title} ({one})"));
        assert!(
            !noted(one).same_book(&noted(other)),
            "{one} and {other} of {title:?} are one book"
        );
    }
}

/// Asserts the invariants for one input.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let text = String::from_utf8_lossy(data);
    let mut lines = text.split('\n');
    let mut next = || lines.next().unwrap_or_default();
    let series = next();
    let (place_a, a) = (next(), next());
    let (place_b, b) = (next(), next());
    check_place(place_a);
    check_place(place_b);

    let (one, other) = (BookTitle::read(a, series), BookTitle::read(b, series));
    assert_eq!(one, BookTitle::read(a, series), "{a:?} reads two ways");
    let same = one.same_book(&other);
    assert_eq!(same, other.same_book(&one), "{a:?} / {b:?} by order");
    if same {
        for title in [a, b] {
            let words = spaced(title);
            assert!(
                !BOX_SETS.iter().any(|phrase| words.contains(phrase)),
                "the box set {title:?} is one book of {a:?} / {b:?}"
            );
        }
        assert_eq!(
            names_dramatisation(a),
            names_dramatisation(b),
            "{a:?} / {b:?}: one is a dramatisation"
        );
        // Accents are folded, and text in parentheses is cut out of words.
        if a.is_ascii() && b.is_ascii() && !a.contains('(') && !b.contains('(') {
            assert!(share_a_word(a, b), "{a:?} / {b:?} share no word");
        }
    }
    check_variants(a, series);
    check_variants(b, series);
}
