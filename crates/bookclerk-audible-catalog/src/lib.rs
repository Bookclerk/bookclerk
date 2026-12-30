//! Unauthenticated Audible catalog HTTP: keyword, author, narrator, series
//! and genre search, plus ratings and reviews, from the public
//! `api.audible{tld}` catalog. No Audible login is involved there; the
//! [`personal`] module only builds and parses the bodies of the signed
//! personal-state calls (position, finished marks, the account holder's own
//! ratings and review, their wishlist), which the guest sends itself.
//!
//! Only the Audible storefront guest uses it, for search, title details,
//! reviews, expand and purchase hints; the host never calls Audible itself
//! (`scripts/check-store-free-hosts.sh`). It links only the plugin SDK's HTTP
//! client and `bookclerk-storefront`, so the guest does not pull in the host's
//! library stack.

/// [`CatalogError`] and the crate [`Result`] alias.
mod error;
/// The marketplace a browser's `Accept-Language` points to.
mod languages;
pub mod personal;
mod price;
mod public_meta;

pub use bookclerk_storefront::{is_valid_asin, normalize_region, region_tld};
pub use error::{CatalogError, Result};
pub use languages::{marketplace_for_languages, MARKETPLACES};
pub use price::{parse_catalog_price, CatalogPrice};
pub use public_meta::{
    catalog_origin, fetch_audible_catalog_reviews_page_at, fetch_contributor,
    fetch_products_by_asins, fetch_series_listing, genre_ladders, is_audible_podcast_product,
    is_series_placeholder_product, normalize_review_body, parse_catalog_products,
    parse_contributor, parse_series_listing, product_cover_url, public_http_client, region_locale,
    resolve_genre_category_id, search_catalog_by_genre_name, search_catalog_by_narrator,
    search_catalog_by_series_asin, search_catalog_by_series_name, search_catalog_products,
    search_catalog_products_ex, search_catalog_products_ex2, search_catalog_products_paged,
    search_catalog_products_paged_at, search_catalog_products_rich, search_catalog_storefront,
    search_category_bestsellers_at, search_similar_products, search_similar_products_at,
    CatalogList, CatalogProduct, CatalogReview, CatalogReviewsPage, CatalogReviewsSort,
    ContributorProfile, GenreRung, SeriesListing,
};
