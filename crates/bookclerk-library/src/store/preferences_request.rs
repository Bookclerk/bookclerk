//! What a signed-in caller sends `PATCH /api/preferences`, read sans IO.
//!
//! The body is a caller's bytes. It has a typed form the route extracts,
//! [`PatchPreferencesBody`], and [`parse_preferences_patch`] over the raw
//! bytes, which does the same read. The route then normalizes each value
//! it was given (an unknown view or sort falls back to its default). The
//! `preferences_request` fuzz target and its corpus replay drive the read
//! (`docs/contributing/fuzzing.md`).

use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::{DiscoverLayout, LibraryError, LibraryLayout, Result, StoreSearchLayout, TasteChart};

/// A partial preferences update: each field left out (or, but for
/// `discover_language`, given as `null`) keeps its stored value. Keys the
/// body names besides these are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, utoipa::ToSchema)]
pub struct PatchPreferencesBody {
    /// Replacement landing view when set.
    #[schema(example = "discover")]
    pub default_view: Option<String>,
    /// Replacement hidden-shelf list when set.
    #[schema(example = json!(["feed", "from_store"]))]
    pub disabled_shelves: Option<Vec<String>>,
    /// Replacement Discover sort key when set.
    #[schema(example = "popularity")]
    pub discover_sort: Option<String>,
    /// Replacement Discover sort direction when set.
    #[schema(example = "desc")]
    pub discover_sort_dir: Option<String>,
    /// Language of catalog search and the Discover shelves. Present with a
    /// value (a code, or `__all__` for every language) sets it; present as
    /// `null` clears it, so search uses the browser's and the shelves the
    /// languages the caller listens in (English when none is known); left
    /// out leaves it unchanged.
    #[schema(example = "de")]
    pub discover_language: Option<Option<String>>,
    /// Replacement excluded-store list when set.
    #[schema(example = json!(["chirp"]))]
    pub discover_excluded_sources: Option<Vec<String>>,
    /// Replacement appearance preference when set (`system`, `light`,
    /// `dark`).
    #[schema(example = "dark")]
    pub theme: Option<String>,
    /// Replacement chart for My Taste when set.
    pub taste_chart: Option<TasteChart>,
    /// Replacement Library layout when set.
    pub library_layout: Option<LibraryLayout>,
    /// Replacement store search layout when set.
    pub store_search_layout: Option<StoreSearchLayout>,
    /// Replacement Discover layout when set.
    pub discover_layout: Option<DiscoverLayout>,
    /// Whether books show how well they match the caller's taste, when
    /// set.
    #[schema(example = true)]
    pub show_taste_match: Option<bool>,
}

/// The body's fields as the JSON names them.
#[derive(Deserialize)]
struct PreferencesFields {
    /// See [`PatchPreferencesBody::default_view`].
    #[serde(default)]
    default_view: Option<String>,
    /// See [`PatchPreferencesBody::disabled_shelves`].
    #[serde(default)]
    disabled_shelves: Option<Vec<String>>,
    /// See [`PatchPreferencesBody::discover_sort`].
    #[serde(default)]
    discover_sort: Option<String>,
    /// See [`PatchPreferencesBody::discover_sort_dir`].
    #[serde(default)]
    discover_sort_dir: Option<String>,
    /// See [`PatchPreferencesBody::discover_language`].
    #[serde(default, deserialize_with = "present")]
    discover_language: Option<Option<String>>,
    /// See [`PatchPreferencesBody::discover_excluded_sources`].
    #[serde(default)]
    discover_excluded_sources: Option<Vec<String>>,
    /// See [`PatchPreferencesBody::theme`].
    #[serde(default)]
    theme: Option<String>,
    /// See [`PatchPreferencesBody::taste_chart`].
    #[serde(default, deserialize_with = "chart_name")]
    taste_chart: Option<TasteChart>,
    /// See [`PatchPreferencesBody::library_layout`].
    #[serde(default, deserialize_with = "layout_name")]
    library_layout: Option<LibraryLayout>,
    /// See [`PatchPreferencesBody::store_search_layout`].
    #[serde(default, deserialize_with = "search_layout_name")]
    store_search_layout: Option<StoreSearchLayout>,
    /// See [`PatchPreferencesBody::discover_layout`].
    #[serde(default, deserialize_with = "discover_layout_name")]
    discover_layout: Option<DiscoverLayout>,
    /// See [`PatchPreferencesBody::show_taste_match`].
    #[serde(default)]
    show_taste_match: Option<bool>,
}

/// Reads the chart as a name only (or `null`): the enum's own reader
/// would also take the object form `{"bubbles":null}`.
fn chart_name<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<TasteChart>, D::Error> {
    match Option::<String>::deserialize(d)?.as_deref() {
        None => Ok(None),
        Some("treemap") => Ok(Some(TasteChart::Treemap)),
        Some("sunburst") => Ok(Some(TasteChart::Sunburst)),
        Some("bubbles") => Ok(Some(TasteChart::Bubbles)),
        Some(other) => Err(serde::de::Error::unknown_variant(
            other,
            &["treemap", "sunburst", "bubbles"],
        )),
    }
}

/// Reads the layout as a name only (or `null`), as [`chart_name`] does.
fn layout_name<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<LibraryLayout>, D::Error> {
    match Option::<String>::deserialize(d)?.as_deref() {
        None => Ok(None),
        Some("shelves") => Ok(Some(LibraryLayout::Shelves)),
        Some("covers") => Ok(Some(LibraryLayout::Covers)),
        Some("list") => Ok(Some(LibraryLayout::List)),
        Some(other) => Err(serde::de::Error::unknown_variant(
            other,
            &["shelves", "covers", "list"],
        )),
    }
}

/// Reads the Discover layout as a name only (or `null`), as [`chart_name`]
/// does.
fn discover_layout_name<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<DiscoverLayout>, D::Error> {
    match Option::<String>::deserialize(d)?.as_deref() {
        None => Ok(None),
        Some("spotlight") => Ok(Some(DiscoverLayout::Spotlight)),
        Some("shelves") => Ok(Some(DiscoverLayout::Shelves)),
        Some(other) => Err(serde::de::Error::unknown_variant(
            other,
            &["spotlight", "shelves"],
        )),
    }
}

/// Reads the store search layout as a name only (or `null`), as
/// [`chart_name`] does.
fn search_layout_name<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<StoreSearchLayout>, D::Error> {
    match Option::<String>::deserialize(d)?.as_deref() {
        None => Ok(None),
        Some("covers") => Ok(Some(StoreSearchLayout::Covers)),
        Some("list") => Ok(Some(StoreSearchLayout::List)),
        Some("prices") => Ok(Some(StoreSearchLayout::Prices)),
        Some(other) => Err(serde::de::Error::unknown_variant(
            other,
            &["covers", "list", "prices"],
        )),
    }
}

/// Reads a key that is present, `null` included, as `Some`.
fn present<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}

/// Accepts a JSON object only, never the array form serde would also take
/// for a struct.
struct ObjectOnly<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectOnly<T> {
    type Value = T;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map))
    }
}

impl<'de> Deserialize<'de> for PatchPreferencesBody {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let fields: PreferencesFields = d.deserialize_map(ObjectOnly(PhantomData))?;
        Ok(Self {
            default_view: fields.default_view,
            disabled_shelves: fields.disabled_shelves,
            discover_sort: fields.discover_sort,
            discover_sort_dir: fields.discover_sort_dir,
            discover_language: fields.discover_language,
            discover_excluded_sources: fields.discover_excluded_sources,
            theme: fields.theme,
            taste_chart: fields.taste_chart,
            library_layout: fields.library_layout,
            store_search_layout: fields.store_search_layout,
            discover_layout: fields.discover_layout,
            show_taste_match: fields.show_taste_match,
        })
    }
}

/// Reads the body of `PATCH /api/preferences`, as the route does.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not one JSON
/// object, that write one of the body's keys twice, or that give one of
/// them a value of another type: a string (or `null`) for the views,
/// sorts, language and theme, a list of strings (or `null`) for the shelf
/// and store lists, `treemap`, `sunburst`, `bubbles` (or `null`) for the
/// chart, `shelves`, `covers`, `list` (or `null`) for the Library's layout,
/// `covers`, `list`, `prices` (or `null`) for store search's,
/// `spotlight`, `shelves` (or `null`) for Discover's, and `true` or `false`
/// (or `null`) for whether the match is shown.
pub fn parse_preferences_patch(body: &[u8]) -> Result<PatchPreferencesBody> {
    serde_json::from_slice(body)
        .map_err(|err| LibraryError::Invalid(format!("preferences body: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chart_or_layout_is_a_name_never_an_object() {
        for body in [
            &br#"{"taste_chart":{"bubbles":null}}"#[..],
            br#"{"taste_chart":"pie"}"#,
            br#"{"taste_chart":3}"#,
            br#"{"library_layout":{"list":null}}"#,
            br#"{"library_layout":"grid"}"#,
            br#"{"store_search_layout":{"prices":null}}"#,
            br#"{"store_search_layout":"shelves"}"#,
            br#"{"discover_layout":{"shelves":null}}"#,
            br#"{"discover_layout":"covers"}"#,
        ] {
            assert!(
                matches!(parse_preferences_patch(body), Err(LibraryError::Invalid(_))),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
        assert_eq!(
            parse_preferences_patch(br#"{"taste_chart":null}"#)
                .unwrap()
                .taste_chart,
            None
        );
    }

    #[test]
    fn a_patch_reads_each_key_and_keeps_what_is_left_out() {
        let body = parse_preferences_patch(
            br#"{"theme":"dark","taste_chart":"bubbles","library_layout":"list","store_search_layout":"prices","discover_layout":"shelves","show_taste_match":false,"discover_language":null,"other":1}"#,
        )
        .unwrap();
        assert_eq!(body.theme.as_deref(), Some("dark"));
        assert_eq!(body.taste_chart, Some(TasteChart::Bubbles));
        assert_eq!(body.library_layout, Some(LibraryLayout::List));
        assert_eq!(body.store_search_layout, Some(StoreSearchLayout::Prices));
        assert_eq!(body.discover_layout, Some(DiscoverLayout::Shelves));
        assert_eq!(body.show_taste_match, Some(false));
        assert_eq!(body.discover_language, Some(None));
        assert_eq!(body.default_view, None);
        assert_eq!(
            parse_preferences_patch(b"{}").unwrap(),
            PatchPreferencesBody::default()
        );
    }

    #[test]
    fn a_patch_of_another_shape_is_refused() {
        for bad in [
            &br#"[null]"#[..],
            br#"{"taste_chart":"pie"}"#,
            br#"{"theme":3}"#,
            br#"{"show_taste_match":"yes"}"#,
            br#"{"show_taste_match":1}"#,
            br#"{"theme":"a","theme":"b"}"#,
            b"",
        ] {
            assert!(
                matches!(parse_preferences_patch(bad), Err(LibraryError::Invalid(_))),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
