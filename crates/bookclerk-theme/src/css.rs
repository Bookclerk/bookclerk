//! Writes a theme as the web app's style sheet.

use std::fmt::Write as _;

use crate::document::Theme;
use crate::tokens::{ColorRole, Palette, PlayerRole};

/// Appends one mode's colour declarations.
fn palette(out: &mut String, palette: &Palette) {
    for role in ColorRole::ALL {
        let color = palette.get(role);
        // Writing to a `String` cannot fail.
        let _ = match role {
            ColorRole::Scrim => writeln!(
                out,
                "  {}: color-mix(in srgb, {color} {}%, transparent);",
                role.css_variable(),
                palette.scrim_opacity(),
            ),
            ColorRole::Page
            | ColorRole::Bar
            | ColorRole::Card
            | ColorRole::CardInset
            | ColorRole::Control
            | ColorRole::Panel
            | ColorRole::PanelStrong
            | ColorRole::Text
            | ColorRole::TextSoft
            | ColorRole::Accent
            | ColorRole::AccentText
            | ColorRole::Attention
            | ColorRole::AttentionText
            | ColorRole::AttentionOnText => {
                writeln!(out, "  {}: {color};", role.css_variable())
            }
        };
    }
}

/// Thousandths of a rem as a CSS length.
fn rem(thousandths: u32) -> String {
    if thousandths == 0 {
        return "0".into();
    }
    let text = format!("{}.{:03}", thousandths / 1000, thousandths % 1000);
    format!("{}rem", text.trim_end_matches('0').trim_end_matches('.'))
}

/// Appends what both modes share.
fn shared(out: &mut String, theme: &Theme) {
    for role in PlayerRole::ALL {
        let _ = writeln!(
            out,
            "  {}: {};",
            role.css_variable(),
            theme.player().get(role)
        );
    }
    let _ = writeln!(out, "  --font-display: {};", theme.heading_font().web_css());
    let _ = writeln!(out, "  --font-sans: {};", theme.body_font().web_css());
    for (name, value) in theme.corners().radii() {
        let _ = writeln!(out, "  {name}: {};", rem(value));
    }
    let _ = writeln!(out, "  --spacing: {};", rem(theme.spacing().unit()));
}

impl Theme {
    /// The style sheet that puts this theme over the one built into the web
    /// app: Tailwind's theme variables for the light mode, then the dark
    /// mode's.
    ///
    /// The doubled `:root` outranks the built-in rules wherever the browser
    /// places this sheet, so a page never shows a mix of both.
    #[must_use]
    pub fn web_css(&self) -> String {
        let mut out = String::from(":root:root {\n");
        palette(&mut out, self.light());
        shared(&mut out, self);
        out.push_str("}\n:root:root.dark {\n");
        palette(&mut out, self.dark());
        out.push_str("}\n");
        out
    }
}

/// The classic theme as the block built into the web app's own style sheet
/// (`ui/src/theme.generated.css`).
#[must_use]
pub fn classic_web_css() -> String {
    let classic = Theme::classic();
    let mut out = String::from(
        "/* Generated from crates/bookclerk-theme/src/classic.json. Do not edit;\n   run `UPDATE_THEME=1 cargo test -p bookclerk-theme`. */\n@theme {\n",
    );
    palette(&mut out, classic.light());
    shared(&mut out, &classic);
    out.push_str("}\n\nhtml.dark {\n");
    palette(&mut out, classic.dark());
    out.push_str("}\n");
    out
}
