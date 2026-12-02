//! The Library search grammar and substring matching for linked inventory pages.

use super::WindowEntry;
use bookclerk_node_proto::LookupEdition;

/// Parsed Library search terms, applied before paging the linked inventory.
pub struct WindowSearch(
    /// Nonempty terms in request order, with folded text for substring matching.
    Vec<(Field, String)>,
);

/// The bibliographic fields searchable through the linked edition view.
#[derive(Clone, Copy)]
enum Field {
    /// Any title, subtitle, author, narrator or series.
    Any,
    /// Title or subtitle.
    Title,
    /// The edition's credited authors.
    Author,
    /// The edition's credited narrators.
    Narrator,
    /// Series name.
    Series,
    /// Store product ID, exposed under both ASIN and ISBN search aliases.
    Product,
}

impl WindowSearch {
    /// Parses words, quoted phrases and field-qualified terms using the same
    /// syntax as the Library's client-side filter. Unknown prefixes are literal text.
    #[must_use]
    pub fn parse(mut input: &str) -> Self {
        let mut terms = Vec::new();
        loop {
            input = input.trim_start_matches(search_space);
            if input.is_empty() {
                break;
            }
            let prefix = input
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            let qualified = input[prefix..]
                .strip_prefix(':')
                .filter(|value| prefix > 0 && value.starts_with(|c: char| !search_space(c)));
            let value = qualified.unwrap_or(input);
            let (text, tail) = if let Some((quoted, rest)) = value
                .strip_prefix('"')
                .and_then(|phrase| phrase.split_once('"'))
            {
                (quoted, rest)
            } else {
                let end = value.find(search_space).unwrap_or(value.len());
                (&value[..end], &value[end..])
            };
            let field = qualified.map(|_| input[..prefix].to_ascii_lowercase());
            let (field, term) = match field.as_deref() {
                None => (Field::Any, text.to_lowercase()),
                Some("title") => (Field::Title, text.to_lowercase()),
                Some("author") => (Field::Author, text.to_lowercase()),
                Some("narrator") => (Field::Narrator, text.to_lowercase()),
                Some("series") => (Field::Series, text.to_lowercase()),
                Some("asin" | "isbn") => (Field::Product, text.to_lowercase()),
                // Case folding is context-sensitive (e.g. final sigma). The browser
                // folds the complete unknown-field token before stripping its quotes.
                Some(_) => (
                    Field::Any,
                    input[..input.len() - tail.len()]
                        .to_lowercase()
                        .replace('"', ""),
                ),
            };
            let term = term.trim_matches(search_space);
            if !term.is_empty() {
                terms.push((field, term.to_owned()));
            }
            input = tail;
        }
        Self(terms)
    }

    /// Returns whether every term matches some edition. Different terms may
    /// match different editions of the same merged work.
    #[must_use]
    pub fn matches(&self, entry: &WindowEntry) -> bool {
        self.0.iter().all(|(field, term)| {
            entry
                .editions
                .iter()
                .any(|held| field.matches(&held.edition, term))
        })
    }
}

impl Field {
    /// Compares a parsed, lowercase substring with this edition's selected fields.
    fn matches(self, edition: &LookupEdition, term: &str) -> bool {
        let meta = &edition.metadata;
        let contains = |s: &str| s.to_lowercase().contains(term);
        match self {
            Self::Any => [
                Some(meta.title.as_str()),
                meta.subtitle.as_deref(),
                meta.authors.as_deref(),
                meta.narrators.as_deref(),
                meta.series.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(contains),
            Self::Title => contains(&meta.title) || meta.subtitle.as_deref().is_some_and(contains),
            Self::Author => meta.authors.as_deref().is_some_and(contains),
            Self::Narrator => meta.narrators.as_deref().is_some_and(contains),
            Self::Series => meta.series.as_deref().is_some_and(contains),
            Self::Product => contains(&edition.product_id),
        }
    }
}

/// ECMAScript whitespace used by the Library's word and phrase parser.
fn search_space(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_plane::WindowEntryEdition;
    use bookclerk_node_proto::{Availability, CatalogMetadata};

    #[test]
    fn library_terms_match_across_editions_before_paging() {
        let held = |product: &str, metadata: CatalogMetadata| WindowEntryEdition {
            parent_library_id: "remote".into(),
            owner_origin: "https://remote.example".into(),
            edition: LookupEdition {
                store: "audible".into(),
                marketplace: "us".into(),
                product_id: product.into(),
                availability: Availability::Owned,
                formats: Vec::new(),
                metadata,
            },
            yours: true,
            copy: None,
            work_ref: "w1".into(),
        };
        let entry = WindowEntry {
            key: "w1".into(),
            work_id: None,
            editions: vec![
                held(
                    "ASIN001",
                    CatalogMetadata {
                        title: "The Night Sky".into(),
                        subtitle: Some("A Field Guide".into()),
                        authors: Some("Olga Díaz".into()),
                        asin: Some("Metadata ASIN".into()),
                        isbn: Some("Metadata ISBN".into()),
                        ..Default::default()
                    },
                ),
                held(
                    "ISBN002",
                    CatalogMetadata {
                        title: "Unknown:deep space".into(),
                        narrators: Some("Sam Reed".into()),
                        series: Some("Études".into()),
                        ..Default::default()
                    },
                ),
            ],
        };
        for query in [
            "",
            " \"\"  ",
            "nIgHt Díaz",
            "TITLE:\"field guide\" narrator:reed series:ÉTUDES",
            "asin:002 isbn:001",
            "unknown:\"deep space\"",
            "\u{feff}sky\u{00a0}author:olga",
            "\"night sky\"",
        ] {
            assert!(WindowSearch::parse(query).matches(&entry), "{query:?}");
        }
        for query in [
            "Díaz missing",
            "author:reed",
            "ASIN001",
            "asin:metadata",
            "isbn:metadata",
            "other:sky",
            "\"night field\"",
            "author:",
            "series:\"unterminated",
        ] {
            assert!(!WindowSearch::parse(query).matches(&entry), "{query:?}");
        }
        let empty = WindowEntry {
            key: "none".into(),
            work_id: None,
            editions: Vec::new(),
        };
        assert!(WindowSearch::parse("").matches(&empty));
        assert!(!WindowSearch::parse("x").matches(&empty));
    }
}
