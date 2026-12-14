//! A person's own state that follows them across the libraries their
//! account is linked to (`docs/adr/person-state.md`).
//!
//! Listening progress, bookmarks, finished marks, ratings, tags, follows
//! and taste exclusions travel as [`PersonRecord`]s over the link the
//! person is bound on: a branch's link to the library it joined (the
//! branch Owner on one side, the user who owns the branch's node row on
//! the other). Records never name a user, an account or another library's
//! local ids; the link names the person, and a record names its book by
//! [`ItemRef`] (the global catalog id first, strong identifiers as the
//! fallback) and its series or author by [`EntityRef`].
//!
//! Every record carries a version ([`Hlc`], a hybrid logical clock). A
//! receiver applies a record only when it is newer than the one it holds
//! for the same person, kind and key, and forwards only what it applied,
//! so a copy that changes nothing stops and links of any shape converge.
//! A record without a state is a tombstone: the progress, bookmark, follow
//! or exclusion was removed.
//!
//! The exchange, always opened by the branch on the socket it holds:
//!
//! 1. branch → library: [`crate::Body::PersonPush`] with up to
//!    [`MAX_PERSON_RECORDS`] records; answered with
//!    [`crate::Body::PersonApplied`].
//! 2. branch → library: [`crate::Body::PersonPull`] naming the last batch
//!    it took; answered with [`crate::Body::PersonRecords`].
//!
//! [`person_records_problem`] is the sans-IO check both sides run on a
//! batch before anything is written; the `person_records` fuzz target
//! drives it through [`parse_person_records`].

use serde::{Deserialize, Serialize};

use crate::lookup::{LookupIdentifier, LookupScheme};

/// Most records one [`crate::Body::PersonPush`] or
/// [`crate::Body::PersonRecords`] carries.
pub const MAX_PERSON_RECORDS: usize = 500;

/// Most identifiers one [`ItemRef`] or [`EntityRef`] carries.
pub const MAX_REF_IDENTIFIERS: usize = 8;

/// Longest entity identifier scheme or value, in bytes.
pub const MAX_ENTITY_ID_BYTES: usize = 64;

/// Longest [`Hlc::origin`], in bytes.
pub const MAX_HLC_ORIGIN_BYTES: usize = 128;

/// Most tags one title state carries.
pub const MAX_PERSON_TAGS: usize = 32;

/// Longest tag, in bytes.
pub const MAX_PERSON_TAG_BYTES: usize = 64;

/// Longest bookmark title, in bytes.
pub const MAX_BOOKMARK_TITLE_BYTES: usize = 512;

/// Most bytes of a wished title.
pub const MAX_WISH_TITLE_BYTES: usize = 512;

/// Most people a wish names.
pub const MAX_WISH_AUTHORS: usize = 8;

/// Most bytes of one person a wish names.
pub const MAX_WISH_AUTHOR_BYTES: usize = 256;

/// Longest bookmark id, in bytes.
pub const MAX_BOOKMARK_ID_BYTES: usize = 64;

/// Largest position or runtime carried, in milliseconds (1,000 hours).
pub const MAX_PERSON_MS: u64 = 1000 * 3600 * 1000;

/// Highest rating, in tenths of a star (five stars).
pub const MAX_RATING_TENTHS: u16 = 50;

/// Largest serialized batch, in bytes (well under a frame).
pub const MAX_PERSON_BATCH_BYTES: usize = 768 * 1024;

/// Most milliseconds a version may lead the receiver's clock before it is
/// refused, so one install with a clock far ahead cannot win every record
/// for years.
pub const MAX_HLC_LEAD_MS: u64 = 24 * 3600 * 1000;

/// Length of a global catalog id: a type letter and 26 Crockford base32
/// characters (`docs/adr/global-catalog.md#catalog-ids`).
pub const CATALOG_ID_LEN: usize = 27;

/// The version of a record: a hybrid logical clock.
///
/// Versions order by `ms`, then `counter`, then `origin`, so two installs
/// that write in the same millisecond still order the same way everywhere.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hlc {
    /// Wall-clock milliseconds since the Unix epoch at the writer, never
    /// behind a version the writer had seen.
    pub ms: u64,
    /// Orders writes within one millisecond.
    pub counter: u32,
    /// The library id of the install that wrote the record.
    pub origin: String,
}

impl Hlc {
    /// The version as sortable text: `ms` and `counter` as fixed-width
    /// hexadecimal, then the origin, so text order is version order.
    #[must_use]
    pub fn encode(&self) -> String {
        format!("{:016x}.{:08x}.{}", self.ms, self.counter, self.origin)
    }

    /// Parses [`Hlc::encode`] text; `None` for anything else.
    #[must_use]
    pub fn decode(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, '.');
        let ms = parts.next()?;
        let counter = parts.next()?;
        let origin = parts.next()?;
        if ms.len() != 16 || counter.len() != 8 {
            return None;
        }
        let hlc = Self {
            ms: u64::from_str_radix(ms, 16).ok()?,
            counter: u32::from_str_radix(counter, 16).ok()?,
            origin: origin.to_string(),
        };
        is_hlc_origin(&hlc.origin).then_some(hlc)
    }

    /// The next version a writer mints after `seen` (the newest version it
    /// holds or has received), at wall-clock `now_ms`: later than both. A
    /// counter that would overflow moves to the next millisecond instead.
    #[must_use]
    pub fn next(seen: Option<&Self>, now_ms: u64, origin: &str) -> Self {
        match seen {
            Some(seen) if seen.ms >= now_ms => match seen.counter.checked_add(1) {
                Some(counter) => Self {
                    ms: seen.ms,
                    counter,
                    origin: origin.to_string(),
                },
                None => Self {
                    ms: seen.ms.saturating_add(1),
                    counter: 0,
                    origin: origin.to_string(),
                },
            },
            _ => Self {
                ms: now_ms,
                counter: 0,
                origin: origin.to_string(),
            },
        }
    }
}

/// True for an origin: 1 to [`MAX_HLC_ORIGIN_BYTES`] ASCII letters, digits,
/// `-` and `_`.
#[must_use]
pub fn is_hlc_origin(origin: &str) -> bool {
    !origin.is_empty()
        && origin.len() <= MAX_HLC_ORIGIN_BYTES
        && origin
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// True for a global catalog id of the given type letter in its canonical
/// spelling: the letter, then 26 upper-case Crockford base32 characters
/// whose value fits 128 bits (the first character is `0` to `7`).
#[must_use]
pub fn is_catalog_id(id: &str, letter: u8) -> bool {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let bytes = id.as_bytes();
    bytes.len() == CATALOG_ID_LEN
        && bytes.first() == Some(&letter)
        && bytes.get(1).is_some_and(|b| (b'0'..=b'7').contains(b))
        && bytes
            .get(1..)
            .is_some_and(|body| body.iter().all(|b| ALPHABET.contains(b)))
}

/// Names a work or an edition: by its global catalog id when the sender
/// has one, and by its strong identifiers (ASINs with their marketplace,
/// OpenLibrary ids, ISBNs) for a receiver that has no catalog id for it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemRef {
    /// Global catalog id (`W…` for a work, `E…` for an edition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// Identifiers, at most [`MAX_REF_IDENTIFIERS`], none repeated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<LookupIdentifier>,
}

impl ItemRef {
    /// The text that keys this item's records: the catalog id when there is
    /// one, else the strongest identifier (an ASIN, then an OpenLibrary
    /// edition id, then an OpenLibrary work id, then the smallest ISBN),
    /// written `scheme:marketplace:value`. `None` for an empty reference.
    #[must_use]
    pub fn key(&self) -> Option<String> {
        if let Some(catalog) = &self.catalog {
            return Some(catalog.clone());
        }
        let rank = |scheme: LookupScheme| match scheme {
            LookupScheme::Asin => 0,
            LookupScheme::OpenlibraryEdition => 1,
            LookupScheme::OpenlibraryWork => 2,
            LookupScheme::Isbn => 3,
        };
        self.ids
            .iter()
            .min_by(|a, b| {
                rank(a.scheme)
                    .cmp(&rank(b.scheme))
                    .then_with(|| a.marketplace.cmp(&b.marketplace))
                    .then_with(|| a.value.cmp(&b.value))
            })
            .map(|id| format!("{}:{}:{}", id.scheme.as_str(), id.marketplace, id.value))
    }

    /// Why this reference is refused, or `None`: a catalog id (of type
    /// `letter`) or at least one identifier, at most
    /// [`MAX_REF_IDENTIFIERS`] identifiers, each well formed, none twice.
    fn problem(&self, letter: u8) -> Option<&'static str> {
        if let Some(catalog) = &self.catalog {
            if !is_catalog_id(catalog, letter) {
                return Some("bad_catalog_id");
            }
        } else if self.ids.is_empty() {
            return Some("empty_reference");
        }
        if self.ids.len() > MAX_REF_IDENTIFIERS {
            return Some("too_many_identifiers");
        }
        let mut seen = std::collections::BTreeSet::new();
        for id in &self.ids {
            if !id.is_well_formed() {
                return Some("bad_identifier");
            }
            if !seen.insert(id) {
                return Some("duplicate_identifier");
            }
        }
        None
    }
}

/// What a person follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    /// A series.
    Series,
    /// An author.
    Author,
    /// A narrator.
    Narrator,
}

impl EntityKind {
    /// The kind as `patron_follows.entity_kind` stores it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Series => "series",
            Self::Author => "author",
            Self::Narrator => "narrator",
        }
    }

    /// Parses stored kind text; `None` for any other.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "series" => Some(Self::Series),
            "author" => Some(Self::Author),
            "narrator" => Some(Self::Narrator),
            _ => None,
        }
    }

    /// Type letter of this kind's global catalog ids.
    fn catalog_letter(self) -> u8 {
        match self {
            Self::Series => b'S',
            Self::Author | Self::Narrator => b'P',
        }
    }
}

/// A store's or Open Library's own id for a series or a person
/// (`series_identifiers`, `contributor_identifiers`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityIdentifier {
    /// The scheme, as the identifier tables store it.
    pub scheme: String,
    /// The value.
    pub value: String,
    /// Lower-cased marketplace, or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub marketplace: String,
}

impl EntityIdentifier {
    /// True when scheme and value are 1 to [`MAX_ENTITY_ID_BYTES`] ASCII
    /// letters, digits, `-`, `_` or `.`, and the marketplace is empty or a
    /// marketplace code.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        let token = |text: &str| {
            !text.is_empty()
                && text.len() <= MAX_ENTITY_ID_BYTES
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        token(&self.scheme)
            && token(&self.value)
            && crate::catalog::is_marketplace(&self.marketplace)
    }
}

/// Names a series, author or narrator: by its global catalog id when the
/// sender has one, and by store and Open Library ids.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityRef {
    /// What it is.
    pub kind: EntityKind,
    /// Global catalog id (`S…` for a series, `P…` for a person).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// Identifiers, at most [`MAX_REF_IDENTIFIERS`], none repeated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<EntityIdentifier>,
}

impl EntityRef {
    /// The text that keys this entity's records: its kind, then the
    /// catalog id or the smallest identifier. `None` for an empty
    /// reference.
    #[must_use]
    pub fn key(&self) -> Option<String> {
        let id = match &self.catalog {
            Some(catalog) => catalog.clone(),
            None => self
                .ids
                .iter()
                .min()
                .map(|id| format!("{}:{}:{}", id.scheme, id.marketplace, id.value))?,
        };
        Some(format!("{}:{id}", self.kind.as_str()))
    }

    /// Why this reference is refused, or `None` (the rules of
    /// [`ItemRef`]).
    fn problem(&self) -> Option<&'static str> {
        if let Some(catalog) = &self.catalog {
            if !is_catalog_id(catalog, self.kind.catalog_letter()) {
                return Some("bad_catalog_id");
            }
        } else if self.ids.is_empty() {
            return Some("empty_reference");
        }
        if self.ids.len() > MAX_REF_IDENTIFIERS {
            return Some("too_many_identifiers");
        }
        let mut seen = std::collections::BTreeSet::new();
        for id in &self.ids {
            if !id.is_well_formed() {
                return Some("bad_identifier");
            }
            if !seen.insert(id) {
                return Some("duplicate_identifier");
            }
        }
        None
    }
}

/// How far the person has listened to an edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressState {
    /// Position on the edition's timeline, in milliseconds.
    pub position_ms: u64,
    /// The runtime the last player reported, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Whether they reached its end.
    #[serde(default)]
    pub finished: bool,
}

/// A place the person marked in an edition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookmarkState {
    /// Position on the edition's timeline, in milliseconds.
    pub position_ms: u64,
    /// The person's note, at most [`MAX_BOOKMARK_TITLE_BYTES`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The runtime of the recording the position is on, in milliseconds,
    /// when the sender knows it. A receiver whose edition runs longer or
    /// shorter (beyond the progress tolerance) does not carry the bookmark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_ms: Option<u64>,
}

/// The person's own state for a work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleState {
    /// Whether they finished it.
    #[serde(default)]
    pub finished: bool,
    /// Overall rating, in tenths of a star (0 to [`MAX_RATING_TENTHS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_overall: Option<u16>,
    /// Performance rating, in tenths of a star.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_performance: Option<u16>,
    /// Story rating, in tenths of a star.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_story: Option<u16>,
    /// The person's tags, at most [`MAX_PERSON_TAGS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// An open wish for a work: its title and people, so a library that does
/// not know the book yet can still place the wish.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WishState {
    /// The work's title, at most [`MAX_WISH_TITLE_BYTES`].
    pub title: String,
    /// Its authors, at most [`MAX_WISH_AUTHORS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
}

/// A follow's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowState {
    /// Whether a new title sends the person a notification.
    #[serde(default)]
    pub notify: bool,
}

/// A record that is present without settings (a taste exclusion).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Present {}

/// What one record is about and its state, tagged by `kind`. A `state` of
/// `None` is a tombstone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PersonState {
    /// Listening progress in one edition (`playback_progress`).
    Progress {
        /// The edition.
        edition: ItemRef,
        /// The progress, or `None` once forgotten.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<ProgressState>,
    },
    /// One bookmark in one edition (`bookmarks`).
    Bookmark {
        /// The edition.
        edition: ItemRef,
        /// The bookmark's own id, the same on every install.
        bookmark: String,
        /// The bookmark, or `None` once deleted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<BookmarkState>,
    },
    /// Finished flag, ratings and tags for a work (`user_title_state`).
    TitleState {
        /// The work.
        work: ItemRef,
        /// The state, or `None` once cleared.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<TitleState>,
    },
    /// A series, author or narrator followed (`patron_follows`).
    Follow {
        /// What is followed.
        entity: EntityRef,
        /// The follow, or `None` once unfollowed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<FollowState>,
    },
    /// A work left out of the person's taste
    /// (`discover_taste_exclusions`).
    Exclusion {
        /// The work.
        work: ItemRef,
        /// Present, or `None` once taken back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<Present>,
    },
    /// A work the person holds on a store account linked to them there:
    /// taste evidence for the receiver, never a holding.
    Held {
        /// The work.
        work: ItemRef,
        /// Present, or `None` once no linked account holds it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<Present>,
    },
    /// A new-title notice from a follow named this work: the person's other
    /// libraries skip the same notice (`person_notified_works`).
    Notified {
        /// The work.
        work: ItemRef,
        /// Present, or `None` once taken back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<Present>,
    },
    /// An open wish for a work (`title_requests`). A wish fulfilled stays
    /// open as a record; only a cancel is a tombstone.
    Wish {
        /// The work.
        work: ItemRef,
        /// The wish, or `None` once cancelled.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<WishState>,
    },
}

/// The kind of a record, as `person_records.kind` stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PersonKind {
    /// [`PersonState::Progress`].
    Progress,
    /// [`PersonState::Bookmark`].
    Bookmark,
    /// [`PersonState::TitleState`].
    TitleState,
    /// [`PersonState::Follow`].
    Follow,
    /// [`PersonState::Exclusion`].
    Exclusion,
    /// [`PersonState::Wish`].
    Wish,
    /// [`PersonState::Held`].
    Held,
    /// [`PersonState::Notified`].
    Notified,
}

impl PersonKind {
    /// Every kind.
    pub const ALL: [Self; 8] = [
        Self::Progress,
        Self::Bookmark,
        Self::TitleState,
        Self::Follow,
        Self::Exclusion,
        Self::Wish,
        Self::Held,
        Self::Notified,
    ];

    /// The stored spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Progress => "progress",
            Self::Bookmark => "bookmark",
            Self::TitleState => "title_state",
            Self::Follow => "follow",
            Self::Exclusion => "exclusion",
            Self::Wish => "wish",
            Self::Held => "held",
            Self::Notified => "notified",
        }
    }

    /// Parses the stored spelling; `None` for any other.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

impl PersonState {
    /// This record's kind.
    #[must_use]
    pub fn kind(&self) -> PersonKind {
        match self {
            Self::Progress { .. } => PersonKind::Progress,
            Self::Bookmark { .. } => PersonKind::Bookmark,
            Self::TitleState { .. } => PersonKind::TitleState,
            Self::Follow { .. } => PersonKind::Follow,
            Self::Exclusion { .. } => PersonKind::Exclusion,
            Self::Wish { .. } => PersonKind::Wish,
            Self::Held { .. } => PersonKind::Held,
            Self::Notified { .. } => PersonKind::Notified,
        }
    }

    /// True for a tombstone.
    #[must_use]
    pub fn is_tombstone(&self) -> bool {
        match self {
            Self::Progress { state, .. } => state.is_none(),
            Self::Bookmark { state, .. } => state.is_none(),
            Self::TitleState { state, .. } => state.is_none(),
            Self::Follow { state, .. } => state.is_none(),
            Self::Exclusion { state, .. } => state.is_none(),
            Self::Wish { state, .. } => state.is_none(),
            Self::Held { state, .. } => state.is_none(),
            Self::Notified { state, .. } => state.is_none(),
        }
    }

    /// The text that keys this record within its person and kind; `None`
    /// for a reference with nothing to key it by.
    #[must_use]
    pub fn key(&self) -> Option<String> {
        match self {
            Self::Progress { edition, .. } => edition.key(),
            Self::Bookmark {
                edition, bookmark, ..
            } => edition.key().map(|key| format!("{key}#{bookmark}")),
            Self::TitleState { work, .. }
            | Self::Exclusion { work, .. }
            | Self::Wish { work, .. }
            | Self::Held { work, .. }
            | Self::Notified { work, .. } => work.key(),
            Self::Follow { entity, .. } => entity.key(),
        }
    }

    /// Why a receiver would refuse the record (a reference, position,
    /// title, rating or tag past its limits), or `None`. A sender checks
    /// its own records with it, so one bad row cannot stall a link.
    #[must_use]
    pub fn problem(&self) -> Option<&'static str> {
        match self {
            Self::Progress { edition, state } => edition.problem(b'E').or_else(|| {
                state.and_then(|state| {
                    let in_range = state.position_ms <= MAX_PERSON_MS
                        && state.duration_ms.is_none_or(|d| d <= MAX_PERSON_MS);
                    (!in_range).then_some("bad_position")
                })
            }),
            Self::Bookmark {
                edition,
                bookmark,
                state,
            } => {
                let id_ok = !bookmark.is_empty()
                    && bookmark.len() <= MAX_BOOKMARK_ID_BYTES
                    && bookmark
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-');
                if !id_ok {
                    return Some("bad_bookmark_id");
                }
                edition.problem(b'E').or_else(|| {
                    state.as_ref().and_then(|state| {
                        if state.position_ms > MAX_PERSON_MS
                            || state.runtime_ms.is_some_and(|r| r > MAX_PERSON_MS)
                        {
                            Some("bad_position")
                        } else if !is_text(&state.title, MAX_BOOKMARK_TITLE_BYTES, true) {
                            Some("bad_title")
                        } else {
                            None
                        }
                    })
                })
            }
            Self::TitleState { work, state } => work.problem(b'W').or_else(|| {
                state.as_ref().and_then(|state| {
                    let ratings = [
                        state.rating_overall,
                        state.rating_performance,
                        state.rating_story,
                    ];
                    if ratings.into_iter().flatten().any(|r| r > MAX_RATING_TENTHS) {
                        return Some("bad_rating");
                    }
                    if state.tags.len() > MAX_PERSON_TAGS {
                        return Some("too_many_tags");
                    }
                    let mut seen = std::collections::BTreeSet::new();
                    for tag in &state.tags {
                        // A tag is one word: tags are stored space-separated.
                        if !is_text(tag, MAX_PERSON_TAG_BYTES, false)
                            || tag.chars().any(char::is_whitespace)
                        {
                            return Some("bad_tag");
                        }
                        if !seen.insert(tag) {
                            return Some("duplicate_tag");
                        }
                    }
                    None
                })
            }),
            Self::Follow { entity, .. } => entity.problem(),
            Self::Exclusion { work, .. }
            | Self::Held { work, .. }
            | Self::Notified { work, .. } => work.problem(b'W'),
            Self::Wish { work, state } => work.problem(b'W').or_else(|| {
                state.as_ref().and_then(|state| {
                    if !is_text(&state.title, MAX_WISH_TITLE_BYTES, false) {
                        return Some("bad_title");
                    }
                    if state.authors.len() > MAX_WISH_AUTHORS {
                        return Some("too_many_authors");
                    }
                    state
                        .authors
                        .iter()
                        .any(|author| !is_text(author, MAX_WISH_AUTHOR_BYTES, false))
                        .then_some("bad_author")
                })
            }),
        }
    }
}

/// True when `text` is at most `max` bytes with no control character and
/// no surrounding whitespace, and not empty unless `may_be_empty`.
fn is_text(text: &str, max: usize, may_be_empty: bool) -> bool {
    if text.is_empty() {
        return may_be_empty;
    }
    text.len() <= max && !text.chars().any(char::is_control) && text.trim() == text
}

/// One record of a person's state and its version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonRecord {
    /// The version.
    pub hlc: Hlc,
    /// What the record is about, and its state.
    pub record: PersonState,
}

/// Why a batch of records is refused, or `None` when it holds: at most
/// [`MAX_PERSON_RECORDS`] records, each well formed with a version whose
/// origin is well formed and whose time leads `now_ms` by at most
/// [`MAX_HLC_LEAD_MS`], and no person, kind and key named twice.
#[must_use]
pub fn person_records_problem(records: &[PersonRecord], now_ms: u64) -> Option<&'static str> {
    if records.len() > MAX_PERSON_RECORDS {
        return Some("too_many_records");
    }
    let mut seen = std::collections::BTreeSet::new();
    for record in records {
        if !is_hlc_origin(&record.hlc.origin) {
            return Some("bad_origin");
        }
        if record.hlc.ms > now_ms.saturating_add(MAX_HLC_LEAD_MS) {
            return Some("version_ahead");
        }
        if let Some(problem) = record.record.problem() {
            return Some(problem);
        }
        let Some(key) = record.record.key() else {
            return Some("empty_reference");
        };
        if !seen.insert((record.record.kind(), key)) {
            return Some("duplicate_record");
        }
    }
    None
}

/// Why a batch arrives broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonBatchError {
    /// Over [`MAX_PERSON_BATCH_BYTES`].
    TooLarge,
    /// Not JSON of a record list.
    Malformed,
    /// A record list that breaks a rule of [`person_records_problem`].
    Refused(&'static str),
}

/// Parses a serialized record list (the `records` of a
/// [`crate::Body::PersonPush`] or [`crate::Body::PersonRecords`]) and
/// checks it with [`person_records_problem`]. Sans-IO: the receiver of a
/// frame and the `person_records` fuzz target run the same code.
///
/// # Errors
///
/// Returns [`PersonBatchError`].
pub fn parse_person_records(
    bytes: &[u8],
    now_ms: u64,
) -> Result<Vec<PersonRecord>, PersonBatchError> {
    if bytes.len() > MAX_PERSON_BATCH_BYTES {
        return Err(PersonBatchError::TooLarge);
    }
    let records: Vec<PersonRecord> =
        serde_json::from_slice(bytes).map_err(|_| PersonBatchError::Malformed)?;
    match person_records_problem(&records, now_ms) {
        Some(problem) => Err(PersonBatchError::Refused(problem)),
        None => Ok(records),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A well-formed ASIN reference.
    fn asin(value: &str) -> ItemRef {
        ItemRef {
            catalog: None,
            ids: vec![LookupIdentifier {
                scheme: LookupScheme::Asin,
                value: value.into(),
                marketplace: "us".into(),
            }],
        }
    }

    /// A version at `ms`.
    fn at(ms: u64) -> Hlc {
        Hlc {
            ms,
            counter: 0,
            origin: "lib-a".into(),
        }
    }

    #[test]
    fn versions_order_and_round_trip_as_text() {
        let a = at(5);
        let b = Hlc::next(Some(&a), 5, "lib-b");
        let c = Hlc::next(Some(&b), 3, "lib-a");
        assert!(a < b && b < c);
        assert!(a.encode() < b.encode() && b.encode() < c.encode());
        assert_eq!(Hlc::decode(&c.encode()), Some(c));
        assert_eq!(Hlc::next(Some(&a), 9, "x").ms, 9);
        assert_eq!(Hlc::decode("1.2.x"), None);
        // A full counter moves to the next millisecond, still later.
        let full = Hlc {
            ms: 7,
            counter: u32::MAX,
            origin: "zzzz".into(),
        };
        let after = Hlc::next(Some(&full), 3, "lib-a");
        assert!(after > full);
        assert_eq!((after.ms, after.counter), (8, 0));
    }

    #[test]
    fn catalog_ids_need_their_letter_and_canonical_spelling() {
        let id = "E0123456789ABCDEFGHJKMNPQRS";
        assert!(is_catalog_id(id, b'E'));
        assert!(!is_catalog_id(id, b'W'));
        assert!(!is_catalog_id("E8123456789ABCDEFGHJKMNPQRS", b'E'));
        assert!(!is_catalog_id("e0123456789abcdefghjkmnpqrs", b'E'));
        assert!(!is_catalog_id("E0123456789ABCDEFGHJKMNPQRI", b'E'));
    }

    #[test]
    fn a_catalog_id_keys_before_identifiers() {
        let mut item = asin("B0001");
        assert_eq!(item.key().as_deref(), Some("asin:us:B0001"));
        item.catalog = Some("E0123456789ABCDEFGHJKMNPQRS".into());
        assert_eq!(item.key().as_deref(), Some("E0123456789ABCDEFGHJKMNPQRS"));
    }

    #[test]
    fn batches_refuse_broken_or_repeated_records() {
        let progress = |ms| PersonRecord {
            hlc: at(ms),
            record: PersonState::Progress {
                edition: asin("B0001"),
                state: Some(ProgressState {
                    position_ms: 10,
                    duration_ms: Some(20),
                    finished: false,
                }),
            },
        };
        assert_eq!(person_records_problem(&[progress(1)], 1), None);
        assert_eq!(
            person_records_problem(&[progress(1), progress(2)], 2),
            Some("duplicate_record")
        );
        assert_eq!(
            person_records_problem(&[progress(MAX_HLC_LEAD_MS + 10)], 1),
            Some("version_ahead")
        );
        let empty = PersonRecord {
            hlc: at(1),
            record: PersonState::Exclusion {
                work: ItemRef {
                    catalog: None,
                    ids: Vec::new(),
                },
                state: None,
            },
        };
        assert_eq!(person_records_problem(&[empty], 1), Some("empty_reference"));
        let rating = PersonRecord {
            hlc: at(1),
            record: PersonState::TitleState {
                work: asin("B0001"),
                state: Some(TitleState {
                    finished: true,
                    rating_overall: Some(51),
                    rating_performance: None,
                    rating_story: None,
                    tags: Vec::new(),
                }),
            },
        };
        assert_eq!(person_records_problem(&[rating], 1), Some("bad_rating"));
    }

    /// One record of `state` at version 1.
    fn one(record: PersonState) -> Vec<PersonRecord> {
        vec![PersonRecord { hlc: at(1), record }]
    }

    /// An ASIN identifier with `value`.
    fn asin_id(value: &str) -> LookupIdentifier {
        LookupIdentifier {
            scheme: LookupScheme::Asin,
            value: value.into(),
            marketplace: "us".into(),
        }
    }

    #[test]
    fn identifiers_key_by_the_strongest_scheme() {
        let item = ItemRef {
            catalog: None,
            ids: vec![
                LookupIdentifier {
                    scheme: LookupScheme::Isbn,
                    value: "9780000000002".into(),
                    marketplace: String::new(),
                },
                LookupIdentifier {
                    scheme: LookupScheme::OpenlibraryWork,
                    value: "OL1W".into(),
                    marketplace: String::new(),
                },
                LookupIdentifier {
                    scheme: LookupScheme::OpenlibraryEdition,
                    value: "OL1M".into(),
                    marketplace: String::new(),
                },
            ],
        };
        assert_eq!(item.key().as_deref(), Some("openlibrary_edition::OL1M"));
        for kind in [EntityKind::Series, EntityKind::Author, EntityKind::Narrator] {
            assert_eq!(EntityKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(EntityKind::parse("editor"), None);
    }

    #[test]
    fn item_references_refuse_bad_catalog_ids_and_identifiers() {
        let exclusion = |work: ItemRef| {
            one(PersonState::Exclusion {
                work,
                state: Some(Present {}),
            })
        };
        let bad_catalog = ItemRef {
            catalog: Some("E0123456789ABCDEFGHJKMNPQRS".into()),
            ids: Vec::new(),
        };
        assert_eq!(
            person_records_problem(&exclusion(bad_catalog), 1),
            Some("bad_catalog_id")
        );
        let many = ItemRef {
            catalog: None,
            ids: (0..=MAX_REF_IDENTIFIERS)
                .map(|n| asin_id(&format!("B000{n}")))
                .collect(),
        };
        assert_eq!(
            person_records_problem(&exclusion(many), 1),
            Some("too_many_identifiers")
        );
        let bad = ItemRef {
            catalog: None,
            ids: vec![asin_id("not an asin!")],
        };
        assert_eq!(
            person_records_problem(&exclusion(bad), 1),
            Some("bad_identifier")
        );
        let twice = ItemRef {
            catalog: None,
            ids: vec![asin_id("B0001"), asin_id("B0001")],
        };
        assert_eq!(
            person_records_problem(&exclusion(twice), 1),
            Some("duplicate_identifier")
        );
    }

    #[test]
    fn entity_references_refuse_bad_catalog_ids_and_identifiers() {
        let follow = |catalog: Option<&str>, ids: Vec<EntityIdentifier>| {
            one(PersonState::Follow {
                entity: EntityRef {
                    kind: EntityKind::Author,
                    catalog: catalog.map(str::to_string),
                    ids,
                },
                state: None,
            })
        };
        let id = |value: &str| EntityIdentifier {
            scheme: "audible".into(),
            value: value.into(),
            marketplace: "us".into(),
        };
        assert_eq!(
            person_records_problem(&follow(Some("P0123456789ABCDEFGHJKMNPQRS"), Vec::new()), 1),
            None
        );
        assert_eq!(
            person_records_problem(&follow(Some("S0123456789ABCDEFGHJKMNPQRS"), Vec::new()), 1),
            Some("bad_catalog_id")
        );
        assert_eq!(
            person_records_problem(&follow(None, Vec::new()), 1),
            Some("empty_reference")
        );
        let many = (0..=MAX_REF_IDENTIFIERS)
            .map(|n| id(&format!("AU{n}")))
            .collect();
        assert_eq!(
            person_records_problem(&follow(None, many), 1),
            Some("too_many_identifiers")
        );
        assert_eq!(
            person_records_problem(&follow(None, vec![id("bad value")]), 1),
            Some("bad_identifier")
        );
        assert_eq!(
            person_records_problem(&follow(None, vec![id("AU1"), id("AU1")]), 1),
            Some("duplicate_identifier")
        );
        assert!(follow(None, vec![id("AU1")])[0].record.is_tombstone());
    }

    #[test]
    fn bookmarks_tags_and_batch_sizes_have_limits() {
        let bookmark = |bookmark: &str, position_ms: u64, title: &str| {
            one(PersonState::Bookmark {
                edition: asin("B0001"),
                bookmark: bookmark.into(),
                state: Some(BookmarkState {
                    position_ms,
                    title: title.into(),
                    runtime_ms: None,
                }),
            })
        };
        assert_eq!(
            person_records_problem(&bookmark("bm-1", 5, "Ch 1"), 1),
            None
        );
        assert_eq!(
            person_records_problem(&bookmark("", 5, "Ch 1"), 1),
            Some("bad_bookmark_id")
        );
        assert_eq!(
            person_records_problem(&bookmark("bm-1", MAX_PERSON_MS + 1, "Ch 1"), 1),
            Some("bad_position")
        );
        let long = "x".repeat(MAX_BOOKMARK_TITLE_BYTES + 1);
        assert_eq!(
            person_records_problem(&bookmark("bm-1", 5, &long), 1),
            Some("bad_title")
        );
        let tags = |tags: Vec<String>| {
            one(PersonState::TitleState {
                work: asin("B0001"),
                state: Some(TitleState {
                    finished: false,
                    rating_overall: None,
                    rating_performance: None,
                    rating_story: None,
                    tags,
                }),
            })
        };
        assert_eq!(
            person_records_problem(
                &tags((0..=MAX_PERSON_TAGS).map(|n| format!("t{n}")).collect()),
                1
            ),
            Some("too_many_tags")
        );
        assert_eq!(
            person_records_problem(&tags(vec![String::new()]), 1),
            Some("bad_tag")
        );
        assert_eq!(
            person_records_problem(&tags(vec!["a".into(), "a".into()]), 1),
            Some("duplicate_tag")
        );
        assert_eq!(
            person_records_problem(&tags(vec!["science fiction".into()]), 1),
            Some("bad_tag")
        );
        let records: Vec<PersonRecord> = (0..=MAX_PERSON_RECORDS)
            .map(|n| PersonRecord {
                hlc: at(1),
                record: PersonState::Exclusion {
                    work: asin(&format!("B{n:04}")),
                    state: Some(Present {}),
                },
            })
            .collect();
        assert_eq!(
            person_records_problem(&records, 1),
            Some("too_many_records")
        );
        let huge = vec![b' '; MAX_PERSON_BATCH_BYTES + 1];
        assert_eq!(
            parse_person_records(&huge, 1),
            Err(PersonBatchError::TooLarge)
        );
    }

    #[test]
    fn parsing_round_trips_an_accepted_batch() {
        let records = vec![PersonRecord {
            hlc: at(1),
            record: PersonState::Follow {
                entity: EntityRef {
                    kind: EntityKind::Series,
                    catalog: None,
                    ids: vec![EntityIdentifier {
                        scheme: "asin".into(),
                        value: "B0SERIES".into(),
                        marketplace: "us".into(),
                    }],
                },
                state: Some(FollowState { notify: true }),
            },
        }];
        let bytes = serde_json::to_vec(&records).expect("encode");
        assert_eq!(parse_person_records(&bytes, 1), Ok(records));
        assert_eq!(
            parse_person_records(b"{}", 1),
            Err(PersonBatchError::Malformed)
        );
    }
}
