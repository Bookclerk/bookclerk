//! Public Audible catalog helpers for Discover (`search_catalog` / expand / purchase).
//!
//! Uses [`bookclerk_audible_catalog`] public catalog HTTP — no account required.

use bookclerk_audible_catalog::{
    catalog_origin, fetch_audible_catalog_reviews_page_at, fetch_contributor,
    fetch_products_by_asins, fetch_series_listing, is_valid_asin, normalize_region,
    parse_catalog_price, public_http_client, region_tld, search_catalog_by_genre_name,
    search_catalog_by_narrator, search_catalog_by_series_asin, search_catalog_products,
    search_catalog_products_paged, search_catalog_products_paged_at, search_catalog_storefront,
    search_category_bestsellers_at, search_similar_products, CatalogError, CatalogPrice,
    CatalogProduct, CatalogReview, CatalogReviewsSort, ContributorProfile, GenreRung,
};
use bookclerk_plugin_sdk::{
    CustomerReview, CustomerReviewSort, CustomerReviews, GenreLabel, GenreLabelPiece,
    ListReviewsParams, MAX_CUSTOMER_REVIEWS, MAX_CUSTOMER_REVIEW_FIELD_BYTES,
    MAX_CUSTOMER_REVIEW_TEXT_BYTES, MAX_STAR_RATING,
};
use bookclerk_storefront::records::{self, CreditRole, IdentifierScheme};
use bookclerk_storefront::{
    CatalogHit, CatalogSearchField, CatalogSearchOpts, ExpandSeed, PricedAnswer, PricedListing,
    PurchaseHintOpts, SourceError, SourcePurchaseHint,
};
use serde_json::Value;

/// Turns Audible's genre ladders into ABI genre labels, each ladder whole
/// with Audible's category node ids as source ids.
///
/// # Arguments
///
/// * `ladders` - The ladders as the catalog crate read them.
///
/// # Returns
///
/// One label per ladder, broadest rung first.
pub(crate) fn genre_labels(ladders: &[Vec<GenreRung>]) -> Vec<GenreLabel> {
    ladders
        .iter()
        .map(|ladder| GenreLabel {
            path: ladder
                .iter()
                .map(|rung| GenreLabelPiece {
                    name: rung.name.clone(),
                    source_id: rung.id.clone(),
                })
                .collect(),
        })
        .collect()
}

/// Search the public Audible catalog for Discover typeahead / paged browse.
///
/// When [`CatalogSearchOpts::field`] is set, uses storefront-native filters
/// (`author=` / `narrator=` / series-name filter / Genres `category_id`) so facet
/// links return the right catalog slice. General queries use `keywords=` only
/// and preserve Audible relevance order (host merge soft-prefers language).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn search_catalog(
    opts: &CatalogSearchOpts,
) -> bookclerk_storefront::Result<Vec<CatalogHit>> {
    let q = opts.query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let limit = opts.effective_limit();
    let http =
        public_http_client().map_err(|e| bookclerk_storefront::SourceError::api(e.to_string()))?;
    let region = normalize_region(&opts.region);
    let fetch_limit = catalog_fetch_limit(limit);
    let page = opts.page.max(1);
    let products_sort = opts.sort.audible_products_sort_by();
    let storefront_sort = opts.sort.audible_catalog_search_sort();
    // Always request ratings so Discover can filter (min_rating) and sort by
    // rating without a second round-trip.
    let with_rating = true;

    let products = match opts.field {
        Some(CatalogSearchField::Author) => {
            // Author facet: keep products `author=` filter (storefront search
            // ignores lone author= and returns unrelated bestsellers).
            search_catalog_products_paged(
                &http,
                &region,
                "",
                Some(q),
                None,
                None,
                None,
                None,
                page,
                products_sort,
                true,
                fetch_limit,
                with_rating,
            )
            .await
        }
        Some(CatalogSearchField::Narrator) => {
            search_catalog_products_paged(
                &http,
                &region,
                "",
                None,
                None,
                Some(q),
                None,
                None,
                page,
                products_sort,
                true,
                fetch_limit,
                with_rating,
            )
            .await
        }
        Some(CatalogSearchField::Series) => {
            // Storefront search recalls series volumes that `/catalog/products`
            // keyword filters miss (e.g. A Song of Ice and Fire).
            search_catalog_storefront(
                &http,
                &region,
                q,
                page,
                storefront_sort,
                true,
                fetch_limit,
                with_rating,
            )
            .await
        }
        Some(CatalogSearchField::Genre) => {
            search_catalog_by_genre_name(
                &http,
                &region,
                q,
                page,
                products_sort,
                fetch_limit,
                with_rating,
            )
            .await
        }
        None => {
            // Website-equivalent storefront search. `/catalog/products?keywords=`
            // does not surface many purchasable titles that still resolve by ASIN
            // (verified: B002UZZ93G *A Game of Thrones*).
            search_catalog_storefront(
                &http,
                &region,
                q,
                page,
                storefront_sort,
                true,
                fetch_limit,
                with_rating,
            )
            .await
        }
    }
    .map_err(catalog_error)?;

    let mut hits: Vec<CatalogHit> = products
        .into_iter()
        .filter(|p| !p.asin.trim().is_empty())
        .take(limit)
        .map(|p| product_to_hit(p, String::from("search")))
        .collect();
    // Audible's order is meaningful for every sort it is asked for (its
    // relevance and bestseller rankings), so each hit carries its rank and
    // catalog search can merge it with other stores.
    opts.stamp_rank_hints(&mut hits);
    Ok(hits)
}

/// How many similar titles to ask Audible for per seed.
const SIMILAR_TITLES: usize = 20;

/// Share of an expansion's answer the seed's author may fill, as a
/// divisor of the limit: 3 is a third. The rest stays for the titles
/// Audible's listeners also enjoyed, so a prolific author's catalog does
/// not crowd out books by other people that are like the seed.
const AUTHOR_SHARE: usize = 3;

/// Share of an expansion's answer the best sellers of the seed's genres
/// may fill, as a divisor of the limit: 3 is a third.
const GENRE_SHARE: usize = 3;

/// Expansion hits in the order they were found, one per ASIN.
#[derive(Default)]
struct OrderedHits {
    /// Upper-cased ASINs already kept.
    seen: std::collections::HashSet<String>,
    /// Kept hits, first found first.
    hits: Vec<CatalogHit>,
}

impl OrderedHits {
    /// Number of hits kept so far.
    fn len(&self) -> usize {
        self.hits.len()
    }

    /// Keeps `p` as a hit found by `origin`, unless it has no ASIN or an
    /// earlier source already found it (the earlier, stronger origin wins).
    fn push(&mut self, p: CatalogProduct, origin: impl FnOnce() -> String) {
        if p.asin.trim().is_empty() {
            return;
        }
        if self.seen.insert(p.asin.to_ascii_uppercase()) {
            self.hits.push(product_to_hit(p, origin()));
        }
    }

    /// [`Self::push`] each of `products` while fewer than `room` of them
    /// were kept by this call: one source of an expansion leaves the rest
    /// of the answer to the others.
    fn push_upto(
        &mut self,
        products: impl IntoIterator<Item = CatalogProduct>,
        room: usize,
        origin: impl Fn() -> String,
    ) {
        let start = self.len();
        for p in products {
            if self.len() - start >= room {
                break;
            }
            self.push(p, &origin);
        }
    }

    /// The first `limit` hits, in the order they were found.
    fn into_hits(self, limit: usize) -> Vec<CatalogHit> {
        let mut hits = self.hits;
        hits.truncate(limit);
        hits
    }
}

/// The seed's Audible ASIN: its own ASIN, or its product id when the seed is
/// an Audible title whose id has an ASIN's shape.
fn seed_audible_asin(seed: &ExpandSeed) -> Option<&str> {
    seed.asin
        .as_deref()
        .map(str::trim)
        .filter(|s| is_valid_asin(s))
        .or_else(|| {
            let pid = seed.product_id.trim();
            (seed.source.eq_ignore_ascii_case("audible") && is_valid_asin(pid)).then_some(pid)
        })
}

/// The seed's own entry in the catalog at `origin`, looked up by its
/// ASIN: its genre ladders tell which narrator titles and genre neighbours
/// fit it. `None` when it has no ASIN, the catalog does not know it, or
/// the lookup fails.
async fn seed_product(
    http: &bookclerk_plugin_sdk::http::Client,
    origin: &str,
    seed: &ExpandSeed,
) -> Option<CatalogProduct> {
    let asin = seed_audible_asin(seed)?;
    match fetch_products_by_asins(http, origin, &[asin]).await {
        Ok(products) => products
            .into_iter()
            .find(|p| p.asin.eq_ignore_ascii_case(asin)),
        Err(err) => {
            tracing::debug!(asin, error = %err, "audible seed lookup failed");
            None
        }
    }
}

/// The seed's catalog entry, looked up at most once per expansion.
struct SeedLookup<'a> {
    /// The seed being expanded.
    seed: &'a ExpandSeed,
    /// Catalog origin it is looked up at.
    origin: &'a str,
    /// The answer once looked up (`Some(None)`: looked up, not known).
    found: Option<Option<CatalogProduct>>,
}

impl SeedLookup<'_> {
    /// The seed's catalog entry, looked up on the first call.
    async fn get(&mut self, http: &bookclerk_plugin_sdk::http::Client) -> Option<&CatalogProduct> {
        if self.found.is_none() {
            self.found = Some(seed_product(http, self.origin, self.seed).await);
        }
        self.found.as_ref().and_then(Option::as_ref)
    }
}

/// More titles read by `narrator`, kept only when a title shares a
/// top-level genre with the seed (`seed_roots`): narrators also record
/// children's books, and a voice in common does not make a thriller's
/// listener want *Llama Llama Red Pajama*. A seed whose genres are unknown
/// gets none, without searching.
///
/// # Errors
///
/// Returns the narrator search's error.
async fn narrator_matches(
    http: &bookclerk_plugin_sdk::http::Client,
    region: &str,
    seed_roots: &[String],
    narrator: &str,
) -> bookclerk_audible_catalog::Result<Vec<CatalogProduct>> {
    if seed_roots.is_empty() {
        return Ok(Vec::new());
    }
    let products = search_catalog_by_narrator(http, region, narrator).await?;
    Ok(products
        .into_iter()
        .filter(|p| shares_genre_root(&p.genre_roots, seed_roots))
        .collect())
}

/// Most genre leaves of a seed whose best sellers an expansion asks for.
/// Audible files a book under several ladders, the first often a broad
/// one (*Literary Fiction*), so a few are asked and the host orders what
/// they bring by how close it is to the seed.
const GENRE_LEAVES: usize = 3;

/// Extra best sellers asked of each genre beyond those an expansion keeps,
/// to make up for the seed's own author's books, which are left out.
const GENRE_SPARE: usize = 10;

/// Whether an Audible category files books by what they are tied to
/// (*Movie, TV & Video Game Tie-Ins*) rather than what they are about:
/// its best sellers are franchise books whatever the seed is.
fn is_tie_in_category(name: &str) -> bool {
    name.to_ascii_lowercase().contains("tie-in")
}

/// The narrowest genre of each of `product`'s ladders that has a category
/// id (*Alternate History* under *Science Fiction*), each once, at most
/// [`GENRE_LEAVES`], deepest first and in ladder order among equals:
/// `(id, name)`. A ladder that ends in a tie-in category
/// ([`is_tie_in_category`]) brings none.
fn genre_leaves(product: &CatalogProduct) -> Vec<(String, String)> {
    let mut leaves: Vec<(usize, String, String)> = Vec::new();
    for ladder in &product.genre_ladders {
        let Some((depth, id, name)) = ladder.iter().enumerate().rev().find_map(|(at, rung)| {
            let id = rung.id.as_deref()?.trim();
            (!id.is_empty()).then_some((at, id, rung.name.as_str()))
        }) else {
            continue;
        };
        if is_tie_in_category(name) || leaves.iter().any(|(_, known, _)| known == id) {
            continue;
        }
        leaves.push((depth, id.to_string(), name.to_string()));
    }
    // Stable: equal depths keep their ladder order.
    leaves.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));
    leaves
        .into_iter()
        .take(GENRE_LEAVES)
        .map(|(_, id, name)| (id, name))
        .collect()
}

/// The best sellers of the seed's narrowest genres ([`genre_leaves`]) that
/// are not by its first author and are not the seed: books like it by other
/// people, which neither the author search nor, for an author whose
/// listeners stay with them, the similar titles give. At most `per_genre`
/// from each genre, the genres taking turns; each comes with its origin,
/// and a failed listing is skipped.
async fn genre_neighbours(
    http: &bookclerk_plugin_sdk::http::Client,
    origin: &str,
    seed: &ExpandSeed,
    seed_product: &CatalogProduct,
    per_genre: usize,
) -> Vec<(CatalogProduct, String)> {
    let author = primary_person(seed.authors.as_deref()).map(str::to_lowercase);
    let mut lists: Vec<std::collections::VecDeque<(CatalogProduct, String)>> = Vec::new();
    for (id, name) in genre_leaves(seed_product) {
        // The seed's own author often sells best in its genre: ask for
        // enough that their books can be left out.
        let ask = per_genre.saturating_add(GENRE_SPARE);
        match search_category_bestsellers_at(http, origin, &id, ask).await {
            Ok(products) => {
                let found = products
                    .into_iter()
                    .filter(|p| !p.asin.eq_ignore_ascii_case(&seed_product.asin))
                    .filter(|p| {
                        let by_author = author.as_deref().is_some_and(|author| {
                            p.authors.as_deref().is_some_and(|names| {
                                names
                                    .split([',', ';', '&'])
                                    .any(|n| n.trim().eq_ignore_ascii_case(author))
                            })
                        });
                        !by_author
                    })
                    .take(per_genre)
                    .map(|p| (p, format!("audible related genre ({name})")));
                lists.push(found.collect());
            }
            Err(err) => {
                tracing::debug!(category = %id, error = %err, "audible genre listing failed");
            }
        }
    }
    // The genres take turns, so a cut keeps some of each.
    let mut out = Vec::new();
    loop {
        let before = out.len();
        for list in &mut lists {
            out.extend(list.pop_front());
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Whether a title filed under `roots` shares a top-level genre with a
/// seed filed under `seed_roots` (names compared without case). A title
/// with no genres shares none.
fn shares_genre_root(roots: &[String], seed_roots: &[String]) -> bool {
    roots
        .iter()
        .any(|r| seed_roots.iter().any(|s| s.eq_ignore_ascii_case(r)))
}

/// Origin shown for a title Audible lists as similar to `seed_title`.
fn similar_origin(seed_title: &str) -> String {
    format!("audible related titles (“{seed_title}”)")
}

/// Expand author / series / narrator / series-ASIN candidates from a taste seed.
///
/// The seed's series comes first, then its author's books (at most a
/// third of `limit`), the best sellers of its narrowest genres by other
/// authors (at most a third), the titles Audible's listeners also enjoyed, and
/// its narrator's books.
///
/// Soft-fails individual HTTP calls; budgets returned hits by `limit`.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn expand_candidates(
    seed: &ExpandSeed,
    limit: usize,
) -> bookclerk_storefront::Result<Vec<CatalogHit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let http = match public_http_client() {
        Ok(c) => c,
        Err(_) => return Ok(Vec::new()),
    };
    let region = if seed.region.trim().is_empty() {
        String::from("us")
    } else {
        normalize_region(&seed.region)
    };
    let mut by_asin = OrderedHits::default();

    let push = |by_asin: &mut OrderedHits, p: CatalogProduct, origin: String| {
        by_asin.push(p, || origin);
    };

    // Exact series ASIN listing (strongest series signal).
    if let Some(series_asin) = seed
        .series_asin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match search_catalog_by_series_asin(&http, &region, series_asin).await {
            Ok(products) => {
                // A title the listing returns without a series keeps none:
                // the listing also returns loose matches (other editions,
                // unrelated titles), and stamping the seed's series on them
                // files them under a series they are not in.
                for p in products {
                    push(
                        &mut by_asin,
                        p,
                        format!("audible series ASIN ({series_asin})"),
                    );
                }
            }
            Err(err) => {
                tracing::debug!(
                    series_asin,
                    error = %err,
                    "audible series_asin search failed"
                );
            }
        }
    }

    // More by same author.
    if by_asin.len() < limit {
        if let Some(author) = primary_person(seed.authors.as_deref()) {
            match search_catalog_products(&http, &region, "", Some(author), None).await {
                Ok(products) => {
                    let room = limit
                        .div_ceil(AUTHOR_SHARE)
                        .min(limit.saturating_sub(by_asin.len()));
                    let products = products.into_iter().map(|mut p| {
                        if p.authors.is_none() {
                            p.authors = Some(author.to_string());
                        }
                        p
                    });
                    by_asin.push_upto(products, room, || {
                        format!("audible author search ({author})")
                    });
                }
                Err(err) => {
                    tracing::debug!(author, error = %err, "audible author search failed");
                }
            }
        }
    }

    // Series keyword expansion when we lack series_asin.
    if by_asin.len() < limit && seed.series_asin.as_deref().is_none_or(str::is_empty) {
        if let Some(series) = seed
            .series
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match search_catalog_products(&http, &region, "", None, Some(series)).await {
                Ok(products) => {
                    // The keyword search also returns loose matches, so keep
                    // only titles whose own series is the one searched for.
                    for p in products {
                        if !same_series(p.series.as_deref(), series) {
                            continue;
                        }
                        push(
                            &mut by_asin,
                            p,
                            format!("audible series search (“{series}”)"),
                        );
                    }
                }
                Err(err) => {
                    tracing::debug!(series, error = %err, "audible series search failed");
                }
            }
        }
    }

    let origin = catalog_origin(&region);
    let mut lookup = SeedLookup {
        seed,
        origin: &origin,
        found: None,
    };

    // Best sellers of the seed's narrowest genres by other authors: books
    // like it that an author whose listeners stay with them (every title
    // Audible lists as like *The Man in the High Castle* is by Philip K.
    // Dick) would otherwise leave out.
    if by_asin.len() < limit {
        if let Some(product) = lookup.get(&http).await {
            let room = limit
                .div_ceil(GENRE_SHARE)
                .min(limit.saturating_sub(by_asin.len()));
            // Each genre may fill the room alone (a seed may have one
            // useful genre); taking turns keeps some of each when it has
            // several.
            let per_genre = room.max(1);
            let found = genre_neighbours(&http, &origin, seed, product, per_genre).await;
            let start = by_asin.len();
            for (p, why) in found {
                if by_asin.len() - start >= room {
                    break;
                }
                by_asin.push(p, || why);
            }
        }
    }

    // When the seed is an Audible ASIN (or product_id looks like one) and we
    // still have room, add the titles Audible's listeners also enjoyed,
    // before the narrator's: they are the books most like the seed, and
    // often by someone else. A keyword search on the seed's title matched
    // words, not books (*The Great Hunt* brought *Turkey Hunting for Kids*).
    if by_asin.len() < limit {
        if let Some(seed_asin) = seed_audible_asin(seed) {
            match search_similar_products(&http, &region, seed_asin, SIMILAR_TITLES).await {
                Ok(products) => {
                    for p in products {
                        by_asin.push(p, || similar_origin(&seed.title));
                    }
                }
                Err(err) => {
                    tracing::debug!(error = %err, "audible similar titles lookup failed");
                }
            }
        }
    }

    // More read by the same narrator, in the seed's genres only.
    if by_asin.len() < limit {
        if let Some(narrator) = primary_person(seed.narrators.as_deref()) {
            let roots = lookup
                .get(&http)
                .await
                .map(|p| p.genre_roots.clone())
                .unwrap_or_default();
            match narrator_matches(&http, &region, &roots, narrator).await {
                Ok(products) => {
                    for p in products {
                        push(
                            &mut by_asin,
                            p,
                            format!("audible narrator search ({narrator})"),
                        );
                    }
                }
                Err(err) => {
                    tracing::debug!(narrator, error = %err, "audible narrator search failed");
                }
            }
        }
    }

    // Keep the order the sources were asked in (series, author, genre
    // neighbours, similar titles, narrator), so the cut drops the weakest
    // signals first.
    Ok(by_asin.into_hits(limit))
}

/// Resolve a purchase / catalog URL (optionally with live price).
///
/// The bare-hint form of [`purchase_answer`]: its pick, without the
/// title-search records.
///
/// # Errors
///
/// As [`purchase_answer`].
pub async fn purchase_hint(
    opts: &PurchaseHintOpts,
) -> bookclerk_storefront::Result<Option<SourcePurchaseHint>> {
    purchase_answer(opts).await.map(|answer| answer.hint)
}

/// Resolve a title's Audible product and price, with every listing a title
/// search found.
///
/// - A known ASIN (the query's `asin`, else an ASIN-shaped `product_id`) is
///   priced as it is, with no search. This is the exact ASIN lookup the
///   store declares ([`bookclerk_storefront::PriceLookup::Asin`]).
/// - Otherwise the title and author are searched (the ISBN as keywords
///   when that misses or there is no title), and up to [`TITLE_RECORDS`]
///   listings are returned as priced records, each with its own ASIN,
///   credits and series, for the host to place. The first is also the
///   store's pick, so a host that reads only the hint still gets one.
///
/// # Errors
///
/// Returns [`SourceError::RateLimited`] when Audible asks to slow down
/// while pricing. A failed search answers what else was found, marked
/// `incomplete` when that is nothing.
pub async fn purchase_answer(
    opts: &PurchaseHintOpts,
) -> bookclerk_storefront::Result<PricedAnswer> {
    let found = find_listings(opts).await?;
    Ok(price_found(vec![found], std::slice::from_ref(opts))
        .await?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// Most listings one title search answers as records. A page of cards
/// stays within a couple of [`PRICE_BATCH_ASINS`] price requests.
pub const TITLE_RECORDS: usize = 10;

/// What one query found, before pricing.
#[derive(Debug, Default)]
struct Found {
    /// The store's pick for the query.
    hint: Option<SourcePurchaseHint>,
    /// Every listing a title search found, best first; empty when the
    /// query named its ASIN.
    records: Vec<CatalogHit>,
    /// The title was not looked up, or Audible did not answer the search.
    incomplete: bool,
}

impl Found {
    /// A title no search has been finished for yet.
    fn untried() -> Self {
        Self {
            incomplete: true,
            ..Self::default()
        }
    }
}

/// A hint for `asin`, linking its product page in `region`.
fn asin_hint(asin: &str, title: Option<&str>, region: &str) -> SourcePurchaseHint {
    SourcePurchaseHint {
        product_id: asin.to_string(),
        title: title.map(str::to_string),
        url: Some(format!(
            "https://www.audible{}/pd/{}",
            region_host_suffix(region),
            asin
        )),
        ..Default::default()
    }
}

/// Finds the query's product, unpriced: its known ASIN, else the listings
/// a title (then ISBN keyword) search returns.
///
/// Searches fail soft: when nothing was found and a search failed, the
/// answer is marked incomplete rather than taken for "not sold here".
async fn find_listings(opts: &PurchaseHintOpts) -> bookclerk_storefront::Result<Found> {
    let region = normalize_region(&opts.region);
    let title = opts
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(asin) = known_asin(opts) {
        return Ok(Found {
            hint: Some(asin_hint(&asin, title, &region)),
            records: Vec::new(),
            incomplete: false,
        });
    }
    let author = opts
        .authors
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let isbn = opts
        .isbn
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Ok(http) = public_http_client() else {
        return Ok(Found::untried());
    };
    let mut products = Vec::new();
    let mut failed = false;
    if let Some(t) = title {
        match search_catalog_products(&http, &region, t, author, None).await {
            Ok(found) => products = found,
            Err(err @ CatalogError::RateLimited(_)) => return Err(catalog_error(err)),
            Err(err) => {
                failed = true;
                tracing::debug!(error = %err, "audible catalog title search failed");
            }
        }
    }
    if products.is_empty() {
        if let Some(isbn) = isbn {
            match search_catalog_products(&http, &region, "", None, Some(isbn)).await {
                Ok(found) => products = found,
                Err(err @ CatalogError::RateLimited(_)) => return Err(catalog_error(err)),
                Err(err) => {
                    failed = true;
                    tracing::debug!(error = %err, "audible isbn keyword search failed");
                }
            }
        }
    }
    let records = listing_records(products);
    Ok(Found {
        hint: records
            .first()
            .map(|first| asin_hint(&first.product_id, title, &region)),
        incomplete: failed && records.is_empty(),
        records,
    })
}

/// The search's products as records, best first: at most
/// [`TITLE_RECORDS`], one per valid ASIN.
fn listing_records(products: Vec<CatalogProduct>) -> Vec<CatalogHit> {
    let mut records: Vec<CatalogHit> = Vec::new();
    for mut product in products {
        if records.len() >= TITLE_RECORDS {
            break;
        }
        let asin = product.asin.trim().to_ascii_uppercase();
        if !is_valid_asin(&asin) || records.iter().any(|r| r.product_id == asin) {
            continue;
        }
        product.asin = asin;
        records.push(product_to_hit(product, String::from("purchase search")));
    }
    records
}

/// Prices what each query found, per marketplace, and pairs every record
/// with its own priced hint.
///
/// # Errors
///
/// [`SourceError::RateLimited`] when Audible asks to slow down.
async fn price_found(
    found: Vec<Found>,
    opts: &[PurchaseHintOpts],
) -> bookclerk_storefront::Result<Vec<PricedAnswer>> {
    let by_region = asins_by_region(&found, opts);
    let mut prices = Prices::default();
    for (region, asins) in by_region {
        for chunk in asins.chunks(PRICE_BATCH_ASINS) {
            match fetch_audible_prices(chunk, &region).await? {
                Some(priced) => {
                    for (asin, priced) in priced {
                        prices.known.insert((region.clone(), asin), priced);
                    }
                }
                None => {
                    let missed = chunk.iter().map(|asin| (region.clone(), asin.clone()));
                    prices.unanswered.extend(missed);
                }
            }
        }
    }
    Ok(priced_answers(found, opts, &prices))
}

/// What Audible said about the prices of a batch's products, each by its
/// region and ASIN.
#[derive(Default)]
struct Prices {
    /// The prices it gave.
    known: std::collections::HashMap<(String, String), CatalogPrice>,
    /// The products of price requests it did not answer.
    unanswered: std::collections::HashSet<(String, String)>,
}

/// Puts the prices on what each query found. A query that asked for a price
/// Audible did not answer for is marked `incomplete`.
fn priced_answers(
    found: Vec<Found>,
    opts: &[PurchaseHintOpts],
    prices: &Prices,
) -> Vec<PricedAnswer> {
    found
        .into_iter()
        .zip(opts)
        .map(|(found, query)| {
            let region = normalize_region(&query.region);
            let missed = |id: &String| {
                query.with_price && prices.unanswered.contains(&(region.clone(), id.clone()))
            };
            let incomplete = found.incomplete
                || found.hint.iter().any(|h| missed(&h.product_id))
                || found.records.iter().any(|r| missed(&r.product_id));
            let priced = |mut hint: SourcePurchaseHint| {
                if query.with_price {
                    let key = (region.clone(), hint.product_id.clone());
                    if let Some(p) = prices.known.get(&key) {
                        apply_dual_price(&mut hint, p);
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
                        hint: priced(asin_hint(&record.product_id, Some(&record.title), &region)),
                        record,
                    })
                    .collect(),
                incomplete,
            }
        })
        .collect()
}

/// Most ASINs the public catalog prices in one `products` request.
pub const PRICE_BATCH_ASINS: usize = 50;

/// How long [`purchase_answers`] spends on catalog searches for titles
/// without an ASIN. Well under the host's 10 s batch deadline, so the price
/// request for every resolved title still lands in time.
pub const RESOLVE_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// How many title searches a batch keeps in flight at once: a polite
/// handful, so a page of cards is searched within [`RESOLVE_BUDGET`].
const SEARCH_CONCURRENCY: usize = 4;

/// The ASIN `opts` already names (its `asin`, else an ASIN-shaped
/// `product_id`), which needs no catalog search.
fn known_asin(opts: &PurchaseHintOpts) -> Option<String> {
    [opts.asin.as_deref(), opts.product_id.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| is_valid_asin(s))
        .map(str::to_ascii_uppercase)
}

/// The ASINs to price (each query's pick and records), grouped by each
/// query's marketplace and listed once per marketplace, for the queries
/// that asked for a price.
fn asins_by_region(
    found: &[Found],
    opts: &[PurchaseHintOpts],
) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut by_region: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for (found, query) in found.iter().zip(opts) {
        if !query.with_price {
            continue;
        }
        let asins = by_region
            .entry(normalize_region(&query.region))
            .or_default();
        let named = found
            .hint
            .iter()
            .map(|h| &h.product_id)
            .chain(found.records.iter().map(|r| &r.product_id));
        for asin in named {
            if !asins.contains(asin) {
                asins.push(asin.clone());
            }
        }
    }
    by_region.retain(|_, asins| !asins.is_empty());
    by_region
}

/// Resolves several titles, pricing them together, with each title
/// search's records.
///
/// Titles whose ASIN is known need no search. The rest are searched (as
/// [`purchase_answer`] does), four at a time, until
/// [`RESOLVE_BUDGET`] runs out; a title whose search did not finish by then
/// is answered as `incomplete`, so the host asks for it again. Then every ASIN
/// found (picks and records) is priced per marketplace, each query in its
/// own region, one catalog request per [`PRICE_BATCH_ASINS`], so a page of
/// cards costs one or two price requests per region instead of one per
/// card.
///
/// # Errors
///
/// Returns [`SourceError::RateLimited`] when Audible asks to slow down;
/// a search that fails otherwise leaves that title `incomplete`.
pub async fn purchase_answers(
    opts: &[PurchaseHintOpts],
) -> bookclerk_storefront::Result<Vec<PricedAnswer>> {
    purchase_answers_within(opts, RESOLVE_BUDGET).await
}

/// [`purchase_answers`] with a chosen search budget.
///
/// # Errors
///
/// As [`purchase_answers`].
async fn purchase_answers_within(
    opts: &[PurchaseHintOpts],
    budget: std::time::Duration,
) -> bookclerk_storefront::Result<Vec<PricedAnswer>> {
    use futures::stream::{StreamExt, TryStreamExt};

    let deadline = tokio::time::Instant::now() + budget;
    let found: Vec<Found> = futures::stream::iter(opts)
        .map(|query| async move {
            // A known ASIN costs no search, so it resolves whatever the time.
            if known_asin(query).is_some() {
                return find_listings(query).await;
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(Found::untried());
            }
            tokio::time::timeout_at(deadline, find_listings(query))
                .await
                .unwrap_or_else(|_| Ok(Found::untried()))
        })
        .buffered(SEARCH_CONCURRENCY)
        .try_collect()
        .await?;
    price_found(found, opts).await
}

/// Marketplaces a detail lookup by ASIN tries, in order, until one knows
/// the product: a product id carries no marketplace.
const DETAIL_REGIONS: [&str; 11] = [
    "us", "uk", "ca", "au", "de", "fr", "it", "es", "in", "jp", "br",
];

/// Longest a detail lookup spends trying marketplaces.
const DETAIL_BUDGET: std::time::Duration = std::time::Duration::from_secs(8);

/// The public catalog record for one ASIN (`catalogDetail` by product id or
/// ASIN): its bibliographic fields, cover, ratings and audio sample.
///
/// # Arguments
///
/// * `asin` - The ASIN.
/// * `region` - The marketplace to ask; `None` tries each one in turn, for
///   an id nobody named a marketplace for.
///
/// # Returns
///
/// `None` when `asin` is not an ASIN, or every marketplace asked answered
/// within eight seconds and none lists it.
///
/// # Errors
///
/// Returns [`SourceError::RateLimited`] when Audible asked to slow down, and
/// another error when no HTTP client can be built, or when no marketplace
/// listed the product and one of them failed or the eight seconds ran out
/// first, so the product's absence is not settled.
pub async fn catalog_detail(
    asin: &str,
    region: Option<&str>,
) -> bookclerk_storefront::Result<Option<CatalogHit>> {
    let http = public_http_client().map_err(|err| SourceError::Api(err.to_string()))?;
    match region.map(normalize_region) {
        Some(region) => detail_in(&http, asin, &[&region], catalog_origin).await,
        None => detail_in(&http, asin, &DETAIL_REGIONS, catalog_origin).await,
    }
}

/// [`catalog_detail`] in each of `regions`, whose catalog is at `origin`.
///
/// # Errors
///
/// As [`catalog_detail`].
async fn detail_in(
    http: &bookclerk_plugin_sdk::http::Client,
    asin: &str,
    regions: &[&str],
    origin: impl Fn(&str) -> String,
) -> bookclerk_storefront::Result<Option<CatalogHit>> {
    let asin = asin.trim().to_ascii_uppercase();
    if !is_valid_asin(&asin) {
        return Ok(None);
    }
    let deadline = tokio::time::Instant::now() + DETAIL_BUDGET;
    let asins = [asin.as_str()];
    // A marketplace that fails or runs out of time leaves the answer open:
    // the lookup then errs instead of reporting the product absent, so
    // nobody caches a failure as "not listed".
    let mut failed = None;
    for region in regions {
        let origin = origin(region);
        let lookup = fetch_products_by_asins(http, &origin, &asins);
        let Ok(found) = tokio::time::timeout_at(deadline, lookup).await else {
            failed = Some(format!("catalog detail ran out of time before {region}"));
            break;
        };
        match found.map_err(catalog_error) {
            Ok(products) => {
                if let Some(product) = products
                    .into_iter()
                    .find(|p| p.asin.eq_ignore_ascii_case(&asin))
                {
                    return Ok(Some(product_to_hit(product, "detail".to_owned())));
                }
            }
            Err(limited @ SourceError::RateLimited(_)) => return Err(limited),
            Err(err) => failed = Some(format!("catalog detail in {region}: {err}")),
        }
    }
    match failed {
        Some(reason) => Err(SourceError::Api(reason)),
        None => Ok(None),
    }
}

/// One page of what Audible's customers wrote about a book (`listReviews`).
///
/// # Arguments
///
/// * `params` - The book's ASIN, marketplace, page and order.
///
/// # Returns
///
/// The reviews; none for an id that is not an ASIN or a book without any.
///
/// # Errors
///
/// Returns [`SourceError::RateLimited`] when Audible asked to slow down, and
/// another error when the request fails.
pub async fn list_reviews(
    params: &ListReviewsParams,
) -> bookclerk_storefront::Result<CustomerReviews> {
    let http = public_http_client().map_err(|err| SourceError::Api(err.to_string()))?;
    reviews_at(&http, &catalog_origin(&params.region), params).await
}

/// [`list_reviews`] against the catalog at `origin`.
///
/// # Errors
///
/// As [`list_reviews`].
async fn reviews_at(
    http: &bookclerk_plugin_sdk::http::Client,
    origin: &str,
    params: &ListReviewsParams,
) -> bookclerk_storefront::Result<CustomerReviews> {
    let asin = params.asin.as_deref().unwrap_or(&params.product_id);
    let limit = match usize::try_from(params.limit) {
        Ok(0) | Err(_) => MAX_CUSTOMER_REVIEWS,
        Ok(limit) => limit.min(MAX_CUSTOMER_REVIEWS),
    };
    let sort = match params.sort {
        CustomerReviewSort::MostHelpful => CatalogReviewsSort::MostHelpful,
        CustomerReviewSort::MostRecent => CatalogReviewsSort::MostRecent,
    };
    let page = params.page.max(1);
    let found = fetch_audible_catalog_reviews_page_at(http, origin, asin, page, limit, sort)
        .await
        .map_err(catalog_error)?;
    Ok(CustomerReviews {
        reviews: found.reviews.into_iter().map(customer_review).collect(),
        next_page: found.has_more.then(|| page.saturating_add(1)),
    })
}

/// A review within the interface's bounds: longer text is cut, a longer id
/// or date and a rating outside zero to five stars are left out.
fn customer_review(review: CatalogReview) -> CustomerReview {
    let short = |text: Option<String>| text.map(|t| clipped(t, MAX_CUSTOMER_REVIEW_FIELD_BYTES));
    let whole = |text: Option<String>| text.filter(|t| t.len() <= MAX_CUSTOMER_REVIEW_FIELD_BYTES);
    let stars = |rating: Option<i64>| {
        rating
            .and_then(|r| u32::try_from(r).ok())
            .filter(|r| *r <= MAX_STAR_RATING)
    };
    CustomerReview {
        review_id: whole(review.id),
        title: short(review.title),
        body: clipped(review.body, MAX_CUSTOMER_REVIEW_TEXT_BYTES),
        author_name: short(review.author_name),
        rating_overall: stars(review.overall_rating),
        rating_performance: stars(review.performance_rating),
        rating_story: stars(review.story_rating),
        submitted_at: whole(review.submitted_at),
    }
}

/// `text`, cut after the last whole character within `most` bytes.
fn clipped(mut text: String, most: usize) -> String {
    text.truncate(text.floor_char_boundary(most));
    text
}

/// Default books per entity page when the host sends no page size.
const ENTITY_PAGE: usize = 20;

/// Most ASINs one catalog lookup asks for.
const LOOKUP_BATCH: usize = 25;

/// The page of `total` items that `page` (1-based) and `limit` name, and
/// whether a page follows it.
fn page_window(total: usize, page: u32, limit: u32) -> (std::ops::Range<usize>, bool) {
    let size = match usize::try_from(limit) {
        Ok(0) | Err(_) => ENTITY_PAGE,
        Ok(n) => n.min(bookclerk_plugin_sdk::MAX_ENTITY_PAGE),
    };
    let index = usize::try_from(page.max(1) - 1).unwrap_or(usize::MAX);
    let start = index.saturating_mul(size).min(total);
    let end = start.saturating_add(size).min(total);
    (start..end, end < total)
}

/// A public catalog failure as a store error: a 429 stays a rate limit,
/// with the wait Audible sent, so a caller listing many ids stops.
fn catalog_error(err: CatalogError) -> SourceError {
    match err {
        CatalogError::RateLimited(retry_after) => {
            SourceError::from_rate_limit(429, retry_after.as_deref())
                .unwrap_or(SourceError::RateLimited(None))
        }
        CatalogError::Http(message) => {
            SourceError::Api(format!("Audible catalog error: {message}"))
        }
    }
}

/// One page of a series' books, by Audible's series ASIN, in series order,
/// each placed in the series at its position.
///
/// # Arguments
///
/// * `series_asin` - Audible's ASIN for the series.
/// * `region` - Marketplace (`us`, `uk`, ...).
/// * `page` - 1-based page.
/// * `limit` - Books per page; 0 is `ENTITY_PAGE`.
///
/// # Errors
///
/// Returns [`SourceError::Api`] when a catalog request fails.
pub async fn list_series(
    series_asin: &str,
    region: &str,
    page: u32,
    limit: u32,
) -> bookclerk_storefront::Result<bookclerk_storefront::EntityPage> {
    let http = public_http_client().map_err(|err| SourceError::Api(err.to_string()))?;
    let region = normalize_region(if region.trim().is_empty() {
        "us"
    } else {
        region
    });
    let origin = catalog_origin(&region);
    list_series_from(&http, &origin, &region, series_asin, page, limit).await
}

/// [`list_series`] against the catalog at `origin`, for marketplace
/// `region` (already normalized; it names the series page's site).
///
/// # Errors
///
/// Returns [`SourceError::Api`] when a catalog request fails.
async fn list_series_from(
    http: &bookclerk_plugin_sdk::http::Client,
    origin: &str,
    region: &str,
    series_asin: &str,
    page: u32,
    limit: u32,
) -> bookclerk_storefront::Result<bookclerk_storefront::EntityPage> {
    let Some(series) = fetch_series_listing(http, origin, series_asin)
        .await
        .map_err(catalog_error)?
    else {
        return Ok(bookclerk_storefront::EntityPage::default());
    };
    let (window, more) = page_window(series.books.len(), page, limit);
    let wanted = &series.books[window];
    let mut found = Vec::new();
    for chunk in wanted.chunks(LOOKUP_BATCH) {
        let asins: Vec<&str> = chunk.iter().map(|(asin, _)| asin.as_str()).collect();
        found.extend(
            fetch_products_by_asins(http, origin, &asins)
                .await
                .map_err(catalog_error)?,
        );
    }
    let series_asin = series_asin.trim().to_ascii_uppercase();
    let name = series.title.clone();
    let hits = wanted
        .iter()
        .filter_map(|(asin, position)| {
            let mut product = found
                .iter()
                .find(|p| p.asin.eq_ignore_ascii_case(asin))?
                .clone();
            // The listing is the series' own, so each book is in it at the
            // position the series gives, whatever series it names first.
            if let Some(name) = &name {
                product.series = Some(name.clone());
                product.series_asin = Some(series_asin.clone());
                product.series_sequence = position.clone().or(product.series_sequence);
            }
            Some(product_to_hit(
                product,
                format!("audible series ({series_asin})"),
            ))
        })
        .collect();
    Ok(bookclerk_storefront::EntityPage {
        found: true,
        profile: bookclerk_plugin_sdk::EntityProfile {
            name,
            description: series.description,
            image_url: series.image_url,
            url: Some(format!(
                "https://www.audible{}/series/{series_asin}",
                region_tld(region)
            )),
        },
        hits,
        next_page: more.then(|| page.max(1) + 1),
        total: u32::try_from(series.books.len()).ok(),
    })
}

/// One page of an author's books, by Audible's author ASIN.
///
/// Audible's public catalog searches authors by name, so this searches by
/// the name the host knows and keeps only the books that credit the author
/// with that ASIN; without a name nothing can be listed.
///
/// # Arguments
///
/// * `author_asin` - Audible's ASIN for the author.
/// * `name` - The author's name, as the host knows it.
/// * `region` - Marketplace (`us`, `uk`, ...).
/// * `page` - 1-based page.
/// * `limit` - Books per page; 0 is `ENTITY_PAGE`.
///
/// # Errors
///
/// Returns [`SourceError::Api`] when the catalog search fails.
pub async fn list_author(
    author_asin: &str,
    name: Option<&str>,
    region: &str,
    page: u32,
    limit: u32,
) -> bookclerk_storefront::Result<bookclerk_storefront::EntityPage> {
    let asin = author_asin.trim().to_ascii_uppercase();
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(bookclerk_storefront::EntityPage::default());
    };
    if !is_valid_asin(&asin) {
        return Ok(bookclerk_storefront::EntityPage::default());
    }
    let http = public_http_client().map_err(|err| SourceError::Api(err.to_string()))?;
    let region = normalize_region(if region.trim().is_empty() {
        "us"
    } else {
        region
    });
    let origin = catalog_origin(&region);
    list_author_from(&http, &origin, &region, &asin, name, page, limit).await
}

/// [`list_author`] against the catalog at `origin`, for the valid author
/// ASIN `asin` and marketplace `region` (already normalized; it names the
/// author page's site).
///
/// # Errors
///
/// Returns [`SourceError::Api`] when the catalog search fails.
async fn list_author_from(
    http: &bookclerk_plugin_sdk::http::Client,
    origin: &str,
    region: &str,
    asin: &str,
    name: &str,
    page: u32,
    limit: u32,
) -> bookclerk_storefront::Result<bookclerk_storefront::EntityPage> {
    let (window, _) = page_window(usize::MAX, 1, limit);
    let size = window.len();
    let products = search_catalog_products_paged_at(
        http,
        origin,
        "",
        Some(name),
        None,
        None,
        None,
        None,
        page.max(1),
        "Relevance",
        false,
        size,
        false,
    )
    .await
    .map_err(catalog_error)?;
    let full = products.len() >= size;
    let other_ids = other_author_ids(&products, asin);
    let credited: Vec<CatalogProduct> = products
        .into_iter()
        .filter(|p| p.author_asins.iter().any(|(_, a)| *a == asin))
        .collect();
    let profile_name = credited.iter().find_map(|p| {
        p.author_asins
            .iter()
            .find(|(_, a)| *a == asin)
            .map(|(n, _)| n.clone())
    });
    // The name search, not the credits, says whether more follows: a full
    // page may credit only a namesake while later pages hold the author's
    // books, so a full page keeps the listing going (and an author the
    // search has not ruled out stays found).
    let found = profile_name.is_some() || page > 1 || full;
    // The host keeps the first page's profile, so only that page asks.
    let mut about = ContributorProfile::default();
    if found && page <= 1 {
        about = author_profile(http, origin, region, asin).await;
        for other in other_ids.iter().take(MAX_OTHER_AUTHOR_IDS) {
            if about.biography.is_some() || about.image_url.is_some() {
                break;
            }
            let known = author_profile(http, origin, region, other).await;
            about.biography = known.biography;
            about.image_url = known.image_url;
        }
    }
    Ok(bookclerk_storefront::EntityPage {
        found,
        profile: bookclerk_plugin_sdk::EntityProfile {
            name: profile_name.or(about.name),
            description: about.biography,
            image_url: about.image_url,
            url: found.then(|| format!("https://www.audible{}/author/{asin}", region_tld(region))),
        },
        hits: credited
            .into_iter()
            .map(|p| product_to_hit(p, format!("audible author ({asin})")))
            .collect(),
        next_page: full.then(|| page.max(1) + 1),
        total: None,
    })
}

/// Most other ids of one author whose records are asked for when the asked
/// id's own is empty.
const MAX_OTHER_AUTHOR_IDS: usize = 2;

/// The other ids Audible lists the author `asin` under, in the order
/// `products` name them.
///
/// Audible moves some authors' books to a new id whose record is empty and
/// leaves the biography and photo with the old one (J. R. R. Tolkien). A
/// name alone would also find a namesake, so an id counts only when it has
/// the same name, dots and spaces aside, on a book of a series that `asin`
/// is credited in too: the evidence the library joins two people by
/// (`docs/adr/entity-identity.md`, decision 6).
fn other_author_ids(products: &[CatalogProduct], asin: &str) -> Vec<String> {
    let folded = |name: &str| -> String {
        name.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let mut names = Vec::new();
    let mut series = Vec::new();
    for product in products {
        for (name, _) in product.author_asins.iter().filter(|(_, a)| a == asin) {
            names.push(folded(name));
            series.extend(product.series_asin.as_deref());
        }
    }
    let mut others: Vec<String> = Vec::new();
    for product in products {
        if !product
            .series_asin
            .as_deref()
            .is_some_and(|s| series.contains(&s))
        {
            continue;
        }
        for (name, other) in &product.author_asins {
            if other != asin && !others.contains(other) && names.contains(&folded(name)) {
                others.push(other.clone());
            }
        }
    }
    others
}

/// Audible's biography and photo of an author. The books are what the page
/// needs, so a failed request leaves the profile empty instead of failing
/// the listing.
async fn author_profile(
    http: &bookclerk_plugin_sdk::http::Client,
    origin: &str,
    region: &str,
    asin: &str,
) -> ContributorProfile {
    match fetch_contributor(http, origin, region, asin).await {
        Ok(profile) => profile.unwrap_or_default(),
        Err(err) => {
            tracing::warn!(error = %err, "audible: author profile unavailable");
            ContributorProfile::default()
        }
    }
}

/// Maps an Audible catalog product to a [`CatalogHit`] (the ASIN is both `product_id` and an identifier).
///
/// The catalog product carries display strings, so names are split with
/// [`records::credits_from_display`].
fn product_to_hit(p: CatalogProduct, origin: String) -> CatalogHit {
    let price = p.price.unwrap_or_default();
    CatalogHit {
        product_id: p.asin.clone(),
        title: p.title.unwrap_or_else(|| p.asin.clone()),
        credits: {
            let mut credits =
                records::credits_from_display(p.authors.as_deref(), CreditRole::Author);
            for credit in &mut credits {
                credit.store_contributor_id = p
                    .author_asins
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(credit.name.trim()))
                    .map(|(_, asin)| asin.clone());
            }
            credits.extend(records::credits_from_display(
                p.narrators.as_deref(),
                CreditRole::Narrator,
            ));
            credits
        },
        series_entries: {
            let mut entries =
                records::series_entries(p.series.as_deref(), p.series_sequence.as_deref());
            if let Some(entry) = entries.first_mut() {
                entry.store_series_id = p.series_asin.clone();
            }
            entries
        },
        identifiers: records::identifier(IdentifierScheme::Asin, &p.asin, None)
            .into_iter()
            .chain(
                p.isbn
                    .as_deref()
                    .and_then(|isbn| records::identifier(IdentifierScheme::Isbn, isbn, None)),
            )
            .collect(),
        cover_url: p.cover_url,
        origin,
        subtitle: p.subtitle,
        description: p.description,
        publisher: p.publisher,
        length_minutes: p.length_minutes,
        published_at: p.published_at,
        categories: None,
        genres: genre_labels(&p.genre_ladders),
        language: p.language,
        is_abridged: p.is_abridged,
        price_cents: price.list_cents,
        currency: (!price.currency.is_empty()).then_some(price.currency),
        price_label: price.list_label,
        member_price_cents: price.member_cents,
        member_price_label: price.member_label,
        terms: price.terms,
        rating_overall: p.rating_overall,
        rating_count: p.rating_count,
        rating_performance: p.rating_performance,
        rating_story: p.rating_story,
        review_count: p.review_count,
        is_explicit: p.is_explicit,
        sample_url: p.sample_url,
        work_kind: bookclerk_storefront::records::WorkKind::Book,
        expression_kind: bookclerk_storefront::records::ExpressionKind::Narration,
        media_kind: bookclerk_storefront::records::MediaKind::Audio,
        ..Default::default()
    }
}

/// Words of a series name, lowercased, without punctuation or a leading
/// "the" / "a" / "an".
fn series_words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words
        .first()
        .is_some_and(|w| matches!(w.as_str(), "the" | "a" | "an"))
    {
        words.remove(0);
    }
    words
}

/// Whether a catalog title's series is the series a keyword search asked for.
///
/// The names match when their words are equal once a leading article and
/// trailing generic words ("series", "saga", "sequence" and the like, see
/// [`SERIES_SUFFIXES`]) are dropped, so "Dune" matches "The Dune Sequence"
/// but "Midnight" does not match "Midnight World". A title with no series
/// never matches.
///
/// # Arguments
///
/// * `product_series` - Series the catalog lists for the title, if any.
/// * `searched` - Series name the search asked for.
///
/// # Returns
///
/// `true` when the title belongs to the searched series.
fn same_series(product_series: Option<&str>, searched: &str) -> bool {
    let Some(product_series) = product_series else {
        return false;
    };
    let a = series_core(product_series);
    !a.is_empty() && a == series_core(searched)
}

/// Most results Audible's catalog endpoints return for one page.
const CATALOG_PAGE_MAX: usize = 50;

/// How many catalog rows to request for a search that wants `limit` hits.
///
/// Over-fetches twice the limit so language filtering on the host still
/// fills the page, capped at Audible's page size. A limit above the cap gets
/// the cap rather than an inverted range.
fn catalog_fetch_limit(limit: usize) -> usize {
    limit.saturating_mul(2).min(CATALOG_PAGE_MAX)
}

/// Generic trailing words a storefront appends to a series name, which do
/// not tell two series apart ("The Dune Sequence" is the "Dune" series).
const SERIES_SUFFIXES: &[&str] = &[
    "series",
    "saga",
    "sequence",
    "chronicles",
    "cycle",
    "trilogy",
    "duology",
    "quartet",
    "books",
    "novels",
    "collection",
];

/// A series name's distinguishing words: [`series_words`] without trailing
/// [`SERIES_SUFFIXES`].
fn series_core(name: &str) -> Vec<String> {
    let mut words = series_words(name);
    while words
        .last()
        .is_some_and(|w| SERIES_SUFFIXES.contains(&w.as_str()))
    {
        words.pop();
    }
    words
}

/// First author/narrator token split on comma, semicolon, or ampersand.
fn primary_person(people: Option<&str>) -> Option<&str> {
    people?
        .split([',', ';', '&'])
        .map(str::trim)
        .find(|s| !s.is_empty())
}

/// Audible storefront host suffix for a marketplace (`us` → `.com`, `uk` → `.co.uk`, …).
fn region_host_suffix(region: &str) -> &'static str {
    match normalize_region(region).as_str() {
        "uk" => ".co.uk",
        "ca" => ".ca",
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

/// Writes list and member prices onto a purchase hint; primary price prefers member.
fn apply_dual_price(hint: &mut SourcePurchaseHint, priced: &CatalogPrice) {
    hint.currency = Some(priced.currency.clone());
    hint.list_price_cents = priced.list_cents;
    hint.list_price_label = priced.list_label.clone();
    hint.member_price_cents = priced.member_cents;
    hint.member_price_label = priced.member_label.clone();
    let primary_cents = priced.member_cents.or(priced.list_cents);
    let primary_label = priced
        .member_label
        .clone()
        .or_else(|| priced.list_label.clone());
    hint.price_cents = primary_cents;
    hint.price_label = primary_label;
    hint.terms = priced.terms.clone();
}

/// The purchase hint a catalog `price` object makes, without its product.
/// Public so the `audible_price` fuzz target and its replay test drive the
/// code a price lookup runs.
///
/// # Arguments
///
/// * `price` - The `price` object of one catalog product.
///
/// # Returns
///
/// `None` when the object states no readable price.
#[must_use]
pub fn price_hint(price: &Value) -> Option<SourcePurchaseHint> {
    let mut hint = SourcePurchaseHint::default();
    apply_dual_price(&mut hint, &parse_catalog_price(price)?);
    Some(hint)
}

/// Prices `asins` (at most [`PRICE_BATCH_ASINS`]) in one catalog request.
///
/// # Returns
///
/// The prices Audible reported, by ASIN (upper case); ASINs it did not
/// return are absent. `None` when the request failed or its reply could not
/// be read, so the titles count as not answered rather than as unpriced.
///
/// # Errors
///
/// Returns [`SourceError::RateLimited`] when Audible answers 429, with its
/// `Retry-After` when it sent one.
async fn fetch_audible_prices(
    asins: &[String],
    region: &str,
) -> bookclerk_storefront::Result<Option<std::collections::HashMap<String, CatalogPrice>>> {
    let region = normalize_region(region);
    let url = format!(
        "https://api.audible{}/1.0/catalog/products",
        region_tld(&region)
    );
    fetch_audible_prices_from(&url, asins).await
}

/// [`fetch_audible_prices`] against the catalog `products` endpoint at `url`.
///
/// # Errors
///
/// As [`fetch_audible_prices`].
async fn fetch_audible_prices_from(
    url: &str,
    asins: &[String],
) -> bookclerk_storefront::Result<Option<std::collections::HashMap<String, CatalogPrice>>> {
    let Ok(http) = public_http_client() else {
        return Ok(None);
    };
    let Ok(resp) = http
        .get(url)
        .query(&[
            ("asins", asins.join(",").as_str()),
            ("num_results", asins.len().to_string().as_str()),
            ("response_groups", "price,product_desc,product_attrs"),
        ])
        .send()
        .await
    else {
        return Ok(None);
    };
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let Some(limited) =
        SourceError::from_rate_limit(resp.status().as_u16(), retry_after.as_deref())
    {
        return Err(limited);
    }
    if !resp.status().is_success() {
        return Ok(None);
    }
    let Ok(body) = resp.json::<Value>().await else {
        return Ok(None);
    };
    let Some(products) = body.get("products").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut out = std::collections::HashMap::new();
    for product in products {
        let Some(asin) = product.get("asin").and_then(Value::as_str) else {
            continue;
        };
        if let Some(priced) = product.get("price").and_then(parse_catalog_price) {
            out.insert(asin.to_ascii_uppercase(), priced);
        }
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::{
        listing_records, page_window, product_to_hit, seed_audible_asin, similar_origin,
        CatalogProduct, ExpandSeed, OrderedHits, ENTITY_PAGE, TITLE_RECORDS,
    };

    #[test]
    fn entity_pages_slice_the_list_and_say_whether_more_follow() {
        assert_eq!(page_window(45, 1, 20), (0..20, true));
        assert_eq!(page_window(45, 3, 20), (40..45, false));
        assert_eq!(page_window(45, 0, 0), (0..ENTITY_PAGE, true));
        assert_eq!(page_window(45, 9, 20), (45..45, false));
        assert_eq!(
            page_window(500, 1, 10_000).0.len(),
            bookclerk_plugin_sdk::MAX_ENTITY_PAGE
        );
    }

    #[test]
    fn author_credits_carry_their_asins() {
        let mut product = titled("B0TEST0001", "Book");
        product.authors = Some("Ann Leckie, Someone Else".into());
        product.author_asins = vec![("ann leckie".into(), "B001AUTHOR".into())];
        let hit = product_to_hit(product, "test".into());
        let ids: Vec<Option<&str>> = hit
            .credits
            .iter()
            .map(|c| c.store_contributor_id.as_deref())
            .collect();
        assert_eq!(ids, vec![Some("B001AUTHOR"), None]);
    }

    /// One source of an expansion keeps at most its room, counted from
    /// what it adds itself: a title an earlier source found is not
    /// counted again.
    #[test]
    fn one_expansion_source_keeps_at_most_its_room() {
        let mut hits = OrderedHits::default();
        hits.push(titled("B0SERIES01", "Series"), || "series".into());
        hits.push_upto(
            ["B0SERIES01", "B0AUTHOR01", "B0AUTHOR02", "B0AUTHOR03"]
                .into_iter()
                .map(|asin| titled(asin, asin)),
            2,
            || "author".into(),
        );
        hits.push_upto([titled("B0SIMILAR1", "Like it")], 5, || "similar".into());
        let kept: Vec<(String, String)> = hits
            .into_hits(10)
            .into_iter()
            .map(|h| (h.product_id, h.origin))
            .collect();
        assert_eq!(
            kept,
            [
                ("B0SERIES01", "series"),
                ("B0AUTHOR01", "author"),
                ("B0AUTHOR02", "author"),
                ("B0SIMILAR1", "similar"),
            ]
            .map(|(a, o)| (a.to_string(), o.to_string()))
        );
    }

    /// A catalog product with only an ASIN and a title.
    fn titled(asin: &str, title: &str) -> CatalogProduct {
        CatalogProduct {
            asin: asin.into(),
            title: Some(title.into()),
            authors: None,
            narrators: None,
            series: None,
            series_asin: None,
            series_sequence: None,
            cover_url: None,
            subtitle: None,
            description: None,
            publisher: None,
            length_minutes: None,
            published_at: None,
            categories: None,
            genre_roots: Vec::new(),
            genre_ladders: Vec::new(),
            language: None,
            isbn: None,
            is_abridged: None,
            price: None,
            rating_overall: None,
            rating_performance: None,
            rating_story: None,
            rating_count: None,
            review_count: None,
            is_explicit: None,
            sample_url: None,
            author_asins: Vec::new(),
        }
    }

    /// A title search's products become records in search order: one per
    /// ASIN (upper-cased), none without a valid ASIN, at most
    /// [`TITLE_RECORDS`], each carrying its ASIN as an identifier and its
    /// narrators, so the host can tell recordings apart.
    #[test]
    fn title_search_products_become_distinct_records() {
        let mut narrated = titled("b0d1kv49fl", "The Sunlit Man");
        narrated.authors = Some("Brandon Sanderson".into());
        narrated.narrators = Some("Joe Jameson".into());
        let mut products = vec![
            narrated,
            titled("B0D1KV49FL", "The Sunlit Man"),
            titled("not-an-asin", "Broken"),
            titled("B0CAST0001", "The Sunlit Man (Dramatized)"),
        ];
        products.extend((0..TITLE_RECORDS).map(|i| titled(&format!("B0FILL{i:04}"), "Filler")));
        let records = listing_records(products);
        assert_eq!(records.len(), TITLE_RECORDS);
        assert_eq!(records[0].product_id, "B0D1KV49FL");
        assert_eq!(records[1].product_id, "B0CAST0001");
        assert_eq!(records[0].asin().as_deref(), Some("B0D1KV49FL"));
        assert_eq!(records[0].narrators().as_deref(), Some("Joe Jameson"));
        assert_eq!(records[0].origin, "purchase search");
    }

    /// A narrator's other title is kept only when it shares a top-level
    /// genre with the seed: a thriller narrator's picture book is not.
    #[test]
    fn narrator_titles_need_a_genre_root_in_common() {
        let roots = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect::<Vec<_>>();
        let seed = roots(&["Mystery, Thriller & Suspense", "Literature & Fiction"]);
        assert!(shares_genre_root(&roots(&["literature & fiction"]), &seed));
        assert!(!shares_genre_root(
            &roots(&["Children's Audiobooks"]),
            &seed
        ));
        assert!(!shares_genre_root(&[], &seed));
        assert!(!shares_genre_root(&roots(&["Literature & Fiction"]), &[]));
    }

    #[test]
    fn expansion_hits_keep_the_first_source_and_its_order() {
        let mut hits = OrderedHits::default();
        hits.push(titled("B0SERIES01", "Book Two"), || "series".into());
        hits.push(titled("B0AUTHOR01", "Other Book"), || "author".into());
        hits.push(titled("b0series01", "Book Two"), || "similar".into());
        hits.push(titled("  ", "No ASIN"), || "similar".into());
        hits.push(titled("B0SIMILAR1", "Neighbour"), || {
            similar_origin("The Great Hunt")
        });
        assert_eq!(hits.len(), 3);
        let kept: Vec<(String, String)> = hits
            .into_hits(2)
            .into_iter()
            .map(|h| (h.product_id, h.origin))
            .collect();
        assert_eq!(
            kept,
            [
                ("B0SERIES01".to_string(), "series".to_string()),
                ("B0AUTHOR01".to_string(), "author".to_string()),
            ]
        );
    }

    /// The Discover "Because you wishlisted" shelf claims "related" origins.
    #[test]
    fn similar_titles_are_filed_as_related() {
        assert!(similar_origin("Dune").contains("related"));
    }

    #[test]
    fn the_seed_asin_comes_from_its_asin_or_an_audible_product_id() {
        let mut seed = ExpandSeed {
            source: "libro".into(),
            product_id: "9780000000001".into(),
            title: "The Great Hunt".into(),
            authors: None,
            narrators: None,
            series: None,
            series_asin: None,
            asin: Some(" B002UP1LXS ".into()),
            isbn: None,
            region: "us".into(),
        };
        assert_eq!(seed_audible_asin(&seed), Some("B002UP1LXS"));
        seed.asin = None;
        assert_eq!(seed_audible_asin(&seed), None);
        seed.product_id = "B002UP1LXS".into();
        assert_eq!(seed_audible_asin(&seed), None);
        seed.source = "Audible".into();
        assert_eq!(seed_audible_asin(&seed), Some("B002UP1LXS"));
    }

    /// Empty requests answer without any catalog HTTP.
    #[tokio::test]
    async fn empty_requests_answer_without_calling_the_store() {
        let search = super::CatalogSearchOpts {
            query: "   ".into(),
            limit: 10,
            ..super::CatalogSearchOpts::default()
        };
        assert!(super::search_catalog(&search).await.unwrap().is_empty());
        let seed = super::ExpandSeed {
            source: "audible".into(),
            product_id: "B0BOOK0001".into(),
            title: "Seed".into(),
            authors: Some("Author".into()),
            narrators: None,
            series: None,
            series_asin: None,
            asin: Some("B0BOOK0001".into()),
            isbn: None,
            region: "us".into(),
        };
        assert!(super::expand_candidates(&seed, 0).await.unwrap().is_empty());
    }

    /// Searches over-fetch twice the limit, capped at Audible's page size,
    /// and a limit above the cap gets the cap instead of panicking.
    #[test]
    fn fetch_limit_doubles_up_to_the_page_size() {
        assert_eq!(super::catalog_fetch_limit(10), 20);
        assert_eq!(super::catalog_fetch_limit(25), 50);
        assert_eq!(super::catalog_fetch_limit(30), 50);
        assert_eq!(super::catalog_fetch_limit(60), 50);
        assert_eq!(super::catalog_fetch_limit(usize::MAX), 50);
    }

    /// Loose keyword matches from another (or no) series are not stamped
    /// into the searched series.
    #[test]
    fn series_search_keeps_only_the_searched_series() {
        assert!(same_series(Some("The Dune Sequence"), "Dune"));
        assert!(same_series(Some("Dune"), "The Dune Sequence"));
        assert!(same_series(
            Some("the midnight world"),
            "The Midnight World"
        ));
        assert!(!same_series(None, "The Dune Sequence"));
        assert!(!same_series(
            Some("The Midnight Library"),
            "The Midnight World"
        ));
        assert!(same_series(Some("Dune Chronicles"), "Dune"));
        assert!(!same_series(Some("Midnight World"), "Midnight"));
        assert!(!same_series(Some("Midnight"), "The Midnight World"));
        assert!(!same_series(Some("Series"), "Saga"));
        assert!(!same_series(Some("Dunesday"), "Dune"));
        assert!(!same_series(Some("The"), "The"));
    }

    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// One `products` entry priced at list 20.00, member 12.00.
    fn product(asin: &str) -> Value {
        json!({ "asin": asin, "price": {
            "list_price": { "base": 20.0, "currency_code": "USD" },
            "lowest_price": { "base": 12.0, "currency_code": "USD", "type": "member" }
        }})
    }

    /// A seed with an ASIN (`narrators` set), as Discover hands one over.
    fn narrated_seed(asin: Option<&str>) -> ExpandSeed {
        ExpandSeed {
            source: "audible".into(),
            product_id: String::new(),
            title: "The Silent Patient".into(),
            authors: None,
            narrators: Some("Jack Hawkins".into()),
            series: None,
            series_asin: None,
            asin: asin.map(Into::into),
            isbn: None,
            region: "us".into(),
        }
    }

    /// The seed's genres come from the catalog's ladders for its ASIN, and
    /// it is looked up once however often an expansion asks.
    #[tokio::test]
    async fn seed_genres_come_from_its_catalog_ladders() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("asins", "B07D8QRT1W"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "products": [
                    { "asin": "B000000009" },
                    { "asin": "b07d8qrt1w", "category_ladders": [
                        { "ladder": [{ "name": "Mystery, Thriller & Suspense" }] }
                    ]}
                ]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let http = public_http_client().unwrap();
        let seed = narrated_seed(Some("B07D8QRT1W"));
        let origin = server.uri();
        let mut lookup = SeedLookup {
            seed: &seed,
            origin: &origin,
            found: None,
        };
        let roots = lookup.get(&http).await.unwrap().genre_roots.clone();
        assert_eq!(roots, vec!["Mystery, Thriller & Suspense".to_string()]);
        assert!(lookup.get(&http).await.is_some());
    }

    /// Without known genres the narrator step answers nothing and never
    /// searches; a seed with no ASIN, a failed lookup, or one the catalog
    /// does not know has no entry.
    #[tokio::test]
    async fn a_seed_without_genres_gets_no_narrator_titles() {
        let http = public_http_client().unwrap();
        let none = narrator_matches(&http, "us", &[], "Jack Hawkins")
            .await
            .unwrap();
        assert!(none.is_empty());

        let unused = MockServer::start().await;
        assert!(seed_product(&http, &unused.uri(), &narrated_seed(None))
            .await
            .is_none());
        assert!(unused.received_requests().await.unwrap().is_empty());

        let failing = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&failing)
            .await;
        let seed = narrated_seed(Some("B07D8QRT1W"));
        assert!(seed_product(&http, &failing.uri(), &seed).await.is_none());

        let unknown = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "products": [] })))
            .mount(&unknown)
            .await;
        assert!(seed_product(&http, &unknown.uri(), &seed).await.is_none());
    }

    /// A seed's genre neighbours are the best sellers of the narrowest genre
    /// of each of its ladders, without the seed and without its author's
    /// books, at most `per_genre` from each, the genres taking turns.
    #[tokio::test]
    async fn genre_neighbours_are_other_authors_best_sellers_of_its_narrowest_genres() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("category_id", "18580628011"))
            .and(query_param("products_sort_by", "BestSellers"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "products": [
                    { "asin": "B0CASTLE01", "authors": [{ "name": "Philip K. Dick" }] },
                    { "asin": "B0DICK0001", "authors": [{ "name": "Philip K. Dick" }] },
                    { "asin": "B0OTHER001", "authors": [{ "name": "Robert Harris" }] },
                    { "asin": "B0OTHER002", "authors": [{ "name": "Philip Roth" }] },
                    { "asin": "B0OTHER003", "authors": [{ "name": "Kim Stanley Robinson" }] }
                ]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("category_id", "18580629011"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("category_id", "18574621011"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "products": [
                    { "asin": "B0LITFIC01", "authors": [{ "name": "Taylor Jenkins Reid" }] },
                    { "asin": "B0LITFIC02", "authors": [{ "name": "Ann Patchett" }] },
                    { "asin": "B0LITFIC03", "authors": [{ "name": "Ann Patchett" }] }
                ]})),
            )
            .mount(&server)
            .await;
        let rung = |id: Option<&str>, name: &str| GenreRung {
            id: id.map(Into::into),
            name: name.into(),
        };
        let mut castle = titled("B0CASTLE01", "The Man in the High Castle");
        // As Audible files it: two broad ladders first, a tie-in ladder,
        // the leaf that says what it is about, the same leaf again, and
        // a leaf with no id under a parent that has one.
        castle.genre_ladders = vec![
            vec![
                rung(Some("18574426011"), "Literature & Fiction"),
                rung(Some("18574597011"), "Genre Fiction"),
                rung(Some("18574621011"), "Literary Fiction"),
            ],
            vec![
                rung(Some("18574426011"), "Literature & Fiction"),
                rung(Some("18574597011"), "Genre Fiction"),
                rung(Some("18574620011"), "Movie, TV & Video Game Tie-Ins"),
            ],
            vec![
                rung(Some("18580606011"), "Science Fiction & Fantasy"),
                rung(Some("18580615011"), "Science Fiction"),
                rung(Some("18580628011"), "Alternate History"),
                rung(None, "Unnumbered"),
            ],
            vec![rung(Some("18580628011"), "Alternate History")],
            vec![
                rung(Some("18580606011"), "Science Fiction & Fantasy"),
                rung(Some("18580629011"), "Classics"),
            ],
            vec![rung(Some("18580630011"), "Past the cap")],
        ];
        assert_eq!(
            genre_leaves(&castle),
            vec![
                ("18574621011".to_string(), "Literary Fiction".to_string()),
                ("18580628011".to_string(), "Alternate History".to_string()),
                ("18580629011".to_string(), "Classics".to_string()),
            ]
        );
        let seed = ExpandSeed {
            authors: Some("Philip K. Dick".into()),
            ..narrated_seed(Some("B0CASTLE01"))
        };
        let http = public_http_client().unwrap();
        let found = genre_neighbours(&http, &server.uri(), &seed, &castle, 2).await;
        let found: Vec<(&str, &str)> = found
            .iter()
            .map(|(p, why)| (p.asin.as_str(), why.as_str()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("B0LITFIC01", "audible related genre (Literary Fiction)"),
                ("B0OTHER001", "audible related genre (Alternate History)"),
                ("B0LITFIC02", "audible related genre (Literary Fiction)"),
                ("B0OTHER002", "audible related genre (Alternate History)"),
            ]
        );
        // A blank category lists nothing and asks nothing.
        assert!(search_category_bestsellers_at(&http, &server.uri(), " ", 5)
            .await
            .unwrap()
            .is_empty());
    }

    /// A series page asks for the series, then its window of books by ASIN,
    /// and places each book in the series at the series' position; an ASIN
    /// the store does not know is an unknown series.
    #[tokio::test]
    async fn a_series_page_lists_its_window_of_books_in_place() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/1.0/catalog/products/B0SERIES01"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "product": {
                    "asin": "B0SERIES01",
                    "title": "The Expanse",
                    "publisher_summary": "Space opera.",
                    "relationships": [
                        {"asin": "B000000001", "relationship_to_product": "child",
                         "relationship_type": "series", "sequence": "1", "sort": "1"},
                        {"asin": "B000000002", "relationship_to_product": "child",
                         "relationship_type": "series", "sequence": "2", "sort": "2"},
                        {"asin": "B000000003", "relationship_to_product": "child",
                         "relationship_type": "series", "sequence": "3", "sort": "3"}
                    ]
                }})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("asins", "B000000001,B000000002"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "products": [
                    { "asin": "B000000002", "title": "Caliban's War" },
                    { "asin": "B000000001", "title": "Leviathan Wakes" }
                ]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/1.0/catalog/products/B0UNKNOWN1"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let http = public_http_client().unwrap();
        let page = list_series_from(&http, &server.uri(), "uk", "b0series01", 1, 2)
            .await
            .unwrap();
        assert!(page.found);
        assert_eq!(page.profile.name.as_deref(), Some("The Expanse"));
        assert_eq!(page.profile.description.as_deref(), Some("Space opera."));
        assert_eq!(
            page.profile.url.as_deref(),
            Some("https://www.audible.co.uk/series/B0SERIES01")
        );
        assert_eq!(page.total, Some(3));
        assert_eq!(page.next_page, Some(2));
        let titles: Vec<&str> = page.hits.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, ["Leviathan Wakes", "Caliban's War"]);
        let positions: Vec<(Option<String>, Option<String>)> = page
            .hits
            .iter()
            .map(|h| (h.series(), h.series_index()))
            .collect();
        assert_eq!(
            positions,
            [
                (Some("The Expanse".into()), Some("1".into())),
                (Some("The Expanse".into()), Some("2".into())),
            ]
        );

        let unknown = list_series_from(&http, &server.uri(), "us", "B0UNKNOWN1", 1, 2)
            .await
            .unwrap();
        assert!(!unknown.found);
        assert!(unknown.hits.is_empty());
    }

    /// An author page needs the author's name and a valid ASIN; without
    /// either nothing is asked and the author is unknown.
    #[tokio::test]
    async fn an_author_page_without_a_name_or_valid_asin_is_unknown() {
        let nameless = list_author("B0AUTHOR01", None, "us", 1, 10).await.unwrap();
        assert!(!nameless.found);
        let blank = list_author("B0AUTHOR01", Some("  "), "us", 1, 10)
            .await
            .unwrap();
        assert!(!blank.found);
        let invalid = list_author("nope", Some("James S. A. Corey"), "us", 1, 10)
            .await
            .unwrap();
        assert!(!invalid.found);
    }

    /// An author with fewer books than one page holds is listed from the
    /// first page: Audible counts pages from 0, and its next page is empty.
    #[tokio::test]
    async fn a_short_author_page_lists_the_books_and_the_profile() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/1.0/catalog/products"))
            .and(query_param("author", "Ann"))
            .and(query_param("page", "0"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "products": [
                { "asin": "B0BOOK0001", "title": "Hers",
                  "authors": [{ "asin": "B0AUTHOR01", "name": "Ann" }] },
                { "asin": "B0BOOK0002", "title": "A namesake's",
                  "authors": [{ "asin": "B0AUTHOR09", "name": "Ann" }] },
            ] })),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path(
                "/1.0/catalog/contributors/B0AUTHOR01",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "contributor": { "bio": "Writes.", "name": "Ann" }
            })))
            .mount(&server)
            .await;
        let http = public_http_client().unwrap();
        let page = list_author_from(&http, &server.uri(), "us", "B0AUTHOR01", "Ann", 1, 10)
            .await
            .unwrap();
        assert!(page.found);
        assert_eq!(page.profile.description.as_deref(), Some("Writes."));
        let titles: Vec<&str> = page.hits.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, ["Hers"]);
        assert_eq!(page.next_page, None);
    }

    /// An author whose record is empty has the one Audible keeps under
    /// their other id, known by a series both ids write in; a namesake of
    /// no shared series gives nothing.
    #[tokio::test]
    async fn an_empty_author_record_is_filled_from_the_authors_other_id() {
        let server = MockServer::start().await;
        let book = |asin: &str, author: &str, name: &str, series: Option<&str>| {
            json!({
                "asin": asin,
                "title": asin,
                "authors": [{ "asin": author, "name": name }],
                "series": series.map(|s| vec![json!({ "asin": s, "title": "Rings" })])
            })
        };
        Mock::given(method("GET"))
            .and(wiremock::matchers::path("/1.0/catalog/products"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "products": [
                book("B0BOOK0001", "B0NAMESAKE", "J.R.R. Tolkien", Some("B0SERIES09")),
                book("B0BOOK0002", "B0EMPTY001", "J. R. R. Tolkien", Some("B0SERIES01")),
                book("B0BOOK0003", "B0EDITOR01", "Christopher Tolkien", Some("B0SERIES01")),
                book("B0BOOK0004", "B0KNOWN001", "J.R.R. Tolkien", Some("B0SERIES01")),
                book("B0BOOK0005", "B0NAMELESS", "J.R.R. Tolkien", None),
            ] })),
            )
            .mount(&server)
            .await;
        let record = |asin: &str, contributor: Value| {
            Mock::given(method("GET"))
                .and(wiremock::matchers::path(format!(
                    "/1.0/catalog/contributors/{asin}"
                )))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({ "contributor": contributor })),
                )
        };
        record("B0EMPTY001", json!({ "name": "J.R.R. Tolkien" }))
            .mount(&server)
            .await;
        record(
            "B0KNOWN001",
            json!({ "name": "J. R. R. Tolkien", "bio": "Wrote The Hobbit.",
                    "profile_image_url": "https://images.example/tolkien.jpg" }),
        )
        .expect(1)
        .mount(&server)
        .await;
        for stranger in ["B0NAMESAKE", "B0EDITOR01", "B0NAMELESS"] {
            record(stranger, json!({ "bio": "Someone else." }))
                .expect(0)
                .mount(&server)
                .await;
        }
        let http = public_http_client().unwrap();
        let page = list_author_from(
            &http,
            &server.uri(),
            "us",
            "B0EMPTY001",
            "J. R. R. Tolkien",
            1,
            10,
        )
        .await
        .unwrap();
        assert_eq!(
            page.profile.description.as_deref(),
            Some("Wrote The Hobbit.")
        );
        assert_eq!(
            page.profile.image_url.as_deref(),
            Some("https://images.example/tolkien.jpg")
        );
        let books: Vec<&str> = page.hits.iter().map(|h| h.product_id.as_str()).collect();
        assert_eq!(books, ["B0BOOK0002"], "only the asked id's books");
    }

    /// A failed or unknown profile leaves the author's books listed without
    /// one.
    #[tokio::test]
    async fn an_author_profile_is_optional() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path(
                "/1.0/catalog/contributors/B0AUTHOR01",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "contributor": { "bio": "Writes.", "name": "Ann" }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path(
                "/1.0/catalog/contributors/B0AUTHOR02",
            ))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let http = public_http_client().unwrap();
        let known = author_profile(&http, &server.uri(), "us", "B0AUTHOR01").await;
        assert_eq!(known.biography.as_deref(), Some("Writes."));
        for asin in ["B0AUTHOR02", "B0AUTHOR03"] {
            assert_eq!(
                author_profile(&http, &server.uri(), "us", asin).await,
                ContributorProfile::default()
            );
        }
    }

    #[tokio::test]
    async fn one_request_prices_several_asins() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("asins", "B000000001,B000000002"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "products": [product("b000000001"), { "asin": "B000000002" }] }),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let prices = fetch_audible_prices_from(
            &server.uri(),
            &["B000000001".to_string(), "B000000002".to_string()],
        )
        .await
        .unwrap()
        .expect("an answer");
        assert_eq!(prices.len(), 1, "the unpriced ASIN is absent");
        let priced = &prices["B000000001"];
        assert_eq!(priced.list_cents, Some(2000));
        assert_eq!(priced.member_cents, Some(1200));
    }

    #[tokio::test]
    async fn a_429_keeps_its_wait_and_other_failures_are_no_answer() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "45"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let asins = ["B000000001".to_string()];
        let limited = fetch_audible_prices_from(&server.uri(), &asins).await;
        assert!(
            matches!(limited, Err(SourceError::RateLimited(Some(w))) if w.as_secs() == 45),
            "{:?}",
            limited.map(|m| m.map(|m| m.len()))
        );
        let failed = fetch_audible_prices_from(&server.uri(), &asins)
            .await
            .unwrap();
        assert!(failed.is_none());
    }

    #[tokio::test]
    async fn a_batch_without_prices_resolves_links_and_asks_nothing() {
        let opts = PurchaseHintOpts {
            asin: Some("B000000001".into()),
            region: "us".into(),
            with_price: false,
            ..PurchaseHintOpts::default()
        };
        let answers = purchase_answers(&[opts]).await.unwrap();
        assert_eq!(answers[0].hint.as_ref().unwrap().product_id, "B000000001");
        assert!(!answers[0].incomplete);
    }

    /// With no search time left, a title without an ASIN is answered as not
    /// finished while one with a known ASIN still resolves.
    #[tokio::test]
    async fn known_asins_resolve_before_the_search_budget() {
        let searched = PurchaseHintOpts {
            title: Some("A Title Only".into()),
            region: "us".into(),
            with_price: false,
            ..PurchaseHintOpts::default()
        };
        let known = PurchaseHintOpts {
            asin: Some("B000000001".into()),
            region: "us".into(),
            with_price: false,
            ..PurchaseHintOpts::default()
        };
        let answers = purchase_answers_within(&[searched, known], std::time::Duration::ZERO)
            .await
            .unwrap();
        assert!(answers[0].hint.is_none());
        assert!(answers[0].records.is_empty());
        assert!(answers[0].incomplete, "the host asks for it again");
        assert!(!answers[1].incomplete);
        assert_eq!(answers[1].hint.as_ref().unwrap().product_id, "B000000001");
        assert!(
            answers[1].records.is_empty(),
            "a known ASIN is not searched"
        );
    }

    /// A title whose price request failed keeps its link and is asked again;
    /// one that wanted no price, or whose price came, is finished.
    #[test]
    fn a_failed_price_request_leaves_its_titles_unfinished() {
        let found = || Found {
            hint: Some(SourcePurchaseHint {
                product_id: "B1".into(),
                ..SourcePurchaseHint::default()
            }),
            ..Found::default()
        };
        let query = |region: &str, with_price: bool| PurchaseHintOpts {
            region: region.into(),
            with_price,
            ..PurchaseHintOpts::default()
        };
        let mut prices = Prices::default();
        prices
            .unanswered
            .insert((normalize_region("us"), "B1".into()));
        let answers = priced_answers(
            vec![found(), found(), found()],
            &[query("us", true), query("us", false), query("uk", true)],
            &prices,
        );
        let unfinished: Vec<bool> = answers.iter().map(|a| a.incomplete).collect();
        assert_eq!(unfinished, [true, false, false]);
        assert!(answers.iter().all(|a| a.hint.is_some()));
    }

    /// Each query is priced in its own marketplace; an ASIN two queries in
    /// one region share is asked for once, and unpriced queries not at all.
    /// A title search's records are priced with its pick.
    #[test]
    fn prices_are_asked_per_region() {
        let hint = |asin: &str| Found {
            hint: Some(SourcePurchaseHint {
                product_id: asin.into(),
                ..SourcePurchaseHint::default()
            }),
            ..Found::default()
        };
        let searched = Found {
            hint: Some(SourcePurchaseHint {
                product_id: "B4".into(),
                ..SourcePurchaseHint::default()
            }),
            records: ["B4", "B5", "B1"]
                .into_iter()
                .map(|asin| CatalogHit {
                    product_id: asin.into(),
                    ..CatalogHit::default()
                })
                .collect(),
            incomplete: false,
        };
        let query = |region: &str, with_price: bool| PurchaseHintOpts {
            region: region.into(),
            with_price,
            ..PurchaseHintOpts::default()
        };
        let found = [
            hint("B1"),
            hint("B2"),
            hint("B1"),
            hint("B3"),
            Found::default(),
            searched,
        ];
        let opts = [
            query("us", true),
            query("uk", true),
            query("us", true),
            query("us", false),
            query("us", true),
            query("us", true),
        ];
        let by_region = asins_by_region(&found, &opts);
        assert_eq!(by_region.len(), 2);
        assert_eq!(by_region[&normalize_region("us")], ["B1", "B4", "B5"]);
        assert_eq!(by_region[&normalize_region("uk")], ["B2"]);
    }

    /// A search row says what everyone pays, and a member's price apart.
    #[test]
    fn a_hit_keeps_the_list_and_the_member_price_apart() {
        let price = |value: Value| bookclerk_audible_catalog::parse_catalog_price(&value);
        let hit = |price| {
            let product = CatalogProduct {
                price,
                ..titled("B000000001", "Dune")
            };
            product_to_hit(product, "search".into())
        };
        let both = hit(price(json!({
            "credit_price": 1.0,
            "list_price": { "base": 3500.0, "currency_code": "JPY", "type": "list" },
            "lowest_price": { "base": 2450.0, "currency_code": "JPY", "type": "member" }
        })));
        assert_eq!(both.price_cents, Some(3500));
        assert_eq!(both.member_price_cents, Some(2450));
        assert_eq!(both.currency.as_deref(), Some("JPY"));
        assert_eq!(both.terms.credit_price, Some(1));
        let member = hit(price(json!({
            "lowest_price": { "base": 7.49, "currency_code": "USD", "type": "member" }
        })));
        assert_eq!(member.price_cents, None);
        assert_eq!(member.member_price_cents, Some(749));
        assert_eq!(hit(None).currency, None);
    }

    /// A by-ASIN detail carries every listener rating of the marketplace
    /// that lists the book, and later marketplaces are not asked.
    #[tokio::test]
    async fn detail_by_asin_carries_the_listener_ratings() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("asins", "B0DETAIL01"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "products": [{
                    "asin": "B0DETAIL01",
                    "title": "Rated",
                    "rating": {
                        "num_reviews": 7,
                        "overall_distribution": { "average_rating": 4.5, "num_ratings": 20 },
                        "performance_distribution": { "average_rating": 4.7 },
                        "story_distribution": { "average_rating": 4.1 }
                    }
                }]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let http = public_http_client().unwrap();
        let hit = detail_in(&http, " b0detail01 ", &["us", "uk"], |_| server.uri())
            .await
            .unwrap()
            .expect("listed");
        assert_eq!(hit.product_id, "B0DETAIL01");
        assert_eq!(hit.rating_overall, Some(4.5));
        assert_eq!(hit.rating_performance, Some(4.7));
        assert_eq!(hit.rating_story, Some(4.1));
        assert_eq!(hit.rating_count, Some(20));
        assert_eq!(hit.review_count, Some(7));
        // Not an ASIN: nothing is asked.
        let none = detail_in(&http, "nope", &["us"], |_| server.uri()).await;
        assert!(none.unwrap().is_none());
    }

    /// A rate limit ends a detail or a reviews lookup as a rate limit with
    /// the wait Audible sent; any other failure is not "no such book".
    #[tokio::test]
    async fn lookups_keep_a_rate_limit_apart_from_other_failures() {
        let http = public_http_client().unwrap();
        for (status, limited) in [(429, true), (500, false)] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status).insert_header("retry-after", "30"))
                .mount(&server)
                .await;
            let detail = detail_in(&http, "B0DETAIL01", &["us"], |_| server.uri())
                .await
                .expect_err("failed");
            let reviews = reviews_at(&http, &server.uri(), &reviews_of("B0DETAIL01", 1))
                .await
                .expect_err("failed");
            for err in [detail, reviews] {
                assert_eq!(
                    matches!(err, SourceError::RateLimited(Some(_))),
                    limited,
                    "{status}: {err}"
                );
            }
        }
    }

    /// A `listReviews` call for page `page` of two reviews.
    fn reviews_of(asin: &str, page: u32) -> ListReviewsParams {
        ListReviewsParams {
            product_id: asin.into(),
            asin: Some(asin.into()),
            region: "us".into(),
            page,
            limit: 2,
            sort: CustomerReviewSort::MostRecent,
        }
    }

    /// A page of reviews maps Audible's fields, asks in the wanted order and
    /// names the next page only after a full one.
    #[tokio::test]
    async fn reviews_are_mapped_a_page_at_a_time() {
        let server = MockServer::start().await;
        let review = |id: &str| {
            json!({
                "id": id, "title": "Good", "body": "Very good.", "author_name": "Reader",
                "submission_date": "2026-01-02T03:04:05Z",
                "ratings": { "overall_rating": 5, "performance_rating": 4, "story_rating": 9 }
            })
        };
        for (page, reviews) in [
            ("0", json!([review("R1"), review("R2")])),
            ("1", json!([review("R3")])),
        ] {
            Mock::given(method("GET"))
                .and(wiremock::matchers::path(
                    "/1.0/catalog/products/B0DETAIL01/reviews",
                ))
                .and(query_param("page", page))
                .and(query_param("sort_by", "MostRecent"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({ "customer_reviews": reviews })),
                )
                .mount(&server)
                .await;
        }
        let http = public_http_client().unwrap();
        let first = reviews_at(&http, &server.uri(), &reviews_of("B0DETAIL01", 1))
            .await
            .unwrap();
        assert_eq!(first.next_page, Some(2));
        assert_eq!(first.reviews.len(), 2);
        let review = &first.reviews[0];
        assert_eq!(review.review_id.as_deref(), Some("R1"));
        assert_eq!(review.author_name.as_deref(), Some("Reader"));
        assert_eq!(review.rating_overall, Some(5));
        assert_eq!(review.rating_performance, Some(4));
        assert_eq!(review.rating_story, None, "nine stars is no rating");
        let last = reviews_at(&http, &server.uri(), &reviews_of("B0DETAIL01", 2))
            .await
            .unwrap();
        assert_eq!((last.reviews.len(), last.next_page), (1, None));
    }

    /// A review past the interface's bounds is cut on a character, not
    /// refused with the rest of its page.
    #[test]
    fn long_reviews_are_cut_to_the_interface_bounds() {
        let long = customer_review(CatalogReview {
            id: Some("i".repeat(MAX_CUSTOMER_REVIEW_FIELD_BYTES + 1)),
            title: Some("t".repeat(MAX_CUSTOMER_REVIEW_FIELD_BYTES + 1)),
            body: "\u{00e9}".repeat(MAX_CUSTOMER_REVIEW_TEXT_BYTES),
            author_name: None,
            overall_rating: Some(-1),
            performance_rating: None,
            story_rating: None,
            submitted_at: None,
        });
        assert_eq!(long.review_id, None);
        assert_eq!(
            long.title.map(|t| t.len()),
            Some(MAX_CUSTOMER_REVIEW_FIELD_BYTES)
        );
        assert!(long.body.len() <= MAX_CUSTOMER_REVIEW_TEXT_BYTES);
        assert!(long.body.len() + 1 >= MAX_CUSTOMER_REVIEW_TEXT_BYTES);
        assert_eq!(long.rating_overall, None);
    }
}
