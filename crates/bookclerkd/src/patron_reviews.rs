//! What the library's other patrons wrote about a book, for its page.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_control_plane::patron_sharing;
use bookclerk_library::{PatronReview, PatronShare, QueueWisher};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;

/// Reviews one page returns when the caller does not say.
const DEFAULT_PAGE_SIZE: usize = 10;

/// Most reviews one page returns.
const MAX_PAGE_SIZE: usize = 50;

/// Fewest patrons whose stars are averaged: a mean of one or two would only
/// repeat what a named patron gave.
const MIN_RATERS: usize = 3;

/// Query string of `GET /api/works/{work_id}/reviews`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct PatronReviewsQuery {
    /// 1-based page; the first when left out.
    #[param(example = 1)]
    page: Option<usize>,
    /// Reviews per page, at most 50; 10 when left out.
    #[param(example = 10)]
    page_size: Option<usize>,
}

/// One patron's review, as other patrons read it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PatronReviewJson {
    /// Who wrote it: a display name, when they set one, and a picture.
    author: QueueWisher,
    /// Its headline.
    #[schema(example = "A quiet masterpiece")]
    title: Option<String>,
    /// Its text, plain.
    #[schema(example = "The narration carries every chapter.")]
    text: String,
    /// The writer's overall rating, 0.5 to 5.
    #[schema(example = 4.5)]
    rating_overall: Option<f64>,
    /// The writer's narration rating, 0.5 to 5.
    #[schema(example = 4.0)]
    rating_performance: Option<f64>,
    /// The writer's story rating, 0.5 to 5.
    #[schema(example = 5.0)]
    rating_story: Option<f64>,
    /// When the text last changed (RFC 3339).
    #[schema(example = "2026-02-03T10:15:00Z")]
    written_at: String,
}

/// The mean of the stars the reviews' writers gave. Each score is absent
/// unless at least three of them gave it.
#[derive(Debug, Default, PartialEq, Serialize, utoipa::ToSchema)]
pub(crate) struct PatronRatingJson {
    /// Mean overall rating, absent when fewer than three writers gave one.
    #[schema(example = 4.5)]
    overall: Option<f64>,
    /// Mean narration rating, absent when fewer than three writers gave one.
    #[schema(example = 4.0)]
    performance: Option<f64>,
    /// Mean story rating, absent when fewer than three writers gave one.
    #[schema(example = 5.0)]
    story: Option<f64>,
    /// How many writers `overall` averages; 0 while it is absent.
    #[schema(example = 3)]
    rating_count: usize,
    /// How many writers `performance` averages; 0 while it is absent.
    #[schema(example = 3)]
    performance_count: usize,
    /// How many writers `story` averages; 0 while it is absent.
    #[schema(example = 4)]
    story_count: usize,
}

/// `GET /api/works/{work_id}/reviews` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PatronReviewsJson {
    /// Whether the library shows patrons each other's reviews; when false,
    /// nobody's are listed.
    #[schema(example = true)]
    enabled: bool,
    /// Whether the caller shows the others theirs; when false, nobody's are
    /// listed. True for the operator, who has none.
    #[schema(example = true)]
    sharing: bool,
    /// This page's reviews, the newest first.
    reviews: Vec<PatronReviewJson>,
    /// All of the book's patron reviews but the caller's own.
    #[schema(example = 3)]
    total: usize,
    /// The stars of all of them.
    rating: PatronRatingJson,
    /// The 1-based page this is.
    #[schema(example = 1)]
    page: usize,
    /// Whether a further page has more.
    #[schema(example = false)]
    has_more: bool,
}

/// The mean of `values` and how many there were; none under
/// [`MIN_RATERS`].
fn mean(values: impl Iterator<Item = f64>) -> (Option<f64>, usize) {
    let (mut sum, mut count) = (0.0, 0usize);
    let mut divisor = 0.0;
    for value in values {
        sum += value;
        divisor += 1.0;
        count += 1;
    }
    if count < MIN_RATERS {
        return (None, 0);
    }
    (Some(sum / divisor), count)
}

/// Who may read whose reviews, as the answer says it.
#[derive(Debug, Clone, Copy)]
struct Sharing {
    /// See [`PatronReviewsJson::enabled`].
    enabled: bool,
    /// See [`PatronReviewsJson::sharing`].
    sharing: bool,
}

/// One page of `all`, with the totals of every review.
fn page_of(all: Vec<PatronReview>, query: &PatronReviewsQuery, may: Sharing) -> PatronReviewsJson {
    let size = query
        .page_size
        .unwrap_or(DEFAULT_PAGE_SIZE)
        .clamp(1, MAX_PAGE_SIZE);
    let page = query.page.unwrap_or(1).max(1);
    let start = (page - 1).saturating_mul(size);
    let total = all.len();
    let (overall, rating_count) = mean(all.iter().filter_map(|r| r.rating_overall));
    let (performance, performance_count) = mean(all.iter().filter_map(|r| r.rating_performance));
    let (story, story_count) = mean(all.iter().filter_map(|r| r.rating_story));
    PatronReviewsJson {
        enabled: may.enabled,
        sharing: may.sharing,
        reviews: all
            .into_iter()
            .skip(start)
            .take(size)
            .map(|r| PatronReviewJson {
                author: r.author,
                title: r.review.title,
                text: r.review.text,
                rating_overall: r.rating_overall,
                rating_performance: r.rating_performance,
                rating_story: r.rating_story,
                written_at: r.written_at.to_rfc3339(),
            })
            .collect(),
        total,
        rating: PatronRatingJson {
            overall,
            performance,
            story,
            rating_count,
            performance_count,
            story_count,
        },
        page,
        has_more: start.saturating_add(size) < total,
    }
}

/// Reads what the library's other patrons wrote about a book.
///
/// Only written reviews are shared, with the stars their writers gave; a
/// rating with no text, shelves, dates and tags stay private. The caller's
/// own review is in `GET /api/library/works/{id}` instead. Nobody's review
/// is listed while the library shows none (`enabled`) or the caller hides
/// theirs (`sharing`), and a patron who hides theirs is in nobody's list:
/// see `GET /api/sharing`. A work outside the caller's scope reads as one
/// nobody reviewed.
#[utoipa::path(
    get,
    path = "/api/works/{work_id}/reviews",
    params(
        ("work_id" = String, Path, description = "The work's id, as a card or a Library row gives it."),
        PatronReviewsQuery,
    ),
    responses(
        (status = 200, description = "A page of reviews and the totals of all of them.", body = PatronReviewsJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn list_patron_reviews(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(work_id): AxumPath<String>,
    Query(query): Query<PatronReviewsQuery>,
) -> Result<Json<PatronReviewsJson>, (StatusCode, Json<ErrorMessage>)> {
    const ROUTE: &str = "GET /api/works/{work_id}/reviews";
    let library = state.library_snapshot().await;
    let scope = crate::library_works::caller_scope(&state, &library, &headers, ROUTE).await?;
    let caller = crate::library_works::caller_user_id(&state, &headers).await?;
    let read_failed = |e| crate::library_works::read_failed(ROUTE, &e);
    let may = Sharing {
        enabled: patron_sharing(&library).await.map_err(read_failed)?.reviews,
        sharing: match caller {
            Some(user_id) => library
                .shares(user_id, PatronShare::Reviews)
                .await
                .map_err(read_failed)?,
            None => true,
        },
    };
    if !may.enabled || !may.sharing {
        return Ok(Json(page_of(Vec::new(), &query, may)));
    }
    let one = [work_id];
    if let Some(scope) = scope.as_ref() {
        if !crate::entity_pages::work_visible(&state, &library, &one, scope, ROUTE).await? {
            return Ok(Json(page_of(Vec::new(), &query, may)));
        }
    }
    let all = library
        .patron_reviews(&one[0], caller)
        .await
        .map_err(read_failed)?;
    let mut page = page_of(all, &query, may);
    let files = crate::profile::files_dir(&state).await;
    for review in &mut page.reviews {
        crate::api::hydrate_queue_wishers(
            std::slice::from_mut(&mut review.author),
            files.as_deref(),
            &state.covers,
        );
        review.author.drop_unshown_gravatar();
    }
    Ok(Json(page))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A review by user `id` with `stars`.
    fn review(id: i64, stars: Option<f64>) -> PatronReview {
        PatronReview {
            author: QueueWisher {
                user_id: Some(id),
                ..QueueWisher::default()
            },
            review: bookclerk_library::Review {
                title: None,
                text: format!("Review {id}"),
            },
            rating_overall: stars,
            rating_performance: None,
            rating_story: stars.filter(|s| *s > 4.0),
            written_at: chrono::DateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_page_keeps_the_order_and_counts_every_review() {
        let all = || {
            vec![
                review(1, Some(5.0)),
                review(2, None),
                review(3, Some(4.0)),
                review(4, Some(4.5)),
            ]
        };
        let may = Sharing {
            enabled: true,
            sharing: true,
        };
        let asked = |page, page_size| PatronReviewsQuery { page, page_size };
        let first = page_of(all(), &asked(None, Some(2)), may);
        assert_eq!(first.reviews.len(), 2);
        assert_eq!(first.reviews[0].text, "Review 1");
        assert_eq!((first.total, first.page, first.has_more), (4, 1, true));
        let rating = PatronRatingJson {
            overall: Some(4.5),
            performance: None,
            // Two gave more than four stars here: too few to average.
            story: None,
            rating_count: 3,
            performance_count: 0,
            story_count: 0,
        };
        assert_eq!(first.rating, rating);
        let last = page_of(all(), &asked(Some(2), Some(2)), may);
        assert_eq!(last.reviews.len(), 2);
        assert!(!last.has_more);
        assert_eq!(last.rating, rating);
        // A page past the end, or a size of nothing, is answered, not refused.
        let past = page_of(all(), &asked(Some(usize::MAX), Some(0)), may);
        assert!(past.reviews.is_empty() && !past.has_more);
        assert_eq!(
            page_of(Vec::new(), &asked(None, None), may).rating.overall,
            None
        );
        // Two patrons' stars would tell what each gave.
        let two = vec![review(1, Some(5.0)), review(3, Some(4.0))];
        let few = page_of(two, &asked(None, None), may);
        assert_eq!((few.total, few.rating), (2, PatronRatingJson::default()));
    }
}
