//! Lists one store's series or person page by page and pools every book it
//! names: the work of one `catalog_fill` target.
//!
//! The daemon's `catalog_fill` job picks the targets (store ids of the
//! series and people of held and wished books), keeps each store to its
//! daily call cap and records what the store said
//! ([`bookclerk_library::LibraryStore::record_store_entity_fill`]); this
//! module asks the store and pools its answers. See
//! `docs/internals/discovery.md`, *Catalog fill*.
//!
//! A related target (a held or wished listing) is read with one
//! `expandCandidates` call that names only the listing's product id; the
//! store's related titles are pooled and kept, in its order, as the
//! listing's `listing_relations`.

use bookclerk_library::{FillTarget, LibraryStore, RelationKind, StoreEntityProfile};
use bookclerk_source::{ContentSource, EntityQuery, ExpandSeed, SourceError};
use chrono::Utc;

use crate::pool::catalog_listing;

/// Books asked for per listing page.
pub const FILL_PAGE_SIZE: u32 = 50;

/// Most pages one target is listed through in one fill: 500 books, more
/// than any series and most authors.
pub const MAX_FILL_PAGES: u32 = 10;

/// Marketplace a store id without one is listed in.
const DEFAULT_REGION: &str = "us";

/// Most related titles kept for one listing.
pub const RELATED_LIMIT: usize = 24;

/// How long a related list read by the catalog fill stands in for asking
/// the store: Discover's fetch answers a seed from the pool while its list
/// is younger than this (the fill reads each list again once it is 30 days
/// old).
pub const RELATED_MAX_AGE: chrono::TimeDelta = chrono::TimeDelta::days(30);

/// How one target's listing ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FillEnd {
    /// The store listed it (its last page, or [`MAX_FILL_PAGES`]); the
    /// profile is what its first page said.
    Listed(StoreEntityProfile),
    /// The store asked to slow down; the target stays due.
    RateLimited,
    /// The call budget ran out before the first page; the target stays due.
    OutOfCalls,
    /// The call budget ran out before the last page: the pages listed are
    /// pooled, the profile is what the first page said, and the target
    /// stays due to be listed whole.
    Interrupted(StoreEntityProfile),
    /// The store does not list this kind; nothing was asked.
    Unsupported,
    /// A related target whose listing the pool no longer holds, or that no
    /// one holds or wishes for any more: nothing was asked, and the target
    /// leaves the queue so a later holding or wish queues it again, due at
    /// once.
    Retired,
    /// The store (other than a rate limit) or the pool write failed; the
    /// message says which, pages pooled before it stay pooled, and the
    /// target stays due.
    Failed(String),
}

/// What filling one target did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillReport {
    /// Listing calls made.
    pub calls: u64,
    /// Books pooled.
    pub books: usize,
    /// How it ended.
    pub end: FillEnd,
}

/// Lists `target` through `source`, at most `max_calls` pages, and pools
/// each page's books under the store's plugin key.
///
/// # Arguments
///
/// * `source` - The storefront the target's store id belongs to.
/// * `library` - Where the books are pooled.
/// * `target` - The store id and the library's name for its entity.
/// * `max_calls` - Listing calls this fill may make.
///
/// # Returns
///
/// The calls made, the books pooled and how the listing ended.
///
/// A store or pool failure ends the listing as [`FillEnd::Failed`] with
/// the calls made so far counted, so a caller keeps its call budget
/// exact.
pub async fn fill_target(
    source: &dyn ContentSource,
    library: &LibraryStore,
    target: &FillTarget,
    max_calls: u64,
) -> FillReport {
    let mut report = FillReport {
        calls: 0,
        books: 0,
        end: FillEnd::Unsupported,
    };
    let region = if target.key.marketplace.is_empty() {
        DEFAULT_REGION.to_string()
    } else {
        target.key.marketplace.clone()
    };
    let Some(kind) = target.key.kind.entity_kind() else {
        return fill_related(source, library, target, &region, max_calls).await;
    };
    if !source.answers_entity_listing(kind) {
        return report;
    }
    let mut profile: Option<StoreEntityProfile> = None;
    let mut page = 1u32;
    let mut interrupted = false;
    for _ in 0..MAX_FILL_PAGES {
        if report.calls >= max_calls {
            // Pages remain (the loop only continues to a next page).
            interrupted = report.calls > 0;
            break;
        }
        let query = EntityQuery {
            kind,
            store_id: target.key.value.clone(),
            name: target.name.clone(),
            role: None,
            region: region.clone(),
            page,
            limit: FILL_PAGE_SIZE,
        };
        report.calls += 1;
        let answer = match source.list_entity(&query).await {
            Ok(Some(answer)) => answer,
            Ok(None) => break,
            Err(SourceError::RateLimited(_)) => {
                report.end = FillEnd::RateLimited;
                return report;
            }
            Err(err) => {
                report.end = FillEnd::Failed(err.to_string());
                return report;
            }
        };
        if profile.is_none() {
            profile = Some(StoreEntityProfile {
                found: answer.found,
                name: answer.profile.name.clone(),
                description: answer.profile.description.clone(),
                image_url: answer.profile.image_url.clone(),
                page_url: answer.profile.url.clone(),
                book_count: answer.total,
            });
        }
        let now = Utc::now();
        let listings: Vec<_> = answer
            .hits
            .iter()
            .map(|hit| catalog_listing(source.plugin_key(), &region, hit, now))
            .collect();
        if !listings.is_empty() {
            match library.record_catalog_listings(&listings).await {
                Ok(recorded) => report.books += recorded.ids.iter().flatten().count(),
                Err(err) => {
                    report.end = FillEnd::Failed(err.to_string());
                    return report;
                }
            }
        }
        match answer.next_page {
            Some(next) if answer.found && next > page => page = next,
            _ => break,
        }
    }
    report.end = match profile {
        Some(profile) if interrupted => FillEnd::Interrupted(profile),
        Some(profile) => FillEnd::Listed(profile),
        None if report.calls == 0 => FillEnd::OutOfCalls,
        // The store answered nothing for a kind it lists: it knows nothing
        // of the id.
        None => FillEnd::Listed(StoreEntityProfile::default()),
    };
    report
}

/// Reads the related list of a held or wished listing: one
/// `expandCandidates` call naming only its product id, the hits pooled and
/// stored, in the store's order, as the listing's relations.
///
/// An empty answer stores nothing (a guest's failure can read as an empty
/// success), so relations read earlier stay until a later answer replaces
/// them; the target still counts as listed.
///
/// # Arguments
///
/// * `source` - The storefront the listing belongs to.
/// * `library` - Where the related titles are pooled.
/// * `target` - The listing's store id, with its pool id when the pool
///   still holds it.
/// * `region` - The marketplace asked.
/// * `max_calls` - Calls this fill may make.
async fn fill_related(
    source: &dyn ContentSource,
    library: &LibraryStore,
    target: &FillTarget,
    region: &str,
    max_calls: u64,
) -> FillReport {
    let mut report = FillReport {
        calls: 0,
        books: 0,
        end: FillEnd::Unsupported,
    };
    if !source.answers_related_listing() {
        return report;
    }
    let Some(from) = target.listing_id.as_deref() else {
        // The pool no longer holds the listing, or no one wants it: there
        // is nothing to relate titles to until a holding or wish names it
        // again.
        report.end = FillEnd::Retired;
        return report;
    };
    if max_calls == 0 {
        report.end = FillEnd::OutOfCalls;
        return report;
    }
    // Storefronts recognize their own seeds by the manifest alias, as the
    // Discover expansion seeds them; the plugin key stays the pool's id.
    let seed = ExpandSeed {
        source: source.id().to_string(),
        product_id: target.key.value.clone(),
        title: String::new(),
        authors: None,
        narrators: None,
        series: None,
        series_asin: None,
        asin: None,
        isbn: None,
        region: region.to_string(),
    };
    report.calls = 1;
    let hits = match source.expand_candidates(&seed, RELATED_LIMIT).await {
        Ok(hits) => hits,
        Err(SourceError::RateLimited(_)) => {
            report.end = FillEnd::RateLimited;
            return report;
        }
        Err(err) => {
            report.end = FillEnd::Failed(err.to_string());
            return report;
        }
    };
    let now = Utc::now();
    let listings: Vec<_> = hits
        .iter()
        .take(RELATED_LIMIT)
        .map(|hit| catalog_listing(source.plugin_key(), region, hit, now))
        .collect();
    if !listings.is_empty() {
        let recorded = match library.record_catalog_listings(&listings).await {
            Ok(recorded) => recorded,
            Err(err) => {
                report.end = FillEnd::Failed(err.to_string());
                return report;
            }
        };
        let related: Vec<String> = recorded.ids.into_iter().flatten().collect();
        report.books = related.len();
        if recorded.unresolved > 0 {
            // Part of the answer could not be pooled this time: the list
            // read before stands, and the target stays due to read it whole.
            report.end = FillEnd::Failed(format!(
                "{} related title(s) could not be pooled",
                recorded.unresolved
            ));
            return report;
        }
        // An answer that names only the listing itself, or titles the pool
        // refused, replaces nothing: the list read before stands.
        if related.iter().any(|id| id != from) {
            if let Err(err) = library
                .record_listing_relations(from, RelationKind::Related, &related, now)
                .await
            {
                report.end = FillEnd::Failed(err.to_string());
                return report;
            }
        }
    }
    report.end = FillEnd::Listed(StoreEntityProfile {
        found: true,
        name: target.name.clone(),
        book_count: u32::try_from(report.books).ok(),
        ..StoreEntityProfile::default()
    });
    report
}

#[cfg(test)]
#[path = "catalog_fill_tests.rs"]
mod tests;
