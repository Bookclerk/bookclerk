//! Shows people follow: adding one by its address, the follow itself, and
//! the `show_refresh` job that reads each followed show for new episodes.
//!
//! A show is read once for the whole library, however many people follow
//! it, when its own next check is due. Every episode is kept as a record; an
//! episode becomes a title of the library only when somebody wants it
//! downloaded. A new follow brings the newest three, and each later episode
//! follows as it comes out. The store decides how a show is read (a podcast
//! feed, for one) and when to look again: nothing here knows of either.
//!
//! An address may be a member's own key, so it stays sealed: it is in no
//! answer, log line or job, and only the site's name is shown. See
//! `docs/adr/followed-shows.md`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_control_plane::{
    open_store_account, work_scope_for_subject, AddShowBody, MemberControl, ScanRequester,
    ShowFollowBody,
};
use bookclerk_library::notifications::{NewNotification, FOLLOW_NEW_TITLE_NOTIFICATION_TYPE};
use bookclerk_library::{
    DiscoverSubject, EnqueueJobSpec, EpisodeDownloads, FollowedShow, JobKind, JobPayload,
    JobTrigger, LibraryError, LibraryStore, NewShow, ShowEpisode, ShowFollow, ShowFollowChoice,
    ShowProblem, ShowRead, StoredEpisode, UnheldItem, WorkScope, MAX_EPISODE_RECORD_BYTES,
};
use bookclerk_plugin_abi::{
    Episode, EpisodeKind, EpisodePage, NotificationAlertAction, NotificationAudience,
    NotificationSeverity, ScanBook, MAX_NOTIFICATION_TEXT_BYTES, MAX_NOTIFICATION_TITLE_BYTES,
};
use bookclerk_source::{ContentSource, EpisodeListError, EpisodeQuery, ShowAddress, ShowSupport};
use chrono::{DateTime, Utc};
use futures::StreamExt as _;
use serde::Serialize;
use serde_json::json;
use tracing::{debug, info, warn, Instrument as _};

use crate::api::AppState;
use crate::follows::{clipped, notification_cap, one_line, MAX_TITLES_NAMED};
use crate::http_error::ErrorMessage;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, enqueue_acquire, job_cancelled, queue_limits, AcquireAsk, AdmitJob};
use crate::library_works::{caller_scope, WorksError};

/// Marketplace a show and its episodes are recorded under; they have one
/// everywhere.
const MARKETPLACE: &str = "us";

/// Episodes a new follow downloads.
const FIRST_DOWNLOADS: u64 = 3;

/// Most episodes one reading of a show downloads or names, so a feed that
/// renames all of its episodes at once does not fill the disk.
const MAX_NEW_PER_READ: usize = 10;

/// Most pages one reading asks for. A store lists at most
/// `maxEpisodePage` (200) a page.
const MAX_PAGES: usize = 200;

/// Shows one job reads at a time.
const SHOWS_PER_READ: u64 = 20;

/// Shows read at once: mostly waiting on different sites.
const SHOWS_AT_ONCE: usize = 4;

/// Most shows one job reads; the next check continues.
const SHOWS_PER_RUN: usize = 500;

/// How often shows whose check is due are looked for.
const SHOW_CHECK: Duration = Duration::from_secs(120);

/// Shortest wait before a show is read again.
const MIN_WAIT: chrono::Duration = chrono::Duration::minutes(15);

/// Longest wait before a show is read again.
const MAX_WAIT: chrono::Duration = chrono::Duration::days(31);

/// The wait when the store leaves it to the library.
const DEFAULT_WAIT: chrono::Duration = chrono::Duration::hours(6);

/// First wait after a failed reading; it doubles with each further one.
const RETRY_WAIT: chrono::Duration = chrono::Duration::minutes(30);

/// Longest wait after failed readings.
const MAX_RETRY_WAIT: chrono::Duration = chrono::Duration::days(7);

/// The wait when a store asks to slow down and does not say for how long.
const RATE_WAIT: chrono::Duration = chrono::Duration::hours(1);

/// Longest episode or show description kept, in bytes: what a page shows,
/// not a transcript pasted into the notes.
const MAX_DESCRIPTION_BYTES: usize = 12 * 1024;

/// Longest wait for a show's first page while the caller waits.
const FIRST_READ_TIMEOUT: Duration = Duration::from_secs(45);

/// The refusal a patron who may not bring in titles gets.
const NOT_ALLOWED: &str = "this library's administrator hasn't allowed you to add shows";

/// The refusal of a feed made for one person.
const PERSONAL: &str = "this looks like a feed made for one person, such as a member's. \
    Private feeds can't be added yet";

/// A show the caller follows.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ShowJson {
    /// The show's id in this library.
    #[schema(example = "6d0f6b0e-6a35-4b7e-9d3b-5f0a8e1c2d3b")]
    id: String,
    /// Its name.
    #[schema(example = "Night Desk")]
    title: String,
    /// The name of the site it is read from. Its address is never shown.
    #[schema(example = "feeds.example.org")]
    site: String,
    /// Its own web page, when it names one.
    #[schema(example = "https://nightdesk.example.org/")]
    #[serde(skip_serializing_if = "Option::is_none")]
    website: Option<String>,
    /// Its work in the library (`GET /api/library/works/{id}`).
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    #[serde(skip_serializing_if = "Option::is_none")]
    work_id: Option<String>,
    /// Whether new episodes send the caller a notification.
    #[schema(example = true)]
    notify: bool,
    /// Which episodes are downloaded for the caller.
    downloads: EpisodeDownloads,
    /// When it was last read (RFC 3339).
    #[schema(example = "2026-01-02T03:04:05+00:00")]
    #[serde(skip_serializing_if = "Option::is_none")]
    checked_at: Option<String>,
    /// When it is read again (RFC 3339).
    #[schema(example = "2026-01-02T09:04:05+00:00")]
    next_check_at: String,
    /// Why the last reading failed; absent when it succeeded.
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<ShowProblem>,
    /// Whether the show says it publishes nothing more.
    #[schema(example = false)]
    ended: bool,
}

impl ShowJson {
    /// `show` as `follow`'s person sees it.
    fn new(show: &FollowedShow, follow: &ShowFollow, work_id: Option<String>) -> Self {
        Self {
            id: show.id.clone(),
            title: show.title.clone(),
            site: show.site.clone(),
            website: show.website.clone(),
            work_id,
            notify: follow.notify,
            downloads: follow.downloads,
            checked_at: show.checked_at.map(|at| at.to_rfc3339()),
            next_check_at: show.next_check_at.to_rfc3339(),
            problem: show.problem,
            ended: show.ended,
        }
    }
}

/// `GET /api/shows` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ShowsJson {
    /// The shows the caller follows, by name.
    shows: Vec<ShowJson>,
}

/// An error answer.
fn refused(status: StatusCode, message: impl std::fmt::Display) -> WorksError {
    (status, Json(ErrorMessage::new(message)))
}

/// Logs a failed library call and answers what it means to the caller.
fn library_failed(route: &'static str) -> impl Fn(LibraryError) -> WorksError {
    move |err| match err {
        LibraryError::Conflict(message) => refused(StatusCode::CONFLICT, message),
        LibraryError::Invalid(message) => refused(StatusCode::BAD_REQUEST, message),
        other => {
            tracing::error!(error = %other, route, "shows: a library call failed");
            refused(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the library could not be read or written",
            )
        }
    }
}

/// The 404 of a show the caller cannot see.
fn no_show() -> WorksError {
    refused(StatusCode::NOT_FOUND, "no such show")
}

/// The caller's Discover subject and portal identity.
async fn caller(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(DiscoverSubject, Option<i64>), WorksError> {
    let failed = |refusal| match refusal {
        crate::auth::CallerRefusal::Status(status) => refused(status, "sign in again"),
        crate::auth::CallerRefusal::SessionCheckUnavailable => refused(
            StatusCode::SERVICE_UNAVAILABLE,
            "your sign-in could not be checked; try again later",
        ),
    };
    let (key, identity_id) = crate::auth::prefs_subject_for_caller(state, headers)
        .await
        .map_err(failed)?;
    let subject = crate::auth::discover_subject(&key).map_err(failed)?;
    Ok((subject, identity_id))
}

/// Refuses a caller who may not bring titles into the library.
async fn may_add(state: &AppState, headers: &HeaderMap) -> Result<(), WorksError> {
    crate::patron_scopes::require_control(state, headers, MemberControl::LinkAccounts, NOT_ALLOWED)
        .await
        .map_err(|(status, Json(body))| refused(status, body.error))
}

/// The local stores that list shows.
async fn show_stores(state: &AppState) -> Vec<Arc<dyn ContentSource>> {
    let mut stores = state.sources.read().await.all();
    stores.retain(|store| store.show_support() != ShowSupport::None);
    stores
}

/// The works of `shows` by product id, those `scope` hides left out.
async fn works_in_scope(
    library: &LibraryStore,
    shows: &[&FollowedShow],
    scope: Option<&WorkScope>,
) -> bookclerk_library::Result<std::collections::BTreeMap<(String, String), String>> {
    let mut works = std::collections::BTreeMap::new();
    let stores: BTreeSet<&str> = shows.iter().map(|s| s.plugin_key.as_str()).collect();
    for plugin_key in stores {
        let ids: Vec<String> = shows
            .iter()
            .filter(|s| s.plugin_key == plugin_key)
            .map(|s| s.product_id.clone())
            .collect();
        for (product, work) in library.works_of_products(plugin_key, &ids).await? {
            works.insert((plugin_key.to_owned(), product), work);
        }
    }
    let ids: Vec<String> = works.values().cloned().collect();
    let seen: BTreeSet<String> = library
        .held_works_among(&ids, scope)
        .await?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
    works.retain(|_, work| seen.contains(work));
    Ok(works)
}

/// Lists the shows the caller follows.
///
/// A show the caller's scope now hides is left out, as its page is.
#[utoipa::path(
    get,
    path = "/api/shows",
    responses(
        (status = 200, description = "The caller's shows.", body = ShowsJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read or written"})),
    ),
)]
pub(crate) async fn list_shows(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<ShowsJson>, WorksError> {
    const ROUTE: &str = "GET /api/shows";
    let (subject, _) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let followed = library
        .shows_followed_by(&subject)
        .await
        .map_err(library_failed(ROUTE))?;
    let shows: Vec<&FollowedShow> = followed.iter().map(|(show, _)| show).collect();
    let mut works = works_in_scope(&library, &shows, scope.as_ref())
        .await
        .map_err(library_failed(ROUTE))?;
    let shows = followed
        .iter()
        .filter_map(|(show, follow)| {
            let work = works.remove(&(show.plugin_key.clone(), show.product_id.clone()));
            // An operator sees one whose work was removed, so it can go too.
            (work.is_some() || scope.is_none()).then(|| ShowJson::new(show, follow, work))
        })
        .collect();
    Ok(Json(ShowsJson { shows }))
}

/// Follows a show by its address, adding it to the library.
///
/// For a podcast the address is its feed, or a web page that names one. The
/// show is read once before the answer; a show with a long history is read
/// to its end in the background. A new follow downloads the newest three
/// episodes and then each new one, unless `downloads` is `none` or the
/// library downloads no episodes. The address is kept sealed and no answer
/// gives it back. A feed made for one person is refused. Members need to be
/// allowed to connect store accounts, since either way they bring titles in.
#[utoipa::path(
    post,
    path = "/api/shows",
    request_body = AddShowBody,
    responses(
        (status = 200, description = "The caller follows the show.", body = ShowJson),
        (status = 400, description = "The body or address is malformed, or the feed is one person's own.", body = ErrorMessage, examples(
            ("malformed" = (summary = "Not a web address.", value = json!({"error": "invalid input: the address must be a web address that starts with https:// or http://"}))),
            ("personal" = (summary = "A member's own feed.", value = json!({"error": "this looks like a feed made for one person, such as a member's. Private feeds can't be added yet"}))),
        )),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The caller may not bring titles into the library.", body = ErrorMessage, example = json!({"error": "this library's administrator hasn't allowed you to add shows"})),
        (status = 404, description = "No store here takes addresses, the address leads to no show, or the show is outside the caller's scope.", body = ErrorMessage, example = json!({"error": "no show was found at that address"})),
        (status = 409, description = "The library changed while the show was being added; try again.", body = ErrorMessage, example = json!({"error": "the store account was withdrawn; try again"})),
        (status = 503, description = "The site did not answer; try again later.", body = ErrorMessage, example = json!({"error": "feeds.example.org did not answer; try again later"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read or written"})),
    ),
)]
pub(crate) async fn add_show(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<ShowJson>, WorksError> {
    const ROUTE: &str = "POST /api/shows";
    // Read here and not by the `Json` extractor, whose refusal would repeat
    // what the body held.
    let ask = bookclerk_control_plane::parse_add_show(&body)
        .map_err(|err| refused(StatusCode::BAD_REQUEST, err))?;
    may_add(&state, &headers).await?;
    let (subject, identity_id) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let store = show_stores(&state)
        .await
        .into_iter()
        .find(|store| {
            store.show_support() == ShowSupport::ByAddress
                && ask.store.as_deref().is_none_or(|id| store.id() == id)
        })
        .ok_or_else(|| {
            refused(
                StatusCode::NOT_FOUND,
                "no store that takes a show's address is enabled here",
            )
        })?;
    let address = ShowAddress::parse(&ask.address).ok_or_else(|| {
        refused(
            StatusCode::BAD_REQUEST,
            "the address must be a web address that starts with https:// or http://",
        )
    })?;
    if address.names_a_person() {
        return Err(refused(StatusCode::BAD_REQUEST, PERSONAL));
    }
    let query = EpisodeQuery {
        address: Some(address.clone()),
        ..EpisodeQuery::default()
    };
    let page = first_page(&*store, &query, &address.site()).await?;
    if scope
        .as_ref()
        .is_some_and(|scope| !admits_show(scope, store.id(), &page.show))
    {
        return Err(refused(
            StatusCode::NOT_FOUND,
            "no show was found at that address",
        ));
    }
    let show = record_show(&library, &*store, &address, &page)
        .await
        .map_err(library_failed(ROUTE))?;
    let (follow, before) = library
        .set_show_follow(&subject, identity_id, &show.id, ask.choice)
        .await
        .map_err(library_failed(ROUTE))?;
    after_follow(&state, &library, &show, &follow, before.as_ref()).await;
    let actor = identity_id.map_or_else(|| String::from("operator"), |id| format!("portal:{id}"));
    let detail = json!({ "store": store.id(), "show_id": show.id, "site": show.site });
    // Best effort, like every audit line.
    let _ = library
        .insert_security_audit_event(&actor, "show_followed", Some(&detail.to_string()))
        .await;
    let work = works_in_scope(&library, &[&show], None)
        .await
        .map_err(library_failed(ROUTE))?
        .into_values()
        .next();
    Ok(Json(ShowJson::new(&show, &follow, work)))
}

/// Follows a show the library has, or changes the caller's follow of it.
///
/// A field left out keeps its value; a new follow notifies and downloads
/// new episodes. Turning downloads on brings the newest three. A new follow
/// needs what adding a show needs, and reads a show nobody follows once
/// before the answer, since that one was not kept up to date.
#[utoipa::path(
    put,
    path = "/api/shows/{id}/follow",
    params(("id" = String, Path, description = "The show's id in this library.")),
    request_body = ShowFollowBody,
    responses(
        (status = 200, description = "The follow as it is now.", body = ShowJson),
        (status = 400, description = "The body is malformed, the caller follows too many shows, or the feed has become one person's own.", body = ErrorMessage, example = json!({"error": "invalid input: a person follows at most 1000 shows"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The caller may not bring titles into the library.", body = ErrorMessage, example = json!({"error": "this library's administrator hasn't allowed you to add shows"})),
        (status = 404, description = "The library has no such show, it is outside the caller's scope, or it is no longer at its address.", body = ErrorMessage, example = json!({"error": "no such show"})),
        (status = 503, description = "The site of a show nobody follows did not answer; try again later.", body = ErrorMessage, example = json!({"error": "feeds.example.org did not answer; try again later"})),
    ),
)]
pub(crate) async fn put_show_follow(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<ShowFollowBody>,
) -> Result<Json<ShowJson>, WorksError> {
    const ROUTE: &str = "PUT /api/shows/{id}/follow";
    let (subject, identity_id) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let show = library
        .followed_show(&id)
        .await
        .map_err(library_failed(ROUTE))?
        .ok_or_else(no_show)?;
    let work = works_in_scope(&library, &[&show], scope.as_ref())
        .await
        .map_err(library_failed(ROUTE))?
        .into_values()
        .next();
    if work.is_none() && scope.is_some() {
        return Err(no_show());
    }
    let choice = ShowFollowChoice::from(body);
    let old = library
        .show_follow(&subject, &show.id)
        .await
        .map_err(library_failed(ROUTE))?;
    let starts_downloads = choice.downloads == Some(EpisodeDownloads::New)
        && old
            .as_ref()
            .is_some_and(|f| f.downloads == EpisodeDownloads::None);
    if old.is_none() || starts_downloads {
        may_add(&state, &headers).await?;
    }
    let show = if old.is_none() {
        wake_show(&state, &library, show, ROUTE).await?
    } else {
        show
    };
    let (follow, before) = library
        .set_show_follow(&subject, identity_id, &show.id, choice)
        .await
        .map_err(library_failed(ROUTE))?;
    after_follow(&state, &library, &show, &follow, before.as_ref()).await;
    Ok(Json(ShowJson::new(&show, &follow, work)))
}

/// Stops following a show.
///
/// The show and its episodes stay in the library; once nobody follows it,
/// it is no longer read. Stopping twice is no error.
#[utoipa::path(
    delete,
    path = "/api/shows/{id}/follow",
    params(("id" = String, Path, description = "The show's id in this library.")),
    responses(
        (status = 204, description = "The caller does not follow the show."),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read or written"})),
    ),
)]
pub(crate) async fn delete_show_follow(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<StatusCode, WorksError> {
    const ROUTE: &str = "DELETE /api/shows/{id}/follow";
    let (subject, _) = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    library
        .remove_show_follow(&subject, &id)
        .await
        .map_err(library_failed(ROUTE))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Brings a show nobody follows up to date before somebody does: it was not
/// read since its last follower left, so its newest episodes are not the ones
/// the library has, and what came out meanwhile is no news to a new one.
///
/// # Returns
///
/// The show as it is now; as it was when somebody follows it, when it was
/// never read whole, or when its store does not run here.
///
/// # Errors
///
/// As [`first_page`], and 500 for the library.
async fn wake_show(
    state: &AppState,
    library: &LibraryStore,
    show: FollowedShow,
    route: &'static str,
) -> Result<FollowedShow, WorksError> {
    if !is_dormant(library, &show)
        .await
        .map_err(library_failed(route))?
    {
        return Ok(show);
    }
    let Some(store) = show_stores(state)
        .await
        .into_iter()
        .find(|store| store.plugin_key() == show.plugin_key)
    else {
        return Ok(show);
    };
    let address = library
        .show_address(&show)
        .await
        .map_err(library_failed(route))?
        .and_then(|address| ShowAddress::parse(&address));
    if address.is_none() && store.show_support() == ShowSupport::ByAddress {
        return Ok(show);
    }
    let query = EpisodeQuery {
        show_id: show.product_id.clone(),
        address,
        ..EpisodeQuery::default()
    };
    let page = first_page(&*store, &query, &show.site).await?;
    keep_first_page(library, show, &page)
        .await
        .map_err(library_failed(route))
}

/// Whether `show` was read whole once and nobody follows it now.
///
/// # Errors
///
/// Returns the library error.
async fn is_dormant(
    library: &LibraryStore,
    show: &FollowedShow,
) -> bookclerk_library::Result<bool> {
    Ok(show.checked_at.is_some() && library.show_followers(&show.id).await?.is_empty())
}

/// Reads the first page of a show while the caller waits.
///
/// # Arguments
///
/// * `site` - The name of its site, for the answer.
///
/// # Errors
///
/// 404 when there is no show, 400 when it is one person's own or asks who is
/// reading, 503 when the site does not answer.
async fn first_page(
    store: &dyn ContentSource,
    query: &EpisodeQuery,
    site: &str,
) -> Result<EpisodePage, WorksError> {
    let silent = || {
        refused(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{site} did not answer; try again later"),
        )
    };
    match tokio::time::timeout(FIRST_READ_TIMEOUT, store.list_episodes(query)).await {
        Ok(Ok(page)) if page.personal => Err(refused(StatusCode::BAD_REQUEST, PERSONAL)),
        Ok(Ok(page)) => Ok(page),
        Ok(Err(EpisodeListError::NotFound(_))) => Err(refused(
            StatusCode::NOT_FOUND,
            "no show was found at that address",
        )),
        Ok(Err(EpisodeListError::SignInNeeded(_))) => {
            Err(refused(StatusCode::BAD_REQUEST, PERSONAL))
        }
        Ok(Err(EpisodeListError::RateLimited(_))) => Err(silent()),
        Ok(Err(EpisodeListError::Failed(reason))) => {
            warn!(source = %store.id(), %site, %reason, "a show could not be read");
            Err(silent())
        }
        Err(_) => Err(silent()),
    }
}

/// Whether `scope` lets its patron see the show `record` describes, by the
/// people, genres and rating the library would hold it with.
fn admits_show(scope: &WorkScope, source: &str, record: &ScanBook) -> bool {
    let Some(title) = bookclerk_source::abi::scanned_title(source, record.clone()) else {
        return false;
    };
    scope.admits_unheld(&UnheldItem {
        authors: title.book.authors.as_deref(),
        narrators: title.book.narrators.as_deref(),
        series: title.book.series.as_deref(),
        genres: title.book.categories.as_deref(),
        is_explicit: title.is_explicit,
    })
}

/// Records the show a first page describes, and the episodes on it.
///
/// When the page is the whole show, its next check is as the store asked;
/// otherwise it stays due, and the job reads the rest.
///
/// # Errors
///
/// Returns the library error.
async fn record_show(
    library: &LibraryStore,
    store: &dyn ContentSource,
    address: &ShowAddress,
    page: &EpisodePage,
) -> bookclerk_library::Result<FollowedShow> {
    let moved = page.moved_to.as_deref().and_then(ShowAddress::parse);
    let address = moved.as_ref().unwrap_or(address);
    let title = clipped(one_line(&page.show.title), MAX_TITLE_BYTES);
    let held = hold_record(library, store.plugin_key(), store.id(), page.show.clone()).await?;
    // The answer names the show's work and applies the caller's scope, which
    // both read the page index; its own consumer runs a moment later.
    if let Some((_, holding)) = held {
        if let Some(work) = library.work_of_holding(&holding).await? {
            library.refresh_library_works(&[work]).await?;
        }
    }
    // One somebody follows is up to its own checks: what is new since the
    // last is the job's to find, for them.
    let kept_up = match library
        .followed_show_of(store.plugin_key(), &page.show.product_id)
        .await?
    {
        Some(show) => show.checked_at.is_some() && !is_dormant(library, &show).await?,
        None => false,
    };
    let show = library
        .add_followed_show(
            &NewShow {
                plugin_key: store.plugin_key(),
                source: store.id(),
                product_id: &page.show.product_id,
                title: &title,
                site: &address.site(),
                address: Some(address.expose()),
            },
            Utc::now(),
        )
        .await?;
    if kept_up {
        return Ok(show);
    }
    keep_first_page(library, show, page).await
}

/// Keeps the episodes on the first page of `show`, and its next check when
/// that page is the whole of it.
///
/// # Returns
///
/// The show as it is now.
///
/// # Errors
///
/// Returns the library error.
async fn keep_first_page(
    library: &LibraryStore,
    show: FollowedShow,
    page: &EpisodePage,
) -> bookclerk_library::Result<FollowedShow> {
    let episodes = stored_episodes(&page.episodes);
    library.save_show_episodes(&show.id, &episodes).await?;
    if page.next_cursor.is_empty() {
        let title = clipped(one_line(&page.show.title), MAX_TITLE_BYTES);
        library
            .finish_show_read(&show.id, &read_of(page, Some(&title), show.ended))
            .await?;
    }
    Ok(library.followed_show(&show.id).await?.unwrap_or(show))
}

/// Longest name of a show kept, in bytes.
const MAX_TITLE_BYTES: usize = 500;

/// What `page`, the last of a reading, says of the show and its next check.
fn read_of<'a>(page: &'a EpisodePage, title: Option<&'a str>, ended: bool) -> ShowRead<'a> {
    let asked = i64::try_from(page.next_check_ms)
        .ok()
        .and_then(chrono::Duration::try_milliseconds)
        .unwrap_or(MAX_WAIT);
    let wait = if asked.is_zero() { DEFAULT_WAIT } else { asked };
    ShowRead {
        title,
        website: page.website.as_deref(),
        token: &page.token,
        next_check_at: Utc::now() + wait.clamp(MIN_WAIT, MAX_WAIT),
        ended: if page.unchanged {
            ended || page.ended
        } else {
            page.ended
        },
    }
}

/// Holds `record` for the library: it is a title of the store's own account
/// here, which signs in nowhere.
///
/// # Returns
///
/// The account and the holding; `None` when the record names no title the
/// library can keep.
///
/// # Errors
///
/// Returns the library error.
async fn hold_record(
    library: &LibraryStore,
    plugin_key: &str,
    source: &str,
    mut record: ScanBook,
) -> bookclerk_library::Result<Option<(String, String)>> {
    let account = open_store_account(library, None, plugin_key, source, MARKETPLACE).await?;
    record.account_id.clone_from(&account);
    record.description = record
        .description
        .map(|text| clipped(text, MAX_DESCRIPTION_BYTES));
    let Some(title) = bookclerk_source::abi::scanned_title(source, record) else {
        return Ok(None);
    };
    let held = library
        .scope(plugin_key, source)
        .upsert_scanned_title(&title)
        .await?;
    Ok(Some((account, held.holding_id)))
}

/// `episodes` as the library keeps them. One whose record stays over
/// [`MAX_EPISODE_RECORD_BYTES`] without its description is left out.
fn stored_episodes(episodes: &[Episode]) -> Vec<ShowEpisode> {
    episodes.iter().filter_map(stored_episode).collect()
}

/// See [`stored_episodes`].
fn stored_episode(episode: &Episode) -> Option<ShowEpisode> {
    let mut record = episode.record.clone();
    record.description = record
        .description
        .map(|text| clipped(text, MAX_DESCRIPTION_BYTES));
    let mut text = serde_json::to_string(&record).ok()?;
    if text.len() > MAX_EPISODE_RECORD_BYTES {
        record.description = None;
        text = serde_json::to_string(&record).ok()?;
    }
    if text.len() > MAX_EPISODE_RECORD_BYTES {
        debug!(product_id = %record.product_id, "an episode's record is too long to keep");
        return None;
    }
    Some(ShowEpisode {
        title: clipped(one_line(&record.title), MAX_TITLE_BYTES),
        product_id: record.product_id,
        kind: match episode.kind {
            EpisodeKind::Full => "full",
            EpisodeKind::Trailer => "trailer",
            EpisodeKind::Bonus => "bonus",
        },
        season: episode.season,
        number: episode.number,
        published_at: record
            .published_at
            .as_deref()
            .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.with_timezone(&Utc)),
        duration_ms: episode.duration_ms,
        url: episode.url.clone(),
        record: text,
    })
}

/// What a new or changed follow starts: a check when the show is due, and
/// the newest episodes when downloads were just turned on. Best effort: the
/// follow stands, and what could not be queued is logged.
async fn after_follow(
    state: &Arc<AppState>,
    library: &LibraryStore,
    show: &FollowedShow,
    follow: &ShowFollow,
    before: Option<&ShowFollow>,
) {
    if show.next_check_at <= Utc::now() {
        if let Err(err) = enqueue_due(state, library, JobTrigger::Api).await {
            warn!(error = %err, show_id = %show.id, "a show's reading was not queued");
        }
    }
    let had = before.is_some_and(|f| f.downloads == EpisodeDownloads::New);
    if had || follow.downloads != EpisodeDownloads::New {
        return;
    }
    let newest = match library
        .newest_show_episodes(&show.id, FIRST_DOWNLOADS)
        .await
    {
        Ok(newest) => newest,
        Err(err) => {
            warn!(error = %err, show_id = %show.id, "a show's newest episodes could not be read");
            return;
        }
    };
    // A person asked for these, so they do not wait for the store's pace.
    download(state, library, show, newest, false).await;
}

/// Queues the download of `episodes`, which makes each a title of the
/// library. Nothing is downloaded, and no title made, while the library
/// downloads no episodes (`library.download_episodes`). Best effort.
async fn download(
    state: &Arc<AppState>,
    library: &LibraryStore,
    show: &FollowedShow,
    episodes: Vec<StoredEpisode>,
    paced: bool,
) {
    if episodes.is_empty() || !state.config.read().await.library.download_episodes {
        return;
    }
    let mut account = None;
    let mut titles = Vec::new();
    for episode in episodes {
        let Ok(record) = serde_json::from_str::<ScanBook>(&episode.record) else {
            warn!(show_id = %show.id, product_id = %episode.product_id, "a stored episode does not read");
            continue;
        };
        match hold_record(library, &show.plugin_key, &show.source, record).await {
            Ok(Some((holder, holding))) => {
                account = Some(holder);
                titles.push(holding);
            }
            Ok(None) => {}
            Err(err) => {
                warn!(error = %err, show_id = %show.id, product_id = %episode.product_id, "an episode was not added");
            }
        }
    }
    if titles.is_empty() {
        return;
    }
    let ask = AcquireAsk {
        titles,
        account,
        paced,
        ..AcquireAsk::default()
    };
    // The host just recorded these very holdings, so it plans the jobs with
    // its own authority.
    let trigger = if paced {
        JobTrigger::Scheduler
    } else {
        JobTrigger::Api
    };
    match enqueue_acquire(Arc::clone(state), ScanRequester::Operator, ask, trigger).await {
        Ok(jobs) if jobs.iter().any(|job| matches!(job, AdmitJob::QueueFull)) => {
            warn!(show_id = %show.id, "the job queue is full: an episode was not queued");
        }
        Ok(_) => {}
        Err(err) => warn!(error = %err, show_id = %show.id, "episodes were not queued"),
    }
}

/// Queues a reading of the due shows of each store that lists shows here.
///
/// # Errors
///
/// Returns the library or admission error.
async fn enqueue_due(
    state: &AppState,
    library: &LibraryStore,
    trigger: JobTrigger,
) -> anyhow::Result<()> {
    let stores = show_stores(state).await;
    if stores.is_empty() {
        return Ok(());
    }
    let due = library.stores_with_due_shows(Utc::now()).await?;
    for store in stores {
        let Some(instance) = store.plugin_instance_id() else {
            continue;
        };
        if !due.contains(store.plugin_key()) {
            continue;
        }
        let (max_pending, max_attempts) = queue_limits(state).await;
        let spec = EnqueueJobSpec {
            kind: JobKind::ShowRefresh,
            payload: JobPayload {
                trigger,
                plugin_instance_id: Some(instance.to_owned()),
                plugin_id: Some(store.plugin_key().to_owned()),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts,
            max_pending,
            run_after: None,
        };
        admit(state, spec).await?;
    }
    Ok(())
}

/// Every [`SHOW_CHECK`], queues a reading of the shows whose check is due.
#[doc(hidden)]
pub fn spawn_show_loop(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("scheduler.show_refresh", async move {
        loop {
            tokio::time::sleep(crate::job_worker::jittered_delay(SHOW_CHECK)).await;
            async {
                let library = state.library_snapshot().await;
                if let Err(err) = enqueue_due(&state, &library, JobTrigger::Scheduler).await {
                    warn!(error = %err, "the check for due shows failed");
                }
            }
            .instrument(bookclerk_config::task::pass_span("scheduler.show_refresh"))
            .await;
        }
    });
}

/// Runs a `show_refresh` job: reads the due shows of the job's store until
/// none is due or [`SHOWS_PER_RUN`] were read.
///
/// # Errors
///
/// Returns a library error or a cancellation; a show that cannot be read is
/// noted on its row and tried again later.
#[doc(hidden)]
pub async fn run_show_refresh(
    state: &Arc<AppState>,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let instance = payload.plugin_instance_id.as_deref();
    let Some(store) = show_stores(state)
        .await
        .into_iter()
        .find(|store| instance.is_some() && store.plugin_instance_id() == instance)
    else {
        return Ok(String::from("no store that lists shows runs here"));
    };
    let library = state.library_snapshot().await;
    let mut tried: BTreeSet<String> = BTreeSet::new();
    let (mut read, mut failed, mut added) = (0usize, 0usize, 0usize);
    while tried.len() < SHOWS_PER_RUN {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("show refresh cancelled after {read} show(s)");
        }
        let mut due = library
            .due_shows(store.plugin_key(), Utc::now(), SHOWS_PER_READ)
            .await?;
        // Every reading moves its show's next check; one that could not be
        // moved ends the run rather than being read over and over.
        due.retain(|show| tried.insert(show.id.clone()));
        if due.is_empty() {
            break;
        }
        let readings: Vec<anyhow::Result<Option<usize>>> = futures::stream::iter(due)
            .map(|show| {
                let store = Arc::clone(&store);
                let library = &library;
                async move { refresh_show(state, library, &*store, &show).await }
            })
            .buffer_unordered(SHOWS_AT_ONCE)
            .collect()
            .await;
        for reading in readings {
            match reading? {
                Some(new) => {
                    read += 1;
                    added += new;
                }
                None => failed += 1,
            }
        }
    }
    info!(store = %store.plugin_key(), read, failed, added, "followed shows read");
    Ok(format!(
        "{read} show(s) read, {added} new episode(s), {failed} not read"
    ))
}

/// Reads `show` to its end, keeps its episodes, and hands the new ones to
/// its followers.
///
/// # Returns
///
/// How many episodes are new; `None` when the show could not be read, which
/// its row then says.
///
/// # Errors
///
/// Returns the library error.
async fn refresh_show(
    state: &Arc<AppState>,
    library: &LibraryStore,
    store: &dyn ContentSource,
    show: &FollowedShow,
) -> anyhow::Result<Option<usize>> {
    let now = Utc::now();
    // An episode dated in the future does not hide the ones that follow.
    let newest_before = library
        .newest_episode_at(&show.id)
        .await?
        .map(|at| at.min(now));
    let mut new = Vec::new();
    let outcome = read_pages(library, store, show, &mut new).await?;
    // Also when a later page failed: these are kept, so the next reading
    // would not find them new.
    let read_whole_before = !show.token.is_empty();
    new.retain(|episode: &ShowEpisode| match episode.published_at {
        // Some feeds date by the day, so two episodes can share a date. In
        // a show not yet read whole, that is only more of its history.
        Some(at) => {
            newest_before.is_none_or(|before| at > before || (read_whole_before && at == before))
        }
        None => read_whole_before,
    });
    let count = new.len();
    if !new.is_empty() {
        deliver(state, library, show, new).await?;
    }
    let Err(err) = outcome else {
        return Ok(Some(count));
    };
    let retry = |failures: u32| {
        let doubled = 2_i32.saturating_pow(failures.min(16));
        Utc::now()
            + RETRY_WAIT
                .checked_mul(doubled)
                .unwrap_or(MAX_RETRY_WAIT)
                .min(MAX_RETRY_WAIT)
    };
    let problem = match err {
        Stopped::Failed(EpisodeListError::RateLimited(wait)) => {
            let wait = wait
                .and_then(|wait| chrono::Duration::from_std(wait).ok())
                .unwrap_or(RATE_WAIT)
                .clamp(MIN_WAIT, MAX_RETRY_WAIT);
            library.defer_show(&show.id, Utc::now() + wait).await?;
            return Ok(None);
        }
        Stopped::Failed(EpisodeListError::NotFound(_)) => ShowProblem::NotFound,
        Stopped::Failed(EpisodeListError::SignInNeeded(_)) => ShowProblem::SignIn,
        Stopped::Failed(EpisodeListError::Failed(_)) => ShowProblem::Unavailable,
        Stopped::Personal => ShowProblem::Personal,
    };
    info!(show_id = %show.id, site = %show.site, problem = problem.as_str(), "a show could not be read");
    library
        .fail_show_read(&show.id, problem, retry(show.failures))
        .await?;
    Ok(None)
}

/// Why a followed show's reading stopped before its end.
enum Stopped {
    /// Its store could not read it.
    Failed(EpisodeListError),
    /// It is one member's own now, so nothing of it is kept.
    Personal,
}

/// Reads every page of `show`, keeping its episodes as they come, and
/// records the reading once it is whole.
///
/// # Arguments
///
/// * `new` - Takes the episodes the library did not have, also when the
///   reading fails part way; empty when the show is one member's own.
///
/// # Returns
///
/// What stopped the reading, if anything did.
///
/// # Errors
///
/// Returns the library error.
async fn read_pages(
    library: &LibraryStore,
    store: &dyn ContentSource,
    show: &FollowedShow,
    new: &mut Vec<ShowEpisode>,
) -> anyhow::Result<Result<(), Stopped>> {
    let address = library
        .show_address(show)
        .await?
        .and_then(|address| ShowAddress::parse(&address));
    if address.is_none() && store.show_support() == ShowSupport::ByAddress {
        return Ok(Err(Stopped::Failed(EpisodeListError::NotFound(
            String::from("the show's address is gone"),
        ))));
    }
    let mut query = EpisodeQuery {
        show_id: show.product_id.clone(),
        address,
        token: show.token.clone(),
        cursor: String::new(),
    };
    let mut first: Option<EpisodePage> = None;
    for _ in 0..MAX_PAGES {
        let mut page = match store.list_episodes(&query).await {
            Ok(page) => page,
            Err(err) => return Ok(Err(Stopped::Failed(err))),
        };
        // The address was open to anyone when the show was added; the site
        // can have sent it to a member's feed since.
        if page.personal {
            new.clear();
            return Ok(Err(Stopped::Personal));
        }
        let episodes = stored_episodes(&std::mem::take(&mut page.episodes));
        let added: BTreeSet<String> = library
            .save_show_episodes(&show.id, &episodes)
            .await?
            .into_iter()
            .collect();
        new.extend(
            episodes
                .into_iter()
                .filter(|episode| added.contains(&episode.product_id)),
        );
        let next = std::mem::take(&mut page.next_cursor);
        let last = next.is_empty();
        if let Some(first) = first.as_mut() {
            first.token = std::mem::take(&mut page.token);
            first.next_check_ms = page.next_check_ms;
        } else {
            first = Some(page);
        }
        if last {
            break;
        }
        query.cursor = next;
    }
    let Some(page) = first else {
        return Ok(Ok(()));
    };
    let title = clipped(one_line(&page.show.title), MAX_TITLE_BYTES);
    library
        .finish_show_read(
            &show.id,
            &read_of(&page, (!page.unchanged).then_some(&title), show.ended),
        )
        .await?;
    if let Some(moved) = page.moved_to.as_deref().and_then(ShowAddress::parse) {
        library
            .move_show(show, moved.expose(), &moved.site())
            .await?;
    }
    if !page.unchanged {
        hold_record(library, &show.plugin_key, &show.source, page.show).await?;
    }
    Ok(Ok(()))
}

/// Hands a show's new episodes to its followers: downloaded once when any of
/// them wants them, and named in one notification to each who asked.
///
/// # Errors
///
/// Returns the library error of reading the followers. A notification that
/// fails is logged, since the next reading does not find the episodes new.
async fn deliver(
    state: &Arc<AppState>,
    library: &LibraryStore,
    show: &FollowedShow,
    mut new: Vec<ShowEpisode>,
) -> anyhow::Result<()> {
    new.sort_by_key(|episode| std::cmp::Reverse(episode.published_at));
    new.truncate(MAX_NEW_PER_READ);
    let followers = library.show_followers(&show.id).await?;
    if followers
        .iter()
        .any(|f| f.downloads == EpisodeDownloads::New)
    {
        let wanted = new
            .iter()
            .filter(|episode| episode.kind != "trailer")
            .map(|episode| StoredEpisode {
                product_id: episode.product_id.clone(),
                title: episode.title.clone(),
                published_at: episode.published_at,
                record: episode.record.clone(),
            })
            .collect();
        download(state, library, show, wanted, true).await;
    }
    for follower in followers.iter().filter(|f| f.notify) {
        let Some(subject @ DiscoverSubject::User(user_id)) =
            DiscoverSubject::parse(&follower.subject_key)
        else {
            continue;
        };
        if let Err(err) = notify(state, library, show, &subject, user_id, &new).await {
            warn!(error = %err, user_id, show_id = %show.id, "new episodes were not announced");
        }
    }
    Ok(())
}

/// Tells one follower of a show's new episodes, unless their scope now hides
/// the show.
///
/// # Errors
///
/// Returns the library error.
async fn notify(
    state: &AppState,
    library: &LibraryStore,
    show: &FollowedShow,
    subject: &DiscoverSubject,
    user_id: i64,
    new: &[ShowEpisode],
) -> anyhow::Result<()> {
    let scope = work_scope_for_subject(library, subject).await?;
    let Some(work) = works_in_scope(library, &[show], scope.as_ref())
        .await?
        .into_values()
        .next()
    else {
        return Ok(());
    };
    let name = one_line(&show.title);
    let title = match new {
        [] => return Ok(()),
        [one] => format!("New from {name}: {}", one.title),
        many => format!("{} new episodes from {name}", many.len()),
    };
    let mut text = new
        .iter()
        .take(MAX_TITLES_NAMED)
        .map(|episode| episode.title.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if new.len() > MAX_TITLES_NAMED {
        text.push_str(&format!("\nand {} more", new.len() - MAX_TITLES_NAMED));
    }
    let notification = NewNotification {
        notification_type: FOLLOW_NEW_TITLE_NOTIFICATION_TYPE.into(),
        audience: NotificationAudience::Patron,
        severity: NotificationSeverity::Info,
        title: clipped(title, notification_cap(MAX_NOTIFICATION_TITLE_BYTES)),
        text: clipped(text, notification_cap(MAX_NOTIFICATION_TEXT_BYTES)),
        link_path: Some(format!("/books/{work}")),
        fields: Vec::new(),
        group_key: Some(format!("show:{}", show.id)),
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: String::new(),
        patron: Some(user_id),
    };
    let limits = crate::notify_jobs::notify_queue_limits(state).await;
    library.route_notification(&notification, limits).await?;
    Ok(())
}
