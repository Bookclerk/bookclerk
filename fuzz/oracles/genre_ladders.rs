//! Shared oracle for the `genre_ladders` fuzz target and the
//! `bookclerk-discover` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is a book's genre line as the taste radar reads it
//! ([`narrowest_genres`] and [`genre_paths`]): the genres a store title's
//! request sends `POST /api/discover/taste/radar`, and those of the
//! caller's works. An input that is not UTF-8 is not checked.
//!
//! The oracle reads the line itself. A line holding `;` or `>` is
//! ladders split by `;`, each one's rungs split by `>`; any other line is
//! one ladder of one rung per comma-separated label. A rung is trimmed
//! and kept when its lower case is not empty and is none of the labels
//! that say only that it is a book or fiction. Then:
//!
//! - a rung's path is the kept rung above it, " > ", then its key (its
//!   key alone at the top of its ladder);
//! - [`genre_paths`] is the path of every kept rung of every ladder, in
//!   order, each once;
//! - [`narrowest_genres`] is the last kept rung of each ladder with any,
//!   in order, each path once, with `above` the kept keys over it in
//!   that ladder;
//! - so every narrowest path is among the line's paths: a work always
//!   carries its own genres.

use bookclerk_discover::{genre_paths, narrowest_genres};

/// Largest input worth checking: the radar takes at most 16 KiB of a
/// request's text fields, so past that only repeats the same rules.
pub const MAX_INPUT_BYTES: usize = 32 * 1024;

/// The labels that say only that a work is a book or fiction, restated.
const NOT_GENRES: [&str; 10] = [
    "fiction",
    "nonfiction",
    "non-fiction",
    "literature & fiction",
    "audiobooks",
    "audiobook",
    "books",
    "general",
    "literary fiction",
    "genre fiction",
];

/// The line's ladders of kept rung keys, as the oracle reads them.
fn ladders(line: &str) -> Vec<Vec<String>> {
    let raw: Vec<Vec<&str>> = if line.contains(';') || line.contains('>') {
        line.split(';')
            .map(|ladder| ladder.split('>').collect())
            .collect()
    } else {
        line.split(',').map(|label| vec![label]).collect()
    };
    raw.into_iter()
        .map(|ladder| {
            ladder
                .into_iter()
                .map(|rung| rung.trim().to_lowercase())
                .filter(|key| !key.is_empty() && !NOT_GENRES.contains(&key.as_str()))
                .collect::<Vec<_>>()
        })
        .filter(|ladder| !ladder.is_empty())
        .collect()
}

/// A rung's path under `parent`.
fn path(parent: Option<&String>, key: &str) -> String {
    parent.map_or_else(|| key.to_string(), |parent| format!("{parent} > {key}"))
}

/// Checks one input against the oracle.
///
/// # Returns
///
/// Whether the line names any genre, so the replay test can tell that
/// the seeds reach both sides.
///
/// # Panics
///
/// When the radar's reading of the line differs from the oracle's.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Ok(line) = std::str::from_utf8(data) else {
        return false;
    };
    let ladders = ladders(line);

    let mut want_paths: Vec<String> = Vec::new();
    let mut want_narrowest: Vec<(String, Vec<String>, String)> = Vec::new();
    for ladder in &ladders {
        for (at, key) in ladder.iter().enumerate() {
            let rung = path(at.checked_sub(1).map(|up| &ladder[up]), key);
            if !want_paths.contains(&rung) {
                want_paths.push(rung);
            }
        }
        let last = ladder.len() - 1;
        let narrowest = path(last.checked_sub(1).map(|up| &ladder[up]), &ladder[last]);
        if !want_narrowest.iter().any(|(_, _, seen)| *seen == narrowest) {
            want_narrowest.push((ladder[last].clone(), ladder[..last].to_vec(), narrowest));
        }
    }

    let paths = genre_paths(line);
    assert_eq!(paths, want_paths, "genre paths of {line:?}");
    let narrowest = narrowest_genres(line);
    let got: Vec<(String, Vec<String>, String)> = narrowest
        .iter()
        .map(|rung| (rung.key.clone(), rung.above.clone(), rung.path()))
        .collect();
    assert_eq!(got, want_narrowest, "narrowest genres of {line:?}");
    for rung in &narrowest {
        assert!(
            paths.contains(&rung.path()),
            "{line:?}: {} is not among its paths",
            rung.path()
        );
        // The label is only shown (its case may change a letter's
        // spelling, as "ß" shouted becomes "SS"); the key is compared.
        assert!(!rung.label.trim().is_empty(), "{line:?}: empty label");
    }
    !paths.is_empty()
}
