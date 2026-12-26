//! Why a theme was refused.

use crate::fonts::FontProblem;
use crate::png::LogoProblem;

/// A refused theme: where in the document, and what is wrong there.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{}{problem}", if path.is_empty() { String::new() } else { format!("{path}: ") })]
pub struct ThemeError {
    /// Dotted path of the value (`light.accentText`); empty for the
    /// document as a whole.
    pub path: String,
    /// The broken rule.
    pub problem: ThemeProblem,
}

/// The rule a theme broke.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ThemeProblem {
    /// The file is longer than [`crate::MAX_THEME_BYTES`].
    #[error("the file is larger than {} bytes", crate::MAX_THEME_BYTES)]
    TooLarge,
    /// Not JSON.
    #[error("not valid JSON")]
    Syntax,
    /// Written for a format version this build does not read.
    #[error(
        "must be {}, the theme format this version of Bookclerk reads",
        crate::SCHEMA_VERSION
    )]
    SchemaVersion,
    /// A key the format does not have.
    #[error("unknown key")]
    UnknownKey,
    /// A required key is absent.
    #[error("missing")]
    Missing,
    /// A value of the wrong JSON type.
    #[error("must be {0}")]
    Type(&'static str),
    /// Not a `#rrggbb` colour.
    #[error("must be a color written #rrggbb")]
    Color,
    /// Not one of the listed choices, or outside the allowed range.
    #[error("must be {0}")]
    Value(&'static str),
    /// A refused font stack.
    #[error("{0}")]
    Font(#[from] FontProblem),
    /// A logo path that could leave the package or is not a PNG's.
    #[error("must be the relative path of a .png file in the package")]
    LogoPath,
    /// A refused logo file.
    #[error("the logo {0}")]
    Logo(#[from] LogoProblem),
    /// Two colours are too close to read.
    #[error("contrast with {with} is {found:.2}, needs {needed}")]
    Contrast {
        /// Dotted path of the other colour.
        with: String,
        /// The contrast the two have.
        found: f64,
        /// The least contrast this pair may have.
        needed: f64,
    },
}

impl ThemeProblem {
    /// Stable name of the rule, shared with the TypeScript and Python
    /// checks.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::Syntax => "syntax",
            Self::SchemaVersion => "schema_version",
            Self::UnknownKey => "unknown_key",
            Self::Missing => "missing",
            Self::Type(_) => "type",
            Self::Color => "color",
            Self::Value(_) => "value",
            Self::Font(_) => "font",
            Self::LogoPath => "logo_path",
            Self::Logo(_) => "logo",
            Self::Contrast { .. } => "contrast",
        }
    }
}

impl ThemeError {
    /// Pairs a problem with where it is.
    pub(crate) fn at(path: impl Into<String>, problem: impl Into<ThemeProblem>) -> Self {
        Self {
            path: path.into(),
            problem: problem.into(),
        }
    }
}
