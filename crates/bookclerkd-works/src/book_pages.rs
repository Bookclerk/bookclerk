//! What a book's own page reads when the library does not hold the book:
//! its store card, by work or by a store's product id, and how each store
//! and book site rates it.
//!
//! A held book's page reads `GET /api/library/works/{id}` like the Library
//! does. Patron scopes apply as everywhere: a book outside the caller's
//! scope is not found, exactly as an unknown one.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_discover::{Recommendation, TitleMetaQuery, TitleRatings};
use bookclerk_library::{
    CatalogListing, CatalogListingRecord, LibraryStore, ListedProduct, WorkScope,
};
use serde::Serialize;

use crate::api::AppState;
use crate::entity_pages::{caller_languages, storefront_ids, work_visible};
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, read_failed, WorksError};

/// Longest store id or product id an address may name, in bytes; no store's
/// ids come near it.
const MAX_ADDRESS_PART_BYTES: usize = 256;

/// Marketplace a live store lookup's link is for when nothing says.
const DEFAULT_REGION: &str = "us";

/// The card of a book the stores sell.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct StoreBookJson {
    /// Whether the library holds the card's work (`card.work_id`), so the
    /// book has a library page (`GET /api/library/works/{id}`).
    #[schema(example = false)]
    held: bool,
    /// Whether the library holds the kind of recording the address names:
    /// false for a dramatised edition of a book held only as a narration,
    /// which can still be wished for. An address that names a work, or a
    /// recording whose kind is not known, answers the same as `held`.
    #[schema(example = false)]
    recording_held: bool,
    /// The book as the stores list it, with the prices they gave.
    card: Recommendation,
}

/// The 404 of a book that is unknown or outside the caller's scope.
fn not_found() -> WorksError {
    (
        StatusCode::NOT_FOUND,
        Json(ErrorMessage::new("no such book at the stores")),
    )
}

/// Logs a failed card read and returns the 500 answer.
fn cards_failed(route: &str, err: &bookclerk_discover::DiscoverError) -> WorksError {
    tracing::error!(error = %err, route, "store cards could not be read");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorMessage::new("the library could not be read")),
    )
}

/// The answer for `card`: its cover signed, and its prices and links left
/// out for a caller who may not see them.
async fn answer(
    state: &AppState,
    headers: &HeaderMap,
    (held, recording_held): (bool, bool),
    mut card: Recommendation,
) -> Json<StoreBookJson> {
    state
        .covers
        .decorate(card.cover_url.as_deref(), &mut card.cover_path);
    if !crate::api::caller_sees_prices(state, headers).await {
        card.hide_prices_and_links();
    }
    Json(StoreBookJson {
        held,
        recording_held,
        card,
    })
}

/// Whether the library holds `work` in the kind of recording the pool
/// listing `listing` sells, by the rule that says when a wish for it is met
/// (`HeldTracks::satisfy`). `work` is held.
///
/// # Errors
///
/// The 500 answer when the library cannot be read.
async fn is_recording_held(
    library: &LibraryStore,
    work: &str,
    listing: &str,
    route: &str,
) -> Result<bool, WorksError> {
    let recordings = library
        .work_recordings(&[work.to_string()])
        .await
        .map_err(|e| read_failed(route, &e))?
        .remove(work)
        .unwrap_or_default();
    let named = recordings
        .iter()
        .find(|r| r.listing_ids.iter().any(|id| id == listing));
    // Of an unknown kind, any copy of the book counts.
    let Some(wanted) = named.filter(|r| !r.held).and_then(|r| r.track.as_ref()) else {
        return Ok(true);
    };
    Ok(recordings
        .iter()
        .filter(|r| r.held)
        .filter_map(|r| r.track.as_ref())
        .any(|held| wanted.accepts(held)))
}

/// Whether the library holds `work`.
///
/// # Errors
///
/// The 500 answer when the library cannot be read.
async fn is_held(library: &LibraryStore, work: &str, route: &str) -> Result<bool, WorksError> {
    Ok(!library
        .held_works_among(&[work.to_string()], None)
        .await
        .map_err(|e| read_failed(route, &e))?
        .is_empty())
}

/// Reads how the stores list a work, from the shared listing pool; no store
/// is asked.
#[utoipa::path(
    get,
    path = "/api/works/{work_id}/card",
    params(("work_id" = String, Path, description = "The work's id, as a card or a wish gives it.")),
    responses(
        (status = 200, description = "The work as the stores list it.", body = StoreBookJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No store lists the work, or it is outside the caller's scope.", body = ErrorMessage, example = json!({"error": "no such book at the stores"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_work_card(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(work_id): AxumPath<String>,
) -> Result<Json<StoreBookJson>, WorksError> {
    const ROUTE: &str = "GET /api/works/{work_id}/card";
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let one = [work_id];
    if let Some(scope) = scope.as_ref() {
        if !work_visible(&state, &library, &one, scope, ROUTE).await? {
            return Err(not_found());
        }
    }
    // As the page that led here showed it: in the caller's language when the
    // work is sold in one.
    let languages = caller_languages(&state, &library, &headers, ROUTE).await;
    let card = bookclerk_discover::work_cards(
        &library,
        &one,
        &storefront_ids(&state).await,
        chrono::Utc::now(),
        Some(&languages),
    )
    .await
    .map_err(|e| cards_failed(ROUTE, &e))?
    .remove(&one[0])
    .ok_or_else(not_found)?;
    let held = is_held(&library, &one[0], ROUTE).await?;
    // The scope judged the work by all its listings; the card shown may be
    // of fewer, so it is judged too.
    if !held
        && scope
            .as_ref()
            .is_some_and(|s| !s.admits_unheld(&card.unheld_item()))
    {
        return Err(not_found());
    }
    Ok(answer(&state, &headers, (held, held), card).await)
}

/// Reads one store's product as a book: from the shared listing pool, with
/// the other stores' prices for the same recording, or, for a product the
/// pool does not have, from the store itself. The store's answer then joins
/// the pool, so the card names a work whose authors, narrators and series
/// have pages.
#[utoipa::path(
    get,
    path = "/api/store-books/{store}/{product_id}",
    params(
        ("store" = String, Path, description = "The storefront's id, as a card's `candidate_source` gives it.", example = "audible"),
        ("product_id" = String, Path, description = "The store's own id for the product.", example = "B002V0QK4C"),
    ),
    responses(
        (status = 200, description = "The book as the stores list it.", body = StoreBookJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "The store does not know the product, did not answer, or the book is outside the caller's scope.", body = ErrorMessage, example = json!({"error": "no such book at the stores"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_store_book(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((store, product_id)): AxumPath<(String, String)>,
) -> Result<Json<StoreBookJson>, WorksError> {
    const ROUTE: &str = "GET /api/store-books/{store}/{product_id}";
    let (store, product_id) = (store.trim(), product_id.trim());
    let usable = |part: &str| !part.is_empty() && part.len() <= MAX_ADDRESS_PART_BYTES;
    if !usable(store) || !usable(product_id) {
        return Err(not_found());
    }
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    // The registry guard is released before any store is asked.
    let deployed = state.sources.read().await.get(store);
    let product = ListedProduct {
        // A listing is kept under its plugin's key, which a store that is
        // not deployed here cannot say; its id is then the best guess.
        plugin_key: deployed
            .as_ref()
            .map_or_else(|| store.to_string(), |s| s.plugin_key().to_string()),
        marketplace: String::new(),
        product_id: product_id.to_string(),
    };
    let pooled = library
        .pooled_products(std::slice::from_ref(&product))
        .await
        .map_err(|e| read_failed(ROUTE, &e))?
        .remove(&product);
    if let Some(listing) = pooled {
        let stored = stored_book(&state, &library, &headers, scope.as_ref(), &listing, ROUTE);
        if let Some(book) = stored.await? {
            return Ok(book);
        }
    }
    let deployed = deployed.ok_or_else(not_found)?;
    let found = bookclerk_discover::store_product_card(&*deployed, product_id, DEFAULT_REGION)
        .await
        .filter(|found| {
            scope
                .as_ref()
                .is_none_or(|s| s.admits_unheld(&found.card.unheld_item()))
        })
        .ok_or_else(not_found)?;
    // Kept, the book has a work, whose authors, narrators and series have
    // pages for the book's page to link.
    if let Some(listing) = pool_product(&library, &found.listing).await {
        let stored = stored_book(&state, &library, &headers, scope.as_ref(), &listing, ROUTE);
        if let Some(book) = stored.await? {
            return Ok(book);
        }
    }
    Ok(answer(&state, &headers, (false, false), found.card).await)
}

/// The answer for a listing the shared pool holds: its recording's card,
/// with every store's price for it.
///
/// # Returns
///
/// `None` when the listing belongs to no work.
///
/// # Errors
///
/// The 404 answer when the caller's `scope` hides the book, the 500 answer
/// when the library cannot be read.
async fn stored_book(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    scope: Option<&WorkScope>,
    listing: &CatalogListingRecord,
    route: &str,
) -> Result<Option<Json<StoreBookJson>>, WorksError> {
    let card = bookclerk_discover::recording_card(
        library,
        listing,
        &storefront_ids(state).await,
        chrono::Utc::now(),
    )
    .await
    .map_err(|e| cards_failed(route, &e))?;
    let Some((card, work)) = card.and_then(|c| c.work_id.clone().map(|w| (c, w))) else {
        return Ok(None);
    };
    let held = is_held(library, &work, route).await?;
    let recording_held = held && is_recording_held(library, &work, &listing.id, route).await?;
    if let Some(scope) = scope {
        let visible = if held {
            work_visible(state, library, &[work], scope, route).await?
        } else {
            scope.admits_unheld(&card.unheld_item())
        };
        if !visible {
            return Err(not_found());
        }
    }
    Ok(Some(
        answer(state, headers, (held, recording_held), card).await,
    ))
}

/// Records what a store said about one product in the shared listing pool.
///
/// # Returns
///
/// The stored listing, or `None` when it could not be stored (logged): the
/// page then shows the store's answer alone.
async fn pool_product(
    library: &LibraryStore,
    listing: &CatalogListing,
) -> Option<CatalogListingRecord> {
    let stored = async {
        let recorded = library
            .record_catalog_listings(std::slice::from_ref(listing))
            .await?;
        let ids: Vec<String> = recorded.ids.into_iter().flatten().collect();
        library.catalog_listings(&ids).await
    };
    match stored.await {
        Ok(records) => records.into_iter().next(),
        Err(err) => {
            tracing::warn!(error = %err, "could not store a book page's store product");
            None
        }
    }
}

/// Reads how each store and book site rates a title.
///
/// Audible's public catalog, the stores that list the title and the
/// deployed metadata providers are asked together; one that does not say
/// how many people rated is left out, since the page weighs them by that.
#[utoipa::path(
    post,
    path = "/api/discover/title-ratings",
    request_body = TitleMetaQuery,
    responses(
        (status = 200, description = "One rating per source, the most rated first; empty when nobody rates the title.", body = TitleRatings),
        (status = 400, description = "The query is malformed or too large.", body = String, content_type = "text/plain", example = json!("title, asin, or isbn is required")),
    ),
)]
pub(crate) async fn title_ratings(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TitleMetaQuery>,
) -> Result<Json<TitleRatings>, (StatusCode, String)> {
    crate::api::validate_title_meta_query(&body)?;
    let integrations = state.integrations.read().await.clone();
    let named: std::collections::HashMap<String, (String, String)> = integrations
        .metadata_providers()
        .iter()
        .map(|p| {
            (
                p.plugin_key().to_string(),
                (p.id().to_string(), p.display_name().to_string()),
            )
        })
        .collect();
    // A copy, so the registry guard is released before any store is asked.
    let sources = state.sources.read().await.clone();
    let mut ratings =
        bookclerk_discover::resolve_title_ratings(&body, Arc::new(integrations), Some(&sources))
            .await;
    for rating in &mut ratings.sources {
        if let Some((id, name)) = named.get(&rating.source) {
            rating.source.clone_from(id);
            rating.name = Some(name.clone());
        }
    }
    Ok(Json(ratings))
}
