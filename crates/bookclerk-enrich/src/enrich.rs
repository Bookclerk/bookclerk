//! Finds the Amazon ASIN of books other stores sold, or patrons uploaded.
//!
//! The core knows no store's catalog. It asks the installed plugins that know
//! ASINs: storefronts that look books up by one
//! ([`bookclerk_source::ContentSource::answers_catalog_detail_by_asin`]) and
//! the metadata providers. What they name is scored the AudioBookshelf way
//! (duration / title / author), with ISBN / narrator / subtitle signals when
//! available. No store account is required.

use std::sync::Arc;
use std::time::Duration;

use bookclerk_library::{
    AcquireTitle, EditionAsin, EditionEnrichment, EnrichCandidate, LibraryStore, NewBook, Reporter,
};
use bookclerk_plugin_sdk::{
    Credit, CreditRole, Identifier, IdentifierScheme, MediaKind, MetadataEditionsParams,
    MetadataLookupParams, MetadataRecord, MetadataSearchParams,
};
use bookclerk_source::{CatalogHit, CatalogSearchOpts, ContentSource, SourceError, SourceRegistry};
use bookclerk_storefront::normalize_region;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::match_score::{
    calculate_match_confidence, is_asin_title, is_valid_asin, normalize_isbn, MatchQuery,
    ScoreInput,
};
use crate::providers::{
    asin_identifier, isbn_identifier, record_identifier, MetadataProviders, ProviderCoverage,
    ProviderFailure,
};

/// Books one search for a title is asked for.
const SEARCH_LIMIT: usize = 10;

/// [`SEARCH_LIMIT`] as the provider calls take it.
const PROVIDER_LIMIT: u32 = 10;

/// How long a store that asked to be left alone, without saying how long, is.
const STORE_PAUSE: Duration = Duration::from_secs(60);

/// Default minimum confidence percent (AudioBookshelf-style 0–100 scale).
pub const DEFAULT_ENRICH_MIN_CONFIDENCE: u8 = 90;

/// What a store or a metadata provider says about the audiobook an ASIN names.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Enrichment {
    /// The Amazon ASIN.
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
    /// The series' own ASIN when the record names one.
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

/// A scored match candidate.
#[derive(Debug, Clone)]
pub struct ScoredMatch {
    /// The metadata of the matched record.
    pub enrichment: Enrichment,
    /// Match confidence in `[0.0, 1.0]`; higher means a stronger ASIN match.
    pub confidence: f64,
}

/// The registered storefronts that look books up by ASIN, one per plugin,
/// in plugin order.
#[must_use]
pub fn asin_stores(sources: &SourceRegistry) -> Vec<Arc<dyn ContentSource>> {
    sources
        .routed()
        .into_iter()
        .filter(|store| store.answers_catalog_detail_by_asin())
        .collect()
}

/// Finds the book a title, author, ISBN and running time describe.
///
/// # Arguments
///
/// * `stores` - Storefronts that know ASINs ([`asin_stores`]).
/// * `providers` - Deployed metadata providers.
/// * `query` - Title, author, ISBN and runtime of the row to match.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `min_confidence` - Lowest accepted confidence in `[0.0, 1.0]`.
///
/// # Returns
///
/// The highest-scoring candidate at or above `min_confidence`, and
/// [`ProviderCoverage::Partial`] when a store or provider call failed (that
/// plugin may have known a better one).
pub async fn lookup_by_metadata(
    stores: &[Arc<dyn ContentSource>],
    providers: &dyn MetadataProviders,
    query: &MatchQuery<'_>,
    region: &str,
    min_confidence: f64,
) -> (Option<ScoredMatch>, ProviderCoverage) {
    let found = match_by_metadata(stores, providers, query, region, min_confidence).await;
    (found.best, found.coverage)
}

/// What the plugins asked about one book came to.
struct MatchAnswer {
    /// The best candidate at or above the confidence asked for.
    best: Option<ScoredMatch>,
    /// Whether every plugin answered every ask.
    coverage: ProviderCoverage,
    /// Whether any plugin answered any ask; true when nobody was asked.
    answered: bool,
    /// Longest wait a failed plugin asked for before its next call.
    pause: Option<Duration>,
}

/// Asks the plugins for ASINs, the likeliest first, until one is sure
/// enough.
///
/// An ASIN in place of the title is looked up as it is. Otherwise the stores
/// are searched for the title; then the providers are asked about the ISBN;
/// and when nobody has named any ASIN by then, the providers are searched
/// for the title. A step runs only while no candidate cleared
/// `min_confidence` and nobody asked for a pause.
///
/// # Arguments
///
/// * `stores` - Storefronts that know ASINs.
/// * `providers` - Deployed metadata providers.
/// * `query` - Title, author, ISBN and runtime of the row to match.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `min_confidence` - Lowest accepted confidence in `[0.0, 1.0]`.
///
/// # Returns
///
/// The highest-scoring candidate of the last step, and who answered.
async fn match_by_metadata(
    stores: &[Arc<dyn ContentSource>],
    providers: &dyn MetadataProviders,
    query: &MatchQuery<'_>,
    region: &str,
    min_confidence: f64,
) -> MatchAnswer {
    let title = query.title.trim();
    let isbn = query.isbn.map(normalize_isbn).filter(|s| !s.is_empty());
    let mut search = AsinSearch {
        stores,
        providers,
        provider_count: providers.provider_keys().len(),
        region: normalize_region(region),
        query,
        min_confidence,
        named: Vec::new(),
        judged: 0,
        best: None,
        coverage: ProviderCoverage::Complete,
        asked: false,
        answered: false,
        pause: None,
    };
    if is_asin_title(title) {
        search.name(&title.to_ascii_uppercase(), None);
        search.judge().await;
        return search.finish();
    }
    search.search_stores(title, isbn.as_deref()).await;
    search.judge().await;
    if let Some(isbn) = isbn.as_deref().filter(|_| search.open()) {
        search.ask_providers_about(isbn).await;
        search.judge().await;
    }
    if !title.is_empty() && search.named.is_empty() && search.open() {
        search.search_providers(title).await;
        search.judge().await;
    }
    search.finish()
}

/// An ASIN some plugin named, with what it said about the book.
struct NamedAsin {
    /// Upper-case ASIN of the searched marketplace.
    asin: String,
    /// Each naming record, in the order they came; empty for an ASIN nobody
    /// has described yet.
    said: Vec<Enrichment>,
}

/// One book's search for its ASIN, over the plugins that know ASINs.
struct AsinSearch<'a> {
    /// Storefronts that know ASINs.
    stores: &'a [Arc<dyn ContentSource>],
    /// Deployed metadata providers.
    providers: &'a dyn MetadataProviders,
    /// How many providers are deployed.
    provider_count: usize,
    /// Marketplace searched, normalized.
    region: String,
    /// The book looked for.
    query: &'a MatchQuery<'a>,
    /// Lowest accepted confidence.
    min_confidence: f64,
    /// Every ASIN named so far.
    named: Vec<NamedAsin>,
    /// How many of [`Self::named`], from the first, were scored already.
    judged: usize,
    /// The best candidate at or above [`Self::min_confidence`].
    best: Option<ScoredMatch>,
    /// Whether every ask was answered.
    coverage: ProviderCoverage,
    /// Whether anybody was asked.
    asked: bool,
    /// Whether anybody answered.
    answered: bool,
    /// Longest wait a failed plugin asked for.
    pause: Option<Duration>,
}

impl AsinSearch<'_> {
    /// Whether another step may find what the earlier ones did not.
    fn open(&self) -> bool {
        self.best.is_none() && self.pause.is_none()
    }

    /// What the search came to.
    fn finish(self) -> MatchAnswer {
        MatchAnswer {
            best: self.best,
            coverage: self.coverage,
            answered: self.answered || !self.asked,
            pause: self.pause,
        }
    }

    /// Adds `asin`, with what the record that named it says. An ASIN already
    /// scored is not taken up again.
    fn name(&mut self, asin: &str, said: Option<Enrichment>) {
        let known = self.named.iter().position(|n| n.asin == asin);
        match known {
            Some(at) if at < self.judged => {}
            Some(at) => self.named[at].said.extend(said),
            None => self.named.push(NamedAsin {
                asin: asin.to_owned(),
                said: said.into_iter().collect(),
            }),
        }
    }

    /// Adds the ASINs of a store's audiobooks.
    fn name_hits(&mut self, hits: &[CatalogHit]) {
        for hit in hits.iter().filter(|hit| hit.media_kind == MediaKind::Audio) {
            for asin in asins_in(&hit.identifiers, &self.region) {
                self.name(&asin, enrichment_from_hit(hit, &asin));
            }
        }
    }

    /// Adds the ASINs of a provider's audiobook records. Ebook and print
    /// records never describe the audiobook looked for.
    fn name_records<'r>(&mut self, records: impl IntoIterator<Item = &'r MetadataRecord>) {
        for record in records {
            if record.media_kind != MediaKind::Audio {
                continue;
            }
            for asin in asins_in(&record.identifiers, &self.region) {
                self.name(&asin, described(record, &asin));
            }
        }
    }

    /// Notes who answered one ask of every provider.
    fn note_providers(&mut self, failures: &[ProviderFailure]) {
        if self.provider_count == 0 {
            return;
        }
        self.asked = true;
        self.answered |= failures.len() < self.provider_count;
        if !failures.is_empty() {
            self.coverage = ProviderCoverage::Partial;
        }
        self.pause = self
            .pause
            .max(failures.iter().filter_map(|f| f.retry_after).max());
        for failure in failures {
            tracing::debug!(
                provider = %failure.provider,
                error = %failure.message,
                "metadata provider failed while an ASIN was looked for"
            );
        }
    }

    /// Notes how one ask of `store` ended, and hands on its answer.
    fn note_store<T>(
        &mut self,
        store: &Arc<dyn ContentSource>,
        answer: bookclerk_source::Result<T>,
    ) -> Option<T> {
        self.asked = true;
        match answer {
            Ok(answer) => {
                self.answered = true;
                Some(answer)
            }
            Err(err) => {
                tracing::debug!(
                    store = %store.id(),
                    error = %err,
                    "store failed while an ASIN was looked for"
                );
                self.coverage = ProviderCoverage::Partial;
                if let SourceError::RateLimited(wait) = err {
                    self.pause = self.pause.max(Some(wait.unwrap_or(STORE_PAUSE)));
                }
                None
            }
        }
    }

    /// Searches each store for `title`, by its author first, and for `isbn`,
    /// which can bring up a book the title does not. A shared ISBN alone
    /// proves nothing: one can name several ASINs, so it only raises a
    /// candidate's score.
    async fn search_stores(&mut self, title: &str, isbn: Option<&str>) {
        let author = self
            .query
            .author
            .map(primary_author)
            .filter(|a| !a.is_empty());
        for store in self.stores {
            let mut texts = Vec::new();
            if !title.is_empty() {
                texts.extend(author.as_deref().map(|author| format!("{title} {author}")));
                texts.push(title.to_owned());
            }
            for text in texts {
                let hits = self.search_store(store, text).await;
                // A search with nothing to show may have been too narrow.
                if hits.is_none_or(|hits| hits > 0) {
                    break;
                }
            }
            if let Some(isbn) = isbn {
                self.search_store(store, isbn.to_owned()).await;
            }
        }
    }

    /// Searches `store` for `text`, and returns how many books it showed;
    /// `None` when it did not answer.
    async fn search_store(
        &mut self,
        store: &Arc<dyn ContentSource>,
        text: String,
    ) -> Option<usize> {
        let opts = CatalogSearchOpts {
            query: text,
            region: self.region.clone(),
            limit: SEARCH_LIMIT,
            ..CatalogSearchOpts::default()
        };
        let answer = store.search_catalog(&opts).await;
        let hits = self.note_store(store, answer)?;
        self.name_hits(&hits);
        Some(hits.len())
    }

    /// Asks the providers which audiobooks carry `isbn`, and which other
    /// audiobooks its work has.
    async fn ask_providers_about(&mut self, isbn: &str) {
        if self.provider_count == 0 {
            return;
        }
        let answer = self
            .providers
            .lookup(&MetadataLookupParams {
                identifiers: vec![isbn_identifier(isbn)],
                marketplace: Some(self.region.clone()),
                limit: Some(PROVIDER_LIMIT),
                credential: Default::default(),
            })
            .await;
        self.note_providers(&answer.failures);
        self.name_records(answer.records.iter().map(|r| &r.record));
        if self.pause.is_some() {
            return;
        }
        let answer = self
            .providers
            .editions(&MetadataEditionsParams {
                identifiers: vec![isbn_identifier(isbn)],
                media_kinds: vec![MediaKind::Audio],
                credential: Default::default(),
            })
            .await;
        self.note_providers(&answer.failures);
        self.name_records(answer.groups.iter().flat_map(|g| &g.group.editions));
    }

    /// Searches the providers for `title`.
    async fn search_providers(&mut self, title: &str) {
        if self.provider_count == 0 {
            return;
        }
        let answer = self
            .providers
            .search(&MetadataSearchParams {
                title: title.to_owned(),
                author: self
                    .query
                    .author
                    .map(primary_author)
                    .filter(|a| !a.is_empty()),
                language: None,
                marketplace: Some(self.region.clone()),
                limit: Some(PROVIDER_LIMIT),
                credential: Default::default(),
            })
            .await;
        self.note_providers(&answer.failures);
        self.name_records(answer.records.iter().map(|r| &r.record));
    }

    /// Scores the ASINs named since the last call, and keeps the best.
    ///
    /// Every provider's record is scored, so a sparse first one cannot hide
    /// a complete later one, and before what named the ASIN, so that of two
    /// equals the provider's, which describes the book in full, is kept.
    async fn judge(&mut self) {
        while let Some(named) = self.named.get_mut(self.judged) {
            let asin = named.asin.clone();
            let said = std::mem::take(&mut named.said);
            self.judged += 1;
            if !said.is_empty() && said.iter().all(|s| self.settled_against(s)) {
                continue;
            }
            let mut found = Vec::new();
            if self.provider_count > 0 {
                let answer = records_for_asin(self.providers, &asin, &self.region).await;
                self.note_providers(&answer.failures);
                let audio = answer.records.iter();
                let audio = audio.filter(|record| record.media_kind == MediaKind::Audio);
                found.extend(audio.filter_map(|record| enrichment_from_record(record, &asin)));
            }
            if found.is_empty() && said.is_empty() {
                for store in self.stores {
                    let answer = store.catalog_detail_by_asin(&asin, &self.region).await;
                    let hit = self.note_store(store, answer).flatten();
                    let hit = hit.filter(|hit| hit.media_kind == MediaKind::Audio);
                    found.extend(hit.and_then(|hit| enrichment_from_hit(&hit, &asin)));
                }
            }
            for enrichment in found.into_iter().chain(said) {
                let best = self.best.take();
                self.best = better_match(best, enrichment, self.query, self.min_confidence);
            }
        }
    }

    /// Whether what a plugin said about a book rules it out for good: it
    /// names all the score goes by, so no provider's record of the same book
    /// would score better, and asking for one is saved.
    fn settled_against(&self, said: &Enrichment) -> bool {
        said.authors.is_some()
            && said.length_minutes.is_some()
            && confidence_in(said, self.query) < self.min_confidence
    }
}

/// The valid ASINs among `identifiers` that name a book in `region`, in
/// their order. One without a marketplace counts for every one.
fn asins_in(identifiers: &[Identifier], region: &str) -> Vec<String> {
    identifiers
        .iter()
        .filter(|id| id.scheme == IdentifierScheme::Asin && is_valid_asin(&id.value))
        .filter(|id| {
            id.marketplace
                .as_deref()
                .is_none_or(|market| normalize_region(market) == region)
        })
        .map(|id| id.value.trim().to_ascii_uppercase())
        .collect()
}

/// [`enrichment_from_record`] under `asin`, which may be any of the ones the
/// record names.
fn described(record: &MetadataRecord, asin: &str) -> Option<Enrichment> {
    enrichment_from_record(record, asin).map(|said| Enrichment {
        asin: asin.to_owned(),
        ..said
    })
}

/// How well `enrichment` describes the book of `query`, in `[0.0, 1.0]`.
fn confidence_in(enrichment: &Enrichment, query: &MatchQuery<'_>) -> f64 {
    let input = ScoreInput {
        title: enrichment.title.as_str(),
        subtitle: enrichment.subtitle.as_deref(),
        author: enrichment.authors.as_deref(),
        narrator: enrichment.narrators.as_deref(),
        isbn: enrichment.isbn.as_deref(),
        duration_minutes: enrichment.length_minutes.map(|n| n as f64),
    };
    calculate_match_confidence(&input, query)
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
    let confidence = confidence_in(&enrichment, query);
    enrichment.confidence = Some(confidence);
    if confidence < min_confidence {
        tracing::debug!(
            asin = %enrichment.asin,
            confidence,
            min_confidence,
            isbn_match = crate::match_score::isbn_exact_match(
                query.isbn,
                enrichment.isbn.as_deref()
            ),
            "candidate below confidence threshold"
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

/// Apply a confident match to a held edition.
///
/// The edition records the matched ASIN as its identifier (in the
/// edition's marketplace; an ASIN another edition already holds stays
/// there), its work takes the description, genres and cover it lacks, its
/// expression the language it lacks, and its own cover when it has none.
/// The edition then records `asin` as its enrichment source.
///
/// Each held title of the edition's listings also takes the match: catalog
/// fields win for display metadata
/// (title, contributors, series, ISBN, genres, publish date), an existing
/// `asin` is kept, and a store-native `length_minutes` is kept because a
/// listing's runtime can include a brand intro and outro that the store's
/// own file lacks.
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
                source: String::from(MATCH_SOURCE),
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
        // Prefer the store-native runtime: the matched listing's can include
        // pre- and post-roll that this store's file does not have.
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

/// The enrichment source a match by ASIN records on an edition.
const MATCH_SOURCE: &str = "asin";

/// How the search for one edition's ASIN ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditionMatch {
    /// A confident match was recorded on the edition.
    Matched {
        /// Set when a plugin asked to be left alone for this long.
        pause: Option<Duration>,
    },
    /// No candidate was sure enough, and every plugin asked answered.
    Unmatched,
    /// No candidate was sure enough, but some plugin failed, which might
    /// have known better.
    Unsettled,
    /// Every plugin asked failed.
    Unanswered,
    /// No candidate was sure enough, and a plugin that might have known
    /// better asked to be left alone for this long.
    Paused(Duration),
    /// The library came to vouch for the work after outside word led the
    /// search, so the edition is to be matched again by what the library
    /// says.
    Superseded,
}

/// Whether an ASIN is looked for for `edition`.
///
/// An edition with an ASIN needs no match, which leaves out every edition
/// of a store whose scan records the ASIN. One an earlier
/// match marked is not matched again, even when the ASIN it found stayed
/// with another edition. One with neither a title nor an ISBN has nothing
/// to search by.
#[must_use]
pub fn wants_edition_match(edition: &EnrichCandidate) -> bool {
    edition.asin.is_none()
        && edition.enrich_source.as_deref() != Some(MATCH_SOURCE)
        && (!edition.title.trim().is_empty() || edition.isbn.is_some())
}

/// Finds the ASIN of one held edition through the installed plugins that know
/// ASINs, and records a confident match on it.
///
/// Source-agnostic: a store's edition and an uploaded one are matched
/// alike, and no store account is needed. Uses title, subtitle, author,
/// narrator, ISBN, and running time when present, and searches the
/// marketplace of the edition's first listing.
///
/// # Arguments
///
/// * `library` - Open library store used for writes.
/// * `stores` - Storefronts that know ASINs ([`asin_stores`]).
/// * `providers` - Deployed metadata providers.
/// * `edition` - The edition, one [`wants_edition_match`] accepts.
/// * `min_confidence_percent` - Minimum match confidence, 0–100 (default
///   [`DEFAULT_ENRICH_MIN_CONFIDENCE`]).
///
/// # Returns
///
/// How the match ended. Plugins that all failed are
/// [`EditionMatch::Unanswered`], not an error.
///
/// # Errors
///
/// Returns an error when a store operation fails.
pub async fn match_edition(
    library: &LibraryStore,
    stores: &[Arc<dyn ContentSource>],
    providers: &dyn MetadataProviders,
    edition: &EnrichCandidate,
    min_confidence_percent: u8,
) -> Result<EditionMatch> {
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
    let found = match_by_metadata(stores, providers, &query, region, min_confidence).await;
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
            return Ok(EditionMatch::Superseded);
        }
        tracing::info!(
            edition_id = %edition.edition_id,
            title = %edition.title,
            isbn = ?edition.isbn,
            asin = %matched.enrichment.asin,
            confidence = matched.confidence,
            "matched edition to an ASIN"
        );
        return Ok(EditionMatch::Matched { pause: found.pause });
    }
    tracing::debug!(
        edition_id = %edition.edition_id,
        title = %edition.title,
        isbn = ?edition.isbn,
        min_confidence,
        "no ASIN match above confidence threshold"
    );
    if let Some(pause) = found.pause {
        return Ok(EditionMatch::Paused(pause));
    }
    // What outside word asked for says nothing of a work the library vouches
    // for by now.
    if library.superseded(edition).await? {
        return Ok(EditionMatch::Superseded);
    }
    Ok(match (found.answered, found.coverage) {
        (false, _) => EditionMatch::Unanswered,
        (true, ProviderCoverage::Complete) => EditionMatch::Unmatched,
        (true, ProviderCoverage::Partial) => EditionMatch::Unsettled,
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
/// * `asin` - Amazon ASIN.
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
/// * `asin` - Amazon ASIN.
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
    let coverage = match answer.failures.is_empty() {
        true => ProviderCoverage::Complete,
        false => ProviderCoverage::Partial,
    };
    (found, coverage)
}

/// What the providers said about one ASIN.
struct AsinAnswer {
    /// Their records, in provider order.
    records: Vec<MetadataRecord>,
    /// The providers that failed.
    failures: Vec<ProviderFailure>,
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
        failures: answer.failures,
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
        authors: join_credits(&record.credits, CreditRole::Author),
        narrators: join_credits(&record.credits, CreditRole::Narrator),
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

/// Maps a store's catalog hit into enrichment fields, or `None` when it has
/// no title.
fn enrichment_from_hit(hit: &CatalogHit, asin: &str) -> Option<Enrichment> {
    let title = non_empty(Some(hit.title.as_str()))?;
    let series = hit.series_entries.first();
    let isbn = hit
        .identifiers
        .iter()
        .find(|id| id.scheme == IdentifierScheme::Isbn);
    Some(Enrichment {
        asin: asin.to_owned(),
        title,
        authors: join_credits(&hit.credits, CreditRole::Author),
        narrators: join_credits(&hit.credits, CreditRole::Narrator),
        series: series.and_then(|s| non_empty(Some(s.name.as_str()))),
        series_index: series.and_then(|s| non_empty(s.position.as_deref())),
        series_asin: series.and_then(|s| non_empty(s.store_series_id.as_deref())),
        length_minutes: hit.length_minutes,
        publisher: non_empty(hit.publisher.as_deref()),
        subtitle: non_empty(hit.subtitle.as_deref()),
        cover_url: non_empty(hit.cover_url.as_deref()),
        isbn: isbn.and_then(|id| non_empty(Some(id.value.as_str()))),
        published_at: non_empty(hit.published_at.as_deref()),
        categories: non_empty(hit.categories.as_deref()),
        description: non_empty(hit.description.as_deref()),
        language: non_empty(hit.language.as_deref()),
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
fn join_credits(credits: &[Credit], role: CreditRole) -> Option<String> {
    let names: Vec<&str> = credits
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
        assert_eq!(held.enrich_source.as_deref(), Some("asin"));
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

        // An ASIN-shaped title is looked up as it is.
        let query = MatchQuery {
            title: "B00TEST001",
            subtitle: None,
            author: None,
            narrator: None,
            isbn: None,
            duration_minutes: None,
        };
        let (matched, coverage) = lookup_by_metadata(&[], &providers, &query, "us", 0.0).await;
        assert!(matched.is_some());
        assert_eq!(coverage, ProviderCoverage::Partial);
        let (none, coverage) =
            lookup_by_metadata(&[], &NoMetadataProviders, &query, "us", 0.0).await;
        assert!(none.is_none());
        assert_eq!(coverage, ProviderCoverage::Complete);
    }

    #[tokio::test]
    async fn asin_titles_are_looked_up_without_a_search() {
        let providers = ByAsin(vec![("B00TEST001".into(), full_record())]);
        let query = MatchQuery {
            title: "B00TEST001",
            subtitle: None,
            author: Some("Ann Author"),
            narrator: None,
            isbn: None,
            duration_minutes: Some(320.0),
        };
        let matched = lookup_by_metadata(&[], &providers, &query, "us", 0.0)
            .await
            .0
            .unwrap();
        assert_eq!(matched.enrichment.asin, "B00TEST001");
        assert_eq!(matched.enrichment.confidence, Some(matched.confidence));
        let none = lookup_by_metadata(&[], &providers, &query, "us", 1.01)
            .await
            .0;
        assert!(none.is_none(), "nothing reaches a confidence above 1");
        let blank = MatchQuery {
            title: "  ",
            subtitle: None,
            author: None,
            narrator: None,
            isbn: None,
            duration_minutes: None,
        };
        assert!(lookup_by_metadata(&[], &providers, &blank, "us", 0.0)
            .await
            .0
            .is_none());
    }

    /// Matches every held edition that wants it, and counts the matches.
    async fn match_all(
        store: &LibraryStore,
        providers: &dyn MetadataProviders,
        min_confidence: u8,
    ) -> Result<usize> {
        let mut matched = 0;
        for edition in store.enrich_candidates_page(None, 100).await?.candidates {
            if wants_edition_match(&edition) {
                let found = match_edition(store, &[], providers, &edition, min_confidence).await?;
                matched += usize::from(matches!(found, EditionMatch::Matched { .. }));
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
        // An ASIN-shaped title is looked up without a search.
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
        assert_eq!(marked(&uuids[0]).await.as_deref(), Some("asin"));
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
        // An ASIN-shaped title is looked up without a search.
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

    /// With no plugin to ask, the match answers `None` and asks nobody.
    #[tokio::test]
    async fn nobody_to_ask_is_a_settled_miss() {
        let (matched, coverage) =
            lookup_by_metadata(&[], &NoMetadataProviders, &foundation(), "us", 0.5).await;
        assert!(matched.is_none());
        assert_eq!(coverage, ProviderCoverage::Complete);
    }

    /// A book another store sold, by title, author, narrator, ISBN and
    /// running time.
    fn foundation() -> MatchQuery<'static> {
        MatchQuery {
            title: "Forward the Foundation",
            subtitle: None,
            author: Some("Isaac Asimov, Another Author"),
            narrator: Some("Larry McKeever"),
            isbn: Some("9780307970626"),
            duration_minutes: Some(970.0),
        }
    }

    /// The audiobook of [`foundation`] as a provider lists it under `asin`.
    fn foundation_record(asin: &str) -> MetadataRecord {
        MetadataRecord {
            title: "Forward the Foundation".into(),
            length_minutes: Some(970),
            description: Some("From the provider".into()),
            identifiers: vec![
                asin_identifier(asin, "us"),
                crate::providers::isbn_identifier("9780307970626"),
            ],
            credits: vec![
                credit("Isaac Asimov", CreditRole::Author),
                credit("Larry McKeever", CreditRole::Narrator),
            ],
            media_kind: MediaKind::Audio,
            ..MetadataRecord::default()
        }
    }

    /// The same audiobook as a store lists it.
    fn foundation_hit(asin: &str) -> CatalogHit {
        let record = foundation_record(asin);
        CatalogHit {
            product_id: asin.into(),
            title: record.title,
            length_minutes: Some(970),
            description: Some("From the store".into()),
            identifiers: record.identifiers,
            credits: record.credits,
            media_kind: MediaKind::Audio,
            ..CatalogHit::default()
        }
    }

    /// What a [`Plugins`] was asked, in order.
    type Asks = Arc<std::sync::Mutex<Vec<String>>>;

    /// A provider that lists `by_isbn` under every ISBN, `other_editions` as
    /// the ISBN's other editions, `found` for every search, and `by_asin`
    /// for its own ASINs.
    #[derive(Default)]
    struct Plugins {
        by_isbn: Vec<MetadataRecord>,
        other_editions: Vec<MetadataRecord>,
        found: Vec<MetadataRecord>,
        by_asin: Vec<MetadataRecord>,
        asks: Asks,
    }

    impl Plugins {
        fn answer(&self, ask: String, records: Vec<MetadataRecord>) -> MetadataAnswer {
            self.asks.lock().unwrap().push(ask);
            let provided = |record| ProvidedRecord {
                provider: "known".into(),
                record,
            };
            MetadataAnswer {
                records: records.into_iter().map(provided).collect(),
                failures: Vec::new(),
            }
        }
    }

    #[async_trait::async_trait]
    impl MetadataProviders for Plugins {
        fn provider_keys(&self) -> Vec<String> {
            vec![String::from("known")]
        }

        async fn lookup(&self, params: &MetadataLookupParams) -> MetadataAnswer {
            let id = &params.identifiers[0];
            let records = match id.scheme {
                IdentifierScheme::Isbn => self.by_isbn.clone(),
                _ => {
                    let mut records = self.by_asin.clone();
                    records.retain(|r| {
                        record_identifier(r, IdentifierScheme::Asin) == Some(id.value.as_str())
                    });
                    records
                }
            };
            self.answer(format!("lookup:{}", id.value), records)
        }

        async fn search(&self, params: &MetadataSearchParams) -> MetadataAnswer {
            self.answer(format!("search:{}", params.title), self.found.clone())
        }

        async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
            ChaptersAnswer::default()
        }

        async fn editions(&self, params: &MetadataEditionsParams) -> crate::EditionsAnswer {
            let identifier = params.identifiers[0].clone();
            let ask = format!("editions:{}", identifier.value);
            self.asks.lock().unwrap().push(ask);
            crate::EditionsAnswer {
                groups: vec![crate::ProvidedEditionGroup {
                    provider: "known".into(),
                    group: bookclerk_plugin_sdk::MetadataEditionGroup {
                        identifier,
                        editions: self.other_editions.clone(),
                        ..Default::default()
                    },
                }],
                failures: Vec::new(),
            }
        }
    }

    /// How a [`Shelf`] answers.
    enum Shelved {
        /// A search finds these, and a lookup by ASIN the one it names.
        Hits(Vec<CatalogHit>),
        /// Every call fails.
        Down,
        /// Every call is refused for this long.
        Throttled(Option<Duration>),
    }

    /// A storefront that knows ASINs.
    struct Shelf {
        answer: Shelved,
        asks: Asks,
    }

    impl Shelf {
        fn store(answer: Shelved) -> (Vec<Arc<dyn ContentSource>>, Asks) {
            let asks = Asks::default();
            let shelf = Self {
                answer,
                asks: Arc::clone(&asks),
            };
            (vec![Arc::new(shelf)], asks)
        }

        fn hits(&self, ask: String) -> bookclerk_source::Result<Vec<CatalogHit>> {
            self.asks.lock().unwrap().push(ask);
            match &self.answer {
                Shelved::Hits(hits) => Ok(hits.clone()),
                Shelved::Down => Err(SourceError::api("down")),
                Shelved::Throttled(wait) => Err(SourceError::RateLimited(*wait)),
            }
        }
    }

    #[async_trait::async_trait]
    impl ContentSource for Shelf {
        fn id(&self) -> &str {
            "shelf"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "shelf",
                name: "Shelf",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(SourceError::api("unused"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            Err(SourceError::api("unused"))
        }

        async fn search_catalog(
            &self,
            opts: &CatalogSearchOpts,
        ) -> bookclerk_source::Result<Vec<CatalogHit>> {
            self.hits(format!("{}:{}", opts.region, opts.query))
        }

        fn answers_catalog_detail_by_asin(&self) -> bool {
            true
        }

        async fn catalog_detail_by_asin(
            &self,
            asin: &str,
            region: &str,
        ) -> bookclerk_source::Result<Option<CatalogHit>> {
            let mut hits = self.hits(format!("{region}:asin:{asin}"))?;
            hits.retain(|hit| hit.product_id == asin);
            Ok(hits.pop())
        }
    }

    fn take(asks: &Asks) -> Vec<String> {
        std::mem::take(&mut asks.lock().unwrap())
    }

    /// A store names the ASIN, and a provider's record of it is kept over
    /// the store's own when both are as sure. The other books the store
    /// shows cost no lookup.
    #[tokio::test]
    async fn a_store_names_the_asin_and_a_provider_describes_it() {
        let mut other = foundation_hit("B00OTHER01");
        other.title = "Something Else Entirely".into();
        other.credits = vec![credit("Bea Author", CreditRole::Author)];
        let mut ebook = foundation_hit("B00EBOOK01");
        ebook.media_kind = MediaKind::Ebook;
        let mut abroad = foundation_hit("B00ABROAD1");
        abroad.identifiers[0].marketplace = Some("de".into());
        let hits = vec![other, ebook, abroad, foundation_hit("B00REAL001")];
        let (stores, asked) = Shelf::store(Shelved::Hits(hits));
        let providers = Plugins {
            by_asin: vec![foundation_record("B00REAL001")],
            ..Plugins::default()
        };
        let (matched, coverage) =
            lookup_by_metadata(&stores, &providers, &foundation(), "US", 0.9).await;
        let matched = matched.expect("the store lists the book");
        assert_eq!(matched.enrichment.asin, "B00REAL001");
        assert_eq!(
            matched.enrichment.description.as_deref(),
            Some("From the provider")
        );
        assert_eq!(coverage, ProviderCoverage::Complete);
        assert_eq!(
            take(&asked),
            ["us:Forward the Foundation Isaac Asimov", "us:9780307970626"]
        );
        assert_eq!(take(&providers.asks), ["lookup:B00REAL001"]);

        // The store's own record is enough when no provider is deployed.
        let (matched, _) =
            lookup_by_metadata(&stores, &NoMetadataProviders, &foundation(), "us", 0.9).await;
        let matched = matched.expect("the store describes the book");
        assert_eq!(
            matched.enrichment.description.as_deref(),
            Some("From the store")
        );
    }

    /// Without a store, a provider names the ASIN: by the book's ISBN, as
    /// another edition of its work, or by its title.
    #[tokio::test]
    async fn providers_name_the_asin_without_a_store() {
        let record = || vec![foundation_record("B00REAL001")];
        for (providers, asks) in [
            (
                Plugins {
                    by_isbn: record(),
                    ..Plugins::default()
                },
                vec!["lookup:9780307970626", "editions:9780307970626"],
            ),
            (
                Plugins {
                    other_editions: record(),
                    ..Plugins::default()
                },
                vec!["lookup:9780307970626", "editions:9780307970626"],
            ),
            (
                Plugins {
                    found: record(),
                    ..Plugins::default()
                },
                vec![
                    "lookup:9780307970626",
                    "editions:9780307970626",
                    "search:Forward the Foundation",
                ],
            ),
        ] {
            let (matched, _) = lookup_by_metadata(&[], &providers, &foundation(), "us", 0.9).await;
            let matched = matched.expect("a provider names the book's ASIN");
            assert_eq!(matched.enrichment.asin, "B00REAL001");
            let mut asks: Vec<String> = asks.into_iter().map(str::to_owned).collect();
            asks.push("lookup:B00REAL001".into());
            assert_eq!(take(&providers.asks), asks);
        }
    }

    /// An ASIN in place of the title is described by a store when no
    /// provider knows it.
    #[tokio::test]
    async fn a_store_describes_an_asin_title() {
        let (stores, asked) = Shelf::store(Shelved::Hits(vec![foundation_hit("B00REAL001")]));
        let query = MatchQuery {
            title: "B00REAL001",
            author: Some("Isaac Asimov"),
            subtitle: None,
            narrator: None,
            isbn: None,
            duration_minutes: Some(970.0),
        };
        let providers = Plugins::default();
        let (matched, _) = lookup_by_metadata(&stores, &providers, &query, "us", 0.0).await;
        assert_eq!(
            matched.map(|m| m.enrichment.title).as_deref(),
            Some("Forward the Foundation")
        );
        assert_eq!(take(&asked), ["us:asin:B00REAL001"]);
    }

    /// A search by title and author that shows nothing is made again by
    /// title alone.
    #[tokio::test]
    async fn an_empty_search_is_widened_once() {
        let (stores, asked) = Shelf::store(Shelved::Hits(Vec::new()));
        let (matched, coverage) =
            lookup_by_metadata(&stores, &NoMetadataProviders, &foundation(), "us", 0.9).await;
        assert!(matched.is_none());
        assert_eq!(coverage, ProviderCoverage::Complete);
        assert_eq!(
            take(&asked),
            [
                "us:Forward the Foundation Isaac Asimov",
                "us:Forward the Foundation",
                "us:9780307970626"
            ]
        );
    }

    /// A failed store is not a miss, and one that asks for a pause ends the
    /// search with it.
    #[tokio::test]
    async fn a_store_that_fails_or_throttles_is_told_apart_from_a_miss() {
        let minute = Duration::from_secs(60);
        for (answer, pause) in [
            (Shelved::Down, None),
            (Shelved::Throttled(None), Some(minute)),
            (Shelved::Throttled(Some(minute * 5)), Some(minute * 5)),
        ] {
            let (stores, _) = Shelf::store(answer);
            let found =
                match_by_metadata(&stores, &NoMetadataProviders, &foundation(), "us", 0.9).await;
            assert!(found.best.is_none());
            assert_eq!(found.coverage, ProviderCoverage::Partial);
            assert!(!found.answered);
            assert_eq!(found.pause, pause);
            let providers = Plugins::default();
            let found = match_by_metadata(&stores, &providers, &foundation(), "us", 0.9).await;
            assert_eq!(found.answered, pause.is_none(), "the provider answered");
            assert_eq!(take(&providers.asks).is_empty(), pause.is_some());
        }
    }

    #[tokio::test]
    async fn asin_matching_skips_other_asins_and_non_audiobooks_and_scores_every_record() {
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
            assert!(lookup_by_metadata(&[], &providers, &query, "us", 0.0)
                .await
                .0
                .is_none());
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
        let matched = lookup_by_metadata(&[], &providers, &query, "us", 0.0)
            .await
            .0
            .expect("a record matches");
        let full_only = ByAsin(vec![("B00TEST001".into(), full_record())]);
        let full = lookup_by_metadata(&[], &full_only, &query, "us", 0.0)
            .await
            .0
            .expect("the complete record matches");
        assert!(
            matched.confidence >= full.confidence,
            "{} < {}",
            matched.confidence,
            full.confidence
        );
    }
}
