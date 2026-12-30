//! What a message or a shelf led to: the readable campaign parameters a
//! link carries, and the token of the optional open image.
//!
//! A link about a book carries ordinary UTM parameters
//! ([`Attribution::decorate`]): which campaign, which run of it and which
//! place in the message. They name no patron and prove nothing. The web app
//! hands them back once the patron is signed in and using the page, and the
//! library counts the visit only when it holds an *exposure* for that
//! patron: a record that this campaign showed them this page (see
//! `LibraryStore::record_engagement_visit`). A forwarded link, a made-up
//! one and one opened by a scanner therefore count for nobody.
//!
//! The parsers here are functions over a string, so the `attribution` fuzz
//! target drives exactly what the daemon runs. See
//! `docs/adr/link-attribution.md`.

use base64::Engine as _;
use bookclerk_plugin_abi::NotificationAudience;
use chrono::{DateTime, Datelike, Utc};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::master_key::MasterKey;
use crate::notifications::{
    Destination, DestinationKind, NewNotification, FOLLOW_NEW_TITLE_NOTIFICATION_TYPE,
    NEW_BOOKS_NOTIFICATION_TYPE,
};

/// The `utm_source` of every link the library decorates.
pub const UTM_SOURCE: &str = "bookclerk";

/// The `utm_medium` of a link in an email.
pub const UTM_MEDIUM_EMAIL: &str = "email";

/// Longest campaign id, in bytes.
pub const MAX_CAMPAIGN_BYTES: usize = 64;

/// Longest run id, in bytes.
pub const MAX_RUN_BYTES: usize = 64;

/// Longest placement, in bytes.
pub const MAX_PLACEMENT_BYTES: usize = 128;

/// Longest landing path, in bytes.
pub const MAX_LANDING_BYTES: usize = 512;

/// The query parameters a decorated link carries. Decorating replaces any
/// the link already had and leaves every other parameter alone.
pub const UTM_PARAMETERS: [&str; 5] = [
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_id",
    "utm_content",
];

/// The campaign Discover's own shelves count under.
pub const DISCOVER_CAMPAIGN: &str = "discover";

/// How long after a campaign showed a page a visit to it still counts.
pub const VISIT_WINDOW_DAYS: i64 = 30;

/// How long after a visit a wish, an acquisition or listening is still
/// counted as following from it.
pub const CONVERSION_WINDOW_DAYS: i64 = 30;

/// How long the record of one patron's exposures, visits and what followed
/// is kept. Longer than [`VISIT_WINDOW_DAYS`] and
/// [`CONVERSION_WINDOW_DAYS`] together, so nothing is deleted while it can
/// still count.
pub const ENGAGEMENT_RETENTION_DAYS: i64 = 90;

/// How long the totals of a campaign run, which name nobody, are kept.
pub const ENGAGEMENT_TOTALS_RETENTION_DAYS: i64 = 730;

/// Fewest patrons a campaign run must have reached before its visits and
/// what followed are shown to administrators, so a total is never one
/// person's activity.
pub const MIN_REPORTED_PATRONS: i64 = 3;

/// Most visits from Discover's shelves counted for one patron in a week.
pub const MAX_DISCOVER_VISITS: i64 = 50;

/// Most visited books that count toward one patron's taste.
pub const MAX_TASTE_VISITS: u64 = 12;

/// Where a book was shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Surface {
    /// In a message sent to one of the patron's own addresses.
    Email,
    /// On one of Discover's shelves.
    Discover,
}

impl Surface {
    /// Every surface.
    pub const ALL: [Self; 2] = [Self::Email, Self::Discover];

    /// The stored and API name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Discover => "discover",
        }
    }

    /// The surface named `s`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|surface| surface.as_str() == s)
    }
}

/// What a patron did with a book after visiting it from a campaign.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConversionKind {
    /// They wished for it.
    Wishlist,
    /// The library got it.
    Acquisition,
    /// They started it.
    Started,
    /// They finished it.
    Finished,
}

impl ConversionKind {
    /// Every kind, in the order a book goes through them.
    pub const ALL: [Self; 4] = [
        Self::Wishlist,
        Self::Acquisition,
        Self::Started,
        Self::Finished,
    ];

    /// The stored and API name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wishlist => "wishlist",
            Self::Acquisition => "acquisition",
            Self::Started => "started",
            Self::Finished => "finished",
        }
    }

    /// The `engagement_totals` column that counts it.
    #[must_use]
    pub(crate) const fn column(self) -> &'static str {
        match self {
            Self::Wishlist => "wishes",
            Self::Acquisition => "acquisitions",
            Self::Started => "starts",
            Self::Finished => "finishes",
        }
    }
}

/// Which campaign, run and place showed something: what a decorated link
/// says about itself. Every part is checked, so an [`Attribution`] is safe
/// to store, compare and put in a URL as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Attribution {
    /// The campaign (`utm_campaign`), such as `follow_new_title`.
    campaign: String,
    /// The run of the campaign (`utm_id`), the same for every patron it
    /// went to, such as `2026-w52`.
    run: String,
    /// The place in the message (`utm_content`), such as `series-se_1`.
    placement: String,
}

/// Whether `s` is 1 to `max` bytes of ASCII letters, digits, `_`, `-` and
/// `.`, the characters a URL query needs no escape for.
fn is_plain(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

impl Attribution {
    /// The attribution of these parts, which may come from anyone.
    ///
    /// # Returns
    ///
    /// `None` when a part is empty, too long ([`MAX_CAMPAIGN_BYTES`],
    /// [`MAX_RUN_BYTES`], [`MAX_PLACEMENT_BYTES`]) or holds a character
    /// other than ASCII letters, digits, `_`, `-` and `.`.
    #[must_use]
    pub fn new(campaign: &str, run: &str, placement: &str) -> Option<Self> {
        (is_plain(campaign, MAX_CAMPAIGN_BYTES)
            && is_plain(run, MAX_RUN_BYTES)
            && is_plain(placement, MAX_PLACEMENT_BYTES))
        .then(|| Self {
            campaign: campaign.to_owned(),
            run: run.to_owned(),
            placement: placement.to_owned(),
        })
    }

    /// The campaign.
    #[must_use]
    pub fn campaign(&self) -> &str {
        &self.campaign
    }

    /// The run of the campaign.
    #[must_use]
    pub fn run(&self) -> &str {
        &self.run
    }

    /// The place in the message.
    #[must_use]
    pub fn placement(&self) -> &str {
        &self.placement
    }

    /// Reads the attribution of a decorated link's query.
    ///
    /// # Arguments
    ///
    /// * `query` - The query, without its `?`.
    ///
    /// # Returns
    ///
    /// `None` unless `utm_source` and `utm_medium` are this library's and
    /// `utm_campaign`, `utm_id` and `utm_content` are well formed, each
    /// given once and with no escapes (the library writes none).
    #[must_use]
    pub fn from_query(query: &str) -> Option<Self> {
        let mut found: [Option<&str>; 5] = [None; 5];
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            for (at, known) in UTM_PARAMETERS.iter().enumerate() {
                if name == *known && found[at].replace(value).is_some() {
                    return None;
                }
            }
        }
        let [source, medium, campaign, run, placement] = found;
        if source != Some(UTM_SOURCE) || medium != Some(UTM_MEDIUM_EMAIL) {
            return None;
        }
        Self::new(campaign?, run?, placement?)
    }

    /// `link` with this attribution in its query.
    ///
    /// The link's own parameters, their order and its fragment stay as they
    /// were; UTM parameters it already had are replaced.
    ///
    /// # Arguments
    ///
    /// * `link` - An absolute link or a path. Only links to pages about
    ///   books and the people behind them may be decorated; the caller
    ///   checks ([`is_attributable`]).
    #[must_use]
    pub fn decorate(&self, link: &str) -> String {
        let (rest, fragment) = match link.split_once('#') {
            Some((rest, fragment)) => (rest, Some(fragment)),
            None => (link, None),
        };
        let (base, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut out = String::with_capacity(link.len() + 160);
        out.push_str(base);
        let mut joint = '?';
        let kept = query.split('&').filter(|pair| {
            let name = pair.split_once('=').map_or(*pair, |(name, _)| name);
            !pair.is_empty() && !UTM_PARAMETERS.contains(&name)
        });
        for pair in kept {
            out.push(joint);
            out.push_str(pair);
            joint = '&';
        }
        let values = [
            UTM_SOURCE,
            UTM_MEDIUM_EMAIL,
            &self.campaign,
            &self.run,
            &self.placement,
        ];
        for (name, value) in UTM_PARAMETERS.iter().zip(values) {
            out.push(joint);
            out.push_str(name);
            out.push('=');
            out.push_str(value);
            joint = '&';
        }
        if let Some(fragment) = fragment {
            out.push('#');
            out.push_str(fragment);
        }
        out
    }
}

/// The page folders whose links may be decorated, with the word a placement
/// names each by.
const ATTRIBUTABLE: [(&str, &str); 4] = [
    ("/books/", "book"),
    ("/series/", "series"),
    ("/authors/", "author"),
    ("/narrators/", "narrator"),
];

/// Whether `path` is a page a decorated link may lead to: a book, a series,
/// an author or a narrator, by an id a URL needs no escape for (or a
/// store and an id). Sign-in,
/// recovery, invite, unsubscribe and every other page are not, so their
/// links are never decorated.
///
/// # Arguments
///
/// * `path` - A path inside the library, without query or fragment.
#[must_use]
pub fn is_attributable(path: &str) -> bool {
    path.len() <= MAX_LANDING_BYTES
        && ATTRIBUTABLE.iter().any(|(folder, _)| {
            path.strip_prefix(folder).is_some_and(|id| {
                id.split('/').count() <= 2
                    && id.split('/').all(|part| {
                        is_plain(part, MAX_LANDING_BYTES) && part != "." && part != ".."
                    })
            })
        })
}

/// The id of the run every message of one ISO week belongs to, such as
/// `2026-w52`. A run covers a week rather than a message so that no link
/// names the one patron it was sent to.
#[must_use]
pub fn weekly_run(at: DateTime<Utc>) -> String {
    let week = at.iso_week();
    format!("{}-w{:02}", week.year(), week.week())
}

/// What the link of `notification` says about itself.
///
/// # Arguments
///
/// * `notification` - The notification.
/// * `created_at` - When it was stored, which picks its weekly run.
///
/// # Returns
///
/// `None` unless it is a host notification to a patron about new books
/// (`follow_new_title`, `new_books`) whose link is [`is_attributable`]. Alerts, account
/// mail and plugins' notifications are never attributed.
#[must_use]
pub fn attribution_of(
    notification: &NewNotification,
    created_at: DateTime<Utc>,
) -> Option<Attribution> {
    match notification.audience {
        NotificationAudience::Patron => {}
        NotificationAudience::Operational | NotificationAudience::Account => return None,
    }
    if !notification.source.is_empty()
        || ![
            FOLLOW_NEW_TITLE_NOTIFICATION_TYPE,
            NEW_BOOKS_NOTIFICATION_TYPE,
        ]
        .contains(&notification.notification_type.as_str())
    {
        return None;
    }
    let path = notification.link_path.as_deref()?;
    if !is_attributable(path) {
        return None;
    }
    let (folder, word) = ATTRIBUTABLE
        .iter()
        .find(|(folder, _)| path.starts_with(folder))?;
    let id = path.strip_prefix(folder)?;
    Attribution::new(
        &notification.notification_type,
        &weekly_run(created_at),
        &format!("{word}-{id}"),
    )
}

/// The path of the open image, before the token.
pub const OPEN_IMAGE_PATH: &str = "/m/";

/// What the open image's address ends in, after the token.
pub const OPEN_IMAGE_SUFFIX: &str = ".gif";

/// How long an open image counts, in seconds: 30 days after the message.
pub const OPEN_TOKEN_SECS: u64 = 30 * 24 * 60 * 60;

/// The open token format this build issues and opens.
const OPEN_TOKEN_VERSION: u8 = 1;

/// Bytes of the token's HMAC-SHA256 tag (128 bits).
const OPEN_MAC_BYTES: usize = 16;

/// Bytes before the campaign: version, expiry, nonce and the campaign's
/// length.
const OPEN_FIXED_BYTES: usize = 1 + 8 + 16 + 1;

/// Longest token [`open_message_token`] reads, in characters.
pub const MAX_OPEN_TOKEN_CHARS: usize =
    (OPEN_FIXED_BYTES + MAX_CAMPAIGN_BYTES + MAX_RUN_BYTES + OPEN_MAC_BYTES).div_ceil(3) * 4;

/// Domain-separation label for deriving the open token key.
const OPEN_KEY_DOMAIN: &[u8] = b"bookclerk-open-image-key-v1";

/// Base64url without padding; decoding rejects non-canonical spellings.
const ENGINE: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The secret that signs open tokens, derived from the master key; never
/// printed.
#[derive(Clone)]
pub struct OpenImageKey([u8; 32]);

impl OpenImageKey {
    /// The library's key: `HMAC-SHA256(DEK, "bookclerk-open-image-key-v1")`.
    ///
    /// # Arguments
    ///
    /// * `dek` - The process data-encryption key
    ///   ([`crate::master_key::require_master_key`]).
    #[must_use]
    pub fn from_master(dek: &MasterKey) -> Self {
        let mut mac = keyed(dek.as_bytes());
        mac.update(OPEN_KEY_DOMAIN);
        Self(mac.finalize().into_bytes().into())
    }

    /// A key from its 32 bytes (tests and the fuzz oracle).
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl std::fmt::Debug for OpenImageKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenImageKey(..)")
    }
}

/// A MAC under `key`.
fn keyed(key: &[u8]) -> Hmac<Sha256> {
    #[allow(clippy::expect_used)] // HMAC accepts a key of any length.
    <Hmac<Sha256>>::new_from_slice(key).expect("hmac key")
}

/// An opened open-image token: which run the message was part of, and a
/// random number that tells one message from another. It names no patron,
/// address or message, and nothing stored links the number to one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedImage {
    /// The campaign.
    pub campaign: String,
    /// The run of the campaign.
    pub run: String,
    /// The random number.
    pub nonce: [u8; 16],
    /// When it stops counting, in Unix seconds.
    pub expires_at: u64,
}

/// The token of one message's open image.
///
/// # Arguments
///
/// * `key` - The library's open token key.
/// * `attribution` - The campaign and run the message is part of; the
///   placement is left out.
/// * `nonce` - Fresh random bytes for this message.
/// * `expires_at` - When it stops counting, in Unix seconds.
#[must_use]
pub fn mint_open_token(
    key: &OpenImageKey,
    attribution: &Attribution,
    nonce: [u8; 16],
    expires_at: u64,
) -> Option<String> {
    let campaign = attribution.campaign.as_bytes();
    let length = u8::try_from(campaign.len()).ok()?;
    let mut bytes = vec![OPEN_TOKEN_VERSION];
    bytes.extend_from_slice(&expires_at.to_be_bytes());
    bytes.extend_from_slice(&nonce);
    bytes.push(length);
    bytes.extend_from_slice(campaign);
    bytes.extend_from_slice(attribution.run.as_bytes());
    let mut mac = keyed(&key.0);
    mac.update(&bytes);
    bytes.extend_from_slice(&mac.finalize().into_bytes()[..OPEN_MAC_BYTES]);
    Some(ENGINE.encode(bytes))
}

/// Opens a token from a request path.
///
/// # Arguments
///
/// * `key` - The library's open token key.
/// * `token` - The token, from anyone.
/// * `now` - Now, in Unix seconds.
///
/// # Returns
///
/// `None` when the token is not one this library issued, or has expired.
#[must_use]
pub fn open_message_token(key: &OpenImageKey, token: &str, now: u64) -> Option<OpenedImage> {
    if token.len() > MAX_OPEN_TOKEN_CHARS {
        return None;
    }
    let bytes = ENGINE.decode(token).ok()?;
    let split = bytes.len().checked_sub(OPEN_MAC_BYTES)?;
    let (signed, tag) = bytes.split_at(split);
    let mut mac = keyed(&key.0);
    mac.update(signed);
    mac.verify_truncated_left(tag).ok()?;
    let (version, rest) = signed.split_first()?;
    let (expires_at, rest) = rest.split_first_chunk::<8>()?;
    let (nonce, rest) = rest.split_first_chunk::<16>()?;
    let (length, rest) = rest.split_first()?;
    let (campaign, run) = rest.split_at_checked(usize::from(*length))?;
    let expires_at = u64::from_be_bytes(*expires_at);
    if *version != OPEN_TOKEN_VERSION || expires_at <= now {
        return None;
    }
    let campaign = std::str::from_utf8(campaign).ok()?;
    let run = std::str::from_utf8(run).ok()?;
    if !is_plain(campaign, MAX_CAMPAIGN_BYTES) || !is_plain(run, MAX_RUN_BYTES) {
        return None;
    }
    Some(OpenedImage {
        campaign: campaign.to_owned(),
        run: run.to_owned(),
        nonce: *nonce,
        expires_at,
    })
}

/// Whether `destination` is `patron`'s own email address: a personal
/// destination whose address holds an `email`. Only messages to one carry
/// campaign parameters or an open image; a phone, a chat or a channel the
/// administrators share never does.
#[must_use]
pub fn is_own_email(destination: &Destination, address_json: &str, patron: i64) -> bool {
    match destination.kind {
        DestinationKind::Channel => return false,
        DestinationKind::Personal => {}
    }
    destination.user_id == Some(patron)
        && serde_json::from_str::<serde_json::Value>(address_json)
            .ok()
            .and_then(|address| {
                address
                    .get("email")
                    .and_then(serde_json::Value::as_str)
                    .map(|email| !email.trim().is_empty())
            })
            .unwrap_or(false)
}

/// The address of one message's open image, built from the public origin.
///
/// # Arguments
///
/// * `public_origin` - The library's public origin, if set.
/// * `token` - The image's token ([`mint_open_token`]).
///
/// # Returns
///
/// `None` when the public origin is not set or is not `https`: a library
/// only its own network reaches has no image to load, and its mail goes out
/// without one.
#[must_use]
pub fn open_image_link(public_origin: Option<&str>, token: &str) -> Option<String> {
    crate::notifications::link_for(
        public_origin,
        Some(&format!("{OPEN_IMAGE_PATH}{token}{OPEN_IMAGE_SUFFIX}")),
    )
    .filter(|link| link.starts_with("https://"))
}

/// What one patron allows the library to keep about what its
/// recommendations led to. Everything is off until they turn it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EngagementConsent {
    /// Record that they visited a book from a message or a shelf, and
    /// whether they then wished for it, got it or listened to it.
    pub visits: bool,
    /// Let those visits count a little toward their own suggestions; only
    /// with `visits`.
    pub taste: bool,
    /// Put the open image in messages to their own addresses, counted for
    /// everyone together.
    pub opens: bool,
}

impl EngagementConsent {
    /// The choice as it applies: nothing counts toward taste unless visits
    /// are recorded.
    #[must_use]
    pub const fn effective(self) -> Self {
        Self {
            taste: self.taste && self.visits,
            ..self
        }
    }
}

/// What the administrators allow for the whole library. A patron's own
/// choice ([`EngagementConsent`]) is needed as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngagementSettings {
    /// Links in messages about books carry campaign parameters, and visits
    /// are recorded for the patrons who allow it.
    pub visits: bool,
    /// Messages about books carry the open image for the patrons who allow
    /// it.
    pub opens: bool,
}

impl Default for EngagementSettings {
    /// Visits may be recorded (for patrons who turn it on); opens may not.
    fn default() -> Self {
        Self {
            visits: true,
            opens: false,
        }
    }
}

/// What came of a visit the web app reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisitOutcome {
    /// It is the first confirmed visit to this place in this run.
    Recorded {
        /// The works the page was shown for, in id order.
        works: Vec<String>,
    },
    /// It was counted before, or nothing says this patron was shown it, or
    /// they or the library do not record visits. The four are not told
    /// apart.
    Ignored,
}

/// One conversion that was counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversion {
    /// The patron.
    pub user_id: i64,
    /// Where they came from.
    pub attribution: Attribution,
    /// The surface it was shown on.
    pub surface: Surface,
}

/// The totals of one campaign run. They name nobody.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTotals {
    /// The campaign.
    pub campaign: String,
    /// The run.
    pub run: String,
    /// Where it was shown.
    pub surface: Surface,
    /// When the first patron was shown something in it.
    pub first_at: DateTime<Utc>,
    /// Patrons recording visits who were shown something in it.
    pub patrons: i64,
    /// Pages it showed them.
    pub exposures: i64,
    /// Confirmed visits.
    pub visits: i64,
    /// Visits followed by a wish.
    pub wishes: i64,
    /// Visits followed by the library getting the book.
    pub acquisitions: i64,
    /// Visits followed by starting the book.
    pub starts: i64,
    /// Visits followed by finishing it.
    pub finishes: i64,
    /// Patrons who allow opens and were sent the open image.
    pub open_patrons: i64,
    /// Messages that carried the open image.
    pub open_images: i64,
    /// Open images fetched, once a message: an estimate, since mail apps
    /// fetch or block images on their own.
    pub opens: i64,
}

#[cfg(test)]
#[path = "engagement_tests.rs"]
mod tests;
