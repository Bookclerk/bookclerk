//! What each store and book site rates a title, for the book page's
//! combined view of ratings.
//!
//! Ratings come from three places, asked together: Audible's public catalog
//! for a title with an ASIN, the storefronts that list the title (their
//! catalog details), and the deployed metadata providers (a reading tracker
//! or library catalog), by the title's ASIN and ISBN. A source's rating is
//! kept only when it says how many people rated, since a rating with no
//! count cannot be weighed against the others; a provider that repeats
//! another site's score without a count is left out by the same rule.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bookclerk_enrich::{
    asin_identifier, fetch_audible_catalog_rating, isbn_identifier, public_http_client,
    record_identifier, MetadataProviders, ProvidedRecord,
};
use bookclerk_plugin_sdk::{IdentifierScheme, MetadataLookupParams};
use bookclerk_source::SourceRegistry;
use futures::StreamExt as _;

use crate::edition_lookups::isbn13;
use crate::title_meta::{
    fill_isbn, isbn_like, store_ratings_plan, title_meta_region, FillLookup, Settlement,
    TitleMetaQuery, TITLE_META_RETRY_TTL,
};
use crate::ttl_cache::{cache_key, TtlCache};

/// The storefront whose public catalog answers a rating by ASIN.
const AUDIBLE: &str = "audible";

/// Longest the sources together may take; the ones that answered by then
/// are shown.
const RATINGS_TIMEOUT: Duration = Duration::from_secs(6);

/// Most sources one answer lists.
const MAX_SOURCES: usize = 16;

/// How one store or book site rates a title.
#[derive(Debug, Clone, PartialEq, serde::Serialize, utoipa::ToSchema)]
pub struct SourceRating {
    /// The storefront or metadata provider: its plugin id, which also names
    /// its icon (`/api/stores/{id}/icon`).
    #[schema(example = "audible")]
    pub source: String,
    /// The plugin's display name, when it is deployed here.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Audible")]
    pub name: Option<String>,
    /// Mean overall rating, above 0 and at most 5.
    #[schema(example = 4.6)]
    pub overall: f64,
    /// Mean narration rating, when the source splits its ratings.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 4.7)]
    pub performance: Option<f64>,
    /// Mean story rating, when the source splits its ratings.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 4.4)]
    pub story: Option<f64>,
    /// How many people rated it; at least 1.
    #[schema(example = 12840)]
    pub rating_count: i64,
    /// How many wrote a review, when the source says.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 1932)]
    pub review_count: Option<i64>,
}

/// The ratings of one title, one per source, the most rated first.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, utoipa::ToSchema)]
pub struct TitleRatings {
    /// Each source that rates the title and says how many people did.
    pub sources: Vec<SourceRating>,
}

/// Process-wide TTL cache of settled ratings (6 hours, 512 entries).
fn ratings_cache() -> &'static TtlCache<TitleRatings> {
    static CACHE: OnceLock<TtlCache<TitleRatings>> = OnceLock::new();
    CACHE.get_or_init(|| TtlCache::new(Duration::from_secs(6 * 60 * 60), 512))
}

/// Process-wide TTL cache of ratings a source failed to add to
/// ([`TITLE_META_RETRY_TTL`], 512 entries), so it is asked again soon.
fn ratings_retry_cache() -> &'static TtlCache<TitleRatings> {
    static CACHE: OnceLock<TtlCache<TitleRatings>> = OnceLock::new();
    CACHE.get_or_init(|| TtlCache::new(TITLE_META_RETRY_TTL, 512))
}

/// A mean score that is a real rating: finite, above 0 and at most 5.
fn score(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite() && *v > 0.0 && *v <= 5.0)
}

/// Turns what the sources answered into the ratings to show.
///
/// A rating is kept when its overall score is finite, above 0 and at most
/// 5, and at least one person gave it. A part score or review count that is
/// not usable is dropped alone. The first rating of a source wins, so
/// callers list the answer they trust most first.
///
/// # Arguments
///
/// * `found` - The answers, best first for each source.
///
/// # Returns
///
/// At most sixteen ratings, one per source, the most rated first
/// and equals by source id.
#[must_use]
pub fn plan_title_ratings(found: Vec<SourceRating>) -> TitleRatings {
    let mut seen = BTreeSet::new();
    let mut sources: Vec<SourceRating> = found
        .into_iter()
        .filter_map(|r| {
            let overall = score(Some(r.overall))?;
            let source = r.source.trim().to_string();
            if source.is_empty() || r.rating_count < 1 || !seen.insert(source.clone()) {
                return None;
            }
            Some(SourceRating {
                source,
                name: r.name,
                overall,
                performance: score(r.performance),
                story: score(r.story),
                rating_count: r.rating_count,
                review_count: r.review_count.filter(|n| *n >= 0),
            })
        })
        .collect();
    sources.sort_by(|a, b| {
        b.rating_count
            .cmp(&a.rating_count)
            .then_with(|| a.source.cmp(&b.source))
    });
    sources.truncate(MAX_SOURCES);
    TitleRatings { sources }
}

/// The query's ASIN, trimmed and upper-case, unless it is an ISBN.
fn query_asin(query: &TitleMetaQuery) -> Option<String> {
    query
        .asin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !isbn_like(s))
        .map(str::to_ascii_uppercase)
}

/// Audible's own rating of `asin`.
async fn audible_rating(asin: Option<&str>, region: &str) -> (Vec<SourceRating>, Settlement) {
    let Some(asin) = asin else {
        return (Vec::new(), Settlement::Settled);
    };
    let http = match public_http_client() {
        Ok(http) => http,
        Err(err) => {
            tracing::debug!(error = %err, "title-ratings client failed");
            return (Vec::new(), Settlement::Unsettled);
        }
    };
    match fetch_audible_catalog_rating(&http, asin, region).await {
        Ok(rating) => (
            rating
                .and_then(|r| {
                    Some(SourceRating {
                        source: AUDIBLE.into(),
                        name: None,
                        overall: r.overall?,
                        performance: r.performance,
                        story: r.story,
                        rating_count: r.num_ratings?,
                        review_count: r.num_reviews,
                    })
                })
                .into_iter()
                .collect(),
            Settlement::Settled,
        ),
        Err(err) => {
            tracing::debug!(error = %err, "title-ratings Audible lookup failed");
            (Vec::new(), Settlement::Unsettled)
        }
    }
}

/// The ratings of the storefronts that list the title, from their catalog
/// details. Each lookup has [`RATINGS_TIMEOUT`] to itself, so a slow store
/// loses only its own rating.
async fn store_ratings(
    query: &TitleMetaQuery,
    sources: Option<&SourceRegistry>,
) -> (Vec<SourceRating>, Settlement) {
    let Some(sources) = sources else {
        return (Vec::new(), Settlement::Settled);
    };
    let mut settlement = Settlement::Settled;
    let mut found = Vec::new();
    let mut lookups: futures::stream::FuturesOrdered<_> = store_ratings_plan(query, sources)
        .into_iter()
        .map(|(store, lookup)| async move {
            let asked = async {
                match &lookup {
                    FillLookup::Product(product_id) => store.catalog_detail(product_id).await,
                    FillLookup::Isbn(isbn) => store.catalog_detail_by_isbn(isbn).await,
                }
            };
            let answer = tokio::time::timeout(RATINGS_TIMEOUT, asked).await;
            (store.id().to_string(), answer)
        })
        .collect();
    while let Some((source, answer)) = lookups.next().await {
        match answer {
            Ok(Ok(Some(hit))) => {
                if let (Some(overall), Some(rating_count)) = (hit.rating_overall, hit.rating_count)
                {
                    found.push(SourceRating {
                        source,
                        name: None,
                        overall,
                        performance: None,
                        story: None,
                        rating_count,
                        review_count: None,
                    });
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(err)) => {
                settlement = Settlement::Unsettled;
                tracing::debug!(source = %source, error = %err, "title-ratings store lookup failed");
            }
            Err(_) => {
                settlement = Settlement::Unsettled;
                tracing::debug!(source = %source, "title-ratings store lookup timed out");
            }
        }
    }
    (found, settlement)
}

/// Whether two ISBNs name the same book, however each is written (ten or
/// thirteen digits, with or without hyphens).
fn same_isbn(a: &str, b: &str) -> bool {
    match (isbn13(a), isbn13(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a.trim().eq_ignore_ascii_case(b.trim()),
    }
}

/// Whether a provider's record describes the title asked about: it names
/// the title's ASIN or ISBN, or names neither (the provider answered a
/// lookup by them).
fn describes(record: &ProvidedRecord, asin: Option<&str>, isbn: Option<&str>) -> bool {
    let named = |scheme| record_identifier(&record.record, scheme);
    match (named(IdentifierScheme::Asin), named(IdentifierScheme::Isbn)) {
        (None, None) => true,
        (a, i) => {
            a.zip(asin).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                || i.zip(isbn).is_some_and(|(a, b)| same_isbn(a, b))
        }
    }
}

/// The ratings of the deployed metadata providers, looked up by the title's
/// ASIN and ISBN only: a match by title could be another book.
async fn provider_ratings(
    providers: &dyn MetadataProviders,
    asin: Option<&str>,
    isbn: Option<&str>,
    region: &str,
) -> (Vec<SourceRating>, Settlement) {
    // ISBN-13 without separators, the form providers key their records by.
    let isbn = isbn.map(|raw| isbn13(raw).unwrap_or_else(|| raw.to_string()));
    let isbn = isbn.as_deref();
    let mut identifiers = Vec::with_capacity(2);
    identifiers.extend(asin.map(|a| asin_identifier(a, region)));
    identifiers.extend(isbn.map(isbn_identifier));
    if identifiers.is_empty() || providers.provider_keys().is_empty() {
        return (Vec::new(), Settlement::Settled);
    }
    let answer = providers
        .lookup_within(
            &MetadataLookupParams {
                identifiers,
                marketplace: Some(region.to_string()),
                limit: None,
                credential: Default::default(),
            },
            RATINGS_TIMEOUT,
        )
        .await;
    let settlement = Settlement::from(answer.coverage());
    let found = answer
        .records
        .into_iter()
        .filter(|r| describes(r, asin, isbn))
        .filter_map(|r| {
            Some(SourceRating {
                source: r.provider,
                name: None,
                overall: r.record.rating_overall?,
                performance: None,
                story: None,
                rating_count: i64::from(r.record.rating_count?),
                review_count: None,
            })
        })
        .collect();
    (found, settlement)
}

/// What each store and book site rates a title.
///
/// The sources are asked at the same time and share six seconds;
/// one that fails or is late is missing from the answer, which is then
/// asked again after [`TITLE_META_RETRY_TTL`] instead of six hours.
///
/// # Arguments
///
/// * `query` - The title, already checked
///   ([`crate::check_title_meta_query`]).
/// * `providers` - Deployed metadata providers.
/// * `sources` - The deployed storefronts.
///
/// # Returns
///
/// The ratings, empty when no source rates the title. A provider is named
/// by its PluginKey; the daemon puts its id and name in place.
pub async fn resolve_title_ratings(
    query: &TitleMetaQuery,
    providers: Arc<dyn MetadataProviders>,
    sources: Option<&SourceRegistry>,
) -> TitleRatings {
    let region = title_meta_region(query);
    let asin = query_asin(query);
    let isbn = fill_isbn(query);
    let editions: Vec<String> = query
        .store_editions
        .iter()
        .map(|ed| format!("{}:{}", ed.source.trim(), ed.product_id.trim()))
        .collect();
    // A store enabled or removed since changes who is asked.
    let mut stores: Vec<String> = sources
        .map(|s| s.all())
        .unwrap_or_default()
        .iter()
        .map(|s| s.plugin_key().to_string())
        .collect();
    stores.sort_unstable();
    let key = cache_key(&[
        "title-ratings-v1",
        &providers.provider_keys().join(","),
        &stores.join(","),
        region,
        asin.as_deref().unwrap_or(""),
        isbn.unwrap_or(""),
        &editions.join(","),
    ]);
    if let Some(found) = ratings_cache()
        .get(&key)
        .or_else(|| ratings_retry_cache().get(&key))
    {
        return found;
    }
    // Each source gets the whole time by itself, so a slow one loses only
    // its own rating.
    let late = |_| (Vec::new(), Settlement::Unsettled);
    let (audible, stores, books) = tokio::join!(
        tokio::time::timeout(RATINGS_TIMEOUT, audible_rating(asin.as_deref(), region)),
        store_ratings(query, sources),
        provider_ratings(providers.as_ref(), asin.as_deref(), isbn, region),
    );
    let (mut found, mut settlement) = (Vec::new(), Settlement::Settled);
    for (ratings, settled) in [audible.unwrap_or_else(late), stores, books] {
        found.extend(ratings);
        settlement = settlement.and(settled);
    }
    let ratings = plan_title_ratings(found);
    match settlement {
        Settlement::Settled => ratings_cache().insert(key, ratings.clone()),
        Settlement::Unsettled => ratings_retry_cache().insert(key, ratings.clone()),
    }
    ratings
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_enrich::{ChaptersAnswer, MetadataAnswer, ProviderFailure};
    use bookclerk_plugin_sdk::{MetadataChaptersParams, MetadataRecord, MetadataSearchParams};

    /// A rating of `source` by `count` people.
    fn rating(source: &str, overall: f64, count: i64) -> SourceRating {
        SourceRating {
            source: source.into(),
            name: None,
            overall,
            performance: None,
            story: None,
            rating_count: count,
            review_count: None,
        }
    }

    #[test]
    fn only_counted_scores_are_kept_once_each_and_most_rated_first() {
        let mut split = rating("audible", 4.6, 900);
        split.performance = Some(f64::NAN);
        split.story = Some(4.4);
        split.review_count = Some(-1);
        let plan = plan_title_ratings(vec![
            split,
            rating("graphicaudio", 4.9, 12),
            rating("audible", 1.0, 5_000),
            rating("hardcover", 4.2, 2_000),
            rating("openlibrary", 4.0, 0),
            rating("bad", 5.5, 10),
            rating("nan", f64::NAN, 10),
            rating(" ", 4.0, 10),
        ]);
        let names: Vec<&str> = plan.sources.iter().map(|r| r.source.as_str()).collect();
        assert_eq!(names, ["hardcover", "audible", "graphicaudio"]);
        assert_eq!(plan.sources[1].overall, 4.6, "the first answer wins");
        assert_eq!(plan.sources[1].performance, None);
        assert_eq!(plan.sources[1].story, Some(4.4));
        assert_eq!(plan.sources[1].review_count, None);
    }

    /// Providers that answer every lookup with canned records.
    struct Fixed {
        /// The answer to every lookup.
        answer: MetadataAnswer,
        /// How often they were asked.
        asked: std::sync::Mutex<usize>,
    }

    #[async_trait::async_trait]
    impl MetadataProviders for Fixed {
        fn provider_keys(&self) -> Vec<String> {
            vec!["title-ratings-test".into()]
        }

        async fn lookup(&self, _params: &MetadataLookupParams) -> MetadataAnswer {
            *self.asked.lock().unwrap() += 1;
            self.answer.clone()
        }

        async fn search(&self, _params: &MetadataSearchParams) -> MetadataAnswer {
            panic!("ratings are never matched by title")
        }

        async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
            ChaptersAnswer::default()
        }
    }

    /// A provider's record rated `overall` by `count` people for `isbn`.
    fn record(provider: &str, isbn: &str, count: Option<u32>) -> ProvidedRecord {
        ProvidedRecord {
            provider: provider.into(),
            record: MetadataRecord {
                rating_overall: Some(4.5),
                rating_count: count,
                identifiers: vec![isbn_identifier(isbn)],
                ..MetadataRecord::default()
            },
        }
    }

    /// A store that rates every product after a wait.
    struct RatingStore {
        /// Its id and plugin key.
        id: &'static str,
        /// How long an answer takes.
        wait: Duration,
    }

    #[async_trait::async_trait]
    impl bookclerk_source::ContentSource for RatingStore {
        fn id(&self) -> &str {
            self.id
        }

        fn plugin_key(&self) -> &str {
            self.id
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "fake",
                name: "Fake",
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
            Err(bookclerk_source::SourceError::api("unused"))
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
            Err(bookclerk_source::SourceError::api("unused"))
        }

        fn answers_catalog_detail_by_product_id(&self) -> bool {
            true
        }

        async fn catalog_detail(
            &self,
            product_id: &str,
        ) -> bookclerk_source::Result<Option<bookclerk_source::CatalogHit>> {
            tokio::time::sleep(self.wait).await;
            Ok(Some(bookclerk_source::CatalogHit {
                product_id: product_id.into(),
                title: "Any".into(),
                rating_overall: Some(4.0),
                rating_count: Some(7),
                ..bookclerk_source::CatalogHit::default()
            }))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_store_loses_only_its_own_rating() {
        let mut sources = SourceRegistry::new();
        for (id, wait) in [("quick", 1), ("stuck", 600)] {
            sources.register(Arc::new(RatingStore {
                id,
                wait: Duration::from_secs(wait),
            }));
        }
        let mut query = isbn_query("");
        query.isbn = None;
        query.store_editions = ["stuck", "quick"]
            .map(|s| crate::StoreEdition::new(s, "p-slow-store"))
            .to_vec();
        let (found, settlement) = store_ratings(&query, Some(&sources)).await;
        assert_eq!(found, [rating("quick", 4.0, 7)]);
        assert!(matches!(settlement, Settlement::Unsettled));
    }

    #[tokio::test]
    async fn every_listing_store_is_asked() {
        const STORES: [&str; 5] = ["one", "two", "three", "four", "five"];
        let mut sources = SourceRegistry::new();
        for id in STORES {
            sources.register(Arc::new(RatingStore {
                id,
                wait: Duration::ZERO,
            }));
        }
        let mut query = isbn_query("");
        query.isbn = None;
        query.store_editions = STORES
            .map(|s| crate::StoreEdition::new(s, "p-every-store"))
            .to_vec();
        let (found, settlement) = store_ratings(&query, Some(&sources)).await;
        assert_eq!(found, STORES.map(|s| rating(s, 4.0, 7)));
        assert!(matches!(settlement, Settlement::Settled));
    }

    #[tokio::test]
    async fn an_isbn_matches_however_it_is_written() {
        let providers = Arc::new(Fixed {
            answer: MetadataAnswer {
                records: vec![record("hardcover", "9780306406157", Some(10))],
                failures: Vec::new(),
            },
            asked: std::sync::Mutex::new(0),
        });
        for isbn in ["0306406152", "0-306-40615-2", "978-0-306-40615-7"] {
            let found = resolve_title_ratings(&isbn_query(isbn), providers.clone(), None).await;
            assert_eq!(found.sources, [rating("hardcover", 4.5, 10)], "{isbn}");
        }
    }

    /// A query for one ISBN and nothing else.
    fn isbn_query(isbn: &str) -> TitleMetaQuery {
        TitleMetaQuery {
            title: "Any".into(),
            authors: None,
            asin: None,
            isbn: Some(isbn.into()),
            narrators: None,
            length_minutes: None,
            region: "us".into(),
            store_editions: Vec::new(),
        }
    }

    #[tokio::test]
    async fn providers_are_asked_by_id_and_only_their_record_of_the_book_counts() {
        let providers = Arc::new(Fixed {
            answer: MetadataAnswer {
                records: vec![
                    record("hardcover", "9780441478125", Some(10)),
                    record("other-book", "9780000000002", Some(99)),
                    record("no-count", "9780441478125", None),
                ],
                failures: Vec::new(),
            },
            asked: std::sync::Mutex::new(0),
        });
        let query = isbn_query("9780441478125");
        for _ in 0..2 {
            let found = resolve_title_ratings(&query, providers.clone(), None).await;
            assert_eq!(found.sources, [rating("hardcover", 4.5, 10)]);
        }
        assert_eq!(*providers.asked.lock().unwrap(), 1, "answers are cached");

        // Nothing to look the title up by: no provider is asked.
        let mut nameless = query;
        nameless.isbn = None;
        let found = resolve_title_ratings(&nameless, providers.clone(), None).await;
        assert!(found.sources.is_empty());
        assert_eq!(*providers.asked.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn a_failed_provider_leaves_the_others_ratings() {
        let providers = Arc::new(Fixed {
            answer: MetadataAnswer {
                records: vec![record("openlibrary", "9780441007318", Some(3))],
                failures: vec![ProviderFailure {
                    provider: "hardcover".into(),
                    message: "down".into(),
                    retry_after: None,
                }],
            },
            asked: std::sync::Mutex::new(0),
        });
        let found = resolve_title_ratings(&isbn_query("9780441007318"), providers, None).await;
        assert_eq!(found.sources, [rating("openlibrary", 4.5, 3)]);
    }
}
