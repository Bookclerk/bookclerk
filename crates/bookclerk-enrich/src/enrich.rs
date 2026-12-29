//! Audible metadata enrichment for non-Audible ownership rows.
//!
//! Matching follows AudioBookshelf: public catalog title/author search, then
//! a metadata-provider lookup of each candidate ASIN (the Audnexus plugin),
//! then confidence scoring (duration / title / author), with ISBN / narrator
//! / subtitle signals when available. No Audible account is required.

use std::time::Duration;

use bookclerk_library::{
    AcquireTitle, EditionAsin, EditionEnrichment, EnrichCandidate, LibraryStore, NewBook, Reporter,
};
use bookclerk_plugin_sdk::http::Client;
use bookclerk_plugin_sdk::{
    CreditRole, IdentifierScheme, MediaKind, MetadataLookupParams, MetadataRecord,
};
use serde::{Deserialize, Serialize};

use crate::error::{EnrichError, Result};
use crate::match_score::{
    calculate_match_confidence, is_asin_title, is_valid_asin, normalize_isbn, MatchQuery,
    ScoreInput,
};
use crate::providers::{asin_identifier, record_identifier, MetadataProviders, ProviderCoverage};
use bookclerk_audible_catalog::{
    normalize_region, public_http_client, search_catalog_asins, search_catalog_keywords,
};

/// Default minimum confidence percent (AudioBookshelf-style 0–100 scale).
pub const DEFAULT_ENRICH_MIN_CONFIDENCE: u8 = 90;

/// Metadata pulled from the Audible catalog and a metadata provider for a confident match.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Enrichment {
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    pub asin: String,
    /// Display title as shown on the storefront or library card.
    pub title: String,
    /// Comma-separated author names when the storefront provides them.
    pub authors: Option<String>,
    /// Comma-separated narrator names when known.
    pub narrators: Option<String>,
    /// Series name when the title belongs to a named series.
    pub series: Option<String>,
    /// Position within the series (e.g. `1`, `1.5`) when known.
    pub series_index: Option<String>,
    /// Audible series ASIN when the catalog associates one.
    pub series_asin: Option<String>,
    /// Audiobook runtime in whole minutes when known.
    pub length_minutes: Option<i64>,
    /// Publisher imprint as reported by the catalog.
    pub publisher: Option<String>,
    /// Optional subtitle when the catalog distinguishes it from the title.
    pub subtitle: Option<String>,
    /// HTTPS URL for cover art when the catalog exposes one.
    pub cover_url: Option<String>,
    /// Canonical ISBN-13 (or ISBN-10 normalized) when published.
    pub isbn: Option<String>,
    /// ISO-8601 / RFC3339 timestamp when known (`releaseDate`).
    pub published_at: Option<String>,
    /// ABS-style genre string (`;`-separated).
    pub categories: Option<String>,
    /// Publisher or storefront synopsis; may be truncated for embeddings.
    pub description: Option<String>,
    /// BCP-47 / storefront language code (`en`, `de`, …) when known.
    pub language: Option<String>,
    /// Match confidence in `[0.0, 1.0]` (omit/`None` for legacy callers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// A scored Audible match candidate.
#[derive(Debug, Clone)]
pub struct ScoredMatch {
    /// Filled metadata fields from the public catalog match.
    pub enrichment: Enrichment,
    /// Match confidence in `[0.0, 1.0]`; higher means a stronger ASIN match.
    pub confidence: f64,
}

/// Look up the best Audible match for the given query metadata.
///
/// Candidate ASINs come from the public Audible catalog search; each one's
/// record comes from the deployed metadata providers. Returns [`None`] when
/// no candidate meets `min_confidence` (0.0–1.0), or when no provider has a
/// record for any candidate.
///
/// # Arguments
///
/// * `providers` - Deployed metadata providers asked for each candidate.
/// * `query` - Title, author, ISBN and runtime of the row to match.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `min_confidence` - Minimum match confidence in `[0.0, 1.0]` to apply enrichment.
///
/// # Returns
///
/// The highest-scoring candidate at or above `min_confidence`.
///
/// # Errors
///
/// Returns an error when the HTTP client cannot be built or a catalog search fails.
pub async fn lookup_by_metadata(
    providers: &dyn MetadataProviders,
    query: &MatchQuery<'_>,
    region: &str,
    min_confidence: f64,
) -> Result<Option<ScoredMatch>> {
    Ok(
        lookup_by_metadata_checked(providers, query, region, min_confidence)
            .await?
            .0,
    )
}

/// [`lookup_by_metadata`], also saying whether every provider answered.
///
/// # Arguments
///
/// * `providers` - Deployed metadata providers asked for each candidate.
/// * `query` - Title, author, ISBN and runtime of the row to match.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `min_confidence` - Minimum match confidence in `[0.0, 1.0]` to apply enrichment.
///
/// # Returns
///
/// The highest-scoring candidate at or above `min_confidence`, and
/// [`ProviderCoverage::Partial`] when a provider call failed for any
/// candidate (that provider may have had a better record).
///
/// # Errors
///
/// Returns an error when the HTTP client cannot be built or a catalog search fails.
pub async fn lookup_by_metadata_checked(
    providers: &dyn MetadataProviders,
    query: &MatchQuery<'_>,
    region: &str,
    min_confidence: f64,
) -> Result<(Option<ScoredMatch>, ProviderCoverage)> {
    let http = public_http_client()?;
    let found = match_by_metadata(&http, providers, query, region, min_confidence).await?;
    Ok((found.best, found.coverage))
}

/// Catalog search + provider lookup against an already-built HTTP client.
///
/// # Arguments
///
/// * `http` - Client for the public Audible catalog search.
/// * `providers` - Deployed metadata providers asked for each candidate.
/// * `query` - Title, author, ISBN and runtime of the row to match.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `min_confidence` - Minimum match confidence in `[0.0, 1.0]` to apply enrichment.
///
/// # Returns
///
/// The highest-scoring candidate at or above `min_confidence`; `None`
/// without any catalog search when no metadata provider is deployed.
///
/// # Errors
///
/// Returns an error when a catalog search fails.
pub async fn lookup_by_metadata_with_client(
    http: &Client,
    providers: &dyn MetadataProviders,
    query: &MatchQuery<'_>,
    region: &str,
    min_confidence: f64,
) -> Result<Option<ScoredMatch>> {
    Ok(
        match_by_metadata(http, providers, query, region, min_confidence)
            .await?
            .best,
    )
}

/// What a catalog search and the lookups of its candidates came to.
struct CatalogMatch {
    /// The best candidate at or above the confidence asked for.
    best: Option<ScoredMatch>,
    /// Whether every provider answered for every candidate.
    coverage: ProviderCoverage,
    /// Whether any provider answered for any candidate; true when there was
    /// no candidate to ask about.
    answered: bool,
    /// Longest wait a failed provider asked for before its next call.
    pause: Option<Duration>,
}

impl CatalogMatch {
    /// No match, and nobody was asked.
    fn nothing_to_ask() -> Self {
        Self {
            best: None,
            coverage: ProviderCoverage::Complete,
            answered: true,
            pause: None,
        }
    }
}

/// Catalog search + provider lookup, with the providers' coverage.
///
/// # Arguments
///
/// * `http` - Client for the public Audible catalog search.
/// * `providers` - Deployed metadata providers asked for each candidate.
/// * `query` - Title, author, ISBN and runtime of the row to match.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `min_confidence` - Minimum match confidence in `[0.0, 1.0]` to apply enrichment.
///
/// # Returns
///
/// The highest-scoring candidate at or above `min_confidence`, and whether
/// every provider answered for every candidate.
///
/// # Errors
///
/// Returns an error when a catalog search fails.
async fn match_by_metadata(
    http: &Client,
    providers: &dyn MetadataProviders,
    query: &MatchQuery<'_>,
    region: &str,
    min_confidence: f64,
) -> Result<CatalogMatch> {
    let title = query.title.trim();
    let isbn_norm = query.isbn.map(normalize_isbn).filter(|s| !s.is_empty());
    if title.is_empty() && isbn_norm.is_none() {
        return Ok(CatalogMatch::nothing_to_ask());
    }
    // Candidates are scored on provider records only, so with no provider
    // deployed no candidate can match: skip the catalog searches.
    if providers.provider_keys().is_empty() {
        return Ok(CatalogMatch::nothing_to_ask());
    }
    let region = normalize_region(region);
    let author_query = query.author.map(primary_author).filter(|s| !s.is_empty());
    let title_is_asin = is_asin_title(title);

    let mut asins = Vec::new();
    if title_is_asin {
        asins.push(title.to_ascii_uppercase());
    } else {
        if !title.is_empty() {
            asins = search_catalog_asins(http, &region, title, author_query.as_deref()).await?;
            // Retry title-only if author-constrained search returned nothing.
            if asins.is_empty() && author_query.is_some() {
                asins = search_catalog_asins(http, &region, title, None).await?;
            }
        }
        // ISBN keyword search surfaces candidates title search may miss. Exact ISBN
        // is scored as a boost later (not an auto-accept — multi-ASIN ISBNs exist).
        if let Some(isbn) = isbn_norm.as_deref() {
            for asin in search_catalog_keywords(http, &region, isbn).await? {
                if !asins.iter().any(|a| a.eq_ignore_ascii_case(&asin)) {
                    asins.push(asin);
                }
            }
        }
    }

    let mut found = CatalogMatch::nothing_to_ask();
    // Only a call that was made can go unanswered.
    found.answered = asins.is_empty();
    for asin in asins {
        // Every provider's audio record for this ASIN is scored, so a
        // sparse first record cannot hide a complete later one. Ebook and
        // print records never describe the Audible edition being matched.
        let answer = records_for_asin(providers, &asin, &region).await;
        found.coverage = found.coverage.and(answer.coverage);
        found.answered |= answer.answered;
        found.pause = found.pause.max(answer.pause);
        let candidates = answer
            .records
            .into_iter()
            .filter(|record| record.media_kind == MediaKind::Audio)
            .filter_map(|record| enrichment_from_record(&record, &asin));
        for enrichment in candidates {
            found.best = better_match(found.best, enrichment, query, min_confidence);
        }
    }
    Ok(found)
}

/// Scores `enrichment` against `query` and keeps it when it clears
/// `min_confidence` and beats `best`.
///
/// # Arguments
///
/// * `best` - The best match so far.
/// * `enrichment` - A candidate record's fields.
/// * `query` - The library row being matched.
/// * `min_confidence` - Lowest accepted confidence (0.0–1.0).
///
/// # Returns
///
/// The better of `best` and the scored candidate.
fn better_match(
    best: Option<ScoredMatch>,
    mut enrichment: Enrichment,
    query: &MatchQuery<'_>,
    min_confidence: f64,
) -> Option<ScoredMatch> {
    let candidate_isbn = enrichment.isbn.clone();
    let score_input = ScoreInput {
        title: enrichment.title.as_str(),
        subtitle: enrichment.subtitle.as_deref(),
        author: enrichment.authors.as_deref(),
        narrator: enrichment.narrators.as_deref(),
        isbn: candidate_isbn.as_deref(),
        duration_minutes: enrichment.length_minutes.map(|n| n as f64),
    };
    let confidence = calculate_match_confidence(&score_input, query);
    enrichment.confidence = Some(confidence);
    if confidence < min_confidence {
        tracing::debug!(
            asin = %enrichment.asin,
            confidence,
            min_confidence,
            isbn_match = crate::match_score::isbn_exact_match(
                query.isbn,
                candidate_isbn.as_deref()
            ),
            "Audible candidate below confidence threshold"
        );
        return best;
    }
    match best {
        Some(prev) if prev.confidence >= confidence => Some(prev),
        _ => Some(ScoredMatch {
            enrichment,
            confidence,
        }),
    }
}

/// Apply a confident Audible catalog match to a held edition.
///
/// The edition records the matched ASIN as its identifier (in the
/// edition's marketplace; an ASIN another edition already holds stays
/// there), its work takes the description, genres and cover it lacks, its
/// expression the language it lacks, and its own cover when it has none.
/// The edition then records `audible` as its enrichment source.
///
/// Each held title of the edition's listings also takes the match: catalog
/// fields win for display metadata
/// (title, contributors, series, ISBN, genres, publish date), an existing
/// `asin` is kept, and a store-native `length_minutes` is kept because
/// Audible runtimes include brand intro/outro that plain Acquire files
/// omit.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `edition_id` - The held edition matched (`editions.id`).
/// * `marketplace` - The marketplace the ASIN was matched in (such as `us`).
/// * `matched` - The catalog match and its confidence.
/// * `led_by` - Whose word the search followed
///   ([`bookclerk_library::EnrichCandidate::led_by`]). After outside word
///   the match is outside word too: it confirms nothing, and changes
///   nothing of a work the library vouches for by the time of a write.
///
/// # Returns
///
/// Whether the edition is marked filled; `false` when the library came to
/// vouch for its work meanwhile, so the next run looks it up again.
///
/// # Errors
///
/// Returns an error when the edition is gone or a store read or write
/// fails.
pub async fn apply_enrichment_to_edition(
    library: &LibraryStore,
    edition_id: &str,
    marketplace: &str,
    matched: &ScoredMatch,
    led_by: Reporter,
) -> Result<bool> {
    let enrichment = &matched.enrichment;
    for title in library.held_titles_of_edition(edition_id).await? {
        merge_into_title(library, &title, enrichment, led_by).await?;
    }
    Ok(library
        .enrich_edition(
            edition_id,
            &EditionEnrichment {
                asin: Some(EditionAsin {
                    value: enrichment.asin.clone(),
                    marketplace: marketplace.to_string(),
                }),
                description: enrichment.description.clone(),
                subjects: None,
                categories: enrichment.categories.clone(),
                cover_url: enrichment.cover_url.clone(),
                language: enrichment.language.clone(),
                source: String::from(AUDIBLE_SOURCE),
                confidence: matched.confidence,
                work_vouched: Some(led_by == Reporter::Library),
            },
        )
        .await?)
}

/// Merges a catalog match onto one held title's listing.
///
/// Preserves `source`, `product_id`, `account_id`, an existing `asin` and
/// a store-native `length_minutes`; catalog fields win for the rest of the
/// display metadata.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `existing` - The held title merged into.
/// * `enrichment` - Catalog fields to merge onto the title.
/// * `led_by` - Whose word led to them.
///
/// # Errors
///
/// Returns an error when a store write fails.
async fn merge_into_title(
    library: &LibraryStore,
    existing: &AcquireTitle,
    enrichment: &Enrichment,
    led_by: Reporter,
) -> Result<()> {
    let title = if enrichment.title.is_empty() {
        existing.title.clone()
    } else {
        enrichment.title.clone()
    };

    let published_at = enrichment
        .published_at
        .as_deref()
        .and_then(parse_release_date)
        .or(existing.published_at);

    let book = NewBook {
        product_id: existing.product_id.clone(),
        plugin_key: existing.plugin_key.clone(),
        source: existing.source.clone(),
        account_id: existing.account_id.clone(),
        asin: existing
            .asin
            .clone()
            .or_else(|| Some(enrichment.asin.clone())),
        isbn: enrichment.isbn.clone().or(existing.isbn.clone()),
        marketplace: existing.marketplace.clone(),
        title,
        authors: enrichment.authors.clone().or(existing.authors.clone()),
        narrators: enrichment.narrators.clone().or(existing.narrators.clone()),
        series: enrichment.series.clone().or(existing.series.clone()),
        series_index: enrichment
            .series_index
            .clone()
            .or(existing.series_index.clone()),
        series_asin: enrichment
            .series_asin
            .clone()
            .or(existing.series_product_id.clone()),
        purchased_at: existing.purchased_at,
        publisher: enrichment.publisher.clone().or(existing.publisher.clone()),
        // Prefer the store-native runtime. Audible catalog length includes
        // Audible pre/post-roll that plain DRM-free files do not have.
        length_minutes: existing.length_minutes.or(enrichment.length_minutes),
        is_abridged: existing.is_abridged,
        content_kind: existing.content_kind.to_string(),
        categories: enrichment
            .categories
            .clone()
            .or(existing.categories.clone()),
        subtitle: enrichment.subtitle.clone().or(existing.subtitle.clone()),
        published_at,
    };

    // Metadata only: enrichment never asserts that the account holds the
    // title, so it cannot bring back a holding a scan removed.
    library.update_book_metadata(&book, led_by).await?;
    Ok(())
}

/// The enrichment source an Audible catalog match records on an edition.
const AUDIBLE_SOURCE: &str = "audible";

/// How the Audible match of one edition ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudibleMatch {
    /// A confident match was recorded on the edition.
    Matched {
        /// Set when a provider asked to be left alone for this long.
        pause: Option<Duration>,
    },
    /// No candidate was sure enough, and every provider answered.
    Unmatched,
    /// No candidate was sure enough, but some provider failed, which might
    /// have known better.
    Unsettled,
    /// The catalog search failed, or every provider did.
    Unanswered,
    /// No candidate was sure enough, and a provider that might have known
    /// better asked to be left alone for this long.
    Paused(Duration),
    /// The library came to vouch for the work after outside word led the
    /// search, so the edition is to be matched again by what the library
    /// says.
    Superseded,
}

/// Whether the Audible match considers `edition`.
///
/// An edition with an ASIN needs no match, which leaves out every edition
/// an Audible listing sells (its scan records the ASIN). One an earlier
/// match marked is not matched again, even when the ASIN it found stayed
/// with another edition. One with neither a title nor an ISBN has nothing
/// to search by.
#[must_use]
pub fn wants_audible_match(edition: &EnrichCandidate) -> bool {
    edition.asin.is_none()
        && edition.enrich_source.as_deref() != Some(AUDIBLE_SOURCE)
        && (!edition.title.trim().is_empty() || edition.isbn.is_some())
}

/// Matches one held edition to the Audible catalog through the deployed
/// metadata providers, and records a confident match on it.
///
/// Source-agnostic: a store's edition and an uploaded one are matched
/// alike, and no Audible account is needed. Uses title, subtitle, author,
/// narrator, ISBN, and running time when present, and searches the
/// marketplace of the edition's first listing.
///
/// # Arguments
///
/// * `library` - Open library store used for writes.
/// * `http` - Client for the public Audible catalog search.
/// * `providers` - Deployed metadata providers asked for each candidate ASIN.
/// * `edition` - The edition, one [`wants_audible_match`] accepts.
/// * `min_confidence_percent` - Minimum match confidence, 0–100 (default
///   [`DEFAULT_ENRICH_MIN_CONFIDENCE`]).
///
/// # Returns
///
/// How the match ended. A failed catalog search is
/// [`AudibleMatch::Unanswered`], not an error.
///
/// # Errors
///
/// Returns an error when a store operation fails.
pub async fn match_edition_to_audible(
    library: &LibraryStore,
    http: &Client,
    providers: &dyn MetadataProviders,
    edition: &EnrichCandidate,
    min_confidence_percent: u8,
) -> Result<AudibleMatch> {
    let min_confidence = confidence_percent_to_fraction(min_confidence_percent);
    // Whole minutes fit an f64 exactly far beyond any real runtime.
    #[allow(clippy::cast_precision_loss)]
    let duration_minutes = edition.duration_minutes.map(|n| n as f64);
    let query = MatchQuery {
        title: edition.title.as_str(),
        subtitle: edition.subtitle.as_deref(),
        author: edition.authors.as_deref(),
        narrator: edition.narrators.as_deref(),
        isbn: edition.isbn.as_deref(),
        duration_minutes,
    };
    let region = edition.marketplace.as_str();
    let found = match match_by_metadata(http, providers, &query, region, min_confidence).await {
        Ok(found) => found,
        Err(err @ EnrichError::Library(_)) => return Err(err),
        Err(err) => {
            tracing::warn!(
                edition_id = %edition.edition_id,
                error = %err,
                "Audible catalog search failed for this edition"
            );
            return Ok(AudibleMatch::Unanswered);
        }
    };
    if let Some(matched) = found.best {
        let filled = apply_enrichment_to_edition(
            library,
            &edition.edition_id,
            region,
            &matched,
            edition.led_by(),
        )
        .await?;
        if !filled {
            return Ok(AudibleMatch::Superseded);
        }
        tracing::info!(
            edition_id = %edition.edition_id,
            title = %edition.title,
            isbn = ?edition.isbn,
            asin = %matched.enrichment.asin,
            confidence = matched.confidence,
            "enriched edition from Audible metadata"
        );
        return Ok(AudibleMatch::Matched { pause: found.pause });
    }
    tracing::debug!(
        edition_id = %edition.edition_id,
        title = %edition.title,
        isbn = ?edition.isbn,
        min_confidence,
        "no Audible metadata match above confidence threshold"
    );
    if let Some(pause) = found.pause {
        return Ok(AudibleMatch::Paused(pause));
    }
    // What outside word asked for says nothing of a work the library vouches
    // for by now.
    if library.superseded(edition).await? {
        return Ok(AudibleMatch::Superseded);
    }
    Ok(match (found.answered, found.coverage) {
        (false, _) => AudibleMatch::Unanswered,
        (true, ProviderCoverage::Complete) => AudibleMatch::Unmatched,
        (true, ProviderCoverage::Partial) => AudibleMatch::Unsettled,
    })
}

/// Convert a 0–100 percent threshold to a 0.0–1.0 fraction.
///
/// # Arguments
///
/// * `percent` - Confidence threshold expressed as 0–100.
///
/// # Returns
///
/// `f64` result.
#[must_use]
pub fn confidence_percent_to_fraction(percent: u8) -> f64 {
    f64::from(percent.min(100)) / 100.0
}

/// Provider metadata for a known ASIN (no confidence scoring).
///
/// Used by Discover / Wishlist / Library detail views to surface description,
/// runtime, publisher, and related fields without requiring a library row.
/// The first provider record that carries a title wins.
///
/// # Arguments
///
/// * `providers` - Deployed metadata providers.
/// * `asin` - Audible / Amazon ASIN.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// The record's fields, or `None` when the ASIN is malformed or no provider
/// has a record. A provider failure is logged and treated as no record.
pub async fn enrichment_for_asin(
    providers: &dyn MetadataProviders,
    asin: &str,
    region: &str,
) -> Option<Enrichment> {
    enrichment_for_asin_checked(providers, asin, region).await.0
}

/// [`enrichment_for_asin`], also saying whether every provider answered.
///
/// # Arguments
///
/// * `providers` - Deployed metadata providers.
/// * `asin` - Audible / Amazon ASIN.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// The record's fields (or `None`), and [`ProviderCoverage::Partial`] when
/// a provider call failed. A malformed ASIN is `None` with complete
/// coverage: no provider is asked and asking again changes nothing.
pub async fn enrichment_for_asin_checked(
    providers: &dyn MetadataProviders,
    asin: &str,
    region: &str,
) -> (Option<Enrichment>, ProviderCoverage) {
    let asin = asin.trim().to_ascii_uppercase();
    if !is_valid_asin(&asin) {
        return (None, ProviderCoverage::Complete);
    }
    let answer = records_for_asin(providers, &asin, region).await;
    let found = answer
        .records
        .iter()
        .find_map(|record| enrichment_from_record(record, &asin));
    (found, answer.coverage)
}

/// What the providers said about one ASIN.
struct AsinAnswer {
    /// Their records, in provider order.
    records: Vec<MetadataRecord>,
    /// Whether every provider answered.
    coverage: ProviderCoverage,
    /// Whether any provider answered.
    answered: bool,
    /// Longest wait a failed provider asked for before its next call.
    pause: Option<Duration>,
}

/// Every provider record for `asin`, in provider order, without those that
/// name a different ASIN.
///
/// A record that names no ASIN is kept: the provider answered a lookup by
/// this ASIN. A record that names another one describes another edition and
/// would store the wrong ASIN on the matched row.
///
/// # Arguments
///
/// * `providers` - Deployed metadata providers.
/// * `asin` - Upper-case ASIN, already validated.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// The matching records, and who answered. A provider failure is logged and
/// contributes none.
async fn records_for_asin(
    providers: &dyn MetadataProviders,
    asin: &str,
    region: &str,
) -> AsinAnswer {
    let region = normalize_region(region);
    let answer = providers
        .lookup(&MetadataLookupParams {
            identifiers: vec![asin_identifier(asin, &region)],
            marketplace: Some(region.clone()),
            limit: Some(1),
            credential: Default::default(),
        })
        .await;
    for failure in &answer.failures {
        tracing::debug!(
            provider = %failure.provider,
            asin = %asin,
            error = %failure.message,
            "metadata provider lookup failed"
        );
    }
    let coverage = answer.coverage();
    let answered = answer.failures.len() < providers.provider_keys().len();
    let pause = answer.failures.iter().filter_map(|f| f.retry_after).max();
    let records = answer
        .records
        .into_iter()
        .map(|provided| provided.record)
        .filter(|record| {
            record_identifier(record, IdentifierScheme::Asin)
                .is_none_or(|named| named.eq_ignore_ascii_case(asin))
        })
        .collect();
    AsinAnswer {
        records,
        coverage,
        answered,
        pause,
    }
}

/// Maps a provider record into enrichment fields.
///
/// # Arguments
///
/// * `record` - The provider's record.
/// * `asin` - ASIN asked for; used when the record does not name one.
///
/// # Returns
///
/// `None` when the record has no title.
#[must_use]
pub fn enrichment_from_record(record: &MetadataRecord, asin: &str) -> Option<Enrichment> {
    let title = non_empty(Some(record.title.as_str()))?;
    let series = record.series_entries.first();
    Some(Enrichment {
        asin: record_identifier(record, IdentifierScheme::Asin)
            .map_or_else(|| asin.to_string(), str::to_string),
        title,
        authors: join_credits(record, CreditRole::Author),
        narrators: join_credits(record, CreditRole::Narrator),
        series: series.and_then(|s| non_empty(Some(s.name.as_str()))),
        series_index: series.and_then(|s| non_empty(s.position.as_deref())),
        series_asin: series.and_then(|s| non_empty(s.store_series_id.as_deref())),
        length_minutes: record.length_minutes.map(i64::from),
        publisher: non_empty(record.publisher.as_deref()),
        subtitle: non_empty(record.subtitle.as_deref()),
        cover_url: non_empty(record.cover_url.as_deref()),
        isbn: record_identifier(record, IdentifierScheme::Isbn).map(str::to_string),
        published_at: non_empty(record.published_at.as_deref()),
        categories: bookclerk_plugin_sdk::genre_labels::genre_labels_text(&record.genres),
        description: non_empty(record.description.as_deref()),
        language: non_empty(record.language.as_deref()),
        confidence: None,
    })
}

/// Trimmed copy of `value`, or `None` when it is absent or blank.
fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Joins the names credited with `role`, in billing order, with `, `.
fn join_credits(record: &MetadataRecord, role: CreditRole) -> Option<String> {
    let names: Vec<&str> = record
        .credits
        .iter()
        .filter(|c| c.role == role)
        .map(|c| c.name.trim())
        .filter(|n| !n.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// Parses RFC 3339 or `YYYY-MM-DD` release dates as UTC midnight; empty/invalid yield `None`.
fn parse_release_date(raw: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&chrono::Utc));
    }
    // Providers sometimes print `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SS.sssZ` variants.
    if let Ok(dt) = chrono::NaiveDate::parse_from_str(raw.get(..10).unwrap_or(raw), "%Y-%m-%d") {
        return dt.and_hms_opt(0, 0, 0).map(|naive| naive.and_utc());
    }
    None
}

/// First author from a comma-separated list (for catalog search query).
fn primary_author(authors: &str) -> String {
    authors
        .split(',')
        .next()
        .unwrap_or(authors)
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        ChaptersAnswer, MetadataAnswer, NoMetadataProviders, ProvidedRecord, ProviderFailure,
    };
    use bookclerk_library::NewBook;
    use bookclerk_plugin_sdk::{Credit, MetadataChaptersParams, MetadataSearchParams, SeriesEntry};

    #[tokio::test]
    async fn enrichment_keeps_libro_runtime_over_audible() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("libro", "user@example.com", "us", None, true, "libro")
            .await
            .unwrap();
        let mut seed = NewBook::minimal("9781234567890", "user@example.com", "us", "Libro Title");
        seed.source = "libro".into();
        seed.plugin_key = "libro".into();
        seed.asin = None;
        seed.isbn = Some("9781234567890".into());
        seed.length_minutes = Some(900);
        let row = store.upsert_book(&seed).await.unwrap();
        let enrichment = Enrichment {
            asin: "B00TEST01".into(),
            title: "Audible Title".into(),
            authors: Some("Ann Author".into()),
            narrators: Some("Ned Narrator".into()),
            series: Some("Foundation".into()),
            series_index: Some("2".into()),
            series_asin: Some("B00SERIES1".into()),
            length_minutes: Some(970),
            publisher: Some("Pub".into()),
            subtitle: Some("A Subtitle".into()),
            cover_url: None,
            isbn: Some("9781234567890".into()),
            published_at: Some("2011-01-15T00:00:00.000Z".into()),
            categories: Some("Science Fiction; Classics".into()),
            description: Some("Blurb".into()),
            language: Some("english".into()),
            confidence: Some(0.95),
        };
        let edition = store
            .edition_of_holding(&row.holding_id)
            .await
            .unwrap()
            .unwrap();
        let matched = ScoredMatch {
            enrichment,
            confidence: 0.95,
        };
        apply_enrichment_to_edition(&store, &edition, "us", &matched, Reporter::Library)
            .await
            .unwrap();
        let updated = store
            .acquire_title_of_holding(&row.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.asin.as_deref(), Some("B00TEST01"));
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        let held = &page.candidates[0];
        assert_eq!(held.edition_id, edition);
        assert_eq!(
            held.asin.as_deref(),
            Some("B00TEST01"),
            "the edition records the ASIN"
        );
        assert_eq!(held.description.as_deref(), Some("Blurb"));
        assert_eq!(held.language.as_deref(), Some("english"));
        assert_eq!(held.enrich_source.as_deref(), Some("audible"));
        assert_eq!(updated.authors.as_deref(), Some("Ann Author"));
        assert_eq!(updated.length_minutes, Some(900), "Libro runtime must win");
        assert_eq!(updated.series.as_deref(), Some("Foundation"));
        assert_eq!(updated.series_index.as_deref(), Some("2"));
        assert_eq!(updated.series_product_id.as_deref(), Some("B00SERIES1"));
        assert_eq!(updated.isbn.as_deref(), Some("9781234567890"));
        assert_eq!(updated.subtitle.as_deref(), Some("A Subtitle"));
        assert_eq!(
            updated.categories.as_deref(),
            Some("Science Fiction; Classics")
        );
        assert!(updated.published_at.is_some());
    }

    #[tokio::test]
    async fn enrichment_preserves_existing_asin() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("libro", "user@example.com", "us", None, true, "libro")
            .await
            .unwrap();
        let mut seed = NewBook::minimal("9781234567890", "user@example.com", "us", "Libro Title");
        seed.source = "libro".into();
        seed.plugin_key = "libro".into();
        seed.asin = Some("B00EXIST01".into());
        seed.length_minutes = Some(900);
        let row = store.upsert_book(&seed).await.unwrap();
        let enrichment = Enrichment {
            asin: "B00NEWASIN".into(),
            title: "Audible Title".into(),
            authors: Some("Ann Author".into()),
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            length_minutes: Some(970),
            publisher: None,
            subtitle: None,
            cover_url: None,
            isbn: None,
            published_at: None,
            categories: None,
            description: None,
            language: None,
            confidence: Some(0.95),
        };
        let edition = store
            .edition_of_holding(&row.holding_id)
            .await
            .unwrap()
            .unwrap();
        let matched = ScoredMatch {
            enrichment,
            confidence: 0.95,
        };
        apply_enrichment_to_edition(&store, &edition, "us", &matched, Reporter::Library)
            .await
            .unwrap();
        let updated = store
            .acquire_title_of_holding(&row.holding_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.asin.as_deref(), Some("B00EXIST01"));
        assert_eq!(updated.title, "Audible Title");
    }

    /// A match is found by what the titles say. On a title only a patron's
    /// branch reported it is that branch's word still, so the library comes
    /// to vouch for nothing by it.
    #[tokio::test]
    async fn a_match_never_confirms_what_only_outside_word_says() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("libro", "patron", "us", None, true, "libro")
            .await
            .unwrap();
        let mut told = NewBook::minimal("MADEUP", "patron", "us", "Made Up");
        told.source = "libro".into();
        told.plugin_key = "libro".into();
        told.asin = None;
        store
            .upsert_reported_title(&told.clone().into(), Reporter::Outside)
            .await
            .unwrap();
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        let candidate = &page.candidates[0];
        let work = candidate.work_id.as_deref().unwrap();
        assert!(!store.work_vouched(work).await.unwrap());
        apply_enrichment_to_edition(
            &store,
            &candidate.edition_id,
            "us",
            &real_match(),
            candidate.led_by(),
        )
        .await
        .unwrap();
        assert!(!store.work_vouched(work).await.unwrap());
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        assert_eq!(page.candidates[0].asin.as_deref(), Some("B00REAL001"));
        assert_eq!(page.candidates[0].description.as_deref(), Some("Blurb"));
    }

    /// The library confirms a title while a match for what a patron's branch
    /// called it is on its way: the match changes nothing then.
    #[tokio::test]
    async fn a_match_that_followed_outside_word_changes_no_confirmed_title() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        for account in ["patron", "library"] {
            store
                .upsert_account("libro", account, "us", None, true, "libro")
                .await
                .unwrap();
        }
        let mut told = NewBook::minimal("P1", "patron", "us", "The Title");
        told.source = "libro".into();
        told.plugin_key = "libro".into();
        told.asin = None;
        store
            .upsert_reported_title(&told.clone().into(), Reporter::Outside)
            .await
            .unwrap();
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        let stale = page.candidates[0].clone();
        told.account_id = "library".into();
        store.upsert_book(&told).await.unwrap();
        let confirmed = store.enrich_candidates_page(None, 10).await.unwrap();
        assert!(confirmed.candidates[0].work_vouched);
        let filled = apply_enrichment_to_edition(
            &store,
            &stale.edition_id,
            "us",
            &real_match(),
            stale.led_by(),
        )
        .await
        .unwrap();
        assert!(!filled);
        let after = store.enrich_candidates_page(None, 10).await.unwrap();
        assert_eq!(after.candidates, confirmed.candidates);
        let title = store
            .held_titles_of_edition(&stale.edition_id)
            .await
            .unwrap();
        assert!(title.iter().all(|t| t.title == "The Title"));
    }

    /// A match for a book the library may hold.
    fn real_match() -> ScoredMatch {
        ScoredMatch {
            enrichment: Enrichment {
                asin: "B00REAL001".into(),
                title: "A Real Book".into(),
                authors: Some("Ann Author".into()),
                narrators: None,
                series: None,
                series_index: None,
                series_asin: None,
                length_minutes: None,
                publisher: None,
                subtitle: None,
                cover_url: Some("https://img.example/real.jpg".into()),
                isbn: None,
                published_at: None,
                categories: None,
                description: Some("Blurb".into()),
                language: Some("en".into()),
                confidence: Some(0.95),
            },
            confidence: 0.95,
        }
    }

    /// Answers each ASIN lookup with the record registered for it.
    struct ByAsin(Vec<(String, MetadataRecord)>);

    #[async_trait::async_trait]
    impl MetadataProviders for ByAsin {
        fn provider_keys(&self) -> Vec<String> {
            vec![String::from("test-provider")]
        }

        async fn lookup(&self, params: &MetadataLookupParams) -> MetadataAnswer {
            let asin = &params.identifiers[0].value;
            MetadataAnswer {
                records: self
                    .0
                    .iter()
                    .filter(|(a, _)| a == asin)
                    .map(|(_, record)| ProvidedRecord {
                        provider: "audnexus".into(),
                        record: record.clone(),
                    })
                    .collect(),
                failures: vec![ProviderFailure {
                    provider: "broken".into(),
                    message: "down".into(),
                    retry_after: None,
                }],
            }
        }

        async fn search(&self, _params: &MetadataSearchParams) -> MetadataAnswer {
            MetadataAnswer::default()
        }

        async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
            ChaptersAnswer::default()
        }
    }

    fn credit(name: &str, role: CreditRole) -> Credit {
        Credit {
            name: name.into(),
            role,
            ..Credit::default()
        }
    }

    fn full_record() -> MetadataRecord {
        MetadataRecord {
            title: "Test Title".into(),
            subtitle: Some("A Subtitle".into()),
            publisher: Some("Pub Co".into()),
            length_minutes: Some(320),
            published_at: Some("2019-12-03T00:00:00.000Z".into()),
            language: Some("english".into()),
            description: Some("A long blurb".into()),
            genres: vec![
                bookclerk_plugin_sdk::GenreLabel::flat("Literature & Fiction"),
                bookclerk_plugin_sdk::GenreLabel::flat("Adventure"),
            ],
            cover_url: Some("https://img.example/cover.jpg".into()),
            identifiers: vec![
                asin_identifier("B00TEST001", "us"),
                crate::providers::isbn_identifier("9781234567890"),
            ],
            credits: vec![
                credit("Ann Author", CreditRole::Author),
                credit("Ned Narrator", CreditRole::Narrator),
                credit(" ", CreditRole::Author),
                credit("Bea Author", CreditRole::Author),
            ],
            series_entries: vec![SeriesEntry {
                name: "Series A".into(),
                position: Some("1".into()),
                store_series_id: Some("B00SER0001".into()),
            }],
            work_kind: bookclerk_plugin_sdk::WorkKind::Book,
            expression_kind: bookclerk_plugin_sdk::ExpressionKind::Narration,
            media_kind: MediaKind::Audio,
            ..MetadataRecord::default()
        }
    }

    #[test]
    fn record_maps_to_enrichment() {
        let e = enrichment_from_record(&full_record(), "B00ASKED01").unwrap();
        assert_eq!(e.asin, "B00TEST001");
        assert_eq!(e.title, "Test Title");
        assert_eq!(e.authors.as_deref(), Some("Ann Author, Bea Author"));
        assert_eq!(e.narrators.as_deref(), Some("Ned Narrator"));
        assert_eq!(e.length_minutes, Some(320));
        assert_eq!(e.series.as_deref(), Some("Series A"));
        assert_eq!(e.series_index.as_deref(), Some("1"));
        assert_eq!(e.series_asin.as_deref(), Some("B00SER0001"));
        assert_eq!(e.publisher.as_deref(), Some("Pub Co"));
        assert_eq!(
            e.categories.as_deref(),
            Some("Literature & Fiction; Adventure")
        );
        assert_eq!(e.description.as_deref(), Some("A long blurb"));
        assert_eq!(e.language.as_deref(), Some("english"));
        assert_eq!(
            e.cover_url.as_deref(),
            Some("https://img.example/cover.jpg")
        );
        assert_eq!(e.isbn.as_deref(), Some("9781234567890"));
        assert_eq!(e.confidence, None);
    }

    #[test]
    fn sparse_record_falls_back_to_the_asked_asin() {
        let record = MetadataRecord {
            title: " Bare ".into(),
            subtitle: Some("  ".into()),
            ..MetadataRecord::default()
        };
        let e = enrichment_from_record(&record, "B00ASKED01").unwrap();
        assert_eq!(e.asin, "B00ASKED01");
        assert_eq!(e.title, "Bare");
        assert_eq!(e.subtitle, None);
        assert_eq!(e.authors, None);
        assert_eq!(e.series, None);
        assert!(enrichment_from_record(&MetadataRecord::default(), "B00ASKED01").is_none());
    }

    #[tokio::test]
    async fn asin_lookup_uses_the_first_titled_record() {
        let untitled = MetadataRecord::default();
        let providers = ByAsin(vec![
            ("B00TEST001".into(), untitled),
            ("B00TEST001".into(), full_record()),
        ]);
        let e = enrichment_for_asin(&providers, " b00test001 ", "us")
            .await
            .unwrap();
        assert_eq!(e.title, "Test Title");
        assert!(enrichment_for_asin(&providers, "B00OTHER01", "us")
            .await
            .is_none());
        assert!(enrichment_for_asin(&providers, "not an asin", "us")
            .await
            .is_none());
        assert!(
            enrichment_for_asin(&NoMetadataProviders, "B00TEST001", "us")
                .await
                .is_none()
        );
    }

    /// A failed provider makes the coverage partial even when another
    /// provider answered; no failure, or a malformed ASIN no provider is
    /// asked about, is complete.
    #[tokio::test]
    async fn the_checked_lookups_report_provider_coverage() {
        let providers = ByAsin(vec![("B00TEST001".into(), full_record())]);
        let (found, coverage) = enrichment_for_asin_checked(&providers, "B00TEST001", "us").await;
        assert!(found.is_some());
        assert_eq!(coverage, ProviderCoverage::Partial, "the broken provider");
        assert_eq!(
            enrichment_for_asin_checked(&NoMetadataProviders, "B00TEST001", "us").await,
            (None, ProviderCoverage::Complete)
        );
        assert_eq!(
            enrichment_for_asin_checked(&providers, "not an asin", "us").await,
            (None, ProviderCoverage::Complete)
        );

        // An ASIN-shaped title is looked up without a catalog search.
        let query = MatchQuery {
            title: "B00TEST001",
            subtitle: None,
            author: None,
            narrator: None,
            isbn: None,
            duration_minutes: None,
        };
        let (matched, coverage) = lookup_by_metadata_checked(&providers, &query, "us", 0.0)
            .await
            .unwrap();
        assert!(matched.is_some());
        assert_eq!(coverage, ProviderCoverage::Partial);
        let (none, coverage) = lookup_by_metadata_checked(&NoMetadataProviders, &query, "us", 0.0)
            .await
            .unwrap();
        assert!(none.is_none());
        assert_eq!(coverage, ProviderCoverage::Complete);
    }

    #[tokio::test]
    async fn asin_titles_are_scored_without_catalog_search() {
        let providers = ByAsin(vec![("B00TEST001".into(), full_record())]);
        let http = public_http_client().unwrap();
        let query = MatchQuery {
            title: "B00TEST001",
            subtitle: None,
            author: Some("Ann Author"),
            narrator: None,
            isbn: None,
            duration_minutes: Some(320.0),
        };
        let matched = lookup_by_metadata_with_client(&http, &providers, &query, "us", 0.0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(matched.enrichment.asin, "B00TEST001");
        assert_eq!(matched.enrichment.confidence, Some(matched.confidence));
        let none = lookup_by_metadata_with_client(&http, &providers, &query, "us", 1.01)
            .await
            .unwrap();
        assert!(none.is_none(), "nothing reaches a confidence above 1");
        let blank = MatchQuery {
            title: "  ",
            subtitle: None,
            author: None,
            narrator: None,
            isbn: None,
            duration_minutes: None,
        };
        assert!(
            lookup_by_metadata_with_client(&http, &providers, &blank, "us", 0.0)
                .await
                .unwrap()
                .is_none()
        );
    }

    /// Matches every held edition that wants it, and counts the matches.
    async fn match_all(
        store: &LibraryStore,
        providers: &dyn MetadataProviders,
        min_confidence: u8,
    ) -> Result<usize> {
        let http = public_http_client()?;
        let mut matched = 0;
        for edition in store.enrich_candidates_page(None, 100).await?.candidates {
            if wants_audible_match(&edition) {
                let found =
                    match_edition_to_audible(store, &http, providers, &edition, min_confidence)
                        .await?;
                matched += usize::from(matches!(found, AudibleMatch::Matched { .. }));
            }
        }
        Ok(matched)
    }

    #[tokio::test]
    async fn held_editions_without_an_asin_are_matched() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("libro", "acct", "us", None, true, "libro")
            .await
            .unwrap();
        // An ASIN-shaped title is scored without a catalog search.
        let mut uuids = Vec::new();
        for (product, title, asin) in [
            ("9781111111111", "B00TEST001", None),
            ("9782222222222", "B00NONE001", None),
            ("9783333333333", "Already Matched", Some("B00EXIST01")),
            ("9784444444444", "B00TEST001", None),
        ] {
            let mut book = NewBook::minimal(product, "acct", "us", title);
            book.plugin_key = "libro".into();
            book.source = "libro".into();
            book.asin = asin.map(str::to_string);
            book.authors = Some("Ann Author".into());
            book.length_minutes = Some(320);
            uuids.push(store.upsert_book(&book).await.unwrap().holding_id);
        }
        let providers = ByAsin(vec![("B00TEST001".into(), full_record())]);
        let matched = match_all(&store, &providers, 0).await.unwrap();
        assert_eq!(matched, 2, "only the editions with a provider record");
        let marked = |holding: &str| {
            let store = &store;
            let holding = holding.to_owned();
            async move {
                let edition = store.edition_of_holding(&holding).await.unwrap().unwrap();
                store
                    .enrich_candidates_page(None, 10)
                    .await
                    .unwrap()
                    .candidates
                    .into_iter()
                    .find(|c| c.edition_id == edition)
                    .unwrap()
                    .enrich_source
            }
        };
        assert_eq!(marked(&uuids[0]).await.as_deref(), Some("audible"));
        assert_eq!(marked(&uuids[1]).await, None);
        assert_eq!(
            marked(&uuids[2]).await,
            None,
            "an edition with an ASIN is skipped"
        );
        // The last edition matched the same ASIN, which stays with the
        // first; both are marked, so a later scan matches neither again.
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        let with_asin = page
            .candidates
            .iter()
            .filter(|c| c.asin.as_deref() == Some("B00TEST001"))
            .count();
        assert_eq!(with_asin, 1, "the ASIN stays with one edition");
        assert_eq!(match_all(&store, &providers, 0).await.unwrap(), 0);
    }

    /// A book a patron uploaded is held by the patron, not by a store
    /// account; the match considers it like any other held edition.
    #[tokio::test]
    async fn an_uploaded_book_is_matched() {
        use bookclerk_resolve as resolve;
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let owner = store
            .create_user(bookclerk_library::UserRole::Owner, Some("Olu"), None)
            .await
            .unwrap();
        // An ASIN-shaped title is scored without a catalog search.
        let draft = resolve::ListingDraft {
            reported_by: resolve::Reporter::Library,
            plugin_key: "core.import".into(),
            marketplace: None,
            product_id: "0123456789abcdef0123456789abcdef".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: None,
            abridgement: Some(resolve::Abridgement::Unknown),
            title: "B00TEST001".into(),
            subtitle: None,
            published_at: None,
            duration_minutes: Some(320),
            categories: None,
            identifiers: Vec::new(),
            credits: Vec::new(),
            series: Vec::new(),
            parent_product_id: None,
            store_ids: Vec::new(),
        };
        let plan = store
            .record_listing(
                &resolve::Listing::from_draft(&draft).unwrap(),
                &resolve::HoldingDraft {
                    holder: resolve::Holder::Patron(owner.id),
                    entitlement: resolve::Entitlement::Own,
                    access: Some(resolve::HoldingAccess::Available),
                    purchased_at: None,
                },
            )
            .await
            .unwrap();
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        assert_eq!(page.candidates.len(), 1);
        assert_eq!(page.candidates[0].duration_minutes, Some(320));
        let providers = ByAsin(vec![("B00TEST001".into(), full_record())]);
        let matched = match_all(&store, &providers, 90).await.unwrap();
        assert_eq!(matched, 1);
        let page = store.enrich_candidates_page(None, 10).await.unwrap();
        assert_eq!(page.candidates[0].edition_id, plan.listing.edition_id);
        assert_eq!(page.candidates[0].asin.as_deref(), Some("B00TEST001"));
    }

    #[test]
    fn release_dates_parse_both_shapes() {
        assert!(parse_release_date("2019-12-03T00:00:00.000Z").is_some());
        assert!(parse_release_date("2019-12-03").is_some());
        assert!(parse_release_date("  ").is_none());
        assert!(parse_release_date("soon").is_none());
    }

    #[test]
    fn confidence_percent_conversion() {
        assert!((confidence_percent_to_fraction(90) - 0.9).abs() < f64::EPSILON);
        assert!((confidence_percent_to_fraction(100) - 1.0).abs() < f64::EPSILON);
    }

    #[tokio::test]
    #[ignore = "network: public Audible catalog; needs a provider that answers ASINs"]
    async fn live_forward_the_foundation_matches_above_90() {
        let query = MatchQuery {
            title: "Forward the Foundation",
            subtitle: None,
            author: Some("Isaac Asimov"),
            narrator: Some("Larry McKeever"),
            isbn: Some("9780307970626"),
            duration_minutes: Some(970.0),
        };
        // A provider that knows the book under whichever ASIN the catalog
        // search offers, so the scoring itself is what is tested.
        let record = MetadataRecord {
            title: "Forward the Foundation".into(),
            length_minutes: Some(970),
            identifiers: vec![crate::providers::isbn_identifier("9780307970626")],
            credits: vec![
                credit("Isaac Asimov", CreditRole::Author),
                credit("Larry McKeever", CreditRole::Narrator),
            ],
            ..MetadataRecord::default()
        };
        let matched = lookup_by_metadata(&EveryAsin(record), &query, "us", 0.90)
            .await
            .expect("lookup")
            .expect("a match above 0.90");
        assert!(matched.confidence >= 0.90, "{}", matched.confidence);
        assert!(is_valid_asin(&matched.enrichment.asin));
    }

    /// With no provider deployed no candidate could be scored, so the
    /// match answers `None` without searching the catalog (a search would
    /// fail offline, or reach the lookup, which panics here).
    #[tokio::test]
    async fn no_provider_skips_the_catalog_search() {
        struct NoneDeployed;

        #[async_trait::async_trait]
        impl MetadataProviders for NoneDeployed {
            fn provider_keys(&self) -> Vec<String> {
                Vec::new()
            }

            async fn lookup(&self, _params: &MetadataLookupParams) -> MetadataAnswer {
                panic!("no provider is deployed, so none is asked")
            }

            async fn search(
                &self,
                _params: &bookclerk_plugin_sdk::MetadataSearchParams,
            ) -> MetadataAnswer {
                panic!("no provider is deployed, so none is asked")
            }

            async fn chapters(
                &self,
                _params: &bookclerk_plugin_sdk::MetadataChaptersParams,
            ) -> crate::ChaptersAnswer {
                panic!("no provider is deployed, so none is asked")
            }
        }

        let query = MatchQuery {
            title: "A Title The Catalog Would Be Searched For",
            subtitle: None,
            author: Some("Ann Author"),
            narrator: None,
            isbn: Some("9780441172719"),
            duration_minutes: None,
        };
        let matched = lookup_by_metadata(&NoneDeployed, &query, "us", 0.5)
            .await
            .expect("no search, so no search error");
        assert!(matched.is_none());
    }

    /// Answers every ASIN lookup with one record, under the asked ASIN.
    struct EveryAsin(MetadataRecord);

    #[async_trait::async_trait]
    impl MetadataProviders for EveryAsin {
        fn provider_keys(&self) -> Vec<String> {
            vec![String::from("test-provider")]
        }

        async fn lookup(&self, _params: &MetadataLookupParams) -> MetadataAnswer {
            MetadataAnswer {
                records: vec![ProvidedRecord {
                    provider: "fake".into(),
                    record: self.0.clone(),
                }],
                failures: Vec::new(),
            }
        }

        async fn search(&self, _params: &MetadataSearchParams) -> MetadataAnswer {
            MetadataAnswer::default()
        }

        async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
            ChaptersAnswer::default()
        }
    }

    #[tokio::test]
    async fn asin_matching_skips_other_asins_and_non_audiobooks_and_scores_every_record() {
        let http = public_http_client().unwrap();
        let query = MatchQuery {
            title: "B00TEST001",
            subtitle: None,
            author: Some("Ann Author"),
            narrator: Some("Ned Narrator"),
            isbn: None,
            duration_minutes: Some(320.0),
        };
        let mut other_asin = full_record();
        other_asin.identifiers = vec![asin_identifier("B00OTHER01", "us")];
        let mut ebook = full_record();
        ebook.media_kind = MediaKind::Ebook;
        for refused in [other_asin.clone(), ebook] {
            let providers = ByAsin(vec![("B00TEST001".into(), refused)]);
            assert!(
                lookup_by_metadata_with_client(&http, &providers, &query, "us", 0.0)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            enrichment_for_asin(
                &ByAsin(vec![("B00TEST001".into(), other_asin)]),
                "B00TEST001",
                "us"
            )
            .await
            .is_none(),
            "Discover ignores a record for another ASIN too"
        );

        // A sparse first record does not hide a complete later one.
        let sparse = MetadataRecord {
            title: "Unrelated".into(),
            ..MetadataRecord::default()
        };
        let providers = ByAsin(vec![
            ("B00TEST001".into(), sparse),
            ("B00TEST001".into(), full_record()),
        ]);
        let matched = lookup_by_metadata_with_client(&http, &providers, &query, "us", 0.0)
            .await
            .unwrap()
            .expect("a record matches");
        let full_only = ByAsin(vec![("B00TEST001".into(), full_record())]);
        let full = lookup_by_metadata_with_client(&http, &full_only, &query, "us", 0.0)
            .await
            .unwrap()
            .expect("the complete record matches");
        assert!(
            matched.confidence >= full.confidence,
            "{} < {}",
            matched.confidence,
            full.confidence
        );
    }
}
