//! Visits from recommendations: the web app's report of one, a patron's
//! choices about what is kept, and the administrators' switches and totals
//! (`docs/adr/link-attribution.md`).
//!
//! - `GET` / `PUT /api/me/engagement`: what the caller allows.
//! - `POST /api/me/engagement/visits`: the caller, signed in and using the
//!   page, came to it from a message.
//! - `POST /api/me/engagement/shelf-visits`: the caller opened a book from
//!   one of their Discover shelves.
//! - `GET` / `PUT /api/engagement/settings`: what the library allows, for
//!   administrators.
//! - `GET /api/engagement/report`: totals per campaign run, for
//!   administrators. They name nobody.
//!
//! What a visit says about itself comes from the page's address, which
//! anyone can write. It only looks up what the library recorded for this
//! patron when it sent the message, and the answer is `204` whatever came
//! of it, so a made-up or repeated visit learns nothing.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bookclerk_library::engagement::{
    is_attributable, Attribution, EngagementConsent, EngagementSettings, RunTotals,
    MIN_REPORTED_PATRONS,
};
use bookclerk_library::{DiscoverSubject, LibraryError, LibraryStore};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::auth::UserCaller;
use crate::http_error::ErrorMessage;
use crate::library_works::caller_scope;

/// Most campaign runs the report lists, newest first.
const REPORT_RUNS: u64 = 100;

/// A JSON error answer.
fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(ErrorMessage::new(message))).into_response()
}

/// A 500 for a failed read or write.
fn failed(route: &'static str, err: &(impl std::fmt::Display + ?Sized)) -> Response {
    tracing::error!(error = %err, route, "engagement call failed");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the library could not be read or changed",
    )
}

/// The library user calling for themselves.
///
/// # Errors
///
/// A 403 for the operator, who is no patron.
fn patron(caller: UserCaller) -> Result<i64, Response> {
    match caller {
        UserCaller::User { user_id } => Ok(user_id),
        UserCaller::Operator => Err(refuse(
            StatusCode::FORBIDDEN,
            "this session has no library user",
        )),
    }
}

/// The library user a session or a library card is for, on a route both may
/// call (it has no [`UserCaller`]).
///
/// # Errors
///
/// The refusal when the caller cannot be identified; a 403 for one who is no
/// library user.
async fn calling_patron(state: &AppState, headers: &HeaderMap) -> Result<i64, Response> {
    let refused = |refusal: crate::auth::CallerRefusal| {
        refusal.answer(|status| {
            let message = if status == StatusCode::UNAUTHORIZED {
                "sign in first"
            } else {
                "this session has no library user"
            };
            refuse(status, message)
        })
    };
    let (key, _) = crate::auth::prefs_subject_for_caller(state, headers)
        .await
        .map_err(refused)?;
    match crate::auth::discover_subject(&key).map_err(refused)? {
        DiscoverSubject::User(user) => Ok(user),
        DiscoverSubject::Operator | DiscoverSubject::Portal(_) => Err(refuse(
            StatusCode::FORBIDDEN,
            "this session has no library user",
        )),
    }
}

/// What the caller allows the library to keep, and what the library offers.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct MyEngagement {
    /// Whether visits from messages and shelves are recorded, with what
    /// followed: a wish, the book arriving, listening to it.
    #[schema(example = false)]
    visits: bool,
    /// Whether those visits count a little toward the caller's suggestions.
    #[schema(example = false)]
    taste: bool,
    /// Whether messages to the caller's email addresses carry the open
    /// image.
    #[schema(example = false)]
    opens: bool,
    /// Whether the library records visits at all.
    #[schema(example = true)]
    visits_offered: bool,
    /// Whether the library estimates opens at all.
    #[schema(example = false)]
    opens_offered: bool,
}

/// Body of `PUT /api/me/engagement`: the caller's whole choice.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MyEngagementBody {
    /// Record visits. `false` also deletes every visit recorded about the
    /// caller.
    #[schema(example = true)]
    visits: bool,
    /// Let visits count toward the caller's suggestions; saved as `false`
    /// without `visits`.
    #[schema(example = false)]
    taste: bool,
    /// Carry the open image in email to the caller.
    #[schema(example = false)]
    opens: bool,
}

/// What the caller allows, as the page shows it.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn my_engagement(library: &LibraryStore, user: i64) -> Result<Json<MyEngagement>, Response> {
    let route = "/api/me/engagement";
    let consent = library
        .engagement_consent(user)
        .await
        .map_err(|err| failed(route, &err))?;
    let offered = library
        .engagement_settings()
        .await
        .map_err(|err| failed(route, &err))?;
    Ok(Json(MyEngagement {
        visits: consent.visits,
        taste: consent.taste,
        opens: consent.opens,
        visits_offered: offered.visits,
        opens_offered: offered.opens,
    }))
}

/// Shows what the caller allows the library to keep about what its
/// recommendations led to. Everything is off until they turn it on.
#[utoipa::path(
    get,
    path = "/api/me/engagement",
    security(("portalSession" = []), ("operatorSession" = [])),
    responses(
        (status = 200, description = "The caller's choices.", body = MyEngagement),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
pub(crate) async fn get_my_engagement(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
) -> Result<Json<MyEngagement>, Response> {
    let user = patron(caller)?;
    my_engagement(&state.library_snapshot().await, user).await
}

/// Saves what the caller allows. Turning visits off deletes what was
/// recorded about them at once; only totals, which name nobody, stay.
///
/// An operator acting as a patron is refused: only the patron can agree.
#[utoipa::path(
    put,
    path = "/api/me/engagement",
    security(("portalSession" = [])),
    request_body = MyEngagementBody,
    responses(
        (status = 200, description = "The choices as saved.", body = MyEngagement),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session has no library user, or is an operator acting as one.", body = ErrorMessage, example = json!({"error": "only the patron can choose this"})),
        (status = 500, description = "The choice could not be saved.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
pub(crate) async fn put_my_engagement(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    headers: HeaderMap,
    Json(body): Json<MyEngagementBody>,
) -> Result<Json<MyEngagement>, Response> {
    let route = "/api/me/engagement";
    let user = patron(caller)?;
    let _permit = crate::jobs::admission_permit(&state)
        .await
        .map_err(|err| failed(route, &err))?;
    let library = state.library_snapshot().await;
    if !crate::auth::is_themselves(&library, &headers).await {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "only the patron can choose this",
        ));
    }
    library
        .set_engagement_consent(
            user,
            EngagementConsent {
                visits: body.visits,
                taste: body.taste,
                opens: body.opens,
            },
        )
        .await
        .map_err(|err| failed(route, &err))?;
    my_engagement(&library, user).await
}

/// Body of `POST /api/me/engagement/visits`: what the page's address said
/// about the message it was opened from.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct VisitBody {
    /// `utm_campaign`.
    #[schema(example = "follow_new_title", max_length = 64)]
    campaign: String,
    /// `utm_id`.
    #[schema(example = "2026-w52", max_length = 64)]
    run: String,
    /// `utm_content`.
    #[schema(
        example = "book-7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f",
        max_length = 128
    )]
    placement: String,
    /// The path of the page the caller is on, without its query.
    #[schema(
        example = "/books/7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f",
        max_length = 512
    )]
    path: String,
}

/// Reports that the caller is using a page they opened from a message.
///
/// A web app or clerk calls it once the caller is signed in, sees the page
/// and has used it, never when the page only loads, so a link scanner or a
/// preview is not a visit. The visit is recorded when the caller allows it
/// and the library sent them a message with this campaign, run and
/// placement, leading to this page, in the last 30 days; each counts once.
/// The answer is the same whatever came of it.
#[utoipa::path(
    post,
    path = "/api/me/engagement/visits",
    security(("portalSession" = []), ("operatorSession" = [])),
    request_body = VisitBody,
    responses(
        (status = 204, description = "The report was read. Whether it was recorded is not said."),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user"})),
        (status = 500, description = "The library could not be read or changed.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
pub(crate) async fn post_visit(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<VisitBody>,
) -> Result<StatusCode, Response> {
    let route = "/api/me/engagement/visits";
    let user = calling_patron(&state, &headers).await?;
    let Some(at) = Attribution::new(&body.campaign, &body.run, &body.placement)
        .filter(|_| is_attributable(&body.path))
    else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let _permit = crate::jobs::admission_permit(&state)
        .await
        .map_err(|err| failed(route, &err))?;
    let library = state.library_snapshot().await;
    if !crate::auth::is_themselves(&library, &headers).await {
        return Ok(StatusCode::NO_CONTENT);
    }
    let works = library
        .engagement_exposed_works(user, &at)
        .await
        .map_err(|err| failed(route, &err))?;
    if !sees_any(&state, &library, &headers, route, &works).await? {
        return Ok(StatusCode::NO_CONTENT);
    }
    library
        .record_engagement_visit(user, &at, &body.path, chrono::Utc::now())
        .await
        .map_err(|err| failed(route, &err))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Whether the caller may see at least one of `works` today: what they were
/// shown may have been hidden from them since.
///
/// # Errors
///
/// The refusal when the caller cannot be identified; a 500 when the library
/// cannot be read.
async fn sees_any(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    route: &'static str,
    works: &[String],
) -> Result<bool, Response> {
    let scope = caller_scope(state, library, headers, route)
        .await
        .map_err(IntoResponse::into_response)?;
    for work in works {
        if library
            .work_visible_in(work, scope.as_ref())
            .await
            .map_err(|err| failed(route, &err))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Body of `POST /api/me/engagement/shelf-visits`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShelfVisitBody {
    /// The Discover shelf's id.
    #[schema(example = "author:ursula-k-le-guin", max_length = 256)]
    shelf: String,
    /// The work the caller opened from it.
    #[schema(example = "7c1d2e3f-4a5b-4c6d-8e7f-9a0b1c2d3e4f", max_length = 64)]
    work_id: String,
}

/// Reports that the caller opened a book from one of their Discover
/// shelves.
///
/// It is recorded when the caller allows visits and their own stored
/// shelves show the book there, once a week for a kind of shelf and book.
/// Only the kind of shelf is kept. The answer is the same whatever came of
/// it.
#[utoipa::path(
    post,
    path = "/api/me/engagement/shelf-visits",
    security(("portalSession" = []), ("operatorSession" = [])),
    request_body = ShelfVisitBody,
    responses(
        (status = 204, description = "The report was read. Whether it was recorded is not said."),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user"})),
        (status = 500, description = "The library could not be read or changed.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
pub(crate) async fn post_shelf_visit(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    headers: HeaderMap,
    Json(body): Json<ShelfVisitBody>,
) -> Result<StatusCode, Response> {
    let route = "/api/me/engagement/shelf-visits";
    let user = patron(caller)?;
    let _permit = crate::jobs::admission_permit(&state)
        .await
        .map_err(|err| failed(route, &err))?;
    let library = state.library_snapshot().await;
    let settings = library
        .engagement_settings()
        .await
        .map_err(|err| failed(route, &err))?;
    let consent = library
        .engagement_consent(user)
        .await
        .map_err(|err| failed(route, &err))?;
    if !settings.visits || !consent.visits || !crate::auth::is_themselves(&library, &headers).await
    {
        return Ok(StatusCode::NO_CONTENT);
    }
    let stored =
        bookclerk_discover::stored_subject_feed_state(&library, &DiscoverSubject::User(user))
            .await
            .map_err(|err| failed(route, &err))?;
    let shown = stored.is_some_and(|stored| {
        stored.feed.shelves.iter().any(|shelf| {
            shelf.id == body.shelf
                && shelf
                    .items
                    .iter()
                    .any(|item| item.work_id.as_deref() == Some(body.work_id.as_str()))
        })
    });
    let work = [body.work_id];
    if !shown || !sees_any(&state, &library, &headers, route, &work).await? {
        return Ok(StatusCode::NO_CONTENT);
    }
    let [work_id] = work;
    let kind = body.shelf.split(':').next().unwrap_or_default();
    library
        .record_discover_visit(user, kind, &work_id, chrono::Utc::now())
        .await
        .map_err(|err| failed(route, &err))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Admits the operator, an Owner or an Administrator.
///
/// # Errors
///
/// 401 when no one is signed in, 403 for anyone else.
async fn administrator(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    crate::auth::library_administrator(state, headers, None)
        .await
        .map(|_| ())
        .map_err(|refusal| {
            refusal.answer(|status| {
                let message = if status == StatusCode::UNAUTHORIZED {
                    "sign in first"
                } else {
                    "only an Administrator can manage this"
                };
                refuse(status, message)
            })
        })
}

/// What the library allows, on top of each patron's own choice.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EngagementSettingsJson {
    /// Links in messages about books carry campaign parameters, and visits
    /// are recorded, for the patrons who allow it.
    #[schema(example = true)]
    visits: bool,
    /// Messages about books carry the open image for the patrons who allow
    /// it.
    #[schema(example = false)]
    opens: bool,
}

/// Shows whether the library records visits and estimates opens.
///
/// Access: the operator, an Owner or an Administrator.
#[utoipa::path(
    get,
    path = "/api/engagement/settings",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    responses(
        (status = 200, description = "The library's switches.", body = EngagementSettingsJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can manage this"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
pub(crate) async fn get_engagement_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<EngagementSettingsJson>, Response> {
    administrator(&state, &headers).await?;
    let settings = state
        .library_snapshot()
        .await
        .engagement_settings()
        .await
        .map_err(|err| failed("/api/engagement/settings", &err))?;
    Ok(Json(EngagementSettingsJson {
        visits: settings.visits,
        opens: settings.opens,
    }))
}

/// Turns recording visits and estimating opens on or off for the whole
/// library. Neither does anything for a patron who has not allowed it.
///
/// Access: the operator, an Owner or an Administrator.
#[utoipa::path(
    put,
    path = "/api/engagement/settings",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    request_body = EngagementSettingsJson,
    responses(
        (status = 204, description = "The switches are saved."),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can manage this"})),
        (status = 500, description = "The switches could not be saved.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
pub(crate) async fn put_engagement_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<EngagementSettingsJson>,
) -> Result<StatusCode, Response> {
    let route = "/api/engagement/settings";
    administrator(&state, &headers).await?;
    let _permit = crate::jobs::admission_permit(&state)
        .await
        .map_err(|err| failed(route, &err))?;
    let library = state.library_snapshot().await;
    library
        .set_engagement_settings(EngagementSettings {
            visits: body.visits,
            opens: body.opens,
        })
        .await
        .map_err(|err| failed(route, &err))?;
    Ok(StatusCode::NO_CONTENT)
}

/// What the visits of one run came to.
#[derive(Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct RunVisits {
    /// Confirmed visits.
    #[schema(example = 9)]
    visits: i64,
    /// Books wished for within 30 days of a visit.
    #[schema(example = 4)]
    wishes: i64,
    /// Books that came into the library within 30 days of a visit.
    #[schema(example = 3)]
    acquisitions: i64,
    /// Books a visitor started within 30 days.
    #[schema(example = 3)]
    starts: i64,
    /// Books a visitor finished within 30 days.
    #[schema(example = 1)]
    finishes: i64,
}

/// The open estimate of one run.
#[derive(Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct RunOpens {
    /// Messages sent with the open image.
    #[schema(example = 12)]
    messages: i64,
    /// Of those, how many had the image loaded. An estimate: mail apps
    /// block images or load them unread.
    #[schema(example = 7)]
    estimated: i64,
}

/// One campaign run in the report.
#[derive(Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub(crate) struct RunReport {
    /// The campaign.
    #[schema(example = "follow_new_title")]
    campaign: String,
    /// The run: an ISO week.
    #[schema(example = "2026-w52")]
    run: String,
    /// `email` or `discover`.
    #[schema(example = "email")]
    surface: String,
    /// RFC 3339 time it first counted anything.
    #[schema(example = "2026-12-21T08:00:00+00:00")]
    first_at: String,
    /// Patrons who allow visits to be recorded and were shown something.
    #[schema(example = 6)]
    patrons: i64,
    /// Places shown to them; `null` like `visits`.
    #[schema(example = 21)]
    shown: Option<i64>,
    /// What visits came to; `null` for a run with fewer than three such
    /// patrons, whose numbers would be about one person.
    visits: Option<RunVisits>,
    /// The open estimate; `null` when the image went to fewer than three
    /// patrons.
    opens: Option<RunOpens>,
}

/// The administrators' report.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct EngagementReport {
    /// Fewest patrons a run needs before its visits are shown.
    #[schema(example = 3)]
    min_patrons: i64,
    /// The newest runs, newest first.
    runs: Vec<RunReport>,
}

/// One run as the report shows it, with what would be about too few people
/// left out.
fn run_report(totals: RunTotals) -> RunReport {
    RunReport {
        surface: totals.surface.as_str().to_owned(),
        first_at: totals.first_at.to_rfc3339(),
        patrons: totals.patrons,
        shown: (totals.patrons >= MIN_REPORTED_PATRONS).then_some(totals.exposures),
        visits: (totals.patrons >= MIN_REPORTED_PATRONS).then_some(RunVisits {
            visits: totals.visits,
            wishes: totals.wishes,
            acquisitions: totals.acquisitions,
            starts: totals.starts,
            finishes: totals.finishes,
        }),
        opens: (totals.open_patrons >= MIN_REPORTED_PATRONS).then_some(RunOpens {
            messages: totals.open_images,
            estimated: totals.opens,
        }),
        campaign: totals.campaign,
        run: totals.run,
    }
}

/// Totals of what the library's recommendations led to, for each campaign
/// run. They come only from patrons who allow it and name nobody.
///
/// Access: the operator, an Owner or an Administrator.
#[utoipa::path(
    get,
    path = "/api/engagement/report",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    responses(
        (status = 200, description = "The newest campaign runs.", body = EngagementReport),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can manage this"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
pub(crate) async fn get_engagement_report(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<EngagementReport>, Response> {
    administrator(&state, &headers).await?;
    let runs = state
        .library_snapshot()
        .await
        .engagement_totals(REPORT_RUNS)
        .await
        .map_err(|err: LibraryError| failed("/api/engagement/report", &err))?;
    Ok(Json(EngagementReport {
        min_patrons: MIN_REPORTED_PATRONS,
        runs: runs.into_iter().map(run_report).collect(),
    }))
}

#[cfg(test)]
mod tests {
    use bookclerk_library::engagement::Surface;

    use super::*;

    #[test]
    fn a_run_of_few_patrons_shows_no_visits() {
        let totals = RunTotals {
            campaign: "follow_new_title".into(),
            run: "2026-w52".into(),
            surface: Surface::Email,
            first_at: chrono::Utc::now(),
            patrons: MIN_REPORTED_PATRONS - 1,
            exposures: 5,
            visits: 2,
            wishes: 1,
            acquisitions: 0,
            starts: 0,
            finishes: 0,
            open_patrons: MIN_REPORTED_PATRONS,
            open_images: 9,
            opens: 1,
        };
        let few = run_report(totals.clone());
        assert_eq!((few.visits, few.shown), (None, None));
        assert_eq!(few.opens.map(|o| o.estimated), Some(1));
        let enough = run_report(RunTotals {
            patrons: MIN_REPORTED_PATRONS,
            open_patrons: MIN_REPORTED_PATRONS - 1,
            ..totals
        });
        assert_eq!(enough.visits.map(|v| v.visits), Some(2));
        assert_eq!(enough.shown, Some(5));
        assert_eq!(enough.opens, None);
    }
}
