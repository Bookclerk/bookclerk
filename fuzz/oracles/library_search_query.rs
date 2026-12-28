//! Independent checks of the Library's search text: how it is read, and what
//! it finds in a small fixed index.
//!
//! The whole input is the text a person typed. Whatever it is, reading it
//! stays within its limits and searching for it succeeds. For the plain part
//! of the language (lowercase words and `-word`), a naive reader of the
//! fixture says which works must be found, in their names and in their
//! descriptions, and which must not.

use std::sync::OnceLock;

use bookclerk_library::WorkSearchDoc;
use bookclerk_search::{blend, SearchText, WorkSearchIndex, MAX_ALTERNATIVES, MAX_QUERY_WORDS};

/// Titles, authors and descriptions of the fixture, in lowercase words
/// without punctuation, so splitting on spaces is all the reference has to
/// do.
const WORKS: [(&str, &str, &str); 6] = [
    (
        "dune",
        "frank herbert",
        "a young heir on a desert planet of worms",
    ),
    ("dune messiah", "frank herbert", ""),
    (
        "small gods",
        "terry pratchett",
        "a god turned tortoise finds the one man who believes",
    ),
    (
        "the small town mystery",
        "ann small",
        "murder in a town by the sea",
    ),
    (
        "foundation and empire",
        "isaac asimov",
        "an empire falls among the stars",
    ),
    (
        "it",
        "stephen king",
        "seven children in a town face a clown",
    ),
];

/// Longest word the search keeps, in characters.
const LONGEST_WORD: usize = 40;

/// Words a match may lack, as documented.
const COMMON: [&str; 15] = [
    "a", "an", "and", "at", "by", "for", "from", "in", "is", "of", "on", "or", "the", "to", "with",
];

/// The fixture's index, built once per process.
// A fixture that cannot be built is a broken harness, not a finding.
#[allow(clippy::expect_used)]
fn index() -> &'static WorkSearchIndex {
    /// The index and the directory that holds it.
    static INDEX: OnceLock<(tempfile::TempDir, WorkSearchIndex)> = OnceLock::new();
    let (_, index) = INDEX.get_or_init(|| {
        let dir = tempfile::tempdir().expect("fixture directory");
        let index = WorkSearchIndex::open(dir.path()).expect("fixture index");
        let works: Vec<WorkSearchDoc> = WORKS
            .iter()
            .map(|(title, author, description)| WorkSearchDoc {
                work_id: (*title).to_string(),
                title: (*title).to_string(),
                authors: vec![(*author).to_string()],
                description: Some((*description).to_string()),
                ..WorkSearchDoc::default()
            })
            .collect();
        index.replace_with(&works).expect("fixture works");
        (dir, index)
    });
    index
}

/// Whether the reference understands `text`: lowercase ASCII words of two
/// letters or more, each with at most a `-` before it.
fn is_plain(text: &str) -> bool {
    let mut words = text.split(' ').filter(|word| !word.is_empty()).peekable();
    words.peek().is_some()
        && words.clone().count() <= MAX_QUERY_WORDS
        && words.all(|word| {
            let bare = word.strip_prefix('-').unwrap_or(word);
            (2..=LONGEST_WORD).contains(&bare.len()) && bare.bytes().all(|b| b.is_ascii_lowercase())
        })
}

/// Checks one search text.
///
/// # Panics
///
/// When the text breaks a limit, a search fails or its matches contradict
/// the reference.
// A failed search is the finding.
#[allow(clippy::expect_used)]
pub fn check(input: &[u8]) {
    let Ok(text) = std::str::from_utf8(input) else {
        return;
    };
    let read = SearchText::parse(text);
    assert!(read.alternatives.len() <= MAX_ALTERNATIVES);
    let mut words = 0;
    for side in &read.alternatives {
        assert!(!side.words.is_empty() || !side.required.is_empty());
        words += side.words.len();
        for term in side.required.iter().chain(&side.excluded) {
            assert!(!term.words.is_empty());
            words += term.words.len();
        }
        for word in &side.words {
            assert!(
                (1..=LONGEST_WORD).contains(&word.chars().count()),
                "{word:?}"
            );
            assert!(word.chars().all(char::is_alphanumeric), "{word:?}");
        }
    }
    assert!(words <= MAX_QUERY_WORDS);
    assert!(read.meaning.is_none() || read.alternatives.len() == 1);
    if !text.chars().any(char::is_alphanumeric) {
        assert!(read.is_empty(), "{read:?}");
    }

    let found = index().ranking(&read).expect("every text can be searched");
    for work in &found.matches {
        assert!(
            work.score.is_finite() && (0.0..1.5).contains(&work.score),
            "{work:?}"
        );
    }
    for work in &found.in_text {
        assert!(work.score > 0.0 && work.score < 1.0, "{work:?}");
    }
    assert!(found.in_text.is_empty() || read.meaning.is_some());
    let listed = blend(&found, &[]);
    for work in &listed {
        assert!((0.0..1.5).contains(&work.score), "{work:?}");
    }
    let lists = |id: &str| listed.iter().any(|work| work.work_id == id);
    let holds = |id: &str| found.matches.iter().any(|work| work.work_id == id);

    if !is_plain(text) {
        return;
    }
    let typed: Vec<&str> = text.split(' ').filter(|word| !word.is_empty()).collect();
    let (left_out, asked): (Vec<&str>, Vec<&str>) = typed
        .iter()
        .copied()
        .partition(|word| word.starts_with('-'));
    if asked.is_empty() {
        assert!(found.matches.is_empty(), "{found:?}");
        return;
    }
    let needed: Vec<&str> = asked
        .iter()
        .copied()
        .filter(|word| !COMMON.contains(word))
        .collect();
    let needed = if needed.is_empty() { &asked } else { &needed };
    for (title, author, description) in WORKS {
        let held: Vec<&str> = title.split(' ').chain(author.split(' ')).collect();
        let says = |word: &&str| held.contains(word) || description.split(' ').any(|w| w == *word);
        if needed.iter().any(says) {
            assert!(
                found.in_text.iter().any(|work| work.work_id == title),
                "{text:?} is partly in the text of {title:?}"
            );
        }
        if left_out.iter().any(|word| held.contains(&&word[1..])) {
            assert!(!holds(title), "{text:?} leaves out {title:?}");
            assert!(!lists(title), "{text:?} leaves out {title:?}");
        } else if left_out.is_empty() && needed.iter().all(|word| held.contains(word)) {
            assert!(holds(title), "{text:?} names {title:?}");
            assert!(lists(title), "{text:?} names {title:?}");
            assert!(found.every_word);
        }
    }
}
