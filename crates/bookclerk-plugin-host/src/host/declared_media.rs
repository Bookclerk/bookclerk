//! Drops catalog hits and metadata records whose kinds fall outside the
//! plugin's `MediaSupport` declaration, and source ids whose label it did
//! not declare under `[source_ids]`.
//!
//! A scan page with such a title is refused whole (see `scan_pass`), but
//! catalog search and metadata answers are advisory: one bad record is
//! dropped and logged so the rest of the answer still reaches the user.

use bookclerk_plugin_manifest::SourceIdsManifest;
use bookclerk_plugin_sdk::{
    ExpressionKind, Identifier, MediaKind, MediaSupport, MetadataEditions, MetadataRecord, WorkKind,
};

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

/// What a metadata provider declared, which its answers are held to.
pub(crate) struct Declaration<'a> {
    /// Id of the plugin that answers, for the log lines.
    pub(crate) plugin: &'a str,
    /// The plugin's declaration (equal to its manifest's `[media]`).
    pub(crate) media: &'a MediaSupport,
    /// The manifest's `[source_ids]`.
    pub(crate) source_ids: &'a SourceIdsManifest,
}

impl Declaration<'_> {
    /// Keeps the records whose kinds are inside the declared media, without
    /// the source ids of undeclared labels; the rest are logged and dropped.
    pub(crate) fn records(&self, records: Vec<MetadataRecord>) -> Vec<MetadataRecord> {
        let mut kept: Vec<MetadataRecord> = records
            .into_iter()
            .filter(|r| {
                declared(
                    self.plugin,
                    self.media,
                    "metadata record",
                    (r.work_kind, r.expression_kind, r.media_kind),
                )
            })
            .collect();
        for record in &mut kept {
            keep_declared_ids(self.plugin, self.source_ids, &mut record.identifiers);
        }
        kept
    }

    /// An `editions` answer with only declared records and source ids, in
    /// the works' own ids too.
    pub(crate) fn editions(&self, mut answer: MetadataEditions) -> MetadataEditions {
        for group in &mut answer.groups {
            group.editions = self.records(std::mem::take(&mut group.editions));
            for ids in [&mut group.work_identifiers, &mut group.other_identifiers] {
                keep_declared_ids(self.plugin, self.source_ids, ids);
            }
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_sdk::{IdentifierScheme, MetadataEditionGroup};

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

    /// Every list of an `editions` answer is held to the declaration: the
    /// records, their ids and the work's ids.
    #[test]
    fn an_editions_answer_keeps_only_what_was_declared() {
        let media = MediaSupport {
            work_kinds: vec![WorkKind::Book],
            lists: vec![MediaKind::Audio],
            fetches: Vec::new(),
        };
        let source_ids = SourceIdsManifest {
            editions: vec!["librivox".into()],
            works: vec!["goodreads".into()],
        };
        let id = |scheme, value: &str| Identifier {
            scheme,
            value: value.into(),
            marketplace: None,
        };
        let edition = |value: &str| id(IdentifierScheme::SourceEdition, value);
        let work = |value: &str| id(IdentifierScheme::SourceWork, value);
        let record = |expression_kind, media_kind| MetadataRecord {
            work_kind: WorkKind::Book,
            expression_kind,
            media_kind,
            identifiers: vec![edition("librivox:47"), edition("gutenberg:1")],
            ..MetadataRecord::default()
        };
        let declaration = Declaration {
            plugin: "p",
            media: &media,
            source_ids: &source_ids,
        };
        let answer = declaration.editions(MetadataEditions {
            groups: vec![MetadataEditionGroup {
                work_identifiers: vec![work("goodreads:1"), work("librivox:47")],
                other_identifiers: vec![edition("shop:9"), edition("librivox:48")],
                editions: vec![
                    record(ExpressionKind::Narration, MediaKind::Audio),
                    record(ExpressionKind::Text, MediaKind::Print),
                ],
                ..MetadataEditionGroup::default()
            }],
        });
        let [group] = answer.groups.as_slice() else {
            panic!("one group: {answer:?}");
        };
        assert_eq!(group.work_identifiers, [work("goodreads:1")]);
        assert_eq!(group.other_identifiers, [edition("librivox:48")]);
        let [kept] = group.editions.as_slice() else {
            panic!("one record: {group:?}");
        };
        assert_eq!(kept.media_kind, MediaKind::Audio);
        assert_eq!(kept.identifiers, [edition("librivox:47")]);
    }
}
