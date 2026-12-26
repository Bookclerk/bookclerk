//! Opaque sRGB colours and the WCAG contrast between two of them.

use std::fmt;

/// An opaque sRGB colour, written `#rrggbb`.
///
/// Themes have no other colour syntax: a value that is not six hex digits
/// after a `#` never reaches a style sheet or an email.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red channel, 0 to 255.
    r: u8,
    /// Green channel, 0 to 255.
    g: u8,
    /// Blue channel, 0 to 255.
    b: u8,
}

impl Rgb {
    /// Builds a colour from its channels.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Builds a colour from `0xrrggbb`; higher bits are ignored.
    #[must_use]
    pub const fn from_hex(value: u32) -> Self {
        let [_, r, g, b] = value.to_be_bytes();
        Self { r, g, b }
    }

    /// Reads `#rrggbb`, in either letter case.
    ///
    /// # Returns
    ///
    /// The colour, or `None` for any other text (short forms, names, alpha
    /// and functions included).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(digits, 16).ok().map(Self::from_hex)
    }

    /// Relative luminance as WCAG 2 defines it, 0 (black) to 1 (white).
    #[must_use]
    pub fn luminance(self) -> f64 {
        weighted([self.r, self.g, self.b].map(f64::from))
    }

    /// WCAG contrast ratio with `other`, 1 to 21, in either order.
    #[must_use]
    pub fn contrast(self, other: Self) -> f64 {
        ratio(self.luminance(), other.luminance())
    }

    /// Contrast of this colour, drawn at `share` opacity (0 to 1) over
    /// `surface`, with that surface.
    #[must_use]
    pub fn faded_contrast(self, share: f64, surface: Self) -> f64 {
        let mix = |top: u8, under: u8| f64::from(top) * share + f64::from(under) * (1.0 - share);
        let blended = weighted([
            mix(self.r, surface.r),
            mix(self.g, surface.g),
            mix(self.b, surface.b),
        ]);
        ratio(blended, surface.luminance())
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// Luminance of three channels given as 0 to 255.
fn weighted(channels: [f64; 3]) -> f64 {
    let [r, g, b] = channels.map(|value| {
        let value = value / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Contrast ratio of two luminances, the lighter one on top.
fn ratio(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_six_digit_hex_is_a_colour() {
        assert_eq!(Rgb::parse("#0B3553"), Some(Rgb::new(11, 53, 83)));
        for bad in [
            "",
            "#",
            "#fff",
            "#ffffffff",
            "ffffff",
            "red",
            "#+12345",
            "#gg0000",
            "#fffff\u{e9}",
            "rgb(0,0,0)",
            "#ffffff ",
        ] {
            assert_eq!(Rgb::parse(bad), None, "{bad}");
        }
        assert_eq!(Rgb::new(11, 53, 83).to_string(), "#0b3553");
    }

    #[test]
    fn contrast_matches_the_published_extremes() {
        let (black, white) = (Rgb::from_hex(0), Rgb::from_hex(0xff_ffff));
        assert!((black.contrast(white) - 21.0).abs() < 1e-9);
        assert!((white.contrast(white) - 1.0).abs() < 1e-9);
        assert!((white.faded_contrast(1.0, black) - 21.0).abs() < 1e-9);
        assert!((white.faded_contrast(0.0, black) - 1.0).abs() < 1e-9);
    }
}
