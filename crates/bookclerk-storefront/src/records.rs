//! Builders and flat views for the structured bibliographic records that
//! `ScanBook` and `CatalogHit` carry on the plugin ABI.
//!
//! # Audience
//!
//! Storefront guests that turn store payloads into credits, identifiers and
//! series entries, and host code that still reads the flat `books` row view
//! until the library schema stores works, expressions and editions
//! (`docs/adr/library-data-model.md`).

use bookclerk_plugin_abi as abi;

pub use abi::{
    Credit, CreditLevel, CreditRole, ExpressionKind, Identifier, IdentifierScheme, MediaKind,
    SeriesEntry, WorkKind,
};

/// Separator the flat `books` row view uses between contributor names.
pub const NAME_SEPARATOR: &str = bookclerk_resolve::names::NAME_SEPARATOR;

/// One credit, or `None` when `name` is blank after trimming.
///
/// # Arguments
///
/// * `name` - contributor display name, one person or body.
/// * `role` - what the contributor did; the level is the role's usual one.
#[must_use]
pub fn credit(name: &str, role: CreditRole) -> Option<Credit> {
    let name = name.trim();
    (!name.is_empty()).then(|| Credit {
        name: name.to_string(),
        role,
        level: CreditLevel::RoleDefault,
        store_contributor_id: None,
    })
}

/// Credits for a list of names that a store already returns one per entry,
/// in billing order, skipping blank names.
#[must_use]
pub fn credits_from_names<I, S>(names: I, role: CreditRole) -> Vec<Credit>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    names
        .into_iter()
        .filter_map(|name| credit(name.as_ref(), role))
        .collect()
}

/// Credits for a store's display string that lists several names in one
/// field (`"Jane Doe, John Roe & Ann Poe"`).
///
/// Splits on `,`, `;`, `&` and the word `and`, and keeps a name suffix such
/// as `Jr.` with the name before it. Prefer [`credits_from_names`] when the
/// store returns a list.
#[must_use]
pub fn credits_from_display(display: Option<&str>, role: CreditRole) -> Vec<Credit> {
    display
        .map(split_display_names)
        .map(|names| credits_from_names(names, role))
        .unwrap_or_default()
}

/// Splits a display string of contributor names into one name per entry.
///
/// # Returns
///
/// The trimmed, non-empty names in the order they appear. HTML entities
/// are decoded first, so `O&#39;Brien` stays one name; splitting is
/// [`bookclerk_resolve::names::split_display_names`].
#[must_use]
pub fn split_display_names(display: &str) -> Vec<String> {
    let mut decoded = display.to_string();
    crate::text::decode_html_entities_in_place(&mut decoded);
    bookclerk_resolve::names::split_display_names(&decoded)
}

/// One identifier, or `None` when `value` is blank after trimming.
///
/// # Arguments
///
/// * `scheme` - scheme the value belongs to.
/// * `value` - the identifier as the store printed it.
/// * `marketplace` - marketplace an ASIN is scoped to; ignored when blank.
#[must_use]
pub fn identifier(
    scheme: IdentifierScheme,
    value: &str,
    marketplace: Option<&str>,
) -> Option<Identifier> {
    let value = value.trim();
    (!value.is_empty()).then(|| Identifier {
        scheme,
        value: value.to_string(),
        marketplace: marketplace
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
    })
}

/// A single-entry series list, or empty when `name` is missing or blank.
#[must_use]
pub fn series_entries(name: Option<&str>, position: Option<&str>) -> Vec<SeriesEntry> {
    name.map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|name| {
            vec![SeriesEntry {
                name: name.to_string(),
                position: position
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_string),
                store_series_id: None,
            }]
        })
        .unwrap_or_default()
}

/// Names credited with `role`, joined for the flat `books` row view.
///
/// A role note a store wrote after a name counts as the role it names, so a
/// `Louise Maude - translator` among the authors is not one of them (see
/// [`bookclerk_resolve::names::read_role_notes`]).
///
/// # Returns
///
/// `None` when no credit has the role.
#[must_use]
pub fn joined_names(credits: &[Credit], role: CreditRole) -> Option<String> {
    let given: Vec<(&str, bookclerk_resolve::CreditRole)> = credits
        .iter()
        .map(|c| (c.name.as_str(), crate::listing::credit_role(c.role)))
        .collect();
    let role = crate::listing::credit_role(role);
    let names: Vec<&str> = bookclerk_resolve::names::read_role_notes(&given)
        .into_iter()
        .flatten()
        .filter(|(_, noted)| *noted == role)
        .map(|(name, _)| name)
        .collect();
    (!names.is_empty()).then(|| names.join(NAME_SEPARATOR))
}

/// First non-blank identifier value in `scheme`, normalised, for the flat
/// `books` row view.
///
/// Values are normalised with [`normalize_identifier`], so a guest that
/// sends a padded, hyphenated ISBN-10 still fills the column with the
/// ISBN-13 the library keys on.
#[must_use]
pub fn identifier_value(identifiers: &[Identifier], scheme: IdentifierScheme) -> Option<String> {
    identifiers
        .iter()
        .filter(|id| id.scheme == scheme)
        .find_map(|id| normalize_identifier(scheme, &id.value))
}

/// The first ASIN scoped to `marketplace`, else the first unscoped ASIN,
/// else the first ASIN of any marketplace, normalised.
///
/// Marketplaces compare without regard to case or surrounding space.
#[must_use]
pub fn asin_for_marketplace(identifiers: &[Identifier], marketplace: &str) -> Option<String> {
    /// How well an ASIN's scope fits the wanted marketplace; lower is better.
    fn rank(id: &Identifier, marketplace: &str) -> u8 {
        match id.marketplace.as_deref().map(str::trim) {
            Some(scope) if scope.eq_ignore_ascii_case(marketplace) => 0,
            None | Some("") => 1,
            Some(_) => 2,
        }
    }
    let marketplace = marketplace.trim();
    identifiers
        .iter()
        .filter(|id| id.scheme == IdentifierScheme::Asin)
        .filter_map(|id| {
            normalize_identifier(IdentifierScheme::Asin, &id.value)
                .map(|value| (rank(id, marketplace), value))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, value)| value)
}

/// The canonical form of an identifier value as a source printed it.
///
/// Every value is trimmed. ASINs are upper-cased. ISBNs lose spaces and
/// hyphens, and a valid ISBN-10 becomes its ISBN-13; an ISBN of any other
/// shape is kept as the stripped text, since rejecting it would lose data.
///
/// # Returns
///
/// `None` when the value is blank.
#[must_use]
pub fn normalize_identifier(scheme: IdentifierScheme, raw: &str) -> Option<String> {
    bookclerk_resolve::normalize_identifier(crate::listing::identifier_scheme(scheme), raw)
}

/// The flat `books.content_kind` value for a work kind.
///
/// A podcast that names its show (`parent_product_id`) is an `episode`; a
/// podcast without one is the show (`podcast`).
///
/// # Arguments
///
/// * `kind` - The record's work kind.
/// * `has_parent` - Whether the record names a parent show.
///
/// # Returns
///
/// `None` for [`WorkKind::Unspecified`], which the host refuses.
#[must_use]
pub fn content_kind(kind: WorkKind, has_parent: bool) -> Option<&'static str> {
    match kind {
        WorkKind::Unspecified => None,
        WorkKind::Book => Some("book"),
        WorkKind::Podcast if has_parent => Some("episode"),
        WorkKind::Podcast => Some("podcast"),
    }
}

/// The work kind for a store's own item-kind label (`episode`, `podcast`).
///
/// Labels a storefront uses for podcast episodes and shows (`episode`,
/// `podcast`, `parent`, `podcastparent`, `season`) read as
/// [`WorkKind::Podcast`]; anything else is a book. Whether a podcast is the
/// show or an episode is then carried by `parent_product_id`.
#[must_use]
pub fn work_kind_from_label(label: &str) -> WorkKind {
    if crate::content_kind::is_episode(label) || crate::content_kind::is_podcast_parent(label) {
        WorkKind::Podcast
    } else {
        WorkKind::Book
    }
}

/// The expression and media kinds an audio storefront's item has, given its
/// work kind: a podcast is original audio, a book a narration, and both
/// come as downloadable audio.
///
/// # Returns
///
/// [`ExpressionKind::Unspecified`] and [`MediaKind::Unspecified`] for an
/// unspecified work kind, so the host refuses the record.
#[must_use]
pub fn audio_kinds(work: WorkKind) -> (ExpressionKind, MediaKind) {
    match work {
        WorkKind::Unspecified => (ExpressionKind::Unspecified, MediaKind::Unspecified),
        WorkKind::Podcast => (ExpressionKind::OriginalAudio, MediaKind::Audio),
        WorkKind::Book => (ExpressionKind::Narration, MediaKind::Audio),
    }
}

/// Adds the credits of `fill` whose role `base` has none of, so a merge of
/// two hits for one edition never overwrites the credits already known.
pub fn fill_credits(base: &mut Vec<Credit>, fill: Vec<Credit>) {
    let known: Vec<CreditRole> = base.iter().map(|c| c.role).collect();
    base.extend(fill.into_iter().filter(|c| !known.contains(&c.role)));
}

/// Adds the identifiers of `fill` whose scheme `base` has none of.
pub fn fill_identifiers(base: &mut Vec<Identifier>, fill: Vec<Identifier>) {
    let known: Vec<IdentifierScheme> = base.iter().map(|id| id.scheme).collect();
    base.extend(fill.into_iter().filter(|id| !known.contains(&id.scheme)));
}

/// A store's audio sample link as [`crate::CatalogHit::sample_url`] takes
/// it: trimmed, an absolute `https` URL with a host and no whitespace or
/// control characters, else `None`. The host parses it again before any
/// plugin fetches it, so this only keeps obvious junk off the record.
///
/// # Arguments
///
/// * `raw` - The link as the store gave it.
#[must_use]
pub fn sample_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let rest = raw.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let clean = !raw.chars().any(|c| c.is_whitespace() || c.is_control());
    (clean && !host.is_empty()).then(|| raw.to_owned())
}

/// Decodes HTML entities in credit and series names in place.
pub(crate) fn decode_html_entities(credits: &mut [Credit], series: &mut [SeriesEntry]) {
    for credit in credits {
        crate::text::decode_html_entities_in_place(&mut credit.name);
    }
    for entry in series {
        crate::text::decode_html_entities_in_place(&mut entry.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text vectors shared with the TypeScript and Python SDKs' storefront
    /// helpers, so a store listed by a plugin in any language yields the same
    /// names, identifiers and languages. `UPDATE_STOREFRONT_TEXT_VECTORS=1`
    /// rewrites the expected values from this implementation.
    #[test]
    fn shared_text_vectors_match_this_implementation() {
        use serde_json::Value;
        const PATH: &str = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/plugin-sdk/scripts/fixtures/storefront-text-vectors.json"
        );
        let text = std::fs::read_to_string(PATH).unwrap();
        let mut doc: Value = serde_json::from_str(&text).unwrap();
        let update = std::env::var_os("UPDATE_STOREFRONT_TEXT_VECTORS").is_some();
        let opt = |v: Option<String>| v.map_or(Value::Null, Value::String);
        let mut check = |section: &str, got: &dyn Fn(&Value) -> Value| {
            for case in doc[section].as_array_mut().unwrap() {
                let value = got(case);
                if update {
                    case["expected"] = value;
                } else {
                    assert_eq!(value, case["expected"], "{section}: {case}");
                }
            }
        };
        let input = |case: &Value| case["input"].as_str().unwrap().to_owned();
        check("decode", &|case| {
            Value::String(crate::text::decode_html_entities(&input(case)))
        });
        check("split", &|case| {
            Value::Array(
                split_display_names(&input(case))
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            )
        });
        check("identifiers", &|case| {
            let scheme: IdentifierScheme = serde_json::from_value(case["scheme"].clone()).unwrap();
            opt(normalize_identifier(scheme, &input(case)))
        });
        check("languages", &|case| {
            opt(crate::normalize_language(&input(case)))
        });
        check("sampleUrls", &|case| opt(sample_url(&input(case))));
        if update {
            let mut out = serde_json::to_string_pretty(&doc).unwrap();
            out.push('\n');
            std::fs::write(PATH, out).unwrap();
        }
    }

    /// The contract's rule for a label (the manifest check) and the
    /// library's (the stored value) are one rule.
    #[test]
    fn source_labels_mean_the_same_to_the_contract_and_the_library() {
        use bookclerk_plugin_abi::source_ids;
        assert_eq!(
            source_ids::RESERVED_SOURCE_LABELS,
            bookclerk_resolve::RESERVED_SOURCE_LABELS
        );
        let long = "a".repeat(65);
        for label in ["librivox", "my-store_2", "", "A", "a b", "é", "isbn", &long] {
            assert_eq!(
                source_ids::is_source_label(label),
                normalize_identifier(IdentifierScheme::SourceWork, &format!("{label}:1")).is_some(),
                "{label}"
            );
        }
    }

    #[test]
    fn sample_urls_are_absolute_https_links() {
        assert_eq!(
            sample_url(" https://samples.libro.fm/9788852153945_sample.m4a ").as_deref(),
            Some("https://samples.libro.fm/9788852153945_sample.m4a")
        );
        for junk in [
            "",
            "http://samples.example/a.mp3",
            "https://",
            "https:///a.mp3",
            "https://samples.example/a b.mp3",
            "//samples.example/a.mp3",
            "https://samples.example/a\u{7}.mp3",
        ] {
            assert_eq!(sample_url(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn display_names_split_on_separators_and_keep_suffixes() {
        assert_eq!(
            split_display_names("Martin Luther King, Jr.; Jane Doe & John Roe and Ann Poe"),
            vec!["Martin Luther King, Jr.", "Jane Doe", "John Roe", "Ann Poe"]
        );
        assert_eq!(split_display_names("  ,; "), Vec::<String>::new());
        assert_eq!(
            split_display_names("Brandon Sanderson"),
            vec!["Brandon Sanderson"]
        );
        assert_eq!(
            split_display_names("Penn AND Teller"),
            vec!["Penn", "Teller"]
        );
    }

    #[test]
    fn blank_values_make_no_record() {
        assert!(credit("  ", CreditRole::Author).is_none());
        assert!(identifier(IdentifierScheme::Isbn, " ", None).is_none());
        assert!(series_entries(Some(" "), Some("1")).is_empty());
        assert!(series_entries(None, Some("1")).is_empty());
        assert!(credits_from_display(None, CreditRole::Narrator).is_empty());
    }

    #[test]
    fn records_trim_and_scope() {
        let id = identifier(IdentifierScheme::Asin, " B0X ", Some(" us ")).expect("asin");
        assert_eq!(id.value, "B0X");
        assert_eq!(id.marketplace.as_deref(), Some("us"));
        let global = identifier(IdentifierScheme::Isbn, "978", Some("")).expect("isbn");
        assert_eq!(global.marketplace, None);
        let entry = series_entries(Some(" Stormlight "), Some(" "));
        assert_eq!(entry[0].name, "Stormlight");
        assert_eq!(entry[0].position, None);
    }

    #[test]
    fn flat_views_join_by_role_and_pick_by_scheme() {
        let mut credits = credits_from_names(["A", " ", "B"], CreditRole::Author);
        credits.extend(credits_from_display(Some("N"), CreditRole::Narrator));
        assert_eq!(
            joined_names(&credits, CreditRole::Author).as_deref(),
            Some("A, B")
        );
        assert_eq!(
            joined_names(&credits, CreditRole::Narrator).as_deref(),
            Some("N")
        );
        assert_eq!(joined_names(&credits, CreditRole::Translator), None);
        let ids: Vec<Identifier> = [
            identifier(IdentifierScheme::Asin, "B1", None),
            identifier(IdentifierScheme::Isbn, "978", None),
        ]
        .into_iter()
        .flatten()
        .collect();
        assert_eq!(
            identifier_value(&ids, IdentifierScheme::Isbn).as_deref(),
            Some("978")
        );
        assert_eq!(
            identifier_value(&ids, IdentifierScheme::OpenLibraryWork),
            None
        );
    }

    #[test]
    fn fills_add_only_missing_roles_and_schemes() {
        let mut base = credits_from_names(["A"], CreditRole::Author);
        let mut fill = credits_from_names(["Other"], CreditRole::Author);
        fill.extend(credits_from_names(["N"], CreditRole::Narrator));
        fill_credits(&mut base, fill);
        assert_eq!(
            joined_names(&base, CreditRole::Author).as_deref(),
            Some("A")
        );
        assert_eq!(
            joined_names(&base, CreditRole::Narrator).as_deref(),
            Some("N")
        );
        let mut ids: Vec<Identifier> = identifier(IdentifierScheme::Isbn, "1", None)
            .into_iter()
            .collect();
        let more: Vec<Identifier> = [
            identifier(IdentifierScheme::Isbn, "2", None),
            identifier(IdentifierScheme::Asin, "B", None),
        ]
        .into_iter()
        .flatten()
        .collect();
        fill_identifiers(&mut ids, more);
        assert_eq!(
            identifier_value(&ids, IdentifierScheme::Isbn).as_deref(),
            Some("1")
        );
        assert_eq!(
            identifier_value(&ids, IdentifierScheme::Asin).as_deref(),
            Some("B")
        );
    }

    #[test]
    fn work_kinds_round_trip_through_the_flat_label() {
        for (kind, parent) in [
            (WorkKind::Book, false),
            (WorkKind::Podcast, false),
            (WorkKind::Podcast, true),
        ] {
            let label = content_kind(kind, parent).unwrap();
            assert_eq!(work_kind_from_label(label), kind);
        }
        assert_eq!(content_kind(WorkKind::Podcast, true), Some("episode"));
        assert_eq!(content_kind(WorkKind::Podcast, false), Some("podcast"));
        assert_eq!(content_kind(WorkKind::Unspecified, false), None);
        assert_eq!(work_kind_from_label("season"), WorkKind::Podcast);
        assert_eq!(work_kind_from_label("anything"), WorkKind::Book);
    }

    #[test]
    fn html_entities_decode_in_names() {
        let mut credits = credits_from_names(["O&#39;Brien"], CreditRole::Author);
        let mut series = series_entries(Some("Memory&#39;s Blade"), None);
        decode_html_entities(&mut credits, &mut series);
        assert_eq!(credits[0].name, "O'Brien");
        assert_eq!(series[0].name, "Memory's Blade");
    }

    #[test]
    fn identifier_values_are_normalised() {
        let ids = vec![
            Identifier {
                scheme: IdentifierScheme::Isbn,
                value: "   ".into(),
                marketplace: None,
            },
            Identifier {
                scheme: IdentifierScheme::Isbn,
                value: " 0-14-044913-2 ".into(),
                marketplace: None,
            },
            Identifier {
                scheme: IdentifierScheme::Asin,
                value: " b00abc1234".into(),
                marketplace: None,
            },
        ];
        assert_eq!(
            identifier_value(&ids, IdentifierScheme::Isbn).as_deref(),
            Some("9780140449136")
        );
        assert_eq!(
            identifier_value(&ids, IdentifierScheme::Asin).as_deref(),
            Some("B00ABC1234")
        );
        assert_eq!(
            identifier_value(&ids, IdentifierScheme::OpenLibraryWork),
            None
        );
    }

    #[test]
    fn isbn_normalisation_keeps_what_it_cannot_convert() {
        let isbn = |raw| normalize_identifier(IdentifierScheme::Isbn, raw);
        assert_eq!(isbn("978-0-14-044913-6").as_deref(), Some("9780140449136"));
        assert_eq!(isbn("080442957x").as_deref(), Some("9780804429573"));
        // A bad check digit is not converted.
        assert_eq!(isbn("0140449137").as_deref(), Some("0140449137"));
        assert_eq!(isbn("12345").as_deref(), Some("12345"));
        assert_eq!(isbn("01404491X6").as_deref(), Some("01404491X6"));
        assert_eq!(isbn(" "), None);
        assert_eq!(
            normalize_identifier(IdentifierScheme::OpenLibraryEdition, " OL1M ").as_deref(),
            Some("OL1M")
        );
    }

    #[test]
    fn podcasts_are_original_audio() {
        assert_eq!(
            audio_kinds(WorkKind::Podcast),
            (ExpressionKind::OriginalAudio, MediaKind::Audio)
        );
        assert_eq!(
            audio_kinds(WorkKind::Book),
            (ExpressionKind::Narration, MediaKind::Audio)
        );
        assert_eq!(
            audio_kinds(WorkKind::Unspecified),
            (ExpressionKind::Unspecified, MediaKind::Unspecified)
        );
    }

    #[test]
    fn html_entities_are_decoded_before_splitting() {
        assert_eq!(
            split_display_names("Tim O&#39;Brien &amp; Jane Doe"),
            vec!["Tim O'Brien".to_string(), "Jane Doe".to_string()]
        );
    }

    #[test]
    fn and_splits_across_any_whitespace() {
        assert_eq!(
            split_display_names("Jane Doe\tand\nJohn\u{a0}Roe"),
            vec!["Jane Doe".to_string(), "John Roe".to_string()]
        );
    }

    #[test]
    fn asin_prefers_the_book_marketplace() {
        let asin = |value: &str, marketplace: Option<&str>| Identifier {
            scheme: IdentifierScheme::Asin,
            value: value.into(),
            marketplace: marketplace.map(str::to_string),
        };
        let ids = vec![
            asin("B0US", Some("us")),
            asin("B0ANY", None),
            asin("b0uk", Some(" UK ")),
        ];
        assert_eq!(asin_for_marketplace(&ids, "uk").as_deref(), Some("B0UK"));
        assert_eq!(asin_for_marketplace(&ids, "de").as_deref(), Some("B0ANY"));
        assert_eq!(
            asin_for_marketplace(&ids[..1], "de").as_deref(),
            Some("B0US")
        );
        assert_eq!(asin_for_marketplace(&[], "us"), None);
    }
}
