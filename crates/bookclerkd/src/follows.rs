//! Follows: the routes that follow a series, author or narrator, a
//! series' "keep wishing", and the `follow_check` job that notifies about
//! new titles and keeps those wishes current.
//!
//! A follow is the caller's own, keyed by their Discover subject. Each
//! change publishes `follow_changed`, which refreshes the follower's
//! Discover. A catalog fill that listed something, and every follow
//! change, queue one `follow_check` for the library: it reads every
//! follow, finds the titles the library first knew since that follow's
//! last check, sends the follower one notification for them (when they
//! asked for it), wishes for the new entries of a series followed on a
//! track, and moves the follow's check time on. See
//! `docs/internals/discovery.md`, *Follows*.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::notifications::{NewNotification, FOLLOW_NEW_TITLE_NOTIFICATION_TYPE};
use bookclerk_library::{
    DiscoverSubject, EnqueueJobSpec, Follow, FollowChoice, FollowKind, FollowRow, FollowSet,
    JobKind, JobPayload, JobState, JobTrigger, LibraryError, LibraryStore, WorkFacet,
};
use bookclerk_plugin_abi::{NotificationAlertAction, NotificationAudience, NotificationSeverity};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};

/// How long a check queued by a follow or a fill waits, so a burst folds
/// into one pass.
pub(crate) const CHECK_DEBOUNCE: Duration = Duration::from_secs(60);

/// Follows read at a time by the check.
const CHECK_PAGE: u64 = 200;

/// Most wishes one series follow makes at once: a long series is wished
/// for over several checks.
const MAX_TRACK_WISHES: usize = 100;

/// Most titles one notification names; the rest are counted.
const MAX_TITLES_NAMED: usize = 5;

/// How often the waiter for a running check looks whether it ended.
const RECHECK_POLL: Duration = Duration::from_secs(15);

/// Most looks before the waiter queues a check anyway (one hour).
const RECHECK_MAX_POLLS: u32 = 240;

/// Set while a waiter for a running check exists, so a burst of changes
/// starts one.
static RECHECK_WAITING: AtomicBool = AtomicBool::new(false);

/// The caller's follows.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct FollowsJson {
    /// Everything the caller follows, series first, then authors, then
    /// narrators, each by name.
    follows: Vec<Follow>,
}

/// How to follow.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub(crate) struct FollowBody {
    /// Whether a new title sends a notification (to the inbox, and to the
    /// addresses the caller chose for new titles). On unless false.
    #[serde(default = "default_notify")]
    #[schema(example = true)]
    notify: bool,
    /// For a series: keep wishing for every entry in this recording track
    /// (a key from the series page's `tracks`). Ignored for a person.
    #[serde(default)]
    #[schema(example = "narration:full:en")]
    wish_track: Option<String>,
}

/// `notify` when the body leaves it out: on.
fn default_notify() -> bool {
    true
}

/// Which track to keep wishing in.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub(crate) struct SeriesWishBody {
    /// A key from the series page's `tracks`; the page's default track
    /// when absent.
    #[serde(default)]
    #[schema(example = "narration:full:en")]
    track: Option<String>,
}

/// A follow made, with what it wished for at once.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct SeriesWishJson {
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

/// Lists what the caller follows.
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
    let follows = library
        .list_follows(&subject)
        .await
        .map_err(|e| failed(ROUTE, &e))?;
    Ok(Json(FollowsJson { follows }))
}

/// True when the caller's scope hides the series or person by name.
async fn hidden_by_scope(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    kind: FollowKind,
    name: &str,
    route: &str,
) -> Result<bool, Response> {
    let scope = crate::library_works::caller_scope(state, library, headers, route)
        .await
        .map_err(IntoResponse::into_response)?;
    let facet = match kind {
        FollowKind::Series => WorkFacet::Series,
        FollowKind::Author => WorkFacet::Author,
        FollowKind::Narrator => WorkFacet::Narrator,
    };
    Ok(scope.is_some_and(|s| s.hides_name(facet, name)))
}

/// Follows a series, author or narrator, or changes how.
///
/// A new follow counts only titles the library learns from now on as
/// new. With `wish_track`, a series follow also keeps wishing for every
/// entry of that track: when the follow starts wishing in it (a new
/// follow, or a changed track), the entries not held are wished for at
/// once, and every new entry as the stores list it.
#[utoipa::path(
    put,
    path = "/api/follows/{kind}/{id}",
    params(
        ("kind" = FollowKind, Path, description = "What is followed."),
        ("id" = String, Path, description = "The series' or person's id, as its page gives it."),
    ),
    request_body = FollowBody,
    responses(
        (status = 200, description = "The follow.", body = Follow),
        (status = 400, description = "The caller follows too many already.", body = ErrorMessage, example = json!({"error": "a person follows at most 500 series and people"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such series or person, or the caller's scope hides it.", body = ErrorMessage, example = json!({"error": "not found"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn put_follow(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((kind, id)): AxumPath<(FollowKind, String)>,
    Json(body): Json<FollowBody>,
) -> Result<Json<Follow>, Response> {
    const ROUTE: &str = "PUT /api/follows/{kind}/{id}";
    let (subject, identity_id) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let set = follow_checked(
        &state,
        &library,
        &headers,
        &subject,
        identity_id,
        &FollowChoice {
            kind,
            id: &id,
            notify: body.notify,
            wish_track: body.wish_track.as_deref(),
        },
        ROUTE,
    )
    .await?;
    let follow = set.follow;
    // The backlog is wished for when the follow starts wishing in a track,
    // not on every change: an entry the person stopped wishing for since
    // is not wished for again.
    let track_started = !set.existed || set.previous_wish_track != follow.wish_track;
    if let (FollowKind::Series, Some(track), true) =
        (kind, follow.wish_track.as_deref(), track_started)
    {
        if let Some(followed) = library
            .followed_works(kind, &follow.id)
            .await
            .map_err(|e| failed(ROUTE, &e))?
        {
            library
                .wish_followed_track(
                    identity_id,
                    &followed.work_ids,
                    track,
                    None,
                    MAX_TRACK_WISHES,
                )
                .await
                .map_err(|e| failed(ROUTE, &e))?;
        }
    }
    queue_check(&state, CHECK_DEBOUNCE).await;
    Ok(Json(follow))
}

/// Sets a follow after checking the caller may see what it names.
async fn follow_checked(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    subject: &DiscoverSubject,
    identity_id: Option<i64>,
    choice: &FollowChoice<'_>,
    route: &str,
) -> Result<FollowSet, Response> {
    let not_found = || error(StatusCode::NOT_FOUND, "not found");
    let Some(followed) = library
        .followed_works(choice.kind, choice.id)
        .await
        .map_err(|e| failed(route, &e))?
    else {
        return Err(not_found());
    };
    if hidden_by_scope(
        state,
        library,
        headers,
        choice.kind,
        &followed.entity.name,
        route,
    )
    .await?
    {
        return Err(not_found());
    }
    match library.set_follow(subject, identity_id, choice).await {
        Ok(Some(set)) => {
            // List the followed series or person at its stores when its
            // listing is older than a page's, so new titles show up.
            crate::catalog_fill::want_page_entities(state, library, &followed.keys).await;
            Ok(set)
        }
        Ok(None) => Err(not_found()),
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
    let (subject, _) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    match library.remove_follow(&subject, kind, &id).await {
        Ok(true) => Ok(StatusCode::NO_CONTENT),
        Ok(false) => Err(error(StatusCode::NOT_FOUND, "not following")),
        Err(e) => Err(failed(ROUTE, &e)),
    }
}

/// Wishes for a whole series, and keeps wishing.
///
/// Follows the series on one recording track (`track`, else the track the
/// series page opens on), wishes at once for its entries in that track
/// the library does not hold, and wishes for each new entry as the stores
/// list it. Wishes already open stay as they are. An existing follow keeps
/// its notification choice; a new one notifies.
#[utoipa::path(
    post,
    path = "/api/series/{id}/wish",
    params(("id" = String, Path, description = "The series' id.")),
    request_body = SeriesWishBody,
    responses(
        (status = 200, description = "The follow, and how many entries were wished for now.", body = SeriesWishJson),
        (status = 400, description = "The series has no such track, or none at all.", body = ErrorMessage, example = json!({"error": "the series has no such recording track"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 404, description = "No such series, or the caller's scope hides it.", body = ErrorMessage, example = json!({"error": "series not found"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn wish_series(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<SeriesWishBody>>,
) -> Result<Json<SeriesWishJson>, Response> {
    const ROUTE: &str = "POST /api/series/{id}/wish";
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let (subject, identity_id) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let Some(followed) = library
        .followed_works(FollowKind::Series, &id)
        .await
        .map_err(|e| failed(ROUTE, &e))?
    else {
        return Err(error(StatusCode::NOT_FOUND, "series not found"));
    };
    // Before the tracks are read, so a hidden series answers as missing
    // rather than revealing whether it has a track.
    if hidden_by_scope(
        &state,
        &library,
        &headers,
        FollowKind::Series,
        &followed.entity.name,
        ROUTE,
    )
    .await?
    {
        return Err(error(StatusCode::NOT_FOUND, "series not found"));
    }
    let groups = bookclerk_library::group_by_track(
        &library
            .work_recordings(&followed.work_ids)
            .await
            .map_err(|e| failed(ROUTE, &e))?,
    );
    let track = match body.track.as_deref() {
        Some(key) => groups.iter().find(|g| g.track.key() == key),
        None => bookclerk_library::default_track(&groups).and_then(|i| groups.get(i)),
    }
    .map(|g| g.track.key())
    .ok_or_else(|| {
        error(
            StatusCode::BAD_REQUEST,
            "the series has no such recording track",
        )
    })?;
    let notify = library
        .follow_of(&subject, FollowKind::Series, &followed.entity.id)
        .await
        .map_err(|e| failed(ROUTE, &e))?
        .is_none_or(|f| f.notify);
    let follow = follow_checked(
        &state,
        &library,
        &headers,
        &subject,
        identity_id,
        &FollowChoice {
            kind: FollowKind::Series,
            id: &followed.entity.id,
            notify,
            wish_track: Some(&track),
        },
        ROUTE,
    )
    .await?
    .follow;
    let wished = library
        .wish_followed_track(
            identity_id,
            &followed.work_ids,
            &track,
            None,
            MAX_TRACK_WISHES,
        )
        .await
        .map_err(|e| failed(ROUTE, &e))?;
    Ok(Json(SeriesWishJson { follow, wished }))
}

/// Admits the library's follow check, claimable after `delay`; a check
/// already waiting takes this one's place.
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_follow_check(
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
    .await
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
        for _ in 0..RECHECK_MAX_POLLS {
            tokio::time::sleep(RECHECK_POLL).await;
            let library = state.library_snapshot().await;
            match library.get_job(&id).await {
                Ok(Some(job)) if job.state == JobState::Running => {}
                _ => break,
            }
        }
        RECHECK_WAITING.store(false, Ordering::Release);
        if let Err(err) = enqueue_follow_check(&state, JobTrigger::Api, CHECK_DEBOUNCE).await {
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
pub(crate) async fn run_follow_check(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    let started = Utc::now();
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
            match check_one(state, &library, row, started, &mut done).await {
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
    Ok(format!(
        "checked {checked} follow(s), sent {notified} notification(s), made {wished} wish(es), \
         {failed} failed"
    ))
}

/// Checks one follow: wishes for its series track's new entries, then
/// notifies about its new titles since its last check, then moves its
/// check time to `started`. A failed wish so leaves the follow neither
/// notified nor moved on, and the next check retries both without
/// notifying twice.
///
/// A follow whose series or person another row already stood for in
/// this run (`done`) only has its time moved.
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
    row: &FollowRow,
    started: chrono::DateTime<Utc>,
    done: &mut BTreeSet<(String, FollowKind, String)>,
) -> anyhow::Result<(bool, usize)> {
    let Some(followed) = library.followed_works(row.kind, &row.entity_id).await? else {
        return Ok((false, 0));
    };
    if !done.insert((
        row.subject_key.clone(),
        row.kind,
        followed.entity.id.clone(),
    )) {
        library.mark_follow_seen(row, started).await?;
        return Ok((false, 0));
    }
    let known_since = library
        .works_known_after(&followed.work_ids, row.seen_at)
        .await?;
    let new: Vec<String> = if known_since.is_empty() {
        Vec::new()
    } else {
        let ids: Vec<String> = known_since.iter().cloned().collect();
        let held = library.held_works(&ids).await?;
        followed
            .work_ids
            .iter()
            .filter(|w| known_since.contains(*w) && !held.contains(*w))
            .cloned()
            .collect()
    };
    let mut made = 0usize;
    if let Some(track) = row.wish_track.as_deref() {
        // Only the new entries: the route wished for the backlog, and an
        // entry the person stopped wishing for is not wished for again.
        if !new.is_empty() {
            let only: BTreeSet<String> = new.iter().cloned().collect();
            made = library
                .wish_followed_track(
                    row.identity_id,
                    &followed.work_ids,
                    track,
                    Some(&only),
                    MAX_TRACK_WISHES,
                )
                .await?;
        }
    }
    let mut sent = false;
    if row.notify && !new.is_empty() {
        if let Some(DiscoverSubject::User(user_id)) = DiscoverSubject::parse(&row.subject_key) {
            sent = notify_new_titles(state, library, user_id, row.kind, &followed, &new).await;
        }
    }
    library.mark_follow_seen(row, started).await?;
    Ok((sent, made))
}

/// Sends one patron notification naming a follow's new titles. Best
/// effort: a failure is logged.
///
/// # Returns
///
/// True when it was accepted.
async fn notify_new_titles(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    kind: FollowKind,
    followed: &bookclerk_library::FollowedWorks,
    new: &[String],
) -> bool {
    let titles: Vec<String> = match library.works_by_ids(new).await {
        Ok(found) => new
            .iter()
            .filter_map(|id| found.get(id).map(|w| w.title.clone()))
            .collect(),
        Err(err) => {
            warn!(error = %err, "follow check: titles could not be read");
            return false;
        }
    };
    let Some(first) = titles.first() else {
        return false;
    };
    let name = &followed.entity.name;
    let title = match titles.len() {
        1 => format!("New from {name}: {first}"),
        n => format!("{n} new titles from {name}"),
    };
    let mut text = titles
        .iter()
        .take(MAX_TITLES_NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if titles.len() > MAX_TITLES_NAMED {
        text.push_str(&format!("\nand {} more", titles.len() - MAX_TITLES_NAMED));
    }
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
    match library.route_notification(&notification, limits).await {
        Ok(_) => true,
        Err(err) => {
            warn!(error = %err, user_id, "follow check: a notification was refused");
            false
        }
    }
}

#[cfg(test)]
#[path = "follows_tests.rs"]
mod tests;
