//! Shared oracle for the `preferences_request` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is the body a signed-in caller sends
//! `PATCH /api/preferences`, read by [`parse_preferences_patch`]. It is
//! accepted exactly when it is one JSON object that writes none of the
//! body's keys twice and gives each of them a value of its type:
//!
//! - `default_view`, `discover_sort`, `discover_sort_dir`, `theme`:
//!   `null` or a string, kept as given (`null` as none).
//! - `discover_language`: `null` or a string; present at all, it is a
//!   change (`null` clears).
//! - `disabled_shelves`, `discover_excluded_sources`: `null` or a list of
//!   strings.
//! - `taste_chart`: `null`, `"treemap"`, `"sunburst"` or `"bubbles"`.
//! - `library_layout`: `null`, `"shelves"`, `"covers"` or `"list"`.
//! - `store_search_layout`: `null`, `"covers"`, `"list"` or `"prices"`.
//! - `discover_layout`: `null`, `"spotlight"` or `"shelves"`.
//! - `show_taste_match`: `null`, `true` or `false`.
//!
//! Any other key, with any value and written any number of times, is
//! ignored: its value is skipped as JSON without being read, so bytes in
//! its strings that are not UTF-8 refuse nothing, as the route's JSON
//! reader skips them too. The body is checked against this file's own reading of the
//! bytes, key by key, rather than the typed body. A refused body is
//! `Invalid`, never another error.

use bookclerk_library::{
    parse_preferences_patch, DiscoverLayout, LibraryError, LibraryLayout, PatchPreferencesBody,
    StoreSearchLayout, TasteChart,
};
use serde_json::Value;

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// The keys the body reads.
const KEYS: [&str; 12] = [
    "default_view",
    "disabled_shelves",
    "discover_sort",
    "discover_sort_dir",
    "discover_language",
    "discover_excluded_sources",
    "theme",
    "taste_chart",
    "library_layout",
    "store_search_layout",
    "discover_layout",
    "show_taste_match",
];

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The body.
///
/// # Returns
///
/// True when the parser accepted the input.
///
/// # Panics
///
/// When the parser disagrees with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let got = parse_preferences_patch(data);
    let Some(want) = expected(data) else {
        assert!(
            matches!(got, Err(LibraryError::Invalid(_))),
            "{:?}: {got:?}",
            String::from_utf8_lossy(data)
        );
        return false;
    };
    let body =
        got.unwrap_or_else(|err| panic!("{:?} refused: {err:?}", String::from_utf8_lossy(data)));
    assert_eq!(body, want, "{:?}", String::from_utf8_lossy(data));
    true
}

/// `null` or a string.
fn text(value: &Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        Value::String(text) => Some(Some(text.clone())),
        _ => None,
    }
}

/// `null` or a list of strings.
fn texts(value: &Value) -> Option<Option<Vec<String>>> {
    match value {
        Value::Null => Some(None),
        Value::Array(items) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string))
            .collect::<Option<Vec<String>>>()
            .map(Some),
        _ => None,
    }
}

/// `null` or one of the three charts.
fn chart(value: &Value) -> Option<Option<TasteChart>> {
    match value {
        Value::Null => Some(None),
        Value::String(name) => match name.as_str() {
            "treemap" => Some(Some(TasteChart::Treemap)),
            "sunburst" => Some(Some(TasteChart::Sunburst)),
            "bubbles" => Some(Some(TasteChart::Bubbles)),
            _ => None,
        },
        _ => None,
    }
}

/// `null` or one of the three layouts.
fn layout(value: &Value) -> Option<Option<LibraryLayout>> {
    match value {
        Value::Null => Some(None),
        Value::String(name) => match name.as_str() {
            "shelves" => Some(Some(LibraryLayout::Shelves)),
            "covers" => Some(Some(LibraryLayout::Covers)),
            "list" => Some(Some(LibraryLayout::List)),
            _ => None,
        },
        _ => None,
    }
}

/// `null` or one of the two Discover layouts.
fn discover_layout(value: &Value) -> Option<Option<DiscoverLayout>> {
    match value {
        Value::Null => Some(None),
        Value::String(name) => match name.as_str() {
            "spotlight" => Some(Some(DiscoverLayout::Spotlight)),
            "shelves" => Some(Some(DiscoverLayout::Shelves)),
            _ => None,
        },
        _ => None,
    }
}

/// `null` or one of the three store search layouts.
fn search_layout(value: &Value) -> Option<Option<StoreSearchLayout>> {
    match value {
        Value::Null => Some(None),
        Value::String(name) => match name.as_str() {
            "covers" => Some(Some(StoreSearchLayout::Covers)),
            "list" => Some(Some(StoreSearchLayout::List)),
            "prices" => Some(Some(StoreSearchLayout::Prices)),
            _ => None,
        },
        _ => None,
    }
}

/// The body the documented rule reads from `data`; `None` when it must be
/// refused.
fn expected(data: &[u8]) -> Option<PatchPreferencesBody> {
    let entries = object(data)?;
    let mut seen: Vec<&str> = Vec::new();
    let mut body = PatchPreferencesBody::default();
    for (key, value) in &entries {
        let Some(known) = KEYS.iter().find(|k| **k == key.as_str()) else {
            continue;
        };
        if seen.contains(known) {
            return None;
        }
        seen.push(known);
        match *known {
            "default_view" => body.default_view = text(value)?,
            "discover_sort" => body.discover_sort = text(value)?,
            "discover_sort_dir" => body.discover_sort_dir = text(value)?,
            "theme" => body.theme = text(value)?,
            "discover_language" => body.discover_language = Some(text(value)?),
            "disabled_shelves" => body.disabled_shelves = texts(value)?,
            "discover_excluded_sources" => body.discover_excluded_sources = texts(value)?,
            "taste_chart" => body.taste_chart = chart(value)?,
            "library_layout" => body.library_layout = layout(value)?,
            "store_search_layout" => body.store_search_layout = search_layout(value)?,
            "discover_layout" => body.discover_layout = discover_layout(value)?,
            "show_taste_match" => {
                body.show_taste_match = match value {
                    Value::Null => None,
                    Value::Bool(shown) => Some(*shown),
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    Some(body)
}

/// The entries of a body that is one JSON object that the body reads, in
/// the order written, repeats kept (other keys skipped); `None` for any
/// other bytes.
fn object(data: &[u8]) -> Option<Vec<(String, Value)>> {
    /// Collects an object's entries in the order written.
    struct Entries;

    impl<'de> serde::de::Visitor<'de> for Entries {
        type Value = Vec<(String, Value)>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(key) = map.next_key::<String>()? {
                if KEYS.contains(&key.as_str()) {
                    let value = map.next_value::<Value>()?;
                    out.push((key, value));
                } else {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
            Ok(out)
        }
    }

    use serde::Deserializer as _;
    let mut de = serde_json::Deserializer::from_slice(data);
    let entries = de.deserialize_map(Entries).ok()?;
    de.end().ok()?;
    Some(entries)
}
