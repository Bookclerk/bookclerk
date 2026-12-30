//! Bookclerk's theme format.
//!
//! A theme is data: a `theme.json` with colours for named roles, font
//! names, corner and spacing choices, and up to two PNG logos. This crate
//! checks one ([`ThemeSource::parse`]), fills what it leaves out from the
//! classic theme, and freezes the result as a [`Theme`] with a
//! content-derived [`ThemeRevision`]. A frozen theme compiles to the web
//! app's style sheet ([`Theme::web_css`]) and to the plain values an email
//! needs ([`Theme::email`]).
//!
//! Nothing a theme's author wrote reaches a style sheet as text: colours
//! are parsed to three bytes, fonts to checked names, and choices to
//! enums, and both outputs are written from those values. A theme can
//! therefore carry no selector, URL, script or import.
//!
//! Everything but [`PackagedTheme::read`] is sans-IO, so the host, the
//! packager's check and the fuzzer run the same code. The format is described in
//! `docs/plugins/themes.md`.

mod color;
mod css;
mod document;
mod error;
mod fonts;
mod package;
mod png;
mod tokens;

pub use color::Rgb;
pub use css::classic_web_css;
pub use document::{
    json_schema, EmailTheme, LogoSlot, Logos, Theme, ThemeRevision, ThemeSource, MAX_THEME_BYTES,
    MAX_THEME_NAME_CHARS, SCHEMA_VERSION,
};
pub use error::{ThemeError, ThemeProblem};
pub use fonts::{FontProblem, FontStack, MAX_FAMILIES, MAX_FAMILY_LEN};
pub use package::{PackageError, PackagedTheme};
pub use png::{Logo, LogoProblem, MAX_LOGO_ASPECT, MAX_LOGO_BYTES, MAX_LOGO_SIDE, MIN_LOGO_HEIGHT};
pub use tokens::{
    ColorRole, Corners, EmailPalette, EmailRole, Palette, PlayerPalette, PlayerRole, Spacing,
    SCRIM_OPACITY,
};
