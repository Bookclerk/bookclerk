//! Recommendation cards from linked installs (`docs/adr/person-state.md`,
//! *Linked recommendations*).
//!
//! The cards another install sends for a person
//! ([`bookclerk_node_proto::LinkedCard`]) are stored like a store's answer:
//! each storefront edition becomes a listing in the shared catalog pool
//! from source `library:<origin>` (plugin key `library:<origin>`, product
//! id `<store>:<product id>`), resolved like any listing, and the person's
//! Discover candidates refer to them under the store key
//! `linked:<link>|<hops>|<origin>` ([`linked_store_key`]). The ranking then
//! orders them with this install's own profile, beside its own stores'
//! candidates.
//!
//! A card counts for [`LINKED_CARD_TTL`] after its sender last named it,
//! and goes with the link.

use std::collections::{BTreeMap, BTreeSet};

use bookclerk_node_proto::LinkedCard;
use bookclerk_plugin_abi::TypedDbStatement;
use bookclerk_resolve as resolve;
use chrono::{DateTime, Utc};
use sea_orm::Value;

use super::{orm, text_col, LibraryStore};
use crate::error::Result;
use crate::store::catalog_listings::{CatalogListing, ListingDetail, ListingOffer, OfferAudience};
use crate::store::{CandidateRef, CandidateStore, DiscoverSubject, SeedScope};
use crate::store_support::batch;

/// Store key prefix of a person's candidates that came from a linked
/// install.
pub const LINKED_STORE_PREFIX: &str = "linked:";

/// Source (and plugin key) prefix of a linked install's listings.
pub const LINKED_SOURCE_PREFIX: &str = "library:";

/// How long a linked card counts after its sender last named it.
pub const LINKED_CARD_TTL: chrono::Duration = chrono::Duration::days(2);

/// Least time between two feed exchanges on one link.
pub const LINKED_FEED_EVERY: chrono::Duration = chrono::Duration::minutes(30);

/// Where a person's candidate came from, read back from its store key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedRow {
    /// The person link it arrived on.
    pub link_id: String,
    /// Links it had crossed when it arrived.
    pub hops: u8,
    /// The library id of the install whose stores ranked it.
    pub origin: String,
}

/// The store key of the cards ranked by `origin` that arrived on
/// `link_id` after `hops` links.
#[must_use]
pub fn linked_store_key(link_id: &str, hops: u8, origin: &str) -> String {
    format!("{LINKED_STORE_PREFIX}{link_id}|{hops}|{origin}")
}

/// Parses [`linked_store_key`] text; `None` for any other store key.
#[must_use]
pub fn parse_linked_store_key(key: &str) -> Option<LinkedRow> {
    let rest = key.strip_prefix(LINKED_STORE_PREFIX)?;
    let mut parts = rest.rsplitn(3, '|');
    let origin = parts.next()?;
    let hops = parts.next()?.parse().ok()?;
    let link_id = parts.next()?;
    (!link_id.is_empty() && !origin.is_empty()).then(|| LinkedRow {
        link_id: link_id.to_string(),
        hops,
        origin: origin.to_string(),
    })
}

/// The source of `origin`'s listings.
#[must_use]
pub fn linked_source(origin: &str) -> String {
    format!("{LINKED_SOURCE_PREFIX}{origin}")
}

/// The store keys of `link_id`'s cards: from the key prefix up to (not
/// including) the next one.
fn link_range(link_id: &str) -> (String, String) {
    (
        format!("{LINKED_STORE_PREFIX}{link_id}|"),
        format!("{LINKED_STORE_PREFIX}{link_id}}}"),
    )
}

/// Deletes every person's candidates that came over `link_id`.
pub(super) fn forget_linked_cards(link_id: &str) -> TypedDbStatement {
    let (from, to) = link_range(link_id);
    batch::exec(
        "DELETE FROM discover_candidates WHERE store_key >= ? AND store_key < ?",
        vec![batch::text(&from), batch::text(&to)],
    )
}

/// The listing one edition of `card` is stored as.
fn edition_listing(
    card: &LinkedCard,
    edition: &bookclerk_node_proto::LinkedEdition,
    now: DateTime<Utc>,
) -> CatalogListing {
    let meta = &card.metadata;
    let marketplace = (!edition.marketplace.is_empty()).then(|| edition.marketplace.clone());
    let mut identifiers = Vec::new();
    if let Some(asin) = edition.asin.as_deref() {
        identifiers.push((
            resolve::IdentifierScheme::Asin,
            asin.to_string(),
            marketplace.clone(),
        ));
    }
    if let Some(isbn) = edition.isbn.as_deref() {
        identifiers.push((resolve::IdentifierScheme::Isbn, isbn.to_string(), None));
    }
    let mut credits = Vec::new();
    for (names, role) in [
        (&meta.authors, resolve::CreditRole::Author),
        (&meta.narrators, resolve::CreditRole::Narrator),
    ] {
        if let Some(names) = names.as_deref() {
            credits.extend(
                resolve::names::split_display_names(names)
                    .into_iter()
                    .map(|name| (name, role, None)),
            );
        }
    }
    let offers = edition
        .price
        .as_ref()
        .map(|price| ListingOffer {
            audience: OfferAudience::NonMember,
            price_cents: Some(price.cents),
            price_label: price.label.clone(),
            currency: Some(price.currency.clone()),
            terms: crate::OfferTerms::default(),
            observed_at: now,
        })
        .into_iter()
        .collect();
    CatalogListing {
        draft: resolve::ListingDraft {
            // Another library's word.
            reported_by: resolve::Reporter::Outside,
            plugin_key: linked_source(&card.origin),
            marketplace,
            product_id: format!("{}:{}", edition.store, edition.product_id),
            // Discover recommends audiobooks; a linked card is one.
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: meta.language.clone(),
            abridgement: None,
            title: meta.title.clone(),
            subtitle: meta.subtitle.clone(),
            published_at: meta.published_at.clone(),
            duration_minutes: meta.length_minutes,
            categories: None,
            identifiers,
            credits,
            series: meta
                .series
                .iter()
                .filter(|s| !s.trim().is_empty())
                .map(|s| (s.clone(), meta.series_index.clone()))
                .collect(),
            parent_product_id: None,
            store_ids: Vec::new(),
        },
        detail: ListingDetail {
            subtitle: meta.subtitle.clone(),
            authors: meta.authors.clone(),
            narrators: meta.narrators.clone(),
            series: meta.series.clone(),
            series_index: meta.series_index.clone(),
            publisher: meta.publisher.clone(),
            published_at: meta.published_at.clone(),
            length_minutes: meta.length_minutes,
            language: meta.language.clone(),
            cover_url: card.cover_url.clone(),
            url: edition.url.clone(),
            ..ListingDetail::default()
        },
        offers,
    }
}

/// Why a candidate from a linked install is shown: the first reason on its
/// card.
fn linked_origin_text(card: &LinkedCard, sender: &str) -> String {
    let ranked_by = card.origin_label.as_deref().unwrap_or(sender);
    format!("Picked from the stores of {ranked_by}")
}

impl LibraryStore {
    /// Stores the cards the other side of `link_id` sent for the person
    /// bound to it as that person's Discover candidates, replacing what the
    /// link sent before.
    ///
    /// Cards ranked by this install (`own_origin`), and cards that crossed
    /// more links than allowed, are dropped. Each remaining card's editions
    /// become `library:<origin>` listings in the catalog pool; the cards of
    /// one origin become one candidate set (`linked:<link>|<hops>|<origin>`).
    /// Nothing is stored when the link is not bound to `user_id`.
    ///
    /// # Arguments
    ///
    /// * `link_id` - The person link the cards arrived on.
    /// * `user_id` - The person the link is bound to.
    /// * `own_origin` - This install's library id.
    /// * `sender` - What this install calls the other side, for the cards'
    ///   reason ("Picked from the stores of …").
    /// * `cards` - The cards, already checked
    ///   ([`bookclerk_node_proto::linked_cards_problem`]).
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// How many cards were stored.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn store_linked_cards(
        &self,
        link_id: &str,
        user_id: i64,
        own_origin: &str,
        sender: &str,
        cards: &[LinkedCard],
        now: DateTime<Utc>,
    ) -> Result<usize> {
        if self
            .person_link(link_id)
            .await?
            .is_none_or(|link| link.user_id != user_id)
        {
            return Ok(0);
        }
        let mut listings = Vec::new();
        // Per listing: its candidate set and why it is shown.
        let mut placed: Vec<(String, String, String)> = Vec::new();
        let mut cards_kept = 0;
        for card in cards {
            if card.origin == own_origin
                || card.hops == 0
                || card.hops > bookclerk_node_proto::MAX_LINKED_HOPS
            {
                continue;
            }
            cards_kept += 1;
            let key = linked_store_key(link_id, card.hops, &card.origin);
            let origin = linked_origin_text(card, sender);
            for edition in &card.editions {
                listings.push(edition_listing(card, edition, now));
                placed.push((key.clone(), linked_source(&card.origin), origin.clone()));
            }
        }
        let recorded = self.record_catalog_listings(&listings).await?;
        let mut sets: BTreeMap<(String, String), Vec<CandidateRef>> = BTreeMap::new();
        for (id, (key, source, origin)) in recorded.ids.iter().zip(placed) {
            let Some(id) = id else {
                continue;
            };
            sets.entry((key, source)).or_default().push(CandidateRef {
                listing_id: id.clone(),
                origin,
                seed_title: None,
                seed_categories: None,
                starter_genre: None,
            });
        }
        let subject = DiscoverSubject::User(user_id);
        let keep: BTreeSet<String> = sets.keys().map(|(key, _)| key.clone()).collect();
        for ((key, source), refs) in &sets {
            self.replace_discover_candidates(
                &subject,
                CandidateStore { key, source },
                SeedScope::Own,
                refs,
            )
            .await?;
        }
        // Origins the link no longer names go.
        let (from, to) = link_range(link_id);
        let stale = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT DISTINCT store_key FROM discover_candidates \
             WHERE subject_key = ? AND store_key >= ? AND store_key < ?",
            [
                Value::from(subject.key()),
                Value::from(from.as_str()),
                Value::from(to.as_str()),
            ],
        )
        .await
        .map_err(orm)?;
        let mut statements = Vec::new();
        for row in &stale {
            let key = text_col(row, "store_key")?;
            if !keep.contains(&key) {
                statements.push(batch::exec(
                    "DELETE FROM discover_candidates WHERE subject_key = ? AND store_key = ?",
                    vec![batch::text(&subject.key()), batch::text(&key)],
                ));
            }
        }
        if !statements.is_empty() {
            let operation_id = format!("linked-cards-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(cards_kept)
    }

    /// Whether `link_id` is due a feed exchange: it is bound and its last
    /// exchange was [`LINKED_FEED_EVERY`] ago or more (or never).
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn linked_feed_due(&self, link_id: &str, now: DateTime<Utc>) -> Result<bool> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT feed_at FROM person_links WHERE link_id = ?",
            [Value::from(link_id)],
        )
        .await
        .map_err(orm)?;
        let Some(row) = rows.first() else {
            return Ok(false);
        };
        let last = text_col(row, "feed_at")?;
        Ok(last < super::stamp(now - LINKED_FEED_EVERY))
    }

    /// Notes a feed exchange on `link_id` at `now`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn mark_linked_feed(&self, link_id: &str, now: DateTime<Utc>) -> Result<()> {
        let statements = vec![batch::exec(
            "UPDATE person_links SET feed_at = ? WHERE link_id = ?",
            vec![batch::text(&super::stamp(now)), batch::text(link_id)],
        )];
        let operation_id = format!("linked-feed-at-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The listing a linked install named as `product` (`<store>:<product
    /// id>`) under `source` (`library:<id>`), when the pool holds it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn linked_listing(
        &self,
        source: &str,
        product: &str,
    ) -> Result<Option<crate::store::catalog_listings::CatalogListingRecord>> {
        if !source.starts_with(LINKED_SOURCE_PREFIX) {
            return Ok(None);
        }
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT id FROM store_listings WHERE plugin_key = ? AND product_id = ? \
             ORDER BY observed_at DESC LIMIT 1",
            [Value::from(source), Value::from(product)],
        )
        .await
        .map_err(orm)?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let id = text_col(row, "id")?;
        Ok(self.catalog_listings(&[id]).await?.into_iter().next())
    }

    /// The person links bound to `user_id`, by id.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn person_link_ids(&self, user_id: i64) -> Result<Vec<String>> {
        let rows = bookclerk_db_exec::query_canonical(
            self.db(),
            "SELECT link_id FROM person_links WHERE user_id = ? ORDER BY link_id LIMIT 200",
            [Value::from(user_id)],
        )
        .await
        .map_err(orm)?;
        rows.iter().map(|row| text_col(row, "link_id")).collect()
    }

    /// The global catalog id of the local work `work_id`, when it has one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn work_catalog_id(&self, work_id: &str) -> Result<Option<String>> {
        self.catalog_id_of("work", work_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_linked_store_key_reads_back() {
        let key = linked_store_key("clerk:5:desk-1", 2, "lib-a");
        assert_eq!(
            parse_linked_store_key(&key),
            Some(LinkedRow {
                link_id: "clerk:5:desk-1".into(),
                hops: 2,
                origin: "lib-a".into(),
            })
        );
        assert_eq!(parse_linked_store_key("audible"), None);
        let (from, to) = link_range("clerk:5:desk-1");
        assert!(key >= from && key < to);
        let other = linked_store_key("clerk:5:desk-10", 1, "lib-a");
        assert!(!(other >= from && other < to), "another link's cards stay");
    }
}
