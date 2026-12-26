//! Adding a free title to the library: `POST /api/store-books/take` adds a
//! book from an open store, one whose titles cost nothing and need no
//! sign-in (`catalog.openTitles`), and starts its download.
//!
//! An open store has no library of its own to scan, so the book enters
//! this one from the store's catalog record: the host reads the record
//! again (nothing the caller sends but the product id is trusted), records
//! the title as held for free through the patron's account at the store
//! (`control_plane::open_store_account`) and queues the same acquire any
//! other held title gets.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_control_plane::{open_store_account, MemberControl, ScanRequester, TakeTitleBody};
use bookclerk_library::{JobTrigger, LibraryError, LibraryStore};
use bookclerk_source::{CatalogHit, ContentSource, SourceError};
use serde::Serialize;
use serde_json::json;

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::jobs::{enqueue_acquire, AcquireAsk, AdmitJob, JobUnroutable};
use crate::library_works::{caller_scope, WorksError};

/// The route, for log lines.
const ROUTE: &str = "POST /api/store-books/take";

/// Marketplace the title is recorded under; an open store has one catalog.
const MARKETPLACE: &str = "us";

/// Longest wait for the store's catalog record.
const RECORD_TIMEOUT: Duration = Duration::from_secs(20);

/// The refusal a patron who may not bring in books from stores gets.
const NOT_ALLOWED: &str =
    "this library's administrator hasn't allowed you to add books from stores";

/// `POST /api/store-books/take` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct TitleTaken {
    /// The book's work in the library (`GET /api/library/works/{id}`).
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: String,
    /// The download, as `/api/jobs` lists it; absent when the library
    /// already has a copy.
    #[schema(example = "acquire-3f9c2b7e-1d4a-4c8e-9b2f-6a7d8e9f0a1b")]
    #[serde(skip_serializing_if = "Option::is_none")]
    job_id: Option<String>,
}

/// An error answer.
fn refused(status: StatusCode, message: impl std::fmt::Display) -> WorksError {
    (status, Json(ErrorMessage::new(message)))
}

/// Logs a failed library call and answers what it means to the caller.
fn library_failed(err: &LibraryError) -> WorksError {
    match err {
        LibraryError::Conflict(message) => refused(StatusCode::CONFLICT, message),
        other => {
            tracing::error!(error = %other, route = ROUTE, "a free title could not be added");
            refused(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the book could not be added to the library",
            )
        }
    }
}

/// Adds a free book from an open store to the library and downloads it.
///
/// Only a store whose titles are all free and need no sign-in takes this
/// (`open_titles` in the store list). The book is held through the
/// caller's own account at that store, made the first time, and its
/// download starts at once. Adding a book again starts its download again
/// when the library still has no copy. Members need to be allowed to
/// connect store accounts, since either way they bring books in.
#[utoipa::path(
    post,
    path = "/api/store-books/take",
    request_body = TakeTitleBody,
    responses(
        (status = 200, description = "The book is in the library, and downloading unless a copy was there.", body = TitleTaken),
        (status = 400, description = "The store or product id is malformed, or the store's titles are not free to take.", body = ErrorMessage, examples(
            ("malformed" = (summary = "Not a product id.", value = json!({"error": "invalid input: invalid product_id"}))),
            ("not_open" = (summary = "The store sells its books or needs a sign-in.", value = json!({"error": "this store's books can't be added without buying them"}))),
        )),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The caller may not bring in books from stores.", body = ErrorMessage, example = json!({"error": "this library's administrator hasn't allowed you to add books from stores"})),
        (status = 404, description = "The store is not enabled here or does not have the book, or the book is outside the caller's scope.", body = ErrorMessage, example = json!({"error": "no such book at the stores"})),
        (status = 409, description = "No node can run the download. The book is in the library without a copy.", body = ErrorMessage, example = json!({"error": "no node can run this job"})),
        (status = 503, description = "The store did not answer, the job queue is full or admission is paused; try again later.", body = ErrorMessage, example = json!({"error": "LibriVox did not answer; try again later"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the book could not be added to the library"})),
    ),
)]
pub(crate) async fn take_title(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TakeTitleBody>,
) -> Result<Json<TitleTaken>, WorksError> {
    // The same parse the fuzz target drives (`parse_take_title`).
    let ask = body
        .validate()
        .map_err(|err| refused(StatusCode::BAD_REQUEST, err))?;
    crate::patron_scopes::require_control(
        &state,
        &headers,
        MemberControl::LinkAccounts,
        NOT_ALLOWED,
    )
    .await
    .map_err(|(status, Json(body))| refused(status, body.error))?;
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let identity = crate::auth::caller_portal_identity(&state, &headers)
        .await
        .map_err(|refusal| match refusal {
            crate::auth::CallerRefusal::Status(status) => refused(status, "sign in again"),
            crate::auth::CallerRefusal::SessionCheckUnavailable => refused(
                StatusCode::SERVICE_UNAVAILABLE,
                "your sign-in could not be checked; try again later",
            ),
        })?;
    // The registry guard is released before the store is asked.
    let deployed = state.sources.read().await.get(&ask.store);
    let store = deployed.ok_or_else(not_found)?;
    if !store.offers_open_titles() {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "this store's books can't be added without buying them",
        ));
    }
    let hit = catalog_record(&*store, &ask.product_id).await?;
    let card = bookclerk_discover::catalog_hit_card(store.id(), hit.clone(), MARKETPLACE);
    if scope
        .as_ref()
        .is_some_and(|scope| !scope.admits_unheld(&card.unheld_item()))
    {
        return Err(not_found());
    }

    let plugin_key = store.plugin_key();
    let account_id = open_store_account(
        &library,
        identity.as_ref().map(|identity| identity.id),
        plugin_key,
        store.id(),
        MARKETPLACE,
    )
    .await
    .map_err(|err| library_failed(&err))?;
    let title = bookclerk_source::abi::free_title(store.id(), &account_id, MARKETPLACE, &hit)
        .ok_or_else(not_found)?;
    let held = library
        .scope(plugin_key, store.id())
        .upsert_scanned_title(&title)
        .await
        .map_err(|err| library_failed(&err))?;
    let work_id = library
        .work_of_holding(&held.holding_id)
        .await
        .map_err(|err| library_failed(&err))?
        .ok_or_else(not_found)?;
    let actor = identity.map_or_else(
        || String::from("operator"),
        |identity| format!("portal:{}", identity.id),
    );
    audit(&library, &actor, &ask.store, &ask.product_id, &work_id).await;
    let job_id = start_download(&state, account_id, held.holding_id).await?;
    Ok(Json(TitleTaken { work_id, job_id }))
}

/// The 404 of a book no open store has for this caller.
fn not_found() -> WorksError {
    refused(StatusCode::NOT_FOUND, "no such book at the stores")
}

/// The store's own record of the product.
///
/// # Errors
///
/// 404 when the store does not have it (or answers about another), 503
/// when it does not answer.
async fn catalog_record(
    store: &dyn ContentSource,
    product_id: &str,
) -> Result<CatalogHit, WorksError> {
    let answer = tokio::time::timeout(RECORD_TIMEOUT, store.catalog_detail(product_id)).await;
    let failed = |error: &dyn std::fmt::Display| {
        tracing::warn!(source = %store.id(), %error, "store product lookup failed");
        refused(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{} did not answer; try again later", store.display_name()),
        )
    };
    match answer {
        Ok(Ok(Some(hit))) if hit.product_id == product_id => Ok(hit),
        Ok(Ok(Some(_) | None)) => Err(not_found()),
        Ok(Err(SourceError::RateLimited(_))) => Err(failed(&"rate limited")),
        Ok(Err(err)) => Err(failed(&err)),
        Err(err) => Err(failed(&err)),
    }
}

/// Records who added what, best effort like every audit line.
async fn audit(library: &LibraryStore, actor: &str, store: &str, product_id: &str, work_id: &str) {
    let detail = json!({ "store": store, "product_id": product_id, "work_id": work_id });
    let _ = library
        .insert_security_audit_event(actor, "free_title_added", Some(&detail.to_string()))
        .await;
}

/// Queues the held title's download on the account that holds it.
///
/// The route just recorded that very holding for the caller, so the job is
/// planned with the host's authority. A person asked for it: it counts
/// against the store's pace and is never held by it.
///
/// # Returns
///
/// The job, or `None` when the library already has a copy.
///
/// # Errors
///
/// 409 when no node can run it, 503 when the queue takes no jobs now.
async fn start_download(
    state: &Arc<AppState>,
    account_id: String,
    holding_id: String,
) -> Result<Option<String>, WorksError> {
    let admits = enqueue_acquire(
        Arc::clone(state),
        ScanRequester::Operator,
        AcquireAsk {
            titles: vec![holding_id],
            account: Some(account_id),
            ..AcquireAsk::default()
        },
        JobTrigger::Api,
    )
    .await
    .map_err(|err| {
        if err.downcast_ref::<JobUnroutable>().is_some() {
            refused(StatusCode::CONFLICT, err)
        } else if err.to_string().contains("admission paused") {
            refused(StatusCode::SERVICE_UNAVAILABLE, err)
        } else {
            tracing::error!(error = %err, route = ROUTE, "a download could not be queued");
            refused(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the book is in the library, but its download could not be started",
            )
        }
    })?;
    match admits.into_iter().next() {
        Some(AdmitJob::Created(id) | AdmitJob::Duplicate(id)) => Ok(Some(id)),
        Some(AdmitJob::QueueFull) => Err(refused(
            StatusCode::SERVICE_UNAVAILABLE,
            "the job queue is full; try again later",
        )),
        None => Ok(None),
    }
}
