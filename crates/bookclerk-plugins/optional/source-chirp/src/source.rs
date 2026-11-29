//! [`ChirpSource`]: catalog lookups against the public Chirp storefront.
//!
//! Account login, library scans and title fetches run in the guest RPC
//! handlers ([`crate::guest`]); the host stores the credentials they return.

use bookclerk_storefront::records::{self, CreditRole, IdentifierScheme};
use bookclerk_storefront::{
    CatalogHit, CatalogSearchField, CatalogSearchOpts, ExpandSeed, PricedAnswer, PricedListing,
    PurchaseHintOpts, SourcePurchaseHint,
};

use crate::client::{CatalogAudiobook, ChirpClient, DEFAULT_GRAPHQL_URL};

/// Describe / config id for this store (`chirp`).
pub const ID: &str = "chirp";

/// How long [`ChirpSource::purchase_answers`] keeps starting title lookups for
/// titles without a Chirp product id. Well under the host's 10 s batch
/// deadline, so the pricing query for every resolved title lands in time.
pub const RESOLVE_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// Chirp catalog client used by the guest's discovery entrypoints.
///
/// Construct with [`ChirpSource::new`]; use [`ChirpSource::with_graphql_url`]
/// for wiremock / staging.
#[derive(Debug, Clone)]
pub struct ChirpSource {
    /// Chirp GraphQL origin; production default or a wiremock/staging override.
    graphql_url: String,
}

impl Default for ChirpSource {
    fn default() -> Self {
        Self::new()
    }
}

/// Most audiobooks priced by one aliased GraphQL query.
const PRICE_BATCH_IDS: usize = 50;

/// Most listings one title search answers as records.
pub const TITLE_RECORDS: usize = 10;

/// What one query found, before pricing.
#[derive(Debug, Default)]
struct Found {
    /// The store's pick for the query.
    hint: Option<SourcePurchaseHint>,
    /// Every listing a title search found, best first; empty when the
    /// query named its product.
    records: Vec<CatalogHit>,
}

/// An unpriced hint linking `record`'s storefront page.
fn listing_hint(record: &CatalogHit) -> SourcePurchaseHint {
    SourcePurchaseHint {
        product_id: record.product_id.clone(),
        title: Some(record.title.clone()).filter(|t| !t.is_empty()),
        url: record.url.clone().or_else(|| {
            Some(format!(
                "https://www.chirpbooks.com/audiobooks/{}",
                record.product_id
            ))
        }),
        ..Default::default()
    }
}

impl ChirpSource {
    /// Returns a Chirp source aimed at the production GraphQL endpoint.
    #[must_use]
    pub fn new() -> Self {
        Self {
            graphql_url: DEFAULT_GRAPHQL_URL.to_string(),
        }
    }

    /// Overrides the GraphQL endpoint (tests / staging).
    #[must_use]
    pub fn with_graphql_url(graphql_url: impl Into<String>) -> Self {
        Self {
            graphql_url: graphql_url.into(),
        }
    }

    /// Catalog client for the instance settings document `config`.
    ///
    /// Uses the document's `graphql_url` override when it has one, the same
    /// endpoint [`crate::guest::resolve_graphql_url`] gives sign-in, scans
    /// and fetches, so a staging or mock endpoint reaches every entrypoint.
    #[must_use]
    pub fn from_config(config: &serde_json::Value) -> Self {
        Self::with_graphql_url(crate::guest::resolve_graphql_url(config))
    }

    /// Searches the public catalog.
    ///
    /// # Errors
    ///
    /// Returns an error when a storefront request or its parse fails and the
    /// method cannot fall back. Some lookups fail soft and only yield fewer
    /// results (or none), so an empty result does not prove the store has none.
    pub async fn search_catalog(
        &self,
        opts: &CatalogSearchOpts,
    ) -> bookclerk_storefront::Result<Vec<CatalogHit>> {
        let q = opts.query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let limit = opts.effective_limit();
        let preferred_lang = opts
            .language
            .as_deref()
            .and_then(bookclerk_storefront::normalize_language);
        // Slight over-fetch when filtering by language so dropped Spanish
        // (etc.) rows don't starve the page — keep this modest for latency.
        let fetch_limit = language_fetch_limit(limit, preferred_lang.is_some());
        let client = ChirpClient::new(&self.graphql_url);
        if opts.field == Some(CatalogSearchField::Series) {
            if let Ok(Some(catalog)) = client.resolve_series_catalog(q).await {
                let origin = format!("chirp series (“{}”)", catalog.series.name);
                return Ok(catalog
                    .audiobooks
                    .into_iter()
                    .map(|b| catalog_hit(&b, origin.clone()))
                    .filter(|h| language_matches(h.language.as_deref(), preferred_lang.as_deref()))
                    .take(limit)
                    .collect());
            }
            // Fall through to typeahead/search when slug resolve misses.
        }
        let page = opts.page.max(1);
        let mut books = Vec::new();
        // Typeahead is page-1 only; deeper pages use GraphQL search.
        if page <= 1 {
            let tip = client.typeahead(q).await.unwrap_or_default();
            books = tip.audiobooks;
        }
        if books.len() < fetch_limit {
            if let Ok(more) = client.search_catalog(q, page, fetch_limit as u32).await {
                for b in more {
                    // The search row carries the description the typeahead
                    // row leaves out, so it replaces it in place (keeping
                    // the typeahead's order).
                    match books.iter_mut().find(|x| x.id == b.id) {
                        Some(row) => *row = b,
                        None => books.push(b),
                    }
                }
            }
        }
        Ok(books
            .into_iter()
            .map(|b| catalog_hit(&b, String::from("search")))
            .filter(|h| language_matches(h.language.as_deref(), preferred_lang.as_deref()))
            .take(limit)
            .collect())
    }

    /// The catalog record of one Chirp title, with its audio sample
    /// (`catalogDetail` by product id).
    ///
    /// # Arguments
    ///
    /// * `product_id` - Chirp's numeric audiobook id.
    ///
    /// # Returns
    ///
    /// `None` when the id is not numeric or Chirp does not list it.
    ///
    /// # Errors
    ///
    /// Returns an error when the request fails or Chirp's answer is not a
    /// catalog record.
    pub async fn catalog_detail(
        &self,
        product_id: &str,
    ) -> bookclerk_storefront::Result<Option<CatalogHit>> {
        let id = product_id.trim();
        if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        let client = ChirpClient::new(&self.graphql_url);
        match client.audiobook_detail(id).await? {
            Some(answer) => audiobook_detail_record(&answer),
            None => Ok(None),
        }
    }

    /// Finds up to `limit` titles related to `seed` (same author, series, …).
    ///
    /// # Errors
    ///
    /// Returns an error when a storefront request or its parse fails and the
    /// method cannot fall back. Some lookups fail soft and only yield fewer
    /// results (or none), so an empty result does not prove the store has none.
    pub async fn expand_candidates(
        &self,
        seed: &ExpandSeed,
        limit: usize,
    ) -> bookclerk_storefront::Result<Vec<CatalogHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let client = ChirpClient::new(&self.graphql_url);
        let mut hits: Vec<CatalogHit> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        let push = |hits: &mut Vec<CatalogHit>,
                    seen: &mut std::collections::HashSet<String>,
                    book: &CatalogAudiobook,
                    origin: String| {
            if hits.len() >= limit || !seen.insert(book.id.clone()) {
                return;
            }
            hits.push(catalog_hit(book, origin));
        };

        // Chirp-owned seeds: related + series siblings.
        if seed.source.eq_ignore_ascii_case(ID) && !seed.product_id.is_empty() {
            match client.related_audiobooks(&seed.product_id).await {
                Ok(related) => {
                    for book in &related.related {
                        push(
                            &mut hits,
                            &mut seen,
                            book,
                            format!("chirp related to “{}”", seed.title),
                        );
                    }
                    if let Some(series) = related.series {
                        if hits.len() < limit {
                            if let Ok(Some(catalog)) = client.series_catalog(&series.slug).await {
                                for book in &catalog.audiobooks {
                                    push(
                                        &mut hits,
                                        &mut seen,
                                        book,
                                        format!("chirp series (“{}”)", catalog.series.name),
                                    );
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    tracing::debug!(
                        id = %seed.product_id,
                        error = %err,
                        "chirp related lookup failed"
                    );
                }
            }
        }

        // Series title → slug guesses.
        if hits.len() < limit {
            if let Some(series) = seed
                .series
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                match client.resolve_series_catalog(series).await {
                    Ok(Some(catalog)) => {
                        for book in &catalog.audiobooks {
                            push(
                                &mut hits,
                                &mut seen,
                                book,
                                format!("chirp series (“{}”)", catalog.series.name),
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::debug!(series, error = %err, "chirp series resolve failed");
                    }
                }
            }
        }

        // Author → typeahead slug → summary.
        if hits.len() < limit {
            if let Some(author) = primary_author(seed.authors.as_deref()) {
                match client.resolve_author_slug(author).await {
                    Ok(Some(slug)) => match client.author_summary(&slug).await {
                        Ok(Some(catalog)) => {
                            for book in &catalog.audiobooks {
                                push(
                                    &mut hits,
                                    &mut seen,
                                    book,
                                    format!("chirp author ({})", catalog.author.name),
                                );
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            tracing::debug!(slug, error = %err, "chirp author summary failed");
                        }
                    },
                    Ok(None) => {}
                    Err(err) => {
                        tracing::debug!(author, error = %err, "chirp author resolve failed");
                    }
                }
            }
        }

        // Fallback catalog search for non-Chirp seeds.
        if hits.len() < limit && !seed.source.eq_ignore_ascii_case(ID) {
            let q = match primary_author(seed.authors.as_deref()) {
                Some(a) => format!("{} {a}", seed.title),
                None => seed.title.clone(),
            };
            match client.search_catalog(&q, 1, 8).await {
                Ok(books) => {
                    for book in &books {
                        push(
                            &mut hits,
                            &mut seen,
                            book,
                            format!("chirp catalog search (“{}”)", seed.title),
                        );
                    }
                }
                Err(err) => {
                    tracing::debug!(error = %err, "chirp catalog search failed");
                }
            }
        }

        hits.truncate(limit);
        Ok(hits)
    }

    /// Resolves the storefront price and link for a title; `None` when not sold.
    ///
    /// The bare-hint form of [`Self::purchase_answer`].
    ///
    /// # Errors
    ///
    /// As [`Self::purchase_answer`].
    pub async fn purchase_hint(
        &self,
        opts: &PurchaseHintOpts,
    ) -> bookclerk_storefront::Result<Option<SourcePurchaseHint>> {
        self.purchase_answer(opts).await.map(|answer| answer.hint)
    }

    /// Resolves a title's Chirp product and price, with every listing a
    /// title search found.
    ///
    /// A known Chirp product id is priced as it is. Otherwise the title and
    /// author go to the store's typeahead search, and up to
    /// `TITLE_RECORDS` audiobooks come back as priced records (credits,
    /// series, publisher, length and language) for the host to place. The
    /// store's pick is the first one whose title matches, as before records
    /// existed.
    ///
    /// # Errors
    ///
    /// Returns [`bookclerk_storefront::SourceError::RateLimited`] when Chirp
    /// asks to slow down. Other failed lookups are soft, so an empty answer
    /// can also mean the store could not be reached, not only that the
    /// title is not sold.
    pub async fn purchase_answer(
        &self,
        opts: &PurchaseHintOpts,
    ) -> bookclerk_storefront::Result<PricedAnswer> {
        let found = self.find_listings(opts).await?;
        Ok(self
            .price_found(vec![found], std::slice::from_ref(opts))
            .await?
            .into_iter()
            .next()
            .unwrap_or_default())
    }

    /// Finds the query's product, unpriced: its known product id, else what
    /// a typeahead search for its title and author returns.
    ///
    /// # Errors
    ///
    /// Only Chirp's "slow down"; any other failed search finds nothing.
    async fn find_listings(&self, opts: &PurchaseHintOpts) -> bookclerk_storefront::Result<Found> {
        if let Some(pid) = opts
            .product_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok(Found {
                hint: Some(SourcePurchaseHint {
                    product_id: pid.to_string(),
                    title: opts.title.clone(),
                    url: Some(format!("https://www.chirpbooks.com/audiobooks/{pid}")),
                    ..Default::default()
                }),
                records: Vec::new(),
            });
        }
        let title = opts.title.as_deref().unwrap_or("").trim();
        if title.is_empty() {
            return Ok(Found::default());
        }
        let q = match opts
            .authors
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(a) => format!("{title} {a}"),
            None => title.to_string(),
        };
        let tip = match ChirpClient::new(&self.graphql_url).typeahead(&q).await {
            Ok(tip) => tip,
            // The store's "slow down" stops the lookup and reaches the host,
            // which pauses the store.
            Err(crate::error::ChirpError::RateLimited(wait)) => {
                return Err(bookclerk_storefront::SourceError::RateLimited(wait));
            }
            Err(err) => {
                tracing::debug!(error = %err, "chirp typeahead failed");
                crate::client::TypeaheadCatalog::default()
            }
        };
        let mut records: Vec<CatalogHit> = Vec::new();
        let mut hint = None;
        for book in &tip.audiobooks {
            if records.len() >= TITLE_RECORDS {
                break;
            }
            if book.id.trim().is_empty() || records.iter().any(|r| r.product_id == book.id) {
                continue;
            }
            let record = catalog_hit(book, String::from("purchase search"));
            if hint.is_none()
                && chirp_purchase_title_matches(title, book.display_title.as_deref().unwrap_or(""))
            {
                hint = Some(listing_hint(&record));
            }
            records.push(record);
        }
        Ok(Found { hint, records })
    }

    /// Prices what each query found in aliased GraphQL queries of
    /// [`PRICE_BATCH_IDS`], and pairs every record with its own priced hint.
    ///
    /// # Errors
    ///
    /// [`bookclerk_storefront::SourceError::RateLimited`] when Chirp asks to
    /// slow down; any other failed query leaves the rest unpriced.
    async fn price_found(
        &self,
        found: Vec<Found>,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_storefront::Result<Vec<PricedAnswer>> {
        let mut ids: Vec<String> = Vec::new();
        for (found, query) in found.iter().zip(opts) {
            if !query.with_price {
                continue;
            }
            let named = found
                .hint
                .iter()
                .map(|h| &h.product_id)
                .chain(found.records.iter().map(|r| &r.product_id));
            for id in named {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        let mut prices = std::collections::HashMap::new();
        if !ids.is_empty() {
            let client = ChirpClient::new(&self.graphql_url);
            for chunk in ids.chunks(PRICE_BATCH_IDS) {
                match client.audiobook_pricings(chunk).await {
                    Ok(found) => prices.extend(found),
                    Err(crate::error::ChirpError::RateLimited(wait)) => {
                        return Err(bookclerk_storefront::SourceError::RateLimited(wait));
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "chirp batch pricing failed");
                        break;
                    }
                }
            }
        }
        Ok(found
            .into_iter()
            .zip(opts)
            .map(|(found, query)| {
                let priced = |mut hint: SourcePurchaseHint| {
                    if query.with_price {
                        if let Some(pricing) = prices.get(&hint.product_id) {
                            apply_chirp_pricing(&mut hint, pricing);
                        }
                    }
                    hint
                };
                PricedAnswer {
                    hint: found.hint.map(&priced),
                    records: found
                        .records
                        .into_iter()
                        .map(|record| PricedListing {
                            hint: priced(listing_hint(&record)),
                            record,
                        })
                        .collect(),
                }
            })
            .collect())
    }

    /// Resolves purchase hints for several titles, pricing them in one
    /// aliased GraphQL request instead of one per card.
    ///
    /// The bare-hint form of [`Self::purchase_answers`].
    ///
    /// # Errors
    ///
    /// As [`Self::purchase_answers`].
    pub async fn purchase_hints(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_storefront::Result<Vec<Option<SourcePurchaseHint>>> {
        Ok(self
            .purchase_answers(opts)
            .await?
            .into_iter()
            .map(|answer| answer.hint)
            .collect())
    }

    /// Resolves several titles with each title search's records, pricing
    /// every product found in one aliased GraphQL request per
    /// `PRICE_BATCH_IDS` (50) instead of one per card.
    ///
    /// Titles whose Chirp product id is known resolve first, without a
    /// search; the rest are looked up by title until the 5 s `RESOLVE_BUDGET` runs
    /// out, and a title not tried by then answers nothing, which the host
    /// does not take as an answer.
    ///
    /// # Errors
    ///
    /// Returns [`bookclerk_storefront::SourceError::RateLimited`] when Chirp
    /// asks to slow down, during a title lookup or the pricing query; other
    /// failures leave the cards unpriced.
    pub async fn purchase_answers(
        &self,
        opts: &[PurchaseHintOpts],
    ) -> bookclerk_storefront::Result<Vec<PricedAnswer>> {
        self.purchase_answers_within(opts, RESOLVE_BUDGET).await
    }

    /// [`Self::purchase_answers`] with a chosen title-lookup budget.
    ///
    /// # Errors
    ///
    /// As [`Self::purchase_answers`].
    async fn purchase_answers_within(
        &self,
        opts: &[PurchaseHintOpts],
        budget: std::time::Duration,
    ) -> bookclerk_storefront::Result<Vec<PricedAnswer>> {
        let deadline = tokio::time::Instant::now() + budget;
        let known = |q: &PurchaseHintOpts| {
            q.product_id
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
        };
        let mut found: Vec<Found> = std::iter::repeat_with(Found::default)
            .take(opts.len())
            .collect();
        // Known products first, so a slow lookup never costs them a price.
        let mut order: Vec<usize> = (0..opts.len()).collect();
        order.sort_by_key(|&i| !known(&opts[i]));
        for i in order {
            if known(&opts[i]) {
                found[i] = self.find_listings(&opts[i]).await?;
                continue;
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            match tokio::time::timeout_at(deadline, self.find_listings(&opts[i])).await {
                Ok(listings) => found[i] = listings?,
                // Out of lookup time: the rest stay untried.
                Err(_) => break,
            }
        }
        self.price_found(found, opts).await
    }

    /// Lists up to `limit` titles on the storefront's current deals shelf.
    ///
    /// # Errors
    ///
    /// Returns an error when a storefront request or its parse fails and the
    /// method cannot fall back. Some lookups fail soft and only yield fewer
    /// results (or none), so an empty result does not prove the store has none.
    pub async fn list_deals(&self, limit: usize) -> bookclerk_storefront::Result<Vec<CatalogHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let client = ChirpClient::new(&self.graphql_url);
        let mut hits = Vec::new();
        let mut seen = std::collections::HashSet::new();

        match client
            .top_deals(u32::try_from(limit.min(40)).unwrap_or(40))
            .await
        {
            Ok(books) => {
                for book in books {
                    if hits.len() >= limit || !seen.insert(book.id.clone()) {
                        break;
                    }
                    hits.push(catalog_hit(&book, String::from("chirp top deals")));
                }
            }
            Err(err) => tracing::debug!(error = %err, "chirp top deals failed"),
        }

        if hits.len() < limit {
            match client.free_deals().await {
                Ok(books) => {
                    for book in books {
                        if hits.len() >= limit || !seen.insert(book.id.clone()) {
                            break;
                        }
                        hits.push(catalog_hit(&book, String::from("chirp free deals")));
                    }
                }
                Err(err) => tracing::debug!(error = %err, "chirp free deals failed"),
            }
        }

        Ok(hits)
    }
}

/// True on exact fold or a contiguous phrase match when the shorter title is ≥8 chars and ≥55% of the longer.
fn chirp_purchase_title_matches(query: &str, hit_title: &str) -> bool {
    let norm = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    ' '
                }
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let q = norm(query);
    let h = norm(hit_title);
    if q.is_empty() || h.is_empty() {
        return false;
    }
    if q == h {
        return true;
    }
    let (shorter, longer) = if q.chars().count() <= h.chars().count() {
        (q.as_str(), h.as_str())
    } else {
        (h.as_str(), q.as_str())
    };
    if shorter.chars().count() < 8 {
        return false;
    }
    let ratio = shorter.chars().count() as f32 / longer.chars().count() as f32;
    ratio >= 0.55
        && (longer.starts_with(&format!("{shorter} "))
            || longer.ends_with(&format!(" {shorter}"))
            || longer.contains(&format!(" {shorter} ")))
}

/// Reads Chirp's answer to a title detail query (`audiobook(id:)`) as a
/// catalog record with its audio sample. Sans-IO, so the fuzz target and
/// the tests drive the same code as [`ChirpSource::catalog_detail`].
///
/// # Arguments
///
/// * `answer` - The GraphQL answer (`{"data": {"audiobook": …}}`).
///
/// # Returns
///
/// `None` when the answer names no audiobook.
///
/// # Errors
///
/// Returns an error when the audiobook object is not a catalog record (no
/// string `id`, a blank `id`, or a field of the wrong type).
pub fn audiobook_detail_record(
    answer: &serde_json::Value,
) -> bookclerk_storefront::Result<Option<CatalogHit>> {
    match answer.pointer("/data/audiobook") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(book) => {
            let book = serde_json::from_value::<CatalogAudiobook>(book.clone()).map_err(|err| {
                bookclerk_storefront::SourceError::api(format!("chirp detail parse: {err}"))
            })?;
            // A blank id names no product, and the title falls back to it.
            if book.id.trim().is_empty() {
                return Err(bookclerk_storefront::SourceError::api(
                    "chirp detail parse: blank audiobook id",
                ));
            }
            Ok(Some(catalog_hit(&book, String::from("details"))))
        }
    }
}

/// Maps a Chirp catalog audiobook onto a [`CatalogHit`], including duration in minutes.
fn catalog_hit(book: &CatalogAudiobook, origin: String) -> CatalogHit {
    let genres = chirp_genres(book);
    CatalogHit {
        product_id: book.id.clone(),
        title: book.title(),
        credits: {
            let mut credits =
                records::credits_from_display(book.display_authors.as_deref(), CreditRole::Author);
            credits.extend(records::credits_from_display(
                book.display_narrators.as_deref(),
                CreditRole::Narrator,
            ));
            credits
        },
        series_entries: records::series_entries(
            book.series_name().as_deref(),
            book.series_audiobook
                .as_ref()
                .and_then(|s| {
                    s.display_number
                        .clone()
                        .or_else(|| s.number.map(|n| n.to_string()))
                })
                .as_deref(),
        ),
        url: book.url.clone().map(|u| {
            if u.starts_with("http") {
                u
            } else {
                format!("https://www.chirpbooks.com{u}")
            }
        }),
        cover_url: book
            .cover_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        origin,
        subtitle: book.sub_title.clone().filter(|s| !s.trim().is_empty()),
        description: book.description.clone().filter(|s| !s.trim().is_empty()),
        publisher: book.publisher.clone().filter(|s| !s.trim().is_empty()),
        length_minutes: book
            .duration_ms
            .map(|ms| (ms / 60_000) as i64)
            .filter(|n| *n > 0),
        published_at: book.released_on.clone().filter(|s| !s.trim().is_empty()),
        genres,
        language: book
            .language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        identifiers: book
            .cover_url
            .as_deref()
            .and_then(isbn_from_cover_url)
            .and_then(|isbn| records::identifier(IdentifierScheme::Isbn, &isbn, None))
            .into_iter()
            .collect(),
        is_abridged: book.abridged,
        sample_url: book.sample_url.as_deref().and_then(records::sample_url),
        work_kind: bookclerk_storefront::records::WorkKind::Book,
        expression_kind: bookclerk_storefront::records::ExpressionKind::Narration,
        media_kind: bookclerk_storefront::records::MediaKind::Audio,
        ..Default::default()
    }
}

/// The ISBN a Chirp cover image is named after, when it is named after one.
///
/// Chirp's catalog lists no ISBN, but it files a publisher's cover under the
/// edition's ISBN-13 (`…/cover_images/hachette/9781600245497.jpg`), the same
/// audio ISBN Libro.fm and Audible list. A file name that is not thirteen
/// digits starting `978` or `979` with a valid check digit (Chirp's own
/// numeric ids, such as `…/cover_images/spotify/170469.jpg`) gives none.
///
/// # Arguments
///
/// * `url` - The cover image URL Chirp returned.
///
/// # Returns
///
/// The ISBN-13, or `None`.
fn isbn_from_cover_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let file = path.rsplit('/').next()?;
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let digits: Vec<u32> = stem
        .chars()
        .map(|c| c.to_digit(10))
        .collect::<Option<_>>()?;
    if digits.len() != 13 || !(stem.starts_with("978") || stem.starts_with("979")) {
        return None;
    }
    let weighted: u32 = digits
        .iter()
        .take(12)
        .zip([1, 3].into_iter().cycle())
        .map(|(d, w)| d * w)
        .sum();
    let check = (10 - weighted % 10) % 10;
    (digits.get(12) == Some(&check)).then(|| stem.to_string())
}

/// Chirp's promoted tags as flat genre labels, one per non-empty display
/// name.
///
/// # Arguments
///
/// * `book` - The catalog audiobook.
///
/// # Returns
///
/// The labels; empty when the book has no named tags.
fn chirp_genres(book: &CatalogAudiobook) -> Vec<bookclerk_plugin_sdk::GenreLabel> {
    book.promoted_tags
        .iter()
        .filter_map(|t| t.display_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(bookclerk_plugin_sdk::GenreLabel::flat)
        .collect()
}

/// Keep preferred language; drop known others; keep unknown/missing.
fn language_matches(hit_language: Option<&str>, preferred: Option<&str>) -> bool {
    let Some(pref) = preferred else {
        return true;
    };
    match hit_language.and_then(bookclerk_storefront::normalize_language) {
        None => true,
        Some(code) => code == pref,
    }
}

/// First non-empty author token split on comma, semicolon, or ampersand.
fn primary_author(authors: Option<&str>) -> Option<&str> {
    authors?
        .split([',', ';', '&'])
        .map(str::trim)
        .find(|s| !s.is_empty())
}

/// Sets USD cents/label (and optional purchase URL) from Chirp product pricing; no-op when unparseable.
fn apply_chirp_pricing(
    hint: &mut SourcePurchaseHint,
    pricing: &crate::client::ChirpProductPricing,
) {
    let label = pricing.discount_price.trim();
    let (cents, label) = if pricing.is_free_listing
        || label.eq_ignore_ascii_case("free")
        || label.eq_ignore_ascii_case("free!")
        || pricing.discounted_price_cents == Some(0)
    {
        (0_i64, String::from("FREE"))
    } else if let Some(c) = pricing.discounted_price_cents.filter(|c| *c > 0) {
        let display = if label.is_empty() {
            format!("${}.{:02}", c / 100, (c % 100).unsigned_abs())
        } else {
            label.to_string()
        };
        (c, display)
    } else if let Some(c) = parse_money_label_to_cents(label) {
        (c, label.to_string())
    } else {
        return;
    };
    hint.price_cents = Some(cents.max(0));
    hint.currency = Some(String::from("USD"));
    hint.price_label = Some(label);
    if let Some(url) = pricing.purchase_url.clone() {
        hint.url = Some(if url.starts_with("http") {
            url
        } else {
            format!("https://www.chirpbooks.com{url}")
        });
    }
}

/// Parses `$12.34` / `FREE` into integer cents; commas ignored, first number wins.
fn parse_money_label_to_cents(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("free") || s.eq_ignore_ascii_case("free!") {
        return Some(0);
    }
    let mut num = String::new();
    let mut seen_dot = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else if c == '.' && !seen_dot {
            num.push('.');
            seen_dot = true;
        } else if c == ',' {
            continue;
        } else if !num.is_empty() {
            break;
        }
    }
    if num.is_empty() {
        return None;
    }
    let amount: f64 = num.parse().ok()?;
    Some((amount * 100.0).round() as i64)
}

/// Rows to request for a page of `limit` hits.
///
/// A language filter drops rows after the fetch, so it asks for up to 8 more
/// (capped at 40 for latency), but never fewer than `limit` itself.
fn language_fetch_limit(limit: usize, filtered: bool) -> usize {
    if filtered {
        limit.saturating_add(8).min(limit.max(40))
    } else {
        limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{CatalogAudiobook, CatalogTag};

    /// Search options for `query` with a page of `limit` results.
    fn search(query: &str, limit: usize) -> CatalogSearchOpts {
        CatalogSearchOpts {
            query: query.into(),
            region: "us".into(),
            limit,
            page: 1,
            sort: bookclerk_storefront::CatalogSearchSort::Relevance,
            field: None,
            language: None,
        }
    }

    /// A related-titles seed with no optional fields set.
    fn seed() -> ExpandSeed {
        ExpandSeed {
            source: "chirp".into(),
            product_id: "1".into(),
            title: "Title".into(),
            authors: None,
            narrators: None,
            series: None,
            series_asin: None,
            asin: None,
            isbn: None,
            region: "us".into(),
        }
    }

    #[test]
    fn language_over_fetch_never_drops_below_the_page() {
        assert_eq!(language_fetch_limit(10, false), 10);
        assert_eq!(language_fetch_limit(10, true), 18);
        assert_eq!(language_fetch_limit(35, true), 40);
        assert_eq!(language_fetch_limit(50, true), 50);
        assert_eq!(language_fetch_limit(usize::MAX, true), usize::MAX);
    }

    /// With no lookup time left, a title without a product id is left
    /// untried while a known product still resolves, without calling Chirp.
    #[tokio::test]
    async fn known_products_resolve_before_the_lookup_budget() {
        let source = ChirpSource::with_graphql_url("http://127.0.0.1:9/graphql");
        let by_title = PurchaseHintOpts {
            title: Some("Title Only".into()),
            region: "us".into(),
            ..PurchaseHintOpts::default()
        };
        let known = PurchaseHintOpts {
            product_id: Some("42".into()),
            region: "us".into(),
            ..PurchaseHintOpts::default()
        };
        let answers = source
            .purchase_answers_within(&[by_title, known], std::time::Duration::ZERO)
            .await
            .unwrap();
        assert!(answers[0].hint.is_none());
        assert!(answers[0].records.is_empty());
        assert_eq!(answers[1].hint.as_ref().unwrap().product_id, "42");
    }

    #[tokio::test]
    async fn empty_requests_answer_without_calling_the_store() {
        // These inputs return before any request; the unroutable URL keeps
        // the test offline if that ever regresses.
        let source = ChirpSource::with_graphql_url("http://127.0.0.1:9/graphql");
        assert!(source
            .search_catalog(&search("  ", 10))
            .await
            .expect("blank")
            .is_empty());
        assert!(source
            .search_catalog(&search("dune", 0))
            .await
            .expect("zero")
            .is_empty());
        assert!(source
            .expand_candidates(&seed(), 0)
            .await
            .expect("expand")
            .is_empty());
        assert!(source.list_deals(0).await.expect("deals").is_empty());
    }

    #[test]
    fn catalog_hit_maps_genres_language_abridged() {
        let book = CatalogAudiobook {
            id: "249058".into(),
            display_title: Some("The Black Ice".into()),
            display_authors: Some("Michael Connelly".into()),
            display_narrators: Some("Dick Hill".into()),
            url: Some("/audiobooks/249058".into()),
            cover_url: None,
            series_audiobook: None,
            sub_title: None,
            description: None,
            publisher: Some("Brilliance Audio".into()),
            duration_ms: Some(40_260_000),
            released_on: None,
            language: Some("English".into()),
            abridged: Some(false),
            sample_url: Some(
                "https://audio.chirpbooks.com/audio/1/2.m4a?Expires=1&Signature=x".into(),
            ),
            promoted_tags: vec![
                CatalogTag {
                    display_name: Some("Thrillers".into()),
                },
                CatalogTag {
                    display_name: Some("Crime Fiction & Mysteries".into()),
                },
            ],
        };
        let hit = catalog_hit(&book, "search".into());
        assert_eq!(
            hit.genres,
            vec![
                bookclerk_plugin_sdk::GenreLabel::flat("Thrillers"),
                bookclerk_plugin_sdk::GenreLabel::flat("Crime Fiction & Mysteries"),
            ]
        );
        assert_eq!(hit.language.as_deref(), Some("English"));
        assert_eq!(hit.is_abridged, Some(false));
        assert_eq!(hit.length_minutes, Some(671));
        assert_eq!(
            hit.sample_url.as_deref(),
            Some("https://audio.chirpbooks.com/audio/1/2.m4a?Expires=1&Signature=x")
        );
    }

    #[test]
    fn a_cover_named_after_an_isbn_gives_the_hit_that_isbn() {
        let cover = |url: &str| isbn_from_cover_url(url);
        assert_eq!(
            cover("https://img.chirpbooks.com/image/upload/f_jpg,q_auto:eco,w_200,h_200/v1790151929/cover_images/hachette/9781600245497.jpg")
                .as_deref(),
            Some("9781600245497")
        );
        assert_eq!(
            cover("https://img.chirpbooks.com/x/cover_images/podium/9798895397145.jpg?v=2")
                .as_deref(),
            Some("9798895397145")
        );
        // Chirp's own ids, a bad check digit and a non-ISBN prefix give none.
        assert_eq!(
            cover("https://img.chirpbooks.com/x/cover_images/spotify/170469.jpg"),
            None
        );
        assert_eq!(
            cover("https://img.chirpbooks.com/x/9781600245498.jpg"),
            None
        );
        assert_eq!(
            cover("https://img.chirpbooks.com/x/1231600245497.jpg"),
            None
        );
        assert_eq!(
            cover("https://img.chirpbooks.com/x/grmmdbcdmbalonsmlzgi.jpg"),
            None
        );
        assert_eq!(cover(""), None);

        let book = CatalogAudiobook {
            id: "279927".into(),
            display_title: Some("First Family".into()),
            display_authors: Some("David Baldacci".into()),
            display_narrators: Some("Ron McLarty".into()),
            url: None,
            cover_url: Some(
                "https://img.chirpbooks.com/image/upload/v1/cover_images/hachette/9781600245497.jpg"
                    .into(),
            ),
            series_audiobook: None,
            sub_title: None,
            description: None,
            publisher: None,
            duration_ms: Some(52_283_091),
            released_on: None,
            language: Some("English".into()),
            abridged: Some(false),
            promoted_tags: Vec::new(),
            sample_url: None,
        };
        let hit = catalog_hit(&book, "search".into());
        assert_eq!(hit.isbn().as_deref(), Some("9781600245497"));
    }

    #[test]
    fn language_matches_drops_spanish_when_english_preferred() {
        assert!(language_matches(Some("English"), Some("en")));
        assert!(!language_matches(Some("Spanish"), Some("en")));
        assert!(language_matches(None, Some("en")));
        assert!(language_matches(Some("Spanish"), None));
    }
}
