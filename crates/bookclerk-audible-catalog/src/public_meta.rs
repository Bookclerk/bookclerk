//! Unauthenticated Audible catalog metadata (AudioBookshelf-style).
//!
//! ABS uses the public `api.audible{tld}` catalog for title/author search, then
//! enriches each ASIN from Audnexus; in Bookclerk that second step is a lookup
//! through the deployed metadata providers (`bookclerk_enrich::MetadataProviders`).
//! No Audible login is required.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use bookclerk_plugin_sdk::http::{Client, RequestBuilder, Response, StatusCode};
use serde_json::Value;

use crate::error::{CatalogError, Result};
use crate::is_valid_asin;

/// Timeout for unauthenticated Audible catalog HTTP (15 seconds).
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Per-region flattened Audible Genres browse nodes (categories change rarely).
static GENRE_CATEGORY_CACHE: Mutex<Option<HashMap<String, Vec<GenreCategoryNode>>>> =
    Mutex::new(None);

#[derive(Debug, Clone)]
/// Flattened Audible Genres browse node used to resolve a genre string to a category id.
struct GenreCategoryNode {
    /// Catalog category id (stringified when the API sends a number).
    id: String,
    /// Display name of this browse node.
    name: String,
    /// Root → leaf display names joined with ` / `.
    path: String,
    /// Hop count from the Genres root (path length; deeper nodes score higher).
    depth: usize,
}

/// Map marketplace / region code to Audible API TLD (AudioBookshelf `regionMap`).
///
/// # Arguments
///
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// `&'static str` result.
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

/// Normalize a marketplace string to an Audible / Audnexus `region` value.
///
/// # Arguments
///
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// String result for this operation.
#[must_use]
pub fn normalize_region(region: &str) -> String {
    match region.trim().to_ascii_lowercase().as_str() {
        "gb" => "uk".into(),
        "" => "us".into(),
        "us" | "ca" | "uk" | "au" | "fr" | "de" | "jp" | "it" | "in" | "es" | "br" => {
            region.trim().to_ascii_lowercase()
        }
        _ => "us".into(),
    }
}

/// Shared HTTP client for public metadata calls.
///
/// Built once per process and cloned, so every public lookup reuses one
/// connection pool (and its TLS connections) instead of handshaking per
/// call. The client holds no cookies and only a fixed `User-Agent`, so
/// sharing it carries nothing between calls; in a plugin guest it lives in
/// that guest's own process.
///
/// # Returns
///
/// On success, the inner `Client` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub fn public_http_client() -> Result<Client> {
    static SHARED: Mutex<Option<Client>> = Mutex::new(None);
    let mut shared = SHARED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(client) = shared.as_ref() {
        return Ok(client.clone());
    }
    let client = build_public_http_client()?;
    *shared = Some(client.clone());
    Ok(client)
}

/// Builds the client [`public_http_client`] shares.
///
/// # Errors
///
/// Returns [`CatalogError::Http`] when the client cannot be built.
fn build_public_http_client() -> Result<Client> {
    Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent(concat!("bookclerk/", env!("CARGO_PKG_VERSION")))
        .build()
        // Prefer `{:#}` so TLS/cert-store failures (common under the guest jail)
        // include the underlying cause, not just a short builder error.
        .map_err(|err| CatalogError::Http(format!("{err:#}")))
}

/// One rung of an Audible genre ladder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenreRung {
    /// Audible's category node id for the rung, when the catalog gave one.
    pub id: Option<String>,
    /// The rung's name as Audible prints it ("Epic"), trimmed and never
    /// empty.
    pub name: String,
}

/// One Audible catalog product (public search hit).
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogProduct {
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    pub asin: String,
    /// Display title as shown on the storefront or library card.
    pub title: Option<String>,
    /// Comma-separated author names when the storefront provides them.
    pub authors: Option<String>,
    /// Comma-separated narrator names when known.
    pub narrators: Option<String>,
    /// Series name when the title belongs to a named series.
    pub series: Option<String>,
    /// Parent series ASIN when the catalog returns series metadata.
    pub series_asin: Option<String>,
    /// Series sequence / position when present (string form from Audible).
    pub series_sequence: Option<String>,
    /// Cover URL from `product_images` when the `media` response group is present.
    pub cover_url: Option<String>,
    /// Optional subtitle when the catalog distinguishes it from the title.
    pub subtitle: Option<String>,
    /// Publisher summary / blurb (`product_extended_attrs`).
    pub description: Option<String>,
    /// Publisher imprint as reported by the catalog.
    pub publisher: Option<String>,
    /// Audiobook runtime in whole minutes when known.
    pub length_minutes: Option<i64>,
    /// Publication date string from the catalog (ISO or storefront format).
    pub published_at: Option<String>,
    /// Genre / subject labels (`;`-separated).
    pub categories: Option<String>,
    /// The top-level genre of each of the title's genre ladders
    /// (`Science Fiction & Fantasy`, `Children's Audiobooks`), each once,
    /// in ladder order; empty when the catalog gave no ladders. Unlike
    /// [`Self::categories`], which joins every rung, this tells an adult
    /// "Action & Adventure" from a children's one.
    pub genre_roots: Vec<String>,
    /// The title's genre ladders whole, each broadest first, with Audible's
    /// category node ids; empty when the catalog gave no ladders.
    pub genre_ladders: Vec<Vec<GenreRung>>,
    /// BCP-47 / storefront language code (`en`, `de`, …) when known.
    pub language: Option<String>,
    /// The edition's ISBN as the catalog's `isbn` attribute (in
    /// `product_attrs`) reports it, digits and a final `X` only; `None` when
    /// the catalog gives none or the value is not ten or thirteen of them.
    /// Audible gives one for many publisher titles, the same audio ISBN
    /// other stores list, so the host can tell their listings are one
    /// recording.
    pub isbn: Option<String>,
    /// Whether this edition is abridged, from the catalog's `format_type`
    /// (`abridged` / `unabridged`); `None` when it gave no format the
    /// parser knows.
    pub is_abridged: Option<bool>,
    /// List or deal price in integer cents of [`Self::currency`].
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code for price fields (`USD`, `EUR`, …).
    pub currency: Option<String>,
    /// Human-readable price string from the storefront (e.g. `$14.95`).
    pub price_label: Option<String>,
    /// Overall community rating when the `rating` response group is present.
    pub rating_overall: Option<f64>,
    /// Count of star ratings (`rating.num_ratings`) when present.
    pub rating_count: Option<i64>,
    /// Audible's adult flag (`is_adult_product`, in `product_attrs`):
    /// `Some(true)` for explicit content, `None` when the reply omits it.
    pub is_explicit: Option<bool>,
    /// Public `https` URL of the title's audio sample (`sample_url`, sent
    /// only with the `sample` response group, which by-ASIN lookups ask
    /// for); `None` when the reply has none or it is not an absolute
    /// `https` URL.
    pub sample_url: Option<String>,
    /// Each credited author's name with Audible's author ASIN, in billing
    /// order, for the authors the reply gives one (`authors[].asin`).
    pub author_asins: Vec<(String, String)>,
}

/// Search the public Audible catalog by title/author; returns ASINs (relevance order).
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `title` - Display title.
/// * `author` - String `author` for this call.
///
/// # Returns
///
/// On success, the inner `Vec<String>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn search_catalog_asins(
    http: &Client,
    region: &str,
    title: &str,
    author: Option<&str>,
) -> Result<Vec<String>> {
    Ok(search_catalog_products(http, region, title, author, None)
        .await?
        .into_iter()
        .map(|p| p.asin)
        .collect())
}

/// Keyword catalog search (e.g. ISBN) — useful when title search misses a hit.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `keywords` - String `keywords` for this call.
///
/// # Returns
///
/// On success, the inner `Vec<String>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn search_catalog_keywords(
    http: &Client,
    region: &str,
    keywords: &str,
) -> Result<Vec<String>> {
    Ok(
        search_catalog_products(http, region, "", None, Some(keywords))
            .await?
            .into_iter()
            .map(|p| p.asin)
            .collect(),
    )
}

/// Lean response groups for expand / enrich (identity, blurb, runtime and genres).
///
/// `category_ladders` is the only source of a title's genres, and Discover
/// ranks candidates by them, so it stays even here (it adds about 7% to a
/// 50-title answer). `price` and `rating` stay off: they are heavier, and
/// Discover fetches prices on their own.
const CATALOG_RESPONSE_GROUPS: &str =
    "product_attrs,product_desc,contributors,series,product_extended_attrs,media,category_ladders";

/// Groups for by-ASIN lookups: the lean groups plus `sample`, the only
/// group that carries a title's `sample_url` (`media` does not), for the
/// sample control of a title's details.
const DETAIL_RESPONSE_GROUPS: &str = "product_attrs,product_desc,contributors,series,\
product_extended_attrs,media,category_ladders,sample";

/// Richer groups for user-facing catalog search (includes list price).
const CATALOG_RESPONSE_GROUPS_RICH: &str = "product_attrs,product_desc,contributors,series,\
product_extended_attrs,media,price,category_ladders";

/// Rich groups plus community rating (heavier; use for popularity/rating sorts).
const CATALOG_RESPONSE_GROUPS_RICH_RATING: &str = "product_attrs,product_desc,contributors,series,\
product_extended_attrs,media,price,category_ladders,rating";

/// Public Audible catalog search returning product metadata (not just ASINs).
///
/// Pass `title` and/or `author` and/or `keywords`. Empty title is allowed when
/// keywords or author alone are set.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `title` - Display title.
/// * `author` - String `author` for this call.
/// * `keywords` - String `keywords` for this call.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn search_catalog_products(
    http: &Client,
    region: &str,
    title: &str,
    author: Option<&str>,
    keywords: Option<&str>,
) -> Result<Vec<CatalogProduct>> {
    search_catalog_products_ex(http, region, title, author, keywords, None, None, false).await
}

/// Same as [`search_catalog_products`] but requests list price / category ladders.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `title` - Display title.
/// * `author` - String `author` for this call.
/// * `keywords` - String `keywords` for this call.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn search_catalog_products_rich(
    http: &Client,
    region: &str,
    title: &str,
    author: Option<&str>,
    keywords: Option<&str>,
) -> Result<Vec<CatalogProduct>> {
    search_catalog_products_ex(http, region, title, author, keywords, None, None, true).await
}

/// Public catalog search with optional narrator, series ASIN, and/or category filters.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `title` - Display title.
/// * `author` - String `author` for this call.
/// * `keywords` - String `keywords` for this call.
/// * `narrator` - String `narrator` for this call.
/// * `series_asin` - String `series_asin` for this call.
/// * `rich` - Boolean flag `rich`.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
#[allow(clippy::too_many_arguments)]
pub async fn search_catalog_products_ex(
    http: &Client,
    region: &str,
    title: &str,
    author: Option<&str>,
    keywords: Option<&str>,
    narrator: Option<&str>,
    series_asin: Option<&str>,
    rich: bool,
) -> Result<Vec<CatalogProduct>> {
    search_catalog_products_ex2(
        http,
        region,
        title,
        author,
        keywords,
        narrator,
        series_asin,
        None,
        rich,
        15,
    )
    .await
}

/// Like [`search_catalog_products_ex`] with optional `category_id` and result cap.
///
/// Note: Audible's public catalog ignores `language=` query params; prefer
/// local re-rank on [`CatalogProduct::language`] after fetch.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `title` - Display title.
/// * `author` - String `author` for this call.
/// * `keywords` - String `keywords` for this call.
/// * `narrator` - String `narrator` for this call.
/// * `series_asin` - String `series_asin` for this call.
/// * `category_id` - String `category_id` for this call.
/// * `rich` - Boolean flag `rich`.
/// * `num_results` - Numeric `num_results` value for this call.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
#[allow(clippy::too_many_arguments)]
pub async fn search_catalog_products_ex2(
    http: &Client,
    region: &str,
    title: &str,
    author: Option<&str>,
    keywords: Option<&str>,
    narrator: Option<&str>,
    series_asin: Option<&str>,
    category_id: Option<&str>,
    rich: bool,
    num_results: usize,
) -> Result<Vec<CatalogProduct>> {
    search_catalog_products_paged(
        http,
        region,
        title,
        author,
        keywords,
        narrator,
        series_asin,
        category_id,
        1,
        "Relevance",
        rich,
        num_results,
        false,
    )
    .await
}

/// Storefront catalog search (`GET /1.0/catalog/search`) — the same index the
/// Storefront catalog search (`GET /1.0/catalog/search`) — the same index the
/// Audible website uses.
///
/// Prefer this over [`search_catalog_products_paged`] for Discover keyword browse:
/// `/catalog/products?keywords=` frequently omits titles that still resolve via
/// `/catalog/products/{asin}` (e.g. English *A Game of Thrones* `B002UZZ93G`).
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `keywords` - String `keywords` for this call.
/// * `page` - Numeric `page` value for this call.
/// * `sort` - Sort field for the merged result set.
/// * `rich` - Boolean flag `rich`.
/// * `num_results` - Numeric `num_results` value for this call.
/// * `with_rating` - Boolean flag `with_rating`.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
#[allow(clippy::too_many_arguments)]
pub async fn search_catalog_storefront(
    http: &Client,
    region: &str,
    keywords: &str,
    page: u32,
    sort: &str,
    rich: bool,
    num_results: usize,
    with_rating: bool,
) -> Result<Vec<CatalogProduct>> {
    let keywords = keywords.trim();
    if keywords.is_empty() {
        return Ok(Vec::new());
    }
    let region = normalize_region(region);
    let url = format!(
        "https://api.audible{}/1.0/catalog/search",
        region_tld(&region)
    );
    let groups = if with_rating {
        CATALOG_RESPONSE_GROUPS_RICH_RATING
    } else if rich {
        CATALOG_RESPONSE_GROUPS_RICH
    } else {
        CATALOG_RESPONSE_GROUPS
    };
    let size = num_results.clamp(1, 50).to_string();
    let page = page.max(1).to_string();
    let sort = {
        let s = sort.trim();
        if s.is_empty() {
            "relevancerank"
        } else {
            s
        }
    };
    let req = http.get(&url).query(&[
        ("keywords", keywords),
        ("content_type", "Audiobook"),
        ("size", size.as_str()),
        ("page", page.as_str()),
        ("sort", sort),
        ("response_groups", groups),
    ]);
    catalog_products_from_response(req).await
}

/// The `page` value Audible's product and review listings take for our
/// 1-based `page`: they count from 0, unlike `/1.0/catalog/search`, whose
/// first page is 1. Page 0 reads as the first page.
fn zero_based_page(page: u32) -> u32 {
    page.saturating_sub(1)
}

/// Paged public catalog search with explicit `products_sort_by` and optional rating.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `title` - Display title.
/// * `author` - String `author` for this call.
/// * `keywords` - String `keywords` for this call.
/// * `narrator` - String `narrator` for this call.
/// * `series_asin` - String `series_asin` for this call.
/// * `category_id` - String `category_id` for this call.
/// * `page` - 1-based page of `num_results` titles.
/// * `products_sort_by` - String `products_sort_by` for this call.
/// * `rich` - Boolean flag `rich`.
/// * `num_results` - Numeric `num_results` value for this call.
/// * `with_rating` - Boolean flag `with_rating`.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
#[allow(clippy::too_many_arguments)]
pub async fn search_catalog_products_paged(
    http: &Client,
    region: &str,
    title: &str,
    author: Option<&str>,
    keywords: Option<&str>,
    narrator: Option<&str>,
    series_asin: Option<&str>,
    category_id: Option<&str>,
    page: u32,
    products_sort_by: &str,
    rich: bool,
    num_results: usize,
    with_rating: bool,
) -> Result<Vec<CatalogProduct>> {
    search_catalog_products_paged_at(
        http,
        &catalog_origin(region),
        title,
        author,
        keywords,
        narrator,
        series_asin,
        category_id,
        page,
        products_sort_by,
        rich,
        num_results,
        with_rating,
    )
    .await
}

/// [`search_catalog_products_paged`] against the catalog at `origin`.
///
/// # Arguments
///
/// * `origin` - Catalog origin without a trailing slash
///   ([`catalog_origin`]).
///
/// The rest are those of [`search_catalog_products_paged`].
///
/// # Returns
///
/// The page's titles in the store's order; none past the last page.
///
/// # Errors
///
/// Returns an error when the request fails or the answer is not JSON.
#[allow(clippy::too_many_arguments)]
pub async fn search_catalog_products_paged_at(
    http: &Client,
    origin: &str,
    title: &str,
    author: Option<&str>,
    keywords: Option<&str>,
    narrator: Option<&str>,
    series_asin: Option<&str>,
    category_id: Option<&str>,
    page: u32,
    products_sort_by: &str,
    rich: bool,
    num_results: usize,
    with_rating: bool,
) -> Result<Vec<CatalogProduct>> {
    let title = title.trim();
    let author = author.map(str::trim).filter(|s| !s.is_empty());
    let keywords = keywords.map(str::trim).filter(|s| !s.is_empty());
    let narrator = narrator.map(str::trim).filter(|s| !s.is_empty());
    let series_asin = series_asin.map(str::trim).filter(|s| !s.is_empty());
    let category_id = category_id.map(str::trim).filter(|s| !s.is_empty());
    if title.is_empty()
        && author.is_none()
        && keywords.is_none()
        && narrator.is_none()
        && series_asin.is_none()
        && category_id.is_none()
    {
        return Ok(Vec::new());
    }
    let url = format!("{origin}/1.0/catalog/products");
    let groups = if with_rating {
        CATALOG_RESPONSE_GROUPS_RICH_RATING
    } else if rich {
        CATALOG_RESPONSE_GROUPS_RICH
    } else {
        CATALOG_RESPONSE_GROUPS
    };
    let num = num_results.clamp(1, 50).to_string();
    let page = zero_based_page(page).to_string();
    let sort = {
        let s = products_sort_by.trim();
        if s.is_empty() {
            "Relevance"
        } else {
            s
        }
    };
    let mut req = http.get(&url).query(&[
        ("num_results", num.as_str()),
        ("page", page.as_str()),
        ("products_sort_by", sort),
        ("response_groups", groups),
    ]);
    if !title.is_empty() {
        req = req.query(&[("title", title)]);
    }
    if let Some(author) = author {
        req = req.query(&[("author", author)]);
    }
    if let Some(keywords) = keywords {
        req = req.query(&[("keywords", keywords)]);
    }
    if let Some(narrator) = narrator {
        req = req.query(&[("narrator", narrator)]);
    }
    if let Some(series_asin) = series_asin {
        req = req.query(&[("series_asin", series_asin)]);
    }
    if let Some(category_id) = category_id {
        req = req.query(&[("category_id", category_id)]);
    }
    catalog_products_from_response(req).await
}

/// Keyword/title search, then keep products whose series name matches `series`.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `series` - Optional series name.
/// * `limit` - Maximum number of results to return.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn search_catalog_by_series_name(
    http: &Client,
    region: &str,
    series: &str,
    limit: usize,
) -> Result<Vec<CatalogProduct>> {
    let series = series.trim();
    if series.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 50);
    // `title=` + `keywords=` both surface series members well for named series.
    let products = search_catalog_products_ex2(
        http,
        region,
        series,
        None,
        Some(series),
        None,
        None,
        None,
        true,
        limit.max(15),
    )
    .await?;
    let matched: Vec<CatalogProduct> = products
        .into_iter()
        .filter(|p| {
            p.series
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(series))
        })
        .take(limit)
        .collect();
    Ok(matched)
}

/// Resolve an Audible Genres browse-node id for a category display name, then list products.
///
/// `page` is 1-based, matching
/// [`search_catalog_products_paged`].
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `genre` - String `genre` for this call.
/// * `page` - Numeric `page` value for this call.
/// * `products_sort_by` - String `products_sort_by` for this call.
/// * `limit` - Maximum number of results to return.
/// * `with_rating` - Boolean flag `with_rating`.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
#[allow(clippy::too_many_arguments)]
pub async fn search_catalog_by_genre_name(
    http: &Client,
    region: &str,
    genre: &str,
    page: u32,
    products_sort_by: &str,
    limit: usize,
    with_rating: bool,
) -> Result<Vec<CatalogProduct>> {
    let genre = genre.trim();
    if genre.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 50);
    let page = page.max(1);
    let Some(category_id) = resolve_genre_category_id(http, region, genre).await? else {
        // Fallback: keyword search (still better than nothing for obscure labels).
        return search_catalog_products_paged(
            http,
            region,
            "",
            None,
            Some(genre),
            None,
            None,
            None,
            page,
            products_sort_by,
            true,
            limit,
            with_rating,
        )
        .await;
    };
    search_catalog_products_paged(
        http,
        region,
        "",
        None,
        None,
        None,
        None,
        Some(&category_id),
        page,
        products_sort_by,
        true,
        limit,
        with_rating,
    )
    .await
}

/// Map a genre display name to an Audible `category_id` under the Genres root.
///
/// Fetches `GET …/catalog/categories?categories_num_levels=3&root=Genres`, flattens
/// the tree, and picks the best case-insensitive name match (deeper nodes and
/// Science Fiction & Fantasy paths preferred; Children’s / Teen deprioritized).
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `genre` - String `genre` for this call.
///
/// # Returns
///
/// On success, the inner `Option<String>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn resolve_genre_category_id(
    http: &Client,
    region: &str,
    genre: &str,
) -> Result<Option<String>> {
    let genre = genre.trim();
    if genre.is_empty() {
        return Ok(None);
    }
    let region = normalize_region(region);
    let nodes = genre_category_nodes(http, &region).await?;
    Ok(pick_best_genre_category(&nodes, genre).map(|n| n.id.clone()))
}

/// Returns cached flattened Genres nodes for `region`, fetching the catalog on a miss.
async fn genre_category_nodes(http: &Client, region: &str) -> Result<Vec<GenreCategoryNode>> {
    if let Ok(guard) = GENRE_CATEGORY_CACHE.lock() {
        if let Some(cache) = guard.as_ref() {
            if let Some(nodes) = cache.get(region) {
                return Ok(nodes.clone());
            }
        }
    }

    let url = format!(
        "https://api.audible{}/1.0/catalog/categories",
        region_tld(region)
    );
    let response = http
        .get(&url)
        .query(&[("categories_num_levels", "3"), ("root", "Genres")])
        .send()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?
        .error_for_status()
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    let body: Value = response
        .json()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    let mut nodes = Vec::new();
    if let Some(categories) = body.get("categories").and_then(Value::as_array) {
        flatten_genre_categories(categories, &[], &mut nodes);
    }

    if let Ok(mut guard) = GENRE_CATEGORY_CACHE.lock() {
        let cache = guard.get_or_insert_with(HashMap::new);
        cache.insert(region.to_string(), nodes.clone());
    }
    Ok(nodes)
}

/// Walks nested `categories` JSON into path-joined nodes, skipping entries without id or name.
fn flatten_genre_categories(categories: &[Value], path: &[&str], out: &mut Vec<GenreCategoryNode>) {
    for cat in categories {
        let Some(id) = cat
            .get("id")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(name) = cat
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut next_path: Vec<&str> = path.to_vec();
        next_path.push(name);
        out.push(GenreCategoryNode {
            id,
            name: name.to_string(),
            path: next_path.join(" / "),
            depth: next_path.len(),
        });
        if let Some(children) = cat.get("children").and_then(Value::as_array) {
            flatten_genre_categories(children, &next_path, out);
        }
    }
}

/// Picks the highest-scoring node whose name matches `genre` case-insensitively.
fn pick_best_genre_category<'a>(
    nodes: &'a [GenreCategoryNode],
    genre: &str,
) -> Option<&'a GenreCategoryNode> {
    let mut best: Option<(&GenreCategoryNode, i64)> = None;
    for node in nodes {
        if !node.name.eq_ignore_ascii_case(genre) {
            continue;
        }
        let score = genre_category_score(node);
        if best
            .as_ref()
            .is_none_or(|(_, best_score)| score > *best_score)
        {
            best = Some((node, score));
        }
    }
    best.map(|(n, _)| n)
}

/// Scores a node by depth, with a Science Fiction & Fantasy bonus and a children/YA penalty.
fn genre_category_score(node: &GenreCategoryNode) -> i64 {
    let path_lower = node.path.to_ascii_lowercase();
    // Depth is primary; SF&F bonus beats one extra depth level so "Fantasy"
    // resolves to Science Fiction & Fantasy / Fantasy over deeper Lit Fiction forks.
    let mut score = i64::try_from(node.depth)
        .unwrap_or(i64::MAX)
        .saturating_mul(100);
    if path_lower.contains("science fiction & fantasy") {
        score += 150;
    }
    if path_lower.contains("children")
        || path_lower.contains("teen")
        || path_lower.contains("young adult")
    {
        score -= 200;
    }
    score
}

/// List products in an Audible series by parent series ASIN (public catalog).
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `series_asin` - String `series_asin` for this call.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn search_catalog_by_series_asin(
    http: &Client,
    region: &str,
    series_asin: &str,
) -> Result<Vec<CatalogProduct>> {
    search_catalog_products_ex(http, region, "", None, None, None, Some(series_asin), false).await
}

/// Narrator-focused public catalog search.
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `narrator` - String `narrator` for this call.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogProduct>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn search_catalog_by_narrator(
    http: &Client,
    region: &str,
    narrator: &str,
) -> Result<Vec<CatalogProduct>> {
    search_catalog_products_ex(http, region, "", None, None, Some(narrator), None, false).await
}

/// Sends the catalog request and maps `products` into titles, dropping podcasts and unparseable rows.
async fn catalog_products_from_response(req: RequestBuilder) -> Result<Vec<CatalogProduct>> {
    catalog_list_from_response(req, CatalogList::Products).await
}

/// `response` when it succeeded: a 429 is [`CatalogError::RateLimited`]
/// with the `Retry-After` it sent, another failure status
/// [`CatalogError::Http`].
///
/// # Errors
///
/// As above.
fn checked(response: Response) -> Result<Response> {
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        return Err(CatalogError::RateLimited(retry_after));
    }
    response
        .error_for_status()
        .map_err(|err| CatalogError::Http(err.to_string()))
}

/// Sends a catalog request and parses the product list `list` names.
async fn catalog_list_from_response(
    req: RequestBuilder,
    list: CatalogList,
) -> Result<Vec<CatalogProduct>> {
    let response = req
        .send()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    let body = checked(response)?
        .bytes()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    parse_catalog_products(&body, list)
}

/// Which product list of an Audible catalog answer to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogList {
    /// `products`, the list a search (`/1.0/catalog/products`,
    /// `/1.0/catalog/search`) answers with.
    Products,
    /// `similar_products`, the list `/1.0/catalog/products/{asin}/sims`
    /// answers with.
    SimilarProducts,
}

impl CatalogList {
    /// The JSON key of this list in the answer's top-level object.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Products => "products",
            Self::SimilarProducts => "similar_products",
        }
    }
}

/// Parses one Audible catalog answer into its titles, without any I/O.
///
/// The bytes come from the store, so this is the boundary the
/// `audible_catalog` fuzz target drives. Rows that are podcasts or carry no
/// ASIN are dropped; an answer without the list (or whose list is not an
/// array) has no titles.
///
/// # Arguments
///
/// * `body` - The answer body as the store sent it.
/// * `list` - Which product list to read.
///
/// # Returns
///
/// The titles of the list, in the store's order.
///
/// # Errors
///
/// Returns [`CatalogError::Http`] when the body is not JSON.
pub fn parse_catalog_products(body: &[u8], list: CatalogList) -> Result<Vec<CatalogProduct>> {
    let body: Value =
        serde_json::from_slice(body).map_err(|err| CatalogError::Http(err.to_string()))?;
    let Some(products) = body.get(list.key()).and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    // Podcasts are out of Bookclerk v1 (search + Discover expand), and series
    // placeholders are not titles. Filter at the shared parse choke so every
    // catalog path drops them.
    Ok(products
        .iter()
        .filter(|p| !is_audible_podcast_product(p) && !is_series_placeholder_product(p))
        .filter_map(parse_catalog_product)
        .collect())
}

/// Titles Audible lists as similar to one title (its "listeners also
/// enjoyed" recommendations), from the public catalog.
///
/// Unlike a keyword search on the title, these are chosen by what listeners
/// of the title go on to listen to, so a title shares no words with them by
/// chance (a search for *The Great Hunt* returns hunting guides).
///
/// # Arguments
///
/// * `http` - Client from [`public_http_client`].
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `asin` - ASIN of the title to find neighbours of.
/// * `num_results` - Most titles to ask for (1 to 50).
///
/// # Returns
///
/// The similar titles in Audible's order, without the title itself; none
/// when `asin` is not an ASIN.
///
/// # Errors
///
/// Returns an error when the request fails or the answer is not JSON.
pub async fn search_similar_products(
    http: &Client,
    region: &str,
    asin: &str,
    num_results: usize,
) -> Result<Vec<CatalogProduct>> {
    let region = normalize_region(region);
    let origin = format!("https://api.audible{}", region_tld(&region));
    search_similar_products_at(http, &origin, asin, num_results).await
}

/// [`search_similar_products`] against a given catalog origin, such as a
/// test server.
///
/// # Arguments
///
/// * `http` - Client from [`public_http_client`].
/// * `origin` - Catalog origin without a trailing slash
///   (`https://api.audible.com`).
/// * `asin` - ASIN of the title to find neighbours of.
/// * `num_results` - Most titles to ask for (1 to 50).
///
/// # Returns
///
/// The similar titles in the store's order, without the title itself; none
/// when `asin` is not an ASIN.
///
/// # Errors
///
/// Returns an error when the request fails or the answer is not JSON.
pub async fn search_similar_products_at(
    http: &Client,
    origin: &str,
    asin: &str,
    num_results: usize,
) -> Result<Vec<CatalogProduct>> {
    let asin = asin.trim().to_ascii_uppercase();
    if !is_valid_asin(&asin) {
        return Ok(Vec::new());
    }
    let url = format!("{origin}/1.0/catalog/products/{asin}/sims");
    let num = num_results.clamp(1, 50).to_string();
    let req = http.get(&url).query(&[
        ("similarity_type", "RawSimilarities"),
        ("num_results", num.as_str()),
        ("response_groups", CATALOG_RESPONSE_GROUPS),
    ]);
    let products = catalog_list_from_response(req, CatalogList::SimilarProducts).await?;
    Ok(products
        .into_iter()
        .filter(|p| !p.asin.eq_ignore_ascii_case(&asin))
        .collect())
}

/// The best-selling titles filed in one Audible category node, such as a
/// leaf genre (*Alternate History*) a title's ladder ends in.
///
/// # Arguments
///
/// * `http` - Client from [`public_http_client`].
/// * `origin` - Catalog origin without a trailing slash
///   ([`catalog_origin`]).
/// * `category_id` - Audible's category node id ([`GenreRung::id`]).
/// * `num_results` - Most titles to ask for (1 to 50).
///
/// # Returns
///
/// The titles in the store's best-seller order; none when `category_id`
/// is blank.
///
/// # Errors
///
/// Returns an error when the request fails or the answer is not JSON.
pub async fn search_category_bestsellers_at(
    http: &Client,
    origin: &str,
    category_id: &str,
    num_results: usize,
) -> Result<Vec<CatalogProduct>> {
    let category_id = category_id.trim();
    if category_id.is_empty() {
        return Ok(Vec::new());
    }
    let num = num_results.clamp(1, 50).to_string();
    let req = http.get(format!("{origin}/1.0/catalog/products")).query(&[
        ("category_id", category_id),
        ("num_results", num.as_str()),
        ("products_sort_by", "BestSellers"),
        ("response_groups", CATALOG_RESPONSE_GROUPS),
    ]);
    catalog_products_from_response(req).await
}

/// The public catalog's origin for a marketplace, without a trailing slash
/// (`https://api.audible.co.uk` for `uk`).
///
/// # Arguments
///
/// * `region` - Marketplace / region code (`us`, `uk`, …); an unknown code
///   gets the US origin.
///
/// # Returns
///
/// The origin to pass to [`fetch_products_by_asins`].
pub fn catalog_origin(region: &str) -> String {
    format!(
        "https://api.audible{}",
        region_tld(&normalize_region(region))
    )
}

/// Looks titles up by ASIN in the public catalog, with their genre ladders
/// and audio sample.
///
/// # Arguments
///
/// * `http` - Client from [`public_http_client`].
/// * `origin` - Catalog origin without a trailing slash, from
///   [`catalog_origin`] (or a test server).
/// * `asins` - ASINs to look up; values that are not ASINs are skipped.
///
/// # Returns
///
/// The titles the catalog knows, in its order; none when no value is an ASIN.
///
/// # Errors
///
/// Returns an error when the request fails or the answer is not JSON.
pub async fn fetch_products_by_asins(
    http: &Client,
    origin: &str,
    asins: &[&str],
) -> Result<Vec<CatalogProduct>> {
    let asins: Vec<String> = asins
        .iter()
        .map(|a| a.trim().to_ascii_uppercase())
        .filter(|a| is_valid_asin(a))
        .collect();
    if asins.is_empty() {
        return Ok(Vec::new());
    }
    let joined = asins.join(",");
    let req = http.get(format!("{origin}/1.0/catalog/products")).query(&[
        ("asins", joined.as_str()),
        ("response_groups", DETAIL_RESPONSE_GROUPS),
    ]);
    catalog_products_from_response(req).await
}

/// True for a placeholder product Audible files under a series ahead of a
/// real edition: its publisher reads `ZZZ – Series Advisor Placeholder`, or
/// its release date is in year 2199 or later (Audible uses 2199-12-31 and
/// 2200-01-01). It is no title anyone can buy or hold, so catalog answers
/// leave it out.
///
/// # Arguments
///
/// * `p` - One product object of a catalog or library answer.
///
/// # Returns
///
/// `true` when the product is a series placeholder.
#[must_use]
pub fn is_series_placeholder_product(p: &Value) -> bool {
    let placeholder_publisher =
        p.get("publisher_name")
            .and_then(Value::as_str)
            .is_some_and(|publisher| {
                publisher
                    .to_ascii_lowercase()
                    .contains("series advisor placeholder")
            });
    let placeholder_date = ["release_date", "issue_date"].iter().any(|key| {
        p.get(*key)
            .and_then(Value::as_str)
            .and_then(|date| date.trim().get(..4))
            .and_then(|year| year.parse::<u16>().ok())
            .is_some_and(|year| year >= 2199)
    });
    placeholder_publisher || placeholder_date
}

/// True for Audible podcast shows / episodes (`content_type` / delivery type).
///
/// # Arguments
///
/// * `p` - `p` input for this call.
///
/// # Returns
///
/// `true` when the predicate holds.
#[must_use]
pub fn is_audible_podcast_product(p: &Value) -> bool {
    let content_type = p
        .get("content_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let delivery = p
        .get("content_delivery_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        content_type.as_str(),
        "podcast" | "podcastepisode" | "episode"
    ) || matches!(
        delivery.as_str(),
        "podcastparent" | "podcastepisode" | "episode"
    ) || bookclerk_storefront::is_podcast_parent(&content_type)
        || bookclerk_storefront::is_episode(&content_type)
}

/// Maps one catalog JSON object onto [`CatalogProduct`]; missing ASIN yields `None`.
fn parse_catalog_product(p: &Value) -> Option<CatalogProduct> {
    let asin = p
        .get("asin")
        .and_then(Value::as_str)
        .filter(|a| !a.is_empty())?;
    // Public catalog sometimes omits `title` unless `product_desc` is requested;
    // fall back to publication_name / subtitle so callers still get a label.
    let title = p
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            p.get("publication_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string);
    let authors = join_named_people(p.get("authors"));
    let narrators = join_named_people(p.get("narrators"));
    let series_obj = p
        .get("series")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first());
    let series = series_obj
        .and_then(|s| s.get("title").or_else(|| s.get("name")))
        .and_then(Value::as_str)
        .map(str::to_string);
    let series_asin = series_obj
        .and_then(|s| s.get("asin"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let series_sequence = series_obj
        .and_then(|s| s.get("sequence").or_else(|| s.get("sort")))
        .and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        });
    let subtitle = p
        .get("subtitle")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let description = p
        .get("publisher_summary")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            p.get("merchandising_summary")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string);
    let publisher = p
        .get("publisher_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let length_minutes = p
        .get("runtime_length_min")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().map(|n| saturating_i64(n.round())))
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .filter(|n| *n > 0);
    let published_at = p
        .get("release_date")
        .or_else(|| p.get("issue_date"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let language = p
        .get("language")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let is_abridged = abridged_from_format_type(p.get("format_type"));
    let isbn = p
        .get("isbn")
        .and_then(Value::as_str)
        .and_then(isbn_from_catalog);
    let categories = categories_from_catalog_product(p);
    let genre_roots = genre_roots_from_catalog_product(p);
    let genre_ladders = genre_ladders(p);
    let (price_cents, currency, price_label) = price_from_catalog_product(p);
    let rating = parse_catalog_rating(p);
    let rating_overall = rating.as_ref().and_then(|r| r.overall);
    let rating_count = rating.as_ref().and_then(|r| r.num_ratings);
    Some(CatalogProduct {
        asin: asin.to_string(),
        title,
        authors,
        narrators,
        series,
        series_asin,
        series_sequence,
        cover_url: product_cover_url(p),
        subtitle,
        description,
        publisher,
        length_minutes,
        published_at,
        categories,
        genre_roots,
        genre_ladders,
        language,
        isbn,
        is_abridged,
        price_cents,
        currency,
        price_label,
        rating_overall,
        rating_count,
        is_explicit: p.get("is_adult_product").and_then(Value::as_bool),
        sample_url: product_sample_url(p),
        author_asins: named_asins(p.get("authors")),
    })
}

/// The `(name, asin)` pairs of a contributor list (`authors`), skipping an
/// entry without a name or a valid ASIN.
fn named_asins(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_array)
        .map(|people| {
            people
                .iter()
                .filter_map(|person| {
                    let name = person.get("name")?.as_str()?.trim();
                    let asin = person.get("asin")?.as_str()?.trim().to_ascii_uppercase();
                    (!name.is_empty() && is_valid_asin(&asin)).then(|| (name.to_string(), asin))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A series as Audible's catalog lists it: its own text and its books.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesListing {
    /// The series title.
    pub title: Option<String>,
    /// The series' summary.
    pub description: Option<String>,
    /// The series' artwork.
    pub image_url: Option<String>,
    /// The series' books in series order: ASIN and the position label.
    pub books: Vec<(String, Option<String>)>,
}

/// Groups for a series product: its own text and its child relationships.
const SERIES_RESPONSE_GROUPS: &str = "product_attrs,product_desc,media,relationships";

/// Reads a series product reply (`product`) into its text and books.
///
/// Children are the `relationships` whose `relationship_to_product` is
/// `child` and `relationship_type` is `series`, ordered by their numeric
/// `sort` (then as listed); a child without a valid ASIN is skipped.
///
/// # Arguments
///
/// * `product` - The `product` object of the reply.
///
/// # Returns
///
/// The series, or `None` when the product is not a series with books.
#[must_use]
pub fn parse_series_listing(product: &Value) -> Option<SeriesListing> {
    let relations = product.get("relationships")?.as_array()?;
    let mut books: Vec<(Option<f64>, usize, String, Option<String>)> = relations
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r.get("relationship_to_product").and_then(Value::as_str) == Some("child")
                && r.get("relationship_type").and_then(Value::as_str) == Some("series")
        })
        .filter_map(|(index, r)| {
            let asin = r.get("asin")?.as_str()?.trim().to_ascii_uppercase();
            if !is_valid_asin(&asin) {
                return None;
            }
            let text = |key: &str| {
                r.get(key).and_then(|v| {
                    v.as_str()
                        .map(|s| s.trim().to_string())
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                        .filter(|s| !s.is_empty())
                })
            };
            let sort = text("sort")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite());
            Some((sort, index, asin, text("sequence")))
        })
        .collect();
    if books.is_empty() {
        return None;
    }
    // Unsorted children follow every sorted one, even one sorted at
    // `f64::MAX`.
    books.sort_by(|a, b| {
        let by_sort = match (a.0, b.0) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        by_sort.then(a.1.cmp(&b.1))
    });
    let mut seen = std::collections::HashSet::new();
    books.retain(|(_, _, asin, _)| seen.insert(asin.clone()));
    let text = |key: &str| {
        product
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(SeriesListing {
        title: text("title"),
        description: text("publisher_summary").or_else(|| text("merchandising_summary")),
        image_url: product_cover_url(product),
        books: books
            .into_iter()
            .map(|(_, _, asin, sequence)| (asin, sequence))
            .collect(),
    })
}

/// The series `series_asin` names, with its books in series order.
///
/// # Arguments
///
/// * `http` - Public catalog client.
/// * `origin` - Catalog origin for the marketplace ([`catalog_origin`]).
/// * `series_asin` - Audible's ASIN for the series.
///
/// # Returns
///
/// `None` when the ASIN is invalid or names no series with books.
///
/// # Errors
///
/// Returns the request or parse error.
pub async fn fetch_series_listing(
    http: &Client,
    origin: &str,
    series_asin: &str,
) -> Result<Option<SeriesListing>> {
    let asin = series_asin.trim().to_ascii_uppercase();
    if !is_valid_asin(&asin) {
        return Ok(None);
    }
    let response = http
        .get(format!("{origin}/1.0/catalog/products/{asin}"))
        .query(&[("response_groups", SERIES_RESPONSE_GROUPS)])
        .send()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let reply: Value = checked(response)?
        .json()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    Ok(reply.get("product").and_then(parse_series_listing))
}

/// The locale a marketplace's own pages use, which the contributor reply
/// needs to pick the biography's language.
///
/// # Arguments
///
/// * `region` - Marketplace / region code (`us`, `uk`, …).
#[must_use]
pub fn region_locale(region: &str) -> &'static str {
    match region.trim().to_ascii_lowercase().as_str() {
        "ca" => "en-CA",
        "uk" | "gb" => "en-GB",
        "au" => "en-AU",
        "fr" => "fr-FR",
        "de" => "de-DE",
        "jp" => "ja-JP",
        "it" => "it-IT",
        "in" => "en-IN",
        "es" => "es-ES",
        "br" => "pt-BR",
        _ => "en-US",
    }
}

/// What Audible says about an author itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContributorProfile {
    /// The author's name as Audible prints it in the asked locale.
    pub name: Option<String>,
    /// The author's biography as plain text; blank lines separate
    /// paragraphs.
    pub biography: Option<String>,
    /// Absolute `https` address of the author's photo.
    pub image_url: Option<String>,
}

/// Reads a contributor reply (`contributor`) into the author's profile.
///
/// The biography keeps its line breaks as `\n`, at most one blank line in a
/// row, and drops other control characters. The photo is kept only when it
/// looks like an absolute `https` URL.
///
/// # Arguments
///
/// * `contributor` - The `contributor` object of the reply.
///
/// # Returns
///
/// The profile; every field is absent when the reply has none of them.
#[must_use]
pub fn parse_contributor(contributor: &Value) -> ContributorProfile {
    let text = |key: &str| contributor.get(key).and_then(Value::as_str);
    ContributorProfile {
        name: text("name")
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .map(str::to_string),
        biography: text("bio").and_then(plain_paragraphs),
        image_url: text("profile_image_url").and_then(bookclerk_storefront::records::sample_url),
    }
}

/// `raw` as plain text: `\n` line breaks, each line trimmed, at most one
/// blank line in a row and no control characters; `None` when nothing is
/// left.
fn plain_paragraphs(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut blank = false;
    for line in raw.replace("\r\n", "\n").split(['\n', '\r']) {
        let line: String = line.chars().filter(|c| !c.is_control()).collect();
        let line = line.trim();
        if line.is_empty() {
            blank = true;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        blank = false;
        out.push_str(line);
    }
    (!out.is_empty()).then_some(out)
}

/// What Audible says about the author `author_asin` names.
///
/// # Arguments
///
/// * `http` - Public catalog client.
/// * `origin` - Catalog origin for the marketplace ([`catalog_origin`]).
/// * `region` - Marketplace, which picks the biography's language.
/// * `author_asin` - Audible's ASIN for the author.
///
/// # Returns
///
/// `None` when the ASIN is invalid or Audible does not know it.
///
/// # Errors
///
/// Returns the request or parse error.
pub async fn fetch_contributor(
    http: &Client,
    origin: &str,
    region: &str,
    author_asin: &str,
) -> Result<Option<ContributorProfile>> {
    let asin = author_asin.trim().to_ascii_uppercase();
    if !is_valid_asin(&asin) {
        return Ok(None);
    }
    let response = http
        .get(format!("{origin}/1.0/catalog/contributors/{asin}"))
        .query(&[("locale", region_locale(region))])
        .send()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let reply: Value = checked(response)?
        .json()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    Ok(reply.get("contributor").map(parse_contributor))
}

/// The product's `sample_url`, trimmed, when it looks like an absolute
/// `https` URL with a host and no spaces or control characters. The host
/// parses it again before it fetches anything.
fn product_sample_url(p: &Value) -> Option<String> {
    bookclerk_storefront::records::sample_url(p.get("sample_url")?.as_str()?)
}

/// The catalog's `isbn` attribute as compact ISBN text: hyphens and spaces
/// removed, then ten or thirteen characters that are digits (a ten-digit
/// ISBN may end in `X`), or `None`.
fn isbn_from_catalog(raw: &str) -> Option<String> {
    let compact: String = raw
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let digits_ok = |body: &str| body.bytes().all(|b| b.is_ascii_digit());
    let valid = match compact.len() {
        13 => digits_ok(&compact),
        10 => compact
            .split_at_checked(9)
            .is_some_and(|(body, check)| digits_ok(body) && (digits_ok(check) || check == "X")),
        _ => false,
    };
    valid.then_some(compact)
}

/// Reads the catalog's `format_type` as an abridged flag: `abridged` is
/// `Some(true)`, `unabridged` is `Some(false)`, anything else (absent, not a
/// string, or a format such as `original_recording`) is `None`.
fn abridged_from_format_type(v: Option<&Value>) -> Option<bool> {
    match v?.as_str()?.trim().to_ascii_lowercase().as_str() {
        "abridged" => Some(true),
        "unabridged" => Some(false),
        _ => None,
    }
}

/// Joins the unique names of a product's genre ladders with `; `, or `None`
/// when it has none.
///
/// Only `category_ladders` name genres. `thesaurus_subject_keywords` is never
/// read: it mixes a few subjects with Audible's internal merchandising flags
/// (`AI_edition_inclusion`, `la_confidential`, `audible_original`), which
/// showed up on Discover as genres.
fn categories_from_catalog_product(p: &Value) -> Option<String> {
    let mut names = Vec::new();
    if let Some(ladders) = p.get("category_ladders").and_then(Value::as_array) {
        for ladder in ladders {
            let Some(ladder_arr) = ladder
                .get("ladder")
                .and_then(Value::as_array)
                .or_else(|| ladder.as_array())
            else {
                continue;
            };
            for rung in ladder_arr {
                if let Some(name) = rung.get("name").and_then(Value::as_str) {
                    let name = name.trim();
                    if !name.is_empty()
                        && !names.iter().any(|n: &String| n.eq_ignore_ascii_case(name))
                    {
                        names.push(name.to_string());
                    }
                }
            }
        }
    }
    if names.is_empty() {
        None
    } else {
        Some(names.join("; "))
    }
}

/// Reads a product's or library item's `category_ladders` whole.
///
/// Each ladder is either `{"ladder": [rung, …]}` or a bare rung array; a
/// rung is `{"id": "…", "name": "…"}`. Rungs without a name are skipped,
/// ladders left empty are dropped, and a ladder repeating an earlier one is
/// dropped.
///
/// # Arguments
///
/// * `p` - The product or library item JSON.
///
/// # Returns
///
/// The ladders, each broadest first, in the order Audible lists them.
pub fn genre_ladders(p: &Value) -> Vec<Vec<GenreRung>> {
    let mut out: Vec<Vec<GenreRung>> = Vec::new();
    let Some(ladders) = p.get("category_ladders").and_then(Value::as_array) else {
        return out;
    };
    for ladder in ladders {
        let Some(rungs) = ladder
            .get("ladder")
            .and_then(Value::as_array)
            .or_else(|| ladder.as_array())
        else {
            continue;
        };
        let path: Vec<GenreRung> = rungs
            .iter()
            .filter_map(|rung| {
                let name = rung.get("name").and_then(Value::as_str)?.trim();
                if name.is_empty() {
                    return None;
                }
                let id = rung
                    .get("id")
                    .and_then(|id| match id {
                        Value::String(s) => Some(s.trim().to_string()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .filter(|id| !id.is_empty());
                Some(GenreRung {
                    id,
                    name: name.to_string(),
                })
            })
            .collect();
        if !path.is_empty() && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// The first rung's name of each of a product's genre ladders, each once,
/// in ladder order.
fn genre_roots_from_catalog_product(p: &Value) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    let Some(ladders) = p.get("category_ladders").and_then(Value::as_array) else {
        return roots;
    };
    for ladder in ladders {
        let root = ladder
            .get("ladder")
            .and_then(Value::as_array)
            .or_else(|| ladder.as_array())
            .and_then(|rungs| rungs.first())
            .and_then(|rung| rung.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if let Some(root) = root {
            if !roots.iter().any(|r| r.eq_ignore_ascii_case(root)) {
                roots.push(root.to_string());
            }
        }
    }
    roots
}

/// Lowest/list price as cents, currency code, and a display label (`FREE` when zero).
fn price_from_catalog_product(p: &Value) -> (Option<i64>, Option<String>, Option<String>) {
    let Some(price) = p.get("price") else {
        return (None, None, None);
    };
    let Some(lowest) = price
        .get("lowest_price")
        .or_else(|| price.get("list_price"))
    else {
        return (None, None, None);
    };
    let Some(amount) = lowest.get("base").and_then(Value::as_f64) else {
        return (None, None, None);
    };
    let currency = lowest
        .get("currency_code")
        .and_then(Value::as_str)
        .unwrap_or("USD")
        .to_string();
    let cents = saturating_i64((amount * 100.0).round());
    let cents = cents.max(0);
    let label = if cents == 0 {
        String::from("FREE")
    } else {
        let major = cents / 100;
        let minor = (cents % 100).unsigned_abs();
        match currency.to_ascii_uppercase().as_str() {
            "USD" | "" => format!("${major}.{minor:02}"),
            "GBP" => format!("£{major}.{minor:02}"),
            "EUR" => format!("€{major}.{minor:02}"),
            other => format!("{major}.{minor:02} {other}"),
        }
    };
    (Some(cents), Some(currency), Some(label))
}

/// The cover URL of a catalog product or library item: its `product_images`
/// entry (keys are pixel sizes as strings) closest to 500 px.
///
/// # Arguments
///
/// * `p` - The product or item, as Audible returned it with the `media`
///   response group.
///
/// # Returns
///
/// `None` when it names no image.
#[must_use]
pub fn product_cover_url(p: &Value) -> Option<String> {
    let images = p.get("product_images")?.as_object()?;
    const TARGET: i64 = 500;
    let mut best: Option<(i64, &str)> = None;
    for (key, value) in images {
        let Some(url) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let size = i64::from(key.parse::<u32>().unwrap_or(0));
        let score = if size == 0 {
            i64::MIN / 4
        } else {
            -(size - TARGET).abs()
        };
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, url));
        }
    }
    best.map(|(_, url)| url.to_string()).or_else(|| {
        images
            .values()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// Joins non-empty `name` fields from an authors/narrators array with `, `.
fn join_named_people(value: Option<&Value>) -> Option<String> {
    let arr = value?.as_array()?;
    let names: Vec<&str> = arr
        .iter()
        .filter_map(|a| a.get("name").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

/// Community ratings from a single Audible catalog product (`response_groups=rating`).
///
/// Kept off bulk Discover catalog calls (see `CATALOG_RESPONSE_GROUPS`); use from
/// title-detail paths only.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogRating {
    /// Aggregate star rating across listeners.
    pub overall: Option<f64>,
    /// Narration / performance sub-score.
    pub performance: Option<f64>,
    /// Story / content sub-score.
    pub story: Option<f64>,
    /// Total number of ratings contributing to the averages.
    pub num_ratings: Option<i64>,
    /// Total number of written reviews when distinct from ratings.
    pub num_reviews: Option<i64>,
}

/// One customer review from Audible's public catalog reviews endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogReview {
    /// Stable identifier for this item.
    pub id: Option<String>,
    /// Display title as shown on the storefront or library card.
    pub title: Option<String>,
    /// Full review text from the storefront.
    pub body: String,
    /// Display name of the review author on the storefront.
    pub author_name: Option<String>,
    /// Overall star rating for this review when present.
    pub overall_rating: Option<i64>,
    /// Narration sub-rating for this review when present.
    pub performance_rating: Option<i64>,
    /// Story sub-rating for this review when present.
    pub story_rating: Option<i64>,
    /// When the review was submitted (storefront timestamp string).
    pub submitted_at: Option<String>,
}

/// Fetch Audible community ratings for one ASIN (public catalog; no account).
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `asin` - Optional Audible / Amazon ASIN.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// On success, the inner `Option<CatalogRating>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn fetch_audible_catalog_rating(
    http: &Client,
    asin: &str,
    region: &str,
) -> Result<Option<CatalogRating>> {
    let asin = asin.trim().to_ascii_uppercase();
    if !is_valid_asin(&asin) {
        return Ok(None);
    }
    let region = normalize_region(region);
    let url = format!(
        "https://api.audible{}/1.0/catalog/products/{}",
        region_tld(&region),
        asin
    );
    let response = http
        .get(&url)
        .query(&[("response_groups", "rating")])
        .send()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        tracing::debug!(
            asin = %asin,
            status = %response.status(),
            "audible catalog rating fetch non-success"
        );
        return Ok(None);
    }
    let body: Value = response
        .json()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    Ok(parse_catalog_rating(body.get("product").unwrap_or(&body)))
}

/// Audible catalog reviews sort (`MostHelpful` or `MostRecent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogReviewsSort {
    /// Sort reviews by helpfulness (storefront default).
    MostHelpful,
    /// Sort reviews by newest submission first.
    MostRecent,
}

impl CatalogReviewsSort {
    /// Returns the wire / FourCC string form of this value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MostHelpful => "MostHelpful",
            Self::MostRecent => "MostRecent",
        }
    }

    /// Parses this value from its wire string form.
    ///
    /// # Arguments
    ///
    /// * `raw` - String `raw` for this call.
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            s if s.eq_ignore_ascii_case("MostRecent") || s.eq_ignore_ascii_case("recent") => {
                Self::MostRecent
            }
            _ => Self::MostHelpful,
        }
    }
}

/// One page of helpful Audible customer reviews (public; no account).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogReviewsPage {
    /// Review rows on this page.
    pub reviews: Vec<CatalogReview>,
    /// 1-based page index for this reviews / list request.
    pub page: u32,
    /// Maximum number of items returned in this page.
    pub page_size: usize,
    /// When true, another page is available by incrementing [`Self::page`].
    pub has_more: bool,
    /// Remote sort key for reviews (`most_helpful`, `most_recent`, …).
    pub sort_by: CatalogReviewsSort,
}

/// Fetch a short list of helpful Audible customer reviews (public; no account).
///
/// Convenience wrapper around [`fetch_audible_catalog_reviews_page`] (page 1).
/// `limit` is clamped to `1..=50` (Audible's reviews endpoint max).
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `asin` - Optional Audible / Amazon ASIN.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `limit` - Maximum number of results to return.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogReview>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn fetch_audible_catalog_reviews(
    http: &Client,
    asin: &str,
    region: &str,
    limit: usize,
) -> Result<Vec<CatalogReview>> {
    Ok(fetch_audible_catalog_reviews_page(
        http,
        asin,
        region,
        1,
        limit,
        CatalogReviewsSort::MostHelpful,
    )
    .await?
    .reviews)
}

/// Paginated Audible catalog reviews (`page` is 1-based).
///
/// # Arguments
///
/// * `http` - `http` input for this call.
/// * `asin` - Optional Audible / Amazon ASIN.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `page` - Numeric `page` value for this call.
/// * `page_size` - Maximum items to return in this page.
/// * `sort_by` - `sort_by` input for this call.
///
/// # Returns
///
/// On success, the inner `CatalogReviewsPage` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn fetch_audible_catalog_reviews_page(
    http: &Client,
    asin: &str,
    region: &str,
    page: u32,
    page_size: usize,
    sort_by: CatalogReviewsSort,
) -> Result<CatalogReviewsPage> {
    fetch_audible_catalog_reviews_page_at(
        http,
        &catalog_origin(region),
        asin,
        page,
        page_size,
        sort_by,
    )
    .await
}

/// [`fetch_audible_catalog_reviews_page`] against the catalog at `origin`.
///
/// # Arguments
///
/// * `http` - Client from [`public_http_client`].
/// * `origin` - Catalog origin without a trailing slash
///   ([`catalog_origin`]).
/// * `asin` - The title's ASIN.
/// * `page` - 1-based page.
/// * `page_size` - Reviews per page (1 to 50).
/// * `sort_by` - Order of the reviews.
///
/// # Returns
///
/// The page's reviews. Audible names no total, so a full page says more
/// follow; the page after the last one is then empty.
///
/// # Errors
///
/// Returns an error when the request fails or the answer is not JSON.
pub async fn fetch_audible_catalog_reviews_page_at(
    http: &Client,
    origin: &str,
    asin: &str,
    page: u32,
    page_size: usize,
    sort_by: CatalogReviewsSort,
) -> Result<CatalogReviewsPage> {
    let asin = asin.trim().to_ascii_uppercase();
    let page = page.max(1);
    let page_size = page_size.clamp(1, 50);
    if !is_valid_asin(&asin) {
        return Ok(CatalogReviewsPage {
            reviews: Vec::new(),
            page,
            page_size,
            has_more: false,
            sort_by,
        });
    }
    let url = format!("{origin}/1.0/catalog/products/{asin}/reviews");
    // Exactly one page: Audible skips `page * num_results` reviews, so
    // asking for one more to see whether another page follows would drop
    // that one review between every two pages.
    let num = page_size.to_string();
    let page_s = zero_based_page(page).to_string();
    let sort = sort_by.as_str();
    let response = http
        .get(&url)
        .query(&[
            ("num_results", num.as_str()),
            ("page", page_s.as_str()),
            ("sort_by", sort),
        ])
        .send()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(CatalogReviewsPage {
            reviews: Vec::new(),
            page,
            page_size,
            has_more: false,
            sort_by,
        });
    }
    if !response.status().is_success() {
        tracing::debug!(
            asin = %asin,
            status = %response.status(),
            "audible catalog reviews fetch non-success"
        );
        return Ok(CatalogReviewsPage {
            reviews: Vec::new(),
            page,
            page_size,
            has_more: false,
            sort_by,
        });
    }
    let body: Value = response
        .json()
        .await
        .map_err(|err| CatalogError::Http(err.to_string()))?;
    let returned = body
        .get("customer_reviews")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let reviews = parse_catalog_reviews(&body, page_size);
    let has_more = returned >= page_size;
    Ok(CatalogReviewsPage {
        reviews,
        page,
        page_size,
        has_more,
        sort_by,
    })
}

/// Reads overall/performance/story averages and counts from a product `rating` object.
fn parse_catalog_rating(product: &Value) -> Option<CatalogRating> {
    let rating = product.get("rating")?;
    let overall = dist_average(rating.get("overall_distribution"));
    let performance = dist_average(rating.get("performance_distribution"));
    let story = dist_average(rating.get("story_distribution"));
    let num_ratings = rating
        .get("overall_distribution")
        .and_then(|d| d.get("num_ratings"))
        .and_then(json_i64);
    let num_reviews = rating.get("num_reviews").and_then(json_i64);
    if overall.is_none()
        && performance.is_none()
        && story.is_none()
        && num_ratings.is_none()
        && num_reviews.is_none()
    {
        return None;
    }
    Some(CatalogRating {
        overall,
        performance,
        story,
        num_ratings,
        num_reviews,
    })
}

/// Parses up to `limit` customer reviews from a catalog reviews body.
fn parse_catalog_reviews(body: &Value, limit: usize) -> Vec<CatalogReview> {
    let Some(arr) = body.get("customer_reviews").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(parse_one_catalog_review)
        .take(limit)
        .collect()
}

/// Normalize review text for clients: decode HTML entities and preserve Audible
/// guided questionnaire JSON (`[{ type, question, id, answer }, …]`) so the UI
/// can render Q&A sections. Unrelated JSON arrays are left unchanged.
///
/// # Arguments
///
/// * `body` - HTTP request body bytes.
///
/// # Returns
///
/// String result for this operation.
pub fn normalize_review_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.starts_with('[') {
        if let Ok(Value::Array(mut items)) = serde_json::from_str::<Value>(trimmed) {
            if looks_like_guided_review_array(&items) {
                for item in &mut items {
                    let Some(obj) = item.as_object_mut() else {
                        continue;
                    };
                    for key in ["type", "question", "answer"] {
                        if let Some(Value::String(s)) = obj.get(key).cloned() {
                            obj.insert(key.to_string(), Value::String(decode_html_entities(&s)));
                        }
                    }
                }
                return serde_json::to_string(&items)
                    .unwrap_or_else(|_| decode_html_entities(trimmed));
            }
        }
    }
    decode_html_entities(trimmed)
}

/// True when at least half the array items look like Audible guided Q&A objects.
pub(crate) fn looks_like_guided_review_array(items: &[Value]) -> bool {
    if items.is_empty() {
        return false;
    }
    let guided_hits = items
        .iter()
        .filter(|item| {
            let Some(obj) = item.as_object() else {
                return false;
            };
            obj.contains_key("answer") && (obj.contains_key("question") || obj.contains_key("type"))
        })
        .count();
    guided_hits > 0 && guided_hits * 2 >= items.len()
}

pub use bookclerk_storefront::decode_html_entities;

/// Maps one review JSON object, normalizing the body and skipping empty text.
fn parse_one_catalog_review(v: &Value) -> Option<CatalogReview> {
    let raw_body = v
        .get("body")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .replace('\r', "");
    let body = normalize_review_body(&raw_body);
    if body.trim().is_empty() {
        return None;
    }
    let ratings = v.get("ratings");
    Some(CatalogReview {
        id: v
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        title: v
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(decode_html_entities),
        body,
        author_name: v
            .get("author_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(decode_html_entities),
        overall_rating: ratings
            .and_then(|r| r.get("overall_rating"))
            .and_then(json_i64),
        performance_rating: ratings
            .and_then(|r| r.get("performance_rating"))
            .and_then(json_i64),
        story_rating: ratings
            .and_then(|r| r.get("story_rating"))
            .and_then(json_i64),
        submitted_at: v
            .get("submission_date")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

/// Average from a rating distribution (`average_rating` or parseable `display_average_rating`).
fn dist_average(dist: Option<&Value>) -> Option<f64> {
    let dist = dist?;
    dist.get("average_rating")
        .and_then(Value::as_f64)
        .or_else(|| {
            dist.get("display_average_rating")
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok())
        })
}

/// Coerces a JSON number to `i64`, truncating floats.
fn json_i64(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_u64().map(|n| i64::try_from(n).unwrap_or(i64::MAX)))
        .or_else(|| v.as_f64().map(saturating_i64))
}

/// A JSON float as an `i64`, truncated toward zero and clamped to the `i64`
/// range (`NaN` reads as `0`).
// Float to integer `as` saturates and truncates, which is the clamp wanted
// here; there is no `try_from` for f64.
#[allow(clippy::cast_possible_truncation)]
fn saturating_i64(n: f64) -> i64 {
    n as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_placeholders_are_not_catalog_titles() {
        let body = serde_json::json!({ "products": [
            {
                "asin": "B073FFWWWS",
                "title": "The Hero of Ages",
                "publisher_name": "ZZZ \u{2013} Series Advisor Placeholder",
                "release_date": "2199-12-31",
            },
            { "asin": "B002UZMLXM", "title": "The Hero of Ages", "publisher_name": "Macmillan Audio" },
            { "asin": "B000000003", "title": "No Publisher", "release_date": "2010-11-02" },
            { "asin": "B000000004", "title": "Far Future", "release_date": "2200-01-01" },
        ]});
        let titles =
            parse_catalog_products(body.to_string().as_bytes(), CatalogList::Products).unwrap();
        let asins: Vec<_> = titles.iter().map(|t| t.asin.as_str()).collect();
        assert_eq!(asins, ["B002UZMLXM", "B000000003"]);
        assert!(is_series_placeholder_product(&serde_json::json!({
            "publisher_name": "zzz - series advisor placeholder"
        })));
    }

    /// Author ASINs come with their names, upper-cased, skipping an author
    /// without a valid one.
    #[test]
    fn authors_keep_their_asins() {
        let product = parse_catalog_product(&serde_json::json!({
            "asin": "B000000001",
            "title": "Book",
            "authors": [
                {"name": "Ann Author", "asin": "b00annauth"},
                {"name": "No Id"},
                {"name": "Bad Id", "asin": "short"},
                {"name": " ", "asin": "B00BLANK01"}
            ]
        }))
        .expect("product");
        assert_eq!(
            product.author_asins,
            vec![("Ann Author".to_string(), "B00ANNAUTH".to_string())]
        );
    }

    /// A series product lists its books by their numeric sort, once each,
    /// with position labels; parents, other relation kinds and invalid
    /// ASINs are dropped; a product with no books is no series.
    #[test]
    fn a_series_lists_its_books_in_order() {
        let series = parse_series_listing(&serde_json::json!({
            "asin": "B0SERIES01",
            "title": "The Expanse",
            "publisher_summary": "Space opera.",
            "relationships": [
                {"asin": "B000000003", "relationship_to_product": "child",
                 "relationship_type": "series", "sequence": "3", "sort": "3"},
                {"asin": "B000000001", "relationship_to_product": "child",
                 "relationship_type": "series", "sequence": "1", "sort": 1},
                {"asin": "B000000015", "relationship_to_product": "child",
                 "relationship_type": "series", "sequence": "1.5", "sort": "1.5"},
                {"asin": "B000000001", "relationship_to_product": "child",
                 "relationship_type": "series", "sequence": "1", "sort": "1"},
                {"asin": "B0PARENT01", "relationship_to_product": "parent",
                 "relationship_type": "series"},
                {"asin": "B0EPISODE1", "relationship_to_product": "child",
                 "relationship_type": "episode"},
                {"asin": "nope", "relationship_to_product": "child",
                 "relationship_type": "series"},
                {"asin": "B00NOSORT1", "relationship_to_product": "child",
                 "relationship_type": "series"}
            ]
        }))
        .expect("series");
        assert_eq!(series.title.as_deref(), Some("The Expanse"));
        assert_eq!(series.description.as_deref(), Some("Space opera."));
        let asins: Vec<&str> = series.books.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(
            asins,
            ["B000000001", "B000000015", "B000000003", "B00NOSORT1"]
        );
        assert_eq!(series.books[1].1.as_deref(), Some("1.5"));
        assert_eq!(series.books[3].1, None);
        assert!(parse_series_listing(&serde_json::json!({"asin": "B000000001"})).is_none());
        assert!(parse_series_listing(&serde_json::json!({"relationships": []})).is_none());
    }

    /// A contributor reply keeps the biography's paragraphs as plain text
    /// and only an `https` photo.
    #[test]
    fn a_contributor_has_a_plain_biography_and_an_https_photo() {
        let profile = parse_contributor(&serde_json::json!({
            "contributor_id": "B000AP9A6K",
            "name": " Ann Author ",
            "bio": " Ann writes.\r\nOften.\r\n\r\n\r\n\u{7}She lives by the sea. ",
            "profile_image_url": "https://images.example/ann.jpg"
        }));
        assert_eq!(profile.name.as_deref(), Some("Ann Author"));
        assert_eq!(
            profile.biography.as_deref(),
            Some("Ann writes.\nOften.\n\nShe lives by the sea.")
        );
        assert_eq!(
            profile.image_url.as_deref(),
            Some("https://images.example/ann.jpg")
        );
        let empty = parse_contributor(&serde_json::json!({
            "bio": "\r\n ", "name": 7, "profile_image_url": "http://images.example/ann.jpg"
        }));
        assert_eq!(empty, ContributorProfile::default());
    }

    #[test]
    fn each_marketplace_asks_in_its_own_language() {
        assert_eq!(region_locale("gb"), "en-GB");
        assert_eq!(region_locale(" DE "), "de-DE");
        assert_eq!(region_locale("nowhere"), "en-US");
    }

    /// Every marketplace a detail lookup tries reaches its own catalog, so
    /// none silently falls back to the US one.
    #[test]
    fn each_marketplace_has_its_own_catalog_origin() {
        let regions = [
            "us", "uk", "ca", "au", "de", "fr", "it", "es", "in", "jp", "br",
        ];
        let origins: std::collections::BTreeSet<String> =
            regions.iter().map(|r| catalog_origin(r)).collect();
        assert_eq!(origins.len(), regions.len(), "{origins:?}");
        assert_eq!(catalog_origin("br"), "https://api.audible.com.br");
        assert_eq!(normalize_region(" BR "), "br");
    }

    #[test]
    fn the_sample_url_is_kept_only_when_it_is_https() {
        let sample = |value: serde_json::Value| {
            parse_catalog_product(&serde_json::json!({
                "asin": "B0BOOK0001",
                "title": "Sampled",
                "sample_url": value
            }))
            .unwrap()
            .sample_url
        };
        assert_eq!(
            sample(serde_json::json!(
                " https://samples.audible.com/bk/adbl/000001/bk_adbl_000001_sample.mp3 "
            ))
            .as_deref(),
            Some("https://samples.audible.com/bk/adbl/000001/bk_adbl_000001_sample.mp3")
        );
        assert_eq!(
            sample(serde_json::json!("http://samples.example/a.mp3")),
            None
        );
        assert_eq!(sample(serde_json::json!("https:///a.mp3")), None);
        assert_eq!(sample(serde_json::json!("https://a b/c.mp3")), None);
        assert_eq!(sample(serde_json::json!(7)), None);
        assert_eq!(sample(serde_json::Value::Null), None);
    }

    #[test]
    fn json_numbers_clamp_into_i64() {
        assert_eq!(json_i64(&serde_json::json!(42)), Some(42));
        assert_eq!(json_i64(&serde_json::json!(u64::MAX)), Some(i64::MAX));
        assert_eq!(json_i64(&serde_json::json!(-7.9)), Some(-7));
        assert_eq!(json_i64(&serde_json::json!(1e300)), Some(i64::MAX));
        assert_eq!(saturating_i64(f64::NAN), 0);
    }

    #[test]
    fn the_catalog_isbn_is_kept_when_it_is_isbn_shaped() {
        let isbn = |value: serde_json::Value| {
            parse_catalog_product(&serde_json::json!({
                "asin": "B002V0QCMW",
                "title": "First Family",
                "isbn": value,
            }))
            .and_then(|p| p.isbn)
        };
        assert_eq!(
            isbn(serde_json::json!("9781600245497")).as_deref(),
            Some("9781600245497")
        );
        assert_eq!(
            isbn(serde_json::json!("978-1-60024-549-7")).as_deref(),
            Some("9781600245497")
        );
        assert_eq!(
            isbn(serde_json::json!("160024549x")).as_deref(),
            Some("160024549X")
        );
        assert_eq!(isbn(serde_json::json!("B002V0QCMW")), None);
        assert_eq!(isbn(serde_json::json!("12345")), None);
        assert_eq!(isbn(serde_json::json!(9781600245497_u64)), None);
    }

    #[test]
    fn float_runtime_and_price_round_to_whole_units() {
        let product = parse_catalog_product(&serde_json::json!({
            "asin": "B0BOOK0001",
            "title": "Float Fields",
            "runtime_length_min": 61.6,
            "price": {"lowest_price": {"base": 14.996, "currency_code": "GBP"}}
        }))
        .unwrap();
        assert_eq!(product.length_minutes, Some(62));
        assert_eq!(product.price_cents, Some(1500));
        assert_eq!(product.currency.as_deref(), Some("GBP"));
        let (cents, currency, _label) = price_from_catalog_product(&serde_json::json!({
            "price": {"list_price": {"base": 0.004, "currency_code": "USD"}}
        }));
        assert_eq!((cents, currency.as_deref()), (Some(0), Some("USD")));
    }

    /// Each ladder adds its first rung once, whichever casing repeats it,
    /// whether the ladder is an object or a bare list; a nameless first
    /// rung adds nothing.
    #[test]
    fn genre_roots_keep_each_first_rung_once() {
        let product = serde_json::json!({ "category_ladders": [
            { "ladder": [{ "name": "Science Fiction & Fantasy" }, { "name": "Fantasy" }] },
            [{ "name": " science fiction & fantasy " }, { "name": "Science Fiction" }],
            { "ladder": [{ "name": "  " }] },
            { "ladder": [{ "name": "Literature & Fiction" }] }
        ]});
        assert_eq!(
            genre_roots_from_catalog_product(&product),
            vec![
                "Science Fiction & Fantasy".to_string(),
                "Literature & Fiction".to_string()
            ]
        );
        assert!(genre_roots_from_catalog_product(&serde_json::json!({})).is_empty());
    }

    /// Ladders come back whole with their node ids, in either shape, with
    /// nameless rungs, empty ladders and repeats left out.
    #[test]
    fn genre_ladders_keep_every_rung_and_id() {
        let product = serde_json::json!({ "category_ladders": [
            { "ladder": [{ "id": "18580606011", "name": "Science Fiction & Fantasy" },
                         { "id": 18580607011_u64, "name": " Fantasy " },
                         { "name": "Epic" }] },
            [{ "name": "Romance" }, { "name": "" }],
            { "ladder": [{ "name": "  " }] },
            [{ "name": "Romance" }]
        ]});
        let rung = |id: Option<&str>, name: &str| GenreRung {
            id: id.map(str::to_string),
            name: name.to_string(),
        };
        assert_eq!(
            genre_ladders(&product),
            vec![
                vec![
                    rung(Some("18580606011"), "Science Fiction & Fantasy"),
                    rung(Some("18580607011"), "Fantasy"),
                    rung(None, "Epic"),
                ],
                vec![rung(None, "Romance")],
            ]
        );
        assert!(genre_ladders(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn the_adult_flag_reads_as_explicit() {
        let product = |extra: serde_json::Value| {
            let mut p = serde_json::json!({"asin": "B0BOOK0001", "title": "T"});
            if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
                p.extend(extra.clone());
            }
            parse_catalog_product(&p).unwrap().is_explicit
        };
        assert_eq!(
            product(serde_json::json!({"is_adult_product": true})),
            Some(true)
        );
        assert_eq!(
            product(serde_json::json!({"is_adult_product": false})),
            Some(false)
        );
        assert_eq!(product(serde_json::json!({})), None);
    }

    #[test]
    fn region_tld_map() {
        assert_eq!(catalog_origin("uk"), "https://api.audible.co.uk");
        assert_eq!(catalog_origin(" US "), "https://api.audible.com");
        assert_eq!(region_tld("us"), ".com");
        assert_eq!(region_tld("uk"), ".co.uk");
        assert_eq!(region_tld("jp"), ".co.jp");
    }

    #[test]
    fn podcast_products_are_detected() {
        let podcast = serde_json::json!({
            "asin": "B09T5BPLLD",
            "title": "History of Westeros",
            "content_type": "Podcast",
            "content_delivery_type": "PodcastParent",
            "is_listenable": false
        });
        let book = serde_json::json!({
            "asin": "B00M22DPWO",
            "title": "The World of Ice & Fire",
            "content_type": "Product",
            "content_delivery_type": "MultiPartBook",
            "is_listenable": true
        });
        let lecture = serde_json::json!({
            "asin": "B00DIATCXA",
            "title": "The Foundations of Western Civilization",
            "content_type": "Lecture",
            "content_delivery_type": "MultiPartBook",
            "is_listenable": true
        });
        assert!(is_audible_podcast_product(&podcast));
        assert!(!is_audible_podcast_product(&book));
        assert!(!is_audible_podcast_product(&lecture));
    }

    #[test]
    fn pick_genre_prefers_deeper_sff_over_childrens() {
        let nodes = vec![
            GenreCategoryNode {
                id: "child".into(),
                name: "Fantasy".into(),
                path: "Children's Audiobooks / Science Fiction & Fantasy / Fantasy".into(),
                depth: 3,
            },
            GenreCategoryNode {
                id: "sff".into(),
                name: "Fantasy".into(),
                path: "Science Fiction & Fantasy / Fantasy".into(),
                depth: 2,
            },
            GenreCategoryNode {
                id: "lit".into(),
                name: "Fantasy".into(),
                path: "Literature & Fiction / Action & Adventure / Fantasy".into(),
                depth: 3,
            },
        ];
        let best = pick_best_genre_category(&nodes, "fantasy").unwrap();
        assert_eq!(best.id, "sff");
    }

    #[test]
    fn pick_genre_space_opera_unique() {
        let nodes = vec![GenreCategoryNode {
            id: "18580645011".into(),
            name: "Space Opera".into(),
            path: "Science Fiction & Fantasy / Science Fiction / Space Opera".into(),
            depth: 3,
        }];
        let best = pick_best_genre_category(&nodes, "Space Opera").unwrap();
        assert_eq!(best.id, "18580645011");
    }

    #[test]
    fn parse_audible_catalog_rating() {
        let product = serde_json::json!({
            "rating": {
                "num_reviews": 147,
                "overall_distribution": {
                    "average_rating": 4.789,
                    "num_ratings": 1719
                },
                "performance_distribution": {
                    "average_rating": 4.898
                },
                "story_distribution": {
                    "display_average_rating": "4.8"
                }
            }
        });
        let r = parse_catalog_rating(&product).unwrap();
        assert!((r.overall.unwrap() - 4.789).abs() < 0.001);
        assert!((r.performance.unwrap() - 4.898).abs() < 0.001);
        assert!((r.story.unwrap() - 4.8).abs() < 0.001);
        assert_eq!(r.num_ratings, Some(1719));
        assert_eq!(r.num_reviews, Some(147));
    }

    #[test]
    fn parse_audible_catalog_reviews() {
        let body = serde_json::json!({
            "customer_reviews": [
                {
                    "id": "abc",
                    "title": "Enjoyable if not great.",
                    "body": "Very-good series.\r<br />More text.",
                    "author_name": "Gr",
                    "ratings": {
                        "overall_rating": 4,
                        "performance_rating": 3,
                        "story_rating": 4
                    },
                    "submission_date": "2024-05-26T15:39:18Z"
                },
                {
                    "body": "   ",
                    "author_name": "empty"
                }
            ]
        });
        let reviews = parse_catalog_reviews(&body, 5);
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].id.as_deref(), Some("abc"));
        assert_eq!(reviews[0].title.as_deref(), Some("Enjoyable if not great."));
        assert!(reviews[0].body.contains("Very-good series."));
        assert!(!reviews[0].body.contains('\r'));
        assert_eq!(reviews[0].overall_rating, Some(4));
        assert_eq!(reviews[0].author_name.as_deref(), Some("Gr"));
    }

    #[test]
    fn normalize_guided_review_json_body_preserves_schema() {
        let raw = r#"[{"type":"Overall","question":"Where does it rank?","id":47,"answer":"As a fan of the game, I found the story interesting."},{"type":"Story","question":"What did you like?","id":48,"answer":"Fun worldbuilding."},{"type":"Performance","question":"Narration?","id":49,"answer":""},{"type":"Genre","question":"Genre?","id":50,"answer":"Fantasy"}]"#;
        let out = normalize_review_body(raw);
        assert!(out.starts_with('['));
        let parsed: Value = serde_json::from_str(&out).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 4);
        assert_eq!(
            arr[0]["answer"],
            "As a fan of the game, I found the story interesting."
        );
        assert_eq!(arr[1]["type"], "Story");
        assert_eq!(arr[2]["answer"], "");
    }

    #[test]
    fn normalize_review_body_decodes_html_entities() {
        let raw = "I&rsquo;ve put this off because it&rsquo;s a novel.";
        assert_eq!(
            normalize_review_body(raw),
            "I’ve put this off because it’s a novel."
        );
    }

    #[test]
    fn normalize_review_body_leaves_plain_text() {
        let plain = "A normal prose review.\nSecond paragraph.";
        assert_eq!(normalize_review_body(plain), plain);
    }

    #[test]
    fn normalize_review_body_leaves_unrelated_json() {
        let raw = r#"[{"foo":1},{"bar":2}]"#;
        assert_eq!(normalize_review_body(raw), raw);
    }

    #[test]
    fn parse_catalog_review_guided_json() {
        let body = serde_json::json!({
            "customer_reviews": [{
                "title": "Too short",
                "body": "[{\"type\":\"Overall\",\"question\":\"Q\",\"id\":1,\"answer\":\"Worth a credit.\"}]",
                "author_name": "Roger",
                "ratings": { "overall_rating": 3 }
            }]
        });
        let reviews = parse_catalog_reviews(&body, 3);
        assert_eq!(reviews.len(), 1);
        assert!(reviews[0].body.starts_with('['));
        assert!(reviews[0].body.contains("Worth a credit."));
    }
}
