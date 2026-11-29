//! Shared oracle for the `genre_labels` fuzz target and the
//! `bookclerk-genres` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a record's genre labels as a plugin could send them: one
//! label per line, its pieces separated by `>`, each piece optionally
//! followed by `#` and a source id. The invariants:
//!
//! - bounding (`bounded_genre_labels`) keeps at most `MAX_GENRE_LABELS`
//!   distinct, non-empty paths of at most `MAX_GENRE_LABEL_PIECES` trimmed,
//!   non-empty pieces, none longer than `MAX_GENRE_LABEL_PIECE_BYTES`;
//! - the stored text (`genre_labels_text`) reads back
//!   (`genre_labels_from_text`) to exactly the bounded paths with their
//!   separators neutralized and source ids dropped, the independent oracle
//!   being a restatement of that rule here;
//! - matching each bounded path against the bundled vocabulary gives one
//!   outcome per piece, names only concepts the vocabulary defines, never
//!   names a concept together with one of its ancestors, attributes each
//!   concept to a piece that matched it, and is deterministic.

use bookclerk_genres::{ConceptId, LabelPiece, PieceOutcome, Vocabulary};
use bookclerk_plugin_abi::genre_labels::{
    bounded_genre_labels, genre_labels_from_text, genre_labels_text,
};
use bookclerk_plugin_abi::{
    GenreLabel, GenreLabelPiece, MAX_GENRE_LABELS, MAX_GENRE_LABEL_PIECES,
    MAX_GENRE_LABEL_PIECE_BYTES,
};

/// Largest input worth decoding: past the label caps more bytes add nothing.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Converts an ABI limit to a count.
fn cap(limit: u32) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

/// Decodes the fuzz input into labels.
fn labels(data: &[u8]) -> Vec<GenreLabel> {
    let text = String::from_utf8_lossy(&data[..data.len().min(MAX_INPUT_BYTES)]);
    text.split('\n')
        .map(|line| GenreLabel {
            path: line
                .split('>')
                .map(|piece| match piece.split_once('#') {
                    Some((name, id)) => GenreLabelPiece {
                        name: name.to_owned(),
                        source_id: Some(id.to_owned()),
                    },
                    None => GenreLabelPiece {
                        name: piece.to_owned(),
                        source_id: None,
                    },
                })
                .collect(),
        })
        .collect()
}

/// Restates how the stored text spells a piece name.
fn neutralized(name: &str) -> String {
    name.replace(';', ",").replace('|', "/").replace('>', "-")
}

/// Checks every invariant for one input.
pub fn check(data: &[u8]) {
    let input = labels(data);
    let bounded = bounded_genre_labels(&input);

    assert!(bounded.len() <= cap(MAX_GENRE_LABELS), "too many labels");
    for (i, label) in bounded.iter().enumerate() {
        assert!(!label.path.is_empty(), "empty path kept");
        assert!(
            label.path.len() <= cap(MAX_GENRE_LABEL_PIECES),
            "path too long"
        );
        assert!(
            !bounded[..i].iter().any(|seen| seen.path == label.path),
            "repeated path"
        );
        for piece in &label.path {
            assert!(!piece.name.is_empty(), "empty piece kept");
            assert_eq!(piece.name, piece.name.trim(), "untrimmed piece");
            assert!(
                piece.name.len() <= cap(MAX_GENRE_LABEL_PIECE_BYTES),
                "piece too long"
            );
            if let Some(id) = &piece.source_id {
                assert!(!id.is_empty() && id.len() <= cap(MAX_GENRE_LABEL_PIECE_BYTES));
                assert_eq!(id, id.trim(), "untrimmed source id");
            }
        }
    }
    assert_eq!(
        bounded_genre_labels(&bounded),
        bounded,
        "bounding is not idempotent"
    );

    // The text keeps names only, neutralized, each distinct path once.
    let mut expected: Vec<GenreLabel> = Vec::new();
    for label in &bounded {
        let path: Vec<GenreLabelPiece> = label
            .path
            .iter()
            .map(|piece| GenreLabelPiece {
                name: neutralized(&piece.name),
                source_id: None,
            })
            .collect();
        if !expected.iter().any(|seen| seen.path == path) {
            expected.push(GenreLabel { path });
        }
    }
    match genre_labels_text(&input) {
        None => assert!(bounded.is_empty(), "labels survived but no text"),
        Some(text) => {
            assert!(!bounded.is_empty(), "text without labels");
            assert_eq!(
                genre_labels_from_text(&text),
                expected,
                "text does not read back: {text:?}"
            );
        }
    }

    let vocabulary = Vocabulary::bundled();
    for label in &bounded {
        let path: Vec<LabelPiece<'_>> = label
            .path
            .iter()
            .map(|piece| LabelPiece {
                name: &piece.name,
                source_id: piece.source_id.as_deref(),
            })
            .collect();
        let result = vocabulary.match_path(&path);
        assert_eq!(result.pieces.len(), path.len(), "one outcome per piece");
        assert_eq!(
            vocabulary.match_path(&path),
            result,
            "matching is not deterministic"
        );
        for (id, kind, at) in &result.concepts {
            assert!(vocabulary.concept(id).is_some(), "unknown concept {id}");
            let matched_here = matches!(
                result.pieces.get(*at),
                Some(PieceOutcome::Matched(found)) if found.iter().any(|(c, k)| c == id && k == kind)
            );
            assert!(matched_here, "{id} not matched by piece {at}");
            let ancestors: Vec<&ConceptId> = vocabulary
                .ancestors(id)
                .into_iter()
                .map(|c| &c.id)
                .collect();
            for (other, _, _) in &result.concepts {
                assert!(
                    !ancestors.contains(&other),
                    "{other} kept beside its descendant {id}"
                );
            }
        }
    }
}
