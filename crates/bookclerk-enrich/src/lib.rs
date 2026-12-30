//! Source-agnostic Audible metadata enrichment.
//!
//! Matches library rows that lack an Audible ASIN using public Audible catalog
//! search and the deployed metadata-provider plugins (AudioBookshelf-style
//! confidence scoring). Intended for Libro.fm, Chirp, GraphicAudio, and any
//! future non-Audible sources.
//!
//! A confident match stores the Audible ASIN and catalog fields on the row;
//! acquire then overlays the provider's chapter layout (and related tags) onto
//! plain audio that lacks Audible brand intro/outro.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]

mod enrich;
/// Enrichment error type and [`Result`] alias for catalog lookups.
mod error;
mod match_score;
mod providers;

/// The public Audible catalog lives in [`bookclerk_audible_catalog`], which the
/// Audible guest links without this crate's library dependency.
pub use bookclerk_audible_catalog::{
    fetch_audible_catalog_rating, fetch_audible_catalog_reviews,
    fetch_audible_catalog_reviews_page, is_audible_podcast_product, normalize_region,
    normalize_review_body, public_http_client, region_tld, resolve_genre_category_id,
    search_catalog_asins, search_catalog_by_genre_name, search_catalog_by_narrator,
    search_catalog_by_series_asin, search_catalog_by_series_name, search_catalog_keywords,
    search_catalog_products, search_catalog_products_ex, search_catalog_products_ex2,
    search_catalog_products_paged, search_catalog_products_rich, search_catalog_storefront,
    CatalogError, CatalogProduct, CatalogRating, CatalogReview, CatalogReviewsPage,
    CatalogReviewsSort,
};
pub use bookclerk_library::decode_html_entities;
pub use enrich::{
    apply_enrichment_to_edition, confidence_percent_to_fraction, enrichment_for_asin,
    enrichment_for_asin_checked, enrichment_from_record, lookup_by_metadata,
    lookup_by_metadata_checked, lookup_by_metadata_with_client, match_edition_to_audible,
    wants_audible_match, AudibleMatch, Enrichment, ScoredMatch, DEFAULT_ENRICH_MIN_CONFIDENCE,
};
pub use error::{EnrichError, Result};
pub use match_score::{
    calculate_match_confidence, canonicalize_isbn, clean_author_for_compares,
    clean_title_for_compares, is_asin_title, is_valid_asin, isbn_exact_match, levenshtein_distance,
    levenshtein_similarity, normalize_isbn, MatchQuery, ScoreInput,
};
pub use providers::{
    asin_identifier, chapter_info_from_layout, isbn_identifier, record_identifier, ChaptersAnswer,
    EditionsAnswer, MetadataAnswer, MetadataProviders, NoMetadataProviders, PassagesAnswer,
    PersonAnswer, ProvidedChapters, ProvidedEditionGroup, ProvidedPassage, ProvidedPerson,
    ProvidedRecord, ProviderCoverage, ProviderFailure, MAX_CHAPTER_DEPTH,
};
