//! Baking the text and pictures of the pages a visitor opens from a book:
//! its authors and its series.
//!
//! bookclerkd reads a person's biography and picture (and a series' text)
//! from the store that lists them, when their page is opened or in a slow
//! background fill. A demo container lives half an hour on a quarter of a
//! CPU, so the bake reads them instead: with bookclerkd stopped, after the
//! seed, `--fill-pages` asks each storefront about every author and series
//! of the books the library holds or wishes for ([`fill_pages`]).
//!
//! Only the first page of each is read. It carries the
//! store's text and picture and up to
//! [`bookclerk_discover::FILL_PAGE_SIZE`] books, plenty for a demo; a
//! prolific author's whole catalog would only grow the image, the
//! embedding step and every query a container runs.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use bookclerk_discover::{fill_target, FillEnd};
use bookclerk_library::{LibraryStore, StoreEntityKindKey, StoreEntityProfile};
use bookclerk_source::{ContentSource, EntityKind};
use chrono::Utc;

/// Listing calls spent on one author or series.
const CALLS_PER_PAGE: u64 = 1;

/// Holdings read per page while collecting the library's works.
const HOLDINGS_PAGE: u64 = 500;

/// Most open wishes whose authors and series are read.
const MAX_WISHES: u64 = 100;

/// Most authors and series one storefront is asked about. The seeded
/// library names about 40; the cap bounds a larger seed's bake.
const MAX_PAGES_PER_STORE: u64 = 120;

/// Longest all storefronts together may take; authors and series not
/// reached by then are read by the container whose visitor opens them.
pub const FILL_BUDGET: Duration = Duration::from_secs(180);

/// What [`fill_pages`] read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FillPagesReport {
    /// Authors and series whose page text is stored.
    pub filled: usize,
    /// How many of them came with a picture.
    pub pictures: usize,
    /// Authors and series a store failed on, or that were not reached.
    pub left: usize,
}

/// Reads the store text and picture of every author and series of the held
/// and wished books, and pools the books each store's first page lists.
///
/// Best effort towards the stores: one that fails, asks to slow down or
/// runs past `budget` leaves its remaining pages for the container.
///
/// # Arguments
///
/// * `store` - The seeded library, with its books' listings pooled under
///   the stores' own author and series ids.
/// * `sources` - The deployed storefronts.
/// * `budget` - Longest the whole fill may take.
///
/// # Returns
///
/// How many pages were read, and how many were left.
///
/// # Errors
///
/// Returns an error when a library read or write fails.
pub async fn fill_pages(
    store: &LibraryStore,
    sources: &[Arc<dyn ContentSource>],
    budget: Duration,
) -> anyhow::Result<FillPagesReport> {
    let mut works = store
        .wished_works(MAX_WISHES)
        .await
        .context("read the wished works")?;
    let mut after: Option<String> = None;
    loop {
        let (page, next) = store
            .held_works_page(after.as_deref(), HOLDINGS_PAGE)
            .await
            .context("read the held works")?;
        works.extend(page);
        after = next;
        if after.is_none() {
            break;
        }
    }
    store
        .want_store_entities_for_works(&works, Utc::now())
        .await
        .context("collect the authors and series")?;
    let deadline = tokio::time::Instant::now() + budget;
    let reports = futures::future::try_join_all(
        sources
            .iter()
            .map(|source| fill_store_pages(store, source.as_ref(), deadline)),
    )
    .await?;
    Ok(reports
        .into_iter()
        .fold(FillPagesReport::default(), |sum, r| FillPagesReport {
            filled: sum.filled + r.filled,
            pictures: sum.pictures + r.pictures,
            left: sum.left + r.left,
        }))
}

/// Reads the due author and series pages of one storefront, one call at a
/// time.
///
/// # Errors
///
/// Returns an error when a library read or write fails.
async fn fill_store_pages(
    store: &LibraryStore,
    source: &dyn ContentSource,
    deadline: tokio::time::Instant,
) -> anyhow::Result<FillPagesReport> {
    let kinds: Vec<StoreEntityKindKey> = [EntityKind::Contributor, EntityKind::Series]
        .into_iter()
        .filter(|kind| source.answers_entity_listing(*kind))
        .map(StoreEntityKindKey::from)
        .collect();
    let due = store
        .due_store_entities(source.plugin_key(), &kinds, Utc::now(), MAX_PAGES_PER_STORE)
        .await
        .context("read the pages to fill")?;
    let mut report = FillPagesReport {
        left: due.len(),
        ..FillPagesReport::default()
    };
    let mut calls = 0;
    for target in &due {
        let Ok(fill) =
            tokio::time::timeout_at(deadline, fill_target(source, store, target, CALLS_PER_PAGE))
                .await
        else {
            tracing::warn!(store = source.id(), "filling pages ran out of time");
            break;
        };
        calls += fill.calls;
        let profile: StoreEntityProfile = match fill.end {
            // The first page is all a demo reads, so a listing cut after it
            // is done.
            FillEnd::Listed(profile) | FillEnd::Interrupted(profile) => profile,
            FillEnd::RateLimited => {
                tracing::warn!(store = source.id(), "the store asked to slow down");
                break;
            }
            FillEnd::Failed(err) => {
                tracing::warn!(store = source.id(), %err, "a page was not filled");
                continue;
            }
            FillEnd::OutOfCalls | FillEnd::Unsupported | FillEnd::Retired => continue,
        };
        store
            .record_store_entity_fill(&target.key, &profile, Utc::now())
            .await
            .context("store a page's text")?;
        report.filled += 1;
        report.left -= 1;
        report.pictures += usize::from(profile.image_url.is_some());
    }
    let now = Utc::now();
    store
        .add_catalog_fill_calls(
            source.plugin_key(),
            &now.format("%Y-%m-%d").to_string(),
            calls,
        )
        .await
        .context("count the store's calls")?;
    Ok(report)
}
