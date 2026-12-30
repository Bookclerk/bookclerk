use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Acquire / download state for a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AcquireStatus {
    /// Title has not been queued or downloaded yet.
    #[default]
    NotAcquired,
    /// Title is waiting in the acquire queue.
    Queued,
    /// Acquire pipeline is actively downloading this title.
    Downloading,
    /// Primary audio artifact is stored and library status is liberated.
    Acquired,
    /// Last acquire attempt failed; see the edition's `error_message`.
    Error,
}

/// Held work counts per [`AcquireStatus`], read in one grouped query
/// (see `LibraryStore::count_works_by_status`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AcquireStatusCounts {
    /// Every work, including any with a status this build does not know.
    pub total: i64,
    /// Works in [`AcquireStatus::NotAcquired`].
    pub not_acquired: i64,
    /// Works in [`AcquireStatus::Queued`].
    pub queued: i64,
    /// Works in [`AcquireStatus::Downloading`].
    pub downloading: i64,
    /// Works in [`AcquireStatus::Acquired`].
    pub acquired: i64,
    /// Works in [`AcquireStatus::Error`].
    pub error: i64,
}

impl AcquireStatus {
    /// Every status, in pipeline order (the `edition_acquisitions.status`
    /// CHECK lists the same strings).
    pub const ALL: [Self; 5] = [
        Self::NotAcquired,
        Self::Queued,
        Self::Downloading,
        Self::Acquired,
        Self::Error,
    ];

    /// Returns the canonical snake_case / lowercase wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotAcquired => "not_acquired",
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Acquired => "acquired",
            Self::Error => "error",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "not_acquired" => Some(Self::NotAcquired),
            "queued" => Some(Self::Queued),
            "downloading" => Some(Self::Downloading),
            "acquired" => Some(Self::Acquired),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    /// Classic EF `LiberatedStatus` integer.
    #[must_use]
    pub fn to_classic(self) -> i32 {
        match self {
            Self::Acquired => 1,
            Self::Error => 2,
            Self::Downloading | Self::Queued => 0x1000,
            Self::NotAcquired => 0,
        }
    }

    /// Parse classic EF `LiberatedStatus` integer.
    #[must_use]
    pub fn from_classic(status: i64) -> Self {
        match status {
            1 => Self::Acquired,
            2 => Self::Error,
            0x1000 => Self::Downloading,
            _ => Self::NotAcquired,
        }
    }
}

pub use bookclerk_storefront::content_kind::{is_episode, is_podcast_parent};

/// True when the title can be downloaded (classic `WithoutParents`).
#[must_use]
pub fn is_downloadable(content_kind: &str) -> bool {
    !is_podcast_parent(content_kind)
}

/// Classic EF `ContentType` enum value.
#[must_use]
pub fn content_kind_to_classic(content_kind: &str) -> i32 {
    if is_episode(content_kind) {
        2 // Episode
    } else if is_podcast_parent(content_kind) {
        4 // Parent
    } else {
        1 // Product
    }
}

/// Map classic EF `ContentType` to bookclerk `content_kind`.
#[must_use]
pub fn content_kind_from_classic(content_type: i64) -> String {
    match content_type {
        2 => String::from("episode"),
        4 => String::from("podcast"),
        _ => String::from("book"),
    }
}

/// Account row stored in the Bookclerk DB.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// Provenance-qualified PluginKey that owns this account. Any instance
    /// of that plugin, on any node, may act for it.
    pub plugin_key: String,
    /// Store or operator account id, unique within one plugin key.
    pub account_id: String,
    /// Display alias of the owning plugin (`audible`, `libro`, …).
    pub source: String,
    /// Store marketplace / locale code (for example `us`, `uk`).
    pub marketplace: String,
    /// Optional operator-facing display label.
    pub label: Option<String>,
    /// When nonzero/true, scheduled scans include this account.
    pub scan_enabled: bool,
    /// `active` or `revoked` (credentials and holdings removed; books retained).
    #[serde(default = "default_connection_status")]
    pub connection_status: String,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: DateTime<Utc>,
}

/// Serde default for account `connection_status` when the column is missing (`active`).
fn default_connection_status() -> String {
    String::from("active")
}

/// Portal identity bound to an external provider user (e.g. ABS).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortalIdentity {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// External identity or integration provider id (for example ABS).
    pub provider: String,
    /// User id at the external provider.
    pub external_user_id: String,
    /// Optional operator-facing display label.
    pub label: Option<String>,
    /// First-party user this external identity is linked to (Phase 1).
    pub user_id: Option<i64>,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
    /// Last HTTPS profile picture URL from the identity provider, when any.
    pub picture_url: Option<String>,
}

/// IdP-supplied avatar available as a profile-picture choice.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSsoPicture {
    /// `portal_identities.id` this picture belongs to.
    pub identity_id: i64,
    /// Identity-broker id (`oidc:google`, `oidc:github`, …).
    pub provider: String,
    /// HTTPS URL to display (hotlinked from the IdP / CDN).
    pub picture_url: String,
    /// Most recent portal session activity for this identity, when any.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// First-party user role (`owner` | `administrator` | `member`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    /// Library super-user: may elevate to Operator after password re-auth.
    Owner,
    /// Library / user administration without Operator elevation.
    Administrator,
    /// Library member with scoped portal access (no operator token).
    Member,
}

impl UserRole {
    /// Returns the canonical snake_case / lowercase wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Administrator => "administrator",
            Self::Member => "member",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "owner" => Some(Self::Owner),
            "administrator" => Some(Self::Administrator),
            "member" => Some(Self::Member),
            _ => None,
        }
    }

    /// Whether this role is `min` or above it: an Owner is above an
    /// Administrator, who is above a Member.
    ///
    /// # Arguments
    ///
    /// * `min` - The lowest role that passes.
    #[must_use]
    pub fn reaches(self, min: Self) -> bool {
        match min {
            Self::Member => true,
            Self::Administrator => self.is_privileged(),
            Self::Owner => self == Self::Owner,
        }
    }

    /// Whether this role may provision users and manage the host library.
    #[must_use]
    pub fn is_privileged(self) -> bool {
        matches!(self, Self::Owner | Self::Administrator)
    }

    /// Whether this role may elevate to a short-lived Operator session.
    #[must_use]
    pub fn can_elevate(self) -> bool {
        matches!(self, Self::Owner)
    }

    /// Whether this role reaches the node administration routes even while
    /// the user owns no node (Administrator, Owner). A Member reaches them
    /// once they own a node: owning a node does not require a role.
    #[must_use]
    pub fn can_administer_owned_nodes(self) -> bool {
        matches!(self, Self::Owner | Self::Administrator)
    }
}

impl std::fmt::Display for UserRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// First-party user status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum UserStatus {
    /// Account may sign in and use the portal.
    Active,
    /// Account is blocked from new sessions.
    Disabled,
}

impl UserStatus {
    /// Returns the canonical snake_case / lowercase wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

/// First-party Bookclerk user (security principal for portal paths).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// First-party role (`owner`, `administrator`, or `member`).
    pub role: UserRole,
    /// Lifecycle status for the row (user, request, …).
    pub status: UserStatus,
    /// Human-readable name shown in the UI.
    pub display_name: Option<String>,
    /// Local username for password login, when set.
    pub login_name: Option<String>,
    /// Optional contact email (notifications / magic-link invites later).
    pub email: Option<String>,
    /// Whether a local password hash is stored for this user.
    pub has_password: bool,
    /// Incremented to invalidate existing sessions after security changes.
    pub security_version: i64,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: DateTime<Utc>,
    /// Last authenticated portal activity (RFC 3339); survives session expiry.
    #[serde(default)]
    pub last_seen_at: Option<DateTime<Utc>>,
    /// Explicit picture choice (`monogram` / `gravatar` / `upload` / `sso:{id}`); `None` is auto.
    #[serde(default)]
    pub avatar_source: Option<String>,
    /// True when a TOTP authenticator has been confirmed for local password login.
    #[serde(default)]
    pub totp_enabled: bool,
    /// True when `email` was proven by a link sent to it (an emailed
    /// invite or a verification link) and has not changed since.
    #[serde(default)]
    pub email_verified: bool,
}

/// Registered OIDC authorization-server client (Bookclerk as IdP).
#[derive(Debug, Clone)]
pub struct OidcClientRecord {
    /// Surrogate primary key.
    pub id: i64,
    /// Public client_id used at authorize / token.
    pub client_id: String,
    /// Hash of the client secret; `None` for public PKCE clients.
    pub client_secret_hash: Option<String>,
    /// Allowed OAuth redirect URIs.
    pub redirect_uris: Vec<String>,
    /// Operator-facing display name.
    pub name: Option<String>,
    /// When true, token responses include a refresh token.
    pub issue_refresh_token: bool,
    /// Scopes this client may be granted (`openid`, `profile`, `email`, …).
    pub allowed_scopes: Vec<String>,
    /// When true, authorize and token endpoints accept this client.
    pub enabled: bool,
    /// Plugin id that owns this client; `None` for operator-created clients.
    pub plugin_id: Option<String>,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: String,
}

impl OidcClientRecord {
    /// True when a client secret hash is stored (confidential client).
    #[must_use]
    pub fn has_secret(&self) -> bool {
        self.client_secret_hash
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
    }

    /// True when a plugin owns this client's identity and redirect URIs.
    #[must_use]
    pub fn is_plugin_provided(&self) -> bool {
        self.plugin_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
    }
}

/// Stored WebAuthn credential (passkey JSON plus the label shown in Settings).
#[derive(Debug, Clone)]
pub struct StoredPasskey {
    /// Surrogate primary key.
    pub id: i64,
    /// Base64url credential id.
    pub credential_id: String,
    /// Serialized `webauthn_rs` passkey JSON.
    pub passkey_json: String,
    /// Label chosen at registration; `None` for rows created before names existed.
    pub name: Option<String>,
}

/// Storefront / integration connection summary for admin user lists.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UserIntegrationHint {
    /// Content-source or integration plugin id (`audible`, `libro`, …).
    #[schema(example = "audible")]
    pub source: String,
    /// Store or operator account id this row belongs to.
    #[schema(example = "sam@example.com")]
    pub account_id: String,
    /// Optional operator-facing account label.
    #[schema(example = "Sam's Audible")]
    pub label: Option<String>,
}

/// Recent unfinished listening hint for admin user lists.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UserListeningHint {
    /// Title of the work being listened to, when the library knows it.
    #[schema(example = "The Left Hand of Darkness")]
    pub title: Option<String>,
    /// Integration / storefront provider id.
    #[schema(example = "audiobookshelf")]
    pub provider: String,
    /// RFC 3339 time of the last playback update.
    #[schema(example = "2026-10-28T09:12:44Z")]
    pub last_listened_at: DateTime<Utc>,
}

/// Presence + connection extras for administrator user management.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserPresenceExtras {
    /// True when the user has a non-expired portal session.
    pub online: bool,
    /// Most recent unfinished listen within the listening window, if any.
    pub listening: Option<UserListeningHint>,
    /// Linked storefront / integration accounts across portal identities.
    pub integrations: Vec<UserIntegrationHint>,
    /// Most recent *unexpired* portal session activity (RFC 3339), when known.
    pub last_active_at: Option<DateTime<Utc>>,
}

/// Invite ticket for provisioning a User (token plaintext never stored).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInviteRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// SHA-256 hex digest of the opaque token (plaintext never stored).
    pub token_hash: String,
    /// First-party role (`administrator` or `member`).
    pub role: UserRole,
    /// Local username for password login, when set.
    pub login_name: Option<String>,
    /// Human-readable name shown in the UI.
    pub display_name: Option<String>,
    /// RFC 3339 expiry for the ticket, session, or code.
    pub expires_at: DateTime<Utc>,
    /// RFC 3339 time when the ticket/invite was redeemed, if any.
    pub redeemed_at: Option<DateTime<Utc>>,
    /// Actor that created the row (user id or operator label).
    pub created_by: String,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
}

/// Durable operator session metadata (hashed token is never exposed).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperatorSessionRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// RFC 3339 expiry for the ticket, session, or code.
    pub expires_at: DateTime<Utc>,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
    /// RFC 3339 time of the last authenticated use of this session.
    pub last_used_at: Option<DateTime<Utc>>,
    /// User id that elevated into this operator session, if any.
    pub elevated_from_user_id: Option<i64>,
    /// User id being impersonated by this operator session, if any.
    pub impersonating_user_id: Option<i64>,
    /// Raw User-Agent captured at session mint (optional).
    pub user_agent: Option<String>,
    /// Best-effort device class (`desktop` / `mobile` / `tablet` / `api`).
    pub device_type: Option<String>,
    /// Best-effort OS / client label (`Windows`, `Android`, `API`, …).
    pub client_label: Option<String>,
}

/// Where a user's session token is presented.
///
/// A token works only in its own place: a browser token only as the session
/// cookie, a library card only as `Authorization: Bookclerk-Clerk`, and a
/// player card's tokens only on the `/player` API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum PortalSessionKind {
    /// A browser's session cookie.
    Browser,
    /// A library card: a clerk that shows the user's books from this
    /// library without joining it as a node.
    Clerk,
    /// A player library card: an audiobook player app signed in to the
    /// `/player` API. Its tokens live in `player_card_tokens`; the row's
    /// own token hash is never handed out.
    Player,
    /// A patron link: a branch keeps the user's own state in step with
    /// this library over the clerk socket, and may do nothing else with it
    /// (`bookclerk_node_proto::PERSON_SYNC_SCOPE`).
    #[serde(rename = "person_sync")]
    PersonSync,
}

impl PortalSessionKind {
    /// Returns the column value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Clerk => "clerk",
            Self::Player => "player",
            Self::PersonSync => "person_sync",
        }
    }

    /// Parses the column value; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "browser" => Some(Self::Browser),
            "clerk" => Some(Self::Clerk),
            "player" => Some(Self::Player),
            "person_sync" => Some(Self::PersonSync),
            _ => None,
        }
    }
}

/// Portal session row for session lists (includes hash for current-session match).
#[derive(Debug, Clone)]
pub struct PortalSessionRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// SHA-256 hex of the session token (never serialized to clients).
    pub token_hash: String,
    /// RFC 3339 created timestamp.
    pub created_at: String,
    /// RFC 3339 expiry timestamp.
    pub expires_at: String,
    /// RFC 3339 last-used timestamp, when known.
    pub last_used_at: Option<String>,
    /// Raw User-Agent captured at session mint (optional).
    pub user_agent: Option<String>,
    /// Best-effort device class.
    pub device_type: Option<String>,
    /// Best-effort OS / client label; for a library card, the name the
    /// clerk gave itself.
    pub client_label: Option<String>,
    /// Where the token is presented.
    pub kind: PortalSessionKind,
}

/// Security audit event (elevate / impersonate / login / provision).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityAuditEvent {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// RFC 3339 timestamp of the audit event.
    pub at: DateTime<Utc>,
    /// Actor label (user id, operator, or system).
    pub actor: String,
    /// Audit action verb (for example `login`, `rotate_token`).
    pub action: String,
    /// JSON object with structured event details (no secrets).
    pub detail_json: Option<String>,
}

/// Claim ticket metadata (token plaintext is never stored).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimTicketRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// SHA-256 hex digest of the opaque token (plaintext never stored).
    pub token_hash: String,
    /// Foreign key to `portal_identities.id`.
    pub identity_id: Option<i64>,
    /// RFC 3339 expiry for the ticket, session, or code.
    pub expires_at: DateTime<Utc>,
    /// RFC 3339 time when the ticket/invite was redeemed, if any.
    pub redeemed_at: Option<DateTime<Utc>>,
    /// Actor that created the row (user id or operator label).
    pub created_by: String,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
    /// The address account mail sent this ticket to, when it was emailed.
    pub emailed_to: Option<String>,
}

/// Link between a portal identity and a bookstore account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountLinkRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// Foreign key to `portal_identities.id`.
    pub identity_id: i64,
    /// Provenance-qualified PluginKey that owns the account.
    pub plugin_key: String,
    /// Store or operator account id this row belongs to.
    pub account_id: String,
    /// Display alias of the owning plugin (`audible`, `libro`, …).
    pub source: String,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
}

/// Canonical work spanning one or more ownership rows / editions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkRecord {
    /// Work id (UUID).
    pub id: String,
    /// Stored work kind (`book`, `podcast_show`, `podcast_episode`, `drama`).
    pub kind: String,
    /// Display title.
    pub title: String,
    /// The show a podcast episode belongs to.
    pub parent_work_id: Option<String>,
    /// Its authors, in billing order. Whoever adapted the work is credited
    /// on it too and is not named here.
    pub credits: Vec<String>,
    /// Narrators credited on the work's expressions, each named once.
    pub narrators: Vec<String>,
    /// Names of the series the work belongs to.
    pub series: Vec<String>,
    /// Blurb / synopsis text (may contain HTML).
    pub description: Option<String>,
    /// Subject / topic tags from enrichment (serialized).
    pub subjects: Option<String>,
    /// Store category / genre path list (serialized).
    pub categories: Option<String>,
    /// HTTPS URL for cover art when known.
    pub cover_url: Option<String>,
    /// When the row was inserted.
    pub created_at: DateTime<Utc>,
    /// When the row was last modified.
    pub updated_at: DateTime<Utc>,
}

/// A storefront account that holds a work, as a [`TasteTitle`] lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TasteHolder {
    /// The account's plugin key.
    pub plugin_key: String,
    /// The account id at that plugin.
    pub account_id: String,
    /// The account's storefront id (`accounts.source`), lowercase.
    pub source: String,
    /// The newest purchase date of any listing of the work on this
    /// account, so a patron's taste dates a work by their own purchase
    /// rather than another patron's.
    #[serde(default)]
    pub purchased_at: Option<DateTime<Utc>>,
    /// How this account came by a dramatisation of the work; `None` when
    /// it holds none ([`TasteTitle::dramatised`] speaks for the library).
    pub dramatised: Option<HeldAs>,
    /// How this account came by a recording of the work that is no
    /// dramatisation; `None` when it holds none.
    pub narrated: Option<HeldAs>,
}

/// How the library came by a recording, as evidence of what its people
/// choose. Ordered by how much it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldAs {
    /// It cost nothing to add: included with a membership, given away or
    /// on loan.
    Included,
    /// Someone bought it, or brought in a copy of their own.
    Bought,
}

/// One work the library holds, as Discover reads it for taste and seeds.
///
/// Bibliographic fields come from the work (credits, series, subjects) and
/// from a representative edition and store listing: one whose edition has
/// files, else the most recently bought. The work's synopsis is not part
/// of it: a reader that needs one loads the work (a taste does for its
/// seed works only).
///
/// The library stores these per work (`taste_work_rows`) as JSON: a
/// change to the fields or to how one is derived bumps
/// `TASTE_ROWS_LAYOUT`. The person's
/// fields (`is_finished`, ratings, `tags`) start empty and are filled from
/// `user_title_state` for whichever people the reader asks about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TasteTitle {
    /// The work (`works.id`); the title's identity.
    pub work_id: String,
    /// The representative edition (`editions.id`).
    pub edition_id: String,
    /// Plugin key of the representative listing's store.
    pub plugin_key: String,
    /// Storefront id of that store (an account's `source`), lowercase.
    pub source: String,
    /// The representative listing's product id at its store.
    pub product_id: String,
    /// The representative listing's stored marketplace.
    pub marketplace: String,
    /// The representative edition's ASIN, when it has one.
    pub asin: Option<String>,
    /// The representative edition's ISBN, when it has one.
    pub isbn: Option<String>,
    /// The work's title.
    pub title: String,
    /// The edition's subtitle, when known.
    pub subtitle: Option<String>,
    /// Names credited on the work (authors first), comma-separated.
    pub authors: Option<String>,
    /// Narrators credited on the work's expressions, comma-separated.
    pub narrators: Option<String>,
    /// The first series the work belongs to.
    pub series: Option<String>,
    /// The work's position in that series as printed (`"3"`, `"2.5"`).
    pub series_index: Option<String>,
    /// The representative store's own id for the series, when it gave one.
    pub series_store_id: Option<String>,
    /// The edition's first credited publisher.
    pub publisher: Option<String>,
    /// Store categories (serialized), from the listing or the work.
    pub categories: Option<String>,
    /// Subject tags of the work (serialized), when enriched.
    pub subjects: Option<String>,
    /// The expression's language, when known.
    pub language: Option<String>,
    /// Cover art URL of the edition, else of the work.
    pub cover_url: Option<String>,
    /// The edition's running time in minutes, when known.
    pub length_minutes: Option<i64>,
    /// The edition's publication date as given, when known.
    pub published_at: Option<String>,
    /// Whether the expression is abridged.
    pub is_abridged: bool,
    /// How the library came by a dramatisation of the work; `None` when it
    /// holds none. A listing is one when its expression is, or when its
    /// title, subtitle or narrators say so.
    pub dramatised: Option<HeldAs>,
    /// How the library came by a recording of the work that is no
    /// dramatisation; `None` when it holds none.
    pub narrated: Option<HeldAs>,
    /// Whether the work is a podcast show or episode.
    pub is_podcast: bool,
    /// The newest purchase date of any listing of the work, whichever
    /// listing represents it.
    pub purchased_at: Option<DateTime<Utc>>,
    /// Whether the representative edition has files at a destination.
    pub acquired: bool,
    /// The accounts that hold any edition of the work, by plugin and id.
    pub holders: Vec<TasteHolder>,
    /// Whether the people asked about finished the work.
    pub is_finished: bool,
    /// Their mean overall rating (0 to 5), when any gave one.
    pub rating_overall: Option<f32>,
    /// Their mean narration rating (0 to 5), when any gave one.
    pub rating_performance: Option<f32>,
    /// Their mean story rating (0 to 5), when any gave one.
    pub rating_story: Option<f32>,
    /// Their tags, space-separated, each once.
    pub tags: Option<String>,
}

/// One user's own state for one work (`user_title_state`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserTitleState {
    /// The user (`users.id`) the state belongs to.
    pub user_id: i64,
    /// The work (`works.id`) the state is about.
    pub work_id: String,
    /// Whether the user finished the work.
    pub is_finished: bool,
    /// The user's overall rating (0 to 5), when given.
    pub rating_overall: Option<f64>,
    /// The user's narration rating (0 to 5), when given.
    pub rating_performance: Option<f64>,
    /// The user's story rating (0 to 5), when given.
    pub rating_story: Option<f64>,
    /// The user's tags, as one serialized string, when any.
    pub tags: Option<String>,
    /// Where the user is with the work; `None` when it is on no shelf.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading_status: Option<ReadingShelf>,
    /// The day the user started the work, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_on: Option<String>,
    /// The day the user finished the work, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_on: Option<String>,
    /// When the state was last written.
    pub updated_at: DateTime<Utc>,
}

/// Where a person is with a work (`user_title_state.reading_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingShelf {
    /// Wants to read it.
    WantToRead,
    /// Reading or listening now.
    Reading,
    /// Read it.
    Read,
    /// Stopped without finishing.
    DidNotFinish,
}

impl ReadingShelf {
    /// Every shelf, in the order a picker lists them.
    pub const ALL: [Self; 4] = [
        Self::WantToRead,
        Self::Reading,
        Self::Read,
        Self::DidNotFinish,
    ];

    /// The stored text.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WantToRead => "want_to_read",
            Self::Reading => "reading",
            Self::Read => "read",
            Self::DidNotFinish => "did_not_finish",
        }
    }

    /// The shelf a stored text names; `None` for any other text.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|shelf| shelf.as_str() == text)
    }
}

/// Listening progress snapshot from an external player (e.g. AudioBookshelf).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListeningProgressRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// Foreign key to `portal_identities.id`.
    pub identity_id: Option<i64>,
    /// External identity or integration provider id (for example ABS).
    pub provider: String,
    /// User id at the external provider.
    pub external_user_id: String,
    /// The work the item resolved to through its identifiers.
    pub work_id: String,
    /// The edition the item's identifiers name, when exactly one does.
    pub edition_id: Option<String>,
    /// Provider-native listening-progress item id.
    pub external_item_id: String,
    /// Fractional progress 0.0–1.0 when the provider reports it.
    pub progress: Option<f64>,
    /// Current playback position within the title, in seconds.
    pub current_time_seconds: Option<f64>,
    /// Total duration in seconds when known.
    pub duration_seconds: Option<f64>,
    /// Whether the listener marked the title finished (0/1 or bool).
    pub is_finished: bool,
    /// RFC 3339 time of the last playback update.
    pub last_listened_at: Option<DateTime<Utc>>,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: DateTime<Utc>,
}

/// Wishlist row status (`open` while wishlisted; `cancelled` after un-wishlist).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    /// Wishlist item is still open (not fulfilled/cancelled).
    #[default]
    Open,
    /// Request cancelled by the requester or operator.
    Cancelled,
}

impl RequestStatus {
    /// Returns the canonical snake_case / lowercase wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "open" => Some(Self::Open),
            // Legacy triage statuses collapse to cancelled (no approval flow).
            "cancelled" | "approved" | "acquired" | "rejected" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// Per-storefront catalog/pricing snapshot attached to a wishlist row.
#[derive(Debug, Clone, Serialize, Deserialize, Default, utoipa::ToSchema)]
pub struct TitleRequestSourceRecord {
    /// Surrogate primary key assigned by the database.
    #[schema(example = 88)]
    pub id: i64,
    /// Foreign key to `title_requests.id`.
    #[schema(example = 31)]
    pub title_request_id: i64,
    /// Content-source plugin id (`audible`, `libro`, …).
    #[schema(example = "libro")]
    pub source: String,
    /// Storefront product id (ASIN, ISBN, UUID, …).
    #[schema(example = "9780441478125")]
    pub product_id: String,
    /// Display title of the work or edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "The Left Hand of Darkness")]
    pub title: Option<String>,
    /// Optional subtitle from bibliographic metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "A Hainish Novel")]
    pub subtitle: Option<String>,
    /// Comma-separated or JSON author list from the storefront.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Ursula K. Le Guin")]
    pub authors: Option<String>,
    /// Comma-separated or JSON narrator list when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "George Guidall")]
    pub narrators: Option<String>,
    /// Series name when the title belongs to a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Hainish Cycle")]
    pub series: Option<String>,
    /// Position within the series (storefront string form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "4")]
    pub series_index: Option<String>,
    /// Amazon ASIN when known; otherwise null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "B002V0QK4C")]
    pub asin: Option<String>,
    /// ISBN-10/13 when known; otherwise null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "9780441478125")]
    pub isbn: Option<String>,
    /// Blurb / synopsis text (may contain HTML).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "An envoy to the planet Gethen must win the trust of a people who have no fixed gender."
    )]
    pub description: Option<String>,
    /// Publisher name from metadata enrichment or the storefront.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Blackstone Publishing")]
    pub publisher: Option<String>,
    /// Runtime in whole minutes when the storefront reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 560)]
    pub length_minutes: Option<i64>,
    /// Publication date string from the storefront or enrichment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2005-06-21")]
    pub published_at: Option<String>,
    /// Storefront category / genre path list (serialized).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Science Fiction & Fantasy > Science Fiction")]
    pub categories: Option<String>,
    /// BCP-47 or storefront language code when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "en")]
    pub language: Option<String>,
    /// HTTPS URL for cover art when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://images.example.com/covers/9780441478125.jpg")]
    pub cover_url: Option<String>,
    /// Storefront product or purchase URL when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://libro.fm/audiobooks/9780441478125")]
    pub url: Option<String>,
    /// Observed price in minor currency units, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 2499)]
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code for price fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "USD")]
    pub currency: Option<String>,
    /// Storefront-formatted price string for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$24.99")]
    pub price_label: Option<String>,
    /// List/MSRP price in minor units, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 2999)]
    pub list_price_cents: Option<i64>,
    /// Storefront-formatted list price for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$29.99")]
    pub list_price_label: Option<String>,
    /// Member/subscriber price in minor units, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 1499)]
    pub member_price_cents: Option<i64>,
    /// Storefront-formatted member price for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$14.99")]
    pub member_price_label: Option<String>,
    /// RFC 3339 time when this storefront snapshot was observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-10-29T10:12:00Z")]
    pub observed_at: Option<DateTime<Utc>>,
    /// RFC 3339 timestamp when the row was inserted.
    #[schema(example = "2026-10-29T10:12:00Z")]
    pub created_at: DateTime<Utc>,
    /// RFC 3339 timestamp when the row was last modified.
    #[schema(example = "2026-10-29T10:14:22Z")]
    pub updated_at: DateTime<Utc>,
}

/// Storefront edition key for wishlist / queue payloads.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct WishlistStoreEdition {
    /// Content-source plugin id (`audible`, `libro`, …).
    #[schema(example = "libro")]
    pub source: String,
    /// Storefront product id (ASIN, ISBN, UUID, …).
    #[schema(example = "9780441478125")]
    pub product_id: String,
}

/// Snapshotted purchase link/price for a wishlist title.
#[derive(Debug, Clone, Serialize, Deserialize, Default, utoipa::ToSchema)]
pub struct WishlistPurchaseHint {
    /// Content-source plugin id (`audible`, `libro`, …).
    #[schema(example = "libro")]
    pub source: String,
    /// Storefront product id (ASIN, ISBN, UUID, …).
    #[schema(example = "9780441478125")]
    pub product_id: String,
    /// Display title of the work or edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "The Left Hand of Darkness")]
    pub title: Option<String>,
    /// Storefront product or purchase URL when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://libro.fm/audiobooks/9780441478125")]
    pub url: Option<String>,
    /// Observed price in minor currency units, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 2499)]
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code for price fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "USD")]
    pub currency: Option<String>,
    /// Storefront-formatted price string for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$24.99")]
    pub price_label: Option<String>,
    /// List/MSRP price in minor units, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 2999)]
    pub list_price_cents: Option<i64>,
    /// Storefront-formatted list price for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$29.99")]
    pub list_price_label: Option<String>,
    /// Member/subscriber price in minor units, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 1499)]
    pub member_price_cents: Option<i64>,
    /// Storefront-formatted member price for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$14.99")]
    pub member_price_label: Option<String>,
}

impl WishlistPurchaseHint {
    /// Removes the hint's store link and every price it carries, keeping
    /// the store and product id, for a patron whose "See prices and store
    /// links" member control is off.
    pub fn hide_price_and_link(&mut self) {
        self.url = None;
        self.price_cents = None;
        self.currency = None;
        self.price_label = None;
        self.list_price_cents = None;
        self.list_price_label = None;
        self.member_price_cents = None;
        self.member_price_label = None;
    }
}

/// How well a book goes with a person's taste, as the percent shown beside
/// it: 0 to 100.
///
/// Absent wherever the match is not known (no taste yet, no embedding
/// model, a book that has no vector). Unknown is never 0.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
)]
#[serde(try_from = "u8", into = "u8")]
#[schema(value_type = u8, minimum = 0, maximum = 100, example = 83)]
pub struct MatchPercent(u8);

impl MatchPercent {
    /// The whole percent nearest `percent`, held within 0 to 100; 0 for a
    /// value that is not a number.
    #[must_use]
    pub fn nearest(percent: f32) -> Self {
        // Within 0..=100 after the clamp; not-a-number casts to 0.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let whole = percent.round().clamp(0.0, 100.0) as u8;
        Self(whole)
    }

    /// The percent.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl From<MatchPercent> for u8 {
    fn from(percent: MatchPercent) -> Self {
        percent.0
    }
}

impl TryFrom<u8> for MatchPercent {
    type Error = String;

    fn try_from(percent: u8) -> std::result::Result<Self, String> {
        if percent > 100 {
            return Err(format!("{percent} is not a percent"));
        }
        Ok(Self(percent))
    }
}

/// A name a plugin wished for a book by, kept with the wish so the same name
/// finds it again before a store has placed the book, or when none can.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WishName {
    /// An ASIN, as [`bookclerk_resolve::normalize_identifier`] writes it.
    Asin(String),
    /// An ISBN, as [`bookclerk_resolve::normalize_identifier`] writes it.
    Isbn(String),
    /// A store's product.
    Product {
        /// Provenance-qualified PluginKey of the store.
        plugin_key: String,
        /// The store's own product id.
        product_id: String,
    },
}

/// The price a patron waits for before buying a wished book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetPrice {
    /// Price in minor units of the currency.
    #[schema(minimum = 0, example = 500)]
    pub price_cents: i64,
    /// ISO 4217 currency code, in upper case. Only prices in it count.
    #[schema(example = "USD")]
    pub currency: String,
}

/// Personal wishlist row (also contributes to the shared global queue while open).
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TitleRequestRecord {
    /// Surrogate primary key assigned by the database.
    #[schema(example = 31)]
    pub id: i64,
    /// Stable UUID for this row (API / foreign-key identity).
    #[schema(example = "7c1e5a2b-3d4f-4e6a-9b8c-0d1e2f3a4b5c")]
    pub uuid: String,
    /// Foreign key to `portal_identities.id`.
    #[schema(example = 7)]
    pub identity_id: Option<i64>,
    /// Display title: the title of the wish's work.
    #[schema(example = "The Left Hand of Darkness")]
    pub title: String,
    /// Comma-separated authors: the work's author credits in billing order.
    #[schema(example = "Ursula K. Le Guin")]
    pub authors: Option<String>,
    /// Amazon ASIN from the wish's storefront sources, when one carries it.
    #[schema(example = "B002V0QK4C")]
    pub asin: Option<String>,
    /// ISBN-10/13 from the wish's storefront sources, when one carries it.
    #[schema(example = "9780441478125")]
    pub isbn: Option<String>,
    /// Free-form operator or requester notes.
    #[schema(example = "Book club pick for March")]
    pub notes: Option<String>,
    /// Lifecycle status for the row (user, request, …).
    pub status: RequestStatus,
    /// Bibliographic card key (`isbn:…` / `asin:…` / `soft:…`) clients use
    /// to match a wish to a catalog card. Derived from the work's title and
    /// authors and the sources' identifiers on every read, never stored.
    #[serde(default)]
    #[schema(example = "isbn:9780441478125")]
    pub work_key: String,
    /// The work the wish is for; wishes for one work in one kind of
    /// recording are one queue entry.
    #[schema(example = "7c1e9a2b-3d4f-4e5a-9b6c-8d7e0f1a2b3c")]
    pub work_id: String,
    /// The kind of recording the wish is for: the track of the edition it
    /// names. Only a holding of that track satisfies it (owning the
    /// narrated book leaves a wish for the dramatised one open). Absent
    /// when the wish names no edition, so any recording satisfies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<crate::RecordingTrack>,
    /// The edition the wish named, when the library knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "0b8e3f2a-5c1d-5e7f-9a2b-4c6d8e0f1a3b")]
    pub edition_id: Option<String>,
    /// Edition (`editions.id`) the library holds once the wishlist item is fulfilled.
    #[schema(example = "3f2c0d7e-9d4b-4a62-8b1e-6d0f7c2a9b31")]
    pub resolved_edition_id: Option<String>,
    /// HTTPS URL for cover art when known.
    #[schema(example = "https://images.example.com/covers/9780441478125.jpg")]
    pub cover_url: Option<String>,
    /// Same-origin path of this cover's processed images, set by the daemon
    /// when `cover_url` is an `https` URL. Append `/128`
    /// (thumbnail), `/360` (card) or `/full`, so a client can show covers
    /// without loading `cover_url` from another site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "/api/covers/aHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGc.q2fW1n4bJm0Rg9xV3kTzPA"
    )]
    pub cover_path: Option<String>,
    /// Per-storefront snapshots (empty for legacy rows).
    #[serde(default)]
    pub sources: Vec<TitleRequestSourceRecord>,
    /// Blurb / synopsis text (may contain HTML).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "An envoy to the planet Gethen must win the trust of a people who have no fixed gender."
    )]
    pub description: Option<String>,
    /// Optional subtitle from bibliographic metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "A Hainish Novel")]
    pub subtitle: Option<String>,
    /// Comma-separated or JSON narrator list when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "George Guidall")]
    pub narrators: Option<String>,
    /// Series name when the title belongs to a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Hainish Cycle")]
    pub series: Option<String>,
    /// Position within the series (storefront string form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "4")]
    pub series_index: Option<String>,
    /// Publisher name from metadata enrichment or the storefront.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Blackstone Publishing")]
    pub publisher: Option<String>,
    /// Runtime in whole minutes when the storefront reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 560)]
    pub length_minutes: Option<i64>,
    /// Publication date string from the storefront or enrichment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2005-06-21")]
    pub published_at: Option<String>,
    /// Merged genre / category list for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Science Fiction, Classics")]
    pub genres: Option<String>,
    /// BCP-47 or storefront language code when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "en")]
    pub language: Option<String>,
    /// How well the book goes with the caller's taste, 0 to 100, as its
    /// shelves rank it; absent when that is not known. Set when the row is
    /// served, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taste_match: Option<MatchPercent>,
    /// Distinct storefront editions contributing to this wishlist item.
    #[serde(default)]
    pub store_editions: Vec<WishlistStoreEdition>,
    /// Purchase URLs and prices observed per storefront.
    #[serde(default)]
    pub purchase_hints: Vec<WishlistPurchaseHint>,
    /// The price the wisher asked to be told of, when they set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_price: Option<TargetPrice>,
    /// What plugins named the book by when they wished for it; for the
    /// library's own use, never served.
    #[serde(skip)]
    #[schema(ignore)]
    pub named_as: Vec<WishName>,
    /// RFC 3339 timestamp when the row was inserted.
    #[schema(example = "2026-10-29T10:12:00Z")]
    pub created_at: DateTime<Utc>,
    /// RFC 3339 timestamp when the row was last modified.
    #[schema(example = "2026-10-29T10:14:22Z")]
    pub updated_at: DateTime<Utc>,
}

impl TitleRequestRecord {
    /// Removes the store links and prices of every purchase hint, for a
    /// patron whose "See prices and store links" member control is off.
    pub fn hide_prices_and_links(&mut self) {
        self.target_price = None;
        for hint in &mut self.purchase_hints {
            hint.hide_price_and_link();
        }
        for source in &mut self.sources {
            source.url = None;
            source.price_cents = None;
            source.currency = None;
            source.price_label = None;
            source.list_price_cents = None;
            source.list_price_label = None;
            source.member_price_cents = None;
            source.member_price_label = None;
        }
    }
}

/// Compact wisher shown on the global queue (avatar + label).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct QueueWisher {
    /// First-party `users.id` when the portal identity is linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 7)]
    pub user_id: Option<i64>,
    /// Portal identity that created the wish (dedupe for unlinked identities).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 7)]
    pub identity_id: Option<i64>,
    /// Display name, identity label, or `"Operator"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Dana Reader")]
    pub display_name: Option<String>,
    /// Local login name when the first-party user has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "dana")]
    pub login_name: Option<String>,
    /// True when the wish came from the operator token (no portal user).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schema(example = false)]
    pub operator: bool,
    /// True when an uploaded avatar file exists (filled by the daemon).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schema(example = true)]
    pub has_avatar: bool,
    /// Explicit picture choice when the user has set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "upload")]
    pub avatar_source: Option<String>,
    /// SHA-256 hex of the contact email for Gravatar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "84d2a1a1d9ba6a4c2f4b9d0e7a7c6b5f3e2d1c0b9a8f7e6d5c4b3a2918f7e6d5")]
    pub gravatar_hash: Option<String>,
    /// HTTPS picture from the wishing identity, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://accounts.example.com/u/dana/picture.png")]
    pub picture_url: Option<String>,
    /// Same-origin 128 px copy of `picture_url` for the web app to show
    /// (filled by the daemon; never stored).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "/api/images/aHR0cHM6Ly9hY2NvdW50cy5leGFtcGxlLmNvbS91L2RhbmEvcGljdHVyZS5wbmc.N14rqh66Bok9-eCqJKBNoQ"
    )]
    pub picture_path: Option<String>,
}

impl QueueWisher {
    /// Clears [`Self::gravatar_hash`] unless the picture other patrons see
    /// is the Gravatar one. The hash is made from the person's email, so it
    /// is told only where it is needed.
    ///
    /// Call it once the daemon has filled `has_avatar`, `avatar_source` and
    /// `picture_path`; the web app then picks an upload, then an identity
    /// picture, then Gravatar, unless `avatar_source` names one it has.
    pub fn drop_unshown_gravatar(&mut self) {
        let shown = match self.avatar_source.as_deref() {
            Some("gravatar") => true,
            Some("monogram") => false,
            _ => !self.has_avatar && self.picture_path.is_none(),
        };
        if !shown {
            self.gravatar_hash = None;
        }
    }

    /// Returns true when both rows represent the same person for aggregation.
    ///
    /// # Arguments
    ///
    /// * `other` - Candidate wisher to compare.
    ///
    /// # Returns
    ///
    /// True for two operator wishes, the same `user_id`, or the same unlinked identity.
    #[must_use]
    pub fn same_person(&self, other: &Self) -> bool {
        if self.operator && other.operator {
            return true;
        }
        if let (Some(a), Some(b)) = (self.user_id, other.user_id) {
            return a == b;
        }
        match (self.identity_id, other.identity_id) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

/// Aggregated global request-queue entry (one work, many wishers).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalQueueEntry {
    /// Bibliographic card key of the newest wish (see
    /// [`TitleRequestRecord::work_key`]); clients match cards on it.
    pub work_key: String,
    /// The work every wish of this entry is for: the queue groups by it
    /// and by [`GlobalQueueEntry::recording`].
    pub work_id: String,
    /// The kind of recording every wish of this entry names (the track of
    /// the edition each was made on); absent for wishes naming no edition,
    /// which any recording of the work satisfies. Wishes for one work in
    /// two tracks (narrated and dramatised) are two entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<crate::RecordingTrack>,
    /// True when only wishes naming [`Self::recording`] belong to this
    /// entry: the work is wished in several recordings, so wishes for any
    /// recording of it are an entry of their own. False for an entry with
    /// no recording, and for a work's one tracked entry, which such wishes
    /// join.
    #[serde(default)]
    pub own_track_only: bool,
    /// The edition the newest wish naming one is for (`editions.id`); the
    /// entry's title, identifiers and cover describe that edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition_id: Option<String>,
    /// That edition's expression (`expressions.id`), when the library
    /// places it: store listings of the same expression are the same
    /// recording, so Discover prices the wish from them only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression_id: Option<String>,
    /// Display title of the work or edition.
    pub title: String,
    /// Comma-separated or JSON author list from the storefront.
    pub authors: Option<String>,
    /// Amazon ASIN when known; otherwise null.
    pub asin: Option<String>,
    /// ISBN-10/13 when known; otherwise null.
    pub isbn: Option<String>,
    /// HTTPS URL for cover art when known.
    pub cover_url: Option<String>,
    /// Blurb / synopsis text (may contain HTML).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional subtitle from bibliographic metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Comma-separated or JSON narrator list when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrators: Option<String>,
    /// Series name when the title belongs to a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    /// Position within the series (storefront string form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_index: Option<String>,
    /// Publisher name from metadata enrichment or the storefront.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Runtime in whole minutes when the storefront reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_minutes: Option<i64>,
    /// Publication date string from the storefront or enrichment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Merged genre / category list for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genres: Option<String>,
    /// BCP-47 or storefront language code when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Distinct storefront editions contributing to this wishlist item.
    #[serde(default)]
    pub store_editions: Vec<WishlistStoreEdition>,
    /// Purchase URLs and prices observed per storefront.
    #[serde(default)]
    pub purchase_hints: Vec<WishlistPurchaseHint>,
    /// Number of users who requested this title.
    pub wish_count: i64,
    /// Distinct people who have this title on an open wishlist.
    #[serde(default)]
    pub wishers: Vec<QueueWisher>,
    /// Sample title-request UUIDs represented in this aggregate row.
    pub sample_uuids: Vec<String>,
    /// Earliest request timestamp in this aggregate group.
    pub first_requested_at: DateTime<Utc>,
    /// Most recent request timestamp in this aggregate group.
    pub last_requested_at: DateTime<Utc>,
}

/// Maximum distinct people serialized on a global-queue or Discover card.
pub const MAX_QUEUE_WISHERS: usize = 16;

/// Adds `wisher` when they are not already present (capped at [`MAX_QUEUE_WISHERS`]).
///
/// Duplicate people keep the richer picture and name fields.
///
/// # Arguments
///
/// * `wishers` - Accumulated people for this work.
/// * `wisher` - Person who has this title on an open wishlist.
pub fn push_queue_wisher(wishers: &mut Vec<QueueWisher>, wisher: QueueWisher) {
    if let Some(existing) = wishers.iter_mut().find(|w| w.same_person(&wisher)) {
        if existing
            .picture_url
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            existing.picture_url = wisher.picture_url;
        }
        if existing.gravatar_hash.is_none() {
            existing.gravatar_hash = wisher.gravatar_hash;
        }
        if existing
            .display_name
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            existing.display_name = wisher.display_name;
        }
        if existing.login_name.is_none() {
            existing.login_name = wisher.login_name;
        }
        if existing.avatar_source.is_none() {
            existing.avatar_source = wisher.avatar_source;
        }
        existing.has_avatar |= wisher.has_avatar;
        return;
    }
    if wishers.len() < MAX_QUEUE_WISHERS {
        wishers.push(wisher);
    }
}

/// The key of the queue entry wishes for `work_id` in `recording` fall
/// in: the work id alone for wishes naming no track, else the work id and
/// the track's key (`work#narration:full:en`). Keys are compared, never
/// parsed.
#[must_use]
pub fn queue_entry_key(work_id: &str, recording: Option<&crate::RecordingTrack>) -> String {
    match recording {
        None => work_id.to_string(),
        Some(track) => format!("{work_id}#{}", track.key()),
    }
}

impl GlobalQueueEntry {
    /// The key that identifies this entry (see [`queue_entry_key`]).
    #[must_use]
    pub fn entry_key(&self) -> String {
        queue_entry_key(&self.work_id, self.recording.as_ref())
    }

    /// Adds `wisher` when they are not already present (capped at 16).
    ///
    /// Duplicate people keep the richer picture and name fields.
    ///
    /// # Arguments
    ///
    /// * `wisher` - Person who has this title on an open wishlist.
    pub fn push_wisher(&mut self, wisher: QueueWisher) {
        push_queue_wisher(&mut self.wishers, wisher);
    }
}

/// Stored embedding vector metadata (blob fetched separately when needed).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingRecord {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// Embedding target kind (`book`, `work`, …).
    pub target_kind: String,
    /// Id of the embedded target within `target_kind`.
    pub target_id: String,
    /// Embedding model identifier used to produce `vector`.
    pub model: String,
    /// Dimensionality of the stored embedding vector.
    pub dims: i64,
    /// Hash of the text that was embedded (skip re-embed when unchanged).
    pub text_hash: String,
    /// RFC 3339 timestamp when the row was inserted.
    pub created_at: DateTime<Utc>,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: DateTime<Utc>,
}

/// Per-user GUI / Discover preferences (operator or portal identity).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserPreferences {
    /// Surrogate primary key assigned by the database.
    pub id: i64,
    /// Preference subject key (`operator`, `user:<id>`, portal key).
    pub subject_key: String,
    /// Foreign key to `portal_identities.id`.
    pub identity_id: Option<i64>,
    /// Preferred library SPA view identifier (for example `grid` or `list`).
    pub default_view: String,
    /// Shelf kind ids to hide (`author`, `feed`, …). Empty = all on.
    pub disabled_shelves: Vec<String>,
    /// Preferred Discover sort column (for example `title` or `added`).
    pub discover_sort: String,
    /// Discover sort direction (`asc` / `desc`).
    pub discover_sort_dir: String,
    /// Preferred content language (`en`, `__all__`, …). `None` = browser default.
    pub discover_language: Option<String>,
    /// Store ids to hide in Discover. Empty = all sources (including future).
    pub discover_excluded_sources: Vec<String>,
    /// Appearance preference (`system`, `light`, or `dark`).
    pub theme: String,
    /// The chart My Taste draws the taste as.
    pub taste_chart: TasteChart,
    /// How the Library shows its titles.
    pub library_layout: LibraryLayout,
    /// How store search shows its results.
    pub store_search_layout: StoreSearchLayout,
    /// How Discover shows its shelves.
    pub discover_layout: DiscoverLayout,
    /// Whether books show how well they match the person's taste.
    pub show_taste_match: bool,
    /// RFC 3339 timestamp when the row was last modified.
    pub updated_at: DateTime<Utc>,
}

impl UserPreferences {
    /// Defaults when no row exists yet.
    #[must_use]
    pub fn defaults_for(subject_key: &str, identity_id: Option<i64>) -> Self {
        Self {
            id: 0,
            subject_key: subject_key.to_string(),
            identity_id,
            default_view: String::from("discover"),
            disabled_shelves: Vec::new(),
            discover_sort: String::from("relevance"),
            discover_sort_dir: String::from("desc"),
            discover_language: None,
            discover_excluded_sources: Vec::new(),
            theme: String::from("system"),
            taste_chart: TasteChart::default(),
            library_layout: LibraryLayout::default(),
            store_search_layout: StoreSearchLayout::default(),
            discover_layout: DiscoverLayout::default(),
            show_taste_match: true,
            updated_at: Utc::now(),
        }
    }
}

/// A change to some of a subject's [`UserPreferences`]; `None` leaves the
/// stored value alone, so two saves of different preferences both hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserPreferencesEdit {
    /// New landing view identifier.
    pub default_view: Option<String>,
    /// New list of hidden shelf kind ids.
    pub disabled_shelves: Option<Vec<String>>,
    /// New Discover sort column.
    pub discover_sort: Option<String>,
    /// New Discover sort direction (`asc` / `desc`).
    pub discover_sort_dir: Option<String>,
    /// New content language; `Some(None)` goes back to the browser's.
    pub discover_language: Option<Option<String>>,
    /// New list of store ids hidden in Discover.
    pub discover_excluded_sources: Option<Vec<String>>,
    /// New appearance (`system`, `light`, or `dark`).
    pub theme: Option<String>,
    /// New chart for My Taste.
    pub taste_chart: Option<TasteChart>,
    /// New way for the Library to show its titles.
    pub library_layout: Option<LibraryLayout>,
    /// New way for store search to show its results.
    pub store_search_layout: Option<StoreSearchLayout>,
    /// New way for Discover to show its shelves.
    pub discover_layout: Option<DiscoverLayout>,
    /// New choice of whether books show how well they match the taste.
    pub show_taste_match: Option<bool>,
}

/// Subject key for the shared operator account.
pub const OPERATOR_PREFS_KEY: &str = "operator";

/// Subject key for a portal identity (legacy; prefer [`user_prefs_key`]).
#[must_use]
pub fn portal_prefs_key(identity_id: i64) -> String {
    format!("portal:{identity_id}")
}

/// Subject key for a first-party user.
#[must_use]
pub fn user_prefs_key(user_id: i64) -> String {
    format!("user:{user_id}")
}

/// The chart a patron's My Taste page draws their taste as: each draws
/// the broad groups and the fine interests inside them, sized by how much
/// each weighs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TasteChart {
    /// Nested rectangles: a group's interests tile its rectangle.
    #[default]
    Treemap,
    /// Rings: the groups on the inner ring, their interests outside them.
    Sunburst,
    /// Circles packed inside circles: a group's interests inside its own.
    Bubbles,
}

impl TasteChart {
    /// The stored and wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Treemap => "treemap",
            Self::Sunburst => "sunburst",
            Self::Bubbles => "bubbles",
        }
    }

    /// The chart a stored name names; an unknown name is the default
    /// treemap.
    #[must_use]
    pub fn from_stored(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sunburst" => Self::Sunburst,
            "bubbles" => Self::Bubbles,
            _ => Self::Treemap,
        }
    }
}

/// How a person's Library shows its titles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LibraryLayout {
    /// Rows of covers by theme (part way through, recently added), then
    /// every title as covers.
    #[default]
    Shelves,
    /// Every title as a grid of covers.
    Covers,
    /// Every title as a table row.
    List,
}

impl LibraryLayout {
    /// The stored and wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shelves => "shelves",
            Self::Covers => "covers",
            Self::List => "list",
        }
    }

    /// The layout a stored name names; an unknown name is the default
    /// shelves.
    #[must_use]
    pub fn from_stored(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "covers" => Self::Covers,
            "list" => Self::List,
            _ => Self::Shelves,
        }
    }
}

/// How a person's Discover page shows its shelves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverLayout {
    /// One suggestion large at the top, with the shelves under it.
    #[default]
    Spotlight,
    /// Only the shelves.
    Shelves,
}

impl DiscoverLayout {
    /// The stored and wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Spotlight => "spotlight",
            Self::Shelves => "shelves",
        }
    }

    /// The layout a stored name names; an unknown name is the default
    /// spotlight.
    #[must_use]
    pub fn from_stored(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "shelves" => Self::Shelves,
            _ => Self::Spotlight,
        }
    }
}

/// How a person's store search shows its results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StoreSearchLayout {
    /// A grid of covers, each with its best price.
    #[default]
    Covers,
    /// A row per title, with what it is about.
    List,
    /// A table with a column of prices for each store.
    Prices,
}

impl StoreSearchLayout {
    /// The stored and wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Covers => "covers",
            Self::List => "list",
            Self::Prices => "prices",
        }
    }

    /// The layout a stored name names; an unknown name is the default
    /// covers.
    #[must_use]
    pub fn from_stored(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "list" => Self::List,
            "prices" => Self::Prices,
            _ => Self::Covers,
        }
    }
}

/// Canonical appearance preference; unknown values become `system`.
#[must_use]
pub fn normalize_theme(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "light" => String::from("light"),
        "dark" => String::from("dark"),
        _ => String::from("system"),
    }
}

/// Kind of durable daemon work stored in the `jobs` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    /// Library scan for one account or every scan-enabled account.
    Scan,
    /// Acquire pending titles (optional title / account filter).
    Acquire,
    /// Sync listening progress from capable integrations.
    ListenSync,
    /// Remote integration library scan (Audiobookshelf, …).
    IntegrationScan,
    /// ABI `JobRunner` stream-copy vertical slice (`plugin_copy`).
    PluginCopy,
    /// One fire of a plugin's `[triggers] crons` schedule
    /// (`plugin_scheduled`), delivered to its `scheduled(controller)`
    /// handler on a node that runs the instance.
    PluginScheduled,
    /// Fetch storefront candidates from one Discover subject's own seeds
    /// (`discover_candidates`), store by store.
    DiscoverCandidates,
    /// Rank one Discover subject's stored candidates into shelves
    /// (`discover_feed`); no network.
    DiscoverFeed,
    /// Rank the shared request queue against household taste and store the
    /// ranking (`discover_request_queue`); no network. One job serves
    /// everyone, since the queue is not personalized.
    DiscoverRequestQueue,
    /// Drain the batched intake (`intake_drain`): the store lookups and
    /// prices of wishes that were saved at once with their card's text.
    /// One job serves the library; a burst of wishes folds into it.
    IntakeDrain,
    /// List the series and people of held and wished books through one
    /// storefront instance (`catalog_fill`), pooling the books and storing
    /// what the store says about each. Pinned by
    /// [`JobPayload::plugin_instance_id`] to that instance, so one runs per
    /// store at a time: the store's slow lane.
    CatalogFill,
    /// Check every follow (`follow_check`): notify followers of titles the
    /// library first knew since their last check, and wish for the entries
    /// of a followed series' track that nobody holds or wishes for yet. One
    /// job serves the library; a burst of follows and fills folds into it.
    FollowCheck,
    /// Embed every work with the model one node serves for text embeddings
    /// (`discover_embed`), after the model lands there or changes; only
    /// the node named by [`JobPayload::node_id`] claims it, since another
    /// node may not have the model yet.
    DiscoverEmbed,
    /// Sweep one node's image caches and its orphaned job scratch
    /// (`cache_sweep`); only the node named by [`JobPayload::node_id`]
    /// claims it.
    CacheSweep,
    /// Rebuild one node's full-text search index from the library
    /// (`search_index_rebuild`); only the node named by
    /// [`JobPayload::node_id`] claims it.
    SearchIndexRebuild,
    /// Rebuild the library's page index (`library_work_rows`) from the
    /// library model (`library_index_rebuild`); one for the whole library,
    /// any node claims it.
    LibraryIndexRebuild,
    /// An interlibrary request (`branch_request`): send this library a
    /// book one of its branches listed. Pinned by
    /// [`JobPayload::node_id`] to that branch, which claims it over the
    /// node socket (`requests.claim`) and never through the plugin job
    /// path; no node of this library runs it.
    BranchRequest,
    /// Identify and store one ingest batch (`ingest_batch`): uploaded files
    /// or storage references, held by the batch's patron. Pinned by
    /// [`JobPayload::node_id`] to the node whose disk holds the staged
    /// bytes, and run only by a node that holds the library database.
    IngestBatch,
    /// Send one notification to one destination (`notify_send`): the
    /// delivery-log row [`JobPayload::notify_delivery`] names, or the
    /// account-mail row [`JobPayload::account_mail`] names, through its
    /// notifier instance ([`JobPayload::plugin_instance_id`], also in
    /// [`JobPayload::requires`]), so only a node running that instance
    /// claims it.
    NotifySend,
    /// Align a metadata provider's chapter layout to one edition's stored
    /// copy (`chapter_align`): the edition's id is in [`JobPayload::title`].
    /// Any node with a destination holding the copy claims it, since it
    /// reads the copy's audio from there; it runs only on a node that
    /// holds the library database.
    ChapterAlign,
    /// Probe the audio files on one node's destinations that were never
    /// probed (`file_probe`): files stored before probes were recorded, or
    /// whose probe failed. Pinned by [`JobPayload::node_id`] to the node
    /// whose destinations it reads; it runs only on a node that holds the
    /// library database.
    FileProbe,
    /// Fingerprint the audio files on one node's destinations that have no
    /// current acoustic fingerprint (`file_fingerprint`): each file's audio
    /// is decoded by the confined media worker and its print stored
    /// (`docs/adr/audio-fingerprints.md`). Pinned by
    /// [`JobPayload::node_id`] to the node whose destinations it reads; it
    /// runs only on a node that holds the library database.
    FileFingerprint,
    /// Transcribe the editions on one node's destinations that have no
    /// transcript, or one edition an operator named (`transcribe`): a
    /// copy's audio is decoded by the confined media worker, cut at
    /// pauses and run through the library's speech-to-text model
    /// (`docs/adr/transcripts.md`). Pinned by [`JobPayload::node_id`] to
    /// the node whose destinations it reads; it runs only on a node that
    /// holds the library database.
    Transcribe,
    /// Place the ISBNs of store feed entries under their works
    /// (`edition_lookup`): asks the metadata providers'
    /// `MetadataProvider.editions` about the due rows of the lookup queue,
    /// a batch at a time. One job serves the library.
    EditionLookup,
    /// Read the plot summaries of works from the metadata providers'
    /// `MetadataProvider.passages` and embed them into the works'
    /// narrative vectors (`passage_lookup`). It embeds with the model one
    /// node serves, so only the node named by [`JobPayload::node_id`]
    /// claims it.
    PassageLookup,
    /// Read the biographies and pictures of authors and narrators from the
    /// metadata providers' `MetadataProvider.person` (`person_lookup`), a
    /// batch at a time, the people whose page is open first. It asks the
    /// providers of the node named by [`JobPayload::node_id`], which alone
    /// claims it.
    PersonLookup,
    /// Sync one patron's reading state for one work with one store account
    /// (`personal_sync`), after the patron changed it: the account's id is
    /// in [`JobPayload::account`], the work's in [`JobPayload::title`].
    /// Pinned by [`JobPayload::plugin_instance_id`] to the account's
    /// storefront; it runs only on a node that holds the library database.
    PersonalSync,
    /// Ask the stores deployed on one node what wished and recommended
    /// books cost, and tell patrons of lower prices (`price_watch`, see
    /// `docs/adr/store-prices.md`). Pinned by [`JobPayload::node_id`] to the
    /// node whose stores it asks.
    PriceWatch,
    /// Match held editions with the metadata providers (`edition_match`):
    /// find the Audible ASIN of the ones without one, then fill the details
    /// they lack, a turn at a time. It covers the editions of the ingest
    /// batch in [`JobPayload::ingest_batch`], or every held edition when
    /// that is absent, and needs no store account. It runs only on a node
    /// that holds the library database.
    EditionMatch,
    /// Terminal placeholder after an unreadable persisted command is rejected.
    Invalid,
}

impl JobKind {
    /// Every kind, in declaration order; the SQL plans derive their kind
    /// lists from it so a new kind cannot be left unclaimable.
    pub const ALL: [Self; 30] = [
        Self::Scan,
        Self::Acquire,
        Self::ListenSync,
        Self::IntegrationScan,
        Self::PluginCopy,
        Self::PluginScheduled,
        Self::DiscoverCandidates,
        Self::DiscoverFeed,
        Self::DiscoverRequestQueue,
        Self::IntakeDrain,
        Self::CatalogFill,
        Self::FollowCheck,
        Self::DiscoverEmbed,
        Self::CacheSweep,
        Self::SearchIndexRebuild,
        Self::LibraryIndexRebuild,
        Self::BranchRequest,
        Self::IngestBatch,
        Self::NotifySend,
        Self::ChapterAlign,
        Self::FileProbe,
        Self::FileFingerprint,
        Self::Transcribe,
        Self::EditionLookup,
        Self::PassageLookup,
        Self::PersonLookup,
        Self::PersonalSync,
        Self::PriceWatch,
        Self::EditionMatch,
        Self::Invalid,
    ];

    /// True for upkeep nobody waits for. On a small server such a job gives
    /// way to page loads (`bookclerk_config::foreground`).
    ///
    /// Work a person asked for and watches (an acquire, an upload, an
    /// outgoing message) is not background, nor is a scan: connecting an
    /// account starts one.
    #[must_use]
    pub fn is_background(self) -> bool {
        match self {
            Self::ListenSync
            | Self::IntegrationScan
            | Self::PluginScheduled
            | Self::DiscoverCandidates
            | Self::DiscoverFeed
            | Self::DiscoverRequestQueue
            | Self::CatalogFill
            | Self::FollowCheck
            | Self::DiscoverEmbed
            | Self::CacheSweep
            | Self::SearchIndexRebuild
            | Self::LibraryIndexRebuild
            | Self::ChapterAlign
            | Self::FileProbe
            | Self::FileFingerprint
            | Self::Transcribe
            | Self::EditionLookup
            | Self::EditionMatch
            | Self::PassageLookup
            | Self::PersonLookup
            | Self::PriceWatch => true,
            Self::Scan
            | Self::Acquire
            | Self::PluginCopy
            | Self::IntakeDrain
            | Self::BranchRequest
            | Self::IngestBatch
            | Self::NotifySend
            | Self::PersonalSync
            | Self::Invalid => false,
        }
    }

    /// Returns the canonical snake_case wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scan => "scan",
            Self::Acquire => "acquire",
            Self::ListenSync => "listen_sync",
            Self::IntegrationScan => "integration_scan",
            Self::PluginCopy => "plugin_copy",
            Self::PluginScheduled => "plugin_scheduled",
            Self::DiscoverCandidates => "discover_candidates",
            Self::DiscoverFeed => "discover_feed",
            Self::DiscoverRequestQueue => "discover_request_queue",
            Self::IntakeDrain => "intake_drain",
            Self::CatalogFill => "catalog_fill",
            Self::FollowCheck => "follow_check",
            Self::DiscoverEmbed => "discover_embed",
            Self::CacheSweep => "cache_sweep",
            Self::SearchIndexRebuild => "search_index_rebuild",
            Self::LibraryIndexRebuild => "library_index_rebuild",
            Self::BranchRequest => "branch_request",
            Self::IngestBatch => "ingest_batch",
            Self::NotifySend => "notify_send",
            Self::ChapterAlign => "chapter_align",
            Self::FileProbe => "file_probe",
            Self::FileFingerprint => "file_fingerprint",
            Self::Transcribe => "transcribe",
            Self::EditionLookup => "edition_lookup",
            Self::PassageLookup => "passage_lookup",
            Self::PersonLookup => "person_lookup",
            Self::PersonalSync => "personal_sync",
            Self::PriceWatch => "price_watch",
            Self::EditionMatch => "edition_match",
            Self::Invalid => "invalid",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "scan" => Some(Self::Scan),
            "acquire" => Some(Self::Acquire),
            "listen_sync" => Some(Self::ListenSync),
            "integration_scan" => Some(Self::IntegrationScan),
            "plugin_copy" => Some(Self::PluginCopy),
            "plugin_scheduled" => Some(Self::PluginScheduled),
            "discover_candidates" => Some(Self::DiscoverCandidates),
            "discover_feed" => Some(Self::DiscoverFeed),
            "discover_request_queue" => Some(Self::DiscoverRequestQueue),
            "intake_drain" => Some(Self::IntakeDrain),
            "catalog_fill" => Some(Self::CatalogFill),
            "follow_check" => Some(Self::FollowCheck),
            "discover_embed" => Some(Self::DiscoverEmbed),
            "cache_sweep" => Some(Self::CacheSweep),
            "search_index_rebuild" => Some(Self::SearchIndexRebuild),
            "library_index_rebuild" => Some(Self::LibraryIndexRebuild),
            "branch_request" => Some(Self::BranchRequest),
            "ingest_batch" => Some(Self::IngestBatch),
            "notify_send" => Some(Self::NotifySend),
            "chapter_align" => Some(Self::ChapterAlign),
            "file_probe" => Some(Self::FileProbe),
            "file_fingerprint" => Some(Self::FileFingerprint),
            "transcribe" => Some(Self::Transcribe),
            "edition_lookup" => Some(Self::EditionLookup),
            "passage_lookup" => Some(Self::PassageLookup),
            "person_lookup" => Some(Self::PersonLookup),
            "personal_sync" => Some(Self::PersonalSync),
            "price_watch" => Some(Self::PriceWatch),
            "edition_match" => Some(Self::EditionMatch),
            "invalid" => Some(Self::Invalid),
            _ => None,
        }
    }

    /// Resource class used for admission and worker concurrency.
    #[must_use]
    pub fn resource_class(self) -> JobResourceClass {
        JobResourceClass::Network
    }

    /// Idempotency key unique among pending/running jobs of the same work.
    #[must_use]
    pub fn dedup_key(self, payload: &JobPayload) -> String {
        let account = payload.account.as_deref().unwrap_or("all");
        // An exact-id job reaches other accounts than an id-or-label one of
        // the same name, so the two never fold into each other.
        let account = match payload.account_match {
            bookclerk_storefront::AccountMatch::IdOrLabel => account.to_owned(),
            bookclerk_storefront::AccountMatch::ExactId => format!("{account}:match=exact"),
        };
        match self {
            Self::Scan => match payload
                .plugin_instance_id
                .as_deref()
                .filter(|id| !id.is_empty())
            {
                // A pinned scan covers one instance, so it must not stand in
                // for an unpinned scan of the same account, or for another pin.
                Some(instance) => format!("scan:account={account}:instance={instance}"),
                None => format!("scan:account={account}"),
            },
            Self::Acquire => {
                let title = payload.title.as_deref().unwrap_or("all");
                // A forced or PDF-only acquire is different work from a plain
                // one; the plain key keeps its historical form.
                let mut key = format!("acquire:title={title}:account={account}");
                if payload.force {
                    key.push_str(":force=1");
                }
                if payload.pdf_only {
                    key.push_str(":pdf=1");
                }
                // A paced acquire waits for its account's pace; a hand-started
                // one must not be folded into it and held.
                if payload.paced {
                    key.push_str(":paced=1");
                }
                // A convert makes one copy; it is other work than the
                // download, and than a convert to another copy.
                if let Some(copy) = payload.convert.as_ref() {
                    key.push_str(&format!(":convert={copy}"));
                }
                // A fill copies stored books and downloads nothing, so it
                // must not stand in for a download, nor a download for it.
                if payload.copies_only {
                    key.push_str(":copies=1");
                }
                // A pinned acquire runs only that instance's plugin, so it
                // must not stand in for an unpinned one or another pin.
                if let Some(instance) = payload
                    .plugin_instance_id
                    .as_deref()
                    .filter(|id| !id.is_empty())
                {
                    key.push_str(&format!(":instance={instance}"));
                }
                key
            }
            Self::ListenSync => "listen_sync".into(),
            Self::IntegrationScan => {
                let id = payload.integration_id.as_deref().unwrap_or("all");
                format!("integration_scan:id={id}:force={}", u8::from(payload.force))
            }
            Self::PluginCopy => {
                let plugin = payload.plugin_id.as_deref().unwrap_or("local");
                let from = payload.source_key.as_deref().unwrap_or("-");
                let to = payload.dest_key.as_deref().unwrap_or("-");
                format!("plugin_copy:plugin={plugin}:from={from}:to={to}")
            }
            // One active fire per schedule: a fire that comes due while the
            // previous one is still queued or running is skipped.
            Self::PluginScheduled => plugin_scheduled_dedup_key(
                payload.plugin_instance_id.as_deref().unwrap_or("-"),
                payload.cron.as_deref().unwrap_or("-"),
            ),
            // One active fetch or ranking per subject: a burst of events
            // folds into the job already queued. A fetch pinned to one
            // storefront instance (deployed on another node than the one
            // that ran the subject's fetch) is its own work.
            Self::DiscoverCandidates => {
                let subject = payload.subject.as_deref().unwrap_or("-");
                match payload
                    .plugin_instance_id
                    .as_deref()
                    .filter(|id| !id.is_empty())
                {
                    Some(instance) => {
                        format!("discover_candidates:subject={subject}:instance={instance}")
                    }
                    None => format!("discover_candidates:subject={subject}"),
                }
            }
            Self::DiscoverFeed => format!(
                "discover_feed:subject={}",
                payload.subject.as_deref().unwrap_or("-")
            ),
            // One active ranking of the shared queue: a burst of taste
            // events folds into the job already queued.
            Self::DiscoverRequestQueue => "discover_request_queue".into(),
            // One waiting drain for the library: wishes made while one waits
            // fold into it.
            Self::IntakeDrain => "intake_drain".into(),
            // One queued or running fill per store, whichever instance
            // runs it: the store's slow lane, whose daily call count only
            // one fill at a time reads and adds to.
            Self::CatalogFill => format!(
                "catalog_fill:store={}",
                payload
                    .plugin_id
                    .as_deref()
                    .or(payload.plugin_instance_id.as_deref())
                    .unwrap_or("-")
            ),
            // One waiting check for the library: follows and fills made
            // while one waits fold into it.
            Self::FollowCheck => "follow_check".into(),
            // One waiting lookup for the library: ISBNs queued while one
            // waits are read by it.
            Self::EditionLookup => "edition_lookup".into(),
            // One waiting lookup per node, whose providers it asks: people
            // whose page opens while one waits are read by it.
            Self::PersonLookup => format!(
                "person_lookup:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running lookup per node: works that come due
            // while one waits are read by it.
            Self::PassageLookup => format!(
                "passage_lookup:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running embedding per node: a second model
            // change folds into the pass already waiting.
            Self::DiscoverEmbed => format!(
                "discover_embed:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running sweep per node: a heartbeat that finds
            // another sweep due folds into it.
            Self::CacheSweep => format!(
                "cache_sweep:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running rebuild per node.
            Self::SearchIndexRebuild => format!(
                "search_index_rebuild:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running rebuild for the whole library.
            Self::LibraryIndexRebuild => "library_index_rebuild".into(),
            // One queued or running request per branch and work: asking
            // again while one waits folds into it.
            Self::BranchRequest => branch_request_dedup_key(
                payload.node_id.as_deref().unwrap_or("-"),
                payload
                    .branch_request
                    .as_ref()
                    .map_or("-", |target| target.work_id.as_str()),
            ),
            // One queued or running job per batch.
            Self::IngestBatch => format!(
                "ingest_batch:batch={}",
                payload.ingest_batch.as_deref().unwrap_or("-")
            ),
            // One queued or running send per delivery-log row or account
            // mail, and one reset-request answer per address.
            Self::NotifySend => match (
                payload.account_mail.as_deref(),
                payload.password_reset_request.as_deref(),
            ) {
                (Some(mail_id), _) => account_mail_dedup_key(mail_id),
                (None, Some(address)) => password_reset_request_dedup_key(address),
                (None, None) => {
                    notify_send_dedup_key(payload.notify_delivery.as_deref().unwrap_or("-"))
                }
            },
            // One queued or running alignment per edition: asking again
            // while one waits folds into it.
            Self::ChapterAlign => format!(
                "chapter_align:edition={}",
                payload.title.as_deref().unwrap_or("-")
            ),
            // One queued or running probe walk per node.
            Self::FileProbe => format!(
                "file_probe:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running fingerprint walk per node.
            Self::FileFingerprint => format!(
                "file_fingerprint:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running transcript walk per node, and one job
            // per edition an operator named. A walk someone asked for is
            // a job of its own: folded into a scheduled walk it would
            // stop when that one gives way.
            Self::Transcribe => format!(
                "transcribe:node={}:edition={}{}",
                payload.node_id.as_deref().unwrap_or("-"),
                payload.title.as_deref().unwrap_or("-"),
                match payload.trigger {
                    JobTrigger::Api => ":asked",
                    JobTrigger::Scheduler => "",
                }
            ),
            // One queued or running watch per node, whose stores it asks.
            Self::PriceWatch => format!(
                "price_watch:node={}",
                payload.node_id.as_deref().unwrap_or("-")
            ),
            // One queued or running sync per work and store account: the
            // edits made while one waits are read by it.
            Self::PersonalSync => format!(
                "personal_sync:work={}:store={}:account={account}",
                payload.title.as_deref().unwrap_or("-"),
                payload.plugin_id.as_deref().unwrap_or("-")
            ),
            // One queued or running match per ingest batch, and one of the
            // whole library. A batch's books do not wait behind the
            // library's.
            Self::EditionMatch => match payload.ingest_batch.as_deref() {
                Some(batch) => format!("edition_match:batch={batch}"),
                None => "edition_match".into(),
            },
            Self::Invalid => "invalid".into(),
        }
    }
}

/// Lifecycle state of a durable job row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Admitted and waiting to be claimed.
    Pending,
    /// Claimed by a worker that holds a live lease.
    Running,
    /// Finished successfully.
    Succeeded,
    /// Exhausted retries or failed without retry.
    Failed,
    /// Cancelled by an operator before or during execution.
    Cancelled,
}

impl JobState {
    /// Returns the canonical snake_case wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// True when the job may still be claimed or is executing.
    #[must_use]
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }

    /// True when the job will not run again.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

/// Concurrency class that bounds how many jobs of this type run at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobResourceClass {
    /// Store HTTP / scan / acquire / listening-sync work.
    Network,
    /// Codec / remux work (reserved; media pool remains separate).
    Media,
    /// Speech-to-text / derived transcript work (reserved for #121).
    Transcription,
    /// Search-index / embedding work (reserved).
    Indexing,
}

impl JobResourceClass {
    /// Returns the canonical snake_case wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Media => "media",
            Self::Transcription => "transcription",
            Self::Indexing => "indexing",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "network" => Some(Self::Network),
            "media" => Some(Self::Media),
            "transcription" => Some(Self::Transcription),
            "indexing" => Some(Self::Indexing),
            _ => None,
        }
    }

    /// Canonical wire strings for every known class.
    pub const ALL: &'static [&'static str] = &["network", "media", "transcription", "indexing"];
}

/// Who admitted the job (API vs periodic scheduler).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobTrigger {
    /// Enqueued from the HTTP control plane, tray, or CLI daemon commands.
    #[default]
    Api,
    /// Enqueued by the daemon interval scheduler.
    Scheduler,
}

impl JobTrigger {
    /// Returns the canonical snake_case wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Scheduler => "scheduler",
        }
    }

    /// Parses the canonical wire string; returns `None` when unknown.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "api" => Some(Self::Api),
            "scheduler" => Some(Self::Scheduler),
            _ => None,
        }
    }
}

/// Current job command envelope version stored in [`JobPayload::v`].
pub const JOB_PAYLOAD_VERSION: u32 = 1;

/// JSON command envelope stored on a job row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobPayload {
    /// Envelope schema version; must equal [`JOB_PAYLOAD_VERSION`].
    #[serde(default = "default_job_payload_version")]
    pub v: u32,
    /// Optional account filter (`None` = all eligible accounts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// How [`Self::account`] picks accounts: by id or label (what a person
    /// types, the default), or by exact id (a scan of every account plans
    /// these, one job per account).
    #[serde(
        default,
        skip_serializing_if = "bookclerk_storefront::AccountMatch::is_default"
    )]
    pub account_match: bookclerk_storefront::AccountMatch,
    /// Optional title filter (uuid / ASIN / ISBN / product id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Pins the plugin instance that serves the job. `None` routes to the
    /// plugin's default instance on the claiming host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_instance_id: Option<String>,
    /// Plugin instance ids the claiming node must run, with its guest up.
    ///
    /// Recorded at admission (the pinned instance and any node-bound
    /// destination). Empty means any node may claim the job. The routed claim
    /// (`control_plane::claim_routed_job`) skips a job whose instances are not
    /// deployed and observed up on the claiming node, and the unrouted
    /// `crate::LibraryStore::claim_next_job` never claims a job that has any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Admission source (`api` or `scheduler`).
    #[serde(default)]
    pub trigger: JobTrigger,
    /// Integration plugin id for [`JobKind::IntegrationScan`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_id: Option<String>,
    /// When true, an integration scan asks the remote to rescan, and an
    /// acquire re-downloads titles already acquired (run only by nodes that
    /// hold the library database).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force: bool,
    /// Destination plugin id for [`JobKind::PluginCopy`]; the storefront's
    /// plugin key for [`JobKind::CatalogFill`] and
    /// [`JobKind::PersonalSync`], which keys their dedup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    /// Source object key for [`JobKind::PluginCopy`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_key: Option<String>,
    /// Destination object key for [`JobKind::PluginCopy`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_key: Option<String>,
    /// Bounded checkpoint restored after [`bookclerk_plugin_abi::JobOutcome::Suspended`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<bookclerk_plugin_abi::JobCheckpoint>,
    /// Resume ordinal; distinct from failure [`Self`] attempt_count on the job row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_sequence: Option<u32>,
    /// One-shot: the next claim is a suspend-resume and must not consume a failure attempt.
    ///
    /// Cleared when that claim is taken. A leftover [`Self::checkpoint`] after a
    /// retryable failure must not keep later claims in the resume path.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume_pending: bool,
    /// The lease generation of the claim that took [`Self::resume_pending`]:
    /// set by the claim itself, so a release of that claim knows, from the
    /// library's own record and not the claimant's word, that it spent no
    /// attempt. A value from an earlier claim never matches a later fence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_generation: Option<i64>,
    /// For [`JobKind::Acquire`]: fetch only each title's companion PDF.
    ///
    /// Run only by nodes that hold the library database; a Host is never
    /// handed such a job (`control_plane::node_may_claim_job`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pdf_only: bool,
    /// For [`JobKind::Acquire`]: the host started this acquire itself
    /// (auto-acquire, quality upgrades, acquire-all, a request from another
    /// library), so each download waits for its store account's pace
    /// (`crate::pacing`). An acquire a person starts by hand leaves it
    /// false: its downloads are counted but never held.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paced: bool,
    /// Unix milliseconds when the requirements sweep first found this pending
    /// job's [`Self::requires`] unsettled: no node runs all of them, or one of
    /// them is no longer deployed anywhere.
    ///
    /// Cleared when they settle again. The sweep fails the job (or, when only
    /// a dropped instance is involved, rewrites it) once it has been unsettled
    /// for its grace period, so a placement move that briefly leaves no common
    /// node does not fail queued work (`control_plane::sweep_job_requirements`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_unsettled_since_ms: Option<i64>,
    /// For [`JobKind::PluginScheduled`]: the normalized `[triggers] crons`
    /// schedule that fired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// For [`JobKind::PluginScheduled`]: the fire time the handler sees as
    /// `scheduledTime`, in Unix milliseconds (always a whole UTC minute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_time_ms: Option<i64>,
    /// For [`JobKind::DiscoverCandidates`] and [`JobKind::DiscoverFeed`]: the
    /// Discover subject key (`operator`, `user:<id>`, `portal:<id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The one node that may claim this job, for work on that node's own
    /// disk ([`JobKind::CacheSweep`], [`JobKind::SearchIndexRebuild`],
    /// [`JobKind::IngestBatch`]).
    ///
    /// `None` lets any node that meets [`Self::requires`] claim it. The
    /// routed claim (`control_plane::claim_routed_job`) skips a job pinned
    /// to another node, the unrouted `crate::LibraryStore::claim_next_job`
    /// never claims a pinned job, and the requirements sweep fails one whose
    /// node has stopped heartbeating (`control_plane::sweep_job_requirements`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// For [`JobKind::BranchRequest`]: the work asked for and the branch
    /// listing it was asked from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_request: Option<BranchRequestTarget>,
    /// For [`JobKind::IngestBatch`]: the `ingest_batches.id` to run. For
    /// [`JobKind::EditionMatch`]: the batch whose editions are matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingest_batch: Option<String>,
    /// For [`JobKind::Acquire`]: instead of downloading, add this copy to
    /// the title's stored edition, made from the copy the library already
    /// holds (an administrator's convert). No store is asked, so the job is
    /// never paced; [`Self::force`] makes the copy again when it exists.
    ///
    /// Run only by nodes that hold the library database, since the copy is
    /// made from the edition's recorded files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub convert: Option<bookclerk_config::OutputCopy>,
    /// For [`JobKind::Acquire`]: only give each destination the stored books
    /// it lacks, from a copy another destination holds (an administrator's
    /// fill). No store is asked, so the job is never paced, and a title
    /// with nothing stored is not visited.
    ///
    /// Run only by nodes that hold the library database, since the copies
    /// are made from the edition's recorded files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copies_only: bool,
    /// For a pinned Discover fetch, the parent job that apportioned the calls
    /// and this instance's share. Old pins without an allowance spend zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storefront_allowance: Option<StorefrontAllowance>,
    /// For [`JobKind::NotifySend`]: the `notify_deliveries.id` to send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_delivery: Option<String>,
    /// For [`JobKind::NotifySend`]: the `account_mail.id` to send instead of
    /// a delivery-log row. The job mints the message's link when it sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_mail: Option<String>,
    /// For [`JobKind::NotifySend`]: the address a self-service password
    /// reset was asked for. The job looks the account up and queues the
    /// reset mail, so neither the request's answer nor its timing says
    /// whether an account has the address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_reset_request: Option<String>,
}

/// A pinned storefront's immutable share of its parent subject fetch.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorefrontAllowance {
    /// Parent subject fetch job id that owns the durable call receipts.
    pub fetch_id: String,
    /// Maximum uncached calls this instance may make across all attempts.
    pub calls: usize,
}

/// What a [`JobKind::BranchRequest`] asks its branch for: a work of this
/// library, and the store listing the branch answered for it
/// (`control_plane::catalog_lookup`). The branch is told the work by its
/// identifiers, never by this id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BranchRequestTarget {
    /// This library's work id.
    pub work_id: String,
    /// Store of the branch listing, as its plain id (`audible`).
    pub store: String,
    /// Lower-cased marketplace of the listing; empty when the store has
    /// none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub marketplace: String,
    /// The store's product id of the listing.
    pub product_id: String,
}

/// Dedup key of a [`JobKind::BranchRequest`]: one active request per
/// `(branch node, work)`.
#[must_use]
pub fn branch_request_dedup_key(node_id: &str, work_id: &str) -> String {
    format!("branch_request:node={node_id}:work={work_id}")
}

/// Dedup key of a [`JobKind::NotifySend`]: one active send per delivery-log
/// row.
#[must_use]
pub fn notify_send_dedup_key(delivery_id: &str) -> String {
    format!("{NOTIFY_DELIVERY_DEDUP_PREFIX}{delivery_id}")
}

/// The prefix of every [`notify_send_dedup_key`].
const NOTIFY_DELIVERY_DEDUP_PREFIX: &str = "notify_send:delivery=";

/// True when a job under `dedup_key` is admitted at most once, whatever
/// state an earlier one ended in: a delivery's send job. A send the
/// operator cancelled (or one that failed) must not be replaced by the
/// sweep, which only re-admits a delivery that never had a job (#1271).
/// Other keys dedup against pending and running jobs only.
#[must_use]
pub fn dedup_admits_once(dedup_key: &str) -> bool {
    dedup_key.starts_with(NOTIFY_DELIVERY_DEDUP_PREFIX)
}

/// Dedup key of a [`JobKind::NotifySend`] that sends account mail: one
/// active send per `account_mail` row.
#[must_use]
pub fn account_mail_dedup_key(mail_id: &str) -> String {
    format!("notify_send:account_mail={mail_id}")
}

/// Dedup key of a [`JobKind::NotifySend`] that answers a password-reset
/// request: one active job per address, so repeated requests collapse.
#[must_use]
pub fn password_reset_request_dedup_key(address: &str) -> String {
    format!("notify_send:password_reset={address}")
}

/// Dedup key of a [`JobKind::PluginScheduled`] fire: one active fire per
/// `(instance, cron)`.
#[must_use]
pub fn plugin_scheduled_dedup_key(plugin_instance_id: &str, cron: &str) -> String {
    format!("plugin_scheduled:instance={plugin_instance_id}:cron={cron}")
}

/// Default envelope version for missing `v` on well-formed legacy rows.
fn default_job_payload_version() -> u32 {
    JOB_PAYLOAD_VERSION
}

impl Default for JobPayload {
    fn default() -> Self {
        Self {
            v: JOB_PAYLOAD_VERSION,
            account: None,
            account_match: bookclerk_storefront::AccountMatch::IdOrLabel,
            title: None,
            plugin_instance_id: None,
            requires: Vec::new(),
            trigger: JobTrigger::Api,
            integration_id: None,
            force: false,
            plugin_id: None,
            source_key: None,
            dest_key: None,
            checkpoint: None,
            invocation_sequence: None,
            resume_pending: false,
            resumed_generation: None,
            pdf_only: false,
            paced: false,
            requires_unsettled_since_ms: None,
            cron: None,
            scheduled_time_ms: None,
            subject: None,
            node_id: None,
            branch_request: None,
            ingest_batch: None,
            convert: None,
            copies_only: false,
            storefront_allowance: None,
            notify_delivery: None,
            account_mail: None,
            password_reset_request: None,
        }
    }
}

/// Admission request for `crate::LibraryStore::enqueue_job`.
#[derive(Debug, Clone)]
pub struct EnqueueJobSpec {
    /// Job kind to run.
    pub kind: JobKind,
    /// Kind-specific filters and trigger metadata.
    pub payload: JobPayload,
    /// Higher values are claimed first (default 0).
    pub priority: i64,
    /// Maximum claims before a failure is terminal.
    pub max_attempts: i64,
    /// Global cap on pending+running rows; enqueue fails when at the cap.
    pub max_pending: i64,
    /// Optional delay before the job becomes claimable.
    pub run_after: Option<DateTime<Utc>>,
}

/// Result of admitting a job into the durable queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnqueueOutcome {
    /// A new row was inserted.
    Created {
        /// New job id.
        id: String,
    },
    /// An equivalent pending/running job already exists (for a key
    /// admitted once, such as a delivery's send job, a job in any state).
    Duplicate {
        /// Existing job id that satisfies the dedup key.
        existing_id: String,
    },
    /// `pending + running` already equals `max_pending`.
    QueueFull,
}

/// Where the next page of routed-claim candidates starts (keyset paging).
///
/// Candidates are ordered by `priority DESC, created_at ASC, id ASC`; the
/// cursor is the last row of the previous page, so rows that leave the
/// pending state between pages never shift the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobClaimCursor {
    /// Priority of the last row read.
    pub priority: i64,
    /// `created_at` (RFC 3339 text) of the last row read.
    pub created_at: String,
    /// Id of the last row read.
    pub id: String,
}

/// One page of routed-claim candidates.
#[derive(Debug, Clone, Default)]
pub struct JobClaimPage {
    /// Readable, not cancel-requested pending jobs, best first.
    pub jobs: Vec<JobRecord>,
    /// Where the next page starts, or `None` when no row remains.
    pub next: Option<JobClaimCursor>,
}

/// Durable job row returned to the daemon API and worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    /// Stable job id (`scan-{uuid}`, …).
    pub id: String,
    /// Job kind (`scan`, `acquire`, `listen_sync`).
    pub kind: JobKind,
    /// Lifecycle state.
    pub state: JobState,
    /// Higher values are claimed first.
    pub priority: i64,
    /// Concurrency class.
    pub resource_class: JobResourceClass,
    /// Kind-specific filters and trigger metadata.
    pub payload: JobPayload,
    /// Human-readable progress string.
    pub progress: Option<String>,
    /// Number of times a worker has claimed this row.
    pub attempt_count: i64,
    /// Maximum claims before a failure becomes terminal.
    pub max_attempts: i64,
    /// Earliest time a pending job may be claimed.
    pub run_after: DateTime<Utc>,
    /// Worker id that currently holds the lease.
    pub lease_owner: Option<String>,
    /// Lease expiry; stale running rows are reclaimed after this.
    pub lease_expires_at: Option<DateTime<Utc>>,
    /// Idempotency key among pending/running rows.
    pub dedup_key: String,
    /// Structured error kind when failed or cancelled.
    pub error_kind: Option<String>,
    /// Operator-facing error text.
    pub error_message: Option<String>,
    /// Cooperative cancel flag.
    pub cancel_requested: bool,
    /// When the row was inserted.
    pub created_at: DateTime<Utc>,
    /// When the row was last modified.
    pub updated_at: DateTime<Utc>,
    /// When a worker first claimed the row.
    pub started_at: Option<DateTime<Utc>>,
    /// When the row reached a terminal state.
    pub finished_at: Option<DateTime<Utc>>,
    /// Per-claim generation used to fence heartbeat and finalization.
    pub lease_generation: i64,
    /// W3C trace parent of the code that queued the job, so its run
    /// continues that trace; `None` when it was queued outside any trace
    /// (or the stored value is malformed).
    #[serde(
        default,
        with = "bookclerk_config::trace_context::serde_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub trace_parent: Option<bookclerk_config::trace_context::TraceParent>,
}

impl JobRecord {
    /// Lease identity for heartbeat and finalization, when this row is claimed.
    #[must_use]
    pub fn fence(&self) -> Option<JobFence> {
        Some(JobFence {
            job_id: self.id.clone(),
            owner: self.lease_owner.clone()?,
            generation: self.lease_generation,
        })
    }
}

/// Lease identity a worker must present to mutate a running job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFence {
    /// Job id that was claimed.
    pub job_id: String,
    /// Worker id stored in `lease_owner`.
    pub owner: String,
    /// `lease_generation` assigned by the successful claim.
    pub generation: i64,
}

/// Scratch path registered against a job for crash cleanup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobTempPath {
    /// Surrogate primary key.
    pub id: i64,
    /// Owning job id.
    pub job_id: String,
    /// Absolute filesystem path.
    pub path: String,
    /// When the path was registered.
    pub created_at: DateTime<Utc>,
    /// Bytes reserved against the job temp quota for this path.
    pub reserved_bytes: u64,
}

/// Next `run_after` after a failed attempt, exponential from a 5s base (capped).
#[must_use]
pub fn job_backoff_run_after(attempt_count: i64, now: DateTime<Utc>) -> DateTime<Utc> {
    let exp = u32::try_from(attempt_count.saturating_sub(1).clamp(0, 8)).unwrap_or(0);
    let secs = 5u64.saturating_mul(2u64.saturating_pow(exp)).min(15 * 60);
    now + chrono::Duration::seconds(i64::try_from(secs).unwrap_or(i64::MAX))
}

/// Where one event stream read starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventStreamStart {
    /// The oldest retained event.
    Oldest,
    /// The first event stored at or after this time.
    Since(DateTime<Utc>),
    /// The first event after this stored `(created_at, id)` position.
    After {
        /// Stored `created_at` text of the last row already read.
        created_at: String,
        /// Event id of the last row already read.
        id: String,
    },
}

/// One page request over the domain-event outbox (`EventPublisher.read`).
#[derive(Debug, Clone)]
pub struct EventStreamRead {
    /// Where the read starts.
    pub start: EventStreamStart,
    /// The reader's consented subscriptions, already narrowed to the types it
    /// asked for. An event is returned when any of them matches it.
    pub subscriptions: Vec<EventCatalogSubscription>,
    /// `Some` limits the read to one account's events; `None` reads every
    /// account, as delivery does for a host-wide invocation.
    pub account_id: Option<String>,
    /// The reader's PluginKey. Its deliveries are filed under this key and
    /// under each of its instance ids; they report which returned events it
    /// missed. Empty reports none.
    pub plugin_key: String,
    /// `[events].retention_days`: nothing older is returned.
    pub retention_days: u64,
    /// Events stored less than this many seconds before `now` are left for a
    /// later read (`crate::EVENT_STREAM_SETTLE_SECS` in production), so a
    /// publication that commits behind a newer one is never skipped.
    pub settle_secs: u64,
    /// Most events to return (at least one).
    pub limit: usize,
    /// Current time, which fixes the retention cutoff.
    pub now: DateTime<Utc>,
}

/// One page of [`EventStreamRead`].
#[derive(Debug, Clone, Default)]
pub struct EventStreamPage {
    /// Matching events, oldest first.
    pub events: Vec<DomainEventRecord>,
    /// Stored `(created_at, id)` of the last row scanned, the next page's
    /// start; `None` when nothing was scanned.
    pub last_scanned: Option<(String, String)>,
    /// True when more events may follow (the page filled or the scan budget
    /// ran out).
    pub more: bool,
    /// Ids of returned events whose delivery to one of the subscriber ids
    /// expired unleased.
    pub expired_event_ids: Vec<String>,
    /// True when the start position is older than the retention window.
    pub truncated: bool,
}

/// Producer-side domain event (or queue message) to persist in the outbox.
///
/// A domain event leaves `queue_name` empty (the bus, [`CORE_EVENTS_QUEUE`])
/// and sets `event_type`. A queue message names its queue and leaves
/// `event_type` empty; `content_type` says how `payload` is encoded and
/// `delay_seconds` holds its deliveries back.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PublishDomainEventSpec {
    /// Stable event id (UUID). Generated when empty.
    #[serde(default)]
    pub id: String,
    /// Event type (`book_acquired`); empty for queue messages.
    #[serde(default)]
    pub event_type: String,
    /// Payload schema version.
    pub schema_version: i64,
    /// Tenant / account id.
    #[serde(default)]
    pub account_id: String,
    /// Producer plugin id (`audible`, …); empty when unknown.
    #[serde(default)]
    pub source: String,
    /// Trace correlation id.
    #[serde(default)]
    pub correlation_id: String,
    /// Causing event or job id.
    #[serde(default)]
    pub causation_id: String,
    /// Unique with `event_type` (duplicate publishes coalesce).
    pub dedup_key: String,
    /// Bounded JSON payload (never media bytes).
    pub payload: String,
    /// FIFO key copied onto each delivery (the edition id for `book_acquired`).
    #[serde(default)]
    pub ordering_key: String,
    /// Queue name; empty means the domain-event bus ([`CORE_EVENTS_QUEUE`]).
    #[serde(default)]
    pub queue_name: String,
    /// Body encoding (`json`, `text`, `bytes`); empty means `json`.
    #[serde(default)]
    pub content_type: String,
    /// Seconds before the first delivery may be claimed (queue messages).
    #[serde(default)]
    pub delay_seconds: u32,
}

/// Result of `crate::LibraryStore::publish_domain_event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PublishDomainEventOutcome {
    /// A new outbox row was inserted.
    Created {
        /// Event id.
        id: String,
    },
    /// An equivalent `(event_type, dedup_key)` row already exists.
    Duplicate {
        /// Existing event id.
        existing_id: String,
    },
}

/// Default delivery resource class (`network`).
pub const EVENT_RESOURCE_CLASS_NETWORK: &str = "network";
/// Queue that carries the domain-event bus (`[events]` producers and consumers).
pub const CORE_EVENTS_QUEUE: &str = "core.events";
/// Prefix of the per-node queues (`node.<node_id>`) node subsystems consume.
pub const NODE_QUEUE_PREFIX: &str = "node.";
/// Queue message body is UTF-8 JSON text.
pub const QUEUE_CONTENT_TYPE_JSON: &str = "json";
/// Queue message body is plain UTF-8 text.
pub const QUEUE_CONTENT_TYPE_TEXT: &str = "text";
/// Queue message body is raw bytes stored as base64 text.
pub const QUEUE_CONTENT_TYPE_BYTES: &str = "bytes";
/// Longest queue name.
pub const MAX_QUEUE_NAME_LEN: usize = 63;

/// Serde default for queue-name fields: the domain-event bus.
fn default_queue_name() -> String {
    CORE_EVENTS_QUEUE.into()
}

/// Serde default for `content_type`: JSON.
fn default_content_type() -> String {
    QUEUE_CONTENT_TYPE_JSON.into()
}

/// True when `name` is `[a-z0-9][a-z0-9._-]*` and at most [`MAX_QUEUE_NAME_LEN`] chars.
///
/// Host-reserved names (`core.events`, `node.<id>`) satisfy this grammar; the
/// manifest validator, not the outbox, keeps plugins off those prefixes.
#[must_use]
pub fn is_valid_queue_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_QUEUE_NAME_LEN
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// Resolves an optional queue name: empty means [`CORE_EVENTS_QUEUE`].
#[must_use]
pub fn queue_name_or_bus(name: &str) -> &str {
    if name.trim().is_empty() {
        CORE_EVENTS_QUEUE
    } else {
        name.trim()
    }
}
/// Live catalog rows quieter than this many seconds are ignored at dispatch.
pub const EVENT_SUBSCRIBER_HEARTBEAT_TTL_SECS: i64 = 60;

/// Prefix of subscriber ids the daemon itself consumes under (`host:discover`,
/// `host:search-index:<node>`). Their deliveries never expire.
pub const HOST_CONSUMER_PREFIX: &str = "host:";

/// How long a delivery may wait, due but never leased, before the host
/// expires it when its consumer declares no `message_retention_period`: one
/// day. A consumer that is deployed but not running stops accumulating work
/// after this, and catches up through the event stream instead.
pub const EVENT_DELIVERY_DEFAULT_RETENTION_SECS: u32 = 86_400;

/// Serde default for [`EventSubscriber::resource_class`].
fn default_event_resource_class() -> String {
    EVENT_RESOURCE_CLASS_NETWORK.into()
}

/// Subscriber snapshot used when creating deliveries for one event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EventSubscriber {
    /// Plugin id that declared a matching subscription.
    pub plugin_id: String,
    /// Concurrency class copied onto the delivery row.
    #[serde(default = "default_event_resource_class")]
    pub resource_class: String,
    /// Claims before the delivery dead-letters; `None` uses the host default
    /// ([`EVENT_DELIVERY_MAX_ATTEMPTS`]). Derived from the consumer's
    /// `max_retries + 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
}

impl EventSubscriber {
    /// Catalog match for `plugin_id` with the default `network` resource class.
    #[must_use]
    pub fn plugin(plugin_id: impl Into<String>) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            resource_class: default_event_resource_class(),
            max_attempts: None,
        }
    }

    /// Effective `max_attempts` for a new delivery row.
    #[must_use]
    pub fn max_attempts_or_default(&self) -> i64 {
        self.max_attempts
            .map_or(EVENT_DELIVERY_MAX_ATTEMPTS, i64::from)
            .max(1)
    }
}

impl Default for EventSubscriber {
    fn default() -> Self {
        Self::plugin(String::new())
    }
}

/// One `[capabilities.events.subscriptions]` row persisted in `event_subscriber_nodes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventCatalogSubscription {
    /// Versioned event type (`book_acquired`, …).
    #[serde(rename = "type")]
    pub event_type: String,
    /// Schema versions this guest can consume (default `[1]`).
    #[serde(default = "default_catalog_schema_versions")]
    pub schema_versions: Vec<u32>,
    /// Whether `EventResult::Suspended` is supported for this type.
    #[serde(default)]
    pub supports_suspend: bool,
    /// Concurrency class (default `"network"`).
    #[serde(default = "default_event_resource_class")]
    pub resource_class: String,
    /// Optional host-owned payload object filter (top-level key equality).
    #[serde(default)]
    pub filter: Option<serde_json::Value>,
    /// Queue this subscription consumes; empty means the domain-event bus.
    /// A plugin-owned queue matches by name only (no type, schema, or filter).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub queue: String,
    /// Redeliveries before dead-lettering; `None` uses the host default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_retries: Option<u32>,
    /// Queue that receives a message once `max_retries` is exhausted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_letter_queue: Option<String>,
    /// Seconds a retried message waits before redelivery.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub retry_delay_secs: u32,
    /// Seconds a delivery may wait, due but never leased, before the host
    /// expires it (the consumer's `message_retention_period`). `None` uses
    /// [`EVENT_DELIVERY_DEFAULT_RETENTION_SECS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_retention_secs: Option<u32>,
    /// Whether the subscriber may learn who an event is about. Without it
    /// the filter is matched against what the subscriber would receive
    /// ([`crate::host_events::payload_without_identity`]), so a filter on a
    /// patron's id matches nothing instead of revealing the patron.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub identity: bool,
    /// Plugin keys whose events are accepted; empty accepts any publisher.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// Set on the queue the host announces the plugin's link codes on, with
    /// what the web app says about them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_codes: Option<LinkCodeCatalog>,
}

/// Starts [`DomainEventRecord::source`] of a message that announces a link
/// code; the key of the plugin the code is for follows. No plugin's own key
/// starts like this, so a plugin's message is never taken for one.
pub const LINK_CODE_SOURCE: &str = "link-code>";

/// The link codes a subscriber takes, as its manifest's `[link_codes]`
/// declares them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkCodeCatalog {
    /// Key of the plugin. Another plugin may consume a queue of the same
    /// name; a code's announcement goes to this one only.
    #[serde(default)]
    pub plugin_key: String,
    /// Codes that link a patron's account elsewhere to them; `None` when the
    /// plugin takes none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patron: Option<LinkCodeText>,
    /// Codes that connect something for the whole library; `None` when the
    /// plugin takes none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LinkCodeText>,
}

/// What the web app says about one kind of link code.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkCodeText {
    /// What is linked, such as `Discord`.
    pub name: String,
    /// Where to type the code, in one sentence.
    pub hint: String,
}

/// Serde skip predicate for zero delays.
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// Default `[1]` when a catalog subscription omits `schema_versions`.
fn default_catalog_schema_versions() -> Vec<u32> {
    vec![1]
}

impl EventCatalogSubscription {
    /// Build a type+schema subscription with default resource class and no filter.
    #[must_use]
    pub fn new(event_type: impl Into<String>, schema_versions: Vec<u32>) -> Self {
        Self {
            event_type: event_type.into(),
            schema_versions,
            supports_suspend: false,
            resource_class: default_event_resource_class(),
            filter: None,
            queue: String::new(),
            max_retries: None,
            dead_letter_queue: None,
            retry_delay_secs: 0,
            message_retention_secs: None,
            identity: false,
            from: Vec::new(),
            link_codes: None,
        }
    }

    /// Build a plugin-owned queue subscription (`[[queues.consumers]]`).
    #[must_use]
    pub fn queue(queue: impl Into<String>) -> Self {
        Self {
            event_type: String::new(),
            schema_versions: Vec::new(),
            supports_suspend: false,
            resource_class: default_event_resource_class(),
            filter: None,
            queue: queue.into(),
            max_retries: None,
            dead_letter_queue: None,
            retry_delay_secs: 0,
            message_retention_secs: None,
            identity: false,
            from: Vec::new(),
            link_codes: None,
        }
    }

    /// Queue this subscription consumes (`core.events` when unset).
    #[must_use]
    pub fn queue_name(&self) -> &str {
        queue_name_or_bus(&self.queue)
    }

    /// True for a plugin-owned queue subscription (not the domain-event bus).
    #[must_use]
    pub fn is_queue(&self) -> bool {
        self.queue_name() != CORE_EVENTS_QUEUE
    }

    /// `max_attempts` for deliveries created from this subscription.
    #[must_use]
    pub fn max_attempts(&self) -> Option<u32> {
        self.max_retries.map(|r| r.saturating_add(1))
    }
}

/// Live per-node catalog row (`event_subscriber_nodes`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventSubscriberNodeRecord {
    /// Daemon node id.
    pub node_id: String,
    /// Canonical PluginKey of the subscriber (not the display alias).
    pub plugin_id: String,
    /// Declared subscriptions on this node.
    pub subscriptions: Vec<EventCatalogSubscription>,
    /// Whether this node wants matching events for `plugin_id`.
    pub enabled: bool,
    /// Last heartbeat from this node.
    pub heartbeat_at: DateTime<Utc>,
}

/// Library-authoritative catalog row after collapsing live nodes by `plugin_id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventSubscriberCatalogRecord {
    /// Canonical PluginKey of the subscriber (not the display alias).
    pub plugin_id: String,
    /// Union of subscriptions from live enabled nodes.
    pub subscriptions: Vec<EventCatalogSubscription>,
    /// Whether any live node has this plugin enabled.
    pub enabled: bool,
    /// Latest heartbeat among contributing live rows.
    pub updated_at: DateTime<Utc>,
}

/// Collapse live per-node rows into one catalog record per `plugin_id`.
///
/// `enabled` is true when any live row is enabled. Subscriptions are the union
/// of enabled live rows (disabled nodes do not contribute filters).
#[must_use]
pub fn collapse_live_subscriber_nodes(
    rows: &[EventSubscriberNodeRecord],
) -> Vec<EventSubscriberCatalogRecord> {
    let mut by_plugin: BTreeMap<String, EventSubscriberCatalogRecord> = BTreeMap::new();
    for row in rows {
        let entry = by_plugin.entry(row.plugin_id.clone()).or_insert_with(|| {
            EventSubscriberCatalogRecord {
                plugin_id: row.plugin_id.clone(),
                subscriptions: Vec::new(),
                enabled: false,
                updated_at: row.heartbeat_at,
            }
        });
        if row.heartbeat_at > entry.updated_at {
            entry.updated_at = row.heartbeat_at;
        }
        if row.enabled {
            entry.enabled = true;
            entry
                .subscriptions
                .extend(row.subscriptions.iter().cloned());
        }
    }
    by_plugin.into_values().collect()
}

/// Operator-visible delivery-queue counters for `GET /api/status`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventDeliveryMetrics {
    /// `pending` rows with no checkpoint (not suspended).
    pub pending: i64,
    /// Currently claimed rows.
    pub running: i64,
    /// `pending` rows that hold a suspend checkpoint.
    pub suspended: i64,
    /// Dead-lettered rows.
    pub dead_letter: i64,
    /// Successfully acked rows.
    pub acked: i64,
    /// Age in seconds of the oldest `pending` row, when any exist.
    pub oldest_pending_age_secs: Option<i64>,
    /// Durable retry outcomes (including reclaim-as-retry).
    pub retries_total: i64,
    /// Durable suspend outcomes.
    pub suspensions_total: i64,
    /// Durable transitions into `dead_letter`.
    pub dead_letters_total: i64,
    /// Average first-dispatch latency in milliseconds, when sampled.
    pub dispatch_latency_ms_avg: Option<i64>,
    /// Average `onEvent` handler duration in milliseconds, when sampled.
    pub handler_latency_ms_avg: Option<i64>,
}

/// True when `filter` is absent/empty or every filter key equals the payload object value.
#[must_use]
pub fn event_filter_matches(filter: Option<&serde_json::Value>, payload_json: &str) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    let serde_json::Value::Object(filter_obj) = filter else {
        return false;
    };
    if filter_obj.is_empty() {
        return true;
    }
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(payload_json) else {
        return false;
    };
    let serde_json::Value::Object(payload_obj) = payload else {
        return false;
    };
    filter_obj
        .iter()
        .all(|(key, value)| payload_obj.get(key) == Some(value))
}

/// Host-derived wake grant: schema versions plus an intersected payload filter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventWakeGrant {
    /// Schema versions this grant may observe.
    #[serde(rename = "schemaVersions")]
    pub schema_versions: Vec<u32>,
    /// Intersected payload object filter; `None` / empty object matches any payload.
    #[serde(default)]
    pub filter: Option<serde_json::Value>,
    /// Whether the filter may look at who an event is about, as on
    /// [`EventCatalogSubscription::identity`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub identity: bool,
    /// Plugin keys whose events may wake the delivery; empty accepts any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
}

/// The parts of an event a filter or wake grant is matched against.
#[derive(Debug, Clone, Copy)]
pub struct EventFacts<'a> {
    /// Event type.
    pub event_type: &'a str,
    /// Payload schema version.
    pub schema_version: i64,
    /// Account on the envelope; may be empty.
    pub account_id: &'a str,
    /// Plugin key of the publisher; may be empty.
    pub source: &'a str,
    /// Stored JSON payload.
    pub payload: &'a str,
}

impl EventFacts<'_> {
    /// Whether `filter` matches what a subscriber gets of the payload.
    ///
    /// # Arguments
    ///
    /// * `filter` - Top-level payload values to match; `None` matches all.
    /// * `identity` - Whether the subscriber may learn who the event is
    ///   about.
    fn matches(&self, filter: Option<&serde_json::Value>, identity: bool) -> bool {
        // Only a filter reads the payload, so events that no subscriber
        // filters are never parsed.
        let unfiltered = filter.is_none_or(
            |filter| matches!(filter, serde_json::Value::Object(keys) if keys.is_empty()),
        );
        if unfiltered || identity {
            return event_filter_matches(filter, self.payload);
        }
        let payload = crate::host_events::payload_without_identity(
            self.event_type,
            self.account_id,
            self.payload,
        );
        event_filter_matches(filter, &payload)
    }

    /// Whether the publisher is one of `from`; an empty list accepts any.
    fn published_by(&self, from: &[String]) -> bool {
        from.is_empty() || from.iter().any(|key| key == self.source)
    }
}

/// Merge declared and requested payload filters; `None` on a same-key conflict.
#[must_use]
pub fn intersect_event_filters(
    declared: Option<&serde_json::Value>,
    requested: Option<&serde_json::Value>,
) -> Option<serde_json::Value> {
    fn as_map(
        v: Option<&serde_json::Value>,
    ) -> Option<&serde_json::Map<String, serde_json::Value>> {
        match v {
            None => None,
            Some(serde_json::Value::Object(m)) if m.is_empty() => None,
            Some(serde_json::Value::Object(m)) => Some(m),
            Some(_) => None,
        }
    }
    match (as_map(declared), as_map(requested)) {
        (None, None) => Some(serde_json::Value::Object(serde_json::Map::new())),
        (Some(m), None) | (None, Some(m)) => Some(serde_json::Value::Object(m.clone())),
        (Some(left), Some(right)) => {
            let mut out = left.clone();
            for (key, value) in right {
                if let Some(existing) = out.get(key) {
                    if existing != value {
                        return None;
                    }
                } else {
                    out.insert(key.clone(), value.clone());
                }
            }
            Some(serde_json::Value::Object(out))
        }
    }
}

/// Build wake grants from declared subscriptions for `wake_type`.
///
/// Empty `wake_type` yields no grants (timestamp-only). A type with no matching
/// subscription returns `"wake event type not subscribed"`. When every matching
/// subscription conflicts with the requested filter, returns
/// `"wake filter not within subscription"`.
///
/// # Errors
///
/// Returns a static reason when the type is undeclared or the requested filter
/// cannot intersect any declared filter.
pub fn wake_grants_from_subscriptions(
    subs: &[EventCatalogSubscription],
    wake_type: &str,
    requested_filter_json: &str,
) -> std::result::Result<Vec<EventWakeGrant>, &'static str> {
    let wake = wake_type.trim();
    if wake.is_empty() {
        return Ok(Vec::new());
    }
    let requested = if requested_filter_json.trim().is_empty() {
        None
    } else {
        let parsed: serde_json::Value = serde_json::from_str(requested_filter_json)
            .map_err(|_| "wake filter not within subscription")?;
        if !parsed.is_object() {
            return Err("wake filter not within subscription");
        }
        Some(parsed)
    };
    let eligible: Vec<&EventCatalogSubscription> = subs
        .iter()
        .filter(|s| !s.is_queue() && s.event_type == wake)
        .collect();
    if eligible.is_empty() {
        return Err("wake event type not subscribed");
    }
    let mut grants = Vec::new();
    for sub in eligible {
        let Some(filter) = intersect_event_filters(sub.filter.as_ref(), requested.as_ref()) else {
            continue;
        };
        let filter = match &filter {
            serde_json::Value::Object(m) if m.is_empty() => None,
            other => Some(other.clone()),
        };
        grants.push(EventWakeGrant {
            schema_versions: sub.schema_versions.clone(),
            filter,
            identity: sub.identity,
            from: sub.from.clone(),
        });
    }
    if grants.is_empty() {
        return Err("wake filter not within subscription");
    }
    Ok(grants)
}

/// True when an event matches persisted wake grants, or legacy type+filter rows.
///
/// # Arguments
///
/// * `grants_json` - The wake grants saved when the delivery suspended.
/// * `legacy_filter_json` - The filter of a row without grants.
/// * `event` - The event that may wake the delivery.
/// * `identity` - Whether the subscriber may now learn who events are about;
///   false withholds it from a grant that was saved with it.
#[must_use]
pub fn event_matches_wake_grants(
    grants_json: &str,
    legacy_filter_json: &str,
    event: &EventFacts<'_>,
    identity: bool,
) -> bool {
    let grants_json = grants_json.trim();
    if grants_json.is_empty() || grants_json == "[]" {
        let filter = if legacy_filter_json.trim().is_empty() {
            None
        } else {
            serde_json::from_str(legacy_filter_json).ok()
        };
        return event.matches(filter.as_ref(), false);
    }
    let Ok(grants) = serde_json::from_str::<Vec<EventWakeGrant>>(grants_json) else {
        return false;
    };
    grants.iter().any(|grant| {
        grant
            .schema_versions
            .iter()
            .any(|v| i64::from(*v) == event.schema_version)
            && event.published_by(&grant.from)
            && event.matches(grant.filter.as_ref(), grant.identity && identity)
    })
}

/// True when `event` may wake a suspended delivery under what its plugin is
/// allowed now, not only under what it was allowed when it suspended.
///
/// # Arguments
///
/// * `grants_json` - The wake grants saved when the delivery suspended.
/// * `legacy_filter_json` - The filter of a row without grants.
/// * `event` - The event that may wake the delivery.
/// * `current` - The plugin's live subscriptions; `None` when no live node
///   registers the plugin, which withholds who the event is about.
#[must_use]
pub fn event_may_wake(
    grants_json: &str,
    legacy_filter_json: &str,
    event: &EventFacts<'_>,
    current: Option<&[EventCatalogSubscription]>,
) -> bool {
    let matches =
        |identity| event_matches_wake_grants(grants_json, legacy_filter_json, event, identity);
    current.map_or_else(
        || matches(false),
        |subs| {
            subs.iter().any(|sub| {
                !sub.is_queue() && bus_subscription_matches(sub, event) && matches(sub.identity)
            })
        },
    )
}

/// True when a subscription on the domain-event bus asks for `event`'s type,
/// schema version, publisher and payload values.
fn bus_subscription_matches(sub: &EventCatalogSubscription, event: &EventFacts<'_>) -> bool {
    sub.event_type == event.event_type
        && sub
            .schema_versions
            .iter()
            .any(|v| i64::from(*v) == event.schema_version)
        && event.published_by(&sub.from)
        && event.matches(sub.filter.as_ref(), sub.identity)
}

/// How far one claimed wake tick got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PendingWakeProgress {
    /// Events this tick claimed and processed one delivery page for.
    pub claimed: u32,
    /// True when another tick should run (saved cursor or remaining flags).
    pub still_pending: bool,
}

/// True when one catalog subscription matches `event` type, schema, class, and filter.
#[must_use]
pub fn subscription_matches_event(
    sub: &EventCatalogSubscription,
    event: &DomainEventRecord,
) -> bool {
    let class = if sub.resource_class.trim().is_empty() {
        EVENT_RESOURCE_CLASS_NETWORK
    } else {
        sub.resource_class.trim()
    };
    if class != EVENT_RESOURCE_CLASS_NETWORK || sub.queue_name() != event.queue_name {
        return false;
    }
    if sub.is_queue() {
        // Plugin-owned queues carry opaque messages: the name is the contract.
        // The host's own announcement of a link code is for one plugin.
        return event
            .source
            .strip_prefix(LINK_CODE_SOURCE)
            .is_none_or(|plugin_key| {
                sub.link_codes
                    .as_ref()
                    .is_some_and(|codes| codes.plugin_key == plugin_key)
            });
    }
    bus_subscription_matches(sub, &event.facts())
}

/// Enabled catalog rows that match `event` type, schema version, and filter.
#[must_use]
pub fn catalog_subscribers_for_event(
    catalog: &[EventSubscriberCatalogRecord],
    event: &DomainEventRecord,
) -> Vec<EventSubscriber> {
    let mut out = Vec::new();
    for row in catalog {
        if !row.enabled {
            continue;
        }
        let Some(sub) = row
            .subscriptions
            .iter()
            .find(|s| subscription_matches_event(s, event))
        else {
            continue;
        };
        out.push(EventSubscriber {
            plugin_id: row.plugin_id.clone(),
            resource_class: EVENT_RESOURCE_CLASS_NETWORK.into(),
            max_attempts: sub.max_attempts(),
        });
    }
    out
}

/// Immutable outbox envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DomainEventRecord {
    /// Event id.
    pub id: String,
    /// Event type.
    pub event_type: String,
    /// Payload schema version.
    pub schema_version: i64,
    /// Occurrence time.
    pub occurred_at: DateTime<Utc>,
    /// Tenant / account id.
    pub account_id: String,
    /// Producer plugin id (`audible`, …); empty when unknown.
    #[serde(default)]
    pub source: String,
    /// Trace correlation id.
    pub correlation_id: String,
    /// Causing id.
    pub causation_id: String,
    /// Producer idempotency key.
    pub dedup_key: String,
    /// Bounded JSON payload.
    pub payload: String,
    /// Producer FIFO key copied onto each delivery.
    pub ordering_key: String,
    /// `pending` or `dispatched`.
    pub dispatch_state: String,
    /// Insert time.
    pub created_at: DateTime<Utc>,
    /// True until a wake pass for this event has completed.
    #[serde(default)]
    pub wake_pending: bool,
    /// Queue this row belongs to (`core.events` for domain events).
    #[serde(default = "default_queue_name")]
    pub queue_name: String,
    /// Body encoding of `payload` (`json`, `text`, `bytes`).
    #[serde(default = "default_content_type")]
    pub content_type: String,
    /// Earliest delivery time for a delayed queue message.
    #[serde(default)]
    pub deliver_after: Option<DateTime<Utc>>,
}

impl DomainEventRecord {
    /// True for a plugin-owned queue message (not a domain event).
    #[must_use]
    pub fn is_queue_message(&self) -> bool {
        self.queue_name != CORE_EVENTS_QUEUE
    }

    /// What subscriptions and wake grants match against.
    #[must_use]
    pub fn facts(&self) -> EventFacts<'_> {
        EventFacts {
            event_type: &self.event_type,
            schema_version: self.schema_version,
            account_id: &self.account_id,
            source: &self.source,
            payload: &self.payload,
        }
    }
}

/// Per-subscriber delivery row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventDeliveryRecord {
    /// Delivery id (`{event_id}:{plugin_id}`).
    pub id: String,
    /// Parent event id.
    pub event_id: String,
    /// Subscriber plugin id.
    pub plugin_id: String,
    /// Stable idempotency key.
    pub idempotency_key: String,
    /// Lifecycle state.
    pub state: String,
    /// Claim count (not incremented on resume).
    pub attempt_count: i64,
    /// Max claims before dead-letter.
    pub max_attempts: i64,
    /// Current lease owner.
    pub lease_owner: Option<String>,
    /// Lease expiry.
    pub lease_expires_at: Option<DateTime<Utc>>,
    /// Fence generation.
    pub lease_generation: i64,
    /// Earliest claim time.
    pub run_after: DateTime<Utc>,
    /// Resume ordinal.
    pub invocation_sequence: i64,
    /// Next claim should resume rather than increment attempt.
    pub resume_pending: bool,
    /// Suspend checkpoint JSON.
    pub checkpoint_json: Option<String>,
    /// Checkpoint schema version.
    pub checkpoint_schema_version: i64,
    /// FIFO key.
    pub ordering_key: String,
    /// Terminal outcome.
    pub outcome: Option<String>,
    /// Operator-facing error.
    pub error_message: Option<String>,
    /// Insert time.
    pub created_at: DateTime<Utc>,
    /// Last-modified time.
    pub updated_at: DateTime<Utc>,
    /// Cooperative cancel flag for a running delivery.
    #[serde(default)]
    pub cancel_requested: bool,
    /// Concurrency class (`network` today).
    #[serde(default = "default_event_resource_class")]
    pub resource_class: String,
    /// Event type that can wake this suspended delivery; empty = timestamp-only.
    #[serde(default)]
    pub wake_event_type: String,
    /// Host-owned payload object filter JSON for event-wake; empty = type only.
    #[serde(default)]
    pub wake_filter_json: String,
    /// Host-derived wake grants JSON; empty falls back to type + `wake_filter_json`.
    #[serde(default)]
    pub wake_grants_json: String,
    /// Queue of the parent event, copied at dispatch.
    #[serde(default = "default_queue_name")]
    pub queue_name: String,
    /// W3C trace parent of the publisher, copied at dispatch, so the
    /// delivery continues its trace; `None` when it was published outside
    /// any trace (or the stored value is malformed).
    #[serde(
        default,
        with = "bookclerk_config::trace_context::serde_opt",
        skip_serializing_if = "Option::is_none"
    )]
    pub trace_parent: Option<bookclerk_config::trace_context::TraceParent>,
}

impl EventDeliveryRecord {
    /// Fence for heartbeat / complete / fail / suspend.
    #[must_use]
    pub fn fence(&self) -> EventDeliveryFence {
        EventDeliveryFence {
            delivery_id: self.id.clone(),
            owner: self.lease_owner.clone().unwrap_or_default(),
            generation: self.lease_generation,
        }
    }
}

/// Claim fence for an event delivery (mirrors [`JobFence`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventDeliveryFence {
    /// Delivery id that was claimed.
    pub delivery_id: String,
    /// Worker id stored in `lease_owner`.
    pub owner: String,
    /// `lease_generation` assigned by the successful claim.
    pub generation: i64,
}

/// Default max delivery attempts before dead-letter.
pub const EVENT_DELIVERY_MAX_ATTEMPTS: i64 = 8;

#[cfg(test)]
mod wake_grant_tests {
    use super::*;

    #[test]
    fn event_matches_wake_grants_honors_schema_and_filter() {
        let facts = |schema_version, payload| EventFacts {
            event_type: "book_acquired",
            schema_version,
            account_id: "",
            source: "audible",
            payload,
        };
        let grants = serde_json::to_string(&[EventWakeGrant {
            schema_versions: vec![1],
            filter: Some(serde_json::json!({"source": "audible"})),
            identity: false,
            from: Vec::new(),
        }])
        .unwrap();
        let audible = r#"{"source":"audible"}"#;
        assert!(event_matches_wake_grants(
            &grants,
            "",
            &facts(1, audible),
            true
        ));
        assert!(!event_matches_wake_grants(
            &grants,
            "",
            &facts(2, audible),
            true
        ));
        assert!(!event_matches_wake_grants(
            &grants,
            "",
            &facts(1, r#"{"source":"libro"}"#),
            true
        ));
        assert!(event_matches_wake_grants(
            "",
            audible,
            &facts(2, audible),
            true
        ));
    }

    #[test]
    fn a_filter_sees_a_person_only_with_identity() {
        let event = EventFacts {
            event_type: "progress_updated",
            schema_version: 1,
            account_id: "",
            source: "",
            payload: r#"{"userId":"u1","editionId":"e1"}"#,
        };
        let grant = |identity| {
            serde_json::to_string(&[EventWakeGrant {
                schema_versions: vec![1],
                filter: Some(serde_json::json!({"userId": "u1"})),
                identity,
                from: Vec::new(),
            }])
            .unwrap()
        };
        assert!(event_matches_wake_grants(&grant(true), "", &event, true));
        assert!(!event_matches_wake_grants(&grant(false), "", &event, true));
        // A row stored before grants were structured says nothing about
        // identity, so it never matches on one.
        assert!(!event_matches_wake_grants(
            "",
            r#"{"userId":"u1"}"#,
            &event,
            true
        ));
        assert!(event_matches_wake_grants(
            "",
            r#"{"editionId":"e1"}"#,
            &event,
            true
        ));
    }

    #[test]
    fn a_wake_needs_what_the_plugin_is_allowed_now() {
        let event = EventFacts {
            event_type: "progress_updated",
            schema_version: 1,
            account_id: "",
            source: "",
            payload: r#"{"userId":"u1","editionId":"e1"}"#,
        };
        let saved = |filter| {
            serde_json::to_string(&[EventWakeGrant {
                schema_versions: vec![1],
                filter: Some(filter),
                identity: true,
                from: Vec::new(),
            }])
            .unwrap()
        };
        let person = saved(serde_json::json!({"userId": "u1"}));
        let edition = saved(serde_json::json!({"editionId": "e1"}));
        let now = |event_type: &str, identity| {
            let mut sub = EventCatalogSubscription::new(event_type, vec![1]);
            sub.identity = identity;
            [sub]
        };
        let named = now("progress_updated", true);
        let unnamed = now("progress_updated", false);
        let other = now("book_acquired", true);
        assert!(event_may_wake(&person, "", &event, Some(&named)));
        assert!(!event_may_wake(&person, "", &event, Some(&unnamed)));
        assert!(event_may_wake(&edition, "", &event, Some(&unnamed)));
        assert!(!event_may_wake(&edition, "", &event, Some(&other)));
        assert!(!event_may_wake(&edition, "", &event, Some(&[])));
        // No live node says what the plugin may see.
        assert!(!event_may_wake(&person, "", &event, None));
        assert!(event_may_wake(&edition, "", &event, None));
    }

    #[test]
    fn a_wake_accepts_only_the_named_publishers() {
        let event = |source| EventFacts {
            event_type: "price_dropped",
            schema_version: 1,
            account_id: "",
            source,
            payload: "{}",
        };
        let grants = serde_json::to_string(&[EventWakeGrant {
            schema_versions: vec![1],
            filter: None,
            identity: false,
            from: vec!["platform:bookclerk/source-chirp".into()],
        }])
        .unwrap();
        assert!(event_matches_wake_grants(
            &grants,
            "",
            &event("platform:bookclerk/source-chirp"),
            true
        ));
        assert!(!event_matches_wake_grants(
            &grants,
            "",
            &event("source-chirp"),
            true
        ));
        assert!(!event_matches_wake_grants(&grants, "", &event(""), true));
    }
}

#[cfg(test)]
mod discover_dedup_tests {
    use super::*;

    #[test]
    fn a_pinned_discover_fetch_dedups_per_instance() {
        let payload = |instance: Option<&str>| JobPayload {
            subject: Some(String::from("user:3")),
            plugin_instance_id: instance.map(str::to_string),
            ..JobPayload::default()
        };
        assert_eq!(
            JobKind::DiscoverCandidates.dedup_key(&payload(None)),
            "discover_candidates:subject=user:3"
        );
        // An empty pin is the subject's own fetch.
        assert_eq!(
            JobKind::DiscoverCandidates.dedup_key(&payload(Some(""))),
            "discover_candidates:subject=user:3"
        );
        assert_eq!(
            JobKind::DiscoverCandidates.dedup_key(&payload(Some("i1"))),
            "discover_candidates:subject=user:3:instance=i1"
        );
        assert_ne!(
            JobKind::DiscoverCandidates.dedup_key(&payload(Some("i1"))),
            JobKind::DiscoverCandidates.dedup_key(&payload(Some("i2")))
        );
    }
}

#[cfg(test)]
mod cache_sweep_tests {
    use super::*;

    #[test]
    fn a_cache_sweep_round_trips_and_dedups_per_node() {
        assert_eq!(JobKind::parse("cache_sweep"), Some(JobKind::CacheSweep));
        assert_eq!(JobKind::CacheSweep.as_str(), "cache_sweep");
        let pinned = |node: &str| JobPayload {
            node_id: Some(node.into()),
            ..JobPayload::default()
        };
        assert_eq!(
            JobKind::CacheSweep.dedup_key(&pinned("node-a")),
            "cache_sweep:node=node-a"
        );
        assert_ne!(
            JobKind::CacheSweep.dedup_key(&pinned("node-a")),
            JobKind::CacheSweep.dedup_key(&pinned("node-b"))
        );
        assert_eq!(
            JobKind::CacheSweep.dedup_key(&JobPayload::default()),
            "cache_sweep:node=-"
        );
        assert_eq!(
            JobKind::parse("search_index_rebuild"),
            Some(JobKind::SearchIndexRebuild)
        );
        assert_eq!(
            JobKind::SearchIndexRebuild.dedup_key(&pinned("node-a")),
            "search_index_rebuild:node=node-a"
        );
        // The pin is kept through storage and left out when absent.
        let json = serde_json::to_string(&pinned("node-a")).unwrap();
        assert!(json.contains("\"node_id\":\"node-a\""), "{json}");
        let back: JobPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(back.node_id.as_deref(), Some("node-a"));
        let plain = serde_json::to_string(&JobPayload::default()).unwrap();
        assert!(!plain.contains("node_id"), "{plain}");
    }
}
