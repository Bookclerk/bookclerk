//! The ids holding events name a book by.
//!
//! A plugin has no way to look up a `store_listings` or `editions` id, so
//! `holding_added`, `holding_removed`, `holding_access_ended` and
//! `holding_access_restored` also carry the store's own product id and the
//! edition's ASIN and ISBN.

use std::collections::HashMap;

use bookclerk_resolve as resolve;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::library_model::{find_chunked, find_chunked_paged};
use super::LibraryStore;
use crate::entities::{edition_identifiers, store_listings};
use crate::error::Result;

/// What names the book of one store listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct ListingIds {
    /// The plugin that sells the listing (its plugin key).
    pub plugin_key: String,
    /// The edition the listing sells (`editions.id`).
    pub edition_id: String,
    /// Lower-cased marketplace; empty for a store with one.
    pub marketplace: String,
    /// The store's own product id.
    pub product_id: String,
    /// The edition's ASIN, preferring one of the listing's marketplace.
    pub asin: Option<String>,
    /// The edition's lowest ISBN.
    pub isbn: Option<String>,
}

impl ListingIds {
    /// The ids of a listing as a scan reports it, linked to `edition_id`.
    pub(crate) fn of_listing(listing: &resolve::Listing, edition_id: &str) -> Self {
        let of = |scheme: resolve::IdentifierScheme| {
            listing
                .identifiers
                .iter()
                .filter(move |key| key.scheme == scheme)
                .map(|key| (key.marketplace.as_str(), key.value.as_str()))
        };
        Self {
            plugin_key: listing.key.plugin_key.clone(),
            edition_id: edition_id.to_owned(),
            marketplace: listing.key.marketplace.clone(),
            product_id: listing.key.product_id.clone(),
            asin: preferred_asin(
                of(resolve::IdentifierScheme::Asin),
                &listing.key.marketplace,
            ),
            isbn: lowest(of(resolve::IdentifierScheme::Isbn)),
        }
    }

    /// Adds the ids to a holding event's payload: `editionId`,
    /// `marketplace` (null for a store with one), `productId`, `asin` and
    /// `isbn` (null when unknown).
    pub(crate) fn add_to(&self, payload: &mut serde_json::Map<String, serde_json::Value>) {
        let known = |value: &str| (!value.is_empty()).then(|| value.to_owned());
        payload.insert("editionId".into(), known(&self.edition_id).into());
        payload.insert("marketplace".into(), known(&self.marketplace).into());
        payload.insert("productId".into(), known(&self.product_id).into());
        payload.insert("asin".into(), self.asin.clone().into());
        payload.insert("isbn".into(), self.isbn.clone().into());
    }
}

/// The ASIN to name an edition by among `(marketplace, value)` pairs: one
/// scoped to `marketplace`, else an unscoped one, else any.
pub(super) fn preferred_asin<'a>(
    asins: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    marketplace: &str,
) -> Option<String> {
    let scoped = |scope: &str| asins.clone().find(|(of, _)| *of == scope);
    scoped(marketplace)
        .or_else(|| scoped(""))
        .or_else(|| asins.clone().next())
        .map(|(_, value)| value.to_owned())
}

/// The lowest value of `(marketplace, value)` pairs.
pub(super) fn lowest<'a>(ids: impl Iterator<Item = (&'a str, &'a str)>) -> Option<String> {
    ids.map(|(_, value)| value).min().map(str::to_owned)
}

impl LibraryStore {
    /// The ids of the listings `listing_ids`, by listing id; a listing that
    /// is gone is left out.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    #[doc(hidden)]
    pub async fn listing_ids(&self, listing_ids: &[String]) -> Result<HashMap<String, ListingIds>> {
        let mut wanted = listing_ids.to_vec();
        wanted.sort();
        wanted.dedup();
        let listings = find_chunked::<store_listings::Entity, _>(self, &wanted, |part| {
            store_listings::Entity::find().filter(store_listings::Column::Id.is_in(part.to_vec()))
        })
        .await?;
        let mut editions: Vec<String> = listings.iter().map(|l| l.edition_id.clone()).collect();
        editions.sort();
        editions.dedup();
        let mut identifiers: HashMap<String, Vec<edition_identifiers::Model>> = HashMap::new();
        for row in find_chunked_paged::<edition_identifiers::Entity, _>(
            self,
            &editions,
            &[
                edition_identifiers::Column::EditionId,
                edition_identifiers::Column::Scheme,
                edition_identifiers::Column::Marketplace,
                edition_identifiers::Column::Value,
            ],
            |part| {
                edition_identifiers::Entity::find()
                    .filter(edition_identifiers::Column::EditionId.is_in(part.to_vec()))
                    .filter(edition_identifiers::Column::Scheme.is_in(["asin", "isbn"]))
            },
        )
        .await?
        {
            identifiers
                .entry(row.edition_id.clone())
                .or_default()
                .push(row);
        }
        Ok(listings
            .into_iter()
            .map(|listing| {
                let rows = identifiers
                    .get(&listing.edition_id)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let of = |scheme: &'static str| {
                    rows.iter()
                        .filter(move |row| row.scheme == scheme)
                        .map(|row| (row.marketplace.as_str(), row.value.as_str()))
                };
                let ids = ListingIds {
                    asin: preferred_asin(of("asin"), &listing.marketplace),
                    isbn: lowest(of("isbn")),
                    plugin_key: listing.plugin_key,
                    edition_id: listing.edition_id,
                    marketplace: listing.marketplace,
                    product_id: listing.product_id,
                };
                (listing.id, ids)
            })
            .collect())
    }
}
