//! The semantic values a theme sets, and the Tailwind variable behind each.

use crate::color::Rgb;

/// A colour role of the light or the dark palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorRole {
    /// The page behind everything, and text on a filled button.
    Page,
    /// The top bar and the menu.
    Bar,
    /// A card on the page.
    Card,
    /// A tinted panel inside a card, or a hovered row.
    CardInset,
    /// A control on a card, such as a field.
    Control,
    /// A tinted section of the page.
    Panel,
    /// A stronger tint: a cover's placeholder, a selected section.
    PanelStrong,
    /// Text, icons and the fill of a primary button; at part opacity also
    /// quieter text and hairlines.
    Text,
    /// Softer text, and a primary button under the pointer.
    TextSoft,
    /// Fills, focus rings and progress that say "on" or "going well".
    Accent,
    /// The accent as text.
    AccentText,
    /// Fills that ask for attention: errors, warnings, alarms.
    Attention,
    /// The attention colour as text.
    AttentionText,
    /// The attention colour on a primary button's fill.
    AttentionOnText,
    /// What dims the page behind a dialog, at the palette's scrim opacity.
    Scrim,
}

impl ColorRole {
    /// Every role, in the order [`Palette`] stores them.
    pub const ALL: [Self; 15] = [
        Self::Page,
        Self::Bar,
        Self::Card,
        Self::CardInset,
        Self::Control,
        Self::Panel,
        Self::PanelStrong,
        Self::Text,
        Self::TextSoft,
        Self::Accent,
        Self::AccentText,
        Self::Attention,
        Self::AttentionText,
        Self::AttentionOnText,
        Self::Scrim,
    ];

    /// The role's key in `theme.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Bar => "bar",
            Self::Card => "card",
            Self::CardInset => "cardInset",
            Self::Control => "control",
            Self::Panel => "panel",
            Self::PanelStrong => "panelStrong",
            Self::Text => "text",
            Self::TextSoft => "textSoft",
            Self::Accent => "accent",
            Self::AccentText => "accentText",
            Self::Attention => "attention",
            Self::AttentionText => "attentionText",
            Self::AttentionOnText => "attentionOnText",
            Self::Scrim => "scrim",
        }
    }

    /// The Tailwind theme variable the web app reads the role from.
    #[must_use]
    pub const fn css_variable(self) -> &'static str {
        match self {
            Self::Page => "--color-paper",
            Self::Bar => "--color-bar",
            Self::Card => "--color-card",
            Self::CardInset => "--color-card-mid",
            Self::Control => "--color-card-strong",
            Self::Panel => "--color-parchment",
            Self::PanelStrong => "--color-fold",
            Self::Text => "--color-ink",
            Self::TextSoft => "--color-ink-soft",
            Self::Accent => "--color-teal",
            Self::AccentText => "--color-teal-text",
            Self::Attention => "--color-brick",
            Self::AttentionText => "--color-brick-text",
            Self::AttentionOnText => "--color-brick-on-ink",
            Self::Scrim => "--color-scrim",
        }
    }
}

/// The colours of one mode (light or dark).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    /// One colour per [`ColorRole`], in [`ColorRole::ALL`] order.
    pub(crate) colors: [Rgb; ColorRole::ALL.len()],
    /// How much of the page the scrim hides, in percent (see
    /// [`SCRIM_OPACITY`]).
    pub(crate) scrim_opacity: u8,
}

/// Allowed scrim opacity, in percent: enough to set a dialog apart, never
/// hiding the page entirely.
pub const SCRIM_OPACITY: std::ops::RangeInclusive<u8> = 30..=85;

impl Palette {
    /// The colour of one role.
    #[must_use]
    pub fn get(&self, role: ColorRole) -> Rgb {
        // `ALL` lists the variants in declaration order (tested), so the
        // discriminant is the index.
        self.colors[role as usize]
    }

    /// The scrim's opacity in percent.
    #[must_use]
    pub fn scrim_opacity(&self) -> u8 {
        self.scrim_opacity
    }
}

/// A colour role of the players, which stay dark in both modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlayerRole {
    /// Behind the full-page player.
    Page,
    /// The small player at the bottom of the page.
    Bar,
    /// What opens over a player: chapters, speed, the queue.
    Panel,
    /// Text and controls.
    Text,
    /// Quieter text.
    TextSoft,
    /// What has been heard, and the active control.
    Accent,
    /// Bookmarks on the timeline.
    Mark,
}

impl PlayerRole {
    /// Every role, in the order [`PlayerPalette`] stores them.
    pub const ALL: [Self; 7] = [
        Self::Page,
        Self::Bar,
        Self::Panel,
        Self::Text,
        Self::TextSoft,
        Self::Accent,
        Self::Mark,
    ];

    /// The role's key in `theme.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Bar => "bar",
            Self::Panel => "panel",
            Self::Text => "text",
            Self::TextSoft => "textSoft",
            Self::Accent => "accent",
            Self::Mark => "mark",
        }
    }

    /// The Tailwind theme variable the web app reads the role from.
    #[must_use]
    pub const fn css_variable(self) -> &'static str {
        match self {
            Self::Page => "--color-player",
            Self::Bar => "--color-player-bar",
            Self::Panel => "--color-player-panel",
            Self::Text => "--color-player-text",
            Self::TextSoft => "--color-player-dim",
            Self::Accent => "--color-player-accent",
            Self::Mark => "--color-player-mark",
        }
    }
}

/// The players' colours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerPalette(pub(crate) [Rgb; PlayerRole::ALL.len()]);

impl PlayerPalette {
    /// The colour of one role.
    #[must_use]
    pub fn get(&self, role: PlayerRole) -> Rgb {
        self.0[role as usize]
    }
}

/// A colour role of an email.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmailRole {
    /// Behind the message.
    Page,
    /// The card that holds the message.
    Card,
    /// The introduction panel under the card.
    Panel,
    /// Text and links.
    Text,
    /// The sender's name and the footer.
    MutedText,
    /// The rule across the card's top.
    Accent,
    /// Hairlines between table rows.
    Line,
    /// The button's fill.
    ButtonBackground,
    /// The button's label.
    ButtonText,
}

impl EmailRole {
    /// Every role, in the order [`EmailPalette`] stores them.
    pub const ALL: [Self; 9] = [
        Self::Page,
        Self::Card,
        Self::Panel,
        Self::Text,
        Self::MutedText,
        Self::Accent,
        Self::Line,
        Self::ButtonBackground,
        Self::ButtonText,
    ];

    /// The role's key in `theme.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Card => "card",
            Self::Panel => "panel",
            Self::Text => "text",
            Self::MutedText => "mutedText",
            Self::Accent => "accent",
            Self::Line => "line",
            Self::ButtonBackground => "buttonBackground",
            Self::ButtonText => "buttonText",
        }
    }

    /// The light palette's role an omitted email colour is taken from.
    #[must_use]
    pub const fn from_light(self) -> ColorRole {
        match self {
            Self::Page | Self::ButtonText => ColorRole::Page,
            Self::Card => ColorRole::Card,
            Self::Panel => ColorRole::Panel,
            Self::Text | Self::ButtonBackground => ColorRole::Text,
            Self::MutedText => ColorRole::TextSoft,
            Self::Accent => ColorRole::Attention,
            Self::Line => ColorRole::PanelStrong,
        }
    }
}

/// An email's colours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailPalette(pub(crate) [Rgb; EmailRole::ALL.len()]);

impl EmailPalette {
    /// The colour of one role.
    #[must_use]
    pub fn get(&self, role: EmailRole) -> Rgb {
        self.0[role as usize]
    }
}

/// How round corners are, in the web app and in email.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Corners {
    /// Sharp corners.
    Square,
    /// Half the classic radius.
    Subtle,
    /// The classic radius.
    Rounded,
    /// One and a half times the classic radius.
    Round,
}

impl Corners {
    /// Every choice.
    pub const ALL: [Self; 4] = [Self::Square, Self::Subtle, Self::Rounded, Self::Round];

    /// The choice's name in `theme.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Square => "square",
            Self::Subtle => "subtle",
            Self::Rounded => "rounded",
            Self::Round => "round",
        }
    }

    /// Tailwind's radius variables with their values in thousandths of a
    /// rem.
    #[must_use]
    pub fn radii(self) -> [(&'static str, u32); 7] {
        let halves = match self {
            Self::Square => 0,
            Self::Subtle => 1,
            Self::Rounded => 2,
            Self::Round => 3,
        };
        [
            ("--radius-xs", 125),
            ("--radius-sm", 250),
            ("--radius-md", 375),
            ("--radius-lg", 500),
            ("--radius-xl", 750),
            ("--radius-2xl", 1000),
            ("--radius-3xl", 1500),
        ]
        .map(|(name, base): (_, u32)| (name, base * halves / 2))
    }

    /// The corner radius of an email's cards and button, in pixels.
    #[must_use]
    pub const fn email_px(self) -> u8 {
        match self {
            Self::Square => 0,
            Self::Subtle => 3,
            Self::Rounded => 6,
            Self::Round => 10,
        }
    }
}

/// How much room the web app leaves around things.
///
/// The steps are small on purpose: every size in the app is a multiple of
/// one unit, so a bigger change would break layouts and touch targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Spacing {
    /// 6 percent tighter than classic.
    Compact,
    /// The classic spacing.
    Comfortable,
    /// 6 percent looser than classic.
    Roomy,
}

impl Spacing {
    /// Every choice.
    pub const ALL: [Self; 3] = [Self::Compact, Self::Comfortable, Self::Roomy];

    /// The choice's name in `theme.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Comfortable => "comfortable",
            Self::Roomy => "roomy",
        }
    }

    /// Tailwind's `--spacing` unit, in thousandths of a rem.
    #[must_use]
    pub const fn unit(self) -> u32 {
        match self {
            Self::Compact => 235,
            Self::Comfortable => 250,
            Self::Roomy => 265,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_listed_in_storage_order() {
        assert!(ColorRole::ALL
            .iter()
            .enumerate()
            .all(|(i, r)| *r as usize == i));
        assert!(PlayerRole::ALL
            .iter()
            .enumerate()
            .all(|(i, r)| *r as usize == i));
        assert!(EmailRole::ALL
            .iter()
            .enumerate()
            .all(|(i, r)| *r as usize == i));
    }
}
