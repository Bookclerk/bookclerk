//! The languages a library keeps (`output.languages`).
//!
//! A delivery can carry an audio stream per language. Copies that hold one
//! stream (MP3, Opus) are written once per language the delivery carries;
//! this list narrows which. An empty list keeps every language.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Most languages `output.languages` names.
pub const MAX_OUTPUT_LANGUAGES: usize = 16;

/// Longest language tag `output.languages` accepts, in bytes (a BCP 47
/// tag with a region and script fits).
pub const MAX_LANGUAGE_TAG_BYTES: usize = 35;

/// One language a library keeps, as the operator wrote it: a language tag
/// or code (`en`, `en-US`, `spa`), lowercased. The acquire normalizes it
/// before comparing it with a stream's language, so `eng` and `en` name
/// the same language.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OutputLanguage(String);

impl OutputLanguage {
    /// Reads one language tag.
    ///
    /// # Errors
    ///
    /// A message naming the problem when `raw` is empty, longer than
    /// [`MAX_LANGUAGE_TAG_BYTES`], or holds anything but ASCII letters,
    /// digits, `-` and `_`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let tag = raw.trim();
        if tag.is_empty() {
            return Err("a language is empty".into());
        }
        if tag.len() > MAX_LANGUAGE_TAG_BYTES {
            return Err(format!(
                "a language is longer than {MAX_LANGUAGE_TAG_BYTES} bytes"
            ));
        }
        if !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!(
                "`{tag}` is not a language code (letters, digits, `-` and `_` only)"
            ));
        }
        Ok(Self(tag.to_ascii_lowercase()))
    }

    /// The tag as stored.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for OutputLanguage {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(&raw)
    }
}

impl From<OutputLanguage> for String {
    fn from(language: OutputLanguage) -> Self {
        language.0
    }
}

impl fmt::Display for OutputLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Reads a comma-separated `output.languages` value. Blank entries are
/// skipped and a repeated language is kept once, so `""` is the empty list
/// (every language).
///
/// # Errors
///
/// The first entry that is not a language ([`OutputLanguage::parse`]), or
/// a list of more than [`MAX_OUTPUT_LANGUAGES`].
pub fn parse_output_languages(value: &str) -> Result<Vec<OutputLanguage>, String> {
    let mut languages: Vec<OutputLanguage> = Vec::new();
    for entry in value.split(',').filter(|entry| !entry.trim().is_empty()) {
        let language = OutputLanguage::parse(entry)?;
        if !languages.contains(&language) {
            if languages.len() == MAX_OUTPUT_LANGUAGES {
                return Err(format!("at most {MAX_OUTPUT_LANGUAGES} languages"));
            }
            languages.push(language);
        }
    }
    validate_output_languages(&languages)?;
    Ok(languages)
}

/// Checks a list read some other way (a settings document) against the
/// rules [`parse_output_languages`] applies: no language named twice and
/// at most [`MAX_OUTPUT_LANGUAGES`].
///
/// # Errors
///
/// A message when the list names a language twice or more than
/// [`MAX_OUTPUT_LANGUAGES`] languages.
pub fn validate_output_languages(languages: &[OutputLanguage]) -> Result<(), String> {
    // The count first: the repeat scan is quadratic in the list's length.
    if languages.len() > MAX_OUTPUT_LANGUAGES {
        return Err(format!(
            "at most {MAX_OUTPUT_LANGUAGES} languages, got {}",
            languages.len()
        ));
    }
    for (at, language) in languages.iter().enumerate() {
        if languages[..at].contains(language) {
            return Err(format!("`{language}` is named twice"));
        }
    }
    Ok(())
}

/// Writes a list back in the form [`parse_output_languages`] reads.
#[must_use]
pub fn format_output_languages(languages: &[OutputLanguage]) -> String {
    languages
        .iter()
        .map(OutputLanguage::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

/// Whether storage key `key` names `language` as a word of its own: the
/// code between characters that are not ASCII letters or digits (or the
/// key's ends), as the ` (<language>)` suffix and the `<language>` naming
/// token write it. Case is ignored; an empty language names nothing.
#[must_use]
pub fn key_names_language(key: &str, language: &str) -> bool {
    if language.is_empty() {
        return false;
    }
    let key = key.to_ascii_lowercase();
    let language = language.to_ascii_lowercase();
    let bytes = key.as_bytes();
    let boundary = |at: Option<&u8>| at.is_none_or(|byte| !byte.is_ascii_alphanumeric());
    key.match_indices(&language).any(|(at, found)| {
        boundary(at.checked_sub(1).and_then(|before| bytes.get(before)))
            && boundary(bytes.get(at + found.len()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_names_a_language_only_as_a_word() {
        assert!(key_names_language("A/T (es).mp3", "es"));
        assert!(key_names_language("A/en/T.opus", "EN"));
        assert!(key_names_language("es-MX.mp3", "es-mx"));
        assert!(!key_names_language("A/Desert.mp3", "es"));
        assert!(!key_names_language("A/T.mp3", ""));
        assert!(!key_names_language("A/T (en).mp3", "es"));
    }

    #[test]
    fn a_list_reads_lowercased_once_each_and_blank_is_every_language() {
        let read = parse_output_languages(" en , ES-mx,,en ").expect("reads");
        assert_eq!(format_output_languages(&read), "en,es-mx");
        assert!(parse_output_languages("").expect("empty").is_empty());
        assert!(parse_output_languages(" , ").expect("blank").is_empty());
    }

    #[test]
    fn a_bad_tag_or_too_many_is_refused() {
        assert!(parse_output_languages("en,fr ench").is_err());
        assert!(parse_output_languages("en;fr").is_err());
        assert!(OutputLanguage::parse(&"a".repeat(MAX_LANGUAGE_TAG_BYTES + 1)).is_err());
        let many: Vec<String> = (0..=MAX_OUTPUT_LANGUAGES)
            .map(|i| format!("x{i}"))
            .collect();
        assert!(parse_output_languages(&many.join(",")).is_err());
        let twice: Vec<OutputLanguage> =
            serde_json::from_str(r#"["en","EN"]"#).expect("each tag reads");
        assert!(validate_output_languages(&twice).is_err());
    }

    #[test]
    fn a_document_round_trips_through_serde() {
        let language: OutputLanguage = serde_json::from_str("\"PT-br\"").expect("reads");
        assert_eq!(language.as_str(), "pt-br");
        assert_eq!(
            serde_json::to_string(&language).expect("writes"),
            "\"pt-br\""
        );
        assert!(serde_json::from_str::<OutputLanguage>("\"\"").is_err());
    }
}
