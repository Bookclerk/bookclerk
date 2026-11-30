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
//! - the stored text (`genre_labels_text`) is at most
//!   `MAX_GENRE_TEXT_BYTES` long and reads back (`genre_labels_from_text`)
//!   to exactly the leading bounded paths that fit, with entities decoded,
//!   separators neutralized, pieces trimmed and source ids dropped, the
//!   independent oracle being a restatement of that rule here;
//! - matching each bounded path against the bundled vocabulary gives one
//!   outcome per piece, names only concepts the vocabulary defines, never
//!   names a concept together with one of its ancestors, attributes each
//!   concept to a piece that matched it, and is deterministic;
//! - resolving the whole record (`record_concepts`) is deterministic, keeps
//!   every concept a path matched or a descendant of it, adds only concepts
//!   a path or an ancestor named (a flat tag read with the record as
//!   context), never keeps a concept beside its ancestor, and finds each
//!   result again by its id; expanding it (`with_ancestors`) adds each
//!   result's ancestors once and nothing else; and every piece name read
//!   as a filter value (`value_concepts`) names known concepts once each.

use bookclerk_genres::{ConceptId, LabelPiece, PieceOutcome, Vocabulary};
use bookclerk_plugin_abi::genre_labels::{
    bounded_genre_labels, genre_labels_from_text, genre_labels_text, MAX_GENRE_TEXT_BYTES,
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

/// Restates how the stored text spells a piece name: entities decoded,
/// separators neutralized, trimmed.
fn neutralized(name: &str) -> String {
    html_escape::decode_html_entities(name)
        .replace(';', ",")
        .replace('|', "/")
        .replace('>', "-")
        .trim()
        .to_owned()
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

    // The text keeps names only, spelled as stored, each distinct path once,
    // while the rendered paths (plus room for a closing `;`) fit the limit.
    let mut expected: Vec<GenreLabel> = Vec::new();
    let mut rendered_len = 0usize;
    for label in &bounded {
        let path: Vec<GenreLabelPiece> = label
            .path
            .iter()
            .map(|piece| GenreLabelPiece {
                name: neutralized(&piece.name),
                source_id: None,
            })
            .filter(|piece| !piece.name.is_empty())
            .collect();
        if path.is_empty() || expected.iter().any(|seen| seen.path == path) {
            continue;
        }
        let names: Vec<&str> = path.iter().map(|piece| piece.name.as_str()).collect();
        let len = names.join(" > ").len() + if expected.is_empty() { 0 } else { 2 };
        if rendered_len + len > MAX_GENRE_TEXT_BYTES - 1 {
            break;
        }
        rendered_len += len;
        expected.push(GenreLabel { path });
    }
    match genre_labels_text(&input) {
        None => assert!(expected.is_empty(), "labels survived but no text"),
        Some(text) => {
            assert!(!expected.is_empty(), "text without labels");
            assert!(text.len() <= MAX_GENRE_TEXT_BYTES, "text too long");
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

    check_record(vocabulary, &bounded);
}

/// Checks resolving every label of one record together, as the library
/// index does, against the per-path matches.
fn check_record(vocabulary: &Vocabulary, bounded: &[GenreLabel]) {
    let paths: Vec<Vec<LabelPiece<'_>>> = bounded
        .iter()
        .map(|label| {
            label
                .path
                .iter()
                .map(|piece| LabelPiece {
                    name: &piece.name,
                    source_id: piece.source_id.as_deref(),
                })
                .collect()
        })
        .collect();
    let per_path: Vec<ConceptId> = paths
        .iter()
        .flat_map(|path| vocabulary.match_path(path).concepts)
        .map(|(id, _, _)| id)
        .collect();
    let ancestors_of = |id: &ConceptId| -> Vec<ConceptId> {
        vocabulary
            .ancestors(id)
            .into_iter()
            .map(|c| c.id.clone())
            .collect()
    };
    let record: Vec<ConceptId> = vocabulary
        .record_concepts(&paths)
        .into_iter()
        .map(|c| c.id.clone())
        .collect();
    let again: Vec<ConceptId> = vocabulary
        .record_concepts(&paths)
        .into_iter()
        .map(|c| c.id.clone())
        .collect();
    assert_eq!(record, again, "record resolution is not deterministic");
    for (i, id) in record.iter().enumerate() {
        assert!(!record[i + 1..].contains(id), "{id} resolved twice");
        let above = ancestors_of(id);
        assert!(
            per_path.contains(id) || above.iter().any(|a| per_path.contains(a)),
            "{id} resolved with no path or ancestor naming it"
        );
        for other in &record {
            assert!(
                !above.contains(other),
                "{other} kept beside its descendant {id}"
            );
        }
        assert_eq!(
            vocabulary
                .value_concepts(id.as_str())
                .first()
                .map(|c| &c.id),
            Some(id),
            "{id} is not found by its own id"
        );
    }
    for id in &per_path {
        assert!(
            record.contains(id) || record.iter().any(|r| ancestors_of(r).contains(id)),
            "{id} matched a path but was lost"
        );
    }

    let concepts = vocabulary.record_concepts(&paths);
    let expanded: Vec<ConceptId> = vocabulary
        .with_ancestors(&concepts)
        .into_iter()
        .map(|c| c.id.clone())
        .collect();
    for (i, id) in expanded.iter().enumerate() {
        assert!(!expanded[i + 1..].contains(id), "{id} expanded twice");
        for a in ancestors_of(id) {
            assert!(
                expanded.contains(&a),
                "{id} expanded without its ancestor {a}"
            );
        }
        assert!(
            record.contains(id) || record.iter().any(|r| ancestors_of(r).contains(id)),
            "{id} expanded from nothing"
        );
    }
    for id in &record {
        assert!(expanded.contains(id), "{id} dropped by expansion");
    }

    for label in bounded {
        for piece in &label.path {
            let named = vocabulary.value_concepts(&piece.name);
            for (i, c) in named.iter().enumerate() {
                assert!(
                    vocabulary.concept(&c.id).is_some(),
                    "unknown concept {}",
                    c.id
                );
                assert!(
                    !named[i + 1..].iter().any(|o| o.id == c.id),
                    "{} named twice",
                    c.id
                );
            }
        }
    }
}
