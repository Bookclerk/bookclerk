//! Follows: the routes that follow a series, author or narrator, a
//! series' "keep wishing", and the `follow_check` job that notifies about
//! new titles and keeps those wishes current.
//!
//! A follow is the caller's own, keyed by their Discover subject. Each
//! change publishes a follow event, which refreshes the follower's
//! Discover. A catalog fill that listed something, and every follow
//! change, queue one `follow_check` for the library: it reads every
//! follow, finds the titles the library first knew since that follow's
//! last check, sends the follower one notification for them (when they
//! asked for it), wishes for the new entries of a series followed on a
//! track (and for those a follow route left when it failed), and moves the
//! follow's check time on. See `docs/internals/discovery.md`, *Follows*.
//!
//! A person whose state follows them to other libraries
//! (`docs/adr/person-state.md`) hears of a title once: their follows wait
//! [`NOTICE_WAIT`] for a new title, so another library that learned of it
//! too has time to say it sent the notice, and skip a title such a
//! notified record names.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::notifications::{NewNotification, FOLLOW_NEW_TITLE_NOTIFICATION_TYPE};
use bookclerk_library::{
    DiscoverSubject, EnqueueJobSpec, Follow, FollowChoice, FollowEntityId, FollowKind,
    FollowRequest, FollowRow, FollowSeen, FollowSet, FollowedWorks, JobKind, JobPayload, JobState,
    JobTrigger, LibraryError, LibraryStore, SeriesWishRequest, TrackGroup, WorkFacet, WorkScope,
};
use bookclerk_plugin_abi::{
    NotificationAlertAction, NotificationAudience, NotificationSeverity,
    MAX_NOTIFICATION_TEXT_BYTES, MAX_NOTIFICATION_TITLE_BYTES,
};
use chrono::{SubsecRound as _, Utc};
use serde::Serialize;
use tracing::warn;

use crate::api::AppState;
use crate::entity_pages::scoped_works;
use crate::http_error::ErrorMessage;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};
use crate::library_works::{caller_scope, WorksError};

/// How long a check queued by a follow or a fill waits, so a burst folds
/// into one pass.
#[doc(hidden)]
pub const CHECK_DEBOUNCE: Duration = Duration::from_secs(60);

/// Follows read at a time by the check.
const CHECK_PAGE: u64 = 200;

/// Most backlog entries a route wishes for at once when a series follow
/// starts wishing in a track; the check wishes for every new entry.
const MAX_TRACK_WISHES: usize = 100;

/// Most titles one notification names; the rest are counted.
const MAX_TITLES_NAMED: usize = 5;

/// How long a follow of a person linked to other libraries waits for a
/// new title before naming it, so a notice another of their libraries
/// sent for it meanwhile can arrive and the person hears of it once.
#[doc(hidden)]
pub const NOTICE_WAIT: Duration = Duration::from_secs(600);

/// How often the waiter for a running check looks whether it ended.
const RECHECK_POLL: Duration = Duration::from_secs(15);

/// Set while a waiter for a running check exists, so a burst of changes
/// starts one.
static RECHECK_WAITING: AtomicBool = AtomicBool::new(false);

/// The caller's follows.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct FollowsJson {
    /// Everything the caller follows, series first, then authors, then
    /// narrators, each by name.
    follows: Vec<Follow>,
}

/// A follow made, with what it wished for at once.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SeriesWishJson {
    /// The follow, which keeps wishing for new entries.
    follow: Follow,
    /// Entries wished for now that the caller did not wish for before.
    #[schema(example = 3)]
    wished: usize,
}

/// A JSON error answer.
fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(ErrorMessage::new(message))).into_response()
}

/// The followed series' or person's id from a path; `missing` (404) for
/// text no id can be, as for an id the library does not know.
fn entity_id(raw: &str, missing: &str) -> Result<FollowEntityId, Response> {
    FollowEntityId::parse(raw).ok_or_else(|| error(StatusCode::NOT_FOUND, missing))
}

/// A failed library read or write, logged.
fn failed(route: &str, err: &LibraryError) -> Response {
    tracing::error!(error = %err, route, "follows: library call failed");
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the library could not be read",
    )
}

/// The caller's Discover subject and the portal identity they wish as.
async fn caller(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(DiscoverSubject, Option<i64>), Response> {
    let (key, identity_id) = crate::auth::prefs_subject_for_caller(state, headers)
        .await
        .map_err(|refusal| {
            refusal.answer(|status| {
                (
                    status,
                    Json(ErrorMessage::new(
                        status.canonical_reason().unwrap_or("refused"),
                    )),
                )
            })
        })?;
    let subject = crate::auth::discover_subject(&key)
        .map_err(|refusal| refusal.answer(|status| error(status, "no such subject")))?;
    Ok((subject, identity_id))
}

/// The scope facet that hides a followed series or person by name.
fn facet(kind: FollowKind) -> WorkFacet {
    match kind {
        FollowKind::Series => WorkFacet::Series,
        FollowKind::Author => WorkFacet::Author,
        FollowKind::Narrator => WorkFacet::Narrator,
    }
}

/// Lists what the caller follows.
///
/// A follow whose series or person the caller's scope now hides by name
/// is left out, as its page is; it can still be removed.
#[utoipa::path(
    get,
    path = "/api/follows",
    responses(
        (status = 200, description = "The caller's follows.", body = FollowsJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn list_follows(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<FollowsJson>, Response> {
    const ROUTE: &str = "GET /api/follows";
    let (subject, _) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE)
        .await
        .map_err(IntoResponse::into_response)?;
    let mut follows = library
        .list_follows(&subject)
        .await
        .map_err(|e| failed(ROUTE, &e))?;
    if let Some(scope) = scope {
        follows.retain(|f| !scope.hides_name(facet(f.kind), &f.name));
    }
    Ok(Json(FollowsJson { follows }))
}

/// A followed series or person the caller may see, with what their scope
/// admits of it.
struct Visible {
    /// The series or person and its works.
    followed: FollowedWorks,
    /// The caller's scope; `None` when nothing is hidden from them.
    scope: Option<WorkScope>,
}

/// The works among `work_ids` that `scope` admits, in their order, judged
/// as a page judges them ([`scoped_works`]); all of them without a scope.
///
/// # Errors
///
/// The page's error answer when the library cannot be read.
pub(crate) async fn admitted(
    state: &AppState,
    library: &LibraryStore,
    work_ids: &[String],
    track: Option<&TrackGroup>,
    scope: Option<&WorkScope>,
    route: &str,
) -> Result<Vec<String>, WorksError> {
    let in_track = |w: &&String| track.is_none_or(|g| g.works.contains_key(*w));
    let Some(scope) = scope else {
        let mut seen = BTreeSet::new();
        return Ok(work_ids
            .iter()
            .filter(in_track)
            .filter(|w| seen.insert(w.as_str()))
            .cloned()
            .collect());
    };
    Ok(
        scoped_works(state, library, work_ids, track, Some(scope), None, route)
            .await?
            .ids_in(work_ids),
    )
}

/// Reads the series or person a follow route names, refusing (`missing`,
/// 404) one the library does not know or the caller's scope hides: by
/// name, or every work of it, as its page refuses it.
async fn visible_followed(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    kind: FollowKind,
    id: &str,
    missing: &str,
    route: &str,
) -> Result<Visible, Response> {
    let Some(followed) = library
        .followed_works(kind, id)
        .await
        .map_err(|e| failed(route, &e))?
    else {
        return Err(error(StatusCode::NOT_FOUND, missing));
    };
    let scope = caller_scope(state, library, headers, route)
        .await
        .map_err(IntoResponse::into_response)?;
    if let Some(scope) = scope.as_ref() {
        if scope.hides_name(facet(kind), &followed.entity.name) {
            return Err(error(StatusCode::NOT_FOUND, missing));
        }
        let scoped = scoped_works(
            state,
            library,
            &followed.work_ids,
            None,
            Some(scope),
            None,
            route,
        )
        .await
        .map_err(IntoResponse::into_response)?;
        if scoped.all_hidden() {
            return Err(error(StatusCode::NOT_FOUND, missing));
        }
    }
    Ok(Visible { followed, scope })
}

/// The series track `key` names, or without one the track the series page
/// opens on, with the works of it the caller's scope admits; `None` when
/// the series has no such track the caller can see anything of.
///
/// As on the page, the default is the most held track, else the next one
/// the caller can see anything of.
async fn series_track(
    state: &AppState,
    library: &LibraryStore,
    visible: &Visible,
    key: Option<&str>,
    route: &str,
) -> Result<Option<(String, Vec<String>)>, Response> {
    let works = &visible.followed.work_ids;
    let groups = bookclerk_library::group_by_track(
        &library
            .work_recordings(works)
            .await
            .map_err(|e| failed(route, &e))?,
    );
    let order: Vec<usize> = match key {
        Some(key) => groups
            .iter()
            .position(|g| g.track.key() == key)
            .into_iter()
            .collect(),
        None => {
            let first = bookclerk_library::default_track(&groups);
            first
                .into_iter()
                .chain((0..groups.len()).filter(|i| Some(*i) != first))
                .collect()
        }
    };
    for group in order.into_iter().filter_map(|i| groups.get(i)) {
        let works = admitted(
            state,
            library,
            works,
            Some(group),
            visible.scope.as_ref(),
            route,
        )
        .await
        .map_err(IntoResponse::into_response)?;
        if !works.is_empty() {
            return Ok(Some((group.track.key(), works)));
        }
    }
    Ok(None)
}

/// The 400 for a series track that does not exist, or that the caller can
/// see nothing of.
fn no_such_track() -> Response {
    error(
        StatusCode::BAD_REQUEST,
        "the series has no such recording track",
    )
}

/// Follows a series, author or narrator, or changes how.
///
/// A new follow counts only titles the library learns from now on as
/// new. With `wish_track`, a series follow also keeps wishing for every
/// entry of that track: when the follow starts wishing in it (a new
/// follow, or a changed track), up to 100 entries not held are wished for
/// at once, and every new entry as the stores list it. Only entries the
/// caller's scope admits are wished for.
#[utoipa::path(
    put,
    path = "/api/follows/{kind}/{id}",
    params(
        ("kind" = FollowKind, Path, description = "What is followed."),
        ("id" = String, Path, description = "The series' or person's id, as its page gives it."),
    ),
    request_body = FollowRequest,
    responses(
        (status = 200, description = "The follow.", body = Follow),
        (status = 400, description = "The caller follows too many already, or the series has no such recording track (JSON); a `kind` that is not `series`, `author` or `narrator`, or a body that is not the follow object, is refused as plain text.", body = ErrorMessage, example = json!({"error": "a person follows at most 500 series and people"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such series or person, or the caller's scope hides it.", body = ErrorMessage, example = json!({"error": "not found"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn put_follow(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((kind, id)): AxumPath<(FollowKind, String)>,
    Json(body): Json<FollowRequest>,
) -> Result<Json<Follow>, Response> {
    const ROUTE: &str = "PUT /api/follows/{kind}/{id}";
    let id = entity_id(&id, "not found")?;
    let (subject, identity_id) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let visible = visible_followed(
        &state,
        &library,
        &headers,
        kind,
        id.as_str(),
        "not found",
        ROUTE,
    )
    .await?;
    // A series track must be one the series has, and the caller can see.
    let track = match (kind, body.wish_track.as_deref()) {
        (FollowKind::Series, Some(key)) => Some(
            series_track(&state, &library, &visible, Some(key), ROUTE)
                .await?
                .ok_or_else(no_such_track)?,
        ),
        _ => None,
    };
    let set = follow_checked(
        &state,
        &library,
        &subject,
        identity_id,
        &FollowChoice {
            kind,
            id: id.as_str(),
            notify: Some(body.notify),
            wish_track: track.as_ref().map(|(key, _)| key.as_str()),
        },
        &visible.followed,
        ROUTE,
    )
    .await?;
    // The backlog is wished for when the follow starts wishing in a track,
    // not on every change: an entry the person stopped wishing for since
    // is not wished for again. A pass that failed part way is still owed,
    // so asking again (or the next check) finishes it.
    let wished = match (track.as_ref(), set.backlog.as_ref()) {
        (Some((_, works)), Some(backlog)) => {
            library
                .wish_follow_backlog(identity_id, works, backlog, MAX_TRACK_WISHES)
                .await
        }
        _ => Ok(0),
    };
    // The follow is saved either way, so the check is queued either way.
    queue_check(&state, CHECK_DEBOUNCE).await;
    wished.map_err(|e| failed(ROUTE, &e))?;
    Ok(Json(set.follow))
}

/// Sets a follow the caller may see (`followed`, read by
/// [`visible_followed`]).
async fn follow_checked(
    state: &AppState,
    library: &LibraryStore,
    subject: &DiscoverSubject,
    identity_id: Option<i64>,
    choice: &FollowChoice<'_>,
    followed: &FollowedWorks,
    route: &str,
) -> Result<FollowSet, Response> {
    match library
        .set_follow(
            subject,
            identity_id,
            choice,
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
    {
        Ok(Some(set)) => {
            // List the followed series or person at its stores when its
            // listing is older than a page's, so new titles show up.
            crate::catalog_fill::want_page_entities(state, library, &followed.keys).await;
            Ok(set)
        }
        Ok(None) => Err(error(StatusCode::NOT_FOUND, "not found")),
        Err(LibraryError::Invalid(message)) => Err(error(StatusCode::BAD_REQUEST, &message)),
        Err(e) => Err(failed(route, &e)),
    }
}

/// Stops following a series, author or narrator.
#[utoipa::path(
    delete,
    path = "/api/follows/{kind}/{id}",
    params(
        ("kind" = FollowKind, Path, description = "What is followed."),
        ("id" = String, Path, description = "The series' or person's id."),
    ),
    responses(
        (status = 204, description = "The follow is gone."),
        (status = 400, description = "A `kind` that is not `series`, `author` or `narrator`, refused as plain text.", body = String, content_type = "text/plain", example = json!("Invalid URL: unknown variant `editor`, expected one of `series`, `author`, `narrator`")),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "The caller does not follow it.", body = ErrorMessage, example = json!({"error": "not following"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn delete_follow(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((kind, id)): AxumPath<(FollowKind, String)>,
) -> Result<StatusCode, Response> {
    const ROUTE: &str = "DELETE /api/follows/{kind}/{id}";
    let id = entity_id(&id, "not following")?;
    let (subject, _) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    match library
        .remove_follow(
            &subject,
            kind,
            id.as_str(),
            bookclerk_library::ChangeOrigin::Patron,
        )
        .await
    {
        Ok(true) => Ok(StatusCode::NO_CONTENT),
        Ok(false) => Err(error(StatusCode::NOT_FOUND, "not following")),
        Err(e) => Err(failed(ROUTE, &e)),
    }
}

/// Wishes for a whole series, and keeps wishing.
///
/// Follows the series on one recording track (`track`, else the track the
/// series page opens on), wishes at once for up to 100 of its entries in
/// that track the library does not hold, and wishes for each new entry as
/// the stores list it. Only entries the caller's scope admits are wished
/// for, and wishes already open stay as they are, so asking again wishes
/// for the next ones. An existing follow keeps its notification choice; a
/// new one notifies.
#[utoipa::path(
    post,
    path = "/api/series/{id}/wish",
    params(("id" = String, Path, description = "The series' id.")),
    request_body(content = Option<SeriesWishRequest>, description = "The track to wish in; leave the body out for the track the series page opens on."),
    responses(
        (status = 200, description = "The follow, and how many entries were wished for now.", body = SeriesWishJson),
        (status = 400, description = "The series has no such track, or none at all; or the caller follows too many already (remove a follow first).", body = ErrorMessage, example = json!({"error": "the series has no such recording track"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such series, or the caller's scope hides it.", body = ErrorMessage, example = json!({"error": "series not found"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn wish_series(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Option<SeriesWishRequest>>>,
) -> Result<Json<SeriesWishJson>, Response> {
    const ROUTE: &str = "POST /api/series/{id}/wish";
    let id = entity_id(&id, "series not found")?;
    let body = body.and_then(|Json(b)| b).unwrap_or_default();
    let (subject, identity_id) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    // Before the tracks are read, so a hidden series answers as missing
    // rather than revealing whether it has a track.
    let visible = visible_followed(
        &state,
        &library,
        &headers,
        FollowKind::Series,
        id.as_str(),
        "series not found",
        ROUTE,
    )
    .await?;
    let (track, works) = series_track(&state, &library, &visible, body.track.as_deref(), ROUTE)
        .await?
        .ok_or_else(no_such_track)?;
    let set = follow_checked(
        &state,
        &library,
        &subject,
        identity_id,
        &FollowChoice {
            kind: FollowKind::Series,
            id: &visible.followed.entity.id,
            notify: None,
            wish_track: Some(&track),
        },
        &visible.followed,
        ROUTE,
    )
    .await?;
    // Every entry, also one the person dropped: they asked for the series.
    let wished = library
        .wish_whole_series(
            identity_id,
            &works,
            &track,
            set.backlog.as_ref(),
            MAX_TRACK_WISHES,
        )
        .await;
    queue_check(&state, CHECK_DEBOUNCE).await;
    let wished = wished.map_err(|e| failed(ROUTE, &e))?;
    Ok(Json(SeriesWishJson {
        follow: set.follow,
        wished,
    }))
}

/// Admits the library's follow check, claimable after `delay`; a check
/// already waiting takes this one's place, brought forward when it was due
/// later (a young title's delayed check must not hold back a follow
/// change's prompt one).
///
/// # Errors
///
/// Returns the admission error.
#[doc(hidden)]
pub async fn enqueue_follow_check(
    state: &AppState,
    trigger: JobTrigger,
    delay: Duration,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    let run_after = (!delay.is_zero())
        .then(|| chrono::Duration::from_std(delay).ok())
        .flatten()
        .map(|d| Utc::now() + d);
    let admitted = admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::FollowCheck,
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
    .await?;
    if let AdmitJob::Duplicate(id) = &admitted {
        // Best effort: a failed move leaves the waiting check at its own
        // time, which still runs this one's work.
        let due = run_after.unwrap_or_else(Utc::now);
        if let Err(err) = state
            .library_snapshot()
            .await
            .advance_pending_job(id, due)
            .await
        {
            warn!(error = %err, "a waiting follow check could not be brought forward");
        }
    }
    Ok(admitted)
}

/// Queues a check after a follow changed or a fill listed titles. Best
/// effort: the next trigger covers a failed admission.
///
/// A check already running may have read the follows before this change,
/// and a new one folds into it, so one waiter queues another check once
/// that one ends.
pub(crate) async fn queue_check(state: &Arc<AppState>, delay: Duration) {
    let id = match enqueue_follow_check(state, JobTrigger::Api, delay).await {
        Ok(AdmitJob::Duplicate(id)) => id,
        Ok(AdmitJob::Created(_) | AdmitJob::QueueFull) => return,
        Err(err) => {
            warn!(error = %err, "a follow check could not be queued");
            return;
        }
    };
    if check_waiting(state, &id).await || RECHECK_WAITING.swap(true, Ordering::AcqRel) {
        return;
    }
    let state = Arc::clone(state);
    bookclerk_config::task::spawn(async move {
        // Wait as long as the check runs: queueing while it still runs
        // would be refused as a duplicate and leave the change unchecked.
        // A check whose lease lapsed died; whoever reclaims it runs the
        // whole check again, which reads this change too.
        loop {
            tokio::time::sleep(RECHECK_POLL).await;
            let library = state.library_snapshot().await;
            // A failed read is no sign the check ended: look again.
            match library.get_job(&id).await {
                Ok(Some(job))
                    if job.state == JobState::Running
                        && job.lease_expires_at.is_none_or(|at| at > Utc::now()) => {}
                Err(err) => warn!(error = %err, "the running follow check could not be read"),
                Ok(_) => break,
            }
        }
        RECHECK_WAITING.store(false, Ordering::Release);
        if let Err(err) = enqueue_follow_check(&state, JobTrigger::Api, delay).await {
            warn!(error = %err, "a follow check could not be queued after a running one");
        }
    });
}

/// True when the check `id` has not started, so it reads every change
/// made so far; false when it runs, ended, or cannot be read.
async fn check_waiting(state: &AppState, id: &str) -> bool {
    let library = state.library_snapshot().await;
    matches!(library.get_job(id).await, Ok(Some(job)) if job.state == JobState::Pending)
}

/// Runs a `follow_check` job over every follow.
///
/// # Errors
///
/// Returns the library error, or a cancellation.
#[doc(hidden)]
pub async fn run_follow_check(
    state: &Arc<AppState>,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    run_follow_check_at(state, ctx, Utc::now()).await
}

/// [`run_follow_check`] as if it started at `now`.
///
/// # Errors
///
/// Returns the library error, or a cancellation.
#[doc(hidden)]
pub async fn run_follow_check_at(
    state: &Arc<AppState>,
    ctx: Option<&JobExecCtx>,
    now: chrono::DateTime<Utc>,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    // Stored seen times keep microseconds, so the bound does too: a work
    // known within the same microsecond is not new again next time.
    let started = now.trunc_subsecs(6);
    let mut pass = Pass {
        started,
        linked: BTreeMap::new(),
        young: false,
    };
    let (mut checked, mut notified, mut wished, mut failed) = (0usize, 0usize, 0usize, 0usize);
    // Follows a merge made one, checked once.
    let mut done: BTreeSet<(String, FollowKind, String)> = BTreeSet::new();
    let mut after: Option<(String, String, String)> = None;
    loop {
        let page = library.follows_page(after.as_ref(), CHECK_PAGE).await?;
        let Some(last) = page.last() else {
            break;
        };
        after = Some((
            last.subject_key.clone(),
            last.kind.as_str().to_string(),
            last.entity_id.clone(),
        ));
        for row in &page {
            if job_cancelled(ctx, &library).await {
                anyhow::bail!("follow check cancelled after {checked} follow(s)");
            }
            // One follow that cannot be checked does not stop the rest; it
            // keeps its seen time, so the next check retries it.
            match check_one(state, &library, row, &mut pass, &mut done).await {
                Ok((sent, made)) => {
                    notified += usize::from(sent);
                    wished += made;
                    checked += 1;
                }
                Err(err) => {
                    warn!(
                        subject = %row.subject_key,
                        kind = row.kind.as_str(),
                        id = %row.entity_id,
                        error = %err,
                        "follow check: a follow could not be checked"
                    );
                    failed += 1;
                }
            }
        }
        if u64::try_from(page.len()).unwrap_or(u64::MAX) < CHECK_PAGE {
            break;
        }
    }
    // Titles left to wait are checked once their wait is over.
    if pass.young {
        queue_check(state, NOTICE_WAIT).await;
    }
    let summary = format!(
        "checked {checked} follow(s), sent {notified} notification(s), made {wished} wish(es), \
         {failed} failed"
    );
    // A follow that failed kept its seen time; failing the job retries it
    // after a backoff, and the follows checked already are not new again.
    if failed > 0 {
        anyhow::bail!(summary);
    }
    Ok(summary)
}

/// What one check run knows across its follows.
struct Pass {
    /// When the run started: titles first known after it are left to the
    /// next run.
    started: chrono::DateTime<Utc>,
    /// Whether each local user read so far exchanges state over a link.
    linked: BTreeMap<i64, bool>,
    /// Set when a follow left titles to wait out [`NOTICE_WAIT`].
    young: bool,
}

impl Pass {
    /// The newest first-known time a follow of `subject_key` takes up this
    /// run: the run's start, or [`NOTICE_WAIT`] before it for a person
    /// linked to other libraries. The first time a linked person is seen,
    /// the records waiting for them are applied, so a notice another
    /// library sent for a work this one only now knows is in place.
    ///
    /// # Errors
    ///
    /// Returns the library error.
    async fn until(
        &mut self,
        library: &LibraryStore,
        subject_key: &str,
    ) -> anyhow::Result<chrono::DateTime<Utc>> {
        let Some(DiscoverSubject::User(user_id)) = DiscoverSubject::parse(subject_key) else {
            return Ok(self.started);
        };
        let linked = match self.linked.get(&user_id) {
            Some(linked) => *linked,
            None => {
                let linked = library.person_has_links(user_id).await?;
                if linked {
                    // Best effort: a record that cannot land yet waits for
                    // the next pass, as on any other pass.
                    if let Err(err) = library.apply_pending_person_records(Some(user_id)).await {
                        warn!(error = %err, user_id, "follow check: waiting records not applied");
                    }
                }
                self.linked.insert(user_id, linked);
                linked
            }
        };
        if !linked {
            return Ok(self.started);
        }
        let wait =
            chrono::Duration::from_std(NOTICE_WAIT).unwrap_or_else(|_| chrono::Duration::zero());
        Ok(self.started - wait)
    }
}

/// Checks one follow: wishes for what a follow route left of its backlog
/// and for its series track's new entries, then notifies about its new
/// titles since its last check, then moves its check time to the run's
/// start ([`NOTICE_WAIT`] before it for a person linked to other
/// libraries). Titles first known after that are left to the next check.
/// The notification and the move are one write, so a title is never named
/// twice. A failed wish or notification so leaves the follow
/// not moved on, and the next check retries it; a wish made already is
/// not made twice.
///
/// The follow is read afresh first, so one removed since the page was
/// read sends nothing, and of follows a merge made one the oldest (the
/// one the person's list shows) decides; another row of it that this run
/// reaches later (`done`) only has its time moved. Only titles the
/// follower's scope admits are wished for or named.
///
/// # Returns
///
/// Whether a notification was sent, and how many wishes were made.
///
/// # Errors
///
/// Returns the library error.
async fn check_one(
    state: &AppState,
    library: &LibraryStore,
    stored: &FollowRow,
    pass: &mut Pass,
    done: &mut BTreeSet<(String, FollowKind, String)>,
) -> anyhow::Result<(bool, usize)> {
    let started = pass.until(library, &stored.subject_key).await?;
    let Some(followed) = library
        .followed_works(stored.kind, &stored.entity_id)
        .await?
    else {
        return Ok((false, 0));
    };
    let key = (
        stored.subject_key.clone(),
        stored.kind,
        followed.entity.id.clone(),
    );
    if done.contains(&key) {
        library.mark_follow_seen(stored, started).await?;
        return Ok((false, 0));
    }
    // Done only once checked: a failed check leaves the other rows of the
    // follow unmarked too, so the retry still finds its titles new.
    if started < pass.started
        && !library
            .works_known_after(
                &followed.work_ids,
                started.max(stored.seen_at),
                pass.started,
            )
            .await?
            .is_empty()
    {
        pass.young = true;
    }
    let checked = check_followed(state, library, stored, &followed, started).await;
    if checked.is_ok() {
        done.insert(key);
    }
    checked
}

/// Checks the follow `stored` names, whose series or person is
/// `followed`; see [`check_one`].
///
/// # Errors
///
/// Returns the library error.
async fn check_followed(
    state: &AppState,
    library: &LibraryStore,
    stored: &FollowRow,
    followed: &FollowedWorks,
    started: chrono::DateTime<Utc>,
) -> anyhow::Result<(bool, usize)> {
    const ROUTE: &str = "follow_check";
    let Some(row) = library
        .effective_follow_row(&stored.subject_key, stored.kind, &followed.entity.id)
        .await?
    else {
        return Ok((false, 0));
    };
    let subject = DiscoverSubject::parse(&row.subject_key);
    let scope = match subject.as_ref() {
        Some(subject) => bookclerk_control_plane::work_scope_for_subject(library, subject).await?,
        // A key no subject parses from sees nothing new.
        None => {
            library.mark_follow_seen(&row, started).await?;
            return Ok((false, 0));
        }
    };
    if scope
        .as_ref()
        .is_some_and(|s| s.hides_name(facet(row.kind), &followed.entity.name))
    {
        library.mark_follow_seen(&row, started).await?;
        return Ok((false, 0));
    }
    let known: BTreeSet<String> = library
        .works_known_after(&followed.work_ids, row.seen_at, started)
        .await?;
    let known_since: Vec<String> = followed
        .work_ids
        .iter()
        .filter(|w| known.contains(*w))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let scope_failed = |(status, _): WorksError| {
        anyhow::anyhow!("the follower's scope could not be applied ({status})")
    };
    let mut made = 0usize;
    if let Some(backlog) = &row.backlog {
        // A follow route's wishes stopped part way: the rest is made here.
        let groups =
            bookclerk_library::group_by_track(&library.work_recordings(&followed.work_ids).await?);
        // A series with nothing in the track now still owes it.
        if let Some(group) = groups.iter().find(|g| g.track.key() == backlog.track) {
            let works = admitted(
                state,
                library,
                &followed.work_ids,
                Some(group),
                scope.as_ref(),
                ROUTE,
            )
            .await
            .map_err(scope_failed)?;
            made += library
                .wish_follow_backlog(row.identity_id, &works, backlog, MAX_TRACK_WISHES)
                .await?;
        }
    }
    if let (Some(track), false) = (row.wish_track.as_deref(), known_since.is_empty()) {
        // Only the new entries: the backlog is wished for once, and an
        // entry the person stopped wishing for is not wished for again.
        // Every new entry however many, and whatever else the library
        // holds of it: the seen time moves past them all, so one left out
        // would never be wished for, and the wish checks holdings in its
        // own track.
        let groups =
            bookclerk_library::group_by_track(&library.work_recordings(&followed.work_ids).await?);
        if let Some(group) = groups.iter().find(|g| g.track.key() == track) {
            let only: BTreeSet<String> = admitted(
                state,
                library,
                &known_since,
                Some(group),
                scope.as_ref(),
                ROUTE,
            )
            .await
            .map_err(scope_failed)?
            .into_iter()
            .collect();
            if !only.is_empty() {
                made += library
                    .wish_followed_track(
                        row.identity_id,
                        &followed.work_ids,
                        track,
                        Some(&only),
                        only.len(),
                    )
                    .await?;
            }
        }
    }
    if let (true, Some(DiscoverSubject::User(user_id))) = (row.notify, subject) {
        // The titles the library does not hold in any recording, of those
        // the follower may see.
        let new: Vec<String> = if known_since.is_empty() {
            Vec::new()
        } else {
            let visible = admitted(state, library, &known_since, None, scope.as_ref(), ROUTE)
                .await
                .map_err(scope_failed)?;
            let held = library.held_works(&visible).await?;
            // A notice another of the person's libraries sent already.
            let notified = library.notified_works(user_id, &visible).await?;
            visible
                .into_iter()
                .filter(|w| !held.contains(w) && !notified.contains(w))
                .collect()
        };
        if !new.is_empty() {
            let seen = FollowSeen {
                row: row.clone(),
                at: started,
            };
            if notify_new_titles(state, library, user_id, seen, followed, &new).await? {
                // Best effort once sent: a lost record only lets another
                // library send its own notice.
                if let Err(err) = library.record_follow_notices(user_id, &new).await {
                    warn!(error = %err, user_id, "follow check: a notice was not recorded");
                }
                return Ok((true, made));
            }
        }
    }
    library.mark_follow_seen(&row, started).await?;
    Ok((false, made))
}

/// `text` as one line a notification accepts: control and
/// [layout](bookclerk_plugin_abi::notifications::is_layout_char) characters become
/// spaces, since catalog text may carry them and the message rules refuse
/// them.
pub(crate) fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || bookclerk_plugin_abi::notifications::is_layout_char(c) {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// `text` cut to at most `max` UTF-8 bytes at a character boundary, ending
/// in an ellipsis when cut, so a long catalog title still fits the message
/// rules rather than losing the notification.
pub(crate) fn clipped(mut text: String, max: usize) -> String {
    const MORE: &str = "…";
    if text.len() <= max {
        return text;
    }
    let mut end = max.saturating_sub(MORE.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(MORE);
    text
}

/// A notification byte limit as a length.
pub(crate) fn notification_cap(limit: u32) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

/// Sends one patron notification naming a follow's new titles, and moves
/// the follow's check time (`seen`) in the same write.
///
/// # Returns
///
/// True when it was accepted; false when none of the titles could be
/// named, or the notification can never be accepted (it breaks a message
/// rule, or its patron is gone), which is logged. The check time moved only
/// when it was accepted.
///
/// # Errors
///
/// A failed read, or a refusal another try may get past, so the follow
/// keeps its seen time and the next check sends it.
async fn notify_new_titles(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    seen: FollowSeen,
    followed: &FollowedWorks,
    new: &[String],
) -> anyhow::Result<bool> {
    let kind = seen.row.kind;
    let found = library.works_by_ids(new).await?;
    let titles: Vec<String> = new
        .iter()
        .filter_map(|id| found.get(id).map(|w| w.title.clone()))
        .collect();
    let Some(first) = titles.first() else {
        return Ok(false);
    };
    let name = one_line(&followed.entity.name);
    let title = match titles.len() {
        1 => format!("New from {name}: {}", one_line(first)),
        n => format!("{n} new titles from {name}"),
    };
    let title = clipped(title, notification_cap(MAX_NOTIFICATION_TITLE_BYTES));
    let mut text = titles
        .iter()
        .take(MAX_TITLES_NAMED)
        .map(|t| one_line(t))
        .collect::<Vec<_>>()
        .join("\n");
    if titles.len() > MAX_TITLES_NAMED {
        text.push_str(&format!("\nand {} more", titles.len() - MAX_TITLES_NAMED));
    }
    let text = clipped(text, notification_cap(MAX_NOTIFICATION_TEXT_BYTES));
    let link_path = match kind {
        FollowKind::Series => format!("/series/{}", followed.entity.id),
        FollowKind::Author => format!("/authors/{}", followed.entity.id),
        FollowKind::Narrator => format!("/narrators/{}", followed.entity.id),
    };
    let notification = NewNotification {
        notification_type: FOLLOW_NEW_TITLE_NOTIFICATION_TYPE.into(),
        audience: NotificationAudience::Patron,
        severity: NotificationSeverity::Info,
        title,
        text,
        link_path: Some(link_path),
        fields: Vec::new(),
        group_key: Some(format!("follow:{}:{}", kind.as_str(), followed.entity.id)),
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: String::new(),
        patron: Some(user_id),
    };
    let limits = crate::notify_jobs::notify_queue_limits(state).await;
    match library
        .route_follow_notification(&notification, &seen, limits)
        .await
    {
        Ok(_) => Ok(true),
        Err(err @ (LibraryError::Invalid(_) | LibraryError::NotFound(_))) => {
            warn!(error = %err, user_id, "follow check: a notification was refused");
            Ok(false)
        }
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
#[path = "follows_tests.rs"]
mod tests;
