//! Drops catalog hits and metadata records whose kinds fall outside the
//! plugin's `MediaSupport` declaration, and source ids whose label it did
//! not declare under `[source_ids]`.
//!
//! A scan page with such a title is refused whole (see `scan_pass`), but
//! catalog search and metadata answers are advisory: one bad record is
//! dropped and logged so the rest of the answer still reaches the user.

use bookclerk_plugin_manifest::SourceIdsManifest;
use bookclerk_plugin_sdk::{ExpressionKind, Identifier, MediaKind, MediaSupport, WorkKind};

/// Whether a record's kinds are inside `media`; logs and returns false when
/// they are not.
///
/// # Arguments
///
/// * `plugin` - Id of the plugin that answered, for the log line.
/// * `media` - The plugin's declaration (equal to its manifest's `[media]`).
/// * `what` - What the record is (`catalog hit`, `metadata record`).
/// * `kinds` - The record's work kind, expression kind and carrier.
///
/// # Returns
///
/// True when the record names all three kinds and its work kind and
/// carrier are declared.
pub(crate) fn declared(
    plugin: &str,
    media: &MediaSupport,
    what: &str,
    kinds: (WorkKind, ExpressionKind, MediaKind),
) -> bool {
    let (work, expression, carrier) = kinds;
    match bookclerk_plugin_abi::check_record_kinds(media, work, expression, carrier) {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(plugin, error = %err, "dropping {what} outside the plugin's media");
            false
        }
    }
}

/// Drops the source ids of an answer whose label the plugin did not
/// declare for their level, so a stray id never joins two books.
///
/// # Arguments
///
/// * `plugin` - Id of the plugin that answered, for the log line.
/// * `source_ids` - The manifest's `[source_ids]`.
/// * `ids` - The identifiers of one record.
pub(crate) fn keep_declared_ids(
    plugin: &str,
    source_ids: &SourceIdsManifest,
    ids: &mut Vec<Identifier>,
) {
    let answered = ids.len();
    ids.retain(|id| source_ids.allows(id));
    let dropped = answered - ids.len();
    if dropped > 0 {
        tracing::warn!(
            plugin,
            dropped,
            "dropping source ids with an undeclared label"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_sdk::IdentifierScheme;

    #[test]
    fn only_source_ids_of_declared_labels_stay() {
        let source_ids = SourceIdsManifest {
            editions: vec!["librivox".into()],
            works: vec!["goodreads".into()],
        };
        let id = |scheme, value: &str| Identifier {
            scheme,
            value: value.into(),
            marketplace: None,
        };
        let kept = [
            id(IdentifierScheme::Isbn, "9780140449136"),
            id(IdentifierScheme::SourceEdition, " librivox:47"),
            id(IdentifierScheme::SourceWork, "goodreads:1"),
        ];
        let mut ids = kept.to_vec();
        ids.extend([
            // Declared for the other level, not declared, and no label.
            id(IdentifierScheme::SourceWork, "librivox:47"),
            id(IdentifierScheme::SourceEdition, "gutenberg:1"),
            id(IdentifierScheme::SourceEdition, "47"),
        ]);
        keep_declared_ids("p", &source_ids, &mut ids);
        assert_eq!(ids, kept);
    }

    #[test]
    fn only_declared_kinds_pass() {
        let media = MediaSupport {
            work_kinds: vec![WorkKind::Book],
            lists: vec![MediaKind::Print],
            fetches: Vec::new(),
        };
        let print = (WorkKind::Book, ExpressionKind::Text, MediaKind::Print);
        assert!(declared("p", &media, "metadata record", print));
        let audio = (WorkKind::Book, ExpressionKind::Narration, MediaKind::Audio);
        assert!(!declared("p", &media, "metadata record", audio));
        let unknown = (
            WorkKind::Book,
            ExpressionKind::Unspecified,
            MediaKind::Print,
        );
        assert!(!declared("p", &media, "metadata record", unknown));
    }
}
