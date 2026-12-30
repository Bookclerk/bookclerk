//! Source-agnostic metadata enrichment.
//!
//! Finds the Amazon ASIN of library rows that lack one through the installed
//! plugins that know ASINs: storefronts that look books up by ASIN and
//! metadata providers (AudioBookshelf-style confidence scoring). Intended for
//! uploads and for every store that sells under its own ids.
//!
//! A confident match stores the ASIN and the matched record's fields on the
//! row; acquire then overlays the provider's chapter layout (and related
//! tags) onto the plain audio. With no such plugin installed nothing is
//! matched, and those books get no chapters by ASIN.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]

mod enrich;
/// Enrichment error type and [`Result`] alias for catalog lookups.
mod error;
mod match_score;
mod providers;

pub use bookclerk_library::decode_html_entities;
pub use bookclerk_storefront::{normalize_region, region_tld};
pub use enrich::{
    apply_enrichment_to_edition, asin_stores, confidence_percent_to_fraction, enrichment_for_asin,
    enrichment_for_asin_checked, enrichment_from_record, lookup_by_metadata, match_edition,
    wants_edition_match, EditionMatch, Enrichment, ScoredMatch, DEFAULT_ENRICH_MIN_CONFIDENCE,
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
