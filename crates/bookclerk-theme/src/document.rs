//! Reads `theme.json`, and the frozen form the library stores.

use std::fmt;
use std::sync::LazyLock;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::color::Rgb;
use crate::error::{ThemeError, ThemeProblem};
use crate::fonts::FontStack;
use crate::png::Logo;
use crate::tokens::{
    ColorRole, Corners, EmailPalette, EmailRole, Palette, PlayerPalette, PlayerRole, Spacing,
    SCRIM_OPACITY,
};

/// The theme format this crate reads and writes.
pub const SCHEMA_VERSION: u64 = 1;
/// Longest `theme.json`, in bytes.
pub const MAX_THEME_BYTES: usize = 16 * 1024;
/// Longest theme name and logo description, in characters.
pub const MAX_THEME_NAME_CHARS: usize = 64;
/// Longest logo path, in bytes.
const MAX_LOGO_PATH_BYTES: usize = 200;

/// The classic theme's document, which also fills what a theme leaves out.
const CLASSIC_JSON: &str = include_str!("classic.json");

/// Which mode a logo is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogoSlot {
    /// Shown on light surfaces, and in email.
    Light,
    /// Shown on dark surfaces.
    Dark,
}

impl LogoSlot {
    /// Both slots.
    pub const ALL: [Self; 2] = [Self::Light, Self::Dark];

    /// The slot's key in `theme.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// A theme's logos, which replace Bookclerk's own in the top bar and in
/// email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logos {
    /// Shown on light surfaces, and in email.
    light: Logo,
    /// Shown on dark surfaces.
    dark: Logo,
    /// What the logo says, for people who can't see it.
    alt: String,
}

impl Logos {
    /// The logo for one mode.
    #[must_use]
    pub fn get(&self, slot: LogoSlot) -> &Logo {
        match slot {
            LogoSlot::Light => &self.light,
            LogoSlot::Dark => &self.dark,
        }
    }

    /// What the logo says.
    #[must_use]
    pub fn alt(&self) -> &str {
        &self.alt
    }
}

/// The values an email is drawn with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailTheme {
    /// Colours.
    pub palette: EmailPalette,
    /// Headings; only fonts a mail client already has are used.
    pub heading_font: FontStack,
    /// Everything else.
    pub body_font: FontStack,
}

/// What the document sets, without a name or logo files.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    /// Light mode's colours.
    light: Palette,
    /// Dark mode's colours.
    dark: Palette,
    /// The players' colours.
    player: PlayerPalette,
    /// Headings.
    heading_font: FontStack,
    /// Everything else.
    body_font: FontStack,
    /// Corner choice.
    corners: Corners,
    /// Spacing choice.
    spacing: Spacing,
    /// What email uses.
    email: EmailTheme,
}

/// The logos a document names, by path or by checksum.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LogoRefs {
    /// Reference for light surfaces.
    light: String,
    /// Reference for dark surfaces.
    dark: String,
    /// Checked description.
    alt: String,
}

/// A checked `theme.json` whose logo files have not been read yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeSource {
    /// Everything but the logos.
    look: Look,
    /// Package paths of the logos.
    logos: Option<LogoRefs>,
}

impl ThemeSource {
    /// Checks a package's `theme.json`.
    ///
    /// Values the document leaves out come from the classic theme, except
    /// that email colours and fonts follow the document's own light colours
    /// and fonts when it sets any. The contrast rules apply to the filled-in
    /// result.
    ///
    /// # Errors
    ///
    /// A [`ThemeError`] naming the first value that breaks a rule.
    pub fn parse(bytes: &[u8]) -> Result<Self, ThemeError> {
        let document = root(bytes, &["$schema"])?;
        if let Some(schema) = document.get("$schema") {
            text(schema, "$schema")?;
        }
        let look = Look::read(&document, Some(&CLASSIC.look))?;
        look.check_contrast()?;
        let logos = LogoRefs::read(&document)?;
        for (slot, path) in logos.iter().flat_map(LogoRefs::each) {
            if !is_logo_path(path) {
                return Err(ThemeError::at(
                    format!("logos.{}", slot.key()),
                    ThemeProblem::LogoPath,
                ));
            }
        }
        Ok(Self { look, logos })
    }

    /// Package paths of the logo files, each named once.
    #[must_use]
    pub fn logo_paths(&self) -> Vec<&str> {
        let mut paths: Vec<&str> = self
            .logos
            .iter()
            .flat_map(LogoRefs::each)
            .map(|(_, path)| path)
            .collect();
        paths.dedup();
        paths
    }

    /// Reads the logo files and freezes the theme under its display name.
    ///
    /// # Arguments
    ///
    /// * `name` - The plugin's name, shown to people.
    /// * `read` - Returns a package file by its path, or `None` when it is
    ///   not there. A reader should stop at [`crate::MAX_LOGO_BYTES`] plus
    ///   one byte.
    ///
    /// # Errors
    ///
    /// A [`ThemeError`] for a bad name or a missing or refused logo.
    pub fn freeze(
        self,
        name: &str,
        mut read: impl FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Theme, ThemeError> {
        check_label(name, "name")?;
        let logos = self
            .logos
            .map(|refs| {
                let mut load = |slot: LogoSlot, path: &str| {
                    let at = format!("logos.{}", slot.key());
                    let bytes =
                        read(path).ok_or_else(|| ThemeError::at(&*at, ThemeProblem::Missing))?;
                    Logo::new(bytes).map_err(|problem| ThemeError::at(at, problem))
                };
                Ok(Logos {
                    light: load(LogoSlot::Light, &refs.light)?,
                    dark: load(LogoSlot::Dark, &refs.dark)?,
                    alt: refs.alt,
                })
            })
            .transpose()?;
        Ok(Theme {
            name: name.to_string(),
            look: self.look,
            logos,
        })
    }
}

/// Content-derived id of a frozen theme: the SHA-256 of
/// [`Theme::to_json`], in lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThemeRevision(String);

impl ThemeRevision {
    /// Reads a revision from text.
    ///
    /// # Returns
    ///
    /// The revision, or `None` unless the text is 64 lower-case hex digits.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == 64
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| Self(text.to_string()))
    }

    /// The hex digits.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ThemeRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A checked theme with every value filled in. It never changes: a new
/// package version makes a new one with another [`ThemeRevision`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Name shown to people.
    name: String,
    /// Everything but the logos.
    look: Look,
    /// The logos, when the theme brings its own.
    logos: Option<Logos>,
}

/// The classic theme, parsed once.
static CLASSIC: LazyLock<Theme> = LazyLock::new(|| {
    let look = root(CLASSIC_JSON.as_bytes(), &[]).and_then(|doc| Look::read(&doc, None));
    // The document is part of this crate, and a test reads and checks it.
    #[allow(clippy::expect_used)]
    let look = look.expect("the classic theme is valid");
    Theme {
        name: "Bookclerk classic".into(),
        look,
        logos: None,
    }
});

impl Theme {
    /// Bookclerk's own look: the one used when no theme is chosen, and when
    /// the chosen one can't be read.
    #[must_use]
    pub fn classic() -> Self {
        CLASSIC.clone()
    }

    /// Name shown to people.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Light mode's colours.
    #[must_use]
    pub fn light(&self) -> &Palette {
        &self.look.light
    }

    /// Dark mode's colours.
    #[must_use]
    pub fn dark(&self) -> &Palette {
        &self.look.dark
    }

    /// The players' colours.
    #[must_use]
    pub fn player(&self) -> &PlayerPalette {
        &self.look.player
    }

    /// The web app's heading font.
    #[must_use]
    pub fn heading_font(&self) -> &FontStack {
        &self.look.heading_font
    }

    /// The web app's font for everything else.
    #[must_use]
    pub fn body_font(&self) -> &FontStack {
        &self.look.body_font
    }

    /// Corner choice, for the web app and email.
    #[must_use]
    pub fn corners(&self) -> Corners {
        self.look.corners
    }

    /// Spacing choice, for the web app.
    #[must_use]
    pub fn spacing(&self) -> Spacing {
        self.look.spacing
    }

    /// The values an email is drawn with; its corners are
    /// [`Corners::email_px`] of [`Self::corners`] and its logo the light
    /// one of [`Self::logos`].
    #[must_use]
    pub fn email(&self) -> &EmailTheme {
        &self.look.email
    }

    /// The logos, when the theme brings its own.
    #[must_use]
    pub fn logos(&self) -> Option<&Logos> {
        self.logos.as_ref()
    }

    /// The theme's id.
    #[must_use]
    pub fn revision(&self) -> ThemeRevision {
        ThemeRevision(sha256(self.to_json().as_bytes()))
    }

    /// The frozen document: `theme.json`'s shape with every value present,
    /// the name, and each logo as its file's SHA-256. The same theme always
    /// gives the same bytes.
    #[must_use]
    pub fn to_json(&self) -> String {
        let look = &self.look;
        let mode = |palette: &Palette| {
            let mut out: Map<String, Value> = ColorRole::ALL
                .iter()
                .map(|role| (role.key().into(), palette.get(*role).to_string().into()))
                .collect();
            out.insert("scrimOpacity".into(), palette.scrim_opacity().into());
            Value::Object(out)
        };
        let player: Map<String, Value> = PlayerRole::ALL
            .iter()
            .map(|role| (role.key().into(), look.player.get(*role).to_string().into()))
            .collect();
        let mut email: Map<String, Value> = EmailRole::ALL
            .iter()
            .map(|role| {
                let color = look.email.palette.get(*role).to_string();
                (role.key().into(), color.into())
            })
            .collect();
        email.insert("heading".into(), json!(look.email.heading_font.families()));
        email.insert("body".into(), json!(look.email.body_font.families()));
        let mut document = json!({
            "schemaVersion": SCHEMA_VERSION,
            "name": self.name,
            "light": mode(&look.light),
            "dark": mode(&look.dark),
            "player": player,
            "typography": {
                "heading": look.heading_font.families(),
                "body": look.body_font.families(),
            },
            "corners": look.corners.key(),
            "spacing": look.spacing.key(),
            "email": email,
        });
        if let Some(logos) = &self.logos {
            document["logos"] = json!({
                "light": sha256(logos.light.bytes()),
                "dark": sha256(logos.dark.bytes()),
                "alt": logos.alt,
            });
        }
        // Keys in a fixed order whichever map `serde_json` was built with,
        // since the revision is a digest of these bytes.
        document.sort_all_objects();
        document.to_string()
    }

    /// Reads a frozen document back, with every check a package's theme
    /// passes, so a changed row never reaches a page.
    ///
    /// # Arguments
    ///
    /// * `bytes` - What [`Self::to_json`] wrote.
    /// * `revision` - The id it was stored under.
    /// * `logo` - Returns the stored logo file of a slot.
    ///
    /// # Errors
    ///
    /// A [`ThemeError`] when the document breaks a rule, a logo is missing,
    /// or either does not match its digest.
    pub fn from_json(
        bytes: &[u8],
        revision: &ThemeRevision,
        mut logo: impl FnMut(LogoSlot) -> Option<Vec<u8>>,
    ) -> Result<Self, ThemeError> {
        let document = root(bytes, &["name"])?;
        let look = Look::read(&document, None)?;
        look.check_contrast()?;
        let name = text(required(&document, "name", "name")?, "name")?;
        check_label(name, "name")?;
        let logos = LogoRefs::read(&document)?
            .map(|refs| {
                let mut load = |slot: LogoSlot, digest: &str| {
                    let at = format!("logos.{}", slot.key());
                    let bytes = logo(slot)
                        .filter(|bytes| sha256(bytes) == digest)
                        .ok_or_else(|| ThemeError::at(&*at, ThemeProblem::Missing))?;
                    Logo::new(bytes).map_err(|problem| ThemeError::at(at, problem))
                };
                Ok(Logos {
                    light: load(LogoSlot::Light, &refs.light)?,
                    dark: load(LogoSlot::Dark, &refs.dark)?,
                    alt: refs.alt,
                })
            })
            .transpose()?;
        let theme = Self {
            name: name.to_string(),
            look,
            logos,
        };
        if theme.revision() == *revision {
            Ok(theme)
        } else {
            Err(ThemeError::at(
                "",
                ThemeProblem::Value("the document its revision was made from"),
            ))
        }
    }
}

/// Lower-case hex SHA-256.
fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Parses the outer object and checks its keys and version.
///
/// `extra` are keys allowed besides the format's own.
fn root(bytes: &[u8], extra: &[&str]) -> Result<Map<String, Value>, ThemeError> {
    if bytes.len() > MAX_THEME_BYTES {
        return Err(ThemeError::at("", ThemeProblem::TooLarge));
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| ThemeError::at("", ThemeProblem::Syntax))?;
    let Value::Object(document) = value else {
        return Err(ThemeError::at("", ThemeProblem::Type("an object")));
    };
    // The version first: a newer format may well have keys this one lacks.
    let version = whole(required(&document, "schemaVersion", "schemaVersion")?);
    if version.map(u64::from) != Some(SCHEMA_VERSION) {
        return Err(ThemeError::at("schemaVersion", ThemeProblem::SchemaVersion));
    }
    known_keys(
        &document,
        "",
        [
            "schemaVersion",
            "light",
            "dark",
            "player",
            "typography",
            "corners",
            "spacing",
            "logos",
            "email",
        ]
        .into_iter()
        .chain(extra.iter().copied()),
    )?;
    Ok(document)
}

/// Joins a section and a key into a path.
fn join(section: &str, key: &str) -> String {
    if section.is_empty() {
        key.to_string()
    } else {
        format!("{section}.{key}")
    }
}

/// Refuses keys outside `known`.
fn known_keys<'a>(
    object: &Map<String, Value>,
    section: &str,
    known: impl Iterator<Item = &'a str> + Clone,
) -> Result<(), ThemeError> {
    match object.keys().find(|key| !known.clone().any(|k| k == *key)) {
        Some(key) => Err(ThemeError::at(join(section, key), ThemeProblem::UnknownKey)),
        None => Ok(()),
    }
}

/// A small whole number, also when it is written like `1.0`: JSON has one
/// kind of number, and JavaScript can't tell the two spellings apart.
fn whole(value: &Value) -> Option<u8> {
    let number = value.as_f64()?;
    (0..=u8::MAX).find(|whole| f64::from(*whole) == number)
}

/// A key that must be present.
fn required<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a Value, ThemeError> {
    object
        .get(key)
        .ok_or_else(|| ThemeError::at(path, ThemeProblem::Missing))
}

/// An optional section, empty when absent.
fn section(document: &Map<String, Value>, key: &str) -> Result<Map<String, Value>, ThemeError> {
    match document.get(key) {
        None => Ok(Map::new()),
        Some(Value::Object(object)) => Ok(object.clone()),
        Some(_) => Err(ThemeError::at(key, ThemeProblem::Type("an object"))),
    }
}

/// A string value.
fn text<'a>(value: &'a Value, path: &str) -> Result<&'a str, ThemeError> {
    value
        .as_str()
        .ok_or_else(|| ThemeError::at(path, ThemeProblem::Type("text")))
}

/// Checks a name or description people read: one line, not blank, and
/// without marks that would show it other than as written. An email takes
/// every label this accepts: the longest is 256 bytes.
fn check_label(label: &str, path: &str) -> Result<(), ThemeError> {
    let fits = !label.trim().is_empty()
        && label.chars().count() <= MAX_THEME_NAME_CHARS
        && !label.chars().any(|c| c.is_control() || is_layout_char(c));
    if fits {
        Ok(())
    } else {
        Err(ThemeError::at(
            path,
            ThemeProblem::Value(
                "one line of 1 to 64 characters, without marks that change the direction of text",
            ),
        ))
    }
}

/// Whether `c` breaks a line or changes the direction of text without being
/// a control character. The same characters as the plugin ABI's
/// `is_layout_char`, which this crate does not depend on.
fn is_layout_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Reads one colour, or its fallback when absent.
fn color(
    object: &Map<String, Value>,
    section: &str,
    key: &str,
    fallback: Option<Rgb>,
) -> Result<Rgb, ThemeError> {
    let path = join(section, key);
    match (object.get(key), fallback) {
        (Some(value), _) => {
            Rgb::parse(text(value, &path)?).ok_or_else(|| ThemeError::at(path, ThemeProblem::Color))
        }
        (None, Some(fallback)) => Ok(fallback),
        (None, None) => Err(ThemeError::at(path, ThemeProblem::Missing)),
    }
}

/// Reads one font stack, or its fallback when absent.
fn fonts(
    object: &Map<String, Value>,
    section: &str,
    key: &str,
    fallback: Option<&FontStack>,
) -> Result<FontStack, ThemeError> {
    let path = join(section, key);
    match (object.get(key), fallback) {
        (Some(Value::Array(names)), _) => {
            let names = names
                .iter()
                .map(|name| text(name, &path).map(str::to_string))
                .collect::<Result<_, _>>()?;
            FontStack::new(names).map_err(|problem| ThemeError::at(path, problem))
        }
        (Some(_), _) => Err(ThemeError::at(
            path,
            ThemeProblem::Type("a list of font names"),
        )),
        (None, Some(fallback)) => Ok(fallback.clone()),
        (None, None) => Err(ThemeError::at(path, ThemeProblem::Missing)),
    }
}

/// Reads one of a few named choices, or its fallback when absent.
fn choice<T: Copy>(
    document: &Map<String, Value>,
    key: &str,
    choices: &[(&'static str, T)],
    expected: &'static str,
    fallback: Option<T>,
) -> Result<T, ThemeError> {
    match (document.get(key), fallback) {
        (Some(value), _) => {
            let name = text(value, key)?;
            choices
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, choice)| *choice)
                .ok_or_else(|| ThemeError::at(key, ThemeProblem::Value(expected)))
        }
        (None, Some(fallback)) => Ok(fallback),
        (None, None) => Err(ThemeError::at(key, ThemeProblem::Missing)),
    }
}

/// Reads one role per slot of a palette array.
fn colors<R: Copy, const N: usize>(
    roles: [R; N],
    mut read: impl FnMut(R) -> Result<Rgb, ThemeError>,
) -> Result<[Rgb; N], ThemeError> {
    let mut out = [Rgb::from_hex(0); N];
    for (slot, role) in out.iter_mut().zip(roles) {
        *slot = read(role)?;
    }
    Ok(out)
}

impl Palette {
    /// Reads the `light` or `dark` section.
    fn read(
        document: &Map<String, Value>,
        name: &str,
        base: Option<&Self>,
    ) -> Result<Self, ThemeError> {
        let object = section(document, name)?;
        let keys = ColorRole::ALL.iter().map(|role| role.key());
        known_keys(&object, name, keys.chain(["scrimOpacity"]))?;
        let colors = colors(ColorRole::ALL, |role| {
            color(&object, name, role.key(), base.map(|base| base.get(role)))
        })?;
        let path = join(name, "scrimOpacity");
        let scrim_opacity = match (object.get("scrimOpacity"), base) {
            (Some(value), _) => whole(value)
                .filter(|percent| SCRIM_OPACITY.contains(percent))
                .ok_or_else(|| {
                    ThemeError::at(path, ThemeProblem::Value("a whole number from 30 to 85"))
                })?,
            (None, Some(base)) => base.scrim_opacity,
            (None, None) => return Err(ThemeError::at(path, ThemeProblem::Missing)),
        };
        Ok(Self {
            colors,
            scrim_opacity,
        })
    }
}

impl Look {
    /// Reads everything but the logos, filling gaps from `base`. Without a
    /// base every value must be present.
    fn read(document: &Map<String, Value>, base: Option<&Self>) -> Result<Self, ThemeError> {
        let light = Palette::read(document, "light", base.map(|base| &base.light))?;
        let dark = Palette::read(document, "dark", base.map(|base| &base.dark))?;

        let player = section(document, "player")?;
        known_keys(&player, "player", PlayerRole::ALL.iter().map(|r| r.key()))?;
        let player = PlayerPalette(colors(PlayerRole::ALL, |role| {
            let fallback = base.map(|base| base.player.get(role));
            color(&player, "player", role.key(), fallback)
        })?);

        let typography = section(document, "typography")?;
        known_keys(&typography, "typography", ["heading", "body"].into_iter())?;
        let heading_font = fonts(
            &typography,
            "typography",
            "heading",
            base.map(|base| &base.heading_font),
        )?;
        let body_font = fonts(
            &typography,
            "typography",
            "body",
            base.map(|base| &base.body_font),
        )?;

        let corners = choice(
            document,
            "corners",
            &Corners::ALL.map(|c| (c.key(), c)),
            "square, subtle, rounded or round",
            base.map(|base| base.corners),
        )?;
        let spacing = choice(
            document,
            "spacing",
            &Spacing::ALL.map(|s| (s.key(), s)),
            "compact, comfortable or roomy",
            base.map(|base| base.spacing),
        )?;

        let email = section(document, "email")?;
        known_keys(
            &email,
            "email",
            EmailRole::ALL
                .iter()
                .map(|role| role.key())
                .chain(["heading", "body"]),
        )?;
        // A value the theme sets for the web app carries over to email; one
        // it leaves alone keeps the classic email value.
        let palette = EmailPalette(colors(EmailRole::ALL, |role| {
            let fallback = base.map(|base| {
                let source = role.from_light();
                let own = light.get(source);
                if own == base.light.get(source) {
                    base.email.palette.get(role)
                } else {
                    own
                }
            });
            color(&email, "email", role.key(), fallback)
        })?);
        let email_font = |key: &str, own: &FontStack, web: fn(&Self) -> &FontStack| {
            let fallback = base.map(|base| (web(base), base));
            let fallback = fallback.map(|(classic, base)| match (own == classic, key) {
                (false, _) => own,
                (true, "heading") => &base.email.heading_font,
                (true, _) => &base.email.body_font,
            });
            fonts(&email, "email", key, fallback)
        };
        let email = EmailTheme {
            palette,
            heading_font: email_font("heading", &heading_font, |look| &look.heading_font)?,
            body_font: email_font("body", &body_font, |look| &look.body_font)?,
        };
        Ok(Self {
            light,
            dark,
            player,
            heading_font,
            body_font,
            corners,
            spacing,
            email,
        })
    }

    /// Refuses colours people could not read, in every mode and in email.
    fn check_contrast(&self) -> Result<(), ThemeError> {
        self.light.check("light", true)?;
        self.dark.check("dark", false)?;
        self.player.check()?;
        self.email.palette.check()
    }
}

/// Least contrast of text with what is behind it (WCAG AA).
const TEXT: f64 = 4.5;
/// Least contrast of a fill or an icon with what is behind it (WCAG AA).
const GRAPHIC: f64 = 3.0;
/// Opacity the web app draws quieter text at.
const QUIET: f64 = 0.7;
/// Opacity the players draw a chapter's number at.
const PLAYER_NUMBER: f64 = 0.85;
/// Opacity the players draw a chapter already heard at.
const PLAYER_HEARD: f64 = 0.8;

/// Refuses a pair whose contrast is under `needed`.
fn enough(found: f64, needed: f64, path: String, with: String) -> Result<(), ThemeError> {
    if found >= needed {
        Ok(())
    } else {
        Err(ThemeError::at(
            path,
            ThemeProblem::Contrast {
                with,
                found,
                needed,
            },
        ))
    }
}

impl Palette {
    /// Checks one mode: text and fills on every surface they appear on,
    /// what a primary button shows, and that a light palette is light.
    fn check(&self, name: &str, light: bool) -> Result<(), ThemeError> {
        let pair = |role: ColorRole, on: ColorRole, needed: f64| {
            enough(
                self.get(role).contrast(self.get(on)),
                needed,
                join(name, role.key()),
                join(name, on.key()),
            )
        };
        let page_is_lighter =
            self.get(ColorRole::Page).luminance() > self.get(ColorRole::Text).luminance();
        if page_is_lighter != light {
            return Err(ThemeError::at(
                join(name, "page"),
                ThemeProblem::Value(if light {
                    "lighter than the text"
                } else {
                    "darker than the text"
                }),
            ));
        }
        for on in [
            ColorRole::Page,
            ColorRole::Bar,
            ColorRole::Card,
            ColorRole::CardInset,
            ColorRole::Control,
            ColorRole::Panel,
        ] {
            enough(
                self.get(ColorRole::Text)
                    .faded_contrast(QUIET, self.get(on)),
                TEXT,
                join(name, "text"),
                format!("{} at 70% opacity", join(name, on.key())),
            )?;
            pair(ColorRole::AccentText, on, TEXT)?;
            pair(ColorRole::AttentionText, on, TEXT)?;
            pair(ColorRole::Accent, on, GRAPHIC)?;
            pair(ColorRole::Attention, on, GRAPHIC)?;
        }
        pair(ColorRole::Text, ColorRole::PanelStrong, TEXT)?;
        pair(ColorRole::TextSoft, ColorRole::Page, TEXT)?;
        pair(ColorRole::AttentionOnText, ColorRole::Text, GRAPHIC)?;
        pair(ColorRole::AttentionOnText, ColorRole::TextSoft, GRAPHIC)
    }
}

impl PlayerPalette {
    /// Checks the players' text and marks on each of their surfaces.
    fn check(&self) -> Result<(), ThemeError> {
        for on in [PlayerRole::Page, PlayerRole::Bar, PlayerRole::Panel] {
            for (role, needed) in [
                (PlayerRole::Text, TEXT),
                (PlayerRole::TextSoft, TEXT),
                (PlayerRole::Accent, TEXT),
                (PlayerRole::Mark, GRAPHIC),
            ] {
                enough(
                    self.get(role).contrast(self.get(on)),
                    needed,
                    join("player", role.key()),
                    join("player", on.key()),
                )?;
            }
            // As the chapter list draws them. A heard chapter's check mark is
            // faded by both, and keeps 3:1 when these hold.
            for (role, share) in [
                (PlayerRole::Text, PLAYER_NUMBER),
                (PlayerRole::TextSoft, PLAYER_HEARD),
            ] {
                enough(
                    self.get(role).faded_contrast(share, self.get(on)),
                    TEXT,
                    join("player", role.key()),
                    format!(
                        "{} at {:.0}% opacity",
                        join("player", on.key()),
                        share * 100.0
                    ),
                )?;
            }
        }
        Ok(())
    }
}

impl EmailPalette {
    /// Checks an email's text on what is behind it.
    fn check(&self) -> Result<(), ThemeError> {
        for (role, on, needed) in [
            (EmailRole::Text, EmailRole::Page, TEXT),
            (EmailRole::Text, EmailRole::Card, TEXT),
            (EmailRole::Text, EmailRole::Panel, TEXT),
            (EmailRole::MutedText, EmailRole::Page, TEXT),
            (EmailRole::MutedText, EmailRole::Card, TEXT),
            (EmailRole::ButtonText, EmailRole::ButtonBackground, TEXT),
        ] {
            enough(
                self.get(role).contrast(self.get(on)),
                needed,
                join("email", role.key()),
                join("email", on.key()),
            )?;
        }
        Ok(())
    }
}

impl LogoRefs {
    /// Reads the `logos` section. A theme with one logo uses it in both
    /// modes.
    fn read(document: &Map<String, Value>) -> Result<Option<Self>, ThemeError> {
        if !document.contains_key("logos") {
            return Ok(None);
        }
        let logos = section(document, "logos")?;
        known_keys(&logos, "logos", ["light", "dark", "alt"].into_iter())?;
        let light = text(required(&logos, "light", "logos.light")?, "logos.light")?;
        let dark = logos
            .get("dark")
            .map_or(Ok(light), |dark| text(dark, "logos.dark"))?;
        let alt = text(required(&logos, "alt", "logos.alt")?, "logos.alt")?;
        check_label(alt, "logos.alt")?;
        Ok(Some(Self {
            light: light.to_string(),
            dark: dark.to_string(),
            alt: alt.to_string(),
        }))
    }

    /// Both references with their slots.
    fn each(&self) -> [(LogoSlot, &str); 2] {
        [
            (LogoSlot::Light, self.light.as_str()),
            (LogoSlot::Dark, self.dark.as_str()),
        ]
    }
}

/// Whether a logo path stays inside the package: plain segments of
/// letters, digits, `.`, `_` and `-` joined with `/`, none starting with a
/// dot, ending in `.png`.
fn is_logo_path(path: &str) -> bool {
    path.len() <= MAX_LOGO_PATH_BYTES
        && path.ends_with(".png")
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// The JSON Schema of `theme.json`, for editors. It can't express the
/// contrast rules; `bookclerk-plugin check` applies them.
#[must_use]
pub fn json_schema() -> Value {
    let color = json!({ "$ref": "#/$defs/color" });
    let fonts = json!({ "$ref": "#/$defs/fonts" });
    let object = |keys: &mut dyn Iterator<Item = (&'static str, Value)>| {
        let properties: Map<String, Value> = keys.map(|(k, v)| (k.to_string(), v)).collect();
        json!({ "type": "object", "additionalProperties": false, "properties": properties })
    };
    let opacity = json!({
        "type": "integer",
        "minimum": SCRIM_OPACITY.start(),
        "maximum": SCRIM_OPACITY.end(),
    });
    let mode = object(
        &mut ColorRole::ALL
            .iter()
            .map(|role| (role.key(), color.clone()))
            .chain([("scrimOpacity", opacity)]),
    );
    let label = json!({ "type": "string", "minLength": 1, "maxLength": MAX_THEME_NAME_CHARS });
    let logo = json!({ "type": "string", "pattern": "\\.png$", "maxLength": MAX_LOGO_PATH_BYTES });
    let mut logos =
        object(&mut [("light", logo.clone()), ("dark", logo), ("alt", label)].into_iter());
    logos["required"] = json!(["light", "alt"]);
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Bookclerk theme",
        "description": "theme.json of a Bookclerk theme plugin. Values left out come from the classic theme.",
        "type": "object",
        "additionalProperties": false,
        "required": ["schemaVersion"],
        "properties": {
            "$schema": { "type": "string" },
            "schemaVersion": { "const": SCHEMA_VERSION },
            "light": { "$ref": "#/$defs/mode" },
            "dark": { "$ref": "#/$defs/mode" },
            "player": object(&mut PlayerRole::ALL.iter().map(|role| (role.key(), color.clone()))),
            "typography": object(&mut [("heading", fonts.clone()), ("body", fonts.clone())].into_iter()),
            "corners": { "enum": Corners::ALL.map(Corners::key) },
            "spacing": { "enum": Spacing::ALL.map(Spacing::key) },
            "logos": logos,
            "email": object(
                &mut EmailRole::ALL
                    .iter()
                    .map(|role| (role.key(), color.clone()))
                    .chain([("heading", fonts.clone()), ("body", fonts.clone())]),
            ),
        },
        "$defs": {
            "color": { "type": "string", "pattern": "^#[0-9a-fA-F]{6}$" },
            "fonts": {
                "type": "array",
                "minItems": 1,
                "maxItems": crate::fonts::MAX_FAMILIES,
                "items": { "type": "string", "maxLength": crate::fonts::MAX_FAMILY_LEN },
            },
            "mode": mode,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::png::tests::png;

    fn parse(value: &Value) -> Result<ThemeSource, ThemeError> {
        ThemeSource::parse(value.to_string().as_bytes())
    }

    #[test]
    fn the_classic_theme_passes_its_own_rules_and_fills_an_empty_one() {
        let classic = Theme::classic();
        classic.look.check_contrast().unwrap();
        let empty = parse(&json!({ "schemaVersion": 1 }))
            .unwrap()
            .freeze(classic.name(), |_| None)
            .unwrap();
        assert_eq!(empty, classic);
        assert_eq!(
            ThemeSource::parse(CLASSIC_JSON.as_bytes()).unwrap().look,
            classic.look
        );
    }

    /// Text the players fade has to read as it is drawn, not only opaque.
    #[test]
    fn faded_player_text_needs_contrast_too() {
        let with = |role: &str, color: &str| {
            let mut player = json!({ "page": "#000000", "bar": "#000000", "panel": "#000000" });
            player[role] = color.into();
            parse(&json!({ "schemaVersion": 1, "player": player }))
        };
        // Each first colour has 4.5:1 or more only while it is opaque.
        for (role, faint, clear, share) in [
            ("text", "#757575", "#8a8a8a", "85%"),
            ("textSoft", "#757575", "#959595", "80%"),
        ] {
            let refused = with(role, faint).unwrap_err().to_string();
            assert!(
                refused.contains(&format!("player.{role}")) && refused.contains(share),
                "{refused}"
            );
            with(role, clear).unwrap();
        }
    }

    #[test]
    fn email_follows_the_web_values_a_theme_changes() {
        let theme = parse(&json!({
            "schemaVersion": 1,
            "light": { "textSoft": "#333333" },
            "typography": { "heading": ["Georgia", "serif"] },
        }))
        .unwrap()
        .freeze("t", |_| None)
        .unwrap();
        let classic = Theme::classic();
        let email = theme.email();
        assert_eq!(
            email.palette.get(EmailRole::MutedText).to_string(),
            "#333333"
        );
        assert_eq!(
            email.palette.get(EmailRole::Card),
            classic.email().palette.get(EmailRole::Card)
        );
        assert_eq!(email.heading_font.css(), "Georgia, serif");
        assert_eq!(email.body_font, classic.email().body_font);
    }

    #[test]
    fn a_frozen_theme_reads_back_only_unchanged() {
        let source = parse(&json!({
            "schemaVersion": 1,
            "logos": { "light": "art/logo.png", "alt": "Riverside" },
        }))
        .unwrap();
        assert_eq!(source.logo_paths(), ["art/logo.png"]);
        let file = png(60, 30, &[]);
        let theme = source
            .clone()
            .freeze("Riverside", |_| Some(file.clone()))
            .unwrap();
        let (document, revision) = (theme.to_json(), theme.revision());
        let read = |document: &str, logo: Option<Vec<u8>>| {
            Theme::from_json(document.as_bytes(), &revision, |_| logo.clone())
        };
        assert_eq!(read(&document, Some(file.clone())), Ok(theme));
        assert!(read(&document, None).is_err());
        assert!(read(&document, Some(png(61, 30, &[]))).is_err());
        let changed = document.replace("Riverside", "Lakeside");
        assert!(read(&changed, Some(file)).is_err());
        assert_eq!(
            source.freeze("x", |_| None).unwrap_err().to_string(),
            "logos.light: missing"
        );
        assert_eq!(ThemeRevision::parse(revision.as_str()), Some(revision));
        assert_eq!(ThemeRevision::parse(&"A".repeat(64)), None);
    }

    #[test]
    fn a_theme_name_is_one_readable_line() {
        let source = parse(&json!({ "schemaVersion": 1 })).unwrap();
        for bad in ["", "  ", "a\nb", &"x".repeat(81)] {
            assert!(source.clone().freeze(bad, |_| None).is_err(), "{bad:?}");
        }
    }
}
