//! Shared oracle for the `theme_package` fuzz target and the
//! `bookclerk-theme` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A theme package comes from a plugin author, and a frozen theme from the
//! library's database. The input's first byte picks the reader (modulo 4):
//! 0 a package's `theme.json`, 1 a logo, 2 a logo whose chunk checksums are
//! corrected first (so an input gets past them), 3 a frozen document. The
//! rest is the file. The invariants:
//!
//! - an accepted `theme.json` freezes, its frozen document reads back to the
//!   same theme under the same revision and no other, and names no logo path
//!   outside the package;
//! - the style sheet holds nothing but the variables this oracle lists, with
//!   values from a closed grammar: no selector, URL, import, escape or
//!   comment;
//! - text has the contrast WCAG AA asks for on every surface it sits on,
//!   measured by this file's own formula;
//! - an accepted logo is within the size limits by its raw header bytes, and
//!   is one PNG with nothing after it;
//! - an accepted frozen document is byte for byte what the theme writes.

use bookclerk_theme::{
    Logo, LogoSlot, Theme, ThemeRevision, ThemeSource, MAX_LOGO_BYTES, MAX_THEME_BYTES,
};
use sha2::{Digest as _, Sha256};

/// Largest input worth checking: one byte over the larger file limit, plus
/// the selector.
pub const MAX_INPUT_BYTES: usize = MAX_LOGO_BYTES + 2;

/// A small PNG every logo path of a fuzzed `theme.json` resolves to.
const LOGO: &[u8] = include_bytes!("../../examples/plugins-theme-reading-room/assets/logo.png");

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - Selector byte, then the file.
///
/// # Panics
///
/// When an invariant above does not hold.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let Some((&selector, file)) = data.split_first() else {
        return;
    };
    match selector % 4 {
        0 => document(file),
        1 => logo(file.to_vec()),
        2 => logo(with_checksums(file.to_vec())),
        _ => frozen(file),
    }
}

/// Checks a package's `theme.json`.
fn document(bytes: &[u8]) {
    let Ok(source) = ThemeSource::parse(bytes) else {
        return;
    };
    assert!(bytes.len() <= MAX_THEME_BYTES, "read past the size limit");
    for path in source.logo_paths() {
        assert!(
            path.split('/').all(|part| {
                !part.is_empty()
                    && !part.starts_with('.')
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            }),
            "a logo path that could leave the package: {path:?}"
        );
    }
    let theme = source
        .freeze("Fuzzed", |_| Some(LOGO.to_vec()))
        .expect("a checked theme with a good logo freezes");
    finished(&theme);
}

/// Checks a frozen document as a database row would hand it over.
fn frozen(bytes: &[u8]) {
    let revision =
        ThemeRevision::parse(&hex::encode(Sha256::digest(bytes))).expect("a SHA-256 is a revision");
    let Ok(theme) = Theme::from_json(bytes, &revision, |_| Some(LOGO.to_vec())) else {
        return;
    };
    assert_eq!(
        theme.to_json().as_bytes(),
        bytes,
        "a frozen document has one spelling"
    );
    finished(&theme);
}

/// Checks what every accepted theme promises.
fn finished(theme: &Theme) {
    let revision = theme.revision();
    // An email takes labels of up to 256 bytes on one line, left to right.
    let alt = theme.logos().map_or("a", |logos| logos.alt());
    for label in [theme.name(), alt] {
        assert!(label.len() <= 256, "a label an email refuses: {label:?}");
        assert!(
            !label
                .chars()
                .any(|c| c.is_control()
                    || ['\u{2028}', '\u{2029}', '\u{202E}', '\u{2066}'].contains(&c)),
            "a label shown other than as written: {label:?}"
        );
    }
    let stored = theme.to_json();
    let logo = |slot: LogoSlot| theme.logos().map(|logos| logos.get(slot).bytes().to_vec());
    assert_eq!(
        Theme::from_json(stored.as_bytes(), &revision, logo).as_ref(),
        Ok(theme),
        "a frozen theme reads back"
    );
    let other = Theme::classic().revision();
    if other != revision {
        assert!(
            Theme::from_json(stored.as_bytes(), &other, logo).is_err(),
            "a theme read back under another revision"
        );
    }

    let sheet = theme.web_css();
    style_sheet(&sheet);
    let (light, dark) = sheet
        .split_once(":root:root.dark {")
        .expect("both modes are written");
    for mode in [light, dark] {
        readable(mode);
    }
}

/// Holds a style sheet to the variables and values a theme may set.
fn style_sheet(sheet: &str) {
    let mut open = false;
    for line in sheet.lines() {
        match line {
            ":root:root {" | ":root:root.dark {" => {
                assert!(!open, "a nested rule");
                open = true;
            }
            "}" => {
                assert!(open, "a stray brace");
                open = false;
            }
            declaration => {
                assert!(open, "a declaration outside a rule");
                let (name, value) = declaration
                    .strip_prefix("  --")
                    .and_then(|rest| rest.strip_suffix(';'))
                    .and_then(|rest| rest.split_once(": "))
                    .expect("a custom property");
                assert!(is_value(name, value), "--{name} took {value:?}");
            }
        }
    }
    assert!(!open, "an unclosed rule");
}

/// Whether `value` is one the named variable may take.
fn is_value(name: &str, value: &str) -> bool {
    if name == "color-scrim" {
        return value
            .strip_prefix("color-mix(in srgb, ")
            .and_then(|rest| rest.strip_suffix("%, transparent)"))
            .and_then(|rest| rest.split_once(' '))
            .is_some_and(|(color, share)| {
                rgb(color).is_some() && share.parse::<u8>().is_ok_and(|n| n <= 100)
            });
    }
    if name.starts_with("color-") {
        return rgb(value).is_some();
    }
    if name.starts_with("font-") {
        return value.split(", ").all(|family| {
            let bare = family
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
                .unwrap_or(family);
            !bare.is_empty()
                && bare
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'-')
        });
    }
    (name == "spacing" || name.starts_with("radius-"))
        && (value == "0"
            || value
                .strip_suffix("rem")
                .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'.')))
}

/// Three channels of a lower-case `#rrggbb`.
fn rgb(text: &str) -> Option<[f64; 3]> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || digits.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let bytes = hex::decode(digits).ok()?;
    Some([bytes[0], bytes[1], bytes[2]].map(|channel| f64::from(channel) / 255.0))
}

/// Holds one mode's text to WCAG AA on the surfaces it sits on.
fn readable(mode: &str) {
    let color = |name: &str| {
        mode.lines()
            .find_map(|line| line.strip_prefix(&format!("  --color-{name}: ")))
            .and_then(|value| rgb(value.trim_end_matches(';')))
            .expect("every role is written")
    };
    let luminance = |color: [f64; 3]| {
        let [r, g, b] = color.map(|c| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    for text in ["ink", "teal-text", "brick-text"] {
        for surface in [
            "paper",
            "bar",
            "card",
            "card-mid",
            "card-strong",
            "parchment",
        ] {
            let (a, b) = (luminance(color(text)), luminance(color(surface)));
            let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            // A hair under, for the two formulas' rounding.
            assert!(contrast >= 4.499, "{text} on {surface}: {contrast}");
        }
    }
}

/// Checks a logo.
fn logo(bytes: Vec<u8>) {
    let Ok(logo) = Logo::new(bytes.clone()) else {
        return;
    };
    assert!(bytes.len() <= MAX_LOGO_BYTES, "a logo past the size limit");
    assert_eq!(logo.bytes(), bytes, "a logo is kept as it was");
    let field = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
    let (width, height) = (field(16), field(20));
    assert_eq!((logo.width(), logo.height()), (width, height));
    assert!((1..=1024).contains(&width) && (30..=1024).contains(&height));
    assert!(width <= height * 6, "a logo too wide for a header");
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(
        bytes.ends_with(b"\0\0\0\0IEND\xae\x42\x60\x82"),
        "bytes after the image"
    );
}

/// Rewrites the checksum of every whole chunk of a PNG.
fn with_checksums(mut bytes: Vec<u8>) -> Vec<u8> {
    let mut at = 8;
    while let Some(length) = bytes.get(at..at + 4) {
        let length = u32::from_be_bytes(length.try_into().expect("four bytes"));
        let Some(end) = usize::try_from(length)
            .ok()
            .and_then(|length| at.checked_add(8)?.checked_add(length))
            .filter(|end| end.checked_add(4).is_some_and(|sum| sum <= bytes.len()))
        else {
            break;
        };
        let sum = bytes[at + 4..end].iter().fold(u32::MAX, |crc, byte| {
            (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
                if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                }
            })
        });
        bytes[end..end + 4].copy_from_slice(&(!sum).to_be_bytes());
        at = end + 4;
    }
    bytes
}
