//! The shared catalog pool: what storefronts sell, stored once as
//! `store_listings` rows with their prices in `listing_offers`.
//!
//! A storefront's catalog answer (a Discover expansion, a deals list, a
//! price quote) is resolved into the book model the same way a scan is
//! (`docs/adr/library-data-model.md`): each title gets a work, an
//! expression and an edition, and a `store_listings` row that nobody
//! holds. The store's own text for the listing (synopsis kept whole,
//! cover, product URL, credits as it prints them, ratings) is stored on
//! that row as parsed columns, and what it costs is stored per audience in
//! `listing_offers`. Per-person tables (`discover_candidates`, the stored
//! feed) and the storefront call cache keep references to listings, so
//! every member whose taste reaches a title shares one row.
//!
//! Work identity always comes from the resolver (shared identifiers, then
//! the work matcher), never from comparing display strings here.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use bookclerk_plugin_abi::TypedDbStatement;
use bookclerk_resolve as resolve;

use super::listing_reads::ListingPage;
use super::taste_rows::{mark_time, taste_mark_of_listing};
use super::write_batches::WriteBatches;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{edition_identifiers, listing_offers, store_listings};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// How long a catalog listing counts as current: a store answer for a
/// listing seen more recently than this refreshes only its prices, not
/// its resolution or text, so overlapping tastes cost one resolve a day.
pub const CATALOG_LISTING_REFRESH: chrono::Duration = chrono::Duration::days(1);

/// Listings deleted per statement when unreferenced catalog listings are
/// pruned, so one delete never walks an unbounded set.
const PRUNE_BATCH: u64 = 500;

/// Who a [`ListingOffer`] price is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OfferAudience {
    /// Someone without an account at the store: the price Discover shows
    /// unless the person has an account there.
    NonMember,
    /// A member or subscriber of the store.
    Member,
}

impl OfferAudience {
    /// The stored `listing_offers.audience` text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NonMember => "non_member",
            Self::Member => "member",
        }
    }

    /// Parses stored audience text; `None` for text a newer release wrote.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "non_member" => Some(Self::NonMember),
            "member" => Some(Self::Member),
            _ => None,
        }
    }
}

/// One price a store quoted for one listing and audience.
#[derive(Debug, Clone, PartialEq)]
pub struct ListingOffer {
    /// Who pays it.
    pub audience: OfferAudience,
    /// Price in minor units of [`Self::currency`], when the store gave one.
    pub price_cents: Option<i64>,
    /// The store's formatted price (`$14.95`), when it gave one.
    pub price_label: Option<String>,
    /// ISO 4217 currency code.
    pub currency: Option<String>,
    /// When the store quoted it.
    pub observed_at: DateTime<Utc>,
}

impl ListingOffer {
    /// True when the offer carries neither a price nor a label.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.price_cents.is_none() && self.price_label.is_none()
    }
}

/// The store's own text for a listing, beyond the title the resolver sees.
///
/// Display only: credits and series here are as the store prints them, and
/// nothing matches on them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListingDetail {
    /// Subtitle.
    pub subtitle: Option<String>,
    /// Authors, comma-separated.
    pub authors: Option<String>,
    /// Narrators, comma-separated.
    pub narrators: Option<String>,
    /// Series name.
    pub series: Option<String>,
    /// Position in the series (`1`, `2.5`).
    pub series_index: Option<String>,
    /// The store's own product id for the series or podcast show (an
    /// Audible series ASIN); store-specific, so it lives on the listing.
    pub series_product_id: Option<String>,
    /// Synopsis, kept whole.
    pub description: Option<String>,
    /// Publisher or imprint.
    pub publisher: Option<String>,
    /// Publication date as the store reports it.
    pub published_at: Option<String>,
    /// Runtime in whole minutes.
    pub length_minutes: Option<i64>,
    /// Language code (`en`).
    pub language: Option<String>,
    /// Cover image URL.
    pub cover_url: Option<String>,
    /// Product page URL.
    pub url: Option<String>,
    /// Community rating (0 to 5).
    pub rating_overall: Option<f64>,
    /// How many ratings back the rating.
    pub rating_count: Option<i64>,
    /// Abridged (`true`), unabridged (`false`) or unknown.
    pub is_abridged: Option<bool>,
    /// Explicit (adult) content (`true`), clean (`false`) or unknown.
    pub is_explicit: Option<bool>,
}

impl ListingDetail {
    /// The store text a scanned library title carries, for its listing.
    ///
    /// Only the fields a scan reports are taken. A title the store marks
    /// unabridged is left unknown, since a scan record cannot tell
    /// unabridged from unreported.
    #[must_use]
    pub fn of_new_book(book: &crate::NewBook) -> Self {
        Self {
            subtitle: book.subtitle.clone(),
            authors: book.authors.clone(),
            narrators: book.narrators.clone(),
            series: book.series.clone(),
            series_index: book.series_index.clone(),
            series_product_id: book.series_asin.clone(),
            publisher: book.publisher.clone(),
            published_at: book.published_at.map(|t| t.to_rfc3339()),
            length_minutes: book.length_minutes,
            is_abridged: book.is_abridged.then_some(true),
            ..Self::default()
        }
    }
}

impl ListingDetail {
    /// The store text of a storefront catalog record, as the store
    /// reported it.
    ///
    /// Everything the record carries is taken, including cover, synopsis,
    /// product page and rating; a podcast episode's show product becomes
    /// [`Self::series_product_id`]. HTML entities are left as the record
    /// has them.
    #[must_use]
    pub fn of_catalog_hit(hit: &bookclerk_storefront::CatalogHit) -> Self {
        Self {
            subtitle: hit.subtitle.clone(),
            authors: hit.authors(),
            narrators: hit.narrators(),
            series: hit.series(),
            series_index: hit.series_index(),
            series_product_id: hit.parent_product_id.clone(),
            description: hit.description.clone(),
            publisher: hit.publisher.clone(),
            published_at: hit.published_at.clone(),
            length_minutes: hit.length_minutes,
            language: hit.language.clone(),
            cover_url: hit.cover_url.clone(),
            url: hit.url.clone(),
            rating_overall: hit.rating_overall,
            rating_count: hit.rating_count,
            is_abridged: hit.is_abridged,
            is_explicit: hit.is_explicit,
        }
    }

    /// True when writing these fields would change the cover `row` stores.
    pub(crate) fn changes_cover(&self, row: &store_listings::Model) -> bool {
        self.cover_url
            .as_deref()
            .map(str::trim)
            .filter(|cover| !cover.is_empty())
            .is_some_and(|cover| row.cover_url.as_deref() != Some(cover))
    }

    /// True when writing these fields would change `row`: a field set here
    /// (blank counts as unset) differs from the stored value.
    #[must_use]
    #[doc(hidden)]
    pub fn changes(&self, row: &store_listings::Model) -> bool {
        fn text(offered: Option<&String>, stored: Option<&String>) -> bool {
            offered
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
                .is_some_and(|v| stored.map(String::as_str) != Some(v))
        }
        text(self.subtitle.as_ref(), row.subtitle.as_ref())
            || text(self.authors.as_ref(), row.authors.as_ref())
            || text(self.narrators.as_ref(), row.narrators.as_ref())
            || text(self.series.as_ref(), row.series.as_ref())
            || text(self.series_index.as_ref(), row.series_index.as_ref())
            || text(
                self.series_product_id.as_ref(),
                row.series_product_id.as_ref(),
            )
            || text(self.description.as_ref(), row.description.as_ref())
            || text(self.publisher.as_ref(), row.publisher.as_ref())
            || text(self.published_at.as_ref(), row.published_at.as_ref())
            || text(self.language.as_ref(), row.language.as_ref())
            || self.changes_cover(row)
            || text(self.url.as_ref(), row.url.as_ref())
            || self
                .length_minutes
                .is_some_and(|v| row.length_minutes != Some(v))
            || self
                .rating_overall
                .filter(|v| v.is_finite())
                .is_some_and(|v| row.rating_overall != Some(v))
            || self
                .rating_count
                .is_some_and(|v| row.rating_count != Some(v))
            || self
                .is_abridged
                .is_some_and(|v| row.is_abridged != Some(i64::from(v)))
            || self
                .is_explicit
                .is_some_and(|v| row.is_explicit != Some(i64::from(v)))
    }
}

/// One store product as a marketplace lists it, the key
/// [`LibraryStore::listing_expressions`] answers by.
///
/// A store's product id names one edition per marketplace, and the same id
/// can name another recording in another marketplace, so a product is only
/// placed reliably together with the marketplace it was seen in.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ListedProduct {
    /// The store's PluginKey (`store_listings.plugin_key`).
    pub plugin_key: String,
    /// The marketplace the product was seen in (`us`, `uk`, ...); empty
    /// when it is not known, which matches every marketplace.
    pub marketplace: String,
    /// The store's product id, as the store reports it (it is compared in
    /// its stored spelling).
    pub product_id: String,
}

impl ListedProduct {
    /// A product of `plugin_key` seen in `marketplace`.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The store's PluginKey.
    /// * `marketplace` - The marketplace, or empty when unknown.
    /// * `product_id` - The store's product id.
    #[must_use]
    pub fn new(
        plugin_key: impl Into<String>,
        marketplace: impl Into<String>,
        product_id: impl Into<String>,
    ) -> Self {
        Self {
            plugin_key: plugin_key.into(),
            marketplace: marketplace.into(),
            product_id: product_id.into(),
        }
    }
}

/// One title a store's catalog answer reported.
#[derive(Debug, Clone)]
pub struct CatalogListing {
    /// What the resolver sees: key, kinds, title, identifiers, credits and
    /// series. Its plugin key and marketplace must be set.
    pub draft: resolve::ListingDraft,
    /// The store's own text for it.
    pub detail: ListingDetail,
    /// Prices the answer quoted (often none: search hits rarely price).
    pub offers: Vec<ListingOffer>,
}

/// A stored catalog listing, as Discover and the wishlist read it.
#[derive(Debug, Clone)]
pub struct CatalogListingRecord {
    /// `store_listings.id`.
    pub id: String,
    /// Provenance-qualified PluginKey of the store.
    pub plugin_key: String,
    /// Lower-cased marketplace.
    pub marketplace: String,
    /// The store's product id.
    pub product_id: String,
    /// The edition the listing sells.
    pub edition_id: String,
    /// That edition's work, when the rows are consistent.
    pub work_id: Option<String>,
    /// That edition's expression (`expressions.id`), when the rows are
    /// consistent. Listings of one expression are the same recording or
    /// text, so their prices compare; listings of one work in different
    /// expressions (a narration and a full-cast dramatisation) do not.
    pub expression_id: Option<String>,
    /// What that expression is (a narration, a dramatisation, ...); `None`
    /// without an expression, or for a kind a newer release wrote.
    pub expression_kind: Option<resolve::ExpressionKind>,
    /// Title as the store lists it.
    pub title: String,
    /// Store category labels.
    pub categories: Option<String>,
    /// The store's own text.
    pub detail: ListingDetail,
    /// ASIN of the edition, preferring one scoped to the marketplace.
    pub asin: Option<String>,
    /// An ISBN of the edition.
    pub isbn: Option<String>,
    /// Stored prices, one per audience.
    pub offers: Vec<ListingOffer>,
    /// When a store last reported the listing.
    pub observed_at: DateTime<Utc>,
}

impl CatalogListingRecord {
    /// The stored offer for `audience`.
    #[must_use]
    pub fn offer(&self, audience: OfferAudience) -> Option<&ListingOffer> {
        self.offers.iter().find(|o| o.audience == audience)
    }
}

/// Text bind for an optional value, trimmed; blank becomes NULL.
fn text_trim(value: Option<&str>) -> bookclerk_plugin_abi::DbValue {
    batch::text_opt(value.map(str::trim).filter(|v| !v.is_empty()))
}

/// The widest listing text, in bytes, that reads back as one cell under
/// `max_cell_bytes` (`0` = unbounded).
#[doc(hidden)]
pub fn cell_room(max_cell_bytes: u32) -> usize {
    match usize::try_from(max_cell_bytes) {
        Ok(0) | Err(_) => usize::MAX,
        Ok(cap) => cap,
    }
}

/// Trimmed store prose cut to `room` bytes at a character boundary.
///
/// Storefront text wider than the session's `maxCellBytes` could be
/// written but never read back, so every full-listing read would refuse
/// the row (#1076). Prose (a description, subtitle or names) keeps as much
/// as fits.
fn prose_within(value: Option<&str>, room: usize) -> bookclerk_plugin_abi::DbValue {
    let Some(text) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return text_trim(None);
    };
    if text.len() <= room {
        return batch::text(text);
    }
    let mut end = room;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text_trim(Some(&text[..end]))
}

/// A trimmed store token (a date, language, id or URL), or NULL when it is
/// wider than `room` bytes: a cut token would be wrong, so the stored value
/// is kept instead.
fn token_within(value: Option<&str>, room: usize) -> bookclerk_plugin_abi::DbValue {
    text_trim(value.map(str::trim).filter(|v| v.len() <= room))
}

/// Real bind, or NULL when absent or not finite.
fn real_opt(value: Option<f64>) -> bookclerk_plugin_abi::DbValue {
    match value.filter(|v| v.is_finite()) {
        Some(v) => bookclerk_plugin_abi::DbValue::Float64(v),
        None => bookclerk_plugin_abi::DbValue::Null(bookclerk_plugin_abi::DbType::Float64),
    }
}

/// The statements that write a listing's store text: [`detail_update`],
/// then, when the text carries a cover, [`edition_cover_fill`], then the
/// mark that has the listing's work's taste row refreshed when somebody
/// holds it ([`taste_mark_of_listing`]): a taste reads the text and no
/// library event announces it, so the caller refreshes the row next, and
/// the mark has the heartbeat do it when that refresh fails.
///
/// `max_cell_bytes` is the session's cell cap: text is bounded to it so the
/// row always reads back. Text that is outside word (`reported_by`) changes
/// no listing and no edition the library vouches for.
fn detail_writes(
    listing_id: &str,
    detail: &ListingDetail,
    reported_by: resolve::Reporter,
    now: &str,
    max_cell_bytes: u32,
) -> Vec<TypedDbStatement> {
    let room = cell_room(max_cell_bytes);
    let mut writes = vec![detail_update(listing_id, detail, reported_by, now, room)];
    if let Some(cover) = detail
        .cover_url
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.len() <= room)
    {
        writes.push(edition_cover_fill(listing_id, cover, reported_by, now));
    }
    writes.extend(taste_mark_of_listing(listing_id, &mark_time()));
    writes
}

/// The statement that gives the edition a listing sells the store's cover
/// when the edition has none yet.
///
/// An edition's own cover is the first one the library shows for it; the
/// first store that reports one sets it, and a later store or a later
/// answer never replaces it.
fn edition_cover_fill(
    listing_id: &str,
    cover: &str,
    reported_by: resolve::Reporter,
    now: &str,
) -> TypedDbStatement {
    let doubtful = match reported_by {
        resolve::Reporter::Library => "",
        resolve::Reporter::Outside => {
            " AND expression_id IN (SELECT x.id FROM expressions x \
             JOIN works w ON w.id = x.work_id WHERE w.vouched = 0)"
        }
    };
    batch::exec(
        &format!(
            "UPDATE editions SET cover_url = ?, updated_at = ? \
             WHERE (cover_url IS NULL OR cover_url = '') \
             AND id IN (SELECT edition_id FROM store_listings WHERE id = ?){doubtful}"
        ),
        vec![
            batch::text(cover),
            batch::text(now),
            batch::text(listing_id),
        ],
    )
}

/// The statement that fills a listing's store text, keeping a stored
/// value the store left out this time. Text is bounded to `room` bytes
/// ([`prose_within`], [`token_within`]).
fn detail_update(
    listing_id: &str,
    detail: &ListingDetail,
    reported_by: resolve::Reporter,
    now: &str,
    room: usize,
) -> TypedDbStatement {
    let doubtful = match reported_by {
        resolve::Reporter::Library => "",
        resolve::Reporter::Outside => " AND vouched = 0",
    };
    batch::exec(
        &format!("UPDATE store_listings SET \
         subtitle = COALESCE(?, subtitle), authors = COALESCE(?, authors), \
         narrators = COALESCE(?, narrators), series = COALESCE(?, series), \
         series_index = COALESCE(?, series_index), \
         series_product_id = COALESCE(?, series_product_id), description = COALESCE(?, description), \
         publisher = COALESCE(?, publisher), published_at = COALESCE(?, published_at), \
         length_minutes = COALESCE(?, length_minutes), language = COALESCE(?, language), \
         cover_url = COALESCE(?, cover_url), url = COALESCE(?, url), \
         rating_overall = COALESCE(?, rating_overall), rating_count = COALESCE(?, rating_count), \
         is_abridged = COALESCE(?, is_abridged), is_explicit = COALESCE(?, is_explicit), \
         observed_at = ?, updated_at = ? \
         WHERE id = ?{doubtful}"),
        vec![
            prose_within(detail.subtitle.as_deref(), room),
            prose_within(detail.authors.as_deref(), room),
            prose_within(detail.narrators.as_deref(), room),
            prose_within(detail.series.as_deref(), room),
            token_within(detail.series_index.as_deref(), room),
            token_within(detail.series_product_id.as_deref(), room),
            prose_within(detail.description.as_deref(), room),
            prose_within(detail.publisher.as_deref(), room),
            token_within(detail.published_at.as_deref(), room),
            batch::int_opt(detail.length_minutes),
            token_within(detail.language.as_deref(), room),
            token_within(detail.cover_url.as_deref(), room),
            token_within(detail.url.as_deref(), room),
            real_opt(detail.rating_overall),
            batch::int_opt(detail.rating_count),
            batch::int_opt(detail.is_abridged.map(i64::from)),
            batch::int_opt(detail.is_explicit.map(i64::from)),
            batch::text(now),
            batch::text(now),
            batch::text(listing_id),
        ],
    )
}

/// The two statements that upsert one offer: `UPDATE`, then
/// `INSERT OR IGNORE` (canonical SQL-v1 has no `DO UPDATE`). An offer
/// older than the stored one does not overwrite it.
fn offer_upsert(listing_id: &str, offer: &ListingOffer) -> [TypedDbStatement; 2] {
    let at = offer.observed_at.to_rfc3339();
    [
        batch::exec(
            "UPDATE listing_offers SET price_cents = ?, price_label = ?, currency = ?, \
             observed_at = ? WHERE listing_id = ? AND audience = ? AND observed_at <= ?",
            vec![
                batch::int_opt(offer.price_cents),
                text_trim(offer.price_label.as_deref()),
                text_trim(offer.currency.as_deref()),
                batch::text(&at),
                batch::text(listing_id),
                batch::text(offer.audience.as_str()),
                batch::text(&at),
            ],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO listing_offers \
             (listing_id, audience, price_cents, price_label, currency, observed_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
            vec![
                batch::text(listing_id),
                batch::text(offer.audience.as_str()),
                batch::int_opt(offer.price_cents),
                text_trim(offer.price_label.as_deref()),
                text_trim(offer.currency.as_deref()),
                batch::text(&at),
            ],
        ),
    ]
}

/// The record a stored listing row reads as, before its work, identifiers
/// and offers are attached.
fn record_of(m: store_listings::Model) -> CatalogListingRecord {
    CatalogListingRecord {
        observed_at: parse_dt(&m.observed_at),
        detail: ListingDetail {
            subtitle: m.subtitle,
            authors: m.authors,
            narrators: m.narrators,
            series: m.series,
            series_index: m.series_index,
            series_product_id: m.series_product_id,
            description: m.description,
            publisher: m.publisher,
            published_at: m.published_at,
            length_minutes: m.length_minutes,
            language: m.language,
            cover_url: m.cover_url,
            url: m.url,
            rating_overall: m.rating_overall,
            rating_count: m.rating_count,
            is_abridged: m.is_abridged.map(|v| v != 0),
            is_explicit: m.is_explicit.map(|v| v != 0),
        },
        id: m.id,
        plugin_key: m.plugin_key,
        marketplace: m.marketplace,
        product_id: m.product_id,
        edition_id: m.edition_id,
        work_id: None,
        expression_id: None,
        expression_kind: None,
        title: m.title,
        categories: m.categories,
        asin: None,
        isbn: None,
        offers: Vec::new(),
    }
}

/// Where one title of a catalog answer stands while its listing is
/// resolved.
enum Outcome {
    /// Not a valid listing.
    Skip,
    /// Its listing is fresh and keeps its resolution.
    Known(String),
    /// Planned from the answer's rows; its link waits for the next shared
    /// batch.
    Pending,
    /// Linked: the plan written, or `None` when other writers kept
    /// changing its rows.
    Linked(Option<Box<resolve::Plan>>),
    /// A second copy of the title at this index.
    SameAs(usize),
}

/// What a title's [`Outcome`] settled to, once every link was written.
enum Settled<'a> {
    /// Not a valid listing.
    Skip,
    /// A listing that was not linked by this title: fresh, or linked by an
    /// earlier copy.
    Known(String),
    /// Linked by this title.
    Linked(&'a resolve::Plan),
    /// Other writers kept changing its rows.
    Unresolved,
}

impl Outcome {
    /// What this outcome settled to; `all` is every title's, which a
    /// [`Outcome::SameAs`] reads its first copy's from.
    fn settled<'a>(&'a self, all: &'a [Outcome]) -> Settled<'a> {
        match self {
            Self::Skip => Settled::Skip,
            Self::Known(id) => Settled::Known(id.clone()),
            Self::Linked(Some(plan)) => Settled::Linked(plan.as_ref()),
            Self::Linked(None) | Self::Pending => Settled::Unresolved,
            Self::SameAs(first) => match all.get(*first).map(|o| o.settled(all)) {
                Some(Settled::Known(id)) => Settled::Known(id),
                Some(Settled::Linked(plan)) => Settled::Known(plan.listing.id.clone()),
                Some(Settled::Skip) | None => Settled::Skip,
                Some(Settled::Unresolved) => Settled::Unresolved,
            },
        }
    }
}

/// The titles of an answer planned from its rows whose links are not
/// written yet.
#[derive(Default)]
struct PendingLinks {
    /// Each link's title, by its index in the answer.
    slots: Vec<usize>,
    /// The links, in the same order.
    links: Vec<super::library_model::PageLink>,
}

impl PendingLinks {
    /// Adds the link of the title at `index`.
    fn push(&mut self, index: usize, link: super::library_model::PageLink) {
        self.slots.push(index);
        self.links.push(link);
    }

    /// Writes the pending links ([`LibraryStore::write_page_links`]) and
    /// records each title's [`Outcome::Linked`].
    ///
    /// # Errors
    ///
    /// As [`LibraryStore::write_page_links`].
    async fn write(
        &mut self,
        store: &LibraryStore,
        page: &mut ListingPage,
        outcome: &mut [Outcome],
    ) -> Result<()> {
        if self.links.is_empty() {
            return Ok(());
        }
        let plans = store
            .write_page_links(std::mem::take(&mut self.links), page)
            .await?;
        for (index, plan) in std::mem::take(&mut self.slots).into_iter().zip(plans) {
            if let Some(slot) = outcome.get_mut(index) {
                *slot = Outcome::Linked(plan.map(Box::new));
            }
        }
        Ok(())
    }
}

/// What [`LibraryStore::record_catalog_listings`] stored for one answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedListings {
    /// One entry per input, in order: the listing id, or `None` for a title
    /// that was not stored.
    pub ids: Vec<Option<String>>,
    /// How many valid titles could not be resolved this time (other writers
    /// kept changing their rows on every attempt). An answer with any is incomplete and should not be
    /// cached, so those titles are tried again.
    pub unresolved: usize,
}

impl LibraryStore {
    /// Stores what a store's catalog answer reported and returns each
    /// title's listing id.
    ///
    /// A title whose listing a store reported within
    /// [`CATALOG_LISTING_REFRESH`] keeps its resolution and text, and only
    /// its offers are written. Any other title is resolved into the book
    /// model as a catalog listing ([`Self::record_catalog_listing`]: work,
    /// expression, edition and listing row, no holding), then its store
    /// text is filled. The titles planned from the answer's rows read
    /// ahead share their link and credit batches
    /// (`write_page_links`); text and offers follow. Every write
    /// goes to the database plugin as atomic host batches sized from its
    /// limits.
    ///
    /// # Arguments
    ///
    /// * `listings` - The titles, in the store's order.
    ///
    /// # Returns
    ///
    /// The listing ids, one per input in order. A title that does not form
    /// a valid listing (a blank title or key, or a field over the listing
    /// limits) gets `None`; so does one whose rows other writers kept
    /// changing on every attempt, which is also counted in
    /// [`RecordedListings::unresolved`] and does not stop the rest of the
    /// answer. A stored title that was not placed stays stale, so the next
    /// answer resolves it again.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError`] when a read or write of the answer's rows
    /// fails, including the resolver's own reads and writes; titles before
    /// the failure may already be stored.
    pub async fn record_catalog_listings(
        &self,
        listings: &[CatalogListing],
    ) -> Result<RecordedListings> {
        let parsed: Vec<Option<resolve::Listing>> = listings
            .iter()
            .map(|l| match resolve::Listing::from_draft(&l.draft) {
                Ok(listing) => Some(listing),
                Err(err) => {
                    tracing::debug!(
                        product = %l.draft.product_id,
                        error = %err,
                        "skip a catalog title that is not a valid listing"
                    );
                    None
                }
            })
            .collect();
        let products: Vec<String> = parsed
            .iter()
            .flatten()
            .map(|l| l.key.product_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut stored: HashMap<(String, String, String), store_listings::Model> = HashMap::new();
        for row in super::library_model::find_chunked_paged::<store_listings::Entity, _>(
            self,
            &products,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            stored.insert(
                (
                    row.plugin_key.clone(),
                    row.marketplace.clone(),
                    row.product_id.clone(),
                ),
                row,
            );
        }
        let now = Utc::now();
        let now_text = now_str();
        // A listing only outside word has is never fresh for the library's
        // own answer, which replaces what it says.
        let is_fresh = |row: &store_listings::Model, reported_by: resolve::Reporter| {
            (row.vouched != 0 || reported_by == resolve::Reporter::Outside)
                && chrono::DateTime::parse_from_rfc3339(&row.observed_at)
                    .is_ok_and(|seen| now.signed_duration_since(seen) <= CATALOG_LISTING_REFRESH)
        };
        // Stale rows this answer names are touched first, in their own
        // batches, so a concurrent prune (which only deletes old rows)
        // cannot remove one between the resolver reusing it and the writes
        // below that reference it. A row pruned before the touch is simply
        // resolved again. The touch moves a row to just past the refresh
        // window, not to now: far from the prune cutoff, yet still stale, so
        // a title whose resolution fails below is resolved again next time
        // instead of passing as fresh. A resolved row gets `now` from its
        // detail write.
        // `stored` was read by product id alone, so it can hold other
        // stores' rows sharing an id (an ISBN); only this answer's keys are
        // touched.
        let named: HashMap<(String, String, String), resolve::Reporter> = parsed
            .iter()
            .flatten()
            .map(|l| {
                (
                    (
                        l.key.plugin_key.clone(),
                        l.key.marketplace.clone(),
                        l.key.product_id.clone(),
                    ),
                    l.reported_by,
                )
            })
            .collect();
        let stale: Vec<String> = stored
            .iter()
            .filter(|(key, row)| named.get(*key).is_some_and(|by| !is_fresh(row, *by)))
            .map(|(_, row)| row.id.clone())
            .collect();
        let touched_text =
            (now - CATALOG_LISTING_REFRESH - chrono::Duration::seconds(1)).to_rfc3339();
        let touch = |chunk: &[String]| {
            let marks = vec!["?"; chunk.len()].join(", ");
            let mut params = vec![batch::text(&touched_text)];
            params.extend(chunk.iter().map(|id| batch::text(id)));
            batch::exec(
                &format!("UPDATE store_listings SET observed_at = ? WHERE id IN ({marks})"),
                params,
            )
        };
        // As few statements as the backend's binds and statement size
        // admit (usually one), all in one batch where they fit.
        let mut touches = WriteBatches::new(self.db_capabilities(), "catalog listing touch");
        for chunk in super::holdings::fitting_chunks(&stale, self.wide_lookup_chunk(), |part| {
            self.admits_statement(&touch(part))
        }) {
            if let Some(full) = touches.push(touch(chunk))? {
                self.run_catalog_batch(full).await?;
            }
        }
        if let Some(last) = touches.finish() {
            self.run_catalog_batch(last).await?;
        }
        // The rows the titles to resolve will ask for are read once for
        // the answer; a title whose rows an earlier title of the answer
        // wrote reads its own (see `ListingPage`).
        let to_resolve: Vec<&resolve::Listing> = parsed
            .iter()
            .flatten()
            .filter(|l| {
                let key = (
                    l.key.plugin_key.clone(),
                    l.key.marketplace.clone(),
                    l.key.product_id.clone(),
                );
                !stored
                    .get(&key)
                    .is_some_and(|row| is_fresh(row, l.reported_by))
            })
            .collect();
        let mut page = if to_resolve.is_empty() {
            None
        } else {
            let no_holder = resolve::Holder::Account(String::new());
            match ListingPage::load(self, &to_resolve, &no_holder).await {
                Ok(page) => Some(page),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "a catalog answer's rows not read ahead; resolving each title on its own"
                    );
                    None
                }
            }
        };
        // First every title's listing: a title not fresh is resolved, those
        // planned from the answer's rows sharing link batches.
        let mut outcome: Vec<Outcome> = Vec::with_capacity(listings.len());
        let mut pending = PendingLinks::default();
        // The first title of each key resolved in this call, so a second
        // copy in the same answer is not sent through the resolver again.
        let mut first_of: HashMap<(String, String, String), usize> = HashMap::new();
        for (index, listing) in parsed.iter().enumerate() {
            let Some(listing) = listing else {
                outcome.push(Outcome::Skip);
                continue;
            };
            let key = (
                listing.key.plugin_key.clone(),
                listing.key.marketplace.clone(),
                listing.key.product_id.clone(),
            );
            if let Some(&first) = first_of.get(&key) {
                outcome.push(Outcome::SameAs(first));
                continue;
            }
            if let Some(row) = stored
                .get(&key)
                .filter(|row| is_fresh(row, listing.reported_by))
            {
                outcome.push(Outcome::Known(row.id.clone()));
                continue;
            }
            first_of.insert(key, index);
            let Some(page) = page.as_mut() else {
                let plan = self.try_link_listing(listing, None).await?;
                outcome.push(Outcome::Linked(plan.map(Box::new)));
                continue;
            };
            match self.plan_catalog_listing_of_page(listing, page).await? {
                Some(link) => {
                    pending.push(index, link);
                    outcome.push(Outcome::Pending);
                }
                None => {
                    // The listing reads its own rows, which must show the
                    // links planned before it.
                    pending.write(self, page, &mut outcome).await?;
                    let plan = self.try_link_catalog_listing_of_page(listing, page).await?;
                    outcome.push(Outcome::Linked(plan.map(Box::new)));
                }
            }
        }
        if let Some(page) = page.as_mut() {
            pending.write(self, page, &mut outcome).await?;
        }
        // Then each title's store text and offers.
        let mut ids = Vec::with_capacity(listings.len());
        let mut batches = WriteBatches::new(self.db_capabilities(), "catalog listing");
        let mut done: HashSet<String> = HashSet::new();
        let mut unresolved = 0usize;
        // The listings of this answer the library vouches for.
        let vouched: HashSet<String> = stored
            .values()
            .filter(|row| row.vouched != 0)
            .map(|row| row.id.clone())
            .collect();
        // Editions whose store text in this answer carries a cover.
        let mut covered_editions: BTreeSet<String> = BTreeSet::new();
        for (index, input) in listings.iter().enumerate() {
            let (id, resolved) = match outcome.get(index).map(|o| o.settled(&outcome)) {
                Some(Settled::Known(id)) => (id, false),
                Some(Settled::Linked(plan)) => {
                    if input
                        .detail
                        .cover_url
                        .as_deref()
                        .is_some_and(|c| !c.trim().is_empty())
                    {
                        covered_editions.insert(plan.listing.edition_id.clone());
                    }
                    (plan.listing.id.clone(), true)
                }
                Some(Settled::Unresolved) => {
                    // Other writers kept changing this title's rows; that
                    // one title does not cost the answer. Any other
                    // failure fails the call above.
                    tracing::warn!(
                        product = %input.draft.product_id,
                        "a catalog title kept changing under other writers; it is tried again next time"
                    );
                    unresolved += 1;
                    ids.push(None);
                    continue;
                }
                Some(Settled::Skip) | None => {
                    ids.push(None);
                    continue;
                }
            };
            // A title an answer lists twice is written once, with the
            // first copy's text and every copy's offers.
            if resolved && done.insert(id.clone()) {
                if let Some(full) = batches.push_group(detail_writes(
                    &id,
                    &input.detail,
                    input.draft.reported_by,
                    &now_text,
                    self.db_capabilities().max_cell_bytes,
                ))? {
                    self.run_catalog_batch(full).await?;
                }
            }
            // Outside word quotes no price on a listing the library vouches
            // for.
            let quotes =
                input.draft.reported_by == resolve::Reporter::Library || !vouched.contains(&id);
            for offer in input.offers.iter().filter(|o| quotes && !o.is_empty()) {
                if let Some(full) = batches.push_group(offer_upsert(&id, offer).to_vec())? {
                    self.run_catalog_batch(full).await?;
                }
            }
            ids.push(Some(id));
        }
        if let Some(last) = batches.finish() {
            self.run_catalog_batch(last).await?;
        }
        // A title somebody holds can be listed here too, and a taste reads
        // its listing's text; no library event announces these writes.
        self.refresh_taste_rows_of_listings(&done.into_iter().collect::<Vec<_>>())
            .await?;
        // A cover can make another edition the better cover edition of a
        // held work whose row was written before the cover was known.
        self.refresh_covered_works(&covered_editions.into_iter().collect::<Vec<_>>())
            .await?;
        Ok(RecordedListings { ids, unresolved })
    }

    /// Records `listing` on stored edition `edition_id`, chosen by the
    /// caller, without the resolver: no work, expression or edition is
    /// created, and no identifier is added to the edition.
    ///
    /// This is the guarded path for a branch's catalog answer that names an
    /// edition by ISBN only, matched to the one edition of the asked work
    /// that carries that ISBN (`control_plane::catalog_lookup`). The listing
    /// row is inserted only while the edition exists and no listing of the
    /// same store, marketplace and product id is stored; a stored one is
    /// reused only when it already sells `edition_id`, and is never moved.
    ///
    /// # Returns
    ///
    /// The listing id, or `None` when the draft is not a valid listing or a
    /// listing of that product already sells another edition.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_catalog_listing_on_edition(
        &self,
        listing: &CatalogListing,
        edition_id: &str,
    ) -> Result<Option<String>> {
        let Ok(parsed) = resolve::Listing::from_draft(&listing.draft) else {
            return Ok(None);
        };
        let key = &parsed.key;
        let find = || {
            store_listings::Entity::find()
                .filter(store_listings::Column::PluginKey.eq(key.plugin_key.as_str()))
                .filter(store_listings::Column::Marketplace.eq(key.marketplace.as_str()))
                .filter(store_listings::Column::ProductId.eq(key.product_id.as_str()))
        };
        let now_text = now_str();
        let mut statements = Vec::new();
        if find()
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .is_none()
        {
            statements.push(batch::exec(
                "INSERT OR IGNORE INTO store_listings \
                 (id, plugin_key, marketplace, product_id, edition_id, title, vouched, \
                  observed_at, created_at, updated_at) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ? \
                 WHERE EXISTS (SELECT 1 FROM editions WHERE id = ?)",
                vec![
                    batch::text(&uuid::Uuid::new_v4().to_string()),
                    batch::text(&key.plugin_key),
                    batch::text(&key.marketplace),
                    batch::text(&key.product_id),
                    batch::text(edition_id),
                    batch::text(&parsed.title),
                    batch::int(i64::from(parsed.reported_by == resolve::Reporter::Library)),
                    batch::text(&now_text),
                    batch::text(&now_text),
                    batch::text(&now_text),
                    batch::text(edition_id),
                ],
            ));
            self.run_catalog_batch(statements).await?;
            statements = Vec::new();
        }
        let Some(row) = find().one(&self.db).await.map_err(LibraryError::Orm)? else {
            return Ok(None);
        };
        if row.edition_id != edition_id {
            return Ok(None);
        }
        // The listing is marked observed in the same batch as its detail, so
        // the catalog prune can't remove it in between; a listing removed
        // or moved since the read writes nothing and is not reported.
        //
        // The library's own report of a listing outside word filed makes it
        // the library's, and nothing outside word said about it stays.
        let confirms = parsed.reported_by == resolve::Reporter::Library && row.vouched == 0;
        let (confirmed, mut binds) = if confirms {
            statements.push(batch::exec(
                "UPDATE store_listings SET categories = NULL, subtitle = NULL, \
                 authors = NULL, narrators = NULL, series = NULL, series_index = NULL, \
                 series_product_id = NULL, description = NULL, publisher = NULL, \
                 published_at = NULL, length_minutes = NULL, language = NULL, \
                 cover_url = NULL, url = NULL, rating_overall = NULL, rating_count = NULL, \
                 is_abridged = NULL, is_explicit = NULL \
                 WHERE id = ? AND edition_id = ? AND vouched = 0",
                vec![batch::text(&row.id), batch::text(edition_id)],
            ));
            ("vouched = 1, title = ?, ", vec![batch::text(&parsed.title)])
        } else {
            ("", Vec::new())
        };
        binds.extend([
            batch::text(&now_text),
            batch::text(&now_text),
            batch::text(&row.id),
            batch::text(edition_id),
        ]);
        statements.push(batch::exec(
            &format!(
                "UPDATE store_listings SET {confirmed}observed_at = ?, updated_at = ? \
                 WHERE id = ? AND edition_id = ?"
            ),
            binds,
        ));
        let observed = statements.len() - 1;
        statements.extend(detail_writes(
            &row.id,
            &listing.detail,
            parsed.reported_by,
            &now_text,
            self.db_capabilities().max_cell_bytes,
        ));
        let quotes = parsed.reported_by == resolve::Reporter::Library || row.vouched == 0;
        for offer in listing.offers.iter().filter(|o| quotes && !o.is_empty()) {
            statements.extend(offer_upsert(&row.id, offer));
        }
        let operation_id = format!("catalog-listings-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        // The edition may be one somebody holds, and a taste reads its
        // listing's text.
        self.refresh_taste_rows_of_listings(std::slice::from_ref(&row.id))
            .await?;
        Ok((batch::rows_affected(&reply, observed) == 1).then_some(row.id))
    }

    /// Stores prices a store quoted for listings already in the pool.
    ///
    /// # Arguments
    ///
    /// * `offers` - `(listing id, offer)` pairs. An offer older than the
    ///   stored one for the same audience is ignored; one for a listing no
    ///   longer stored fails its foreign key and is dropped with its batch,
    ///   while the other batches are still written.
    ///
    /// # Errors
    ///
    /// Returns the first batch's database error, after every batch was
    /// tried.
    pub async fn record_listing_offers(&self, offers: &[(String, ListingOffer)]) -> Result<()> {
        let mut batches = WriteBatches::new(self.db_capabilities(), "listing offer");
        let mut first_error = None;
        for (listing_id, offer) in offers.iter().filter(|(_, o)| !o.is_empty()) {
            if let Some(full) = batches.push_group(offer_upsert(listing_id, offer).to_vec())? {
                if let Err(err) = self.run_catalog_batch(full).await {
                    first_error.get_or_insert(err);
                }
            }
        }
        if let Some(last) = batches.finish() {
            if let Err(err) = self.run_catalog_batch(last).await {
                first_error.get_or_insert(err);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Fills a stored listing's store text, keeping a stored value `detail`
    /// leaves out. A cover in `detail` also becomes the cover of the
    /// edition the listing sells when that edition has none.
    ///
    /// # Arguments
    ///
    /// * `listing_id` - `store_listings.id`; an id no longer stored writes
    ///   nothing.
    /// * `detail` - The store's text for it.
    /// * `reported_by` - Whose word it is; outside word changes no listing
    ///   the library vouches for.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    #[doc(hidden)]
    pub async fn record_listing_detail(
        &self,
        listing_id: &str,
        detail: &ListingDetail,
        reported_by: resolve::Reporter,
    ) -> Result<()> {
        self.run_catalog_batch(detail_writes(
            listing_id,
            detail,
            reported_by,
            &now_str(),
            self.db_capabilities().max_cell_bytes,
        ))
        .await
    }

    /// Whether writing `detail` gives the stored listing `listing_id` a
    /// cover it does not have yet, so its work's page index row needs a
    /// refresh once the text is written ([`Self::refresh_covered_works`]).
    ///
    /// # Errors
    ///
    /// Returns the database read error.
    pub(crate) async fn gains_cover(
        &self,
        listing_id: &str,
        detail: &ListingDetail,
    ) -> Result<bool> {
        if detail.cover_url.is_none() {
            return Ok(false);
        }
        let row = store_listings::Entity::find_by_id(listing_id.to_string())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.is_some_and(|row| detail.changes_cover(&row)))
    }

    /// Fills the store text of many stored listings, in batches sized from
    /// the database plugin's limits.
    ///
    /// # Arguments
    ///
    /// * `details` - Listing id, store text and whose word it is; an id no
    ///   longer stored writes nothing.
    ///
    /// # Errors
    ///
    /// Returns the first batch's database error, after every batch was
    /// tried.
    pub(crate) async fn record_listing_details(
        &self,
        details: &[(String, ListingDetail, resolve::Reporter)],
    ) -> Result<()> {
        let now = now_str();
        let mut batches = WriteBatches::new(self.db_capabilities(), "listing text");
        let mut first_error = None;
        for (listing_id, detail, reported_by) in details {
            if let Some(full) = batches.push_group(detail_writes(
                listing_id,
                detail,
                *reported_by,
                &now,
                self.db_capabilities().max_cell_bytes,
            ))? {
                if let Err(err) = self.run_catalog_batch(full).await {
                    first_error.get_or_insert(err);
                }
            }
        }
        if let Some(last) = batches.finish() {
            if let Err(err) = self.run_catalog_batch(last).await {
                first_error.get_or_insert(err);
            }
        }
        // A taste reads a held listing's subtitle and series id, and no
        // library event announces this write.
        let written: Vec<String> = details.iter().map(|(id, _, _)| id.clone()).collect();
        if let Err(err) = self.refresh_taste_rows_of_listings(&written).await {
            first_error.get_or_insert(err);
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Fills the store text of stored listings named by their store key, as
    /// a store's answer for titles the library already lists would.
    ///
    /// Each listing keeps a stored value its text leaves out, and a cover
    /// in the text also becomes the cover of the edition the listing sells
    /// when that edition has none.
    ///
    /// # Arguments
    ///
    /// * `texts` - `(store key, store text)` pairs; a key with no stored
    ///   listing is skipped.
    ///
    /// A held work whose edition gained a cover has its page index row
    /// refreshed, so the row can name that edition as its cover edition.
    ///
    /// # Returns
    ///
    /// How many of `texts` named a stored listing.
    ///
    /// # Errors
    ///
    /// Returns the database error of the listing read, of the first write
    /// batch that failed (after every batch was tried), or of the row
    /// refresh.
    pub async fn record_store_text(
        &self,
        texts: &[(resolve::ListingKey, ListingDetail)],
    ) -> Result<usize> {
        let products: Vec<String> = texts
            .iter()
            .map(|(key, _)| key.product_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        // Several stores can share a product id (an ISBN), so the read is
        // paged by result rows, not only by bind count.
        let rows = super::library_model::find_chunked_paged::<store_listings::Entity, _>(
            self,
            &products,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let listings: HashMap<(String, String, String), (String, String)> = rows
            .into_iter()
            .map(|row| {
                (
                    (row.plugin_key, row.marketplace, row.product_id),
                    (row.id, row.edition_id),
                )
            })
            .collect();
        let mut writes: Vec<(String, ListingDetail, resolve::Reporter)> = Vec::new();
        let mut covered_editions: BTreeSet<String> = BTreeSet::new();
        for (key, detail) in texts {
            let Some((id, edition_id)) = listings.get(&(
                key.plugin_key.clone(),
                key.marketplace.clone(),
                key.product_id.clone(),
            )) else {
                continue;
            };
            if detail
                .cover_url
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
            {
                covered_editions.insert(edition_id.clone());
            }
            writes.push((id.clone(), detail.clone(), resolve::Reporter::Library));
        }
        self.record_listing_details(&writes).await?;
        // A cover can make another edition the better cover edition of a
        // held work whose row was written before the cover was known.
        self.refresh_covered_works(&covered_editions.into_iter().collect::<Vec<_>>())
            .await?;
        Ok(writes.len())
    }

    /// Reads the stored listings of `products`, each a `(plugin key, store
    /// product id)` pair, in any marketplace.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn listings_of_products(
        &self,
        products: &[(String, String)],
    ) -> Result<Vec<store_listings::Model>> {
        let ids: Vec<String> = products
            .iter()
            .map(|(_, product_id)| product_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let wanted: HashSet<(&str, &str)> = products
            .iter()
            .map(|(plugin_key, product_id)| (plugin_key.as_str(), product_id.as_str()))
            .collect();
        // Several stores can share a product id (an ISBN), so the read is
        // paged by result rows, not only by bind count.
        let rows = super::library_model::find_chunked_paged::<store_listings::Entity, _>(
            self,
            &ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        Ok(rows
            .into_iter()
            .filter(|row| wanted.contains(&(row.plugin_key.as_str(), row.product_id.as_str())))
            .collect())
    }

    /// The cover the library already stores for a title its stores list,
    /// by the first of `products` that has one: the cover of the edition a
    /// stored listing of that product sells, as a work's details choose it
    /// (the edition's own, its listings', then its work's).
    ///
    /// A cover the library holds comes before any metadata lookup, so a
    /// title's dialog and list row show the same image and a lookup is
    /// only made for a title the library has no cover of.
    ///
    /// # Arguments
    ///
    /// * `products` - `(plugin key, store product id)` pairs, best first.
    ///
    /// # Returns
    ///
    /// The cover URL, or `None` when no product names a stored listing
    /// whose edition has a cover.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn stored_cover_of_products(
        &self,
        products: &[(String, String)],
    ) -> Result<Option<String>> {
        if products.is_empty() {
            return Ok(None);
        }
        let rows = self.listings_of_products(products).await?;
        let editions: Vec<String> = rows
            .iter()
            .map(|row| row.edition_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if editions.is_empty() {
            return Ok(None);
        }
        let covers = self.edition_cover_urls(&editions).await?;
        for (plugin_key, product_id) in products {
            let found = rows
                .iter()
                .filter(|row| row.plugin_key == *plugin_key && row.product_id == *product_id)
                .find_map(|row| covers.get(&row.edition_id));
            if let Some(cover) = found {
                return Ok(Some(cover.clone()));
            }
        }
        Ok(None)
    }

    /// Keeps a cover a metadata lookup found for a title on the stored
    /// listings of its store products that have none, so the library's
    /// rows and later lookups use it without asking again.
    ///
    /// A listing that already has a cover keeps it, and nothing else on a
    /// listing changes. The cover also becomes the cover of the edition the
    /// listing sells when that edition has none, and the held works of
    /// covered editions have their page index rows refreshed, as
    /// [`Self::record_store_text`] does. A cover longer than the database
    /// stores in one cell is not kept.
    ///
    /// # Arguments
    ///
    /// * `products` - `(plugin key, store product id)` pairs of the title.
    /// * `cover_url` - The cover the lookup found.
    ///
    /// # Returns
    ///
    /// How many listings gained the cover.
    ///
    /// # Errors
    ///
    /// Returns the database error of the read, of the first write batch
    /// that failed, or of the row refresh.
    pub async fn keep_found_cover(
        &self,
        products: &[(String, String)],
        cover_url: &str,
    ) -> Result<usize> {
        let cover_url = cover_url.trim();
        if products.is_empty() || cover_url.is_empty() {
            return Ok(0);
        }
        if cover_url.len() > cell_room(self.db_capabilities().max_cell_bytes) {
            return Ok(0);
        }
        let rows = self.listings_of_products(products).await?;
        let now = now_str();
        let mut batches = WriteBatches::new(self.db_capabilities(), "found covers");
        let mut first_error = None;
        let mut covered_editions: BTreeSet<String> = BTreeSet::new();
        let mut kept = 0usize;
        for row in rows {
            if row
                .cover_url
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
            {
                continue;
            }
            covered_editions.insert(row.edition_id.clone());
            kept += 1;
            // Only the cover: the listing's store text and when the store
            // last answered for it stay as they are.
            let writes = vec![
                batch::exec(
                    "UPDATE store_listings SET cover_url = ?, updated_at = ? \
                     WHERE id = ? AND (cover_url IS NULL OR cover_url = '')",
                    vec![
                        batch::text(cover_url),
                        batch::text(&now),
                        batch::text(&row.id),
                    ],
                ),
                edition_cover_fill(&row.id, cover_url, resolve::Reporter::Library, &now),
            ];
            if let Some(full) = batches.push_group(writes)? {
                if let Err(err) = self.run_catalog_batch(full).await {
                    first_error.get_or_insert(err);
                }
            }
        }
        if let Some(last) = batches.finish() {
            if let Err(err) = self.run_catalog_batch(last).await {
                first_error.get_or_insert(err);
            }
        }
        if let Some(err) = first_error {
            return Err(err);
        }
        self.refresh_covered_works(&covered_editions.into_iter().collect::<Vec<_>>())
            .await?;
        Ok(kept)
    }

    /// Refreshes the page index rows of the held works whose editions in
    /// `edition_ids` just gained a store cover, so a row can name the newly
    /// covered edition as its cover edition (#1050, #1052). Unheld works
    /// have no row a patron sees and are left alone.
    ///
    /// The covers are stored by now, so a later write of the same ones finds
    /// nothing to refresh. A failed refresh therefore drops the finished
    /// index build, and the next heartbeat rebuilds every row.
    ///
    /// # Errors
    ///
    /// Returns the read or write error when the build could not be dropped
    /// either.
    pub(crate) async fn refresh_covered_works(&self, edition_ids: &[String]) -> Result<()> {
        let refreshed = match self.held_works_of_editions(edition_ids).await {
            Ok(works) if works.is_empty() => return Ok(()),
            Ok(works) => self.refresh_library_works(&works).await.map(|_| ()),
            Err(err) => Err(err),
        };
        let Err(err) = refreshed else {
            return Ok(());
        };
        tracing::warn!(
            error = %err,
            "library rows of newly covered titles not refreshed; rebuilding the library index"
        );
        self.drop_library_index_build().await.map_err(|_| err)
    }

    /// Sends one chunk of catalog writes as one atomic host batch.
    async fn run_catalog_batch(&self, statements: Vec<TypedDbStatement>) -> Result<()> {
        let operation_id = format!("catalog-listings-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Reads stored listings by id, with their work, identifiers and offers.
    ///
    /// Rows are read in chunks sized to the backend's binds and statement
    /// size (`find_chunked`); a chunk whose result
    /// would pass the database plugin's `maxResultBytes` (long synopses) is
    /// split and read again.
    ///
    /// # Arguments
    ///
    /// * `ids` - `store_listings` ids; duplicates are read once.
    ///
    /// # Returns
    ///
    /// The listings found, in the order of `ids` (first occurrence); ids no
    /// longer stored are left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn catalog_listings(&self, ids: &[String]) -> Result<Vec<CatalogListingRecord>> {
        let unique: Vec<String> = {
            let mut seen = BTreeSet::new();
            ids.iter()
                .filter(|id| seen.insert(id.as_str()))
                .cloned()
                .collect()
        };
        let mut rows: HashMap<String, CatalogListingRecord> = super::library_model::find_chunked::<
            store_listings::Entity,
            _,
        >(self, &unique, |part| {
            store_listings::Entity::find()
                .filter(store_listings::Column::Id.is_in(part.iter().cloned()))
        })
        .await?
        .into_iter()
        .map(|m| (m.id.clone(), record_of(m)))
        .collect();
        let editions: BTreeSet<String> = rows.values().map(|r| r.edition_id.clone()).collect();
        let edition_list: Vec<String> = editions.iter().cloned().collect();
        let placement_of = self.placements_of_editions(editions).await?;
        let mut identifiers: HashMap<String, Vec<edition_identifiers::Model>> = HashMap::new();
        for m in super::library_model::find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            &edition_list,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Value,
                edition_identifiers::Column::Marketplace,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            identifiers.entry(m.edition_id.clone()).or_default().push(m);
        }
        let listing_ids: Vec<String> = rows.keys().cloned().collect();
        let mut offers: HashMap<String, Vec<ListingOffer>> = HashMap::new();
        for m in super::library_model::find_chunked_paged::<listing_offers::Entity, _>(
            self,
            &listing_ids,
            &[
                listing_offers::Column::ListingId,
                listing_offers::Column::Audience,
            ],
            |part| {
                listing_offers::Entity::find()
                    .filter(listing_offers::Column::ListingId.is_in(part.iter().cloned()))
            },
        )
        .await?
        {
            let Some(audience) = OfferAudience::parse(&m.audience) else {
                continue;
            };
            offers.entry(m.listing_id).or_default().push(ListingOffer {
                audience,
                price_cents: m.price_cents,
                price_label: m.price_label,
                currency: m.currency,
                observed_at: parse_dt(&m.observed_at),
            });
        }
        for record in rows.values_mut() {
            if let Some(placement) = placement_of.get(&record.edition_id) {
                record.work_id = Some(placement.work_id.clone());
                record.expression_id = Some(placement.expression_id.clone());
                record.expression_kind = placement.kind;
            }
            if let Some(ids) = identifiers.get(&record.edition_id) {
                let asins = || ids.iter().filter(|m| m.scheme == "asin");
                record.asin = asins()
                    .find(|m| m.marketplace == record.marketplace)
                    .or_else(|| asins().find(|m| m.marketplace.is_empty()))
                    .or_else(|| asins().next())
                    .map(|m| m.value.clone());
                record.isbn = ids
                    .iter()
                    .filter(|m| m.scheme == "isbn")
                    .map(|m| m.value.clone())
                    .min();
            }
            if let Some(mut list) = offers.remove(&record.id) {
                list.sort_by_key(|o| o.audience);
                record.offers = list;
            }
        }
        Ok(unique.iter().filter_map(|id| rows.remove(id)).collect())
    }

    /// The expressions (recordings) the shared listing pool placed each
    /// store product in, in the marketplace it was seen in.
    ///
    /// A store's product id names one edition per marketplace, but one id
    /// can name different recordings in two marketplaces. So a product is
    /// placed by the listings of its own marketplace; only when the pool
    /// lists it in no such marketplace (or the marketplace is not known)
    /// do its listings in every marketplace count, each with its own
    /// expression. A product the pool never listed is left out.
    ///
    /// # Arguments
    ///
    /// * `products` - The products asked about (the product id is compared
    ///   in its stored spelling, the marketplace ignoring ASCII case).
    ///
    /// # Returns
    ///
    /// Each pooled product's expression ids, keyed by the product as given.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn listing_expressions(
        &self,
        products: &[ListedProduct],
    ) -> Result<HashMap<ListedProduct, BTreeSet<String>>> {
        let stored: Vec<(String, String, &ListedProduct)> = products
            .iter()
            .map(|asked| {
                (
                    asked.plugin_key.clone(),
                    resolve::stored_product_id(&asked.product_id),
                    asked,
                )
            })
            .filter(|(key, product, _)| !key.trim().is_empty() && !product.is_empty())
            .collect();
        let ids: Vec<String> = stored
            .iter()
            .map(|(_, product, _)| product.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        // Several stores can share a product id (an ISBN), so the read is
        // paged by result rows, not only by bind count.
        let rows = super::library_model::find_chunked_paged::<store_listings::Entity, _>(
            self,
            &ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        // Each product's editions, with the marketplace that listed each.
        let mut editions_of: HashMap<(String, String), Vec<(String, String)>> = HashMap::new();
        for row in rows {
            editions_of
                .entry((row.plugin_key, row.product_id))
                .or_default()
                .push((row.marketplace, row.edition_id));
        }
        let all_editions: BTreeSet<String> = editions_of
            .values()
            .flatten()
            .map(|(_, edition)| edition.clone())
            .collect();
        let placement_of = self.placements_of_editions(all_editions).await?;
        let mut out = HashMap::new();
        for (key, product, asked) in stored {
            let Some(listed) = editions_of.get(&(key, product)) else {
                continue;
            };
            let wanted = asked.marketplace.trim();
            let in_market: Vec<&String> = listed
                .iter()
                .filter(|(market, _)| {
                    !wanted.is_empty() && market.trim().eq_ignore_ascii_case(wanted)
                })
                .map(|(_, edition)| edition)
                .collect();
            // Listings of another marketplace count only when the pool
            // lists the product in none it was asked about.
            let editions: Vec<&String> = if in_market.is_empty() {
                listed.iter().map(|(_, edition)| edition).collect()
            } else {
                in_market
            };
            let expressions: BTreeSet<String> = editions
                .into_iter()
                .filter_map(|edition| placement_of.get(edition))
                .map(|placement| placement.expression_id.clone())
                .collect();
            if !expressions.is_empty() {
                out.insert(asked.clone(), expressions);
            }
        }
        Ok(out)
    }

    /// Deletes catalog listings nothing refers to any more.
    ///
    /// A listing is deleted when no store reported it since `cutoff` and
    /// nothing refers to it. Its offers go with
    /// it. The edition, expression and work it made stay, since other rows
    /// (a wish, a later scan) may use them.
    ///
    /// # Returns
    ///
    /// How many listings were deleted.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn prune_catalog_listings(&self, cutoff: DateTime<Utc>) -> Result<u64> {
        let cutoff = cutoff.to_rfc3339();
        let mut total = 0;
        loop {
            let statement = batch::exec(
                &format!(
                    "DELETE FROM store_listings WHERE id IN (\
                     SELECT l.id FROM store_listings l WHERE l.observed_at < ? \
                     AND {UNREFERENCED_LISTING} LIMIT {PRUNE_BATCH})"
                ),
                vec![batch::text(&cutoff)],
            );
            let deleted = self.run_prune(statement).await?;
            total += deleted;
            if deleted < PRUNE_BATCH {
                return Ok(total);
            }
        }
    }

    /// Keeps the shared listing pool within `max_listings`: when it holds
    /// more, the listings no store has reported for longest, among those
    /// nothing refers to, are deleted until it
    /// fits or none is left to delete. Their offers go with them; editions,
    /// expressions and works stay.
    ///
    /// # Returns
    ///
    /// How many listings were deleted.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn prune_catalog_listings_over(&self, max_listings: u64) -> Result<u64> {
        use sea_orm::PaginatorTrait as _;
        let held = store_listings::Entity::find().count(&self.db).await?;
        let mut excess = held.saturating_sub(max_listings);
        let mut total = 0;
        while excess > 0 {
            let take = excess.min(PRUNE_BATCH);
            let statement = batch::exec(
                &format!(
                    "DELETE FROM store_listings WHERE id IN (\
                     SELECT l.id FROM store_listings l WHERE {UNREFERENCED_LISTING} \
                     ORDER BY l.observed_at ASC, l.id ASC LIMIT {take})"
                ),
                Vec::new(),
            );
            let deleted = self.run_prune(statement).await?;
            total += deleted;
            if deleted < take {
                break;
            }
            excess -= deleted;
        }
        if total > 0 {
            // The relations of the pruned listings go with them; a backend
            // that does not enforce the cascade keeps no orphans either.
            self.run_prune(batch::exec(
                "DELETE FROM listing_relations WHERE NOT EXISTS \
                 (SELECT 1 FROM store_listings l WHERE l.id = listing_relations.to_listing_id) \
                 OR NOT EXISTS \
                 (SELECT 1 FROM store_listings l WHERE l.id = listing_relations.from_listing_id)",
                Vec::new(),
            ))
            .await?;
        }
        Ok(total)
    }

    /// Runs one prune `statement` in its own host batch.
    ///
    /// # Returns
    ///
    /// How many rows it deleted.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn run_prune(&self, statement: TypedDbStatement) -> Result<u64> {
        let operation_id = format!("catalog-prune-{}", uuid::Uuid::new_v4());
        let reply = self
            .execute_host_batch(batch::request(&operation_id, vec![statement]))
            .await?;
        Ok(batch::rows_affected(&reply, 0))
    }
}

/// The condition (on a `store_listings` row aliased `l`) that nothing
/// refers to the listing: nobody holds it, no Discover subject has it as a
/// candidate, no cached storefront call lists it, no wish names it and no
/// resolution override names it.
const UNREFERENCED_LISTING: &str =
    "NOT EXISTS (SELECT 1 FROM holdings h WHERE h.listing_id = l.id) \
     AND NOT EXISTS (SELECT 1 FROM discover_candidates c WHERE c.listing_id = l.id) \
     AND NOT EXISTS (SELECT 1 FROM discover_store_call_hits s WHERE s.listing_id = l.id) \
     AND NOT EXISTS (SELECT 1 FROM title_request_sources w WHERE w.listing_id = l.id) \
     AND NOT EXISTS (SELECT 1 FROM resolution_overrides o \
       WHERE o.subject_kind = 'listing' AND o.subject_id = l.id)";
