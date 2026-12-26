//! External identifiers: normalisation and the key they are stored under.

use unicode_normalization::UnicodeNormalization;

use crate::kinds::{IdentifierScheme, Level, Strength};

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

/// Labels whose values are numbers: digits without a leading zero.
const NUMBERED_SOURCE_LABELS: &[&str] = &["goodreads", "gutenberg", "librarything", "librivox"];

/// Longest label of a source id, in bytes.
const MAX_SOURCE_LABEL_BYTES: usize = 64;

/// Longest value of a source id, in bytes.
const MAX_SOURCE_VALUE_BYTES: usize = 128;

/// Most digits of a numbered source id.
const MAX_SOURCE_DIGITS: usize = 12;

/// One normalised external identifier, as stored and compared.
///
/// `marketplace` is the lower-cased marketplace for a scheme scoped to one
/// ([`IdentifierScheme::marketplace_scoped`]) and empty for a global scheme,
/// so two spellings of one identifier always compare equal.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IdentifierKey {
    /// Scheme the value belongs to.
    pub scheme: IdentifierScheme,
    /// Normalised value (ISBN-13 without separators, upper-case ASIN, …).
    pub value: String,
    /// Lower-cased marketplace for a scoped scheme; empty otherwise.
    pub marketplace: String,
}

impl IdentifierKey {
    /// Normalises a raw identifier into its stored key.
    ///
    /// # Arguments
    ///
    /// * `scheme` - The identifier's scheme.
    /// * `raw` - The value as the source printed it.
    /// * `marketplace` - The marketplace the source scoped it to, if any;
    ///   used only for a scoped scheme.
    /// * `fallback_marketplace` - The listing's own marketplace, used when a
    ///   scoped identifier names none.
    ///
    /// # Returns
    ///
    /// `None` when the value is blank after normalising.
    #[must_use]
    pub fn new(
        scheme: IdentifierScheme,
        raw: &str,
        marketplace: Option<&str>,
        fallback_marketplace: &str,
    ) -> Option<Self> {
        let value = normalize_identifier(scheme, raw)?;
        let marketplace = if scheme.marketplace_scoped() {
            marketplace
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or(fallback_marketplace)
                .trim()
                .to_ascii_lowercase()
        } else {
            String::new()
        };
        Some(Self {
            scheme,
            value,
            marketplace,
        })
    }

    /// The level whose identifier table this key belongs in.
    #[must_use]
    pub fn level(&self) -> Level {
        self.scheme.level()
    }

    /// Whether this key names exactly one edition (or one work).
    #[must_use]
    pub fn strength(&self) -> Strength {
        self.scheme.strength()
    }

    /// The unique key a strong identifier is stored under, `None` for a weak one.
    ///
    /// Strong edition identifiers are unique across the library. SQL keeps
    /// that with a nullable `UNIQUE` column holding this text (`NULL` for
    /// weak rows, which never conflict).
    #[must_use]
    pub fn strong_key(&self) -> Option<String> {
        match self.strength() {
            Strength::Strong => Some(format!(
                "{}\u{1f}{}\u{1f}{}",
                self.scheme.as_str(),
                self.marketplace,
                self.value
            )),
            Strength::Weak => None,
        }
    }
}

/// Trims and normalises an identifier value for its scheme.
///
/// ASINs are upper-cased. ISBNs lose hyphens, spaces and Unicode dashes,
/// are upper-cased (`x` check digit), and a valid ISBN-10 becomes its
/// ISBN-13. OpenLibrary and Hardcover ids are kept as given;
/// a global catalog id is upper-cased and must have its form. A source id
/// is `label:value`: a label of lower-case letters, digits, `-` and `_`
/// that is not reserved, and a value kept as given but for Unicode
/// composition (NFC).
///
/// # Arguments
///
/// * `scheme` - The identifier's scheme.
/// * `raw` - The value as the source printed it.
///
/// # Returns
///
/// `None` when the value is blank, or a catalog or source id that is not in
/// its form.
#[must_use]
pub fn normalize_identifier(scheme: IdentifierScheme, raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let normalised = match scheme {
        IdentifierScheme::Asin => value.to_ascii_uppercase(),
        IdentifierScheme::Isbn => normalize_isbn(value),
        IdentifierScheme::OpenLibraryEdition
        | IdentifierScheme::OpenLibraryWork
        | IdentifierScheme::HardcoverBook
        | IdentifierScheme::HardcoverEdition => value.to_string(),
        IdentifierScheme::CatalogEdition => catalog_id(value, b'E')?,
        IdentifierScheme::CatalogWork => catalog_id(value, b'W')?,
        IdentifierScheme::SourceEdition | IdentifierScheme::SourceWork => source_id(value)?,
    };
    (!normalised.is_empty()).then_some(normalised)
}

/// Whether `label` may name a source's ids: 1 to 64 lower-case letters,
/// digits, dashes and underscores, and not one of
/// [`RESERVED_SOURCE_LABELS`].
#[must_use]
pub fn is_source_label(label: &str) -> bool {
    (1..=MAX_SOURCE_LABEL_BYTES).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        && !RESERVED_SOURCE_LABELS.contains(&label)
}

/// A source id, `label:value`, in its one spelling.
///
/// # Returns
///
/// `None` when the label is not one ([`is_source_label`]), or the value is
/// blank, longer than 128 bytes, holds a control character, or is not a
/// number where the label's ids are numbers.
fn source_id(raw: &str) -> Option<String> {
    let (label, value) = raw.split_once(':')?;
    if !is_source_label(label) {
        return None;
    }
    let value: String = value.trim().nfc().collect();
    if value.is_empty()
        || value.len() > MAX_SOURCE_VALUE_BYTES
        || value.chars().any(char::is_control)
    {
        return None;
    }
    let numbered = NUMBERED_SOURCE_LABELS.contains(&label);
    let is_number = value.len() <= MAX_SOURCE_DIGITS
        && !value.starts_with('0')
        && value.bytes().all(|b| b.is_ascii_digit());
    (!numbered || is_number).then(|| format!("{label}:{value}"))
}

/// A global catalog id: the type `letter` and 26 Crockford base32
/// characters, 128 bits, so the first is at most `7`.
///
/// # Returns
///
/// The id upper-cased, or `None` when it has another form.
fn catalog_id(value: &str, letter: u8) -> Option<String> {
    let id = value.to_ascii_uppercase();
    let bytes = id.as_bytes();
    let formed = bytes.len() == 27
        && bytes[0] == letter
        && matches!(bytes[1], b'0'..=b'7')
        && bytes[2..].iter().all(|b| {
            b.is_ascii_digit()
                || (b.is_ascii_uppercase() && !matches!(b, b'I' | b'L' | b'O' | b'U'))
        });
    formed.then_some(id)
}

/// An ISBN without separators, as ISBN-13 when it is a valid ISBN-10.
fn normalize_isbn(value: &str) -> String {
    let compact: String = value
        .chars()
        .filter(|c| !matches!(c, '-' | ' ' | '\u{2010}'..='\u{2015}'))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    isbn10_to_isbn13(&compact).unwrap_or(compact)
}

/// The ISBN-13 for a valid ISBN-10 (nine digits plus a digit or `X` check).
///
/// # Returns
///
/// `None` when `isbn10` is not a valid ISBN-10, check digit included.
fn isbn10_to_isbn13(isbn10: &str) -> Option<String> {
    let bytes = isbn10.as_bytes();
    if bytes.len() != 10 {
        return None;
    }
    let mut sum10 = 0u32;
    for (weight, byte) in (1..=10u32).rev().zip(bytes) {
        let digit = match byte {
            b'0'..=b'9' => u32::from(byte - b'0'),
            b'X' if weight == 1 => 10,
            _ => return None,
        };
        sum10 += weight * digit;
    }
    if !sum10.is_multiple_of(11) {
        return None;
    }
    // Ten ASCII bytes, so the first nine are a valid `str` prefix.
    let body = format!("978{}", isbn10.get(..9)?);
    let sum13: u32 = body
        .bytes()
        .zip([1u32, 3].into_iter().cycle())
        .map(|(byte, weight)| u32::from(byte - b'0') * weight)
        .sum();
    Some(format!("{body}{}", (10 - sum13 % 10) % 10))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isbns_normalise_to_isbn13() {
        let n = |raw| normalize_identifier(IdentifierScheme::Isbn, raw);
        assert_eq!(n("0-14-044913-2").as_deref(), Some("9780140449136"));
        assert_eq!(n("978-0-14-044913-6").as_deref(), Some("9780140449136"));
        assert_eq!(
            n("0\u{2011}14\u{2011}044913\u{2011}2").as_deref(),
            Some("9780140449136")
        );
        assert_eq!(n("080442957x").as_deref(), Some("9780804429573"));
        // An invalid ISBN-10 is kept compact rather than converted.
        assert_eq!(n("0140449136").as_deref(), Some("0140449136"));
        assert_eq!(n("  "), None);
        assert_eq!(n("--"), None);
    }

    #[test]
    fn source_ids_are_a_label_and_a_value() {
        let n = |raw: &str| normalize_identifier(IdentifierScheme::SourceEdition, raw);
        assert_eq!(n(" librivox: 47 ").as_deref(), Some("librivox:47"));
        // Only the first colon splits, and case is kept.
        assert_eq!(n("my-store_2:Ab:C").as_deref(), Some("my-store_2:Ab:C"));
        // One spelling of a composed letter.
        assert_eq!(n("shop:e\u{301}").as_deref(), Some("shop:\u{e9}"));
        for bad in [
            "47",
            ":47",
            "librivox:",
            "LibriVox:47",
            "my shop:1",
            "isbn:9780140449136",
            "hardcover:1",
            "librivox:047",
            "librivox:x47",
            "librivox:1234567890123",
            "shop:a\u{7}b",
        ] {
            assert_eq!(n(bad), None, "{bad}");
        }
        assert_eq!(n(&format!("{}:1", "a".repeat(65))), None);
        assert_eq!(n(&format!("shop:{}", "a".repeat(129))), None);
        assert!(n(&format!("{}:{}", "a".repeat(64), "b".repeat(128))).is_some());
        // The two levels never share a key.
        let edition =
            IdentifierKey::new(IdentifierScheme::SourceEdition, "goodreads:1", None, "").unwrap();
        let work =
            IdentifierKey::new(IdentifierScheme::SourceWork, "goodreads:1", None, "").unwrap();
        assert_eq!(
            (edition.level(), work.level()),
            (Level::Edition, Level::Work)
        );
        assert_ne!(edition.strong_key(), work.strong_key());
    }

    #[test]
    fn asins_upper_case_and_scope_to_a_marketplace() {
        let key = IdentifierKey::new(IdentifierScheme::Asin, " b0abc ", None, "US").unwrap();
        assert_eq!(key.value, "B0ABC");
        assert_eq!(key.marketplace, "us");
        let uk = IdentifierKey::new(IdentifierScheme::Asin, "B0ABC", Some("UK"), "us").unwrap();
        assert_eq!(uk.marketplace, "uk");
        assert_ne!(key.strong_key(), uk.strong_key());
    }

    #[test]
    fn global_schemes_ignore_the_marketplace() {
        let key =
            IdentifierKey::new(IdentifierScheme::Isbn, "9780140449136", Some("uk"), "us").unwrap();
        assert_eq!(key.marketplace, "");
        assert_eq!(key.strong_key(), None);
        let ol =
            IdentifierKey::new(IdentifierScheme::OpenLibraryEdition, "OL1M", None, "us").unwrap();
        assert_eq!(
            ol.strong_key().as_deref(),
            Some("openlibrary_edition\u{1f}\u{1f}OL1M")
        );
    }
}
