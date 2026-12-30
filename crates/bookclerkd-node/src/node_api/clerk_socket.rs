//! The clerk socket, `GET /api/clerk/v1/connect`: a clerk's live link to
//! this library, held with a library card (`bookclerk_node_proto`'s
//! `clerk_socket` module has the frames).
//!
//! **Admission.** In this order, each failure answering before the
//! upgrade:
//!
//! 1. The node API transport policy ([`super::check_transport`]): TLS
//!    except on loopback, and only where the node API is mounted.
//! 2. The request must carry a library card,
//!    `Authorization: Bookclerk-Clerk <token>`. On the main listener
//!    [`crate::clerk_token::hold_clerk_token`] has already taken it out
//!    of the headers, so it is read from the held token; the TLS-only node
//!    listener has no such layer, so there it is read from the header.
//!    Anything else, a browser cookie or the operator's token included, is
//!    401 `unauthorized`.
//! 3. The card must resolve to a person ([`crate::auth::resolve_card`]):
//!    401 `unauthorized` when it does not, 403 `mfa_enrollment_required`
//!    when the person must enroll a second factor first, 503
//!    `session_check_unavailable` when the library did not answer.
//! 4. The request must offer [`CLERK_SUBPROTOCOL`]: 400
//!    `subprotocol_required`.
//! 5. At most [`MAX_SOCKETS_PER_CARD`] sockets are open with one card and
//!    [`MAX_SOCKETS_PER_PERSON`] with all of one person's cards: 429
//!    `too_many_clerk_sockets` with `Retry-After`, so no one patron can
//!    take every place.
//! 6. At most [`MAX_CLERK_SOCKETS`] clerk sockets are open at once: 503
//!    `clerk_sockets_busy` with `Retry-After`.
//!
//! **Serving.** The socket sends `hello` with every [`ClerkTopic`], then
//! `changed` whenever the matching live topic moves (`person` on every
//! commit to the person tables), read exactly as the
//! SPA's live socket reads them (the shared revision read every
//! [`crate::live::POLL_INTERVAL`] and in-process pokes). It answers each
//! `books` frame, in order, with `books.page` from
//! [`person_books_page`] for the card's person, or `error`, and each
//! `copy.grant` with `copy.granted` (the library's copy of that edition
//! and the token its files are downloaded with, from
//! `GET /api/copies/v1/{copy_id}/files/{n}`) or `error`, and each
//! `person.push` and `person.pull` as `super::host_person` says (the card's
//! person's own state, `docs/adr/person-state.md`); the card is
//! checked again in the library snapshot each answer is read from, and a
//! card that no longer names that person closes the socket. Nothing on it
//! claims work, names a node, or reads another person's books.
//!
//! **Patron links.** A branch patron's link
//! ([`bookclerk_node_proto::PERSON_SYNC_SCOPE`]) is admitted the same way
//! and serves only that person's own state: `person.push`, `person.pull`
//! and `discover.feed` are answered as for a card, while `books` and
//! `copy.grant` get `error` `out_of_scope`. A card checked again with
//! another scope closes the socket as one naming another person does.
//!
//! The card is checked again every [`crate::live::REAUTH_INTERVAL`]: an
//! ended, expired or disabled card, or one that now names another person,
//! closes the socket with [`CLOSE_UNAUTHORIZED`]. The daemon pings every
//! 20 s; 60 s without a frame from the clerk closes it, and so does a write
//! the clerk has not taken within `WRITE_TIMEOUT`. Binary frames and
//! frames over [`MAX_CLERK_FRAME_BYTES`] close it too. Frames are taken no
//! faster than `CLERK_FRAMES`; a clerk that sends more waits.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;
use tracing::Instrument as _;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_control_plane::{
    changed_topics, person_books_page, CopyListing, LiveTopic, OpenedCopy,
};
use bookclerk_library::commit_signal::{self, CommitTopic};
use bookclerk_node_proto::{
    parse_clerk_frame, ClerkFrame, ClerkScope, ClerkSocketError, ClerkTopic, LibraryFrame,
    CLERK_CONNECT_PATH, CLERK_SUBPROTOCOL, MAX_CLERK_FRAME_BYTES,
};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::json;
use tokio::sync::{broadcast, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

use super::frame_budget::{FrameBudget, CLERK_FRAMES};
use crate::api::AppState;
use crate::auth::{resolve_card, resolve_card_in, CardLookup};
use crate::clerk_token::{clerk_token_from_headers, HeldClerkToken};
use crate::live::{
    read_revisions, subscribe_pokes, CLOSE_UNAUTHORIZED, IDLE_TIMEOUT, PING_INTERVAL,
    POLL_INTERVAL, REAUTH_INTERVAL, REAUTH_RETRY_DELAY,
};

/// Most clerk sockets open at once in this process.
pub const MAX_CLERK_SOCKETS: usize = 512;

/// Most clerk sockets open at once with one library card. A clerk needs one;
/// the rest leave room for sockets a lost network has not closed yet.
pub const MAX_SOCKETS_PER_CARD: usize = 8;

/// Most clerk sockets open at once with all of one person's library cards
/// and patron links together.
pub const MAX_SOCKETS_PER_PERSON: usize = 32;

/// Longest one write to the clerk may take. A clerk that stops reading
/// cannot hold its socket, and its place under [`MAX_CLERK_SOCKETS`],
/// past this.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Permits for open clerk sockets.
#[doc(hidden)]
pub static SOCKETS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_CLERK_SOCKETS)));

/// Whose open clerk sockets a count is of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Holder {
    /// One library card, by the hash of its token.
    Card(String),
    /// One person, by `users.id`.
    Person(i64),
}

/// Open clerk sockets by holder; a holder with none has no entry.
static HELD: LazyLock<Mutex<HashMap<Holder, usize>>> = LazyLock::new(Mutex::default);

/// One open socket's place in its card's and its person's counts, given
/// back when dropped.
#[derive(Debug)]
struct HeldPlace {
    /// The holders it is counted for.
    holders: [Holder; 2],
}

impl HeldPlace {
    /// Counts one more socket for `token` and `person`.
    ///
    /// # Returns
    ///
    /// The place, or `None` when the card or the person already holds as
    /// many sockets as they may. Nothing is counted then.
    fn take(token: &str, person: i64) -> Option<Self> {
        let holders = [
            Holder::Card(bookclerk_library::hash_token(token)),
            Holder::Person(person),
        ];
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        let full = holders.iter().any(|holder| {
            let most = match holder {
                Holder::Card(_) => MAX_SOCKETS_PER_CARD,
                Holder::Person(_) => MAX_SOCKETS_PER_PERSON,
            };
            held.get(holder).is_some_and(|count| *count >= most)
        });
        if full {
            return None;
        }
        for holder in &holders {
            *held.entry(holder.clone()).or_default() += 1;
        }
        Some(Self { holders })
    }
}

impl Drop for HeldPlace {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        for holder in &self.holders {
            if let Some(count) = held.get_mut(holder) {
                *count -= 1;
                if *count == 0 {
                    held.remove(holder);
                }
            }
        }
    }
}

/// The clerk topic a live topic is reported as, or `None` for a topic a
/// clerk does not hear about.
///
/// # Arguments
///
/// * `topic` - A topic the live revisions or a poke named.
#[doc(hidden)]
pub fn clerk_topic(topic: LiveTopic) -> Option<ClerkTopic> {
    match topic {
        LiveTopic::Library => Some(ClerkTopic::Library),
        LiveTopic::Discover => Some(ClerkTopic::Discover),
        LiveTopic::Jobs
        | LiveTopic::Deliveries
        | LiveTopic::Nodes
        | LiveTopic::Config
        | LiveTopic::Consents
        | LiveTopic::Libraries
        | LiveTopic::Users
        | LiveTopic::Playback
        | LiveTopic::Notifications
        | LiveTopic::Accounts
        | LiveTopic::Theme => None,
    }
}

/// True when the request offers [`CLERK_SUBPROTOCOL`].
#[doc(hidden)]
pub fn offers_subprotocol(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|proto| proto.trim() == CLERK_SUBPROTOCOL)
}

/// A refusal before the upgrade.
fn refusal(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// `GET /api/clerk/v1/connect`: upgrade to the clerk socket after the
/// transport check and the library card.
#[utoipa::path(
    get,
    path = "/api/clerk/v1/connect",
    security(("clerkToken" = [])),
    responses(
        (status = 101, description = "Switching to the clerk socket: `hello` and `changed` frames name the topics that changed, each `books` frame is answered with one page of the card's person's books (`books.page`), each `copy.grant` frame with the library's copy of that edition and a one-hour token for `GET /api/copies/v1/{copy_id}/files/{index}` (`copy.granted`), each `person.push` with `person.applied` once the card's person's records are stored, and each `person.pull` with the records waiting for that clerk (`person.records`). An ask that is not answered gets an `error` frame instead: `invalid` for a frame the library cannot read, `unavailable` when it cannot answer just now, for `copy.grant` `not_found` when the person may not take that edition or the library holds no copy of it, and for `person.push` `refused` when a record breaks a rule."),
        (status = 400, description = "The request does not offer the `bookclerk-clerk.v1` subprotocol (`subprotocol_required`)."),
        (status = 401, description = "No library card, or the card is not signed in (`unauthorized`)."),
        (status = 403, description = "The transport is not allowed (`transport_insecure`), or the card's person must enroll a second factor first (`mfa_enrollment_required`)."),
        (status = 404, description = "The node API is not mounted here (`node_api_unmounted`)."),
        (status = 429, description = "The card already holds 8 clerk sockets, or its person's cards 32 together (`too_many_clerk_sockets`); retry after `Retry-After` seconds, once one has closed.", headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), body = crate::http_error::ErrorMessage, example = json!({"error": "too_many_clerk_sockets"})),
        (status = 503, description = "The card could not be checked yet (`session_check_unavailable`), or too many clerk sockets are open (`clerk_sockets_busy`); retry after `Retry-After` seconds.", headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), body = crate::http_error::ErrorMessage, example = json!({"error": "clerk_sockets_busy"})),
    ),
)]
pub async fn get_clerk_connect(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let (mut parts, _body) = request.into_parts();
    if let Err(refused) = super::check_transport(&state, &mut parts, "clerk_socket").await {
        return refused;
    }
    let token = parts
        .extensions
        .get::<HeldClerkToken>()
        .map(|held| held.token().to_owned())
        .or_else(|| clerk_token_from_headers(&parts.headers).map(str::to_owned))
        .map(Zeroizing::new);
    let Some(token) = token else {
        return refusal(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let (person, scope) = match resolve_card(&state, &token, CLERK_CONNECT_PATH).await {
        CardLookup::Person(user_id, scope) => (user_id, scope),
        CardLookup::SignedOut => return refusal(StatusCode::UNAUTHORIZED, "unauthorized"),
        CardLookup::Unavailable => return crate::auth::session_check_unavailable(),
        CardLookup::Refused(denied) => return denied,
    };
    if !offers_subprotocol(&parts.headers) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "subprotocol_required", "subprotocol": CLERK_SUBPROTOCOL })),
        )
            .into_response();
    }
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
        Ok(upgrade) => upgrade,
        Err(rejection) => return rejection.into_response(),
    };
    let Some(place) = HeldPlace::take(&token, person) else {
        tracing::warn!(
            user_id = person,
            "clerk socket refused: too many open for one patron"
        );
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            Json(json!({ "error": "too_many_clerk_sockets" })),
        )
            .into_response();
    };
    let Ok(permit) = Arc::clone(&SOCKETS).try_acquire_owned() else {
        tracing::warn!("clerk socket refused: too many open");
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "10")],
            Json(json!({ "error": "clerk_sockets_busy" })),
        )
            .into_response();
    };
    upgrade
        .protocols([CLERK_SUBPROTOCOL])
        .max_message_size(MAX_CLERK_FRAME_BYTES)
        .max_frame_size(MAX_CLERK_FRAME_BYTES)
        .on_upgrade(move |socket| {
            run(state, socket, token, person, scope, (place, permit)).instrument(
                bookclerk_config::root_span!("ws.connection", route = "clerk"),
            )
        })
}

/// A text frame carrying `frame`.
fn text(frame: &LibraryFrame) -> Message {
    Message::Text(frame.encode().into())
}

/// A close frame.
fn close(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }))
}

/// One answer: the frame, and the grant a `copy.granted` carries the
/// token of, held until the frame is sent so the token stays registered
/// for redaction while any log line could carry it.
struct Answer {
    /// The frame to send.
    frame: LibraryFrame,
    /// The grant whose token `frame` carries.
    _granted: Option<OpenedCopy>,
}

impl From<LibraryFrame> for Answer {
    fn from(frame: LibraryFrame) -> Self {
        Self {
            frame,
            _granted: None,
        }
    }
}

/// The answer to one clerk frame.
///
/// The card is checked again in the same library snapshot the page is
/// read from or the copy is granted in, so neither is done for an id the
/// card named in a library that has since been replaced.
///
/// # Arguments
///
/// * `state` - The library to read.
/// * `token` - The library card.
/// * `person` - The card's person when the socket opened.
/// * `scope` - What the card was approved for when the socket opened: a
///   patron link ([`ClerkScope::PersonSync`]) is answered `out_of_scope`
///   for `books` and `copy.grant`.
/// * `frame` - The frame's bytes.
///
/// # Returns
///
/// The frame to send, or `None` when the card no longer names `person`
/// with `scope` and the socket must close.
async fn answer(
    state: &AppState,
    token: &str,
    person: i64,
    scope: ClerkScope,
    frame: &[u8],
) -> Option<Answer> {
    let Some(asked) = parse_clerk_frame(frame) else {
        return Some(
            LibraryFrame::Error {
                code: ClerkSocketError::Invalid,
            }
            .into(),
        );
    };
    let library = state.library_snapshot().await;
    match resolve_card_in(state, &library, token, CLERK_CONNECT_PATH).await {
        CardLookup::Person(user_id, now) if user_id == person && now == scope => {}
        CardLookup::Unavailable => {
            return Some(
                LibraryFrame::Error {
                    code: ClerkSocketError::Unavailable,
                }
                .into(),
            )
        }
        CardLookup::Person(..) | CardLookup::SignedOut | CardLookup::Refused(_) => return None,
    }
    if !scope.allows(&asked) {
        return Some(
            LibraryFrame::Error {
                code: ClerkSocketError::OutOfScope,
            }
            .into(),
        );
    }
    let frame = match asked {
        ClerkFrame::Books { after } => match person_books_page(&library, person, &after).await {
            Ok((works, next)) => LibraryFrame::BooksPage { after, works, next },
            Err(err) => {
                tracing::warn!(error = %err, "clerk socket could not read a page of books");
                LibraryFrame::Error {
                    code: ClerkSocketError::Unavailable,
                }
            }
        },
        ClerkFrame::CopyGrant {
            store,
            marketplace,
            product_id,
            languages,
        } => {
            let (frame, granted) = super::copies::grant_to_card(
                &library,
                state,
                token,
                CopyListing {
                    store: &store,
                    marketplace: &marketplace,
                    product_id: &product_id,
                    languages: &languages,
                },
            )
            .await;
            return Some(Answer {
                frame,
                _granted: granted,
            });
        }
        ClerkFrame::PersonPush { clerk, records } => {
            super::host_person::clerk_push(&library, person, &clerk, &records).await
        }
        ClerkFrame::PersonPull { clerk, cursor } => {
            super::host_person::clerk_pull(&library, person, &clerk, cursor).await
        }
        ClerkFrame::DiscoverFeed { clerk, cards } => {
            super::host_linked_feed::clerk_feed(state, &library, person, &clerk, &cards).await
        }
    };
    Some(frame.into())
}

/// Sends `message`, giving up after [`WRITE_TIMEOUT`].
///
/// # Returns
///
/// False when the send failed or timed out, and the socket must close.
async fn send<S>(tx: &mut S, message: Message) -> bool
where
    S: futures::Sink<Message> + Unpin,
{
    matches!(
        tokio::time::timeout(WRITE_TIMEOUT, tx.send(message)).await,
        Ok(Ok(()))
    )
}

/// Serves one socket until it closes, for the card's `person` with the
/// `scope` it was approved for. `_places` holds its place among its card's
/// and person's sockets and under [`MAX_CLERK_SOCKETS`].
async fn run(
    state: Arc<AppState>,
    socket: WebSocket,
    token: Zeroizing<String>,
    person: i64,
    scope: ClerkScope,
    _places: (HeldPlace, OwnedSemaphorePermit),
) {
    let (mut tx, mut rx) = socket.split();
    // Baseline and pokes before `hello`, as on the live socket: a change
    // made once the clerk has `hello` is always reported.
    let mut pokes = subscribe_pokes();
    // A commit to the person tables: the card's person may have records
    // waiting (`person`).
    let mut person_commits = commit_signal::subscribe(CommitTopic::Person);
    let mut seen = read_revisions(&state).await;
    let heard = scope.heard_topics();
    let hello = LibraryFrame::Hello {
        topics: heard.clone(),
    };
    if !send(&mut tx, text(&hello)).await {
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
    let mut budget = FrameBudget::new(CLERK_FRAMES);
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
            () = person_commits.changed() => {
                let topics = BTreeSet::from([ClerkTopic::Person]);
                if !send(&mut tx, text(&LibraryFrame::Changed { topics })).await {
                    return;
                }
                continue;
            }
            poked = pokes.recv() => match poked {
                Ok(topic) => BTreeSet::from([topic]),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = reauth.tick() => {
                // A refusal is checked once more before the socket closes,
                // as on the live socket.
                let mut card = resolve_card(&state, &token, CLERK_CONNECT_PATH).await;
                if !matches!(card, CardLookup::Person(..) | CardLookup::Unavailable) {
                    tokio::time::sleep(REAUTH_RETRY_DELAY).await;
                    card = resolve_card(&state, &token, CLERK_CONNECT_PATH).await;
                }
                match card {
                    CardLookup::Person(user_id, now) if user_id == person && now == scope => {}
                    // The library could not say: keep the socket and check
                    // again on the next tick.
                    CardLookup::Unavailable => {}
                    CardLookup::Person(..) | CardLookup::SignedOut | CardLookup::Refused(_) => {
                        let _ = send(&mut tx, close(CLOSE_UNAUTHORIZED, "signed out")).await;
                        return;
                    }
                }
                continue;
            }
            _ = ping.tick() => {
                if last_heard.elapsed() >= IDLE_TIMEOUT {
                    let _ = send(&mut tx, close(1000, "idle")).await;
                    return;
                }
                if !send(&mut tx, Message::Ping(Default::default())).await {
                    return;
                }
                continue;
            }
            incoming = budget.next(&mut rx) => {
                match incoming {
                    Some(Ok(Message::Text(frame))) => {
                        last_heard = tokio::time::Instant::now();
                        let Some(reply) = answer(&state, &token, person, scope, frame.as_bytes()).await
                        else {
                            let _ = send(&mut tx, close(CLOSE_UNAUTHORIZED, "signed out")).await;
                            return;
                        };
                        if !send(&mut tx, text(&reply.frame)).await {
                            return;
                        }
                        drop(reply);
                        continue;
                    }
                    Some(Ok(Message::Binary(_))) => {
                        let _ = send(&mut tx, close(1003, "binary frames are not accepted")).await;
                        return;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                        last_heard = tokio::time::Instant::now();
                        continue;
                    }
                }
            }
        };
        let topics: BTreeSet<ClerkTopic> = changed
            .into_iter()
            .filter_map(clerk_topic)
            .filter(|topic| heard.contains(topic))
            .collect();
        if topics.is_empty() {
            continue;
        }
        if !send(&mut tx, text(&LibraryFrame::Changed { topics })).await {
            return;
        }
    }
}
