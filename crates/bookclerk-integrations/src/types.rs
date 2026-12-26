//! Shared integration types.

use serde::{Deserialize, Serialize};

/// Health snapshot for one integration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrationHealth {
    /// Integration id this health row describes (`audiobookshelf`, …).
    pub id: String,
    /// When true, this feature or account is active.
    pub enabled: bool,
    /// When true, the last health probe succeeded.
    pub ok: bool,
    /// Optional human-readable health or error detail.
    pub detail: Option<String>,
}

/// One image a `media_download` plugin downloaded, or why it could not.
///
/// The body is untrusted bytes as the remote server sent them: callers must
/// sniff, decode and re-encode it before storing or serving it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchedMedia {
    /// The requested URL, verbatim.
    pub url: String,
    /// Response body, at most the `max_bytes` the call asked for; `None` when
    /// nothing was stored.
    pub body: Option<Vec<u8>>,
    /// `Content-Type` the server sent. Advisory only.
    pub content_type: Option<String>,
    /// Why there is no body, as the plugin or the host sink reported it;
    /// `None` when there is a body or the image was not modified.
    pub error: Option<String>,
    /// The server answered `304 Not Modified` to the URL's conditions:
    /// there is no body and the caller's copy is still current.
    pub not_modified: bool,
    /// The server answered that the media does not exist (HTTP `404 Not
    /// Found` or `410 Gone`), so there is no body. Only set together with
    /// `error`; a caller can treat it as an expected miss rather than a
    /// failed download.
    pub missing: bool,
    /// Length of the complete body in bytes, when the call asked for a range
    /// of it and the server sent just that; untrusted.
    pub complete_length: Option<u64>,
    /// Upstream's caching headers, verbatim and untrusted: the caller parses
    /// and bounds them.
    pub headers: CoverHeaders,
}

/// What a `mediaDownload` plugin streaming one body to the host
/// ([`crate::Integration::stream_media`]) has sent so far. The bytes are
/// untrusted, as in [`FetchedMedia`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaBodyEvent {
    /// The body starts: the length the plugin stated for it (the server's
    /// `Content-Length`), when it stated one. Untrusted: the bytes that
    /// follow may run short or long of it.
    Begin {
        /// Stated length in bytes; `None` when unknown.
        content_length: Option<u64>,
    },
    /// The next bytes of the body, in order.
    Bytes(Vec<u8>),
}

/// The caching headers an image server sent with one answer, verbatim as
/// the `media_download` plugin passed them on (each at most the ABI's
/// `maxDownloadHeaderBytes`); `None` for a header it did not send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoverHeaders {
    /// `ETag`.
    pub etag: Option<String>,
    /// `Last-Modified`.
    pub last_modified: Option<String>,
    /// `Cache-Control`.
    pub cache_control: Option<String>,
    /// `Expires`.
    pub expires: Option<String>,
    /// `Date`.
    pub date: Option<String>,
    /// `Age`.
    pub age: Option<String>,
}

/// External user resolved via integration credential login or watcher.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalUser {
    /// Integration / storefront id that owns this external identity.
    pub provider: String,
    /// Remote system's user id (never a Bookclerk user id).
    pub external_user_id: String,
    /// Optional human-facing name from the remote system.
    pub display_name: Option<String>,
    /// Ephemeral token from the remote system (e.g. ABS JWT). Never persisted.
    #[serde(default, skip_serializing)]
    pub access_token: Option<String>,
}

/// One listening / progress row from any integration (ABS, plugins, …).
///
/// Hosts upsert these into the generic `listening_progress` table; ranking never
/// sees the originating adapter—only these fields.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ListeningProgressSnapshot {
    /// Remote system's user id (never a Bookclerk user id).
    pub external_user_id: String,
    /// Remote library item id for progress matching.
    pub external_item_id: String,
    /// Bookclerk portal identity row id when already linked.
    #[serde(default)]
    pub identity_id: Option<i64>,
    /// Display title as shown on the storefront or library card.
    #[serde(default)]
    pub title: Option<String>,
    /// Comma-separated author names when the storefront provides them.
    #[serde(default)]
    pub authors: Option<String>,
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    #[serde(default)]
    pub asin: Option<String>,
    /// Canonical ISBN-13 (or ISBN-10 normalized) when published.
    #[serde(default)]
    pub isbn: Option<String>,
    /// Fraction complete in `[0.0, 1.0]` when the remote reports it.
    #[serde(default)]
    pub progress: Option<f64>,
    /// Playback position in seconds from the start of the title.
    #[serde(default)]
    pub current_time_seconds: Option<f64>,
    /// Total title duration in seconds when known.
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    /// When true, the remote marks this title as finished.
    #[serde(default)]
    pub is_finished: bool,
    /// UTC timestamp of the last playback event when known.
    #[serde(default)]
    pub last_listened_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// One stretch of listening an integration's server recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySession {
    /// The server's id for the session.
    pub session_id: String,
    /// The server's id for the listener.
    pub external_user_id: String,
    /// Amazon ASIN of the book when known.
    pub asin: Option<String>,
    /// ISBN of the book when known.
    pub isbn: Option<String>,
    /// When listening began.
    pub started_at: chrono::DateTime<chrono::Utc>,
    /// When it last moved on.
    pub ended_at: chrono::DateTime<chrono::Utc>,
    /// Time spent listening in between.
    pub listened: bookclerk_library::PlaybackMs,
}

/// One page of an integration's listening history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryPage {
    /// The sessions that could be read.
    pub sessions: Vec<HistorySession>,
    /// The plugin's mark after them, to ask from next.
    pub cursor: String,
    /// Whether more is waiting right now.
    pub more: bool,
}

/// Result of syncing listening progress across one or more integrations.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncListeningSummary {
    /// Number of listening_progress rows written or updated.
    pub upserted: usize,
    /// Per-integration breakdown of upsert counts and errors.
    pub by_provider: Vec<SyncListeningProviderResult>,
}

/// Per-integration outcome from [`crate::IntegrationRegistry::sync_listening_progress_all`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncListeningProviderResult {
    /// Stable identifier for this item.
    pub id: String,
    /// Number of listening_progress rows written or updated.
    pub upserted: usize,
    /// Operator-facing error text when this step failed; `None` on success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
