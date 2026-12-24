//! Plugin description validation: one short line of plain text.
//!
//! The optional `description` key in `plugin.toml` says what the plugin is
//! for. Settings shows it as plain text under the plugin's name, so it is
//! kept to a single line of bounded length. The TypeScript and Python author
//! tools apply the same rule with the same messages
//! (`fixtures/tools/manifest-cases.json`).

use crate::{Error, Result};

/// Longest `description` a manifest may carry, in Unicode scalar values.
pub const MAX_DESCRIPTION_CHARS: usize = 300;

/// Validates a `description` string from `plugin.toml`.
///
/// # Arguments
///
/// * `raw` - Field value exactly as written.
///
/// # Errors
///
/// Returns [`Error::Message`] when the text has a line break or another
/// control character, is blank, or is longer than [`MAX_DESCRIPTION_CHARS`].
///
/// # Examples
///
/// ```
/// use bookclerk_plugin_manifest::validate_description;
///
/// assert!(validate_description("Downloads cover art.").is_ok());
/// assert!(validate_description("two\nlines").is_err());
/// ```
pub fn validate_description(raw: &str) -> Result<()> {
    if raw
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(Error::message(
            "plugin.toml: `description` must be one line without control characters",
        ));
    }
    if raw.trim().is_empty() {
        return Err(Error::message(
            "plugin.toml: `description` must not be empty (omit the key instead)",
        ));
    }
    if raw.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(Error::message(format!(
            "plugin.toml: `description` must be at most {MAX_DESCRIPTION_CHARS} characters"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The length limit counts characters, so a multi-byte one costs one.
    ///
    /// # Panics
    ///
    /// When the limit is applied to bytes or is off by one.
    #[test]
    fn the_limit_counts_characters_not_bytes() {
        assert!(validate_description(&"é".repeat(MAX_DESCRIPTION_CHARS)).is_ok());
        assert!(validate_description(&"é".repeat(MAX_DESCRIPTION_CHARS + 1)).is_err());
    }

    /// Blank text, line breaks and other control characters are refused.
    ///
    /// # Panics
    ///
    /// When one of them is accepted.
    #[test]
    fn blank_and_multi_line_text_is_refused() {
        for bad in [
            "",
            "   ",
            "\u{2003}",
            "a\nb",
            "a\u{85}b",
            "a\u{2028}b",
            "\u{7f}",
        ] {
            assert!(validate_description(bad).is_err(), "{bad:?}");
        }
    }
}
