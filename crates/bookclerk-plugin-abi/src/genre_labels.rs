//! Helpers for genre label paths: building them in plugins, bounding them at
//! the host boundary, and the interim flat text the library stores.
//!
//! Plugins send genres as [`GenreLabel`] paths, ladders whole and never
//! mapped (see `docs/adr/genre-vocabulary.md`). Until the library stores
//! matched genre concepts, the host keeps each record's labels as one text
//! value: every path's pieces joined with `" > "`, paths joined with `"; "`.
//! That text keeps the ladders, so the genre resolver can read them back
//! with [`genre_labels_from_text`], and the library's shared splitter still
//! yields one facet value per piece.

use crate::generated::{GenreLabel, GenreLabelPiece};
use crate::limits::{MAX_GENRE_LABELS, MAX_GENRE_LABEL_PIECES, MAX_GENRE_LABEL_PIECE_BYTES};

/// Separator between the pieces of one path in the stored text.
const PIECE_SEPARATOR: &str = " > ";
/// Separator between paths in the stored text.
const LABEL_SEPARATOR: &str = "; ";

impl GenreLabel {
    /// Builds a one-piece label from a flat tag.
    ///
    /// # Arguments
    ///
    /// * `name` - The tag as the source prints it.
    ///
    /// # Returns
    ///
    /// A label whose path is the single piece `name`, with no source id.
    pub fn flat(name: impl Into<String>) -> Self {
        GenreLabel {
            path: vec![GenreLabelPiece {
                name: name.into(),
                source_id: None,
            }],
        }
    }

    /// Builds a label from a category ladder, broadest first.
    ///
    /// # Arguments
    ///
    /// * `names` - The ladder's piece names, broadest first.
    ///
    /// # Returns
    ///
    /// A label with one piece per name and no source ids.
    pub fn ladder<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        GenreLabel {
            path: names
                .into_iter()
                .map(|name| GenreLabelPiece {
                    name: name.into(),
                    source_id: None,
                })
                .collect(),
        }
    }
}

/// Converts a `u32` ABI limit to a `usize` count.
///
/// # Arguments
///
/// * `limit` - The limit.
///
/// # Returns
///
/// The limit, or `usize::MAX` on a platform where it does not fit.
fn cap(limit: u32) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

/// Brings a record's genre labels within the ABI limits.
///
/// Piece names and source ids are trimmed; a piece with an empty name, or a
/// name or source id longer than [`MAX_GENRE_LABEL_PIECE_BYTES`], is
/// dropped, as is an empty source id. Each path keeps its broadest
/// [`MAX_GENRE_LABEL_PIECES`] pieces, empty paths and repeated paths are
/// dropped, and the first [`MAX_GENRE_LABELS`] paths are kept.
///
/// # Arguments
///
/// * `labels` - The labels as a plugin sent them.
///
/// # Returns
///
/// The bounded labels, in their original order.
pub fn bounded_genre_labels(labels: &[GenreLabel]) -> Vec<GenreLabel> {
    let max_bytes = cap(MAX_GENRE_LABEL_PIECE_BYTES);
    let mut out: Vec<GenreLabel> = Vec::new();
    for label in labels {
        if out.len() >= cap(MAX_GENRE_LABELS) {
            break;
        }
        let path: Vec<GenreLabelPiece> = label
            .path
            .iter()
            .filter_map(|piece| {
                let name = piece.name.trim();
                let source_id = piece
                    .source_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty());
                let fits = !name.is_empty()
                    && name.len() <= max_bytes
                    && source_id.is_none_or(|id| id.len() <= max_bytes);
                fits.then(|| GenreLabelPiece {
                    name: name.to_owned(),
                    source_id: source_id.map(str::to_owned),
                })
            })
            .take(cap(MAX_GENRE_LABEL_PIECES))
            .collect();
        if path.is_empty() || out.iter().any(|seen| seen.path == path) {
            continue;
        }
        out.push(GenreLabel { path });
    }
    out
}

/// Renders a record's genre labels as the text the library stores.
///
/// The labels are bounded first (see [`bounded_genre_labels`]). Each path's
/// piece names are joined with `" > "` and paths with `"; "`; a `;`, `|` or
/// `>` inside a name becomes `,`, `/` or `-` so the text reads back the
/// same. A single one-piece label holding a comma ("Mystery, Thriller &
/// Suspense") gets a trailing `;`, so readers that split comma lists keep
/// it whole. Source ids are not part of the text.
///
/// # Arguments
///
/// * `labels` - The labels as a plugin sent them.
///
/// # Returns
///
/// The text, or `None` when no label survives bounding.
pub fn genre_labels_text(labels: &[GenreLabel]) -> Option<String> {
    let paths: Vec<String> = bounded_genre_labels(labels)
        .iter()
        .map(|label| {
            label
                .path
                .iter()
                .map(|piece| {
                    piece
                        .name
                        .replace(';', ",")
                        .replace('|', "/")
                        .replace('>', "-")
                })
                .collect::<Vec<_>>()
                .join(PIECE_SEPARATOR)
        })
        .fold(Vec::new(), |mut seen, path| {
            if !seen.contains(&path) {
                seen.push(path);
            }
            seen
        });
    if paths.is_empty() {
        return None;
    }
    let mut text = paths.join(LABEL_SEPARATOR);
    if !text.contains([';', '>']) && text.contains(',') {
        text.push(';');
    }
    Some(text)
}

/// Reads stored genre text back into label paths.
///
/// Text written by [`genre_labels_text`] reads back to the same paths
/// (without source ids). Older text, written before stores sent paths, is
/// read with the library's splitting rule: split on `;` or `|` when either
/// appears, otherwise on commas, each part a one-piece path.
///
/// # Arguments
///
/// * `text` - The stored text.
///
/// # Returns
///
/// The label paths, bounded like [`bounded_genre_labels`].
pub fn genre_labels_from_text(text: &str) -> Vec<GenreLabel> {
    let listed = text.contains([';', '|', '>']);
    let parts: Vec<&str> = if listed {
        text.split([';', '|']).collect()
    } else {
        text.split(',').collect()
    };
    let labels: Vec<GenreLabel> = parts
        .into_iter()
        .map(|part| GenreLabel::ladder(part.split('>')))
        .collect();
    bounded_genre_labels(&labels)
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn text_keeps_ladders_and_reads_back() {
        let labels = vec![
            GenreLabel::ladder(["Science Fiction & Fantasy", "Fantasy", "Epic"]),
            GenreLabel::flat("Mystery, Thriller & Suspense"),
            GenreLabel::flat("Mystery, Thriller & Suspense"),
        ];
        let text = genre_labels_text(&labels).expect("text");
        assert_eq!(
            text,
            "Science Fiction & Fantasy > Fantasy > Epic; Mystery, Thriller & Suspense"
        );
        assert_eq!(genre_labels_from_text(&text), labels[..2].to_vec());
    }

    #[test]
    fn separators_inside_names_are_neutralized() {
        let text = genre_labels_text(&[GenreLabel::flat("A; B > C | D")]).expect("text");
        assert_eq!(text, "A, B - C / D;");
        assert_eq!(
            genre_labels_from_text(&text),
            vec![GenreLabel::flat("A, B - C / D")]
        );
    }

    #[test]
    fn a_lone_label_with_a_comma_stays_whole() {
        let label = GenreLabel::flat("Mystery, Thriller & Suspense");
        let text = genre_labels_text(std::slice::from_ref(&label)).expect("text");
        assert_eq!(text, "Mystery, Thriller & Suspense;");
        assert_eq!(genre_labels_from_text(&text), vec![label]);
        assert_eq!(
            genre_labels_text(&[GenreLabel::flat("Fantasy")]).as_deref(),
            Some("Fantasy")
        );
    }

    #[test]
    fn older_flat_text_splits_like_the_library() {
        let read = genre_labels_from_text("Classics, Fiction");
        assert_eq!(
            read,
            vec![GenreLabel::flat("Classics"), GenreLabel::flat("Fiction")]
        );
    }

    #[test]
    fn bounding_drops_empty_overlong_and_extra_pieces() {
        let long = "x".repeat(cap(MAX_GENRE_LABEL_PIECE_BYTES) + 1);
        let pieces: Vec<String> = (0..20).map(|i| format!("p{i}")).collect();
        let labels = vec![
            GenreLabel::ladder(["  ", "Fantasy ", long.as_str()]),
            GenreLabel::ladder(pieces.clone()),
            GenreLabel { path: Vec::new() },
            GenreLabel {
                path: vec![GenreLabelPiece {
                    name: "Horror".into(),
                    source_id: Some(" ".into()),
                }],
            },
        ];
        let bounded = bounded_genre_labels(&labels);
        assert_eq!(bounded[0], GenreLabel::flat("Fantasy"));
        assert_eq!(bounded[1].path.len(), cap(MAX_GENRE_LABEL_PIECES));
        assert_eq!(bounded[2], GenreLabel::flat("Horror"));
        assert_eq!(bounded.len(), 3);
        let many: Vec<GenreLabel> = (0..100)
            .map(|i| GenreLabel::flat(format!("g{i}")))
            .collect();
        assert_eq!(bounded_genre_labels(&many).len(), cap(MAX_GENRE_LABELS));
        assert_eq!(genre_labels_text(&[]), None);
    }
}
