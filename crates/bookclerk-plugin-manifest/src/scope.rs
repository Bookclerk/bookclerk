//! Consent scopes: the names an Administrator approves for what a plugin
//! may read and change.
//!
//! A scope is `<area>[.identity]:<access>`, such as `activity.wishlist:read`.
//! The areas form a tree (`library`, `activity`, `plugins`), and authors never
//! write scopes: they declare events in `plugin.toml`, and the host maps each
//! row to its scope ([`PluginManifest::scope_requests`]).
//!
//! `.identity` is the separate permission to learn *who* an event is about:
//! the patron, the store account or the holder. Without it the host leaves
//! those fields out of everything the plugin receives.
//!
//! A plugin's own event is `plugins.<event>`; a row that narrows it to
//! certain publishers with `from` asks for one scope per publisher,
//! `plugins.<event>@<plugin key>`. A publisher is named by its plugin key,
//! which says where the package comes from, because any plugin can carry
//! another one's short id. An approval of `plugins.<event>` covers
//! them ([`Scope::covers`]), and never the other way around, so dropping
//! `from` in an update waits for a new approval.
//!
//! The reasons are in `docs/adr/plugin-consent-scopes.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::types::{is_snake_case_type, EventConsumer, EventProducer, PluginManifest};
use crate::{is_host_event_type, Error, Result};

/// Part of a scope name that marks the permission to learn who an event is
/// about.
const IDENTITY_SEGMENT: &str = ".identity";

/// Prefix of the scopes for events plugins publish themselves.
const PLUGINS_PREFIX: &str = "plugins.";

/// What a scope is about: one leaf of the scope tree.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScopeArea {
    /// `library.books`: which books the library knows, and their details.
    LibraryBooks,
    /// `library.downloads`: downloads, uploads and intake batches.
    LibraryDownloads,
    /// `library.holdings`: who has a book.
    LibraryHoldings,
    /// `library.fingerprints`: what the stored audio sounds like.
    LibraryFingerprints,
    /// `library.listings`: what the stores say about the editions held.
    LibraryListings,
    /// `activity.wishlist`: wishes.
    ActivityWishlist,
    /// `activity.follows`: followed series, authors and narrators.
    ActivityFollows,
    /// `activity.progress`: progress and reading status.
    ActivityProgress,
    /// `activity.ratings`: ratings.
    ActivityRatings,
    /// `activity.reviews`: that a review exists, never its words.
    ActivityReviews,
    /// `discover.search`: books in the stores.
    DiscoverSearch,
    /// `discover.shelves`: what the library recommends to each patron.
    DiscoverShelves,
    /// `discover.matches`: how books go with each patron's taste.
    DiscoverMatches,
    /// `patrons`: the patrons by name, and their links to outside accounts.
    Patrons,
    /// `plugins.<event>`: an event plugins publish.
    Plugins {
        /// Event type (snake_case, not one of the host's).
        event: String,
        /// The one publisher (plugin key) this is limited to; `None` is any
        /// plugin, including ones installed later.
        from: Option<String>,
    },
}

/// Longest plugin key a scope or a `from` list may name, in bytes.
pub const MAX_PUBLISHER_KEY_BYTES: usize = 512;

/// Checks that `key` has the shape of a plugin key: a known scheme, and for
/// a registry package the index and the package name.
///
/// The key is only ever compared with the keys of installed plugins, so one
/// that names no plugin lets nothing through.
///
/// # Errors
///
/// Returns an error for a key that is too long, holds spaces, control or
/// non-ASCII characters, or has no known scheme.
pub fn validate_publisher_key(key: &str) -> Result<()> {
    let known = key.split_once(':').is_some_and(|(scheme, rest)| {
        !rest.is_empty()
            && match scheme {
                "platform" | "path" => !rest.contains('#'),
                "cargo" | "npm" | "pypi" | "registry" => rest
                    .split_once('#')
                    .is_some_and(|(index, package)| !index.is_empty() && !package.is_empty()),
                _ => false,
            }
    });
    if known && key.len() <= MAX_PUBLISHER_KEY_BYTES && key.bytes().all(|b| b.is_ascii_graphic()) {
        return Ok(());
    }
    Err(Error::message(format!(
        "`{}` is not a plugin key such as `platform:bookclerk/source-chirp`",
        key.escape_default()
    )))
}

impl ScopeArea {
    /// The area of an event that `source` published: the host's area for its
    /// own events, and that publisher's part of `plugins.<event>` for others.
    ///
    /// # Arguments
    ///
    /// * `event_type` - The event's type.
    /// * `source` - The plugin key on the envelope.
    #[must_use]
    pub fn of_event(event_type: &str, source: &str) -> Self {
        Self::of_host_event(event_type).unwrap_or_else(|| Self::Plugins {
            event: event_type.to_string(),
            from: (!source.is_empty()).then(|| source.to_string()),
        })
    }

    /// The area a host event belongs to, or `None` for a type the host does
    /// not publish.
    #[must_use]
    pub fn of_host_event(event_type: &str) -> Option<Self> {
        Some(match event_type {
            "edition_linked" | "edition_updated" => Self::LibraryBooks,
            "book_queued"
            | "book_download_started"
            | "book_acquired"
            | "book_acquire_failed"
            | "book_acquire_reset"
            | "ingest_batch_finished" => Self::LibraryDownloads,
            "holding_added"
            | "holding_removed"
            | "holding_access_ended"
            | "holding_access_restored" => Self::LibraryHoldings,
            "wishlist_added" | "wishlist_updated" | "wishlist_removed" => Self::ActivityWishlist,
            "follow_added" | "follow_updated" | "follow_removed" => Self::ActivityFollows,
            "progress_started"
            | "progress_updated"
            | "progress_finished"
            | "progress_synced"
            | "reading_status_changed" => Self::ActivityProgress,
            "rating_saved" | "rating_removed" => Self::ActivityRatings,
            "review_saved" | "review_removed" => Self::ActivityReviews,
            _ => return None,
        })
    }

    /// Whether `other` is about the same thing, whoever publishes it.
    #[must_use]
    pub fn same_topic(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Plugins { event, .. }, Self::Plugins { event: other, .. }) => event == other,
            _ => self == other,
        }
    }

    /// Whether anything in this area names someone, so an `.identity` scope
    /// exists for it.
    #[must_use]
    pub fn has_identity(&self) -> bool {
        match self {
            // The names are what `patrons:read` is about, and a shelf is always
            // one patron's.
            Self::LibraryBooks
            | Self::LibraryFingerprints
            | Self::LibraryListings
            | Self::DiscoverSearch
            | Self::DiscoverShelves
            | Self::DiscoverMatches
            | Self::Patrons => false,
            Self::LibraryDownloads
            | Self::LibraryHoldings
            | Self::ActivityWishlist
            | Self::ActivityFollows
            | Self::ActivityProgress
            | Self::ActivityRatings
            | Self::ActivityReviews
            | Self::Plugins { .. } => true,
        }
    }

    /// Whether this is what a patron does, which can point to one person in a
    /// small household even without a name.
    #[must_use]
    pub fn is_activity(&self) -> bool {
        match self {
            Self::ActivityWishlist
            | Self::ActivityFollows
            | Self::ActivityProgress
            | Self::ActivityRatings
            | Self::ActivityReviews => true,
            Self::LibraryBooks
            | Self::LibraryDownloads
            | Self::LibraryHoldings
            | Self::LibraryFingerprints
            | Self::LibraryListings
            | Self::DiscoverSearch
            | Self::DiscoverShelves
            | Self::DiscoverMatches
            | Self::Patrons
            | Self::Plugins { .. } => false,
        }
    }
}

/// The top-level payload keys of an event that say who it is about, which a
/// plugin without the event's `.identity` scope receives it without.
///
/// A copy of the publisher's own list (`identity_fields` in
/// `bookclerk-library-schema`), so a manifest can be checked without the
/// library; a test in `bookclerk-control-plane` holds the two together.
#[must_use]
pub fn event_identity_fields(event_type: &str) -> &'static [&'static str] {
    match event_type {
        "book_queued"
        | "book_download_started"
        | "book_acquired"
        | "book_acquire_failed"
        | "book_acquire_reset" => &["accountId"],
        "holding_added"
        | "holding_removed"
        | "holding_access_ended"
        | "holding_access_restored" => &["holder", "holdingId"],
        "wishlist_added" | "wishlist_updated" | "wishlist_removed" => &["identityId", "userId"],
        "follow_added" | "follow_updated" | "follow_removed" => &["subjectKey"],
        "progress_synced" => &["identityIds"],
        "progress_started"
        | "progress_updated"
        | "progress_finished"
        | "reading_status_changed"
        | "rating_saved"
        | "rating_removed"
        | "review_saved"
        | "review_removed" => &["userId"],
        "edition_linked" | "edition_updated" | "ingest_batch_finished" => &[],
        _ => &["identity"],
    }
}

impl ScopeArea {
    /// Whether a plugin can change it. Books and holdings come from the
    /// stores, and Discover from what patrons do.
    #[must_use]
    pub fn is_writable(&self) -> bool {
        match self {
            Self::LibraryDownloads
            | Self::ActivityWishlist
            | Self::ActivityFollows
            | Self::ActivityProgress
            | Self::ActivityRatings
            | Self::ActivityReviews
            | Self::Patrons
            | Self::Plugins { from: None, .. } => true,
            // A publisher always is the plugin that asks.
            Self::Plugins { from: Some(_), .. }
            | Self::LibraryBooks
            | Self::LibraryHoldings
            | Self::LibraryFingerprints
            | Self::LibraryListings
            | Self::DiscoverSearch
            | Self::DiscoverShelves
            | Self::DiscoverMatches => false,
        }
    }

    /// The area's name without a publisher: `activity.wishlist` or
    /// `plugins.<event>`.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::LibraryBooks => "library.books".into(),
            Self::LibraryDownloads => "library.downloads".into(),
            Self::LibraryHoldings => "library.holdings".into(),
            Self::LibraryFingerprints => "library.fingerprints".into(),
            Self::LibraryListings => "library.listings".into(),
            Self::ActivityWishlist => "activity.wishlist".into(),
            Self::ActivityFollows => "activity.follows".into(),
            Self::ActivityProgress => "activity.progress".into(),
            Self::ActivityRatings => "activity.ratings".into(),
            Self::ActivityReviews => "activity.reviews".into(),
            Self::DiscoverSearch => "discover.search".into(),
            Self::DiscoverShelves => "discover.shelves".into(),
            Self::DiscoverMatches => "discover.matches".into(),
            Self::Patrons => "patrons".into(),
            Self::Plugins { event, .. } => format!("{PLUGINS_PREFIX}{event}"),
        }
    }

    /// The one publisher the area is limited to.
    fn publisher(&self) -> Option<&str> {
        match self {
            Self::Plugins { from, .. } => from.as_deref(),
            Self::LibraryBooks
            | Self::LibraryDownloads
            | Self::LibraryHoldings
            | Self::LibraryFingerprints
            | Self::LibraryListings
            | Self::ActivityWishlist
            | Self::ActivityFollows
            | Self::ActivityProgress
            | Self::ActivityRatings
            | Self::ActivityReviews
            | Self::DiscoverSearch
            | Self::DiscoverShelves
            | Self::DiscoverMatches
            | Self::Patrons => None,
        }
    }

    /// The area named `name` ([`Self::name`]), limited to `from`.
    ///
    /// # Errors
    ///
    /// Returns an error for a name that is no area, a publisher on one of
    /// the host's areas, or a publisher that is not a plugin key.
    fn parse(name: &str, from: Option<&str>) -> Result<Self> {
        let unknown = || Error::message(format!("unknown consent scope area `{name}`"));
        let area = match name {
            "library.books" => Self::LibraryBooks,
            "library.downloads" => Self::LibraryDownloads,
            "library.holdings" => Self::LibraryHoldings,
            "library.fingerprints" => Self::LibraryFingerprints,
            "library.listings" => Self::LibraryListings,
            "activity.wishlist" => Self::ActivityWishlist,
            "activity.follows" => Self::ActivityFollows,
            "activity.progress" => Self::ActivityProgress,
            "activity.ratings" => Self::ActivityRatings,
            "activity.reviews" => Self::ActivityReviews,
            "discover.search" => Self::DiscoverSearch,
            "discover.shelves" => Self::DiscoverShelves,
            "discover.matches" => Self::DiscoverMatches,
            "patrons" => Self::Patrons,
            _ => {
                let event = name.strip_prefix(PLUGINS_PREFIX).ok_or_else(unknown)?;
                if !is_snake_case_type(event) || is_host_event_type(event) {
                    return Err(unknown());
                }
                if let Some(plugin) = from {
                    validate_publisher_key(plugin)?;
                }
                return Ok(Self::Plugins {
                    event: event.to_string(),
                    from: from.map(str::to_string),
                });
            }
        };
        if from.is_some() {
            return Err(unknown());
        }
        Ok(area)
    }
}

/// What a scope allows in its area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScopeAccess {
    /// `:read`: learn about it.
    Read,
    /// `:write`: change it, or publish it for `plugins.<event>`.
    Write,
}

/// One consent scope, as an Administrator approves it.
///
/// Stored, sent and shown as its name (`activity.wishlist.identity:read`).
/// The fields are private so that every value is a scope that exists.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Scope {
    /// What it is about.
    area: ScopeArea,
    /// Whether it adds who that is about.
    identity: bool,
    /// Read or write.
    access: ScopeAccess,
}

impl Scope {
    /// The scope to learn about `area`, without who it is about.
    #[must_use]
    pub fn read(area: ScopeArea) -> Self {
        Self {
            area,
            identity: false,
            access: ScopeAccess::Read,
        }
    }

    /// The scope to learn who `area` is about, or `None` when nothing in the
    /// area names anyone.
    #[must_use]
    pub fn read_identity(area: ScopeArea) -> Option<Self> {
        area.has_identity().then_some(Self {
            area,
            identity: true,
            access: ScopeAccess::Read,
        })
    }

    /// The scope of a binding call that reads or changes `area`, any but
    /// `plugins.<event>`.
    pub(crate) fn of_binding(area: ScopeArea, access: ScopeAccess) -> Self {
        Self {
            area,
            identity: false,
            access,
        }
    }

    /// The scope to publish the plugin event `event`.
    #[must_use]
    pub fn publish(event: &str) -> Self {
        Self {
            area: ScopeArea::Plugins {
                event: event.to_string(),
                from: None,
            },
            identity: false,
            access: ScopeAccess::Write,
        }
    }

    /// What the scope is about.
    #[must_use]
    pub fn area(&self) -> &ScopeArea {
        &self.area
    }

    /// Whether the scope adds who that is about.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.identity
    }

    /// Read or write.
    #[must_use]
    pub fn access(&self) -> ScopeAccess {
        self.access
    }

    /// The scope this one adds identity to, for an `.identity` scope.
    #[must_use]
    pub fn without_identity(&self) -> Option<Self> {
        self.identity.then(|| Self {
            identity: false,
            ..self.clone()
        })
    }

    /// Whether approving this scope also approves `other`: the same scope, or
    /// the same plugin event from any publisher where `other` names one.
    #[must_use]
    pub fn covers(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        match (&self.area, &other.area) {
            (
                ScopeArea::Plugins { event, from: None },
                ScopeArea::Plugins {
                    event: other_event,
                    from: Some(_),
                },
            ) => {
                event == other_event
                    && self.identity == other.identity
                    && self.access == other.access
            }
            _ => false,
        }
    }

    /// The consent sentence for this scope, starting with a verb so that it
    /// reads after the plugin's name or in a list.
    #[must_use]
    pub fn sentence(&self) -> String {
        if self.identity {
            return match &self.area {
                ScopeArea::LibraryDownloads => "See which store account each book is for".into(),
                ScopeArea::LibraryHoldings => {
                    "See which account, branch or patron has each book".into()
                }
                ScopeArea::Plugins { event, .. } => {
                    format!("See who each `{event}` event is about")
                }
                ScopeArea::LibraryBooks
                | ScopeArea::LibraryFingerprints
                | ScopeArea::LibraryListings
                | ScopeArea::ActivityWishlist
                | ScopeArea::ActivityFollows
                | ScopeArea::ActivityProgress
                | ScopeArea::ActivityRatings
                | ScopeArea::ActivityReviews
                | ScopeArea::DiscoverSearch
                | ScopeArea::DiscoverShelves
                | ScopeArea::DiscoverMatches
                | ScopeArea::Patrons => "See which patron it was".into(),
            };
        }
        match (&self.area, self.access) {
            (ScopeArea::LibraryBooks, _) => {
                "Know which books are in the library and when their details change".into()
            }
            (ScopeArea::LibraryDownloads, ScopeAccess::Read) => {
                "Know which books are downloaded or uploaded, and when".into()
            }
            (ScopeArea::LibraryDownloads, ScopeAccess::Write) => {
                "Ask for downloads of books that accounts here hold".into()
            }
            (ScopeArea::LibraryFingerprints, _) => {
                "Read audio fingerprints of the books stored here, which say what a \
                 recording sounds like but cannot be played"
                    .into()
            }
            (ScopeArea::LibraryListings, _) => {
                "Read what the stores say about the books your store accounts hold: \
                 titles, people, series, publishers, dates and languages, but not who \
                 holds them"
                    .into()
            }
            (ScopeArea::LibraryHoldings, _) => {
                "Know which books are bought or shared, and when one is lost".into()
            }
            (ScopeArea::ActivityWishlist, ScopeAccess::Read) => {
                "See the wishlist and when it changes".into()
            }
            (ScopeArea::ActivityFollows, ScopeAccess::Read) => {
                "Know which series, authors and narrators are followed".into()
            }
            (ScopeArea::ActivityProgress, ScopeAccess::Read) => {
                "Know which books are started, finished or \
                 shelved, and how far along they are"
                    .into()
            }
            (ScopeArea::ActivityRatings, ScopeAccess::Read) => "Know how books are rated".into(),
            (ScopeArea::ActivityReviews, ScopeAccess::Read) => {
                "Know which books are reviewed, without the text".into()
            }
            (ScopeArea::ActivityWishlist, ScopeAccess::Write) => {
                "Add and remove wishes for any patron".into()
            }
            (ScopeArea::ActivityFollows, ScopeAccess::Write) => {
                "Follow and unfollow series, authors and narrators for any patron".into()
            }
            (ScopeArea::ActivityProgress, ScopeAccess::Write) => {
                "Change how far any patron is in a book, and which shelf it is on".into()
            }
            (ScopeArea::ActivityRatings, ScopeAccess::Write) => "Rate books for any patron".into(),
            (ScopeArea::ActivityReviews, ScopeAccess::Write) => {
                "Write and remove reviews for any patron".into()
            }
            (ScopeArea::DiscoverSearch, _) => "Search the connected stores for books".into(),
            (ScopeArea::DiscoverShelves, _) => {
                "See what the library recommends to each patron".into()
            }
            (ScopeArea::DiscoverMatches, _) => {
                "See how well any book goes with each patron's taste, whether they have it, \
                 and what it costs them"
                    .into()
            }
            (ScopeArea::Patrons, ScopeAccess::Read) => "See the names of all patrons".into(),
            (ScopeArea::Patrons, ScopeAccess::Write) => {
                "Link patrons to their accounts elsewhere, once they confirm it".into()
            }
            (ScopeArea::Plugins { event, from: None }, ScopeAccess::Read) => {
                format!("Receive `{event}` events from any plugin, including ones added later")
            }
            (
                ScopeArea::Plugins {
                    event,
                    from: Some(plugin),
                },
                ScopeAccess::Read,
            ) => format!("Receive `{event}` events from {plugin}"),
            (ScopeArea::Plugins { event, .. }, ScopeAccess::Write) => {
                format!("Send `{event}` events, which other plugins can receive")
            }
        }
    }

    /// Whether the consent screen marks the scope as sensitive: what patrons
    /// do or have done for them, what is recommended to them, and anything
    /// that names someone.
    #[must_use]
    pub fn is_sensitive(&self) -> bool {
        self.identity
            || self.area.is_activity()
            || matches!(
                self.area,
                ScopeArea::Patrons | ScopeArea::DiscoverShelves | ScopeArea::DiscoverMatches
            )
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let identity = if self.identity { IDENTITY_SEGMENT } else { "" };
        let access = match self.access {
            ScopeAccess::Read => "read",
            ScopeAccess::Write => "write",
        };
        write!(f, "{}{identity}", self.area.name())?;
        if let Some(plugin) = self.area.publisher() {
            write!(f, "@{plugin}")?;
        }
        write!(f, ":{access}")
    }
}

impl FromStr for Scope {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let unknown = || Error::message(format!("unknown consent scope `{text}`"));
        let (name, access) = text.rsplit_once(':').ok_or_else(unknown)?;
        let access = match access {
            "read" => ScopeAccess::Read,
            "write" => ScopeAccess::Write,
            _ => return Err(unknown()),
        };
        let (name, from) = match name.split_once('@') {
            Some((name, plugin)) => (name, Some(plugin)),
            None => (name, None),
        };
        let (name, identity) = match name.strip_suffix(IDENTITY_SEGMENT) {
            Some(name) => (name, true),
            None => (name, false),
        };
        let area = ScopeArea::parse(name, from).map_err(|_| unknown())?;
        match access {
            ScopeAccess::Read if identity => Self::read_identity(area).ok_or_else(unknown),
            ScopeAccess::Read => Ok(Self::read(area)),
            ScopeAccess::Write if identity => Err(unknown()),
            ScopeAccess::Write if area.is_writable() => {
                Ok(Self::of_binding(area, ScopeAccess::Write))
            }
            ScopeAccess::Write => Err(unknown()),
        }
    }
}

impl TryFrom<String> for Scope {
    type Error = Error;

    fn try_from(text: String) -> Result<Self> {
        text.parse()
    }
}

impl From<Scope> for String {
    fn from(scope: Scope) -> Self {
        scope.to_string()
    }
}

/// Whether one of `approved` approves `scope` ([`Scope::covers`]).
#[must_use]
pub fn scope_granted(approved: &BTreeSet<Scope>, scope: &Scope) -> bool {
    approved.iter().any(|approved| approved.covers(scope))
}

/// How much of an event a plugin may see ([`event_access`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventAccess {
    /// All of it, including who it is about.
    WithIdentity,
    /// The event without the patron, account or holder it is about.
    WithoutIdentity,
}

/// Whether a plugin may receive an event of `event_type` that `source`
/// published, and whether it learns who the event is about.
///
/// An `.identity` scope covers the events whose rows asked for it, which are
/// the ones the consent screen listed. Another event of the same area stays
/// without names.
///
/// # Arguments
///
/// * `approved` - The scopes an Administrator approved.
/// * `requests` - What the approved manifest asked for.
/// * `event_type` - The event's type.
/// * `source` - Plugin key on the event's envelope.
///
/// # Returns
///
/// `None` when no approved scope covers the event.
#[must_use]
pub fn event_access(
    approved: &BTreeSet<Scope>,
    requests: &[ScopeRequest],
    event_type: &str,
    source: &str,
) -> Option<EventAccess> {
    let area = ScopeArea::of_event(event_type, source);
    if !scope_granted(approved, &Scope::read(area.clone())) {
        return None;
    }
    let named = Scope::read_identity(area).is_some_and(|scope| {
        scope_granted(approved, &scope)
            && requests.iter().any(|request| {
                request.scope.is_identity()
                    && request.scope.area().same_topic(scope.area())
                    && request.events.contains(event_type)
            })
    });
    Some(if named {
        EventAccess::WithIdentity
    } else {
        EventAccess::WithoutIdentity
    })
}

/// How an `[[events.consumers]]` row asks to learn who its events are about
/// (`identity = { required = false, reason = "…" }`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityRequest {
    /// Whether the plugin cannot be enabled without it. Needs a
    /// [`Self::reason`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// Why the plugin wants to know who an event is about, shown on the
    /// consent screen: one line of at most
    /// [`crate::MAX_OWN_USER_AGENT_REASON_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One scope a manifest asks for, with why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeRequest {
    /// The scope.
    pub scope: Scope,
    /// Whether the plugin cannot be enabled without it. A scope several rows
    /// share is required when any of them requires it.
    pub required: bool,
    /// The author's reasons, one per row that gave one, without repeats and
    /// in manifest order.
    pub reasons: Vec<String>,
    /// The event types the scope lets through, in name order; none for one
    /// only a binding asks for.
    pub events: BTreeSet<String>,
}

impl EventConsumer {
    /// The scopes a delivery of this row needs one of: one for a host event
    /// or an unrestricted plugin event, one per publisher for `from`.
    #[must_use]
    pub fn areas(&self) -> Vec<ScopeArea> {
        if let Some(area) = ScopeArea::of_host_event(&self.event_type) {
            return vec![area];
        }
        let plugins = |from: Option<String>| ScopeArea::Plugins {
            event: self.event_type.clone(),
            from,
        };
        if self.from.is_empty() {
            return vec![plugins(None)];
        }
        self.from
            .iter()
            .map(|plugin| plugins(Some(plugin.clone())))
            .collect()
    }
}

impl EventProducer {
    /// The scope to publish this row's event.
    #[must_use]
    pub fn scope(&self) -> Scope {
        Scope::publish(&self.event_type)
    }
}

impl PluginManifest {
    /// Whether the manifest asks for more than one thing in `[events]` and
    /// `[bindings]` and says it cannot run without any of them, which leaves an Administrator
    /// nothing to turn down. `bookclerk-plugin check` warns about it.
    #[must_use]
    pub fn requires_every_scope(&self) -> bool {
        let consumers = self.events.consumers.iter().flat_map(|row| {
            std::iter::once(row.required).chain(row.identity.as_ref().map(|asked| asked.required))
        });
        let producers = self.events.producers.iter().map(|row| row.required);
        let bindings = self.bindings.requests();
        let bindings = bindings.iter().map(|request| request.required);
        let rows: Vec<bool> = consumers.chain(producers).chain(bindings).collect();
        rows.len() > 1 && rows.iter().all(|required| *required)
    }

    /// Every scope the manifest's rows ask for, in scope order.
    #[must_use]
    pub fn scope_requests(&self) -> Vec<ScopeRequest> {
        let mut requests: BTreeMap<Scope, ScopeRequest> = BTreeMap::new();
        let mut ask =
            |scope: Scope, required: bool, reason: Option<&String>, event: Option<&str>| {
                let request = requests
                    .entry(scope.clone())
                    .or_insert_with(|| ScopeRequest {
                        scope,
                        required: false,
                        reasons: Vec::new(),
                        events: BTreeSet::new(),
                    });
                request.required |= required;
                request.events.extend(event.map(str::to_string));
                if let Some(reason) = reason.map(|reason| reason.trim()) {
                    if !request.reasons.iter().any(|known| known == reason) {
                        request.reasons.push(reason.to_string());
                    }
                }
            };
        for row in &self.events.consumers {
            for area in row.areas() {
                ask(
                    Scope::read(area.clone()),
                    row.required,
                    row.reason.as_ref(),
                    Some(&row.event_type),
                );
                let Some(identity) = &row.identity else {
                    continue;
                };
                if let Some(scope) = Scope::read_identity(area) {
                    ask(
                        scope,
                        identity.required,
                        identity.reason.as_ref(),
                        Some(&row.event_type),
                    );
                }
            }
        }
        for row in &self.events.producers {
            ask(
                row.scope(),
                row.required,
                row.reason.as_ref(),
                Some(&row.event_type),
            );
        }
        for row in self.bindings.requests() {
            ask(row.scope, row.required, row.reason, None);
        }
        // Who an event is about says nothing without the event, so a required
        // identity requires the event too, for the same reasons unless the
        // row gives its own.
        let required_identity: Vec<(Scope, Vec<String>)> = requests
            .values()
            .filter(|request| request.required)
            .filter_map(|request| {
                Some((request.scope.without_identity()?, request.reasons.clone()))
            })
            .collect();
        for (scope, reasons) in required_identity {
            if let Some(request) = requests.get_mut(&scope) {
                request.required = true;
                if request.reasons.is_empty() {
                    request.reasons = reasons;
                }
            }
        }
        requests.into_values().collect()
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::HOST_EVENT_TYPES;

    #[test]
    fn every_host_event_has_an_area_and_no_other_type_does() {
        for event in HOST_EVENT_TYPES {
            assert!(ScopeArea::of_host_event(event).is_some(), "{event}");
        }
        assert_eq!(ScopeArea::of_host_event("price_dropped"), None);
    }

    #[test]
    fn scope_names_round_trip() {
        for name in [
            "library.books:read",
            "library.downloads.identity:read",
            "library.downloads:write",
            "library.holdings:read",
            "library.fingerprints:read",
            "library.listings:read",
            "discover.search:read",
            "discover.shelves:read",
            "discover.matches:read",
            "activity.wishlist.identity:read",
            "activity.wishlist:write",
            "activity.follows:read",
            "activity.reviews:write",
            "patrons:read",
            "patrons:write",
            "activity.progress:read",
            "activity.ratings:read",
            "activity.reviews.identity:read",
            "plugins.price_dropped:read",
            "plugins.price_dropped:write",
            "plugins.price_dropped.identity@npm:https://registry.npmjs.org/#@acme/x.identity:read",
        ] {
            let scope: Scope = name.parse().unwrap();
            assert_eq!(scope.to_string(), name);
            assert_eq!(
                serde_json::to_string(&scope).unwrap(),
                format!("\"{name}\"")
            );
            assert!(!scope.sentence().is_empty());
        }
    }

    #[test]
    fn names_of_scopes_that_do_not_exist_are_refused() {
        for name in [
            "",
            "library",
            "library:read",
            "library.books",
            "library.books:delete",
            "library.books.identity:read",
            "library.books:write",
            "library.holdings:write",
            "library.fingerprints:write",
            "library.listings:write",
            "library.fingerprints.identity:read",
            "library.listings.identity:read",
            "library.downloads.identity:write",
            "discover:read",
            "discover.search:write",
            "discover.shelves:write",
            "discover.shelves.identity:read",
            "discover.matches:write",
            "discover.matches.identity:read",
            "patrons",
            "patrons.identity:read",
            "patrons@platform:bookclerk/source-chirp:read",
            "activity.wishlist.identity:write",
            "plugins.:read",
            "plugins.Price:read",
            "plugins.book_acquired:read",
            "plugins.price_dropped@:read",
            "plugins.price_dropped@platform:bookclerk/source-chirp:write",
            "plugins.price_dropped@chirp:read",
            "activity.ratings@platform:bookclerk/source-chirp:read",
            "plugins.price_dropped.identity:write",
        ] {
            assert!(name.parse::<Scope>().is_err(), "{name}");
        }
    }

    #[test]
    fn only_an_event_from_any_plugin_covers_more_than_itself() {
        let scope = |name: &str| name.parse::<Scope>().unwrap();
        let any = scope("plugins.price_dropped:read");
        let one = scope("plugins.price_dropped@platform:bookclerk/chirp:read");
        assert!(any.covers(&one) && any.covers(&any));
        assert!(!one.covers(&any));
        assert!(!any.covers(&scope(
            "plugins.price_dropped.identity@platform:bookclerk/chirp:read"
        )));
        assert!(!any.covers(&scope("plugins.other@platform:bookclerk/chirp:read")));
        assert!(!scope("activity.progress:read").covers(&scope("activity.ratings:read")));
    }

    #[test]
    fn a_manifest_asks_for_the_scopes_of_its_rows() {
        let manifest = crate::parse(
            r#"
api_version = 3
id = "echo"
runtime = "native"
command = "./echo"

[[events.consumers]]
type = "progress_finished"
reason = "Marks the book finished elsewhere."
identity = { required = true, reason = "Finds your player's account." }

[[events.consumers]]
type = "progress_started"
reason = "Shows what is being read."

[[events.consumers]]
type = "edition_updated"

[[events.consumers]]
type = "price_dropped"
from = ["platform:bookclerk/chirp", "platform:bookclerk/libro"]
identity = {}

[[events.producers]]
type = "echo_done"
required = true
reason = "Tells other plugins."

[capabilities.network]
mode = "deny"
"#,
        )
        .unwrap();
        let requests = manifest.scope_requests();
        let shown: Vec<(String, bool, usize)> = requests
            .iter()
            .map(|r| (r.scope.to_string(), r.required, r.events.len()))
            .collect();
        assert_eq!(
            shown,
            [
                ("library.books:read", false, 1),
                // Identity is required, so the events it names are too.
                ("activity.progress:read", true, 2),
                ("activity.progress.identity:read", true, 1),
                ("plugins.echo_done:write", true, 1),
                (
                    "plugins.price_dropped@platform:bookclerk/chirp:read",
                    false,
                    1
                ),
                (
                    "plugins.price_dropped.identity@platform:bookclerk/chirp:read",
                    false,
                    1
                ),
                (
                    "plugins.price_dropped@platform:bookclerk/libro:read",
                    false,
                    1
                ),
                (
                    "plugins.price_dropped.identity@platform:bookclerk/libro:read",
                    false,
                    1
                ),
            ]
            .map(|(scope, required, events)| (scope.to_string(), required, events))
        );
        assert_eq!(requests[1].reasons.len(), 2);
        assert_eq!(requests[2].reasons, ["Finds your player's account."]);
    }

    #[test]
    fn a_manifest_that_needs_everything_is_noticed() {
        let needs = |events: &str| {
            PluginManifest::parse(&format!(
                r#"
api_version = 3
id = "demo"
version = "0.1.0"
runtime = "native"
command = "./guest"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"

{events}
"#
            ))
            .expect("manifest")
            .requires_every_scope()
        };
        let consumer =
            "[[events.consumers]]\ntype = \"book_acquired\"\nrequired = true\nreason = \"a\"\n";
        let producer = "[[events.producers]]\ntype = \"demo_synced\"\n";
        assert!(!needs(""));
        assert!(!needs(consumer), "one request may be the whole plugin");
        assert!(!needs(&format!("{consumer}{producer}")));
        assert!(needs(&format!(
            "{consumer}{producer}required = true\nreason = \"b\"\n"
        )));
        assert!(!needs(&format!("{consumer}identity = {{}}\n")));
    }
}
