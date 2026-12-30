//! The SPA's live socket, `GET /api/live` (H-4 design, step 10).
//!
//! The SPA used to poll its status, jobs, nodes and consent routes on
//! timers. It now holds one WebSocket here and re-reads a route only when
//! the daemon says its topic changed. The socket carries topic names and
//! how far each has come, and nothing else: no row data, no ids, no secrets. Everything the SPA shows
//! still comes from the ordinary authorized routes.
//!
//! **Admission.** In this order, each failure answering before the
//! upgrade:
//!
//! 1. `Origin` must match exactly ([`origin_allowed`]): the configured
//!    `integrations.public_origin` when it is set; otherwise
//!    `http://<Host>` for a loopback `Host` with no forwarding headers
//!    (the daemon's own page, or the Vite dev server proxying to it).
//!    Anything else, or no `Origin` at all, is 403 `origin_mismatch`. This
//!    holds with `auth.enabled = false` too, so no other site's page can
//!    open the socket (cross-site WebSocket hijacking).
//! 2. The caller must be signed in, exactly as
//!    [`crate::auth::require_operator_or_user_auth`] admits: the operator
//!    (token, session, or auth disabled) or a signed-in user.
//!
//! **Topics.** The operator gets every [`LiveTopic`]. An Owner or
//! Administrator gets `library`, `jobs`, `deliveries`, `nodes`, `users`,
//! `discover`, `playback`, `notifications`, `accounts` and `theme`; any
//! other user gets `library`, `nodes`, `discover`, `playback`,
//! `notifications`, `accounts` and `theme` (the routes behind them are
//! scoped to the caller; `discover` to `accounts` say only that someone's
//! stored shelves, listening progress, inbox or store connections changed,
//! and each page re-reads its own; `theme` says the library's look
//! changed). `config`, `consents` and `libraries` are operator only.
//!
//! **Frames** (server to client, JSON text):
//!
//! | Frame | When |
//! |---|---|
//! | `{"v":1,"type":"hello","topics":[...],"marks":{...}}` | once, after the upgrade |
//! | `{"v":1,"type":"changed","topics":[...]}` | a topic's revision moved |
//!
//! Changes are found by reading [`live_revisions`] every
//! [`POLL_INTERVAL`] (the library database is shared by every shared node,
//! so this sees changes made on any of them) and by in-process pokes
//! ([`poke`]) for immediate updates. The first read, the baseline, is
//! taken before `hello` is sent, so a write made once the client has
//! `hello` is always reported. `marks` holds that baseline, one opaque text
//! per topic; `GET /api/auth/me`, which the SPA asks before it shows a page,
//! carries the same marks in its [`MARKS_HEADER`] header. A page whose panels
//! all read after that answer re-reads at `hello` only the topics whose mark
//! moved in between, not every panel a second time. The client sends nothing; a binary
//! frame closes the socket (1003), and text is ignored. The session is
//! re-checked every [`REAUTH_INTERVAL`]: a signed-out, revoked or demoted
//! caller loses the socket (close 4401) or topics. The daemon pings every
//! 20 s (browsers answer with a pong); 60 s without a frame from the
//! client closes it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;
use tracing::Instrument as _;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_control_plane::{changed_topics, live_revisions, LiveRevisions, LiveTopic};
use bookclerk_library::{LibraryStore, UserRole};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::json;
use tokio::sync::{broadcast, Mutex, RwLock};

use crate::api::AppState;
use crate::auth::{resolve_user_caller, UserCaller, UserCallerRefusal};

/// Path of the socket.
pub const LIVE_PATH: &str = "/api/live";

/// Subprotocol a client may ask for (accepted, not required).
pub const LIVE_SUBPROTOCOL: &str = "bookclerk-live.v1";

/// How often revisions are read.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How often the caller's session is checked again.
pub const REAUTH_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(500)
} else {
    Duration::from_secs(30)
};

/// How long a re-check that was refused waits before it checks again.
#[doc(hidden)]
pub const REAUTH_RETRY_DELAY: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_secs(1)
};

/// How often the server pings.
#[doc(hidden)]
pub const PING_INTERVAL: Duration = Duration::from_secs(20);

/// Silence from the client after which the socket closes.
#[doc(hidden)]
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Largest frame accepted from the client (it sends nothing of use).
const MAX_CLIENT_FRAME: usize = 4 * 1024;

/// Close code: the session is no longer valid.
pub const CLOSE_UNAUTHORIZED: u16 = 4401;

/// True when a refusal only says the session could not be checked yet
/// ([`crate::auth::session_check_unavailable`]), not that it is invalid.
///
/// # Arguments
///
/// * `refusal` - Why [`resolve_user_caller`] admitted nobody.
#[doc(hidden)]
pub fn session_check_unavailable(refusal: &UserCallerRefusal) -> bool {
    match refusal {
        UserCallerRefusal::Response(response) => {
            response.status() == axum::http::StatusCode::SERVICE_UNAVAILABLE
        }
        UserCallerRefusal::Status(_) => false,
    }
}

/// In-process pokes: topics that changed in this process just now.
static POKES: LazyLock<broadcast::Sender<LiveTopic>> = LazyLock::new(|| broadcast::channel(64).0);

/// How often each topic was poked in this process. Some changes are poked
/// and move no revision, so a topic's mark counts both.
static POKE_COUNTS: LazyLock<std::sync::Mutex<BTreeMap<LiveTopic, u64>>> =
    LazyLock::new(Default::default);

/// Tells this process from any other in a mark, whose poke counts start
/// again at nought: a mark another process made never equals one of ours.
static PROCESS_MARK: LazyLock<String> =
    LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string()[..8].to_string());

/// Response header of `GET /api/auth/me` with the caller's live marks, as
/// `topic=mark` pairs between commas.
pub const MARKS_HEADER: &str = "bookclerk-live-marks";

/// One topic's mark for each topic: another text after every change.
type Marks = BTreeMap<LiveTopic, String>;

/// Tells every open socket in this process that `topic` changed, without
/// waiting for the next revision read.
pub fn poke(topic: LiveTopic) {
    {
        let mut counts = POKE_COUNTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = counts.entry(topic).or_default();
        *count = count.saturating_add(1);
    }
    let _ = POKES.send(topic);
}

/// A receiver of this process's pokes, for another socket that reports
/// topics (the clerk socket, [`crate::node_api::clerk_socket`]).
#[doc(hidden)]
pub fn subscribe_pokes() -> broadcast::Receiver<LiveTopic> {
    POKES.subscribe()
}

/// True when `host` (a `Host` header value) names a loopback host.
fn loopback_host(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split_once(']').map_or("", |(inside, _)| inside)
    } else {
        host.rsplit_once(':').map_or(host, |(name, _)| name)
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The one value of a header, when it appears exactly once as ASCII.
fn single(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok().map(str::trim).filter(|v| !v.is_empty())
}

/// True when the request's `Origin` is exactly the origin this socket
/// serves: `public_origin` when configured, or, when that is unset or itself a
/// loopback address, `http://<Host>` for a loopback `Host` and no forwarding
/// headers.
#[must_use]
pub fn origin_allowed(headers: &HeaderMap, public_origin: Option<&str>) -> bool {
    let Some(origin) = single(headers, header::ORIGIN) else {
        return false;
    };
    if let Some(configured) = crate::origin::configured_public_origin(public_origin) {
        // Browsers send the serialized origin; anything else is not it.
        let exact = bookclerk_node_proto::canonical_origin(&configured)
            .is_some_and(|expected| origin.eq_ignore_ascii_case(&expected));
        if exact || !crate::origin::serves_loopback_only(public_origin) {
            return exact;
        }
    }
    let forwarded = headers.keys().any(|name| {
        let n = name.as_str();
        n == "forwarded" || n == "via" || n == "x-real-ip" || n.starts_with("x-forwarded-")
    });
    if forwarded {
        return false;
    }
    let Some(host) = single(headers, header::HOST) else {
        return false;
    };
    loopback_host(host) && origin.eq_ignore_ascii_case(&format!("http://{host}"))
}

/// The topics `caller` may hear about; `None` when the user's role could
/// not be read (a re-check then keeps the topics it had, and a new socket
/// takes [`member_topics`]).
async fn topics_for(state: &AppState, caller: UserCaller) -> Option<BTreeSet<LiveTopic>> {
    match caller {
        UserCaller::Operator => Some(LiveTopic::ALL.into_iter().collect()),
        UserCaller::User { user_id } => {
            let library = state.library_snapshot().await;
            let role = library.get_user(user_id).await.ok()?.map(|user| user.role);
            let mut topics = member_topics();
            if matches!(role, Some(UserRole::Owner | UserRole::Administrator)) {
                topics.extend([LiveTopic::Jobs, LiveTopic::Deliveries, LiveTopic::Users]);
            }
            Some(topics)
        }
    }
}

/// The topics every signed-in user may hear about.
fn member_topics() -> BTreeSet<LiveTopic> {
    BTreeSet::from([
        LiveTopic::Library,
        LiveTopic::Nodes,
        LiveTopic::Discover,
        LiveTopic::Playback,
        LiveTopic::Notifications,
        LiveTopic::Accounts,
        LiveTopic::Theme,
    ])
}

/// A refusal before the upgrade.
fn refusal(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// `GET /api/live`.
#[utoipa::path(
    get,
    path = "/api/live",
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 101, description = "Switching to the live-updates WebSocket."),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The Origin is not allowed."),
    ),
)]
pub async fn get_live(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let (mut parts, _body) = request.into_parts();
    let public_origin = state
        .config
        .read()
        .await
        .integrations
        .effective_public_origin()
        .map(str::to_owned);
    if !origin_allowed(&parts.headers, public_origin.as_deref()) {
        tracing::warn!("refused a live socket from another origin");
        return refusal(StatusCode::FORBIDDEN, "origin_mismatch");
    }
    let caller = match resolve_user_caller(&state, &parts.headers, LIVE_PATH).await {
        Ok(caller) => caller,
        Err(UserCallerRefusal::Status(status)) => return refusal(status, "unauthorized"),
        Err(UserCallerRefusal::Response(denied)) => return denied,
    };
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(rejection) => return rejection.into_response(),
    };
    let topics = topics_for(&state, caller)
        .await
        .unwrap_or_else(member_topics);
    // The session headers stay in memory to re-check the caller.
    let headers = parts.headers.clone();
    upgrade
        .protocols([LIVE_SUBPROTOCOL])
        .max_message_size(MAX_CLIENT_FRAME)
        .max_frame_size(MAX_CLIENT_FRAME)
        .on_upgrade(move |socket| {
            run(state, socket, headers, topics).instrument(bookclerk_config::root_span!(
                "ws.connection",
                route = "live"
            ))
        })
}

/// The marks of `topics` at `revisions` and the pokes so far.
///
/// # Arguments
///
/// * `revisions` - The revisions read, or `None` when the read failed.
/// * `topics` - The topics the caller may hear about.
///
/// # Returns
///
/// A mark for each of the topics, or none at all without revisions, which
/// the client takes as a change to every topic.
fn marks_of(revisions: Option<&LiveRevisions>, topics: &BTreeSet<LiveTopic>) -> Marks {
    let counts = POKE_COUNTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    revisions
        .into_iter()
        .flatten()
        .filter(|(topic, _)| topics.contains(topic))
        .map(|(topic, revision)| {
            let pokes = counts.get(topic).copied().unwrap_or(0);
            let mark = format!("{}.{}.{pokes}", revision.0, *PROCESS_MARK);
            (*topic, mark)
        })
        .collect()
}

/// Longest an answer waits for its [`MARKS_HEADER`]: they save a page some
/// reads and are not worth holding up the session check for.
const MARKS_BUDGET: Duration = Duration::from_secs(1);

/// The [`MARKS_HEADER`] value for the caller behind `headers`: the marks of
/// the topics its live socket would report.
///
/// # Arguments
///
/// * `state` - The host whose library is watched.
/// * `headers` - The request's headers, with the caller's session.
///
/// # Returns
///
/// `None` when the caller is not signed in or the revisions could not be
/// read within a second; the page then refreshes everything at
/// `hello`.
pub async fn marks_header(state: &AppState, headers: &HeaderMap) -> Option<header::HeaderValue> {
    tokio::time::timeout(MARKS_BUDGET, read_marks_header(state, headers))
        .await
        .ok()
        .flatten()
}

/// [`marks_header`] without its time limit.
async fn read_marks_header(state: &AppState, headers: &HeaderMap) -> Option<header::HeaderValue> {
    let caller = resolve_user_caller(state, headers, LIVE_PATH).await.ok()?;
    let topics = topics_for(state, caller).await?;
    let revisions = read_revisions(state).await?;
    let pairs: Vec<String> = marks_of(Some(&revisions), &topics)
        .into_iter()
        .map(|(topic, mark)| format!("{}={mark}", topic.as_str()))
        .collect();
    header::HeaderValue::from_str(&pairs.join(",")).ok()
}

/// The `hello` frame's text: the topics and where each stands.
fn hello_text(topics: &BTreeSet<LiveTopic>, revisions: Option<&LiveRevisions>) -> String {
    let names: Vec<&str> = topics.iter().map(|topic| topic.as_str()).collect();
    let marks: BTreeMap<&str, String> = marks_of(revisions, topics)
        .into_iter()
        .map(|(topic, mark)| (topic.as_str(), mark))
        .collect();
    json!({ "v": 1, "type": "hello", "topics": names, "marks": marks }).to_string()
}

/// A frame naming `topics`.
fn frame(kind: &str, topics: &BTreeSet<LiveTopic>) -> Message {
    Message::Text(frame_text(kind, topics).into())
}

/// The text of a frame naming `topics`, as the socket and the desktop
/// window's feed send it.
fn frame_text(kind: &str, topics: &BTreeSet<LiveTopic>) -> String {
    let names: Vec<&str> = topics.iter().map(|topic| topic.as_str()).collect();
    json!({ "v": 1, "type": kind, "topics": names }).to_string()
}

/// Feeds the operator's live frames to `send`, the socket's frames
/// without the socket: the desktop window, whose requests are all the
/// operator's and which has no WebSocket (see [`crate::embedded`]).
///
/// Sends `hello` with every topic once the baseline is read, then a
/// `changed` frame whenever a revision moves or a topic is poked, exactly
/// as [`get_live`]'s socket does. There is no session to re-check and no
/// ping. Returns when `send` answers false, or when the process's pokes
/// end.
///
/// # Arguments
///
/// * `state` - The host whose library is watched.
/// * `send` - Takes each frame's JSON text; false stops the feed.
pub async fn operator_feed(state: Arc<AppState>, mut send: impl FnMut(String) -> bool + Send) {
    let topics: BTreeSet<LiveTopic> = LiveTopic::ALL.into_iter().collect();
    let mut pokes = POKES.subscribe();
    let mut seen = read_revisions(&state).await;
    if !send(hello_text(&topics, seen.as_ref())) {
        return;
    }
    let mut poll = tokio::time::interval(POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    poll.tick().await;
    loop {
        let changed: BTreeSet<LiveTopic> = tokio::select! {
            _ = poll.tick() => {
                let Some(now) = read_revisions(&state).await else {
                    continue;
                };
                let changed = changed_topics(seen.as_ref().unwrap_or(&Vec::new()), &now)
                    .into_iter()
                    .collect();
                seen = Some(now);
                changed
            }
            poked = pokes.recv() => match poked {
                Ok(topic) => BTreeSet::from([topic]),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return,
            },
        };
        if changed.is_empty() {
            continue;
        }
        if !send(frame_text("changed", &changed)) {
            return;
        }
    }
}

/// How long one revision read serves every socket over the same library:
/// under [`POLL_INTERVAL`], so each socket's tick still sees a read newer
/// than its last, while the tables are read at most twice per interval
/// however many sockets are open.
const SHARED_READ_FRESH: Duration = match POLL_INTERVAL.checked_div(2) {
    Some(half) => half,
    // Unreachable: the divisor is not zero.
    None => POLL_INTERVAL,
};

/// The last revision read over one library handle, shared by its sockets.
#[derive(Default)]
struct SharedRead {
    /// When the last read finished and what it found (`None`: it failed).
    last: Option<(tokio::time::Instant, Option<LiveRevisions>)>,
    /// True while reads fail, so the failure is logged once per streak.
    failing: bool,
}

/// Shared reads keyed by the address of the library handle they read. The
/// weak handle keeps that address from being reused while the entry lives,
/// and an entry whose handle is gone is dropped.
type SharedReads = HashMap<usize, (Weak<RwLock<LibraryStore>>, Arc<Mutex<SharedRead>>)>;

/// Every [`SharedRead`] in this process.
static SHARED_READS: LazyLock<std::sync::Mutex<SharedReads>> = LazyLock::new(Default::default);

/// The [`SharedRead`] for `state`'s library handle.
fn shared_read(state: &AppState) -> Arc<Mutex<SharedRead>> {
    let key = Arc::as_ptr(&state.library) as usize;
    let mut reads = SHARED_READS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    reads.retain(|_, (library, _)| library.strong_count() > 0);
    Arc::clone(
        &reads
            .entry(key)
            .or_insert_with(|| (Arc::downgrade(&state.library), Arc::default()))
            .1,
    )
}

/// Reads revisions, or reuses a read another socket over the same library
/// made within [`SHARED_READ_FRESH`]; logs once per failure streak when the
/// read fails. A reused read is older than a fresh one would be, so it can
/// only report a change again, never absorb one.
#[doc(hidden)]
pub async fn read_revisions(state: &AppState) -> Option<LiveRevisions> {
    let shared = shared_read(state);
    let mut read = shared.lock().await;
    if let Some((at, revisions)) = &read.last {
        if at.elapsed() < SHARED_READ_FRESH {
            return revisions.clone();
        }
    }
    let library = state.library_snapshot().await;
    let revisions = match live_revisions(&library).await {
        Ok(revisions) => {
            read.failing = false;
            Some(revisions)
        }
        Err(err) => {
            if !read.failing {
                tracing::warn!(error = %err, "live socket could not read revisions");
            }
            read.failing = true;
            None
        }
    };
    read.last = Some((tokio::time::Instant::now(), revisions.clone()));
    revisions
}

/// Serves one socket until it closes.
async fn run(
    state: Arc<AppState>,
    socket: WebSocket,
    headers: HeaderMap,
    mut topics: BTreeSet<LiveTopic>,
) {
    let (mut tx, mut rx) = socket.split();
    // Baseline and pokes before `hello`: a write that lands after the
    // client hears `hello` (and stops its fallback polling) is then always
    // reported, never absorbed into the baseline.
    let mut pokes = POKES.subscribe();
    let mut seen = read_revisions(&state).await;
    let hello = Message::Text(hello_text(&topics, seen.as_ref()).into());
    if tx.send(hello).await.is_err() {
        return;
    }
    let mut poll = tokio::time::interval(POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    poll.tick().await;
    let mut reauth = tokio::time::interval(REAUTH_INTERVAL);
    reauth.tick().await;
    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.tick().await;
    let mut last_heard = tokio::time::Instant::now();
    let close = |code: u16, reason: &'static str| {
        Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        }))
    };
    loop {
        let changed: BTreeSet<LiveTopic> = tokio::select! {
            _ = poll.tick() => {
                let Some(now) = read_revisions(&state).await else {
                    continue;
                };
                // Without a baseline (its read failed) nothing is known to
                // be current: every topic is reported once.
                let changed = changed_topics(seen.as_ref().unwrap_or(&Vec::new()), &now)
                    .into_iter()
                    .collect();
                seen = Some(now);
                changed
            }
            poked = pokes.recv() => match poked {
                Ok(topic) => BTreeSet::from([topic]),
                // Missed pokes: the next revision read catches up.
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = reauth.tick() => {
                // A refusal is checked once more before the socket closes:
                // a session lookup that timed out reads as signed out, and
                // a client told so waits out its longest backoff.
                let mut caller = resolve_user_caller(&state, &headers, LIVE_PATH).await;
                if caller.is_err() {
                    tokio::time::sleep(REAUTH_RETRY_DELAY).await;
                    caller = resolve_user_caller(&state, &headers, LIVE_PATH).await;
                }
                match caller {
                    Ok(caller) => {
                        if let Some(now) = topics_for(&state, caller).await {
                            topics = now;
                        }
                    }
                    // The library could not say whether the session is
                    // still valid: keep the socket and its topics, and check
                    // again on the next tick.
                    Err(refusal) if session_check_unavailable(&refusal) => {}
                    Err(_) => {
                        let _ = tx.send(close(CLOSE_UNAUTHORIZED, "signed out")).await;
                        return;
                    }
                }
                continue;
            }
            _ = ping.tick() => {
                if last_heard.elapsed() >= IDLE_TIMEOUT {
                    let _ = tx.send(close(1000, "idle")).await;
                    return;
                }
                if tx.send(Message::Ping(Default::default())).await.is_err() {
                    return;
                }
                continue;
            }
            incoming = rx.next() => {
                match incoming {
                    Some(Ok(Message::Binary(_))) => {
                        let _ = tx.send(close(1003, "binary frames are not accepted")).await;
                        return;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                    Some(Ok(_)) => {
                        last_heard = tokio::time::Instant::now();
                        continue;
                    }
                }
            }
        };
        let visible: BTreeSet<LiveTopic> = changed.intersection(&topics).copied().collect();
        if visible.is_empty() {
            continue;
        }
        if tx.send(frame("changed", &visible)).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
