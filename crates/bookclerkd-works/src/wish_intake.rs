//! Batched wish intake: `POST /api/wishlist` saves the wish at once with
//! the text and identifiers its card already carries, and the
//! `intake_drain` job asks the stores about it later, together with every
//! other wish made meanwhile.
//!
//! The route reads only the shared listing pool, so it answers as fast as
//! a database write. Each accepted wish appends one `catalog_intake` item
//! and admits the library's one `intake_drain` job, claimable two seconds
//! later, so a burst of wishes folds into one job. The job looks up each
//! wish's store editions and prices, pools what the stores answered,
//! points the wish at the work the pool placed it on, writes its store
//! rows and announces it. A wish that joins an entry of the request queue
//! names it, and takes that entry's work and edition instead. See
//! `docs/internals/discovery.md`, *Batched intake*.

use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use bookclerk_library::{
    EnqueueJobSpec, IntakeItem, IntakeKind, JobKind, JobPayload, JobTrigger, LibraryStore,
    ListedProduct, NewTitleRequest, NewTitleRequestSource, QueueEntryRef, RequestStatus,
    TitleRequestRecord, WishWork,
};
use chrono::Utc;
use futures::stream::{self, StreamExt as _};
use serde::{Deserialize, Serialize};

use crate::api::{
    check_card_recording, source_from_purchase_hint, wishlist_sources_from_body, AppState,
    CreateRequestBody,
};
use crate::auth;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// Marketplace a wish's store editions are looked up in.
pub(crate) const WISH_REGION: &str = "us";

/// How long the drain spends asking the stores about one wish, hints and
/// edition lookups together. A wish whose stores are slow keeps what
/// arrived in time and the card's own rows.
const WISH_DRAIN_BUDGET: Duration = Duration::from_secs(20);

/// How long after a wish its drain may run, so wishes made together are
/// drained together.
const DRAIN_DEBOUNCE: Duration = Duration::from_secs(2);

/// Most wishes one drain reads at a time.
const DRAIN_PAGE: u64 = 64;

/// Wishes whose stores are asked at once.
const DRAIN_CONCURRENCY: usize = 4;

/// What a wish's intake item carries for the drain.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WishIntake {
    /// The wish's body as the route accepted it.
    body: CreateRequestBody,
    /// Store products a plugin's wish names, by the store's PluginKey; a
    /// wish made on the web names its editions in the body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    products: Vec<bookclerk_library::WishProduct>,
    /// The request-queue entry the wish joined, when it named one the
    /// queue showed; absent for a wish placed from its own card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    joined: Option<JoinedEntry>,
}

/// What a wish that joined a request-queue entry took from it, so the
/// drain does not work the book out again from the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JoinedEntry {
    /// The entry's work and the edition of the recording it names: the
    /// wish stays on them whatever the stores answer.
    Recording,
    /// The entry's work alone, as its wishes name no kind of recording:
    /// the wish stays on that work, and takes an edition only from a store
    /// that places one the card names on it.
    AnyRecording,
}

/// Finds the request-queue entry a wish names, when the queue shows it.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `named` - The entry the card names, if any.
///
/// # Returns
///
/// The entry's work and the edition of its newest wish that names one, with
/// what the wish takes from it; `None` when the card names no entry or the
/// queue no longer shows it.
///
/// # Errors
///
/// 500 when the queue cannot be read.
async fn joined_entry(
    library: &LibraryStore,
    named: Option<&QueueEntryRef>,
) -> Result<Option<(WishWork, JoinedEntry)>, (StatusCode, String)> {
    let Some(named) = named else { return Ok(None) };
    let entry = bookclerk_discover::read_queue_entry(library, named)
        .await
        .map_err(crate::api::internal_err)?;
    Ok(entry.map(|entry| {
        // A wish for any recording stays one, also when the entry it was
        // for has since joined the work's one recording.
        let (edition_id, joined) = if named.recording().is_some() {
            (entry.edition_id, JoinedEntry::Recording)
        } else if entry.recording.is_none() {
            (entry.edition_id, JoinedEntry::AnyRecording)
        } else {
            (None, JoinedEntry::AnyRecording)
        };
        let work_id = entry.work_id;
        (
            WishWork {
                work_id,
                edition_id,
            },
            joined,
        )
    }))
}

/// Encodes a wish's intake item within `room` bytes.
///
/// The card's prose (synopsis, note, subtitle) and its price snapshot are
/// already on the wish's own rows, so when the whole body is too wide for
/// a database cell the intake copy leaves them out (an edition named only
/// through a price stays as a named edition), then its genres and
/// publisher; the lookups need only the title, people, identifiers and
/// named editions. A body still too wide is encoded whole, and the
/// library refuses it, leaving the wish saved without its lookups.
///
/// # Errors
///
/// Returns the encoding error.
fn intake_payload(
    mut body: CreateRequestBody,
    joined: Option<JoinedEntry>,
    room: usize,
) -> serde_json::Result<String> {
    // The entry was looked up when the wish was saved.
    body.queue_entry = None;
    let encode = |body: &CreateRequestBody| {
        serde_json::to_string(&WishIntake {
            body: body.clone(),
            products: Vec::new(),
            joined,
        })
    };
    let whole = encode(&body)?;
    if whole.len() <= room {
        return Ok(whole);
    }
    body.description = None;
    body.notes = None;
    body.subtitle = None;
    // An edition the card names only through a price keeps its store and
    // product id, so the drain still looks it up.
    for hint in std::mem::take(&mut body.purchase_hints) {
        let edition = bookclerk_discover::StoreEdition {
            source: hint.source.trim().to_ascii_lowercase(),
            product_id: hint.product_id.trim().to_string(),
        };
        if !edition.source.is_empty()
            && !edition.product_id.is_empty()
            && !body.store_editions.contains(&edition)
        {
            body.store_editions.push(edition);
        }
    }
    let compact = encode(&body)?;
    if compact.len() <= room {
        return Ok(compact);
    }
    body.genres = None;
    body.publisher = None;
    encode(&body)
}

/// Saves a wish for the caller and queues its store lookups.
///
/// A wish that names an entry of the request queue is for that entry's work
/// and edition. Any other, and one whose entry the queue no longer shows,
/// is for the work of the first edition it names that the shared
/// pool already lists, and otherwise for the work its own text resolves to
/// (a database dry run, no store call). Its store rows carry the card's
/// text and prices, and the pool's listing where the pool has one.
///
/// # Errors
///
/// 400 for a blank title or one over the listing limits, 401 for a caller
/// who cannot be identified, 500 when a read or write fails.
#[doc(hidden)]
pub async fn accept_wish(
    state: &AppState,
    headers: &HeaderMap,
    body: CreateRequestBody,
) -> Result<TitleRequestRecord, auth::TextRefusal> {
    if body.title.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, String::from("title is required")).into());
    }
    // A wish whose caller cannot be identified is refused rather than
    // stored as the operator's.
    let identity = auth::caller_portal_identity(state, headers).await?;
    let identity_id = identity.as_ref().map(|identity| identity.id);
    let library = state.library_snapshot().await;
    let joined = joined_entry(&library, body.queue_entry.as_ref()).await?;
    let mut sources = wishlist_sources_from_body(&body);
    // Each product keeps the index of the source it came from: a source
    // whose store is not loaded has no product.
    let products: Vec<(usize, ListedProduct)> = {
        let registry = state.sources.read().await;
        sources
            .iter()
            .enumerate()
            .filter_map(|(index, s)| {
                let plugin_key = registry.get(&s.source)?.plugin_key().to_string();
                Some((
                    index,
                    ListedProduct::new(&plugin_key, WISH_REGION, &s.product_id),
                ))
            })
            .collect()
    };
    let listed: Vec<ListedProduct> = products.iter().map(|(_, p)| p.clone()).collect();
    // The pool alone: a failed read leaves the wish to its own text.
    let pooled = match library.pooled_products(&listed).await {
        Ok(pooled) => pooled,
        Err(err) => {
            tracing::debug!(error = %err, "wish's editions not read from the pool");
            Default::default()
        }
    };
    let placed = place_pooled(&mut sources, &products, &pooled);
    let (work, joined) = match joined {
        Some((work, joined)) => (Some(work), Some(joined)),
        None => (placed, None),
    };
    let mut row = library
        .create_title_request_for(
            &NewTitleRequest {
                uuid: None,
                identity_id,
                title: body.title.clone(),
                authors: body.authors.clone(),
                asin: body.asin.clone(),
                isbn: body.isbn.clone(),
                notes: body.notes.clone(),
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: body.cover_url.clone(),
            },
            work.as_ref(),
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
        .map_err(|err| match err {
            // A title over the listing limits names no work.
            bookclerk_library::LibraryError::Invalid(message) => (StatusCode::BAD_REQUEST, message),
            other => crate::api::internal_err(other),
        })?;
    if !sources.is_empty() {
        row = library
            .upsert_title_request_sources(row.id, &sources)
            .await
            .map_err(crate::api::internal_err)?;
    }
    // The wish is saved; its store lookups are best effort from here.
    let payload = intake_payload(body, joined, library.intake_payload_room()).map_err(|err| {
        crate::api::internal_err(anyhow::anyhow!("wish intake not encoded: {err}"))
    })?;
    match library
        .append_catalog_intake(IntakeKind::Wish, &row.uuid, &payload)
        .await
    {
        Ok(_) => {
            if let Err(err) = enqueue_intake_drain(state, JobTrigger::Api, DRAIN_DEBOUNCE).await {
                tracing::warn!(error = %err, "could not queue the wish intake drain");
            }
        }
        Err(err) => {
            tracing::warn!(request = %row.uuid, error = %err, "wish saved without its store lookups");
        }
    }
    Ok(row)
}

/// Points each wish source at the pooled listing of its product, and
/// returns the work of the first one the pool resolved.
///
/// # Arguments
///
/// * `sources` - The wish's store rows.
/// * `products` - Each pooled-able product with the index of its row in
///   `sources`; a row whose store is not loaded has none.
/// * `pooled` - The pool's listings of those products.
fn place_pooled(
    sources: &mut [NewTitleRequestSource],
    products: &[(usize, ListedProduct)],
    pooled: &std::collections::HashMap<ListedProduct, bookclerk_library::CatalogListingRecord>,
) -> Option<WishWork> {
    let mut work = None;
    for (index, product) in products {
        let (Some(source), Some(record)) = (sources.get_mut(*index), pooled.get(product)) else {
            continue;
        };
        source.listing_id = Some(record.id.clone());
        if work.is_none() {
            work = record.work_id.clone().map(|work_id| WishWork {
                work_id,
                edition_id: Some(record.edition_id.clone()),
            });
        }
    }
    work
}

/// Admits the library's intake drain, claimable after `delay`; a drain
/// already waiting takes the new items instead.
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_intake_drain(
    state: &AppState,
    trigger: JobTrigger,
    delay: Duration,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    let run_after = (!delay.is_zero())
        .then(|| chrono::Duration::from_std(delay).ok())
        .flatten()
        .map(|d| Utc::now() + d);
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::IntakeDrain,
            payload: JobPayload {
                trigger,
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after,
        },
    )
    .await
}

/// How often waiting intake is looked for outside a wish, so an item whose
/// drain was missed (a daemon stopped mid-drain, a wish saved as a drain
/// finished) still drains.
#[doc(hidden)]
pub const INTAKE_SWEEP: Duration = Duration::from_secs(5 * 60);

/// Runs an `intake_drain` job: drains waiting intake items, oldest first,
/// [`DRAIN_PAGE`] at a time, until none is left.
///
/// A wish saved while the job runs folds its admission into this job (the
/// dedup key covers running jobs), so the job reads again until a read
/// finds nothing.
///
/// # Errors
///
/// Returns the library error of reading or removing the items, or a
/// cancellation; a wish whose stores fail keeps the card's rows and is
/// removed all the same.
#[doc(hidden)]
pub async fn run_intake_drain(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    let mut total = 0usize;
    loop {
        let items = library.catalog_intake_page(DRAIN_PAGE).await?;
        if items.is_empty() {
            break;
        }
        // Store lookups run side by side; pointing wishes at their works
        // runs one at a time, so two wishes of one person that converge on
        // a work fold into one rather than both passing the check.
        let reconcile = tokio::sync::Mutex::new(FoldedInto::new());
        let drained: Vec<Option<Vec<String>>> = stream::iter(one_per_subject(items))
            .map(|(item, ids)| {
                let library = &library;
                let reconcile = &reconcile;
                async move {
                    // An item not started is left for the next drain.
                    if job_cancelled(ctx, library).await {
                        return None;
                    }
                    match item.kind {
                        Some(IntakeKind::Wish) => {
                            if let Err(err) =
                                drain_wish(
                                    state,
                                    library,
                                    reconcile,
                                    &item.subject,
                                    &item.payload,
                                )
                                .await
                            {
                                tracing::warn!(request = %item.subject, error = %err, "wish store lookups failed; the wish keeps its card's rows");
                            }
                        }
                        None => {
                            tracing::warn!(intake = %item.id, "unknown intake kind; dropped");
                        }
                    }
                    Some(ids)
                }
            })
            .buffer_unordered(DRAIN_CONCURRENCY)
            .collect()
            .await;
        let left = drained.iter().any(Option::is_none);
        let drained: Vec<String> = drained.into_iter().flatten().flatten().collect();
        total += drained.len();
        library.remove_catalog_intake(&drained).await?;
        if left {
            anyhow::bail!("intake drain cancelled after {total} item(s)");
        }
    }
    Ok(format!("drained {total} intake item(s)"))
}

/// Folds a page of intake items to one per subject, so a wish sent twice
/// before a drain is reconciled once rather than by two lookups racing to
/// repoint it.
///
/// The newest item of a subject is the one drained (the page is oldest
/// first); every folded item's id travels with it and is removed when it
/// is done.
///
/// # Arguments
///
/// * `items` - One page of intake, oldest first.
///
/// # Returns
///
/// Each subject's newest item with the ids of all of that subject's items,
/// in the order each subject first appears.
fn one_per_subject(items: Vec<IntakeItem>) -> Vec<(IntakeItem, Vec<String>)> {
    let mut folded: Vec<(IntakeItem, Vec<String>)> = Vec::new();
    for item in items {
        let id = item.id.clone();
        match folded
            .iter_mut()
            .find(|(seen, _)| seen.kind == item.kind && seen.subject == item.subject)
        {
            Some((seen, ids)) => {
                ids.push(id);
                *seen = item;
            }
            None => folded.push((item, vec![id])),
        }
    }
    folded
}

/// Admits a drain when intake is waiting; the periodic backstop for
/// [`accept_wish`]'s own admission.
///
/// # Errors
///
/// Returns the library or admission error.
#[doc(hidden)]
pub async fn sweep_intake(state: &AppState) -> anyhow::Result<bool> {
    let library = state.library_snapshot().await;
    if library.catalog_intake_page(1).await?.is_empty() {
        return Ok(false);
    }
    enqueue_intake_drain(state, JobTrigger::Scheduler, Duration::ZERO).await?;
    Ok(true)
}

/// The wishes others folded into during one drain page, by uuid, each with
/// the work and edition every fold may have left it naming, so a wish still being
/// looked up tells a fold's change from the person's.
type FoldedInto = std::collections::BTreeMap<String, Vec<bookclerk_library::WishWork>>;

/// Asks the stores about one accepted wish: live prices and further
/// storefronts, and the editions it names, which are pooled. The wish is
/// pointed at the work the first pooled edition resolved to, gains the
/// stores' rows, and is announced.
///
/// # Errors
///
/// Returns a decode or library error; store failures only leave fewer
/// rows.
async fn drain_wish(
    state: &AppState,
    library: &LibraryStore,
    reconcile: &tokio::sync::Mutex<FoldedInto>,
    uuid: &str,
    payload: &str,
) -> anyhow::Result<()> {
    let intake: WishIntake = serde_json::from_str(payload)?;
    let mut body = intake.body;
    {
        // One whose store is not loaded here has nobody to ask.
        let registry = state.sources.read().await;
        for product in intake.products {
            if let Some(store) = registry.get(&product.plugin_key) {
                body.store_editions.push(bookclerk_discover::StoreEdition {
                    source: store.id().to_ascii_lowercase(),
                    product_id: product.product_id,
                });
            }
        }
    }
    let body = body;
    let Some(row) = library.get_title_request_by_uuid(uuid).await? else {
        return Ok(());
    };
    if row.status != RequestStatus::Open {
        return Ok(());
    }
    let hint_query = bookclerk_discover::PurchaseHintsQuery {
        title: body.title.clone(),
        authors: body.authors.clone(),
        asin: body.asin.clone(),
        isbn: body.isbn.clone(),
        candidate_source: None,
        candidate_product_id: None,
        store_editions: body.store_editions.clone(),
        region: Some(String::from(WISH_REGION)),
        preferred_sources: Vec::new(),
    };
    let mut sources = wishlist_sources_from_body(&body);
    let deadline = tokio::time::Instant::now() + WISH_DRAIN_BUDGET;
    let named: Vec<(String, String)> = sources
        .iter()
        .map(|s| (s.source.clone(), s.product_id.clone()))
        .collect();
    let pooled = {
        let registry = state.sources.read().await;
        let hints_lookup = async {
            let resolve = bookclerk_discover::resolve_purchase_hints(
                &registry,
                Some(library),
                &hint_query,
                bookclerk_discover::StoreWait::AllStores,
            );
            match tokio::time::timeout_at(deadline, resolve).await {
                Ok(Ok(mut resolved)) => {
                    // Keep only prices for the recording the wish names,
                    // when the listing pool already knows it.
                    check_card_recording(library, &registry, &hint_query, &mut resolved, deadline)
                        .await;
                    resolved.hints
                }
                Ok(Err(err)) => {
                    tracing::debug!(error = %err, "wish purchase-hint resolve soft-failed");
                    Vec::new()
                }
                Err(_) => {
                    tracing::debug!(
                        stores = registry.all().len(),
                        "wish purchase-hint resolve ran out of time"
                    );
                    Vec::new()
                }
            }
        };
        // Each store is asked about the editions the wish names; only the
        // stores' answers enter the shared pool, and the card's text and
        // prices stay on the wish's own rows.
        let named_lookup = async {
            let pool = bookclerk_discover::pool_wish_editions(
                library,
                &registry,
                &named,
                &[],
                WISH_REGION,
            );
            match tokio::time::timeout_at(deadline, pool).await {
                Ok(pooled) => pooled,
                Err(_) => {
                    // Each pool write is its own atomic batch, so a lookup
                    // cut off here leaves only whole store answers.
                    tracing::debug!(
                        editions = named.len(),
                        "wish edition lookup ran out of time"
                    );
                    Vec::new()
                }
            }
        };
        let (hints, mut pooled) = tokio::join!(hints_lookup, named_lookup);
        // Member prices the stores quoted for the named editions.
        bookclerk_discover::record_wish_member_offers(library, &pooled, &hints).await;
        // Editions only the price lookups found are pooled with what time
        // is left; they add prices, not the wish's identity.
        let mut extra: Vec<(String, String)> = Vec::new();
        for hint in &hints {
            let source = source_from_purchase_hint(hint, &body);
            let pair = (source.source.clone(), source.product_id.clone());
            if !named.contains(&pair) && !extra.contains(&pair) {
                extra.push(pair);
            }
            sources.push(source);
        }
        if !extra.is_empty() {
            let pool = bookclerk_discover::pool_wish_editions(
                library,
                &registry,
                &extra,
                &hints,
                WISH_REGION,
            );
            match tokio::time::timeout_at(deadline, pool).await {
                Ok(more) => pooled.extend(more),
                Err(_) => tracing::debug!(
                    editions = extra.len(),
                    "wish price-edition lookup ran out of time"
                ),
            }
        }
        pooled
    };
    for source in &mut sources {
        let source_id = source.source.trim().to_ascii_lowercase();
        let product_id = source.product_id.trim();
        source.listing_id = pooled
            .iter()
            .find(|p| p.source == source_id && p.product_id == product_id)
            .map(|p| p.listing_id.clone());
    }
    // The wish is for the work of the first pooled edition it names, as the
    // pool resolved it; a wish naming none keeps the work its text found.
    // Guarded on the wish as read before the lookups: a track the person
    // named meanwhile stands over this pass's result, and what this pass
    // looked up for the wish as it was is dropped.
    let read = bookclerk_library::WishWork {
        work_id: row.work_id.clone(),
        edition_id: row.edition_id.clone(),
    };
    let placed = match intake.joined {
        None => pooled.iter().find_map(|p| p.work.clone()),
        // The wish names the queue entry it joined, not what its card's
        // text and prices would find.
        Some(JoinedEntry::Recording) => None,
        Some(JoinedEntry::AnyRecording) => pooled
            .iter()
            .filter(|p| {
                named
                    .iter()
                    .any(|(source, product)| *source == p.source && *product == p.product_id)
            })
            .filter_map(|p| p.work.clone())
            .find(|work| work.work_id == read.work_id),
    }
    .unwrap_or_else(|| read.clone());
    let repointed = {
        let mut folds = reconcile.lock().await;
        let mut repointed = library
            .repoint_title_request_as_read(uuid, &read, &placed)
            .await?;
        for left in folds.get(uuid).into_iter().flatten() {
            if repointed != bookclerk_library::Repointed::Changed {
                break;
            }
            // Another wish of this drain folded in and gave it its track:
            // that track stands, and so do the rows found here, unless the
            // person changed the wish too.
            repointed = library
                .repoint_title_request_as_read(uuid, left, left)
                .await?;
        }
        if let bookclerk_library::Repointed::Folded(survivor) = &repointed {
            let left = bookclerk_library::WishWork {
                work_id: placed.work_id.clone(),
                edition_id: placed
                    .edition_id
                    .clone()
                    .or_else(|| read.edition_id.clone()),
            };
            folds.entry(survivor.clone()).or_default().push(left);
        }
        repointed
    };
    // The editions and prices go to the wish that now stands for the work:
    // this one, or the wisher's earlier wish it folded into, so neither the
    // wishlist nor the queue loses them. They are written after the move,
    // and announced once they are there.
    let standing = match repointed {
        bookclerk_library::Repointed::Unchanged | bookclerk_library::Repointed::Moved => {
            Some((row.id, uuid.to_string()))
        }
        bookclerk_library::Repointed::Folded(survivor) => library
            .get_title_request_by_uuid(&survivor)
            .await?
            .map(|kept| (kept.id, survivor)),
        bookclerk_library::Repointed::Changed => {
            tracing::debug!(wish = %uuid, "wish changed during its store lookups; they are dropped");
            None
        }
        bookclerk_library::Repointed::Closed => None,
    };
    if let Some((id, uuid)) = standing {
        if !sources.is_empty() {
            library.upsert_title_request_sources(id, &sources).await?;
        }
        library.announce_drained_wish(&uuid).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use bookclerk_library::{ListedProduct, NewTitleRequestSource};
    use bookclerk_resolve as resolve;

    use super::{intake_payload, one_per_subject, place_pooled, JoinedEntry};

    /// A card too wide for a database cell queues a compact intake copy
    /// without its prose, and one that cannot shrink enough stays whole
    /// (the library then refuses it).
    #[test]
    fn a_wide_card_queues_a_compact_intake() {
        let body: crate::api::CreateRequestBody = serde_json::from_value(serde_json::json!({
            "title": "Leviathan Wakes",
            "authors": "James S. A. Corey",
            "asin": "B000000001",
            "description": "x".repeat(4_000),
            "notes": "for the book club",
            "store_editions": [{"source": "audible", "product_id": "B000000001"}],
        }))
        .unwrap();
        let whole = intake_payload(body.clone(), None, usize::MAX).unwrap();
        assert!(whole.contains("for the book club"));
        let compact = intake_payload(body.clone(), None, 1_024).unwrap();
        assert!(compact.len() <= 1_024, "{} bytes", compact.len());
        let decoded: super::WishIntake = serde_json::from_str(&compact).unwrap();
        assert_eq!(decoded.body.title, "Leviathan Wakes");
        assert_eq!(decoded.body.asin.as_deref(), Some("B000000001"));
        assert_eq!(decoded.body.store_editions.len(), 1);
        assert_eq!(decoded.body.description, None);
        assert_eq!(decoded.body.notes, None);
        assert!(intake_payload(body, None, 16).unwrap().len() > 16);

        // An edition named only through a price is kept as an edition.
        let hinted: crate::api::CreateRequestBody = serde_json::from_value(serde_json::json!({
            "title": "Leviathan Wakes",
            "description": "x".repeat(4_000),
            "purchase_hints": [{"source": " Libro ", "product_id": " 9780316129084 "}],
        }))
        .unwrap();
        let compact = intake_payload(hinted, None, 1_024).unwrap();
        let decoded: super::WishIntake = serde_json::from_str(&compact).unwrap();
        assert!(decoded.body.purchase_hints.is_empty());
        assert_eq!(
            decoded.body.store_editions,
            [bookclerk_discover::StoreEdition {
                source: "libro".into(),
                product_id: "9780316129084".into(),
            }]
        );
    }

    /// The queue entry a wish named is spent when the wish is saved: the
    /// intake keeps only what the wish took from it.
    #[test]
    fn the_intake_drops_the_entry_a_wish_named() {
        let body: crate::api::CreateRequestBody = serde_json::from_value(serde_json::json!({
            "title": "Leviathan Wakes",
            "queue_entry": { "work_id": "w-1" },
        }))
        .unwrap();
        let payload = intake_payload(body, Some(JoinedEntry::Recording), usize::MAX).unwrap();
        let decoded: super::WishIntake = serde_json::from_str(&payload).unwrap();
        assert_eq!(decoded.body.queue_entry, None);
        assert_eq!(decoded.joined, Some(JoinedEntry::Recording));
        // An item queued by an earlier version carries neither.
        let old: super::WishIntake =
            serde_json::from_value(serde_json::json!({ "body": { "title": "Old" } })).unwrap();
        assert_eq!(old.joined, None);
    }

    /// A wish sent twice before a drain is drained once, with its newest
    /// payload, and both items leave the queue with it.
    #[test]
    fn a_wish_queued_twice_is_drained_once() {
        let item = |id: &str, subject: &str, payload: &str| bookclerk_library::IntakeItem {
            kind: Some(bookclerk_library::IntakeKind::Wish),
            id: id.into(),
            subject: subject.into(),
            payload: payload.into(),
        };
        let folded = one_per_subject(vec![
            item("i1", "wish-a", "first"),
            item("i2", "wish-b", "only"),
            item("i3", "wish-a", "second"),
        ]);
        let shape: Vec<(&str, &str, Vec<&str>)> = folded
            .iter()
            .map(|(item, ids)| {
                (
                    item.subject.as_str(),
                    item.payload.as_str(),
                    ids.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                ("wish-a", "second", vec!["i1", "i3"]),
                ("wish-b", "only", vec!["i2"]),
            ]
        );
    }

    /// A source whose store is not loaded has no product; the pooled
    /// listing of the next source lands on that source, not the first.
    #[tokio::test]
    async fn a_pooled_listing_lands_on_its_own_source() {
        let files = tempfile::tempdir().unwrap();
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        let draft = resolve::ListingDraft {
            plugin_key: "audible".into(),
            marketplace: Some("us".into()),
            product_id: "B000000001".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            title: "Leviathan Wakes".into(),
            ..resolve::ListingDraft::default()
        };
        library
            .record_catalog_listings(&[bookclerk_library::CatalogListing {
                draft,
                detail: bookclerk_library::ListingDetail::default(),
                offers: Vec::new(),
            }])
            .await
            .unwrap();
        let audible = ListedProduct::new("audible", "us", "B000000001");
        let pooled = library
            .pooled_products(std::slice::from_ref(&audible))
            .await
            .unwrap();
        let source = |store: &str, product: &str| NewTitleRequestSource {
            source: store.into(),
            product_id: product.into(),
            ..NewTitleRequestSource::default()
        };
        let mut sources = vec![
            source("libro", "9780000000001"),
            source("audible", "B000000001"),
        ];
        let work = place_pooled(&mut sources, &[(1, audible)], &pooled);
        assert!(work.is_some());
        assert_eq!(sources[0].listing_id, None);
        assert_eq!(
            sources[1].listing_id.as_deref(),
            pooled.values().next().map(|r| r.id.as_str())
        );
    }
}
