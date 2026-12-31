//! Prices kept in the library, in front of the stores
//! (`docs/adr/store-prices.md`).
//!
//! Every price a store quotes is written to the shared listing pool, so a
//! card is priced from there while the stored price is recent, and the
//! store is asked only when it is not.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Duration, Utc};

use bookclerk_library::{
    LibraryStore, ListedProduct, ListingOffer, OfferAudience, PricedListingRow, SAME_QUOTE_LAG,
};
use bookclerk_source::{CreditSale, OfferTerms, SourcePurchaseHint};

use crate::error::Result;
use crate::purchase::{seed_purchase_hint, PurchaseHint};

/// How long a stored price counts as current. An older one is not shown, and
/// the store is asked first.
pub(crate) const OFFER_MAX_AGE: Duration = Duration::hours(24);

/// How long a stored price answers for a store when a page of cards is
/// priced. One older than this is still shown while the store is asked.
const FRESH_ON_A_PAGE: Duration = Duration::hours(6);

/// [`FRESH_ON_A_PAGE`] when one title is looked at by itself.
const FRESH_ALONE: Duration = Duration::hours(1);

/// The price in a listing's `offers` for `audience`, unless the store left
/// it out of a newer quote: a store states both prices at once, so an older
/// one ([`SAME_QUOTE_LAG`]) is a price it stopped giving.
pub(crate) fn named_offer(
    offers: &[ListingOffer],
    audience: OfferAudience,
) -> Option<&ListingOffer> {
    offers
        .iter()
        .find(|offer| offer.audience == audience)
        .filter(|offer| {
            offers
                .iter()
                .all(|other| offer.observed_at + SAME_QUOTE_LAG >= other.observed_at)
        })
}

/// What someone pays for `listing` by its stored offers: with `as_member`
/// the member price where there is one, else everyone's.
pub(crate) fn price_paid(listing: &PricedListingRow, as_member: bool) -> Option<i64> {
    named_offer(&listing.offers, OfferAudience::Member)
        .filter(|_| as_member)
        .and_then(|member| member.price_cents)
        .or_else(|| named_offer(&listing.offers, OfferAudience::NonMember)?.price_cents)
}

/// How long a stored price answers for a store in a lookup of `cards` cards.
pub(crate) fn fresh_for(cards: usize) -> Duration {
    if cards == 1 {
        FRESH_ALONE
    } else {
        FRESH_ON_A_PAGE
    }
}

/// Whether `offer` was quoted less than `max_age` before `now` and its sale,
/// if it is one, has not ended since.
pub(crate) fn is_current(offer: &ListingOffer, max_age: Duration, now: DateTime<Utc>) -> bool {
    offer.observed_at + max_age > now && offer.terms.sale_ends_at.is_none_or(|end| end > now)
}

/// How long a reader waits for prices that are being written.
const WRITES_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// How many price writes are under way in this process.
fn writes_under_way() -> &'static tokio::sync::watch::Sender<usize> {
    static WRITES: std::sync::OnceLock<tokio::sync::watch::Sender<usize>> =
        std::sync::OnceLock::new();
    WRITES.get_or_init(|| tokio::sync::watch::channel(0).0)
}

/// A price write under way while it lives.
pub(crate) struct PriceWrite(());

impl PriceWrite {
    /// Marks a write as under way. Call it before the answer it belongs to
    /// goes out, so who reads after that answer waits for the write.
    pub(crate) fn begin() -> Self {
        writes_under_way().send_modify(|count| *count += 1);
        Self(())
    }
}

impl Drop for PriceWrite {
    fn drop(&mut self) {
        writes_under_way().send_modify(|count| *count = count.saturating_sub(1));
    }
}

/// Waits until no price write is under way, at most [`WRITES_WAIT`].
pub(crate) async fn writes_done() {
    let mut writes = writes_under_way().subscribe();
    // The sender is static, so only the time limit ends this early.
    let _ = tokio::time::timeout(WRITES_WAIT, writes.wait_for(|count| *count == 0)).await;
}

/// The terms a member's offer is stored with. A listing's sale and credit
/// terms stand on everyone's offer; where the store named no price for
/// everyone, that offer is not kept and the member's carries them.
pub(crate) fn member_terms(everyone: &ListingOffer, terms: &OfferTerms) -> OfferTerms {
    if everyone.is_empty() {
        terms.clone()
    } else {
        OfferTerms::default()
    }
}

/// The offers a store's answer about one listing makes, quoted `now`: what
/// someone without an account pays, with the listing's sale and credit
/// terms, and what a member pays when the store says that apart. A price
/// that is only a member's never counts as everyone's.
pub(crate) fn offers_of_hint(hint: &SourcePurchaseHint, now: DateTime<Utc>) -> Vec<ListingOffer> {
    let has_list = hint.list_price_cents.is_some() || hint.list_price_label.is_some();
    let has_member = hint.member_price_cents.is_some() || hint.member_price_label.is_some();
    let (price_cents, price_label) = if has_list {
        (hint.list_price_cents, hint.list_price_label.clone())
    } else if has_member {
        (None, None)
    } else {
        (hint.price_cents, hint.price_label.clone())
    };
    let non_member = ListingOffer {
        audience: OfferAudience::NonMember,
        price_cents,
        price_label,
        currency: hint.currency.clone(),
        terms: hint.terms.clone(),
        observed_at: now,
    };
    let member = ListingOffer {
        audience: OfferAudience::Member,
        price_cents: hint.member_price_cents,
        price_label: hint.member_price_label.clone(),
        currency: hint.currency.clone(),
        terms: member_terms(&non_member, &hint.terms),
        observed_at: now,
    };
    [non_member, member]
        .into_iter()
        .filter(|offer| !offer.is_empty())
        .collect()
}

/// The hint a stored listing reads as under the store id `source`, or `None`
/// when none of its prices is current.
///
/// A store that last named only a member price has a hint for a caller who
/// pays that (`as_member`), and none for anyone else.
fn hint_of_listing(
    source: &str,
    listing: &PricedListingRow,
    as_member: bool,
    now: DateTime<Utc>,
) -> Option<PurchaseHint> {
    let current = |offer: &&ListingOffer| is_current(offer, OFFER_MAX_AGE, now);
    let member = named_offer(&listing.offers, OfferAudience::Member);
    let stated = named_offer(&listing.offers, OfferAudience::NonMember);
    let everyone = stated.filter(current);
    let offer = match stated {
        Some(_) => everyone?,
        None => member.filter(|_| as_member).filter(current)?,
    };
    let url = listing.url.clone().or_else(|| {
        seed_purchase_hint(source, &listing.product_id, None, &listing.marketplace)
            .and_then(|seed| seed.url)
    });
    let mut hint = PurchaseHint::link(
        source,
        listing.product_id.clone(),
        Some(listing.title.clone()),
        url,
    );
    hint.currency.clone_from(&offer.currency);
    hint.list_price_cents = everyone.and_then(|e| e.price_cents);
    hint.list_price_label = everyone.and_then(|e| e.price_label.clone());
    hint.member_price_cents = member.and_then(|m| m.price_cents);
    hint.member_price_label = member.and_then(|m| m.price_label.clone());
    hint.price_cents = hint.member_price_cents.or(hint.list_price_cents);
    hint.price_label = hint
        .member_price_label
        .clone()
        .or_else(|| hint.list_price_label.clone());
    hint.set_terms(&offer.terms);
    hint.priced_at = Some(offer.observed_at);
    Some(hint)
}

/// A card as its stored prices are looked up.
pub(crate) struct StoredCard {
    /// The card's own store products, in its marketplace.
    pub products: Vec<ListedProduct>,
    /// Products a store named for it. They say which recordings it is, and
    /// nothing about which listing of those counts.
    pub found: Vec<ListedProduct>,
    /// Recordings (expression ids) it is known to be, whatever its products.
    pub recordings: BTreeSet<String>,
    /// The marketplace it is priced in.
    pub marketplace: String,
}

/// What the pool knows about the prices of a batch's cards.
#[derive(Default)]
pub(crate) struct StoredPrices {
    /// The listings of each card's recordings, by the card's index.
    listings: HashMap<usize, Vec<PricedListingRow>>,
    /// Each card's own products, by the card's index.
    own: HashMap<usize, Vec<ListedProduct>>,
}

/// A store's stored price for one card.
pub(crate) struct StoredPrice {
    /// The hint to show.
    pub hint: PurchaseHint,
    /// Whether it is recent enough that the store need not be asked.
    pub fresh: bool,
}

impl StoredPrices {
    /// Reads what the pool knows about `cards`, given with their index in
    /// the batch. A card whose products the pool doesn't list has nothing.
    ///
    /// # Errors
    ///
    /// Returns the library read error.
    pub(crate) async fn read(
        library: &LibraryStore,
        cards: Vec<(usize, StoredCard)>,
    ) -> Result<Self> {
        let products: Vec<ListedProduct> = cards
            .iter()
            .flat_map(|(_, card)| card.products.iter().chain(&card.found).cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let known: BTreeSet<&String> = cards.iter().flat_map(|(_, c)| &c.recordings).collect();
        if products.is_empty() && known.is_empty() {
            return Ok(Self::default());
        }
        let expressions = library.listing_expressions(&products).await?;
        let wanted: Vec<String> = expressions
            .values()
            .flatten()
            .chain(known)
            .cloned()
            .collect();
        let listings = library.priced_listings_of_expressions(&wanted).await?;
        let mut out = Self::default();
        for (index, card) in cards {
            let recordings: BTreeSet<&String> = card
                .products
                .iter()
                .chain(&card.found)
                .filter_map(|product| expressions.get(product))
                .flatten()
                .chain(&card.recordings)
                .collect();
            let rows: Vec<PricedListingRow> = recordings
                .into_iter()
                .filter_map(|expression| listings.get(expression))
                .flatten()
                .filter(|row| row.marketplace.eq_ignore_ascii_case(&card.marketplace))
                .cloned()
                .collect();
            if !rows.is_empty() {
                out.listings.insert(index, rows);
                out.own.insert(index, card.products);
            }
        }
        Ok(out)
    }

    /// Every listing of the recordings of card `index`, at any store.
    pub(crate) fn listings_of(&self, index: usize) -> &[PricedListingRow] {
        self.listings.get(&index).map_or(&[], Vec::as_slice)
    }

    /// The listings that count for card `index` at the store with PluginKey
    /// `plugin_key`: the products the card itself names there, else every
    /// listing of its recording.
    pub(crate) fn listings_at<'a>(
        &'a self,
        index: usize,
        plugin_key: &'a str,
    ) -> impl Iterator<Item = &'a PricedListingRow> {
        let own: Vec<&str> = self
            .own
            .get(&index)
            .into_iter()
            .flatten()
            .filter(|product| product.plugin_key == plugin_key)
            .map(|product| product.product_id.trim())
            .collect();
        self.listings
            .get(&index)
            .into_iter()
            .flatten()
            .filter(move |row| {
                row.plugin_key == plugin_key
                    && (own.is_empty()
                        || own
                            .iter()
                            .any(|product| product.eq_ignore_ascii_case(&row.product_id)))
            })
    }

    /// What the store `source` (with PluginKey `plugin_key`) charges for card
    /// `index`, or `None` when no current price is stored.
    ///
    /// The product the card itself names at that store is the only one that
    /// counts, as it is the one the store would be asked about. For a card
    /// that names none there, it is the listing of the same recording that is
    /// cheapest for the caller, who pays member prices with `as_member`.
    pub(crate) fn price_of(
        &self,
        index: usize,
        source: &str,
        plugin_key: &str,
        as_member: bool,
        fresh_for: Duration,
        now: DateTime<Utc>,
    ) -> Option<StoredPrice> {
        let (_, hint) = self
            .listings_at(index, plugin_key)
            .filter_map(|row| Some((row, hint_of_listing(source, row, as_member, now)?)))
            .min_by_key(|(row, _)| {
                let price = price_paid(row, as_member);
                (price.is_none(), price)
            })?;
        let fresh = hint.priced_at.is_some_and(|at| at + fresh_for > now);
        Some(StoredPrice { hint, fresh })
    }
}

impl PurchaseHint {
    /// Whether the hint's sale was running when the store priced it and is
    /// over at `now`. A store that names an end already past is taken at its
    /// word, or it would be asked again on every look.
    pub(crate) fn sale_ended_since(&self, now: DateTime<Utc>) -> bool {
        self.sale_ends_at
            .is_some_and(|end| end <= now && self.priced_at.is_none_or(|at| at < end))
    }

    /// What the hint says about a sale and about credits, as
    /// [`Self::set_terms`] took it.
    pub(crate) fn terms(&self) -> OfferTerms {
        OfferTerms {
            regular_price_cents: self.regular_price_cents,
            regular_price_label: self.regular_price_label.clone(),
            sale_ends_at: self.sale_ends_at,
            credit_price: self.credit_price,
            credit_sale: match self.credits_accepted {
                None => CreditSale::Unknown,
                Some(true) => CreditSale::Accepted,
                Some(false) => CreditSale::Refused,
            },
        }
    }

    /// Sets what the hint says about a sale and about credits.
    pub(crate) fn set_terms(&mut self, terms: &OfferTerms) {
        self.regular_price_cents = terms.regular_price_cents;
        self.regular_price_label
            .clone_from(&terms.regular_price_label);
        self.sale_ends_at = terms.sale_ends_at;
        self.credit_price = terms.credit_price;
        self.credits_accepted = match terms.credit_sale {
            CreditSale::Unknown => None,
            CreditSale::Accepted => Some(true),
            CreditSale::Refused => Some(false),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Libro.fm listing priced `hours` ago at $5, usually $20.
    fn listing(product: &str, hours: i64, now: DateTime<Utc>) -> PricedListingRow {
        PricedListingRow {
            listing_id: format!("l-{product}"),
            plugin_key: "libro-key".into(),
            marketplace: "us".into(),
            product_id: product.into(),
            title: "Dune".into(),
            url: None,
            offers: offers_of_hint(
                &SourcePurchaseHint {
                    price_cents: Some(400),
                    currency: Some("USD".into()),
                    list_price_cents: Some(500),
                    member_price_cents: Some(400),
                    terms: OfferTerms {
                        regular_price_cents: Some(2_000),
                        credit_price: Some(1),
                        credit_sale: CreditSale::Accepted,
                        ..OfferTerms::default()
                    },
                    ..SourcePurchaseHint::default()
                },
                now - Duration::hours(hours),
            ),
        }
    }

    /// Stored prices of one card that names `own` at Libro.fm.
    fn stored(rows: Vec<PricedListingRow>, own: &[&str]) -> StoredPrices {
        let own = own
            .iter()
            .map(|product| ListedProduct::new("libro-key", "us", *product));
        StoredPrices {
            listings: HashMap::from([(0, rows)]),
            own: HashMap::from([(0, own.collect())]),
        }
    }

    #[test]
    fn a_recent_price_answers_and_an_older_one_only_shows() {
        let now = Utc::now();
        let at = |hours: i64, fresh_for: Duration| {
            stored(vec![listing("1", hours, now)], &["1"])
                .price_of(0, "libro", "libro-key", true, fresh_for, now)
                .map(|price| price.fresh)
        };
        assert_eq!(at(0, fresh_for(1)), Some(true));
        assert_eq!(at(2, fresh_for(1)), Some(false));
        assert_eq!(at(2, fresh_for(40)), Some(true));
        assert_eq!(at(7, fresh_for(40)), Some(false));
        assert_eq!(at(25, fresh_for(40)), None);
    }

    #[test]
    fn a_stored_hint_carries_both_prices_and_the_terms() {
        let now = Utc::now();
        let price = stored(vec![listing("9780441172719", 0, now)], &[])
            .price_of(0, "libro", "libro-key", true, fresh_for(1), now)
            .unwrap();
        let hint = price.hint;
        assert_eq!(hint.list_price_cents, Some(500));
        assert_eq!(hint.member_price_cents, Some(400));
        assert_eq!(hint.price_cents, Some(400));
        assert_eq!(hint.regular_price_cents, Some(2_000));
        assert_eq!(hint.credit_price, Some(1));
        assert_eq!(hint.credits_accepted, Some(true));
        assert_eq!(
            hint.url.as_deref(),
            Some("https://libro.fm/audiobooks/9780441172719")
        );
    }

    #[test]
    fn a_hint_says_whether_credits_are_taken_only_when_the_store_did() {
        let taken = |credit_sale| {
            let mut hint = PurchaseHint::default();
            hint.set_terms(&OfferTerms {
                credit_sale,
                ..OfferTerms::default()
            });
            hint.credits_accepted
        };
        assert_eq!(taken(CreditSale::Unknown), None);
        assert_eq!(taken(CreditSale::Accepted), Some(true));
        assert_eq!(taken(CreditSale::Refused), Some(false));
    }

    #[test]
    fn a_sale_that_ended_and_a_member_price_that_went_are_not_shown() {
        let now = Utc::now();
        let mut ended = listing("1", 1, now);
        ended.offers[0].terms.sale_ends_at = Some(now - Duration::minutes(1));
        assert!(stored(vec![ended], &[])
            .price_of(0, "libro", "libro-key", true, fresh_for(1), now)
            .is_none());
        let mut left = listing("1", 0, now);
        left.offers[1].observed_at = now - Duration::minutes(30);
        let hint = stored(vec![left], &[])
            .price_of(0, "libro", "libro-key", true, fresh_for(1), now)
            .unwrap()
            .hint;
        assert_eq!(hint.member_price_cents, None);
        assert_eq!(hint.price_cents, Some(500));
    }

    #[test]
    fn the_product_a_card_names_is_the_one_priced() {
        let now = Utc::now();
        let mut cheap = listing("2", 0, now);
        cheap.offers[0].price_cents = Some(100);
        cheap.offers.truncate(1);
        let rows = vec![listing("1", 0, now), cheap];
        let product = |own: &[&str]| {
            stored(rows.clone(), own)
                .price_of(0, "libro", "libro-key", true, fresh_for(1), now)
                .map(|price| price.hint.product_id)
        };
        assert_eq!(product(&["1"]).as_deref(), Some("1"));
        assert_eq!(product(&[]).as_deref(), Some("2"), "the cheapest");
        assert_eq!(product(&["3"]), None);
        assert!(stored(rows.clone(), &[])
            .price_of(0, "chirp", "chirp-key", true, fresh_for(1), now)
            .is_none());
    }

    /// A price only members pay doesn't make a listing the cheapest for
    /// someone without an account.
    #[test]
    fn the_cheapest_listing_is_the_callers() {
        let now = Utc::now();
        let priced = |product: &str, everyone: i64, member: i64| {
            let mut row = listing(product, 0, now);
            row.offers[0].price_cents = Some(everyone);
            row.offers[1].price_cents = Some(member);
            row
        };
        let stored = stored(vec![priced("a", 2_000, 500), priced("b", 1_000, 800)], &[]);
        let product = |as_member| {
            let price = stored.price_of(0, "libro", "libro-key", as_member, fresh_for(1), now);
            price.map(|price| price.hint.product_id)
        };
        assert_eq!(product(true).as_deref(), Some("a"));
        assert_eq!(product(false).as_deref(), Some("b"));
    }

    /// A price the store named only for members answers an account holder,
    /// and nobody else.
    #[test]
    fn a_members_only_price_answers_a_member() {
        let now = Utc::now();
        let hint = |row: PricedListingRow, as_member| {
            stored(vec![row], &[])
                .price_of(0, "libro", "libro-key", as_member, fresh_for(1), now)
                .map(|price| price.hint)
        };
        let mut alone = listing("1", 0, now);
        alone.offers.remove(0);
        let shown = hint(alone.clone(), true).unwrap();
        assert_eq!(shown.price_cents, Some(400));
        assert_eq!(shown.member_price_cents, Some(400));
        assert_eq!(shown.list_price_cents, None);
        assert_eq!(shown.priced_at, Some(now));
        assert!(hint(alone, false).is_none());
        // Everyone's price is too old to show, the member's is not.
        let mut newer = listing("1", 0, now);
        newer.offers[0].observed_at = now - Duration::hours(30);
        assert_eq!(hint(newer, true).unwrap().list_price_cents, None);
        // A newer quote named no price for everyone.
        let mut left_out = listing("1", 0, now);
        left_out.offers[0].observed_at = now - Duration::minutes(30);
        assert_eq!(hint(left_out.clone(), true).unwrap().price_cents, Some(400));
        assert!(hint(left_out.clone(), false).is_none());
        assert_eq!(price_paid(&left_out, false), None);
        // Both were named at once, and the sale they were for is over.
        let mut over = listing("1", 1, now);
        over.offers[0].terms.sale_ends_at = Some(now - Duration::minutes(1));
        assert!(hint(over, true).is_none());
    }

    /// The credits of a listing nobody else has a price for stay with the
    /// member's price, and read back.
    #[test]
    fn a_members_only_price_keeps_its_credits() {
        let now = Utc::now();
        let terms = OfferTerms {
            credit_price: Some(1),
            credit_sale: CreditSale::Accepted,
            ..OfferTerms::default()
        };
        let quote = |list| SourcePurchaseHint {
            list_price_cents: list,
            member_price_cents: Some(749),
            terms: terms.clone(),
            ..SourcePurchaseHint::default()
        };
        let mut alone = listing("1", 0, now);
        alone.offers = offers_of_hint(&quote(None), now);
        assert_eq!(alone.offers.len(), 1);
        let hint = stored(vec![alone], &[])
            .price_of(0, "libro", "libro-key", true, fresh_for(1), now)
            .unwrap()
            .hint;
        assert_eq!(hint.credit_price, Some(1));
        assert_eq!(hint.terms(), terms);
        let both = offers_of_hint(&quote(Some(999)), now);
        assert_eq!(both[0].terms, terms);
        assert_eq!(both[1].terms, OfferTerms::default());
    }

    #[test]
    fn a_kept_answer_ends_with_its_sale() {
        let now = Utc::now();
        let ended = |priced: i64, end: i64| {
            PurchaseHint {
                priced_at: Some(now - Duration::minutes(priced)),
                sale_ends_at: Some(now - Duration::minutes(end)),
                ..PurchaseHint::default()
            }
            .sale_ended_since(now)
        };
        assert!(ended(5, 1));
        assert!(!ended(5, -1), "still running");
        assert!(!ended(5, 10), "over when the store named it");
        assert!(!PurchaseHint::default().sale_ended_since(now));
    }

    #[test]
    fn a_members_only_price_is_never_everyones() {
        let hint = |list: Option<i64>, member: Option<i64>| SourcePurchaseHint {
            price_cents: Some(749),
            list_price_cents: list,
            member_price_cents: member,
            ..SourcePurchaseHint::default()
        };
        let offers = |hint: &SourcePurchaseHint| -> Vec<(OfferAudience, Option<i64>)> {
            offers_of_hint(hint, Utc::now())
                .into_iter()
                .map(|offer| (offer.audience, offer.price_cents))
                .collect()
        };
        assert_eq!(
            offers(&hint(None, Some(749))),
            vec![(OfferAudience::Member, Some(749))]
        );
        assert_eq!(
            offers(&hint(None, None)),
            vec![(OfferAudience::NonMember, Some(749))]
        );
        assert_eq!(offers(&hint(Some(999), Some(749))).len(), 2);
    }

    /// Credits alone don't take the place of a price.
    #[test]
    fn an_offer_that_only_names_credits_is_not_kept() {
        let hint = SourcePurchaseHint {
            terms: OfferTerms {
                credit_sale: CreditSale::Refused,
                ..OfferTerms::default()
            },
            ..SourcePurchaseHint::default()
        };
        assert!(offers_of_hint(&hint, Utc::now()).is_empty());
    }
}
