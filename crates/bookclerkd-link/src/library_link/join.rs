//! Operator API for joining a library from the web UI, and for leaving one
//! (the welcome screen, the Join wizard and its "I have an invite" tab, and
//! Settings → Branches → Leave library).
//!
//! - `GET /api/config/join`: whether this is a fresh install (no Owner,
//!   no Administrator, no library link, no library card), and the links it
//!   has.
//! - `POST /api/config/join/inspect` `{address}`: reads the library's
//!   `GET /api/node/v1/info` from this daemon (never from the browser)
//!   under the transport policy; a self-signed library's fingerprint comes
//!   back for the operator to confirm.
//! - `POST /api/config/join/start` `{address, fingerprint?, branch_name?,
//!   shared branch?}`: reads the library again, checks the confirmed fingerprint,
//!   makes the PKCE verifier, `state` and node keys, keeps them sealed in a
//!   pending join (10 minutes), and answers the authorize URL to send the
//!   browser to. The redirect URI is this install's own `/join/callback`.
//!   With `shared_branch: true` the sign-in also offers to join as a shared branch; only an
//!   empty install may ([`bookclerk_node_client::install_problem`]).
//!   With `{from_card}` instead of an address, the branch replaces this
//!   install's library card for that library: the address and pin come
//!   from the card, and the branch name defaults to the card's.
//! - `POST /api/config/join/callback` `{code, state, connection?}`: the
//!   browser came back. The daemon matches `state` to its pending join and
//!   redeems the code with the verifier only it holds. As a branch it
//!   records the link and starts its client at once; a library card this
//!   install held for the library is signed out, as the branch replaces it
//!   (`replaced_card` says whether that worked; if it did not, the card
//!   stays listed and the branch stands; an invite join does the same). As a shared branch (only for
//!   a pending join that offered it, and only while the install is still
//!   empty) it opens the sealed bootstrap with the node key, checks the
//!   library's database guest is installed here, writes the bootstrap as
//!   this install's own (`[database]`, `master.key` wrapped with this
//!   install's password, `node-identity.json`), answers, and restarts on it
//!   ([`crate::restart`]): this install is then a shared node of the
//!   library.
//! - `POST /api/config/join/invite` `{link}`: joins with a pasted branch
//!   invite; the link is used once and not kept.
//! - `POST /api/config/join/leave` `{library_id}`: Leave library.
//! - `GET /api/config/join/sharing`: the libraries this install is a
//!   branch of, with their sharing and work settings.
//! - `POST /api/config/join/sharing` `{library_id, share_books,
//!   include_branches, work_for_members?, keep_member_copies?,
//!   list_members_books?, keep_copies?}`: Settings → Branches' "Share this
//!   branch's books with *library*" and "Include books from my own
//!   branches" (the catalog sync reports them to the library at once),
//!   "Download for other members of *library*" and "Keep copies of other
//!   members' books", which the link's client claims and copies under from
//!   its next consent check, "List my members' books to *library*", which
//!   the next catalog lookup answer follows, and "Keep copies on this
//!   computer" (whether the branch takes the library's copies of its
//!   person's books; it takes the library's work either way).
//!
//! Inspect and start refuse a library whose ancestry names this library's
//! own library id (409 `join_cycle`), so a tree of libraries never loops;
//! a branch's redeem checks it again before the code is spent.
//!
//! - `GET /api/config/join/window`: the libraries this install is a branch
//!   of (active links), those it holds an active library card for
//!   (`crate::clerk_link`), and their books, merged by work, each edition
//!   marked where it is this install's person's.
//!
//! The sharing and window routes are for the operator or an Owner (the stored role is
//! read on every call; anyone else gets 403); all the others are
//! operator-only. Answers carrying a URL with `state` are
//! `Cache-Control: no-store`; nothing secret is logged.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use axum::Json;
use bookclerk_config::DatabasePluginKind;
use bookclerk_control_plane::{
    create_pending_join, finish_pending_join, list_library_links, open_pending_join, LiveTopic,
    NewPendingJoin, WindowSearch, WindowSnapshot,
};
use bookclerk_node_client::{
    apply_shared_branch_bootstrap, authorize_join, bootstrap_database_kind, inspect_library,
    install_problem, join_library, redeem_branch_code, redeem_shared_branch_code,
    refuse_changed_library_key, refuse_cycle, refuse_loop, BranchRedeem, InspectedLibrary,
    JoinError,
};
use bookclerk_node_proto::{is_branch_name, ConnectionType, LibraryKey, JOIN_CALLBACK_PATH};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

use super::api::{link_json, shared_link_json};
use crate::api::AppState;
use crate::auth::UserCaller;
use crate::clerk_link::requests::ClerkRequestFrom;
use crate::node_api::branch::no_store;
use crate::node_api::branch::require_branch_admin;

/// Where the library sends the browser back after consent: the browser's
/// own origin when it is a loopback one (`http://127.0.0.1:8787` stays as
/// typed, so the operator's host-only session cookie is sent on return),
/// else this daemon's public origin. The shared origin helper rewrites a
/// loopback IP to `localhost`, a different site for cookies.
pub(crate) fn callback_origin(cfg: &bookclerk_config::Config, headers: &HeaderMap) -> String {
    let loopback_browser = crate::origin::request_origin(headers).filter(|origin| {
        url::Url::parse(origin).is_ok_and(|url| {
            url.scheme() == "http"
                && match url.host() {
                    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                    Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
                    None => false,
                }
                && url.path() == "/"
                && url.query().is_none()
        })
    });
    loopback_browser
        .unwrap_or_else(|| crate::origin::effective_origin_from_config(cfg, Some(headers)))
}

/// A JSON error answer.
pub(crate) fn join_error(status: StatusCode, error: &str, detail: &str) -> Response {
    (
        status,
        Json(crate::http_error::ErrorDetail::new(error, detail)),
    )
        .into_response()
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/config/join`.
pub struct JoinStatus {
    /// Whether this install has no users, no libraries and no library cards
    /// yet.
    #[schema(example = false)]
    pub fresh: bool,
    /// Whether an Owner (or legacy administrator) exists here.
    #[schema(example = true)]
    pub has_owner: bool,
    /// Whether this install could still join a library as a shared branch.
    #[schema(example = false)]
    pub shared_branch_eligible: bool,
    /// Why it cannot join as a shared branch, when it cannot.
    #[schema(example = "this install already holds library data of its own")]
    pub shared_branch_problem: Option<String>,
    /// The name a join is offered under by default (this machine's name).
    #[schema(example = "living-room")]
    pub default_branch_name: String,
    /// Every library this install is a branch of, with whether its client runs.
    pub links: Vec<super::api::LibraryLinkView>,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// A library as `POST /api/config/join/inspect` saw it.
pub struct InspectedLibraryView {
    /// The library id.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    pub library_id: String,
    /// A name to show for the library.
    #[schema(example = "books.example.com")]
    pub library_name: String,
    /// Its canonical origin.
    #[schema(example = "https://books.example.com")]
    pub origin: String,
    /// The node API transport mode (`acme`, `proxy`, `self_signed`, `loopback`).
    #[schema(example = "self_signed")]
    pub transport: String,
    /// Whether it lets new branches join.
    #[schema(example = true)]
    pub enrollment: bool,
    /// The SPKI fingerprint to confirm (self-signed libraries only).
    #[schema(example = "kQ3nUj9Z2vY4xW8pT6rS1aB5cD7eF0gH2iJ4kL6mN8o")]
    pub fingerprint: Option<String>,
    /// Whether the operator must confirm `fingerprint` before joining.
    #[schema(example = true)]
    pub needs_fingerprint: bool,
    /// The library's own identity key, which this install pins when it
    /// joins. A person can compare it with the library's Settings →
    /// Branches page.
    #[schema(value_type = String, example = "Nflg3bNZ7h6Q7aePwVccVzry1BxzaqtguKtJlkfPE0M")]
    pub library_key: LibraryKey,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body for `POST /api/config/join/inspect`.
pub struct InspectedLibraryResponse {
    /// What the library said about itself.
    pub library: InspectedLibraryView,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body for `POST /api/config/join/start`.
pub struct JoinStarted {
    /// The library's sign-in URL to open in the browser.
    #[schema(
        example = "https://books.example.com/join/approve?client_id=bookclerk-branch&redirect_uri=…"
    )]
    pub authorize_url: String,
    /// What the library said about itself.
    pub library: InspectedLibraryView,
    /// The name this install asked to join as.
    #[schema(example = "living-room")]
    pub branch_name: String,
    /// Whether joining as a shared branch was offered.
    #[schema(example = false)]
    pub shared_branch_offered: bool,
    /// Seconds the pending sign-in stays valid.
    #[schema(example = 600)]
    pub expires_in_secs: u64,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(untagged)]
/// JSON body once a join completed: as a branch, or as a shared branch.
pub enum JoinCompleted {
    /// Joined as a branch; the link's client starts at once.
    Branch(BranchJoined),
    /// Joined as a shared branch: this install restarts as a shared node of the library.
    SharedBranch(SharedBranchJoined),
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body once this install joined a library as a branch.
pub struct BranchJoined {
    /// The new link.
    pub library: super::api::LibraryLinkView,
    /// The library's name, when the join came from a sign-in (not an invite link).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "books.example.com")]
    pub library_name: Option<String>,
    /// Whether the link's client is running now.
    #[schema(example = true)]
    pub running: bool,
    /// What became of the store connections the library's user chose to
    /// bring to this branch; left out when none came.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<BroughtConnectionsView>,
    /// Set when this install held a library card for the library: the
    /// branch replaced it. Whether the card is gone here and whether the
    /// library ended its session are in [`ReplacedCard`]. Left out when
    /// there was none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_card: Option<ReplacedCard>,
}

/// The library card a branch join replaced.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ReplacedCard {
    /// Whether the card was dropped here. False when it could not be read
    /// or dropped: it is then still listed under Library cards, and the
    /// person signs it out there. The branch join stands either way.
    #[schema(example = true)]
    pub card_removed: bool,
    /// Whether the library ended the card's session too. False when it
    /// could not be reached, or the card was not dropped here.
    #[schema(example = true)]
    pub library_signed_out: bool,
}

/// Replaces this install's library card for `library_id` with the branch
/// just joined, if it holds one ([`crate::clerk_link::api::retire_card_for_branch`]).
///
/// # Arguments
///
/// * `store` - the store the join recorded the branch in, so a database
///   swap meanwhile cannot drop a card from another store than the branch's.
async fn replace_card(
    store: &bookclerk_library::LibraryStore,
    library_id: &str,
) -> Option<ReplacedCard> {
    crate::clerk_link::api::retire_card_for_branch(store, library_id).await
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// The store connections a library sent with its person, as this install
/// kept them.
pub struct BroughtConnectionsView {
    /// How many came with the join.
    #[schema(example = 2)]
    pub offered: usize,
    /// How many are now connected here for the person.
    #[schema(example = 1)]
    pub added: usize,
    /// How many the person had already connected here (left as they are).
    #[schema(example = 1)]
    pub already_here: usize,
    /// How many are connected to someone else here (left as they are).
    #[schema(example = 0)]
    pub taken: usize,
    /// How many could not be kept: no secret came with them, or their
    /// write failed.
    #[schema(example = 0)]
    pub failed: usize,
    /// Why none were kept, when none were: `not_allowed` (this install's
    /// operator does not let the person connect store accounts),
    /// `no_owner` (no single Owner here to keep them for) or `failed`.
    #[schema(example = json!(null))]
    pub not_kept: Option<&'static str>,
}

impl BroughtConnectionsView {
    /// The view of what [`bookclerk_node_client::keep_brought_connections`]
    /// did with `offered` accounts.
    fn from_kept(
        offered: usize,
        kept: &bookclerk_library::Result<bookclerk_node_client::BroughtConnections>,
    ) -> Self {
        use bookclerk_node_client::BroughtConnections;
        let empty = |not_kept| Self {
            offered,
            added: 0,
            already_here: 0,
            taken: 0,
            failed: 0,
            not_kept: Some(not_kept),
        };
        match kept {
            Ok(BroughtConnections::Kept(report)) if report.refused_by_rule => empty("not_allowed"),
            Ok(BroughtConnections::Kept(report)) => Self {
                offered,
                added: report.imported.len(),
                already_here: report.already_here.len(),
                taken: report.taken.len(),
                failed: report.failed.len(),
                not_kept: None,
            },
            Ok(BroughtConnections::NoPerson(_)) => empty("no_owner"),
            Err(_) => empty("failed"),
        }
    }
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body once this install joined a library as a shared branch.
pub struct SharedBranchJoined {
    /// Always `shared_branch`.
    #[schema(example = "shared_branch")]
    pub connection: &'static str,
    /// The library id.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    pub library_id: String,
    /// The node id the library minted for this install.
    #[schema(example = "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c")]
    pub node_id: String,
    /// The library's name.
    #[schema(example = "books.example.com")]
    pub library_name: String,
    /// The database plugin this install now runs (`postgres`).
    #[schema(example = "postgres")]
    pub database: String,
    /// Whether the shared master key was wrapped with this install's password.
    #[schema(example = true)]
    pub master_key_wrapped: bool,
    /// Always `true`: the daemon restarts as a shared node right after answering.
    #[schema(example = true)]
    pub restarting: bool,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body once leaving a library started.
pub struct LeaveStarted {
    /// The link, now `left`.
    pub library: super::api::LibraryLinkView,
    /// Whether the library was told (otherwise it notices the missed heartbeats).
    #[schema(example = true)]
    pub owner_notified: bool,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/config/join/sharing`.
pub struct SharingSettings {
    /// Every library this install is a branch of, with its sharing and work settings.
    pub libraries: Vec<super::api::LibraryLinkView>,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
/// JSON body after `POST /api/config/join/sharing`.
pub struct SharingChanged {
    /// The link with its settings as stored now.
    pub library: super::api::LibraryLinkView,
}

/// `409 origin_mismatch`: the library's canonical address is not the one
/// the join was started with. An [`crate::http_error::ErrorDetail`] that
/// also carries the address to use.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct OriginMismatch {
    /// Always `origin_mismatch`.
    #[schema(example = "origin_mismatch")]
    pub error: &'static str,
    /// Why, naming the address to join with instead.
    #[schema(
        example = "this library's address is https://books.example.com; join with that address"
    )]
    pub detail: String,
    /// The library's canonical origin, to join with instead.
    #[schema(example = "https://books.example.com")]
    pub origin: String,
}

/// A `409` from a join step: the handler's [`crate::http_error::ErrorDetail`]
/// (`join_cycle`, `ancestry_too_deep`, and the others the route names), or
/// [`OriginMismatch`], which adds the address to join with; the route's
/// examples name each.
///
/// The schema is written by hand as an `anyOf`: an [`OriginMismatch`] also
/// satisfies [`crate::http_error::ErrorDetail`] (that schema admits extra
/// properties), so the derived `oneOf` would reject it.
#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
// Schema-only: `join_failed` writes each shape directly, so no variant is
// ever constructed.
#[allow(dead_code)]
pub(crate) enum JoinConflict {
    /// The handler's slug and sentence.
    Detail(crate::http_error::ErrorDetail),
    /// The library answers under another address.
    OriginMismatch(OriginMismatch),
}

impl utoipa::PartialSchema for JoinConflict {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        use utoipa::openapi::schema::{AnyOfBuilder, RefBuilder};
        AnyOfBuilder::new()
            .item(
                RefBuilder::new()
                    .ref_location_from_schema_name("ErrorDetail")
                    .description(Some("The handler's slug in `error` and a sentence in `detail`.")),
            )
            .item(
                RefBuilder::new()
                    .ref_location_from_schema_name("OriginMismatch")
                    .description(Some(
                        "The library answers under another address, given in `origin`.",
                    )),
            )
            .description(Some(
                "A `409` from a join step: the handler's error, or an origin mismatch that names the address to join with; the route's examples name each.",
            ))
            .into()
    }
}

impl utoipa::ToSchema for JoinConflict {
    fn schemas(
        schemas: &mut Vec<(
            String,
            utoipa::openapi::RefOr<utoipa::openapi::schema::Schema>,
        )>,
    ) {
        use utoipa::PartialSchema;
        schemas.push((
            "ErrorDetail".to_string(),
            crate::http_error::ErrorDetail::schema(),
        ));
        schemas.push(("OriginMismatch".to_string(), OriginMismatch::schema()));
    }
}

/// What a sign-in is about to replace, which picks the refusal's wording in
/// [`refuse_other_library`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum Replacing {
    /// A library card becoming a branch of the card's library.
    Card,
    /// A branch becoming a library card for the branch's library.
    Branch,
    /// A patron of the branch linking their own account on the branch's
    /// library.
    PatronLink,
}

/// Why a sign-in may not replace a card or branch held for `library_id`
/// with `library` (the library read again at the held address), or `None`:
/// the address must still be that library, presenting the certificate
/// pinned when the card or branch was made.
///
/// # Returns
///
/// A 409 `origin_mismatch` when the address now answers for another
/// library, a 409 `fingerprint_unconfirmed` when its certificate pin
/// changed, a 409 `library_key_changed` when it is known by another
/// identity key (a card holds none), or `None` when it may go ahead.
#[doc(hidden)]
pub fn refuse_other_library(
    library: &InspectedLibrary,
    library_id: &str,
    spki_pin: Option<&str>,
    library_key: Option<&LibraryKey>,
    replacing: Replacing,
) -> Option<Response> {
    let (other_library, changed_pin) = match replacing {
        Replacing::Card => (
            "the library at this card's address is not the library it signed in to",
            "the library's certificate changed since this install signed in to it; join from its address and confirm the new fingerprint",
        ),
        Replacing::Branch => (
            "the library at this branch's address is not the library it joined",
            "the library's certificate changed since this install joined it; sign in with a library card from its address and confirm the new fingerprint",
        ),
        Replacing::PatronLink => (
            "the library at this branch's address is not the library it joined",
            "the library's certificate changed since this branch joined it; ask whoever runs this branch to join it again",
        ),
    };
    if library.info.library_id != library_id {
        return Some(join_error(
            StatusCode::CONFLICT,
            "origin_mismatch",
            other_library,
        ));
    }
    if library.spki_pin.as_deref() != spki_pin {
        return Some(join_error(
            StatusCode::CONFLICT,
            "fingerprint_unconfirmed",
            changed_pin,
        ));
    }
    if library_key.is_some_and(|known| *known != library.info.library_key) {
        return Some(library_key_changed());
    }
    None
}

/// The 409 `library_key_changed` for a library that answers with another
/// identity key than the one this install knows it by.
fn library_key_changed() -> Response {
    join_error(
        StatusCode::CONFLICT,
        "library_key_changed",
        "the library answers with another key than the one this install knows it by, so something between the two may be answering for it; \
         if the library really has a new key, join with an invite from it",
    )
}

/// The answer for a failed join step. Never echoes a link or code.
pub(crate) fn join_failed(err: &JoinError) -> Response {
    match err {
        JoinError::Link(detail) => join_error(StatusCode::BAD_REQUEST, "invalid_address", detail),
        JoinError::OriginMismatch { origin } => (
            StatusCode::CONFLICT,
            Json(OriginMismatch {
                error: "origin_mismatch",
                detail: err.to_string(),
                origin: origin.clone(),
            }),
        )
            .into_response(),
        JoinError::Dial(bookclerk_node_client::DialError::Insecure(reason)) => join_error(
            StatusCode::BAD_REQUEST,
            "transport_insecure",
            &format!("plain HTTP is allowed only on this machine ({reason})"),
        ),
        JoinError::Dial(dial) => join_error(StatusCode::BAD_GATEWAY, "unreachable", &dial.to_string()),
        JoinError::Refused => join_error(
            StatusCode::FORBIDDEN,
            "refused",
            "the library refused: the sign-in or invite is used, expired, revoked, or the library isn't accepting new branches",
        ),
        JoinError::Http { status, error } => join_error(
            StatusCode::BAD_GATEWAY,
            "library_error",
            &format!("the library answered HTTP {status} {error}"),
        ),
        JoinError::Record(detail) => {
            join_error(StatusCode::BAD_GATEWAY, "join_failed", detail)
        }
        JoinError::LibraryKeyChanged { .. } => library_key_changed(),
        JoinError::Cycle => join_error(
            StatusCode::CONFLICT,
            "join_cycle",
            "that library is this library or one of its own branches; joining it would make a loop",
        ),
        JoinError::AncestryTooDeep => join_error(
            StatusCode::CONFLICT,
            "ancestry_too_deep",
            "that library sits too deep in its tree of libraries; joining it could hide a loop",
        ),
        // Enrolled on the library but not saved here: the invite is spent,
        // and the message says what the owner has to revoke.
        JoinError::Unsaved { .. } => {
            join_error(StatusCode::BAD_GATEWAY, "join_unsaved", &err.to_string())
        }
        // Only a sign-in's redeem gives this, and it is retried
        // (`JoinError::is_retryable`) before it gets here.
        JoinError::SaveFailed { .. } => {
            join_error(StatusCode::BAD_GATEWAY, "join_failed", &err.to_string())
        }
    }
}

/// JSON for what a library said about itself.
pub(crate) fn library_json(library: &InspectedLibrary) -> InspectedLibraryView {
    InspectedLibraryView {
        library_id: library.info.library_id.clone(),
        library_name: library.info.library_name.clone(),
        origin: library.origin.clone(),
        transport: library.info.transport.clone(),
        enrollment: library.info.enrollment,
        fingerprint: library.spki_pin.clone(),
        needs_fingerprint: library.spki_pin.is_some(),
        library_key: library.info.library_key,
    }
}

/// This machine's name, as a default branch name.
#[doc(hidden)]
pub fn default_branch_name() -> String {
    bookclerk_config::host_name()
        .map(|name| name.chars().take(64).collect::<String>())
        .filter(|name| is_branch_name(name))
        .unwrap_or_else(|| "branch".into())
}

/// What this install is set up as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// Nobody set it up yet: no Owner or Administrator, no library joined
    /// and no library card.
    Fresh,
    /// A client of other libraries only: it holds a library card, and
    /// nothing of its own.
    Clerk,
    /// A branch: a library of its own, or a branch of another one.
    Branch,
}

impl InstallKind {
    /// The kind of an install with what the arguments say it has.
    ///
    /// # Arguments
    ///
    /// * `has_owner` - An Owner or Administrator exists here.
    /// * `joined` - It is a branch of another library.
    /// * `holds_card` - It holds a library card.
    #[must_use]
    pub fn of(has_owner: bool, joined: bool, holds_card: bool) -> Self {
        if has_owner || joined {
            Self::Branch
        } else if holds_card {
            Self::Clerk
        } else {
            Self::Fresh
        }
    }

    /// Reads what the install over `library` is set up as.
    ///
    /// # Errors
    ///
    /// Returns an error when the library database cannot be read.
    pub async fn read(library: &bookclerk_library::LibraryStore) -> anyhow::Result<Self> {
        let has_owner =
            library.count_owners().await? > 0 || library.count_administrators().await? > 0;
        let joined = !list_library_links(library).await?.is_empty();
        let holds_card = !bookclerk_control_plane::list_clerk_links(library)
            .await?
            .is_empty();
        Ok(Self::of(has_owner, joined, holds_card))
    }
}

/// `GET /api/config/join`.
#[utoipa::path(
    get,
    path = "/api/config/join",
    responses(
        (status = 200, description = "Whether this install has joined a library, and its state.", body = JoinStatus),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user."),
        (status = 502, description = "Whether this install may join as a shared branch could not be checked: its own contents could not be read (`join_failed`).", body = crate::http_error::ErrorDetail, example = json!({"error": "join_failed", "detail": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_join_status(State(state): State<Arc<AppState>>) -> Response {
    let library = state.library_snapshot().await;
    let links = match list_library_links(&library).await {
        Ok(links) => links,
        Err(err) => return crate::config_authority::events_error(err),
    };
    let cards = match bookclerk_control_plane::list_clerk_links(&library).await {
        Ok(cards) => cards,
        Err(err) => return crate::config_authority::events_error(err),
    };
    let owners = library.count_owners().await.unwrap_or(1);
    let admins = library.count_administrators().await.unwrap_or(1);
    let has_owner = owners > 0 || admins > 0;
    let kind = InstallKind::of(has_owner, !links.is_empty(), !cards.is_empty());
    let shared_branch_problem = match install_problem(&library).await {
        Ok(problem) => problem,
        Err(err) => return join_failed(&err),
    };
    Json(JoinStatus {
        fresh: kind == InstallKind::Fresh,
        has_owner,
        shared_branch_eligible: shared_branch_problem.is_none(),
        shared_branch_problem,
        default_branch_name: default_branch_name(),
        links: links
            .iter()
            .map(|link| {
                let mut view = link_json(link);
                view.running = Some(super::is_node_running(
                    &link.parent_library_id,
                    &link.remote_node_id,
                ));
                view
            })
            .collect(),
    })
    .into_response()
}

/// `POST /api/config/join/inspect` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectBody {
    /// The library's address (`https://owner.example`, `owner.lan:8443`).
    #[schema(example = "https://books.example.com")]
    address: String,
}

/// `POST /api/config/join/inspect`.
#[utoipa::path(
    post,
    path = "/api/config/join/inspect",
    request_body = InspectBody,
    responses(
        (status = 200, description = "What the library says about itself.", body = InspectedLibraryResponse),
        (status = 400, description = "The address is not a library (`invalid_address`), or is plain HTTP off this machine (`transport_insecure`).", body = crate::http_error::ErrorDetail, examples(
            ("invalid_address" = (summary = "The address does not name a library.", value = json!({"error": "invalid_address", "detail": "not an enrollment link: no host"}))),
            ("transport_insecure" = (summary = "The address is plain HTTP to another machine.", value = json!({"error": "transport_insecure", "detail": "plain HTTP is allowed only on this machine (insecure transport refused: http:// to a host that is not loopback)"}))),
        )),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user."),
        (status = 409, description = "Joining would make a loop (`join_cycle`), or the library's address is not the one given (`origin_mismatch`, with the address to use in `origin`). How deep the library sits is checked once the join's kind is chosen, at `start` and when the code is redeemed.", body = JoinConflict, examples(
            ("join_cycle" = (summary = "The library is this one or one of its branches.", value = json!({"error": "join_cycle", "detail": "that library is this library or one of its own branches; joining it would make a loop"}))),
            ("origin_mismatch" = (summary = "The library answers under another address.", value = json!({"error": "origin_mismatch", "detail": "this library's address is https://books.example.com; join with that address", "origin": "https://books.example.com"}))),
        )),
        (status = 502, description = "The library could not be reached (`unreachable`), or answered with an error (`library_error`).", body = crate::http_error::ErrorDetail, examples(
            ("unreachable" = (summary = "No connection to the library.", value = json!({"error": "unreachable", "detail": "owner unreachable: Connection refused (os error 111)"}))),
            ("library_error" = (summary = "The library answered with an error status.", value = json!({"error": "library_error", "detail": "the library answered HTTP 500 enrollment_unavailable"}))),
        )),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_join_inspect(
    State(state): State<Arc<AppState>>,
    Json(body): Json<InspectBody>,
) -> Response {
    let library = match inspect_library(&body.address).await {
        Ok(library) => library,
        Err(err) => return join_failed(&err),
    };
    let store = state.library_snapshot().await;
    // Only the loop: whether the tree is too deep depends on joining as a
    // branch or a shared branch, which is not chosen yet.
    if let Err(err) = refuse_loop(&store, &library.info.ancestry).await {
        return join_failed(&err);
    }
    Json(InspectedLibraryResponse {
        library: library_json(&library),
    })
    .into_response()
}

/// `POST /api/config/join/start` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartBody {
    /// The library's address. Left out with `from_card`.
    #[serde(default)]
    #[schema(example = "https://books.example.com")]
    address: String,
    /// The library id of a library this install holds an active library
    /// card for: the branch replaces the card. The library's address and
    /// pinned certificate come from the card, so `address` and
    /// `fingerprint` are left out, and the branch name defaults to the
    /// card's name. Not with `shared_branch`.
    #[serde(default)]
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    from_card: Option<String>,
    /// The fingerprint the operator confirmed (self-signed libraries).
    #[serde(default)]
    #[schema(example = "kQ3nUj9Z2vY4xW8pT6rS1aB5cD7eF0gH2iJ4kL6mN8o")]
    fingerprint: Option<String>,
    /// The name to join as (default: this machine's name).
    #[serde(default)]
    #[schema(example = "study-mini")]
    branch_name: Option<String>,
    /// Offer to join as a shared branch (a shared node that shares the library's
    /// database): only an empty install may, and its data is replaced.
    #[serde(default)]
    #[schema(example = false)]
    shared_branch: bool,
}

/// `POST /api/config/join/start`.
#[utoipa::path(
    post,
    path = "/api/config/join/start",
    request_body = StartBody,
    responses(
        (status = 200, description = "The library's sign-in URL to open.", body = JoinStarted),
        (status = 400, description = "The address is not a library (`invalid_address`), is plain HTTP off this machine (`transport_insecure`), or a shared branch would replace a card (`invalid_request`).", body = crate::http_error::ErrorDetail, examples(
            ("invalid_address" = (summary = "The address does not name a library.", value = json!({"error": "invalid_address", "detail": "not an enrollment link: no host"}))),
            ("transport_insecure" = (summary = "The address is plain HTTP to another machine.", value = json!({"error": "transport_insecure", "detail": "plain HTTP is allowed only on this machine (insecure transport refused: http:// to a host that is not loopback)"}))),
            ("invalid_request" = (summary = "A shared branch join from a card.", value = json!({"error": "invalid_request", "detail": "a shared branch cannot replace a library card: only an empty install may join as one"}))),
        )),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The library is not accepting new branches (`enrollment_disabled`), or the session is impersonating a user (the standard error body).", body = crate::http_error::ErrorAnswer, examples(
            ("enrollment_disabled" = (summary = "The library has branch enrollment switched off.", value = json!({"error": "enrollment_disabled", "detail": "This library isn't accepting new branches"}))),
            ("impersonating" = (summary = "The session is impersonating a user.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
        )),
        (status = 404, description = "With `from_card`: this install holds no active library card for that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "this install holds no library card for that library"})),
        (status = 409, description = "The library's fingerprint is not confirmed, or changed since the card signed in (`fingerprint_unconfirmed`), this install holds data of its own for a shared branch join (`not_empty`), joining would make a loop (`join_cycle`) or, for a branch (not a shared branch, which adds no depth), make the tree too deep (`ancestry_too_deep`), or the library's address is not the one given, or no longer the card's library (`origin_mismatch`), or the library answers with another key than the one this install knows it by (`library_key_changed`).", body = JoinConflict, examples(
            ("fingerprint_unconfirmed" = (summary = "A self-signed library's fingerprint was not confirmed.", value = json!({"error": "fingerprint_unconfirmed", "detail": "confirm the library's fingerprint first; it must match the one on its Settings → Branches page"}))),
            ("not_empty" = (summary = "This install already holds library data (shared branch join).", value = json!({"error": "not_empty", "detail": "this server already holds library data of its own (2 accounts, 148 books); only an empty server can join as a shared branch"}))),
            ("join_cycle" = (summary = "The library is this one or one of its branches.", value = json!({"error": "join_cycle", "detail": "that library is this library or one of its own branches; joining it would make a loop"}))),
            ("origin_mismatch" = (summary = "The library answers under another address.", value = json!({"error": "origin_mismatch", "detail": "this library's address is https://books.example.com; join with that address", "origin": "https://books.example.com"}))),
        )),
        (status = 502, description = "The library could not be reached (`unreachable`), or answered with an error (`library_error`).", body = crate::http_error::ErrorDetail, examples(
            ("unreachable" = (summary = "No connection to the library.", value = json!({"error": "unreachable", "detail": "owner unreachable: Connection refused (os error 111)"}))),
            ("library_error" = (summary = "The library answered with an error status.", value = json!({"error": "library_error", "detail": "the library answered HTTP 500 enrollment_unavailable"}))),
        )),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_join_start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<StartBody>,
) -> Response {
    let card = match body.from_card.as_deref().map(str::trim) {
        Some(_) if body.shared_branch => return join_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "a shared branch cannot replace a library card: only an empty install may join as one",
        ),
        Some(library_id) => match card_to_replace(&state, library_id).await {
            Ok(card) => Some(card),
            Err(refused) => return refused,
        },
        None => None,
    };
    let address = card
        .as_ref()
        .map_or(body.address.as_str(), |card| card.origin.as_str());
    // Read the library again: the browser's copy of the fingerprint is
    // only what the operator confirmed, never what is trusted.
    let library = match inspect_library(address).await {
        Ok(library) => library,
        Err(err) => return join_failed(&err),
    };
    let store = state.library_snapshot().await;
    // A shared branch adds no depth to the tree (it shares its library's
    // ancestry), so only a branch join is refused for depth here.
    let refused = if body.shared_branch {
        refuse_loop(&store, &library.info.ancestry).await
    } else {
        refuse_cycle(&store, &library.info.ancestry).await
    };
    if let Err(err) = refused {
        return join_failed(&err);
    }
    if let Err(err) =
        refuse_changed_library_key(&store, &library.info.library_id, &library.info.library_key)
            .await
    {
        return join_failed(&err);
    }
    if !library.info.enrollment {
        return join_error(
            StatusCode::FORBIDDEN,
            "enrollment_disabled",
            "This library isn't accepting new branches",
        );
    }
    if let Some(card) = &card {
        if let Some(refusal) = refuse_other_library(
            &library,
            &card.library_id,
            card.spki_pin.as_deref(),
            None,
            Replacing::Card,
        ) {
            return refusal;
        }
    } else if let Some(pin) = library.spki_pin.as_deref() {
        let confirmed = body.fingerprint.as_deref().map(str::trim);
        if confirmed != Some(pin) {
            return join_error(
                StatusCode::CONFLICT,
                "fingerprint_unconfirmed",
                "confirm the library's fingerprint first; it must match the one on its Settings → Branches page",
            );
        }
    }
    if body.shared_branch {
        match install_problem(&store).await {
            Ok(None) => {}
            Ok(Some(problem)) => return join_error(StatusCode::CONFLICT, "not_empty", &problem),
            Err(err) => return join_failed(&err),
        }
    }
    // A card's name carries over when it is one a branch may have.
    let card_name = card
        .as_ref()
        .map(|card| card.clerk_name.as_str())
        .filter(|name| is_branch_name(name));
    let branch_name = body
        .branch_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or(card_name)
        .map_or_else(default_branch_name, str::to_string);
    let redirect_uri = {
        let cfg = state.config.read().await;
        format!(
            "{}{JOIN_CALLBACK_PATH}",
            callback_origin(&cfg, &headers).trim_end_matches('/')
        )
    };
    let authorization =
        match authorize_join(&library, &redirect_uri, &branch_name, body.shared_branch) {
            Ok(authorization) => authorization,
            Err(err) => return join_failed(&err),
        };
    let pending = NewPendingJoin {
        owner_origin: library.origin.clone(),
        spki_pin: library.spki_pin.clone(),
        library_key: library.info.library_key,
        parent_library_id: library.info.library_id.clone(),
        library_name: library.info.library_name.clone(),
        branch_name: branch_name.clone(),
        redirect_uri: authorization.redirect_uri.clone(),
        allow_shared_branch: body.shared_branch,
    };
    if let Err(err) = create_pending_join(
        &store,
        &pending,
        &authorization.state,
        &authorization.verifier,
        &authorization.keys,
    )
    .await
    {
        tracing::warn!(error = %err, "could not record the pending join");
        return crate::config_authority::events_error(err);
    }
    tracing::info!(
        origin = %library.origin,
        library_id = %library.info.library_id,
        shared_branch_offered = body.shared_branch,
        replaces_card = card.is_some(),
        "branch sign-in started"
    );
    no_store(
        Json(JoinStarted {
            authorize_url: authorization.authorize_url,
            library: library_json(&library),
            branch_name,
            shared_branch_offered: body.shared_branch,
            expires_in_secs: bookclerk_control_plane::PENDING_JOIN_TTL.as_secs(),
        })
        .into_response(),
    )
}

/// The active library card a join `from_card` replaces.
async fn card_to_replace(
    state: &Arc<AppState>,
    library_id: &str,
) -> Result<bookclerk_control_plane::ClerkLink, Response> {
    let store = state.library_snapshot().await;
    match bookclerk_control_plane::load_clerk_link(&store, library_id).await {
        Ok(Some(card)) if card.is_active() => Ok(card),
        Ok(_) => Err(join_error(
            StatusCode::NOT_FOUND,
            "not_found",
            "this install holds no library card for that library",
        )),
        Err(err) => Err(crate::config_authority::events_error(err)),
    }
}

/// `POST /api/config/join/callback` body.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CallbackBody {
    /// The code from the library.
    #[serde(default)]
    #[schema(example = "BhD5jGe21A8WEIm7SrdBZ-KXhs5B9HkeUSEc58grX94")]
    code: String,
    /// The `state` it came back with.
    #[serde(default)]
    #[schema(example = "c3RhdGUtOGY2ZTJkMWE")]
    state: String,
    /// The library's `error` (`access_denied`), when it sent one.
    #[serde(default)]
    #[schema(example = "access_denied")]
    error: Option<String>,
    /// The connection type the library's user chose (`shared_branch`; a branch
    /// when left out). The code is bound to it, so a changed value only
    /// fails the redeem.
    #[serde(default)]
    #[schema(example = "shared_branch")]
    connection: Option<String>,
}

/// A sign-in whose redeem the library answered but this install could not
/// save ([`JoinError::SaveFailed`]): the node the library enrolled for it.
struct SaveFailedSignIn {
    /// `hash_token` of the sign-in's `state`; the raw value is not kept.
    state_hash: String,
    /// The node id the library minted for it.
    node_id: String,
}

/// Serializes sign-in callbacks, so two attempts for one sign-in (a retry
/// racing the first, or a page loaded twice) never redeem at once. It
/// holds the latest sign-in whose redeem could not be saved, so its Try
/// again names that node ([`BranchRedeem::enrolled_node_id`]) when it
/// then fails for good; kept in memory only, one at a time (a restart or
/// another sign-in's save failure forgets it, and the retry then reports
/// its own error).
static CALLBACKS: tokio::sync::Mutex<Option<SaveFailedSignIn>> =
    tokio::sync::Mutex::const_new(None);

/// How long a join waits on the library to redeem: longer than one connect
/// attempt (`bookclerk_node_client` dials each address for up to 10 s) plus
/// TLS, so one dead address does not fail every redeem. With [`CALLBACK_WAIT`]
/// and [`super::START_NOW_TIMEOUT`] it stays under the API deadline for
/// joins (`api::api_timeout_for_path`), so a slow library is answered as a
/// retry rather than cut off.
#[doc(hidden)]
pub const REDEEM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// How long a sign-in callback waits for another one to finish its redeem.
const CALLBACK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// `POST /api/config/join/callback`: redeems the library's code with the
/// sign-in's sealed verifier and keys. The pending sign-in is kept when the
/// redeem fails for a reason a retry can fix (answered as 502
/// `join_retry`; the page offers Try again with the same code), and ended
/// on success, refusal, or anything else.
#[utoipa::path(
    post,
    path = "/api/config/join/callback",
    request_body = CallbackBody,
    responses(
        (status = 200, description = "The join completed.", body = JoinCompleted),
        (status = 400, description = "The callback carries no code or an unknown connection type (`invalid_request`), or the sign-in did not offer a shared branch join (`shared_branch_not_offered`).", body = crate::http_error::ErrorDetail, examples(
            ("no_code" = (summary = "The callback has no authorization code.", value = json!({"error": "invalid_request", "detail": "no code"}))),
            ("bad_connection" = (summary = "The connection type is not branch or shared_branch.", value = json!({"error": "invalid_request", "detail": "connection must be branch or shared_branch"}))),
            ("shared_branch_not_offered" = (summary = "The sign-in did not offer to join as a shared branch.", value = json!({"error": "shared_branch_not_offered", "detail": "this sign-in did not offer to join as a shared branch; start again and choose to join as a shared branch"}))),
        )),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The library's user did not approve (`denied`), the library refused the sign-in (`refused`), or the session is impersonating a user (the standard error body).", body = crate::http_error::ErrorAnswer, examples(
            ("denied" = (summary = "The library's user did not let this branch join.", value = json!({"error": "denied", "detail": "the library's user did not let this branch join"}))),
            ("refused" = (summary = "The library refused the sign-in.", value = json!({"error": "refused", "detail": "the library refused: the sign-in or invite is used, expired, revoked, or the library isn't accepting new branches"}))),
            ("impersonating" = (summary = "The session is impersonating a user.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
        )),
        (status = 409, description = "This install holds data of its own for a shared branch join (`not_empty`), the library's database plugin is not installed here (`database_guest_missing`), or joining would make a loop (`join_cycle`, `ancestry_too_deep`).", body = crate::http_error::ErrorDetail, examples(
            ("not_empty" = (summary = "This install already holds library data (shared branch join).", value = json!({"error": "not_empty", "detail": "this server already holds library data of its own (2 accounts, 148 books); only an empty server can join as a shared branch"}))),
            ("database_guest_missing" = (summary = "The library's database plugin is not installed on this server.", value = json!({"error": "database_guest_missing", "detail": "the library's database is postgres, and its database plugin is not installed on this server; install it, then try again within 10 minutes (the library holds this server as node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c)"}))),
        )),
        (status = 410, description = "The sign-in is unknown, already used, or older than ten minutes; start again (`join_expired`).", body = crate::http_error::ErrorDetail, example = json!({"error": "join_expired", "detail": "this sign-in is unknown, already used, or took longer than 10 minutes; start again"})),
        (status = 502, description = "The redeem can be retried with the sign-in still pending (`join_retry`), the library could not be reached (`unreachable`), it answered with an error (`library_error`), or it enrolled this host but the join could not be saved (`join_unsaved`, `join_failed`).", body = crate::http_error::ErrorDetail, examples(
            ("join_retry" = (summary = "The library did not answer in time; try again.", value = json!({"error": "join_retry", "detail": "the library did not answer in time; try again"}))),
            ("unreachable" = (summary = "No connection to the library.", value = json!({"error": "unreachable", "detail": "owner unreachable: Connection refused (os error 111)"}))),
            ("library_error" = (summary = "The library answered with an error status.", value = json!({"error": "library_error", "detail": "the library answered HTTP 500 enrollment_unavailable"}))),
            ("join_unsaved" = (summary = "The library enrolled this host but the join was not saved.", value = json!({"error": "join_unsaved", "detail": "the library enrolled this host as node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c but it could not be saved here (database is locked); ask the library's owner to remove that node, then join again"}))),
        )),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_join_callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<CallbackBody>,
) -> Response {
    let code = Zeroizing::new(body.code);
    let sign_in = body.state.trim();
    let store = state.library_snapshot().await;
    // A callback waiting on another sign-in's redeem answers as a retry
    // rather than run past the API deadline.
    let Ok(mut one_at_a_time) = tokio::time::timeout(CALLBACK_WAIT, CALLBACKS.lock()).await else {
        return join_error(
            StatusCode::BAD_GATEWAY,
            "join_retry",
            "another sign-in is finishing; try again",
        );
    };
    let Some(taken) = (match open_pending_join(&store, sign_in).await {
        Ok(taken) => taken,
        Err(err) => return crate::config_authority::events_error(err),
    }) else {
        return join_error(
            StatusCode::GONE,
            "join_expired",
            "this sign-in is unknown, already used, or took longer than 10 minutes; start again",
        );
    };
    let finish = || end_sign_in(&store, sign_in);
    if let Some(error) = body.error.as_deref() {
        finish().await;
        let detail = if error == "access_denied" {
            "the library's user did not let this branch join"
        } else {
            "the library did not complete the sign-in"
        };
        return join_error(StatusCode::FORBIDDEN, "denied", detail);
    }
    if code.trim().is_empty() {
        return join_error(StatusCode::BAD_REQUEST, "invalid_request", "no code");
    }
    let connection = match body.connection.as_deref().map(ConnectionType::parse) {
        None => ConnectionType::Branch,
        Some(Some(connection)) => connection,
        Some(None) => {
            return join_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "connection must be branch or shared_branch",
            )
        }
    };
    if connection == ConnectionType::SharedBranch {
        let answer = join_as_shared_branch(&state, &store, sign_in, taken, code.trim()).await;
        drop(one_at_a_time);
        return answer;
    }
    let state_hash = bookclerk_library::hash_token(sign_in);
    let enrolled_node_id = one_at_a_time
        .as_ref()
        .filter(|failed| failed.state_hash == state_hash)
        .map(|failed| failed.node_id.clone());
    let joined = tokio::time::timeout(
        REDEEM_TIMEOUT,
        redeem_branch_code(
            &store,
            &BranchRedeem {
                origin: &taken.join.owner_origin,
                spki_pin: taken.join.spki_pin.as_deref(),
                library_id: &taken.join.parent_library_id,
                library_key: taken.join.library_key,
                code: code.trim(),
                verifier: &taken.verifier,
                redirect_uri: &taken.join.redirect_uri,
                branch_name: &taken.join.branch_name,
                software_version: env!("CARGO_PKG_VERSION"),
                enrolled_node_id: enrolled_node_id.as_deref(),
            },
            &taken.keys,
        ),
    )
    .await;
    // The redeem registered both for redaction; this daemon outlives many
    // joins, and nothing logs them past this point (the answer echoes the
    // error to the browser that sent the code).
    bookclerk_config::unregister_secret(code.trim());
    bookclerk_config::unregister_secret(taken.verifier.as_str());
    drop(taken.verifier);
    let Ok(joined) = joined else {
        // Answer before the API deadline does, so the page can offer Try
        // again with the sign-in still pending.
        return join_error(
            StatusCode::BAD_GATEWAY,
            "join_retry",
            "the library did not answer in time; try again",
        );
    };
    if let Err(JoinError::SaveFailed { node_id, .. }) = &joined {
        *one_at_a_time = Some(SaveFailedSignIn {
            state_hash: state_hash.clone(),
            node_id: node_id.clone(),
        });
    } else if enrolled_node_id.is_some() && !matches!(&joined, Err(err) if err.is_retryable()) {
        // This sign-in ends here (joined, or failed for good naming the
        // node); a retryable failure keeps the node for the next retry.
        *one_at_a_time = None;
    }
    let redeemed = match joined {
        Ok(redeemed) => redeemed,
        Err(err) if err.is_retryable() => {
            return join_error(
                StatusCode::BAD_GATEWAY,
                "join_retry",
                &format!("{err}; try again"),
            )
        }
        Err(err) => {
            finish().await;
            return join_failed(&err);
        }
    };
    finish().await;
    drop(one_at_a_time);
    // The person is the Owner who elevated into this operator session, or
    // else the install's only Owner. The link is bound to them: only they
    // add connections to the library, or withdraw them, through it. The
    // enrollment left the link unbound, so a failure here fails closed:
    // nobody can add or withdraw through it until the branch joins again.
    // The binding names the node this join's own enrollment minted (not
    // the stored row, which an invite join may have replaced meanwhile),
    // so a join another one replaced binds nothing.
    let auth = state.auth_snapshot().await;
    let elevated = crate::auth::resolve_operator_session(&state, &auth, &headers)
        .await
        .ok()
        .flatten()
        .and_then(|session| session.elevated_from_user_id);
    let bound = bookclerk_node_client::bind_join_person(&store, elevated, &redeemed).await;
    if let Some(person) = bound {
        retire_bound_patron_link(&store, &redeemed.link.parent_library_id, person).await;
    }
    let link = redeemed.link;
    let connections = match &redeemed.accounts {
        Some(bundle) => {
            let kept =
                bookclerk_node_client::keep_brought_connections(&store, elevated, bundle).await;
            if let Err(err) = &kept {
                tracing::warn!(error = %err, "the store connections brought from the library could not be kept");
            }
            Some(BroughtConnectionsView::from_kept(
                bundle.accounts.len(),
                &kept,
            ))
        }
        None => None,
    };
    let replaced_card = replace_card(&store, &link.parent_library_id).await;
    let running = super::start_link_now(&state, &link.parent_library_id).await;
    Json(JoinCompleted::Branch(BranchJoined {
        library: link_json(&link),
        library_name: Some(taken.join.library_name),
        running,
        connections,
        replaced_card,
    }))
    .into_response()
}

/// Ends the pending sign-in for `sign_in` once its outcome is final.
async fn end_sign_in(store: &bookclerk_library::LibraryStore, sign_in: &str) {
    if let Err(err) = finish_pending_join(store, sign_in).await {
        tracing::warn!(error = %err, "could not delete a finished sign-in; it expires on its own");
    }
}

/// True when the guest for `kind` is installed here, so the daemon can
/// open the library's database after the restart
/// ([`bookclerk_node_client::database_guest_installed`]; tests may assume
/// it).
fn database_guest_installed(cfg: &bookclerk_config::Config, kind: DatabasePluginKind) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if crate::test_support::ASSUME_DATABASE_GUESTS.load(std::sync::atomic::Ordering::SeqCst) {
        return true;
    }
    bookclerk_node_client::database_guest_installed(cfg, kind)
}

/// The callback for a shared branch: redeem as a shared branch, open the sealed bootstrap,
/// write it as this install's own, and restart on it. The caller holds the
/// callback lock. Like a branch's, the pending sign-in is kept when the
/// redeem fails for a reason a retry can fix (502 `join_retry`), and ended
/// on success, refusal, or anything else. It is also kept when this server
/// lacks the database guest the bootstrap needs (409
/// `database_guest_missing`), so Try again works once that is fixed.
async fn join_as_shared_branch(
    state: &Arc<AppState>,
    store: &bookclerk_library::LibraryStore,
    sign_in: &str,
    taken: bookclerk_control_plane::TakenJoin,
    code: &str,
) -> Response {
    if !taken.join.allow_shared_branch {
        end_sign_in(store, sign_in).await;
        return join_error(
            StatusCode::BAD_REQUEST,
            "shared_branch_not_offered",
            "this sign-in did not offer to join as a shared branch; start again and choose to join as a shared branch",
        );
    }
    // Checked again here: nothing may have been added since the start.
    match install_problem(store).await {
        Ok(None) => {}
        Ok(Some(problem)) => {
            end_sign_in(store, sign_in).await;
            return join_error(StatusCode::CONFLICT, "not_empty", &problem);
        }
        // A read failure here: the code is not spent yet, so a retry can
        // finish the join.
        Err(err) => {
            return join_error(
                StatusCode::BAD_GATEWAY,
                "join_retry",
                &format!("{err}; try again"),
            )
        }
    }
    let joined = tokio::time::timeout(
        REDEEM_TIMEOUT,
        redeem_shared_branch_code(
            &BranchRedeem {
                origin: &taken.join.owner_origin,
                spki_pin: taken.join.spki_pin.as_deref(),
                library_id: &taken.join.parent_library_id,
                library_key: taken.join.library_key,
                code,
                verifier: &taken.verifier,
                redirect_uri: &taken.join.redirect_uri,
                branch_name: &taken.join.branch_name,
                software_version: env!("CARGO_PKG_VERSION"),
                enrolled_node_id: None,
            },
            &taken.keys,
        ),
    )
    .await;
    // The redeem registered both for redaction, as a branch's does.
    bookclerk_config::unregister_secret(code);
    bookclerk_config::unregister_secret(taken.verifier.as_str());
    drop(taken.verifier);
    drop(taken.keys);
    let Ok(joined) = joined else {
        return join_error(
            StatusCode::BAD_GATEWAY,
            "join_retry",
            "the library did not answer in time; try again",
        );
    };
    let joined = match joined {
        Ok(joined) => joined,
        // A repeat of the same exchange gets the same node and a freshly
        // sealed bootstrap.
        Err(err) if err.is_retryable() => {
            return join_error(
                StatusCode::BAD_GATEWAY,
                "join_retry",
                &format!("{err}; try again"),
            )
        }
        Err(err) => {
            end_sign_in(store, sign_in).await;
            return join_failed(&err);
        }
    };
    // The library holds the node now. What it needs here is checked while
    // the sign-in is still pending: once the operator fixes it, Try again
    // repeats the same exchange, and the library answers it with the same
    // node and a freshly sealed bootstrap, so no orphan node is left.
    let cfg = state.config.read().await.clone();
    let kind = bootstrap_database_kind(&joined.bootstrap.database);
    if !database_guest_installed(&cfg, kind) {
        return join_error(
            StatusCode::CONFLICT,
            "database_guest_missing",
            &format!(
                "the library's database is {}, and its database plugin is not installed on this server; install it, then try again within 10 minutes (the library holds this server as node {})",
                kind.as_str(),
                joined.node_id
            ),
        );
    }
    // The bootstrap is in hand and can be used here: what follows does not
    // redeem again.
    end_sign_in(store, sign_in).await;
    let files_dir = cfg.paths().files_dir.clone();
    let config_file = cfg.paths().config_file.clone();
    let password = cfg.auth_password().map(Zeroizing::new);
    let applied = apply_shared_branch_bootstrap(
        &files_dir,
        &config_file,
        &joined.bootstrap,
        password.as_ref().map(|p| p.as_str()),
    );
    drop(joined.bootstrap);
    let applied = match applied {
        Ok(applied) => applied,
        // The library holds the node now: name it, so the operator can
        // have that shared branch removed there before joining again.
        Err(err) => {
            return join_failed(&JoinError::Unsaved {
                node_id: Some(joined.node_id.clone()),
                reason: err.to_string(),
            })
        }
    };
    let _ = store
        .insert_security_audit_event(
            "operator",
            "shared_branch_joined",
            Some(
                &json!({
                    "library_id": joined.library_id,
                    "node_id": joined.node_id,
                    "database": applied.database.as_str(),
                })
                .to_string(),
            ),
        )
        .await;
    tracing::info!(
        library_id = %joined.library_id,
        node_id = %joined.node_id,
        "joined the library as a shared branch; restarting as a shared node"
    );
    // Answer first; the restart waits for in-flight requests.
    bookclerk_config::task::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        crate::restart::request("shared_branch_join");
    });
    Json(JoinCompleted::SharedBranch(SharedBranchJoined {
        connection: "shared_branch",
        library_id: joined.library_id,
        node_id: joined.node_id,
        library_name: taken.join.library_name,
        database: applied.database.as_str().to_owned(),
        master_key_wrapped: applied.wrapped,
        restarting: true,
    }))
    .into_response()
}

/// `POST /api/config/join/invite` body.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InviteBody {
    /// The whole branch invite (`https://<library>/enroll#bcn1...`).
    #[schema(
        example = "https://books.example.com/enroll#bcn1.9f2c7b1e4a8d3c6f0b5e2a7d4c1f8e3b.kQ3nUj9Z2vY4xW8pT6rS1aB5cD7eF0gH2iJ4kL6mN8o"
    )]
    link: String,
}

/// `POST /api/config/join/invite`: join with a pasted branch invite. The
/// link is redeemed once and dropped; it is never logged or echoed. A
/// library slower than [`REDEEM_TIMEOUT`] is answered 504 `join_pending`
/// while the join carries on and starts its client when it lands.
#[utoipa::path(
    post,
    path = "/api/config/join/invite",
    request_body = InviteBody,
    responses(
        (status = 200, description = "The join completed.", body = BranchJoined),
        (status = 400, description = "The link is not a branch invite (`invalid_invite`), or is plain HTTP off this machine (`transport_insecure`).", body = crate::http_error::ErrorDetail, examples(
            ("invalid_invite" = (summary = "The link is not a branch invite.", value = json!({"error": "invalid_invite", "detail": "that is not a branch invite (https://<library>/enroll#bcn1...)"}))),
            ("transport_insecure" = (summary = "The link is plain HTTP to another machine.", value = json!({"error": "transport_insecure", "detail": "plain HTTP is allowed only on this machine (insecure transport refused: http:// to a host that is not loopback)"}))),
        )),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The library refused the invite (`refused`), or the session is impersonating a user (the standard error body).", body = crate::http_error::ErrorAnswer, examples(
            ("refused" = (summary = "The invite is used, expired or revoked, or enrollment is off.", value = json!({"error": "refused", "detail": "the library refused: the sign-in or invite is used, expired, revoked, or the library isn't accepting new branches"}))),
            ("impersonating" = (summary = "The session is impersonating a user.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
        )),
        (status = 409, description = "Joining would make a loop (`join_cycle`, `ancestry_too_deep`), or the library's address is not the one in the invite (`origin_mismatch`, with the address to use in `origin`).", body = JoinConflict, examples(
            ("join_cycle" = (summary = "The library is this one or one of its branches.", value = json!({"error": "join_cycle", "detail": "that library is this library or one of its own branches; joining it would make a loop"}))),
            ("origin_mismatch" = (summary = "The library answers under another address.", value = json!({"error": "origin_mismatch", "detail": "this library's address is https://books.example.com; join with that address", "origin": "https://books.example.com"}))),
        )),
        (status = 500, description = "The join stopped unexpectedly (`join_failed`).", body = crate::http_error::ErrorDetail, example = json!({"error": "join_failed", "detail": "the join stopped unexpectedly"})),
        (status = 502, description = "The library could not be reached (`unreachable`), answered with an error (`library_error`), or enrolled this host without the join being saved here (`join_unsaved`).", body = crate::http_error::ErrorDetail, examples(
            ("unreachable" = (summary = "No connection to the library.", value = json!({"error": "unreachable", "detail": "owner unreachable: Connection refused (os error 111)"}))),
            ("library_error" = (summary = "The library answered with an error status.", value = json!({"error": "library_error", "detail": "the library answered HTTP 500 enrollment_unavailable"}))),
            ("join_unsaved" = (summary = "The library enrolled this host but the join was not saved.", value = json!({"error": "join_unsaved", "detail": "the library enrolled this host as node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c but it could not be saved here (database is locked); ask the library's owner to remove that node, then join again"}))),
        )),
        (status = 504, description = "The library is slow to answer; the join goes on in the background (`join_pending`). Poll the join state instead of retrying.", body = crate::http_error::ErrorDetail, example = json!({"error": "join_pending", "detail": "the library is slow to answer; this branch keeps joining and appears under Libraries once it has (if it never does, this install's log says why)"})),
    ),
)]
pub async fn post_join_invite(
    State(state): State<Arc<AppState>>,
    Json(body): Json<InviteBody>,
) -> Response {
    let link_text = Zeroizing::new(body.link);
    let store = state.library_snapshot().await;
    let join_store = store.clone();
    // The invite is spent once the library has it, and the node keys exist
    // only in this exchange, so the join runs on its own task: a slow
    // library, or a request cut short, does not drop it half way.
    let mut joining = bookclerk_config::task::spawn(async move {
        let joined = join_library(&join_store, &link_text, env!("CARGO_PKG_VERSION")).await;
        drop(link_text);
        joined
    });
    let joined = match tokio::time::timeout(REDEEM_TIMEOUT, &mut joining).await {
        Ok(Ok(joined)) => joined,
        Ok(Err(_)) => {
            return join_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "join_failed",
                "the join stopped unexpectedly",
            )
        }
        Err(_) => {
            // Start the link's client once the join lands.
            let state = Arc::clone(&state);
            let store = store.clone();
            // The page has already answered, so a join that fails after
            // all is reported in this daemon's log.
            bookclerk_config::task::spawn(async move {
                match joining.await {
                    Ok(Ok(link)) => {
                        replace_card(&store, &link.parent_library_id).await;
                        super::start_link_now(&state, &link.parent_library_id).await;
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(error = %err, "a slow invite join failed");
                    }
                    Err(err) => tracing::warn!(error = %err, "a slow invite join stopped"),
                }
            });
            return join_error(
                // Not a success: the page shows the detail, not a link.
                StatusCode::GATEWAY_TIMEOUT,
                "join_pending",
                "the library is slow to answer; this branch keeps joining and appears under Libraries once it has (if it never does, this install's log says why)",
            );
        }
    };
    let link = match joined {
        Ok(link) => link,
        Err(JoinError::Link(_)) => {
            return join_error(
                StatusCode::BAD_REQUEST,
                "invalid_invite",
                "that is not a branch invite (https://<library>/enroll#bcn1...)",
            )
        }
        Err(err) => return join_failed(&err),
    };
    let replaced_card = replace_card(&store, &link.parent_library_id).await;
    let running = super::start_link_now(&state, &link.parent_library_id).await;
    Json(BranchJoined {
        library: link_json(&link),
        library_name: None,
        running,
        connections: None,
        replaced_card,
    })
    .into_response()
}

/// `POST /api/config/join/leave` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LeaveBody {
    /// The library (parent library id) to leave.
    #[schema(example = "6d1f2e3a-4b5c-4d6e-8f7a-9b0c1d2e3f4a")]
    library_id: String,
}

/// `POST /api/config/join/leave`: Leave library. The leave runs on its own
/// task, so a request cut short (the client gone, or the API deadline)
/// still records it once the library has been told.
#[utoipa::path(
    post,
    path = "/api/config/join/leave",
    request_body = LeaveBody,
    responses(
        (status = 200, description = "Leaving started.", body = LeaveStarted),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user."),
        (status = 404, description = "This install is not a branch of that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "this install is not a branch of that library"})),
        (status = 500, description = "The leave stopped before it finished (`leave_failed`), or the library database could not be read or written.", body = crate::http_error::ErrorAnswer, examples(
            ("leave_failed" = (summary = "The leave task stopped before it finished.", value = json!({"error": "leave_failed", "detail": "the leave stopped before it finished; check the library list"}))),
            ("database" = (summary = "The library database could not be read or written.", value = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"}))),
        )),
    ),
)]
pub async fn post_join_leave(
    State(state): State<Arc<AppState>>,
    Json(body): Json<LeaveBody>,
) -> Response {
    let library_id = body.library_id.trim().to_string();
    let leaving =
        bookclerk_config::task::spawn(
            async move { super::leave_link(&state, &library_id, None).await },
        );
    let Ok(left) = leaving.await else {
        return join_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "leave_failed",
            "the leave stopped before it finished; check the library list",
        );
    };
    match left {
        Ok(Some((link, notified))) => {
            tracing::info!(
                library_id = %link.parent_library_id,
                notified,
                "left the library"
            );
            Json(LeaveStarted {
                library: link_json(&link),
                owner_notified: notified,
            })
            .into_response()
        }
        Ok(None) => join_error(
            StatusCode::NOT_FOUND,
            "not_found",
            "this install is not a branch of that library",
        ),
        Err(err) => crate::config_authority::events_error(err),
    }
}

/// The audit identity of a caller [`require_branch_admin`] let through.
fn branch_actor(actor: &bookclerk_control_plane::ConfigActor) -> String {
    use bookclerk_control_plane::ConfigActor;
    match actor {
        ConfigActor::LibraryOwner(owner) => format!("user:{}", owner.user_id()),
        ConfigActor::NodeOwner(owner) => format!("user:{}", owner.user_id()),
        ConfigActor::PatronAdministrator(admin) => format!("user:{}", admin.user_id()),
        ConfigActor::Administrator { id } | ConfigActor::Member { id } => format!("user:{id}"),
        ConfigActor::Operator { .. } => "operator".to_string(),
        ConfigActor::Bootstrap => "bootstrap".to_string(),
        ConfigActor::Scheduler => "scheduler".to_string(),
    }
}

/// `POST /api/config/join/capacity`: Settings → Branches' job cap for one
/// library this install is a branch of. The operator or an Owner (verified
/// from the stored role); anyone else gets 403. The running link's share
/// changes at once: its claims stop at the new share and its next
/// heartbeat reports the library the new part of the machine. Jobs it
/// already runs finish.
#[utoipa::path(
    post,
    path = "/api/config/join/capacity",
    request_body = bookclerk_control_plane::CapacityBody,
    responses(
        (status = 200, description = "The link after the change, with its share of the machine now.", body = SharingChanged),
        (status = 400, description = "`max_jobs` is missing or above 16 jobs (`invalid`).", body = crate::http_error::ErrorDetail, example = json!({"error": "invalid", "detail": "a library's job cap is 0 to 16 jobs"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner (`forbidden`), the session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorAnswer, examples(
            ("forbidden" = (summary = "The user is not an active Owner.", value = json!({"error": "forbidden"}))),
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 404, description = "This install is not a branch of that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "this install is not a branch of that library"})),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_join_capacity(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Json(body): Json<bookclerk_control_plane::CapacityBody>,
) -> Response {
    let actor = match require_branch_admin(&state, caller).await {
        Ok(actor) => actor,
        Err(refused) => return refused,
    };
    let actor = branch_actor(&actor);
    let bookclerk_control_plane::JobCapRequest {
        library_id,
        max_jobs: cap,
    } = match body.validate() {
        Ok(request) => request,
        Err(err) => return join_error(StatusCode::BAD_REQUEST, "invalid", &err.to_string()),
    };
    let store = state.library_snapshot().await;
    let library_id = library_id.as_str();
    // Stored and applied under one guard, so racing changes reach the
    // running link in the order they were stored.
    let cap_write = state.capacity.lock_cap_writes().await;
    match bookclerk_control_plane::set_library_link_job_cap(&store, library_id, cap).await {
        Ok(true) => {}
        Ok(false) => {
            return join_error(
                StatusCode::NOT_FOUND,
                "not_found",
                "this install is not a branch of that library",
            )
        }
        Err(err) => return crate::config_authority::events_error(err),
    }
    state.capacity.set_cap(library_id, cap);
    drop(cap_write);
    let max_jobs = cap.map(bookclerk_control_plane::LinkJobCap::jobs);
    tracing::info!(%library_id, %actor, max_jobs = ?max_jobs, "branch job cap changed");
    let detail = json!({ "library_id": library_id, "max_jobs": max_jobs }).to_string();
    if let Err(err) = store
        .insert_security_audit_event(&actor, "branch_job_cap_changed", Some(&detail))
        .await
    {
        tracing::warn!(
            %library_id,
            %actor,
            error = %err,
            "could not record the branch job cap change in the security audit log"
        );
    }
    match bookclerk_control_plane::load_library_link(&store, library_id).await {
        Ok(Some(link)) => Json(SharingChanged {
            library: shared_link_json(&state, &link),
        })
        .into_response(),
        Ok(None) => join_error(StatusCode::NOT_FOUND, "not_found", "no such library"),
        Err(err) => crate::config_authority::events_error(err),
    }
}

/// `GET /api/config/join/sharing`: Settings → Branches for the operator or
/// an Owner: every library this install is a branch of, with its two
/// sharing settings (`{libraries: [...]}`).
#[utoipa::path(
    get,
    path = "/api/config/join/sharing",
    responses(
        (status = 200, description = "The branch's sharing settings.", body = SharingSettings),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner (`forbidden`), the session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorAnswer, examples(
            ("forbidden" = (summary = "The user is not an active Owner.", value = json!({"error": "forbidden"}))),
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_join_sharing(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
) -> Response {
    if let Err(refused) = require_branch_admin(&state, caller).await {
        return refused;
    }
    let store = state.library_snapshot().await;
    match list_library_links(&store).await {
        Ok(links) => Json(SharingSettings {
            libraries: links
                .iter()
                .map(|link| shared_link_json(&state, link))
                .collect(),
        })
        .into_response(),
        Err(err) => crate::config_authority::events_error(err),
    }
}

/// `POST /api/config/join/sharing`: Settings → Branches' sharing and work
/// settings for one library this install is a branch of (the two
/// book-sharing settings, the two work settings, and optionally "List my
/// members' books"). The operator or
/// an Owner (verified from the stored role); anyone else gets 403.
#[utoipa::path(
    post,
    path = "/api/config/join/sharing",
    request_body = bookclerk_control_plane::SharingBody,
    responses(
        (status = 200, description = "The sharing settings after the change.", body = SharingChanged),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner (`forbidden`), the session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorAnswer, examples(
            ("forbidden" = (summary = "The user is not an active Owner.", value = json!({"error": "forbidden"}))),
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 404, description = "This install is not a branch of that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "this install is not a branch of that library"})),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_join_sharing(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Json(body): Json<bookclerk_control_plane::SharingBody>,
) -> Response {
    let actor = match require_branch_admin(&state, caller).await {
        Ok(actor) => actor,
        Err(refused) => return refused,
    };
    let actor = match &actor {
        bookclerk_control_plane::ConfigActor::LibraryOwner(owner) => {
            format!("user:{}", owner.user_id())
        }
        _ => "operator".to_string(),
    };
    let store = state.library_snapshot().await;
    let bookclerk_control_plane::SharingRequest {
        library_id,
        settings,
    } = body.into_request();
    let library_id = library_id.as_str();
    // Every setting goes in one statement, so a failed write changes none of
    // them and nothing changes unaudited. A setting the body leaves out is
    // not written at all, so it keeps whatever is stored when the statement
    // runs, including a concurrent change.
    match bookclerk_control_plane::set_library_link_settings(&store, library_id, settings).await {
        Ok(true) => {}
        Ok(false) => {
            return join_error(
                StatusCode::NOT_FOUND,
                "not_found",
                "this install is not a branch of that library",
            )
        }
        Err(err) => return crate::config_authority::events_error(err),
    }
    tracing::info!(
        %library_id,
        %actor,
        share_books = settings.share_books,
        include_branches = settings.include_branches,
        work_for_members = ?settings.work_for_members,
        keep_member_copies = ?settings.keep_member_copies,
        list_members_books = ?settings.list_members_books,
        keep_copies = ?settings.keep_copies,
        "branch sharing settings changed"
    );
    let detail = json!({
        "library_id": library_id,
        "share_books": settings.share_books,
        "include_branches": settings.include_branches,
        "work_for_members": settings.work_for_members,
        "keep_member_copies": settings.keep_member_copies,
        "list_members_books": settings.list_members_books,
        "keep_copies": settings.keep_copies,
    })
    .to_string();
    if let Err(err) = store
        .insert_security_audit_event(&actor, "branch_sharing_changed", Some(&detail))
        .await
    {
        tracing::warn!(
            %library_id,
            %actor,
            error = %err,
            "could not record the branch sharing change in the security audit log"
        );
    }
    super::catalog_sync::notify_sharing_changed();
    // The link's client claims under the new scope from its next consent
    // check; this runs one now.
    super::consent::notify_consent_changed();
    match bookclerk_control_plane::load_library_link(&store, library_id).await {
        Ok(Some(link)) => Json(SharingChanged {
            library: shared_link_json(&state, &link),
        })
        .into_response(),
        Ok(None) => join_error(StatusCode::NOT_FOUND, "not_found", "no such library"),
        Err(err) => crate::config_authority::events_error(err),
    }
}

/// One edition in [`WindowBooks`], and the library that holds it.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct WindowEditionView {
    /// The library (parent library id) that holds it.
    #[schema(example = "6d1f2e3a-4b5c-4d6e-8f7a-9b0c1d2e3f4a")]
    pub library_id: String,
    /// The library's origin.
    #[schema(example = "https://books.example.com")]
    pub owner_origin: String,
    /// The store's plain id.
    #[schema(example = "audible")]
    pub store: String,
    /// Lower-cased store marketplace; empty when the store has none.
    #[schema(example = "us")]
    pub marketplace: String,
    /// The store's product id.
    #[schema(example = "B0EXAMPLE1")]
    pub product_id: String,
    /// Formats that library has (`audio`, `pdf`); empty when unknown.
    #[schema(example = json!(["audio"]))]
    pub formats: Vec<String>,
    /// The edition's title.
    #[schema(example = "A Title")]
    pub title: String,
    /// Subtitle, when known.
    #[schema(example = "A Novel")]
    pub subtitle: Option<String>,
    /// Authors as one display string, when known.
    #[schema(example = "Ann Author")]
    pub authors: Option<String>,
    /// Narrators as one display string, when known.
    #[schema(example = "Ned Narrator")]
    pub narrators: Option<String>,
    /// Series name, when known.
    #[schema(example = "The Series")]
    pub series: Option<String>,
    /// Position in the series, when known.
    #[schema(example = "2")]
    pub series_index: Option<String>,
    /// Length in minutes, when known.
    #[schema(example = 600)]
    pub length_minutes: Option<i64>,
    /// True when this install's person holds it there through a store
    /// account of their own; false for a book only other people there
    /// hold.
    #[schema(example = true)]
    pub yours: bool,
    /// How to ask the library for a copy of this edition
    /// (`POST /api/config/clerk/request`): set when this install holds a
    /// card for the library and the library holds no copy, while one of
    /// its branches lists it (`from` is `branch`) or one of its own store
    /// accounts holds it (`from` is `library`). Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<WindowRequestView>,
}

/// How a clerk asks a library for a copy of one edition in [`WindowBooks`].
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct WindowRequestView {
    /// The library's own work id to ask for.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    pub work_id: String,
    /// Where the copy would come from.
    pub from: ClerkRequestFrom,
}

/// One work in [`WindowBooks`]: every edition its libraries hold for the person.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct WindowEntryView {
    /// A key that stays the same while the entry's editions do.
    #[schema(example = "work:0b8f2c1e-1a2b-4c3d-8e9f-0a1b2c3d4e5f")]
    pub key: String,
    /// The work of this install's own library the entry was placed on, by
    /// identifier; absent when none was.
    #[schema(example = "0b8f2c1e-1a2b-4c3d-8e9f-0a1b2c3d4e5f")]
    pub work_id: Option<String>,
    /// The editions, in library then store order; the first names the entry.
    pub editions: Vec<WindowEditionView>,
}

/// Optional bounded selection for linked works.
///
/// The parameters pick one of three modes, in this order of precedence:
///
/// 1. **Attachments**: `work_ids` is present. The answer holds the linked
///    editions attached to those local works and no `next_cursor`; every
///    other parameter is ignored. A list with no ids (empty, or only
///    commas) answers the links alone.
/// 2. **Pages**: any of `after`, `limit`, `sort`, `q`, `library_id`, `host` or
///    `yours` is present. The answer is one keyset page (40 entries unless
///    `limit` says otherwise) in `sort` order, filtered by `library_id`,
///    `host` and `yours`, with `next_cursor` while more remain.
/// 3. **Legacy**: no parameter. The answer is the whole merged view, by
///    title, with no cursor.
#[derive(Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct WindowQuery {
    /// Opaque cursor from the preceding page in the same order.
    after: Option<String>,
    /// Most entries in a page, clamped to 1–200. Defaults to 40 in paged requests.
    limit: Option<usize>,
    /// Select attachments for up to 200 distinct, comma-separated local work ids.
    /// Empty fields are skipped. With zero ids the response contains links alone.
    /// This mode ignores paging and filters and omits the cursor.
    work_ids: Option<String>,
    /// Library ordering for the keyset, default title.
    #[param(inline)]
    sort: Option<crate::library_works::WorkSortParam>,
    /// Match all search terms before paging. Double quotes group a phrase. Fields include
    /// title, author, narrator, series, asin and isbn. Ignored for attachments.
    q: Option<String>,
    /// Limit pages to entries held by this linked library.
    library_id: Option<String>,
    /// Limit pages to entries at this URL authority (the UI's host filter).
    host: Option<String>,
    /// Limit pages to the install owner's own holdings in linked libraries.
    yours: Option<bool>,
}

/// JSON body for `GET /api/config/join/window`.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct WindowBooks {
    /// Opaque revision shared by pages and attachments for the same authorized inventory.
    /// Omitted for the full legacy view or when the read could not establish a stable revision.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "6ace7a9e1803e42cc150db77a7e54a6161cd4a494fef23b84fdad795188d478c")]
    pub revision: Option<String>,
    /// The libraries this install is an active branch of.
    pub libraries: Vec<super::api::LibraryLinkView>,
    /// The libraries this install holds an active library card for.
    pub cards: Vec<crate::clerk_link::api::ClerkLinkView>,
    /// Exclusive key for the next page; omitted at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = r#"["title",["","dune","work:0b8f2c1e-1a2b-4c3d-8e9f-0a1b2c3d4e5f"]]"#)]
    pub next_cursor: Option<String>,
    /// Linked works selected by the request: the ordered page, attachments for the
    /// requested ids, or every linked work in title order for the full legacy view.
    pub books: Vec<WindowEntryView>,
}

/// `GET /api/config/join/window`: "Books in other libraries" for the
/// operator or an Owner: every book of each library this install is a
/// branch of, or holds a library card for, merged by work, each edition marked when it
/// is this install's person's (`{libraries, cards, books}`).
///
/// With no query parameters the response includes every linked work. With
/// `work_ids` it includes only attachments for those exact ids, regardless
/// of paging or filtering options, and omits `next_cursor`. Any other listed
/// parameter, including `sort` alone, requests a page of up to 40 entries
/// by default.
#[utoipa::path(
    get,
    path = "/api/config/join/window",
    params(WindowQuery),
    responses(
        (status = 200, description = "The libraries this install is a branch of or holds a card for, and their books.", body = WindowBooks),
        (status = 400, description = "A query parameter, linked-work cursor, or attachment selection is invalid.", body = crate::http_error::ErrorDetail, example = json!({"error": "invalid_request", "detail": "invalid linked works cursor"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner (`forbidden`), the session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorAnswer, examples(
            ("forbidden" = (summary = "The user is not an active Owner.", value = json!({"error": "forbidden"}))),
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_join_window(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    query: Result<Query<WindowQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    if let Err(refused) = require_branch_admin(&state, caller).await {
        return refused;
    }
    let Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => {
            return join_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                &rejection.body_text(),
            )
        }
    };
    let store = state.library_snapshot().await;
    let bounded = query.q.is_some()
        || query.limit.is_some()
        || query.work_ids.is_some()
        || query.sort.is_some()
        || query.after.is_some()
        || query.host.is_some()
        || query.library_id.is_some()
        || query.yours.is_some();
    let before = if bounded {
        store.topic_counter(LiveTopic::Libraries).await.ok()
    } else {
        None
    };
    let links = match list_library_links(&store).await {
        Ok(links) => links,
        Err(err) => return crate::config_authority::events_error(err),
    };
    let cards = match bookclerk_control_plane::list_clerk_links(&store).await {
        Ok(cards) => cards,
        Err(err) => return crate::config_authority::events_error(err),
    };
    let mut next_cursor = None;
    let entries = if query
        .work_ids
        .as_deref()
        .is_some_and(|ids| WindowSnapshot::attachment_ids(ids).next().is_none())
    {
        Vec::new()
    } else if bounded {
        let snapshot = match bookclerk_control_plane::window_snapshot_for_links(
            &store, &links, &cards,
        )
        .await
        {
            Ok(view) => view,
            Err(err) => return crate::config_authority::events_error(err),
        };
        if let Some(ids) = query.work_ids {
            match snapshot.attachments(&ids) {
                Ok(entries) => entries,
                Err(err) => {
                    return join_error(StatusCode::BAD_REQUEST, "invalid_request", &err.to_string())
                }
            }
        } else {
            let search = WindowSearch::parse(query.q.as_deref().unwrap_or_default());
            let matches = |entry: &bookclerk_control_plane::WindowEntry| {
                search.matches(entry)
                    && entry.editions.iter().any(|edition| {
                        query
                            .library_id
                            .as_ref()
                            .is_none_or(|id| id == &edition.parent_library_id)
                            && query.host.as_ref().is_none_or(|host| {
                                url::Url::parse(&edition.owner_origin).is_ok_and(|url| {
                                    &url[url::Position::BeforeHost..url::Position::AfterPort]
                                        == host
                                })
                            })
                            && (!query.yours.unwrap_or(false) || edition.yours)
                    })
            };
            match snapshot.page(
                query.sort.unwrap_or_default().into(),
                query.after.as_deref(),
                query.limit.unwrap_or(40),
                matches,
            ) {
                Ok((entries, next)) => {
                    next_cursor = next;
                    entries
                }
                Err(err) => {
                    return join_error(StatusCode::BAD_REQUEST, "invalid_request", &err.to_string())
                }
            }
        }
    } else {
        match bookclerk_control_plane::window_view(&store).await {
            Ok(entries) => entries,
            Err(err) => return crate::config_authority::events_error(err),
        }
    };
    // Only a library this install holds a card for is asked with the card.
    let carded: std::collections::BTreeSet<&str> = cards
        .iter()
        .filter(|card| card.is_active())
        .map(|card| card.library_id.as_str())
        .collect();
    let books = entries
        .into_iter()
        .map(|entry| WindowEntryView {
            key: entry.key,
            work_id: entry.work_id,
            editions: entry
                .editions
                .into_iter()
                .map(|held| {
                    let edition = held.edition;
                    // A work the library knows by edition only cannot be
                    // asked for by work.
                    let askable = carded.contains(held.parent_library_id.as_str())
                        && !held.work_ref.starts_with("edition-");
                    let from = match edition.availability {
                        bookclerk_node_proto::Availability::Reachable => {
                            Some(ClerkRequestFrom::Branch)
                        }
                        bookclerk_node_proto::Availability::Owned => {
                            held.copy.is_none().then_some(ClerkRequestFrom::Library)
                        }
                    };
                    let request = from.filter(|_| askable).map(|from| WindowRequestView {
                        work_id: held.work_ref.clone(),
                        from,
                    });
                    let meta = edition.metadata;
                    WindowEditionView {
                        library_id: held.parent_library_id,
                        owner_origin: held.owner_origin,
                        store: edition.store,
                        marketplace: edition.marketplace,
                        product_id: edition.product_id,
                        formats: edition
                            .formats
                            .iter()
                            .map(|format| match format {
                                bookclerk_node_proto::LookupFormat::Audio => "audio".to_string(),
                                bookclerk_node_proto::LookupFormat::Pdf => "pdf".to_string(),
                            })
                            .collect(),
                        title: meta.title,
                        subtitle: meta.subtitle,
                        authors: meta.authors,
                        narrators: meta.narrators,
                        series: meta.series,
                        series_index: meta.series_index,
                        length_minutes: meta.length_minutes,
                        yours: held.yours,
                        request,
                    }
                })
                .collect(),
        })
        .collect();
    let libraries: Vec<_> = links
        .iter()
        .filter(|link| link.is_active())
        .map(link_json)
        .collect();
    let cards: Vec<_> = cards
        .iter()
        .filter(|card| card.is_active())
        .map(crate::clerk_link::api::clerk_link_json)
        .collect();
    #[cfg(any(test, feature = "test-support"))]
    crate::test_support::before_window_revision_check().await;
    let revision = match before {
        Some(revision)
            if store.topic_counter(LiveTopic::Libraries).await.ok() == Some(revision) =>
        {
            use sha2::{Digest, Sha256};

            let viewer = match caller {
                UserCaller::Operator => None,
                UserCaller::User { user_id } => Some(user_id),
            };
            // Include the actual links and cards: a link update can be visible before
            // its liveness notice. A reopened store or different viewer starts fresh.
            serde_json::to_vec(&(store.browse_epoch(), viewer, revision, &libraries, &cards))
                .ok()
                .map(|context| hex::encode(Sha256::digest(context)))
        }
        _ => None,
    };
    let mut answer = Json(WindowBooks {
        revision,
        next_cursor,
        libraries,
        cards,
        books,
    })
    .into_response();
    // The person's books: never kept by a shared cache.
    answer.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    answer
}

/// Retires the patron link `person` held to `library_id`, now that the
/// branch's own link binds them: it keeps their state in step, so the
/// patron link's reader, token and session at the library end at once
/// rather than on its next dial.
async fn retire_bound_patron_link(
    store: &bookclerk_library::LibraryStore,
    library_id: &str,
    person: i64,
) {
    let link = match bookclerk_control_plane::load_patron_link(store, library_id, person).await {
        Ok(Some(link)) => link,
        Ok(None) => return,
        Err(err) => {
            tracing::warn!(%library_id, error = %err, "could not read the bound person's patron link");
            return;
        }
    };
    match crate::clerk_link::patrons::retire_patron_link(store, &link).await {
        Ok(Some(pending)) => pending.spawn(),
        Ok(None) => {}
        Err(err) => {
            tracing::warn!(%library_id, error = %err, "could not retire the bound person's patron link");
        }
    }
}
