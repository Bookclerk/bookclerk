//! Amazon marketplaces and the ids they give books.
//!
//! An ASIN names a book in one marketplace, so the host and the storefronts
//! that know ASINs have to spell the marketplace alike.

/// The end of a marketplace's web addresses (`.com`, `.co.uk`).
///
/// # Arguments
///
/// * `region` - Marketplace code (`us`, `uk`, …); case and surrounding
///   whitespace are ignored.
///
/// # Returns
///
/// The ending with its leading dot; `.com` for an unknown code.
#[must_use]
pub fn region_tld(region: &str) -> &'static str {
    match region.trim().to_ascii_lowercase().as_str() {
        "ca" => ".ca",
        "uk" | "gb" => ".co.uk",
        "au" => ".com.au",
        "fr" => ".fr",
        "de" => ".de",
        "jp" => ".co.jp",
        "it" => ".it",
        "in" => ".in",
        "es" => ".es",
        "br" => ".com.br",
        _ => ".com",
    }
}

/// The code a marketplace is stored and asked for by.
///
/// # Arguments
///
/// * `region` - Marketplace code as a listing or a request gives it; case
///   and surrounding whitespace are ignored, and `gb` means `uk`.
///
/// # Returns
///
/// A lower-case code; `us` for an empty or unknown one.
#[must_use]
pub fn normalize_region(region: &str) -> String {
    let region = region.trim().to_ascii_lowercase();
    match region.as_str() {
        "gb" => "uk".into(),
        "us" | "ca" | "uk" | "au" | "fr" | "de" | "jp" | "it" | "in" | "es" | "br" => region,
        _ => "us".into(),
    }
}

/// True when `s` (trimmed) has the shape of an ASIN: ten ASCII letters or
/// digits.
///
/// Any ten-letter word also passes; callers that must tell a title from an
/// ASIN need a stricter check (see `bookclerk_enrich::is_asin_title`).
///
/// # Arguments
///
/// * `s` - Candidate ASIN, possibly with surrounding whitespace.
#[must_use]
pub fn is_valid_asin(s: &str) -> bool {
    let s = s.trim();
    s.len() == 10 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::{is_valid_asin, normalize_region, region_tld};

    #[test]
    fn asin_shape_is_ten_ascii_alphanumerics() {
        assert!(is_valid_asin("B0BOOK0001"));
        assert!(is_valid_asin(" 1427209952 "));
        assert!(!is_valid_asin("B0BOOK000"));
        assert!(!is_valid_asin("B0BOOK-001"));
        assert!(!is_valid_asin("B0BOOK000É"));
    }

    #[test]
    fn marketplace_codes_are_folded() {
        for (given, code, tld) in [
            ("", "us", ".com"),
            (" GB ", "uk", ".co.uk"),
            ("Uk", "uk", ".co.uk"),
            ("de", "de", ".de"),
            ("mars", "us", ".com"),
        ] {
            assert_eq!(normalize_region(given), code, "{given}");
            assert_eq!(region_tld(given), tld, "{given}");
        }
    }
}
