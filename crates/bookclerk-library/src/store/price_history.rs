//! What store listings cost and used to cost (`docs/adr/store-prices.md`).
//!
//! Every price a store quotes becomes the listing's current offer
//! (`listing_offers`) and part of its history (`listing_price_history`):
//! one row per stretch in which nothing changed, so a price asked for every
//! day for a year is one row, not 365.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use bookclerk_plugin_abi::TypedDbStatement;
use bookclerk_resolve as resolve;
use bookclerk_storefront::{CreditSale, OfferTerms};

use super::catalog_listings::{ListedProduct, ListingOffer, OfferAudience};
use super::library_model::find_chunked_paged;
use super::write_batches::WriteBatches;
use super::{parse_dt, LibraryStore};
use crate::entities::{editions, listing_offers, listing_price_history, store_listings};
use crate::error::Result;
use crate::store_support::batch;

/// How often the last-seen time of an unchanged price is written.
const HISTORY_STEP: chrono::Duration = chrono::Duration::hours(1);

/// How far apart the times of two prices of one quote may be. A store states
/// both at once; the minute is for a wish, whose two prices come from two
/// lookups made together.
pub const SAME_QUOTE_LAG: chrono::Duration = chrono::Duration::minutes(1);

/// Days a price is kept in the history after it was last seen.
pub const PRICE_HISTORY_DAYS: i64 = 730;

/// One stretch of time a price stayed the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceStretch {
    /// Who paid it.
    pub audience: OfferAudience,
    /// When the store first quoted it.
    pub first_seen_at: DateTime<Utc>,
    /// When the store last quoted it, to about an hour.
    pub last_seen_at: DateTime<Utc>,
    /// Price in minor units of [`Self::currency`]; `0` is free.
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code.
    pub currency: Option<String>,
    /// What a sale lowered the price from, in the same minor units.
    pub regular_price_cents: Option<i64>,
    /// Price in the store's credits.
    pub credit_price: Option<i64>,
}

/// A listing of a recording, with what it costs.
#[derive(Debug, Clone, PartialEq)]
pub struct PricedListingRow {
    /// `store_listings.id`.
    pub listing_id: String,
    /// The store's PluginKey.
    pub plugin_key: String,
    /// Lower-cased marketplace.
    pub marketplace: String,
    /// The store's product id.
    pub product_id: String,
    /// Title as the store lists it.
    pub title: String,
    /// The store's product page.
    pub url: Option<String>,
    /// Stored prices, one per audience.
    pub offers: Vec<ListingOffer>,
}

impl PricedListingRow {
    /// The stored offer for `audience`.
    #[must_use]
    pub fn offer(&self, audience: OfferAudience) -> Option<&ListingOffer> {
        self.offers.iter().find(|o| o.audience == audience)
    }
}

/// A product as `store_listings` spells it: its PluginKey, marketplace and
/// product id.
type ProductKey = (String, String, String);

/// The [`ProductKey`] of `product`.
fn stored_key(product: &ListedProduct) -> ProductKey {
    (
        product.plugin_key.clone(),
        product.marketplace.trim().to_ascii_lowercase(),
        resolve::stored_product_id(&product.product_id),
    )
}

/// Text bind for an optional value, trimmed; blank becomes NULL.
fn text_trim(value: Option<&str>) -> bookclerk_plugin_abi::DbValue {
    batch::text_opt(value.map(str::trim).filter(|v| !v.is_empty()))
}

/// The offers in the order [`offer_upsert`] needs them written: a listing's
/// member price before everyone's.
pub(super) fn write_order<T>(
    offers: impl IntoIterator<Item = T>,
    audience: impl Fn(&T) -> OfferAudience,
) -> Vec<T> {
    let mut offers: Vec<T> = offers.into_iter().collect();
    offers.sort_by_key(|offer| std::cmp::Reverse(audience(offer)));
    offers
}

/// The statements that store one offer: its history, then `UPDATE` and
/// `INSERT OR IGNORE` (canonical SQL-v1 has no `DO UPDATE`) for the current
/// price. An offer older than the stored one changes nothing.
///
/// The history is written first because it compares the offer with the ones
/// stored before it. For the same reason a quote's member price is written
/// before everyone's (see [`write_order`]).
pub(super) fn offer_upsert(listing_id: &str, offer: &ListingOffer) -> Vec<TypedDbStatement> {
    let at = offer.observed_at.to_rfc3339();
    let terms = &offer.terms;
    let values = || {
        vec![
            batch::int_opt(offer.price_cents),
            text_trim(offer.price_label.as_deref()),
            text_trim(offer.currency.as_deref()),
            batch::int_opt(terms.regular_price_cents),
            text_trim(terms.regular_price_label.as_deref()),
            batch::text_opt(terms.sale_ends_at.map(|at| at.to_rfc3339()).as_deref()),
            batch::int_opt(terms.credit_price),
            batch::text(terms.credit_sale.as_str()),
            batch::text(&at),
        ]
    };
    let key = || {
        [
            batch::text(listing_id),
            batch::text(offer.audience.as_str()),
        ]
    };
    let mut update = values();
    update.extend(key());
    update.push(batch::text(&at));
    let mut insert = values();
    insert.extend(key());
    let mut statements = Vec::new();
    if offer.price_cents.is_some() || terms.credit_price.is_some() {
        statements.extend(history_upsert(listing_id, offer));
        if offer.audience == OfferAudience::NonMember {
            statements.push(member_seen_too(listing_id, offer.observed_at));
        }
    }
    statements.extend([
        batch::exec(
            "UPDATE listing_offers SET price_cents = ?, price_label = ?, currency = ?, \
             regular_price_cents = ?, regular_price_label = ?, sale_ends_at = ?, \
             credit_price = ?, credit_sale = ?, observed_at = ? \
             WHERE listing_id = ? AND audience = ? AND observed_at <= ?",
            update,
        ),
        batch::exec(
            "INSERT OR IGNORE INTO listing_offers \
             (price_cents, price_label, currency, regular_price_cents, regular_price_label, \
              sale_ends_at, credit_price, credit_sale, observed_at, listing_id, audience) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            insert,
        ),
    ]);
    statements
}

/// The newest stretch of a listing and audience, as a condition on a
/// history row aliased `h`. Binds the listing and the audience.
const NEWEST_STRETCH: &str = "h.first_seen_at = (SELECT MAX(n.first_seen_at) \
     FROM listing_price_history n WHERE n.listing_id = ? AND n.audience = ?)";

/// Whether a history row aliased `h` states the bound price: cents,
/// currency, regular price and credits, where `-1` or blank is unknown.
const SAME_PRICE: &str = "COALESCE(h.price_cents, -1) = ? AND COALESCE(h.currency, '') = ? \
     AND COALESCE(h.regular_price_cents, -1) = ? AND COALESCE(h.credit_price, -1) = ?";

/// Whether the store's last quote named everyone's price and no longer the
/// one for the bound audience, as when a public sale replaces the member
/// price. Binds the listing twice, then the audience; never holds for
/// everyone's own price.
const LEFT_OUT: &str = "EXISTS (SELECT 1 FROM listing_offers e WHERE e.listing_id = ? \
     AND e.audience = 'non_member' AND e.observed_at > (SELECT o.observed_at \
     FROM listing_offers o WHERE o.listing_id = ? AND o.audience = ?))";

/// Whether the store began or stopped naming a member price since everyone's
/// newest stretch was last seen. That stretch then ends although everyone's
/// price is the same, so each is either wholly beside a member price or
/// wholly without one. Never holds for a member price itself.
///
/// The member price of the same quote is written first, so one that begins
/// started after everyone's stretch was last seen; and as
/// [`member_seen_too`] moves both last-seen times together, one that ends was
/// last seen no earlier than that stretch. Binds what [`member_moved`] does.
const MEMBER_MOVED: &str = "(? = 'non_member' AND EXISTS (\
     SELECT 1 FROM listing_price_history m, listing_price_history e \
     WHERE m.listing_id = ? AND m.audience = 'member' \
     AND m.first_seen_at = (SELECT MAX(n.first_seen_at) FROM listing_price_history n \
     WHERE n.listing_id = ? AND n.audience = 'member') \
     AND e.listing_id = ? AND e.audience = 'non_member' \
     AND e.first_seen_at = (SELECT MAX(n.first_seen_at) FROM listing_price_history n \
     WHERE n.listing_id = ? AND n.audience = 'non_member') \
     AND CASE WHEN EXISTS (SELECT 1 FROM listing_offers o WHERE o.listing_id = ? \
     AND o.audience = 'member' AND o.observed_at >= ? \
     AND (o.price_cents IS NOT NULL OR o.credit_price IS NOT NULL)) \
     THEN m.first_seen_at > e.last_seen_at ELSE m.last_seen_at >= e.last_seen_at END))";

/// The binds of [`MEMBER_MOVED`] for one offer.
fn member_moved(listing_id: &str, offer: &ListingOffer) -> Vec<bookclerk_plugin_abi::DbValue> {
    let mut binds = vec![batch::text(offer.audience.as_str())];
    binds.extend((0..5).map(|_| batch::text(listing_id)));
    binds.push(batch::text(
        &(offer.observed_at - SAME_QUOTE_LAG).to_rfc3339(),
    ));
    binds
}

/// Whether the current offer is newer than the bound time. Binds the
/// listing, the audience and the time.
const SUPERSEDED: &str = "EXISTS (SELECT 1 FROM listing_offers c WHERE c.listing_id = ? \
     AND c.audience = ? AND c.observed_at > ?)";

/// The two statements that add one offer to the history: the newest stretch
/// is carried on when it states the same price, the store named it in its
/// last quote too, and named a member price beside it or not as before; else
/// a new one starts. An offer older than the current
/// one, or no newer than the newest stretch, adds nothing: the stretch alone
/// can't tell, as its last-seen time is up to [`HISTORY_STEP`] behind.
fn history_upsert(listing_id: &str, offer: &ListingOffer) -> [TypedDbStatement; 2] {
    let at = offer.observed_at.to_rfc3339();
    let due = (offer.observed_at - HISTORY_STEP).to_rfc3339();
    let key = || {
        [
            batch::text(listing_id),
            batch::text(offer.audience.as_str()),
        ]
    };
    let currency = offer.currency.as_deref().map(str::trim).unwrap_or_default();
    let same = || {
        [
            batch::int(offer.price_cents.unwrap_or(-1)),
            batch::text(currency),
            batch::int(offer.terms.regular_price_cents.unwrap_or(-1)),
            batch::int(offer.terms.credit_price.unwrap_or(-1)),
        ]
    };
    let left_out = || {
        [
            batch::text(listing_id),
            batch::text(listing_id),
            batch::text(offer.audience.as_str()),
        ]
    };
    let mut carry_on = vec![batch::text(&at)];
    carry_on.extend(key());
    carry_on.push(batch::text(&due));
    // The row's own columns are compared unaliased, as an UPDATE names them.
    carry_on.extend(same());
    carry_on.extend(key());
    carry_on.extend(left_out());
    carry_on.extend(member_moved(listing_id, offer));
    let mut start: Vec<bookclerk_plugin_abi::DbValue> = key().into();
    start.extend([
        batch::text(&at),
        batch::text(&at),
        batch::int_opt(offer.price_cents),
        text_trim(offer.currency.as_deref()),
        batch::int_opt(offer.terms.regular_price_cents),
        batch::int_opt(offer.terms.credit_price),
    ]);
    start.extend(key());
    start.push(batch::text(&at));
    start.extend(key());
    start.push(batch::text(&at));
    start.extend(same());
    start.extend(key());
    start.extend(left_out());
    start.extend(member_moved(listing_id, offer));
    let own = |condition: &str| condition.replace("h.", "");
    [
        batch::exec(
            &format!(
                "UPDATE listing_price_history SET last_seen_at = ? \
                 WHERE listing_id = ? AND audience = ? AND last_seen_at < ? AND {} AND {} \
                 AND NOT {LEFT_OUT} AND NOT {MEMBER_MOVED}",
                own(SAME_PRICE),
                own(NEWEST_STRETCH),
            ),
            carry_on,
        ),
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO listing_price_history \
                 (listing_id, audience, first_seen_at, last_seen_at, price_cents, currency, \
                  regular_price_cents, credit_price) \
                 SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE NOT {SUPERSEDED} AND NOT EXISTS (\
                 SELECT 1 FROM listing_price_history h \
                 WHERE h.listing_id = ? AND h.audience = ? \
                 AND (h.last_seen_at >= ? OR ({SAME_PRICE} AND {NEWEST_STRETCH} \
                 AND NOT {LEFT_OUT} AND NOT {MEMBER_MOVED})))"
            ),
            start,
        ),
    ]
}

/// The statement that moves the member price's last-seen time to `at` when
/// everyone's stretch was just written at `at` and the store named the
/// member price in the same quote.
///
/// Both times are otherwise up to [`HISTORY_STEP`] behind on their own, and
/// a member price left out of a quote could not be told from one whose time
/// was not due yet.
fn member_seen_too(listing_id: &str, at: DateTime<Utc>) -> TypedDbStatement {
    let quoted_from = (at - SAME_QUOTE_LAG).to_rfc3339();
    let at = at.to_rfc3339();
    batch::exec(
        &format!(
            "UPDATE listing_price_history SET last_seen_at = ? \
             WHERE listing_id = ? AND audience = 'member' AND last_seen_at < ? AND {} \
             AND EXISTS (SELECT 1 FROM listing_offers m WHERE m.listing_id = ? \
             AND m.audience = 'member' AND m.observed_at >= ? \
             AND (m.price_cents IS NOT NULL OR m.credit_price IS NOT NULL)) \
             AND EXISTS (SELECT 1 FROM listing_price_history e WHERE e.listing_id = ? \
             AND e.audience = 'non_member' AND e.last_seen_at = ?)",
            NEWEST_STRETCH.replace("h.", ""),
        ),
        vec![
            batch::text(&at),
            batch::text(listing_id),
            batch::text(&at),
            batch::text(listing_id),
            batch::text(OfferAudience::Member.as_str()),
            batch::text(listing_id),
            batch::text(&quoted_from),
            batch::text(listing_id),
            batch::text(&at),
        ],
    )
}

/// The offer a stored row reads as; `None` for an audience a newer release
/// wrote.
fn offer_of(m: listing_offers::Model) -> Option<ListingOffer> {
    Some(ListingOffer {
        audience: OfferAudience::parse(&m.audience)?,
        price_cents: m.price_cents,
        price_label: m.price_label,
        currency: m.currency,
        terms: OfferTerms {
            regular_price_cents: m.regular_price_cents,
            regular_price_label: m.regular_price_label,
            sale_ends_at: m
                .sale_ends_at
                .and_then(|at| DateTime::parse_from_rfc3339(&at).ok())
                .map(|at| at.to_utc()),
            credit_price: m.credit_price,
            credit_sale: CreditSale::parse(&m.credit_sale),
        },
        observed_at: parse_dt(&m.observed_at),
    })
}

impl LibraryStore {
    /// The stored offers of `listing_ids`, by listing, the non-member one
    /// first.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn offers_of_listings(
        &self,
        listing_ids: &[String],
    ) -> Result<HashMap<String, Vec<ListingOffer>>> {
        let rows = find_chunked_paged::<listing_offers::Entity, _>(
            self,
            listing_ids,
            &[
                listing_offers::Column::ListingId,
                listing_offers::Column::Audience,
            ],
            |part| {
                listing_offers::Entity::find()
                    .filter(listing_offers::Column::ListingId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let mut offers: HashMap<String, Vec<ListingOffer>> = HashMap::new();
        for row in rows {
            let listing_id = row.listing_id.clone();
            offers.entry(listing_id).or_default().extend(offer_of(row));
        }
        for list in offers.values_mut() {
            list.sort_by_key(|offer| offer.audience);
        }
        Ok(offers)
    }

    /// Every pooled listing of `expression_ids` (recordings), with what each
    /// costs.
    ///
    /// # Arguments
    ///
    /// * `expression_ids` - `expressions.id` values; unknown ones have none.
    ///
    /// # Returns
    ///
    /// The listings by expression, each list in store, marketplace and
    /// product order. A listing without a stored price has no offers.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn priced_listings_of_expressions(
        &self,
        expression_ids: &[String],
    ) -> Result<HashMap<String, Vec<PricedListingRow>>> {
        let expression_ids: Vec<String> = expression_ids
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        if expression_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let expression_of: HashMap<String, String> = find_chunked_paged::<editions::Entity, _>(
            self,
            &expression_ids,
            &[editions::Column::Id],
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|edition| (edition.id, edition.expression_id))
        .collect();
        let edition_ids: Vec<String> = expression_of.keys().cloned().collect();
        let listings = find_chunked_paged::<store_listings::Entity, _>(
            self,
            &edition_ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::EditionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let listing_ids: Vec<String> = listings.iter().map(|l| l.id.clone()).collect();
        let mut offers = self.offers_of_listings(&listing_ids).await?;
        let mut out: HashMap<String, Vec<PricedListingRow>> = HashMap::new();
        for listing in listings {
            let Some(expression) = expression_of.get(&listing.edition_id) else {
                continue;
            };
            out.entry(expression.clone())
                .or_default()
                .push(PricedListingRow {
                    offers: offers.remove(&listing.id).unwrap_or_default(),
                    listing_id: listing.id,
                    plugin_key: listing.plugin_key,
                    marketplace: listing.marketplace,
                    product_id: listing.product_id,
                    title: listing.title,
                    url: listing.url,
                });
        }
        for list in out.values_mut() {
            list.sort_by(|a, b| {
                (&a.plugin_key, &a.marketplace, &a.product_id).cmp(&(
                    &b.plugin_key,
                    &b.marketplace,
                    &b.product_id,
                ))
            });
        }
        Ok(out)
    }

    /// Stores prices quoted for store products, for those the pool lists.
    ///
    /// # Arguments
    ///
    /// * `offers` - The product each offer is for, in the marketplace it was
    ///   quoted in. An offer for a product the pool doesn't list there is
    ///   left out: nothing says which book it is.
    ///
    /// # Errors
    ///
    /// Returns the database error; the offers of other batches may be
    /// stored.
    pub async fn record_product_offers(
        &self,
        offers: &[(ListedProduct, ListingOffer)],
    ) -> Result<()> {
        let listed = self
            .listing_ids_of(offers.iter().map(|(product, _)| product))
            .await?;
        let known: Vec<(String, ListingOffer)> = offers
            .iter()
            .filter_map(|(product, offer)| {
                Some((listed.get(&stored_key(product))?.clone(), offer.clone()))
            })
            .collect();
        self.record_listing_offers(&known).await
    }

    /// Drops the current prices of products their store no longer sells.
    /// Their price history stays.
    ///
    /// # Arguments
    ///
    /// * `products` - The products, in the marketplace the store was asked
    ///   about.
    /// * `asked_at` - When the store said so; a price quoted later stays.
    ///
    /// # Errors
    ///
    /// Returns the database error; the prices of other batches may be gone.
    pub async fn forget_product_offers(
        &self,
        products: &[ListedProduct],
        asked_at: DateTime<Utc>,
    ) -> Result<()> {
        let listed = self.listing_ids_of(products).await?;
        let gone: BTreeSet<&String> = products
            .iter()
            .filter_map(|product| listed.get(&stored_key(product)))
            .collect();
        let at = asked_at.to_rfc3339();
        let mut batches = WriteBatches::new(self.db_capabilities(), "forgotten listing offer");
        for listing_id in gone {
            let delete = batch::exec(
                "DELETE FROM listing_offers WHERE listing_id = ? AND observed_at <= ?",
                vec![batch::text(listing_id), batch::text(&at)],
            );
            if let Some(full) = batches.push_group(vec![delete])? {
                self.run_catalog_batch(full).await?;
            }
        }
        if let Some(last) = batches.finish() {
            self.run_catalog_batch(last).await?;
        }
        Ok(())
    }

    /// The ids of the pool's listings of `products`, by [`stored_key`]. It
    /// may hold listings of the same product id at other stores too.
    ///
    /// # Errors
    ///
    /// Returns the database read error.
    async fn listing_ids_of<'a>(
        &self,
        products: impl IntoIterator<Item = &'a ListedProduct>,
    ) -> Result<HashMap<ProductKey, String>> {
        let ids: Vec<String> = products
            .into_iter()
            .map(|product| stored_key(product).2)
            .filter(|id| !id.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        Ok(find_chunked_paged::<store_listings::Entity, _>(
            self,
            &ids,
            &[store_listings::Column::Id],
            |part| {
                store_listings::Entity::find()
                    .filter(store_listings::Column::ProductId.is_in(part.iter().cloned()))
            },
        )
        .await?
        .into_iter()
        .map(|row| ((row.plugin_key, row.marketplace, row.product_id), row.id))
        .collect())
    }

    /// The prices `listing_ids` had, oldest first.
    ///
    /// # Returns
    ///
    /// The stretches by listing; a listing without any is left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn price_history(
        &self,
        listing_ids: &[String],
    ) -> Result<HashMap<String, Vec<PriceStretch>>> {
        let rows = find_chunked_paged::<listing_price_history::Entity, _>(
            self,
            listing_ids,
            &[
                listing_price_history::Column::ListingId,
                listing_price_history::Column::Audience,
                listing_price_history::Column::FirstSeenAt,
            ],
            |part| {
                listing_price_history::Entity::find()
                    .filter(listing_price_history::Column::ListingId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let mut out: HashMap<String, Vec<PriceStretch>> = HashMap::new();
        for row in rows {
            let Some(audience) = OfferAudience::parse(&row.audience) else {
                continue;
            };
            out.entry(row.listing_id).or_default().push(PriceStretch {
                audience,
                first_seen_at: parse_dt(&row.first_seen_at),
                last_seen_at: parse_dt(&row.last_seen_at),
                price_cents: row.price_cents,
                currency: row.currency,
                regular_price_cents: row.regular_price_cents,
                credit_price: row.credit_price,
            });
        }
        for list in out.values_mut() {
            list.sort_by_key(|stretch| (stretch.first_seen_at, stretch.audience));
        }
        Ok(out)
    }
}
