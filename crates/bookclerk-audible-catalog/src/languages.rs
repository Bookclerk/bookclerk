//! The Audible marketplace a browser's `Accept-Language` points to, used to
//! preselect the store on the Audible sign-in page the library serves.
//!
//! The header comes from whoever opens the sign-in page, so the reader takes
//! any text and its answer is always one of [`MARKETPLACES`] or `None`; it
//! only preselects a choice the person can change.

/// Every Audible marketplace code the reader can answer, matching the
/// sign-in page's choices.
pub const MARKETPLACES: [&str; 11] = [
    "us", "ca", "uk", "au", "fr", "de", "jp", "it", "in", "es", "br",
];

/// The marketplace a region subtag names (upper case), if any.
///
/// # Arguments
///
/// * `region` - A two-letter region subtag in upper case (`GB`).
fn marketplace_for_region(region: &str) -> Option<&'static str> {
    match region {
        "US" => Some("us"),
        "CA" => Some("ca"),
        "GB" | "UK" | "IE" => Some("uk"),
        "AU" | "NZ" => Some("au"),
        "FR" | "BE" => Some("fr"),
        "DE" | "AT" | "CH" => Some("de"),
        "JP" => Some("jp"),
        "IT" => Some("it"),
        "IN" => Some("in"),
        "ES" => Some("es"),
        "BR" => Some("br"),
        _ => None,
    }
}

/// The marketplace a bare language (lower case) points to, if any.
///
/// # Arguments
///
/// * `language` - A primary language subtag in lower case (`ja`).
fn marketplace_for_language(language: &str) -> Option<&'static str> {
    match language {
        "en" => Some("us"),
        "de" => Some("de"),
        "fr" => Some("fr"),
        "ja" => Some("jp"),
        "it" => Some("it"),
        "es" => Some("es"),
        "pt" => Some("br"),
        "hi" => Some("in"),
        _ => None,
    }
}

/// The marketplace a browser's `Accept-Language` points to.
///
/// Takes the first language tag, in the header's order and ignoring
/// weights, that names a known marketplace: by its first two-letter region
/// subtag (`en-GB` is `uk`, `de-AT` is `de`), else by its language alone
/// (`ja` is `jp`). Tags split on `-` or `_`.
///
/// # Arguments
///
/// * `header` - The `Accept-Language` value, as the browser sent it.
///
/// # Returns
///
/// One of [`MARKETPLACES`], or `None` when no tag names one.
#[must_use]
pub fn marketplace_for_languages(header: &str) -> Option<&'static str> {
    header.split(',').find_map(|item| {
        let tag = item.split(';').next()?.trim();
        let mut parts = tag.split(['-', '_']);
        let language = parts.next()?.to_ascii_lowercase();
        let by_region = parts
            .find(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()))
            .and_then(|region| marketplace_for_region(&region.to_ascii_uppercase()));
        by_region.or_else(|| marketplace_for_language(&language))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_languages_pick_a_known_marketplace() {
        assert_eq!(marketplace_for_languages("en-GB,en;q=0.9"), Some("uk"));
        assert_eq!(marketplace_for_languages("de-AT"), Some("de"));
        assert_eq!(marketplace_for_languages("ja"), Some("jp"));
        assert_eq!(
            marketplace_for_languages("zh-Hant-TW, fr-CA;q=0.8"),
            Some("ca")
        );
        assert_eq!(marketplace_for_languages("en_US"), Some("us"));
        assert_eq!(marketplace_for_languages("xx, *"), None);
        assert_eq!(marketplace_for_languages(""), None);
    }
}
