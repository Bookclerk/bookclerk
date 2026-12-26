//! Font stacks: names of fonts a device may have, never a file or a URL.

/// Most families in one stack.
pub const MAX_FAMILIES: usize = 8;
/// Longest family name, in characters.
pub const MAX_FAMILY_LEN: usize = 48;

/// Names CSS reads as keywords: they are written without quotes.
const KEYWORDS: [&str; 10] = [
    "serif",
    "sans-serif",
    "monospace",
    "system-ui",
    "ui-serif",
    "ui-sans-serif",
    "ui-rounded",
    "ui-monospace",
    "-apple-system",
    "BlinkMacSystemFont",
];

/// Generic families one of which must end a stack, so text always has a
/// font.
const LAST: [&str; 3] = ["serif", "sans-serif", "monospace"];

/// Words that mean something else in `font-family`.
const RESERVED: [&str; 7] = [
    "inherit",
    "initial",
    "unset",
    "revert",
    "revert-layer",
    "default",
    "none",
];

/// Web fonts the app bundles, each with the local face that has the same
/// metrics and stands in until the font has loaded.
const BUNDLED: [(&str, &str); 2] = [
    ("Literata", "Literata Fallback"),
    ("Source Sans 3", "Source Sans 3 Fallback"),
];

/// Why a font stack was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FontProblem {
    /// Empty, or more than [`MAX_FAMILIES`].
    #[error("needs 1 to {MAX_FAMILIES} font names")]
    Count,
    /// A name holds a character other than letters, digits, spaces and
    /// hyphens, is too long, or is a CSS keyword.
    #[error("font names are 1 to {MAX_FAMILY_LEN} letters, digits, spaces and hyphens")]
    Name,
    /// The last name is not a generic family.
    #[error("must end with serif, sans-serif or monospace")]
    Generic,
}

/// An ordered list of font family names, ending in a generic one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontStack(Vec<String>);

impl FontStack {
    /// Checks and keeps a list of family names.
    ///
    /// # Errors
    ///
    /// A [`FontProblem`] naming the broken rule.
    pub fn new(families: Vec<String>) -> Result<Self, FontProblem> {
        if families.is_empty() || families.len() > MAX_FAMILIES {
            return Err(FontProblem::Count);
        }
        if !families.iter().all(|name| is_family(name)) {
            return Err(FontProblem::Name);
        }
        match families.last() {
            Some(last) if LAST.contains(&last.as_str()) => Ok(Self(families)),
            Some(_) | None => Err(FontProblem::Generic),
        }
    }

    /// The family names, in order.
    #[must_use]
    pub fn families(&self) -> &[String] {
        &self.0
    }

    /// The stack as a `font-family` value for an email's inline style.
    #[must_use]
    pub fn css(&self) -> String {
        join(self.0.iter().map(String::as_str))
    }

    /// The stack as a `font-family` value for the web app, with the stand-in
    /// face after each bundled web font.
    #[must_use]
    pub fn web_css(&self) -> String {
        join(self.0.iter().flat_map(|name| {
            let stand_in = BUNDLED
                .iter()
                .find(|(font, _)| font == name)
                .map(|(_, stand_in)| *stand_in);
            std::iter::once(name.as_str()).chain(stand_in)
        }))
    }
}

/// Whether a name may appear in a stack.
fn is_family(name: &str) -> bool {
    if KEYWORDS.contains(&name) {
        return true;
    }
    name.len() <= MAX_FAMILY_LEN
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.ends_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'-')
        && !RESERVED.iter().any(|word| name.eq_ignore_ascii_case(word))
}

/// Joins names with commas, quoting those that are not one identifier.
fn join<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names
        .map(|name| {
            if name.contains(' ') {
                format!("'{name}'")
            } else {
                name.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(names: &[&str]) -> Result<FontStack, FontProblem> {
        FontStack::new(names.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn a_stack_is_plain_names_ending_in_a_generic_family() {
        let fonts = stack(&["Literata", "Times New Roman", "-apple-system", "serif"]).unwrap();
        assert_eq!(
            fonts.css(),
            "Literata, 'Times New Roman', -apple-system, serif"
        );
        assert_eq!(
            fonts.web_css(),
            "Literata, 'Literata Fallback', 'Times New Roman', -apple-system, serif"
        );
        assert_eq!(stack(&[]), Err(FontProblem::Count));
        assert_eq!(stack(&["serif"; 9]), Err(FontProblem::Count));
        assert_eq!(stack(&["Georgia"]), Err(FontProblem::Generic));
        for bad in [
            "", "a'b", "a;b", "url(x)", "Inherit", "-moz-x", "3D", "x ", "é",
        ] {
            assert_eq!(stack(&[bad, "serif"]), Err(FontProblem::Name), "{bad}");
        }
    }
}
