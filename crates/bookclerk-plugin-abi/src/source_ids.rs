//! Labels of the ids a plugin reports for sources without a scheme of
//! their own (`IdentifierScheme::SourceEdition` and `SourceWork`, whose
//! values are `label:value`).
//!
//! The library normalizes the whole value (`bookclerk_resolve`); this is
//! the part a plugin manifest and the host's check of an answer need.

/// Labels no source id may carry: each names a kind of identifier that has
/// a scheme of its own, here or in the global catalog's index.
pub const RESERVED_SOURCE_LABELS: &[&str] = &[
    "asin",
    "catalog",
    "hardcover",
    "isbn",
    "lccn",
    "oclc",
    "olid",
    "openlibrary",
];

/// Longest label, in bytes.
pub const MAX_SOURCE_LABEL_BYTES: usize = 64;

/// Whether `label` may name a source's ids: 1 to
/// [`MAX_SOURCE_LABEL_BYTES`] lower-case letters, digits, dashes and
/// underscores, and not one of [`RESERVED_SOURCE_LABELS`].
#[must_use]
pub fn is_source_label(label: &str) -> bool {
    has_label_form(label) && !RESERVED_SOURCE_LABELS.contains(&label)
}

/// Whether `label` has the length and characters of a label, reserved or
/// not.
#[must_use]
pub fn has_label_form(label: &str) -> bool {
    (1..=MAX_SOURCE_LABEL_BYTES).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// The label of a source id's value, as the source printed it.
///
/// # Returns
///
/// The text before the first colon, or `None` when there is no colon.
#[must_use]
pub fn source_label(value: &str) -> Option<&str> {
    value.split_once(':').map(|(label, _)| label.trim_start())
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_short_plain_names() {
        for label in ["librivox", "my-store_2", "7"] {
            assert!(is_source_label(label), "{label}");
        }
        for label in [
            "",
            "LibriVox",
            "a b",
            "a:b",
            "a/b",
            "é",
            "isbn",
            "hardcover",
        ] {
            assert!(!is_source_label(label), "{label}");
        }
        assert!(is_source_label(&"a".repeat(64)));
        assert!(!is_source_label(&"a".repeat(65)));
    }

    #[test]
    fn a_value_names_its_label_before_the_first_colon() {
        assert_eq!(source_label("librivox:47"), Some("librivox"));
        assert_eq!(source_label(" shop:a:b"), Some("shop"));
        assert_eq!(source_label("47"), None);
    }
}
