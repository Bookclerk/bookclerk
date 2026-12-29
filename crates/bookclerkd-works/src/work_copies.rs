//! The stored copies of a work: `GET /api/library/works/{id}/copies`.
//!
//! A copy a branch sends is checked for size and format, but that it is
//! the book is the branch's word. This lists what each destination holds of
//! a work with the branch and the person each copy came from, so an Owner
//! or Administrator can tell whose word it was (`docs/adr/copy-sources.md`).

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::{CopySupplier, LibraryError, LibraryStore, StoredCopy};
use serde::Serialize;

use crate::api::AppState;
use crate::http_error::ErrorMessage;

/// An error answer: a status and JSON body, or the session-check refusal.
type CopiesError = axum::response::ErrorResponse;

/// The copies the destinations hold of a work.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct WorkCopiesJson {
    /// The work.
    #[schema(example = "6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b")]
    work_id: String,
    /// Every stored copy, by edition, destination and format.
    copies: Vec<StoredCopyJson>,
}

/// One copy of an edition at one destination.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct StoredCopyJson {
    /// The edition it is a copy of.
    #[schema(example = "2f6d1c9b-8a7e-4d3c-9b1a-5e4f3d2c1b0a")]
    edition_id: String,
    /// The destination that holds it.
    #[schema(example = "local")]
    destination: String,
    /// Its format as `output.copies` names it; `null` for audio that is no
    /// output copy the library knows.
    #[schema(example = "m4b")]
    format: Option<String>,
    /// Its quality; `null` exactly when `format` is.
    #[schema(example = "original")]
    quality: Option<String>,
    /// The language of a copy made once per language.
    #[schema(example = "en")]
    language: Option<String>,
    /// Where its main audio file is on the destination.
    #[schema(example = "Frank Herbert/Dune/Dune.m4b")]
    storage_key: Option<String>,
    /// The store the audio was downloaded from, when known.
    #[schema(example = "audible")]
    source_store: Option<String>,
    /// Average audio bitrate in kilobits per second, once measured.
    #[schema(example = 125)]
    bitrate_kbps: Option<u32>,
    /// When the main audio file was last written (RFC 3339).
    #[schema(example = "2026-12-26T18:00:00Z")]
    written_at: Option<String>,
    /// The branch it came from, or the copy it was made from did; `null`
    /// for one this library downloaded itself.
    supplied_by: Option<CopySupplierJson>,
}

/// The branch a stored copy came from.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct CopySupplierJson {
    /// The branch.
    #[schema(example = "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c")]
    node_id: String,
    /// The branch's name; `null` when it has none, or is gone.
    #[schema(example = "Den PC")]
    branch_name: Option<String>,
    /// The person who owned the branch when it sent the copy.
    #[schema(example = 4)]
    user_id: Option<i64>,
    /// That person's name; `null` when they have none or no account now.
    #[schema(example = "Riley")]
    person_name: Option<String>,
}

/// Maps a failed read to its answer.
fn read_failed(err: &LibraryError) -> CopiesError {
    tracing::error!(error = %err, "could not read a work's stored copies");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorMessage::new("the stored copies could not be read")),
    )
        .into()
}

/// `supplier` with the names its branch and person have now.
///
/// # Errors
///
/// Returns an error when a read fails; a branch or an account that is gone
/// only has no name.
async fn named(
    library: &LibraryStore,
    supplier: &CopySupplier,
) -> Result<CopySupplierJson, LibraryError> {
    let branch_name =
        match bookclerk_control_plane::load_node_runtime(library, &supplier.node_id).await {
            Ok(runtime) => Some(runtime.body.label).filter(|label| !label.trim().is_empty()),
            Err(LibraryError::NotFound(_)) => None,
            Err(err) => return Err(err),
        };
    let person = match supplier.user_id {
        Some(user_id) => library.get_user(user_id).await?,
        None => None,
    };
    Ok(CopySupplierJson {
        node_id: supplier.node_id.clone(),
        branch_name,
        user_id: supplier.user_id,
        person_name: person.and_then(|user| {
            user.display_name
                .filter(|name| !name.trim().is_empty())
                .or(user.login_name)
        }),
    })
}

/// `stored` as the answer lists it.
fn copy_json(stored: StoredCopy, supplied_by: Option<CopySupplierJson>) -> StoredCopyJson {
    let copy = stored.copy;
    StoredCopyJson {
        edition_id: copy.edition_id,
        destination: copy.destination,
        format: copy
            .label
            .copy()
            .map(|output| output.format.as_str().to_owned()),
        quality: copy.label.copy().map(|output| output.quality.to_string()),
        language: copy.label.language().map(str::to_owned),
        storage_key: copy.storage_key,
        source_store: stored.source_store,
        bitrate_kbps: stored.bitrate_kbps,
        written_at: stored.written_at,
        supplied_by,
    }
}

/// Lists the copies the library stores of a work, and who supplied each.
///
/// Only the operator, an Owner or an Administrator may call it.
#[utoipa::path(
    get,
    path = "/api/library/works/{id}/copies",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "A work id.")),
    responses(
        (status = 200, description = "The work's stored copies.", body = WorkCopiesJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can see where stored copies came from"})),
        (status = 404, description = "No such work.", body = ErrorMessage, example = json!({"error": "work 6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b not found"})),
        (status = 500, description = "The copies could not be read.", body = ErrorMessage, example = json!({"error": "the stored copies could not be read"})),
    ),
)]
pub(crate) async fn get_work_copies(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WorkCopiesJson>, CopiesError> {
    crate::auth::library_administrator(&state, &headers, None)
        .await
        .map_err(|refusal| {
            refusal.answer(|status| {
                let message = if status == StatusCode::UNAUTHORIZED {
                    "sign in first"
                } else if status == StatusCode::INTERNAL_SERVER_ERROR {
                    "your permissions could not be read"
                } else {
                    "only an Administrator can see where stored copies came from"
                };
                (status, Json(ErrorMessage::new(message)))
            })
        })?;
    let library = state.library_snapshot().await;
    let Some(stored) = library
        .stored_copies_of_work(&id)
        .await
        .map_err(|err| read_failed(&err))?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new(format!("work {id} not found"))),
        )
            .into());
    };
    let mut names: HashMap<CopySupplier, CopySupplierJson> = HashMap::new();
    let mut copies = Vec::with_capacity(stored.len());
    for copy in stored {
        let supplied_by = match &copy.supplier {
            None => None,
            Some(supplier) => Some(match names.get(supplier) {
                Some(known) => known.clone(),
                None => {
                    let read = named(&library, supplier)
                        .await
                        .map_err(|err| read_failed(&err))?;
                    names.insert(supplier.clone(), read.clone());
                    read
                }
            }),
        };
        copies.push(copy_json(copy, supplied_by));
    }
    Ok(Json(WorkCopiesJson {
        work_id: id,
        copies,
    }))
}
