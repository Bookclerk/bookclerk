//! Shared oracle for the `title_meta_cover` fuzz target and the
//! `bookclerk-discover` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The boundary is where a title-meta answer's cover is kept: the store
//! products come from a signed-in user's query
//! ([`title_meta_products`]), and the cover URL, ASIN and ISBN from
//! metadata providers. [`plan_found_cover`] decides which stored listings
//! may receive that cover.
//!
//! Input layout, as UTF-8 lines: the cover URL, then the ASIN and ISBN of
//! the record the cover came from (an empty line is `None`), then one
//! `source<TAB>product` line per store edition. The fake store `audible` is installed from a
//! path, so its plugin key is `path:file:///audible`; every other source
//! keeps its id.
//!
//! The invariant, checked against this file's own reading: the products
//! are the editions in order with source and product id trimmed, an
//! edition missing either skipped, and `audible` mapped to its key. A cover
//! is kept only when its trimmed URL starts with `https://`, and then
//! exactly on the products whose trimmed id equals the trimmed ASIN or
//! ISBN, ignoring ASCII case (never an empty id); with no such product it
//! is kept nowhere.

use bookclerk_discover::{plan_found_cover, title_meta_products, FoundCoverPlan, TitleMetaQuery};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 4096;

/// The path-installed fake store and its plugin key.
const PATH_STORE: (&str, &str) = ("audible", "path:file:///audible");

/// An optional field: `None` for an empty line.
fn field(line: Option<&str>) -> Option<String> {
    line.filter(|l| !l.is_empty()).map(str::to_string)
}

/// Whether two ids match by the documented rule.
fn same_id(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty()
        && a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .all(|(x, y)| x.eq_ignore_ascii_case(&y))
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The lines described in the module docs.
///
/// # Returns
///
/// True when the cover may be kept somewhere.
///
/// # Panics
///
/// When the products or the plan disagree with the oracle.
pub fn check(data: &[u8]) -> bool {
    if data.len() > MAX_INPUT_BYTES {
        return false;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let mut lines = text.split('\n');
    let cover = field(lines.next());
    let asin = field(lines.next());
    let isbn = field(lines.next());
    let editions: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once('\t'))
        .map(|(s, p)| (s.to_string(), p.to_string()))
        .collect();
    let body = serde_json::json!({
        "title": "t",
        "store_editions": editions
            .iter()
            .map(|(source, product_id)| serde_json::json!({"source": source, "product_id": product_id}))
            .collect::<Vec<_>>(),
    });
    // A JSON value the oracle built always has the query's shape.
    #[allow(clippy::expect_used)]
    let query: TitleMetaQuery = serde_json::from_value(body).expect("query");
    let products = title_meta_products(&query, |source| {
        (source == PATH_STORE.0).then(|| PATH_STORE.1.to_string())
    });
    let want_products: Vec<(String, String)> = editions
        .iter()
        .map(|(s, p)| (s.trim(), p.trim()))
        .filter(|(s, p)| !s.is_empty() && !p.is_empty())
        .map(|(s, p)| {
            let key = if s == PATH_STORE.0 { PATH_STORE.1 } else { s };
            (key.to_string(), p.to_string())
        })
        .collect();
    assert_eq!(products, want_products, "{text:?}");

    let ids: Vec<&str> = [asin.as_deref(), isbn.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let plan = plan_found_cover(&products, cover.as_deref(), &ids);
    let want_plan = cover
        .as_deref()
        .map(str::trim)
        .filter(|c| c.starts_with("https://"))
        .and_then(|c| {
            let kept: Vec<(String, String)> = products
                .iter()
                .filter(|(_, p)| {
                    asin.as_deref().is_some_and(|a| same_id(a, p))
                        || isbn.as_deref().is_some_and(|i| same_id(i, p))
                })
                .cloned()
                .collect();
            (!kept.is_empty()).then(|| FoundCoverPlan {
                cover_url: c.to_string(),
                products: kept,
            })
        });
    assert_eq!(plan, want_plan, "{text:?}");
    plan.is_some()
}
