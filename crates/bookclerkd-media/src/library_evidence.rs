//! What a book's own files said against what the library expected, and the
//! review flag a mismatch raises (`docs/adr/audio-streams.md`,
//! decision 5).
//!
//! An acquire checks the files a store delivered, and an upload checks the
//! files a patron sent: their running time, chapters, stream languages and
//! embedded cover. A mismatch never fails either; it flags the edition
//! until an Administrator marks it reviewed. These routes are for the
//! operator, an Owner or an Administrator, like the chapter claims.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::{EntityKind, EvidenceCheck, LibraryError, MAX_REVIEW_PAGE};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;

/// An error answer: a status and JSON body.
type EvidenceError = (StatusCode, Json<ErrorMessage>);

/// One check of one source's files.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EvidenceCheckJson {
    /// The edition.
    #[schema(example = "6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b")]
    edition_id: String,
    /// `delivery` for the files a store delivered, `upload` for the files
    /// of an upload batch.
    #[schema(example = "delivery")]
    source_kind: String,
    /// Which delivery or upload batch.
    #[schema(example = "delivery-0f3a9c1d2e4b5a6978c0d1e2f3a4b5c6")]
    source_id: String,
    /// `consistent`, `inconclusive` (too little to compare) or `mismatch`.
    #[schema(example = "mismatch")]
    verdict: String,
    /// For a mismatch, what disagreed: `runtime`, `chapter_layout`,
    /// `chapter_titles`, `language` or `cover`.
    #[schema(example = json!(["runtime", "cover"]))]
    reasons: Vec<String>,
    /// When the files were checked (RFC 3339).
    #[schema(example = "2026-12-20T12:00:00Z")]
    checked_at: String,
    /// When an Administrator marked the mismatch reviewed (RFC 3339);
    /// absent while nobody has.
    #[schema(example = "2026-12-20T13:30:00Z")]
    reviewed_at: Option<String>,
    /// Whether this check flags the edition for review: a mismatch nobody
    /// has marked reviewed.
    #[schema(example = true)]
    needs_review: bool,
}

impl From<EvidenceCheck> for EvidenceCheckJson {
    fn from(check: EvidenceCheck) -> Self {
        let needs_review = check.needs_review();
        let (kind, id) = check.source.key();
        Self {
            source_kind: kind.to_owned(),
            source_id: id.to_owned(),
            edition_id: check.edition_id,
            verdict: check.verdict.as_str().to_owned(),
            reasons: check
                .reasons
                .iter()
                .map(|reason| reason.as_str().to_owned())
                .collect(),
            checked_at: check.checked_at,
            reviewed_at: check.reviewed_at,
            needs_review,
        }
    }
}

/// One cover a book's files carry.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EmbeddedCoverJson {
    /// The delivery or upload batch whose files carry it.
    #[schema(example = "delivery-0f3a9c1d2e4b5a6978c0d1e2f3a4b5c6")]
    source_id: String,
    /// SHA-256 of the picture, 64 lower-case hex characters.
    #[schema(example = "9f2c4e6a8b0d1f3e5a7c9b1d3f5e7a9c2b4d6f8e0a1c3e5b7d9f1a3c5e7b9d0f")]
    image_sha256: String,
}

/// What an edition's files said.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EditionEvidenceJson {
    /// Each checked source's latest check, oldest first.
    checks: Vec<EvidenceCheckJson>,
    /// The covers the files carry, newest first.
    embedded_covers: Vec<EmbeddedCoverJson>,
}

/// Checks that flag their edition for review.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EvidenceReviewJson {
    /// The checks, newest first.
    checks: Vec<EvidenceCheckJson>,
}

/// How many checks were marked reviewed.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EvidenceReviewedJson {
    /// Mismatches marked reviewed; 0 when the edition had none open.
    #[schema(example = 1)]
    marked: u64,
}

/// The review list's paging.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ReviewQuery {
    /// Most checks to return, 1 to 200; 50 when absent.
    limit: Option<u64>,
}

/// Refuses anyone but the operator, an Owner or an Administrator.
///
/// # Returns
///
/// The Administrator's user id; `None` for the operator.
async fn administrator(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<i64>, axum::response::ErrorResponse> {
    crate::auth::library_administrator(state, headers, None)
        .await
        .map_err(|refusal| {
            refusal
                .answer(|status| {
                    let message = if status == StatusCode::UNAUTHORIZED {
                        "sign in first"
                    } else if status == StatusCode::INTERNAL_SERVER_ERROR {
                        "your permissions could not be read"
                    } else {
                        "only an Administrator can review a book's files"
                    };
                    (status, Json(ErrorMessage::new(message)))
                })
                .into()
        })
}

/// Maps a store error: 404 for a missing edition, 500 otherwise.
fn store_failed(route: &str, err: LibraryError) -> EvidenceError {
    match err {
        LibraryError::NotFound(_) => (
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new(err.to_string())),
        ),
        other => {
            tracing::error!(error = %other, route, "library evidence call failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
        }
    }
}

/// Fails with 404 unless the edition exists.
async fn require_edition(
    library: &bookclerk_library::LibraryStore,
    route: &str,
    id: &str,
) -> Result<(), EvidenceError> {
    match library.edition_expectation(id).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(store_failed(
            route,
            LibraryError::not_found(EntityKind::Edition, id),
        )),
        Err(err) => Err(store_failed(route, err)),
    }
}

/// Lists what an edition's files said: each checked source's verdict and
/// the covers they carry.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/evidence",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "Edition id.")),
    responses(
        (status = 200, description = "The checks and embedded covers.", body = EditionEvidenceJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can review a book's files"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_edition_evidence(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> axum::response::Result<Json<EditionEvidenceJson>> {
    const ROUTE: &str = "GET /api/library/editions/{id}/evidence";
    administrator(&state, &headers).await?;
    let library = state.library_snapshot().await;
    require_edition(&library, ROUTE, &id).await?;
    let checks = library
        .evidence_checks(&id)
        .await
        .map_err(|err| store_failed(ROUTE, err))?;
    let covers = library
        .embedded_covers(&id)
        .await
        .map_err(|err| store_failed(ROUTE, err))?;
    Ok(Json(EditionEvidenceJson {
        checks: checks.into_iter().map(EvidenceCheckJson::from).collect(),
        embedded_covers: covers
            .into_iter()
            .map(|(source_id, image_sha256)| EmbeddedCoverJson {
                source_id,
                image_sha256,
            })
            .collect(),
    }))
}

/// Lists the checks that flag their edition for review: mismatches nobody
/// has marked reviewed, newest first.
#[utoipa::path(
    get,
    path = "/api/library/evidence/review",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    params(ReviewQuery),
    responses(
        (status = 200, description = "The flagged checks.", body = EvidenceReviewJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can review a book's files"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_evidence_review(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ReviewQuery>,
) -> axum::response::Result<Json<EvidenceReviewJson>> {
    const ROUTE: &str = "GET /api/library/evidence/review";
    administrator(&state, &headers).await?;
    let limit = query.limit.unwrap_or(50).clamp(1, MAX_REVIEW_PAGE);
    let library = state.library_snapshot().await;
    let checks = library
        .evidence_checks_needing_review(limit)
        .await
        .map_err(|err| store_failed(ROUTE, err))?;
    Ok(Json(EvidenceReviewJson {
        checks: checks.into_iter().map(EvidenceCheckJson::from).collect(),
    }))
}

/// Marks every open mismatch of an edition reviewed, which clears its
/// review flag until a later check finds something new.
#[utoipa::path(
    post,
    path = "/api/library/editions/{id}/evidence/reviewed",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "Edition id.")),
    responses(
        (status = 200, description = "The mismatches were marked.", body = EvidenceReviewedJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can review a book's files"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b not found"})),
        (status = 500, description = "The library could not be changed.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn post_evidence_reviewed(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> axum::response::Result<Json<EvidenceReviewedJson>> {
    const ROUTE: &str = "POST /api/library/editions/{id}/evidence/reviewed";
    let user_id = administrator(&state, &headers).await?;
    let library = state.library_snapshot().await;
    require_edition(&library, ROUTE, &id).await?;
    let marked = library
        .mark_evidence_reviewed(&id, user_id)
        .await
        .map_err(|err| store_failed(ROUTE, err))?;
    Ok(Json(EvidenceReviewedJson { marked }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::{EvidenceSource, EvidenceVerdict};

    #[test]
    fn a_check_reads_out_with_its_flag() {
        let check = EvidenceCheck {
            edition_id: "e1".into(),
            source: EvidenceSource::Upload("b1".into()),
            verdict: EvidenceVerdict::Mismatch,
            reasons: vec![bookclerk_library::MismatchReason::Cover],
            checked_at: "2026-12-20T12:00:00Z".into(),
            reviewed_at: None,
        };
        let json = EvidenceCheckJson::from(check);
        assert_eq!(json.source_kind, "upload");
        assert_eq!(json.source_id, "b1");
        assert_eq!(json.verdict, "mismatch");
        assert_eq!(json.reasons, vec!["cover"]);
        assert!(json.needs_review);
    }
}
